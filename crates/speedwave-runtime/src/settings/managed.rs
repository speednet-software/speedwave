use std::borrow::Cow;
use std::marker::PhantomData;
use std::path::Path;

use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::de::{DeserializeOwned, Error as _};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use super::error::SettingsError;
use super::llm;
use super::schema::{machine_settings_schema, managed_config_schema};
use super::types::{Limits, ProjectSettings};
use crate::config::{ManagedTelemetryConfig, SelectedIde, UiPrefsConfig};

const KNOWN_KEYS: [&str; 3] = ["machine", "projects", "limits"];
const READ_ONLY_FIELD: &str = "read_only";
const USER_ONLY_PROJECT_FIELDS: [&str; 1] = ["selected_ide"];

#[derive(Deserialize, JsonSchema)]
#[schemars(
    description = "The managed configuration file: values the organization forces and limits it sets."
)]
pub(super) struct ManagedFile {
    #[schemars(
        description = "Fields of the machine settings file. A field set here overrides the user's value and the user cannot change it."
    )]
    machine: Option<ManagedMachine>,
    #[serde(default)]
    #[schemars(
        schema_with = "managed_projects_schema",
        description = "Fields of the project settings file, applied to every project. A field set here overrides the user's value in every project and the user cannot change it. A list set here replaces the user's list as a whole."
    )]
    projects: Option<Layer<ProjectSettings>>,
    #[schemars(description = "Constraints that are not values of a settings field.")]
    limits: Option<Limits>,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(description = "The fields of the machine settings file that an organization can set.")]
struct ManagedMachine {
    #[schemars(description = "OTLP telemetry.")]
    telemetry: Option<ManagedTelemetryConfig>,
    #[schemars(description = "UI preferences.")]
    ui: Option<UiPrefsConfig>,
}

#[derive(Debug, Default, Clone)]
pub(super) struct Managed {
    pub(super) machine: Option<Value>,
    pub(super) projects: Option<Value>,
    pub(super) limits: Limits,
}

struct Layer<T> {
    value: Value,
    shape: PhantomData<fn() -> T>,
}

impl<'de, T: DeserializeOwned> Deserialize<'de> for Layer<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        T::deserialize(&value).map_err(D::Error::custom)?;
        Ok(Self {
            value,
            shape: PhantomData,
        })
    }
}

impl<T: JsonSchema> JsonSchema for Layer<T> {
    fn inline_schema() -> bool {
        T::inline_schema()
    }

    fn schema_name() -> Cow<'static, str> {
        T::schema_name()
    }

    fn schema_id() -> Cow<'static, str> {
        T::schema_id()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        T::json_schema(generator)
    }
}

pub(super) fn load(data_dir: &Path) -> Result<Managed, SettingsError> {
    let source = crate::managed_config::policy_source(data_dir).map_err(|e| {
        SettingsError::invalid(
            Path::new(&crate::managed_config::policy_file_label(data_dir)),
            format!("{e:#}"),
        )
    })?;
    match source {
        Some(source) => read(&source.path, source.allows_http),
        None => Ok(Managed::default()),
    }
}

fn read(path: &Path, allows_http: bool) -> Result<Managed, SettingsError> {
    let managed = if path.exists() {
        let text = std::fs::read_to_string(path).map_err(|e| SettingsError::io(path, e))?;
        let (managed, warnings) = parse(&text, path, allows_http)?;
        for warning in &warnings {
            log::warn!("{warning}");
        }
        managed
    } else {
        Managed::default()
    };
    Ok(managed)
}

fn parse(
    text: &str,
    file: &Path,
    allows_http: bool,
) -> Result<(Managed, Vec<String>), SettingsError> {
    let typed: ManagedFile =
        serde_json::from_str(text).map_err(|e| SettingsError::corrupt(file, &e))?;
    let raw: Map<String, Value> =
        serde_json::from_str(text).map_err(|e| SettingsError::corrupt(file, &e))?;
    let mut warnings: Vec<String> = raw
        .keys()
        .filter(|key| !KNOWN_KEYS.contains(&key.as_str()))
        .map(|key| format!("ignoring unknown key {key:?} in the managed config"))
        .collect();
    check_known_machine_fields(raw.get("machine"), file)?;
    let machine = typed
        .machine
        .map(|machine| serde_json::to_value(machine).map_err(|e| SettingsError::invalid(file, e)))
        .transpose()?;
    let projects = typed
        .projects
        .map(|layer| llm::managed_llm_lifted(layer.value))
        .transpose()
        .map_err(|reason| SettingsError::invalid(file, reason))?;
    check_known_fields(projects.as_ref(), file)?;
    check_read_only_forces_on(projects.as_ref(), file)?;
    let limits = typed.limits.unwrap_or_default();
    if let Some(egress) = &limits.llm_egress {
        egress
            .require_https_unless(allows_http)
            .map_err(|e| SettingsError::invalid(file, e))?;
        warnings.extend(egress.ignored_fields().iter().map(|field| {
            format!("ignoring unknown field {field:?} in llm_egress of the managed config")
        }));
    }
    Ok((
        Managed {
            machine,
            projects,
            limits,
        },
        warnings,
    ))
}

