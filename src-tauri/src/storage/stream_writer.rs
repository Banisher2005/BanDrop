use crate::error::AppError;
use crate::security::path_guard::part_path_for;
use std::path::{Path, PathBuf};
use tokio::fs::{self, File, OpenOptions};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

/// Fixed 64 KiB buffer size used by all USB and Wi-Fi file streams.
pub const STREAM_CHUNK_SIZE: usize = 64 * 1024;

/// Writes incoming file chunks to a `.part` temporary file and atomically renames
/// to the final destination path only upon successful completion.
pub struct PartFileWriter {
    part_path: PathBuf,
    final_path: PathBuf,
    file: Option<File>,
    bytes_written: u64,
    expected_size: Option<u64>,
    completed: bool,
}

impl PartFileWriter {
    /// Opens a new temporary `.part` file alongside `final_path`.
    ///
    /// Uses `create_new(true)` so concurrent transfers never clobber an active `.part` file.
    pub async fn create(final_path: PathBuf, expected_size: Option<u64>) -> Result<Self, AppError> {
        let Some(parent) = final_path.parent() else {
            return Err(AppError::UnsupportedPath);
        };
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .await
                .map_err(|e| AppError::from_io_error(&e))?;
        }

        let part_path = part_path_for(&final_path);
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&part_path)
            .await
            .map_err(|e| AppError::from_io_error(&e))?;

        Ok(Self {
            part_path,
            final_path,
            file: Some(file),
            bytes_written: 0,
            expected_size,
            completed: false,
        })
    }

    #[must_use]
    pub fn part_path(&self) -> &Path {
        &self.part_path
    }

    #[must_use]
    pub fn final_path(&self) -> &Path {
        &self.final_path
    }

    #[must_use]
    pub fn bytes_written(&self) -> u64 {
        self.bytes_written
    }

    /// Writes a single bounded chunk (`<= STREAM_CHUNK_SIZE`) to the `.part` file.
    pub async fn write_chunk(&mut self, chunk: &[u8]) -> Result<(), AppError> {
        if chunk.len() > STREAM_CHUNK_SIZE {
            return Err(AppError::Internal(format!(
                "chunk size {} exceeds {STREAM_CHUNK_SIZE}-byte bound",
                chunk.len()
            )));
        }
        if chunk.is_empty() {
            return Ok(());
        }

        let next_total = self
            .bytes_written
            .checked_add(chunk.len() as u64)
            .ok_or_else(|| AppError::Internal("transfer size overflow".to_string()))?;

        if let Some(expected) = self.expected_size {
            if next_total > expected {
                return Err(AppError::Io(
                    "incoming stream exceeded declared file size".to_string(),
                ));
            }
        }

        let file = self
            .file
            .as_mut()
            .ok_or_else(|| AppError::Internal("writer already closed".to_string()))?;

        file.write_all(chunk)
            .await
            .map_err(|e| AppError::from_io_error(&e))?;

        self.bytes_written = next_total;
        Ok(())
    }

    /// Flushes, syncs, closes the `.part` handle, and renames it to `final_path`.
    pub async fn finish(mut self) -> Result<PathBuf, AppError> {
        if let Some(expected) = self.expected_size {
            if self.bytes_written != expected {
                let _ = self.cleanup_inner().await;
                return Err(AppError::Io(format!(
                    "incomplete stream: expected {expected} bytes, got {}",
                    self.bytes_written
                )));
            }
        }

        if let Some(mut file) = self.file.take() {
            if let Err(err) = file.flush().await {
                drop(file);
                let _ = fs::remove_file(&self.part_path).await;
                return Err(AppError::from_io_error(&err));
            }
            if let Err(err) = file.sync_all().await {
                drop(file);
                let _ = fs::remove_file(&self.part_path).await;
                return Err(AppError::from_io_error(&err));
            }
            drop(file);
        }

        if let Err(err) = fs::rename(&self.part_path, &self.final_path).await {
            let _ = fs::remove_file(&self.part_path).await;
            return Err(AppError::from_io_error(&err));
        }

        self.completed = true;
        Ok(self.final_path.clone())
    }

    /// Aborts the write and deletes the partial `.part` file.
    pub async fn abort(mut self) -> Result<(), AppError> {
        self.cleanup_inner().await
    }

    async fn cleanup_inner(&mut self) -> Result<(), AppError> {
        self.file.take();
        if self.part_path.exists() {
            fs::remove_file(&self.part_path)
                .await
                .map_err(|e| AppError::from_io_error(&e))?;
        }
        self.completed = true;
        Ok(())
    }
}

