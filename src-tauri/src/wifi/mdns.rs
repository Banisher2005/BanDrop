use crate::error::AppError;
use mdns_sd::{ServiceDaemon, ServiceInfo};
use std::net::IpAddr;
use tracing::{info, warn};

/// Bonjour/mDNS service type advertised on the local network (<= 15-char label per RFC 6763).
pub const MDNS_SERVICE_TYPE: &str = "_bandrop._tcp.local.";

/// Active mDNS advertisement handle that unregisters cleanly on stop.
pub struct MdnsAdvertiser {
    daemon: ServiceDaemon,
    fullname: String,
}

impl MdnsAdvertiser {
    /// Starts advertising BanDrop on `ip:port` over mDNS.
    pub fn start(ip: IpAddr, port: u16, instance_name: &str) -> Result<Self, AppError> {
        let daemon = ServiceDaemon::new()
            .map_err(|e| AppError::Internal(format!("failed to start mDNS daemon: {e}")))?;

        let host_name = format!("{ip}.local.");
        let ip_str = ip.to_string();
        let properties = [("version", "1"), ("path", "/")];

        let info = ServiceInfo::new(
            MDNS_SERVICE_TYPE,
            instance_name,
            &host_name,
            ip_str.as_str(),
            port,
            &properties[..],
        )
        .map_err(|e| AppError::Internal(format!("invalid mDNS service info: {e}")))?;

        let fullname = info.get_fullname().to_string();
        daemon
            .register(info)
            .map_err(|e| AppError::Internal(format!("failed to register mDNS service: {e}")))?;

        info!(
            port,
            service = MDNS_SERVICE_TYPE,
            "mDNS advertisement active"
        );
        Ok(Self { daemon, fullname })
    }

    #[must_use]
    pub fn fullname(&self) -> &str {
        &self.fullname
    }

    pub fn stop(self) {
        if let Err(err) = self.daemon.unregister(&self.fullname) {
            warn!("failed to unregister mDNS service: {err}");
        }
        if let Err(err) = self.daemon.shutdown() {
            warn!("failed to shut down mDNS daemon cleanly: {err}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mdns_service_type_is_bandrop_and_rfc6763_compliant() {
        assert_eq!(MDNS_SERVICE_TYPE, "_bandrop._tcp.local.");
        let service_label = MDNS_SERVICE_TYPE
            .split('.')
            .next()
            .unwrap()
            .trim_start_matches('_');
        assert!(service_label.len() <= 15);
    }
}