fn check_known_machine_fields(machine: Option<&Value>, file: &Path) -> Result<(), SettingsError> {
    let schema = machine_settings_schema();
    let unknown = machine.and_then(|layer| unknown_field(layer, &schema, &schema, "machine"));
    match unknown {
        Some(path) => Err(SettingsError::invalid(
            file,
            format!("unknown field {path}"),
        )),
        None => Ok(()),
    }
}

fn check_known_fields(projects: Option<&Value>, file: &Path) -> Result<(), SettingsError> {
    let root = managed_config_schema();
    let unknown = root
        .pointer("/properties/projects")
        .and_then(|node| projects.and_then(|layer| unknown_field(layer, node, &root, "projects")));
    match unknown {
        Some(path) => Err(SettingsError::invalid(
            file,
            format!("unknown field {path}"),
        )),
        None => Ok(()),
    }
}

fn unknown_field(value: &Value, node: &Value, root: &Value, path: &str) -> Option<String> {
    let branches = schema_branches(node, root);
    match value {
        Value::Object(map) => map.iter().find_map(|(key, child)| {
            let child_path = format!("{path}.{key}");
            let known: Vec<&Value> = branches
                .iter()
                .filter_map(|branch| branch.pointer(&format!("/properties/{}", escape(key))))
                .chain(
                    branches
                        .iter()
                        .filter_map(|branch| branch.get("additionalProperties")),
                )
                .collect();
            let describes_fields = branches.iter().any(|b| b.get("properties").is_some());
            if known.is_empty() && describes_fields {
                Some(child_path)
            } else {
                known
                    .iter()
                    .find_map(|schema| unknown_field(child, schema, root, &child_path))
            }
        }),
        Value::Array(items) => branches
            .iter()
            .filter_map(|branch| branch.get("items"))
            .find_map(|schema| {
                items
                    .iter()
                    .find_map(|item| unknown_field(item, schema, root, path))
            }),
        _ => None,
    }
}

fn schema_branches<'a>(node: &'a Value, root: &'a Value) -> Vec<&'a Value> {
    let target = node
        .get("$ref")
        .and_then(Value::as_str)
        .and_then(|reference| reference.strip_prefix('#'))
        .and_then(|pointer| root.pointer(pointer))
        .unwrap_or(node);
    let nested = ["anyOf", "oneOf", "allOf"]
        .into_iter()
        .filter_map(|keyword| target.get(keyword).and_then(Value::as_array))
        .flatten()
        .flat_map(|branch| schema_branches(branch, root));
    std::iter::once(target).chain(nested).collect()
}

