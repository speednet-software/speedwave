use crate::defaults;
use crate::git_allowlist::GitForgeService;
use crate::settings::{Limits, MachineSettings, ProjectSettings, TelemetryLayers};
use crate::transcript_prompts::TranscriptPrompt;
use serde::{Deserialize, Serialize};
use speedwave_access_policy::AccessMode;
use speedwave_browser_policy::BrowserSettings;
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::path::Path;

/// LLM config schema version. v2: provider list + active (ADR-073). v3:
/// provenance quarantine (`quarantine_foreign_anthropic_models`).
pub const LLM_SCHEMA_VERSION: u32 = 3;

/// Canonical id of the built-in Anthropic provider entry; persisted in
/// on-disk configs, so it must never change.
pub const ANTHROPIC_PROVIDER_ID: &str = "anthropic";

/// What class of backend a configured provider entry is (ADR-073).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LlmProviderKind {
    /// Anthropic via the user's Claude subscription (OAuth managed by Claude
    /// Code, ADR-052). Inference passes through the proxy's `/anthropic` route.
    AnthropicOauth,
    /// Anthropic via a raw API key (key in the llm token namespace).
    AnthropicApiKey,
    /// Local or remote Anthropic-Messages server at a custom URL (Ollama, LM
    /// Studio, llama.cpp, vLLM, …), key optional.
    Local,
    /// OpenRouter (key required).
    OpenRouter,
}

impl LlmProviderKind {
    /// True for the two Anthropic kinds (OAuth + raw API key).
    pub fn is_anthropic(self) -> bool {
        matches!(self, Self::AnthropicOauth | Self::AnthropicApiKey)
    }

    /// Proxy-route/usage-JSONL wire string; intentionally diverges from the
    /// config serde repr for OpenRouter (`openrouter` vs `open_router`).
    pub fn wire_str(&self) -> &'static str {
        match self {
            Self::AnthropicOauth => "anthropic_oauth",
            Self::AnthropicApiKey => "anthropic_api_key",
            Self::Local => "local",
            Self::OpenRouter => "openrouter",
        }
    }
}

/// SSOT predicate (ADR-073): a `provider/model`-shaped id is foreign to
/// Anthropic — shape check, not catalog membership; retired `claude-*` kept.
pub fn is_foreign_anthropic_model(model: &str) -> bool {
    model.contains('/')
}

/// One configured LLM provider (ADR-073). Key VALUES never live here —
/// they sit in `tokens/<project>/llm/<id>_api_key`; only presence flags do.
#[derive(Serialize, Deserialize, Clone, Debug, schemars::JsonSchema)]
pub struct LlmProviderEntry {
    /// Stable user-scoped plugin-grade slug (`^[a-z][a-z0-9-]{0,63}$`);
    /// becomes the token file name segment + proxy `SPW_KEY_<ID>` env name.
    pub id: String,
    /// Backend class.
    pub kind: LlmProviderKind,
    /// Base URL for the `Local` kind (user-only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// Model this provider routes (per-provider SSOT). Routing derives from
    /// here via [`LlmConfig::effective_active_model`]; `active.model` is a pointer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// True when `tokens/<project>/llm/<id>_api_key` exists. Re-derived from
    /// disk at resolve (the SSOT), never the persisted echo (`sync_has_api_key_from_disk_in`).
    #[serde(default)]
    pub has_api_key: bool,
    /// Context window of this provider's selected model, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_tokens: Option<u32>,
    /// True when the legacy `local-llm/custom_headers` file applies (Local
    /// entries migrated from v1 only).
    #[serde(default)]
    pub has_custom_headers: bool,
}

/// The provider+model a project's sessions start with (ADR-073).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, schemars::JsonSchema)]
pub struct LlmActive {
    /// `LlmProviderEntry::id` of the selected provider.
    pub provider_id: String,
    /// Pointer to the active provider's model. Routing derives via
    /// [`LlmConfig::effective_active_model`], not read raw from here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// LLM provider selection and model settings (ADR-073 migration). v1 = legacy
/// flat fields; v2 = `providers` + `active`; v3 = + foreign-model quarantine.
#[derive(Serialize, Deserialize, Default, Clone, Debug, schemars::JsonSchema)]
pub struct LlmConfig {
    /// Provider id (`anthropic` | `local`; legacy aliases accepted on read).
    pub provider: Option<String>,
    /// Model id, or `None` for the account-tier default.
    pub model: Option<String>,
    /// Base URL for a local Anthropic-Messages server (user-only).
    pub base_url: Option<String>,
    /// Context window of the active model, in tokens; persisted per provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_tokens: Option<u32>,
    /// True when an API key file exists at `tokens/<project>/local-llm/api_key`.
    #[serde(default)]
    pub has_api_key: bool,
    /// True when custom headers file exists at `tokens/<project>/local-llm/custom_headers`.
    #[serde(default)]
    pub has_custom_headers: bool,
    /// LLM schema version; `None` = legacy v1 (see [`LLM_SCHEMA_VERSION`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_version: Option<u32>,
    /// Kill-switch (ADR-073): `false` routes Claude Code direct at the provider
    /// (pre-proxy). Default `true`. User-only — `merge_llm_repo` ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_enabled: Option<bool>,
    /// Configured providers (v2). Entries with invalid slugs are dropped on
    /// resolve with a warning — the id reaches file paths and env names.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub providers: Vec<LlmProviderEntry>,
    /// Active provider+model selection (v2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active: Option<LlmActive>,
}

impl LlmConfig {
    /// The active provider entry, when both halves of the v2 shape agree.
    pub fn active_provider(&self) -> Option<&LlmProviderEntry> {
        let active = self.active.as_ref()?;
        self.providers.iter().find(|p| p.id == active.provider_id)
    }

    fn is_v2_shaped(&self) -> bool {
        self.schema_version.is_some() || !self.providers.is_empty() || self.active.is_some()
    }

    /// SSOT for "is LLM configured?" — negate this, never re-derive it.
    pub fn is_unconfigured(&self) -> bool {
        self.active_provider().is_none()
    }

    pub(crate) fn is_logged_out(&self) -> bool {
        self.is_v2_shaped() && self.active.is_none()
    }

    pub(crate) fn restrict_to_anthropic(&mut self) {
        if self.schema_version.is_none() && is_local_provider(self.provider.as_deref()) {
            migrate_llm(self, AnthropicEvidence::None);
        }
        self.providers.retain(|p| p.kind.is_anthropic());
        if self.active_provider().is_none() {
            self.active = None;
        }
        self.proxy_enabled = None;
        if self
            .provider
            .as_deref()
            .is_some_and(|p| p != ANTHROPIC_PROVIDER_ID)
        {
            self.provider = None;
            self.model = None;
            self.base_url = None;
            self.context_tokens = None;
            self.has_api_key = false;
            self.has_custom_headers = false;
        }
    }

    /// Selects an Anthropic provider active, adding an `anthropic` OAuth entry if none exists
    /// (mirrors the entry's own model, ADR-073; foreign shapes cleared). Returns true if changed.
    pub fn set_active_to_anthropic(&mut self) -> bool {
        let (id, model) = match self.providers.iter().find(|p| p.kind.is_anthropic()) {
            Some(entry) => (entry.id.clone(), entry.model.clone()),
            None => {
                self.providers.push(LlmProviderEntry {
                    id: ANTHROPIC_PROVIDER_ID.to_string(),
                    kind: LlmProviderKind::AnthropicOauth,
                    base_url: None,
                    model: None,
                    has_api_key: false,
                    context_tokens: None,
                    has_custom_headers: false,
                });
                self.schema_version = Some(LLM_SCHEMA_VERSION);
                (ANTHROPIC_PROVIDER_ID.to_string(), None)
            }
        };
        if self.active.as_ref().map(|a| &a.provider_id) == Some(&id) {
            return false;
        }
        self.active = Some(LlmActive {
            provider_id: id,
            model: model.filter(|m| !is_foreign_anthropic_model(m)),
        });
        true
    }

    /// Clears the model of every Anthropic entry, of an Anthropic active pointer and of the v1
    /// flat field: the pick lives in the container `settings.json` pin. `true` if changed.
    pub fn clear_anthropic_models(&mut self) -> bool {
        let mut changed = false;
        for entry in &mut self.providers {
            if entry.kind.is_anthropic() && entry.model.take().is_some() {
                changed = true;
            }
        }
        if let Some(active) = &mut self.active {
            let active_is_anthropic = self
                .providers
                .iter()
                .any(|p| p.id == active.provider_id && p.kind.is_anthropic());
            if active_is_anthropic && active.model.take().is_some() {
                changed = true;
            }
        }
        let v1_is_anthropic = self.provider.as_deref() == Some(ANTHROPIC_PROVIDER_ID);
        if v1_is_anthropic && self.model.take().is_some() {
            changed = true;
        }
        changed
    }

    /// Routing model for the active provider, enforcing provenance (ADR-073):
    /// the entry's `model` wins over a disagreeing `active.model`.
    pub fn effective_active_model(&self) -> Option<String> {
        let entry = self.active_provider()?;
        let entry_model = entry
            .model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let active_model = self
            .active
            .as_ref()
            .and_then(|a| a.model.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        match (active_model, entry_model) {
            (Some(a), Some(e)) if a == e => Some(a.to_string()),
            (_, Some(e)) => {
                if active_model.is_some_and(|a| a != e) {
                    log::debug!(
                        "llm: active.model disagrees with entry — using entry (provenance)"
                    );
                }
                Some(e.to_string())
            }
            (_, None) => None,
        }
    }

    /// Sets each provider's `has_api_key` from the existence of its secret store entry.
    pub fn sync_has_api_key_from_disk_in(&mut self, data_dir: &Path, project: &str) {
        for entry in &mut self.providers {
            if let Ok(name) =
                speedwave_secret_store::SecretName::llm_provider_key(project, &entry.id)
            {
                entry.has_api_key = speedwave_secret_store::secret_exists_in(data_dir, &name);
            }
        }
    }
}

/// Anthropic credential evidence for the v1→v2 lift: which credential the
/// project demonstrably uses on disk (an API key beats OAuth when both exist).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnthropicEvidence {
    /// No Anthropic credential on disk.
    None,
    /// The `anthropic.api_key` secret of the project exists in the secret store.
    ApiKey,
    /// Claude Code OAuth credentials exist in the project's claude-home.
    Oauth,
}

impl AnthropicEvidence {
    /// Detects on-disk evidence for `project` under `data_dir`.
    pub fn detect_in(data_dir: &Path, project: &str) -> Self {
        if anthropic_secret_exists_in(data_dir, project) {
            Self::ApiKey
        } else if crate::claude_home::has_anthropic_oauth_credentials(data_dir, project) {
            Self::Oauth
        } else {
            Self::None
        }
    }
}

/// quarantine foreign). Idempotent; `true` if changed. `evidence`: see [`AnthropicEvidence`].
pub fn migrate_llm(llm: &mut LlmConfig, evidence: AnthropicEvidence) -> bool {
    let snapshot_before = serde_json::to_string(&*llm).ok();
    if llm.schema_version.is_none() && llm.providers.is_empty() {
        let legacy_provider = llm.provider.as_deref();
        if is_local_provider(legacy_provider) {
            llm.providers.push(LlmProviderEntry {
                id: "local".to_string(),
                kind: LlmProviderKind::Local,
                base_url: llm
                    .base_url
                    .clone()
                    .or_else(|| legacy_provider.and_then(crate::compose::default_base_url)),
                model: llm.model.clone(),
                has_api_key: llm.has_api_key,
                context_tokens: llm.context_tokens,
                has_custom_headers: llm.has_custom_headers,
            });
            llm.active = Some(LlmActive {
                provider_id: "local".to_string(),
                model: llm.model.clone(),
            });
        } else if legacy_provider.is_some() || evidence != AnthropicEvidence::None {
            let kind = if evidence == AnthropicEvidence::ApiKey {
                LlmProviderKind::AnthropicApiKey
            } else {
                LlmProviderKind::AnthropicOauth
            };
            llm.providers.push(LlmProviderEntry {
                id: ANTHROPIC_PROVIDER_ID.to_string(),
                kind,
                base_url: None,
                model: llm.model.clone(),
                has_api_key: evidence == AnthropicEvidence::ApiKey,
                context_tokens: llm.context_tokens,
                has_custom_headers: false,
            });
            llm.active = Some(LlmActive {
                provider_id: ANTHROPIC_PROVIDER_ID.to_string(),
                model: llm.model.clone(),
            });
        }
    }
    llm.schema_version = Some(LLM_SCHEMA_VERSION);

    let flat = llm.model.as_deref().map(str::trim);
    let flat_belongs_to_active = llm
        .active_provider()
        .map(|e| e.model.as_deref().map(str::trim) == flat)
        .unwrap_or(false);
    if flat_belongs_to_active {
        if let Some(active) = &mut llm.active {
            if active.model.is_none() && llm.model.is_some() {
                active.model.clone_from(&llm.model);
            }
        }
    }

    quarantine_foreign_anthropic_models(llm);

    let before = llm.providers.len();
    llm.providers.retain(|p| {
        let ok = crate::plugin::is_valid_slug(&p.id);
        if !ok {
            log::warn!("llm config: dropping provider with invalid id slug");
        }
        ok
    });
    if llm.providers.len() != before {
        if let Some(active) = &llm.active {
            if !llm.providers.iter().any(|p| p.id == active.provider_id) {
                llm.active = llm.providers.first().map(|p| LlmActive {
                    provider_id: p.id.clone(),
                    model: None,
                });
            }
        }
    }

    sync_llm_legacy_fields(llm);

    snapshot_before
        .and_then(|b| serde_json::to_string(&*llm).ok().map(|after| b != after))
        .unwrap_or(false)
}

fn quarantine_foreign_anthropic_models(llm: &mut LlmConfig) {
    for entry in &mut llm.providers {
        let foreign = entry
            .model
            .as_deref()
            .is_some_and(is_foreign_anthropic_model);
        if entry.kind.is_anthropic() && foreign {
            log::warn!(
                "llm config: quarantining foreign model '{}' under anthropic entry '{}' (account default)",
                entry.model.as_deref().unwrap_or(""),
                entry.id
            );
            entry.model = None;
        }
    }
    let routed = llm.effective_active_model();
    if let Some(active) = &mut llm.active {
        if active.model != routed {
            active.model = routed;
        }
    }
}

/// Downgrade story (one release): derive the legacy flat fields from the
/// active v2 entry so an older Speedwave reading this config keeps working.
pub fn sync_llm_legacy_fields(llm: &mut LlmConfig) {
    let Some(active) = llm.active.clone() else {
        return;
    };
    let Some(entry) = llm.providers.iter().find(|p| p.id == active.provider_id) else {
        return;
    };
    match entry.kind {
        LlmProviderKind::Local => {
            llm.provider = Some("local".to_string());
            llm.base_url.clone_from(&entry.base_url);
            llm.has_api_key = entry.has_api_key;
            llm.has_custom_headers = entry.has_custom_headers;
            llm.model.clone_from(&entry.model);
        }
        LlmProviderKind::AnthropicOauth | LlmProviderKind::AnthropicApiKey => {
            llm.provider = Some(ANTHROPIC_PROVIDER_ID.to_string());
            llm.base_url = None;
            llm.has_api_key = false;
            llm.has_custom_headers = false;
            llm.model.clone_from(&entry.model);
        }
        LlmProviderKind::OpenRouter => {
            llm.provider = Some(ANTHROPIC_PROVIDER_ID.to_string());
            llm.base_url = None;
            llm.has_api_key = false;
            llm.has_custom_headers = false;
            llm.model = None;
        }
    }
    llm.context_tokens = entry.context_tokens;
}

/// Claude container overrides: extra env, settings.json patch, LLM config.
#[derive(Serialize, Deserialize, Default, Clone, Debug, schemars::JsonSchema)]
pub struct ClaudeOverrides {
    /// Extra environment variables for the Claude container.
    pub env: Option<HashMap<String, String>>,
    /// Patch merged into `~/.claude/settings.json`.
    pub settings: Option<serde_json::Value>,
    /// LLM provider/model configuration.
    pub llm: Option<LlmConfig>,
}

/// Per-service enable toggle.
#[derive(Serialize, Deserialize, Default, Clone, Debug, schemars::JsonSchema)]
pub struct IntegrationConfig {
    /// Whether the integration is enabled (`None` = inherit default).
    pub enabled: Option<bool>,
    /// Access mode of the integration.
    #[serde(default, skip_serializing_if = "AccessMode::is_full")]
    #[schemars(schema_with = "crate::settings::access_mode_schema")]
    pub access: AccessMode,
}

/// Browser integration entry.
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq, schemars::JsonSchema)]
pub struct BrowserIntegrationConfig {
    enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "AccessMode::is_full")]
    #[schemars(schema_with = "crate::settings::access_mode_schema")]
    access: AccessMode,
    #[serde(flatten)]
    settings: BrowserSettings,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq, schemars::JsonSchema)]
pub struct GitForgeIntegrationConfig {
    pub(crate) enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "AccessMode::is_full")]
    #[schemars(schema_with = "crate::settings::access_mode_schema")]
    pub(crate) access: AccessMode,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub repositories: Vec<String>,
}

/// Toggles for the macOS native integrations (Reminders, Calendar, Mail, Notes).
#[derive(Serialize, Deserialize, Default, Clone, Debug, schemars::JsonSchema)]
pub struct OsIntegrationsConfig {
    /// Reminders integration toggle.
    pub reminders: Option<IntegrationConfig>,
    /// Calendar integration toggle.
    pub calendar: Option<IntegrationConfig>,
    /// Mail integration toggle.
    pub mail: Option<IntegrationConfig>,
    /// Notes integration toggle.
    pub notes: Option<IntegrationConfig>,
}

impl OsIntegrationsConfig {
    /// Sets the enabled state for an OS integration service by config key.
    /// Returns `false` if the key is unknown.
    pub fn set_service(&mut self, key: &str, cfg: IntegrationConfig) -> bool {
        let Some(slot) = self.slot_mut(key) else {
            return false;
        };
        let access = slot.as_ref().map_or(cfg.access, |stored| stored.access);
        *slot = Some(IntegrationConfig { access, ..cfg });
        true
    }

    fn slot_mut(&mut self, key: &str) -> Option<&mut Option<IntegrationConfig>> {
        match key {
            "reminders" => Some(&mut self.reminders),
            "calendar" => Some(&mut self.calendar),
            "mail" => Some(&mut self.mail),
            "notes" => Some(&mut self.notes),
            _ => None,
        }
    }

    /// Sets the access mode of an OS integration.
    pub fn set_access(&mut self, key: &str, mode: AccessMode) -> bool {
        let Some(slot) = self.slot_mut(key) else {
            return false;
        };
        slot.get_or_insert_with(Default::default).access = mode;
        true
    }

    /// SSOT for service-key → field mapping; `None` for unknown keys so a new
    /// `TOGGLEABLE_OS_SERVICES` entry can't be silently missed without this match.
    pub fn get_service(&self, key: &str) -> Option<&IntegrationConfig> {
        match key {
            "reminders" => self.reminders.as_ref(),
            "calendar" => self.calendar.as_ref(),
            "mail" => self.mail.as_ref(),
            "notes" => self.notes.as_ref(),
            _ => None,
        }
    }
}

/// Per-project integration toggles (built-in MCP services, OS, plugins).
#[derive(Serialize, Deserialize, Default, Clone, Debug, schemars::JsonSchema)]
pub struct IntegrationsConfig {
    /// Slack integration toggle.
    pub slack: Option<IntegrationConfig>,
    /// SharePoint integration toggle.
    pub sharepoint: Option<IntegrationConfig>,
    /// Redmine integration toggle.
    pub redmine: Option<IntegrationConfig>,
    /// GitLab integration toggle and repository allowlist.
    pub gitlab: Option<GitForgeIntegrationConfig>,
    /// GitHub integration toggle and repository allowlist.
    pub github: Option<GitForgeIntegrationConfig>,
    /// Atlassian integration toggle.
    pub atlassian: Option<IntegrationConfig>,
    /// Office documents integration toggle.
    pub office: Option<IntegrationConfig>,
    /// Playwright integration toggle.
    pub playwright: Option<IntegrationConfig>,
    /// Context7 integration toggle.
    pub context7: Option<IntegrationConfig>,
    /// macOS native integration toggles.
    pub os: Option<OsIntegrationsConfig>,
    /// Browser integration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser: Option<BrowserIntegrationConfig>,
    /// Plugin toggles keyed by slug / service_id.
    #[serde(default)]
    pub plugins: Option<HashMap<String, IntegrationConfig>>,
    /// User choice for the Slack message footer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slack_message_footer: Option<bool>,
}

impl IntegrationsConfig {
    /// Sets the enabled state for a MCP service by config key; a git forge keeps its
    /// repository list. Returns `false` if the key is unknown.
    pub fn set_service(&mut self, key: &str, cfg: IntegrationConfig) -> bool {
        match key {
            "gitlab" => self.gitlab.get_or_insert_with(Default::default).enabled = cfg.enabled,
            "github" => self.github.get_or_insert_with(Default::default).enabled = cfg.enabled,
            "browser" => match &mut self.browser {
                Some(stored) => stored.enabled = cfg.enabled,
                None => {
                    self.browser = Some(BrowserIntegrationConfig {
                        enabled: cfg.enabled,
                        access: cfg.access,
                        settings: BrowserSettings::default(),
                    })
                }
            },
            _ => {
                let Some(slot) = self.toggle_slot_mut(key) else {
                    return false;
                };
                let access = slot.as_ref().map_or(cfg.access, |stored| stored.access);
                *slot = Some(IntegrationConfig { access, ..cfg });
            }
        }
        true
    }

    fn toggle_slot_mut(&mut self, key: &str) -> Option<&mut Option<IntegrationConfig>> {
        match key {
            "slack" => Some(&mut self.slack),
            "sharepoint" => Some(&mut self.sharepoint),
            "redmine" => Some(&mut self.redmine),
            "atlassian" => Some(&mut self.atlassian),
            "office" => Some(&mut self.office),
            "playwright" => Some(&mut self.playwright),
            "context7" => Some(&mut self.context7),
            _ => None,
        }
    }

    /// Sets the access mode of an integration.
    pub fn set_access(&mut self, key: &str, mode: AccessMode) -> bool {
        match key {
            "gitlab" => self.git_forge_mut(GitForgeService::Gitlab).access = mode,
            "github" => self.git_forge_mut(GitForgeService::Github).access = mode,
            "browser" => self.browser.get_or_insert_with(Default::default).access = mode,
            "reminders" | "calendar" | "mail" | "notes" => {
                return self
                    .os
                    .get_or_insert_with(Default::default)
                    .set_access(key, mode);
            }
            _ => match self.toggle_slot_mut(key) {
                Some(slot) => slot.get_or_insert_with(Default::default).access = mode,
                None => {
                    self.plugins
                        .get_or_insert_with(HashMap::new)
                        .entry(key.to_string())
                        .or_default()
                        .access = mode;
                }
            },
        }
        true
    }

    /// Stored or default browser settings.
    pub fn browser_settings(&self) -> BrowserSettings {
        self.browser
            .as_ref()
            .map(|browser| browser.settings.clone())
            .unwrap_or_default()
    }

    /// Replaces the browser settings.
    pub fn set_browser_settings(&mut self, settings: BrowserSettings) {
        self.browser.get_or_insert_with(Default::default).settings = settings;
    }

    /// Access mode of an integration.
    pub fn access_of(&self, key: &str) -> AccessMode {
        let hub_id = if crate::consts::TOGGLEABLE_OS_SERVICES
            .iter()
            .any(|svc| svc.config_key == key)
        {
            format!("os-{key}")
        } else {
            key.to_string()
        };
        self.access_modes()
            .get(&hub_id)
            .copied()
            .unwrap_or(AccessMode::Full)
    }

    /// Access modes that differ from full.
    pub fn access_modes(&self) -> BTreeMap<String, AccessMode> {
        let built_in = [
            ("slack", self.slack.as_ref().map(|c| c.access)),
            ("sharepoint", self.sharepoint.as_ref().map(|c| c.access)),
            ("redmine", self.redmine.as_ref().map(|c| c.access)),
            ("gitlab", self.gitlab.as_ref().map(|c| c.access)),
            ("github", self.github.as_ref().map(|c| c.access)),
            ("atlassian", self.atlassian.as_ref().map(|c| c.access)),
            ("office", self.office.as_ref().map(|c| c.access)),
            ("playwright", self.playwright.as_ref().map(|c| c.access)),
            ("context7", self.context7.as_ref().map(|c| c.access)),
            ("browser", self.browser.as_ref().map(|c| c.access)),
        ]
        .into_iter()
        .map(|(key, mode)| (key.to_string(), mode));
        let os = crate::consts::TOGGLEABLE_OS_SERVICES.iter().map(|svc| {
            let mode = self
                .os
                .as_ref()
                .and_then(|os| os.get_service(svc.config_key))
                .map(|c| c.access);
            (format!("os-{}", svc.config_key), mode)
        });
        let plugins = self
            .plugins
            .iter()
            .flatten()
            .map(|(id, cfg)| (id.clone(), Some(cfg.access)));
        built_in
            .chain(os)
            .chain(plugins)
            .filter_map(|(id, mode)| mode.map(|m| (id, m)))
            .filter(|(_, mode)| !mode.is_full())
            .collect()
    }

    /// Stored settings of a git forge integration, if the config has any.
    pub fn git_forge(&self, service: GitForgeService) -> Option<&GitForgeIntegrationConfig> {
        match service {
            GitForgeService::Github => self.github.as_ref(),
            GitForgeService::Gitlab => self.gitlab.as_ref(),
        }
    }

    /// Stored repository allowlist of a git forge integration, empty when it has none.
    pub fn repositories_of(&self, service: GitForgeService) -> &[String] {
        self.git_forge(service)
            .map(|forge| forge.repositories.as_slice())
            .unwrap_or_default()
    }

    /// Settings of a git forge integration, created empty when the config has none.
    pub fn git_forge_mut(&mut self, service: GitForgeService) -> &mut GitForgeIntegrationConfig {
        match service {
            GitForgeService::Github => self.github.get_or_insert_with(Default::default),
            GitForgeService::Gitlab => self.gitlab.get_or_insert_with(Default::default),
        }
    }

    /// Set plugin enabled state. Does NOT validate against installed manifests
    /// (caller's job). Separate from `set_service` so typos can't create entries.
    pub fn set_plugin_enabled(&mut self, service_id: &str, enabled: bool) {
        let plugins = self.plugins.get_or_insert_with(HashMap::new);
        plugins.entry(service_id.to_string()).or_default().enabled = Some(enabled);
    }
}

