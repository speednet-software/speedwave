use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use serde::Serialize;
use sha2::{Digest, Sha256};

use super::applied::{self, Verdict};
use super::error::SettingsError;
use crate::compose::Fingerprints;

const NEXT_START: &str = "zadziała przy następnym starcie";

/// Identity of a plan, a hash of its content.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct PlanId(String);

/// Why a service needs a restart.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct RestartNeeded {
    /// Polish reason.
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
    /// Polish name of the input.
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
}

/// Tells whether a project's stack runs.
pub(super) trait StackProbe {
    fn runs(&self, project: &str) -> bool;
}

struct EngineProbe;

impl StackProbe for EngineProbe {
    fn runs(&self, project: &str) -> bool {
        crate::runtime::project_stack_runs(&crate::runtime::detect_runtime(), project)
    }
}

type Stamps = Vec<(PathBuf, Option<(SystemTime, u64)>)>;
type Slot = Mutex<Option<(Stamps, Fingerprints)>>;

static MEMO: Mutex<BTreeMap<String, &'static Slot>> = Mutex::new(BTreeMap::new());

/// Plans the settings of a project against what it last applied.
pub fn plan(project: &str) -> Result<Plan, SettingsError> {
    plan_in(crate::consts::data_dir(), project, &EngineProbe)
}

pub(super) fn plan_in(
    data_dir: &Path,
    project: &str,
    probe: &dyn StackProbe,
) -> Result<Plan, SettingsError> {
    let current = current_fingerprints(data_dir, project)?;
    let applied = applied::read(data_dir, project)?;
    Ok(build(&current, applied.as_ref(), probe.runs(project)))
}

fn build(current: &Fingerprints, applied: Option<&Fingerprints>, stack_running: bool) -> Plan {
    let mut services = Vec::new();
    let mut changes = Vec::new();
    for (service, inputs) in current {
        let restart_needed = match applied::verdict(applied, service, inputs) {
            Verdict::Same => None,
            Verdict::Missing => Some(RestartNeeded {
                reason: applied::MISSING_ENTRY.to_string(),
            }),
            Verdict::Changed(names) => {
                changes.extend(names.iter().map(|input| Change {
                    service: service.clone(),
                    input: input.clone(),
                }));
                Some(RestartNeeded {
                    reason: format!("zmieniono: {}", names.join(", ")),
                })
            }
        };
        services.push(ServicePlan {
            service: service.clone(),
            restart_needed,
        });
    }
    let waiting = services.iter().any(|plan| plan.restart_needed.is_some());
    let note = (waiting && !stack_running).then(|| NEXT_START.to_string());
    let id = plan_id(current, &services, &changes);
    Plan {
        id,
        stack_running,
        note,
        services,
        changes,
    }
}

fn plan_id(current: &Fingerprints, services: &[ServicePlan], changes: &[Change]) -> PlanId {
    let content = serde_json::json!({
        "fingerprints": current,
        "services": services,
        "changes": changes,
    });
    let digest = Sha256::digest(content.to_string().as_bytes());
    PlanId(speedwave_crypto::hex_encode(&digest))
}

fn current_fingerprints(data_dir: &Path, project: &str) -> Result<Fingerprints, SettingsError> {
    let slot = slot_of(project);
    let stamps = watched_stamps(data_dir, project)?;
    memoized(slot, stamps, || collect(data_dir, project))
}

fn memoized<E>(
    slot: &Slot,
    stamps: Stamps,
    compute: impl FnOnce() -> Result<Fingerprints, E>,
) -> Result<Fingerprints, E> {
    let mut held = slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((seen, value)) = held.as_ref() {
        if *seen == stamps {
            return Ok(value.clone());
        }
    }
    let value = compute()?;
    *held = Some((stamps, value.clone()));
    Ok(value)
}

fn slot_of(project: &str) -> &'static Slot {
    let mut slots = MEMO.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    slots
        .entry(project.to_string())
        .or_insert_with(|| Box::leak(Box::new(Mutex::new(None))))
}

fn collect(data_dir: &Path, project: &str) -> Result<Fingerprints, SettingsError> {
    let machine = super::load_machine_in(data_dir)?;
    let registered = machine
        .settings
        .require_project(project)
        .map_err(|error| SettingsError::UnknownProject(format!("{project} ({error})")))?;
    let (resolved, integrations) = crate::config::resolve_project_config_in(data_dir, project)
        .map_err(|error| SettingsError::invalid(Path::new(project), error))?;
    crate::compose::input_fingerprints(data_dir, project, &registered.dir, &resolved, &integrations)
        .map_err(|error| SettingsError::invalid(Path::new(project), error))
}

