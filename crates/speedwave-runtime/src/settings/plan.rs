use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::applied::{self, AppliedState, Verdict};
use super::error::SettingsError;
use super::managed::{self, Managed};
use crate::bundle::BundleManifest;
use crate::compose::{Fingerprints, HostBridgesInfo};
use crate::config::{ResolvedClaudeConfig, ResolvedIntegrationsConfig};
use crate::runtime::LockedRuntime;

pub(super) const NEXT_START: &str = "applies at the next start";
const FAILED_START: &str = "the last start failed";

/// Identity of a plan, a hash of its content.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct PlanId(String);

/// Why a service needs a restart.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct RestartNeeded {
    /// Reason.
    pub reason: String,
}

/// Plan of one compose service.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct ServicePlan {
    /// Compose service name.
    pub service: String,
    /// Set when the running service differs from the settings.
    pub restart_needed: Option<RestartNeeded>,
}

/// One changed input of one service.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct Change {
    /// Compose service name.
    pub service: String,
    /// Name of the input.
    pub input: String,
}

/// What applying the settings of a project would do.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    /// Identity of this plan.
    pub id: PlanId,
    /// Whether the project's stack runs.
    pub stack_running: bool,
    /// Set when no stack runs and the settings wait for a start.
    pub note: Option<String>,
    /// One entry per compose service.
    pub services: Vec<ServicePlan>,
    /// Every changed input.
    pub changes: Vec<Change>,
    /// Whether the running claude still lacks the LLM provider of the settings.
    pub provider_pending: bool,
}

impl Plan {
    /// Services that wait for a restart because a host process they reach changed its address.
    pub fn host_address_services(&self) -> Vec<String> {
        if !self.stack_running {
            return Vec::new();
        }
        self.services
            .iter()
            .filter(|plan| plan.restart_needed.is_some())
            .filter(|plan| {
                self.changes.iter().any(|change| {
                    change.service == plan.service
                        && crate::compose::is_host_address_input(&change.input)
                })
            })
            .map(|plan| plan.service.clone())
            .collect()
    }
}

pub(super) trait StackProbe {
    fn runs(&self, project: &str) -> bool;
}

pub(super) struct RuntimeProbe<'a>(pub(super) &'a LockedRuntime);

impl StackProbe for RuntimeProbe<'_> {
    fn runs(&self, project: &str) -> bool {
        crate::runtime::project_stack_runs(self.0, project)
    }
}

pub(super) struct Env<'a> {
    pub(super) data_dir: &'a Path,
    pub(super) bridges: &'a HostBridgesInfo,
    pub(super) bundle: &'a BundleManifest,
    pub(super) managed: Option<&'a Managed>,
}

pub(super) struct ProjectInputs {
    pub(super) dir: String,
    pub(super) resolved: ResolvedClaudeConfig,
    pub(super) integrations: ResolvedIntegrationsConfig,
}

pub(super) type Influence = BTreeMap<String, BTreeSet<String>>;

pub(super) struct Computed {
    pub(super) services: Vec<ServicePlan>,
    pub(super) changes: Vec<Change>,
    pub(super) id: PlanId,
}

type Stamps = Vec<(PathBuf, Option<(SystemTime, u64)>)>;
type Key = (Stamps, String);
type Slot = Mutex<Option<(Key, Fingerprints)>>;

type Memo = Mutex<BTreeMap<String, &'static Slot>>;

static MEMO: Memo = Mutex::new(BTreeMap::new());
static WITHOUT_ORGANIZATION: Memo = Mutex::new(BTreeMap::new());

/// Plans the settings of a project against what it last applied.
pub fn plan(project: &str) -> Result<Plan, SettingsError> {
    plan_with(project, &crate::compose::host_bridges_from_disk(project))
}

/// Plans the settings of a project with the given live host bridges.
pub fn plan_with(project: &str, bridges: &HostBridgesInfo) -> Result<Plan, SettingsError> {
    let bundle = crate::bundle::load_current_bundle_manifest()
        .map_err(|error| SettingsError::invalid(Path::new(project), error))?;
    let env = Env {
        data_dir: crate::consts::data_dir(),
        bridges,
        bundle: &bundle,
        managed: None,
    };
    plan_in(
        &env,
        project,
        &RuntimeProbe(&crate::runtime::detect_runtime()),
    )
}

