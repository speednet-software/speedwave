//! Drift detector: test code must never resolve the production data dir via `consts::data_dir()`.
//! Literal tokens only (see `prod_data_dir_untouched.rs` for transitive). Bypass: `// SSOT-allow:`.

#![expect(
    clippy::expect_used,
    reason = "test assertions on setup/mock calls that must not silently fail"
)]

use std::path::{Path, PathBuf};

fn walk_rs(root: &Path, out: &mut Vec<PathBuf>) {
    let dir = match std::fs::read_dir(root) {
        Ok(d) => d,
        Err(_) => return,
    };
    for entry in dir.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if path.is_dir() {
            if name == "target" || name.starts_with(".") {
                continue;
            }
            walk_rs(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn manifest_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("workspace root")
        .parent()
        .expect("repo root")
        .to_path_buf()
}

const PATTERNS: &[&str] = &[
    "speedwave_runtime::api::consts::data_dir()",
    "crate::consts::data_dir()",
    "consts::data_dir()",
    "force_remove_project_containers_with_run_fn(",
    "configured_project_container_names(",
    "force_remove_project_containers(",
    "detect_oauth_action_required(",
    "is_plugin_configured(",
    "is_service_configured(",
    "compose_file_path(",
    "settings::update(",
    "settings::update_machine(",
    "settings::load(",
    "settings::load_machine(",
    "settings::limits(",
    "save_tokens(",
    "token_dir(",
];

fn cfg_test_guards_a_module(lines: &[&str], cfg_idx: usize) -> bool {
    for l in lines.iter().skip(cfg_idx + 1) {
        let l = l.trim_start();
        if l.is_empty() || l.starts_with("//") || l.starts_with("#[") {
            continue;
        }
        let is_mod =
            l.starts_with("mod ") || l.starts_with("pub mod ") || l.starts_with("pub(crate) mod ");
        return is_mod && !l.trim_end().ends_with(';');
    }
    false
}

fn is_in_test_module(lines: &[&str], idx: usize) -> bool {
    for i in (0..idx).rev() {
        let l = lines[i].trim_start();
        if l.starts_with("mod tests") || l.starts_with("#[test]") {
            return true;
        }
        if (l.starts_with("#[cfg(test)]") || l.starts_with("#[cfg(any(test"))
            && cfg_test_guards_a_module(lines, i)
        {
            return true;
        }
        if l == "}" && lines[i].starts_with('}') {
            return false;
        }
    }
    false
}

fn is_integration_test_file(rel_str: &str) -> bool {
    rel_str.contains("/tests/")
}

fn in_string_literal(line: &str, pos: usize) -> bool {
    let mut in_str = false;
    let mut escaped = false;
    for (i, c) in line.char_indices() {
        if i >= pos {
            break;
        }
        if escaped {
            escaped = false;
            continue;
        }
        match c {
            '\\' => escaped = true,
            '"' => in_str = !in_str,
            _ => {}
        }
    }
    in_str
}

fn matches_bare_call(line: &str, pat: &str) -> bool {
    let mut start = 0;
    while let Some(pos) = line[start..].find(pat) {
        let abs = start + pos;
        let boundary = abs == 0
            || !line[..abs]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        if boundary && !in_string_literal(line, abs) {
            return true;
        }
        start = abs + pat.len();
    }
    false
}

fn has_allow_marker(line: &str, prev: Option<&&str>) -> bool {
    line.contains("// SSOT-allow:") || prev.is_some_and(|p| p.contains("// SSOT-allow:"))
}

const ALLOWLISTED_FILES: &[&str] = &[
    "crates/speedwave-runtime/tests/prune_previous_bundle_behaviour.rs",
    "crates/speedwave-runtime/tests/data_dir_integration.rs",
    "crates/speedwave-runtime/tests/no_raw_data_dir_in_tests.rs",
];

#[test]
fn no_raw_data_dir_in_test_regions() {
    let root = manifest_root();
    let crates_root = root.join("crates");
    let desktop_src = root.join("desktop").join("src-tauri").join("src");
    let desktop_tests = root.join("desktop").join("src-tauri").join("tests");

    let mut files = Vec::new();
    walk_rs(&crates_root, &mut files);
    walk_rs(&desktop_src, &mut files);
    walk_rs(&desktop_tests, &mut files);

    let mut violations: Vec<String> = Vec::new();
    for file in &files {
        let rel = file.strip_prefix(&root).unwrap_or(file);
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        if ALLOWLISTED_FILES.iter().any(|f| rel_str == *f) {
            continue;
        }
        let content = match std::fs::read_to_string(file) {
            Ok(c) => c,
            Err(_) => continue,
        };
        let lines: Vec<&str> = content.lines().collect();
        let whole_file_is_test = is_integration_test_file(&rel_str);
        for (idx, line) in lines.iter().enumerate() {
            let trimmed = line.trim_start();
            if trimmed.starts_with("//") {
                continue;
            }
            let prev = if idx > 0 { lines.get(idx - 1) } else { None };
            if has_allow_marker(line, prev) {
                continue;
            }
            if let Some(pat) = PATTERNS.iter().find(|p| matches_bare_call(line, p)) {
                if whole_file_is_test || is_in_test_module(&lines, idx) {
                    violations.push(format!(
                        "{}:{}: matches {pat:?}\n  > {}",
                        rel.display(),
                        idx + 1,
                        line.trim_end()
                    ));
                }
            }
        }
    }

    assert!(
        violations.is_empty(),
        "found {} bare `data_dir()` call(s) inside test regions — pass an explicit \
         tempdir to the `_in` variant (or add a `// SSOT-allow: <reason>` marker):\n\n{}",
        violations.len(),
        violations.join("\n\n")
    );
}

fn flagged_lines(source: &str) -> Vec<usize> {
    let lines: Vec<&str> = source.lines().collect();
    (0..lines.len())
        .filter(|&idx| {
            PATTERNS.iter().any(|p| matches_bare_call(lines[idx], p))
                && is_in_test_module(&lines, idx)
        })
        .collect()
}

#[test]
fn cfg_test_module_declaration_does_not_mark_following_production_code_as_test() {
    let source = "#[cfg(test)]\nmod test_support;\n\nfn production() {\n    update_in(crate::consts::data_dir(), 1);\n}\n";
    assert!(flagged_lines(source).is_empty());
}

#[test]
fn cfg_test_inline_module_still_flags_a_bare_call() {
    let source = "#[cfg(test)]\nmod tests {\n    fn t() {\n        let d = crate::consts::data_dir();\n    }\n}\n";
    assert_eq!(flagged_lines(source), vec![3]);
}
