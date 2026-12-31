//! `speedwave default` shows, lists and sets the default harness and model pair of a project.

#![expect(
    clippy::expect_used,
    reason = "test code: panics on setup failure are acceptable"
)]

use std::path::Path;
use std::process::{Command, Output};

const PROJECT: &str = "acme";

const ANTHROPIC_DEFAULT: &str = r#"{"llm":{"schema_version":1,
    "configurations":[{"id":"anthropic","kind":"anthropic_oauth","name":"Anthropic subscription"}],
    "default":{"harness":"claude-code","configuration_id":"anthropic"}}}"#;

fn data_dir_with_project(settings: &str) -> tempfile::TempDir {
    let root = tempfile::tempdir().expect("tempdir");
    let data = root.path().join("speedwave-test");
    let project_dir = root.path().join("code");
    std::fs::create_dir_all(&project_dir).expect("create project dir");
    speedwave_runtime::api::settings::register_project_in(
        &data,
        PROJECT,
        project_dir.to_str().expect("utf-8 project dir"),
    )
    .expect("register project");
    let file = data.join("projects").join(PROJECT).join("settings.json");
    std::fs::create_dir_all(file.parent().expect("settings parent")).expect("create settings dir");
    std::fs::write(file, settings).expect("write settings");
    root
}

fn speedwave(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_speedwave"))
        .args(args)
        .env("SPEEDWAVE_DATA_DIR", root.join("speedwave-test"))
        .env("HOME", root)
        .output()
        .expect("run speedwave")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn default_shows_the_pair_the_project_starts() {
    let root = data_dir_with_project(ANTHROPIC_DEFAULT);

    let output = speedwave(root.path(), &["default", "--project", PROJECT]);

    assert!(output.status.success(), "{output:?}");
    let text = stdout(&output);
    assert!(text.contains("claude-code"), "{text}");
    assert!(text.contains("(account default)"), "{text}");
    assert!(
        text.contains("Anthropic subscription (anthropic)"),
        "{text}"
    );
}

#[test]
fn default_list_names_a_default_pair_without_a_model() {
    let root = data_dir_with_project(ANTHROPIC_DEFAULT);

    let output = speedwave(root.path(), &["default", "list", "--project", PROJECT]);

    assert!(output.status.success(), "{output:?}");
    let text = stdout(&output);
    assert!(text.contains("HARNESS"), "{text}");
    assert!(
        text.contains(
            "Default: claude-code with (account default) on Anthropic subscription (anthropic)"
        ),
        "{text}"
    );
}

#[test]
fn default_set_writes_the_pair_and_default_shows_it() {
    let root = data_dir_with_project(ANTHROPIC_DEFAULT);
    let listed = stdout(&speedwave(
        root.path(),
        &["default", "list", "--project", PROJECT],
    ));
    let model = listed
        .lines()
        .skip(1)
        .filter_map(|line| line.split_whitespace().nth(1))
        .find(|model| *model != "(account")
        .expect("the list names a model")
        .to_string();

    let set = speedwave(
        root.path(),
        &[
            "default",
            "set",
            "claude-code",
            &model,
            "--project",
            PROJECT,
        ],
    );

    assert!(set.status.success(), "{set:?}");
    let shown = stdout(&speedwave(root.path(), &["default", "--project", PROJECT]));
    assert!(shown.contains(&model), "{shown}");
}

#[test]
fn default_set_of_a_model_nothing_offers_is_a_usage_error() {
    let root = data_dir_with_project(ANTHROPIC_DEFAULT);

    let output = speedwave(
        root.path(),
        &[
            "default",
            "set",
            "claude-code",
            "no-such-model",
            "--project",
            PROJECT,
        ],
    );

    assert_eq!(output.status.code(), Some(2), "{output:?}");
}
