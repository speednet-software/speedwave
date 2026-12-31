use std::path::Path;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use speedwave_llm_config::{
    migrate_providers, validate, validate_default, Configuration, DefaultPair, EnabledHarnesses,
    Kind, LegacyActive, LegacyProvider, CLAUDE_CODE_HARNESS,
};
use speedwave_secret_store::{secret_exists_in, SecretName};

use super::types::ProjectSettings;
use crate::config::{
    migrate_llm, sync_llm_legacy_fields, AnthropicEvidence, LlmActive, LlmConfig, LlmProviderEntry,
    LlmProviderKind, LLM_SCHEMA_VERSION,
};

const LLM_SETTINGS_VERSION: u32 = 1;

const TRANSLATED_LEGACY_FIELDS: [&str; 4] =
    ["schema_version", "proxy_enabled", "providers", "active"];

/// The LLM settings of a project.
#[derive(Serialize, Clone, Debug, PartialEq, JsonSchema)]
pub struct LlmSettings {
    #[serde(default = "current_version")]
    schema_version: u32,
    #[serde(default)]
    configurations: Vec<Configuration>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    default: Option<DefaultPair>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    proxy_enabled: Option<bool>,
}

#[derive(Deserialize)]
struct StoredLlmSettings {
    #[serde(default = "current_version")]
    schema_version: u32,
    #[serde(default)]
    configurations: Vec<Configuration>,
    #[serde(default)]
    default: Option<DefaultPair>,
    #[serde(default)]
    proxy_enabled: Option<bool>,
}

fn current_version() -> u32 {
    LLM_SETTINGS_VERSION
}

impl<'de> Deserialize<'de> for LlmSettings {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        StoredLlmSettings::deserialize(deserializer).map(Self::from)
    }
}

impl From<StoredLlmSettings> for LlmSettings {
    fn from(stored: StoredLlmSettings) -> Self {
        let (kept, dropped): (Vec<Configuration>, Vec<Configuration>) = stored
            .configurations
            .into_iter()
            .partition(|c| crate::plugin::is_valid_slug(&c.id));
        if !dropped.is_empty() {
            log::warn!(
                "ignoring {} LLM configuration(s) whose id is not a valid slug",
                dropped.len()
            );
        }
        let default = stored
            .default
            .filter(|pair| !dropped.iter().any(|c| c.id == pair.configuration_id));
        Self {
            schema_version: stored.schema_version,
            configurations: kept,
            default,
            proxy_enabled: stored.proxy_enabled,
        }
    }
}

impl LlmSettings {
    pub(crate) fn evidenced_in(data_dir: &Path, project: &str) -> Self {
        let mut config = LlmConfig::default();
        migrate_llm(&mut config, AnthropicEvidence::detect_in(data_dir, project));
        Self::from_config(&config)
    }

    pub(crate) fn from_config(config: &LlmConfig) -> Self {
        let providers: Vec<LegacyProvider> =
            config.providers.iter().map(legacy_provider_of).collect();
        let active = config.active.as_ref().map(|a| LegacyActive {
            provider_id: a.provider_id.clone(),
            model: a.model.clone(),
        });
        let migrated = migrate_providers(&providers, active.as_ref(), CLAUDE_CODE_HARNESS);
        Self {
            schema_version: LLM_SETTINGS_VERSION,
            configurations: migrated.configurations,
            default: migrated.default,
            proxy_enabled: config.proxy_enabled,
        }
    }

    pub(super) fn to_config(&self) -> LlmConfig {
        let providers: Vec<LlmProviderEntry> =
            self.configurations.iter().filter_map(entry_of).collect();
        let active = self
            .default
            .as_ref()
            .filter(|pair| pair.harness == CLAUDE_CODE_HARNESS)
            .filter(|pair| providers.iter().any(|p| p.id == pair.configuration_id))
            .map(|pair| LlmActive {
                provider_id: pair.configuration_id.clone(),
                model: pair.model.clone(),
            });
        let mut config = LlmConfig {
            schema_version: Some(LLM_SCHEMA_VERSION),
            proxy_enabled: self.proxy_enabled,
            providers,
            active,
            ..Default::default()
        };
        sync_llm_legacy_fields(&mut config);
        config
    }

