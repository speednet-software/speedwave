use super::applied_llm::ProxyRoutes;
use crate::config::{
    GitRepositoryLists, LlmConfig, LlmProviderEntry, LlmProviderKind, ResolvedClaudeConfig,
    ResolvedIntegrationsConfig,
};
use crate::git_allowlist::{enforced_entries, forge_host_in, GitForgeService, GitHost};
use crate::llm_egress::LlmEgress;
use serde::Serialize;
use speedwave_access_policy::{AccessMode, AccessPolicy};
use speedwave_llm_config::{Configuration, HarnessDescription, Kind};
use speedwave_secret_store::{SecretName, SecretStore};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Serialize)]
#[serde(untagged)]
enum RouteAuth {
    Bare(&'static str),
    Swap {
        swap_env: String,
        scheme: &'static str,
    },
}

#[derive(Serialize)]
struct RenderRoute {
    prefix: String,
    base_url: String,
    auth: RouteAuth,
    provider_kind: &'static str,
    provider_id: String,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    headers: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    format: Option<&'static str>,
}

const ANTHROPIC_ROUTE: &str = "anthropic";

const NATIVE_ANTHROPIC_BASE_URL: &str = "https://api.anthropic.com";

const CHATGPT_CODEX_BASE_URL: &str = "https://chatgpt.com/backend-api/codex";

const OPENAI_BASE_URL: &str = "https://api.openai.com/v1";

const RESPONSES_FORMAT: &str = "responses";

struct AnthropicEndpoint {
    base_url: String,
    headers: BTreeMap<String, String>,
}

impl AnthropicEndpoint {
    fn of(egress: Option<&LlmEgress>, project: &str) -> Self {
        match egress {
            Some(egress) => Self {
                base_url: egress.base_url().to_string(),
                headers: egress.route_headers(project),
            },
            None => Self {
                base_url: NATIVE_ANTHROPIC_BASE_URL.to_string(),
                headers: BTreeMap::new(),
            },
        }
    }
}

#[derive(Serialize)]
struct RenderConfig<'a> {
    routes: Vec<RenderRoute>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ner: Option<&'a super::pii_ner::NerRenderConfig>,
    #[serde(skip_serializing_if = "<[GitForge]>::is_empty")]
    git_forges: &'a [GitForge],
}

/// In-network proxy URL every session points `ANTHROPIC_BASE_URL` at; routing
/// is by the request body's model prefix, not the URL path.
pub const PROXY_BASE_URL: &str = "http://proxy:4000";

const GIT_TOKENS_MOUNT_ROOT: &str = "/git-tokens";

impl GitForgeService {
    pub(super) fn token_mount_target(self) -> String {
        format!("{GIT_TOKENS_MOUNT_ROOT}/{}", self.config_key())
    }

    fn login(self) -> &'static str {
        match self {
            Self::Github => "x-access-token",
            Self::Gitlab => "oauth2",
        }
    }

    fn token_file(self) -> String {
        format!("{}/token", self.token_mount_target())
    }
}

#[derive(Serialize)]
pub(super) struct GitForge {
    #[serde(skip)]
    pub(super) kind: GitForgeService,
    pub(super) host: String,
    #[serde(skip)]
    pub(super) git_host: GitHost,
    base_url: String,
    login: &'static str,
    token_file: String,
    repositories: Vec<String>,
    #[serde(skip_serializing_if = "AccessMode::is_full")]
    access: AccessMode,
}

impl GitForge {
    fn new(
        kind: GitForgeService,
        git_host: GitHost,
        repositories: Vec<String>,
        access: AccessMode,
    ) -> Self {
        Self {
            kind,
            host: git_host.authority.clone(),
            base_url: git_host.base_url(),
            git_host,
            login: kind.login(),
            token_file: kind.token_file(),
            repositories,
            access,
        }
    }
}

struct ServedConfigurations {
    llm: LlmConfig,
    responses: Vec<Configuration>,
    anthropic: bool,
}

impl ServedConfigurations {
    fn of(resolved: &ResolvedClaudeConfig) -> Self {
        let pinned = resolved.pinned_configuration.as_deref();
        let served = |id: &str| pinned.is_none_or(|pinned| pinned == id);
        let mut llm = resolved.llm.clone();
        llm.providers.retain(|entry| served(&entry.id));
        Self {
            anthropic: pinned.is_none() || llm.providers.iter().any(|e| e.kind.is_anthropic()),
            llm,
            responses: resolved
                .responses_configurations
                .iter()
                .filter(|configuration| served(&configuration.id))
                .cloned()
                .collect(),
        }
    }
}

pub(super) struct RenderedProxyConfig {
    pub(super) content: String,
    pub(super) routes: ProxyRoutes,
    pub(super) ner_url: Option<String>,
}

pub(super) struct ProjectProxyConfig {
    pub(super) git_forges: Vec<GitForge>,
    pub(super) config: RenderedProxyConfig,
}

pub(super) fn project_proxy_config_in(
    data_dir: &Path,
    project: &str,
    resolved_config: &ResolvedClaudeConfig,
    integrations: &ResolvedIntegrationsConfig,
) -> anyhow::Result<ProjectProxyConfig> {
    let git_forges = git_forges_in(
        data_dir,
        project,
        integrations,
        &resolved_config.git_repositories,
        &resolved_config.access,
    );
    let served = ServedConfigurations::of(resolved_config);
    let config = render_proxy_config_in(
        data_dir,
        project,
        &served.llm,
        &served.responses,
        resolved_config.pii_ner_enabled,
        &git_forges,
        served
            .anthropic
            .then(|| AnthropicEndpoint::of(resolved_config.llm_egress.as_ref(), project)),
    )?;
    Ok(ProjectProxyConfig { git_forges, config })
}

pub(crate) fn enabled_git_forge_kinds_in(
    data_dir: &Path,
    project: &str,
    integrations: &ResolvedIntegrationsConfig,
    repositories: &GitRepositoryLists,
    access: &AccessPolicy,
) -> Vec<GitForgeService> {
    git_forges_in(data_dir, project, integrations, repositories, access)
        .into_iter()
        .map(|forge| forge.kind)
        .collect()
}

pub(super) fn git_forges_in(
    data_dir: &Path,
    project: &str,
    integrations: &ResolvedIntegrationsConfig,
    repositories: &GitRepositoryLists,
    access: &AccessPolicy,
) -> Vec<GitForge> {
    let mut forges = Vec::new();
    for service in GitForgeService::ALL {
        if integrations.is_service_enabled(service.config_key()) != Some(true) {
            continue;
        }
        let Some(git_host) = forge_host_in(data_dir, project, service) else {
            continue;
        };
        let host = git_host.transport_form();
        let (allowed, rejected) = enforced_entries(repositories.of(service), &git_host);
        for index in rejected {
            log::warn!(
                "{} repository entry {index} is not valid for {host} and is not passed to the proxy",
                service.config_key()
            );
        }
        forges.push(GitForge::new(
            service,
            git_host,
            allowed,
            access.mode_of(service.config_key()),
        ));
    }
    forges.sort_by(|a, b| a.host.cmp(&b.host));
    forges
}

const PROXY_CALLER_AUTH_HEADER: &str = "x-speedwave-proxy-auth";

pub(super) fn caller_header_value(caller_token: &str) -> String {
    format!("{PROXY_CALLER_AUTH_HEADER}: {caller_token}")
}

pub(super) fn collect_proxy_digest(
    content: &str,
    store: &SecretStore,
    project: &str,
) -> anyhow::Result<String> {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(super::secret_slots::PROXY_CONFIG_FILE.as_bytes());
    hasher.update(b"\0");
    hasher.update(content.as_bytes());
    hasher.update(b"\0");
    let salt = store
        .derive_existing_token(super::workers::DIGEST_PURPOSE, project, "proxy")?
        .map(|token| token.to_string())
        .unwrap_or_default();
    hasher.update(salt.as_bytes());
    hasher.update(b"\0");
    for (field, sealed) in store.sealed_service(project, super::LLM_TOKEN_SERVICE)? {
        hasher.update(field.as_bytes());
        hasher.update(b"\0");
        hasher.update(Sha256::digest(&sealed));
        hasher.update(b"\n");
    }
    Ok(speedwave_crypto::hex_encode(&hasher.finalize()))
}

