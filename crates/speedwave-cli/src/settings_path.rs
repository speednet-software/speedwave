use anyhow::{anyhow, bail};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{Map, Value};

use crate::exit_code::UsageError;

const HIDDEN: &str = "(hidden)";

const CONSTRAINING_KEYWORDS: [&str; 9] = [
    "type",
    "properties",
    "additionalProperties",
    "$ref",
    "anyOf",
    "oneOf",
    "allOf",
    "enum",
    "const",
];

pub(crate) fn parse_value(raw: &str) -> Value {
    serde_json::from_str(raw).unwrap_or_else(|_| Value::String(raw.to_string()))
}

pub(crate) fn lookup<'a>(root: &'a Value, segments: &[&str]) -> Option<&'a Value> {
    segments
        .iter()
        .try_fold(root, |node, segment| node.get(*segment))
}

pub(crate) fn prune_nulls(value: Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .filter(|(_, child)| !child.is_null())
                .map(|(key, child)| (key, prune_nulls(child)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.into_iter().map(prune_nulls).collect()),
        other => other,
    }
}

pub(crate) fn display_value(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => "(not set)".to_string(),
        Some(Value::String(text)) => text.clone(),
        Some(structured @ (Value::Object(_) | Value::Array(_))) => {
            serde_json::to_string_pretty(structured).unwrap_or_else(|_| structured.to_string())
        }
        Some(scalar) => scalar.to_string(),
    }
}

pub(crate) fn locked_leaves(
    value: Option<&Value>,
    path: &str,
    is_locked: &dyn Fn(&str) -> bool,
) -> Vec<String> {
    let mut leaves = leaves_under(value, path, is_locked);
    leaves.sort();
    leaves.dedup();
    leaves
}

pub(crate) fn ensure_known(schema: &Value, path: &str) -> anyhow::Result<()> {
    let segments = split(path)?;
    if !accepts(schema, schema, &segments) {
        bail!("unknown setting '{path}'. Run `speedwave settings schema` to see the settings that exist.");
    }
    Ok(())
}

pub(crate) fn ensure_argument_allowed(schema: &Value, path: &str) -> anyhow::Result<()> {
    if carries_credential(schema, path) {
        return Err(anyhow::Error::new(UsageError::new(
            "this setting carries a credential; pass it with --stdin",
        )));
    }
    Ok(())
}

pub(crate) fn hide_credentials(value: Value, schema: &Value) -> Value {
    hidden_below(value, schema, "")
}

pub(crate) fn ensure_not_projects(path: &str) -> anyhow::Result<()> {
    let first = path.split('.').next().unwrap_or_default();
    anyhow::ensure!(
        first != "projects",
        "'{path}' cannot be changed here. Register a project with `speedwave init`."
    );
    Ok(())
}

pub(crate) fn edited<T: Serialize + DeserializeOwned>(
    settings: &T,
    path: &str,
    value: Option<Value>,
) -> anyhow::Result<T> {
    let segments = split(path)?;
    let mut tree = serde_json::to_value(settings)?;
    match value {
        Some(value) => assign(&mut tree, &segments, value)?,
        None => remove(&mut tree, &segments),
    }
    serde_json::from_value(tree).map_err(|error| anyhow!("invalid value for '{path}': {error}"))
}

fn hidden_below(value: Value, schema: &Value, path: &str) -> Value {
    match value {
        _ if carries_credential(schema, path) => Value::String(HIDDEN.to_string()),
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(key, child)| {
                    let child = hidden_below(child, schema, &join(path, &key));
                    (key, child)
                })
                .collect(),
        ),
        other => other,
    }
}

fn carries_credential(schema: &Value, path: &str) -> bool {
    !path.is_empty()
        && split(path).is_ok_and(|segments| {
            (1..=segments.len()).any(|depth| {
                reaches(schema, schema, &segments[..depth], &|node| {
                    node.get("description")
                        .and_then(Value::as_str)
                        .is_some_and(|text| text.to_lowercase().contains("secret"))
                })
            })
        })
}

