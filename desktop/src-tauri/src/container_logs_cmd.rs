use crate::logging_cmd::desktop_log_dir;
use crate::types::check_project;

fn read_tail_sanitized(path: &std::path::Path, tail: usize) -> Result<String, String> {
    let content = match speedwave_fs::read_regular_file_no_follow(path)? {
        Some(c) => c,
        None => return Ok(String::new()),
    };
    let lines: Vec<&str> = content.lines().collect();
    let start = lines.len().saturating_sub(tail);
    Ok(speedwave_runtime::api::log_sanitizer::sanitize(
        &lines[start..].join("\n"),
    ))
}

fn read_tail_desktop_logs(dir: &std::path::Path, tail: usize) -> String {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) => {
            log::warn!(
                "failed to read desktop log directory {}: {e}",
                dir.display()
            );
            return String::new();
        }
    };
    let mut files: Vec<(std::path::PathBuf, std::time::SystemTime)> = entries
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let name = p.file_name()?.to_str()?.to_string();
            if !name.starts_with("speedwave-desktop") || !name.ends_with(".log") {
                return None;
            }
            let mtime = e.metadata().ok()?.modified().ok()?;
            Some((p, mtime))
        })
        .collect();
    files.sort_by_key(|(_, m)| *m);
    let mut combined: Vec<String> = Vec::new();
    for (path, _) in files {
        match std::fs::read_to_string(&path) {
            Ok(content) => combined.extend(content.lines().map(str::to_string)),
            Err(e) => log::warn!("failed to read desktop log file {}: {e}", path.display()),
        }
    }
    let start = combined.len().saturating_sub(tail);
    speedwave_runtime::api::log_sanitizer::sanitize(&combined[start..].join("\n"))
}

fn has_source_prefix(line: &str) -> bool {
    let bytes = line.as_bytes();
    if bytes.is_empty() {
        return false;
    }
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        let is_word_char = c.is_ascii_alphanumeric() || c == b'_' || c == b'.' || c == b'-';
        if !is_word_char {
            break;
        }
        i += 1;
    }
    if i == 0 {
        return false;
    }
    while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
        i += 1;
    }
    i < bytes.len() && bytes[i] == b'|'
}

fn rewrite_desktop_bracketed_level(line: &str) -> String {
    let Some(space_idx) = line.find(' ') else {
        return line.to_string();
    };
    let after_ts = &line[space_idx + 1..];
    if !after_ts.starts_with('[') {
        return line.to_string();
    }
    let Some(close_idx) = after_ts.find(']') else {
        return line.to_string();
    };
    let level = &after_ts[1..close_idx];
    if !matches!(
        level,
        "DEBUG" | "INFO" | "WARN" | "WARNING" | "ERROR" | "TRACE"
    ) {
        return line.to_string();
    }
    let before = &line[..space_idx];
    let after = &after_ts[close_idx + 1..];
    format!("{before} {level} {after}")
}

pub(crate) fn prefix_lines(source: &str, raw: &str, project: Option<&str>) -> String {
    let mut out = String::with_capacity(raw.len() + raw.lines().count() * (source.len() + 4));
    for line in raw.split('\n').filter(|line| !line.is_empty()) {
        match (split_compose_line(line), project) {
            (Some((container, rest)), Some(proj)) => {
                out.push_str(&compose_service(container, proj));
                out.push_str(" | ");
                out.push_str(rest);
            }
            (Some(_), None) => out.push_str(line),
            (None, _) => {
                let normalized = if source == "desktop" || source == "cli" {
                    rewrite_desktop_bracketed_level(line)
                } else {
                    line.to_string()
                };
                out.push_str(source);
                out.push_str(" | ");
                out.push_str(&normalized);
            }
        }
        out.push('\n');
    }
    out
}

fn split_compose_line(line: &str) -> Option<(&str, &str)> {
    if !has_source_prefix(line) {
        return None;
    }
    let (container, rest) = line.split_once('|')?;
    Some((container.trim_end(), rest.strip_prefix(' ').unwrap_or(rest)))
}

fn compose_service(container: &str, project: &str) -> String {
    speedwave_runtime::api::consts::compose_service_name(container, project)
        .unwrap_or_else(|| container.to_string())
}

pub(crate) struct LogSources {
    compose: String,
    desktop: String,
    mcp_os: String,
    claude: String,
    cli: String,
    lima: String,
    entrypoint: String,
    audit_proxy: String,
    audit_hub: String,
}

struct SharedSources {
    desktop: String,
    mcp_os: String,
    lima: String,
}

struct ProjectSources {
    compose: String,
    claude: String,
    cli: String,
    entrypoint: String,
    audit_proxy: String,
    audit_hub: String,
}

impl LogSources {
    fn of(shared: SharedSources, project: ProjectSources) -> Self {
        Self {
            compose: project.compose,
            desktop: shared.desktop,
            mcp_os: shared.mcp_os,
            claude: project.claude,
            cli: project.cli,
            lima: shared.lima,
            entrypoint: project.entrypoint,
            audit_proxy: project.audit_proxy,
            audit_hub: project.audit_hub,
        }
    }
}