fn watched_stamps(data_dir: &Path, project: &str) -> Result<Stamps, SettingsError> {
    let mut roots = vec![
        super::io::machine_path(data_dir),
        super::io::project_path(data_dir, project)?,
        data_dir.join(crate::consts::MCP_OS_LOCK_FILE),
        data_dir.join(crate::consts::PII_NER_LOCK_FILE),
        data_dir
            .join(speedwave_browser_protocol::BROWSER_SUBDIR)
            .join(crate::consts::BROWSER_MCP_LOCK_FILE),
        data_dir.join("secrets").join(project),
        crate::compose::resolve_tokens_dir_in(data_dir, project),
        crate::plugin::plugins_base_dir_in(data_dir),
    ];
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
    if !metadata.is_some_and(|m| m.is_dir()) {
        return;
    }
    let Ok(entries) = std::fs::read_dir(path) else {
        return;
    };
    for entry in entries.flatten() {
        stamp_tree(&entry.path(), stamps);
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test code asserts via unwrap")]
mod tests {
    use super::*;
    use std::cell::Cell;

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

    struct Probe(bool);

    impl StackProbe for Probe {
        fn runs(&self, _project: &str) -> bool {
            self.0
        }
    }

    #[test]
    fn equal_fingerprints_need_no_restart() {
        let current = prints(&[("claude", &[("polityka PII", "1")]), ("proxy", &[])]);

        let plan = build(&current, Some(&current), true);

        assert!(plan.services.iter().all(|s| s.restart_needed.is_none()));
        assert!(plan.changes.is_empty());
        assert_eq!(plan.note, None);
    }

    #[test]
    fn a_changed_input_names_itself_for_its_service_only() {
        let applied = prints(&[
            ("claude", &[("polityka PII", "1"), ("limity zasobów", "5")]),
            ("proxy", &[("polityka PII", "1")]),
        ]);
        let current = prints(&[
            ("claude", &[("polityka PII", "2"), ("limity zasobów", "5")]),
            ("proxy", &[("polityka PII", "1")]),
        ]);

        let plan = build(&current, Some(&applied), true);

        assert_eq!(reason_of(&plan, "claude"), Some("zmieniono: polityka PII"));
        assert_eq!(reason_of(&plan, "proxy"), None);
        assert_eq!(
            plan.changes,
            [Change {
                service: "claude".into(),
                input: "polityka PII".into()
            }]
        );
    }

    #[test]
    fn a_service_without_an_applied_entry_is_an_error_state_not_no_change() {
        let current = prints(&[("claude", &[]), ("proxy", &[])]);
        let applied = prints(&[("claude", &[])]);

        let none = build(&current, None, true);
        let partial = build(&current, Some(&applied), true);

        assert_eq!(
            reason_of(&none, "claude"),
            Some("brak wpisu w applied.json")
        );
        assert_eq!(reason_of(&partial, "claude"), None);
        assert_eq!(
            reason_of(&partial, "proxy"),
            Some("brak wpisu w applied.json")
        );
    }

    #[test]
    fn without_a_running_stack_a_pending_change_waits_for_the_next_start() {
        let applied = prints(&[("claude", &[("a", "1")])]);
        let current = prints(&[("claude", &[("a", "2")])]);

        let stopped = build(&current, Some(&applied), false);
        let running = build(&current, Some(&applied), true);
        let unchanged = build(&applied, Some(&applied), false);

        assert_eq!(
            stopped.note.as_deref(),
            Some("zadziała przy następnym starcie")
        );
        assert_eq!(running.note, None);
        assert_eq!(unchanged.note, None);
    }

    #[test]
    fn restart_needed_serializes_to_null_or_an_object_with_a_reason() {
        let applied = prints(&[("claude", &[("a", "1")]), ("proxy", &[])]);
        let current = prints(&[("claude", &[("a", "2")]), ("proxy", &[])]);

        let plan = build(&current, Some(&applied), true);
        let json = serde_json::to_value(&plan).unwrap();

        assert_eq!(
            json["services"][0]["restart_needed"]["reason"],
            "zmieniono: a"
        );
        assert!(json["services"][1]["restart_needed"].is_null());
    }

    #[test]
    fn the_plan_id_is_stable_and_follows_the_content() {
        let applied = prints(&[("claude", &[("a", "1")])]);
        let current = prints(&[("claude", &[("a", "2")])]);
        let moved = prints(&[("claude", &[("a", "3")])]);

        let first = build(&current, Some(&applied), true).id;

        assert_eq!(first, build(&current, Some(&applied), true).id);
        assert_ne!(first, build(&moved, Some(&applied), true).id);
        assert_ne!(first, build(&current, Some(&current), true).id);
    }

    #[test]
    fn plan_in_reads_the_probe_and_reports_an_unknown_project() {
        let dir = tempfile::tempdir().unwrap();

        let error = plan_in(dir.path(), "absent", &Probe(true)).unwrap_err();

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
        let stamp =
            |len| -> Stamps { vec![(PathBuf::from("f"), Some((SystemTime::UNIX_EPOCH, len)))] };

        memoized(&slot, stamp(1), compute).unwrap();
        memoized(&slot, stamp(1), compute).unwrap();
        assert_eq!(calls.get(), 1);

        memoized(&slot, stamp(2), compute).unwrap();
        assert_eq!(calls.get(), 2);
    }

    #[test]
    fn a_failed_computation_is_not_memoized() {
        let slot: Slot = Mutex::new(None);
        let stamps: Stamps = vec![];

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
}