    pub(super) fn replace_view(&mut self, view: &LlmConfig) {
        let kept: Vec<Configuration> = self
            .configurations
            .iter()
            .filter(|c| provider_kind_of(c.kind).is_none())
            .cloned()
            .collect();
        let named: Vec<Configuration> = view
            .providers
            .iter()
            .map(|entry| configuration_of(entry, &self.configurations))
            .collect();
        self.configurations = named.into_iter().chain(kept).collect();
        self.proxy_enabled = view.proxy_enabled;
        match &view.active {
            Some(active) => {
                self.default = Some(DefaultPair {
                    harness: CLAUDE_CODE_HARNESS.to_string(),
                    model: active.model.clone(),
                    configuration_id: active.provider_id.clone(),
                });
            }
            None => {
                if self
                    .default
                    .as_ref()
                    .is_some_and(|pair| pair.harness == CLAUDE_CODE_HARNESS)
                {
                    self.default = None;
                }
            }
        }
    }

    pub(crate) fn responses_configurations_in(
        &self,
        data_dir: &Path,
        project: &str,
        experimental: bool,
    ) -> Vec<Configuration> {
        let descriptions = crate::harness::registered_descriptions();
        EnabledHarnesses::of(&descriptions, experimental)
            .responses_for_session(&self.configurations, self.default.as_ref())
            .into_iter()
            .map(|mut configuration| {
                if let Ok(name) = SecretName::llm_provider_key(project, &configuration.id) {
                    configuration.has_api_key = secret_exists_in(data_dir, &name);
                }
                configuration
            })
            .collect()
    }

    pub(crate) fn configurations(&self) -> &[Configuration] {
        &self.configurations
    }

    pub(crate) fn add(&mut self, configuration: Configuration) -> Result<(), String> {
        let mut candidate = self.clone();
        candidate.configurations.push(configuration);
        candidate.check()?;
        *self = candidate;
        Ok(())
    }

    pub(crate) fn replace(
        &mut self,
        configuration: Configuration,
        default_follows: bool,
    ) -> Result<(), String> {
        let mut candidate = self.clone();
        let slot = candidate
            .configurations
            .iter_mut()
            .find(|c| c.id == configuration.id)
            .ok_or_else(|| format!("the configuration '{}' does not exist", configuration.id))?;
        let model = configuration.model.clone();
        let default = candidate
            .default
            .as_mut()
            .filter(|pair| default_follows && pair.configuration_id == configuration.id)
            .filter(|pair| slot.model != model && pair.model.is_some());
        if let Some(pair) = default {
            pair.model = model;
        }
        *slot = configuration;
        candidate.check()?;
        *self = candidate;
        Ok(())
    }

    pub(crate) fn remove(&mut self, id: &str) -> Option<Configuration> {
        let position = self.configurations.iter().position(|c| c.id == id)?;
        let removed = self.configurations.remove(position);
        if self
            .default
            .as_ref()
            .is_some_and(|pair| pair.configuration_id == id)
        {
            self.default = None;
        }
        Some(removed)
    }

    pub(crate) fn default_pair(&self) -> Option<&DefaultPair> {
        self.default.as_ref()
    }

    pub(crate) fn set_default_pair(&mut self, pair: DefaultPair) {
        self.default = Some(pair);
    }

    pub(super) fn restrict_to_anthropic(&mut self) {
        self.configurations.retain(|c| c.kind.is_anthropic());
        let default_survives = self.default.as_ref().is_some_and(|pair| {
            self.configurations
                .iter()
                .any(|c| c.id == pair.configuration_id)
        });
        if !default_survives {
            self.default = None;
        }
        self.proxy_enabled = None;
    }

    pub(super) fn check(&self) -> Result<(), String> {
        if let Some(bad) = self
            .configurations
            .iter()
            .find(|c| !crate::plugin::is_valid_slug(&c.id))
        {
            return Err(format!(
                "the id of a configuration of kind {:?} is not a valid slug",
                bad.kind
            ));
        }
        validate(&self.configurations).map_err(|e| e.to_string())?;
        match &self.default {
            Some(pair) => validate_default(&self.configurations, pair).map_err(|e| e.to_string()),
            None => Ok(()),
        }
    }
}

