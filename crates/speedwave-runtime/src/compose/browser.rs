use std::path::Path;

use crate::config::ResolvedIntegrationsConfig;
use crate::consts;
use crate::host_mcp_process::lock::{self, LockService};
use crate::secrets_tmpfs::layout::SecretFile;
use speedwave_secret_store::SecretStore;

use super::workers;

const BROWSER_SERVICE: &str = "browser";
const WORKER_BROWSER_URL: &str = "WORKER_BROWSER_URL";
const ENABLED_SERVICES: &str = "ENABLED_SERVICES";
const HUB_SERVICE: &str = "mcp-hub";

pub(super) fn wired_endpoint_port_in(
    data_dir: &Path,
    integrations: &ResolvedIntegrationsConfig,
) -> Option<u16> {
    if !integrations.browser {
        return None;
    }
    let lock = lock::read(
        &data_dir
            .join(speedwave_browser_protocol::BROWSER_SUBDIR)
            .join(consts::BROWSER_MCP_LOCK_FILE),
        LockService::BrowserMcp,
    )?;
    crate::host_mcp_process::probe::is_pid_alive(lock.pid).then_some(lock.port)
}

pub(super) fn apply_browser_wiring(yaml: &str, port: Option<u16>) -> anyhow::Result<String> {
    let Some(port) = port else {
        return Ok(yaml.to_string());
    };
    let mut doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(yaml)?;
    if doc
        .get("services")
        .and_then(|s| s.get(HUB_SERVICE))
        .is_none()
    {
        anyhow::bail!("compose has no 'mcp-hub' service to wire the browser endpoint into");
    }
    super::ensure_host_gateway_extra_host(&mut doc, HUB_SERVICE)?;
    super::inject_worker_env(
        &mut doc,
        WORKER_BROWSER_URL,
        &workers::worker_gateway_url(port),
    );
    for service in [HUB_SERVICE, "claude"] {
        let enabled = match workers::service_env_value(&doc, service, ENABLED_SERVICES) {
            Some(list) if !list.is_empty() => format!("{list},{BROWSER_SERVICE}"),
            _ => BROWSER_SERVICE.to_string(),
        };
        super::inject_env_into(&mut doc, service, ENABLED_SERVICES, &enabled);
    }
    Ok(serde_yaml_ng::to_string(&doc)?)
}

pub(super) fn hub_bearer_file(store: &SecretStore, project: &str) -> anyhow::Result<SecretFile> {
    Ok(SecretFile::new(
        workers::worker_bearer_file_name(BROWSER_SERVICE),
        browser_endpoint_bearer(store, project)?,
    ))
}

/// Verdict on the rendered `WORKER_BROWSER_URL`.
pub fn browser_url_state(compose_yaml: &str, live_port: Option<u16>) -> workers::RenderedUrlState {
    let doc: serde_yaml_ng::Value = match serde_yaml_ng::from_str(compose_yaml) {
        Ok(doc) => doc,
        Err(e) => {
            log::warn!("compose is not parsable ({e}); treating WORKER_BROWSER_URL as stale");
            return workers::RenderedUrlState::Stale;
        }
    };
    let rendered = workers::service_env_value(&doc, HUB_SERVICE, WORKER_BROWSER_URL);
    match (rendered, live_port) {
        (None, None) => workers::RenderedUrlState::Absent,
        (Some(url), Some(port)) if url == workers::worker_gateway_url(port) => {
            workers::RenderedUrlState::Current
        }
        _ => workers::RenderedUrlState::Stale,
    }
}

/// Hub bearer of the browser endpoint.
pub fn browser_endpoint_bearer(store: &SecretStore, project: &str) -> anyhow::Result<String> {
    workers::derived_worker_bearer(store, project, BROWSER_SERVICE)
}

pub(super) fn unserved_warning(project: &str) -> String {
    format!(
        "the browser integration of '{project}' needs Speedwave Desktop open, and Desktop is \
         not running it; the browser stays unavailable to the agent until Desktop runs it"
    )
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test-only module: unwraps assert setup succeeded"
)]
mod tests {
    use super::*;
    use crate::host_mcp_process::lock::LockFile;

    const HUB_AND_CLAUDE: &str = "services:\n  mcp-hub:\n    environment:\n      - ENABLED_SERVICES=slack,os\n  claude:\n    environment:\n      - ENABLED_SERVICES=slack,os\n";

    fn enabled() -> ResolvedIntegrationsConfig {
        ResolvedIntegrationsConfig {
            browser: true,
            ..Default::default()
        }
    }

    fn write_lock(data_dir: &Path, pid: u32, port: u16) {
        lock::write(
            &data_dir
                .join(speedwave_browser_protocol::BROWSER_SUBDIR)
                .join(consts::BROWSER_MCP_LOCK_FILE),
            &LockFile::new(LockService::BrowserMcp, pid, port, String::new()),
        )
        .unwrap();
    }

    fn env(yaml: &str, service: &str, name: &str) -> Option<String> {
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(yaml).unwrap();
        workers::service_env_value(&doc, service, name)
    }

    #[test]
    fn a_live_lock_of_an_enabled_integration_gives_its_port() {
        let tmp = tempfile::tempdir().unwrap();
        write_lock(tmp.path(), std::process::id(), 45678);
        assert_eq!(wired_endpoint_port_in(tmp.path(), &enabled()), Some(45678));
    }