pub(crate) fn merge_log_sources(sources: LogSources, project: &str) -> String {
    let compose = prefix_lines("compose", &sources.compose, Some(project));
    let desktop = prefix_lines("desktop", &sources.desktop, None);
    let mcp_os = prefix_lines("mcp-os", &sources.mcp_os, None);
    let claude = prefix_lines("claude", &sources.claude, None);
    let cli = prefix_lines("cli", &sources.cli, None);
    let lima = prefix_lines("lima", &sources.lima, None);
    let entrypoint = prefix_lines("entrypoint", &sources.entrypoint, None);
    let audit_proxy = prefix_lines("audit-proxy", &sources.audit_proxy, None);
    let audit_hub = prefix_lines("audit-hub", &sources.audit_hub, None);

    speedwave_runtime::api::log_sanitizer::sanitize(&format!(
        "{compose}{desktop}{mcp_os}{claude}{cli}{lima}{entrypoint}{audit_proxy}{audit_hub}"
    ))
}

const COMPOSE_LOGS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

static COMPOSE_LOGS_IN_FLIGHT: std::sync::Mutex<std::collections::BTreeSet<String>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());

async fn fetch_compose_logs_bounded(projects: Vec<String>, tail: u32) -> String {
    compose_logs_of(projects, tail, COMPOSE_LOGS_TIMEOUT, read_compose_logs).await
}

async fn compose_logs_of(
    projects: Vec<String>,
    tail: u32,
    timeout: std::time::Duration,
    read: fn(&str, u32) -> String,
) -> String {
    let mut combined = String::new();
    for (index, project) in projects.iter().enumerate() {
        let raw = project_compose_logs(project, tail, timeout, read).await;
        combined.push_str(&if index == 0 {
            raw
        } else {
            qualify_compose_sources(&raw, project)
        });
        combined.push('\n');
    }
    combined
}

async fn project_compose_logs(
    project: &str,
    tail: u32,
    timeout: std::time::Duration,
    read: fn(&str, u32) -> String,
) -> String {
    let Some(guard) = InFlightGuard::claim(project) else {
        return compose_busy_marker();
    };
    let name = project.to_string();
    let handle = tokio::task::spawn_blocking(move || {
        let _guard = guard;
        read(&name, tail)
    });
    match tokio::time::timeout(timeout, handle).await {
        Ok(Ok(logs)) => logs,
        Ok(Err(e)) => {
            log::warn!("compose logs task of '{project}' failed: {e}");
            String::new()
        }
        Err(_) => {
            log::warn!("compose logs of '{project}' timed out, container engine busy");
            compose_busy_marker()
        }
    }
}

fn read_compose_logs(project: &str, tail: u32) -> String {
    let rt = speedwave_runtime::api::runtime::detect_runtime();
    if rt.is_available() {
        rt.compose_logs(project, tail).unwrap_or_default()
    } else {
        String::new()
    }
}

fn compose_busy_marker() -> String {
    format!(
        "compose | {} WARN  container logs unavailable while the container engine is busy — retrying on the next refresh\n",
        speedwave_runtime::api::log_ts::log_timestamp(),
    )
}

fn qualify_compose_sources(raw: &str, project: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for line in raw.split('\n').filter(|line| !line.is_empty()) {
        match split_compose_line(line) {
            Some((container, rest)) => {
                let service = compose_service(container, project);
                out.push_str(&format!("{project}.{service} | {rest}"));
            }
            None => out.push_str(line),
        }
        out.push('\n');
    }
    out
}

struct InFlightGuard(String);

impl InFlightGuard {
    fn claim(project: &str) -> Option<Self> {
        let claimed = COMPOSE_LOGS_IN_FLIGHT
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(project.to_string());
        claimed.then(|| Self(project.to_string()))
    }
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        COMPOSE_LOGS_IN_FLIGHT
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.0);
    }
}

#[tauri::command]
pub(crate) async fn get_all_logs(
    project: Option<String>,
    tail: Option<u32>,
    also_projects: Option<Vec<String>>,
) -> Result<String, String> {
    let tail = tail.unwrap_or(200).min(10_000);
    match project {
        Some(project) => project_logs(project, tail, also_projects).await,
        None => all_projects_logs(tail).await,
    }
}

async fn project_logs(
    project: String,
    tail: u32,
    also_projects: Option<Vec<String>>,
) -> Result<String, String> {
    check_project(&project)?;
    let compose_projects = log_projects(&project, also_projects)?;
    let compose = fetch_compose_logs_bounded(compose_projects, tail).await;

    tokio::task::spawn_blocking(move || {
        let data_dir = speedwave_runtime::api::consts::data_dir();
        let shared = read_shared_sources(desktop_log_dir().as_deref(), data_dir, tail as usize);
        let own = read_project_sources(data_dir, &project, tail as usize, compose);
        merge_log_sources(LogSources::of(shared, own), &project)
    })
    .await
    .map_err(|e| e.to_string())
}

async fn all_projects_logs(tail: u32) -> Result<String, String> {
    let projects =
        speedwave_runtime::api::project::registered_project_names().map_err(|e| e.to_string())?;
    let mut composes = Vec::with_capacity(projects.len());
    for project in &projects {
        composes.push(
            project_compose_logs(project, tail, COMPOSE_LOGS_TIMEOUT, read_compose_logs).await,
        );
    }

    tokio::task::spawn_blocking(move || {
        let data_dir = speedwave_runtime::api::consts::data_dir();
        let shared = read_shared_sources(desktop_log_dir().as_deref(), data_dir, tail as usize);
        let per_project = projects
            .into_iter()
            .zip(composes)
            .map(|(project, compose)| {
                let sources = read_project_sources(data_dir, &project, tail as usize, compose);
                (project, sources)
            })
            .collect();
        merge_all_log_sources(shared, per_project)
    })
    .await
    .map_err(|e| e.to_string())
}

