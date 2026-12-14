use crate::error::AppError;
use idevice::afc::errors::AfcError;
use idevice::IdeviceError;
use rusbmux::error::RusbmuxError;

/// Maps an `idevice` error into a distinct, user-actionable `AppError`.
#[must_use]
pub fn map_idevice_error(err: &IdeviceError) -> AppError {
    match err {
        IdeviceError::DeviceLocked | IdeviceError::PasswordProtected => AppError::DeviceLocked,
        IdeviceError::UserDeniedPairing
        | IdeviceError::PairingDialogResponsePending
        | IdeviceError::InvalidHostID
        | IdeviceError::NotFound => AppError::TrustNotGranted,
        IdeviceError::DeviceNotFound | IdeviceError::NoEstablishedConnection => {
            AppError::CableDisconnected
        }
        IdeviceError::Socket(io_err) => {
            use std::io::ErrorKind;
            if matches!(
                io_err.kind(),
                ErrorKind::BrokenPipe
                    | ErrorKind::ConnectionReset
                    | ErrorKind::ConnectionAborted
                    | ErrorKind::UnexpectedEof
                    | ErrorKind::NotConnected
            ) {
                AppError::CableDisconnected
            } else {
                AppError::from_io_error(io_err)
            }
        }
        IdeviceError::Afc(afc_err) => map_afc_error(afc_err),
        IdeviceError::ServiceNotFound => AppError::UnsupportedPath,
        other => AppError::Io(other.to_string()),
    }
}

/// Maps an AFC protocol error into a domain error.
#[must_use]
pub fn map_afc_error(err: &AfcError) -> AppError {
    match err {
        AfcError::NoSpaceLeft => AppError::DiskFull,
        AfcError::PermDenied | AfcError::ObjectNotFound | AfcError::InvalidArg => {
            AppError::UnsupportedPath
        }
        AfcError::ServiceNotConnected | AfcError::MuxError => AppError::CableDisconnected,
        other => AppError::Io(other.to_string()),
    }
}

/// Maps a `rusbmux` error, surfacing a distinct `UsbDriverRequired` state when
/// Windows lacks a WinUSB / compatible USB interface driver.
#[must_use]
pub fn map_rusbmux_error(err: &RusbmuxError) -> AppError {
    match err {
        RusbmuxError::USB(_)
        | RusbmuxError::UsbmuxInterfaceNotFound
        | RusbmuxError::BulkInEndpointNotFound
        | RusbmuxError::BulkOutEndpointNotFound => AppError::usb_driver_required(),
        RusbmuxError::Idevice(inner) => map_idevice_error(inner),
        RusbmuxError::DeviceNotFound(_) => AppError::CableDisconnected,
        RusbmuxError::IO(io_err) => AppError::from_io_error(io_err),
        other => AppError::Io(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::USB_DRIVER_HELP_URL;

    #[test]
    fn maps_lockdown_and_afc_errors_distinctly() {
        assert_eq!(
            map_idevice_error(&IdeviceError::DeviceLocked),
            AppError::DeviceLocked
        );
        assert_eq!(
            map_idevice_error(&IdeviceError::UserDeniedPairing),
            AppError::TrustNotGranted
        );
        assert_eq!(
            map_idevice_error(&IdeviceError::DeviceNotFound),
            AppError::CableDisconnected
        );
        assert_eq!(
            map_idevice_error(&IdeviceError::Afc(AfcError::NoSpaceLeft)),
            AppError::DiskFull
        );
        assert_eq!(
            map_idevice_error(&IdeviceError::Afc(AfcError::PermDenied)),
            AppError::UnsupportedPath
        );
    }

    #[test]
    fn maps_rusbmux_driver_errors_to_distinct_driver_required() {
        let mapped = map_rusbmux_error(&RusbmuxError::UsbmuxInterfaceNotFound);
        assert_eq!(
            mapped,
            AppError::UsbDriverRequired {
                help_url: USB_DRIVER_HELP_URL.to_string()
            }
        );
    }
}