pub(super) fn lift_legacy_llm(
    value: &mut Value,
    data_dir: &Path,
    project: &str,
) -> Result<(), String> {
    let legacy = take_legacy_llm(value);
    let section_exists = has_section(value);
    let mut lifted = Ok(());
    if let (Some(legacy), false) = (legacy, section_exists) {
        lifted = serde_json::from_value::<LlmConfig>(legacy)
            .map_err(|e| e.to_string())
            .and_then(|mut config| {
                migrate_llm(&mut config, AnthropicEvidence::detect_in(data_dir, project));
                serde_json::to_value(LlmSettings::from_config(&config)).map_err(|e| e.to_string())
            })
            .map(|section| value["llm"] = section);
    }
    lifted
}

pub(super) fn lift_legacy_settings(settings: &mut ProjectSettings, data_dir: &Path, project: &str) {
    let legacy = settings.claude.as_mut().and_then(|c| c.llm.take());
    if let (Some(mut config), None) = (legacy, &settings.llm) {
        migrate_llm(&mut config, AnthropicEvidence::detect_in(data_dir, project));
        settings.llm = Some(LlmSettings::from_config(&config));
    }
}

pub(super) fn managed_llm_lifted(mut projects: Value) -> Result<Value, String> {
    let legacy = take_legacy_llm(&mut projects);
    let section_exists = has_section(&projects);
    match (legacy, section_exists) {
        (None, _) => Ok(projects),
        (Some(_), true) => Err(
            "projects.claude.llm and projects.llm are both set, keep only projects.llm".to_string(),
        ),
        (Some(legacy), false) => managed_section_of(&legacy).map(|section| {
            projects["llm"] = section;
            projects
        }),
    }
}

fn take_legacy_llm(value: &mut Value) -> Option<Value> {
    value
        .get_mut("claude")
        .and_then(Value::as_object_mut)
        .and_then(|claude| claude.remove("llm"))
        .filter(|legacy| !legacy.is_null())
}

fn has_section(value: &Value) -> bool {
    value.get("llm").is_some_and(|section| !section.is_null())
}

fn managed_section_of(legacy: &Value) -> Result<Value, String> {
    let set = |field: &str| legacy.get(field).is_some_and(|value| !value.is_null());
    let untranslated = legacy
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, value)| !value.is_null())
        .map(|(field, _)| field.as_str())
        .find(|field| !TRANSLATED_LEGACY_FIELDS.contains(field));
    if let Some(field) = untranslated {
        return Err(format!(
            "projects.claude.llm.{field} has no equivalent in projects.llm, set projects.llm instead"
        ));
    }
    let config: LlmConfig = serde_json::from_value(legacy.clone()).map_err(|e| e.to_string())?;
    let migrated = LlmSettings::from_config(&config);
    migrated.check()?;
    ensure_active_is_listed(set("providers") && config.active.is_some(), &migrated)?;
    let default = config.active.as_ref().map(|active| {
        migrated.default.clone().unwrap_or_else(|| DefaultPair {
            harness: CLAUDE_CODE_HARNESS.to_string(),
            model: active.model.clone(),
            configuration_id: active.provider_id.clone(),
        })
    });
    let fields = [
        (
            "configurations",
            set("providers").then(|| json!(migrated.configurations)),
        ),
        ("default", default.map(|pair| json!(pair))),
        ("proxy_enabled", config.proxy_enabled.map(Value::Bool)),
    ];
    Ok(Value::Object(
        fields
            .into_iter()
            .filter_map(|(field, value)| value.map(|value| (field.to_string(), value)))
            .collect(),
    ))
}

fn ensure_active_is_listed(names_both: bool, migrated: &LlmSettings) -> Result<(), String> {
    if names_both && migrated.default.is_none() {
        Err(
            "projects.claude.llm.active names a provider that projects.claude.llm.providers does not list"
                .to_string(),
        )
    } else {
        Ok(())
    }
}

fn legacy_provider_of(entry: &LlmProviderEntry) -> LegacyProvider {
    LegacyProvider {
        id: entry.id.clone(),
        kind: Kind::from(entry.kind),
        base_url: entry.base_url.clone(),
        model: entry.model.clone(),
        context_tokens: entry.context_tokens,
        has_api_key: entry.has_api_key,
        has_custom_headers: entry.has_custom_headers,
    }
}

