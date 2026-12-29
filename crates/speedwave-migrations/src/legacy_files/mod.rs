use std::path::Path;

use speedwave_runtime::api::settings::{machine_file_exists, LEGACY_CONFIG_FILE};

use crate::Migration;

pub(super) const MIGRATION: Migration = Migration {
    name: "legacy_files",
    run: remove_legacy_paths,
};

const ADDED_IN: &str = "v0.23.0";
const SETTINGS_ADDED_IN: &str = "v0.24.0";
const BRIDGES_ADDED_IN: &str = "v0.24.0";
const PLUGIN_BRIDGE_DIR_SUFFIX: &str = "-bridge";
const PLUGIN_BRIDGE_LOCKS_DIR: &str = "plugin-bridge";

const PLACEHOLDERS: &[&str] = &["{project}", "{service}", "{plugin}"];

struct LegacyPath {
    pattern: &'static str,
    reason: &'static str,
    added_in: &'static str,
    replaced_by: Option<fn(&Path) -> bool>,
}

const LEGACY_PATHS: &[LegacyPath] = &[
    LegacyPath {
        pattern: "host-exec",
        reason: "state tree of the retired host-exec worker",
        added_in: ADDED_IN,
        replaced_by: None,
    },
    LegacyPath {
        pattern: "tokens/{project}/sharepoint/refresh_token",
        reason: "SharePoint secret of the v1 token layout",
        added_in: ADDED_IN,
        replaced_by: None,
    },
    LegacyPath {
        pattern: "tokens/{project}/sharepoint/client_id",
        reason: "SharePoint secret of the v1 token layout",
        added_in: ADDED_IN,
        replaced_by: None,
    },
    LegacyPath {
        pattern: "tokens/{project}/sharepoint/tenant_id",
        reason: "SharePoint secret of the v1 token layout",
        added_in: ADDED_IN,
        replaced_by: None,
    },
    LegacyPath {
        pattern: "mcp-os-port",
        reason: "mcp-os port file from before the lock file",
        added_in: ADDED_IN,
        replaced_by: None,
    },
    LegacyPath {
        pattern: "mcp-os-pid",
        reason: "mcp-os pid file from before the lock file",
        added_in: ADDED_IN,
        replaced_by: None,
    },
    LegacyPath {
        pattern: "plugins/{plugin}/.image_pending",
        reason: "image build marker inside the signed plugin tree, now kept in plugin-state",
        added_in: ADDED_IN,
        replaced_by: None,
    },
    LegacyPath {
        pattern: "oauth/{project}/.bearer-map.json",
        reason: "token map of the removed OAuth worker",
        added_in: ADDED_IN,
        replaced_by: None,
    },
    LegacyPath {
        pattern: "oauth/{project}/lock.json",
        reason: "process lock of the removed OAuth worker",
        added_in: ADDED_IN,
        replaced_by: None,
    },
    LegacyPath {
        pattern: "oauth/{project}/auth-token",
        reason: "process token of the removed OAuth worker",
        added_in: ADDED_IN,
        replaced_by: None,
    },
    LegacyPath {
        pattern: "oauth/{project}/port",
        reason: "port file of the removed OAuth worker",
        added_in: ADDED_IN,
        replaced_by: None,
    },
    LegacyPath {
        pattern: "oauth/{project}/pid",
        reason: "pid file of the removed OAuth worker",
        added_in: ADDED_IN,
        replaced_by: None,
    },
    LegacyPath {
        pattern: "secrets/{project}/{service}-auth-token",
        reason: "worker auth token file, now derived from the install key",
        added_in: ADDED_IN,
        replaced_by: None,
    },
    LegacyPath {
        pattern: "proxy/{project}/caller-token",
        reason: "proxy caller token file, now drawn at project start and kept in the VM tmpfs only",
        added_in: ADDED_IN,
        replaced_by: None,
    },
    LegacyPath {
        pattern: "proxy/{project}/proxy.json",
        reason:
            "proxy config with the caller token in plaintext, now rendered into the VM tmpfs only",
        added_in: ADDED_IN,
        replaced_by: None,
    },
    LegacyPath {
        pattern: "claude-home/{project}/.config/speedwave/git-transport.gitconfig",
        reason: "git transport gitconfig that held the caller token, now a credential helper",
        added_in: ADDED_IN,
        replaced_by: None,
    },
    LegacyPath {
        pattern: "oauth/{project}/{service}.lock",
        reason: "OAuth refresh lock, now kept next to the encrypted refresh token",
        added_in: ADDED_IN,
        replaced_by: None,
    },
    LegacyPath {
        pattern: "plugin-state/{plugin}/bridge-token",
        reason: "plugin bridge token shared by all projects, now kept per project",
        added_in: BRIDGES_ADDED_IN,
        replaced_by: None,
    },
    LegacyPath {
        pattern: LEGACY_CONFIG_FILE,
        reason: "user config of the single-file layout, now split into settings files",
        added_in: SETTINGS_ADDED_IN,
        replaced_by: Some(machine_file_exists),
    },
    LegacyPath {
        pattern: "config.lock",
        reason: "lock file of the single-file user config",
        added_in: SETTINGS_ADDED_IN,
        replaced_by: Some(machine_file_exists),
    },
];

