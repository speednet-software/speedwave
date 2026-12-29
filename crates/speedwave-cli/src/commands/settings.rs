use std::io::IsTerminal;

use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{json, Value};
use speedwave_runtime::api::settings::{self, Effective, Locks, Saved};

use super::pending::print_pending;
use crate::cli_action::{SchemaKind, Scope, SettingInput};
use crate::{settings_path, stdin_input};

const MACHINE_NOTE: &str = "Machine settings can change the containers of every project. Run `speedwave apply --project <name> --dry-run` to see what is pending.";

struct Shown {
    body: String,
    locked: Vec<String>,
}

pub(super) fn get(scope: &Scope, path: Option<&str>, json: bool) -> anyhow::Result<()> {
    let schema = schema_of(scope_kind(scope));
    if let Some(path) = path {
        settings_path::ensure_known(&schema, path)?;
    }
    let (tree, locks) = effective(scope)?;
    let tree = settings_path::hide_credentials(settings_path::prune_nulls(tree), &schema);
    let shown = show(tree, path, &|field| locks.is_locked(field), json)?;
    out_raw!("{}", shown.body);
    if !json && !shown.locked.is_empty() {
        err!(
            "Locked by your organization (MDM): {}",
            shown.locked.join(", ")
        );
    }
    Ok(())
}

pub(super) fn set(scope: &Scope, path: &str, input: &SettingInput) -> anyhow::Result<()> {
    if matches!(input, SettingInput::Argument(_)) {
        settings_path::ensure_argument_allowed(&schema_of(scope_kind(scope)), path)?;
    }
    let raw = raw_text(input, || read_stdin_value(path))?;
    change(scope, path, Some(settings_path::parse_value(&raw)))
}

pub(super) fn unset(scope: &Scope, path: &str) -> anyhow::Result<()> {
    change(scope, path, None)
}

pub(super) fn schema(kind: SchemaKind) -> anyhow::Result<()> {
    out_raw!("{}", schema_text(kind)?);
    Ok(())
}

fn schema_of(kind: SchemaKind) -> Value {
    match kind {
        SchemaKind::Project => settings::project_settings_schema(),
        SchemaKind::Machine => settings::machine_settings_schema(),
        SchemaKind::Managed => settings::managed_config_schema(),
    }
}

fn scope_kind(scope: &Scope) -> SchemaKind {
    match scope {
        Scope::Project(_) => SchemaKind::Project,
        Scope::Machine => SchemaKind::Machine,
    }
}

fn effective(scope: &Scope) -> anyhow::Result<(Value, Locks)> {
    match scope {
        Scope::Project(project) => parts(settings::load(project)?),
        Scope::Machine => parts(settings::load_machine()?),
    }
}

fn parts<T: Serialize>(effective: Effective<T>) -> anyhow::Result<(Value, Locks)> {
    Ok((serde_json::to_value(&effective.settings)?, effective.locks))
}

fn show(
    tree: Value,
    path: Option<&str>,
    is_locked: &dyn Fn(&str) -> bool,
    json: bool,
) -> anyhow::Result<Shown> {
    let segments = path
        .map(settings_path::split)
        .transpose()?
        .unwrap_or_default();
    let selected = settings_path::lookup(&tree, &segments);
    let locked = settings_path::locked_leaves(selected, path.unwrap_or(""), is_locked);
    let body = if json {
        serde_json::to_string_pretty(&json!({"value": selected, "locked": locked}))?
    } else {
        settings_path::display_value(selected)
    };
    Ok(Shown { body, locked })
}

fn raw_text(
    input: &SettingInput,
    read_stdin: impl FnOnce() -> anyhow::Result<String>,
) -> anyhow::Result<String> {
    match input {
        SettingInput::Argument(text) => Ok(text.clone()),
        SettingInput::Stdin => read_stdin(),
    }
}

fn read_stdin_value(path: &str) -> anyhow::Result<String> {
    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        rpassword::prompt_password(format!("Value for {path}: ")).map_err(Into::into)
    } else {
        stdin_input::read_text(stdin.lock())
    }
}

fn change(scope: &Scope, path: &str, value: Option<Value>) -> anyhow::Result<()> {
    if matches!(scope, Scope::Machine) {
        settings_path::ensure_not_projects(path)?;
    }
    settings_path::ensure_known(&schema_of(scope_kind(scope)), path)?;
    let saved = save(scope, path, value)?;
    out!(
        "{}",
        if saved.changed {
            "Saved."
        } else {
            "Unchanged."
        }
    );
    match scope {
        Scope::Project(project) => print_pending(project),
        Scope::Machine => err!("{MACHINE_NOTE}"),
    }
    Ok(())
}

fn save(scope: &Scope, path: &str, value: Option<Value>) -> anyhow::Result<Saved> {
    let mut failure = None;
    let saved = match scope {
        Scope::Project(project) => settings::update(project, |current| {
            edit_in_place(current, path, value, &mut failure)
        }),
        Scope::Machine => {
            settings::update_machine(|current| edit_in_place(current, path, value, &mut failure))
        }
    };
    match failure {
        Some(error) => Err(error),
        None => saved.map_err(Into::into),
    }
}

fn edit_in_place<T: Serialize + DeserializeOwned>(
    current: &mut T,
    path: &str,
    value: Option<Value>,
    failure: &mut Option<anyhow::Error>,
) {
    match settings_path::edited(current, path, value) {
        Ok(edited) => *current = edited,
        Err(error) => *failure = Some(error),
    }
}

