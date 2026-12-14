use serde::{Deserialize, Serialize};
use std::io::ErrorKind;
use thiserror::Error;

/// Help URL surfaced when Windows lacks a compatible WinUSB / Apple USB driver.
pub const USB_DRIVER_HELP_URL: &str = "https://zadig.akeo.ie/";

/// Domain error type for PhoneBridge backend operations.
///
/// Display messages are intentionally free of full local filesystem paths and
/// personal data so logs and UI banners remain privacy-safe by default.
#[derive(Debug, Clone, Error, PartialEq, Eq)]
pub enum AppError {
    #[error("iPhone is locked. Unlock the device and try again.")]
    DeviceLocked,

    #[error("Trust has not been granted. Tap 'Trust This Computer' on your iPhone.")]
    TrustNotGranted,

    #[error("USB cable disconnected during operation.")]
    CableDisconnected,

    #[error("USB driver required. Install WinUSB (Zadig) or an Apple USB driver, or use Wi-Fi transfer.")]
    UsbDriverRequired { help_url: String },

    #[error("Wi-Fi server port may be blocked by Windows Firewall on the current network.")]
    WifiFirewallBlocked,

    #[error("Requested path is outside permitted iPhone or destination scopes.")]
    UnsupportedPath,

    #[error("Destination disk is full. Free up space and retry.")]
    DiskFull,

    #[error("Invalid or missing Wi-Fi session token.")]
    Unauthorized,

    #[error("Incoming transfer request was rejected by the user.")]
    TransferRejected,

    #[error("Transfer was cancelled.")]
    TransferCancelled,

    #[error("Invalid transfer state transition from {from} to {to}.")]
    InvalidStateTransition { from: String, to: String },

    #[error("I/O operation failed: {0}")]
    Io(String),

    #[error("Internal error: {0}")]
    Internal(String),
}

impl AppError {
    /// Constructs the distinct driver-required error with the standard help link.
    #[must_use]
    pub fn usb_driver_required() -> Self {
        Self::UsbDriverRequired {
            help_url: USB_DRIVER_HELP_URL.to_string(),
        }
    }

    /// Maps a `std::io::Error` into a privacy-safe `AppError`, recognizing disk-full conditions.
    #[must_use]
    pub fn from_io_error(err: &std::io::Error) -> Self {
        // Windows ERROR_HANDLE_DISK_FULL (39), ERROR_DISK_FULL (112), POSIX ENOSPC (28).
        if matches!(err.raw_os_error(), Some(39 | 112 | 28))
            || matches!(err.kind(), ErrorKind::StorageFull | ErrorKind::WriteZero)
        {
            return Self::DiskFull;
        }

        Self::Io(err.kind().to_string())
    }

    /// Machine-readable error code for the frontend UI.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::DeviceLocked => "DEVICE_LOCKED",
            Self::TrustNotGranted => "TRUST_NOT_GRANTED",
            Self::CableDisconnected => "CABLE_DISCONNECTED",
            Self::UsbDriverRequired { .. } => "USB_DRIVER_REQUIRED",
            Self::WifiFirewallBlocked => "WIFI_FIREWALL_BLOCKED",
            Self::UnsupportedPath => "UNSUPPORTED_PATH",
            Self::DiskFull => "DISK_FULL",
            Self::Unauthorized => "UNAUTHORIZED",
            Self::TransferRejected => "TRANSFER_REJECTED",
            Self::TransferCancelled => "TRANSFER_CANCELLED",
            Self::InvalidStateTransition { .. } => "INVALID_STATE_TRANSITION",
            Self::Io(_) => "IO_ERROR",
            Self::Internal(_) => "INTERNAL_ERROR",
        }
    }

    /// Optional documentation/driver link for actionable errors.
    #[must_use]
    pub fn help_url(&self) -> Option<&str> {
        match self {
            Self::UsbDriverRequired { help_url } => Some(help_url.as_str()),
            _ => None,
        }
    }

    #[must_use]
    pub fn is_recoverable(&self) -> bool {
        !matches!(
            self,
            Self::Internal(_) | Self::InvalidStateTransition { .. }
        )
    }
}

/// Serializable error payload sent across Tauri IPC.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UiError {
    pub code: String,
    pub message: String,
    pub help_url: Option<String>,
    pub recoverable: bool,
}

impl From<&AppError> for UiError {
    fn from(err: &AppError) -> Self {
        Self {
            code: err.code().to_string(),
            message: err.to_string(),
            help_url: err.help_url().map(str::to_string),
            recoverable: err.is_recoverable(),
        }
    }
}

impl From<AppError> for UiError {
    fn from(err: AppError) -> Self {
        Self::from(&err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_windows_disk_full_os_errors() {
        let err_112 = std::io::Error::from_raw_os_error(112);
        assert_eq!(AppError::from_io_error(&err_112), AppError::DiskFull);

        let err_39 = std::io::Error::from_raw_os_error(39);
        assert_eq!(AppError::from_io_error(&err_39), AppError::DiskFull);
    }

    #[test]
    fn usb_driver_required_exposes_distinct_code_and_help_url() {
        let err = AppError::usb_driver_required();
        let ui = UiError::from(&err);
        assert_eq!(ui.code, "USB_DRIVER_REQUIRED");
        assert_eq!(ui.help_url.as_deref(), Some(USB_DRIVER_HELP_URL));
        assert!(ui.recoverable);
    }
}