    #[test]
    fn a_disabled_integration_is_not_wired_even_with_a_live_lock() {
        let tmp = tempfile::tempdir().unwrap();
        write_lock(tmp.path(), std::process::id(), 45678);
        assert_eq!(
            wired_endpoint_port_in(tmp.path(), &ResolvedIntegrationsConfig::default()),
            None
        );
    }

    #[test]
    fn a_missing_dead_or_foreign_lock_is_not_wired() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(wired_endpoint_port_in(tmp.path(), &enabled()), None);

        write_lock(tmp.path(), 999_999_999, 45678);
        assert_eq!(wired_endpoint_port_in(tmp.path(), &enabled()), None);

        lock::write(
            &tmp.path()
                .join(speedwave_browser_protocol::BROWSER_SUBDIR)
                .join(consts::BROWSER_MCP_LOCK_FILE),
            &LockFile::new(LockService::McpOs, std::process::id(), 45678, "t".into()),
        )
        .unwrap();
        assert_eq!(wired_endpoint_port_in(tmp.path(), &enabled()), None);
    }

    #[test]
    fn no_port_leaves_the_compose_unchanged() {
        assert_eq!(
            apply_browser_wiring(HUB_AND_CLAUDE, None).unwrap(),
            HUB_AND_CLAUDE
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn wiring_adds_the_url_the_gateway_host_and_the_service_id() {
        let _direct = super::super::pin_direct_addressing(consts::LIMA_VZ_HOST_IP);
        let yaml = apply_browser_wiring(HUB_AND_CLAUDE, Some(45678)).unwrap();
        assert_eq!(
            env(&yaml, HUB_SERVICE, WORKER_BROWSER_URL).as_deref(),
            Some("http://host.docker.internal:45678")
        );
        assert_eq!(env(&yaml, "claude", WORKER_BROWSER_URL), None);
        for service in [HUB_SERVICE, "claude"] {
            assert_eq!(
                env(&yaml, service, ENABLED_SERVICES).as_deref(),
                Some("slack,os,browser")
            );
        }
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();
        let hosts = doc["services"][HUB_SERVICE]["extra_hosts"]
            .as_sequence()
            .unwrap();
        assert_eq!(
            hosts[0].as_str(),
            Some(format!("{}:{}", consts::HOST_GATEWAY_ALIAS, consts::LIMA_VZ_HOST_IP).as_str())
        );
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn the_url_uses_the_container_facing_port_under_mirrored_addressing() {
        let _mirrored = super::super::pin_mirrored_addressing();
        let yaml = apply_browser_wiring(HUB_AND_CLAUDE, Some(45678)).unwrap();
        let relay = super::super::container_facing_port(45678);
        assert_ne!(relay, 45678);
        assert_eq!(
            env(&yaml, HUB_SERVICE, WORKER_BROWSER_URL),
            Some(format!("http://host.docker.internal:{relay}"))
        );
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn an_empty_service_list_becomes_the_browser_alone() {
        let yaml = "services:\n  mcp-hub:\n    environment:\n      - ENABLED_SERVICES=\n  claude:\n    environment: []\n";
        let wired = apply_browser_wiring(yaml, Some(45678)).unwrap();
        for service in [HUB_SERVICE, "claude"] {
            assert_eq!(
                env(&wired, service, ENABLED_SERVICES).as_deref(),
                Some("browser")
            );
        }
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn the_browser_url_state_matches_exactly() {
        use workers::RenderedUrlState::{Absent, Current, Stale};
        let wired = apply_browser_wiring(HUB_AND_CLAUDE, Some(50555)).unwrap();
        assert_eq!(browser_url_state(&wired, Some(50555)), Current);
        assert_eq!(browser_url_state(&wired, Some(5055)), Stale);
        assert_eq!(browser_url_state(&wired, None), Stale);
        assert_eq!(browser_url_state(HUB_AND_CLAUDE, Some(50555)), Stale);
        assert_eq!(browser_url_state(HUB_AND_CLAUDE, None), Absent);
        assert_eq!(browser_url_state("services: [unclosed", None), Stale);
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn wiring_without_a_hub_is_an_error() {
        assert!(apply_browser_wiring("services:\n  claude: {}\n", Some(45678)).is_err());
    }

    #[test]
    fn the_hub_bearer_is_the_derived_project_token() {
        let tmp = tempfile::tempdir().unwrap();
        let store = SecretStore::open(tmp.path()).unwrap();
        let file = hub_bearer_file(&store, "proj").unwrap();
        let expected = store.derive_token("bearer", "proj", "browser").unwrap();
        assert_eq!(file.name, "browser-auth-token");
        assert_eq!(file.content, expected.as_bytes());
        let other = hub_bearer_file(&store, "other").unwrap();
        assert_ne!(other.content, file.content);
        assert_eq!(
            browser_endpoint_bearer(&store, "proj").unwrap().as_bytes(),
            file.content
        );
    }

    #[test]
    fn the_unserved_warning_names_the_project_and_asks_for_desktop() {
        let warning = unserved_warning("acme");
        assert!(warning.contains("'acme'"));
        assert!(warning.contains("needs Speedwave Desktop open"));
    }
}