fn render_proxy_config_in(
    data_dir: &Path,
    project: &str,
    llm: &LlmConfig,
    responses: &[Configuration],
    pii_ner_enabled: bool,
    git_forges: &[GitForge],
    anthropic: Option<AnthropicEndpoint>,
) -> anyhow::Result<RenderedProxyConfig> {
    crate::validation::validate_project_name(project)?;
    let ner = super::pii_ner::ner_config_in(data_dir, pii_ner_enabled)?;
    let routes = proxy_routes(
        llm,
        responses,
        anthropic,
        crate::harness::claude_code(),
        &crate::harness::registered_descriptions(),
    );
    Ok(RenderedProxyConfig {
        routes: message_routes(&routes, llm),
        content: serialize_proxy_config(routes, ner.as_ref(), git_forges),
        ner_url: ner.map(|ner| ner.url().to_string()),
    })
}

fn proxy_routes(
    llm: &LlmConfig,
    responses: &[Configuration],
    anthropic: Option<AnthropicEndpoint>,
    harness: &crate::harness::HarnessPlugin,
    harnesses: &[HarnessDescription],
) -> Vec<RenderRoute> {
    let speaks_anthropic = harness
        .manifest()
        .wire_formats
        .contains(&speedwave_llm_config::WireFormat::AnthropicMessages);
    let mut routes = if llm.is_unconfigured() {
        Vec::new()
    } else if speaks_anthropic {
        harness_routes(llm, anthropic, harness)
    } else {
        log::warn!(
            "harness '{}' does not speak a wire format the proxy routes, no routes rendered",
            harness.manifest().slug
        );
        Vec::new()
    };
    routes.extend(responses_routes(responses, harnesses));
    routes
}

fn harness_routes(
    llm: &LlmConfig,
    anthropic: Option<AnthropicEndpoint>,
    harness: &crate::harness::HarnessPlugin,
) -> Vec<RenderRoute> {
    let mut routes = Vec::new();

    let anthropic_kind = super::llm::anthropic_route_kind(llm).wire_str();

    if let Some(anthropic) = anthropic.filter(|_| harness.grants_subscription_route()) {
        routes.push(RenderRoute {
            prefix: ANTHROPIC_ROUTE.into(),
            base_url: anthropic.base_url,
            auth: RouteAuth::Bare("passthrough"),
            provider_kind: anthropic_kind,
            provider_id: "anthropic".into(),
            headers: anthropic.headers,
            format: None,
        });
    }

    routes.extend(llm.providers.iter().filter_map(provider_route));
    routes
}

fn provider_route(entry: &LlmProviderEntry) -> Option<RenderRoute> {
    if crate::plugin::is_valid_slug(&entry.id) {
        match entry.kind {
            LlmProviderKind::AnthropicOauth | LlmProviderKind::AnthropicApiKey => None,
            LlmProviderKind::OpenRouter => Some(RenderRoute {
                prefix: entry.id.clone(),
                base_url: "https://openrouter.ai/api".into(),
                auth: RouteAuth::Swap {
                    swap_env: spw_key_env_name(&entry.id),
                    scheme: "bearer",
                },
                provider_kind: "openrouter",
                provider_id: entry.id.clone(),
                headers: BTreeMap::new(),
                format: None,
            }),
            LlmProviderKind::Local => local_route(entry),
        }
    } else {
        log::warn!("skipping provider with invalid id");
        None
    }
}

fn local_route(entry: &LlmProviderEntry) -> Option<RenderRoute> {
    match entry.base_url.as_deref() {
        Some(base_url) => checked_local_route(entry, super::llm::strip_trailing_v1(base_url)),
        None => {
            log::warn!("provider '{}' has no base_url — skipped", entry.id);
            None
        }
    }
}

fn checked_local_route(entry: &LlmProviderEntry, base_url: String) -> Option<RenderRoute> {
    match super::llm::validate_base_url(&base_url) {
        Ok(()) => {
            let auth = if entry.has_api_key {
                RouteAuth::Swap {
                    swap_env: spw_key_env_name(&entry.id),
                    scheme: "bearer",
                }
            } else {
                RouteAuth::Bare("none")
            };
            Some(RenderRoute {
                prefix: entry.id.clone(),
                base_url,
                auth,
                provider_kind: "local",
                provider_id: entry.id.clone(),
                headers: BTreeMap::new(),
                format: None,
            })
        }
        Err(e) => {
            log::warn!(
                "provider '{}' has invalid base_url — skipped: {e}",
                entry.id
            );
            None
        }
    }
}

fn responses_routes(
    configurations: &[Configuration],
    harnesses: &[HarnessDescription],
) -> Vec<RenderRoute> {
    configurations
        .iter()
        .filter(|configuration| harnesses.iter().any(|h| h.accepts(configuration.kind)))
        .filter(|configuration| crate::plugin::is_valid_slug(&configuration.id))
        .filter_map(responses_route)
        .collect()
}

fn responses_route(configuration: &Configuration) -> Option<RenderRoute> {
    let target = match configuration.kind {
        Kind::ChatgptSubscription => Some((
            CHATGPT_CODEX_BASE_URL,
            RouteAuth::Bare("passthrough"),
            "openai_chatgpt",
        )),
        Kind::OpenAiApiKey if configuration.has_api_key => Some((
            OPENAI_BASE_URL,
            RouteAuth::Swap {
                swap_env: spw_key_env_name(&configuration.id),
                scheme: "bearer",
            },
            "openai_api_key",
        )),
        _ => None,
    };
    target.map(|(base_url, auth, provider_kind)| RenderRoute {
        prefix: configuration.id.clone(),
        base_url: base_url.into(),
        auth,
        provider_kind,
        provider_id: configuration.id.clone(),
        headers: BTreeMap::new(),
        format: Some(RESPONSES_FORMAT),
    })
}

fn message_routes(routes: &[RenderRoute], llm: &LlmConfig) -> ProxyRoutes {
    let (anthropic, configurations): (Vec<&RenderRoute>, Vec<&RenderRoute>) = routes
        .iter()
        .filter(|route| route.format.is_none())
        .partition(|route| route.prefix == ANTHROPIC_ROUTE);
    ProxyRoutes {
        anthropic: (!anthropic.is_empty()).then(|| super::llm::anthropic_route_kind(llm)),
        configurations: configurations
            .iter()
            .map(|route| route.prefix.clone())
            .collect(),
    }
}