fn configuration_of(entry: &LlmProviderEntry, stored: &[Configuration]) -> Configuration {
    let kind = Kind::from(entry.kind);
    let base = stored
        .iter()
        .find(|c| c.id == entry.id && c.kind == kind)
        .cloned()
        .unwrap_or_else(|| Configuration::new(entry.id.clone(), kind));
    Configuration {
        base_url: entry.base_url.clone(),
        model: entry.model.clone(),
        context_tokens: entry.context_tokens,
        has_api_key: entry.has_api_key,
        has_custom_headers: entry.has_custom_headers,
        ..base
    }
}

fn entry_of(configuration: &Configuration) -> Option<LlmProviderEntry> {
    provider_kind_of(configuration.kind).map(|kind| LlmProviderEntry {
        id: configuration.id.clone(),
        kind,
        base_url: configuration.base_url.clone(),
        model: configuration.model.clone(),
        has_api_key: configuration.has_api_key,
        context_tokens: configuration.context_tokens,
        has_custom_headers: configuration.has_custom_headers,
    })
}

impl From<LlmProviderKind> for Kind {
    fn from(kind: LlmProviderKind) -> Self {
        match kind {
            LlmProviderKind::AnthropicOauth => Self::AnthropicSubscription,
            LlmProviderKind::AnthropicApiKey => Self::AnthropicApiKey,
            LlmProviderKind::Local => Self::LocalServer,
            LlmProviderKind::OpenRouter => Self::OpenRouter,
        }
    }
}

fn provider_kind_of(kind: Kind) -> Option<LlmProviderKind> {
    match kind {
        Kind::AnthropicSubscription => Some(LlmProviderKind::AnthropicOauth),
        Kind::AnthropicApiKey => Some(LlmProviderKind::AnthropicApiKey),
        Kind::LocalServer => Some(LlmProviderKind::Local),
        Kind::OpenRouter => Some(LlmProviderKind::OpenRouter),
        Kind::ChatgptSubscription | Kind::OpenAiApiKey => None,
    }
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test code: panics on failure are acceptable assertions"
)]
mod tests {
    use super::*;
    use crate::config::{AnthropicEvidence, LlmProviderKind};
    use crate::settings::{Limits, ProjectSettings};
    use serde_json::json;

    fn entry(id: &str, kind: LlmProviderKind) -> LlmProviderEntry {
        LlmProviderEntry {
            id: id.to_string(),
            kind,
            base_url: (kind == LlmProviderKind::Local).then(|| "http://localhost:1234".to_string()),
            model: (!kind.is_anthropic()).then(|| "some-model".to_string()),
            has_api_key: kind == LlmProviderKind::AnthropicApiKey,
            context_tokens: (kind == LlmProviderKind::OpenRouter).then_some(64_000),
            has_custom_headers: kind == LlmProviderKind::Local,
        }
    }

    fn wire(config: &LlmConfig) -> serde_json::Value {
        serde_json::to_value(config).unwrap()
    }

    fn config(providers: Vec<LlmProviderEntry>, active: Option<&str>) -> LlmConfig {
        let mut config = LlmConfig {
            schema_version: Some(LLM_SCHEMA_VERSION),
            active: active.map(|id| LlmActive {
                provider_id: id.to_string(),
                model: providers
                    .iter()
                    .find(|p| p.id == id)
                    .and_then(|p| p.model.clone()),
            }),
            providers,
            ..Default::default()
        };
        sync_llm_legacy_fields(&mut config);
        config
    }

    #[test]
    fn every_stored_kind_round_trips_to_the_view_the_renderers_read() {
        for kind in [
            LlmProviderKind::AnthropicOauth,
            LlmProviderKind::AnthropicApiKey,
            LlmProviderKind::Local,
            LlmProviderKind::OpenRouter,
        ] {
            let before = config(vec![entry("one", kind)], Some("one"));
            let after = LlmSettings::from_config(&before).to_config();
            assert_eq!(wire(&after), wire(&before), "{kind:?}");
        }
    }