pub(super) fn plan_in(
    env: &Env<'_>,
    project: &str,
    probe: &dyn StackProbe,
) -> Result<Plan, SettingsError> {
    Ok(compute(env, project)?.into_plan(probe.runs(project)))
}

pub(super) fn compute(env: &Env<'_>, project: &str) -> Result<Computed, SettingsError> {
    let current = current_fingerprints(env, project)?;
    let state = applied::read(env.data_dir, project);
    Ok(assemble(current, state.as_ref()))
}

pub(super) fn assemble(current: Fingerprints, state: Option<&AppliedState>) -> Computed {
    let mut services = Vec::new();
    let mut changes = Vec::new();
    for (service, inputs) in &current {
        let failed = state.is_some_and(|state| state.failures.contains(service));
        let verdict = applied::verdict(state.map(|state| &state.services), service, inputs);
        let reason = match (&verdict, failed) {
            (_, true) => Some(FAILED_START.to_string()),
            (Verdict::Same, false) => None,
            (Verdict::Missing, false) => Some(applied::MISSING_ENTRY.to_string()),
            (Verdict::Changed(names), false) => Some(format!("changed: {}", names.join(", "))),
        };
        if let Verdict::Changed(names) = verdict {
            changes.extend(names.into_iter().map(|input| Change {
                service: service.clone(),
                input,
            }));
        }
        services.push(ServicePlan {
            service: service.clone(),
            restart_needed: reason.map(|reason| RestartNeeded { reason }),
        });
    }
    let id = plan_id(&services, &changes);
    Computed {
        services,
        changes,
        id,
    }
}

impl Computed {
    fn into_plan(self, stack_running: bool) -> Plan {
        let waiting = self
            .services
            .iter()
            .any(|plan| plan.restart_needed.is_some());
        let note = (waiting && !stack_running).then(|| NEXT_START.to_string());
        let provider_pending = self
            .changes
            .iter()
            .any(|change| crate::compose::is_claude_provider_input(&change.service, &change.input));
        Plan {
            id: self.id,
            stack_running,
            note,
            services: self.services,
            changes: self.changes,
            provider_pending,
        }
    }
}

fn plan_id(services: &[ServicePlan], changes: &[Change]) -> PlanId {
    let content = serde_json::json!({
        "services": services,
        "changes": changes,
    });
    let digest = Sha256::digest(content.to_string().as_bytes());
    PlanId(speedwave_crypto::hex_encode(&digest))
}

pub(super) fn current_fingerprints(
    env: &Env<'_>,
    project: &str,
) -> Result<Fingerprints, SettingsError> {
    let slot = slot_of(&MEMO, project);
    let key = (watched_stamps(env.data_dir, project)?, identity_of(env));
    memoized(slot, key, || collect(env, project))
}

fn memoized<E>(
    slot: &Slot,
    key: Key,
    compute: impl FnOnce() -> Result<Fingerprints, E>,
) -> Result<Fingerprints, E> {
    let mut held = slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let cached = held
        .as_ref()
        .filter(|(seen, _)| *seen == key)
        .map(|(_, value)| value.clone());
    match cached {
        Some(value) => Ok(value),
        None => compute().inspect(|value| {
            *held = Some((key, value.clone()));
        }),
    }
}

fn identity_of(env: &Env<'_>) -> String {
    identity_with(env, &crate::host_mcp_process::probe::is_pid_alive)
}

fn identity_with(env: &Env<'_>, alive: &dyn Fn(u32) -> bool) -> String {
    let mut hasher = Sha256::new();
    hasher.update(serde_json::to_string(env.bundle).unwrap_or_default());
    for bridge in &env.bridges.bridges {
        for part in [
            bridge.plugin_slug.as_str(),
            &bridge.port.to_string(),
            &bridge.auth_token,
            &bridge.url_env,
            &bridge.token_env,
        ] {
            hasher.update(part);
            hasher.update([0u8]);
        }
    }
    if let Some(managed) = env.managed {
        hasher.update(format!("{managed:?}"));
    }
    hasher.update(crate::resources::resolved_vm_memory_gib().to_le_bytes());
    for alive in host_workers_alive(env.data_dir, alive) {
        hasher.update([u8::from(alive)]);
    }
    speedwave_crypto::hex_encode(&hasher.finalize())
}

