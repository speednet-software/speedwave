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
use speedwave_runtime::api::config;
use speedwave_runtime::api::consts;
use speedwave_runtime::api::pii_policy;
use speedwave_runtime::api::settings::{self, Effective, Limits, MachineSettings, ProjectSettings};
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
    default_project: Option<String>,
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

pub(crate) fn sync_with_default_project() {
    let machine = settings::load_machine().ok().map(|loaded| loaded.settings);
    let default = machine.as_ref().and_then(|m| m.default_project.clone());
    let enabled = machine
        .as_ref()
        .map(|m| enabled_projects(m, browser_enabled))
        .unwrap_or_default();
    let unregister = machine.is_some() && enabled.is_empty();
    let mut guard = service();
    match (enabled.is_empty(), guard.as_ref()) {
        (false, None) => match BrowserService::start(consts::data_dir(), default, enabled) {
            Ok(started) => *guard = Some(started),
            Err(e) => log::error!("browser integration failed to start: {e:#}"),
        },
        (false, Some(running)) => running.channel.set_projects(default, enabled),
        (true, Some(running)) => {
            running.channel.set_projects(default, enabled);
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
        default: Option<String>,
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
                policy_of: policy_of(),
                approve_site: approve_site(),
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
        channel.set_projects(default, enabled);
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
    let loaded = settings::load(&project).map_err(|e| e.to_string())?;
    let limits = settings::limits().map_err(|e| e.to_string())?;
    Ok(with_act_available(settings_view(&loaded, &limits)))
}

#[tauri::command]
pub fn set_browser_settings(
    project: String,
    settings: BrowserSettings,
) -> Result<BrowserSettingsView, String> {
    check_project(&project)?;
    log::info!("setting browser settings project={project}");
    let pii_active = pii_protection_active_in(&project)?;
    let shortened = crate::settings_edit::edit_project(&project, |stored| {
        store_settings(stored, settings, pii_active)
    })?;
    let loaded = settings::load(&project).map_err(|e| e.to_string())?;
    let limits = settings::limits().map_err(|e| e.to_string())?;
    let view = BrowserSettingsView {
        shortened_sites: shortened,
        ..settings_view(&loaded, &limits)
    };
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
    let default_project = settings::load_machine()
        .ok()
        .and_then(|loaded| loaded.settings.default_project);
    let enabled = default_project.as_deref().is_some_and(browser_enabled);
    let records = PairingStore::new(browser_dir(data_dir)).list();
    match guard {
        Some(running) => {
            let channel = running.channel.status();
            BrowserStatus {
                running: true,
                enabled,
                default_project,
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
            default_project,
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
        ErrorCode::NoProject => "Turn the browser integration on for the default project first.",
        ErrorCode::SessionBusy => {
            "This browser or the default project already has a Speedwave session. End it first."
        }
        _ => "The session could not be started.",
    }
    .to_string()
}

fn settings_view(loaded: &Effective<ProjectSettings>, limits: &Limits) -> BrowserSettingsView {
    let integrations = loaded.settings.integrations.clone().unwrap_or_default();
    let pii_policy_active = pii_policy::pii_protection_active(loaded.settings.policy.as_ref());
    let settings = integrations
        .browser_settings()
        .under_pii_policy(pii_policy_active);
    let global = read_only_state(loaded);
    let read_only = read_only_cause(
        global.locked,
        global.enabled,
        integrations.access_of("browser") == AccessMode::ReadOnly,
    );
    let organization = organization_limits(limits);
    let policy = limited_policy(&settings, read_only, &organization);
    BrowserSettingsView {
        effective_level: policy.level(),
        screenshot_sites: policy.screenshot_sites().to_vec(),
        locks: organization.locks(&settings),
        settings,
        read_only,
        pii_policy_active,
        organization,
        act_available: false,
        shortened_sites: Vec::new(),
    }
}

fn limited_policy(
    settings: &BrowserSettings,
    read_only: Option<ReadOnlyCause>,
    organization: &OrganizationLimits,
) -> ProjectPolicy {
    ProjectPolicy::new(settings, read_only.is_some()).limited(organization)
}

fn pii_protection_active_in(project: &str) -> Result<bool, String> {
    let loaded = settings::load(project).map_err(|e| e.to_string())?;
    Ok(pii_policy::pii_protection_active(
        loaded.settings.policy.as_ref(),
    ))
}

fn store_settings(
    stored: &mut ProjectSettings,
    settings: BrowserSettings,
    pii_active: bool,
) -> Result<Vec<ShortenedSite>, String> {
    let (settings, shortened) = settings.sites_as_origins();
    settings.validate().map_err(|e| e.to_string())?;
    let settings = settings.under_pii_policy(pii_active);
    stored
        .integrations
        .get_or_insert_with(Default::default)
        .set_browser_settings(settings);
    Ok(shortened)
}

fn organization_limits(limits: &Limits) -> OrganizationLimits {
    limits.browser.clone().unwrap_or_default()
}

fn bind_mode_name(mode: BindMode) -> &'static str {
    match mode {
        BindMode::Ipv6 => "ipv6",
        BindMode::Ipv4Fallback => "ipv4_fallback",
    }
}

fn enabled_projects(
    machine: &MachineSettings,
    is_enabled: impl Fn(&str) -> bool,
) -> BTreeSet<String> {
    machine
        .projects
        .iter()
        .filter(|entry| is_enabled(&entry.name))
        .map(|entry| entry.name.clone())
        .collect()
}

fn browser_enabled(project: &str) -> bool {
    config::resolve_integrations(project).is_ok_and(|integrations| integrations.browser)
}

fn policy_of() -> PolicyOf {
    Arc::new(|project: &str| {
        let view = settings::load(project)
            .and_then(|loaded| settings::limits().map(|limits| settings_view(&loaded, &limits)));
        policy_from(view.map_err(|e| e.to_string()))
    })
}

fn policy_from(view: Result<BrowserSettingsView, String>) -> ProjectPolicy {
    match view {
        Ok(view) => limited_policy(&view.settings, view.read_only, &view.organization),
        Err(_) => {
            log::warn!("browser settings could not be read, the project gets the view level");
            ProjectPolicy::default()
        }
    }
}

fn approve_site() -> ApproveSite {
    Arc::new(|project: &str, origin: &Origin| {
        let added = crate::settings_edit::edit_project(project, |stored| {
            Ok(approve_origin(stored, origin))
        });
        added.unwrap_or_else(|_| {
            log::error!("saving an approved browser site failed");
            false
        })
    })
}

fn approve_origin(stored: &mut ProjectSettings, origin: &Origin) -> bool {
    let mut settings = stored
        .integrations
        .as_ref()
        .map(|integrations| integrations.browser_settings())
        .unwrap_or_default();
    let approved = settings.approve(origin);
    if approved {
        stored
            .integrations
            .get_or_insert_with(Default::default)
            .set_browser_settings(settings);
    }
    approved
}

fn stage_upload(data_dir: &Path) -> StageUpload {
    let browser_dir = browser_dir(data_dir);
    Arc::new(move |project: &str, files: &[ProjectFile]| {
        let received = || {
            files
                .first()
                .map(|f| f.as_str().to_string())
                .unwrap_or_default()
        };
        let dir = settings::load_machine()
            .ok()
            .and_then(|loaded| {
                loaded
                    .settings
                    .find_project(project)
                    .map(|entry| PathBuf::from(&entry.dir))
            })
            .ok_or_else(|| (UploadRefusal::Missing, received()))?;
        upload::stage(&browser_dir, project, &dir, files)
    })
}

fn ner_gate(data_dir: &Path) -> NerGate {
    let data_dir = data_dir.to_path_buf();
    Arc::new(move |project: &str| {
        pii_policy::pii_ner_enabled_for_project_in(&data_dir, project).unwrap_or(true)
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

struct BrowserProject {
    name: String,
    screenshot: ScreenshotAccess,
}

fn authorize(data_dir: &Path) -> Authorize {
    let data_dir = data_dir.to_path_buf();
    Arc::new(move |presented: &str| bearer_project(&data_dir, presented, &browser_projects()))
}

fn browser_projects() -> Vec<BrowserProject> {
    let Ok(machine) = settings::load_machine() else {
        return Vec::new();
    };
    machine
        .settings
        .projects
        .iter()
        .filter(|entry| browser_enabled(&entry.name))
        .map(|entry| BrowserProject {
            name: entry.name.clone(),
            screenshot: screenshot_access_of(settings::load(&entry.name)),
        })
        .collect()
}

fn bearer_project(data_dir: &Path, presented: &str, projects: &[BrowserProject]) -> Option<Caller> {
    let store = SecretStore::open(data_dir).ok()?;
    let mut matched = None;
    for entry in projects {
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
        screenshot: entry.screenshot,
    })
}

fn screenshot_access_of(
    loaded: Result<Effective<ProjectSettings>, settings::SettingsError>,
) -> ScreenshotAccess {
    match loaded {
        Ok(loaded) => {
            let switch_on = loaded
                .settings
                .integrations
                .as_ref()
                .is_some_and(|i| i.browser_settings().screenshot);
            let pii_active = pii_policy::pii_protection_active(loaded.settings.policy.as_ref());
            screenshot_access(switch_on, pii_active)
        }
        Err(_) => {
            log::warn!("project settings could not be read, screenshots are blocked");
            ScreenshotAccess::BlockedByPiiPolicy
        }
    }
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
            default_project: Some("demo".into()),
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

    fn loaded(read_only: bool, policies: &[&str]) -> Effective<ProjectSettings> {
        let mut settings: ProjectSettings = serde_json::from_value(serde_json::json!({
            "read_only": read_only,
            "integrations": { "browser": { "enabled": true, "level": "browse" } },
        }))
        .unwrap();
        settings.policy = Some(config::PiiPolicyUserConfig {
            policies: policies.iter().map(|p| (*p).to_string()).collect(),
            ..Default::default()
        });
        Effective {
            settings,
            locks: settings::Locks::default(),
        }
    }

    fn limits(json: &str) -> Limits {
        serde_json::from_str(json).unwrap()
    }

    fn no_limits() -> Limits {
        Limits::default()
    }

    #[test]
    fn the_settings_view_says_whether_and_why_read_only_decides_the_level() {
        let open = settings_view(&loaded(false, &[]), &no_limits());
        assert_eq!(open.settings.level, BrowserLevel::Browse);
        assert!(!open.settings.screenshot);
        assert_eq!(open.effective_level, BrowserLevel::Browse);
        assert_eq!(open.read_only, None);
        assert!(!open.pii_policy_active);

        let project = settings_view(&loaded(true, &[]), &no_limits());
        assert_eq!(project.effective_level, BrowserLevel::View);
        assert_eq!(project.read_only, Some(ReadOnlyCause::Project));

        let mut integration = loaded(false, &[]);
        integration
            .settings
            .integrations
            .as_mut()
            .unwrap()
            .set_access("browser", AccessMode::ReadOnly);
        let view = settings_view(&integration, &no_limits());
        assert_eq!(view.read_only, Some(ReadOnlyCause::Integration));
        assert_eq!(view.effective_level, BrowserLevel::View);
    }

    fn shots_on() -> BrowserSettings {
        BrowserSettings {
            screenshot: true,
            ..BrowserSettings::default()
        }
    }

    fn browser_of(stored: &ProjectSettings) -> BrowserSettings {
        stored.integrations.as_ref().unwrap().browser_settings()
    }

    #[test]
    fn a_pasted_address_is_stored_as_its_origin_and_reported() {
        let mut stored = loaded(false, &[]).settings;
        let pasted = BrowserSettings {
            allowlist: vec![speedwave_browser_policy::SiteRule {
                site: "https://www.r-gol.com/buty?x=1#a".into(),
                build_urls: true,
                trusted: false,
                work_from_screenshots: false,
            }],
            ..BrowserSettings::default()
        };
        let shortened = store_settings(&mut stored, pasted, false).unwrap();
        assert_eq!(
            shortened,
            [ShortenedSite {
                site: "https://www.r-gol.com".into(),
                path_dropped: true,
            }]
        );
        assert_eq!(
            browser_of(&stored).allowlist[0].site,
            "https://www.r-gol.com"
        );
        assert!(browser_of(&stored).allowlist[0].build_urls);
    }

    #[test]
    fn stored_settings_are_validated_and_a_pii_policy_turns_screenshots_off() {
        let mut stored = loaded(false, &[]).settings;
        let bad = BrowserSettings {
            allowlist: vec![speedwave_browser_policy::SiteRule {
                site: "example.com/path".into(),
                build_urls: false,
                trusted: false,
                work_from_screenshots: false,
            }],
            ..BrowserSettings::default()
        };
        let err = store_settings(&mut stored, bad, false).unwrap_err();
        assert!(err.contains("\"example.com/path\""), "{err}");
        store_settings(&mut stored, shots_on(), false).unwrap();
        assert!(browser_of(&stored).screenshot);

        let mut guarded = loaded(false, &["strict"]);
        let pii_active = settings_view(&guarded, &no_limits()).pii_policy_active;
        assert!(pii_active);
        store_settings(&mut guarded.settings, shots_on(), pii_active).unwrap();
        assert!(
            !browser_of(&guarded.settings).screenshot,
            "stored off under the PII policy"
        );
        assert!(!settings_view(&guarded, &no_limits()).settings.screenshot);
    }

    #[test]
    fn the_detector_alone_blocks_screenshots() {
        let mut detector = loaded(false, &[]);
        detector.settings.policy = Some(config::PiiPolicyUserConfig {
            pii_ner_enabled: Some(true),
            ..Default::default()
        });
        store_settings(&mut detector.settings, shots_on(), true).unwrap();
        let view = settings_view(&detector, &no_limits());
        assert!(view.pii_policy_active);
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
        let mut stored = loaded(false, &[]);
        store_settings(&mut stored.settings, flagged.clone(), false).unwrap();
        let on = settings_view(&stored, &no_limits());
        assert_eq!(listed(&on), ["https://sheets.example.com"]);

        let capped = limits(r#"{"browser":{"work_from_screenshots":false}}"#);
        let organization = settings_view(&stored, &capped);
        assert!(organization.settings.allowlist[0].work_from_screenshots);
        assert!(listed(&organization).is_empty());

        let mut read_only = loaded(true, &[]);
        store_settings(&mut read_only.settings, flagged.clone(), false).unwrap();
        assert!(listed(&settings_view(&read_only, &no_limits())).is_empty());

        let mut guarded = loaded(false, &["strict"]);
        store_settings(&mut guarded.settings, flagged.clone(), true).unwrap();
        assert!(listed(&settings_view(&guarded, &no_limits())).is_empty());

        let mut no_shots = loaded(false, &[]);
        let off = BrowserSettings {
            screenshot: false,
            ..flagged
        };
        store_settings(&mut no_shots.settings, off, false).unwrap();
        assert!(listed(&settings_view(&no_shots, &no_limits())).is_empty());
    }

    #[test]
    fn the_organization_limits_show_in_the_view() {
        let capped = limits(r#"{"browser":{"max_level":"view","relaxed":false}}"#);
        let view = settings_view(&loaded(false, &[]), &capped);
        assert_eq!(view.settings.level, BrowserLevel::Browse, "stored");
        assert_eq!(view.effective_level, BrowserLevel::View);
        assert_eq!(view.organization.max_level, BrowserLevel::View);
        assert!(!view.organization.relaxed);
        assert!(view.organization.trusted_sites);
        assert_eq!(
            settings_view(&loaded(false, &[]), &no_limits()).organization,
            OrganizationLimits::default()
        );
    }

    #[test]
    fn only_projects_the_predicate_accepts_are_served() {
        let machine: MachineSettings = serde_json::from_value(serde_json::json!({
            "projects": [
                { "name": "alpha", "dir": "/tmp/alpha" },
                { "name": "beta", "dir": "/tmp/beta" },
                { "name": "gamma", "dir": "/tmp/gamma" },
            ],
        }))
        .unwrap();
        assert_eq!(
            enabled_projects(&machine, |name| name != "beta"),
            BTreeSet::from(["alpha".to_string(), "gamma".to_string()])
        );
        assert!(enabled_projects(&machine, |_| false).is_empty());
    }

    fn bearer(data_dir: &Path, project: &str) -> String {
        let store = SecretStore::open(data_dir).unwrap();
        speedwave_runtime::api::compose::browser_endpoint_bearer(&store, project).unwrap()
    }

    fn served(names: &[&str]) -> Vec<BrowserProject> {
        names
            .iter()
            .map(|name| BrowserProject {
                name: (*name).to_string(),
                screenshot: ScreenshotAccess::Disabled,
            })
            .collect()
    }

    #[test]
    fn a_bearer_resolves_only_to_its_own_served_project() {
        let tmp = tempfile::tempdir().unwrap();
        let alpha = bearer(tmp.path(), "alpha");
        let beta = bearer(tmp.path(), "beta");
        assert_ne!(alpha, beta);
        let check = |presented: &str, projects: &[BrowserProject]| {
            bearer_project(tmp.path(), presented, projects).map(|caller| caller.project)
        };
        let only_alpha = served(&["alpha"]);
        assert_eq!(check(&alpha, &only_alpha).as_deref(), Some("alpha"));
        assert_eq!(check(&beta, &only_alpha), None, "the integration is off");
        assert_eq!(check("", &only_alpha), None);
        assert_eq!(check(&format!("{alpha}x"), &only_alpha), None);
        let both = served(&["alpha", "beta"]);
        assert_eq!(check(&beta, &both).as_deref(), Some("beta"));
        assert_eq!(check(&alpha, &both).as_deref(), Some("alpha"));
        assert_eq!(check(&alpha, &[]), None, "no project is served");
    }

    fn with_browser(
        screenshot: bool,
        policy: Option<config::PiiPolicyUserConfig>,
    ) -> Effective<ProjectSettings> {
        let mut stored = loaded(false, &[]);
        stored.settings.policy = policy;
        let integrations = stored
            .settings
            .integrations
            .get_or_insert_with(Default::default);
        let mut browser = integrations.browser_settings();
        browser.screenshot = screenshot;
        integrations.set_browser_settings(browser);
        stored
    }

    #[test]
    fn the_screenshot_switch_is_off_by_default_and_a_pii_policy_wins() {
        let unset = loaded(false, &[]);
        let switched_off = with_browser(false, None);
        let on = with_browser(true, None);
        assert_eq!(screenshot_access_of(Ok(unset)), ScreenshotAccess::Disabled);
        assert_eq!(
            screenshot_access_of(Ok(switched_off)),
            ScreenshotAccess::Disabled
        );
        assert_eq!(screenshot_access_of(Ok(on)), ScreenshotAccess::Enabled);

        let blocked = ScreenshotAccess::BlockedByPiiPolicy;
        let detector = with_browser(
            true,
            Some(config::PiiPolicyUserConfig {
                pii_ner_enabled: Some(true),
                ..Default::default()
            }),
        );
        assert_eq!(screenshot_access_of(Ok(detector)), blocked);
        let chosen = with_browser(
            true,
            Some(config::PiiPolicyUserConfig {
                policies: vec!["gdpr-art32".into()],
                ..Default::default()
            }),
        );
        assert_eq!(screenshot_access_of(Ok(chosen)), blocked);
        assert_eq!(
            screenshot_access_of(Err(settings::SettingsError::UnknownProject("alpha".into()))),
            blocked
        );
    }

    #[test]
    fn the_ner_gate_counts_an_unreadable_settings_file_as_detector_on() {
        let tmp = tempfile::tempdir().unwrap();
        let gate = ner_gate(tmp.path());
        assert!(!gate("alpha"), "no settings, no detector");
        std::fs::write(tmp.path().join("settings.json"), "{not json").unwrap();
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

    fn origin(text: &str) -> Origin {
        Origin::new(text).unwrap()
    }

    fn browser_loaded(browser: serde_json::Value, read_only: bool) -> Effective<ProjectSettings> {
        Effective {
            settings: serde_json::from_value(serde_json::json!({
                "read_only": read_only,
                "integrations": { "browser": browser },
            }))
            .unwrap(),
            locks: settings::Locks::default(),
        }
    }

    fn policy_for(loaded: &Effective<ProjectSettings>, limits: &Limits) -> ProjectPolicy {
        policy_from(Ok(settings_view(loaded, limits)))
    }

    #[test]
    fn the_policy_comes_from_the_settings_and_read_only_makes_it_view() {
        assert_eq!(
            policy_from(Err("unreadable".into())),
            ProjectPolicy::default()
        );
        let browser = serde_json::json!({
            "enabled": true,
            "level": "browse",
            "allowlist": [{ "site": "*.example.com" }, { "site": "*.co.uk" }],
        });
        let policy = policy_for(&browser_loaded(browser.clone(), false), &no_limits());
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
        let read_only = policy_for(&browser_loaded(browser, true), &no_limits());
        assert_eq!(read_only.level(), BrowserLevel::View);
    }

    #[test]
    fn the_organization_caps_the_policy_and_leaves_the_stored_settings() {
        let stored = browser_loaded(
            serde_json::json!({
                "enabled": true,
                "level": "act",
                "consent": "relaxed",
                "allowlist": [{ "site": "https://jira.example.com", "trusted": true }],
            }),
            false,
        );
        let open = policy_for(&stored, &no_limits());
        assert_eq!(open.level(), BrowserLevel::Act);
        let capped = policy_for(
            &stored,
            &limits(
                r#"{"browser":{"max_level":"browse","relaxed":false,"trusted_sites":false,"sensitive_pages":["*.bank.example/admin/*"]}}"#,
            ),
        );
        assert_eq!(capped.level(), BrowserLevel::Browse);
        assert_eq!(capped.consent(), ConsentMode::Careful);
        assert!(!capped.trusts(&origin("https://jira.example.com")));
        assert_eq!(capped.sensitive_pages().len(), 1);
        assert_eq!(browser_of(&stored.settings).level, BrowserLevel::Act);
        assert_eq!(browser_of(&stored.settings).consent, ConsentMode::Relaxed);
    }

    fn sites_of(stored: &ProjectSettings) -> Vec<String> {
        browser_of(stored)
            .allowlist
            .into_iter()
            .map(|rule| rule.site)
            .collect()
    }

    #[test]
    fn an_approval_in_ask_mode_is_stored_as_a_rule_and_in_list_mode_is_not() {
        let mut stored = browser_loaded(
            serde_json::json!({ "enabled": true, "level": "browse", "sites": "ask" }),
            false,
        )
        .settings;
        assert!(approve_origin(&mut stored, &origin("https://new.test")));
        assert!(!approve_origin(&mut stored, &origin("https://new.test")));
        assert!(!approve_origin(
            &mut stored,
            &origin("https://accounts.google.com")
        ));
        assert_eq!(sites_of(&stored), ["https://new.test"]);

        let mut listed = browser_loaded(
            serde_json::json!({ "enabled": true, "level": "browse", "sites": "list" }),
            false,
        )
        .settings;
        assert!(!approve_origin(&mut listed, &origin("https://new.test")));
        assert!(sites_of(&listed).is_empty());
    }
}