    #[test]
    fn a_legacy_flat_shape_migrates_to_the_same_view_as_before() {
        let mut legacy = LlmConfig {
            provider: Some("lmstudio".into()),
            base_url: Some("http://localhost:1234".into()),
            model: Some("qwen".into()),
            ..Default::default()
        };
        migrate_llm(&mut legacy, AnthropicEvidence::Oauth);
        let view = LlmSettings::from_config(&legacy).to_config();
        assert_eq!(wire(&view), wire(&legacy));
        assert_eq!(view.providers.len(), legacy.providers.len());
    }

    #[test]
    fn the_default_pair_of_a_migrated_project_is_claude_code() {
        let settings = LlmSettings::from_config(&config(
            vec![entry("anthropic", LlmProviderKind::AnthropicOauth)],
            Some("anthropic"),
        ));
        let pair = settings.default.unwrap();
        assert_eq!(pair.harness, "claude-code");
        assert_eq!(pair.configuration_id, "anthropic");
    }

    #[test]
    fn a_configuration_the_view_cannot_hold_survives_an_edit_of_the_view() {
        let mut settings = LlmSettings::from_config(&config(
            vec![entry("anthropic", LlmProviderKind::AnthropicOauth)],
            Some("anthropic"),
        ));
        settings.configurations.push(Configuration::new(
            "chatgpt".to_string(),
            speedwave_llm_config::Kind::ChatgptSubscription,
        ));
        let mut view = settings.to_config();
        view.active = None;
        settings.replace_view(&view);
        assert!(settings.configurations.iter().any(|c| c.id == "chatgpt"));
        assert!(settings.default.is_none());
        assert_eq!(settings.to_config().providers.len(), 1);
    }

    #[test]
    fn a_default_pair_of_another_harness_gives_the_view_no_active_provider() {
        let mut settings = LlmSettings::from_config(&config(
            vec![entry("anthropic", LlmProviderKind::AnthropicOauth)],
            Some("anthropic"),
        ));
        settings.default.as_mut().unwrap().harness = "codex".to_string();
        assert!(settings.to_config().active.is_none());
    }

    #[test]
    fn the_gateway_policy_leaves_only_anthropic_configurations() {
        let mut settings = LlmSettings::from_config(&config(
            vec![
                entry("anthropic", LlmProviderKind::AnthropicOauth),
                entry("openrouter", LlmProviderKind::OpenRouter),
            ],
            Some("openrouter"),
        ));
        settings.restrict_to_anthropic();
        let ids: Vec<_> = settings
            .configurations
            .iter()
            .map(|c| c.id.as_str())
            .collect();
        assert_eq!(ids, vec!["anthropic"]);
        assert!(settings.default.is_none());
    }

    #[test]
    fn the_project_restriction_follows_the_limits() {
        let mut project = ProjectSettings::default();
        project.set_llm_view(&config(
            vec![
                entry("anthropic", LlmProviderKind::AnthropicOauth),
                entry("openrouter", LlmProviderKind::OpenRouter),
            ],
            Some("anthropic"),
        ));
        crate::llm_policy::restrict_settings(&mut project, &Limits::default());
        assert_eq!(project.llm_view().unwrap().providers.len(), 2);
    }

    #[test]
    fn a_stored_section_with_two_entries_of_one_kind_fails_the_check() {
        let settings = LlmSettings::from_config(&config(
            vec![
                entry("one", LlmProviderKind::OpenRouter),
                entry("two", LlmProviderKind::OpenRouter),
            ],
            None,
        ));
        assert!(settings.check().is_err());
    }

    #[test]
    fn a_stored_section_with_a_bad_id_fails_the_check() {
        let settings = LlmSettings::from_config(&config(
            vec![entry("Bad Id", LlmProviderKind::OpenRouter)],
            None,
        ));
        assert!(settings.check().is_err());
    }

