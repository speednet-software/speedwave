mod bridge;
mod channel;
mod connection;
mod endpoint;
mod journal;
mod native_host;
mod pairing;
#[cfg(windows)]
mod registry;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use serde::Serialize;
use speedwave_browser_journal::{Event, RevokedBy};
use speedwave_browser_protocol::{PairingId, SessionCloseReason};
use speedwave_runtime::api::config::{self, SpeedwaveUserConfig};
use speedwave_runtime::api::consts;
use speedwave_secret_store::SecretStore;

use crate::bridges::host_bridge::{constant_time_eq, BindMode, HostBridge};
use channel::{pairing_view, Channel, InstallSecret, PairingView, PairingWindowView, SessionView};
use endpoint::{Authorize, Endpoint};
use journal::Journal;
use pairing::PairingStore;

const CODE_DIGITS: usize = 6;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(crate) struct BrowserStatus {
    running: bool,
    enabled: bool,
    bridge_mode: Option<&'static str>,
    pairing: PairingWindowView,
    pairings: Vec<PairingView>,
    connected: bool,
    session: Option<SessionView>,
}

struct BrowserService {
    channel: Arc<Channel>,
    bridge: HostBridge,
    endpoint: Endpoint,
    bridge_mode: Option<BindMode>,
}

impl Drop for BrowserService {
    fn drop(&mut self) {
        self.channel.shutdown();
        if let Err(e) = self.bridge.stop() {
            log::warn!("browser bridge stop failed: {e}");
        }
    }
}

static SERVICE: Mutex<Option<BrowserService>> = Mutex::new(None);

pub(crate) fn sync_with_active_project() {
    let cfg = config::load_user_config().ok();
    let active = cfg.as_ref().and_then(|c| c.active_project.clone());
    let wanted = cfg
        .as_ref()
        .zip(active.as_deref())
        .filter(|(c, project)| browser_enabled(c, project))
        .map(|(_, project)| project.to_string());
    let unregister = wanted.is_none()
        && cfg
            .as_ref()
            .is_some_and(|c| !c.projects.iter().any(|p| browser_enabled(c, &p.name)));
    let mut guard = service();
    match (wanted, guard.as_ref()) {
        (Some(project), None) => match BrowserService::start(consts::data_dir(), project) {
            Ok(started) => *guard = Some(started),
            Err(e) => log::error!("browser integration failed to start: {e:#}"),
        },
        (Some(project), Some(running)) => running
            .channel
            .set_project(Some(project), SessionCloseReason::ProjectChanged),
        (None, Some(running)) => {
            let reason = if running.channel.project() == active {
                SessionCloseReason::IntegrationDisabled
            } else {
                SessionCloseReason::ProjectChanged
            };
            running.channel.set_project(None, reason);
            *guard = None;
            log::info!("browser integration stopped");
        }
        (None, None) => {}
    }
    if unregister {
        native_host::unregister(&browser_dir(consts::data_dir()));
    }
}

pub(crate) fn endpoint_port() -> Option<u16> {
    service().as_ref().map(|running| running.endpoint.port())
}

pub(crate) fn stop_service() {
    if service().take().is_some() {
        log::info!("browser integration stopped");
    }
}

pub(crate) fn unregister_native_host() {
    native_host::unregister(&browser_dir(consts::data_dir()));
}

impl BrowserService {
    fn start(data_dir: &Path, project: String) -> anyhow::Result<Self> {
        let browser_dir = browser_dir(data_dir);
        speedwave_fs::ensure_owner_only_dir(&browser_dir)?;
        let channel = Channel::new(browser_dir.clone(), install_secret(data_dir));
        channel.set_project(Some(project), SessionCloseReason::ProjectChanged);
        native_host::register(&browser_dir);
        let endpoint = Endpoint::start(data_dir, Arc::clone(&channel), authorize(data_dir))?;
        let bridge = bridge::start(Arc::clone(&channel))?;
        let bridge_mode = bridge.bind_mode();
        let mode = match bridge_mode {
            Some(BindMode::Ipv4Fallback) => {
                log::warn!(
                    "browser bridge listens on 127.0.0.1 because [::1] could not be bound; \
                     the channel runs in fallback mode"
                );
                speedwave_browser_journal::BindMode::Ipv4Fallback
            }
            _ => speedwave_browser_journal::BindMode::Ipv6,
        };
        channel
            .journal()
            .connection(Event::BridgeListening { mode });
        log::info!("browser integration started");
        Ok(Self {
            channel,
            bridge,
            endpoint,
            bridge_mode,
        })
    }
}