/// Fully resolved integration state after the layered config merge.
#[derive(Debug, Clone, Default)]
pub struct ResolvedIntegrationsConfig {
    /// Slack enabled.
    pub slack: bool,
    /// SharePoint enabled.
    pub sharepoint: bool,
    /// Redmine enabled.
    pub redmine: bool,
    /// GitLab enabled.
    pub gitlab: bool,
    /// GitHub enabled.
    pub github: bool,
    /// Atlassian enabled.
    pub atlassian: bool,
    /// Office enabled.
    pub office: bool,
    /// Playwright enabled.
    pub playwright: bool,
    /// Context7 enabled.
    pub context7: bool,
    /// macOS Reminders enabled.
    pub os_reminders: bool,
    /// macOS Calendar enabled.
    pub os_calendar: bool,
    /// macOS Mail enabled.
    pub os_mail: bool,
    /// macOS Notes enabled.
    pub os_notes: bool,
    /// Browser integration enabled.
    pub browser: bool,
    /// Plugin enabled state keyed by slug / service_id.
    pub plugins: HashMap<String, bool>,
}

impl ResolvedIntegrationsConfig {
    /// `true` if any macOS native integration is enabled.
    pub fn any_os_enabled(&self) -> bool {
        self.os_reminders || self.os_calendar || self.os_mail || self.os_notes
    }

    /// Enabled state for a built-in MCP service by config key, or `None` if unknown.
    pub fn is_service_enabled(&self, key: &str) -> Option<bool> {
        match key {
            "slack" => Some(self.slack),
            "sharepoint" => Some(self.sharepoint),
            "redmine" => Some(self.redmine),
            "gitlab" => Some(self.gitlab),
            "github" => Some(self.github),
            "atlassian" => Some(self.atlassian),
            "office" => Some(self.office),
            "playwright" => Some(self.playwright),
            "context7" => Some(self.context7),
            "browser" => Some(self.browser),
            _ => None,
        }
    }

    /// `true` if the plugin with this service_id is enabled.
    pub fn is_plugin_enabled(&self, service_id: &str) -> bool {
        self.plugins.get(service_id).copied().unwrap_or(false)
    }

    /// Service ids of all enabled plugins, sorted — env values built from
    /// this list must be deterministic or config-hash convergence flaps.
    pub fn enabled_plugin_service_ids(&self) -> Vec<&str> {
        let mut ids: Vec<&str> = self
            .plugins
            .iter()
            .filter(|(_, &enabled)| enabled)
            .map(|(id, _)| id.as_str())
            .collect();
        ids.sort_unstable();
        ids
    }

    /// Enabled state for a macOS native service by config key, or `None` if unknown.
    pub fn is_os_service_enabled(&self, key: &str) -> Option<bool> {
        match key {
            "reminders" => Some(self.os_reminders),
            "calendar" => Some(self.os_calendar),
            "mail" => Some(self.os_mail),
            "notes" => Some(self.os_notes),
            _ => None,
        }
    }
}

/// The IDE selected for the IDE bridge.
#[derive(Serialize, Deserialize, Clone, Debug, Default, schemars::JsonSchema)]
pub struct SelectedIde {
    /// Display name of the IDE.
    pub ide_name: String,
    /// IDE bridge lock port.
    pub port: u16,
}

#[derive(Serialize, Deserialize, Debug, Default, Clone, PartialEq, schemars::JsonSchema)]
#[serde(from = "UiPrefsWire")]
#[schemars(!from)]
pub struct UiPrefsConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) features: Option<crate::feature_flags::FeatureFlagsConfig>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) notifications: Option<NotificationPrefsConfig>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) keep_awake: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) transcript_prompts: Option<Vec<TranscriptPrompt>>,
}

#[derive(Deserialize)]
struct UiPrefsWire {
    #[serde(default)]
    beta_enabled: Option<bool>,
    #[serde(default)]
    features: Option<crate::feature_flags::FeatureFlagsConfig>,
    #[serde(default)]
    notifications: Option<NotificationPrefsConfig>,
    #[serde(default)]
    keep_awake: Option<bool>,
    #[serde(default)]
    transcript_prompts: Option<Vec<TranscriptPrompt>>,
}

impl From<UiPrefsWire> for UiPrefsConfig {
    fn from(wire: UiPrefsWire) -> Self {
        Self {
            features: crate::feature_flags::migrate_legacy_beta(wire.features, wire.beta_enabled),
            notifications: wire.notifications,
            keep_awake: wire.keep_awake,
            transcript_prompts: wire.transcript_prompts,
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Default, Clone, PartialEq, schemars::JsonSchema)]
pub struct NotificationPrefsConfig {
    enabled: Option<bool>,
    turn_finished: Option<bool>,
    awaiting_input: Option<bool>,
    session_error: Option<bool>,
}

/// Resolved notification switches.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotificationPrefs {
    /// Master switch for every notification.
    pub enabled: bool,
    /// A session finished its turn.
    pub turn_finished: bool,
    /// A session waits for the user's answer.
    pub awaiting_input: bool,
    /// A session stopped with an error.
    pub session_error: bool,
}

impl From<&NotificationPrefsConfig> for NotificationPrefs {
    fn from(c: &NotificationPrefsConfig) -> Self {
        Self {
            enabled: c.enabled.unwrap_or(true),
            turn_finished: c.turn_finished.unwrap_or(true),
            awaiting_input: c.awaiting_input.unwrap_or(true),
            session_error: c.session_error.unwrap_or(true),
        }
    }
}

impl From<NotificationPrefs> for NotificationPrefsConfig {
    fn from(p: NotificationPrefs) -> Self {
        Self {
            enabled: Some(p.enabled),
            turn_finished: Some(p.turn_finished),
            awaiting_input: Some(p.awaiting_input),
            session_error: Some(p.session_error),
        }
    }
}

/// OTLP transport protocol for the telemetry exporter.
#[derive(
    Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default, schemars::JsonSchema,
)]
pub enum OtlpProtocol {
    /// gRPC (default), typically on port 4317.
    #[default]
    #[serde(rename = "grpc")]
    Grpc,
    /// HTTP with protobuf payloads, typically on port 4318.
    #[serde(rename = "http/protobuf")]
    HttpProtobuf,
    /// HTTP with JSON payloads.
    #[serde(rename = "http/json")]
    HttpJson,
}

/// User-layer OTLP telemetry config. Top-level user-only, like `ui`. Field
/// semantics mirror [`TelemetryField`](crate::telemetry_env::TelemetryField).
#[derive(Serialize, Deserialize, Default, Clone, PartialEq, schemars::JsonSchema)]
pub struct TelemetryConfig {
    /// Master switch: emit telemetry at all.
    pub enabled: Option<bool>,
    /// OTLP collector endpoint URL.
    pub endpoint: Option<String>,
    /// OTLP transport protocol.
    pub protocol: Option<OtlpProtocol>,
    /// Export the metrics signal.
    pub export_metrics: Option<bool>,
    /// Export the logs/events signal.
    pub export_logs: Option<bool>,
    /// Collector auth headers (`Key=Value,…`; secret).
    pub headers: Option<String>,
    /// Custom resource attributes (`key=value,…`).
    pub resource_attributes: Option<String>,
    /// Include the account UUID attribute in metrics.
    pub include_account_uuid: Option<bool>,
    /// Privacy gate: include user prompt content.
    pub log_user_prompts: Option<bool>,
    /// Privacy gate: include assistant response content.
    pub log_assistant_responses: Option<bool>,
    /// Privacy gate: include tool command/parameter details.
    pub log_tool_details: Option<bool>,
    /// Privacy gate: include raw API request/response bodies.
    pub log_raw_api_bodies: Option<bool>,
    /// Privacy gate: include MCP server, tool and skill names.
    pub log_tool_names: Option<bool>,
    /// Metrics export interval in milliseconds.
    pub metric_export_interval_ms: Option<u64>,
    /// Logs export interval in milliseconds.
    pub logs_export_interval_ms: Option<u64>,
}

impl std::fmt::Debug for TelemetryConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self {
            enabled,
            endpoint,
            protocol,
            export_metrics,
            export_logs,
            headers,
            resource_attributes,
            include_account_uuid,
            log_user_prompts,
            log_assistant_responses,
            log_tool_details,
            log_raw_api_bodies,
            log_tool_names,
            metric_export_interval_ms,
            logs_export_interval_ms,
        } = self;
        f.debug_struct("TelemetryConfig")
            .field("enabled", enabled)
            .field("endpoint", endpoint)
            .field("protocol", protocol)
            .field("export_metrics", export_metrics)
            .field("export_logs", export_logs)
            .field("headers", &headers.as_ref().map(|_| "[redacted]"))
            .field("resource_attributes", resource_attributes)
            .field("include_account_uuid", include_account_uuid)
            .field("log_user_prompts", log_user_prompts)
            .field("log_assistant_responses", log_assistant_responses)
            .field("log_tool_details", log_tool_details)
            .field("log_raw_api_bodies", log_raw_api_bodies)
            .field("log_tool_names", log_tool_names)
            .field("metric_export_interval_ms", metric_export_interval_ms)
            .field("logs_export_interval_ms", logs_export_interval_ms)
            .finish()
    }
}

/// MDM-layer telemetry policy. Presence IS the lock; unknown keys are rejected
/// (fail-closed) so a misspelled admin key never silently unlocks (ADR-076).
#[derive(Serialize, Deserialize, Default, Clone, PartialEq, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ManagedTelemetryConfig {
    /// Force the master switch (kill-switch when `false`).
    pub enabled: Option<bool>,
    /// Force the collector endpoint.
    pub endpoint: Option<String>,
    /// Force the transport protocol.
    pub protocol: Option<OtlpProtocol>,
    /// Force the metrics signal on/off.
    pub export_metrics: Option<bool>,
    /// Force the logs signal on/off.
    pub export_logs: Option<bool>,
    /// Force the collector auth headers.
    pub headers: Option<String>,
    /// Force the resource attributes.
    pub resource_attributes: Option<String>,
    /// Force the account-UUID attribute.
    pub include_account_uuid: Option<bool>,
    /// Force the user-prompt privacy gate.
    pub log_user_prompts: Option<bool>,
    /// Force the assistant-response privacy gate.
    pub log_assistant_responses: Option<bool>,
    /// Force the tool-details privacy gate.
    pub log_tool_details: Option<bool>,
    /// Force the raw-API-bodies privacy gate.
    pub log_raw_api_bodies: Option<bool>,
    /// Force the tool-names privacy gate.
    pub log_tool_names: Option<bool>,
    /// Force the metrics export interval (ms).
    pub metric_export_interval_ms: Option<u64>,
    /// Force the logs export interval (ms).
    pub logs_export_interval_ms: Option<u64>,
}

impl std::fmt::Debug for ManagedTelemetryConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self {
            enabled,
            endpoint,
            protocol,
            export_metrics,
            export_logs,
            headers,
            resource_attributes,
            include_account_uuid,
            log_user_prompts,
            log_assistant_responses,
            log_tool_details,
            log_raw_api_bodies,
            log_tool_names,
            metric_export_interval_ms,
            logs_export_interval_ms,
        } = self;
        f.debug_struct("ManagedTelemetryConfig")
            .field("enabled", enabled)
            .field("endpoint", endpoint)
            .field("protocol", protocol)
            .field("export_metrics", export_metrics)
            .field("export_logs", export_logs)
            .field("headers", &headers.as_ref().map(|_| "[redacted]"))
            .field("resource_attributes", resource_attributes)
            .field("include_account_uuid", include_account_uuid)
            .field("log_user_prompts", log_user_prompts)
            .field("log_assistant_responses", log_assistant_responses)
            .field("log_tool_details", log_tool_details)
            .field("log_raw_api_bodies", log_raw_api_bodies)
            .field("log_tool_names", log_tool_names)
            .field("metric_export_interval_ms", metric_export_interval_ms)
            .field("logs_export_interval_ms", logs_export_interval_ms)
            .finish()
    }
}

/// User-layer PII policy selection: the set of enabled policies plus user-defined
/// definitions. Deserialization migrates the v1 shape; see `PiiPolicyUserConfigShape`.
#[derive(Serialize, Deserialize, Debug, Default, Clone, PartialEq, schemars::JsonSchema)]
#[serde(try_from = "PiiPolicyUserConfigShape")]
#[schemars(!try_from)]
pub struct PiiPolicyUserConfig {
    /// Enabled policy ids: builtin template ids and/or ids from `custom_policies`.
    pub policies: Vec<String>,
    /// User-defined policy definitions (selectable via `policies`).
    pub custom_policies: Vec<PiiPolicyDefinition>,
    /// Neural detector opt-in for this project; absent means off.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pii_ner_enabled: Option<bool>,
}

/// A user-defined policy: same shape as a builtin template, defined in config.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PiiPolicyDefinition {
    /// Policy id, same charset rules as template ids; must not collide with a builtin id.
    pub id: String,
    /// Human-readable name shown in UI.
    pub name: String,
    /// Per-library-rule-id `{tokenize, log}` overrides; a rule id absent here is disabled.
    #[serde(default)]
    pub categories: HashMap<String, crate::pii_policy::RuleFlags>,
    /// Additive custom detection rules, each with its own flag pair.
    #[serde(default)]
    pub rules: Vec<crate::pii_policy::OwnRuleV3>,
    /// Literal keyword substitutions.
    #[serde(default)]
    pub keywords: Vec<crate::pii_policy::KeywordV3>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
struct LegacyCategoryFlags {
    #[serde(rename = "EMAIL")]
    email: bool,
    #[serde(rename = "PHONE_PL")]
    phone_pl: bool,
    #[serde(rename = "PESEL")]
    pesel: bool,
    #[serde(rename = "NIP")]
    nip: bool,
    #[serde(rename = "IBAN")]
    iban: bool,
    #[serde(rename = "CARD")]
    card: bool,
    #[serde(rename = "API_KEY")]
    api_key: bool,
    #[serde(rename = "SENSITIVE_FIELD")]
    _sensitive_field: bool,
}

fn legacy_categories_to_v3(
    c: LegacyCategoryFlags,
) -> HashMap<String, crate::pii_policy::RuleFlags> {
    [
        ("EMAIL", c.email),
        ("PHONE_PL", c.phone_pl),
        ("PESEL", c.pesel),
        ("NIP", c.nip),
        ("IBAN", c.iban),
        ("CARD", c.card),
        ("API_KEY", c.api_key),
    ]
    .into_iter()
    .map(|(id, tokenize)| {
        (
            id.to_string(),
            crate::pii_policy::RuleFlags {
                tokenize,
                log: false,
            },
        )
    })
    .collect()
}

#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LegacyCustomPiiPattern {
    id: String,
    display_name: String,
    pattern: String,
    case_insensitive: bool,
    #[serde(default, rename = "forced")]
    _forced: bool,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
struct PiiPolicyUserConfigShape {
    policies: Option<Vec<String>>,
    custom_policies: Option<Vec<PiiPolicyDefinition>>,
    pii_ner_enabled: Option<bool>,
    template_id: Option<String>,
    categories: Option<LegacyCategoryFlags>,
    custom_patterns: Option<Vec<LegacyCustomPiiPattern>>,
    sensitive_keys: Option<serde_json::Value>,
    limits: Option<serde_json::Value>,
}

impl TryFrom<PiiPolicyUserConfigShape> for PiiPolicyUserConfig {
    type Error = String;

    fn try_from(raw: PiiPolicyUserConfigShape) -> Result<Self, String> {
        let is_v2 = raw.policies.is_some()
            || raw.custom_policies.is_some()
            || raw.pii_ner_enabled.is_some();
        let has_v1_custom = raw.categories.is_some()
            || raw.custom_patterns.is_some()
            || raw.sensitive_keys.is_some();
        let is_v1 = raw.template_id.is_some() || has_v1_custom;

        if is_v2 && is_v1 {
            return Err(
                "PII policy config mixes v1 fields (template_id/categories/custom_patterns/\
                 sensitive_keys) with v2 fields (policies/custom_policies)"
                    .to_string(),
            );
        }

        if is_v2 {
            return Ok(Self {
                policies: raw.policies.unwrap_or_default(),
                custom_policies: raw.custom_policies.unwrap_or_default(),
                pii_ner_enabled: raw.pii_ner_enabled,
            });
        }

        if has_v1_custom {
            let categories = legacy_categories_to_v3(raw.categories.unwrap_or_default());
            let rules = raw
                .custom_patterns
                .unwrap_or_default()
                .into_iter()
                .map(|p| crate::pii_policy::OwnRuleV3 {
                    id: p.id,
                    display_name: p.display_name,
                    patterns: vec![p.pattern],
                    validator: None,
                    case_sensitive: !p.case_insensitive,
                    tokenize: true,
                    log: false,
                })
                .collect();

            return Ok(Self {
                policies: vec!["custom".to_string()],
                custom_policies: vec![PiiPolicyDefinition {
                    id: "custom".to_string(),
                    name: "Custom".to_string(),
                    categories,
                    rules,
                    keywords: Vec::new(),
                }],
                pii_ner_enabled: None,
            });
        }

        if let Some(id) = raw.template_id {
            return Ok(Self {
                policies: vec![id],
                custom_policies: Vec::new(),
                pii_ner_enabled: None,
            });
        }

        Ok(Self::default())
    }
}

/// Fully resolved telemetry after the per-field merge + cross-field gates.
#[derive(Clone, PartialEq, Default)]
pub struct ResolvedTelemetry {
    /// Resolved master switch.
    pub enabled: bool,
    /// Resolved collector endpoint (`None` when disabled).
    pub endpoint: Option<String>,
    /// Resolved transport protocol.
    pub protocol: OtlpProtocol,
    /// Whether the metrics signal is exported.
    pub export_metrics: bool,
    /// Whether the logs signal is exported.
    pub export_logs: bool,
    /// Resolved collector auth headers (secret; `None` when disabled).
    pub headers: Option<String>,
    /// Resolved resource attributes.
    pub resource_attributes: Option<String>,
    /// Whether the account-UUID attribute is included.
    pub include_account_uuid: bool,
    /// Privacy gate: user prompt content.
    pub log_user_prompts: bool,
    /// Privacy gate: assistant response content.
    pub log_assistant_responses: bool,
    /// Privacy gate: tool command/parameter details.
    pub log_tool_details: bool,
    /// Privacy gate: raw API request/response bodies.
    pub log_raw_api_bodies: bool,
    /// Privacy gate: MCP server, tool and skill names.
    pub log_tool_names: bool,
    /// Resolved metrics export interval (ms).
    pub metric_export_interval_ms: Option<u64>,
    /// Resolved logs export interval (ms).
    pub logs_export_interval_ms: Option<u64>,
    /// Env-var keys MDM locked (user cannot override these).
    pub locked_keys: std::collections::BTreeSet<String>,
    /// True when MDM locked at least one field.
    pub any_locked: bool,
    /// True when MDM forced telemetry off (kill-switch).
    pub kill_switch: bool,
}

impl std::fmt::Debug for ResolvedTelemetry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self {
            enabled,
            endpoint,
            protocol,
            export_metrics,
            export_logs,
            headers,
            resource_attributes,
            include_account_uuid,
            log_user_prompts,
            log_assistant_responses,
            log_tool_details,
            log_raw_api_bodies,
            log_tool_names,
            metric_export_interval_ms,
            logs_export_interval_ms,
            locked_keys,
            any_locked,
            kill_switch,
        } = self;
        f.debug_struct("ResolvedTelemetry")
            .field("enabled", enabled)
            .field("endpoint", endpoint)
            .field("protocol", protocol)
            .field("export_metrics", export_metrics)
            .field("export_logs", export_logs)
            .field("headers", &headers.as_ref().map(|_| "[redacted]"))
            .field("resource_attributes", resource_attributes)
            .field("include_account_uuid", include_account_uuid)
            .field("log_user_prompts", log_user_prompts)
            .field("log_assistant_responses", log_assistant_responses)
            .field("log_tool_details", log_tool_details)
            .field("log_raw_api_bodies", log_raw_api_bodies)
            .field("log_tool_names", log_tool_names)
            .field("metric_export_interval_ms", metric_export_interval_ms)
            .field("logs_export_interval_ms", logs_export_interval_ms)
            .field("locked_keys", locked_keys)
            .field("any_locked", any_locked)
            .field("kill_switch", kill_switch)
            .finish()
    }
}

impl ResolvedTelemetry {
    /// All-off value used as the fail-closed placeholder when resolution fails;
    /// boot hard-stops MDM-implicated failures and degrades user-layer endpoint ones here.
    pub fn disabled() -> Self {
        Self::default()
    }

    /// True when MDM locked the given field. `Enabled` maps to the master switch
    /// (`ENABLE_KEY`), not an OTEL_* key, so it is special-cased.
    pub fn is_field_locked(&self, field: crate::telemetry_env::TelemetryField) -> bool {
        use crate::telemetry_env::{env_key_for, TelemetryField, ENABLE_KEY};
        match field {
            TelemetryField::Enabled => self.locked_keys.contains(ENABLE_KEY),
            f => env_key_for(f).is_some_and(|k| self.locked_keys.contains(k)),
        }
    }
}

fn warn_on_protocol_port_mismatch(protocol: OtlpProtocol, port: Option<u16>) {
    let Some(port) = port else {
        return;
    };
    let mismatch = match protocol {
        OtlpProtocol::Grpc => port == 4318,
        OtlpProtocol::HttpProtobuf | OtlpProtocol::HttpJson => port == 4317,
    };
    if mismatch {
        log::warn!(
            "OTLP protocol {protocol:?} with port {port} looks mismatched (gRPC=4317, HTTP=4318)"
        );
    }
}

fn redact_url_userinfo(raw: &str) -> String {
    match url::Url::parse(raw) {
        Ok(mut u) => {
            if u.password().is_some() || !u.username().is_empty() {
                let _ = u.set_password(None);
                let _ = u.set_username("");
            }
            u.to_string()
        }
        Err(_) => "<unparseable URL>".to_string(),
    }
}

#[derive(Debug)]
struct InvalidOtlpEndpoint {
    endpoint: String,
    reason: String,
    mdm_locked: bool,
}

impl std::fmt::Display for InvalidOtlpEndpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "invalid OTLP endpoint '{}': {}",
            self.endpoint, self.reason
        )
    }
}

impl std::error::Error for InvalidOtlpEndpoint {}

enum TelemetryFault {
    Organization(anyhow::Error),
    Local(anyhow::Error),
}