fn schema_text(kind: SchemaKind) -> anyhow::Result<String> {
    Ok(serde_json::to_string_pretty(&schema_of(kind))?)
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test fixtures assert on setup that must not silently fail"
)]
mod tests {
    use super::*;
    use speedwave_runtime::api::settings::ProjectSettings;

    fn tree() -> Value {
        json!({
            "claude": null,
            "integrations": {"slack": {"enabled": true}, "github": null},
            "effort_pin": "high"
        })
    }

    fn nothing_locked(_: &str) -> bool {
        false
    }

    fn slack_locked(field: &str) -> bool {
        field == "integrations.slack.enabled"
    }

    #[test]
    fn without_a_path_the_whole_tree_is_printed_without_nulls() {
        let shown = show(
            settings_path::prune_nulls(tree()),
            None,
            &nothing_locked,
            false,
        )
        .unwrap();
        let printed: Value = serde_json::from_str(&shown.body).unwrap();
        assert_eq!(
            printed,
            json!({"integrations": {"slack": {"enabled": true}}, "effort_pin": "high"})
        );
        assert!(shown.locked.is_empty());
    }

    #[test]
    fn a_scalar_is_printed_bare_and_a_missing_value_as_not_set() {
        let text = |path| {
            show(
                settings_path::prune_nulls(tree()),
                Some(path),
                &nothing_locked,
                false,
            )
            .unwrap()
            .body
        };
        assert_eq!(text("effort_pin"), "high");
        assert_eq!(text("integrations.slack.enabled"), "true");
        assert_eq!(text("integrations.github"), "(not set)");
        assert_eq!(text("claude.env"), "(not set)");
    }

    #[test]
    fn an_object_is_printed_as_pretty_json() {
        let shown = show(
            settings_path::prune_nulls(tree()),
            Some("integrations.slack"),
            &nothing_locked,
            false,
        )
        .unwrap();
        assert_eq!(shown.body, "{\n  \"enabled\": true\n}");
    }

    #[test]
    fn json_mode_prints_the_value_and_the_locked_paths() {
        let shown = show(
            settings_path::prune_nulls(tree()),
            Some("integrations"),
            &slack_locked,
            true,
        )
        .unwrap();
        let printed: Value = serde_json::from_str(&shown.body).unwrap();
        assert_eq!(
            printed,
            json!({
                "value": {"slack": {"enabled": true}},
                "locked": ["integrations.slack.enabled"]
            })
        );
        assert_eq!(shown.locked, vec!["integrations.slack.enabled"]);
    }

    #[test]
    fn json_mode_prints_null_for_a_missing_value() {
        let shown = show(
            settings_path::prune_nulls(tree()),
            Some("claude.env"),
            &nothing_locked,
            true,
        )
        .unwrap();
        let printed: Value = serde_json::from_str(&shown.body).unwrap();
        assert_eq!(printed, json!({"value": null, "locked": []}));
    }

    #[test]
    fn a_locked_missing_value_reports_its_own_path() {
        let locked = |field: &str| field == "claude.env";
        let shown = show(
            settings_path::prune_nulls(tree()),
            Some("claude.env"),
            &locked,
            true,
        )
        .unwrap();
        assert_eq!(shown.locked, vec!["claude.env"]);
    }

    #[test]
    fn a_malformed_path_is_an_error() {
        assert!(show(
            settings_path::prune_nulls(tree()),
            Some("a..b"),
            &nothing_locked,
            false
        )
        .is_err());
    }

    #[test]
    fn the_schema_text_of_every_kind_is_json_and_survives_the_raw_sink() {
        for kind in [
            SchemaKind::Project,
            SchemaKind::Machine,
            SchemaKind::Managed,
        ] {
            let text = schema_text(kind).unwrap();
            let printed = crate::output_line(false, &text);
            assert_eq!(printed, text);
            let parsed: Value = serde_json::from_str(&printed).unwrap();
            assert!(parsed.is_object());
        }
    }

    #[test]
    fn a_value_comes_from_the_argument_or_from_stdin() {
        let argument = SettingInput::Argument("true".to_string());
        let unused = || -> anyhow::Result<String> { anyhow::bail!("stdin must not be read") };
        assert_eq!(raw_text(&argument, unused).unwrap(), "true");
        let piped = || Ok("two words".to_string());
        assert_eq!(raw_text(&SettingInput::Stdin, piped).unwrap(), "two words");
    }

    #[test]
    fn a_failed_edit_is_captured_and_leaves_the_settings_untouched() {
        let mut current = ProjectSettings::default();
        let mut failure = None;

        edit_in_place(
            &mut current,
            "integrations.slack.enabled",
            Some(json!("yes")),
            &mut failure,
        );

        assert!(current.integrations.is_none());
        let message = failure.unwrap().to_string();
        assert!(
            message.contains("'integrations.slack.enabled'"),
            "{message}"
        );
        assert!(message.contains("expected a boolean"), "{message}");
    }

    #[test]
    fn a_good_edit_replaces_the_settings_and_captures_nothing() {
        let mut current = ProjectSettings::default();
        let mut failure = None;

        edit_in_place(
            &mut current,
            "effort_pin",
            Some(json!("high")),
            &mut failure,
        );

        assert_eq!(current.effort_pin.as_deref(), Some("high"));
        assert!(failure.is_none());
    }
}
