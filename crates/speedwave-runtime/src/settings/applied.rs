use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::error::SettingsError;
use super::plan::Influence;
use crate::compose::{AppliedLlm, Fingerprints};

const FORMAT_VERSION: u32 = 1;
pub(super) const MISSING_ENTRY: &str = "no entry in applied.json";

#[derive(Serialize, Deserialize)]
struct AppliedFile {
    version: u32,
    services: Fingerprints,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    failures: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    managed: Influence,
    #[serde(default, skip_serializing_if = "AppliedLlm::is_empty")]
    llm: AppliedLlm,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct AppliedState {
    pub(super) services: Fingerprints,
    pub(super) failures: BTreeSet<String>,
    pub(super) managed: Influence,
    pub(super) llm: AppliedLlm,
}

pub(super) enum Verdict {
    Same,
    Changed(Vec<String>),
    Missing,
}

pub(super) fn read(data_dir: &Path, project: &str) -> Option<AppliedState> {
    let path = path(data_dir, project);
    match std::fs::read_to_string(&path) {
        Ok(text) => parse(&path, &text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            log::warn!(
                "{} cannot be read, treated as missing: {error}",
                path.display()
            );
            None
        }
    }
}

fn parse(path: &Path, text: &str) -> Option<AppliedState> {
    match serde_json::from_str::<AppliedFile>(text) {
        Ok(file) if file.version == FORMAT_VERSION => Some(AppliedState {
            services: file.services,
            failures: file.failures,
            managed: file.managed,
            llm: file.llm,
        }),
        Ok(file) => {
            log::warn!(
                "{} has version {}, treated as missing",
                path.display(),
                file.version
            );
            None
        }
        Err(error) => {
            log::warn!("{} is corrupt, treated as missing: {error}", path.display());
            None
        }
    }
}

pub(super) fn write(
    data_dir: &Path,
    project: &str,
    state: &AppliedState,
) -> Result<(), SettingsError> {
    let path = path(data_dir, project);
    let text = serde_json::to_string_pretty(&AppliedFile {
        version: FORMAT_VERSION,
        services: state.services.clone(),
        failures: state.failures.clone(),
        managed: state.managed.clone(),
        llm: state.llm.clone(),
    })
    .map_err(|error| SettingsError::invalid(&path, error))?;
    if let Some(dir) = path.parent() {
        speedwave_fs::ensure_owner_only_dir(dir).map_err(|error| SettingsError::io(dir, error))?;
    }
    speedwave_fs::write_restricted_file_atomic(&path, &text)
        .map_err(|error| SettingsError::io(&path, error))
}

pub(super) fn verdict(
    applied: Option<&Fingerprints>,
    service: &str,
    current: &std::collections::BTreeMap<String, String>,
) -> Verdict {
    let Some(entry) = applied.and_then(|applied| applied.get(service)) else {
        return Verdict::Missing;
    };
    let mut names: Vec<&String> = current.keys().chain(entry.keys()).collect();
    names.sort();
    names.dedup();
    let changed: Vec<String> = names
        .into_iter()
        .filter(|name| current.get(*name) != entry.get(*name))
        .cloned()
        .collect();
    if changed.is_empty() {
        Verdict::Same
    } else {
        Verdict::Changed(changed)
    }
}

fn path(data_dir: &Path, project: &str) -> PathBuf {
    data_dir.join("compose").join(project).join("applied.json")
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test code asserts via unwrap")]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};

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

    fn state(services: Fingerprints) -> AppliedState {
        AppliedState {
            services,
            ..Default::default()
        }
    }

    #[test]
    fn a_written_file_reads_back_the_same() {
        let dir = tempfile::tempdir().unwrap();
        let value = AppliedState {
            services: prints(&[("claude", &[("PII policy", "aaaa")]), ("proxy", &[])]),
            failures: BTreeSet::from(["proxy".to_string()]),
            managed: BTreeMap::from([(
                "claude".to_string(),
                BTreeSet::from(["PII policy".to_string()]),
            )]),
            llm: serde_json::from_value(serde_json::json!({
                "claude": {
                    "provider": {
                        "configuration_id": "local",
                        "kind": "local",
                        "model": "qwen3",
                        "context_tokens": 32768,
                    },
                    "proxied": true,
                },
                "proxy": {"anthropic": "anthropic_oauth", "configurations": ["local"]},
            }))
            .unwrap(),
        };

        write(dir.path(), "p", &value).unwrap();

        assert_eq!(read(dir.path(), "p"), Some(value));
    }

    #[test]
    fn the_file_holds_the_version_the_services_and_the_hashes_only() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            "p",
            &state(prints(&[("claude", &[("PII policy", "0123456789abcdef")])])),
        )
        .unwrap();

        let text = std::fs::read_to_string(path(dir.path(), "p")).unwrap();
        let json: serde_json::Value = serde_json::from_str(&text).unwrap();

        assert_eq!(json["version"], 1);
        assert_eq!(json["services"]["claude"]["PII policy"], "0123456789abcdef");
        assert_eq!(json.as_object().unwrap().len(), 2);
    }

    #[test]
    fn a_file_without_failures_reads_as_none_failed() {
        let dir = tempfile::tempdir().unwrap();
        let file = path(dir.path(), "p");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, r#"{"version":1,"services":{"claude":{}}}"#).unwrap();

        let read = read(dir.path(), "p").unwrap();

        assert!(read.failures.is_empty());
        assert!(read.managed.is_empty());
        assert!(read.llm.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn the_file_is_readable_by_the_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "p", &state(prints(&[]))).unwrap();

        let mode = std::fs::metadata(path(dir.path(), "p"))
            .unwrap()
            .permissions()
            .mode();

        assert_eq!(mode & 0o077, 0);
    }

    #[test]
    fn an_absent_file_reads_as_none() {
        let dir = tempfile::tempdir().unwrap();

        assert_eq!(read(dir.path(), "p"), None);
    }

    #[test]
    fn a_corrupt_unreadable_or_newer_file_reads_as_missing() {
        let dir = tempfile::tempdir().unwrap();
        let file = path(dir.path(), "p");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();

        std::fs::write(&file, "{").unwrap();
        assert_eq!(read(dir.path(), "p"), None);

        std::fs::write(&file, r#"{"version":9,"services":{}}"#).unwrap();
        assert_eq!(read(dir.path(), "p"), None);

        std::fs::write(
            &file,
            r#"{"version":1,"services":{},"failures":{"proxy":"boom"}}"#,
        )
        .unwrap();
        assert_eq!(read(dir.path(), "p"), None);

        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert_eq!(read(dir.path(), "p"), None);
    }

    #[test]
    fn no_file_and_no_service_entry_are_both_the_missing_state() {
        let current: BTreeMap<String, String> = BTreeMap::new();
        let applied = prints(&[("claude", &[])]);

        assert!(matches!(
            verdict(None, "claude", &current),
            Verdict::Missing
        ));
        assert!(matches!(
            verdict(Some(&applied), "proxy", &current),
            Verdict::Missing
        ));
        assert!(matches!(
            verdict(Some(&applied), "claude", &current),
            Verdict::Same
        ));
    }

    #[test]
    fn a_changed_added_or_dropped_input_is_named() {
        let applied = prints(&[("claude", &[("a", "1"), ("b", "2"), ("c", "3")])]);
        let current: BTreeMap<String, String> = [("a", "1"), ("b", "9"), ("d", "4")]
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();

        let Verdict::Changed(names) = verdict(Some(&applied), "claude", &current) else {
            panic!("expected a change");
        };

        assert_eq!(names, ["b", "c", "d"]);
    }
}