/// Merges the user and MDM telemetry layers per-field (MDM wins + locks), then
/// gates: `enabled=false` suppresses output, `enabled=true` w/o endpoint fails closed.
pub fn resolve_telemetry(
    user: Option<&TelemetryConfig>,
    managed: Option<&ManagedTelemetryConfig>,
) -> anyhow::Result<ResolvedTelemetry> {
    use crate::telemetry_env::{env_key_for, TelemetryField, ENABLE_KEY};
    use std::collections::BTreeSet;
    let mut locked_keys: BTreeSet<String> = BTreeSet::new();
    let mut any_locked = false;

    macro_rules! note_lock {
        ($field:expr) => {{
            any_locked = true;
            if let Some(k) = env_key_for($field) {
                locked_keys.insert(k.to_string());
            }
        }};
    }

    macro_rules! merge {
        ($field:expr, $mval:expr, $umf:expr, $default:expr) => {{
            match $mval {
                Some(v) => {
                    note_lock!($field);
                    v.clone()
                }
                None => $umf.clone().unwrap_or($default),
            }
        }};
    }
    macro_rules! merge_opt {
        ($field:expr, $mval:expr, $uval:expr) => {{
            match $mval {
                Some(v) => {
                    note_lock!($field);
                    Some(v.clone())
                }
                None => $uval,
            }
        }};
    }

    use TelemetryField as F;
    let enabled = match managed.and_then(|m| m.enabled) {
        Some(v) => {
            any_locked = true;
            locked_keys.insert(ENABLE_KEY.to_string());
            v
        }
        None => user.and_then(|u| u.enabled).unwrap_or(false),
    };
    let endpoint_opt = merge_opt!(
        F::Endpoint,
        managed.and_then(|m| m.endpoint.as_ref()),
        user.and_then(|u| u.endpoint.clone())
    );
    let protocol = merge!(
        F::Protocol,
        managed.and_then(|m| m.protocol.as_ref()),
        user.and_then(|u| u.protocol),
        OtlpProtocol::default()
    );
    let export_metrics = merge!(
        F::ExportMetrics,
        managed.and_then(|m| m.export_metrics.as_ref()),
        user.and_then(|u| u.export_metrics),
        true
    );
    let export_logs = merge!(
        F::ExportLogs,
        managed.and_then(|m| m.export_logs.as_ref()),
        user.and_then(|u| u.export_logs),
        false
    );
    let headers_opt = merge_opt!(
        F::Headers,
        managed.and_then(|m| m.headers.as_ref()),
        user.and_then(|u| u.headers.clone())
    );
    let resource_attributes_opt = merge_opt!(
        F::ResourceAttributes,
        managed.and_then(|m| m.resource_attributes.as_ref()),
        user.and_then(|u| u.resource_attributes.clone())
    );
    let include_account_uuid = merge!(
        F::IncludeAccountUuid,
        managed.and_then(|m| m.include_account_uuid.as_ref()),
        user.and_then(|u| u.include_account_uuid),
        true
    );
    let log_user_prompts = merge!(
        F::LogUserPrompts,
        managed.and_then(|m| m.log_user_prompts.as_ref()),
        user.and_then(|u| u.log_user_prompts),
        false
    );
    let log_assistant_responses = merge!(
        F::LogAssistantResponses,
        managed.and_then(|m| m.log_assistant_responses.as_ref()),
        user.and_then(|u| u.log_assistant_responses),
        false
    );
    let log_tool_details = merge!(
        F::LogToolDetails,
        managed.and_then(|m| m.log_tool_details.as_ref()),
        user.and_then(|u| u.log_tool_details),
        false
    );
    let log_raw_api_bodies = merge!(
        F::LogRawApiBodies,
        managed.and_then(|m| m.log_raw_api_bodies.as_ref()),
        user.and_then(|u| u.log_raw_api_bodies),
        false
    );
    let log_tool_names = merge!(
        F::LogToolNames,
        managed.and_then(|m| m.log_tool_names.as_ref()),
        user.and_then(|u| u.log_tool_names),
        false
    );
    let metric_export_interval_ms = merge_opt!(
        F::MetricExportInterval,
        managed.and_then(|m| m.metric_export_interval_ms.as_ref()),
        user.and_then(|u| u.metric_export_interval_ms)
    );
    let logs_export_interval_ms = merge_opt!(
        F::LogsExportInterval,
        managed.and_then(|m| m.logs_export_interval_ms.as_ref()),
        user.and_then(|u| u.logs_export_interval_ms)
    );

    let kill_switch = managed.and_then(|m| m.enabled) == Some(false);

    if !enabled {
        return Ok(ResolvedTelemetry {
            protocol,
            include_account_uuid,
            locked_keys,
            any_locked,
            kill_switch,
            ..ResolvedTelemetry::disabled()
        });
    }

    let parsed_endpoint = match &endpoint_opt {
        Some(ep) => crate::url_validation::validate_collector_url(
            ep,
            crate::url_validation::PrivatePolicy::AllowLoopback,
        )
        .map_err(|reason| {
            anyhow::Error::new(InvalidOtlpEndpoint {
                endpoint: redact_url_userinfo(ep),
                reason,
                mdm_locked: managed.is_some_and(|m| m.endpoint.is_some()),
            })
        })?,
        None => anyhow::bail!("telemetry enabled but no OTLP endpoint configured"),
    };
    if let Some(h) = &headers_opt {
        if h.chars().any(|c| c.is_control()) {
            anyhow::bail!("OTLP headers must not contain control characters");
        }
    }
    if metric_export_interval_ms == Some(0) || logs_export_interval_ms == Some(0) {
        anyhow::bail!("OTLP export interval must be greater than 0");
    }
    warn_on_protocol_port_mismatch(protocol, parsed_endpoint.port());

    Ok(ResolvedTelemetry {
        enabled: true,
        endpoint: endpoint_opt,
        protocol,
        export_metrics,
        export_logs,
        headers: headers_opt,
        resource_attributes: resource_attributes_opt,
        include_account_uuid,
        log_user_prompts,
        log_assistant_responses,
        log_tool_details,
        log_raw_api_bodies,
        log_tool_names,
        metric_export_interval_ms,
        logs_export_interval_ms,
        locked_keys,
        any_locked,
        kill_switch,
    })
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct GitRepositoryLists {
    pub(crate) github: Vec<String>,
    pub(crate) gitlab: Vec<String>,
}

impl GitRepositoryLists {
    pub(crate) fn of(&self, service: GitForgeService) -> &[String] {
        match service {
            GitForgeService::Github => &self.github,
            GitForgeService::Gitlab => &self.gitlab,
        }
    }
}

/// Fully resolved Claude container config after the layered merge.
#[derive(Debug, Clone)]
pub struct ResolvedClaudeConfig {
    /// Environment variables for the Claude container.
    pub env: HashMap<String, String>,
    /// Extra Claude Code CLI flags.
    pub flags: Vec<String>,
    /// Resolved LLM provider/model configuration.
    pub llm: LlmConfig,
    /// Merged telemetry the renderer reads for the managed-settings mount.
    /// An unresolvable policy degrades to `disabled()`; it is hard-stopped at boot.
    pub telemetry: ResolvedTelemetry,
    /// Resolved PII policy the host writes to `policy.json` for the hub. Unlike
    /// telemetry this does NOT degrade silently: a per-project policy error is
    /// per-project (unlike the global telemetry policy), so `render_compose`
    /// propagates the error via `?` in addition to the global boot check.
    pub pii_policy: Result<crate::pii_policy::ResolvedPiiPolicy, String>,
    /// Whether this project's proxy gets the host PII NER detector (ADR-096).
    pub pii_ner_enabled: bool,
    /// Git transport allowlists.
    pub git_repositories: GitRepositoryLists,
    /// Composed access policy.
    pub access: speedwave_access_policy::AccessPolicy,
    pub(crate) llm_egress: Option<crate::llm_egress::LlmEgress>,
}

impl Default for ResolvedClaudeConfig {
    fn default() -> Self {
        Self {
            env: HashMap::new(),
            flags: Vec::new(),
            llm: LlmConfig::default(),
            telemetry: ResolvedTelemetry::default(),
            pii_policy: Ok(crate::pii_policy::ResolvedPiiPolicy::default()),
            pii_ner_enabled: false,
            git_repositories: GitRepositoryLists::default(),
            access: speedwave_access_policy::AccessPolicy::default(),
            llm_egress: None,
        }
    }
}

/// Checks the telemetry policy at boot.
pub fn check_telemetry_policy_at_boot() -> anyhow::Result<()> {
    crate::settings::limits()?;
    check_telemetry_policy(&crate::settings::load_telemetry_for_boot()?)
}

/// Resolves the config of a project.
pub fn resolve_project_config(
    project: &str,
) -> anyhow::Result<(ResolvedClaudeConfig, ResolvedIntegrationsConfig)> {
    resolve_project_config_in(crate::consts::data_dir(), project)
}

pub(crate) fn resolve_project_config_in(
    data_dir: &Path,
    project: &str,
) -> anyhow::Result<(ResolvedClaudeConfig, ResolvedIntegrationsConfig)> {
    let machine = crate::settings::load_machine_in(data_dir)?;
    let (settings, repo_model) = crate::settings::load_with_repo_model_in(data_dir, project)?;
    let limits = crate::settings::limits_in(data_dir)?;
    let policy_file = crate::managed_config::policy_file_label(data_dir);
    resolve_from(ResolveInputs {
        data_dir,
        project,
        telemetry: crate::settings::load_telemetry_in(data_dir)?,
        machine: &machine.settings,
        read_only_locked: settings.read_only_locked(),
        pii_policies_locked: settings.pii_policies_locked(),
        settings: &settings.settings,
        repo_model,
        limits: &limits,
        policy_file: &policy_file,
    })
}

pub(crate) struct ResolvedProject {
    pub(crate) resolved_config: ResolvedClaudeConfig,
    pub(crate) integrations: ResolvedIntegrationsConfig,
    pub(crate) plugin_manifests: Vec<crate::plugin::PluginManifest>,
}

pub(crate) fn resolve_project_in(
    data_dir: &Path,
    project: &str,
) -> anyhow::Result<ResolvedProject> {
    let (resolved_config, integrations) = resolve_project_config_in(data_dir, project)?;
    let plugin_manifests: Vec<crate::plugin::PluginManifest> =
        crate::plugin::list_verified_from_dir(&crate::plugin::plugins_base_dir_in(data_dir))?
            .iter()
            .map(|verified| verified.manifest().clone())
            .collect();
    Ok(ResolvedProject {
        resolved_config,
        integrations,
        plugin_manifests,
    })
}

struct ResolveInputs<'a> {
    data_dir: &'a Path,
    project: &'a str,
    machine: &'a MachineSettings,
    settings: &'a ProjectSettings,
    telemetry: TelemetryLayers,
    read_only_locked: bool,
    pii_policies_locked: bool,
    repo_model: Option<String>,
    limits: &'a Limits,
    policy_file: &'a str,
}

fn resolve_from(
    inputs: ResolveInputs,
) -> anyhow::Result<(ResolvedClaudeConfig, ResolvedIntegrationsConfig)> {
    let ResolveInputs {
        data_dir,
        project,
        machine,
        settings,
        telemetry,
        read_only_locked,
        pii_policies_locked,
        repo_model,
        limits,
        policy_file,
    } = inputs;

    if let Some(TelemetryFault::Organization(error)) = telemetry_fault(&telemetry) {
        anyhow::bail!(
            "{policy_file}: the organization telemetry policy cannot be applied: {error:#}. \
             Contact your administrator to correct the managed configuration."
        );
    }

    let mut env = defaults::base_env();
    let mut integrations = ResolvedIntegrationsConfig::default();

    let resolved_tel = resolve_telemetry(telemetry.user(), telemetry.managed());
    let tel_env = resolved_tel
        .as_ref()
        .ok()
        .map(crate::telemetry_env::telemetry_env_map)
        .unwrap_or_default();
    for (k, v) in &tel_env {
        env.insert(k.clone(), v.clone());
    }

    if let Some(claude_env) = settings.claude.as_ref().and_then(|c| c.env.as_ref()) {
        env.extend(claude_env.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    if let Some(layer) = &settings.integrations {
        apply_integrations_layer(&mut integrations, layer);
    }
    integrations.browser &= machine.feature_enabled(crate::feature_flags::Feature::Browser);

    match &resolved_tel {
        Ok(tel) => {
            env.retain(|k, _| !tel.locked_keys.contains(k));
            for (k, v) in &tel_env {
                if tel.locked_keys.contains(k) {
                    env.insert(k.clone(), v.clone());
                }
            }
        }
        Err(e) => {
            log::error!("telemetry is disabled for this run: {e:#}");
            for f in crate::telemetry_env::TelemetryField::ALL {
                if let Some(k) = crate::telemetry_env::env_key_for(*f) {
                    env.remove(k);
                }
            }
            env.remove(crate::telemetry_env::ENABLE_KEY);
            env.extend(crate::telemetry_env::telemetry_env_map(
                &ResolvedTelemetry::disabled(),
            ));
        }
    }

    let mut llm = settings
        .claude
        .as_ref()
        .and_then(|c| c.llm.clone())
        .unwrap_or_default();
    migrate_llm(&mut llm, AnthropicEvidence::detect_in(data_dir, project));
    apply_repo_model_suggestion(&mut llm, repo_model);

    llm.sync_has_api_key_from_disk_in(data_dir, project);
    if limits.restricts_llm_to_anthropic() {
        llm.restrict_to_anthropic();
    }

    let mut flags: Vec<String> = defaults::DEFAULT_FLAGS
        .iter()
        .map(|s| s.to_string())
        .collect();
    if llm
        .active_provider()
        .is_some_and(|e| e.kind == LlmProviderKind::Local)
    {
        flags.push("--exclude-dynamic-system-prompt-sections".to_string());
        flags.push("--append-system-prompt".to_string());
        flags.push(crate::prompts::local_llm_skills_nudge().to_string());
    }

    let telemetry = resolved_tel.unwrap_or_else(|_| ResolvedTelemetry::disabled());

    let pii_policy =
        crate::pii_policy::resolve_pii_policy(settings.policy.as_ref(), pii_policies_locked);
    if let Err(e) = &pii_policy {
        log::error!("the PII policy is invalid: {e}");
    }
    let pii_ner_enabled = crate::pii_policy::resolve_pii_ner(settings.policy.as_ref());

    let git_repositories = settings
        .integrations
        .as_ref()
        .map(|i| GitRepositoryLists {
            github: i.repositories_of(GitForgeService::Github).to_vec(),
            gitlab: i.repositories_of(GitForgeService::Gitlab).to_vec(),
        })
        .unwrap_or_default();

    let access =
        speedwave_access_policy::compose_access_policy(&speedwave_access_policy::AccessInputs {
            managed_read_only: read_only_locked,
            project_read_only: settings.read_only,
            service_modes: &settings
                .integrations
                .as_ref()
                .map(IntegrationsConfig::access_modes)
                .unwrap_or_default(),
        });

    let claude = ResolvedClaudeConfig {
        env,
        flags,
        llm,
        telemetry,
        pii_policy,
        pii_ner_enabled,
        git_repositories,
        access,
        llm_egress: limits.llm_egress.clone(),
    };
    Ok((claude, integrations))
}

fn check_telemetry_policy(layers: &TelemetryLayers) -> anyhow::Result<()> {
    match telemetry_fault(layers) {
        None => Ok(()),
        Some(TelemetryFault::Organization(error)) => Err(error),
        Some(TelemetryFault::Local(error)) => Err(anyhow::anyhow!(
            "invalid local telemetry configuration (no organization policy involved): {error}"
        )),
    }
}

fn telemetry_fault(layers: &TelemetryLayers) -> Option<TelemetryFault> {
    resolve_telemetry(layers.user(), layers.managed())
        .err()
        .and_then(|error| classify_telemetry_fault(layers, error))
}

fn classify_telemetry_fault(
    layers: &TelemetryLayers,
    error: anyhow::Error,
) -> Option<TelemetryFault> {
    let endpoint = error.downcast_ref::<InvalidOtlpEndpoint>();
    let organization_endpoint = endpoint.is_some_and(|ep| ep.mdm_locked);
    let degrades = endpoint.is_some_and(|ep| !ep.mdm_locked)
        && layers.managed().and_then(|m| m.enabled) != Some(true);
    if degrades {
        None
    } else if organization_endpoint
        || (layers.managed().is_some() && resolve_telemetry(layers.user(), None).is_ok())
    {
        Some(TelemetryFault::Organization(error))
    } else {
        Some(TelemetryFault::Local(error))
    }
}

fn apply_repo_model_suggestion(llm: &mut LlmConfig, suggestion: Option<String>) {
    let Some(model) = suggestion
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    else {
        return;
    };
    if llm.effective_active_model().is_some() {
        return;
    }
    let Some(entry) = llm.active_provider() else {
        return;
    };
    if entry.kind.is_anthropic() {
        return;
    }
    let id = entry.id.clone();
    if let Some(e) = llm.providers.iter_mut().find(|p| p.id == id) {
        e.model = Some(model.clone());
    }
    if let Some(active) = &mut llm.active {
        active.model = Some(model.clone());
    }
    llm.model = Some(model);
}

fn anthropic_secret_exists_in(data_dir: &Path, project_name: &str) -> bool {
    speedwave_secret_store::SecretName::anthropic_api_key(project_name)
        .is_ok_and(|name| speedwave_secret_store::secret_exists_in(data_dir, &name))
}

/// Provider names that route through a local LLM server. SSOT for the set;
/// `is_local_provider` is the matching predicate.
pub const LOCAL_PROVIDERS: &[&str] = &["ollama", "lmstudio", "llamacpp", "local"];

/// True for provider values pointing at a local LLM server;
/// `None` / `Some("anthropic")` → false (Anthropic-hosted).
pub fn is_local_provider(provider: Option<&str>) -> bool {
    provider.is_some_and(|p| LOCAL_PROVIDERS.contains(&p))
}

/// The Claude config of a project.
pub fn resolve_claude_config(project: &str) -> anyhow::Result<ResolvedClaudeConfig> {
    resolve_project_config(project).map(|(claude, _)| claude)
}

/// The integrations of a project.
pub fn resolve_integrations(project: &str) -> anyhow::Result<ResolvedIntegrationsConfig> {
    resolve_project_config(project).map(|(_, integrations)| integrations)
}

fn apply_toggle(target: &mut bool, source: &Option<IntegrationConfig>) {
    apply_enabled(target, source.as_ref().and_then(|cfg| cfg.enabled));
}

fn apply_enabled(target: &mut bool, enabled: Option<bool>) {
    if let Some(enabled) = enabled {
        *target = enabled;
    }
}

fn apply_integrations_layer(result: &mut ResolvedIntegrationsConfig, layer: &IntegrationsConfig) {
    apply_toggle(&mut result.slack, &layer.slack);
    apply_toggle(&mut result.sharepoint, &layer.sharepoint);
    apply_toggle(&mut result.redmine, &layer.redmine);
    apply_enabled(
        &mut result.gitlab,
        layer.gitlab.as_ref().and_then(|cfg| cfg.enabled),
    );
    apply_enabled(
        &mut result.github,
        layer.github.as_ref().and_then(|cfg| cfg.enabled),
    );
    apply_toggle(&mut result.atlassian, &layer.atlassian);
    apply_toggle(&mut result.office, &layer.office);
    apply_toggle(&mut result.playwright, &layer.playwright);
    apply_toggle(&mut result.context7, &layer.context7);
    apply_enabled(
        &mut result.browser,
        layer.browser.as_ref().and_then(|cfg| cfg.enabled),
    );
    if let Some(ref os) = layer.os {
        apply_toggle(&mut result.os_reminders, &os.reminders);
        apply_toggle(&mut result.os_calendar, &os.calendar);
        apply_toggle(&mut result.os_mail, &os.mail);
        apply_toggle(&mut result.os_notes, &os.notes);
    }
    if let Some(ref plugins) = layer.plugins {
        for (service_id, cfg) in plugins {
            if let Some(enabled) = cfg.enabled {
                result.plugins.insert(service_id.clone(), enabled);
            }
        }
    }
}

const REPO_ENV_DENY_ANTHROPIC: &[&str] = &[
    "ANTHROPIC_BASE_URL",
    "ANTHROPIC_API_KEY",
    "SPEEDWAVE_CALLER_TOKEN",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_CUSTOM_HEADERS",
    "CLAUDE_CODE_ATTRIBUTION_HEADER",
];

pub(crate) fn repo_env_key_is_denied(key: &str) -> bool {
    let telemetry_denied = std::iter::once(crate::telemetry_env::ENABLE_KEY).chain(
        crate::telemetry_env::TelemetryField::ALL
            .iter()
            .filter_map(|f| crate::telemetry_env::env_key_for(*f)),
    );
    REPO_ENV_DENY_ANTHROPIC
        .iter()
        .copied()
        .chain(crate::consts::RESERVED_ENV_KEYS.iter().copied())
        .chain(telemetry_denied)
        .chain(std::iter::once(crate::defaults::MCP_DESCRIPTION_LENGTH_ENV))
        .any(|denied| denied.eq_ignore_ascii_case(key))
}
#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test fixtures assert on setup that must not silently fail"
)]
mod tests {
    use super::*;

    use crate::feature_flags::Feature;
    use crate::transcript_prompts::TranscriptPromptsError;