fn host_worker_locks(
    data_dir: &Path,
) -> [(PathBuf, crate::host_mcp_process::lock::LockService); 3] {
    use crate::host_mcp_process::lock::LockService;
    [
        (
            data_dir.join(crate::consts::MCP_OS_LOCK_FILE),
            LockService::McpOs,
        ),
        (
            data_dir.join(crate::consts::PII_NER_LOCK_FILE),
            LockService::PiiNer,
        ),
        (
            data_dir
                .join(speedwave_browser_protocol::BROWSER_SUBDIR)
                .join(crate::consts::BROWSER_MCP_LOCK_FILE),
            LockService::BrowserMcp,
        ),
    ]
}

fn host_workers_alive(data_dir: &Path, alive: &dyn Fn(u32) -> bool) -> Vec<bool> {
    host_worker_locks(data_dir)
        .into_iter()
        .map(|(path, service)| {
            crate::host_mcp_process::lock::read(&path, service).is_some_and(|lock| alive(lock.pid))
        })
        .collect()
}

fn slot_of(memo: &'static Memo, project: &str) -> &'static Slot {
    let mut slots = memo.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    slots
        .entry(project.to_string())
        .or_insert_with(|| Box::leak(Box::new(Mutex::new(None))))
}

fn collect(env: &Env<'_>, project: &str) -> Result<Fingerprints, SettingsError> {
    fingerprints_of(env, project, &load_project(env, project)?)
}

fn fingerprints_of(
    env: &Env<'_>,
    project: &str,
    inputs: &ProjectInputs,
) -> Result<Fingerprints, SettingsError> {
    crate::compose::input_fingerprints(
        env.data_dir,
        project,
        &inputs.dir,
        &inputs.resolved,
        &inputs.integrations,
        crate::compose::RenderInputs {
            bridges: env.bridges,
            bundle_manifest: env.bundle,
        },
    )
    .map_err(|error| SettingsError::invalid(Path::new(project), error))
}

pub(super) fn organization_influence(
    env: &Env<'_>,
    project: &str,
    current: &Fingerprints,
) -> Result<Influence, SettingsError> {
    without_organization(env, project).map(|without| influence_between(current, &without))
}

fn without_organization(env: &Env<'_>, project: &str) -> Result<Fingerprints, SettingsError> {
    let slot = slot_of(&WITHOUT_ORGANIZATION, project);
    let key = (watched_stamps(env.data_dir, project)?, identity_of(env));
    memoized(slot, key, || collect_without_organization(env, project))
}

fn collect_without_organization(
    env: &Env<'_>,
    project: &str,
) -> Result<Fingerprints, SettingsError> {
    fingerprints_of(
        env,
        project,
        &load_project_under(env.data_dir, project, &Managed::default())?,
    )
}

fn influence_between(current: &Fingerprints, without_organization: &Fingerprints) -> Influence {
    current
        .iter()
        .map(|(service, inputs)| {
            let influenced = inputs
                .iter()
                .filter(|(name, hash)| {
                    without_organization
                        .get(service)
                        .and_then(|without| without.get(*name))
                        != Some(*hash)
                })
                .map(|(name, _)| name.clone())
                .collect();
            (service.clone(), influenced)
        })
        .collect()
}

pub(super) fn load_project(env: &Env<'_>, project: &str) -> Result<ProjectInputs, SettingsError> {
    let organization: Cow<'_, Managed> = match env.managed {
        Some(managed) => Cow::Borrowed(managed),
        None => Cow::Owned(managed::load(env.data_dir)?),
    };
    load_project_under(env.data_dir, project, &organization)
}

fn load_project_under(
    data_dir: &Path,
    project: &str,
    organization: &Managed,
) -> Result<ProjectInputs, SettingsError> {
    let layers = super::layers_with(data_dir, organization, project)?;
    let dir = layers
        .machine
        .settings
        .find_project(project)
        .ok_or_else(|| SettingsError::UnknownProject(project.to_string()))?
        .dir
        .clone();
    let (resolved, integrations) = crate::config::resolve_layers(data_dir, project, &layers)
        .map_err(|error| SettingsError::invalid(Path::new(project), error))?;
    Ok(ProjectInputs {
        dir,
        resolved,
        integrations,
    })
}