enum Segment<'a> {
    Literal(&'a str),
    Pattern { prefix: &'a str, suffix: &'a str },
}

#[derive(Default)]
struct Outcome {
    removed: usize,
    failed: usize,
    error_kinds: Vec<std::io::ErrorKind>,
}

impl Outcome {
    fn fail(&mut self, kind: std::io::ErrorKind) {
        self.failed += 1;
        self.error_kinds.push(kind);
    }
}

fn remove_legacy_paths(data_dir: &Path, messages: &mut Vec<String>) -> Result<(), String> {
    let listed = remove_paths(data_dir, LEGACY_PATHS, messages);
    let bridge_dirs = remove_plugin_bridge_dirs(data_dir, messages);
    listed.and(bridge_dirs)
}

fn remove_plugin_bridge_dirs(data_dir: &Path, messages: &mut Vec<String>) -> Result<(), String> {
    let mut outcome = Outcome::default();
    for slug in installed_plugin_slugs(data_dir, &mut outcome) {
        let dir_name = format!("{slug}{PLUGIN_BRIDGE_DIR_SUFFIX}");
        if dir_name != PLUGIN_BRIDGE_LOCKS_DIR {
            remove_entry(&data_dir.join(dir_name), &mut outcome);
        }
    }
    if outcome.removed > 0 {
        let text = format!(
            "removed {} lock directory(ies) of plugin bridges shared by all projects, now kept per project (listed since {BRIDGES_ADDED_IN})",
            outcome.removed
        );
        note(messages, log::Level::Info, text);
    }
    if outcome.failed > 0 {
        let text = format!(
            "{} lock directory(ies) of plugin bridges could not be removed (error kinds {:?})",
            outcome.failed, outcome.error_kinds
        );
        note(messages, log::Level::Warn, text);
    }
    match outcome.failed {
        0 => Ok(()),
        failed => Err(format!("{failed} legacy path(s) could not be removed")),
    }
}

fn installed_plugin_slugs(data_dir: &Path, outcome: &mut Outcome) -> Vec<String> {
    let mut slugs = Vec::new();
    for parent in ["plugins", "plugin-state"] {
        match std::fs::read_dir(data_dir.join(parent)) {
            Ok(entries) => slugs.extend(
                entries
                    .flatten()
                    .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
                    .filter_map(|entry| entry.file_name().to_str().map(str::to_string)),
            ),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => outcome.fail(e.kind()),
        }
    }
    slugs.sort();
    slugs.dedup();
    slugs
}

fn note(messages: &mut Vec<String>, level: log::Level, text: String) {
    log::log!(level, "{text}");
    messages.push(text);
}

