#![expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]

use super::*;

fn args(items: &[&str]) -> Vec<String> {
    items.iter().map(ToString::to_string).collect()
}

#[test]
fn no_arguments_mean_the_normal_mode() {
    let launch = plan(&[], None).unwrap();
    assert_eq!(launch.mode, Mode::Normal);
    assert!(launch.config.is_none());
}

#[test]
fn the_read_only_sandbox_selects_the_read_only_mode() {
    let launch = plan(&args(&["--sandbox", "read-only"]), None).unwrap();
    assert_eq!(launch.mode, Mode::ReadOnly);
}

#[test]
fn the_full_access_sandbox_selects_the_normal_mode() {
    let launch = plan(&args(&["--sandbox", "danger-full-access"]), None).unwrap();
    assert_eq!(launch.mode, Mode::Normal);
}

#[test]
fn an_unknown_sandbox_is_refused() {
    let refused = plan(&args(&["--sandbox", "workspace-write"]), None).unwrap_err();
    assert_eq!(refused, LaunchRefused::UnknownSandbox);
}

#[test]
fn any_other_argument_is_refused() {
    for other in [
        args(&["--model", "x"]),
        args(&["--sandbox"]),
        args(&["--sandbox", "read-only", "--extra"]),
    ] {
        assert_eq!(
            plan(&other, None).unwrap_err(),
            LaunchRefused::UnknownArguments
        );
    }
}

#[test]
fn settings_become_the_config_overrides_when_they_are_an_object() {
    let launch = plan(&[], Some(r#"{"model_reasoning_summary":"auto"}"#)).unwrap();
    assert_eq!(
        launch.config.unwrap()["model_reasoning_summary"],
        serde_json::json!("auto")
    );
}

#[test]
fn settings_that_are_not_an_object_are_refused() {
    for settings in ["[1]", "\"x\"", "not json"] {
        assert_eq!(
            plan(&[], Some(settings)).unwrap_err(),
            LaunchRefused::SettingsNotObject
        );
    }
}