fn watched_stamps(data_dir: &Path, project: &str) -> Result<Stamps, SettingsError> {
    let mut roots = vec![
        super::io::machine_path(data_dir),
        super::io::project_path(data_dir, project)?,
        data_dir.join("secrets").join(project),
        data_dir.join("secret-store.key"),
        crate::compose::resolve_tokens_dir_in(data_dir, project),
        crate::plugin::plugins_base_dir_in(data_dir),
        crate::plugin::plugin_state_base_in(data_dir),
    ];
    roots.extend(host_worker_locks(data_dir).map(|(path, _)| path));
    if let Ok(Some(source)) = crate::managed_config::policy_source(data_dir) {
        roots.push(source.path);
    }
    if let Some(repo_file) = repo_file_of(data_dir, project) {
        roots.push(repo_file);
    }
    let mut stamps = Vec::new();
    for root in roots {
        stamp_tree(&root, &mut stamps);
    }
    stamps.sort();
    Ok(stamps)
}

fn repo_file_of(data_dir: &Path, project: &str) -> Option<PathBuf> {
    let machine = super::load_machine_in(data_dir).ok()?;
    let registered = machine.settings.find_project(project)?;
    Some(Path::new(&registered.dir).join(".speedwave.json"))
}

fn stamp_tree(path: &Path, stamps: &mut Stamps) {
    let metadata = std::fs::symlink_metadata(path).ok();
    stamps.push((
        path.to_path_buf(),
        metadata
            .as_ref()
            .and_then(|m| Some((m.modified().ok()?, m.len()))),
    ));
    let entries = metadata
        .is_some_and(|m| m.is_dir())
        .then(|| std::fs::read_dir(path).ok())
        .flatten();
    for entry in entries.into_iter().flatten().flatten() {
        stamp_tree(&entry.path(), stamps);
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test code asserts via unwrap")]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::collections::BTreeSet;

    #[test]
    fn a_plan_id_survives_a_round_trip_through_json() {
        let id = plan_id(&[], &[]);

        let json = serde_json::to_string(&id).unwrap();
        let back: PlanId = serde_json::from_str(&json).unwrap();

        assert_eq!(back, id);
    }

    fn plan_of(running: bool, waiting: &[&str], changes: &[(&str, &str)]) -> Plan {
        let services: Vec<ServicePlan> = ["claude", "mcp-hub", "proxy"]
            .iter()
            .map(|service| ServicePlan {
                service: service.to_string(),
                restart_needed: waiting.contains(service).then(|| RestartNeeded {
                    reason: "settings changed".into(),
                }),
            })
            .collect();
        let changes: Vec<Change> = changes
            .iter()
            .map(|(service, input)| Change {
                service: service.to_string(),
                input: input.to_string(),
            })
            .collect();
        Plan {
            id: plan_id(&services, &changes),
            stack_running: running,
            note: None,
            services,
            changes,
            provider_pending: false,
        }
    }

    #[test]
    fn a_service_waiting_only_for_a_host_process_address_is_selected() {
        let plan = plan_of(
            true,
            &["claude", "mcp-hub"],
            &[
                ("mcp-hub", "mcp-os process address"),
                ("claude", "browser process address"),
            ],
        );

        assert_eq!(plan.host_address_services(), vec!["claude", "mcp-hub"]);
    }

    #[test]
    fn a_host_bridge_of_a_plugin_counts_as_a_host_process_address() {
        let plan = plan_of(true, &["mcp-hub"], &[("mcp-hub", "host bridge acme")]);

        assert_eq!(plan.host_address_services(), vec!["mcp-hub"]);
    }

    #[test]
    fn a_service_with_a_user_change_next_to_an_address_change_is_selected_whole() {
        let plan = plan_of(
            true,
            &["mcp-hub"],
            &[
                ("mcp-hub", "mcp-os process address"),
                ("mcp-hub", "access mode"),
            ],
        );

        assert_eq!(plan.host_address_services(), vec!["mcp-hub"]);
    }

    #[test]
    fn a_user_change_in_another_service_is_left_waiting() {
        let plan = plan_of(
            true,
            &["mcp-hub", "proxy"],
            &[
                ("mcp-hub", "mcp-os process address"),
                ("proxy", "proxy configuration"),
            ],
        );

        assert_eq!(plan.host_address_services(), vec!["mcp-hub"]);
    }

    #[test]
    fn a_user_change_alone_selects_nothing() {
        let plan = plan_of(true, &["proxy"], &[("proxy", "proxy configuration")]);

        assert!(plan.host_address_services().is_empty());
    }

    #[test]
    fn a_plan_without_changes_selects_nothing() {
        assert!(plan_of(true, &[], &[]).host_address_services().is_empty());
    }

    #[test]
    fn a_stopped_stack_selects_nothing() {
        let plan = plan_of(
            false,
            &["mcp-hub"],
            &[("mcp-hub", "mcp-os process address")],
        );

        assert!(plan.host_address_services().is_empty());
    }

    fn prints(entries: &[(&str, &[(&str, &str)])]) -> Fingerprints {
        entries
            .iter()
            .map(|(service, inputs)| {
                (
                    service.to_string(),
                    inputs
                        .iter()
                        .map(|(name, hash)| (name.to_string(), hash.to_string()))
                        .collect(),
                )
            })
            .collect()
    }

    fn reason_of<'a>(plan: &'a Plan, service: &str) -> Option<&'a str> {
        plan.services
            .iter()
            .find(|entry| entry.service == service)
            .unwrap()
            .restart_needed
            .as_ref()
            .map(|needed| needed.reason.as_str())
    }

    fn build(current: &Fingerprints, applied: Option<&Fingerprints>, running: bool) -> Plan {
        let state = applied.map(|services| AppliedState {
            services: services.clone(),
            ..Default::default()
        });
        assemble(current.clone(), state.as_ref()).into_plan(running)
    }

    struct Probe(bool);

    impl StackProbe for Probe {
        fn runs(&self, _project: &str) -> bool {
            self.0
        }
    }

    #[test]
    fn a_changed_llm_provider_of_claude_is_pending() {
        let before = prints(&[
            ("claude", &[("LLM provider", "1")]),
            ("proxy", &[("LLM provider keys", "1")]),
        ]);
        let after = prints(&[
            ("claude", &[("LLM provider", "2")]),
            ("proxy", &[("LLM provider keys", "2")]),
        ]);

        assert!(build(&after, Some(&before), true).provider_pending);
    }

    #[test]
    fn a_git_host_change_of_claude_and_proxy_is_not_a_pending_provider() {
        let before = prints(&[
            ("claude", &[("git hosts", "1"), ("LLM provider", "1")]),
            ("proxy", &[("git hosts", "1")]),
        ]);
        let after = prints(&[
            ("claude", &[("git hosts", "2"), ("LLM provider", "1")]),
            ("proxy", &[("git hosts", "2")]),
        ]);

        let plan = build(&after, Some(&before), true);

        assert!(!plan.changes.is_empty());
        assert!(!plan.provider_pending);
    }

    #[test]
    fn equal_fingerprints_need_no_restart() {
        let current = prints(&[("claude", &[("PII policy", "1")]), ("proxy", &[])]);

        let plan = build(&current, Some(&current), true);

        assert!(plan.services.iter().all(|s| s.restart_needed.is_none()));
        assert!(plan.changes.is_empty());
        assert_eq!(plan.note, None);
    }

    #[test]
    fn a_changed_input_names_itself_for_its_service_only() {
        let applied = prints(&[
            ("claude", &[("PII policy", "1"), ("resource limits", "5")]),
            ("proxy", &[("PII policy", "1")]),
        ]);
        let current = prints(&[
            ("claude", &[("PII policy", "2"), ("resource limits", "5")]),
            ("proxy", &[("PII policy", "1")]),
        ]);

        let plan = build(&current, Some(&applied), true);

        assert_eq!(reason_of(&plan, "claude"), Some("changed: PII policy"));
        assert_eq!(reason_of(&plan, "proxy"), None);
        assert_eq!(
            plan.changes,
            [Change {
                service: "claude".into(),
                input: "PII policy".into()
            }]
        );
    }

    #[test]
    fn a_service_without_an_applied_entry_is_an_error_state_not_no_change() {
        let current = prints(&[("claude", &[]), ("proxy", &[])]);
        let applied = prints(&[("claude", &[])]);

        let none = build(&current, None, true);
        let partial = build(&current, Some(&applied), true);

        assert_eq!(reason_of(&none, "claude"), Some("no entry in applied.json"));
        assert_eq!(reason_of(&partial, "claude"), None);
        assert_eq!(
            reason_of(&partial, "proxy"),
            Some("no entry in applied.json")
        );
    }

    #[test]
    fn without_a_running_stack_a_pending_change_waits_for_the_next_start() {
        let applied = prints(&[("claude", &[("a", "1")])]);
        let current = prints(&[("claude", &[("a", "2")])]);

        let stopped = build(&current, Some(&applied), false);
        let running = build(&current, Some(&applied), true);
        let unchanged = build(&applied, Some(&applied), false);

        assert_eq!(stopped.note.as_deref(), Some("applies at the next start"));
        assert_eq!(running.note, None);
        assert_eq!(unchanged.note, None);
    }

    #[test]
    fn a_recorded_failure_keeps_the_service_pending_with_its_reason() {
        let applied = prints(&[("claude", &[("a", "1")]), ("proxy", &[("a", "1")])]);
        let state = AppliedState {
            services: applied.clone(),
            failures: BTreeSet::from(["proxy".to_string()]),
            ..Default::default()
        };

        let plan = assemble(applied, Some(&state)).into_plan(true);

        assert_eq!(
            plan.services[1]
                .restart_needed
                .as_ref()
                .map(|r| r.reason.as_str()),
            Some("the last start failed")
        );
        assert_eq!(plan.services[0].restart_needed, None);
    }

    #[test]
    fn restart_needed_serializes_to_null_or_an_object_with_a_reason() {
        let applied = prints(&[("claude", &[("a", "1")]), ("proxy", &[])]);
        let current = prints(&[("claude", &[("a", "2")]), ("proxy", &[])]);

        let plan = build(&current, Some(&applied), true);
        let json = serde_json::to_value(&plan).unwrap();

        assert_eq!(
            json["services"][0]["restart_needed"]["reason"],
            "changed: a"
        );
        assert!(json["services"][1]["restart_needed"].is_null());
    }

    #[test]
    fn the_plan_id_is_stable_and_follows_what_the_plan_shows() {
        let applied = prints(&[("claude", &[("a", "1"), ("b", "1")])]);
        let current = prints(&[("claude", &[("a", "2"), ("b", "1")])]);
        let other_input = prints(&[("claude", &[("a", "1"), ("b", "2")])]);
        let same_names_new_hash = prints(&[("claude", &[("a", "3"), ("b", "1")])]);

        let first = build(&current, Some(&applied), true).id;

        assert_eq!(first, build(&current, Some(&applied), true).id);
        assert_eq!(first, build(&same_names_new_hash, Some(&applied), true).id);
        assert_ne!(first, build(&other_input, Some(&applied), true).id);
        assert_ne!(first, build(&current, Some(&current), true).id);
    }

    #[test]
    fn plan_in_reads_the_probe_and_reports_an_unknown_project() {
        let dir = tempfile::tempdir().unwrap();
        let bundle = BundleManifest::for_tests("t");
        let bridges = HostBridgesInfo::default();
        let env = Env {
            data_dir: dir.path(),
            bridges: &bridges,
            bundle: &bundle,
            managed: None,
        };

        let error = plan_in(&env, "absent", &Probe(true)).unwrap_err();

        assert!(matches!(error, SettingsError::UnknownProject(_)));
    }

    #[test]
    fn a_memoized_value_is_reused_until_the_stamps_change() {
        let slot: Slot = Mutex::new(None);
        let calls = Cell::new(0);
        let compute = || -> Result<Fingerprints, ()> {
            calls.set(calls.get() + 1);
            Ok(prints(&[("claude", &[])]))
        };
        let stamp = |len| -> Key {
            (
                vec![(PathBuf::from("f"), Some((SystemTime::UNIX_EPOCH, len)))],
                String::new(),
            )
        };

        memoized(&slot, stamp(1), compute).unwrap();
        memoized(&slot, stamp(1), compute).unwrap();
        assert_eq!(calls.get(), 1);

        memoized(&slot, stamp(2), compute).unwrap();
        assert_eq!(calls.get(), 2);

        memoized(&slot, (stamp(2).0, "bridges moved".to_string()), compute).unwrap();
        assert_eq!(calls.get(), 3);
    }

    #[test]
    fn the_identity_follows_bridges_bundle_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let bundle = BundleManifest::for_tests("one");
        let other_bundle = BundleManifest::for_tests("two");
        let empty = HostBridgesInfo::default();
        let bridged = HostBridgesInfo {
            bridges: vec![crate::compose::HostBridgeRegistration {
                plugin_slug: "p".to_string(),
                port: 1,
                auth_token: "t".to_string(),
                url_env: "U".to_string(),
                token_env: "T".to_string(),
            }],
        };
        let identity = |bridges: &HostBridgesInfo, bundle: &BundleManifest| {
            identity_of(&Env {
                data_dir: dir.path(),
                bridges,
                bundle,
                managed: None,
            })
        };

        assert_eq!(identity(&empty, &bundle), identity(&empty, &bundle));
        assert_ne!(identity(&empty, &bundle), identity(&bridged, &bundle));
        assert_ne!(identity(&empty, &bundle), identity(&empty, &other_bundle));
    }

    #[test]
    fn a_host_worker_that_dies_changes_the_identity() {
        use crate::host_mcp_process::lock::{LockFile, LockService};
        let dir = tempfile::tempdir().unwrap();
        let lock = LockFile::new(LockService::McpOs, 4242, 5000, "t".to_string());
        std::fs::write(
            dir.path().join(crate::consts::MCP_OS_LOCK_FILE),
            serde_json::to_vec(&lock).unwrap(),
        )
        .unwrap();
        let bundle = BundleManifest::for_tests("one");
        let bridges = HostBridgesInfo::default();
        let env = Env {
            data_dir: dir.path(),
            bridges: &bridges,
            bundle: &bundle,
            managed: None,
        };

        let alive = identity_with(&env, &|_| true);
        let dead = identity_with(&env, &|_| false);

        assert_ne!(alive, dead);
        assert_eq!(dead, identity_with(&env, &|pid| pid == 1));
    }

    #[test]
    fn a_failed_computation_is_not_memoized() {
        let slot: Slot = Mutex::new(None);
        let stamps: Key = (vec![], String::new());

        let failed = memoized(&slot, stamps.clone(), || Err::<Fingerprints, _>("boom"));
        let calls = Cell::new(0);
        let ok = memoized(&slot, stamps, || -> Result<Fingerprints, &str> {
            calls.set(1);
            Ok(Fingerprints::new())
        });

        assert!(failed.is_err());
        assert!(ok.is_ok());
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn touching_a_watched_file_changes_the_stamps() {
        let dir = tempfile::tempdir().unwrap();
        let before = watched_stamps(dir.path(), "p").unwrap();
        std::fs::write(super::super::io::machine_path(dir.path()), "{}").unwrap();

        let after = watched_stamps(dir.path(), "p").unwrap();

        assert_ne!(before, after);
    }

    fn failure_of_a_project_read_under(project: &str, organization: Managed) -> String {
        let mut fixture = super::super::test_support::Fixture::new(project, &[]);
        fixture.organization = organization;
        compute(&fixture.env(), project)
            .map(|_| ())
            .unwrap_err()
            .to_string()
    }

    #[test]
    fn an_invalid_organization_telemetry_policy_fails_the_read_of_a_project() {
        let organization = Managed {
            machine: Some(serde_json::json!({"telemetry": {"enabled": true}})),
            ..Managed::default()
        };

        let error = failure_of_a_project_read_under("org-telemetry", organization);

        assert!(
            error.contains("the organization telemetry policy cannot be applied"),
            "{error}"
        );
    }

    #[test]
    fn an_invalid_organization_pii_policy_fails_the_read_of_a_project() {
        let organization = Managed {
            projects: Some(serde_json::json!({"policy": {"policies": ["no-such-policy"]}})),
            ..Managed::default()
        };

        let error = failure_of_a_project_read_under("org-pii", organization);

        assert!(error.contains("no-such-policy"), "{error}");
    }
}