fn read_shared_sources(
    desktop_dir: Option<&std::path::Path>,
    data_dir: &std::path::Path,
    tail: usize,
) -> SharedSources {
    SharedSources {
        desktop: desktop_dir
            .map(|dir| read_tail_desktop_logs(dir, tail))
            .unwrap_or_default(),
        mcp_os: read_file_source("mcp-os", data_dir, "", tail),
        lima: read_file_source("lima", data_dir, "", tail),
    }
}

fn read_project_sources(
    data_dir: &std::path::Path,
    project: &str,
    tail: usize,
    compose: String,
) -> ProjectSources {
    ProjectSources {
        compose,
        claude: read_file_source("claude", data_dir, project, tail),
        cli: read_file_source("cli", data_dir, project, tail),
        entrypoint: read_file_source("entrypoint", data_dir, project, tail),
        audit_proxy: read_file_source("audit-proxy", data_dir, project, tail),
        audit_hub: read_file_source("audit-hub", data_dir, project, tail),
    }
}

fn read_file_source(key: &str, data_dir: &std::path::Path, project: &str, tail: usize) -> String {
    speedwave_runtime::api::diagnostic_sources::resolve_file_path(key, data_dir, project)
        .map(|p| read_tail_sanitized(&p, tail).unwrap_or_default())
        .unwrap_or_default()
}

fn merge_all_log_sources(
    shared: SharedSources,
    per_project: Vec<(String, ProjectSources)>,
) -> String {
    let mut merged = String::new();
    for (project, sources) in per_project {
        let project = project.as_str();
        for (source, raw) in [
            ("compose", &sources.compose),
            ("claude", &sources.claude),
            ("cli", &sources.cli),
            ("entrypoint", &sources.entrypoint),
            ("audit-proxy", &sources.audit_proxy),
            ("audit-hub", &sources.audit_hub),
        ] {
            let compose_project = (source == "compose").then_some(project);
            let lines = prefix_lines(source, raw, compose_project);
            merged.push_str(&scope_lines(project, &lines));
        }
    }
    for (source, raw) in [
        ("desktop", &shared.desktop),
        ("mcp-os", &shared.mcp_os),
        ("lima", &shared.lima),
    ] {
        merged.push_str(&prefix_lines(source, raw, None));
    }
    speedwave_runtime::api::log_sanitizer::sanitize(&merged)
}

fn scope_lines(project: &str, lines: &str) -> String {
    let mut out = String::with_capacity(lines.len());
    for line in lines.lines().filter(|line| !line.is_empty()) {
        out.push_str(project);
        out.push('/');
        out.push_str(line);
        out.push('\n');
    }
    out
}

