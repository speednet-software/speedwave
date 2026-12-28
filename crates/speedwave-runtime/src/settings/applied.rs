use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::error::SettingsError;
use crate::compose::Fingerprints;

const FORMAT_VERSION: u32 = 1;
pub(super) const MISSING_ENTRY: &str = "brak wpisu w applied.json";

#[derive(Serialize, Deserialize)]
struct AppliedFile {
    version: u32,
    services: Fingerprints,
}

pub(super) enum Verdict {
    Same,
    Changed(Vec<String>),
    Missing,
}

pub(super) fn read(data_dir: &Path, project: &str) -> Result<Option<Fingerprints>, SettingsError> {
    let path = path(data_dir, project);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Ok(None);
    };
    let file: AppliedFile =
        serde_json::from_str(&text).map_err(|error| SettingsError::corrupt(&path, &error))?;
    if file.version != FORMAT_VERSION {
        return Err(SettingsError::invalid(
            &path,
            format!("unsupported version {}", file.version),
        ));
    }
    Ok(Some(file.services))
}

pub(super) fn write(
    data_dir: &Path,
    project: &str,
    services: &Fingerprints,
) -> Result<(), SettingsError> {
    let path = path(data_dir, project);
    let text = serde_json::to_string_pretty(&AppliedFile {
        version: FORMAT_VERSION,
        services: services.clone(),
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
    use std::collections::BTreeMap;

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

    #[test]
    fn a_written_file_reads_back_the_same() {
        let dir = tempfile::tempdir().unwrap();
        let value = prints(&[("claude", &[("polityka PII", "aaaa")]), ("proxy", &[])]);

        write(dir.path(), "p", &value).unwrap();

        assert_eq!(read(dir.path(), "p").unwrap(), Some(value));
    }

    #[test]
    fn the_file_holds_the_version_the_services_and_the_hashes_only() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            "p",
            &prints(&[("claude", &[("polityka PII", "0123456789abcdef")])]),
        )
        .unwrap();

        let text = std::fs::read_to_string(path(dir.path(), "p")).unwrap();
        let json: serde_json::Value = serde_json::from_str(&text).unwrap();

        assert_eq!(json["version"], 1);
        assert_eq!(
            json["services"]["claude"]["polityka PII"],
            "0123456789abcdef"
        );
        assert_eq!(json.as_object().unwrap().len(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn the_file_is_readable_by_the_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "p", &prints(&[])).unwrap();

        let mode = std::fs::metadata(path(dir.path(), "p"))
            .unwrap()
            .permissions()
            .mode();

        assert_eq!(mode & 0o077, 0);
    }

    #[test]
    fn an_absent_file_reads_as_none() {
        let dir = tempfile::tempdir().unwrap();

        assert_eq!(read(dir.path(), "p").unwrap(), None);
    }

    #[test]
    fn a_corrupt_file_or_another_version_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let file = path(dir.path(), "p");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();

        std::fs::write(&file, "{").unwrap();
        assert!(matches!(
            read(dir.path(), "p"),
            Err(SettingsError::Corrupt { .. })
        ));

        std::fs::write(&file, r#"{"version":9,"services":{}}"#).unwrap();
        assert!(matches!(
            read(dir.path(), "p"),
            Err(SettingsError::Invalid { .. })
        ));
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