fn serialize_proxy_config(
    routes: Vec<RenderRoute>,
    ner: Option<&super::pii_ner::NerRenderConfig>,
    git_forges: &[GitForge],
) -> String {
    serde_json::to_string(&RenderConfig {
        routes,
        ner,
        git_forges,
    })
    .unwrap_or_else(|_| r#"{"routes":[]}"#.into())
}

fn spw_key_env_name(provider_id: &str) -> String {
    format!(
        "SPW_KEY_{}",
        provider_id.to_ascii_uppercase().replace('-', "_")
    )
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test code asserts via unwrap")]
pub(crate) mod test_support {
    use super::*;

    pub(crate) fn store_provider_key(data_dir: &Path, project: &str, id: &str, key: &str) {
        let name = SecretName::llm_provider_key(project, id).unwrap();
        SecretStore::open(data_dir)
            .unwrap()
            .write(&name, key)
            .unwrap();
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
mod tests {
    use super::test_support::store_provider_key;
    use super::*;

    fn proxy_state_digest_in(
        content: &str,
        data_dir: &Path,
        project: &str,
    ) -> anyhow::Result<String> {
        let store = SecretStore::open(data_dir)?;
        store.ensure_key()?;
        collect_proxy_digest(content, &store, project)
    }

    fn native_endpoint() -> Option<AnthropicEndpoint> {
        Some(AnthropicEndpoint::of(None, "proj"))
    }

    fn render_proxy_config_full(
        llm: &LlmConfig,
        responses: &[Configuration],
        ner: Option<&super::super::pii_ner::NerRenderConfig>,
        git_forges: &[GitForge],
        anthropic: Option<AnthropicEndpoint>,
        harness: &crate::harness::HarnessPlugin,
        harnesses: &[HarnessDescription],
    ) -> String {
        let routes = proxy_routes(llm, responses, anthropic, harness, harnesses);
        serialize_proxy_config(routes, ner, git_forges)
    }

    fn render_full_mix(forges: &[GitForge], endpoint: AnthropicEndpoint) -> String {
        render_proxy_config_full(
            &full_provider_mix(),
            &[],
            None,
            forges,
            Some(endpoint),
            crate::harness::claude_code(),
            &crate::harness::registered_descriptions(),
        )
    }

    fn render_proxy_config(llm: &LlmConfig) -> String {
        render_proxy_config_full(
            llm,
            &[],
            None,
            &[],
            native_endpoint(),
            crate::harness::claude_code(),
            &crate::harness::registered_descriptions(),
        )
    }

    fn prefixes_under_a_pin_of(pinned: Option<&str>) -> Vec<String> {
        let dir = tempfile::tempdir().unwrap();
        let mut llm = full_provider_mix();
        llm.active = pinned.map(active_of).or(llm.active);
        let resolved = ResolvedClaudeConfig {
            llm,
            pinned_configuration: pinned.map(str::to_string),
            ..Default::default()
        };

        let rendered = project_proxy_config_in(
            dir.path(),
            "proj",
            &resolved,
            &ResolvedIntegrationsConfig::default(),
        )
        .unwrap();

        routes_of(&rendered.config.content)
            .iter()
            .map(|route| route["prefix"].as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn a_pinned_configuration_is_the_only_one_with_a_route() {
        assert_eq!(
            prefixes_under_a_pin_of(None),
            ["anthropic", "local", "openrouter"]
        );
        for pinned in ["anthropic", "openrouter", "local"] {
            assert_eq!(prefixes_under_a_pin_of(Some(pinned)), [pinned]);
        }
        assert!(prefixes_under_a_pin_of(Some("gone")).is_empty());
    }

    #[test]
    fn a_pinned_configuration_leaves_the_responses_routes_of_the_others_out() {
        let served_under = |pinned: &str| {
            let resolved = ResolvedClaudeConfig {
                responses_configurations: openai_configurations(),
                pinned_configuration: Some(pinned.to_string()),
                ..Default::default()
            };
            ServedConfigurations::of(&resolved).responses
        };
        let first = openai_configurations().remove(0);

        assert!(served_under("anthropic").is_empty());
        assert_eq!(served_under(&first.id), [first]);
    }

    #[test]
    fn a_harness_declaring_the_claude_code_slug_gets_no_subscription_route() {
        let impostor = crate::harness::test_support::plugin(
            crate::harness::claude_code().manifest().clone(),
            "speedwave-harness-claude-code",
        );

        let rendered = render_proxy_config_full(
            &full_provider_mix(),
            &[],
            None,
            &[],
            native_endpoint(),
            &impostor,
            &[],
        );

        let parsed: serde_json::Value = serde_json::from_str(&rendered).unwrap();
        let prefixes: Vec<&str> = parsed["routes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|route| route["prefix"].as_str().unwrap())
            .collect();
        assert!(!prefixes.contains(&"anthropic"), "{rendered}");
        assert!(!rendered.contains("passthrough"), "{rendered}");
        assert!(prefixes.contains(&"openrouter"), "{rendered}");
    }

    #[test]
    fn a_harness_that_speaks_no_wire_format_of_the_proxy_gets_no_routes() {
        let mut manifest = crate::harness::claude_code().manifest().clone();
        manifest.wire_formats.clear();
        let silent = crate::harness::test_support::plugin(manifest, crate::build::IMAGE_CLAUDE);

        let rendered = render_proxy_config_full(
            &full_provider_mix(),
            &[],
            None,
            &[],
            native_endpoint(),
            &silent,
            &[],
        );

        let parsed: serde_json::Value = serde_json::from_str(&rendered).unwrap();
        assert_eq!(parsed["routes"].as_array().unwrap().len(), 0, "{rendered}");
    }

    #[test]
    fn the_preinstalled_claude_code_keeps_the_subscription_route() {
        let rendered = render_proxy_config(&full_provider_mix());

        let parsed: serde_json::Value = serde_json::from_str(&rendered).unwrap();
        assert_eq!(parsed["routes"][0]["prefix"], "anthropic");
        assert_eq!(parsed["routes"][0]["auth"], "passthrough");
    }

    fn codex_description(trusted: bool) -> HarnessDescription {
        HarnessDescription {
            slug: "codex".into(),
            name: "Codex".into(),
            accepted_access: vec![
                speedwave_llm_config::AccessClass::ProducerSubscription,
                speedwave_llm_config::AccessClass::ApiKey,
            ],
            accepted_wire_formats: vec![speedwave_llm_config::WireFormat::OpenAiResponses],
            preinstalled_trusted: trusted,
            experimental: true,
        }
    }

    fn openai_configurations() -> Vec<Configuration> {
        vec![
            Configuration::new("chatgpt", Kind::ChatgptSubscription),
            Configuration {
                has_api_key: true,
                ..Configuration::new("openai", Kind::OpenAiApiKey)
            },
        ]
    }

    fn render_responses(
        configurations: &[Configuration],
        harnesses: &[HarnessDescription],
    ) -> String {
        render_proxy_config_full(
            &LlmConfig::default(),
            configurations,
            None,
            &[],
            native_endpoint(),
            crate::harness::claude_code(),
            harnesses,
        )
    }

    fn route_of(rendered: &str, prefix: &str) -> Option<serde_json::Value> {
        let parsed: serde_json::Value = serde_json::from_str(rendered).unwrap();
        parsed["routes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|route| route["prefix"] == prefix)
            .cloned()
    }

    #[test]
    fn a_trusted_codex_gets_the_chatgpt_route_that_forwards_the_client_headers() {
        let rendered = render_responses(&openai_configurations(), &[codex_description(true)]);

        let route = route_of(&rendered, "chatgpt").unwrap();
        assert_eq!(route["format"], "responses");
        assert_eq!(route["auth"], "passthrough");
        assert_eq!(route["base_url"], "https://chatgpt.com/backend-api/codex");
        assert_eq!(route["provider_kind"], "openai_chatgpt");
        assert_eq!(route["provider_id"], "chatgpt");
        assert!(route.get("headers").is_none(), "{rendered}");
    }

    #[test]
    fn a_harness_that_is_not_the_trusted_codex_gets_no_chatgpt_route() {
        let rendered = render_responses(&openai_configurations(), &[codex_description(false)]);

        assert!(route_of(&rendered, "chatgpt").is_none(), "{rendered}");
        assert!(!rendered.contains("passthrough"), "{rendered}");
        assert!(route_of(&rendered, "openai").is_some(), "{rendered}");
    }

    #[test]
    fn a_plugin_declaring_the_codex_slug_from_another_image_gets_no_chatgpt_route() {
        let mut manifest = crate::harness::claude_code().manifest().clone();
        manifest.slug = "codex".into();
        manifest.wire_formats = vec![speedwave_llm_config::WireFormat::OpenAiResponses];
        let impostor = crate::harness::test_support::plugin(manifest, "speedwave-harness-codex");

        let rendered = render_responses(&openai_configurations(), &[impostor.description()]);

        assert!(route_of(&rendered, "chatgpt").is_none(), "{rendered}");
    }

    #[test]
    fn without_a_harness_that_speaks_responses_no_openai_route_is_rendered() {
        let rendered = render_responses(
            &openai_configurations(),
            &crate::harness::registered_descriptions(),
        );

        assert_eq!(route_of(&rendered, "chatgpt"), None);
        assert_eq!(route_of(&rendered, "openai"), None);
    }

    #[test]
    fn the_openai_key_route_swaps_in_the_key_from_tokens() {
        let rendered = render_responses(&openai_configurations(), &[codex_description(true)]);

        let route = route_of(&rendered, "openai").unwrap();
        assert_eq!(route["format"], "responses");
        assert_eq!(route["auth"]["swap_env"], "SPW_KEY_OPENAI");
        assert_eq!(route["auth"]["scheme"], "bearer");
        assert_eq!(route["base_url"], "https://api.openai.com/v1");
        assert_eq!(route["provider_kind"], "openai_api_key");
    }

    #[test]
    fn an_openai_configuration_without_a_stored_key_gets_no_route() {
        let configurations = [Configuration::new("openai", Kind::OpenAiApiKey)];

        let rendered = render_responses(&configurations, &[codex_description(true)]);

        assert_eq!(route_of(&rendered, "openai"), None);
    }

    #[test]
    fn the_responses_routes_carry_no_key_values_or_canonical_names() {
        let rendered = render_responses(&openai_configurations(), &[codex_description(true)]);

        assert!(!rendered.contains("sk-"), "{rendered}");
        assert!(!rendered.contains("OPENAI_API_KEY"), "{rendered}");
        assert!(!rendered.contains("CODEX_API_KEY"), "{rendered}");
        assert!(!rendered.contains("chatgpt-account-id"), "{rendered}");
    }

    #[test]
    fn a_configuration_id_that_is_not_a_slug_gets_no_route() {
        let configurations = [Configuration::new("../x", Kind::ChatgptSubscription)];

        let rendered = render_responses(&configurations, &[codex_description(true)]);

        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&rendered).unwrap()["routes"]
                .as_array()
                .unwrap()
                .len(),
            0
        );
    }

    #[test]
    fn the_anthropic_routes_do_not_change_beside_the_responses_routes() {
        let anthropic_only = render_proxy_config(&full_provider_mix());
        let with_openai = render_proxy_config_full(
            &full_provider_mix(),
            &openai_configurations(),
            None,
            &[],
            native_endpoint(),
            crate::harness::claude_code(),
            &[codex_description(true)],
        );

        assert!(
            with_openai.starts_with(anthropic_only.trim_end_matches("]}")),
            "{with_openai}"
        );
    }

    #[test]
    fn the_responses_routes_are_the_json_the_proxy_parses() {
        let rendered = render_responses(&openai_configurations(), &[codex_description(true)]);

        assert_eq!(
            rendered,
            include_str!("../../../../containers/proxy/tests/fixtures/responses-routes.json")
        );
    }

    #[test]
    fn proxy_auth_rule_matches_proxy_header_ssot() {
        let probe = format!("{PROXY_CALLER_AUTH_HEADER}: secret-token-value");
        let out = crate::log_sanitizer::sanitize(&probe);
        assert!(
            !out.contains("secret-token-value"),
            "rule literal drifted from PROXY_CALLER_AUTH_HEADER: {out}"
        );
    }
    use crate::config::LlmActive;

    fn entry(id: &str, kind: LlmProviderKind) -> LlmProviderEntry {
        LlmProviderEntry {
            id: id.into(),
            kind,
            base_url: None,
            model: None,
            has_api_key: false,
            context_tokens: None,
            has_custom_headers: false,
        }
    }

    fn active_of(provider_id: &str) -> LlmActive {
        LlmActive {
            provider_id: provider_id.into(),
            model: None,
        }
    }

    fn full_provider_mix() -> LlmConfig {
        LlmConfig {
            providers: vec![
                entry("anthropic", LlmProviderKind::AnthropicOauth),
                LlmProviderEntry {
                    has_api_key: true,
                    ..entry("anthropic-key", LlmProviderKind::AnthropicApiKey)
                },
                LlmProviderEntry {
                    base_url: Some("http://host.docker.internal:9000".into()),
                    ..entry("local", LlmProviderKind::Local)
                },
                LlmProviderEntry {
                    has_api_key: true,
                    ..entry("openrouter", LlmProviderKind::OpenRouter)
                },
            ],
            active: Some(LlmActive {
                provider_id: "local".into(),
                model: Some("qwen3".into()),
            }),
            ..Default::default()
        }
    }

    #[test]
    fn render_proxy_config_has_no_key_values_or_canonical_names() {
        let cfg = full_provider_mix();
        let out = render_proxy_config(&cfg);
        assert!(!out.contains("sk-"));
        assert!(!out.contains("ANTHROPIC_API_KEY") && !out.contains("ANTHROPIC_AUTH_TOKEN"));
        assert!(out.contains("SPW_KEY_OPENROUTER"));
    }

    #[test]
    fn render_proxy_config_carries_no_caller_token() {
        let dir = tempfile::tempdir().unwrap();
        let rendered = rendered_content(dir.path(), &full_provider_mix(), &[]);
        assert!(!rendered.contains("caller_token"), "{rendered}");
        assert!(!render_proxy_config(&full_provider_mix()).contains("caller_token"));
    }

    fn stored_key(dir: &Path, provider_id: &str) -> Option<String> {
        let name = SecretName::llm_provider_key("proj", provider_id).unwrap();
        SecretStore::open(dir)
            .unwrap()
            .read(&name)
            .unwrap()
            .map(|value| value.to_string())
    }

    fn rendered_content(dir: &Path, llm: &LlmConfig, forges: &[GitForge]) -> String {
        render_proxy_config_in(dir, "proj", llm, &[], false, forges, native_endpoint())
            .unwrap()
            .content
    }

    #[test]
    fn render_proxy_config_writes_no_proxy_json_and_no_caller_token_file() {
        fn files_named(dir: &Path, name: &str, found: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    files_named(&path, name, found);
                } else if path.file_name().is_some_and(|n| n == name) {
                    found.push(path);
                }
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let llm = LlmConfig {
            providers: vec![entry("anthropic", LlmProviderKind::AnthropicOauth)],
            ..Default::default()
        };
        let rendered = rendered_content(dir.path(), &llm, &[]);
        assert!(!rendered.is_empty());

        let mut proxy_jsons = Vec::new();
        files_named(dir.path(), "proxy.json", &mut proxy_jsons);
        assert!(proxy_jsons.is_empty(), "found {proxy_jsons:?}");

        let mut token_files = Vec::new();
        files_named(dir.path(), "caller-token", &mut token_files);
        assert!(token_files.is_empty(), "found {token_files:?}");
    }

    #[test]
    fn render_proxy_config_rejects_an_invalid_project_name() {
        let dir = tempfile::tempdir().unwrap();
        let result = render_proxy_config_in(
            dir.path(),
            "../evil",
            &full_provider_mix(),
            &[],
            false,
            &[],
            native_endpoint(),
        );
        assert!(result.is_err());
        assert!(std::fs::read_dir(dir.path()).unwrap().next().is_none());
    }

    #[test]
    fn render_proxy_config_refuses_an_enabled_project_while_no_detector_was_ever_started() {
        let dir = tempfile::tempdir().unwrap();
        let result = render_proxy_config_in(
            dir.path(),
            "proj",
            &full_provider_mix(),
            &[],
            true,
            &[],
            native_endpoint(),
        );
        assert!(result.is_err());
    }

    #[test]
    fn render_proxy_config_gives_an_enabled_project_the_recorded_detector_address() {
        use crate::host_mcp_process::lock::{self, LockFile, LockService};
        let dir = tempfile::tempdir().unwrap();
        let cfg = full_provider_mix();
        let lock = LockFile::new(
            LockService::PiiNer,
            std::process::id(),
            50444,
            "ner-tok".into(),
        );
        lock::write(&dir.path().join(crate::consts::PII_NER_LOCK_FILE), &lock).unwrap();
        let rendered =
            render_proxy_config_in(dir.path(), "proj", &cfg, &[], true, &[], native_endpoint())
                .unwrap();
        let doc: serde_json::Value = serde_json::from_str(&rendered.content).unwrap();
        assert_eq!(doc["ner"]["token"], "ner-tok");
        assert_eq!(doc["ner"]["min_confidence"], 0.6);
        assert_eq!(
            doc["ner"]["labels"].as_array().unwrap().len(),
            super::super::pii_ner::DEFAULT_NER_LABELS.len()
        );
        assert_eq!(
            rendered.ner_url.as_deref(),
            doc["ner"]["url"].as_str(),
            "the returned ner url must be the one inside the content"
        );
        assert!(rendered.ner_url.is_some());
    }

    #[test]
    fn render_proxy_config_keeps_the_address_while_the_holder_of_the_lock_is_gone() {
        use crate::host_mcp_process::lock::{self, LockFile, LockService};
        let dir = tempfile::tempdir().unwrap();
        let dead_pid = u32::MAX - 7;
        let lock = LockFile::new(LockService::PiiNer, dead_pid, 50445, "ner-tok".into());
        lock::write(&dir.path().join(crate::consts::PII_NER_LOCK_FILE), &lock).unwrap();
        let rendered = render_proxy_config_in(
            dir.path(),
            "proj",
            &full_provider_mix(),
            &[],
            true,
            &[],
            native_endpoint(),
        )
        .unwrap();
        let doc: serde_json::Value = serde_json::from_str(&rendered.content).unwrap();
        assert!(doc["ner"]["url"].as_str().unwrap().ends_with(":50445"));
    }

    #[test]
    fn render_proxy_config_omits_ner_when_the_project_disables_it() {
        use crate::host_mcp_process::lock::{self, LockFile, LockService};
        let dir = tempfile::tempdir().unwrap();
        let cfg = full_provider_mix();
        let lock = LockFile::new(
            LockService::PiiNer,
            std::process::id(),
            50666,
            "ner-tok".into(),
        );
        lock::write(&dir.path().join(crate::consts::PII_NER_LOCK_FILE), &lock).unwrap();

        let rendered =
            render_proxy_config_in(dir.path(), "proj", &cfg, &[], false, &[], native_endpoint())
                .unwrap();
        assert!(!rendered.content.contains(r#""ner":"#));
        assert_eq!(
            rendered.ner_url, None,
            "a disabled project must render no detector even while one is live"
        );
    }

    #[test]
    fn render_full_places_ner_after_the_routes() {
        let live = super::super::pii_ner::LiveNerService::test_new(50555, "t");
        let ner = super::super::pii_ner::ner_render_config(&live);
        let rendered = render_proxy_config_full(
            &full_provider_mix(),
            &[],
            Some(&ner),
            &[],
            native_endpoint(),
            crate::harness::claude_code(),
            &crate::harness::registered_descriptions(),
        );
        let tail = r#"],"ner":{"url":"http://host.docker.internal:50555","token":"t","min_confidence":0.6,"labels":["#;
        assert!(rendered.contains(tail), "{rendered}");
        assert_eq!(
            render_full_mix(&[], AnthropicEndpoint::of(None, "proj")),
            render_proxy_config(&full_provider_mix())
        );
    }

    #[test]
    fn spw_key_env_name_normalises_like_worker_env() {
        assert_eq!(spw_key_env_name("openrouter"), "SPW_KEY_OPENROUTER");
        assert_eq!(spw_key_env_name("my-anthropic"), "SPW_KEY_MY_ANTHROPIC");
    }

    #[test]
    fn render_full_provider_mix_golden() {
        let llm = full_provider_mix();
        let expected = r#"{"routes":[{"prefix":"anthropic","base_url":"https://api.anthropic.com","auth":"passthrough","provider_kind":"anthropic_oauth","provider_id":"anthropic"},{"prefix":"local","base_url":"http://host.docker.internal:9000","auth":"none","provider_kind":"local","provider_id":"local"},{"prefix":"openrouter","base_url":"https://openrouter.ai/api","auth":{"swap_env":"SPW_KEY_OPENROUTER","scheme":"bearer"},"provider_kind":"openrouter","provider_id":"openrouter"}]}"#;
        assert_eq!(render_proxy_config(&llm), expected);
    }

    fn auditor_egress() -> LlmEgress {
        serde_json::from_str(
            r#"{"anthropic_base_url":"https://test.auditor.int.speednet.pl/api/ai-egress/anthropic","headers":{"X-Auditor-Host-Token":"TOKEN_HOSTA"},"project_header":"X-Auditor-Project"}"#,
        )
        .unwrap()
    }

    fn routes_of(json: &str) -> Vec<serde_json::Value> {
        let doc: serde_json::Value = serde_json::from_str(json).unwrap();
        doc["routes"].as_array().unwrap().clone()
    }

    #[test]
    fn egress_policy_points_the_anthropic_route_at_the_gateway_with_its_headers() {
        let egress = auditor_egress();
        let json = render_full_mix(&[], AnthropicEndpoint::of(Some(&egress), "acme"));
        let anthropic = &routes_of(&json)[0];
        assert_eq!(anthropic["prefix"], "anthropic");
        assert_eq!(
            anthropic["base_url"],
            "https://test.auditor.int.speednet.pl/api/ai-egress/anthropic"
        );
        assert_eq!(anthropic["auth"], "passthrough");
        assert_eq!(anthropic["headers"]["X-Auditor-Host-Token"], "TOKEN_HOSTA");
    }

    #[test]
    fn egress_policy_leaves_the_other_providers_routes_unchanged() {
        let egress = auditor_egress();
        let with = routes_of(&render_full_mix(
            &[],
            AnthropicEndpoint::of(Some(&egress), "acme"),
        ));
        let without = routes_of(&render_full_mix(&[], AnthropicEndpoint::of(None, "acme")));
        assert_eq!(with[1..], without[1..]);
    }

    #[test]
    fn openrouter_route_prefix_follows_a_custom_entry_id_not_a_hardcoded_literal() {
        let llm = LlmConfig {
            providers: vec![LlmProviderEntry {
                has_api_key: true,
                ..entry("my-or", LlmProviderKind::OpenRouter)
            }],
            active: Some(active_of("my-or")),
            ..Default::default()
        };
        let json = render_proxy_config(&llm);
        assert!(
            json.contains(r#""prefix":"my-or""#),
            "route prefix must be the entry's own id, not a hardcoded 'openrouter': {json}"
        );
        assert!(
            !json.contains(r#""prefix":"openrouter""#),
            "must not fall back to the hardcoded literal: {json}"
        );
    }

    #[test]
    fn anthropic_route_kind_reflects_active_provider() {
        let mut cfg = full_provider_mix();
        cfg.active = Some(LlmActive {
            provider_id: "anthropic-key".into(),
            model: None,
        });
        let out = render_proxy_config(&cfg);
        assert!(out.contains(r#""prefix":"anthropic""#));
        assert!(out.contains(r#""provider_kind":"anthropic_api_key""#));
    }

    #[test]
    fn a_project_without_an_active_provider_renders_no_route() {
        let mut logged_out = full_provider_mix();
        logged_out.active = None;
        let dangling = LlmConfig {
            active: Some(active_of("ghost")),
            ..full_provider_mix()
        };
        for llm in [LlmConfig::default(), logged_out, dangling] {
            assert_eq!(render_proxy_config(&llm), r#"{"routes":[]}"#);
        }
    }

    #[test]
    fn local_route_carries_kind_and_id() {
        let out = render_proxy_config(&full_provider_mix());
        assert!(out.contains(
            r#"{"prefix":"local","base_url":"http://host.docker.internal:9000","auth":"none","provider_kind":"local","provider_id":"local"}"#
        ));
    }

    #[test]
    fn render_accepts_v1_persisted_trailing_slash_base_url() {
        for stored in [
            "http://host.docker.internal:9000/v1/",
            "http://host.docker.internal:9000/",
        ] {
            let llm = LlmConfig {
                providers: vec![LlmProviderEntry {
                    base_url: Some(stored.into()),
                    ..entry("local", LlmProviderKind::Local)
                }],
                active: Some(active_of("local")),
                ..Default::default()
            };
            let json = render_proxy_config(&llm);
            assert!(
                json.contains(r#""prefix":"local","base_url":"http://host.docker.internal:9000""#),
                "stored '{stored}' must normalize to a live route: {json}"
            );
        }
    }

    #[test]
    fn render_strips_trailing_v1_so_forwarder_does_not_double_it() {
        let llm = LlmConfig {
            providers: vec![LlmProviderEntry {
                base_url: Some("http://host.docker.internal:9000/v1".into()),
                ..entry("local", LlmProviderKind::Local)
            }],
            active: Some(active_of("local")),
            ..Default::default()
        };
        let out = render_proxy_config(&llm);
        assert!(
            out.contains(r#""prefix":"local","base_url":"http://host.docker.internal:9000""#),
            "trailing /v1 must be stripped, got: {out}"
        );
        assert!(!out.contains("/v1\""), "no /v1 should remain: {out}");
    }

    #[test]
    fn render_never_embeds_key_values_or_canonical_names() {
        let llm = LlmConfig {
            providers: vec![
                LlmProviderEntry {
                    has_api_key: true,
                    ..entry("openrouter", LlmProviderKind::OpenRouter)
                },
                LlmProviderEntry {
                    has_api_key: true,
                    ..entry("anthropic-key", LlmProviderKind::AnthropicApiKey)
                },
            ],
            active: Some(active_of("openrouter")),
            ..Default::default()
        };
        let json = render_proxy_config(&llm);
        assert!(!json.contains("ANTHROPIC_API_KEY"));
        assert!(!json.contains("ANTHROPIC_AUTH_TOKEN"));
        assert!(!json.contains("sk-"));
        assert!(json.contains("SPW_KEY_OPENROUTER"));
    }

    #[test]
    fn render_oauth_only_has_anthropic_passthrough_only() {
        let llm = LlmConfig {
            providers: vec![entry("anthropic", LlmProviderKind::AnthropicOauth)],
            active: Some(active_of("anthropic")),
            ..Default::default()
        };
        let json = render_proxy_config(&llm);
        assert!(
            json.contains(r#""prefix":"anthropic""#),
            "anthropic passthrough must be present: {json}"
        );
        assert!(
            json.contains(r#""auth":"passthrough""#),
            "must be passthrough: {json}"
        );
        let route_count = json.matches(r#""prefix":"#).count();
        assert_eq!(
            route_count, 1,
            "oauth-only must have exactly one route: {json}"
        );
    }

    #[test]
    fn render_skips_local_without_base_url_and_invalid_ids() {
        let mut bad_id = entry("ok-id", LlmProviderKind::OpenRouter);
        bad_id.id = "Bad.Id".into();
        let llm = LlmConfig {
            providers: vec![entry("local", LlmProviderKind::Local), bad_id],
            ..Default::default()
        };
        let json = render_proxy_config(&llm);
        assert!(
            !json.contains(r#""prefix":"local""#),
            "no base_url → skipped: {json}"
        );
        assert!(!json.contains("Bad.Id"), "invalid id → skipped: {json}");
    }

    #[test]
    fn render_skips_provider_with_invalid_base_url() {
        for bad in [
            "http://user:pass@host.docker.internal:9000",
            "file:///etc/passwd",
            "http://host.docker.internal:9000/a/b",
        ] {
            let llm = LlmConfig {
                providers: vec![LlmProviderEntry {
                    base_url: Some(bad.into()),
                    ..entry("local", LlmProviderKind::Local)
                }],
                ..Default::default()
            };
            let json = render_proxy_config(&llm);
            assert!(
                !json.contains(r#""prefix":"local""#),
                "invalid base_url '{bad}' must be skipped, got: {json}"
            );
        }
    }

    fn forges_with(
        integrations: &ResolvedIntegrationsConfig,
        gitlab_host_url: Option<&str>,
    ) -> (tempfile::TempDir, Vec<GitForge>) {
        forges_with_lists(
            integrations,
            gitlab_host_url,
            &GitRepositoryLists::default(),
        )
    }

    fn forges_with_lists(
        integrations: &ResolvedIntegrationsConfig,
        gitlab_host_url: Option<&str>,
        lists: &GitRepositoryLists,
    ) -> (tempfile::TempDir, Vec<GitForge>) {
        let dir = tempfile::tempdir().unwrap();
        if let Some(host_url) = gitlab_host_url {
            let gitlab =
                super::super::tokens::resolve_tokens_dir_in(dir.path(), "proj").join("gitlab");
            std::fs::create_dir_all(&gitlab).unwrap();
            std::fs::write(gitlab.join("host_url"), host_url).unwrap();
        }
        let forges = git_forges_in(
            dir.path(),
            "proj",
            integrations,
            lists,
            &AccessPolicy::default(),
        );
        (dir, forges)
    }

    fn both_forges_enabled() -> ResolvedIntegrationsConfig {
        ResolvedIntegrationsConfig {
            github: true,
            gitlab: true,
            ..Default::default()
        }
    }

    fn rendered_git_forges(forges: &[GitForge]) -> serde_json::Value {
        let json = render_full_mix(forges, AnthropicEndpoint::of(None, "proj"));
        serde_json::from_str::<serde_json::Value>(&json).unwrap()["git_forges"].clone()
    }

    #[test]
    fn git_forges_are_absent_when_no_integration_is_enabled() {
        let (_dir, forges) = forges_with(
            &ResolvedIntegrationsConfig::default(),
            Some("https://gitlab.example.com"),
        );
        assert!(forges.is_empty());
        let json = render_full_mix(&forges, AnthropicEndpoint::of(None, "proj"));
        assert!(!json.contains("git_forges"), "{json}");
    }

    #[test]
    fn git_forges_render_github_and_default_gitlab_sorted_by_host() {
        let (_dir, forges) = forges_with(&both_forges_enabled(), None);
        assert_eq!(
            rendered_git_forges(&forges),
            serde_json::json!([
                {"host": "github.com", "base_url": "https://github.com", "login": "x-access-token", "token_file": "/git-tokens/github/token", "repositories": []},
                {"host": "gitlab.com", "base_url": "https://gitlab.com", "login": "oauth2", "token_file": "/git-tokens/gitlab/token", "repositories": []}
            ])
        );
    }

    fn lists(github: &[&str], gitlab: &[&str]) -> GitRepositoryLists {
        GitRepositoryLists {
            github: github.iter().map(|s| s.to_string()).collect(),
            gitlab: gitlab.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn repositories_of<'a>(forges: &'a [GitForge], host: &str) -> &'a [String] {
        &forges.iter().find(|f| f.host == host).unwrap().repositories
    }

    #[test]
    fn git_forges_carry_their_own_repository_list() {
        let (_dir, forges) = forges_with_lists(
            &both_forges_enabled(),
            None,
            &lists(
                &["Speednet-Software/Speedwave", "other/*"],
                &["group/sub/repo"],
            ),
        );
        assert_eq!(
            repositories_of(&forges, "github.com"),
            ["other/*", "speednet-software/speedwave"]
        );
        assert_eq!(repositories_of(&forges, "gitlab.com"), ["group/sub/repo"]);
        let json = rendered_git_forges(&forges);
        assert_eq!(
            json[0]["repositories"],
            serde_json::json!(["other/*", "speednet-software/speedwave"])
        );
        assert_eq!(
            json[1]["repositories"],
            serde_json::json!(["group/sub/repo"])
        );
    }

    #[test]
    fn git_forges_sort_and_deduplicate_the_normalised_entries() {
        let (_dir, forges) = forges_with_lists(
            &ResolvedIntegrationsConfig {
                github: true,
                ..Default::default()
            },
            None,
            &lists(
                &[
                    "b/repo",
                    "https://github.com/B/Repo.git",
                    "github.com/a/repo",
                    "a/repo",
                ],
                &[],
            ),
        );
        assert_eq!(repositories_of(&forges, "github.com"), ["a/repo", "b/repo"]);
    }

    #[test]
    fn git_forges_drop_entries_that_no_longer_validate_for_the_host() {
        let (_dir, forges) = forges_with_lists(
            &both_forges_enabled(),
            Some("https://gitlab.example.com"),
            &lists(
                &["ok/repo", "*", "a/*/b", "gitlab.example.com/moved/repo", ""],
                &[
                    "team/app",
                    "https://gitlab.com/old/host",
                    "github.com:not/here.git",
                ],
            ),
        );
        assert_eq!(repositories_of(&forges, "github.com"), ["ok/repo"]);
        assert_eq!(repositories_of(&forges, "gitlab.example.com"), ["team/app"]);
    }

    #[test]
    fn git_forges_of_a_disabled_integration_ignore_its_list() {
        let (_dir, forges) = forges_with_lists(
            &ResolvedIntegrationsConfig {
                github: true,
                ..Default::default()
            },
            None,
            &lists(&["a/b"], &["c/d"]),
        );
        assert_eq!(forges.len(), 1);
        assert_eq!(repositories_of(&forges, "github.com"), ["a/b"]);
    }

    #[test]
    fn git_forges_render_an_empty_list_as_an_empty_array() {
        let (_dir, forges) = forges_with_lists(
            &ResolvedIntegrationsConfig {
                github: true,
                ..Default::default()
            },
            None,
            &lists(&["*"], &[]),
        );
        assert!(forges[0].repositories.is_empty());
        let json = render_full_mix(&forges, AnthropicEndpoint::of(None, "proj"));
        assert!(json.contains(r#""repositories":[]"#), "{json}");
        assert_eq!(
            rendered_git_forges(&forges)[0]["repositories"],
            serde_json::json!([])
        );
    }

    fn composed(managed: bool, project: bool, modes: &[(&str, AccessMode)]) -> AccessPolicy {
        let service_modes = modes
            .iter()
            .map(|(service, mode)| ((*service).to_string(), *mode))
            .collect();
        speedwave_access_policy::compose_access_policy(&speedwave_access_policy::AccessInputs {
            managed_read_only: managed,
            project_read_only: project,
            service_modes: &service_modes,
        })
    }

    fn rendered_access_modes(access: &AccessPolicy) -> Vec<(String, Option<String>)> {
        let dir = tempfile::tempdir().unwrap();
        let forges = git_forges_in(
            dir.path(),
            "proj",
            &both_forges_enabled(),
            &GitRepositoryLists::default(),
            access,
        );
        rendered_git_forges(&forges)
            .as_array()
            .unwrap()
            .iter()
            .map(|forge| {
                (
                    forge["host"].as_str().unwrap().to_string(),
                    forge.get("access").map(|a| a.as_str().unwrap().to_string()),
                )
            })
            .collect()
    }

    fn mode(host: &str, access: Option<&str>) -> (String, Option<String>) {
        (host.to_string(), access.map(str::to_string))
    }

    #[test]
    fn git_forges_carry_no_access_key_while_nothing_is_read_only() {
        assert_eq!(
            rendered_access_modes(&composed(false, false, &[])),
            [mode("github.com", None), mode("gitlab.com", None)]
        );
    }

    #[test]
    fn integration_mode_makes_only_that_forge_read_only() {
        assert_eq!(
            rendered_access_modes(&composed(false, false, &[("github", AccessMode::ReadOnly)])),
            [
                mode("github.com", Some("read_only")),
                mode("gitlab.com", None)
            ]
        );
        assert_eq!(
            rendered_access_modes(&composed(false, false, &[("gitlab", AccessMode::ReadOnly)])),
            [
                mode("github.com", None),
                mode("gitlab.com", Some("read_only"))
            ]
        );
    }

    #[test]
    fn other_integrations_modes_do_not_touch_the_forges() {
        assert_eq!(
            rendered_access_modes(&composed(false, false, &[("slack", AccessMode::ReadOnly)])),
            [mode("github.com", None), mode("gitlab.com", None)]
        );
    }

    #[test]
    fn project_wide_mode_makes_every_forge_read_only() {
        assert_eq!(
            rendered_access_modes(&composed(false, true, &[])),
            [
                mode("github.com", Some("read_only")),
                mode("gitlab.com", Some("read_only"))
            ]
        );
    }

    #[test]
    fn mdm_makes_every_forge_read_only_even_when_an_integration_says_full() {
        assert_eq!(
            rendered_access_modes(&composed(
                true,
                false,
                &[("github", AccessMode::Full), ("gitlab", AccessMode::Full)]
            )),
            [
                mode("github.com", Some("read_only")),
                mode("gitlab.com", Some("read_only"))
            ]
        );
    }

    #[test]
    fn state_digest_changes_with_the_access_mode_of_a_forge() {
        let dir = tempfile::tempdir().unwrap();
        let digest_with = |access: &AccessPolicy| {
            let forges = git_forges_in(
                dir.path(),
                "proj",
                &both_forges_enabled(),
                &GitRepositoryLists::default(),
                access,
            );
            let content = rendered_content(dir.path(), &full_provider_mix(), &forges);
            proxy_state_digest_in(&content, dir.path(), "proj").unwrap()
        };
        let full = digest_with(&composed(false, false, &[]));
        let read_only = digest_with(&composed(false, true, &[]));
        assert_ne!(full, read_only);
        assert_eq!(full, digest_with(&composed(false, false, &[])));
    }

    #[test]
    fn git_forges_sort_by_host_not_by_integration() {
        let (_dir, forges) =
            forges_with(&both_forges_enabled(), Some("https://git.corp.example\n"));
        let hosts: Vec<&str> = forges.iter().map(|f| f.host.as_str()).collect();
        assert_eq!(hosts, ["git.corp.example", "github.com"]);
    }

    #[test]
    fn git_forges_gitlab_empty_host_url_falls_back_to_default() {
        let (_dir, forges) = forges_with(&both_forges_enabled(), Some("  \n"));
        assert!(forges.iter().any(|f| f.host == "gitlab.com"));
    }

    #[test]
    fn git_forges_skip_gitlab_when_host_url_is_unreadable() {
        let dir = tempfile::tempdir().unwrap();
        let gitlab = super::super::tokens::resolve_tokens_dir_in(dir.path(), "proj").join("gitlab");
        std::fs::create_dir_all(gitlab.join("host_url")).unwrap();
        let forges = git_forges_in(
            dir.path(),
            "proj",
            &ResolvedIntegrationsConfig {
                gitlab: true,
                ..Default::default()
            },
            &GitRepositoryLists::default(),
            &AccessPolicy::default(),
        );
        assert!(forges.is_empty());
    }

    #[test]
    fn git_forges_gitlab_missing_host_url_falls_back_to_default() {
        let (_dir, forges) = forges_with(
            &ResolvedIntegrationsConfig {
                gitlab: true,
                ..Default::default()
            },
            None,
        );
        assert_eq!(forges[0].host, "gitlab.com");
    }

    #[test]
    fn git_forges_gitlab_keeps_scheme_and_authority_and_drops_query_and_fragment() {
        let (_dir, forges) = forges_with(
            &ResolvedIntegrationsConfig {
                gitlab: true,
                ..Default::default()
            },
            Some("https://GitLab.Example.com:8443/?x=1#f"),
        );
        let json = rendered_git_forges(&forges);
        assert_eq!(json[0]["host"], "gitlab.example.com:8443");
        assert_eq!(json[0]["base_url"], "https://gitlab.example.com:8443");
    }

    #[test]
    fn git_forges_gitlab_under_a_sub_path_sends_it_in_the_base_url_not_the_host() {
        let (_dir, forges) = forges_with(
            &ResolvedIntegrationsConfig {
                gitlab: true,
                ..Default::default()
            },
            Some("https://gitlab.example.com:8443/corp/gitlab/"),
        );
        let json = rendered_git_forges(&forges);
        assert_eq!(json[0]["host"], "gitlab.example.com:8443");
        assert_eq!(
            json[0]["base_url"],
            "https://gitlab.example.com:8443/corp/gitlab"
        );
    }

    #[test]
    fn git_forges_skip_gitlab_hosts_that_are_not_plain_https() {
        for bad in [
            "http://gitlab.example.com",
            "gitlab.example.com",
            "ssh://git@gitlab.example.com",
            "https://user:pw@gitlab.example.com",
            "https://",
        ] {
            let (_dir, forges) = forges_with(
                &ResolvedIntegrationsConfig {
                    gitlab: true,
                    ..Default::default()
                },
                Some(bad),
            );
            assert!(forges.is_empty(), "'{bad}' must be skipped");
        }
    }

    #[test]
    fn render_proxy_config_carries_git_forges() {
        let dir = tempfile::tempdir().unwrap();
        let forges = git_forges_in(
            dir.path(),
            "proj",
            &ResolvedIntegrationsConfig {
                github: true,
                ..Default::default()
            },
            &GitRepositoryLists::default(),
            &AccessPolicy::default(),
        );
        let rendered = rendered_content(dir.path(), &full_provider_mix(), &forges);
        assert!(
            rendered.contains(r#""git_forges":[{"host":"github.com""#),
            "{rendered}"
        );
    }

    #[test]
    fn state_digest_tracks_config_and_key_lifecycle() {
        let dir = tempfile::tempdir().unwrap();
        let llm = LlmConfig {
            providers: vec![entry("local", LlmProviderKind::Local)],
            active: Some(active_of("local")),
            ..Default::default()
        };
        let content = rendered_content(dir.path(), &llm, &[]);

        let d1 = proxy_state_digest_in(&content, dir.path(), "proj").unwrap();
        assert_eq!(d1.len(), 64);
        assert!(d1.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(
            d1,
            proxy_state_digest_in(&content, dir.path(), "proj").unwrap()
        );

        store_provider_key(dir.path(), "proj", "openrouter", "sk-or-v1-abc");
        let d2 = proxy_state_digest_in(&content, dir.path(), "proj").unwrap();
        assert_ne!(d1, d2);
        assert!(!d2.contains("sk-or-v1-abc"));

        store_provider_key(dir.path(), "proj", "openrouter", "sk-or-v1-xyz");
        let d3 = proxy_state_digest_in(&content, dir.path(), "proj").unwrap();
        assert_ne!(d2, d3, "same-length key rotation must change the digest");

        let name = SecretName::llm_provider_key("proj", "openrouter").unwrap();
        SecretStore::open(dir.path())
            .unwrap()
            .delete(&name)
            .unwrap();
        let d4 = proxy_state_digest_in(&content, dir.path(), "proj").unwrap();
        assert_ne!(d3, d4);
        assert_eq!(d1, d4, "removing the key restores the original digest");

        let llm2 = LlmConfig {
            providers: vec![LlmProviderEntry {
                has_api_key: true,
                ..entry("openrouter", LlmProviderKind::OpenRouter)
            }],
            active: Some(active_of("openrouter")),
            ..Default::default()
        };
        let content2 = rendered_content(dir.path(), &llm2, &[]);
        assert_ne!(content, content2);
        assert_ne!(
            d1,
            proxy_state_digest_in(&content2, dir.path(), "proj").unwrap()
        );
    }

    #[test]
    fn state_digest_is_not_an_unsalted_hash_of_the_key() {
        use sha2::{Digest, Sha256};
        let dir = tempfile::tempdir().unwrap();
        store_provider_key(dir.path(), "proj", "openrouter", "sk-weak");
        let content = r#"{"routes":[]}"#;
        let digest = proxy_state_digest_in(content, dir.path(), "proj").unwrap();

        let mut unsalted = Sha256::new();
        unsalted.update(super::super::secret_slots::PROXY_CONFIG_FILE.as_bytes());
        unsalted.update(b"\0");
        unsalted.update(content.as_bytes());
        unsalted.update(b"\0");
        unsalted.update(b"openrouter_api_key\0");
        unsalted.update(Sha256::digest(b"sk-weak"));
        unsalted.update(b"\n");
        assert_ne!(digest, speedwave_crypto::hex_encode(&unsalted.finalize()));
    }

    #[test]
    fn state_digest_of_the_same_key_differs_between_installs() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let content = r#"{"routes":[]}"#;
        for dir in [&first, &second] {
            store_provider_key(dir.path(), "proj", "openrouter", "sk-same");
        }
        let before = proxy_state_digest_in(content, first.path(), "proj").unwrap();
        assert_eq!(
            before,
            proxy_state_digest_in(content, first.path(), "proj").unwrap()
        );
        assert_ne!(
            before,
            proxy_state_digest_in(content, second.path(), "proj").unwrap()
        );
    }

    #[test]
    fn state_digest_covers_the_rendered_content() {
        let dir = tempfile::tempdir().unwrap();
        let llm = LlmConfig {
            providers: vec![entry("local", LlmProviderKind::Local)],
            active: Some(active_of("local")),
            ..Default::default()
        };
        let content = rendered_content(dir.path(), &llm, &[]);
        let d1 = proxy_state_digest_in(&content, dir.path(), "proj").unwrap();
        assert_ne!(
            d1,
            proxy_state_digest_in(r#"{"routes":[]}"#, dir.path(), "proj").unwrap()
        );
    }

    #[test]
    fn state_digest_changes_with_the_repository_list_of_a_forge() {
        let dir = tempfile::tempdir().unwrap();
        let github = ResolvedIntegrationsConfig {
            github: true,
            ..Default::default()
        };
        let digest_with = |entries: &[&str]| {
            let forges = git_forges_in(
                dir.path(),
                "proj",
                &github,
                &lists(entries, &[]),
                &AccessPolicy::default(),
            );
            let content = rendered_content(dir.path(), &full_provider_mix(), &forges);
            proxy_state_digest_in(&content, dir.path(), "proj").unwrap()
        };
        let empty = digest_with(&[]);
        let one = digest_with(&["owner/repo"]);
        let two = digest_with(&["owner/repo", "other/repo"]);
        assert_ne!(empty, one);
        assert_ne!(one, two);
        assert_eq!(one, digest_with(&["owner/repo"]));
    }

    #[test]
    fn state_digest_handles_a_store_without_keys() {
        let dir = tempfile::tempdir().unwrap();
        let content = r#"{"routes":[]}"#;
        let d = proxy_state_digest_in(content, dir.path(), "proj").unwrap();
        assert_eq!(d.len(), 64);
        assert_eq!(
            d,
            proxy_state_digest_in(content, dir.path(), "proj").unwrap()
        );
        assert_ne!(d, proxy_state_digest_in("{}", dir.path(), "proj").unwrap());
    }

    #[test]
    fn render_proxy_config_does_not_overwrite_existing_llm_key() {
        let dir = tempfile::tempdir().unwrap();
        let llm = LlmConfig {
            providers: vec![LlmProviderEntry {
                has_api_key: true,
                base_url: Some("http://host.docker.internal:9000".into()),
                ..entry("local", LlmProviderKind::Local)
            }],
            ..Default::default()
        };
        store_provider_key(dir.path(), "proj", "local", "sk-rotated");
        rendered_content(dir.path(), &llm, &[]);
        assert_eq!(
            stored_key(dir.path(), "local").as_deref(),
            Some("sk-rotated"),
            "render_proxy_config_in must not touch an existing key in the store"
        );
    }

    #[test]
    fn render_renders_bearer_when_has_api_key_set() {
        let dir = tempfile::tempdir().unwrap();
        let llm = LlmConfig {
            providers: vec![LlmProviderEntry {
                base_url: Some("http://10.0.0.1:4000".into()),
                has_api_key: true,
                ..entry("local", LlmProviderKind::Local)
            }],
            active: Some(active_of("local")),
            ..LlmConfig::default()
        };
        store_provider_key(dir.path(), "proj", "local", "sk-real");
        let rendered = rendered_content(dir.path(), &llm, &[]);
        assert!(
            rendered.contains(r#""swap_env":"SPW_KEY_LOCAL""#),
            "local route must use bearer when has_api_key is set: {rendered}"
        );
        assert!(!rendered
            .contains(r#""prefix":"local","base_url":"http://10.0.0.1:4000","auth":"none""#));
    }
}
