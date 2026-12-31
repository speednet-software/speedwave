use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::codec::Format;

const CALLER_TOKEN_FILE: &str = "caller-token";

#[derive(Debug, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum Auth {
    #[serde(deserialize_with = "de_bare_auth")]
    Bare(BareAuth),
    Swap {
        #[serde(rename = "swap_env")]
        env: String,
        scheme: Scheme,
    },
}

#[derive(Debug, PartialEq)]
pub enum BareAuth {
    Passthrough,
    None,
}

fn de_bare_auth<'de, D: serde::Deserializer<'de>>(d: D) -> Result<BareAuth, D::Error> {
    use serde::de::Error;
    match String::deserialize(d)?.as_str() {
        "passthrough" => Ok(BareAuth::Passthrough),
        "none" => Ok(BareAuth::None),
        other => Err(D::Error::custom(format!(
            "expected \"passthrough\" or \"none\", got {other:?}"
        ))),
    }
}

#[derive(Debug, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Scheme {
    Bearer,
    None,
}

#[derive(Default, Deserialize)]
#[serde(transparent)]
pub struct StaticHeaders(BTreeMap<String, String>);

impl StaticHeaders {
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
    }
}

impl std::fmt::Debug for StaticHeaders {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.0.keys()).finish()
    }
}

#[derive(Debug, Deserialize)]
pub struct Route {
    pub prefix: String,
    pub base_url: String,
    pub auth: Auth,
    #[serde(default)]
    pub provider_kind: String,
    #[serde(default)]
    pub provider_id: String,
    #[serde(default)]
    pub headers: StaticHeaders,
    #[serde(default)]
    pub format: Format,
}

#[derive(Debug, Deserialize)]
pub struct GitForge {
    pub host: String,
    pub base_url: String,
    pub login: String,
    pub token_file: PathBuf,
    #[serde(default)]
    pub repositories: Vec<String>,
    #[serde(default)]
    pub access: speedwave_access_policy::AccessMode,
}

impl GitForge {
    pub fn allows(&self, repo: &str) -> bool {
        let wanted = normalise(repo);
        self.repositories
            .iter()
            .any(|entry| entry_matches(&normalise(entry), &wanted))
    }
}

pub(crate) fn normalise(path: &str) -> String {
    let lowered = path.trim_matches('/').to_ascii_lowercase();
    match lowered.strip_suffix(".git") {
        Some(stripped) => stripped.to_string(),
        None => lowered,
    }
}

fn entry_matches(entry: &str, repo: &str) -> bool {
    if !entry.contains('*') {
        return entry == repo;
    }
    match entry.strip_suffix("/*") {
        Some(prefix) if !prefix.contains('*') => repo
            .strip_prefix(prefix)
            .and_then(|rest| rest.strip_prefix('/'))
            .is_some_and(|rest| !rest.is_empty()),
        _ => false,
    }
}

#[derive(Deserialize)]
pub struct Config {
    pub routes: Vec<Route>,
    #[serde(default)]
    pub git_forges: Vec<GitForge>,
    #[serde(skip)]
    pub caller_token_file: Option<PathBuf>,
    #[serde(skip)]
    pub usage_path: PathBuf,
    #[serde(skip, default = "build_forward_client")]
    pub client: reqwest::Client,
    #[serde(skip, default = "crate::pii::load_engine_state")]
    pub pii: std::sync::Arc<crate::pii::PiiEngineState>,
    #[serde(skip, default = "resolve_audit_dir")]
    pub audit_dir: Option<PathBuf>,
    /// Host-side NER detector (ADR-096); present only when the renderer saw a live detector.
    #[serde(skip)]
    pub ner: Option<std::sync::Arc<crate::ner::NerClient>>,
}

fn resolve_audit_dir() -> Option<PathBuf> {
    std::env::var("AUDIT_DIR").ok().map(PathBuf::from)
}

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("routes", &self.routes)
            .field("git_forges", &self.git_forges)
            .field("caller_token_file", &self.caller_token_file)
            .field("usage_path", &self.usage_path)
            .field("ner", &self.ner)
            .finish_non_exhaustive()
    }
}

fn build_forward_client() -> reqwest::Client {
    let build = || {
        reqwest::Client::builder()
            .use_rustls_tls()
            .redirect(reqwest::redirect::Policy::none())
    };
    build().build().unwrap_or_else(|e| {
        log::warn!("forward client build failed ({e}), retrying without proxy env vars");
        build().no_proxy().build().unwrap_or_else(|e| {
            log::error!("failed to build proxy forward client: {e}");
            std::process::exit(1);
        })
    })
}