impl Drop for PartFileWriter {
    fn drop(&mut self) {
        if !self.completed {
            self.file.take();
            let _ = std::fs::remove_file(&self.part_path);
        }
    }
}

/// Copies an async byte stream into `writer` using a single 64 KiB buffer.
///
/// Honors `cancel` between/during reads and cleans up the `.part` file on error or cancellation.
pub async fn stream_copy_bounded<R, F>(
    mut reader: R,
    writer: PartFileWriter,
    cancel: &CancellationToken,
    mut on_chunk: F,
) -> Result<(PathBuf, u64), AppError>
where
    R: AsyncRead + Unpin,
    F: FnMut(u64, u64),
{
    let mut writer = writer;
    let mut buf = vec![0u8; STREAM_CHUNK_SIZE];

    loop {
        let read_res = tokio::select! {
            biased;
            () = cancel.cancelled() => {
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

        on_chunk(bytes_read as u64, writer.bytes_written());
    }

    let total = writer.bytes_written();
    let final_path = writer.finish().await?;
    Ok((final_path, total))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::pin::Pin;
    use std::task::{Context, Poll};

    struct SlowChunksReader {
        remaining: usize,
        chunk_len: usize,
    }

    impl AsyncRead for SlowChunksReader {
        fn poll_read(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> Poll<std::io::Result<()>> {
            if self.remaining == 0 {
                return Poll::Ready(Ok(()));
            }
            let to_copy = self.remaining.min(self.chunk_len).min(buf.remaining());
            let data = vec![0xABu8; to_copy];
            buf.put_slice(&data);
            self.remaining -= to_copy;
            cx.waker().wake_by_ref();
            Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn streams_multi_chunk_file_via_part_and_renames_atomically() {
        let dir = tempfile::tempdir().unwrap();
        let final_path = dir.path().join("archive.bin");
        let payload_len = STREAM_CHUNK_SIZE * 3 + 1234;
        let payload: Vec<u8> = (0..payload_len).map(|i| (i % 251) as u8).collect();

        let writer = PartFileWriter::create(final_path.clone(), Some(payload_len as u64))
            .await
            .unwrap();
        let part_path = writer.part_path().to_path_buf();
        assert!(part_path.exists());
        assert!(!final_path.exists());

        let cancel = CancellationToken::new();
        let mut progress_updates = Vec::new();
        let (written_path, total) = stream_copy_bounded(
            Cursor::new(payload.clone()),
            writer,
            &cancel,
            |delta, cumulative| {
                assert!(delta <= STREAM_CHUNK_SIZE as u64);
                progress_updates.push(cumulative);
            },
        )
        .await
        .unwrap();

        assert_eq!(written_path, final_path);
        assert_eq!(total, payload_len as u64);
        assert!(!part_path.exists());
        assert!(final_path.exists());
        assert_eq!(std::fs::read(&final_path).unwrap(), payload);
        assert_eq!(progress_updates.last().copied(), Some(payload_len as u64));
    }

    #[tokio::test]
    async fn cleans_up_part_file_on_cancellation() {
        let dir = tempfile::tempdir().unwrap();
        let final_path = dir.path().join("cancelled.bin");
        let writer = PartFileWriter::create(final_path.clone(), None)
            .await
            .unwrap();
        let part_path = writer.part_path().to_path_buf();

        let cancel = CancellationToken::new();
        let reader = SlowChunksReader {
            remaining: STREAM_CHUNK_SIZE * 10,
            chunk_len: 16 * 1024,
        };

        let result = stream_copy_bounded(reader, writer, &cancel, |_delta, cumulative| {
            if cumulative >= 32 * 1024 {
                cancel.cancel();
            }
        })
        .await;

        assert_eq!(result, Err(AppError::TransferCancelled));
        assert!(!part_path.exists());
        assert!(!final_path.exists());
    }

    #[tokio::test]
    async fn rejects_oversized_direct_chunk_and_cleans_up_on_size_mismatch() {
        let dir = tempfile::tempdir().unwrap();
        let final_path = dir.path().join("bad.bin");
        let mut writer = PartFileWriter::create(final_path.clone(), Some(100))
            .await
            .unwrap();
        let part_path = writer.part_path().to_path_buf();

        let oversized = vec![0u8; STREAM_CHUNK_SIZE + 1];
        assert!(matches!(
            writer.write_chunk(&oversized).await,
            Err(AppError::Internal(_))
        ));

        writer.write_chunk(b"short").await.unwrap();
        let finish_res = writer.finish().await;
        assert!(matches!(finish_res, Err(AppError::Io(_))));
        assert!(!part_path.exists());
        assert!(!final_path.exists());
    }
}