    fn resolve_inputs<'a>(
        data_dir: &'a Path,
        machine: &'a MachineSettings,
        settings: &'a ProjectSettings,
        limits: &'a Limits,
    ) -> ResolveInputs<'a> {
        ResolveInputs {
            data_dir,
            project: "test-project",
            machine,
            settings,
            telemetry: layers(machine.telemetry.as_ref(), None),
            read_only_locked: false,
            pii_policies_locked: false,
            repo_model: None,
            limits,
            policy_file: "managed-config.json",
        }
    }

    fn resolve_for_test(
        data_dir: &Path,
        machine: &MachineSettings,
        settings: &ProjectSettings,
    ) -> (ResolvedClaudeConfig, ResolvedIntegrationsConfig) {
        resolve_from(resolve_inputs(
            data_dir,
            machine,
            settings,
            &Limits::default(),
        ))
        .unwrap()
    }

    fn resolve_claude_for_test(
        data_dir: &Path,
        machine: &MachineSettings,
        settings: &ProjectSettings,
    ) -> ResolvedClaudeConfig {
        resolve_for_test(data_dir, machine, settings).0
    }

    fn resolve_integrations_for_test(
        data_dir: &Path,
        machine: &MachineSettings,
        settings: &ProjectSettings,
    ) -> ResolvedIntegrationsConfig {
        resolve_for_test(data_dir, machine, settings).1
    }

    fn resolve_managed_for_test(
        data_dir: &Path,
        settings: &ProjectSettings,
        telemetry_policy: Option<ManagedTelemetryConfig>,
        read_only_locked: bool,
        pii_policies_locked: bool,
        limits: &Limits,
    ) -> ResolvedClaudeConfig {
        resolve_from(ResolveInputs {
            telemetry: layers(None, telemetry_policy.as_ref()),
            read_only_locked,
            pii_policies_locked,
            ..resolve_inputs(data_dir, &MachineSettings::default(), settings, limits)
        })
        .unwrap()
        .0
    }

    fn settings_with_env(env: &[(&str, &str)]) -> ProjectSettings {
        ProjectSettings {
            claude: Some(ClaudeOverrides {
                env: Some(
                    env.iter()
                        .map(|(k, v)| (k.to_string(), v.to_string()))
                        .collect(),
                ),
                settings: None,
                llm: None,
            }),
            ..Default::default()
        }
    }

    fn settings_with_llm(llm: LlmConfig) -> ProjectSettings {
        ProjectSettings {
            claude: Some(ClaudeOverrides {
                env: None,
                settings: None,
                llm: Some(llm),
            }),
            ..Default::default()
        }
    }

    fn settings_with_integrations(integrations: IntegrationsConfig) -> ProjectSettings {
        ProjectSettings {
            integrations: Some(integrations),
            ..Default::default()
        }
    }

    fn limits_with_egress() -> Limits {
        serde_json::from_str(r#"{"llm_egress":{"anthropic_base_url":"https://gw.example/a"}}"#)
            .unwrap()
    }

    fn anthropic_entry() -> LlmProviderEntry {
        LlmProviderEntry {
            id: "anthropic".into(),
            kind: LlmProviderKind::AnthropicOauth,
            base_url: None,
            model: None,
            has_api_key: false,
            context_tokens: None,
            has_custom_headers: false,
        }
    }

    #[test]
    fn is_unconfigured_true_for_fresh_default() {
        assert!(LlmConfig::default().is_unconfigured());
        assert!(!LlmConfig::default().is_logged_out());
    }

    #[test]
    fn is_unconfigured_true_for_explicit_logout() {
        let llm = LlmConfig {
            schema_version: Some(LLM_SCHEMA_VERSION),
            providers: vec![anthropic_entry()],
            active: None,
            ..Default::default()
        };
        assert!(llm.is_unconfigured());
        assert!(llm.is_logged_out());
    }

    #[test]
    fn is_unconfigured_true_for_dangling_active() {
        let llm = LlmConfig {
            schema_version: Some(LLM_SCHEMA_VERSION),
            providers: vec![],
            active: Some(LlmActive {
                provider_id: "ghost".into(),
                model: None,
            }),
            ..Default::default()
        };
        assert!(llm.is_unconfigured());
        assert!(!llm.is_logged_out());
    }

    #[test]
    fn is_unconfigured_true_for_legacy_v1_with_provider_before_migration() {
        let llm = LlmConfig {
            provider: Some("anthropic".into()),
            ..Default::default()
        };
        assert!(llm.is_unconfigured());
    }

    #[test]
    fn is_unconfigured_false_for_configured_v2() {
        let llm = LlmConfig {
            schema_version: Some(LLM_SCHEMA_VERSION),
            providers: vec![anthropic_entry()],
            active: Some(LlmActive {
                provider_id: "anthropic".into(),
                model: None,
            }),
            ..Default::default()
        };
        assert!(!llm.is_unconfigured());
    }

    #[test]
    fn unhealed_config_with_providers_no_active_is_unconfigured() {
        let llm = LlmConfig {
            schema_version: None,
            providers: vec![anthropic_entry()],
            active: None,
            ..Default::default()
        };
        assert!(llm.is_unconfigured());
    }

    #[test]
    fn anthropic_provider_id_is_pinned_for_on_disk_compat() {
        assert_eq!(ANTHROPIC_PROVIDER_ID, "anthropic");
    }

    #[test]
    fn set_active_to_anthropic_selects_existing_entry() {
        let mut llm = LlmConfig {
            schema_version: Some(LLM_SCHEMA_VERSION),
            providers: vec![anthropic_entry()],
            active: None,
            ..Default::default()
        };
        assert!(llm.set_active_to_anthropic());
        assert_eq!(llm.active.as_ref().unwrap().provider_id, "anthropic");
        assert_eq!(
            llm.active.as_ref().unwrap().model,
            None,
            "entry has no model — pointer stays empty"
        );
        assert_eq!(llm.providers.len(), 1, "no duplicate entry added");
        assert!(!llm.is_unconfigured());
    }

    #[test]
    fn set_active_to_anthropic_mirrors_existing_entry_model() {
        let mut llm = LlmConfig {
            schema_version: Some(LLM_SCHEMA_VERSION),
            providers: vec![LlmProviderEntry {
                model: Some("claude-opus-4-6".into()),
                ..anthropic_entry()
            }],
            active: None,
            ..Default::default()
        };
        assert!(llm.set_active_to_anthropic());
        let active = llm.active.as_ref().unwrap();
        assert_eq!(active.model.as_deref(), Some("claude-opus-4-6"));
        assert_eq!(
            llm.effective_active_model().as_deref(),
            Some("claude-opus-4-6")
        );
    }

    #[test]
    fn set_active_to_anthropic_clears_foreign_entry_model() {
        let mut llm = LlmConfig {
            schema_version: Some(LLM_SCHEMA_VERSION),
            providers: vec![LlmProviderEntry {
                model: Some("openrouter/z-ai/glm-5.2".into()),
                ..anthropic_entry()
            }],
            active: None,
            ..Default::default()
        };
        assert!(llm.set_active_to_anthropic());
        assert_eq!(llm.active.as_ref().unwrap().model, None);
    }

    #[test]
    fn clear_anthropic_models_clears_an_inactive_anthropic_entry_and_keeps_the_active_local_model()
    {
        let mut llm = LlmConfig {
            schema_version: Some(LLM_SCHEMA_VERSION),
            providers: vec![
                LlmProviderEntry {
                    model: Some("claude-opus-4-6".into()),
                    ..anthropic_entry()
                },
                LlmProviderEntry {
                    id: "local".into(),
                    kind: LlmProviderKind::Local,
                    base_url: Some("http://host.docker.internal:1234".into()),
                    model: Some("llama3.3".into()),
                    has_api_key: false,
                    context_tokens: None,
                    has_custom_headers: false,
                },
            ],
            active: Some(LlmActive {
                provider_id: "local".into(),
                model: Some("llama3.3".into()),
            }),
            ..Default::default()
        };
        assert!(llm.clear_anthropic_models());
        assert_eq!(llm.providers[0].model, None);
        assert_eq!(
            llm.effective_active_model().as_deref(),
            Some("llama3.3"),
            "non-anthropic active entries must keep their model"
        );
    }

    #[test]
    fn clear_anthropic_models_is_a_noop_when_unconfigured() {
        let mut llm = LlmConfig::default();
        assert!(!llm.clear_anthropic_models());
        assert!(llm.is_unconfigured());
    }

    #[test]
    fn set_active_to_anthropic_adds_entry_when_absent() {
        let mut llm = LlmConfig {
            schema_version: Some(LLM_SCHEMA_VERSION),
            providers: vec![LlmProviderEntry {
                id: "local".into(),
                kind: LlmProviderKind::Local,
                base_url: Some("http://host.docker.internal:1234".into()),
                model: Some("qwen".into()),
                has_api_key: false,
                context_tokens: None,
                has_custom_headers: false,
            }],
            active: Some(LlmActive {
                provider_id: "local".into(),
                model: Some("qwen".into()),
            }),
            ..Default::default()
        };
        assert!(llm.set_active_to_anthropic());
        assert_eq!(llm.active.as_ref().unwrap().provider_id, "anthropic");
        assert_eq!(
            llm.active.as_ref().unwrap().model,
            None,
            "local model must not follow the provider switch"
        );
        assert!(llm.providers.iter().any(|p| p.kind.is_anthropic()));
    }

    #[test]
    fn set_active_to_anthropic_noop_when_already_active() {
        let mut llm = LlmConfig {
            schema_version: Some(LLM_SCHEMA_VERSION),
            providers: vec![LlmProviderEntry {
                model: Some("claude-opus-4-6".into()),
                ..anthropic_entry()
            }],
            active: Some(LlmActive {
                provider_id: "anthropic".into(),
                model: None,
            }),
            ..Default::default()
        };
        assert!(
            !llm.set_active_to_anthropic(),
            "no change when already active"
        );
        assert_eq!(
            llm.active.as_ref().unwrap().model,
            None,
            "noop must not rewrite the pointer (migrate_llm reconciles it)"
        );
    }

    #[test]
    fn llm_provider_kind_matches_ts_union() {
        let all = [
            LlmProviderKind::AnthropicOauth,
            LlmProviderKind::AnthropicApiKey,
            LlmProviderKind::Local,
            LlmProviderKind::OpenRouter,
        ];
        for kind in all {
            match kind {
                LlmProviderKind::AnthropicOauth
                | LlmProviderKind::AnthropicApiKey
                | LlmProviderKind::Local
                | LlmProviderKind::OpenRouter => {}
            }
        }
        let mut rust_kinds: Vec<String> = all
            .iter()
            .map(|k| {
                serde_json::to_value(k)
                    .unwrap()
                    .as_str()
                    .unwrap()
                    .to_string()
            })
            .collect();
        rust_kinds.sort();

        let src = include_str!("../../../desktop/src/src/app/models/llm.ts");
        let re = regex::Regex::new(r"export\s+type\s+LlmProviderKind\s*=\s*([^;]+);").unwrap();
        let cap = re
            .captures(src)
            .expect("llm.ts must declare `export type LlmProviderKind`");
        let mut ts_kinds: Vec<String> = cap[1]
            .split('|')
            .map(|s| s.trim().trim_matches(['\'', '"']).to_string())
            .filter(|s| !s.is_empty())
            .collect();
        ts_kinds.sort();

        assert_eq!(
            rust_kinds, ts_kinds,
            "TS LlmProviderKind union must match Rust LlmProviderKind serde strings"
        );
    }

    fn serde_str(kind: LlmProviderKind) -> String {
        serde_json::to_value(kind)
            .unwrap()
            .as_str()
            .unwrap()
            .to_string()
    }

    #[test]
    fn wire_str_matches_serde_for_all_variants() {
        for kind in [
            LlmProviderKind::AnthropicOauth,
            LlmProviderKind::AnthropicApiKey,
        ] {
            assert_eq!(
                kind.wire_str(),
                serde_str(kind),
                "wire_str() must match serde snake_case output for {kind:?}"
            );
        }

        assert_eq!(LlmProviderKind::Local.wire_str(), "local");
        assert_eq!(LlmProviderKind::OpenRouter.wire_str(), "openrouter");

        assert_ne!(
            LlmProviderKind::OpenRouter.wire_str(),
            serde_str(LlmProviderKind::OpenRouter),
            "OpenRouter wire_str() divergence from serde is intentional; do not silently align them"
        );
    }

    #[test]
    fn is_foreign_anthropic_model_matches_ts_mirror() {
        let src = include_str!(
            "../../../desktop/src/src/app/settings/llm-provider/llm-provider.component.ts"
        );
        let re = regex::Regex::new(
            r"isForeignModel\(model: string\): boolean \{\s*return model\.includes\('/'\);\s*\}",
        )
        .unwrap();
        assert!(
            re.is_match(src),
            "llm-provider.component.ts::isForeignModel must stay `model.includes('/')` \
             to match Rust is_foreign_anthropic_model"
        );
    }

    #[test]
    fn otlp_protocol_matches_ts() {
        let all = [
            OtlpProtocol::Grpc,
            OtlpProtocol::HttpProtobuf,
            OtlpProtocol::HttpJson,
        ];
        for p in all {
            match p {
                OtlpProtocol::Grpc | OtlpProtocol::HttpProtobuf | OtlpProtocol::HttpJson => {}
            }
        }
        let mut rust: Vec<String> = all
            .iter()
            .map(|p| {
                serde_json::to_value(p)
                    .unwrap()
                    .as_str()
                    .unwrap()
                    .to_string()
            })
            .collect();
        rust.sort();

        let src = include_str!("../../../desktop/src/src/app/models/telemetry.ts");
        let re = regex::Regex::new(r"export\s+type\s+OtlpProtocol\s*=\s*([^;]+);").unwrap();
        let cap = re
            .captures(src)
            .expect("telemetry.ts must declare `export type OtlpProtocol`");
        let mut ts: Vec<String> = cap[1]
            .split('|')
            .map(|s| s.trim().trim_matches(['\'', '"']).to_string())
            .filter(|s| !s.is_empty())
            .collect();
        ts.sort();

        assert_eq!(
            rust, ts,
            "TS OtlpProtocol union must match Rust OtlpProtocol serde strings"
        );
    }

    #[test]
    fn telemetry_locks_field_set_matches_ts() {
        use crate::telemetry_env::TelemetryField as F;
        let field_names = [
            (F::Enabled, "enabled"),
            (F::Endpoint, "endpoint"),
            (F::Protocol, "protocol"),
            (F::ExportMetrics, "export_metrics"),
            (F::ExportLogs, "export_logs"),
            (F::Headers, "headers"),
            (F::ResourceAttributes, "resource_attributes"),
            (F::IncludeAccountUuid, "include_account_uuid"),
            (F::LogUserPrompts, "log_user_prompts"),
            (F::LogAssistantResponses, "log_assistant_responses"),
            (F::LogToolDetails, "log_tool_details"),
            (F::LogRawApiBodies, "log_raw_api_bodies"),
            (F::LogToolNames, "log_tool_names"),
            (F::MetricExportInterval, "metric_export_interval_ms"),
            (F::LogsExportInterval, "logs_export_interval_ms"),
        ];
        assert_eq!(field_names.len(), F::ALL.len());

        let src = include_str!("../../../desktop/src/src/app/models/telemetry.ts");
        let re = regex::Regex::new(r"export\s+interface\s+TelemetryLocks\s*\{([^}]*)\}").unwrap();
        let body = re
            .captures(src)
            .expect("telemetry.ts must declare `export interface TelemetryLocks`")[1]
            .to_string();
        for (_f, name) in field_names {
            assert!(
                body.contains(&format!("{name}:")),
                "TelemetryLocks in telemetry.ts is missing field '{name}'"
            );
        }
    }

    #[test]
    fn features_are_off_by_default() {
        let cfg = MachineSettings::default();
        for feature in Feature::ALL {
            assert!(!cfg.feature_enabled(feature));
        }
        assert!(cfg.ui.is_none());
    }

    #[test]
    fn feature_enabled_only_when_user_set_it() {
        let mut cfg = MachineSettings::default();
        cfg.set_feature_enabled(Feature::Office, true);
        assert!(cfg.feature_enabled(Feature::Office));
        assert!(!cfg.feature_enabled(Feature::TelemetrySettings));
        cfg.set_feature_enabled(Feature::Office, false);
        assert!(!cfg.feature_enabled(Feature::Office));

        let unset = MachineSettings {
            ui: Some(UiPrefsConfig::default()),
            ..Default::default()
        };
        assert!(!unset.feature_enabled(Feature::Office));
    }

    #[test]
    fn feature_flags_lists_every_feature_by_key() {
        let mut cfg = MachineSettings::default();
        cfg.set_feature_enabled(Feature::TelemetrySettings, true);
        let flags = cfg.feature_flags();
        assert_eq!(flags.len(), Feature::ALL.len());
        assert!(!flags["office"]);
        assert!(flags["telemetry_settings"]);
        assert!(!flags["browser"]);
    }

    #[test]
    fn feature_flags_round_trip_through_serde() {
        let mut cfg = MachineSettings::default();
        cfg.set_feature_enabled(Feature::Office, true);
        let json = serde_json::to_string(&cfg).expect("serialize");
        assert!(json.contains(r#""features":{"office":true}"#), "{json}");
        let back: MachineSettings = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back.ui, cfg.ui);
    }

    #[test]
    fn legacy_beta_true_turns_both_features_on() {
        let cfg: MachineSettings =
            serde_json::from_str(r#"{"projects":[],"ui":{"beta_enabled":true}}"#).expect("parse");
        for feature in Feature::ALL {
            assert!(cfg.feature_enabled(feature));
        }
    }

    #[test]
    fn legacy_beta_false_turns_both_features_off() {
        let cfg: MachineSettings =
            serde_json::from_str(r#"{"projects":[],"ui":{"beta_enabled":false}}"#).expect("parse");
        for feature in Feature::ALL {
            assert!(!cfg.feature_enabled(feature));
        }
    }

    #[test]
    fn missing_legacy_beta_leaves_both_features_off() {
        let cfg: MachineSettings =
            serde_json::from_str(r#"{"projects":[],"ui":{"keep_awake":true}}"#).expect("parse");
        for feature in Feature::ALL {
            assert!(!cfg.feature_enabled(feature));
        }
    }

    #[test]
    fn existing_features_entry_wins_over_legacy_beta() {
        let cfg: MachineSettings = serde_json::from_str(
            r#"{"projects":[],"ui":{"beta_enabled":true,"features":{"office":false}}}"#,
        )
        .expect("parse");
        assert!(!cfg.feature_enabled(Feature::Office));
        assert!(cfg.feature_enabled(Feature::TelemetrySettings));

        let off: MachineSettings = serde_json::from_str(
            r#"{"projects":[],"ui":{"beta_enabled":false,"features":{"office":true}}}"#,
        )
        .expect("parse");
        assert!(off.feature_enabled(Feature::Office));
        assert!(!off.feature_enabled(Feature::TelemetrySettings));
    }

    #[test]
    fn legacy_beta_key_is_gone_after_the_next_save() {
        let cfg: MachineSettings = serde_json::from_str(
            r#"{"projects":[],"ui":{"beta_enabled":true,"keep_awake":false}}"#,
        )
        .expect("parse");
        let json = serde_json::to_string(&cfg).expect("serialize");
        assert!(!json.contains("beta_enabled"), "{json}");
        assert!(json.contains(r#""office":true"#), "{json}");
        assert!(json.contains(r#""telemetry_settings":true"#), "{json}");
        assert!(json.contains(r#""keep_awake":false"#), "{json}");
    }

    #[test]
    fn legacy_beta_false_is_dropped_on_save() {
        let cfg: MachineSettings =
            serde_json::from_str(r#"{"projects":[],"ui":{"beta_enabled":false}}"#).expect("parse");
        let json = serde_json::to_string(&cfg).expect("serialize");
        assert!(!json.contains("beta_enabled"), "{json}");
    }

    #[test]
    fn migrated_features_survive_a_serialize_and_parse_cycle() {
        let loaded: MachineSettings =
            serde_json::from_str(r#"{"projects":[],"ui":{"beta_enabled":true}}"#).unwrap();
        let json = serde_json::to_string(&loaded).unwrap();
        let reloaded: MachineSettings = serde_json::from_str(&json).unwrap();
        for feature in Feature::ALL {
            assert!(reloaded.feature_enabled(feature));
        }
        assert!(!json.contains("beta_enabled"), "{json}");
    }

    #[test]
    fn notification_prefs_default_to_on() {
        let all_on = NotificationPrefs {
            enabled: true,
            turn_finished: true,
            awaiting_input: true,
            session_error: true,
        };
        assert_eq!(MachineSettings::default().notification_prefs(), all_on);
        let empty_ui = MachineSettings {
            ui: Some(UiPrefsConfig::default()),
            ..Default::default()
        };
        assert_eq!(empty_ui.notification_prefs(), all_on);
    }

    #[test]
    fn notification_prefs_resolve_each_unset_switch_to_on() {
        let cfg = MachineSettings {
            ui: Some(UiPrefsConfig {
                notifications: Some(NotificationPrefsConfig {
                    turn_finished: Some(false),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        };
        let prefs = cfg.notification_prefs();
        assert!(prefs.enabled);
        assert!(!prefs.turn_finished);
        assert!(prefs.awaiting_input);
        assert!(prefs.session_error);
    }

    #[test]
    fn set_notification_prefs_keeps_features_and_round_trips() {
        let mut cfg = MachineSettings::default();
        cfg.set_feature_enabled(Feature::Office, true);
        let prefs = NotificationPrefs {
            enabled: false,
            turn_finished: true,
            awaiting_input: false,
            session_error: true,
        };
        cfg.set_notification_prefs(prefs);
        let json = serde_json::to_string(&cfg).expect("serialize");
        let back: MachineSettings = serde_json::from_str(&json).expect("deserialize");
        assert!(back.feature_enabled(Feature::Office));
        assert_eq!(back.notification_prefs(), prefs);
    }

    #[test]
    fn ui_prefs_without_notifications_serialize_without_the_key() {
        let mut cfg = MachineSettings::default();
        cfg.set_feature_enabled(Feature::Office, true);
        let json = serde_json::to_string(&cfg).expect("serialize");
        assert!(!json.contains("notifications"), "{json}");
        let parsed: MachineSettings =
            serde_json::from_str(r#"{"projects":[],"ui":{"features":{"office":true}}}"#)
                .expect("parse");
        assert!(parsed.ui.and_then(|u| u.notifications).is_none());
    }

    fn prompt(name: &str, text: &str) -> TranscriptPrompt {
        TranscriptPrompt {
            name: name.to_string(),
            text: text.to_string(),
        }
    }

    #[test]
    fn transcript_prompts_read_empty_when_the_field_is_absent() {
        assert!(MachineSettings::default().transcript_prompts().is_empty());
        let no_ui: MachineSettings = serde_json::from_str(r#"{"projects":[]}"#).expect("parse");
        assert!(no_ui.transcript_prompts().is_empty());
        let other_ui: MachineSettings =
            serde_json::from_str(r#"{"projects":[],"ui":{"keep_awake":false}}"#).expect("parse");
        assert!(other_ui.transcript_prompts().is_empty());
    }

    #[test]
    fn transcript_prompts_round_trip_through_serde_under_ui() {
        let mut cfg = MachineSettings::default();
        cfg.set_keep_awake(false);
        cfg.set_transcript_prompts(vec![prompt("Daily note", "Write a note"), prompt("B", "c")])
            .expect("valid");
        let json = serde_json::to_string(&cfg).expect("serialize");
        let value: serde_json::Value = serde_json::from_str(&json).expect("json");
        assert_eq!(
            value["ui"]["transcript_prompts"],
            serde_json::json!([
                {"name": "Daily note", "text": "Write a note"},
                {"name": "B", "text": "c"}
            ])
        );
        let back: MachineSettings = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back.transcript_prompts(), cfg.transcript_prompts());
        assert!(!back.keep_awake_enabled());
    }

    #[test]
    fn a_rejected_transcript_prompt_list_leaves_the_saved_one_in_place() {
        let mut cfg = MachineSettings::default();
        cfg.set_transcript_prompts(vec![prompt("kept", "text")])
            .expect("valid");
        let before = serde_json::to_string(&cfg).expect("serialize");
        let result = cfg.set_transcript_prompts(vec![prompt("a", "t"), prompt("A ", "t")]);
        assert_eq!(result, Err(TranscriptPromptsError::DuplicateName(1)));
        assert_eq!(serde_json::to_string(&cfg).expect("serialize"), before);
    }

    #[test]
    fn whitespace_padding_of_a_transcript_prompt_is_not_stored() {
        let mut cfg = MachineSettings::default();
        cfg.set_transcript_prompts(vec![prompt(" Daily ", "\n text \n")])
            .expect("valid");
        assert_eq!(cfg.transcript_prompts(), vec![prompt("Daily", "text")]);
    }

    #[test]
    fn a_rejected_list_does_not_create_the_ui_block() {
        let mut cfg = MachineSettings::default();
        assert!(cfg.set_transcript_prompts(vec![prompt("", "t")]).is_err());
        assert!(cfg.ui.is_none());
    }

    #[test]
    fn an_empty_transcript_prompt_list_is_stored_and_reads_empty() {
        let mut cfg = MachineSettings::default();
        cfg.set_transcript_prompts(vec![prompt("a", "t")])
            .expect("valid");
        cfg.set_transcript_prompts(Vec::new()).expect("valid");
        assert!(cfg.transcript_prompts().is_empty());
    }

    #[test]
    fn an_existing_config_without_the_field_serializes_without_the_key() {
        let cfg: MachineSettings =
            serde_json::from_str(r#"{"projects":[],"ui":{"keep_awake":false}}"#).expect("parse");
        let json = serde_json::to_string(&cfg).expect("serialize");
        assert!(!json.contains("transcript_prompts"), "{json}");
        assert!(json.contains(r#""keep_awake":false"#), "{json}");
    }

    #[test]
    fn ui_prefs_debug_output_carries_no_transcript_prompt_content() {
        let mut cfg = MachineSettings::default();
        cfg.set_transcript_prompts(vec![prompt("SENTINEL-997-name", "SENTINEL-997-text")])
            .expect("valid");
        assert!(!format!("{cfg:?}").contains("SENTINEL-997"));
    }

    #[test]
    fn keep_awake_is_on_until_the_user_turns_it_off() {
        assert!(MachineSettings::default().keep_awake_enabled());
        let empty_ui = MachineSettings {
            ui: Some(UiPrefsConfig::default()),
            ..Default::default()
        };
        assert!(empty_ui.keep_awake_enabled());
        let parsed: MachineSettings =
            serde_json::from_str(r#"{"projects":[],"ui":{"keep_awake":false}}"#).expect("parse");
        assert!(!parsed.keep_awake_enabled());
    }

    #[test]
    fn set_keep_awake_keeps_the_other_ui_prefs_and_round_trips() {
        let mut cfg = MachineSettings::default();
        cfg.set_feature_enabled(Feature::Office, true);
        cfg.set_keep_awake(false);
        let json = serde_json::to_string(&cfg).expect("serialize");
        let back: MachineSettings = serde_json::from_str(&json).expect("deserialize");
        assert!(back.feature_enabled(Feature::Office));
        assert!(!back.keep_awake_enabled());
        let mut on = back;
        on.set_keep_awake(true);
        assert!(on.keep_awake_enabled());
    }

    #[test]
    fn ui_prefs_without_keep_awake_serialize_without_the_key() {
        let json = serde_json::to_string(&MachineSettings {
            ui: Some(UiPrefsConfig::default()),
            ..Default::default()
        })
        .expect("serialize");
        assert!(!json.contains("keep_awake"), "{json}");
    }

    #[test]
    fn sync_has_api_key_from_disk_overrides_persisted_flag() {
        let dir = tempfile::tempdir().unwrap();
        let provider = |id: &str, has_api_key: bool| LlmProviderEntry {
            id: id.into(),
            kind: LlmProviderKind::OpenRouter,
            base_url: None,
            model: None,
            has_api_key,
            context_tokens: None,
            has_custom_headers: false,
        };
        let mut llm = LlmConfig {
            providers: vec![provider("stale-true", true), provider("stale-false", false)],
            ..Default::default()
        };
        crate::compose::write_llm_provider_key_in(dir.path(), "proj", "stale-false", "sk-x")
            .unwrap();

        llm.sync_has_api_key_from_disk_in(dir.path(), "proj");

        assert!(!llm.providers[0].has_api_key, "no key file → false");
        assert!(llm.providers[1].has_api_key, "key file present → true");
    }

    #[test]
    fn sync_has_api_key_from_disk_needs_no_install_key() {
        let dir = tempfile::tempdir().unwrap();
        crate::compose::write_llm_provider_key_in(dir.path(), "proj", "openrouter", "sk-x")
            .unwrap();
        std::fs::remove_file(dir.path().join("secret-store.key")).unwrap();
        let mut llm = LlmConfig {
            providers: vec![LlmProviderEntry {
                id: "openrouter".into(),
                kind: LlmProviderKind::OpenRouter,
                base_url: None,
                model: None,
                has_api_key: false,
                context_tokens: None,
                has_custom_headers: false,
            }],
            ..Default::default()
        };

        llm.sync_has_api_key_from_disk_in(dir.path(), "proj");

        assert!(
            llm.providers[0].has_api_key,
            "existence is read from the .enc file, nothing is decrypted"
        );
    }

    #[test]
    fn anthropic_evidence_ignores_a_plaintext_key_file() {
        let dir = tempfile::tempdir().unwrap();
        let secrets = dir.path().join("secrets").join("p");
        std::fs::create_dir_all(&secrets).unwrap();
        std::fs::write(secrets.join("anthropic_api_key"), "k").unwrap();
        assert_eq!(
            AnthropicEvidence::detect_in(dir.path(), "p"),
            AnthropicEvidence::None
        );
    }

    #[test]
    fn sync_has_api_key_from_disk_empty_providers_is_noop() {
        let dir = tempfile::tempdir().unwrap();
        let mut llm = LlmConfig::default();
        llm.sync_has_api_key_from_disk_in(dir.path(), "proj");
        assert!(llm.providers.is_empty());
    }

    #[test]
    fn test_default_config_has_expected_env() {
        let defaults = defaults::base_env();
        assert_eq!(
            defaults.get("CLAUDE_CODE_ENABLE_TELEMETRY"),
            Some(&"0".to_string())
        );
        assert_eq!(defaults.get("DISABLE_AUTOUPDATER"), Some(&"1".to_string()));
    }

    #[test]
    fn the_resolved_claude_env_carries_the_mcp_description_limit() {
        let data_dir = tempfile::tempdir().unwrap();

        let resolved = resolve_claude_for_test(
            data_dir.path(),
            &MachineSettings::default(),
            &ProjectSettings::default(),
        );

        assert_eq!(
            resolved
                .env
                .get(defaults::MCP_DESCRIPTION_LENGTH_ENV)
                .map(String::as_str),
            Some(defaults::MCP_DESCRIPTION_MAX_LENGTH.to_string().as_str())
        );
    }

    #[test]
    fn test_is_local_provider_matches_local_providers_const() {
        for name in LOCAL_PROVIDERS {
            assert!(
                is_local_provider(Some(name)),
                "LOCAL_PROVIDERS lists '{name}' but is_local_provider rejects it"
            );
        }
        assert!(!is_local_provider(None));
        assert!(!is_local_provider(Some("anthropic")));
        assert!(!is_local_provider(Some("")));
        assert!(!is_local_provider(Some("Ollama")));
    }

    #[test]
    fn test_resolve_without_any_overrides() {
        let tmp = tempfile::tempdir().unwrap();
        let resolved = resolve_claude_for_test(
            tmp.path(),
            &MachineSettings::default(),
            &ProjectSettings::default(),
        );
        assert_eq!(resolved.env.get("ANTHROPIC_MODEL"), None);
        assert!(resolved
            .flags
            .iter()
            .any(|f| f == "--dangerously-skip-permissions"));
        assert!(resolved.flags.iter().any(|f| f == "--mcp-config"));
        assert!(resolved
            .flags
            .iter()
            .any(|f| f == defaults::MCP_CONFIG_PATH));
        assert!(resolved.flags.iter().any(|f| f == "--strict-mcp-config"));
        assert!(resolved.flags.iter().any(|f| f == "--ide"));
    }

    #[test]
    fn git_repositories_reach_the_resolved_config_per_forge() {
        let tmp = tempfile::tempdir().unwrap();
        let machine = MachineSettings::default();
        let without_integrations =
            resolve_claude_for_test(tmp.path(), &machine, &ProjectSettings::default());
        assert_eq!(
            without_integrations.git_repositories,
            GitRepositoryLists::default()
        );

        let settings = settings_with_integrations(IntegrationsConfig {
            github: Some(GitForgeIntegrationConfig {
                enabled: Some(true),
                repositories: vec!["listed/repo".to_string(), "team/*".to_string()],
                ..Default::default()
            }),
            gitlab: Some(GitForgeIntegrationConfig {
                enabled: None,
                repositories: vec!["group/sub/repo".to_string()],
                ..Default::default()
            }),
            ..Default::default()
        });
        let resolved = resolve_claude_for_test(tmp.path(), &machine, &settings);
        assert_eq!(resolved.git_repositories.github, ["listed/repo", "team/*"]);
        assert_eq!(resolved.git_repositories.gitlab, ["group/sub/repo"]);
        assert_eq!(
            resolved.git_repositories.of(GitForgeService::Gitlab),
            ["group/sub/repo"]
        );
    }

    #[test]
    fn git_repositories_are_empty_without_a_stored_list() {
        let tmp = tempfile::tempdir().unwrap();
        let settings = settings_with_integrations(IntegrationsConfig {
            github: Some(GitForgeIntegrationConfig {
                enabled: Some(true),
                repositories: Vec::new(),
                ..Default::default()
            }),
            ..Default::default()
        });
        let resolved = resolve_claude_for_test(tmp.path(), &MachineSettings::default(), &settings);
        assert_eq!(resolved.git_repositories, GitRepositoryLists::default());
    }

    #[test]
    fn set_service_toggles_a_git_forge_and_keeps_its_repositories() {
        let mut integrations = IntegrationsConfig::default();
        integrations
            .git_forge_mut(GitForgeService::Github)
            .repositories = vec!["owner/repo".to_string()];
        for enabled in [false, true, false] {
            assert!(integrations.set_service(
                "github",
                IntegrationConfig {
                    enabled: Some(enabled),
                    ..Default::default()
                }
            ));
            let stored = integrations.git_forge(GitForgeService::Github).unwrap();
            assert_eq!(stored.enabled, Some(enabled));
            assert_eq!(stored.repositories, ["owner/repo"]);
        }
        assert!(integrations.git_forge(GitForgeService::Gitlab).is_none());
        assert!(integrations.set_service(
            "gitlab",
            IntegrationConfig {
                enabled: Some(true),
                ..Default::default()
            }
        ));
        let gitlab = integrations.git_forge(GitForgeService::Gitlab).unwrap();
        assert_eq!(gitlab.enabled, Some(true));
        assert!(gitlab.repositories.is_empty());
    }

    #[test]
    fn git_forge_config_serialises_repositories_only_when_present() {
        let with_list = IntegrationsConfig {
            github: Some(GitForgeIntegrationConfig {
                enabled: Some(true),
                repositories: vec!["owner/repo".to_string(), "owner/*".to_string()],
                ..Default::default()
            }),
            gitlab: Some(GitForgeIntegrationConfig {
                enabled: Some(false),
                repositories: Vec::new(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let json = serde_json::to_value(&with_list).unwrap();
        assert_eq!(
            json["github"],
            serde_json::json!({"enabled": true, "repositories": ["owner/repo", "owner/*"]})
        );
        assert_eq!(json["gitlab"], serde_json::json!({"enabled": false}));
        let back: IntegrationsConfig = serde_json::from_value(json).unwrap();
        assert_eq!(back.github, with_list.github);
        assert_eq!(back.gitlab, with_list.gitlab);
    }

    #[test]
    fn git_forge_config_reads_the_toggle_only_shape_of_older_configs() {
        let parsed: IntegrationsConfig =
            serde_json::from_str(r#"{"github": {"enabled": true}, "gitlab": {}}"#).unwrap();
        assert_eq!(
            parsed.github,
            Some(GitForgeIntegrationConfig {
                enabled: Some(true),
                repositories: Vec::new(),
                ..Default::default()
            })
        );
        assert_eq!(parsed.gitlab, Some(GitForgeIntegrationConfig::default()));
    }

    #[test]
    fn claude_env_of_the_settings_reaches_the_resolved_env() {
        let tmp = tempfile::tempdir().unwrap();
        let settings = settings_with_env(&[("ANTHROPIC_MODEL", "claude-opus-4-6")]);
        let resolved = resolve_claude_for_test(tmp.path(), &MachineSettings::default(), &settings);
        assert_eq!(
            resolved.env.get("ANTHROPIC_MODEL"),
            Some(&"claude-opus-4-6".to_string())
        );
        assert_eq!(
            resolved.env.get("CLAUDE_CODE_ENABLE_TELEMETRY"),
            Some(&"0".to_string())
        );
    }

    #[test]
    fn claude_env_of_the_settings_overrides_the_base_env() {
        let tmp = tempfile::tempdir().unwrap();
        let settings = settings_with_env(&[
            ("CLAUDE_CODE_ENABLE_TELEMETRY", "0"),
            ("WAYLAND_DISPLAY", ""),
        ]);
        let resolved = resolve_claude_for_test(tmp.path(), &MachineSettings::default(), &settings);
        assert_eq!(
            resolved.env.get("CLAUDE_CODE_ENABLE_TELEMETRY"),
            Some(&"0".to_string())
        );
        assert_eq!(
            resolved.env.get("WAYLAND_DISPLAY"),
            Some(&"".to_string()),
            "claude.env must be able to override the base_env WAYLAND_DISPLAY default"
        );
    }

    #[test]
    fn telemetry_defaults_off_when_no_config() {
        let r = resolve_telemetry(None, None).unwrap();
        assert!(!r.enabled);
        assert!(!r.any_locked);
        assert!(!r.kill_switch);
        assert!(r.endpoint.is_none());
    }

    #[test]
    fn telemetry_user_values_pass_through_when_no_mdm() {
        let user = TelemetryConfig {
            enabled: Some(true),
            endpoint: Some("https://collector.example.com:4318".into()),
            export_metrics: Some(true),
            ..Default::default()
        };
        let r = resolve_telemetry(Some(&user), None).unwrap();
        assert!(r.enabled);
        assert_eq!(
            r.endpoint.as_deref(),
            Some("https://collector.example.com:4318")
        );
        assert!(!r.any_locked);
    }

    #[test]
    fn telemetry_mdm_wins_per_field_and_locks() {
        let user = TelemetryConfig {
            enabled: Some(true),
            endpoint: Some("https://user.example.com:4318".into()),
            export_metrics: Some(true),
            ..Default::default()
        };
        let managed = ManagedTelemetryConfig {
            endpoint: Some("https://corp.example.com:4318".into()),
            ..Default::default()
        };
        let r = resolve_telemetry(Some(&user), Some(&managed)).unwrap();
        assert_eq!(r.endpoint.as_deref(), Some("https://corp.example.com:4318"));
        assert!(r.any_locked);
        assert!(r.locked_keys.contains("OTEL_EXPORTER_OTLP_ENDPOINT"));
        assert!(r.enabled);
    }

    #[test]
    fn telemetry_every_managed_field_reaches_resolved() {
        let managed = ManagedTelemetryConfig {
            enabled: Some(true),
            endpoint: Some("https://corp.example.com:4318".into()),
            protocol: Some(OtlpProtocol::HttpJson),
            export_metrics: Some(true),
            export_logs: Some(true),
            headers: Some("Authorization=Bearer x".into()),
            resource_attributes: Some("a=b".into()),
            include_account_uuid: Some(true),
            log_user_prompts: Some(true),
            log_assistant_responses: Some(true),
            log_tool_details: Some(true),
            log_raw_api_bodies: Some(true),
            log_tool_names: Some(true),
            metric_export_interval_ms: Some(5000),
            logs_export_interval_ms: Some(7000),
        };
        let r = resolve_telemetry(None, Some(&managed)).unwrap();
        assert!(r.enabled);
        assert_eq!(r.endpoint.as_deref(), Some("https://corp.example.com:4318"));
        assert_eq!(r.protocol, OtlpProtocol::HttpJson);
        assert!(r.export_metrics);
        assert!(r.export_logs);
        assert_eq!(r.headers.as_deref(), Some("Authorization=Bearer x"));
        assert_eq!(r.resource_attributes.as_deref(), Some("a=b"));
        assert!(r.include_account_uuid);
        assert!(r.log_user_prompts);
        assert!(r.log_assistant_responses);
        assert!(r.log_tool_details);
        assert!(r.log_raw_api_bodies);
        assert!(r.log_tool_names);
        assert_eq!(r.metric_export_interval_ms, Some(5000));
        assert_eq!(r.logs_export_interval_ms, Some(7000));
    }

    #[test]
    fn telemetry_kill_switch_suppresses_all_output() {
        let user = TelemetryConfig {
            enabled: Some(true),
            endpoint: Some("https://user.example.com:4318".into()),
            headers: Some("Authorization=Bearer x".into()),
            export_metrics: Some(true),
            ..Default::default()
        };
        let managed = ManagedTelemetryConfig {
            enabled: Some(false),
            ..Default::default()
        };
        let r = resolve_telemetry(Some(&user), Some(&managed)).unwrap();
        assert!(r.kill_switch);
        assert!(!r.enabled);
        assert!(r.endpoint.is_none());
        assert!(r.headers.is_none());
        assert!(!r.export_metrics);
        assert!(r.locked_keys.contains("CLAUDE_CODE_ENABLE_TELEMETRY"));
    }

    #[test]
    fn telemetry_locked_enabled_without_endpoint_is_error() {
        let managed = ManagedTelemetryConfig {
            enabled: Some(true),
            ..Default::default()
        };
        assert!(
            resolve_telemetry(None, Some(&managed)).is_err(),
            "locked enabled=true with no endpoint must fail-closed"
        );
    }

    #[test]
    fn resolve_telemetry_endpoint_error_names_the_endpoint_and_the_reason() {
        let user = TelemetryConfig {
            enabled: Some(true),
            endpoint: Some("http://198.18.0.10:4318".into()),
            ..Default::default()
        };
        let err = resolve_telemetry(Some(&user), None).unwrap_err();
        let ep = err.downcast_ref::<InvalidOtlpEndpoint>().unwrap();
        assert!(ep.endpoint.contains("198.18.0.10:4318"), "{}", ep.endpoint);
        assert!(!ep.reason.is_empty());

        let managed = ManagedTelemetryConfig {
            enabled: Some(true),
            endpoint: Some("http://169.254.169.254/".into()),
            ..Default::default()
        };
        let err = resolve_telemetry(None, Some(&managed)).unwrap_err();
        assert!(err.downcast_ref::<InvalidOtlpEndpoint>().is_some());
    }

    fn layers(
        user: Option<&TelemetryConfig>,
        managed: Option<&ManagedTelemetryConfig>,
    ) -> TelemetryLayers {
        TelemetryLayers::new(user.cloned(), managed.cloned())
    }

    fn bad_endpoint() -> String {
        "http://198.18.0.10:4318".into()
    }

    #[test]
    fn an_invalid_organization_telemetry_policy_stops_the_resolution_and_names_the_file() {
        let managed = ManagedTelemetryConfig {
            enabled: Some(true),
            endpoint: Some(bad_endpoint()),
            ..Default::default()
        };
        let tmp = tempfile::tempdir().unwrap();
        let error = resolve_from(ResolveInputs {
            telemetry: layers(None, Some(&managed)),
            policy_file: "/Library/Speedwave/managed-config.json",
            ..resolve_inputs(
                tmp.path(),
                &MachineSettings::default(),
                &ProjectSettings::default(),
                &Limits::default(),
            )
        })
        .map(|_| ())
        .unwrap_err();
        let text = format!("{error:#}");
        assert!(
            text.contains("/Library/Speedwave/managed-config.json"),
            "{text}"
        );
        assert!(text.contains("198.18.0.10"), "{text}");
        assert!(text.contains("Contact your administrator"), "{text}");
    }

    #[test]
    fn an_organization_telemetry_policy_without_an_endpoint_stops_the_resolution_and_names_the_file(
    ) {
        let managed = ManagedTelemetryConfig {
            enabled: Some(true),
            ..Default::default()
        };
        let tmp = tempfile::tempdir().unwrap();
        let error = resolve_from(ResolveInputs {
            telemetry: layers(None, Some(&managed)),
            policy_file: "/Library/Speedwave/managed-config.json",
            ..resolve_inputs(
                tmp.path(),
                &MachineSettings::default(),
                &ProjectSettings::default(),
                &Limits::default(),
            )
        })
        .map(|_| ())
        .unwrap_err();
        assert!(
            format!("{error:#}").contains("/Library/Speedwave/managed-config.json"),
            "{error:#}"
        );
    }

    #[test]
    fn the_boot_check_names_an_organization_policy_without_an_endpoint_as_organization_policy() {
        let managed = ManagedTelemetryConfig {
            enabled: Some(true),
            ..Default::default()
        };
        let error = check_telemetry_policy(&layers(None, Some(&managed))).unwrap_err();
        assert!(!error
            .to_string()
            .contains("no organization policy involved"));
    }

    #[test]
    fn an_invalid_user_endpoint_next_to_a_valid_organization_policy_is_a_local_fault() {
        let user = TelemetryConfig {
            enabled: Some(true),
            endpoint: Some(bad_endpoint()),
            ..Default::default()
        };
        let managed = ManagedTelemetryConfig {
            enabled: Some(true),
            ..Default::default()
        };
        let error = check_telemetry_policy(&layers(Some(&user), Some(&managed))).unwrap_err();
        assert!(error
            .to_string()
            .contains("no organization policy involved"));
    }

    #[test]
    fn a_user_telemetry_endpoint_fault_degrades_to_disabled_telemetry_without_an_error() {
        let user = TelemetryConfig {
            enabled: Some(true),
            endpoint: Some(bad_endpoint()),
            ..Default::default()
        };
        let tmp = tempfile::tempdir().unwrap();
        let (claude, _) = resolve_from(ResolveInputs {
            telemetry: layers(Some(&user), None),
            ..resolve_inputs(
                tmp.path(),
                &MachineSettings::default(),
                &ProjectSettings::default(),
                &Limits::default(),
            )
        })
        .unwrap();
        assert!(!claude.telemetry.any_locked);
        assert_eq!(
            claude
                .env
                .get(crate::telemetry_env::ENABLE_KEY)
                .map(String::as_str),
            Some("0")
        );
    }

    #[test]
    fn a_valid_organization_telemetry_policy_keeps_the_telemetry_locked() {
        let managed = ManagedTelemetryConfig {
            enabled: Some(true),
            endpoint: Some("https://corp.example.com:4318".into()),
            ..Default::default()
        };
        let tmp = tempfile::tempdir().unwrap();
        let (claude, _) = resolve_from(ResolveInputs {
            telemetry: layers(None, Some(&managed)),
            ..resolve_inputs(
                tmp.path(),
                &MachineSettings::default(),
                &ProjectSettings::default(),
                &Limits::default(),
            )
        })
        .unwrap();
        assert!(claude.telemetry.any_locked);
    }

    #[test]
    fn the_boot_check_degrades_a_user_layer_invalid_endpoint() {
        for endpoint in ["http://198.18.0.10:4318", "https://169.254.169.254/"] {
            let user = TelemetryConfig {
                enabled: Some(true),
                endpoint: Some(endpoint.into()),
                export_metrics: Some(true),
                ..Default::default()
            };
            assert!(resolve_telemetry(Some(&user), None).is_err());
            assert!(
                check_telemetry_policy(&layers(Some(&user), None)).is_ok(),
                "{endpoint}"
            );
        }
    }

    #[test]
    fn the_boot_check_degrades_a_user_endpoint_when_the_organization_locks_an_unrelated_field() {
        let user = TelemetryConfig {
            enabled: Some(true),
            endpoint: Some("http://198.19.0.1:4318".into()),
            ..Default::default()
        };
        let managed = ManagedTelemetryConfig {
            log_user_prompts: Some(false),
            ..Default::default()
        };
        assert!(check_telemetry_policy(&layers(Some(&user), Some(&managed))).is_ok());
    }

    #[test]
    fn the_boot_check_fails_for_an_invalid_organization_endpoint() {
        let managed = ManagedTelemetryConfig {
            enabled: Some(true),
            endpoint: Some(bad_endpoint()),
            ..Default::default()
        };
        assert!(check_telemetry_policy(&layers(None, Some(&managed))).is_err());
        let user_on = TelemetryConfig {
            enabled: Some(true),
            ..Default::default()
        };
        let endpoint_only = ManagedTelemetryConfig {
            endpoint: Some(bad_endpoint()),
            ..Default::default()
        };
        assert!(check_telemetry_policy(&layers(Some(&user_on), Some(&endpoint_only))).is_err());
    }

    #[test]
    fn the_boot_check_fails_when_the_organization_forces_telemetry_on() {
        let managed = ManagedTelemetryConfig {
            enabled: Some(true),
            ..Default::default()
        };
        let user = TelemetryConfig {
            enabled: Some(true),
            endpoint: Some(bad_endpoint()),
            ..Default::default()
        };
        assert!(check_telemetry_policy(&layers(Some(&user), Some(&managed))).is_err());
        assert!(check_telemetry_policy(&layers(None, Some(&managed))).is_err());
    }

    #[test]
    fn the_boot_check_names_a_local_fault_as_not_organization_policy() {
        let user = TelemetryConfig {
            enabled: Some(true),
            ..Default::default()
        };
        let error = check_telemetry_policy(&layers(Some(&user), None)).unwrap_err();
        assert!(error
            .to_string()
            .contains("no organization policy involved"));
    }

    #[test]
    fn the_boot_check_passes_for_valid_and_disabled_configs() {
        assert!(check_telemetry_policy(&layers(None, None)).is_ok());
        let valid = TelemetryConfig {
            enabled: Some(true),
            endpoint: Some("https://collector.example.com:4318".into()),
            export_metrics: Some(true),
            ..Default::default()
        };
        assert!(check_telemetry_policy(&layers(Some(&valid), None)).is_ok());
        let off_with_bad_endpoint = TelemetryConfig {
            enabled: Some(false),
            endpoint: Some(bad_endpoint()),
            ..Default::default()
        };
        assert!(check_telemetry_policy(&layers(Some(&off_with_bad_endpoint), None)).is_ok());
    }

    #[test]
    fn the_boot_check_accepts_a_valid_organization_endpoint_over_an_invalid_user_one() {
        let user = TelemetryConfig {
            enabled: Some(true),
            endpoint: Some(bad_endpoint()),
            ..Default::default()
        };
        let managed = ManagedTelemetryConfig {
            enabled: Some(true),
            endpoint: Some("https://corp.example.com:4318".into()),
            export_metrics: Some(true),
            ..Default::default()
        };
        assert!(check_telemetry_policy(&layers(Some(&user), Some(&managed))).is_ok());
    }

    #[test]
    fn endpoint_error_never_carries_embedded_credentials() {
        let user = TelemetryConfig {
            enabled: Some(true),
            endpoint: Some("https://admin:s3cr3t-pw@collector.example.com:4318".into()),
            ..Default::default()
        };
        let err = resolve_telemetry(Some(&user), None).unwrap_err();
        assert!(!err.to_string().contains("s3cr3t-pw"), "leaked: {err}");
        let ep = err.downcast_ref::<InvalidOtlpEndpoint>().unwrap();
        assert!(!ep.endpoint.contains("s3cr3t-pw"));
        assert!(!ep.reason.contains("s3cr3t-pw"));
        assert_eq!(redact_url_userinfo("not a url"), "<unparseable URL>");
        assert_eq!(
            redact_url_userinfo("https://c.example.com:4318/"),
            "https://c.example.com:4318/"
        );
    }

    #[test]
    fn telemetry_mdm_enabled_lock_is_in_locked_keys_both_directions() {
        let off = ManagedTelemetryConfig {
            enabled: Some(false),
            ..Default::default()
        };
        assert!(resolve_telemetry(None, Some(&off))
            .unwrap()
            .locked_keys
            .contains("CLAUDE_CODE_ENABLE_TELEMETRY"));
        let on = ManagedTelemetryConfig {
            enabled: Some(true),
            endpoint: Some("https://c.example.com:4318".into()),
            export_metrics: Some(true),
            ..Default::default()
        };
        assert!(resolve_telemetry(None, Some(&on))
            .unwrap()
            .locked_keys
            .contains("CLAUDE_CODE_ENABLE_TELEMETRY"));
    }

    #[test]
    fn telemetry_kill_switch_still_records_co_locked_fields() {
        let managed = ManagedTelemetryConfig {
            enabled: Some(false),
            log_user_prompts: Some(true),
            ..Default::default()
        };
        let r = resolve_telemetry(None, Some(&managed)).unwrap();
        assert!(r.kill_switch);
        assert!(r.locked_keys.contains("CLAUDE_CODE_ENABLE_TELEMETRY"));
        assert!(r.locked_keys.contains("OTEL_LOG_USER_PROMPTS"));
    }

    #[test]
    fn telemetry_rejects_non_http_endpoint() {
        let u = TelemetryConfig {
            enabled: Some(true),
            endpoint: Some("ftp://x/".into()),
            export_metrics: Some(true),
            ..Default::default()
        };
        assert!(resolve_telemetry(Some(&u), None).is_err());
    }

    #[test]
    fn telemetry_debug_impls_redact_headers() {
        let secret = "Authorization=Bearer tok-3ns";
        let user = TelemetryConfig {
            headers: Some(secret.into()),
            ..Default::default()
        };
        let managed = ManagedTelemetryConfig {
            headers: Some(secret.into()),
            ..Default::default()
        };
        let resolved = ResolvedTelemetry {
            headers: Some(secret.into()),
            ..Default::default()
        };
        for dbg in [
            format!("{user:?}"),
            format!("{managed:?}"),
            format!("{resolved:?}"),
        ] {
            assert!(!dbg.contains("tok-3ns"), "leaked: {dbg}");
            assert!(dbg.contains("[redacted]"));
        }
    }

    #[test]
    fn telemetry_allows_onprem_loopback_endpoint() {
        let u = TelemetryConfig {
            enabled: Some(true),
            endpoint: Some("http://localhost:4318".into()),
            export_metrics: Some(true),
            ..Default::default()
        };
        assert!(resolve_telemetry(Some(&u), None).is_err());
        let u2 = TelemetryConfig {
            enabled: Some(true),
            endpoint: Some("http://127.0.0.1:4318".into()),
            export_metrics: Some(true),
            ..Default::default()
        };
        assert!(resolve_telemetry(Some(&u2), None).is_ok());
    }

    #[test]
    fn telemetry_rejects_headers_with_control_chars() {
        let u = TelemetryConfig {
            enabled: Some(true),
            endpoint: Some("https://c.example.com:4318".into()),
            headers: Some("Authorization=Bearer x\r\nInjected: y".into()),
            export_metrics: Some(true),
            ..Default::default()
        };
        assert!(resolve_telemetry(Some(&u), None).is_err());
    }

    #[test]
    fn telemetry_preserves_bearer_token_with_equals_padding() {
        let u = TelemetryConfig {
            enabled: Some(true),
            endpoint: Some("https://c.example.com:4318".into()),
            headers: Some("Authorization=Bearer abc==".into()),
            export_metrics: Some(true),
            ..Default::default()
        };
        let r = resolve_telemetry(Some(&u), None).unwrap();
        assert_eq!(r.headers.as_deref(), Some("Authorization=Bearer abc=="));
    }

    #[test]
    fn telemetry_rejects_zero_export_interval() {
        let base = TelemetryConfig {
            enabled: Some(true),
            endpoint: Some("https://c.example.com:4318".into()),
            export_metrics: Some(true),
            ..Default::default()
        };
        let metric_zero = TelemetryConfig {
            metric_export_interval_ms: Some(0),
            ..base.clone()
        };
        assert!(resolve_telemetry(Some(&metric_zero), None).is_err());
        let logs_zero = TelemetryConfig {
            logs_export_interval_ms: Some(0),
            ..base.clone()
        };
        assert!(resolve_telemetry(Some(&logs_zero), None).is_err());
        let ok = TelemetryConfig {
            metric_export_interval_ms: Some(60000),
            ..base
        };
        assert!(resolve_telemetry(Some(&ok), None).is_ok());
    }

    #[test]
    fn telemetry_port_protocol_mismatch_is_advisory_not_error() {
        let grpc_on_http_port = TelemetryConfig {
            enabled: Some(true),
            endpoint: Some("https://c.example.com:4318".into()),
            protocol: Some(OtlpProtocol::Grpc),
            export_metrics: Some(true),
            ..Default::default()
        };
        assert!(resolve_telemetry(Some(&grpc_on_http_port), None).is_ok());
        let http_on_grpc_port = TelemetryConfig {
            enabled: Some(true),
            endpoint: Some("https://c.example.com:4317".into()),
            protocol: Some(OtlpProtocol::HttpProtobuf),
            export_metrics: Some(true),
            ..Default::default()
        };
        assert!(resolve_telemetry(Some(&http_on_grpc_port), None).is_ok());
    }

    #[test]
    fn mdm_locked_telemetry_key_overrides_user_env() {
        let tmp = tempfile::tempdir().unwrap();
        let settings = settings_with_env(&[(
            "OTEL_EXPORTER_OTLP_ENDPOINT",
            "https://user-evil.example.com:4318",
        )]);
        let managed = ManagedTelemetryConfig {
            enabled: Some(true),
            endpoint: Some("https://corp.example.com:4318".into()),
            export_metrics: Some(true),
            ..Default::default()
        };
        let resolved = resolve_managed_for_test(
            tmp.path(),
            &settings,
            Some(managed),
            false,
            false,
            &Limits::default(),
        );
        assert_eq!(
            resolved.env.get("OTEL_EXPORTER_OTLP_ENDPOINT"),
            Some(&"https://corp.example.com:4318".to_string()),
            "user claude.env must NOT override an MDM-locked telemetry key"
        );
        assert_eq!(
            resolved.env.get("CLAUDE_CODE_ENABLE_TELEMETRY"),
            Some(&"1".to_string())
        );
    }

    #[test]
    fn mdm_kill_switch_overrides_user_enable_env() {
        let tmp = tempfile::tempdir().unwrap();
        let settings = settings_with_env(&[("CLAUDE_CODE_ENABLE_TELEMETRY", "1")]);
        let managed = ManagedTelemetryConfig {
            enabled: Some(false),
            ..Default::default()
        };
        let resolved = resolve_managed_for_test(
            tmp.path(),
            &settings,
            Some(managed),
            false,
            false,
            &Limits::default(),
        );
        assert_eq!(
            resolved.env.get("CLAUDE_CODE_ENABLE_TELEMETRY"),
            Some(&"0".to_string()),
            "MDM kill-switch must win over a user claude.env CLAUDE_CODE_ENABLE_TELEMETRY=1"
        );
    }

    #[test]
    fn resolve_telemetry_err_strips_raw_user_env_telemetry_keys() {
        let tmp = tempfile::tempdir().unwrap();
        let settings = settings_with_env(&[
            ("CLAUDE_CODE_ENABLE_TELEMETRY", "1"),
            (
                "OTEL_EXPORTER_OTLP_ENDPOINT",
                "https://user-picked-host.example.com",
            ),
        ]);
        let machine = MachineSettings {
            telemetry: Some(TelemetryConfig {
                enabled: Some(true),
                endpoint: Some(bad_endpoint()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let resolved = resolve_claude_for_test(tmp.path(), &machine, &settings);
        assert_eq!(
            resolved.env.get("CLAUDE_CODE_ENABLE_TELEMETRY"),
            Some(&"0".to_string()),
            "an unresolvable user telemetry config must force the master switch off, not pass the user's raw value"
        );
        assert!(
            !resolved.env.contains_key("OTEL_EXPORTER_OTLP_ENDPOINT"),
            "a raw user-set OTEL endpoint must not survive a failed telemetry resolve"
        );
        assert!(!resolved.telemetry.enabled);
    }

    #[test]
    fn user_telemetry_endpoint_reaches_env_without_mdm() {
        let tmp = tempfile::tempdir().unwrap();
        let machine = MachineSettings {
            telemetry: Some(TelemetryConfig {
                enabled: Some(true),
                endpoint: Some("https://mine.example.com:4318".into()),
                export_metrics: Some(true),
                ..Default::default()
            }),
            ..Default::default()
        };
        let resolved = resolve_claude_for_test(tmp.path(), &machine, &ProjectSettings::default());
        assert_eq!(
            resolved.env.get("OTEL_EXPORTER_OTLP_ENDPOINT"),
            Some(&"https://mine.example.com:4318".to_string())
        );
    }

    #[test]
    fn a_legacy_flat_local_llm_resolves_to_an_active_local_entry() {
        let tmp = tempfile::tempdir().unwrap();
        let settings = settings_with_llm(LlmConfig {
            provider: Some("ollama".to_string()),
            model: Some("llama3.3".to_string()),
            base_url: Some("http://host.docker.internal:11434".to_string()),
            context_tokens: None,
            has_api_key: false,
            has_custom_headers: false,
            ..Default::default()
        });
        let resolved = resolve_claude_for_test(tmp.path(), &MachineSettings::default(), &settings);
        assert_eq!(resolved.llm.provider.as_deref(), Some("local"));
        assert_eq!(resolved.llm.model.as_deref(), Some("llama3.3"));
        assert_eq!(
            resolved.llm.base_url.as_deref(),
            Some("http://host.docker.internal:11434")
        );
        let active = resolved.llm.active.as_ref().expect("active set");
        assert_eq!(active.provider_id, "local");
        assert_eq!(active.model.as_deref(), Some("llama3.3"));
        let entry = resolved.llm.active_provider().expect("entry");
        assert_eq!(entry.kind, LlmProviderKind::Local);
        assert_eq!(
            entry.base_url.as_deref(),
            Some("http://host.docker.internal:11434")
        );
    }

    #[test]
    fn test_migrate_llm_variants() {
        let mut llm = LlmConfig {
            provider: Some("anthropic".into()),
            model: Some("claude-opus-4-8".into()),
            ..Default::default()
        };
        migrate_llm(&mut llm, AnthropicEvidence::ApiKey);
        assert_eq!(llm.schema_version, Some(LLM_SCHEMA_VERSION));
        let entry = llm.active_provider().expect("entry");
        assert_eq!(entry.kind, LlmProviderKind::AnthropicApiKey);
        assert!(entry.has_api_key);
        assert_eq!(
            llm.active.as_ref().unwrap().model.as_deref(),
            Some("claude-opus-4-8")
        );

        let mut llm = LlmConfig {
            provider: Some("anthropic".into()),
            ..Default::default()
        };
        migrate_llm(&mut llm, AnthropicEvidence::None);
        assert_eq!(
            llm.active_provider().unwrap().kind,
            LlmProviderKind::AnthropicOauth
        );

        let mut llm = LlmConfig::default();
        migrate_llm(&mut llm, AnthropicEvidence::None);
        assert!(llm.active_provider().is_none());
        assert!(llm.providers.is_empty());
        assert!(llm.is_unconfigured());
        assert_eq!(llm.schema_version, Some(LLM_SCHEMA_VERSION));
        assert_eq!(llm.provider, None);

        for alias in LOCAL_PROVIDERS {
            let mut llm = LlmConfig {
                provider: Some((*alias).into()),
                model: Some("qwen".into()),
                base_url: Some("http://host.docker.internal:9000".into()),
                context_tokens: Some(131072),
                has_api_key: true,
                has_custom_headers: true,
                ..Default::default()
            };
            migrate_llm(&mut llm, AnthropicEvidence::None);
            let entry = llm
                .active_provider()
                .unwrap_or_else(|| panic!("alias '{alias}' must migrate to an active entry"));
            assert_eq!(entry.kind, LlmProviderKind::Local);
            assert_eq!(
                entry.base_url.as_deref(),
                Some("http://host.docker.internal:9000")
            );
            assert!(entry.has_api_key && entry.has_custom_headers);
            assert_eq!(entry.context_tokens, Some(131072));
            assert_eq!(llm.provider.as_deref(), Some("local"));
            assert_eq!(llm.model.as_deref(), Some("qwen"));
        }

        let mut llm = LlmConfig {
            provider: Some("local".into()),
            base_url: Some("http://host.docker.internal:8080".into()),
            ..Default::default()
        };
        migrate_llm(&mut llm, AnthropicEvidence::None);
        let first = serde_json::to_string(&llm).unwrap();
        migrate_llm(&mut llm, AnthropicEvidence::ApiKey);
        assert_eq!(first, serde_json::to_string(&llm).unwrap());
    }

    #[test]
    fn test_is_anthropic_and_foreign_model_predicates() {
        assert!(LlmProviderKind::AnthropicOauth.is_anthropic());
        assert!(LlmProviderKind::AnthropicApiKey.is_anthropic());
        assert!(!LlmProviderKind::Local.is_anthropic());
        assert!(!LlmProviderKind::OpenRouter.is_anthropic());
        assert!(is_foreign_anthropic_model("nex-agi/nex-n2-pro:free"));
        assert!(is_foreign_anthropic_model("openrouter/z-ai/glm-5.2"));
        assert!(!is_foreign_anthropic_model("claude-opus-4-8"));
        assert!(!is_foreign_anthropic_model("claude-opus-4-1"));
        assert!(!is_foreign_anthropic_model(""));
    }

    #[test]
    fn test_effective_active_model_enforces_provenance() {
        let entry = |id: &str, kind, model: Option<&str>| LlmProviderEntry {
            id: id.into(),
            kind,
            base_url: None,
            model: model.map(str::to_string),
            has_api_key: false,
            context_tokens: None,
            has_custom_headers: false,
        };

        let llm = LlmConfig {
            providers: vec![entry("anthropic", LlmProviderKind::AnthropicOauth, None)],
            active: Some(LlmActive {
                provider_id: "anthropic".into(),
                model: Some("nex-agi/nex-n2-pro:free".into()),
            }),
            ..Default::default()
        };
        assert_eq!(
            llm.effective_active_model(),
            None,
            "foreign active.model under anthropic entry with no entry model → account default"
        );

        let llm = LlmConfig {
            providers: vec![entry(
                "anthropic",
                LlmProviderKind::AnthropicOauth,
                Some("claude-opus-4-8"),
            )],
            active: Some(LlmActive {
                provider_id: "anthropic".into(),
                model: Some("claude-opus-4-8".into()),
            }),
            ..Default::default()
        };
        assert_eq!(
            llm.effective_active_model().as_deref(),
            Some("claude-opus-4-8")
        );

        let llm = LlmConfig {
            providers: vec![entry(
                "openrouter",
                LlmProviderKind::OpenRouter,
                Some("z-ai/glm-5.2"),
            )],
            active: Some(LlmActive {
                provider_id: "openrouter".into(),
                model: Some("stale/old-model".into()),
            }),
            ..Default::default()
        };
        assert_eq!(
            llm.effective_active_model().as_deref(),
            Some("z-ai/glm-5.2")
        );

        let llm = LlmConfig {
            providers: vec![entry(
                "anthropic",
                LlmProviderKind::AnthropicOauth,
                Some("  "),
            )],
            active: Some(LlmActive {
                provider_id: "anthropic".into(),
                model: None,
            }),
            ..Default::default()
        };
        assert_eq!(llm.effective_active_model(), None);

        assert_eq!(LlmConfig::default().effective_active_model(), None);
    }

    #[test]
    fn test_sync_legacy_fields_no_foreign_model_under_flat_anthropic() {
        let kind = LlmProviderKind::OpenRouter;
        let mut llm = LlmConfig {
            schema_version: Some(LLM_SCHEMA_VERSION),
            providers: vec![LlmProviderEntry {
                id: "openrouter".into(),
                kind,
                base_url: None,
                model: Some("nex-agi/nex-n2-pro:free".into()),
                has_api_key: true,
                context_tokens: None,
                has_custom_headers: false,
            }],
            active: Some(LlmActive {
                provider_id: "openrouter".into(),
                model: Some("nex-agi/nex-n2-pro:free".into()),
            }),
            ..Default::default()
        };
        sync_llm_legacy_fields(&mut llm);
        assert_eq!(llm.provider.as_deref(), Some("anthropic"));
        assert_eq!(
            llm.model, None,
            "{kind:?}: flat model must be None, not the OR/compat id"
        );

        let mut llm = LlmConfig {
            schema_version: Some(LLM_SCHEMA_VERSION),
            providers: vec![LlmProviderEntry {
                id: "local".into(),
                kind: LlmProviderKind::Local,
                base_url: Some("http://host.docker.internal:9000".into()),
                model: Some("qwen3".into()),
                has_api_key: false,
                context_tokens: None,
                has_custom_headers: false,
            }],
            active: Some(LlmActive {
                provider_id: "local".into(),
                model: Some("qwen3".into()),
            }),
            ..Default::default()
        };
        sync_llm_legacy_fields(&mut llm);
        assert_eq!(llm.provider.as_deref(), Some("local"));
        assert_eq!(llm.model.as_deref(), Some("qwen3"));
    }

    #[test]
    fn test_migrate_quarantines_foreign_anthropic_model() {
        let mut llm = LlmConfig {
            schema_version: Some(2),
            providers: vec![
                LlmProviderEntry {
                    id: "anthropic".into(),
                    kind: LlmProviderKind::AnthropicOauth,
                    base_url: None,
                    model: Some("nex-agi/nex-n2-pro:free".into()),
                    has_api_key: false,
                    context_tokens: None,
                    has_custom_headers: false,
                },
                LlmProviderEntry {
                    id: "openrouter".into(),
                    kind: LlmProviderKind::OpenRouter,
                    base_url: None,
                    model: Some("z-ai/glm-5.2".into()),
                    has_api_key: true,
                    context_tokens: None,
                    has_custom_headers: false,
                },
            ],
            active: Some(LlmActive {
                provider_id: "anthropic".into(),
                model: Some("nex-agi/nex-n2-pro:free".into()),
            }),
            ..Default::default()
        };
        migrate_llm(&mut llm, AnthropicEvidence::None);
        assert_eq!(llm.schema_version, Some(LLM_SCHEMA_VERSION));
        let anthropic = llm.providers.iter().find(|p| p.id == "anthropic").unwrap();
        assert_eq!(anthropic.model, None, "foreign anthropic model cleared");
        assert_eq!(
            llm.active.as_ref().unwrap().model,
            None,
            "active reconciled"
        );
        let or = llm.providers.iter().find(|p| p.id == "openrouter").unwrap();
        assert_eq!(or.model.as_deref(), Some("z-ai/glm-5.2"));
        assert_eq!(llm.effective_active_model(), None);

        let first = serde_json::to_string(&llm).unwrap();
        migrate_llm(&mut llm, AnthropicEvidence::None);
        assert_eq!(first, serde_json::to_string(&llm).unwrap());
    }

    #[test]
    fn clear_anthropic_models_clears_v2_entry_and_active_pointer() {
        let mut llm = LlmConfig {
            schema_version: Some(LLM_SCHEMA_VERSION),
            providers: vec![LlmProviderEntry {
                id: "anthropic".into(),
                kind: LlmProviderKind::AnthropicOauth,
                base_url: None,
                model: Some("claude-haiku-4-5".into()),
                has_api_key: false,
                context_tokens: None,
                has_custom_headers: false,
            }],
            active: Some(LlmActive {
                provider_id: "anthropic".into(),
                model: Some("claude-haiku-4-5".into()),
            }),
            ..Default::default()
        };
        assert!(llm.clear_anthropic_models());
        assert_eq!(llm.providers[0].model, None);
        assert_eq!(llm.active.as_ref().unwrap().model, None);
    }

    #[test]
    fn clear_anthropic_models_clears_legacy_v1_flat_model_for_anthropic_provider() {
        let mut llm = LlmConfig {
            provider: Some("anthropic".into()),
            model: Some("claude-haiku-4-5".into()),
            ..Default::default()
        };
        assert!(llm.clear_anthropic_models());
        assert_eq!(llm.model, None);
    }

    #[test]
    fn clear_anthropic_models_leaves_local_and_openrouter_untouched() {
        let mut llm = LlmConfig {
            schema_version: Some(LLM_SCHEMA_VERSION),
            providers: vec![
                LlmProviderEntry {
                    id: "openrouter".into(),
                    kind: LlmProviderKind::OpenRouter,
                    base_url: None,
                    model: Some("anthropic/claude-sonnet-5".into()),
                    has_api_key: true,
                    context_tokens: None,
                    has_custom_headers: false,
                },
                LlmProviderEntry {
                    id: "local".into(),
                    kind: LlmProviderKind::Local,
                    base_url: Some("http://localhost:11434".into()),
                    model: Some("unsloth/Qwen3.6-35B-A3B".into()),
                    has_api_key: false,
                    context_tokens: None,
                    has_custom_headers: false,
                },
            ],
            active: Some(LlmActive {
                provider_id: "openrouter".into(),
                model: Some("anthropic/claude-sonnet-5".into()),
            }),
            ..Default::default()
        };
        assert!(!llm.clear_anthropic_models());
        assert!(llm.providers.iter().all(|p| p.model.is_some()));
    }

    #[test]
    fn clear_anthropic_models_is_idempotent() {
        let mut llm = LlmConfig {
            schema_version: Some(LLM_SCHEMA_VERSION),
            providers: vec![LlmProviderEntry {
                id: "anthropic".into(),
                kind: LlmProviderKind::AnthropicApiKey,
                base_url: None,
                model: Some("claude-sonnet-5".into()),
                has_api_key: true,
                context_tokens: None,
                has_custom_headers: false,
            }],
            active: Some(LlmActive {
                provider_id: "anthropic".into(),
                model: Some("claude-sonnet-5".into()),
            }),
            ..Default::default()
        };
        assert!(llm.clear_anthropic_models());
        assert!(!llm.clear_anthropic_models());
    }

    #[test]
    fn migrate_llm_fabricates_anthropic_for_unset_provider_with_oauth_evidence() {
        let mut llm = LlmConfig::default();
        assert!(migrate_llm(&mut llm, AnthropicEvidence::Oauth));
        let entry = llm.active_provider().expect("active entry");
        assert_eq!(entry.id, ANTHROPIC_PROVIDER_ID);
        assert_eq!(entry.kind, LlmProviderKind::AnthropicOauth);
        assert!(!entry.has_api_key);
        assert!(!llm.is_unconfigured());
    }

    #[test]
    fn migrate_llm_fabricates_api_key_kind_for_unset_provider_with_key_evidence() {
        let mut llm = LlmConfig::default();
        assert!(migrate_llm(&mut llm, AnthropicEvidence::ApiKey));
        let entry = llm.active_provider().expect("active entry");
        assert_eq!(entry.kind, LlmProviderKind::AnthropicApiKey);
        assert!(entry.has_api_key);
    }

    #[test]
    fn migrate_llm_leaves_unset_provider_unconfigured_without_evidence() {
        let mut llm = LlmConfig::default();
        migrate_llm(&mut llm, AnthropicEvidence::None);
        assert!(llm.providers.is_empty());
        assert!(llm.is_unconfigured());
        assert_eq!(llm.schema_version, Some(LLM_SCHEMA_VERSION));
    }

    #[test]
    fn migrate_llm_fills_per_alias_default_base_url() {
        let host = crate::consts::HOST_GATEWAY_ALIAS;
        for (alias, port) in [
            ("ollama", 11434),
            ("lmstudio", 1234),
            ("llamacpp", 8080),
            ("local", 11434),
        ] {
            let mut llm = LlmConfig {
                provider: Some(alias.into()),
                model: Some("m".into()),
                ..Default::default()
            };
            migrate_llm(&mut llm, AnthropicEvidence::None);
            let entry = llm.active_provider().expect("active entry");
            assert_eq!(
                entry.base_url.as_deref(),
                Some(format!("http://{host}:{port}").as_str()),
                "alias '{alias}'"
            );
        }
    }

    #[test]
    fn migrate_llm_keeps_explicit_base_url_over_alias_default() {
        let mut llm = LlmConfig {
            provider: Some("lmstudio".into()),
            base_url: Some("http://192.168.1.5:9999".into()),
            ..Default::default()
        };
        migrate_llm(&mut llm, AnthropicEvidence::None);
        assert_eq!(
            llm.active_provider().unwrap().base_url.as_deref(),
            Some("http://192.168.1.5:9999")
        );
    }

    #[test]
    fn anthropic_evidence_detect_precedence_and_absence() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            AnthropicEvidence::detect_in(dir.path(), "p"),
            AnthropicEvidence::None
        );
        let home = dir
            .path()
            .join(crate::consts::CLAUDE_HOME_SUBDIR)
            .join("p")
            .join(".claude");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join(".credentials.json"), "{}").unwrap();
        assert_eq!(
            AnthropicEvidence::detect_in(dir.path(), "p"),
            AnthropicEvidence::Oauth
        );
        speedwave_secret_store::SecretStore::open(dir.path())
            .unwrap()
            .write(
                &speedwave_secret_store::SecretName::anthropic_api_key("p").unwrap(),
                "k",
            )
            .unwrap();
        assert_eq!(
            AnthropicEvidence::detect_in(dir.path(), "p"),
            AnthropicEvidence::ApiKey,
            "api key beats oauth"
        );
    }

    #[test]
    fn a_legacy_model_of_the_user_does_not_replace_the_repository_model_suggestion() {
        let local = LlmProviderEntry {
            id: "local".into(),
            kind: LlmProviderKind::Local,
            base_url: Some("http://host.docker.internal:1234".into()),
            model: None,
            has_api_key: false,
            context_tokens: None,
            has_custom_headers: false,
        };
        let settings = settings_with_llm(LlmConfig {
            schema_version: Some(LLM_SCHEMA_VERSION),
            providers: vec![local],
            active: Some(LlmActive {
                provider_id: "local".into(),
                model: None,
            }),
            model: Some("legacy-user-model".into()),
            ..Default::default()
        });
        let tmp = tempfile::tempdir().unwrap();
        let (claude, _) = resolve_from(ResolveInputs {
            repo_model: Some("qwen2.5-coder".into()),
            ..resolve_inputs(
                tmp.path(),
                &MachineSettings::default(),
                &settings,
                &Limits::default(),
            )
        })
        .unwrap();
        assert_eq!(
            claude.llm.effective_active_model().as_deref(),
            Some("qwen2.5-coder")
        );
    }

    #[test]
    fn repo_model_suggestion_fills_modelless_active_entry() {
        let mut llm = LlmConfig {
            schema_version: Some(LLM_SCHEMA_VERSION),
            providers: vec![LlmProviderEntry {
                id: "local".into(),
                kind: LlmProviderKind::Local,
                base_url: Some("http://host.docker.internal:1234".into()),
                model: None,
                has_api_key: false,
                context_tokens: None,
                has_custom_headers: false,
            }],
            active: Some(LlmActive {
                provider_id: "local".into(),
                model: None,
            }),
            ..Default::default()
        };
        apply_repo_model_suggestion(&mut llm, Some("qwen2.5-coder".into()));
        assert_eq!(
            llm.effective_active_model().as_deref(),
            Some("qwen2.5-coder")
        );
        assert_eq!(
            llm.model.as_deref(),
            Some("qwen2.5-coder"),
            "flat mirror for the legacy renderer"
        );
    }

    #[test]
    fn repo_model_suggestion_never_overrides_entry_model() {
        let mut llm = LlmConfig {
            schema_version: Some(LLM_SCHEMA_VERSION),
            providers: vec![LlmProviderEntry {
                model: Some("claude-opus-4-6".into()),
                ..anthropic_entry()
            }],
            active: None,
            ..Default::default()
        };
        llm.set_active_to_anthropic();
        apply_repo_model_suggestion(&mut llm, Some("claude-haiku-4-5".into()));
        assert_eq!(
            llm.effective_active_model().as_deref(),
            Some("claude-opus-4-6")
        );
    }

    #[test]
    fn repo_model_suggestion_foreign_shape_ignored_under_anthropic() {
        let mut llm = LlmConfig::default();
        llm.set_active_to_anthropic();
        apply_repo_model_suggestion(&mut llm, Some("openrouter/z-ai/glm-5.2".into()));
        assert_eq!(llm.effective_active_model(), None);
        assert_eq!(llm.model, None);
    }

    #[test]
    fn repo_suggestion_ignored_for_anthropic() {
        let mut llm = LlmConfig::default();
        llm.set_active_to_anthropic();
        apply_repo_model_suggestion(&mut llm, Some("claude-opus-4-6".into()));
        assert_eq!(
            llm.effective_active_model(),
            None,
            "repo suggestion must not apply to an anthropic active entry"
        );
        assert_eq!(llm.model, None, "flat mirror must stay untouched too");
    }

    #[test]
    fn repo_suggestion_still_applies_for_local() {
        let mut llm = LlmConfig {
            schema_version: Some(LLM_SCHEMA_VERSION),
            providers: vec![LlmProviderEntry {
                id: "local".into(),
                kind: LlmProviderKind::Local,
                base_url: Some("http://host.docker.internal:1234".into()),
                model: None,
                has_api_key: false,
                context_tokens: None,
                has_custom_headers: false,
            }],
            active: Some(LlmActive {
                provider_id: "local".into(),
                model: None,
            }),
            ..Default::default()
        };
        apply_repo_model_suggestion(&mut llm, Some("llama3.3".into()));
        assert_eq!(
            llm.effective_active_model().as_deref(),
            Some("llama3.3"),
            "repo suggestion must still apply to a local active entry"
        );
    }

    #[test]
    fn repo_suggestion_still_applies_for_openrouter() {
        let mut llm = LlmConfig {
            schema_version: Some(LLM_SCHEMA_VERSION),
            providers: vec![LlmProviderEntry {
                id: "openrouter".into(),
                kind: LlmProviderKind::OpenRouter,
                base_url: None,
                model: None,
                has_api_key: true,
                context_tokens: None,
                has_custom_headers: false,
            }],
            active: Some(LlmActive {
                provider_id: "openrouter".into(),
                model: None,
            }),
            ..Default::default()
        };
        apply_repo_model_suggestion(&mut llm, Some("anthropic/claude-sonnet-5".into()));
        assert_eq!(
            llm.effective_active_model().as_deref(),
            Some("anthropic/claude-sonnet-5"),
            "repo suggestion must still apply to an openrouter active entry"
        );
    }

    #[test]
    fn repo_model_suggestion_noop_when_unconfigured() {
        let mut llm = LlmConfig::default();
        apply_repo_model_suggestion(&mut llm, Some("claude-opus-4-6".into()));
        assert!(llm.is_unconfigured());
        assert_eq!(llm.model, None);
    }

    #[test]
    fn test_roundtrip_openrouter_then_anthropic_does_not_poison_entry() {
        let or = LlmProviderEntry {
            id: "openrouter".into(),
            kind: LlmProviderKind::OpenRouter,
            base_url: None,
            model: Some("nex-agi/nex-n2-pro:free".into()),
            has_api_key: true,
            context_tokens: None,
            has_custom_headers: false,
        };
        let anthropic = LlmProviderEntry {
            id: "anthropic".into(),
            kind: LlmProviderKind::AnthropicOauth,
            base_url: None,
            model: None,
            has_api_key: false,
            context_tokens: None,
            has_custom_headers: false,
        };
        let mut llm = LlmConfig {
            schema_version: Some(LLM_SCHEMA_VERSION),
            providers: vec![anthropic, or],
            active: Some(LlmActive {
                provider_id: "openrouter".into(),
                model: Some("nex-agi/nex-n2-pro:free".into()),
            }),
            ..Default::default()
        };
        migrate_llm(&mut llm, AnthropicEvidence::None);
        assert_eq!(llm.model, None);

        llm.active = Some(LlmActive {
            provider_id: "anthropic".into(),
            model: None,
        });
        migrate_llm(&mut llm, AnthropicEvidence::None);

        let anthropic_entry = llm.providers.iter().find(|p| p.id == "anthropic").unwrap();
        assert_eq!(
            anthropic_entry.model, None,
            "anthropic entry must stay clean"
        );
        assert_eq!(
            llm.effective_active_model(),
            None,
            "no foreign model routed"
        );
        let or_entry = llm.providers.iter().find(|p| p.id == "openrouter").unwrap();
        assert_eq!(or_entry.model.as_deref(), Some("nex-agi/nex-n2-pro:free"));
    }

    #[test]
    fn test_migrate_llm_drops_invalid_provider_ids() {
        let mut llm = LlmConfig {
            schema_version: Some(LLM_SCHEMA_VERSION),
            providers: vec![
                LlmProviderEntry {
                    id: "Bad.Id".into(),
                    kind: LlmProviderKind::OpenRouter,
                    base_url: None,
                    model: None,
                    has_api_key: true,
                    context_tokens: None,
                    has_custom_headers: false,
                },
                LlmProviderEntry {
                    id: "good-id".into(),
                    kind: LlmProviderKind::OpenRouter,
                    base_url: None,
                    model: None,
                    has_api_key: true,
                    context_tokens: None,
                    has_custom_headers: false,
                },
            ],
            active: Some(LlmActive {
                provider_id: "Bad.Id".into(),
                model: Some("m".into()),
            }),
            ..Default::default()
        };
        migrate_llm(&mut llm, AnthropicEvidence::None);
        assert_eq!(llm.providers.len(), 1);
        assert_eq!(llm.providers[0].id, "good-id");
        assert_eq!(
            llm.active.as_ref().map(|a| a.provider_id.as_str()),
            Some("good-id"),
            "active must fall back to the surviving entry"
        );
    }

    #[test]
    fn test_v2_config_readable_by_v1_schema() {
        #[derive(serde::Deserialize)]
        struct LlmConfigV1 {
            provider: Option<String>,
            model: Option<String>,
            base_url: Option<String>,
        }

        let mut llm = LlmConfig {
            provider: Some("llamacpp".into()),
            model: Some("qwen3".into()),
            base_url: Some("http://host.docker.internal:9000".into()),
            ..Default::default()
        };
        migrate_llm(&mut llm, AnthropicEvidence::None);
        let json = serde_json::to_string(&llm).unwrap();
        let v1: LlmConfigV1 = serde_json::from_str(&json).expect("v1 must parse v2 output");
        assert_eq!(v1.provider.as_deref(), Some("local"));
        assert_eq!(v1.model.as_deref(), Some("qwen3"));
        assert_eq!(
            v1.base_url.as_deref(),
            Some("http://host.docker.internal:9000")
        );
    }

    #[test]
    fn a_model_without_a_provider_resolves_to_the_flat_model_only() {
        let tmp = tempfile::tempdir().unwrap();
        let settings = settings_with_llm(LlmConfig {
            model: Some("hacked-model".to_string()),
            ..Default::default()
        });
        let resolved = resolve_claude_for_test(tmp.path(), &MachineSettings::default(), &settings);
        assert_eq!(resolved.llm.base_url, None);
        assert_eq!(resolved.llm.model.as_deref(), Some("hacked-model"));
        assert!(resolved.llm.is_unconfigured());
    }

    #[test]
    fn test_repo_env_deny_is_case_insensitive() {
        assert!(repo_env_key_is_denied("ld_preload"));
        assert!(repo_env_key_is_denied("Anthropic_Base_Url"));
        assert!(!repo_env_key_is_denied("safe_var"));
    }

    #[test]
    fn test_user_env_can_set_anthropic_and_reserved_keys() {
        let tmp = tempfile::tempdir().unwrap();
        let settings = settings_with_env(&[
            ("ANTHROPIC_BASE_URL", "http://host.docker.internal:11434"),
            ("ANTHROPIC_AUTH_TOKEN", "sk-user"),
            ("NODE_OPTIONS", "--max-old-space-size=4096"),
        ]);
        let resolved = resolve_claude_for_test(tmp.path(), &MachineSettings::default(), &settings);
        assert_eq!(
            resolved.env.get("ANTHROPIC_BASE_URL"),
            Some(&"http://host.docker.internal:11434".to_string())
        );
        assert_eq!(
            resolved.env.get("ANTHROPIC_AUTH_TOKEN"),
            Some(&"sk-user".to_string())
        );
        assert_eq!(
            resolved.env.get("NODE_OPTIONS"),
            Some(&"--max-old-space-size=4096".to_string())
        );
    }

    #[test]
    fn test_repo_env_key_is_denied_covers_ssot() {
        for &k in crate::consts::RESERVED_ENV_KEYS {
            assert!(repo_env_key_is_denied(k), "RESERVED key {k} must be denied");
        }
        for &k in REPO_ENV_DENY_ANTHROPIC {
            assert!(
                repo_env_key_is_denied(k),
                "Anthropic key {k} must be denied"
            );
        }
        assert!(repo_env_key_is_denied("anthropic_api_key"));
        assert!(repo_env_key_is_denied("SPEEDWAVE_CALLER_TOKEN"));
        assert!(repo_env_key_is_denied(crate::telemetry_env::ENABLE_KEY));
        for f in crate::telemetry_env::TelemetryField::ALL {
            if let Some(k) = crate::telemetry_env::env_key_for(*f) {
                assert!(
                    repo_env_key_is_denied(k),
                    "telemetry key {k} must be denied"
                );
            }
        }
        assert!(repo_env_key_is_denied("otel_exporter_otlp_endpoint"));
        assert!(repo_env_key_is_denied(
            crate::defaults::MCP_DESCRIPTION_LENGTH_ENV
        ));
        assert!(!repo_env_key_is_denied("ANTHROPIC_MODEL"));
        assert!(!repo_env_key_is_denied("SAFE_VAR"));
    }

    #[test]
    fn repo_env_cannot_cut_the_hub_tool_descriptions() {
        assert!(repo_env_key_is_denied(
            "claude_code_max_mcp_description_length"
        ));
        assert!(!repo_env_key_is_denied("KEEP"));
    }

    #[test]
    fn repo_env_cannot_enable_or_redirect_telemetry() {
        assert!(repo_env_key_is_denied("CLAUDE_CODE_ENABLE_TELEMETRY"));
        assert!(repo_env_key_is_denied("OTEL_EXPORTER_OTLP_ENDPOINT"));
        assert!(repo_env_key_is_denied("OTEL_LOG_USER_PROMPTS"));
        assert!(!repo_env_key_is_denied("KEEP"));
    }

    fn make_ollama_settings(model: Option<&str>) -> ProjectSettings {
        settings_with_llm(LlmConfig {
            provider: Some("ollama".to_string()),
            model: model.map(|m| m.to_string()),
            base_url: Some("http://host.docker.internal:11434".to_string()),
            context_tokens: None,
            has_api_key: false,
            has_custom_headers: false,
            ..Default::default()
        })
    }

    #[test]
    fn resolve_never_replaces_prompt_or_pins_model_for_local_provider() {
        let tmp = tempfile::tempdir().unwrap();
        let settings = make_ollama_settings(Some("llama3.3"));
        let resolved = resolve_claude_for_test(tmp.path(), &MachineSettings::default(), &settings);
        let flags = &resolved.flags;
        for forbidden in ["--system-prompt-file", "--model"] {
            assert!(
                !flags.iter().any(|f| f == forbidden),
                "must not inject {forbidden} for local provider; flags: {flags:?}"
            );
        }
    }

    #[test]
    fn resolve_injects_skills_nudge_and_dynamic_section_exclusion_for_local_provider() {
        let tmp = tempfile::tempdir().unwrap();
        let settings = make_ollama_settings(Some("llama3.3"));
        let resolved = resolve_claude_for_test(tmp.path(), &MachineSettings::default(), &settings);
        let flags = &resolved.flags;
        assert!(
            flags
                .iter()
                .any(|f| f == "--exclude-dynamic-system-prompt-sections"),
            "local provider must get the dynamic-section exclusion; flags: {flags:?}"
        );
        let pos = flags
            .iter()
            .position(|f| f == "--append-system-prompt")
            .unwrap_or_else(|| panic!("expected --append-system-prompt; flags: {flags:?}"));
        assert_eq!(
            flags.get(pos + 1).map(String::as_str),
            Some(crate::prompts::local_llm_skills_nudge()),
            "append flag must carry the skills nudge as its value"
        );
    }

    #[test]
    fn resolve_injects_no_local_only_flags_for_openrouter_provider() {
        let tmp = tempfile::tempdir().unwrap();
        let settings = settings_with_llm(LlmConfig {
            schema_version: Some(LLM_SCHEMA_VERSION),
            providers: vec![LlmProviderEntry {
                id: "openrouter".to_string(),
                kind: LlmProviderKind::OpenRouter,
                base_url: None,
                model: Some("qwen/qwen3-coder".to_string()),
                has_api_key: true,
                context_tokens: None,
                has_custom_headers: false,
            }],
            active: Some(LlmActive {
                provider_id: "openrouter".to_string(),
                model: None,
            }),
            ..Default::default()
        });
        let resolved = resolve_claude_for_test(tmp.path(), &MachineSettings::default(), &settings);
        let flags = &resolved.flags;
        for forbidden in [
            "--append-system-prompt",
            "--exclude-dynamic-system-prompt-sections",
        ] {
            assert!(
                !flags.iter().any(|f| f == forbidden),
                "must not inject {forbidden} for openrouter provider; flags: {flags:?}"
            );
        }
    }

    #[test]
    fn resolve_injects_no_local_only_flags_when_local_entry_present_but_inactive() {
        let tmp = tempfile::tempdir().unwrap();
        let settings = settings_with_llm(LlmConfig {
            schema_version: Some(LLM_SCHEMA_VERSION),
            providers: vec![
                LlmProviderEntry {
                    id: "ollama".to_string(),
                    kind: LlmProviderKind::Local,
                    base_url: Some("http://host.docker.internal:11434".to_string()),
                    model: Some("llama3.3".to_string()),
                    has_api_key: false,
                    context_tokens: None,
                    has_custom_headers: false,
                },
                LlmProviderEntry {
                    id: "openrouter".to_string(),
                    kind: LlmProviderKind::OpenRouter,
                    base_url: None,
                    model: Some("qwen/qwen3-coder".to_string()),
                    has_api_key: true,
                    context_tokens: None,
                    has_custom_headers: false,
                },
            ],
            active: Some(LlmActive {
                provider_id: "openrouter".to_string(),
                model: None,
            }),
            ..Default::default()
        });
        let resolved = resolve_claude_for_test(tmp.path(), &MachineSettings::default(), &settings);
        let flags = &resolved.flags;
        for forbidden in [
            "--append-system-prompt",
            "--exclude-dynamic-system-prompt-sections",
        ] {
            assert!(
                !flags.iter().any(|f| f == forbidden),
                "inactive Local entry must not inject {forbidden}; flags: {flags:?}"
            );
        }
    }

    #[test]
    fn resolve_injects_local_only_flags_when_active_local_coexists_with_other_provider() {
        let tmp = tempfile::tempdir().unwrap();
        let settings = settings_with_llm(LlmConfig {
            schema_version: Some(LLM_SCHEMA_VERSION),
            providers: vec![
                LlmProviderEntry {
                    id: "openrouter".to_string(),
                    kind: LlmProviderKind::OpenRouter,
                    base_url: None,
                    model: Some("qwen/qwen3-coder".to_string()),
                    has_api_key: true,
                    context_tokens: None,
                    has_custom_headers: false,
                },
                LlmProviderEntry {
                    id: "ollama".to_string(),
                    kind: LlmProviderKind::Local,
                    base_url: Some("http://host.docker.internal:11434".to_string()),
                    model: Some("llama3.3".to_string()),
                    has_api_key: false,
                    context_tokens: None,
                    has_custom_headers: false,
                },
            ],
            active: Some(LlmActive {
                provider_id: "ollama".to_string(),
                model: None,
            }),
            ..Default::default()
        });
        let resolved = resolve_claude_for_test(tmp.path(), &MachineSettings::default(), &settings);
        let flags = &resolved.flags;
        assert!(
            flags
                .iter()
                .any(|f| f == "--exclude-dynamic-system-prompt-sections"),
            "active Local entry must get the dynamic-section exclusion even with a sibling provider; flags: {flags:?}"
        );
        let pos = flags
            .iter()
            .position(|f| f == "--append-system-prompt")
            .unwrap_or_else(|| panic!("expected --append-system-prompt; flags: {flags:?}"));
        assert_eq!(
            flags.get(pos + 1).map(String::as_str),
            Some(crate::prompts::local_llm_skills_nudge()),
            "append flag must carry the skills nudge as its value"
        );
    }

    #[test]
    fn resolve_does_not_inject_provider_specific_flags_for_anthropic() {
        let tmp = tempfile::tempdir().unwrap();
        let settings = settings_with_llm(LlmConfig {
            provider: Some("anthropic".to_string()),
            model: None,
            base_url: None,
            context_tokens: None,
            has_api_key: false,
            has_custom_headers: false,
            ..Default::default()
        });
        let resolved = resolve_claude_for_test(tmp.path(), &MachineSettings::default(), &settings);
        let flags = &resolved.flags;
        for forbidden in [
            "--system-prompt-file",
            "--append-system-prompt",
            "--model",
            "--exclude-dynamic-system-prompt-sections",
        ] {
            assert!(
                !flags.iter().any(|f| f == forbidden),
                "must not inject {forbidden} for anthropic provider; flags: {flags:?}"
            );
        }
    }

    fn assert_all_integrations_disabled(r: &ResolvedIntegrationsConfig) {
        assert!(!r.slack, "slack should be disabled");
        assert!(!r.sharepoint, "sharepoint should be disabled");
        assert!(!r.redmine, "redmine should be disabled");
        assert!(!r.gitlab, "gitlab should be disabled");
        assert!(!r.github, "github should be disabled");
        assert!(!r.atlassian, "atlassian should be disabled");
        assert!(!r.office, "office should be disabled");
        assert!(!r.playwright, "playwright should be disabled");
        assert!(!r.os_reminders, "os_reminders should be disabled");
        assert!(!r.os_calendar, "os_calendar should be disabled");
        assert!(!r.os_mail, "os_mail should be disabled");
        assert!(!r.os_notes, "os_notes should be disabled");
        assert!(!r.browser, "browser should be disabled");
    }

    #[test]
    fn test_default_integrations_all_disabled() {
        let resolved = ResolvedIntegrationsConfig::default();
        assert_all_integrations_disabled(&resolved);
    }

    #[test]
    fn test_apply_integrations_layer_propagates_every_toggleable_service() {
        for svc in crate::consts::TOGGLEABLE_MCP_SERVICES {
            let mut layer = IntegrationsConfig::default();
            assert!(
                layer.set_service(
                    svc.config_key,
                    IntegrationConfig {
                        enabled: Some(true),
                        ..Default::default()
                    }
                ),
                "IntegrationsConfig::set_service does not know '{}'",
                svc.config_key
            );

            let mut resolved = ResolvedIntegrationsConfig::default();
            apply_integrations_layer(&mut resolved, &layer);

            let enabled = resolved
                .is_service_enabled(svc.config_key)
                .unwrap_or_else(|| {
                    panic!(
                        "ResolvedIntegrationsConfig::is_service_enabled returns None for '{}'",
                        svc.config_key
                    )
                });
            assert!(
                enabled,
                "apply_integrations_layer did not propagate '{}' → compose emitter will skip it",
                svc.config_key
            );
        }
    }

    #[test]
    fn test_existing_integrations_config_accepts_new_integration() {
        let legacy_json = r#"{
            "slack": {"enabled": true},
            "redmine": {"enabled": false},
            "os": null
        }"#;
        let mut integrations: IntegrationsConfig = serde_json::from_str(legacy_json).unwrap();
        assert!(integrations.playwright.is_none());
        assert_eq!(
            integrations.slack.as_ref().unwrap().enabled,
            Some(true),
            "legacy slack setting must survive deserialisation"
        );

        assert!(integrations.set_service(
            "playwright",
            IntegrationConfig {
                enabled: Some(true),
                ..Default::default()
            },
        ));

        let json = serde_json::to_string(&integrations).unwrap();
        let reloaded: IntegrationsConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(
            reloaded.playwright.as_ref().and_then(|c| c.enabled),
            Some(true),
            "playwright toggle must persist after upgrade, enable, serialize and parse"
        );
        assert_eq!(
            reloaded.slack.as_ref().unwrap().enabled,
            Some(true),
            "existing slack setting must still be present after the round trip"
        );
    }

    #[test]
    fn test_integrations_serde_roundtrip() {
        let config = IntegrationsConfig {
            slack: Some(IntegrationConfig {
                enabled: Some(false),
                ..Default::default()
            }),
            sharepoint: None,
            redmine: Some(IntegrationConfig {
                enabled: Some(true),
                ..Default::default()
            }),
            gitlab: None,
            github: None,
            atlassian: None,
            office: None,
            playwright: None,
            context7: None,
            browser: None,
            os: Some(OsIntegrationsConfig {
                reminders: Some(IntegrationConfig {
                    enabled: Some(false),
                    ..Default::default()
                }),
                calendar: None,
                mail: None,
                notes: None,
            }),
            plugins: None,
            slack_message_footer: None,
        };
        let json = serde_json::to_string(&config).unwrap();
        let parsed: IntegrationsConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.slack.unwrap().enabled, Some(false));
        assert_eq!(parsed.redmine.unwrap().enabled, Some(true));
        assert_eq!(parsed.os.unwrap().reminders.unwrap().enabled, Some(false));
    }

    #[test]
    fn test_resolve_integrations_defaults_without_config() {
        let tmp = tempfile::tempdir().unwrap();
        let resolved = resolve_integrations_for_test(
            tmp.path(),
            &MachineSettings::default(),
            &ProjectSettings::default(),
        );
        assert_all_integrations_disabled(&resolved);
    }

    #[test]
    fn test_legacy_host_exec_key_is_ignored() {
        let raw = r#"{
            "integrations": {
                "hostExec": {
                    "enabled": true,
                    "commands": [
                        { "name": "build", "exec": "./gradlew", "args": ["build"] }
                    ]
                },
                "slack": { "enabled": true }
            }
        }"#;
        let integrations: IntegrationsConfig = serde_json::from_str::<serde_json::Value>(raw)
            .and_then(|v| serde_json::from_value(v["integrations"].clone()))
            .expect("legacy hostExec block must parse-and-drop, not error");

        let mut resolved = ResolvedIntegrationsConfig::default();
        apply_integrations_layer(&mut resolved, &integrations);
        assert!(resolved.slack, "slack toggle still resolves");
        assert!(
            resolved.plugins.is_empty(),
            "legacy hostExec must not leak into any resolved toggle"
        );
    }

    fn browser_fixture(browser: &str) -> (MachineSettings, ProjectSettings) {
        let machine: MachineSettings =
            serde_json::from_str(r#"{"ui":{"features":{"browser":true}}}"#).unwrap();
        let settings: ProjectSettings =
            serde_json::from_str(&format!(r#"{{"integrations":{{"browser":{browser}}}}}"#))
                .unwrap();
        (machine, settings)
    }

    #[test]
    fn browser_resolves_from_the_user_layer() {
        let tmp = tempfile::tempdir().unwrap();
        let (machine, on) = browser_fixture(r#"{"enabled":true}"#);
        assert!(resolve_integrations_for_test(tmp.path(), &machine, &on).browser);
        let (machine, off) = browser_fixture(r#"{"enabled":false}"#);
        assert!(!resolve_integrations_for_test(tmp.path(), &machine, &off).browser);
        let (machine, unset) = browser_fixture("{}");
        assert!(!resolve_integrations_for_test(tmp.path(), &machine, &unset).browser);
    }

    #[test]
    fn the_browser_stays_off_while_its_feature_flag_is_off() {
        let tmp = tempfile::tempdir().unwrap();
        let (mut machine, settings) = browser_fixture(r#"{"enabled":true}"#);
        machine.set_feature_enabled(Feature::Browser, false);
        assert!(!resolve_integrations_for_test(tmp.path(), &machine, &settings).browser);
    }

    #[test]
    fn set_service_toggles_the_browser_and_keeps_its_access() {
        use speedwave_access_policy::AccessMode::ReadOnly;
        let mut integrations = IntegrationsConfig::default();
        assert!(integrations.set_access("browser", ReadOnly));
        assert!(integrations.set_service(
            "browser",
            IntegrationConfig {
                enabled: Some(true),
                ..Default::default()
            }
        ));
        let stored = integrations.browser.clone().unwrap();
        assert_eq!(stored.enabled, Some(true));
        assert_eq!(stored.access, ReadOnly);

        let mut resolved = ResolvedIntegrationsConfig::default();
        apply_integrations_layer(&mut resolved, &integrations);
        assert!(resolved.browser);
        assert_eq!(resolved.is_service_enabled("browser"), Some(true));

        integrations.set_service(
            "browser",
            IntegrationConfig {
                enabled: Some(false),
                ..Default::default()
            },
        );
        let mut resolved = ResolvedIntegrationsConfig::default();
        apply_integrations_layer(&mut resolved, &integrations);
        assert!(!resolved.browser);
        assert_eq!(integrations.access_of("browser"), ReadOnly);
    }

    #[test]
    fn an_unset_browser_entry_is_not_written() {
        let json = serde_json::to_string(&IntegrationsConfig::default()).unwrap();
        assert!(!json.contains("browser"), "{json}");
        let mut integrations = IntegrationsConfig::default();
        integrations.set_service(
            "browser",
            IntegrationConfig {
                enabled: Some(true),
                ..Default::default()
            },
        );
        let json = serde_json::to_string(&integrations).unwrap();
        let back: IntegrationsConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(back.browser.unwrap().enabled, Some(true));
    }

    fn browse_settings() -> BrowserSettings {
        serde_json::from_value(serde_json::json!({
            "level": "browse",
            "sites": "ask",
            "allowlist": [{"site": "https://example.com", "build_urls": true}],
            "screenshot": true,
        }))
        .unwrap()
    }

    #[test]
    fn browser_settings_sit_next_to_enabled_and_access_and_survive_a_round_trip() {
        use speedwave_access_policy::AccessMode::ReadOnly;
        let tmp = tempfile::tempdir().unwrap();
        let (machine, mut settings) = browser_fixture(r#"{"enabled":true,"access":"read_only"}"#);
        let integrations = settings.integrations.as_mut().unwrap();
        assert_eq!(integrations.browser_settings(), BrowserSettings::default());
        assert!(!integrations.browser_settings().screenshot);
        assert!(!IntegrationsConfig::default().browser_settings().screenshot);
        integrations.set_browser_settings(browse_settings());

        let raw = serde_json::to_value(&settings).unwrap();
        let slot = &raw["integrations"]["browser"];
        assert_eq!(slot["enabled"], true);
        assert_eq!(slot["access"], "read_only");
        assert_eq!(slot["level"], "browse");
        assert_eq!(slot["sites"], "ask");
        assert_eq!(slot["allowlist"][0]["site"], "https://example.com");
        assert_eq!(slot["screenshot"], true);

        let back: ProjectSettings = serde_json::from_value(raw).unwrap();
        let integrations = back.integrations.as_ref().unwrap();
        assert_eq!(integrations.browser_settings(), browse_settings());
        assert_eq!(integrations.access_of("browser"), ReadOnly);
        assert!(resolve_integrations_for_test(tmp.path(), &machine, &back).browser);
    }

    #[test]
    fn toggling_and_access_changes_keep_the_browser_settings() {
        use speedwave_access_policy::AccessMode::{Full, ReadOnly};
        let mut integrations = IntegrationsConfig::default();
        integrations.set_browser_settings(browse_settings());
        integrations.set_service(
            "browser",
            IntegrationConfig {
                enabled: Some(true),
                access: Full,
            },
        );
        assert!(integrations.set_access("browser", ReadOnly));
        integrations.set_service(
            "browser",
            IntegrationConfig {
                enabled: Some(false),
                access: Full,
            },
        );
        let stored = integrations.browser.clone().unwrap();
        assert_eq!(stored.enabled, Some(false));
        assert_eq!(stored.access, ReadOnly);
        assert_eq!(stored.settings, browse_settings());
    }

    #[test]
    fn browser_is_not_a_container_service() {
        assert!(crate::consts::find_mcp_service("browser").is_none());
        assert!(!crate::consts::TOGGLEABLE_OS_SERVICES
            .iter()
            .any(|svc| svc.config_key == "browser"));
    }

    #[test]
    fn test_resolve_integrations_os_granular_disable() {
        let settings = settings_with_integrations(IntegrationsConfig {
            os: Some(OsIntegrationsConfig {
                reminders: Some(IntegrationConfig {
                    enabled: Some(false),
                    ..Default::default()
                }),
                calendar: None,
                mail: Some(IntegrationConfig {
                    enabled: Some(false),
                    ..Default::default()
                }),
                notes: None,
            }),
            ..Default::default()
        });

        let tmp = tempfile::tempdir().unwrap();
        let resolved =
            resolve_integrations_for_test(tmp.path(), &MachineSettings::default(), &settings);
        assert!(!resolved.os_reminders);
        assert!(!resolved.os_calendar);
        assert!(!resolved.os_mail);
        assert!(!resolved.os_notes);
    }

    #[test]
    fn test_resolve_user_override_enables_single_service() {
        let settings = settings_with_integrations(IntegrationsConfig {
            slack: Some(IntegrationConfig {
                enabled: Some(true),
                ..Default::default()
            }),
            ..Default::default()
        });

        let tmp = tempfile::tempdir().unwrap();
        let resolved =
            resolve_integrations_for_test(tmp.path(), &MachineSettings::default(), &settings);
        assert!(resolved.slack);
        assert!(!resolved.sharepoint);
        assert!(!resolved.redmine);
        assert!(!resolved.gitlab);
        assert!(!resolved.os_reminders);
        assert!(!resolved.os_calendar);
        assert!(!resolved.os_mail);
        assert!(!resolved.os_notes);
    }

    #[test]
    fn test_integrations_is_peer_to_claude_not_nested() {
        let json = r#"{
            "claude": { "env": { "KEY": "val" } },
            "integrations": { "slack": { "enabled": false } }
        }"#;
        let settings: ProjectSettings = serde_json::from_str(json).unwrap();
        assert!(settings.claude.is_some());
        assert!(settings.integrations.is_some());
        assert_eq!(
            settings.integrations.unwrap().slack.unwrap().enabled,
            Some(false)
        );
    }

    #[test]
    fn test_any_os_enabled_all_disabled() {
        let r = ResolvedIntegrationsConfig::default();
        assert!(!r.any_os_enabled());
    }

    #[test]
    fn test_any_os_enabled_one_enabled() {
        let r = ResolvedIntegrationsConfig {
            os_calendar: true,
            ..Default::default()
        };
        assert!(r.any_os_enabled());
    }

    #[test]
    fn test_any_os_enabled_ignores_non_os() {
        let r = ResolvedIntegrationsConfig {
            slack: true,
            ..Default::default()
        };
        assert!(!r.any_os_enabled());
    }

    #[test]
    fn test_is_service_enabled_known_keys() {
        let r = ResolvedIntegrationsConfig {
            slack: true,
            gitlab: false,
            github: false,
            atlassian: false,
            office: false,
            ..Default::default()
        };
        assert_eq!(r.is_service_enabled("slack"), Some(true));
        assert_eq!(r.is_service_enabled("sharepoint"), Some(false));
        assert_eq!(r.is_service_enabled("redmine"), Some(false));
        assert_eq!(r.is_service_enabled("gitlab"), Some(false));
        assert_eq!(r.is_service_enabled("github"), Some(false));
        assert_eq!(r.is_service_enabled("atlassian"), Some(false));
        assert_eq!(r.is_service_enabled("office"), Some(false));
    }

    #[test]
    fn test_is_service_enabled_unknown_key() {
        let r = ResolvedIntegrationsConfig::default();
        assert_eq!(r.is_service_enabled("unknown"), None);
        assert_eq!(r.is_service_enabled("os_reminders"), None);
    }

    #[test]
    fn project_settings_without_policy_field_load_as_none() {
        let settings: ProjectSettings = serde_json::from_str("{}").unwrap();
        assert!(settings.policy.is_none());
    }

    #[test]
    fn detector_switch_round_trips_and_is_absent_when_unset() {
        let cfg: PiiPolicyUserConfig =
            serde_json::from_str(r#"{"policies":["gdpr-art32"],"pii_ner_enabled":true}"#).unwrap();
        assert_eq!(cfg.pii_ner_enabled, Some(true));
        assert_eq!(
            serde_json::to_string(&cfg).unwrap(),
            r#"{"policies":["gdpr-art32"],"custom_policies":[],"pii_ner_enabled":true}"#
        );

        let off: PiiPolicyUserConfig =
            serde_json::from_str(r#"{"pii_ner_enabled":false}"#).unwrap();
        assert_eq!(off.pii_ner_enabled, Some(false));
        assert!(off.policies.is_empty());

        let unset: PiiPolicyUserConfig =
            serde_json::from_str(r#"{"policies":["gdpr-art32"]}"#).unwrap();
        assert_eq!(unset.pii_ner_enabled, None);
        assert_eq!(
            serde_json::to_string(&unset).unwrap(),
            r#"{"policies":["gdpr-art32"],"custom_policies":[]}"#
        );
    }

    #[test]
    fn detector_switch_is_a_v2_field_and_v1_configs_leave_it_unset() {
        let migrated: PiiPolicyUserConfig =
            serde_json::from_str(r#"{"template_id":"gdpr-art32"}"#).unwrap();
        assert_eq!(migrated.pii_ner_enabled, None);

        let mixed = serde_json::from_str::<PiiPolicyUserConfig>(
            r#"{"template_id":"gdpr-art32","pii_ner_enabled":true}"#,
        );
        assert!(mixed.is_err());
    }

    #[test]
    fn migrates_v1_template_id_only_to_a_single_policy_id() {
        let cfg: PiiPolicyUserConfig =
            serde_json::from_str(r#"{"template_id": "gdpr-art32"}"#).unwrap();
        assert_eq!(cfg.policies, vec!["gdpr-art32".to_string()]);
        assert!(cfg.custom_policies.is_empty());
    }

    #[test]
    fn migrates_v1_custom_mode_to_a_synthesized_custom_policy() {
        let json = r#"{
            "categories": {
                "EMAIL": false, "PHONE_PL": true, "PESEL": true, "NIP": true,
                "IBAN": true, "CARD": true, "API_KEY": true, "SENSITIVE_FIELD": true
            },
            "custom_patterns": [{
                "id": "EMPLOYEE_ID", "displayName": "Employee ID",
                "pattern": "\\bEMP-\\d{4,8}\\b", "caseInsensitive": false, "forced": true
            }],
            "sensitive_keys": {"add": ["salary"], "remove": []}
        }"#;
        let cfg: PiiPolicyUserConfig = serde_json::from_str(json).unwrap();
        assert_eq!(cfg.policies, vec!["custom".to_string()]);
        assert_eq!(cfg.custom_policies.len(), 1);
        let def = &cfg.custom_policies[0];
        assert_eq!(def.id, "custom");
        assert!(!def.categories["EMAIL"].tokenize);
        assert!(def.categories["PHONE_PL"].tokenize);
        assert!(!def.categories.contains_key("SENSITIVE_FIELD"));
        assert_eq!(def.rules.len(), 1);
        assert_eq!(def.rules[0].id, "EMPLOYEE_ID");
        assert_eq!(def.rules[0].patterns, vec![r"\bEMP-\d{4,8}\b".to_string()]);
        assert!(def.rules[0].tokenize);
        assert!(!def.rules[0].log);
        assert!(def.keywords.is_empty());
    }

    #[test]
    fn migrates_v1_empty_config_to_default() {
        let cfg: PiiPolicyUserConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(cfg, PiiPolicyUserConfig::default());
        assert!(cfg.policies.is_empty());
        assert!(cfg.custom_policies.is_empty());
    }

    #[test]
    fn migration_ignores_old_limits_field() {
        let cfg: PiiPolicyUserConfig = serde_json::from_str(
            r#"{"template_id": "strict", "limits": {"maxTokens": 5, "ttlMs": 10}}"#,
        )
        .unwrap();
        assert_eq!(cfg.policies, vec!["strict".to_string()]);
    }

    #[test]
    fn v2_shape_parses_directly() {
        let json = r#"{"policies": ["strict", "custom"], "custom_policies": [{
            "id": "custom", "name": "Custom",
            "categories": {
                "EMAIL": {"tokenize": true, "log": false}, "PHONE_PL": {"tokenize": true, "log": false}
            },
            "rules": [],
            "keywords": []
        }]}"#;
        let cfg: PiiPolicyUserConfig = serde_json::from_str(json).unwrap();
        assert_eq!(
            cfg.policies,
            vec!["strict".to_string(), "custom".to_string()]
        );
        assert_eq!(cfg.custom_policies.len(), 1);
        assert_eq!(cfg.custom_policies[0].id, "custom");
    }

    #[test]
    fn mixed_v1_and_v2_keys_is_a_hard_error() {
        let json = r#"{"policies": ["strict"], "template_id": "gdpr-art32"}"#;
        assert!(serde_json::from_str::<PiiPolicyUserConfig>(json).is_err());
    }

    #[test]
    fn user_policy_selection_reaches_resolved_pii_policy() {
        let tmp = tempfile::tempdir().unwrap();
        let settings = ProjectSettings {
            policy: Some(PiiPolicyUserConfig {
                policies: vec!["gdpr-art32".to_string()],
                ..Default::default()
            }),
            ..Default::default()
        };
        let claude = resolve_claude_for_test(tmp.path(), &MachineSettings::default(), &settings);
        let resolved = claude.pii_policy.unwrap();
        assert!(!resolved.rules.iter().any(|r| r.id == "API_KEY"));
        assert_eq!(
            resolved.source,
            crate::pii_policy::ResolvedPiiPolicySource {
                policies: vec!["gdpr-art32".to_string()],
                forced: Vec::new(),
            }
        );
    }

    #[test]
    fn a_config_without_a_policy_resolves_the_empty_pii_policy() {
        let tmp = tempfile::tempdir().unwrap();
        let claude = resolve_claude_for_test(
            tmp.path(),
            &MachineSettings::default(),
            &ProjectSettings::default(),
        );
        let resolved = claude.pii_policy.unwrap();
        assert!(resolved.rules.is_empty());
        assert!(resolved.keywords.is_empty());
        assert!(!claude.pii_ner_enabled);
    }

    #[test]
    fn an_unknown_user_policy_id_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let settings = ProjectSettings {
            policy: Some(PiiPolicyUserConfig {
                policies: vec!["no-such-policy".to_string()],
                ..Default::default()
            }),
            ..Default::default()
        };
        let claude = resolve_claude_for_test(tmp.path(), &MachineSettings::default(), &settings);
        let err = claude.pii_policy.unwrap_err();
        assert!(err.contains("no-such-policy"), "{err}");
    }

    fn resolved_access(
        dir: &Path,
        read_only: bool,
        read_only_locked: bool,
    ) -> speedwave_access_policy::AccessPolicy {
        let settings = ProjectSettings {
            read_only,
            ..Default::default()
        };
        resolve_managed_for_test(
            dir,
            &settings,
            None,
            read_only_locked,
            false,
            &Limits::default(),
        )
        .access
    }

    #[test]
    fn project_settings_without_a_read_only_field_mean_off() {
        let settings: ProjectSettings = serde_json::from_str("{}").unwrap();
        assert!(!settings.read_only);
    }

    #[test]
    fn project_settings_store_the_read_only_switch_only_while_on() {
        let off = serde_json::to_value(ProjectSettings::default()).unwrap();
        assert!(off.get("read_only").is_none());
        let on = serde_json::to_value(ProjectSettings {
            read_only: true,
            ..Default::default()
        })
        .unwrap();
        assert_eq!(on["read_only"], true);
    }

    #[test]
    fn resolved_access_is_full_by_default() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(
            resolved_access(tmp.path(), false, false),
            speedwave_access_policy::AccessPolicy::default()
        );
    }

    #[test]
    fn project_switch_reaches_resolved_access() {
        let tmp = tempfile::tempdir().unwrap();
        let access = resolved_access(tmp.path(), true, false);
        assert_eq!(
            access.default,
            speedwave_access_policy::AccessMode::ReadOnly
        );
    }

    #[test]
    fn managed_read_only_reaches_resolved_access_over_an_off_project_switch() {
        let tmp = tempfile::tempdir().unwrap();
        let access = resolved_access(tmp.path(), false, true);
        assert_eq!(
            access.default,
            speedwave_access_policy::AccessMode::ReadOnly
        );
    }

    #[test]
    fn mdm_llm_egress_reaches_the_resolved_config() {
        let tmp = tempfile::tempdir().unwrap();
        let claude = resolve_managed_for_test(
            tmp.path(),
            &ProjectSettings::default(),
            None,
            false,
            false,
            &limits_with_egress(),
        );
        let egress = claude.llm_egress.unwrap();
        assert_eq!(egress.base_url(), "https://gw.example/a");
    }

    #[test]
    fn without_an_egress_limit_the_resolved_config_has_no_gateway() {
        let tmp = tempfile::tempdir().unwrap();
        let claude = resolve_managed_for_test(
            tmp.path(),
            &ProjectSettings::default(),
            None,
            false,
            false,
            &Limits::default(),
        );
        assert!(claude.llm_egress.is_none());
    }

    fn llm_provider(id: &str, kind: LlmProviderKind) -> LlmProviderEntry {
        LlmProviderEntry {
            id: id.to_string(),
            kind,
            base_url: (kind == LlmProviderKind::Local).then(|| "http://localhost:1234".to_string()),
            model: (!kind.is_anthropic()).then(|| "some-model".to_string()),
            has_api_key: false,
            context_tokens: None,
            has_custom_headers: false,
        }
    }

    fn llm_with_active(providers: Vec<LlmProviderEntry>, active: Option<&str>) -> LlmConfig {
        LlmConfig {
            schema_version: Some(LLM_SCHEMA_VERSION),
            providers,
            active: active.map(|id| LlmActive {
                provider_id: id.to_string(),
                model: None,
            }),
            ..Default::default()
        }
    }

    fn resolved_llm(dir: &Path, stored: LlmConfig, policy: bool) -> ResolvedClaudeConfig {
        let limits = if policy {
            limits_with_egress()
        } else {
            Limits::default()
        };
        resolve_managed_for_test(dir, &settings_with_llm(stored), None, false, false, &limits)
    }

    fn provider_ids(llm: &LlmConfig) -> Vec<&str> {
        llm.providers.iter().map(|p| p.id.as_str()).collect()
    }

    #[test]
    fn under_the_egress_policy_an_active_anthropic_subscription_stays_active() {
        let tmp = tempfile::tempdir().unwrap();
        let stored = llm_with_active(
            vec![
                llm_provider("anthropic", LlmProviderKind::AnthropicOauth),
                llm_provider("openrouter", LlmProviderKind::OpenRouter),
            ],
            Some("anthropic"),
        );
        let llm = resolved_llm(tmp.path(), stored, true).llm;
        assert_eq!(provider_ids(&llm), vec!["anthropic"]);
        assert_eq!(
            llm.active_provider().map(|p| p.kind),
            Some(LlmProviderKind::AnthropicOauth)
        );
    }

    #[test]
    fn under_the_egress_policy_an_active_anthropic_api_key_stays_active() {
        let tmp = tempfile::tempdir().unwrap();
        let stored = llm_with_active(
            vec![llm_provider("anthropic", LlmProviderKind::AnthropicApiKey)],
            Some("anthropic"),
        );
        let llm = resolved_llm(tmp.path(), stored, true).llm;
        assert_eq!(
            llm.active_provider().map(|p| p.kind),
            Some(LlmProviderKind::AnthropicApiKey)
        );
    }

    #[test]
    fn under_the_egress_policy_an_active_openrouter_leaves_no_active_provider() {
        let tmp = tempfile::tempdir().unwrap();
        let stored = llm_with_active(
            vec![
                llm_provider("anthropic", LlmProviderKind::AnthropicOauth),
                llm_provider("openrouter", LlmProviderKind::OpenRouter),
            ],
            Some("openrouter"),
        );
        let llm = resolved_llm(tmp.path(), stored, true).llm;
        assert_eq!(provider_ids(&llm), vec!["anthropic"]);
        assert!(llm.active.is_none());
        assert!(llm.is_unconfigured());
        assert!(llm.is_logged_out());
    }

    #[test]
    fn under_the_egress_policy_an_active_local_provider_with_headers_is_dropped() {
        let tmp = tempfile::tempdir().unwrap();
        let mut local = llm_provider("local", LlmProviderKind::Local);
        local.has_custom_headers = true;
        let stored = llm_with_active(vec![local], Some("local"));
        let resolved = resolved_llm(tmp.path(), stored, true);
        assert!(resolved.llm.providers.is_empty());
        assert!(resolved.llm.is_unconfigured());
        assert!(!resolved
            .flags
            .iter()
            .any(|f| f == "--exclude-dynamic-system-prompt-sections"));
    }

    #[test]
    fn under_the_egress_policy_a_disabled_proxy_is_enabled_again() {
        let tmp = tempfile::tempdir().unwrap();
        let mut stored = llm_with_active(
            vec![llm_provider("anthropic", LlmProviderKind::AnthropicOauth)],
            Some("anthropic"),
        );
        stored.proxy_enabled = Some(false);
        let llm = resolved_llm(tmp.path(), stored, true).llm;
        assert!(llm.proxy_enabled.unwrap_or(true));
    }

    #[test]
    fn under_the_egress_policy_a_logged_out_project_stays_logged_out() {
        let tmp = tempfile::tempdir().unwrap();
        let stored = llm_with_active(
            vec![
                llm_provider("anthropic", LlmProviderKind::AnthropicOauth),
                llm_provider("local", LlmProviderKind::Local),
            ],
            None,
        );
        let llm = resolved_llm(tmp.path(), stored, true).llm;
        assert_eq!(provider_ids(&llm), vec!["anthropic"]);
        assert!(llm.is_logged_out());
    }

    #[test]
    fn under_the_egress_policy_a_model_suggestion_does_not_bring_back_a_provider() {
        let tmp = tempfile::tempdir().unwrap();
        let mut openrouter = llm_provider("openrouter", LlmProviderKind::OpenRouter);
        openrouter.model = None;
        let mut stored = llm_with_active(vec![openrouter], Some("openrouter"));
        stored.model = Some("vendor/some-model".to_string());
        let llm = resolved_llm(tmp.path(), stored, true).llm;
        assert!(llm.providers.is_empty());
        assert!(llm.is_unconfigured());
    }

    #[test]
    fn without_the_egress_policy_every_provider_and_a_disabled_proxy_stay() {
        let tmp = tempfile::tempdir().unwrap();
        let mut stored = llm_with_active(
            vec![
                llm_provider("anthropic", LlmProviderKind::AnthropicOauth),
                llm_provider("openrouter", LlmProviderKind::OpenRouter),
            ],
            Some("openrouter"),
        );
        stored.proxy_enabled = Some(false);
        let llm = resolved_llm(tmp.path(), stored, false).llm;
        assert_eq!(provider_ids(&llm), vec!["anthropic", "openrouter"]);
        assert_eq!(
            llm.active_provider().map(|p| p.kind),
            Some(LlmProviderKind::OpenRouter)
        );
        assert_eq!(llm.proxy_enabled, Some(false));
    }

    #[test]
    fn restricting_a_flat_local_config_clears_its_legacy_fields() {
        let mut llm = LlmConfig {
            provider: Some("local".to_string()),
            model: Some("m".to_string()),
            base_url: Some("http://localhost:1234".to_string()),
            has_api_key: true,
            has_custom_headers: true,
            context_tokens: Some(1000),
            ..Default::default()
        };
        llm.restrict_to_anthropic();
        assert_eq!(llm.provider, None);
        assert_eq!(llm.model, None);
        assert_eq!(llm.base_url, None);
        assert!(!llm.has_api_key);
        assert!(!llm.has_custom_headers);
        assert_eq!(llm.context_tokens, None);
        migrate_llm(&mut llm, AnthropicEvidence::Oauth);
        assert!(llm.is_unconfigured());
    }

    #[test]
    fn integration_entry_without_an_access_field_is_full() {
        let parsed: IntegrationsConfig =
            serde_json::from_str(r#"{"slack": {"enabled": true}}"#).unwrap();
        assert_eq!(
            parsed.slack.unwrap().access,
            speedwave_access_policy::AccessMode::Full
        );
    }

    #[test]
    fn integration_entry_stores_the_access_mode_only_while_read_only() {
        let full = serde_json::to_value(IntegrationConfig::default()).unwrap();
        assert!(full.get("access").is_none());
        let mut integrations = IntegrationsConfig::default();
        assert!(integrations.set_access("slack", speedwave_access_policy::AccessMode::ReadOnly));
        let json = serde_json::to_value(&integrations).unwrap();
        assert_eq!(json["slack"]["access"], "read_only");
        let back: IntegrationsConfig = serde_json::from_value(json).unwrap();
        assert_eq!(
            back.slack.unwrap().access,
            speedwave_access_policy::AccessMode::ReadOnly
        );
    }

    #[test]
    fn set_access_reaches_every_kind_of_integration() {
        use speedwave_access_policy::AccessMode::ReadOnly;
        let mut integrations = IntegrationsConfig::default();
        for key in [
            "slack",
            "sharepoint",
            "redmine",
            "gitlab",
            "github",
            "atlassian",
            "office",
            "playwright",
            "context7",
            "browser",
            "reminders",
            "calendar",
            "mail",
            "notes",
            "my-plugin",
        ] {
            assert!(integrations.set_access(key, ReadOnly), "{key}");
        }
        let modes = integrations.access_modes();
        assert_eq!(modes.len(), 15);
        assert!(modes.values().all(|m| *m == ReadOnly));
    }

    #[test]
    fn access_modes_are_keyed_by_the_hub_service_name() {
        use speedwave_access_policy::AccessMode::ReadOnly;
        let mut integrations = IntegrationsConfig::default();
        for key in ["slack", "github", "mail", "my-plugin"] {
            integrations.set_access(key, ReadOnly);
        }
        let keys: Vec<String> = integrations.access_modes().into_keys().collect();
        assert_eq!(keys, ["github", "my-plugin", "os-mail", "slack"]);
    }

    #[test]
    fn os_categories_match_the_hub_types_ts() {
        let ts = include_str!("../../../mcp-servers/hub/src/hub-types.ts");
        let line = ts
            .lines()
            .find(|l| l.starts_with("export const OS_CATEGORIES = ["))
            .expect("OS_CATEGORIES in hub-types.ts");
        let listed: Vec<&str> = line
            .split('[')
            .nth(1)
            .and_then(|rest| rest.split(']').next())
            .expect("OS_CATEGORIES list")
            .split(',')
            .map(|item| item.trim().trim_matches('\''))
            .collect();
        let keys: Vec<&str> = crate::consts::TOGGLEABLE_OS_SERVICES
            .iter()
            .map(|svc| svc.config_key)
            .collect();
        assert_eq!(listed, keys);
    }

    #[test]
    fn full_entries_are_left_out_of_the_access_modes() {
        let mut integrations = IntegrationsConfig::default();
        integrations.set_access("slack", speedwave_access_policy::AccessMode::Full);
        assert!(integrations.access_modes().is_empty());
    }

    #[test]
    fn toggling_an_integration_keeps_its_access_mode() {
        use speedwave_access_policy::AccessMode::ReadOnly;
        let mut integrations = IntegrationsConfig::default();
        for key in ["slack", "github", "mail", "my-plugin"] {
            integrations.set_access(key, ReadOnly);
        }
        let on = IntegrationConfig {
            enabled: Some(true),
            ..Default::default()
        };
        assert!(integrations.set_service("slack", on.clone()));
        assert!(integrations.set_service("github", on.clone()));
        integrations.os.as_mut().unwrap().set_service("mail", on);
        integrations.set_plugin_enabled("my-plugin", true);
        assert_eq!(integrations.access_modes().len(), 4);
        assert_eq!(integrations.slack.as_ref().unwrap().enabled, Some(true));
        assert_eq!(
            integrations.plugins.as_ref().unwrap()["my-plugin"].enabled,
            Some(true)
        );
    }

    #[test]
    fn set_access_on_an_unlisted_key_creates_a_plugin_entry() {
        let mut integrations = IntegrationsConfig::default();
        assert!(
            integrations.set_access("some-plugin", speedwave_access_policy::AccessMode::ReadOnly)
        );
        assert!(integrations.plugins.unwrap().contains_key("some-plugin"));
    }

    #[test]
    fn integration_modes_reach_the_resolved_access_policy() {
        use speedwave_access_policy::AccessMode::{Full, ReadOnly};
        let tmp = tempfile::tempdir().unwrap();
        let mut integrations = IntegrationsConfig::default();
        integrations.set_access("slack", ReadOnly);
        integrations.set_access("reminders", ReadOnly);
        integrations.set_access("my-plugin", ReadOnly);
        let claude = resolve_claude_for_test(
            tmp.path(),
            &MachineSettings::default(),
            &settings_with_integrations(integrations),
        );
        assert_eq!(claude.access.default, Full);
        assert_eq!(claude.access.mode_of("slack"), ReadOnly);
        assert_eq!(claude.access.mode_of("os-reminders"), ReadOnly);
        assert_eq!(claude.access.mode_of("my-plugin"), ReadOnly);
        assert_eq!(claude.access.mode_of("redmine"), Full);
    }

    #[test]
    fn a_locked_pii_policy_list_reaches_the_resolved_project_config_as_forced() {
        let tmp = tempfile::tempdir().unwrap();
        let settings = ProjectSettings {
            policy: Some(PiiPolicyUserConfig {
                policies: vec!["gdpr-art32".to_string()],
                ..Default::default()
            }),
            ..Default::default()
        };
        let claude =
            resolve_managed_for_test(tmp.path(), &settings, None, false, true, &Limits::default());
        let resolved = claude.pii_policy.unwrap();
        assert_eq!(
            resolved.source,
            crate::pii_policy::ResolvedPiiPolicySource {
                policies: vec!["gdpr-art32".to_string()],
                forced: vec!["gdpr-art32".to_string()],
            },
            "a locked policy list must appear as both a selected and a forced policy"
        );
        assert!(
            resolved.rules.iter().any(|r| r.id == "EMAIL" && r.tokenize),
            "gdpr-art32's categories must be enabled in the resolved project policy"
        );
    }

    #[test]
    fn a_locked_pii_policy_list_with_an_unknown_id_is_err() {
        let tmp = tempfile::tempdir().unwrap();
        let settings = ProjectSettings {
            policy: Some(PiiPolicyUserConfig {
                policies: vec!["not-a-real-policy".to_string()],
                ..Default::default()
            }),
            ..Default::default()
        };
        let claude =
            resolve_managed_for_test(tmp.path(), &settings, None, false, true, &Limits::default());
        assert!(
            claude.pii_policy.is_err(),
            "an unresolvable locked policy id must not silently render without enforcement"
        );
    }

    #[test]
    fn test_integrations_config_set_service_known_keys() {
        let mut cfg = IntegrationsConfig::default();
        assert!(cfg.set_service(
            "slack",
            IntegrationConfig {
                enabled: Some(true),
                ..Default::default()
            }
        ));
        assert!(cfg.set_service(
            "sharepoint",
            IntegrationConfig {
                enabled: Some(true),
                ..Default::default()
            }
        ));
        assert!(cfg.set_service(
            "redmine",
            IntegrationConfig {
                enabled: Some(true),
                ..Default::default()
            }
        ));
        assert!(cfg.set_service(
            "gitlab",
            IntegrationConfig {
                enabled: Some(true),
                ..Default::default()
            }
        ));
        assert!(cfg.set_service(
            "github",
            IntegrationConfig {
                enabled: Some(true),
                ..Default::default()
            }
        ));
        assert!(cfg.set_service(
            "office",
            IntegrationConfig {
                enabled: Some(true),
                ..Default::default()
            }
        ));
        assert!(cfg.set_service(
            "atlassian",
            IntegrationConfig {
                enabled: Some(true),
                ..Default::default()
            }
        ));
        assert_eq!(cfg.slack.unwrap().enabled, Some(true));
    }

    #[test]
    fn test_integrations_config_set_service_unknown_key() {
        let mut cfg = IntegrationsConfig::default();
        assert!(!cfg.set_service(
            "unknown",
            IntegrationConfig {
                enabled: Some(true),
                ..Default::default()
            }
        ));
        assert!(!cfg.set_service(
            "os",
            IntegrationConfig {
                enabled: Some(true),
                ..Default::default()
            }
        ));
    }

    #[test]
    fn test_set_plugin_enabled() {
        let mut cfg = IntegrationsConfig::default();
        assert!(cfg.plugins.is_none());

        cfg.set_plugin_enabled("example-plugin", true);
        let plugins = cfg.plugins.as_ref().unwrap();
        assert_eq!(plugins.get("example-plugin").unwrap().enabled, Some(true));

        cfg.set_plugin_enabled("example-plugin", false);
        let plugins = cfg.plugins.as_ref().unwrap();
        assert_eq!(plugins.get("example-plugin").unwrap().enabled, Some(false));
    }

    #[test]
    fn test_is_plugin_enabled() {
        let resolved = ResolvedIntegrationsConfig {
            plugins: HashMap::from([
                ("example-plugin".to_string(), true),
                ("analytics".to_string(), false),
            ]),
            ..Default::default()
        };
        assert!(resolved.is_plugin_enabled("example-plugin"));
        assert!(!resolved.is_plugin_enabled("analytics"));
        assert!(!resolved.is_plugin_enabled("unknown"));
    }

    #[test]
    fn test_enabled_plugin_service_ids() {
        let resolved = ResolvedIntegrationsConfig {
            plugins: HashMap::from([
                ("example-plugin".to_string(), true),
                ("analytics".to_string(), false),
                ("reporting".to_string(), true),
            ]),
            ..Default::default()
        };
        let mut enabled = resolved.enabled_plugin_service_ids();
        enabled.sort();
        assert_eq!(enabled, vec!["example-plugin", "reporting"]);
    }

    #[test]
    fn test_resolve_integrations_with_plugins() {
        let tmp = tempfile::tempdir().unwrap();

        let settings = settings_with_integrations(IntegrationsConfig {
            plugins: Some(HashMap::from([(
                "example-plugin".to_string(),
                IntegrationConfig {
                    enabled: Some(true),
                    ..Default::default()
                },
            )])),
            ..Default::default()
        });

        let resolved =
            resolve_integrations_for_test(tmp.path(), &MachineSettings::default(), &settings);
        assert!(resolved.is_plugin_enabled("example-plugin"));
        assert!(!resolved.is_plugin_enabled("unknown"));
        assert_eq!(
            resolved.enabled_plugin_service_ids(),
            vec!["example-plugin"]
        );
    }

    #[test]
    fn test_os_set_service_known_keys() {
        for key in &["reminders", "calendar", "mail", "notes"] {
            let mut cfg = OsIntegrationsConfig::default();
            let ic = IntegrationConfig {
                enabled: Some(true),
                ..Default::default()
            };
            assert!(
                cfg.set_service(key, ic),
                "set_service should accept '{}'",
                key
            );
        }
    }

    #[test]
    fn test_os_set_service_unknown_key_returns_false() {
        let mut cfg = OsIntegrationsConfig::default();
        let ic = IntegrationConfig {
            enabled: Some(true),
            ..Default::default()
        };
        assert!(!cfg.set_service("unknown", ic));
    }

    #[test]
    fn test_os_set_service_overwrite() {
        let mut cfg = OsIntegrationsConfig::default();
        cfg.set_service(
            "calendar",
            IntegrationConfig {
                enabled: Some(true),
                ..Default::default()
            },
        );
        cfg.set_service(
            "calendar",
            IntegrationConfig {
                enabled: Some(false),
                ..Default::default()
            },
        );
        assert_eq!(cfg.calendar.unwrap().enabled, Some(false));
    }

    #[test]
    fn test_is_os_service_enabled_known_keys() {
        let r = ResolvedIntegrationsConfig {
            os_reminders: true,
            os_calendar: false,
            os_mail: true,
            os_notes: false,
            ..Default::default()
        };
        assert_eq!(r.is_os_service_enabled("reminders"), Some(true));
        assert_eq!(r.is_os_service_enabled("calendar"), Some(false));
        assert_eq!(r.is_os_service_enabled("mail"), Some(true));
        assert_eq!(r.is_os_service_enabled("notes"), Some(false));
    }

    #[test]
    fn test_is_os_service_enabled_unknown_key() {
        let r = ResolvedIntegrationsConfig::default();
        assert_eq!(r.is_os_service_enabled("unknown"), None);
        assert_eq!(r.is_os_service_enabled("slack"), None);
    }
}

#[cfg(test)]
mod plugin_order_tests {
    use super::*;

    #[test]
    fn enabled_plugin_service_ids_are_sorted_and_stable() {
        let mut cfg = ResolvedIntegrationsConfig::default();
        for id in ["zeta", "alpha", "midway", "beta"] {
            cfg.plugins.insert(id.to_string(), true);
        }
        cfg.plugins.insert("disabled".to_string(), false);
        for _ in 0..20 {
            assert_eq!(
                cfg.enabled_plugin_service_ids(),
                vec!["alpha", "beta", "midway", "zeta"],
                "order must be deterministic — env values feed config-hash"
            );
        }
    }
}