impl Default for Config {
    fn default() -> Self {
        Self {
            routes: Vec::new(),
            git_forges: Vec::new(),
            caller_token_file: None,
            usage_path: PathBuf::from(
                std::env::var("SPW_USAGE_PATH")
                    .unwrap_or_else(|_| "/usage/usage.jsonl".to_string()),
            ),
            client: build_forward_client(),
            pii: crate::pii::load_engine_state(),
            audit_dir: resolve_audit_dir(),
            ner: None,
        }
    }
}

#[derive(Deserialize)]
struct RoutesFile {
    routes: Vec<Route>,
    #[serde(default)]
    git_forges: Vec<GitForge>,
    #[serde(default)]
    ner: Option<crate::ner::NerConfig>,
}

impl Config {
    pub fn load_from(path: &std::path::Path) -> Result<Self, Box<dyn std::error::Error>> {
        let raw = std::fs::read_to_string(path)
            .map_err(|e| format!("reading {}: {e}", path.display()))?;
        let parsed: RoutesFile =
            serde_json::from_str(&raw).map_err(|e| format!("parsing {}: {e}", path.display()))?;
        let ner = match parsed.ner {
            Some(cfg) => Some(std::sync::Arc::new(
                crate::ner::NerClient::from_config(cfg)
                    .map_err(|e| format!("invalid ner section in {}: {e}", path.display()))?,
            )),
            None => None,
        };
        Ok(Self {
            routes: parsed.routes,
            git_forges: parsed.git_forges,
            caller_token_file: Some(path.with_file_name(CALLER_TOKEN_FILE)),
            ner,
            ..Self::default()
        })
    }
}

pub fn resolve<'a>(cfg: &'a Config, model: &str) -> Option<&'a Route> {
    if model.is_empty() {
        return None;
    }
    let prefix = match model.split_once('/') {
        Some((p, _)) => p,
        None => "anthropic",
    };
    resolve_prefix(cfg, Format::Messages, prefix)
}

