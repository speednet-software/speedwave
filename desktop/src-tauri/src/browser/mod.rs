mod bridge;
mod channel;
mod connection;
mod endpoint;
mod journal;
mod native_host;
mod pairing;
#[cfg(windows)]
mod registry;
mod upload;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use serde::Serialize;
use speedwave_access_policy::AccessMode;
use speedwave_browser_journal::{Event, RevokedBy};
use speedwave_browser_policy::{
    read_only_cause, screenshot_access, BrowserLevel, BrowserSettings, OrganizationLimits,
    ProjectFile, ProjectPolicy, ReadOnlyCause, ScreenshotAccess, SettingsLocks, ShortenedSite,
    UploadRefusal, CALL_TIME,
};
use speedwave_browser_protocol::{ErrorCode, Origin, PairingId, Site};
use speedwave_runtime::api::access_policy::read_only_state;
use speedwave_runtime::api::config::{
    self, ManagedPiiPolicyConfig, ProjectUserEntry, SpeedwaveUserConfig,
};
use speedwave_runtime::api::consts;
use speedwave_runtime::api::managed_config::{self, ManagedConfig};
use speedwave_runtime::api::pii_policy;
use speedwave_secret_store::SecretStore;

use crate::bridges::host_bridge::{constant_time_eq, BindMode, HostBridge};
use crate::types::check_project;
use channel::{
    pairing_view, ApproveSite, Caller, Channel, Hooks, InstallSecret, NerGate, PairingView,
    PairingWindowView, PolicyOf, SessionView, StageUpload,
};
use endpoint::{Authorize, Endpoint};
use journal::Journal;
use pairing::PairingStore;

