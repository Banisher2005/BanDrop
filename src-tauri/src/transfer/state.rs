use crate::error::{AppError, UiError};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

/// Transport used to move a file from iPhone to PC.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum TransferTransport {
    Usb,
    Wifi,
}

/// Lifecycle states for a unified transfer item.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum TransferStatus {
    PendingApproval,
    Queued,
    Active,
    Paused,
    Completed,
    Cancelled,
    Failed,
}

impl TransferStatus {
    #[must_use]
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Cancelled | Self::Failed)
    }

    #[must_use]
    pub fn can_transition_to(self, next: Self) -> bool {
        if self == next {
            return true;
        }
        match self {
            Self::PendingApproval => {
                matches!(next, Self::Queued | Self::Cancelled | Self::Failed)
            }
            Self::Queued => matches!(
                next,
                Self::Active | Self::Paused | Self::Cancelled | Self::Failed
            ),
            Self::Active => matches!(
                next,
                Self::Paused | Self::Completed | Self::Cancelled | Self::Failed
            ),
            Self::Paused => matches!(
                next,
                Self::Active | Self::Queued | Self::Cancelled | Self::Failed
            ),
            Self::Completed | Self::Cancelled | Self::Failed => false,
        }
    }
}

impl fmt::Display for TransferStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self {
            Self::PendingApproval => "PendingApproval",
            Self::Queued => "Queued",
            Self::Active => "Active",
            Self::Paused => "Paused",
            Self::Completed => "Completed",
            Self::Cancelled => "Cancelled",
            Self::Failed => "Failed",
        };
        f.write_str(label)
    }
}

/// Transfer item exposed to the UI and persisted in history when terminal.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TransferRecord {
    pub id: String,
    pub transport: TransferTransport,
    pub device_id: String,
    pub device_name: String,
    pub file_name: String,
    pub dest_path: Option<String>,
    pub total_bytes: Option<u64>,
    pub transferred_bytes: u64,
    pub speed_bytes_per_sec: u64,
    pub status: TransferStatus,
    pub error: Option<UiError>,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

impl TransferRecord {
    #[must_use]
    pub fn new(
        id: String,
        transport: TransferTransport,
        device_id: String,
        device_name: String,
        file_name: String,
        total_bytes: Option<u64>,
        initial_status: TransferStatus,
    ) -> Self {
        let now = now_unix_ms();
        Self {
            id,
            transport,
            device_id,
            device_name,
            file_name,
            dest_path: None,
            total_bytes,
            transferred_bytes: 0,
            speed_bytes_per_sec: 0,
            status: initial_status,
            error: None,
            created_at_ms: now,
            updated_at_ms: now,
        }
    }

    pub fn transition_to(
        &mut self,
        next: TransferStatus,
        error: Option<UiError>,
    ) -> Result<(), AppError> {
        if !self.status.can_transition_to(next) {
            return Err(AppError::InvalidStateTransition {
                from: self.status.to_string(),
                to: next.to_string(),
            });
        }
        self.status = next;
        self.error = error;
        if next.is_terminal() || next == TransferStatus::Paused {
            self.speed_bytes_per_sec = 0;
        }
        self.updated_at_ms = now_unix_ms();
        Ok(())
    }
}

#[must_use]
pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_valid_and_invalid_state_transitions() {
        let mut rec = TransferRecord::new(
            "tx-1".to_string(),
            TransferTransport::Wifi,
            "wifi-client".to_string(),
            "iPhone Safari".to_string(),
            "video.mp4".to_string(),
            Some(500),
            TransferStatus::PendingApproval,
        );

        // Cannot jump directly from PendingApproval to Completed.
        assert!(matches!(
            rec.transition_to(TransferStatus::Completed, None),
            Err(AppError::InvalidStateTransition { .. })
        ));

        rec.transition_to(TransferStatus::Queued, None).unwrap();
        rec.transition_to(TransferStatus::Active, None).unwrap();
        rec.speed_bytes_per_sec = 4_000_000;
        rec.transition_to(TransferStatus::Paused, None).unwrap();
        assert_eq!(rec.speed_bytes_per_sec, 0);

        rec.transition_to(TransferStatus::Active, None).unwrap();
        rec.transition_to(TransferStatus::Completed, None).unwrap();
        assert!(rec.status.is_terminal());

        // Terminal states cannot transition further.
        assert!(matches!(
            rec.transition_to(TransferStatus::Active, None),
            Err(AppError::InvalidStateTransition { .. })
        ));
    }
}