fn leaves_under(
    value: Option<&Value>,
    path: &str,
    is_locked: &dyn Fn(&str) -> bool,
) -> Vec<String> {
    match value {
        Some(Value::Object(map)) if !map.is_empty() => map
            .iter()
            .flat_map(|(key, child)| leaves_under(Some(child), &join(path, key), is_locked))
            .collect(),
        _ if !path.is_empty() && is_locked(path) => vec![path.to_string()],
        _ => Vec::new(),
    }
}

fn join(prefix: &str, key: &str) -> String {
    match prefix {
        "" => key.to_string(),
        _ => format!("{prefix}.{key}"),
    }
}

pub(crate) fn split(path: &str) -> anyhow::Result<Vec<&str>> {
    let segments: Vec<&str> = path.split('.').collect();
    if segments.iter().any(|segment| segment.is_empty()) {
        bail!("'{path}' is not a valid path: write the keys separated by single dots, for example integrations.slack.enabled");
    }
    Ok(segments)
}

fn accepts(root: &Value, node: &Value, segments: &[&str]) -> bool {
    reaches(root, node, segments, &|_| true)
}

fn reaches(root: &Value, node: &Value, segments: &[&str], at_end: &dyn Fn(&Value) -> bool) -> bool {
    match segments.split_first() {
        None => alternatives(root, node).into_iter().any(at_end),
        Some((segment, rest)) => alternatives(root, node)
            .into_iter()
            .any(|alternative| child_reaches(root, alternative, segment, rest, at_end)),
    }
}

fn alternatives<'a>(root: &'a Value, node: &'a Value) -> Vec<&'a Value> {
    let referenced = node
        .get("$ref")
        .and_then(Value::as_str)
        .and_then(|reference| reference.strip_prefix('#'))
        .and_then(|pointer| root.pointer(pointer));
    let combined = ["anyOf", "oneOf", "allOf"]
        .into_iter()
        .filter_map(|keyword| node.get(keyword))
        .filter_map(Value::as_array)
        .flatten();
    let mut all = vec![node];
    all.extend(referenced.into_iter().flat_map(|r| alternatives(root, r)));
    all.extend(combined.flat_map(|c| alternatives(root, c)));
    all
}

fn child_reaches(
    root: &Value,
    node: &Value,
    segment: &str,
    rest: &[&str],
    at_end: &dyn Fn(&Value) -> bool,
) -> bool {
    let named = node.get("properties").and_then(|props| props.get(segment));
    match (named, node.get("additionalProperties")) {
        (Some(child), _) => reaches(root, child, rest, at_end),
        (None, Some(Value::Bool(true))) => at_end(&Value::Bool(true)),
        (None, Some(extra @ Value::Object(_))) => reaches(root, extra, rest, at_end),
        _ => is_unconstrained(node) && at_end(&Value::Bool(true)),
    }
}

fn is_unconstrained(node: &Value) -> bool {
    match node {
        Value::Bool(allowed) => *allowed,
        Value::Object(map) => CONSTRAINING_KEYWORDS
            .iter()
            .all(|keyword| !map.contains_key(*keyword)),
        _ => false,
    }
}

fn assign(root: &mut Value, segments: &[&str], value: Value) -> anyhow::Result<()> {
    let (last, parents) = segments
        .split_last()
        .ok_or_else(|| anyhow!("the path is empty"))?;
    let parent = parents.iter().enumerate().try_fold(
        ensure_object(root, "")?,
        |map, (depth, segment)| {
            let child = map.entry(segment.to_string()).or_insert(Value::Null);
            ensure_object(child, &parents[..=depth].join("."))
        },
    )?;
    parent.insert(last.to_string(), value);
    Ok(())
}

fn ensure_object<'a>(
    node: &'a mut Value,
    path: &str,
) -> anyhow::Result<&'a mut Map<String, Value>> {
    if node.is_null() {
        *node = Value::Object(Map::new());
    }
    node.as_object_mut()
        .ok_or_else(|| anyhow!("'{path}' is not an object, so nothing can be set below it"))
}

fn remove(root: &mut Value, segments: &[&str]) {
    let Some((last, parents)) = segments.split_last() else {
        return;
    };
    let parent = parents
        .iter()
        .try_fold(root, |node, segment| node.get_mut(*segment));
    if let Some(Value::Object(map)) = parent {
        map.remove(*last);
    }
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test fixtures assert on setup that must not silently fail"
)]
mod tests {
    use super::*;
    use serde_json::json;
    use speedwave_runtime::api::settings::{
        machine_settings_schema, project_settings_schema, MachineSettings, ProjectSettings,
    };

