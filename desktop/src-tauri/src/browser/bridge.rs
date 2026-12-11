use std::sync::Arc;

use serde_json::json;
use speedwave_browser_protocol::{BRIDGE_AUTH_HEADER, BRIDGE_NAME, MAX_FRAME_TO_DESKTOP};

use super::channel::Channel;
use crate::bridges::host_bridge::{
    AuthScheme, ConnectionHandler, HostBridge, HostBridgeConfig, LockBodyContext, OriginPolicy,
};

pub(super) fn start(channel: Arc<Channel>) -> anyhow::Result<HostBridge> {
    let mut bridge = HostBridge::new(bridge_config()?)?;
    let handler: ConnectionHandler =
        Arc::new(move |ws, _ctx| Box::pin(super::connection::serve(ws, Arc::clone(&channel))));
    bridge.start_endpoint(handler)?;
    Ok(bridge)
}

fn bridge_config() -> anyhow::Result<HostBridgeConfig> {
    HostBridgeConfig::builder(BRIDGE_NAME)
        .endpoint(AuthScheme::Header(BRIDGE_AUTH_HEADER))
        .origin_policy(OriginPolicy::RejectIfPresent)
        .host_only(true)
        .max_frame_bytes(Some(MAX_FRAME_TO_DESKTOP))
        .lock_body(|ctx: LockBodyContext<'_>| {
            json!({
                "addr": ctx.addr.to_string(),
                "port": ctx.port,
                "token": ctx.auth_token,
            })
        })
        .build()
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
mod tests {
    use super::*;
    use crate::bridges::ide_bridge::IDE_BRIDGE_AUTH_HEADER;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

    #[test]
    fn the_config_is_a_host_only_header_bridge_that_rejects_any_origin() {
        let config = bridge_config().unwrap();
        assert_eq!(config.name, "browser");
        assert!(config.host_only);
        assert!(!config.container_facing_lock);
        assert!(matches!(
            config.mode,
            crate::bridges::host_bridge::ConnectionMode::Endpoint
        ));
        assert!(matches!(config.auth, Some(AuthScheme::Header(h)) if h == BRIDGE_AUTH_HEADER));
        assert_ne!(BRIDGE_AUTH_HEADER, IDE_BRIDGE_AUTH_HEADER);
        assert!(matches!(
            config.origin_policy,
            OriginPolicy::RejectIfPresent
        ));
        assert_eq!(config.max_frame_bytes, Some(MAX_FRAME_TO_DESKTOP));
    }

    #[test]
    fn the_lock_body_is_exactly_addr_port_and_token() {
        let config = bridge_config().unwrap();
        let body = (config.lock_body)(LockBodyContext {
            addr: IpAddr::V6(Ipv6Addr::LOCALHOST),
            port: 4711,
            auth_token: "tok",
        });
        assert_eq!(body, json!({"addr": "::1", "port": 4711, "token": "tok"}));
        let body = (config.lock_body)(LockBodyContext {
            addr: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: 1,
            auth_token: "t",
        });
        assert_eq!(body["addr"], "127.0.0.1");
    }

    #[test]
    fn every_instance_has_its_own_token_and_port_on_loopback() {
        let first = HostBridge::new(bridge_config().unwrap()).unwrap();
        let second = HostBridge::new(bridge_config().unwrap()).unwrap();
        assert_ne!(first.auth_token(), second.auth_token());
        assert_ne!(first.port(), second.port());
        for bridge in [&first, &second] {
            assert!(uuid::Uuid::parse_str(&bridge.auth_token()).is_ok());
            assert!(bridge.local_addr().ip().is_loopback());
            assert!(bridge.bind_mode().is_some());
            let lock_dir = bridge.lock_file_path();
            let dir_name = lock_dir.parent().unwrap().file_name().unwrap();
            assert_eq!(dir_name, speedwave_browser_protocol::BRIDGE_LOCK_SUBDIR);
        }
    }
}