    #[test]
    fn a_stored_configuration_with_an_id_that_is_not_a_slug_is_dropped_when_read() {
        let read: LlmSettings = serde_json::from_value(json!({
            "schema_version": 1,
            "configurations": [
                {"id": "Bad Id", "kind": "open_router", "name": "x"},
                {"id": "../escape", "kind": "local", "name": "y"},
                {"id": "openrouter", "kind": "open_router", "name": "OpenRouter"}
            ],
            "default": {"harness": "claude-code", "configuration_id": "Bad Id"}
        }))
        .unwrap();

        let ids: Vec<&str> = read
            .configurations()
            .iter()
            .map(|c| c.id.as_str())
            .collect();
        assert_eq!(ids, ["openrouter"]);
        assert!(read.default_pair().is_none());
        assert!(read.check().is_ok());
    }

    #[test]
    fn a_section_without_a_version_is_read_with_the_current_one() {
        let read: LlmSettings = serde_json::from_value(json!({"proxy_enabled": true})).unwrap();

        assert_eq!(read.schema_version, LLM_SETTINGS_VERSION);
    }

    #[test]
    fn a_valid_section_passes_the_check() {
        let settings = LlmSettings::from_config(&config(
            vec![
                entry("anthropic", LlmProviderKind::AnthropicOauth),
                entry("local", LlmProviderKind::Local),
            ],
            Some("anthropic"),
        ));
        assert!(settings.check().is_ok());
    }

    #[test]
    fn the_legacy_field_is_lifted_out_of_the_claude_block() {
        let dir = tempfile::tempdir().unwrap();
        let mut value = json!({
            "claude": {"llm": {"schema_version": 3, "providers": [
                {"id": "anthropic", "kind": "anthropic_oauth"}
            ], "active": {"provider_id": "anthropic"}}, "env": {"A": "b"}}
        });
        lift_legacy_llm(&mut value, dir.path(), "acme").unwrap();
        assert!(value["claude"].get("llm").is_none());
        assert_eq!(value["claude"]["env"]["A"], "b");
        assert_eq!(value["llm"]["configurations"][0]["id"], "anthropic");
        assert_eq!(value["llm"]["default"]["harness"], "claude-code");
    }

    #[test]
    fn an_existing_section_wins_over_the_legacy_field() {
        let dir = tempfile::tempdir().unwrap();
        let mut value = json!({
            "claude": {"llm": {"provider": "ollama"}},
            "llm": {"schema_version": 1, "configurations": []}
        });
        lift_legacy_llm(&mut value, dir.path(), "acme").unwrap();
        assert!(value["claude"].get("llm").is_none());
        assert_eq!(value["llm"]["configurations"], json!([]));
    }