const CODE_DIGITS: usize = 6;
const NOT_RUNNING: &str = "The browser integration is not running.";

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(crate) struct BrowserStatus {
    running: bool,
    enabled: bool,
    active_project: Option<String>,
    bridge_mode: Option<&'static str>,
    pairing: PairingWindowView,
    pairings: Vec<PairingView>,
    connected: bool,
    sessions: Vec<SessionView>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(crate) struct BrowserSettingsView {
    settings: BrowserSettings,
    effective_level: BrowserLevel,
    read_only: Option<ReadOnlyCause>,
    pii_policy_active: bool,
    organization: OrganizationLimits,
    locks: SettingsLocks,
    act_available: bool,
    shortened_sites: Vec<ShortenedSite>,
    screenshot_sites: Vec<Site>,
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
    let enabled = cfg.as_ref().map(enabled_projects).unwrap_or_default();
    let unregister = cfg.is_some() && enabled.is_empty();
    let mut guard = service();
    match (enabled.is_empty(), guard.as_ref()) {
        (false, None) => match BrowserService::start(consts::data_dir(), active, enabled) {
            Ok(started) => *guard = Some(started),
            Err(e) => log::error!("browser integration failed to start: {e:#}"),
        },
        (false, Some(running)) => running.channel.set_projects(active, enabled),
        (true, Some(running)) => {
            running.channel.set_projects(active, enabled);
            *guard = None;
            log::info!("browser integration stopped");
        }
        (true, None) => {}
    }
    if unregister {
        unregister_native_host();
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
    fn start(
        data_dir: &Path,
        active: Option<String>,
        enabled: BTreeSet<String>,
    ) -> anyhow::Result<Self> {
        let browser_dir = browser_dir(data_dir);
        speedwave_fs::ensure_owner_only_dir(&browser_dir)?;
        upload::clear(&browser_dir);
        let channel = Channel::new(
            browser_dir.clone(),
            install_secret(data_dir),
            Hooks {
                ner_gate: ner_gate(data_dir),
                policy_of: policy_of(data_dir, managed_config::load_managed_config),
                approve_site: approve_site(data_dir),
                consent_waiting: Arc::new(crate::notifications::notify_browser_consent),
                screenshots_requested: Arc::new(|project: &str, origin: &Origin| {
                    crate::notifications::notify_browser_screenshots_request(
                        project,
                        origin.as_str(),
                    );
                }),
                stage_upload: stage_upload(data_dir),
                call_time: CALL_TIME,
            },
        );
        channel.set_projects(active, enabled);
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
    let running = guard.as_ref().ok_or(NOT_RUNNING)?;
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
    let running = guard.as_ref().ok_or(NOT_RUNNING)?;
    running.channel.confirm_pairing(code)?;
    Ok(status_of(&guard))
}

#[tauri::command]
pub fn browser_pairing_revoke(pairing_id: String) -> Result<BrowserStatus, String> {
    let id = parse_pairing(&pairing_id)?;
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

#[tauri::command]
pub fn browser_session_open(pairing_id: String) -> Result<BrowserStatus, String> {
    let id = parse_pairing(&pairing_id)?;
    let guard = service();
    let running = guard.as_ref().ok_or(NOT_RUNNING)?;
    running
        .channel
        .open_session(&id)
        .map_err(session_open_error)?;
    Ok(status_of(&guard))
}

#[tauri::command]
pub fn browser_session_end(pairing_id: String) -> Result<BrowserStatus, String> {
    let id = parse_pairing(&pairing_id)?;
    let guard = service();
    let running = guard.as_ref().ok_or(NOT_RUNNING)?;
    if !running.channel.end_session(&id) {
        return Err("This browser has no Speedwave session.".into());
    }
    log::info!("browser session ended from Desktop");
    Ok(status_of(&guard))
}

#[tauri::command]
pub fn browser_session_stop(pairing_id: String) -> Result<BrowserStatus, String> {
    let id = parse_pairing(&pairing_id)?;
    let guard = service();
    let running = guard.as_ref().ok_or(NOT_RUNNING)?;
    running.channel.stop_session(&id).map_err(stop_refusal)?;
    log::info!("browser session stopped from Desktop");
    Ok(status_of(&guard))
}

fn stop_refusal(code: ErrorCode) -> String {
    match code {
        ErrorCode::UpdateExtension => {
            "Update the Speedwave extension to stop the agent from Speedwave Desktop. Stop it in the Speedwave panel in Chrome."
        }
        ErrorCode::BrowserNotConnected => {
            "This browser is not connected to Speedwave Desktop. Stop the agent once it connects again, here or in the Speedwave panel in Chrome."
        }
        _ => "This browser has no Speedwave session.",
    }
    .to_string()
}

#[tauri::command]
pub fn browser_settings(project: String) -> Result<BrowserSettingsView, String> {
    check_project(&project)?;
    let user_config = config::load_user_config().map_err(|e| e.to_string())?;
    let managed = managed_config::load_managed_config().map_err(|e| e.to_string())?;
    settings_view(&user_config, &project, managed.as_ref()).map(with_act_available)
}

#[tauri::command]
pub fn set_browser_settings(
    project: String,
    settings: BrowserSettings,
) -> Result<BrowserSettingsView, String> {
    check_project(&project)?;
    log::info!("setting browser settings project={project}");
    let managed = managed_config::load_managed_config().map_err(|e| e.to_string())?;
    let view = config::with_config_lock(|| {
        let mut user_config = config::load_user_config()?;
        let shortened = store_settings(&mut user_config, &project, settings, managed.as_ref())
            .map_err(anyhow::Error::msg)?;
        config::save_user_config(&user_config)?;
        let view =
            settings_view(&user_config, &project, managed.as_ref()).map_err(anyhow::Error::msg)?;
        Ok(BrowserSettingsView {
            shortened_sites: shortened,
            ..view
        })
    })
    .map_err(|e| e.to_string())?;
    if let Some(running) = service().as_ref() {
        running.channel.refresh_policies();
    }
    Ok(with_act_available(view))
}

fn with_act_available(view: BrowserSettingsView) -> BrowserSettingsView {
    let act_available = service()
        .as_ref()
        .is_some_and(|running| running.channel.act_available());
    capped_to_link_level(view, act_available)
}

fn capped_to_link_level(mut view: BrowserSettingsView, act_available: bool) -> BrowserSettingsView {
    view.act_available = act_available;
    if !act_available {
        view.effective_level = view.effective_level.min(BrowserLevel::Browse);
    }
    view
}

fn status_of(guard: &Option<BrowserService>) -> BrowserStatus {
    let data_dir = consts::data_dir();
    let cfg = config::load_user_config().ok();
    let active_project = cfg.as_ref().and_then(|c| c.active_project.clone());
    let enabled = cfg.as_ref().is_some_and(|cfg| {
        cfg.active_project
            .as_deref()
            .is_some_and(|project| browser_enabled(cfg, project))
    });
    let records = PairingStore::new(browser_dir(data_dir)).list();
    match guard {
        Some(running) => {
            let channel = running.channel.status();
            BrowserStatus {
                running: true,
                enabled,
                active_project,
                bridge_mode: running.bridge_mode.map(bind_mode_name),
                pairing: channel.pairing,
                pairings: records
                    .iter()
                    .map(|r| pairing_view(r, channel.connected.contains(&r.pairing_id)))
                    .collect(),
                connected: !channel.connected.is_empty(),
                sessions: channel.sessions,
            }
        }
        None => BrowserStatus {
            running: false,
            enabled,
            active_project,
            bridge_mode: None,
            pairing: PairingWindowView {
                pending: false,
                expires_in_s: 0,
                unpacked: false,
            },
            pairings: records.iter().map(|r| pairing_view(r, false)).collect(),
            connected: false,
            sessions: Vec::new(),
        },
    }
}

fn parse_pairing(text: &str) -> Result<PairingId, String> {
    PairingId::from_text(text).map_err(|_| "Unknown pairing.".to_string())
}

fn session_open_error(code: ErrorCode) -> String {
    match code {
        ErrorCode::BrowserNotConnected => {
            "This browser is not connected. Open Chrome with the Speedwave extension."
        }
        ErrorCode::NoProject => "Turn the browser integration on for the active project first.",
        ErrorCode::SessionBusy => {
            "This browser or the active project already has a Speedwave session. End it first."
        }
        _ => "The session could not be started.",
    }
    .to_string()
}

fn settings_view(
    user_config: &SpeedwaveUserConfig,
    project: &str,
    managed: Option<&ManagedConfig>,
) -> Result<BrowserSettingsView, String> {
    let entry = user_config
        .require_project(project)
        .map_err(|e| e.to_string())?;
    let integrations = entry.integrations.clone().unwrap_or_default();
    let pii_policy_active = project_pii_protection_active(user_config, project, managed);
    let settings = integrations
        .browser_settings()
        .under_pii_policy(pii_policy_active);
    let global = read_only_state(user_config, project, managed);
    let read_only = read_only_cause(
        global.locked,
        global.enabled,
        integrations.access_of("browser") == AccessMode::ReadOnly,
    );
    let organization = organization_limits(managed);
    let policy = limited_policy(&settings, read_only, &organization);
    Ok(BrowserSettingsView {
        effective_level: policy.level(),
        screenshot_sites: policy.screenshot_sites().to_vec(),
        locks: organization.locks(&settings),
        settings,
        read_only,
        pii_policy_active,
        organization,
        act_available: false,
        shortened_sites: Vec::new(),
    })
}

fn limited_policy(
    settings: &BrowserSettings,
    read_only: Option<ReadOnlyCause>,
    organization: &OrganizationLimits,
) -> ProjectPolicy {
    ProjectPolicy::new(settings, read_only.is_some()).limited(organization)
}

fn store_settings(
    user_config: &mut SpeedwaveUserConfig,
    project: &str,
    settings: BrowserSettings,
    managed: Option<&ManagedConfig>,
) -> Result<Vec<ShortenedSite>, String> {
    let (settings, shortened) = settings.sites_as_origins();
    settings.validate().map_err(|e| e.to_string())?;
    let settings =
        settings.under_pii_policy(project_pii_protection_active(user_config, project, managed));
    let entry = user_config
        .find_project_mut(project)
        .ok_or_else(|| format!("project '{project}' not found in config"))?;
    let integrations = entry.integrations.get_or_insert_with(Default::default);
    organization_limits(managed)
        .check_change(&integrations.browser_settings(), &settings)
        .map_err(|e| e.to_string())?;
    integrations.set_browser_settings(settings);
    Ok(shortened)
}

fn organization_limits(managed: Option<&ManagedConfig>) -> OrganizationLimits {
    managed.and_then(|m| m.browser.clone()).unwrap_or_default()
}

fn project_pii_protection_active(
    user_config: &SpeedwaveUserConfig,
    project: &str,
    managed: Option<&ManagedConfig>,
) -> bool {
    pii_policy::pii_protection_active(
        user_config
            .find_project(project)
            .and_then(|entry| entry.policy.as_ref()),
        managed.and_then(|m| m.pii_policy.as_ref()),
    )
}

fn bind_mode_name(mode: BindMode) -> &'static str {
    match mode {
        BindMode::Ipv6 => "ipv6",
        BindMode::Ipv4Fallback => "ipv4_fallback",
    }
}

fn enabled_projects(cfg: &SpeedwaveUserConfig) -> BTreeSet<String> {
    cfg.projects
        .iter()
        .filter(|entry| browser_enabled(cfg, &entry.name))
        .map(|entry| entry.name.clone())
        .collect()
}

fn browser_enabled(cfg: &SpeedwaveUserConfig, project: &str) -> bool {
    cfg.find_project(project).is_some_and(|entry| {
        config::resolve_project_config(Path::new(&entry.dir), cfg, project)
            .1
            .browser
    })
}

type ManagedConfigOf = fn() -> anyhow::Result<Option<ManagedConfig>>;

fn policy_of(data_dir: &Path, managed: ManagedConfigOf) -> PolicyOf {
    let config_path = data_dir.join("config.json");
    Arc::new(move |project: &str| {
        let view = config::load_user_config_from(&config_path)
            .map_err(|e| e.to_string())
            .and_then(|cfg| {
                let managed = managed().map_err(|e| e.to_string())?;
                settings_view(&cfg, project, managed.as_ref())
            });
        match view {
            Ok(view) => limited_policy(&view.settings, view.read_only, &view.organization),
            Err(_) => {
                log::warn!("browser settings could not be read, the project gets the view level");
                ProjectPolicy::default()
            }
        }
    })
}

fn approve_site(data_dir: &Path) -> ApproveSite {
    let data_dir = data_dir.to_path_buf();
    Arc::new(move |project: &str, origin: &Origin| {
        let config_path = data_dir.join("config.json");
        let added = config::with_config_lock_in(&data_dir, || {
            let mut cfg = config::load_user_config_from(&config_path)?;
            let Some(entry) = cfg.find_project_mut(project) else {
                return Ok(false);
            };
            let integrations = entry.integrations.get_or_insert_with(Default::default);
            let mut settings = integrations.browser_settings();
            if !settings.approve(origin) {
                return Ok(false);
            }
            integrations.set_browser_settings(settings);
            config::save_user_config_to(&cfg, &config_path)?;
            Ok(true)
        });
        added.unwrap_or_else(|_| {
            log::error!("saving an approved browser site failed");
            false
        })
    })
}

fn stage_upload(data_dir: &Path) -> StageUpload {
    let config_path = data_dir.join("config.json");
    let browser_dir = browser_dir(data_dir);
    Arc::new(move |project: &str, files: &[ProjectFile]| {
        let received = || {
            files
                .first()
                .map(|f| f.as_str().to_string())
                .unwrap_or_default()
        };
        let dir = config::load_user_config_from(&config_path)
            .ok()
            .and_then(|cfg| {
                cfg.find_project(project)
                    .map(|entry| PathBuf::from(&entry.dir))
            })
            .ok_or_else(|| (UploadRefusal::Missing, received()))?;
        upload::stage(&browser_dir, project, &dir, files)
    })
}

fn ner_gate(data_dir: &Path) -> NerGate {
    let config_path = data_dir.join("config.json");
    Arc::new(move |project: &str| {
        pii_policy::pii_ner_enabled_for_project_in(&config_path, project).unwrap_or(true)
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

type ManagedPiiPolicy = fn() -> anyhow::Result<Option<ManagedPiiPolicyConfig>>;

fn authorize(data_dir: &Path) -> Authorize {
    authorize_with(data_dir, managed_pii_policy)
}

fn managed_pii_policy() -> anyhow::Result<Option<ManagedPiiPolicyConfig>> {
    managed_config::load_managed_config().map(|m| m.and_then(|m| m.pii_policy))
}

fn authorize_with(data_dir: &Path, managed: ManagedPiiPolicy) -> Authorize {
    let data_dir = data_dir.to_path_buf();
    Arc::new(move |presented: &str| bearer_project(&data_dir, presented, managed))
}

fn bearer_project(data_dir: &Path, presented: &str, managed: ManagedPiiPolicy) -> Option<Caller> {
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
            matched = Some(entry);
        }
    }
    let entry = matched?;
    Some(Caller {
        project: entry.name.clone(),
        screenshot: screenshot_access_of(entry, managed()),
    })
}

fn screenshot_access_of(
    entry: &ProjectUserEntry,
    managed: anyhow::Result<Option<ManagedPiiPolicyConfig>>,
) -> ScreenshotAccess {
    let switch_on = entry
        .integrations
        .as_ref()
        .is_some_and(|i| i.browser_settings().screenshot);
    let pii_active = match managed {
        Ok(managed) => pii_policy::pii_protection_active(entry.policy.as_ref(), managed.as_ref()),
        Err(_) => {
            log::warn!("managed config could not be read, screenshots are blocked");
            true
        }
    };
    screenshot_access(switch_on, pii_active)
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

fn random_bytes<const N: usize>() -> Result<[u8; N], ErrorCode> {
    let mut out = [0u8; N];
    getrandom::fill(&mut out).map_err(|_| ErrorCode::Internal)?;
    Ok(out)
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
mod tests {
    use super::*;
    use crate::ts_mirror::{rust_fields, serde_names, ts_interface_fields, ts_union_members};
    use speedwave_browser_policy::{ConsentMode, SitesMode};

    fn managed(json: &str) -> ManagedConfig {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn a_stop_names_why_it_did_not_reach_the_browser() {
        assert!(stop_refusal(ErrorCode::BrowserNotConnected).contains("not connected"));
        assert!(
            stop_refusal(ErrorCode::UpdateExtension).starts_with("Update the Speedwave extension")
        );
        assert_eq!(
            stop_refusal(ErrorCode::NoSession),
            "This browser has no Speedwave session."
        );
    }

    const TS: &str = include_str!("../../../src/src/app/models/browser.ts");

    fn sample() -> BrowserStatus {
        BrowserStatus {
            running: true,
            enabled: true,
            active_project: Some("demo".into()),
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
                connected: true,
            }],
            connected: true,
            sessions: vec![SessionView {
                pairing_id: "AAAAAAAAAAAAAAAAAAAAAA".into(),
                project: "demo".into(),
                tabs: 2,
                stopped: false,
                acts: true,
            }],
        }
    }

    fn settings_sample() -> BrowserSettingsView {
        BrowserSettingsView {
            settings: BrowserSettings {
                allowlist: vec![speedwave_browser_policy::SiteRule {
                    site: "https://example.com".into(),
                    build_urls: true,
                    trusted: false,
                    work_from_screenshots: false,
                }],
                screenshot: true,
                ..BrowserSettings::default()
            },
            effective_level: BrowserLevel::View,
            read_only: Some(ReadOnlyCause::Organization),
            pii_policy_active: false,
            organization: OrganizationLimits::default(),
            locks: SettingsLocks {
                relaxed: true,
                trusted_sites: vec!["*.example.org".into()],
                work_from_screenshots: vec!["*.example.org".into()],
            },
            act_available: true,
            shortened_sites: vec![ShortenedSite {
                site: "https://example.com".into(),
                path_dropped: true,
            }],
            screenshot_sites: vec![Site::new("https://example.com").unwrap()],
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
            rust_fields(&status.sessions[0]),
            ts_interface_fields(TS, "BrowserSession")
        );
    }

    #[test]
    fn max_site_rules_matches_ts_mirror() {
        let max = speedwave_browser_protocol::MAX_SITE_RULES;
        assert!(
            TS.contains(&format!("export const MAX_SITE_RULES = {max};")),
            "models/browser.ts MAX_SITE_RULES must equal speedwave_browser_protocol::MAX_SITE_RULES ({max})"
        );
    }

    #[test]
    fn capped_to_link_level_keeps_the_effective_level_at_browse_while_no_link_can_act() {
        let act = BrowserSettingsView {
            effective_level: BrowserLevel::Act,
            ..settings_sample()
        };
        let offline = capped_to_link_level(act.clone(), false);
        assert_eq!(offline.effective_level, BrowserLevel::Browse);
        assert!(!offline.act_available);
        let online = capped_to_link_level(act, true);
        assert_eq!(online.effective_level, BrowserLevel::Act);
        assert!(online.act_available);
        let view = BrowserSettingsView {
            act_available: true,
            ..settings_sample()
        };
        assert_eq!(
            capped_to_link_level(view, false).effective_level,
            BrowserLevel::View
        );
    }

    #[test]
    fn settings_match_ts_mirror() {
        let view = settings_sample();
        assert_eq!(
            rust_fields(&view),
            ts_interface_fields(TS, "BrowserSettingsView")
        );
        assert_eq!(
            rust_fields(&view.settings),
            ts_interface_fields(TS, "BrowserSettings")
        );
        let flagged = speedwave_browser_policy::SiteRule {
            work_from_screenshots: true,
            ..view.settings.allowlist[0].clone()
        };
        let mut ts_rule: Vec<&str> = ts_interface_fields(TS, "BrowserSiteRule")
            .into_iter()
            .map(|f| f.trim_end_matches('?'))
            .collect();
        ts_rule.sort_unstable();
        assert_eq!(rust_fields(&flagged), ts_rule);
        let optional: Vec<&str> = ts_interface_fields(TS, "BrowserSiteRule")
            .into_iter()
            .filter(|f| f.ends_with('?'))
            .collect();
        assert_eq!(optional, ["work_from_screenshots?"]);
        assert!(
            !rust_fields(&view.settings.allowlist[0]).contains(&"work_from_screenshots".to_owned())
        );
        assert_eq!(
            rust_fields(&view.organization),
            ts_interface_fields(TS, "BrowserOrganizationLimits")
        );
        assert_eq!(
            rust_fields(&view.locks),
            ts_interface_fields(TS, "BrowserSettingsLocks")
        );
        assert_eq!(
            rust_fields(&view.shortened_sites[0]),
            ts_interface_fields(TS, "BrowserShortenedSite")
        );
        assert_eq!(
            serde_names(&[BrowserLevel::View, BrowserLevel::Browse, BrowserLevel::Act]),
            ts_union_members(TS, "BrowserLevel")
        );
        assert_eq!(
            serde_names(&[SitesMode::List, SitesMode::Ask]),
            ts_union_members(TS, "BrowserSitesMode")
        );
        assert_eq!(
            serde_names(&[
                speedwave_browser_policy::ConsentMode::Careful,
                speedwave_browser_policy::ConsentMode::Relaxed,
            ]),
            ts_union_members(TS, "BrowserConsentMode")
        );
        assert_eq!(
            serde_names(&[
                ReadOnlyCause::Organization,
                ReadOnlyCause::Project,
                ReadOnlyCause::Integration,
            ]),
            ts_union_members(TS, "BrowserReadOnlyCause")
        );
    }

    fn settings_config(read_only: bool, policies: &[&str]) -> SpeedwaveUserConfig {
        let mut cfg: SpeedwaveUserConfig = serde_json::from_value(serde_json::json!({
            "projects": [{
                "name": "proj",
                "dir": "/tmp/proj",
                "read_only": read_only,
                "integrations": { "browser": { "enabled": true, "level": "browse" } },
            }],
        }))
        .unwrap();
        cfg.find_project_mut("proj").unwrap().policy = Some(config::PiiPolicyUserConfig {
            policies: policies.iter().map(|p| (*p).to_string()).collect(),
            ..Default::default()
        });
        cfg
    }

    #[test]
    fn the_settings_view_says_whether_and_why_read_only_decides_the_level() {
        let open = settings_view(&settings_config(false, &[]), "proj", None).unwrap();
        assert_eq!(open.settings.level, BrowserLevel::Browse);
        assert!(!open.settings.screenshot);
        assert_eq!(open.effective_level, BrowserLevel::Browse);
        assert_eq!(open.read_only, None);
        assert!(!open.pii_policy_active);

        let project = settings_view(&settings_config(true, &[]), "proj", None).unwrap();
        assert_eq!(project.effective_level, BrowserLevel::View);
        assert_eq!(project.read_only, Some(ReadOnlyCause::Project));

        let mdm = managed(r#"{"access":{"read_only":true}}"#);
        let org = settings_view(&settings_config(false, &[]), "proj", Some(&mdm)).unwrap();
        assert_eq!(org.read_only, Some(ReadOnlyCause::Organization));
        assert_eq!(org.effective_level, BrowserLevel::View);

        let mut integration = settings_config(false, &[]);
        integration
            .find_project_mut("proj")
            .unwrap()
            .integrations
            .as_mut()
            .unwrap()
            .set_access("browser", AccessMode::ReadOnly);
        let view = settings_view(&integration, "proj", None).unwrap();
        assert_eq!(view.read_only, Some(ReadOnlyCause::Integration));
        assert_eq!(view.effective_level, BrowserLevel::View);

        assert!(settings_view(&settings_config(false, &[]), "other", None).is_err());
    }

    fn shots_on() -> BrowserSettings {
        BrowserSettings {
            screenshot: true,
            ..BrowserSettings::default()
        }
    }

    #[test]
    fn a_pasted_address_is_stored_as_its_origin_and_reported() {
        let mut cfg = settings_config(false, &[]);
        let pasted = BrowserSettings {
            allowlist: vec![speedwave_browser_policy::SiteRule {
                site: "https://www.r-gol.com/buty?x=1#a".into(),
                build_urls: true,
                trusted: false,
                work_from_screenshots: false,
            }],
            ..BrowserSettings::default()
        };
        let shortened = store_settings(&mut cfg, "proj", pasted, None).unwrap();
        assert_eq!(
            shortened,
            [ShortenedSite {
                site: "https://www.r-gol.com".into(),
                path_dropped: true,
            }]
        );
        let view = settings_view(&cfg, "proj", None).unwrap();
        assert_eq!(view.settings.allowlist[0].site, "https://www.r-gol.com");
        assert!(view.settings.allowlist[0].build_urls);
    }

    #[test]
    fn stored_settings_are_validated_and_a_pii_policy_turns_screenshots_off() {
        let mut cfg = settings_config(false, &[]);
        let bad = BrowserSettings {
            allowlist: vec![speedwave_browser_policy::SiteRule {
                site: "example.com/path".into(),
                build_urls: false,
                trusted: false,
                work_from_screenshots: false,
            }],
            ..BrowserSettings::default()
        };
        let err = store_settings(&mut cfg, "proj", bad, None).unwrap_err();
        assert!(err.contains("\"example.com/path\""), "{err}");
        let shots = shots_on();
        store_settings(&mut cfg, "proj", shots.clone(), None).unwrap();
        let view = settings_view(&cfg, "proj", None).unwrap();
        assert!(view.settings.screenshot);
        assert_eq!(view.settings.level, BrowserLevel::Browse);

        let mut guarded = settings_config(false, &["strict"]);
        store_settings(&mut guarded, "proj", shots, None).unwrap();
        let view = settings_view(&guarded, "proj", None).unwrap();
        assert!(view.pii_policy_active);
        assert!(!view.settings.screenshot, "stored off under the PII policy");
        let stored = guarded.find_project("proj").unwrap();
        assert!(
            !stored
                .integrations
                .as_ref()
                .unwrap()
                .browser_settings()
                .screenshot
        );
        let mdm = managed(r#"{"pii_policy":{"forced_policies":["strict"]}}"#);
        let forced = settings_view(&cfg, "proj", Some(&mdm)).unwrap();
        assert!(forced.pii_policy_active);
        assert!(
            !forced.settings.screenshot,
            "a stored screenshot switch shows off once a policy applies"
        );
        store_settings(&mut cfg, "proj", forced.settings, Some(&mdm)).unwrap();
        assert!(store_settings(&mut cfg, "other", BrowserSettings::default(), None).is_err());

        let mut detector = settings_config(false, &[]);
        detector.find_project_mut("proj").unwrap().policy = Some(config::PiiPolicyUserConfig {
            pii_ner_enabled: Some(true),
            ..Default::default()
        });
        store_settings(&mut detector, "proj", shots_on(), None).unwrap();
        let view = settings_view(&detector, "proj", None).unwrap();
        assert!(
            view.pii_policy_active,
            "the detector alone blocks screenshots"
        );
        assert!(!view.settings.screenshot);
    }

    #[test]
    fn the_view_lists_the_sites_that_work_from_screenshots_only_while_the_mode_applies() {
        let flagged = BrowserSettings {
            level: BrowserLevel::Act,
            screenshot: true,
            allowlist: vec![speedwave_browser_policy::SiteRule {
                site: "https://sheets.example.com".into(),
                build_urls: true,
                trusted: false,
                work_from_screenshots: true,
            }],
            ..BrowserSettings::default()
        };
        let listed = |view: &BrowserSettingsView| -> Vec<String> {
            view.screenshot_sites
                .iter()
                .map(|site| site.as_str().to_owned())
                .collect()
        };
        let mut cfg = settings_config(false, &[]);
        store_settings(&mut cfg, "proj", flagged.clone(), None).unwrap();
        let on = settings_view(&cfg, "proj", None).unwrap();
        assert_eq!(listed(&on), ["https://sheets.example.com"]);

        let mdm = managed(r#"{"browser":{"work_from_screenshots":false}}"#);
        let organization = settings_view(&cfg, "proj", Some(&mdm)).unwrap();
        assert!(organization.settings.allowlist[0].work_from_screenshots);
        assert!(listed(&organization).is_empty());

        cfg.find_project_mut("proj").unwrap().read_only = true;
        let read_only = settings_view(&cfg, "proj", None).unwrap();
        assert!(listed(&read_only).is_empty());

        let mut guarded = settings_config(false, &["strict"]);
        store_settings(&mut guarded, "proj", flagged.clone(), None).unwrap();
        assert!(listed(&settings_view(&guarded, "proj", None).unwrap()).is_empty());

        let mut no_shots = settings_config(false, &[]);
        let off = BrowserSettings {
            screenshot: false,
            ..flagged
        };
        store_settings(&mut no_shots, "proj", off, None).unwrap();
        assert!(listed(&settings_view(&no_shots, "proj", None).unwrap()).is_empty());
    }

    #[test]
    fn the_organization_locks_show_in_the_view_and_refuse_a_loosening_write() {
        let mdm = managed(r#"{"browser":{"max_level":"view","relaxed":false}}"#);
        let mut cfg = settings_config(false, &[]);
        let view = settings_view(&cfg, "proj", Some(&mdm)).unwrap();
        assert_eq!(view.settings.level, BrowserLevel::Browse, "stored");
        assert_eq!(view.effective_level, BrowserLevel::View);
        assert_eq!(view.organization.max_level, BrowserLevel::View);
        assert!(!view.organization.relaxed);
        assert!(view.organization.trusted_sites);
        assert_eq!(
            settings_view(&cfg, "proj", None).unwrap().organization,
            OrganizationLimits::default()
        );

        let same = view.settings.clone();
        store_settings(&mut cfg, "proj", same.clone(), Some(&mdm)).unwrap();
        let act = BrowserSettings {
            level: BrowserLevel::Act,
            ..same.clone()
        };
        let err = store_settings(&mut cfg, "proj", act, Some(&mdm)).unwrap_err();
        assert!(err.contains("organization"), "{err}");
        let relaxed = BrowserSettings {
            consent: ConsentMode::Relaxed,
            ..same.clone()
        };
        assert!(store_settings(&mut cfg, "proj", relaxed.clone(), Some(&mdm)).is_err());
        store_settings(&mut cfg, "proj", relaxed, None).unwrap();
        let view_only = BrowserSettings {
            level: BrowserLevel::View,
            ..same
        };
        store_settings(&mut cfg, "proj", view_only, Some(&mdm)).unwrap();
    }

    #[test]
    fn only_projects_with_the_browser_on_are_served() {
        let tmp = tempfile::tempdir().unwrap();
        write_config(
            tmp.path(),
            &[("alpha", true), ("beta", false), ("gamma", true)],
            true,
        );
        let cfg = config::load_user_config_from(&tmp.path().join("config.json")).unwrap();
        assert_eq!(
            enabled_projects(&cfg),
            BTreeSet::from(["alpha".to_string(), "gamma".to_string()])
        );
        write_config(tmp.path(), &[("alpha", true)], false);
        let cfg = config::load_user_config_from(&tmp.path().join("config.json")).unwrap();
        assert!(enabled_projects(&cfg).is_empty());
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
        let authorize = authorize(tmp.path());
        let check = |presented: &str| authorize(presented).map(|caller| caller.project);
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

    fn entry(integrations: serde_json::Value) -> ProjectUserEntry {
        serde_json::from_value(serde_json::json!({
            "name": "alpha",
            "dir": "/tmp/alpha",
            "integrations": integrations,
        }))
        .unwrap()
    }

    #[test]
    fn the_screenshot_switch_is_off_by_default_and_a_pii_policy_wins() {
        let unset = entry(serde_json::json!({ "browser": { "enabled": true } }));
        let on = entry(serde_json::json!({ "browser": { "screenshot": true } }));
        let switched_off = entry(serde_json::json!({ "browser": { "screenshot": false } }));
        assert_eq!(
            screenshot_access_of(&unset, Ok(None)),
            ScreenshotAccess::Disabled
        );
        assert_eq!(
            screenshot_access_of(&entry(serde_json::json!({})), Ok(None)),
            ScreenshotAccess::Disabled
        );
        assert_eq!(
            screenshot_access_of(&switched_off, Ok(None)),
            ScreenshotAccess::Disabled
        );
        assert_eq!(
            screenshot_access_of(&on, Ok(None)),
            ScreenshotAccess::Enabled
        );

        let blocked = ScreenshotAccess::BlockedByPiiPolicy;
        let mut detector = on.clone();
        detector.policy = Some(config::PiiPolicyUserConfig {
            pii_ner_enabled: Some(true),
            ..Default::default()
        });
        assert_eq!(screenshot_access_of(&detector, Ok(None)), blocked);
        let mut chosen = on.clone();
        chosen.policy = Some(config::PiiPolicyUserConfig {
            policies: vec!["gdpr-art32".into()],
            ..Default::default()
        });
        assert_eq!(screenshot_access_of(&chosen, Ok(None)), blocked);
        let forced = ManagedPiiPolicyConfig {
            forced_policies: vec!["gdpr-art32".into()],
        };
        assert_eq!(screenshot_access_of(&on, Ok(Some(forced))), blocked);
        assert_eq!(
            screenshot_access_of(&on, Err(anyhow::anyhow!("unreadable"))),
            blocked
        );
        assert_eq!(
            screenshot_access_of(&switched_off, Err(anyhow::anyhow!("unreadable"))),
            blocked
        );
    }

    #[test]
    fn a_repository_config_cannot_turn_screenshots_on() {
        let tmp = tempfile::tempdir().unwrap();
        write_config(tmp.path(), &[("alpha", true)], true);
        let path = tmp.path().join("config.json");
        let mut cfg = config::load_user_config_from(&path).unwrap();
        let integrations = cfg.projects[0]
            .integrations
            .get_or_insert_with(Default::default);
        let mut settings = integrations.browser_settings();
        settings.screenshot = false;
        integrations.set_browser_settings(settings);
        config::save_user_config_to(&cfg, &path).unwrap();
        std::fs::write(
            tmp.path().join("alpha").join(".speedwave.json"),
            r#"{"integrations": {"browser": {"enabled": true, "screenshot": true}}}"#,
        )
        .unwrap();
        let caller =
            authorize_with(tmp.path(), || Ok(None))(bearer(tmp.path(), "alpha").as_str()).unwrap();
        assert_eq!(caller.project, "alpha");
        assert_eq!(caller.screenshot, ScreenshotAccess::Disabled);
    }

    #[test]
    fn the_user_entry_turns_screenshots_off_for_its_own_project() {
        let tmp = tempfile::tempdir().unwrap();
        write_config(tmp.path(), &[("alpha", true), ("beta", true)], true);
        let path = tmp.path().join("config.json");
        let mut cfg = config::load_user_config_from(&path).unwrap();
        for (project, screenshot) in cfg.projects.iter_mut().zip([false, true]) {
            let integrations = project.integrations.get_or_insert_with(Default::default);
            let mut settings = integrations.browser_settings();
            settings.screenshot = screenshot;
            integrations.set_browser_settings(settings);
        }
        config::save_user_config_to(&cfg, &path).unwrap();
        let check = authorize_with(tmp.path(), || Ok(None));
        let alpha = check(bearer(tmp.path(), "alpha").as_str()).unwrap();
        assert_eq!(alpha.screenshot, ScreenshotAccess::Disabled);
        let beta = check(bearer(tmp.path(), "beta").as_str()).unwrap();
        assert_eq!(beta.screenshot, ScreenshotAccess::Enabled);
        let forced = authorize_with(tmp.path(), || {
            Ok(Some(ManagedPiiPolicyConfig {
                forced_policies: vec!["gdpr-art32".into()],
            }))
        });
        let alpha = forced(bearer(tmp.path(), "alpha").as_str()).unwrap();
        assert_eq!(alpha.screenshot, ScreenshotAccess::BlockedByPiiPolicy);
    }

    #[test]
    fn the_ner_gate_counts_an_unreadable_config_as_detector_on() {
        let tmp = tempfile::tempdir().unwrap();
        let gate = ner_gate(tmp.path());
        assert!(!gate("alpha"), "no config, no detector");
        write_config(tmp.path(), &[("alpha", true)], true);
        assert!(!gate("alpha"));
        std::fs::write(tmp.path().join("config.json"), "{not json").unwrap();
        assert!(gate("alpha"));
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

    fn write_browser(data_dir: &Path, browser: serde_json::Value, read_only: bool) {
        let dir = data_dir.join("alpha");
        std::fs::create_dir_all(&dir).unwrap();
        let cfg: SpeedwaveUserConfig = serde_json::from_value(serde_json::json!({
            "projects": [{
                "name": "alpha",
                "dir": dir.to_string_lossy(),
                "read_only": read_only,
                "integrations": { "browser": browser },
            }],
        }))
        .unwrap();
        config::save_user_config_to(&cfg, &data_dir.join("config.json")).unwrap();
    }

    fn origin(text: &str) -> Origin {
        Origin::new(text).unwrap()
    }

    #[test]
    fn the_policy_comes_from_the_user_entry_and_read_only_makes_it_view() {
        let tmp = tempfile::tempdir().unwrap();
        let read = policy_of(tmp.path(), || Ok(None));
        assert_eq!(read("alpha"), ProjectPolicy::default(), "no config");
        let browser = serde_json::json!({
            "enabled": true,
            "level": "browse",
            "allowlist": [{ "site": "*.example.com" }, { "site": "*.co.uk" }],
        });
        write_browser(tmp.path(), browser.clone(), false);
        let policy = read("alpha");
        assert_eq!(policy.level(), BrowserLevel::Browse);
        assert!(policy.keeps(&origin("https://docs.example.com")));
        assert_eq!(
            policy
                .wire(speedwave_browser_protocol::Level::Browse)
                .1
                .rules
                .len(),
            1,
            "an invalid rule is dropped"
        );
        assert_eq!(read("beta"), ProjectPolicy::default(), "an unknown project");

        write_browser(tmp.path(), browser.clone(), true);
        let read_only = read("alpha");
        assert_eq!(read_only.level(), BrowserLevel::View);
        assert!(read_only.read_only());

        write_browser(tmp.path(), browser, false);
        let mdm = policy_of(tmp.path(), || {
            Ok(Some(managed(r#"{"access":{"read_only":true}}"#)))
        });
        assert_eq!(mdm("alpha").level(), BrowserLevel::View);
        let unreadable = policy_of(tmp.path(), || Err(anyhow::anyhow!("bad managed config")));
        assert_eq!(unreadable("alpha"), ProjectPolicy::default());
        std::fs::write(tmp.path().join("config.json"), "{not json").unwrap();
        assert_eq!(read("alpha"), ProjectPolicy::default());
    }

    #[test]
    fn the_organization_caps_the_policy_and_leaves_the_stored_settings() {
        let tmp = tempfile::tempdir().unwrap();
        write_browser(
            tmp.path(),
            serde_json::json!({
                "enabled": true,
                "level": "act",
                "consent": "relaxed",
                "allowlist": [{ "site": "https://jira.example.com", "trusted": true }],
            }),
            false,
        );
        let open = policy_of(tmp.path(), || Ok(None))("alpha");
        assert_eq!(open.level(), BrowserLevel::Act);
        let capped = policy_of(tmp.path(), || {
            Ok(Some(managed(
                r#"{"browser":{"max_level":"browse","relaxed":false,"trusted_sites":false,"sensitive_pages":["*.bank.example/admin/*"]}}"#,
            )))
        })("alpha");
        assert_eq!(capped.level(), BrowserLevel::Browse);
        assert_eq!(capped.consent(), ConsentMode::Careful);
        assert!(!capped.trusts(&origin("https://jira.example.com")));
        assert_eq!(capped.sensitive_pages().len(), 1);
        let cfg = config::load_user_config_from(&tmp.path().join("config.json")).unwrap();
        let stored = cfg
            .find_project("alpha")
            .and_then(|e| e.integrations.as_ref())
            .unwrap()
            .browser_settings();
        assert_eq!(stored.level, BrowserLevel::Act);
        assert_eq!(stored.consent, ConsentMode::Relaxed);
    }

    fn stored_sites(data_dir: &Path) -> Vec<String> {
        let cfg = config::load_user_config_from(&data_dir.join("config.json")).unwrap();
        cfg.find_project("alpha")
            .and_then(|e| e.integrations.as_ref())
            .map(|i| i.browser_settings().allowlist)
            .unwrap_or_default()
            .into_iter()
            .map(|rule| rule.site)
            .collect()
    }

    #[test]
    fn an_approval_in_ask_mode_is_stored_as_a_rule_and_in_list_mode_is_not() {
        let tmp = tempfile::tempdir().unwrap();
        let approve = approve_site(tmp.path());
        assert!(!approve("alpha", &origin("https://new.test")), "no config");
        write_browser(
            tmp.path(),
            serde_json::json!({ "enabled": true, "level": "browse", "sites": "ask" }),
            false,
        );
        assert!(approve("alpha", &origin("https://new.test")));
        assert!(!approve("alpha", &origin("https://new.test")));
        assert!(!approve("alpha", &origin("https://accounts.google.com")));
        assert!(!approve("beta", &origin("https://other.test")));
        assert_eq!(stored_sites(tmp.path()), ["https://new.test"]);
        let policy = policy_of(tmp.path(), || Ok(None))("alpha");
        assert!(policy.keeps(&origin("https://new.test")));

        write_browser(
            tmp.path(),
            serde_json::json!({ "enabled": true, "level": "browse", "sites": "list" }),
            false,
        );
        assert!(!approve("alpha", &origin("https://new.test")));
        assert!(stored_sites(tmp.path()).is_empty());
    }
}
