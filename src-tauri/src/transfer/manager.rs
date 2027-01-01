use crate::error::{AppError, UiError};
use crate::security::path_guard::sanitize_filename;
use crate::storage::history::LocalStore;
use crate::storage::stream_writer::{PartFileWriter, STREAM_CHUNK_SIZE};
use crate::transfer::state::{
    now_unix_ms, TransferDirection, TransferRecord, TransferStatus, TransferTransport,
};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::sync::{broadcast, oneshot, watch, Mutex, OwnedSemaphorePermit, Semaphore};
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};
use uuid::Uuid;

const MAX_CONCURRENT_TRANSFERS: usize = 3;
const PROGRESS_EMIT_INTERVAL_MS: u128 = 150;

/// Control signals passed into an executing USB or Wi-Fi transfer stream.
pub struct TransferExecutionHandle {
    pub id: String,
    pub cancel: CancellationToken,
    pub pause_rx: watch::Receiver<bool>,
}

/// Destination sink accepting bounded `<= STREAM_CHUNK_SIZE` upload chunks.
pub trait UploadChunkSink {
    fn write_chunk(
        &mut self,
        chunk: &[u8],
    ) -> impl std::future::Future<Output = Result<(), AppError>> + Send;
}

struct TransferSlot {
    record: TransferRecord,
    cancel: CancellationToken,
    pause_tx: watch::Sender<bool>,
    approval_tx: Option<oneshot::Sender<bool>>,
    last_emit_at: Option<Instant>,
    speed_window_start: Instant,
    speed_window_bytes: u64,
}

/// Unified queue and state manager for USB and Wi-Fi file transfers.
#[derive(Clone)]
pub struct TransferManager {
    inner: Arc<Mutex<HashMap<String, TransferSlot>>>,
    queue_semaphore: Arc<Semaphore>,
    store: LocalStore,
    events_tx: broadcast::Sender<TransferRecord>,
}