fn remove_paths(
    data_dir: &Path,
    paths: &[LegacyPath],
    messages: &mut Vec<String>,
) -> Result<(), String> {
    let mut failed = 0;
    for legacy in paths.iter().filter(|legacy| {
        legacy
            .replaced_by
            .is_none_or(|replacement_exists| replacement_exists(data_dir))
    }) {
        let Some(segments) = parse_pattern(legacy.pattern) else {
            let text = format!("legacy path pattern {} is not valid", legacy.pattern);
            note(messages, log::Level::Warn, text);
            failed += 1;
            continue;
        };
        let mut outcome = Outcome::default();
        remove_matching(data_dir, &segments, &mut outcome);
        if outcome.removed > 0 {
            let text = format!(
                "removed {} legacy path(s) matching {} ({}, listed since {})",
                outcome.removed, legacy.pattern, legacy.reason, legacy.added_in
            );
            note(messages, log::Level::Info, text);
        }
        if outcome.failed > 0 {
            let text = format!(
                "{} legacy path(s) matching {} could not be removed (error kinds {:?})",
                outcome.failed, legacy.pattern, outcome.error_kinds
            );
            note(messages, log::Level::Warn, text);
        }
        failed += outcome.failed;
    }
    if failed == 0 {
        Ok(())
    } else {
        Err(format!("{failed} legacy path(s) could not be removed"))
    }
}

fn parse_pattern(pattern: &str) -> Option<Vec<Segment<'_>>> {
    let segments = pattern
        .split('/')
        .map(parse_segment)
        .collect::<Option<Vec<_>>>()?;
    let ends_in_bare_wildcard = matches!(
        segments.last()?,
        Segment::Pattern { prefix, suffix } if prefix.is_empty() && suffix.is_empty()
    );
    (!ends_in_bare_wildcard).then_some(segments)
}

fn parse_segment(segment: &str) -> Option<Segment<'_>> {
    let Some((start, placeholder)) = PLACEHOLDERS
        .iter()
        .copied()
        .find_map(|placeholder| segment.find(placeholder).map(|at| (at, placeholder)))
    else {
        return is_plain_name(segment).then_some(Segment::Literal(segment));
    };
    let prefix = &segment[..start];
    let suffix = &segment[start + placeholder.len()..];
    let affixes_are_plain = [prefix, suffix]
        .iter()
        .all(|affix| affix.is_empty() || is_plain_name(affix));
    affixes_are_plain.then_some(Segment::Pattern { prefix, suffix })
}

fn is_plain_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\', '{', '}', ':', '\0'])
}

fn remove_matching(base: &Path, segments: &[Segment<'_>], outcome: &mut Outcome) {
    let Some((first, rest)) = segments.split_first() else {
        return;
    };
    match first {
        Segment::Literal(name) => {
            let path = base.join(name);
            if rest.is_empty() {
                remove_entry(&path, outcome);
            } else if is_real_dir(&path) {
                remove_matching(&path, rest, outcome);
            }
        }
        Segment::Pattern { prefix, suffix } => {
            let entries = match std::fs::read_dir(base) {
                Ok(entries) => entries,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
                Err(e) => {
                    outcome.fail(e.kind());
                    return;
                }
            };
            for entry in entries.flatten() {
                let file_name = entry.file_name();
                let Some(name) = file_name.to_str() else {
                    continue;
                };
                if !matches_affixes(name, prefix, suffix) {
                    continue;
                }
                if rest.is_empty() {
                    remove_entry(&entry.path(), outcome);
                } else if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    remove_matching(&entry.path(), rest, outcome);
                }
            }
        }
    }
}

fn remove_entry(path: &Path, outcome: &mut Outcome) {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
        Err(e) => {
            outcome.fail(e.kind());
            return;
        }
    };
    let result = if meta.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        remove_link_or_file(path, &meta)
    };
    match result {
        Ok(()) => outcome.removed += 1,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => outcome.fail(e.kind()),
    }
}

#[cfg(windows)]
fn remove_link_or_file(path: &Path, meta: &std::fs::Metadata) -> std::io::Result<()> {
    use std::os::windows::fs::FileTypeExt;
    if meta.file_type().is_symlink_dir() {
        std::fs::remove_dir(path)
    } else {
        std::fs::remove_file(path)
    }
}