#[tauri::command]
pub fn browser_status() -> BrowserStatus {
    status_of(&service())
}

#[tauri::command]
pub fn browser_pairing_start() -> Result<BrowserStatus, String> {
    let guard = service();
    let running = guard
        .as_ref()
        .ok_or("The browser integration is not running for the active project.")?;
    running.channel.start_pairing()?;
    log::info!("browser pairing window opened");
    Ok(status_of(&guard))
}

#[tauri::command]
pub fn browser_pairing_confirm(code: String) -> Result<BrowserStatus, String> {
    let code = code.trim();
    if code.len() != CODE_DIGITS || !code.bytes().all(|b| b.is_ascii_digit()) {
        return Err("Enter the six digits the Speedwave panel in Chrome shows.".into());
    }
    let guard = service();
    let running = guard
        .as_ref()
        .ok_or("The browser integration is not running for the active project.")?;
    running.channel.confirm_pairing(code)?;
    Ok(status_of(&guard))
}

#[tauri::command]
pub fn browser_pairing_revoke(pairing_id: String) -> Result<BrowserStatus, String> {
    let id = PairingId::from_text(&pairing_id).map_err(|_| "Unknown pairing.".to_string())?;
    let guard = service();
    match guard.as_ref() {
        Some(running) => {
            running.channel.revoke(&id, RevokedBy::Desktop)?;
        }
        None => {
            let dir = browser_dir(consts::data_dir());
            let removed = PairingStore::new(dir.clone()).remove(&id).map_err(|e| {
                log::error!("removing a browser pairing failed: {e}");
                "The pairing could not be removed.".to_string()
            })?;
            if removed {
                Journal::new(dir).connection(Event::PairingRevoked {
                    pairing_id: id,
                    by: RevokedBy::Desktop,
                });
            }
        }
    }
    Ok(status_of(&guard))
}

fn status_of(guard: &Option<BrowserService>) -> BrowserStatus {
    let data_dir = consts::data_dir();
    let enabled = config::load_user_config().is_ok_and(|cfg| {
        cfg.active_project
            .as_deref()
            .is_some_and(|project| browser_enabled(&cfg, project))
    });
    let pairings = PairingStore::new(browser_dir(data_dir))
        .list()
        .iter()
        .map(pairing_view)
        .collect();
    match guard {
        Some(running) => {
            let channel = running.channel.status();
            BrowserStatus {
                running: true,
                enabled,
                bridge_mode: running.bridge_mode.map(bind_mode_name),
                pairing: channel.pairing,
                pairings,
                connected: channel.connected,
                session: channel.session,
            }
        }
        None => BrowserStatus {
            running: false,
            enabled,
            bridge_mode: None,
            pairing: PairingWindowView {
                pending: false,
                expires_in_s: 0,
                unpacked: false,
            },
            pairings,
            connected: false,
            session: None,
        },
    }
}

fn bind_mode_name(mode: BindMode) -> &'static str {
    match mode {
        BindMode::Ipv6 => "ipv6",
        BindMode::Ipv4Fallback => "ipv4_fallback",
    }
}

fn browser_enabled(cfg: &SpeedwaveUserConfig, project: &str) -> bool {
    cfg.find_project(project).is_some_and(|entry| {
        config::resolve_project_config(Path::new(&entry.dir), cfg, project)
            .1
            .browser
    })
}

fn install_secret(data_dir: &Path) -> InstallSecret {
    let data_dir = data_dir.to_path_buf();
    Arc::new(move |purpose: &str, context: &[u8]| {
        SecretStore::open(&data_dir)
            .and_then(|store| store.derive_install_secret(purpose, context))
            .map_err(|e| e.to_string())
    })
}

fn authorize(data_dir: &Path) -> Authorize {
    let data_dir = data_dir.to_path_buf();
    Arc::new(move |presented: &str| bearer_project(&data_dir, presented))
}

fn bearer_project(data_dir: &Path, presented: &str) -> Option<String> {
    let cfg = config::load_user_config_from(&data_dir.join("config.json")).ok()?;
    let store = SecretStore::open(data_dir).ok()?;
    let mut matched = None;
    for entry in &cfg.projects {
        if !browser_enabled(&cfg, &entry.name) {
            continue;
        }
        let Ok(expected) =
            speedwave_runtime::api::compose::browser_endpoint_bearer(&store, &entry.name)
        else {
            continue;
        };
        if constant_time_eq(presented, &expected) && matched.is_none() {
            matched = Some(entry.name.clone());
        }
    }
    matched
}