fn log_projects(project: &str, also: Option<Vec<String>>) -> Result<Vec<String>, String> {
    let mut projects = vec![project.to_string()];
    for other in also.unwrap_or_default() {
        check_project(&other)?;
        if !projects.contains(&other) {
            projects.push(other);
        }
    }
    Ok(projects)
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
mod tests {
    use super::*;

    #[test]
    fn container_logs_sanitize_bearer_token() {
        let raw = "2024-01-15 INFO  Calling API with Bearer sk-ant-api03-secret123\nDone.";
        let sanitized = speedwave_runtime::api::log_sanitizer::sanitize(raw);
        assert!(
            !sanitized.contains("sk-ant-api03-secret123"),
            "Bearer token should be redacted in container logs: {sanitized}"
        );
        assert!(
            sanitized.contains("Bearer ***REDACTED***"),
            "Should contain redacted marker: {sanitized}"
        );
        assert!(
            sanitized.contains("Done."),
            "Non-secret content should remain: {sanitized}"
        );
    }

    #[test]
    fn container_logs_sanitize_slack_token() {
        let raw = "mcp-hub | Connecting with token xoxb-1234567890-abcdefghij";
        let sanitized = speedwave_runtime::api::log_sanitizer::sanitize(raw);
        assert!(
            !sanitized.contains("xoxb-1234567890-abcdefghij"),
            "Slack token should be redacted in container logs: {sanitized}"
        );
        assert!(
            sanitized.contains("***REDACTED_SLACK_TOKEN***"),
            "Should contain Slack redacted marker: {sanitized}"
        );
    }

    #[test]
    fn container_logs_sanitize_api_key_assignment() {
        let raw = "Config loaded: api_key=sk-proj-abc123def456 endpoint=https://api.example.com";
        let sanitized = speedwave_runtime::api::log_sanitizer::sanitize(raw);
        assert!(
            !sanitized.contains("sk-proj-abc123def456"),
            "API key should be redacted in container logs: {sanitized}"
        );
        assert!(
            sanitized.contains("api_key=***REDACTED***"),
            "Should contain redacted api_key: {sanitized}"
        );
        assert!(
            sanitized.contains("https://api.example.com"),
            "Non-secret content should remain: {sanitized}"
        );
    }

    #[test]
    fn compose_logs_sanitize_bearer_token() {
        let raw = concat!(
            "claude_1  | Starting session\n",
            "mcp_hub_1 | Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.sig123\n",
            "mcp_hub_1 | Ready\n"
        );
        let sanitized = speedwave_runtime::api::log_sanitizer::sanitize(raw);
        assert!(
            !sanitized.contains("eyJhbGciOiJIUzI1NiJ9"),
            "JWT in compose logs should be redacted: {sanitized}"
        );
        assert!(
            sanitized.contains("Starting session"),
            "Non-secret lines should remain: {sanitized}"
        );
        assert!(
            sanitized.contains("Ready"),
            "Non-secret lines should remain: {sanitized}"
        );
    }

    #[test]
    fn compose_logs_sanitize_multiple_secrets() {
        let raw = concat!(
            "hub | password=hunter2 connecting\n",
            "hub | using token xoxb-slack-secret-token\n",
            "hub | Bearer my-bearer-token in header\n",
        );
        let sanitized = speedwave_runtime::api::log_sanitizer::sanitize(raw);
        assert!(
            !sanitized.contains("hunter2"),
            "Password should be redacted: {sanitized}"
        );
        assert!(
            !sanitized.contains("xoxb-slack-secret-token"),
            "Slack token should be redacted: {sanitized}"
        );
        assert!(
            !sanitized.contains("my-bearer-token"),
            "Bearer token should be redacted: {sanitized}"
        );
    }

    #[test]
    fn container_logs_sanitize_plain_text_unchanged() {
        let raw = "2024-01-15 INFO  Container started successfully on port 4000\nHealthcheck OK";
        let sanitized = speedwave_runtime::api::log_sanitizer::sanitize(raw);
        assert_eq!(
            sanitized, raw,
            "Plain log lines without secrets should pass through unchanged"
        );
    }

    #[cfg(unix)]
    #[test]
    fn read_tail_sanitized_refuses_a_symlinked_source() {
        let tmp = tempfile::tempdir().unwrap();
        let secret = tmp.path().join("secret.txt");
        std::fs::write(&secret, "sk-ant-SECRET\n").unwrap();
        let link = tmp.path().join("entrypoint.log");
        std::os::unix::fs::symlink(&secret, &link).unwrap();

        let out = read_tail_sanitized(&link, 100);
        assert!(
            out.is_err() || !out.unwrap().contains("SECRET"),
            "a symlinked log source must not be followed"
        );
    }

    #[test]
    fn read_tail_sanitized_returns_empty_for_missing_file() {
        let path = std::path::Path::new("/tmp/nonexistent-speedwave-test/claude-session.log");
        let result = read_tail_sanitized(path, 200).unwrap();
        assert_eq!(result, "");
    }

    #[test]
    fn read_tail_sanitized_reads_and_sanitizes() {
        let tmp = tempfile::tempdir().unwrap();
        let log_content = "2026-04-07T14:30:00.000+02:00 SESSION: started\n2026-04-07T14:30:01.000+02:00 STDERR: Bearer sk-ant-secret-key-abc\n2026-04-07T14:30:02.000+02:00 SESSION: stopped\n";
        let log_path = tmp.path().join("claude-session.log");
        std::fs::write(&log_path, log_content).unwrap();

        let result = read_tail_sanitized(&log_path, 200).unwrap();

        assert!(
            result.contains("SESSION: started"),
            "should contain session markers: {result}"
        );
        assert!(
            !result.contains("sk-ant-secret-key-abc"),
            "should redact bearer tokens: {result}"
        );
    }

    #[test]
    fn read_tail_sanitized_respects_tail_limit() {
        let tmp = tempfile::tempdir().unwrap();
        let log_path = tmp.path().join("test.log");
        std::fs::write(&log_path, "line1\nline2\nline3\nline4\nline5\n").unwrap();

        let result = read_tail_sanitized(&log_path, 2).unwrap();
        assert!(!result.contains("line3"), "should only have last 2 lines");
        assert!(result.contains("line4"), "result: {result}");
        assert!(result.contains("line5"), "result: {result}");
    }

    #[test]
    fn has_source_prefix_matches_compose_container_format() {
        assert!(has_source_prefix("speedwave_acme_mcp_hub | hello"));
        assert!(has_source_prefix("claude_1 | INFO foo"));
        assert!(has_source_prefix("a.b-c | x"));
    }

    #[test]
    fn has_source_prefix_rejects_lines_without_pipe() {
        assert!(!has_source_prefix("plain log line without pipe"));
        assert!(!has_source_prefix("2026-05-06T19:58:38 INFO msg"));
    }

    #[test]
    fn has_source_prefix_rejects_empty_token() {
        assert!(!has_source_prefix("| only pipe"));
        assert!(!has_source_prefix(" | leading-space"));
    }

    #[test]
    fn has_source_prefix_rejects_token_with_spaces() {
        assert!(!has_source_prefix("a b | c"));
    }

    #[test]
    fn rewrite_desktop_level_unwraps_known_levels() {
        let line = "2026-05-06T19:58:38.724+0200 [INFO][speedwave_desktop::integrations_cmd] hi";
        let out = rewrite_desktop_bracketed_level(line);
        assert_eq!(
            out,
            "2026-05-06T19:58:38.724+0200 INFO [speedwave_desktop::integrations_cmd] hi"
        );
    }

    #[test]
    fn prefix_lines_unwraps_the_bracketed_level_of_cli_lines() {
        let raw = "2026-11-27T10:00:00.000+01:00 [INFO][speedwave_cli::x] hi\n";
        assert_eq!(
            prefix_lines("cli", raw, None),
            "cli | 2026-11-27T10:00:00.000+01:00 INFO [speedwave_cli::x] hi\n"
        );
    }

    #[test]
    fn rewrite_desktop_level_supports_warn_error_debug_trace_warning() {
        for lvl in ["DEBUG", "INFO", "WARN", "WARNING", "ERROR", "TRACE"] {
            let line = format!("2026-05-06T19:58:38.724+0200 [{lvl}][target] msg");
            let out = rewrite_desktop_bracketed_level(&line);
            assert!(
                out.contains(&format!(" {lvl} [target]")),
                "expected unbracketed {lvl} with trailing space (frontend LEVEL_RE needs \\s+), got: {out}"
            );
        }
    }

    #[test]
    fn rewrite_desktop_level_handles_colon_offset_timestamp() {
        let line = "2026-05-12T14:34:02.814+02:00 [WARN][speedwave_desktop::x] msg";
        let out = rewrite_desktop_bracketed_level(line);
        assert_eq!(
            out,
            "2026-05-12T14:34:02.814+02:00 WARN [speedwave_desktop::x] msg"
        );
    }

    #[test]
    fn rewrite_desktop_level_passes_through_unknown_levels() {
        let line = "2026-05-06T19:58:38 [VERBOSE][x] msg";
        assert_eq!(rewrite_desktop_bracketed_level(line), line);
    }

    #[test]
    fn rewrite_desktop_level_passes_through_lines_without_timestamp() {
        let line = "stack trace continued";
        assert_eq!(rewrite_desktop_bracketed_level(line), line);
    }

    #[test]
    fn prefix_lines_passthrough_for_compose_format_when_no_project() {
        let raw = "claude_1 | hello\nmcp_hub_1 | world";
        let out = prefix_lines("compose", raw, None);
        assert!(out.contains("claude_1 | hello"));
        assert!(out.contains("mcp_hub_1 | world"));
        assert!(!out.contains("compose | claude_1"));
    }

    #[test]
    fn prefix_lines_strips_compose_project_prefix_when_project_supplied() {
        let prefix = speedwave_runtime::api::consts::compose_prefix();
        let raw = format!("{prefix}_my_proj_mcp_hub | line a\nother_container | line b");
        let out = prefix_lines("compose", &raw, Some("my_proj"));
        assert!(
            out.contains("mcp-hub | line a"),
            "prefix must be stripped, got: {out}"
        );
        assert!(
            out.contains("other_container | line b"),
            "unrelated container survives, got: {out}"
        );
        assert!(!out.contains(&format!("{prefix}_my_proj_mcp_hub | line a")));
    }

    #[test]
    fn prefix_lines_prepends_source_for_plain_lines() {
        let raw = "2026-05-06T19:58:38 INFO mcp-os started\nready";
        let out = prefix_lines("mcp-os", raw, None);
        assert!(out.contains("mcp-os | 2026-05-06T19:58:38 INFO mcp-os started"));
        assert!(out.contains("mcp-os | ready"));
    }

    #[test]
    fn prefix_lines_rewrites_desktop_bracketed_level() {
        let raw = "2026-05-06T19:58:38.724+0200 [INFO][speedwave_desktop::integrations_cmd] hi";
        let out = prefix_lines("desktop", raw, None);
        assert!(
            out.contains("desktop | 2026-05-06T19:58:38.724+0200 INFO [speedwave_desktop::integrations_cmd] hi"),
            "expected unwrapped level + desktop prefix, got: {out}"
        );
    }

    #[test]
    fn prefix_lines_skips_empty_lines() {
        let raw = "first\n\nsecond\n";
        let out = prefix_lines("desktop", raw, None);
        let pipe_count = out.matches("desktop | ").count();
        assert_eq!(pipe_count, 2, "expected 2 prefixed lines, got: {out}");
    }

    #[test]
    fn prefix_lines_does_not_double_rewrite_when_source_is_not_desktop() {
        let raw = "2026-05-06T19:58:38 [INFO] foo";
        let out = prefix_lines("mcp-os", raw, None);
        assert!(
            out.contains("mcp-os | 2026-05-06T19:58:38 [INFO] foo"),
            "non-desktop source must NOT unwrap brackets; got: {out}"
        );
    }

    #[test]
    fn merge_log_sources_handles_missing_files_as_empty() {
        let merged = merge_log_sources(
            LogSources {
                compose: String::new(),
                desktop: String::new(),
                mcp_os: String::new(),
                claude: String::new(),
                cli: String::new(),
                lima: String::new(),
                entrypoint: String::new(),
                audit_proxy: String::new(),
                audit_hub: String::new(),
            },
            "testproj",
        );
        assert_eq!(merged, "");
    }

    #[test]
    fn merge_log_sources_includes_entrypoint_block() {
        let merged = merge_log_sources(
            LogSources {
                compose: String::new(),
                desktop: String::new(),
                mcp_os: String::new(),
                claude: String::new(),
                cli: String::new(),
                lima: String::new(),
                entrypoint: "2026-07-13T12:00:01+02:00 ERROR FAIL example-plugin: clone failed\n"
                    .to_string(),
                audit_proxy: String::new(),
                audit_hub: String::new(),
            },
            "proj",
        );
        assert!(merged.contains("entrypoint | 2026-07-13T12:00:01+02:00 ERROR FAIL example-plugin"));
    }

    #[test]
    fn merge_log_sources_includes_all_source_tokens_in_dropdown_friendly_form() {
        let prefix = speedwave_runtime::api::consts::compose_prefix();
        let compose_line = format!("{prefix}_testproj_claude | first\n");
        let merged = merge_log_sources(
            LogSources {
                compose: compose_line.clone(),
                desktop: "2026-01-01T00:00:00.000+0000 [INFO][x] d\n".to_string(),
                mcp_os: "ready\n".to_string(),
                claude: "session started\n".to_string(),
                cli: String::new(),
                lima: String::new(),
                entrypoint: String::new(),
                audit_proxy: String::new(),
                audit_hub: String::new(),
            },
            "testproj",
        );
        assert!(
            merged.contains("claude | first"),
            "compose prefix stripped, got: {merged}"
        );
        assert!(!merged.contains(&format!("{prefix}_testproj_claude")));
        assert!(merged.contains("desktop | 2026-01-01T00:00:00.000+0000 INFO [x] d"));
        assert!(merged.contains("mcp-os | ready"));
        assert!(merged.contains("claude | session started"));
    }

    #[test]
    fn logs_view_covers_all_displayable_registry_sources() {
        use speedwave_runtime::api::diagnostic_sources::DIAGNOSTIC_SOURCES;
        let merged = merge_log_sources(
            LogSources {
                compose: "MARKER_compose\n".to_string(),
                desktop: "MARKER_desktop\n".to_string(),
                mcp_os: "MARKER_mcp_os\n".to_string(),
                claude: "MARKER_claude\n".to_string(),
                cli: "MARKER_cli\n".to_string(),
                lima: "MARKER_lima\n".to_string(),
                entrypoint: "MARKER_entrypoint\n".to_string(),
                audit_proxy: "MARKER_audit_proxy\n".to_string(),
                audit_hub: "MARKER_audit_hub\n".to_string(),
            },
            "proj",
        );
        for s in DIAGNOSTIC_SOURCES {
            if s.displayable && s.platforms.available_here() {
                let token = format!("{} | MARKER_{}", s.key, s.key.replace('-', "_"));
                assert!(
                    merged.contains(&token),
                    "displayable registry source '{}' not present in /logs merge \
                     (expected '{token}') — ZIP would carry more than /logs, \
                     violating parity. Merged:\n{merged}",
                    s.key
                );
            }
        }
        assert!(!merged.contains("compose-yml |"), "merged: {merged}");
        assert!(!merged.contains("proxy-usage |"), "merged: {merged}");
    }

    #[test]
    fn merge_log_sources_sanitizes_secrets_across_sources() {
        let merged = merge_log_sources(
            LogSources {
                compose: String::new(),
                desktop:
                    "2026-01-01T00:00:00.000+0000 [INFO][x] auth Bearer sk-ant-api03-secret123\n"
                        .to_string(),
                mcp_os: String::new(),
                claude: String::new(),
                cli: String::new(),
                lima: String::new(),
                entrypoint: String::new(),
                audit_proxy: String::new(),
                audit_hub: String::new(),
            },
            "testproj",
        );
        assert!(
            !merged.contains("sk-ant-api03-secret123"),
            "Bearer token must be redacted, got: {merged}"
        );
    }

    #[test]
    fn merge_log_sources_preserves_compose_block_first() {
        let prefix = speedwave_runtime::api::consts::compose_prefix();
        let compose_line = format!("{prefix}_testproj_claude | START\n");
        let merged = merge_log_sources(
            LogSources {
                compose: compose_line,
                desktop: "desktop_only_line\n".to_string(),
                mcp_os: String::new(),
                claude: String::new(),
                cli: String::new(),
                lima: String::new(),
                entrypoint: String::new(),
                audit_proxy: String::new(),
                audit_hub: String::new(),
            },
            "testproj",
        );
        let compose_idx = merged.find("claude | START").unwrap();
        let desktop_idx = merged.find("desktop | desktop_only_line").unwrap();
        assert!(compose_idx < desktop_idx, "compose block must come first");
    }

    #[test]
    fn merge_log_sources_block_order_mcp_os_before_claude() {
        let merged = merge_log_sources(
            LogSources {
                compose: String::new(),
                desktop: String::new(),
                mcp_os: "mcp_os_line\n".to_string(),
                claude: "claude_line\n".to_string(),
                cli: String::new(),
                lima: String::new(),
                entrypoint: String::new(),
                audit_proxy: String::new(),
                audit_hub: String::new(),
            },
            "testproj",
        );
        let mcp_idx = merged.find("mcp-os | mcp_os_line").unwrap();
        let claude_idx = merged.find("claude | claude_line").unwrap();
        assert!(mcp_idx < claude_idx, "got: {merged}");
    }

    #[test]
    fn prefix_lines_does_not_unwrap_brackets_in_json() {
        let raw = r#"{"ts":"2026-01-01T00:00:00.000Z","recipe":"r","argv":["echo","[INFO]"]}"#;
        let out = prefix_lines("mcp-os", raw, None);
        assert!(
            out.contains(r#"mcp-os | {"ts":"2026-01-01T00:00:00.000Z","recipe":"r","argv":["echo","[INFO]"]}"#),
            "JSON content must pass through verbatim with only the prefix, got: {out}"
        );
    }

    #[test]
    fn read_tail_desktop_logs_returns_empty_when_dir_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let missing = tmp.path().join("nope");
        assert_eq!(read_tail_desktop_logs(&missing, 100), "");
    }

    #[test]
    fn read_tail_desktop_logs_returns_empty_on_empty_dir() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(read_tail_desktop_logs(tmp.path(), 100), "");
    }

    #[test]
    fn read_tail_desktop_logs_tails_single_file() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("speedwave-desktop.log");
        let lines: Vec<String> = (0..10).map(|i| format!("line {i}")).collect();
        std::fs::write(&path, lines.join("\n")).unwrap();
        let out = read_tail_desktop_logs(tmp.path(), 3);
        assert_eq!(out, "line 7\nline 8\nline 9");
    }

    #[test]
    fn read_tail_desktop_logs_merges_rotated_files_in_mtime_order() {
        let tmp = tempfile::tempdir().unwrap();
        let older = tmp.path().join("speedwave-desktop_2026-05-12_08-00-00.log");
        let newer = tmp.path().join("speedwave-desktop.log");
        std::fs::write(&older, "old-1\nold-2").unwrap();
        std::fs::write(&newer, "new-1\nnew-2").unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(&older)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000))
            .unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(&newer)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(2_000_000))
            .unwrap();
        let out = read_tail_desktop_logs(tmp.path(), 10);
        assert!(out.contains("old-1\nold-2\nnew-1\nnew-2"), "got: {out}");
    }

    #[test]
    fn read_tail_desktop_logs_ignores_unrelated_files() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("other.log"), "noise").unwrap();
        std::fs::write(tmp.path().join("speedwave-desktop.txt"), "noise").unwrap();
        std::fs::write(tmp.path().join("speedwave-desktop.log"), "keep").unwrap();
        let out = read_tail_desktop_logs(tmp.path(), 10);
        assert_eq!(out, "keep");
    }

    #[test]
    fn read_tail_desktop_logs_sanitizes_secrets() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("speedwave-desktop.log"),
            "Authorization: Bearer sk-ant-api03-secret",
        )
        .unwrap();
        let out = read_tail_desktop_logs(tmp.path(), 10);
        assert!(!out.contains("sk-ant-api03-secret"), "got: {out}");
        assert!(out.contains("***REDACTED"), "got: {out}");
    }

    #[test]
    fn qualify_compose_sources_names_the_project_before_the_service() {
        let prefix = speedwave_runtime::api::consts::compose_prefix();
        let raw = format!("{prefix}_acme_mcp-hub | [14:34:02] INFO  hello\ncontinued line\n");

        let out = qualify_compose_sources(&raw, "acme");

        assert_eq!(
            out,
            "acme.mcp-hub | [14:34:02] INFO  hello\ncontinued line\n"
        );
    }

    #[test]
    fn compose_lines_of_the_engine_get_the_compose_service_name() {
        let prefix = speedwave_runtime::api::consts::compose_prefix();
        let raw = format!(
            "{prefix}_alpha_mcp_slack |{{\"level\":\"info\"}}\n{prefix}_alpha_claude   | ready\n"
        );

        assert_eq!(
            prefix_lines("compose", &raw, Some("alpha")),
            "mcp-slack | {\"level\":\"info\"}\nclaude | ready\n"
        );
        assert_eq!(
            qualify_compose_sources(&raw, "alpha"),
            "alpha.mcp-slack | {\"level\":\"info\"}\nalpha.claude | ready\n"
        );
    }

    #[test]
    fn log_projects_lists_the_primary_first_without_duplicates() {
        let projects = log_projects(
            "acme",
            Some(vec![
                "globex".to_string(),
                "acme".to_string(),
                "globex".to_string(),
            ]),
        )
        .unwrap();

        assert_eq!(projects, vec!["acme", "globex"]);
    }

    #[test]
    fn log_projects_refuses_an_invalid_project_name() {
        assert!(log_projects("acme", Some(vec!["../x".to_string()])).is_err());
    }

    #[test]
    fn compose_busy_marker_has_parseable_shape() {
        let marker = compose_busy_marker();
        assert!(marker.starts_with("compose | 2"), "got: {marker}");
        assert!(marker.contains(" WARN  "), "got: {marker}");
        assert!(marker.ends_with('\n'), "got: {marker}");
    }

    fn block_on<T>(future: impl std::future::Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(future)
    }

    fn mock_compose_logs(project: &str, _tail: u32) -> String {
        let prefix = speedwave_runtime::api::consts::compose_prefix();
        match project {
            "slow-p" => {
                std::thread::sleep(std::time::Duration::from_millis(400));
                format!("{prefix}_slow-p_claude | slow line\n")
            }
            other => format!("{prefix}_{other}_claude | line of {other}\n"),
        }
    }

    #[test]
    fn a_project_whose_fetch_is_in_flight_gets_the_busy_marker() {
        let _held = InFlightGuard::claim("busy-p").unwrap();

        let out = block_on(compose_logs_of(
            vec!["busy-p".to_string()],
            10,
            std::time::Duration::from_secs(1),
            mock_compose_logs,
        ));

        assert!(out.contains("container logs unavailable"), "got: {out}");
    }

    #[test]
    fn a_busy_project_does_not_drop_the_lines_of_the_others() {
        let _held = InFlightGuard::claim("busy2-p").unwrap();

        let out = block_on(compose_logs_of(
            vec![
                "first-p".to_string(),
                "busy2-p".to_string(),
                "third-p".to_string(),
            ],
            10,
            std::time::Duration::from_secs(1),
            mock_compose_logs,
        ));

        assert!(out.contains("line of first-p"), "got: {out}");
        assert!(
            out.contains("third-p.claude | line of third-p"),
            "got: {out}"
        );
        assert!(out.contains("container logs unavailable"), "got: {out}");
    }

    #[test]
    fn a_project_that_times_out_is_skipped_for_that_poll_only() {
        let out = block_on(compose_logs_of(
            vec!["slow-p".to_string(), "fast-p".to_string()],
            10,
            std::time::Duration::from_millis(50),
            mock_compose_logs,
        ));

        assert!(!out.contains("slow line"), "got: {out}");
        assert!(out.contains("container logs unavailable"), "got: {out}");
        assert!(out.contains("fast-p.claude | line of fast-p"), "got: {out}");
    }

    #[test]
    fn a_project_that_timed_out_is_busy_until_its_read_ends() {
        block_on(async {
            let timeout = std::time::Duration::from_millis(50);
            let first = project_compose_logs("slow-p", 10, timeout, mock_compose_logs).await;
            let second = project_compose_logs("slow-p", 10, timeout, mock_compose_logs).await;

            assert!(first.contains("container logs unavailable"), "got: {first}");
            assert!(
                second.contains("container logs unavailable"),
                "got: {second}"
            );
        });
    }

    fn write_source(data_dir: &std::path::Path, key: &str, project: &str, content: &str) {
        let path =
            speedwave_runtime::api::diagnostic_sources::resolve_file_path(key, data_dir, project)
                .unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    fn two_projects_merged(tmp: &std::path::Path) -> String {
        let desktop_dir = tmp.join("desktop-logs");
        std::fs::create_dir_all(&desktop_dir).unwrap();
        std::fs::write(desktop_dir.join("speedwave-desktop.log"), "desktop line\n").unwrap();
        write_source(tmp, "mcp-os", "", "os line\n");
        write_source(tmp, "claude", "resql", "claude of resql\n");
        write_source(tmp, "claude", "speedwave", "claude of speedwave\n");
        write_source(tmp, "entrypoint", "speedwave", "entrypoint of speedwave\n");
        write_source(
            tmp,
            "audit-hub",
            "resql",
            "{\"ts\":\"2026-01-01T00:00:00Z\"}\n",
        );

        let shared = read_shared_sources(Some(&desktop_dir), tmp, 100);
        let per_project = ["resql", "speedwave"]
            .iter()
            .map(|project| {
                let compose = format!("compose line of {project}\n");
                (
                    project.to_string(),
                    read_project_sources(tmp, project, 100, compose),
                )
            })
            .collect();
        merge_all_log_sources(shared, per_project)
    }

    #[test]
    fn all_projects_logs_prefix_project_sources_with_the_project() {
        let tmp = tempfile::tempdir().unwrap();

        let merged = two_projects_merged(tmp.path());

        for line in [
            "resql/compose | compose line of resql",
            "resql/claude | claude of resql",
            "resql/audit-hub | {\"ts\":\"2026-01-01T00:00:00Z\"}",
            "speedwave/compose | compose line of speedwave",
            "speedwave/claude | claude of speedwave",
            "speedwave/entrypoint | entrypoint of speedwave",
        ] {
            assert!(merged.contains(line), "missing '{line}' in: {merged}");
        }
        assert!(!merged.contains("resql/entrypoint"), "got: {merged}");
    }

    #[test]
    fn all_projects_logs_carry_shared_sources_once_without_a_prefix() {
        let tmp = tempfile::tempdir().unwrap();

        let merged = two_projects_merged(tmp.path());

        assert_eq!(merged.matches("desktop | desktop line").count(), 1);
        assert_eq!(merged.matches("mcp-os | os line").count(), 1);
        assert!(!merged.contains("resql/desktop"), "got: {merged}");
        assert!(!merged.contains("speedwave/mcp-os"), "got: {merged}");
    }

    #[test]
    fn all_projects_logs_keep_projects_in_the_given_order() {
        let tmp = tempfile::tempdir().unwrap();

        let merged = two_projects_merged(tmp.path());

        let resql = merged.find("resql/claude").unwrap();
        let speedwave = merged.find("speedwave/claude").unwrap();
        assert!(resql < speedwave, "got: {merged}");
    }

    #[test]
    fn all_projects_logs_name_compose_containers_under_the_project() {
        let prefix = speedwave_runtime::api::consts::compose_prefix();
        let sources = ProjectSources {
            compose: format!("{prefix}_resql_mcp_hub | up\n"),
            claude: String::new(),
            cli: String::new(),
            entrypoint: String::new(),
            audit_proxy: String::new(),
            audit_hub: String::new(),
        };
        let shared = SharedSources {
            desktop: String::new(),
            mcp_os: String::new(),
            lima: String::new(),
        };

        let merged = merge_all_log_sources(shared, vec![("resql".to_string(), sources)]);

        assert_eq!(merged, "resql/mcp-hub | up\n");
    }

    #[test]
    fn all_projects_logs_sanitize_secrets() {
        let tmp = tempfile::tempdir().unwrap();
        write_source(
            tmp.path(),
            "claude",
            "resql",
            "Bearer sk-ant-api03-secret123\n",
        );
        let own = read_project_sources(tmp.path(), "resql", 10, String::new());
        let shared = read_shared_sources(None, tmp.path(), 10);

        let merged = merge_all_log_sources(shared, vec![("resql".to_string(), own)]);

        assert!(!merged.contains("sk-ant-api03-secret123"), "got: {merged}");
    }

    #[test]
    fn a_single_project_keeps_its_source_names_without_a_prefix() {
        let tmp = tempfile::tempdir().unwrap();
        write_source(tmp.path(), "claude", "resql", "claude of resql\n");
        let shared = read_shared_sources(None, tmp.path(), 10);
        let own = read_project_sources(tmp.path(), "resql", 10, String::new());

        let merged = merge_log_sources(LogSources::of(shared, own), "resql");

        assert_eq!(merged, "claude | claude of resql\n");
    }
}