#[cfg(not(windows))]
fn remove_link_or_file(path: &Path, _meta: &std::fs::Metadata) -> std::io::Result<()> {
    std::fs::remove_file(path)
}

fn is_real_dir(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir())
}

fn matches_affixes(name: &str, prefix: &str, suffix: &str) -> bool {
    name.len() > prefix.len() + suffix.len() && name.starts_with(prefix) && name.ends_with(suffix)
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test code: panics on setup failure are acceptable"
)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn remove_legacy_paths(data_dir: &Path) -> Result<(), String> {
        super::remove_legacy_paths(data_dir, &mut Vec::new())
    }

    fn remove_paths(data_dir: &Path, paths: &[LegacyPath]) -> Result<(), String> {
        super::remove_paths(data_dir, paths, &mut Vec::new())
    }

    fn write(path: &Path, content: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    fn custom(pattern: &'static str) -> [LegacyPath; 1] {
        [LegacyPath {
            pattern,
            reason: "test",
            added_in: "v0",
            replaced_by: None,
        }]
    }

    #[test]
    fn legacy_path_reasons_survive_the_log_sanitizer() {
        for legacy in LEGACY_PATHS {
            assert_eq!(
                speedwave_runtime::api::log_sanitizer::sanitize(legacy.reason),
                legacy.reason,
                "the log sanitizer rewrites the reason of {}",
                legacy.pattern
            );
        }
    }

    fn legacy_samples(data_dir: &Path) -> Vec<PathBuf> {
        let mut files = vec![
            data_dir.join("config.json"),
            data_dir.join("config.lock"),
            data_dir.join("mcp-os-port"),
            data_dir.join("mcp-os-pid"),
            data_dir.join("host-exec").join("alpha").join("auth-token"),
            data_dir.join("host-exec").join("config.json"),
        ];
        for project in ["alpha", "beta"] {
            for name in ["refresh_token", "client_id", "tenant_id"] {
                let sharepoint = data_dir.join("tokens").join(project).join("sharepoint");
                files.push(sharepoint.join(name));
            }
            for name in [
                ".bearer-map.json",
                "lock.json",
                "auth-token",
                "port",
                "pid",
                "sharepoint.lock",
                "slack.lock",
            ] {
                files.push(data_dir.join("oauth").join(project).join(name));
            }
            let secrets = data_dir.join("secrets").join(project);
            files.push(secrets.join("sharepoint-auth-token"));
            files.push(secrets.join("worker-auth-token"));
            files.push(data_dir.join("proxy").join(project).join("caller-token"));
            files.push(data_dir.join("proxy").join(project).join("proxy.json"));
            files.push(
                data_dir
                    .join("claude-home")
                    .join(project)
                    .join(".config")
                    .join("speedwave")
                    .join("git-transport.gitconfig"),
            );
        }
        files.push(data_dir.join("plugins").join("glpi").join(".image_pending"));
        files.push(
            data_dir
                .join("plugins")
                .join("other")
                .join(".image_pending"),
        );
        files.push(
            data_dir
                .join("plugin-state")
                .join("figma")
                .join("bridge-token"),
        );
        files.push(data_dir.join("figma-bridge").join("60123.lock"));
        files
    }

    fn live_samples(data_dir: &Path) -> Vec<PathBuf> {
        let mut files = vec![
            data_dir.join("settings.json"),
            data_dir.join("settings.lock"),
            data_dir.join("mcp-os.lock.json"),
            data_dir.join("mcp-os-auth-token"),
            data_dir.join("plugins").join("glpi").join("plugin.json"),
            data_dir
                .join("plugin-state")
                .join("glpi")
                .join("image_pending"),
            data_dir.join("plugins").join("figma").join("plugin.json"),
            data_dir.join("ide-bridge").join("5000.lock"),
            data_dir.join("browser-bridge").join("5001.lock"),
            data_dir
                .join("plugin-state")
                .join("figma")
                .join("projects")
                .join("resql")
                .join("bridge-token"),
            data_dir
                .join("plugin-bridge")
                .join("resql")
                .join("figma")
                .join("53107.lock"),
        ];
        for project in ["alpha", "beta"] {
            let settings = data_dir.join("projects").join(project);
            files.push(settings.join("settings.json"));
            files.push(settings.join("settings.lock"));
            let tokens = data_dir.join("tokens").join(project);
            files.push(tokens.join("sharepoint").join("access_token"));
            files.push(tokens.join("sharepoint").join("site_id"));
            files.push(tokens.join("llm").join("local"));
            files.push(tokens.join("local-llm").join("api_key"));
            files.push(tokens.join("local-llm").join("custom_headers"));
            let oauth = data_dir.join("oauth").join(project);
            files.push(oauth.join("sharepoint.json"));
            files.push(oauth.join("audit.log"));
            files.push(oauth.join("bearer-sharepoint"));
            files.push(oauth.join("bearer-glpi"));
            let secrets = data_dir.join("secrets").join(project);
            files.push(secrets.join("slack.access_token.enc"));
            files.push(secrets.join("slack.refresh_token.enc"));
            files.push(secrets.join("slack.refresh_token.enc.lock"));
            files.push(secrets.join("anthropic.api_key.enc"));
            files.push(secrets.join("pii.key.enc"));
            files.push(secrets.join("llm.openrouter_api_key.enc"));
        }
        files.push(data_dir.join("secret-store.key"));
        files.push(
            data_dir
                .join("claude-home")
                .join("alpha")
                .join(".config")
                .join("speedwave")
                .join("git-proxy.gitconfig"),
        );
        files
    }

    #[test]
    fn removes_every_listed_path_and_keeps_every_other_file() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        let legacy = legacy_samples(data_dir);
        let live = live_samples(data_dir);
        for path in legacy.iter().chain(live.iter()) {
            write(path, "x");
        }

        remove_legacy_paths(data_dir).unwrap();

        for path in &legacy {
            assert!(!path.exists(), "{} must be removed", path.display());
        }
        assert!(!data_dir.join("host-exec").exists());
        for path in &live {
            assert!(path.exists(), "{} must stay", path.display());
        }
    }

    #[test]
    fn running_twice_is_a_no_op_the_second_time() {
        let tmp = tempfile::tempdir().unwrap();
        for path in legacy_samples(tmp.path()) {
            write(&path, "x");
        }

        remove_legacy_paths(tmp.path()).unwrap();
        remove_legacy_paths(tmp.path()).unwrap();

        assert!(!tmp.path().join("mcp-os-port").exists());
    }

    #[test]
    fn an_empty_data_dir_is_fine() {
        let tmp = tempfile::tempdir().unwrap();

        assert!(remove_legacy_paths(tmp.path()).is_ok());
    }

    #[test]
    fn project_directories_that_hold_no_legacy_files_are_untouched() {
        let tmp = tempfile::tempdir().unwrap();
        let alpha = tmp.path().join("tokens").join("alpha");
        let kept = alpha.join("llm").join("local");
        write(&kept, "key");
        std::fs::create_dir_all(tmp.path().join("oauth").join("alpha")).unwrap();

        remove_legacy_paths(tmp.path()).unwrap();

        assert!(kept.exists());
        assert!(tmp.path().join("oauth").join("alpha").is_dir());
    }

    #[test]
    fn project_names_with_unicode_and_spaces_are_enumerated() {
        let tmp = tempfile::tempdir().unwrap();
        let token = tmp
            .path()
            .join("tokens")
            .join("проект ß")
            .join("sharepoint")
            .join("refresh_token");
        write(&token, "old");

        remove_legacy_paths(tmp.path()).unwrap();

        assert!(!token.exists());
    }

    #[test]
    fn a_name_that_only_looks_like_the_prefix_pattern_stays() {
        let tmp = tempfile::tempdir().unwrap();
        let oauth = tmp.path().join("oauth").join("alpha");
        write(&oauth.join("bearer-"), "x");
        write(&oauth.join("bearer"), "x");
        write(&oauth.join("my-bearer-x"), "x");
        write(&oauth.join("bearer-slack"), "x");

        remove_paths(tmp.path(), &custom("oauth/{project}/bearer-{service}")).unwrap();

        assert!(oauth.join("bearer-").exists());
        assert!(oauth.join("bearer").exists());
        assert!(oauth.join("my-bearer-x").exists());
        assert!(!oauth.join("bearer-slack").exists());
    }

    #[test]
    fn a_file_where_a_project_directory_is_expected_is_skipped() {
        let tmp = tempfile::tempdir().unwrap();
        write(&tmp.path().join("tokens").join("not-a-project"), "x");
        write(&tmp.path().join("oauth"), "x");

        assert!(remove_legacy_paths(tmp.path()).is_ok());
        assert!(tmp.path().join("tokens").join("not-a-project").exists());
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_are_removed_or_skipped_and_never_followed() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        let outside = tmp.path().join("outside");
        write(&outside.join("refresh_token"), "outside-token");
        write(&outside.join("auth-token"), "outside-auth");
        write(&outside.join("host-exec-file"), "outside-exec");
        let project_tokens = data_dir.join("tokens").join("alpha");
        let project_oauth = data_dir.join("oauth").join("alpha");
        std::fs::create_dir_all(&project_tokens).unwrap();
        std::fs::create_dir_all(&project_oauth).unwrap();
        let linked_sharepoint = project_tokens.join("sharepoint");
        let linked_auth_token = project_oauth.join("auth-token");
        let linked_host_exec = data_dir.join("host-exec");
        std::os::unix::fs::symlink(&outside, &linked_sharepoint).unwrap();
        std::os::unix::fs::symlink(outside.join("auth-token"), &linked_auth_token).unwrap();
        std::os::unix::fs::symlink(&outside, &linked_host_exec).unwrap();

        remove_legacy_paths(&data_dir).unwrap();

        let read = |name: &str| std::fs::read_to_string(outside.join(name)).unwrap();
        assert_eq!(read("refresh_token"), "outside-token");
        assert_eq!(read("auth-token"), "outside-auth");
        assert_eq!(read("host-exec-file"), "outside-exec");
        assert!(std::fs::symlink_metadata(&linked_host_exec).is_err());
        assert!(std::fs::symlink_metadata(&linked_auth_token).is_err());
        assert!(std::fs::symlink_metadata(&linked_sharepoint).is_ok());
    }

    #[cfg(unix)]
    fn symlink_to_dir(target: &Path, link: &Path) -> std::io::Result<()> {
        std::os::unix::fs::symlink(target, link)
    }

    #[cfg(windows)]
    fn symlink_to_dir(target: &Path, link: &Path) -> std::io::Result<()> {
        std::os::windows::fs::symlink_dir(target, link)
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn a_symlink_to_a_directory_is_removed_and_the_target_directory_survives() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        let target = tmp.path().join("target");
        write(&target.join("inside"), "kept");
        std::fs::create_dir_all(&data_dir).unwrap();
        let link = data_dir.join("host-exec");
        if symlink_to_dir(&target, &link).is_err() {
            return;
        }

        let mut messages = Vec::new();
        let result = super::remove_legacy_paths(&data_dir, &mut messages);

        assert!(result.is_ok());
        assert!(std::fs::symlink_metadata(&link).is_err());
        assert_eq!(
            std::fs::read_to_string(target.join("inside")).unwrap(),
            "kept"
        );
        assert!(messages
            .iter()
            .any(|m| m.starts_with("removed 1 legacy path(s) matching host-exec")));
    }

    #[test]
    fn messages_report_removals_and_invalid_patterns_without_paths_or_content() {
        let tmp = tempfile::tempdir().unwrap();
        write(&tmp.path().join("mcp-os-port"), "SECRET-VALUE");
        let mut messages = Vec::new();

        let result = super::remove_paths(tmp.path(), &custom("../x"), &mut messages);
        let _ = super::remove_legacy_paths(tmp.path(), &mut messages);

        assert!(result.is_err());
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0], "legacy path pattern ../x is not valid");
        assert!(messages[1].starts_with("removed 1 legacy path(s) matching mcp-os-port"));
        assert!(!messages.join(" ").contains("SECRET-VALUE"));
        assert!(!messages.join(" ").contains(tmp.path().to_str().unwrap()));
    }

    #[cfg(unix)]
    #[test]
    fn a_path_that_cannot_be_removed_is_an_error_and_the_rest_still_goes() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let locked_dir = tmp.path().join("tokens").join("alpha").join("sharepoint");
        write(&locked_dir.join("refresh_token"), "old");
        let beta = tmp.path().join("tokens").join("beta");
        let removable = beta.join("sharepoint").join("refresh_token");
        write(&removable, "old");
        std::fs::set_permissions(&locked_dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        let enforced = std::fs::write(locked_dir.join("probe"), "x").is_err();

        let result = remove_legacy_paths(tmp.path());

        std::fs::set_permissions(&locked_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        if enforced {
            assert_eq!(result.unwrap_err(), "1 legacy path(s) could not be removed");
            assert!(locked_dir.join("refresh_token").exists());
        }
        assert!(!removable.exists());
    }

    #[test]
    fn patterns_that_could_leave_the_data_dir_or_match_everything_are_rejected() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let outside = tmp.path().join("outside.txt");
        write(&outside, "keep");
        write(&data_dir.join("tokens").join("alpha").join("keep"), "keep");
        let invalid = [
            "../outside.txt",
            "tokens/../../outside.txt",
            "",
            "tokens//alpha",
            "tokens/{project}",
            "{project}",
            "tokens/{project}/{service}",
            "tokens/{unknown}/keep",
            "tokens/{project}{service}/keep",
            "tokens\\alpha\\keep",
            "tokens/a{project",
            "/etc/passwd",
            "tokens/./alpha",
        ];

        for pattern in invalid {
            let result = remove_paths(&data_dir, &custom(pattern));

            assert_eq!(
                result.unwrap_err(),
                "1 legacy path(s) could not be removed",
                "{pattern:?} must be rejected"
            );
        }
        assert!(outside.exists());
        assert!(data_dir.join("tokens").join("alpha").join("keep").exists());
    }

    #[test]
    fn a_pattern_with_a_prefix_or_suffix_on_the_last_segment_is_accepted() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("oauth").join("alpha").join("bearer-x");
        write(&file, "x");

        assert!(remove_paths(tmp.path(), &custom("oauth/{project}/bearer-{service}")).is_ok());
        assert!(!file.exists());

        let suffixed = tmp.path().join("oauth").join("alpha").join("x.old");
        write(&suffixed, "x");

        assert!(remove_paths(tmp.path(), &custom("oauth/{project}/{service}.old")).is_ok());
        assert!(!suffixed.exists());
    }

    #[test]
    fn a_plugin_bridge_lock_directory_is_removed_only_for_a_plugin_that_is_installed() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        write(
            &data_dir.join("plugins").join("figma").join("plugin.json"),
            "x",
        );
        write(&data_dir.join("figma-bridge").join("60123.lock"), "x");
        write(&data_dir.join("unknown-bridge").join("1.lock"), "x");

        remove_legacy_paths(data_dir).unwrap();

        assert!(!data_dir.join("figma-bridge").exists());
        assert!(data_dir.join("unknown-bridge").join("1.lock").exists());
    }

    #[test]
    fn a_plugin_named_plugin_keeps_the_directory_of_the_per_project_locks() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path();
        write(
            &data_dir.join("plugins").join("plugin").join("plugin.json"),
            "x",
        );
        let lock = data_dir
            .join("plugin-bridge")
            .join("resql")
            .join("figma")
            .join("1.lock");
        write(&lock, "x");

        remove_legacy_paths(data_dir).unwrap();

        assert!(lock.exists());
    }

    #[test]
    fn every_listed_pattern_is_valid() {
        for legacy in LEGACY_PATHS {
            assert!(
                parse_pattern(legacy.pattern).is_some(),
                "{} is not a valid pattern",
                legacy.pattern
            );
        }
    }
}