fn escape(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

fn check_read_only_forces_on(projects: Option<&Value>, file: &Path) -> Result<(), SettingsError> {
    let forced_off = projects
        .and_then(|layer| layer.get(READ_ONLY_FIELD))
        .is_some_and(|value| value == &Value::Bool(false));
    if forced_off {
        Err(SettingsError::invalid(
            file,
            "projects.read_only can only force the mode on, omit it to leave it to the user",
        ))
    } else {
        Ok(())
    }
}

fn managed_projects_schema(generator: &mut SchemaGenerator) -> Schema {
    let schema = generator.subschema_for::<Option<ProjectSettings>>();
    let definitions = generator.definitions_mut();
    let user_only = definitions
        .get_mut(ProjectSettings::schema_name().as_ref())
        .and_then(|definition| definition.get_mut("properties"))
        .and_then(Value::as_object_mut);
    if let Some(properties) = user_only {
        for field in USER_ONLY_PROJECT_FIELDS {
            properties.remove(field);
        }
    }
    definitions.remove(SelectedIde::schema_name().as_ref());
    schema
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test code asserts via unwrap")]
pub(super) mod test_support {
    use super::*;

    pub(in crate::settings) fn organization(text: &str) -> Managed {
        parse(text, Path::new("managed-config.json"), true)
            .unwrap()
            .0
    }
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test code: panics on setup failure are acceptable"
)]
mod tests {
    use super::test_support::organization;
    use super::*;
    use serde_json::json;

    fn parsed(text: &str) -> Result<(Managed, Vec<String>), SettingsError> {
        parse(text, Path::new("managed-config.json"), false)
    }

    #[test]
    fn the_new_syntax_gives_the_machine_part_the_every_project_part_and_the_limits() {
        let (managed, warnings) = parsed(
            r#"{
                "machine": {"telemetry": {"enabled": false}},
                "projects": {"read_only": true, "integrations": {"slack_message_footer": false}},
                "limits": {"browser": {"max_level": "browse"}}
            }"#,
        )
        .unwrap();
        let machine = managed.machine.unwrap();
        assert_eq!(machine.pointer("/telemetry/enabled"), Some(&json!(false)));
        assert_eq!(machine.pointer("/telemetry/endpoint"), Some(&Value::Null));
        assert_eq!(
            managed.projects,
            Some(json!({"read_only": true, "integrations": {"slack_message_footer": false}}))
        );
        assert!(managed.limits.browser.is_some());
        assert!(managed.limits.llm_egress.is_none());
        assert!(warnings.is_empty());
    }

    #[test]
    fn the_old_syntax_is_skipped_and_each_key_is_named_in_a_warning() {
        let (managed, warnings) = parsed(
            r#"{"telemetry": {"enabled": false}, "access": {"read_only": true},
                "llm_egress": {"anthropic_base_url": "https://gw.example"}}"#,
        )
        .unwrap();
        assert!(managed.machine.is_none());
        assert!(managed.projects.is_none());
        assert!(managed.limits.llm_egress.is_none());
        assert_eq!(warnings.len(), 3);
        assert!(warnings.iter().any(|w| w.contains("\"telemetry\"")));
        assert!(warnings.iter().any(|w| w.contains("\"access\"")));
        assert!(warnings.iter().any(|w| w.contains("\"llm_egress\"")));
    }

    #[test]
    fn an_unknown_top_level_key_next_to_known_ones_is_only_a_warning() {
        let (managed, warnings) = parsed(r#"{"machine": {}, "future": 1}"#).unwrap();
        assert!(managed.machine.is_some());
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("\"future\""));
    }

    #[test]
    fn the_machine_part_holds_the_telemetry_and_the_ui_only() {
        let (managed, _) =
            parsed(r#"{"machine": {"telemetry": {"enabled": true}, "ui": {"keep_awake": false}}}"#)
                .unwrap();
        let machine = managed.machine.unwrap();
        let keys: Vec<&String> = machine.as_object().unwrap().keys().collect();
        assert_eq!(keys, vec!["telemetry", "ui"]);
    }

    #[test]
    fn an_empty_object_forces_and_limits_nothing() {
        let (managed, warnings) = parsed("{}").unwrap();
        assert!(managed.machine.is_none() && managed.projects.is_none());
        assert!(managed.limits.browser.is_none() && managed.limits.llm_egress.is_none());
        assert!(warnings.is_empty());
    }

    #[test]
    fn malformed_json_is_an_error_that_names_the_file_and_the_position() {
        let error = parsed("{\n  \"machine\": {\n").unwrap_err();
        match error {
            SettingsError::Corrupt {
                file, line, column, ..
            } => {
                assert_eq!(file, "managed-config.json");
                assert_eq!((line, column), (3, 0));
            }
            other => panic!("expected Corrupt, got {other:?}"),
        }
    }

    #[test]
    fn a_wrong_type_inside_a_part_is_an_error_with_a_position() {
        let error = parsed("{\n  \"projects\": {\"read_only\": \"yes\"}\n}").unwrap_err();
        match error {
            SettingsError::Corrupt { file, line, .. } => {
                assert_eq!(file, "managed-config.json");
                assert!(line >= 1);
            }
            other => panic!("expected Corrupt, got {other:?}"),
        }
    }

    #[test]
    fn a_misspelled_telemetry_field_is_an_error_instead_of_an_unlocked_field() {
        assert!(parsed(r#"{"machine": {"telemetry": {"endpont": "https://corp:4318"}}}"#).is_err());
    }

    #[test]
    fn a_misspelled_field_inside_a_part_is_an_error_that_names_the_key_and_the_file() {
        for (text, key) in [
            (r#"{"projects": {"readonly": true}}"#, "readonly"),
            (
                r#"{"projects": {"integrations": {"slack_mesage_footer": true}}}"#,
                "slack_mesage_footer",
            ),
            (
                r#"{"projects": {"llm": {"configurations": [{"id": "x", "kind": "local", "name": "x", "idd": "x"}]}}}"#,
                "idd",
            ),
            (r#"{"machine": {"telemetri": {}}}"#, "telemetri"),
            (r#"{"machine": {"ui": {"keep_awak": false}}}"#, "keep_awak"),
            (
                r#"{"machine": {"ui": {"notifications": {"enabld": false}}}}"#,
                "enabld",
            ),
            (r#"{"limits": {"browsr": {}}}"#, "browsr"),
            (r#"{"limits": {"llm-egress": {}}}"#, "llm-egress"),
            (r#"{"machine": {"projects": []}}"#, "projects"),
            (
                r#"{"machine": {"selected_ide": {"ide_name": "IDE", "port": 9}}}"#,
                "selected_ide",
            ),
            (
                r#"{"projects": {"selected_ide": {"ide_name": "IDE", "port": 9}}}"#,
                "selected_ide",
            ),
            (
                r#"{"machine": {"default_project": "x"}}"#,
                "default_project",
            ),
        ] {
            let message = parsed(text).unwrap_err().to_string();
            assert!(message.contains(key), "{text}: {message}");
            assert!(message.contains("managed-config.json"), "{text}: {message}");
        }
    }

    fn project_dir() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        super::super::register_project_in(dir.path(), "acme", "/tmp/acme").unwrap();
        dir
    }

    #[test]
    fn a_proxy_pin_at_the_old_llm_path_binds_the_llm_section_of_a_project() {
        let dir = project_dir();
        super::super::update_with(dir.path(), &Managed::default(), "acme", |s| {
            s.set_llm_view(&crate::config::LlmConfig {
                proxy_enabled: Some(false),
                ..Default::default()
            });
        })
        .unwrap();
        let org = organization(r#"{"projects": {"claude": {"llm": {"proxy_enabled": true}}}}"#);

        let loaded = super::super::load_with(dir.path(), &org, "acme").unwrap();
        let turned_off = super::super::update_with(dir.path(), &org, "acme", |s| {
            let mut view = s.llm_view().unwrap();
            view.proxy_enabled = Some(false);
            s.set_llm_view(&view);
        });

        assert_eq!(
            loaded.settings.llm_view().unwrap().proxy_enabled,
            Some(true)
        );
        assert!(loaded.locks.is_locked("llm.proxy_enabled"));
        assert!(matches!(turned_off, Err(SettingsError::Locked { .. })));
    }

    #[test]
    fn providers_and_the_active_one_at_the_old_path_become_the_configurations_and_the_default_pair()
    {
        let dir = project_dir();
        let org = organization(
            r#"{"projects": {"claude": {"llm": {
                "providers": [{"id": "openrouter", "kind": "open_router", "model": "vendor/x"}],
                "active": {"provider_id": "openrouter"}}}}}"#,
        );

        let loaded = super::super::load_with(dir.path(), &org, "acme").unwrap();

        let section = serde_json::to_value(loaded.settings.llm.unwrap()).unwrap();
        assert_eq!(
            section.pointer("/configurations/0/id"),
            Some(&json!("openrouter"))
        );
        assert_eq!(
            section.pointer("/configurations/0/kind"),
            Some(&json!("open_router"))
        );
        assert_eq!(
            section.pointer("/default"),
            Some(&json!({
                "harness": "claude-code",
                "model": "vendor/x",
                "configuration_id": "openrouter"
            }))
        );
        assert!(loaded.locks.is_locked("llm.configurations"));
    }

    #[test]
    fn an_active_provider_alone_at_the_old_path_pins_the_default_pair() {
        let org = organization(
            r#"{"projects": {"claude": {"llm": {"active": {"provider_id": "anthropic"}}}}}"#,
        );

        assert_eq!(
            org.projects,
            Some(json!({"claude": {}, "llm": {"default": {
                "harness": "claude-code",
                "configuration_id": "anthropic"
            }}}))
        );
    }

    fn pair(model: Option<&str>, configuration: &str) -> speedwave_llm_config::DefaultPair {
        speedwave_llm_config::DefaultPair {
            harness: "claude-code".to_string(),
            model: model.map(str::to_string),
            configuration_id: configuration.to_string(),
        }
    }

    fn project_with_two_configurations() -> tempfile::TempDir {
        let dir = project_dir();
        let provider = |id: &str, kind, model: Option<&str>| crate::config::LlmProviderEntry {
            id: id.to_string(),
            kind,
            base_url: None,
            model: model.map(str::to_string),
            has_api_key: false,
            context_tokens: None,
            has_custom_headers: false,
        };
        super::super::update_with(dir.path(), &Managed::default(), "acme", |s| {
            s.set_llm_view(&crate::config::LlmConfig {
                providers: vec![
                    provider(
                        "anthropic",
                        crate::config::LlmProviderKind::AnthropicOauth,
                        None,
                    ),
                    provider(
                        "openrouter",
                        crate::config::LlmProviderKind::OpenRouter,
                        Some("vendor/x"),
                    ),
                ],
                active: Some(crate::config::LlmActive {
                    provider_id: "openrouter".to_string(),
                    model: Some("vendor/x".to_string()),
                }),
                ..Default::default()
            });
        })
        .unwrap();
        dir
    }

    #[test]
    fn a_project_without_an_organization_pin_of_the_default_pair_has_none() {
        let dir = project_with_two_configurations();

        let loaded = super::super::load_with(dir.path(), &Managed::default(), "acme").unwrap();

        assert_eq!(loaded.pinned_default(), None);
    }

    fn pinned_under(policy: &str) -> Option<speedwave_llm_config::PinnedDefault> {
        let dir = project_with_two_configurations();
        super::super::load_with(dir.path(), &organization(policy), "acme")
            .unwrap()
            .pinned_default()
    }

    #[test]
    fn an_active_provider_pinned_at_the_old_path_binds_the_configuration_and_leaves_the_model() {
        let pinned = pinned_under(
            r#"{"projects": {"claude": {"llm": {"active": {"provider_id": "anthropic"}}}}}"#,
        );

        assert_eq!(
            pinned,
            speedwave_llm_config::PinnedDefault::of(
                Some(&pair(Some("vendor/x"), "anthropic")),
                speedwave_llm_config::PinnedFields {
                    harness: true,
                    model: false,
                    configuration: true,
                }
            )
        );
    }

    #[test]
    fn a_default_pair_pinned_with_its_model_binds_the_model_too() {
        let pinned = pinned_under(
            r#"{"projects": {"llm": {"default": {
                "harness": "claude-code", "model": "claude-opus-5", "configuration_id": "anthropic"}}}}"#,
        );

        assert_eq!(
            pinned,
            speedwave_llm_config::PinnedDefault::of(
                Some(&pair(Some("claude-opus-5"), "anthropic")),
                speedwave_llm_config::PinnedFields {
                    harness: true,
                    model: true,
                    configuration: true,
                }
            )
        );
    }

    #[test]
    fn an_old_llm_pin_that_cannot_be_translated_is_refused_with_its_reason() {
        for (text, reason) in [
            (
                r#"{"projects": {"claude": {"llm": {"provider": "local"}}}}"#,
                "projects.claude.llm.provider has no equivalent",
            ),
            (
                r#"{"projects": {"claude": {"llm": {"proxy_enabled": true}}, "llm": {"proxy_enabled": false}}}"#,
                "both set",
            ),
            (
                r#"{"projects": {"claude": {"llm": {
                    "providers": [{"id": "local", "kind": "local"}],
                    "active": {"provider_id": "gone"}}}}}"#,
                "does not list",
            ),
        ] {
            let message = parsed(text).unwrap_err().to_string();

            assert!(message.contains(reason), "{text}: {message}");
            assert!(message.contains("managed-config.json"), "{text}: {message}");
        }
    }

    #[test]
    fn a_pin_of_the_llm_section_is_accepted_with_only_the_field_it_pins() {
        let (managed, _) = parsed(r#"{"projects": {"llm": {"proxy_enabled": true}}}"#).unwrap();

        assert_eq!(
            managed.projects,
            Some(json!({"llm": {"proxy_enabled": true}}))
        );
    }

    #[test]
    fn keys_the_user_chooses_are_not_typos() {
        let text = r#"{"projects": {"plugin_settings": {"any-plugin": {"free": 1}},
            "claude": {"env": {"ANY_NAME": "x"}},
            "integrations": {"plugins": {"any-plugin": {"enabled": true}}}}}"#;
        assert!(parsed(text).is_ok());
    }

    #[test]
    fn every_valid_field_of_a_part_is_accepted() {
        let text = r#"{"machine": {"ui": {"keep_awake": false}, "telemetry": {"enabled": false}},
            "projects": {"read_only": true, "effort_pin": "high",
              "integrations": {"slack_message_footer": false},
              "policy": {"policies": ["gdpr-art32"]}}}"#;
        assert!(parsed(text).is_ok());
    }

    #[test]
    fn read_only_false_is_an_error_because_the_file_cannot_force_the_mode_off() {
        let error = parsed(r#"{"projects": {"read_only": false}}"#).unwrap_err();
        assert!(matches!(error, SettingsError::Invalid { .. }));
    }

    #[test]
    fn browser_limits_that_loosen_are_an_error() {
        assert!(parsed(r#"{"limits": {"browser": {"relaxed": true}}}"#).is_err());
        assert!(parsed(r#"{"limits": {"browser": {"work_from_screenshots": true}}}"#).is_err());
        assert!(parsed(r#"{"limits": {"browser": {"work_from_screenshots": false}}}"#).is_ok());
    }

    #[test]
    fn an_egress_gateway_over_http_is_refused_unless_the_build_allows_it() {
        let text = r#"{"limits": {"llm_egress": {"anthropic_base_url": "http://gw.example"}}}"#;
        assert!(matches!(
            parsed(text).unwrap_err(),
            SettingsError::Invalid { .. }
        ));
        let (managed, _) = parse(text, Path::new("managed-config.json"), true).unwrap();
        assert!(managed.limits.llm_egress.is_some());
    }

    #[test]
    fn an_unknown_field_of_the_egress_gateway_is_a_warning() {
        let (_, warnings) = parsed(
            r#"{"limits": {"llm_egress": {"anthropic_base_url": "https://gw.example", "extra": 1}}}"#,
        )
        .unwrap();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("\"extra\""));
    }

    #[test]
    fn a_repeated_key_inside_llm_egress_fails_without_naming_a_value() {
        let text = parsed(
            r#"{"limits":{"llm_egress":{"anthropic_base_url":"https://gw.example/a","headers":{"X-A":"SENTINEL-997-first"},"headers":{"X-A":"SENTINEL-997-second"}}}}"#,
        )
        .unwrap_err()
        .to_string();
        assert!(text.contains("llm_egress"), "{text}");
        assert!(!text.contains("SENTINEL-997"), "{text}");
    }

    #[test]
    fn a_malformed_llm_egress_error_names_the_block_and_never_a_value() {
        for field in [
            r#""headers":"X-Auditor-Host-Token=SENTINEL-997-token""#,
            r#""headers":{"X-Auditor-Host-Token":424242}"#,
            r#""project_header":987654"#,
        ] {
            let body = format!(
                r#"{{"limits":{{"llm_egress":{{"anthropic_base_url":"https://gw.example/a",{field}}}}}}}"#
            );
            let text = parsed(&body).unwrap_err().to_string();
            assert!(text.contains("llm_egress"), "{text}");
            for value in ["SENTINEL-997", "424242", "987654"] {
                assert!(!text.contains(value), "{text}");
            }
        }
        let text = parsed(r#"{"limits":{"llm_egress":{"anthropic_base_url":424242}}}"#)
            .unwrap_err()
            .to_string();
        assert!(
            text.contains("llm_egress") && !text.contains("424242"),
            "{text}"
        );
    }

    #[test]
    fn an_absent_file_forces_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let managed = read(&tmp.path().join("managed-config.json"), false).unwrap();
        assert!(managed.machine.is_none() && managed.projects.is_none());
    }

    #[test]
    fn an_unparsable_file_on_disk_is_a_hard_error() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("managed-config.json");
        std::fs::write(&path, "{ not json").unwrap();
        assert!(matches!(
            read(&path, false).unwrap_err(),
            SettingsError::Corrupt { .. }
        ));
    }
}