impl TransferManager {
    /// Creates a new `TransferManager` seeded with persisted terminal history.
    pub async fn new(store: LocalStore) -> Self {
        let history = store.load_history().await;
        let mut map = HashMap::with_capacity(history.len());
        for record in history {
            let cancel = CancellationToken::new();
            let (pause_tx, _) = watch::channel(false);
            map.insert(
                record.id.clone(),
                TransferSlot {
                    record,
                    cancel,
                    pause_tx,
                    approval_tx: None,
                    last_emit_at: None,
                    speed_window_start: Instant::now(),
                    speed_window_bytes: 0,
                },
            );
        }

        let (events_tx, _) = broadcast::channel(256);
        Self {
            inner: Arc::new(Mutex::new(map)),
            queue_semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_TRANSFERS)),
            store,
            events_tx,
        }
    }

    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<TransferRecord> {
        self.events_tx.subscribe()
    }

    /// Acquires a bounded execution slot from the unified transfer queue.
    pub async fn acquire_slot(
        &self,
        cancel: &CancellationToken,
    ) -> Result<OwnedSemaphorePermit, AppError> {
        tokio::select! {
            biased;
            () = cancel.cancelled() => Err(AppError::TransferCancelled),
            permit = self.queue_semaphore.clone().acquire_owned() => {
                permit.map_err(|_| AppError::Internal("transfer queue closed".to_string()))
            }
        }
    }

    /// Registers an incoming Wi-Fi transfer request in `PendingApproval` state.
    pub async fn create_wifi_pending(
        &self,
        device_id: String,
        device_name: String,
        raw_filename: &str,
        total_bytes: Option<u64>,
    ) -> Result<
        (
            TransferRecord,
            oneshot::Receiver<bool>,
            TransferExecutionHandle,
        ),
        AppError,
    > {
        let clean_name = sanitize_filename(raw_filename)?;
        let id = Uuid::new_v4().to_string();
        let record = TransferRecord::new(
            id.clone(),
            TransferTransport::Wifi,
            device_id,
            device_name,
            clean_name,
            total_bytes,
            TransferStatus::PendingApproval,
        );

        let (approval_tx, approval_rx) = oneshot::channel();
        let cancel = CancellationToken::new();
        let (pause_tx, pause_rx) = watch::channel(false);

        let slot = TransferSlot {
            record: record.clone(),
            cancel: cancel.clone(),
            pause_tx,
            approval_tx: Some(approval_tx),
            last_emit_at: Some(Instant::now()),
            speed_window_start: Instant::now(),
            speed_window_bytes: 0,
        };

        {
            let mut guard = self.inner.lock().await;
            guard.insert(id.clone(), slot);
        }

        info!(transfer_id = %id, transport = "wifi", "pending transfer request registered");
        let _ = self.events_tx.send(record.clone());

        Ok((
            record,
            approval_rx,
            TransferExecutionHandle {
                id,
                cancel,
                pause_rx,
            },
        ))
    }

    /// Accepts or rejects a `PendingApproval` Wi-Fi transfer request from the UI.
    pub async fn respond_wifi_request(
        &self,
        id: &str,
        accept: bool,
    ) -> Result<TransferRecord, AppError> {
        let (updated, snapshot_for_save) = {
            let mut guard = self.inner.lock().await;
            let slot = guard
                .get_mut(id)
                .ok_or_else(|| AppError::Internal("transfer not found".to_string()))?;

            if slot.record.status != TransferStatus::PendingApproval {
                return Err(AppError::InvalidStateTransition {
                    from: slot.record.status.to_string(),
                    to: if accept { "Queued" } else { "Cancelled" }.to_string(),
                });
            }

            let approval_tx = slot.approval_tx.take();
            if accept {
                slot.record.transition_to(TransferStatus::Queued, None)?;
                if let Some(tx) = approval_tx {
                    let _ = tx.send(true);
                }
            } else {
                let err = UiError::from(AppError::TransferRejected);
                slot.record
                    .transition_to(TransferStatus::Cancelled, Some(err))?;
                slot.cancel.cancel();
                if let Some(tx) = approval_tx {
                    let _ = tx.send(false);
                }
            }

            let updated = slot.record.clone();
            let snapshot = (!accept).then(|| Self::collect_records(&guard));
            (updated, snapshot)
        };

        if let Some(records) = snapshot_for_save {
            self.persist_history(&records).await;
        }
        let _ = self.events_tx.send(updated.clone());
        Ok(updated)
    }

    /// Registers a queued iPhone -> PC USB download transfer item ready to run when a slot is acquired.
    pub async fn enqueue_usb_transfer(
        &self,
        device_id: String,
        device_name: String,
        raw_filename: &str,
        total_bytes: Option<u64>,
    ) -> Result<(TransferRecord, TransferExecutionHandle), AppError> {
        self.enqueue_usb_with_direction(
            device_id,
            device_name,
            raw_filename,
            total_bytes,
            TransferDirection::Receive,
        )
        .await
    }

    /// Registers a queued PC -> iPhone USB upload transfer item ready to run when a slot is acquired.
    pub async fn enqueue_usb_upload_transfer(
        &self,
        device_id: String,
        device_name: String,
        raw_filename: &str,
        total_bytes: Option<u64>,
    ) -> Result<(TransferRecord, TransferExecutionHandle), AppError> {
        self.enqueue_usb_with_direction(
            device_id,
            device_name,
            raw_filename,
            total_bytes,
            TransferDirection::Send,
        )
        .await
    }

    async fn enqueue_usb_with_direction(
        &self,
        device_id: String,
        device_name: String,
        raw_filename: &str,
        total_bytes: Option<u64>,
        direction: TransferDirection,
    ) -> Result<(TransferRecord, TransferExecutionHandle), AppError> {
        let clean_name = sanitize_filename(raw_filename)?;
        let id = Uuid::new_v4().to_string();
        let record = TransferRecord::new_with_direction(
            id.clone(),
            TransferTransport::Usb,
            direction,
            device_id,
            device_name,
            clean_name,
            total_bytes,
            TransferStatus::Queued,
        );

        let cancel = CancellationToken::new();
        let (pause_tx, pause_rx) = watch::channel(false);
        let slot = TransferSlot {
            record: record.clone(),
            cancel: cancel.clone(),
            pause_tx,
            approval_tx: None,
            last_emit_at: Some(Instant::now()),
            speed_window_start: Instant::now(),
            speed_window_bytes: 0,
        };

        {
            let mut guard = self.inner.lock().await;
            guard.insert(id.clone(), slot);
        }

        info!(transfer_id = %id, transport = "usb", ?direction, "transfer enqueued");
        let _ = self.events_tx.send(record.clone());

        Ok((
            record,
            TransferExecutionHandle {
                id,
                cancel,
                pause_rx,
            },
        ))
    }

    pub async fn mark_active(&self, id: &str, total_bytes: Option<u64>) -> Result<(), AppError> {
        let updated = {
            let mut guard = self.inner.lock().await;
            let slot = guard
                .get_mut(id)
                .ok_or_else(|| AppError::Internal("transfer not found".to_string()))?;
            if let Some(total) = total_bytes {
                slot.record.total_bytes = Some(total);
            }
            slot.record.transition_to(TransferStatus::Active, None)?;
            slot.speed_window_start = Instant::now();
            slot.speed_window_bytes = 0;
            slot.last_emit_at = Some(Instant::now());
            slot.record.clone()
        };
        let _ = self.events_tx.send(updated);
        Ok(())
    }

    pub async fn update_progress(&self, id: &str, delta_bytes: u64, cumulative_bytes: u64) {
        let maybe_emit = {
            let mut guard = self.inner.lock().await;
            let Some(slot) = guard.get_mut(id) else {
                return;
            };
            slot.record.transferred_bytes = cumulative_bytes;
            slot.record.updated_at_ms = now_unix_ms();
            slot.speed_window_bytes = slot.speed_window_bytes.saturating_add(delta_bytes);

            let elapsed = slot.speed_window_start.elapsed();
            if elapsed.as_millis() >= 500 {
                let secs = elapsed.as_secs_f64();
                if secs > 0.0 {
                    slot.record.speed_bytes_per_sec =
                        (slot.speed_window_bytes as f64 / secs) as u64;
                }
                slot.speed_window_start = Instant::now();
                slot.speed_window_bytes = 0;
            }

            let should_emit = slot
                .last_emit_at
                .is_none_or(|t| t.elapsed().as_millis() >= PROGRESS_EMIT_INTERVAL_MS);
            if should_emit {
                slot.last_emit_at = Some(Instant::now());
                Some(slot.record.clone())
            } else {
                None
            }
        };

        if let Some(record) = maybe_emit {
            let _ = self.events_tx.send(record);
        }
    }

    pub async fn mark_completed(&self, id: &str, dest_path: PathBuf, total_bytes: u64) {
        self.mark_completed_with_conversion(id, dest_path, None, total_bytes, None)
            .await;
    }

    pub async fn mark_completed_with_conversion(
        &self,
        id: &str,
        dest_path: PathBuf,
        file_name: Option<String>,
        total_bytes: u64,
        converted_from: Option<String>,
    ) {
        let (updated, records) = {
            let mut guard = self.inner.lock().await;
            let Some(slot) = guard.get_mut(id) else {
                return;
            };
            slot.record.dest_path = Some(dest_path.to_string_lossy().into_owned());
            if let Some(name) = file_name {
                slot.record.file_name = name;
            }
            let was_converted = converted_from.is_some();
            slot.record.converted_from = converted_from;
            slot.record.transferred_bytes = total_bytes;
            if was_converted || slot.record.total_bytes.is_none() {
                slot.record.total_bytes = Some(total_bytes);
            }
            let _ = slot.record.transition_to(TransferStatus::Completed, None);
            (slot.record.clone(), Self::collect_records(&guard))
        };

        info!(transfer_id = %id, bytes = total_bytes, "transfer completed");
        self.persist_history(&records).await;
        let _ = self.events_tx.send(updated);
    }

    pub async fn mark_failed(&self, id: &str, err: AppError) {
        let target_status = if matches!(
            err,
            AppError::TransferCancelled | AppError::TransferRejected
        ) {
            TransferStatus::Cancelled
        } else {
            TransferStatus::Failed
        };

        let (updated, records) = {
            let mut guard = self.inner.lock().await;
            let Some(slot) = guard.get_mut(id) else {
                return;
            };
            if slot.record.status.is_terminal() {
                return;
            }
            let ui_err = UiError::from(&err);
            let _ = slot.record.transition_to(target_status, Some(ui_err));
            (slot.record.clone(), Self::collect_records(&guard))
        };

        warn!(transfer_id = %id, error_code = %err.code(), "transfer ended unsuccessfully");
        self.persist_history(&records).await;
        let _ = self.events_tx.send(updated);
    }

    pub async fn pause_transfer(&self, id: &str) -> Result<TransferRecord, AppError> {
        let updated = {
            let mut guard = self.inner.lock().await;
            let slot = guard
                .get_mut(id)
                .ok_or_else(|| AppError::Internal("transfer not found".to_string()))?;
            slot.record.transition_to(TransferStatus::Paused, None)?;
            let _ = slot.pause_tx.send(true);
            slot.record.clone()
        };
        let _ = self.events_tx.send(updated.clone());
        Ok(updated)
    }

    pub async fn resume_transfer(&self, id: &str) -> Result<TransferRecord, AppError> {
        let updated = {
            let mut guard = self.inner.lock().await;
            let slot = guard
                .get_mut(id)
                .ok_or_else(|| AppError::Internal("transfer not found".to_string()))?;
            if slot.record.status != TransferStatus::Paused {
                return Err(AppError::InvalidStateTransition {
                    from: slot.record.status.to_string(),
                    to: TransferStatus::Active.to_string(),
                });
            }
            slot.record.transition_to(TransferStatus::Active, None)?;
            slot.speed_window_start = Instant::now();
            slot.speed_window_bytes = 0;
            let _ = slot.pause_tx.send(false);
            slot.record.clone()
        };
        let _ = self.events_tx.send(updated.clone());
        Ok(updated)
    }

    pub async fn cancel_transfer(&self, id: &str) -> Result<TransferRecord, AppError> {
        let (updated, records) = {
            let mut guard = self.inner.lock().await;
            let slot = guard
                .get_mut(id)
                .ok_or_else(|| AppError::Internal("transfer not found".to_string()))?;

            if slot.record.status.is_terminal() {
                return Err(AppError::InvalidStateTransition {
                    from: slot.record.status.to_string(),
                    to: TransferStatus::Cancelled.to_string(),
                });
            }

            if let Some(tx) = slot.approval_tx.take() {
                let _ = tx.send(false);
            }
            slot.cancel.cancel();
            let _ = slot.pause_tx.send(false);
            let err = UiError::from(AppError::TransferCancelled);
            slot.record
                .transition_to(TransferStatus::Cancelled, Some(err))?;
            (slot.record.clone(), Self::collect_records(&guard))
        };

        self.persist_history(&records).await;
        let _ = self.events_tx.send(updated.clone());
        Ok(updated)
    }

    /// Returns all transfers ordered newest-first.
    pub async fn list_transfers(&self) -> Vec<TransferRecord> {
        let guard = self.inner.lock().await;
        let mut records = Self::collect_records(&guard);
        records.sort_by_key(|a| std::cmp::Reverse(a.created_at_ms));
        records
    }

    /// Removes terminal history items while retaining active/queued/pending transfers.
    pub async fn clear_history(&self) -> Result<(), AppError> {
        {
            let mut guard = self.inner.lock().await;
            guard.retain(|_, slot| !slot.record.status.is_terminal());
        }
        self.store.save_history(&[]).await
    }

    /// Looks up a transfer record by ID.
    pub async fn get_transfer(&self, id: &str) -> Option<TransferRecord> {
        let guard = self.inner.lock().await;
        guard.get(id).map(|slot| slot.record.clone())
    }

    /// Streams an `AsyncRead` source into `writer` with cooperative pause & cancellation,
    /// using a fixed 64 KiB buffer and reporting progress to this manager.
    pub async fn stream_with_controls<R>(
        &self,
        handle: &mut TransferExecutionHandle,
        mut reader: R,
        mut writer: PartFileWriter,
    ) -> Result<(PathBuf, u64), AppError>
    where
        R: AsyncRead + Unpin,
    {
        let mut buf = vec![0u8; STREAM_CHUNK_SIZE];

        loop {
            while *handle.pause_rx.borrow() {
                tokio::select! {
                    biased;
                    () = handle.cancel.cancelled() => {
                        let _ = writer.abort().await;
                        return Err(AppError::TransferCancelled);
                    }
                    changed = handle.pause_rx.changed() => {
                        if changed.is_err() {
                            break;
                        }
                    }
                }
            }

            let read_res = tokio::select! {
                biased;
                () = handle.cancel.cancelled() => {
                    let _ = writer.abort().await;
                    return Err(AppError::TransferCancelled);
                }
                res = reader.read(&mut buf) => res,
            };

            let bytes_read = match read_res {
                Ok(0) => break,
                Ok(n) => n,
                Err(err) => {
                    let mapped = AppError::from_io_error(&err);
                    let _ = writer.abort().await;
                    return Err(mapped);
                }
            };

            if let Err(err) = writer.write_chunk(&buf[..bytes_read]).await {
                let _ = writer.abort().await;
                return Err(err);
            }

            self.update_progress(&handle.id, bytes_read as u64, writer.bytes_written())
                .await;
        }

        let total = writer.bytes_written();
        let final_path = writer.finish().await?;
        Ok((final_path, total))
    }

    /// Streams an `AsyncRead` local file source into a remote `UploadChunkSink` in strictly
    /// bounded 64 KiB chunks, honoring cooperative pause and cancellation.
    pub async fn stream_upload_with_controls<R, S>(
        &self,
        handle: &mut TransferExecutionHandle,
        mut reader: R,
        sink: &mut S,
    ) -> Result<u64, AppError>
    where
        R: AsyncRead + Unpin,
        S: UploadChunkSink,
    {
        let mut buf = vec![0u8; STREAM_CHUNK_SIZE];
        let mut total_written: u64 = 0;

        loop {
            while *handle.pause_rx.borrow() {
                tokio::select! {
                    biased;
                    () = handle.cancel.cancelled() => {
                        return Err(AppError::TransferCancelled);
                    }
                    changed = handle.pause_rx.changed() => {
                        if changed.is_err() {
                            break;
                        }
                    }
                }
            }

            let read_res = tokio::select! {
                biased;
                () = handle.cancel.cancelled() => {
                    return Err(AppError::TransferCancelled);
                }
                res = reader.read(&mut buf) => res,
            };

            let bytes_read = match read_res {
                Ok(0) => break,
                Ok(n) => n,
                Err(err) => return Err(AppError::from_io_error(&err)),
            };

            if handle.cancel.is_cancelled() {
                return Err(AppError::TransferCancelled);
            }

            sink.write_chunk(&buf[..bytes_read]).await?;

            total_written = total_written
                .checked_add(bytes_read as u64)
                .ok_or_else(|| AppError::Internal("transfer size overflow".to_string()))?;

            self.update_progress(&handle.id, bytes_read as u64, total_written)
                .await;
        }

        Ok(total_written)
    }

    fn collect_records(map: &HashMap<String, TransferSlot>) -> Vec<TransferRecord> {
        map.values().map(|slot| slot.record.clone()).collect()
    }

    async fn persist_history(&self, records: &[TransferRecord]) {
        if let Err(err) = self.store.save_history(records).await {
            warn!(error_code = %err.code(), "failed to persist transfer history");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[tokio::test]
    async fn wifi_pending_accept_and_reject_flow() {
        let dir = tempfile::tempdir().unwrap();
        let store = LocalStore::new(dir.path());
        let manager = TransferManager::new(store).await;

        let (pending, rx_accept, _handle) = manager
            .create_wifi_pending(
                "wifi-1".to_string(),
                "iPhone 15".to_string(),
                "holiday.mov",
                Some(1234),
            )
            .await
            .unwrap();
        assert_eq!(pending.status, TransferStatus::PendingApproval);

        let accepted = manager
            .respond_wifi_request(&pending.id, true)
            .await
            .unwrap();
        assert_eq!(accepted.status, TransferStatus::Queued);
        assert!(rx_accept.await.unwrap());

        let (rejected_req, rx_reject, handle2) = manager
            .create_wifi_pending(
                "wifi-2".to_string(),
                "iPhone 15".to_string(),
                "unwanted.zip",
                Some(999),
            )
            .await
            .unwrap();
        let rejected = manager
            .respond_wifi_request(&rejected_req.id, false)
            .await
            .unwrap();
        assert_eq!(rejected.status, TransferStatus::Cancelled);
        assert!(!rx_reject.await.unwrap());
        assert!(handle2.cancel.is_cancelled());
    }

    #[tokio::test]
    async fn streams_usb_transfer_with_pause_resume_and_completion() {
        let dir = tempfile::tempdir().unwrap();
        let store = LocalStore::new(dir.path());
        let manager = TransferManager::new(store.clone()).await;

        let payload_len = STREAM_CHUNK_SIZE * 2 + 512;
        let payload: Vec<u8> = (0..payload_len).map(|i| (i % 199) as u8).collect();
        let (record, mut handle) = manager
            .enqueue_usb_transfer(
                "usb-1".to_string(),
                "Test iPhone".to_string(),
                "sample.bin",
                Some(payload_len as u64),
            )
            .await
            .unwrap();

        let _permit = manager.acquire_slot(&handle.cancel).await.unwrap();
        manager
            .mark_active(&record.id, Some(payload_len as u64))
            .await
            .unwrap();

        let paused = manager.pause_transfer(&record.id).await.unwrap();
        assert_eq!(paused.status, TransferStatus::Paused);

        let manager_clone = manager.clone();
        let id_clone = record.id.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(40)).await;
            manager_clone.resume_transfer(&id_clone).await.unwrap();
        });

        let dest = dir.path().join("sample.bin");
        let writer = PartFileWriter::create(dest.clone(), Some(payload_len as u64))
            .await
            .unwrap();
        let (final_path, written) = manager
            .stream_with_controls(&mut handle, Cursor::new(payload.clone()), writer)
            .await
            .unwrap();
        manager
            .mark_completed(&record.id, final_path, written)
            .await;

        let final_rec = manager.get_transfer(&record.id).await.unwrap();
        assert_eq!(final_rec.status, TransferStatus::Completed);
        assert_eq!(final_rec.transferred_bytes, payload_len as u64);
        assert_eq!(std::fs::read(&dest).unwrap(), payload);

        // History persisted cleanly across manager reload.
        let reloaded = TransferManager::new(store).await;
        let list = reloaded.list_transfers().await;
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, record.id);
    }

    struct MemoryUploadSink {
        data: Vec<u8>,
        max_chunk_seen: usize,
        cancel_after_bytes: Option<(usize, CancellationToken)>,
    }

    impl UploadChunkSink for MemoryUploadSink {
        async fn write_chunk(&mut self, chunk: &[u8]) -> Result<(), AppError> {
            assert!(chunk.len() <= STREAM_CHUNK_SIZE);
            self.max_chunk_seen = self.max_chunk_seen.max(chunk.len());
            self.data.extend_from_slice(chunk);
            if let Some((threshold, token)) = &self.cancel_after_bytes {
                if self.data.len() >= *threshold {
                    token.cancel();
                }
            }
            Ok(())
        }
    }

    #[tokio::test]
    async fn streams_usb_upload_bounded_chunks_with_pause_and_cancel() {
        let dir = tempfile::tempdir().unwrap();
        let store = LocalStore::new(dir.path());
        let manager = TransferManager::new(store).await;

        let payload_len = STREAM_CHUNK_SIZE * 3 + 333;
        let payload: Vec<u8> = (0..payload_len).map(|i| (i % 233) as u8).collect();

        let (record, mut handle) = manager
            .enqueue_usb_upload_transfer(
                "usb:1".to_string(),
                "Test iPhone".to_string(),
                "report.pdf",
                Some(payload_len as u64),
            )
            .await
            .unwrap();
        assert_eq!(record.direction, TransferDirection::Send);

        let _permit = manager.acquire_slot(&handle.cancel).await.unwrap();
        manager
            .mark_active(&record.id, Some(payload_len as u64))
            .await
            .unwrap();
        manager.pause_transfer(&record.id).await.unwrap();

        let manager_clone = manager.clone();
        let id_clone = record.id.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(30)).await;
            manager_clone.resume_transfer(&id_clone).await.unwrap();
        });

        let mut sink = MemoryUploadSink {
            data: Vec::new(),
            max_chunk_seen: 0,
            cancel_after_bytes: None,
        };
        let written = manager
            .stream_upload_with_controls(&mut handle, Cursor::new(payload.clone()), &mut sink)
            .await
            .unwrap();
        assert_eq!(written, payload_len as u64);
        assert_eq!(sink.max_chunk_seen, STREAM_CHUNK_SIZE);
        assert_eq!(sink.data, payload);

        manager
            .mark_completed(&record.id, PathBuf::from("/Documents/report.pdf"), written)
            .await;
        let done = manager.get_transfer(&record.id).await.unwrap();
        assert_eq!(done.status, TransferStatus::Completed);
        assert_eq!(done.direction, TransferDirection::Send);

        // Verify cancellation mid-upload returns TransferCancelled cleanly.
        let (rec2, mut handle2) = manager
            .enqueue_usb_upload_transfer(
                "usb:1".to_string(),
                "Test iPhone".to_string(),
                "large.bin",
                Some(payload_len as u64),
            )
            .await
            .unwrap();
        manager
            .mark_active(&rec2.id, Some(payload_len as u64))
            .await
            .unwrap();
        let mut cancel_sink = MemoryUploadSink {
            data: Vec::new(),
            max_chunk_seen: 0,
            cancel_after_bytes: Some((STREAM_CHUNK_SIZE, handle2.cancel.clone())),
        };
        let res = manager
            .stream_upload_with_controls(&mut handle2, Cursor::new(payload), &mut cancel_sink)
            .await;
        assert_eq!(res, Err(AppError::TransferCancelled));
        assert_eq!(cancel_sink.data.len(), STREAM_CHUNK_SIZE);
    }

    #[tokio::test]
    async fn mark_completed_with_conversion_updates_metadata_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        let store = LocalStore::new(dir.path());
        let manager = TransferManager::new(store.clone()).await;

        let (record, _handle) = manager
            .enqueue_usb_transfer(
                "usb-1".to_string(),
                "Test iPhone".to_string(),
                "IMG_1001.HEIC",
                Some(1_000),
            )
            .await
            .unwrap();
        manager.mark_active(&record.id, Some(1_000)).await.unwrap();

        let jpg_dest = dir.path().join("IMG_1001.jpg");
        manager
            .mark_completed_with_conversion(
                &record.id,
                jpg_dest.clone(),
                Some("IMG_1001.jpg".to_string()),
                1_650,
                Some("HEIC".to_string()),
            )
            .await;

        let done = manager.get_transfer(&record.id).await.unwrap();
        assert_eq!(done.status, TransferStatus::Completed);
        assert_eq!(done.file_name, "IMG_1001.jpg");
        assert_eq!(done.dest_path.as_deref(), jpg_dest.to_str());
        assert_eq!(done.total_bytes, Some(1_650));
        assert_eq!(done.transferred_bytes, 1_650);
        assert_eq!(done.converted_from.as_deref(), Some("HEIC"));

        let reloaded = TransferManager::new(store).await;
        let persisted = reloaded.get_transfer(&record.id).await.unwrap();
        assert_eq!(persisted.converted_from.as_deref(), Some("HEIC"));
        assert_eq!(persisted.file_name, "IMG_1001.jpg");
    }
}