fn browser_dir(data_dir: &Path) -> PathBuf {
    data_dir.join(speedwave_browser_protocol::BROWSER_SUBDIR)
}

fn service() -> MutexGuard<'static, Option<BrowserService>> {
    SERVICE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn now_rfc3339() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
mod tests {
    use super::*;
    use crate::ts_mirror::{rust_fields, ts_interface_fields};

    const TS: &str = include_str!("../../../src/src/app/models/browser.ts");

    fn sample() -> BrowserStatus {
        BrowserStatus {
            running: true,
            enabled: true,
            bridge_mode: Some("ipv6"),
            pairing: PairingWindowView {
                pending: true,
                expires_in_s: 90,
                unpacked: true,
            },
            pairings: vec![PairingView {
                pairing_id: "AAAAAAAAAAAAAAAAAAAAAA".into(),
                label: "Work".into(),
                browser: "Google Chrome 140".into(),
                created: "2026-12-10T08:00:00.000Z".into(),
                last_seen: "2026-12-10T08:00:00.000Z".into(),
            }],
            connected: true,
            session: Some(SessionView {
                project: "demo".into(),
                tabs: 2,
            }),
        }
    }

    #[test]
    fn status_matches_ts_mirror() {
        let status = sample();
        assert_eq!(
            rust_fields(&status),
            ts_interface_fields(TS, "BrowserStatus")
        );
        assert_eq!(
            rust_fields(&status.pairing),
            ts_interface_fields(TS, "BrowserPairingWindow")
        );
        assert_eq!(
            rust_fields(&status.pairings[0]),
            ts_interface_fields(TS, "BrowserPairing")
        );
        assert_eq!(
            rust_fields(status.session.as_ref().unwrap()),
            ts_interface_fields(TS, "BrowserSession")
        );
    }

    fn write_config(data_dir: &Path, projects: &[(&str, bool)], feature: bool) {
        let mut cfg = SpeedwaveUserConfig::default();
        for (name, browser) in projects {
            let dir = data_dir.join(name);
            std::fs::create_dir_all(&dir).unwrap();
            let entry: config::ProjectUserEntry = serde_json::from_value(serde_json::json!({
                "name": name,
                "dir": dir.to_string_lossy(),
                "integrations": { "browser": { "enabled": browser } },
            }))
            .unwrap();
            cfg.projects.push(entry);
        }
        cfg.set_feature_enabled(
            speedwave_runtime::api::feature_flags::Feature::Browser,
            feature,
        );
        config::save_user_config_to(&cfg, &data_dir.join("config.json")).unwrap();
    }

    fn bearer(data_dir: &Path, project: &str) -> String {
        let store = SecretStore::open(data_dir).unwrap();
        speedwave_runtime::api::compose::browser_endpoint_bearer(&store, project).unwrap()
    }

    #[test]
    fn a_bearer_resolves_only_to_its_own_project_with_the_browser_on() {
        let tmp = tempfile::tempdir().unwrap();
        write_config(tmp.path(), &[("alpha", true), ("beta", false)], true);
        let check = authorize(tmp.path());
        let alpha = bearer(tmp.path(), "alpha");
        let beta = bearer(tmp.path(), "beta");
        assert_ne!(alpha, beta);
        assert_eq!(check(alpha.as_str()).as_deref(), Some("alpha"));
        assert_eq!(
            check(beta.as_str()),
            None,
            "the integration is off for beta"
        );
        assert_eq!(check(""), None);
        assert_eq!(check(format!("{alpha}x").as_str()), None);
        write_config(tmp.path(), &[("alpha", true), ("beta", true)], true);
        assert_eq!(check(beta.as_str()).as_deref(), Some("beta"));
        assert_eq!(check(alpha.as_str()).as_deref(), Some("alpha"));
    }

    #[test]
    fn no_bearer_resolves_while_the_browser_feature_is_off() {
        let tmp = tempfile::tempdir().unwrap();
        write_config(tmp.path(), &[("alpha", true), ("beta", true)], false);
        let check = authorize(tmp.path());
        for project in ["alpha", "beta"] {
            assert_eq!(
                check(bearer(tmp.path(), project).as_str()),
                None,
                "{project}"
            );
        }
    }

    #[test]
    fn bridge_modes_match_ts_mirror() {
        for mode in [BindMode::Ipv6, BindMode::Ipv4Fallback] {
            assert!(
                TS.contains(&format!("'{}'", bind_mode_name(mode))),
                "{}",
                bind_mode_name(mode)
            );
        }
    }
}