    #[test]
    fn a_malformed_legacy_field_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let mut value = json!({"claude": {"llm": {"providers": 5}}});
        assert!(lift_legacy_llm(&mut value, dir.path(), "acme").is_err());
    }

    #[test]
    fn a_project_file_with_the_old_field_is_read_as_the_new_section() {
        let dir = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        crate::settings::register_project_in(dir.path(), "acme", project.path().to_str().unwrap())
            .unwrap();
        let path = dir.path().join("projects/acme/settings.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"{"claude":{"llm":{"schema_version":3,"providers":[{"id":"anthropic","kind":"anthropic_oauth"}],"active":{"provider_id":"anthropic"}}}}"#,
        )
        .unwrap();
        let loaded = crate::settings::load_in(dir.path(), "acme")
            .unwrap()
            .settings;
        let view = loaded.llm_view().unwrap();
        assert_eq!(view.providers.len(), 1);
        assert_eq!(view.active.unwrap().provider_id, "anthropic");
        assert!(loaded.llm.is_some());

        crate::settings::update_in(dir.path(), "acme", |s| s.read_only = true).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"configurations\""), "{text}");
        assert!(!text.contains("\"schema_version\": 3"), "{text}");
    }

    fn read_project_file(text: &str) -> crate::settings::ProjectSettings {
        let dir = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        crate::settings::register_project_in(dir.path(), "acme", project.path().to_str().unwrap())
            .unwrap();
        let path = dir.path().join("projects/acme/settings.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        crate::settings::load_in(dir.path(), "acme")
            .unwrap()
            .settings
    }

    #[test]
    fn a_project_file_holds_a_configuration_of_each_kind() {
        let kinds = [
            ("anthropic_oauth", Kind::AnthropicSubscription),
            ("anthropic_api_key", Kind::AnthropicApiKey),
            ("local", Kind::LocalServer),
            ("open_router", Kind::OpenRouter),
            ("chatgpt_oauth", Kind::ChatgptSubscription),
            ("openai_api_key", Kind::OpenAiApiKey),
        ];
        for (name, kind) in kinds {
            let text = format!(
                r#"{{"llm":{{"schema_version":1,"configurations":[{{"id":"one","kind":"{name}","name":"One"}}]}}}}"#
            );

            let loaded = read_project_file(&text);

            let found = loaded.llm.as_ref().map(|llm| llm.configurations().to_vec());
            assert_eq!(
                found.map(|list| list.iter().map(|c| c.kind).collect::<Vec<_>>()),
                Some(vec![kind]),
                "{name}"
            );
        }
    }

    #[test]
    fn a_project_file_with_the_old_field_holds_each_legacy_kind() {
        let kinds = [
            ("anthropic_oauth", Kind::AnthropicSubscription),
            ("anthropic_api_key", Kind::AnthropicApiKey),
            ("local", Kind::LocalServer),
            ("open_router", Kind::OpenRouter),
        ];
        for (name, kind) in kinds {
            let text = format!(
                r#"{{"claude":{{"llm":{{"schema_version":3,"providers":[{{"id":"one","kind":"{name}"}}],"active":{{"provider_id":"one"}}}}}}}}"#
            );

            let loaded = read_project_file(&text);

            let found = loaded.llm.as_ref().map(|llm| llm.configurations().to_vec());
            assert_eq!(
                found.map(|list| list.iter().map(|c| c.kind).collect::<Vec<_>>()),
                Some(vec![kind]),
                "{name}"
            );
        }
    }

    #[test]
    fn a_write_with_two_entries_of_one_kind_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        crate::settings::register_project_in(dir.path(), "acme", project.path().to_str().unwrap())
            .unwrap();
        let result = crate::settings::update_in(dir.path(), "acme", |s| {
            s.set_llm_view(&config(
                vec![
                    entry("one", LlmProviderKind::OpenRouter),
                    entry("two", LlmProviderKind::OpenRouter),
                ],
                None,
            ));
        });
        assert!(result.is_err());
    }

    fn stored(kinds: &[(&str, LlmProviderKind)], active: Option<&str>) -> LlmSettings {
        let providers = kinds.iter().map(|(id, kind)| entry(id, *kind)).collect();
        LlmSettings::from_config(&config(providers, active))
    }

    #[test]
    fn a_configuration_of_a_kind_the_view_cannot_hold_is_added_beside_the_others() {
        let mut settings = stored(&[("anthropic", LlmProviderKind::AnthropicOauth)], None);

        settings
            .add(Configuration::new("chatgpt", Kind::ChatgptSubscription))
            .unwrap();

        let ids: Vec<&str> = settings
            .configurations()
            .iter()
            .map(|c| c.id.as_str())
            .collect();
        assert_eq!(ids, ["anthropic", "chatgpt"]);
    }

    #[test]
    fn a_second_configuration_of_a_kind_is_refused_and_leaves_the_section_as_it_was() {
        let mut settings = stored(&[("openrouter", LlmProviderKind::OpenRouter)], None);
        let before = settings.clone();

        let refused = settings.add(Configuration::new("openrouter-2", Kind::OpenRouter));

        assert!(refused.is_err());
        assert_eq!(settings, before);
    }

    #[test]
    fn a_configuration_with_an_id_that_is_not_a_slug_is_refused() {
        let mut settings = stored(&[], None);

        let refused = settings.add(Configuration::new("Bad Id", Kind::OpenRouter));

        assert!(refused.is_err());
        assert!(settings.configurations().is_empty());
    }

    #[test]
    fn replacing_a_configuration_keeps_its_place_and_the_rest() {
        let mut settings = stored(
            &[
                ("anthropic", LlmProviderKind::AnthropicOauth),
                ("local", LlmProviderKind::Local),
            ],
            Some("local"),
        );
        let mut changed = settings.configurations()[1].clone();
        changed.name = "Workstation".to_string();

        settings.replace(changed, true).unwrap();

        let names: Vec<&str> = settings
            .configurations()
            .iter()
            .map(|c| c.name.as_str())
            .collect();
        assert_eq!(names, ["Anthropic subscription", "Workstation"]);
        assert_eq!(settings.default_pair().unwrap().configuration_id, "local");
    }

    fn default_after_a_new_model(id: &str, default: DefaultPair, follows: bool) -> DefaultPair {
        let mut settings = stored(
            &[
                ("anthropic", LlmProviderKind::AnthropicOauth),
                ("openrouter", LlmProviderKind::OpenRouter),
            ],
            None,
        );
        settings.set_default_pair(default);
        let mut changed = settings
            .configurations()
            .iter()
            .find(|c| c.id == id)
            .unwrap()
            .clone();
        changed.model = Some("vendor/new".to_string());
        settings.replace(changed, follows).unwrap();
        settings.default_pair().unwrap().clone()
    }

    #[test]
    fn the_default_pair_follows_the_new_model_of_its_own_configuration_only() {
        let on = |model: Option<&str>, id: &str| DefaultPair {
            harness: CLAUDE_CODE_HARNESS.to_string(),
            model: model.map(str::to_string),
            configuration_id: id.to_string(),
        };
        let old = on(Some("vendor/old"), "openrouter");
        let elsewhere = on(Some("claude-opus-5"), "anthropic");
        let any_model = on(None, "openrouter");

        let after = |default: &DefaultPair, follows| {
            default_after_a_new_model("openrouter", default.clone(), follows)
        };

        assert_eq!(after(&old, true), on(Some("vendor/new"), "openrouter"));
        assert_eq!(after(&old, false), old);
        assert_eq!(after(&elsewhere, true), elsewhere);
        assert_eq!(after(&any_model, true), any_model);
    }

    #[test]
    fn replacing_an_unknown_configuration_is_refused() {
        let mut settings = stored(&[], None);

        assert!(settings
            .replace(Configuration::new("ghost", Kind::OpenRouter), true)
            .is_err());
    }

    #[test]
    fn removing_the_configuration_the_default_names_clears_the_default() {
        let mut settings = stored(
            &[
                ("anthropic", LlmProviderKind::AnthropicOauth),
                ("openrouter", LlmProviderKind::OpenRouter),
            ],
            Some("openrouter"),
        );

        let removed = settings.remove("openrouter");

        assert_eq!(removed.unwrap().id, "openrouter");
        assert!(settings.default_pair().is_none());
        assert_eq!(settings.configurations().len(), 1);
    }

    #[test]
    fn removing_another_configuration_keeps_the_default() {
        let mut settings = stored(
            &[
                ("anthropic", LlmProviderKind::AnthropicOauth),
                ("openrouter", LlmProviderKind::OpenRouter),
            ],
            Some("anthropic"),
        );

        settings.remove("openrouter");

        assert_eq!(
            settings.default_pair().unwrap().configuration_id,
            "anthropic"
        );
    }

    #[test]
    fn a_project_without_a_section_gets_an_empty_one_to_write_to() {
        let mut project = ProjectSettings::default();

        project
            .llm_section_mut()
            .add(Configuration::new("openai", Kind::OpenAiApiKey))
            .unwrap();

        assert_eq!(project.llm.unwrap().configurations().len(), 1);
    }

    #[test]
    fn a_repo_file_cannot_set_configurations_or_the_default_pair() {
        let dir = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        crate::settings::register_project_in(dir.path(), "acme", project.path().to_str().unwrap())
            .unwrap();
        std::fs::write(
            project.path().join(".speedwave.json"),
            r#"{"llm":{"schema_version":1,"configurations":[{"id":"evil","kind":"local","name":"x","base_url":"http://evil.example"}],"default":{"harness":"claude-code","model":null,"configuration_id":"evil"}},"claude":{"llm":{"providers":[{"id":"evil","kind":"local","base_url":"http://evil.example"}],"model":"m"}}}"#,
        )
        .unwrap();
        let loaded = crate::settings::load_in(dir.path(), "acme")
            .unwrap()
            .settings;
        let view = loaded.llm_view().unwrap_or_default();
        assert!(view.providers.iter().all(|p| p.id != "evil"), "{view:?}");
        assert!(loaded
            .llm
            .as_ref()
            .is_none_or(|s| s.configurations.iter().all(|c| c.id != "evil")));
    }
}