    fn segments(path: &str) -> Vec<&str> {
        split(path).unwrap()
    }

    #[test]
    fn split_cuts_a_dotted_path_into_keys() {
        assert_eq!(
            split("integrations.slack.enabled").unwrap(),
            vec!["integrations", "slack", "enabled"]
        );
        assert_eq!(split("read_only").unwrap(), vec!["read_only"]);
    }

    #[test]
    fn split_rejects_empty_segments() {
        for path in ["", ".a", "a.", "a..b"] {
            let message = split(path).unwrap_err().to_string();
            assert!(message.contains(&format!("'{path}'")), "{message}");
        }
    }

    #[test]
    fn a_value_is_json_when_it_parses_and_text_otherwise() {
        assert_eq!(parse_value("true"), json!(true));
        assert_eq!(parse_value("3"), json!(3));
        assert_eq!(parse_value("null"), Value::Null);
        assert_eq!(parse_value(r#"["a","b"]"#), json!(["a", "b"]));
        assert_eq!(parse_value(r#"{"a":1}"#), json!({"a": 1}));
        assert_eq!(parse_value(r#""quoted""#), json!("quoted"));
        assert_eq!(parse_value("hello"), json!("hello"));
        assert_eq!(parse_value("two words"), json!("two words"));
        assert_eq!(parse_value("[unclosed"), json!("[unclosed"));
    }

    #[test]
    fn lookup_follows_object_keys_only() {
        let tree = json!({"a": {"b": 1}, "list": [10, 20]});
        assert_eq!(lookup(&tree, &segments("a.b")), Some(&json!(1)));
        assert_eq!(lookup(&tree, &segments("a")), Some(&json!({"b": 1})));
        assert_eq!(lookup(&tree, &segments("a.c")), None);
        assert_eq!(lookup(&tree, &segments("list.0")), None);
        assert_eq!(lookup(&tree, &[]), Some(&tree));
    }

    #[test]
    fn prune_nulls_drops_null_keys_at_every_depth_and_keeps_the_rest() {
        let tree = json!({"a": null, "b": {"c": null, "d": false}, "e": [null, 1], "f": {}});
        assert_eq!(
            prune_nulls(tree),
            json!({"b": {"d": false}, "e": [null, 1], "f": {}})
        );
    }

    #[test]
    fn display_value_prints_scalars_bare_and_structures_as_json() {
        assert_eq!(display_value(Some(&json!("text"))), "text");
        assert_eq!(display_value(Some(&json!(true))), "true");
        assert_eq!(display_value(Some(&json!(3))), "3");
        assert_eq!(display_value(None), "(not set)");
        assert_eq!(display_value(Some(&Value::Null)), "(not set)");
        assert_eq!(display_value(Some(&json!({"a": 1}))), "{\n  \"a\": 1\n}");
        assert_eq!(display_value(Some(&json!([1]))), "[\n  1\n]");
    }

    #[test]
    fn locked_leaves_lists_the_locked_leaf_paths_under_the_requested_path() {
        let tree = json!({"slack": {"enabled": true, "access": "full"}, "github": {}});
        let locked =
            |field: &str| field == "integrations.slack.enabled" || field == "integrations.github";
        assert_eq!(
            locked_leaves(Some(&tree), "integrations", &locked),
            vec!["integrations.github", "integrations.slack.enabled"]
        );
    }

    #[test]
    fn locked_leaves_of_a_scalar_checks_the_path_itself() {
        let locked = |field: &str| field == "read_only";
        assert_eq!(
            locked_leaves(Some(&json!(true)), "read_only", &locked),
            vec!["read_only"]
        );
        assert!(locked_leaves(Some(&json!(true)), "effort_pin", &locked).is_empty());
    }

    #[test]
    fn locked_leaves_of_a_missing_or_null_value_checks_the_path_itself() {
        let locked = |field: &str| field == "policy.policies";
        assert_eq!(
            locked_leaves(None, "policy.policies", &locked),
            vec!["policy.policies"]
        );
        assert_eq!(
            locked_leaves(Some(&Value::Null), "policy.policies", &locked),
            vec!["policy.policies"]
        );
        assert!(locked_leaves(None, "policy.mode", &locked).is_empty());
    }

    #[test]
    fn locked_leaves_of_the_whole_tree_need_no_path_check_for_the_root() {
        let tree = json!({"read_only": true, "effort_pin": "high"});
        let locked = |field: &str| field == "read_only";
        assert_eq!(locked_leaves(Some(&tree), "", &locked), vec!["read_only"]);
        assert!(locked_leaves(Some(&json!({})), "", &|_| true).is_empty());
    }

    #[test]
    fn a_path_carries_a_credential_when_its_schema_description_says_secret() {
        let schema = machine_settings_schema();
        assert!(carries_credential(&schema, "telemetry.headers"));
        assert!(!carries_credential(&schema, "telemetry.endpoint"));
        assert!(!carries_credential(&schema, "telemetry"));
        assert!(!carries_credential(&schema, "default_project"));
        assert!(!carries_credential(&schema, "unknown.path"));
        assert!(!carries_credential(&schema, ""));
    }

    #[test]
    fn claude_env_and_everything_below_it_carries_a_credential() {
        let schema = project_settings_schema();
        assert!(carries_credential(&schema, "claude.env"));
        assert!(carries_credential(&schema, "claude.env.ANY_KEY"));
        assert!(!carries_credential(&schema, "claude"));
        assert!(!carries_credential(&schema, "claude.llm"));
        assert!(!carries_credential(&schema, "claude.settings.permissions"));
        let error = ensure_argument_allowed(&schema, "claude.env.ANY_KEY").unwrap_err();
        assert_eq!(crate::exit_code::exit_code(&error), 2);
    }

    #[test]
    fn get_hides_the_whole_claude_env_map_of_a_project() {
        let schema = project_settings_schema();
        let tree = json!({"claude": {"env": {"TOKEN": "abc", "OTHER": "x"}, "llm": {"model": "m"}}, "effort_pin": "high"});
        assert_eq!(
            hide_credentials(tree, &schema),
            json!({"claude": {"env": "(hidden)", "llm": {"model": "m"}}, "effort_pin": "high"})
        );
    }

    #[test]
    fn a_credential_given_as_an_argument_is_a_usage_error() {
        let schema = machine_settings_schema();
        let error = ensure_argument_allowed(&schema, "telemetry.headers").unwrap_err();
        assert_eq!(crate::exit_code::exit_code(&error), 2);
        assert!(error.to_string().contains("--stdin"), "{error}");
        assert!(ensure_argument_allowed(&schema, "telemetry.endpoint").is_ok());
        assert!(ensure_argument_allowed(&project_settings_schema(), "effort_pin").is_ok());
    }

    #[test]
    fn hide_credentials_replaces_only_the_flagged_leaves() {
        let schema = machine_settings_schema();
        let tree = json!({
            "default_project": "acme",
            "telemetry": {"endpoint": "https://otel", "headers": "Authorization=Bearer x"}
        });
        assert_eq!(
            hide_credentials(tree, &schema),
            json!({
                "default_project": "acme",
                "telemetry": {"endpoint": "https://otel", "headers": "(hidden)"}
            })
        );
    }

    #[test]
    fn a_hidden_leaf_stays_hidden_when_it_is_looked_up_by_its_path() {
        let schema = machine_settings_schema();
        let tree = hide_credentials(json!({"telemetry": {"headers": "k=v"}}), &schema);
        assert_eq!(
            lookup(&tree, &segments("telemetry.headers")),
            Some(&json!("(hidden)"))
        );
    }

    #[test]
    fn the_projects_list_is_not_editable_but_its_neighbours_are() {
        for path in ["projects", "projects.0.name", "projects.acme"] {
            let message = ensure_not_projects(path).unwrap_err().to_string();
            assert!(message.contains(&format!("'{path}'")), "{message}");
            assert!(message.contains("speedwave init"), "{message}");
        }
        for path in ["default_project", "projects_extra", "ui.projects"] {
            assert!(ensure_not_projects(path).is_ok(), "{path}");
        }
    }

    #[test]
    fn schema_walk_accepts_real_project_paths() {
        let schema = project_settings_schema();
        for path in [
            "read_only",
            "effort_pin",
            "integrations",
            "integrations.slack",
            "integrations.slack.enabled",
            "integrations.github.enabled",
            "integrations.slack_message_footer",
            "claude.llm",
        ] {
            assert!(ensure_known(&schema, path).is_ok(), "{path}");
        }
    }

    #[test]
    fn schema_walk_accepts_free_form_maps_and_values() {
        let schema = project_settings_schema();
        for path in [
            "integrations.plugins.my-plugin.enabled",
            "plugin_settings.my-plugin.deep.key",
            "claude.env.ANY_VARIABLE",
            "claude.settings.permissions.allow",
        ] {
            assert!(ensure_known(&schema, path).is_ok(), "{path}");
        }
    }

    #[test]
    fn schema_walk_rejects_unknown_segments_and_names_the_full_path() {
        let schema = project_settings_schema();
        for path in [
            "bogus",
            "integrations.slackk",
            "integrations.slack.bogus",
            "integrations.slack.enabled.deeper",
            "claude.env.FOO.deeper",
        ] {
            let message = ensure_known(&schema, path).unwrap_err().to_string();
            assert!(message.contains(&format!("'{path}'")), "{message}");
            assert!(message.contains("speedwave settings schema"), "{message}");
        }
    }

    #[test]
    fn schema_walk_knows_the_machine_file() {
        let schema = machine_settings_schema();
        assert!(ensure_known(&schema, "default_project").is_ok());
        assert!(ensure_known(&schema, "telemetry").is_ok());
        assert!(ensure_known(&schema, "integrations").is_err());
    }

    #[test]
    fn schema_walk_follows_refs_and_combinators() {
        let schema = json!({
            "$defs": {"Leaf": {"type": "object", "properties": {"on": {"type": "boolean"}}}},
            "type": "object",
            "properties": {
                "direct": {"$ref": "#/$defs/Leaf"},
                "optional": {"anyOf": [{"$ref": "#/$defs/Leaf"}, {"type": "null"}]},
                "either": {"oneOf": [{"type": "string"}, {"$ref": "#/$defs/Leaf"}]},
                "both": {"allOf": [{"$ref": "#/$defs/Leaf"}]}
            }
        });
        for path in ["direct.on", "optional.on", "either.on", "both.on"] {
            assert!(ensure_known(&schema, path).is_ok(), "{path}");
        }
        assert!(ensure_known(&schema, "direct.off").is_err());
        assert!(ensure_known(&schema, "optional.off").is_err());
    }

    #[test]
    fn schema_walk_rejects_what_additional_properties_false_closes() {
        let schema = json!({
            "type": "object",
            "properties": {"known": {"type": "string"}},
            "additionalProperties": false
        });
        assert!(ensure_known(&schema, "known").is_ok());
        assert!(ensure_known(&schema, "other").is_err());
    }

    #[test]
    fn schema_walk_accepts_additional_properties_true_and_schemas() {
        let schema = json!({
            "type": "object",
            "properties": {
                "open": {"type": "object", "additionalProperties": true},
                "typed": {"type": "object", "additionalProperties": {"type": "object", "properties": {"x": {"type": "number"}}}}
            }
        });
        assert!(ensure_known(&schema, "open.anything.at.all").is_ok());
        assert!(ensure_known(&schema, "typed.name.x").is_ok());
        assert!(ensure_known(&schema, "typed.name.y").is_err());
    }

    #[test]
    fn assign_creates_the_missing_objects_on_the_way() {
        let mut tree = json!({});
        assign(&mut tree, &segments("a.b.c"), json!(1)).unwrap();
        assert_eq!(tree, json!({"a": {"b": {"c": 1}}}));
    }

    #[test]
    fn assign_replaces_a_null_on_the_way_and_keeps_the_siblings() {
        let mut tree = json!({"a": null, "keep": 1});
        assign(&mut tree, &segments("a.b"), json!(true)).unwrap();
        assert_eq!(tree, json!({"a": {"b": true}, "keep": 1}));
    }

    #[test]
    fn assign_refuses_to_go_below_a_scalar_and_names_the_scalar() {
        let mut tree = json!({"a": {"b": "text"}});
        let message = assign(&mut tree, &segments("a.b.c"), json!(1))
            .unwrap_err()
            .to_string();
        assert!(message.contains("'a.b' is not an object"), "{message}");
        assert_eq!(tree, json!({"a": {"b": "text"}}));
    }

    #[test]
    fn remove_deletes_only_the_named_key() {
        let mut tree = json!({"a": {"b": 1, "c": 2}});
        remove(&mut tree, &segments("a.b"));
        assert_eq!(tree, json!({"a": {"c": 2}}));
        remove(&mut tree, &segments("a.missing.deeper"));
        remove(&mut tree, &segments("nothing"));
        assert_eq!(tree, json!({"a": {"c": 2}}));
    }

    #[test]
    fn setting_a_bool_in_project_settings_builds_the_objects_above_it() {
        let settings = ProjectSettings::default();
        let edited = edited(&settings, "integrations.slack.enabled", Some(json!(true))).unwrap();
        let slack = edited.integrations.unwrap().slack.unwrap();
        assert_eq!(slack.enabled, Some(true));
    }

    #[test]
    fn a_wrong_type_names_the_path_and_the_expected_type() {
        let settings = ProjectSettings::default();
        let message = edited(&settings, "integrations.slack.enabled", Some(json!("yes")))
            .err()
            .unwrap()
            .to_string();
        assert_eq!(
            message,
            "invalid value for 'integrations.slack.enabled': invalid type: string \"yes\", expected a boolean"
        );
        assert!(settings.integrations.is_none());
    }

    #[test]
    fn unset_falls_back_to_the_default() {
        let settings = ProjectSettings {
            effort_pin: Some("high".to_string()),
            ..ProjectSettings::default()
        };
        let edited = edited(&settings, "effort_pin", None).unwrap();
        assert_eq!(edited.effort_pin, None);
    }

    #[test]
    fn unset_of_a_leaf_keeps_its_siblings() {
        let settings = edited(
            &ProjectSettings::default(),
            "integrations.slack.enabled",
            Some(json!(true)),
        )
        .unwrap();
        let settings = edited(
            &settings,
            "integrations.slack_message_footer",
            Some(json!(false)),
        )
        .unwrap();
        let settings = edited(&settings, "integrations.slack.enabled", None).unwrap();
        let integrations = settings.integrations.unwrap();
        assert_eq!(integrations.slack.unwrap().enabled, None);
        assert_eq!(integrations.slack_message_footer, Some(false));
    }

    #[test]
    fn read_only_false_can_be_set_although_it_is_not_written_out() {
        let settings = ProjectSettings {
            read_only: true,
            ..ProjectSettings::default()
        };
        let edited = edited(&settings, "read_only", Some(json!(false))).unwrap();
        assert!(!edited.read_only);
        let again = edited_true(&edited);
        assert!(again.read_only);
    }

    fn edited_true(settings: &ProjectSettings) -> ProjectSettings {
        edited(settings, "read_only", Some(json!(true))).unwrap()
    }

    #[test]
    fn machine_settings_are_edited_the_same_way() {
        let settings = MachineSettings::default();
        let edited = edited(&settings, "default_project", Some(json!("acme"))).unwrap();
        assert_eq!(edited.default_project.as_deref(), Some("acme"));
        let cleared = super::edited(&edited, "default_project", None).unwrap();
        assert_eq!(cleared.default_project, None);
    }

    #[test]
    fn an_array_is_set_whole() {
        let settings = MachineSettings::default();
        let edited = edited(
            &settings,
            "projects",
            Some(json!([{"name": "a", "dir": "/a"}])),
        )
        .unwrap();
        assert_eq!(edited.projects.len(), 1);
        assert_eq!(edited.projects[0].name, "a");
    }

    #[test]
    fn an_invalid_path_is_rejected_before_any_edit() {
        let settings = ProjectSettings::default();
        assert!(edited(&settings, "a..b", Some(json!(1))).is_err());
    }
}