pub(crate) fn resolve_prefix<'a>(
    cfg: &'a Config,
    format: Format,
    prefix: &str,
) -> Option<&'a Route> {
    cfg.routes
        .iter()
        .find(|r| r.prefix == prefix && r.format == format)
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::unwrap_used,
        reason = "test fixture setup, failure aborts the test"
    )]
    use super::*;

    fn fixture_config() -> Config {
        Config {
            routes: vec![
                Route {
                    prefix: "anthropic".to_string(),
                    base_url: "https://api.anthropic.com".to_string(),
                    auth: Auth::Bare(BareAuth::Passthrough),
                    provider_kind: "anthropic_oauth".to_string(),
                    provider_id: "anthropic".to_string(),
                    headers: Default::default(),
                    format: Format::Messages,
                },
                Route {
                    prefix: "openrouter".to_string(),
                    base_url: "https://openrouter.ai/api".to_string(),
                    auth: Auth::Swap {
                        env: "SPW_KEY_OPENROUTER".to_string(),
                        scheme: Scheme::Bearer,
                    },
                    provider_kind: "openrouter".to_string(),
                    provider_id: "openrouter".to_string(),
                    headers: Default::default(),
                    format: Format::Messages,
                },
                Route {
                    prefix: "local".to_string(),
                    base_url: "http://10.0.0.1:8080".to_string(),
                    auth: Auth::Swap {
                        env: "SPW_KEY_LOCAL".to_string(),
                        scheme: Scheme::None,
                    },
                    provider_kind: "local".to_string(),
                    provider_id: "local".to_string(),
                    headers: Default::default(),
                    format: Format::Messages,
                },
            ],
            usage_path: PathBuf::from("/usage/usage.jsonl"),
            ..Default::default()
        }
    }

    fn forge_allowing(repositories: &[&str]) -> GitForge {
        GitForge {
            host: "github.com".to_string(),
            base_url: "https://github.com".to_string(),
            login: "x-access-token".to_string(),
            token_file: PathBuf::from("/git-tokens/github/token"),
            repositories: repositories.iter().map(|r| r.to_string()).collect(),
            access: speedwave_access_policy::AccessMode::Full,
        }
    }

    #[test]
    fn exact_entry_matches_only_the_same_repository() {
        let forge = forge_allowing(&["owner/repo"]);
        assert!(forge.allows("owner/repo"));
        assert!(forge.allows("Owner/Repo.GIT"));
        assert!(!forge.allows("owner/repo-fork"));
        assert!(!forge.allows("owner/repo/sub"));
        assert!(!forge.allows("other/owner/repo"));
    }

    #[test]
    fn prefix_wildcard_matches_repositories_below_the_prefix() {
        let forge = forge_allowing(&["group/*", "a/b/*"]);
        assert!(forge.allows("group/repo"));
        assert!(forge.allows("Group/Team/Repo.git"));
        assert!(forge.allows("a/b/c"));
        assert!(!forge.allows("group"));
        assert!(!forge.allows("a/b"));
        assert!(!forge.allows("group-evil/repo"));
        assert!(!forge.allows("a/bc/d"));
    }

    #[test]
    fn rejected_wildcard_shapes_match_nothing() {
        let forge = forge_allowing(&["*", "a/*/b", "owner/re*", "*/repo"]);
        for repo in ["a/x/b", "owner/repo", "owner/re", "a/b", "x"] {
            assert!(!forge.allows(repo), "{repo}");
        }
    }

    #[test]
    fn anthropic_prefix_routes_to_passthrough() {
        let cfg = fixture_config();
        let r = resolve(&cfg, "claude-opus-4-8").unwrap();
        assert_eq!(r.auth, Auth::Bare(BareAuth::Passthrough));
    }

    #[test]
    fn openrouter_prefix_swaps_bearer_key() {
        let cfg = fixture_config();
        let r = resolve(&cfg, "openrouter/anthropic/claude-3.5-sonnet").unwrap();
        assert!(matches!(&r.auth, Auth::Swap { env, .. } if env == "SPW_KEY_OPENROUTER"));
    }

    #[test]
    fn unknown_prefix_returns_none() {
        assert!(resolve(&fixture_config(), "mistral/large").is_none());
    }

    #[test]
    fn bare_model_with_multiple_slashes_uses_first_segment() {
        let cfg = fixture_config();
        let r = resolve(&cfg, "openrouter/meta/llama-3/8b").unwrap();
        assert!(matches!(&r.auth, Auth::Swap { env, .. } if env == "SPW_KEY_OPENROUTER"));
    }

    #[test]
    fn empty_model_returns_none() {
        assert!(resolve(&fixture_config(), "").is_none());
    }

    #[test]
    fn route_deserializes_provider_kind_and_id() {
        let json = r#"{"routes":[{"prefix":"openrouter","base_url":"https://openrouter.ai/api","auth":{"swap_env":"SPW_KEY_OPENROUTER","scheme":"bearer"},"provider_kind":"openrouter","provider_id":"openrouter"}],"usage_path":null}"#;
        let cfg: Config = serde_json::from_str(json).unwrap();
        assert_eq!(cfg.routes[0].provider_kind, "openrouter");
        assert_eq!(cfg.routes[0].provider_id, "openrouter");
    }

    #[test]
    fn route_debug_names_the_headers_and_hides_their_values() {
        let json = r#"{"prefix":"anthropic","base_url":"https://gw.example/anthropic","auth":"passthrough","headers":{"X-Auditor-Host-Token":"TOKEN_HOSTA"}}"#;
        let route: Route = serde_json::from_str(json).unwrap();
        let shown = format!("{route:?}");
        assert!(shown.contains("X-Auditor-Host-Token"), "{shown}");
        assert!(!shown.contains("TOKEN_HOSTA"), "{shown}");
    }

    #[test]
    fn build_forward_client_succeeds_on_primary_path() {
        let _client = build_forward_client();
    }

    #[test]
    fn build_forward_client_no_proxy_fallback_chain_builds() {
        let build = || {
            reqwest::Client::builder()
                .use_rustls_tls()
                .redirect(reqwest::redirect::Policy::none())
        };
        let result = build().no_proxy().build();
        assert!(
            result.is_ok(),
            "no_proxy() fallback chain must build a client: {:?}",
            result.err()
        );
    }

    #[test]
    fn resolve_matches_an_arbitrary_custom_prefix_not_just_known_provider_kinds() {
        let cfg = Config {
            routes: vec![Route {
                prefix: "my-or".to_string(),
                base_url: "https://openrouter.ai/api".to_string(),
                auth: Auth::Swap {
                    env: "SPW_KEY_MY_OR".to_string(),
                    scheme: Scheme::Bearer,
                },
                provider_kind: "openrouter".to_string(),
                provider_id: "my-or".to_string(),
                headers: Default::default(),
                format: Format::Messages,
            }],
            usage_path: PathBuf::from("/usage/usage.jsonl"),
            ..Default::default()
        };
        let r = resolve(&cfg, "my-or/anthropic/claude-sonnet-5").unwrap();
        assert!(matches!(&r.auth, Auth::Swap { env, .. } if env == "SPW_KEY_MY_OR"));
    }

    #[test]
    fn config_deserializes_from_proxy_json_format() {
        let json = r#"{
            "routes": [
                {"prefix":"anthropic","base_url":"https://api.anthropic.com","auth":"passthrough"},
                {"prefix":"openrouter","base_url":"https://openrouter.ai/api","auth":{"swap_env":"SPW_KEY_OPENROUTER","scheme":"bearer"}},
                {"prefix":"local","base_url":"http://10.0.0.1:8080","auth":{"swap_env":"SPW_KEY_LOCAL","scheme":"none"}}
            ]
        }"#;
        let cfg: Config = serde_json::from_str(json).unwrap();
        assert_eq!(cfg.routes.len(), 3);
        assert_eq!(cfg.routes[0].auth, Auth::Bare(BareAuth::Passthrough));
        assert!(
            matches!(&cfg.routes[1].auth, Auth::Swap { env, scheme } if env == "SPW_KEY_OPENROUTER" && *scheme == Scheme::Bearer)
        );
        assert!(
            matches!(&cfg.routes[2].auth, Auth::Swap { env, scheme } if env == "SPW_KEY_LOCAL" && *scheme == Scheme::None)
        );
    }

    fn write_config(dir: &std::path::Path, body: &str) -> std::path::PathBuf {
        let path = dir.join("proxy.json");
        std::fs::write(&path, body).unwrap();
        path
    }

    #[test]
    fn load_from_reads_the_responses_routes_the_runtime_renders() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_config(
            dir.path(),
            include_str!("../tests/fixtures/responses-routes.json"),
        );
        let cfg = Config::load_from(&path).unwrap();

        let chatgpt = resolve_prefix(&cfg, Format::Responses, "chatgpt").unwrap();
        assert_eq!(chatgpt.auth, Auth::Bare(BareAuth::Passthrough));
        assert_eq!(chatgpt.provider_kind, "openai_chatgpt");
        assert_eq!(
            format!(
                "{}{}",
                chatgpt.base_url,
                Format::Responses.codec().upstream_path()
            ),
            "https://chatgpt.com/backend-api/codex/responses"
        );
        let openai = resolve_prefix(&cfg, Format::Responses, "openai").unwrap();
        assert!(
            matches!(&openai.auth, Auth::Swap { env, scheme } if env == "SPW_KEY_OPENAI" && *scheme == Scheme::Bearer)
        );
        assert_eq!(openai.provider_kind, "openai_api_key");
        assert_eq!(
            format!(
                "{}{}",
                openai.base_url,
                Format::Responses.codec().upstream_path()
            ),
            "https://api.openai.com/v1/responses"
        );
        assert!(resolve_prefix(&cfg, Format::Messages, "chatgpt").is_none());
    }

    #[test]
    fn load_from_without_a_ner_section_has_no_detector() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_config(dir.path(), r#"{"routes":[]}"#);
        let cfg = Config::load_from(&path).unwrap();
        assert!(cfg.ner.is_none());
    }

    #[test]
    fn load_from_points_the_caller_token_at_the_file_beside_the_config() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_config(dir.path(), r#"{"routes":[],"caller_token":"ignored"}"#);
        let cfg = Config::load_from(&path).unwrap();
        assert_eq!(cfg.caller_token_file, Some(dir.path().join("caller-token")));
    }

    #[test]
    fn load_from_builds_the_detector_client_from_a_rendered_ner_section() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_config(
            dir.path(),
            r#"{"routes":[],"ner":{"url":"http://host.docker.internal:50123","token":"t","min_confidence":0.6,"labels":["SURNAME"]}}"#,
        );
        let cfg = Config::load_from(&path).unwrap();
        assert!(cfg.ner.is_some());
        assert!(!format!("{cfg:?}").contains("\"t\""));
    }

    #[test]
    fn load_from_rejects_a_ner_url_outside_the_host_gateway() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_config(
            dir.path(),
            r#"{"routes":[],"ner":{"url":"http://10.0.0.7:50123","token":"t"}}"#,
        );
        let err = Config::load_from(&path).unwrap_err().to_string();
        assert!(err.contains("invalid ner section"), "{err}");
    }
}
