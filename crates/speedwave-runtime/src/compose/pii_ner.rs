use std::path::Path;

use serde::Serialize;

use crate::consts;
use crate::host_mcp_process::lock::{self, LockService};

use super::workers::RenderedUrlState;

const DEFAULT_NER_MIN_CONFIDENCE: f32 = 0.6;

/// Model labels the proxy seals by default.
pub const DEFAULT_NER_LABELS: &[&str] = &[
    "SSN",
    "CREDIT_CARD",
    "EMAIL",
    "GIVEN_NAME",
    "SURNAME",
    "PHONE",
    "TAX_ID",
    "BANK_ACCOUNT",
    "ROUTING_NUMBER",
    "GOVERNMENT_ID",
    "PASSPORT",
    "DRIVERS_LICENSE",
    "BUILDING_NUMBER",
    "STREET_NAME",
    "SECONDARY_ADDRESS",
    "CITY",
    "STATE",
    "ZIP_CODE",
];

#[derive(Clone, PartialEq, Eq)]
pub struct LiveNerService {
    pub port: u16,
    token: String,
}

impl std::fmt::Debug for LiveNerService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveNerService")
            .field("port", &self.port)
            .field("token", &"***REDACTED***")
            .finish()
    }
}

/// Reads `<data_dir>/pii-ner.lock.json`; `None` unless the recorded PID is alive and a
/// token is present.
pub fn live_service_in(data_dir: &Path) -> Option<LiveNerService> {
    let lock = lock::read(
        &data_dir.join(consts::PII_NER_LOCK_FILE),
        LockService::PiiNer,
    )?;
    let alive = crate::host_mcp_process::probe::is_pid_alive(lock.pid);
    (alive && !lock.auth_token.is_empty()).then_some(LiveNerService {
        port: lock.port,
        token: lock.auth_token,
    })
}

/// The detector address and token recorded in `<data_dir>/pii-ner.lock.json`, whether or not its
/// process is alive: the port a new holder takes over.
pub fn recorded_service_in(data_dir: &Path) -> Option<LiveNerService> {
    let lock = lock::read(
        &data_dir.join(consts::PII_NER_LOCK_FILE),
        LockService::PiiNer,
    )?;
    (!lock.auth_token.is_empty()).then_some(LiveNerService {
        port: lock.port,
        token: lock.auth_token,
    })
}

#[derive(Serialize, PartialEq)]
pub(crate) struct NerRenderConfig {
    url: String,
    token: String,
    min_confidence: f32,
    labels: Vec<String>,
}

impl NerRenderConfig {
    pub(super) fn url(&self) -> &str {
        &self.url
    }
}

impl std::fmt::Debug for NerRenderConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NerRenderConfig")
            .field("url", &self.url)
            .field("token", &"***REDACTED***")
            .finish_non_exhaustive()
    }
}

pub(super) const NER_URL_ENV: &str = "SPW_NER_URL";

pub(super) fn ner_config_in(
    data_dir: &Path,
    enabled: bool,
) -> anyhow::Result<Option<NerRenderConfig>> {
    let mut config = None;
    if enabled {
        let recorded = recorded_service_in(data_dir).ok_or_else(|| {
            anyhow::anyhow!(
                "the project has a PII NER policy and no PII NER detector has been started"
            )
        })?;
        log::info!(
            "rendering the proxy config with the host PII NER detector on port {}",
            recorded.port
        );
        config = Some(ner_render_config(&recorded));
    }
    Ok(config)
}

/// Whether the project's last rendered compose gives its proxy a detector address.
pub(crate) fn rendered_ner_address_in(data_dir: &Path, project: &str) -> bool {
    super::rendered_service_env_in(
        data_dir,
        project,
        super::secret_slots::PROXY_SERVICE,
        NER_URL_ENV,
    )
    .is_some()
}

pub(super) fn apply_ner_url_env(yaml: &str, ner_url: Option<&str>) -> anyhow::Result<String> {
    let Some(url) = ner_url else {
        return Ok(yaml.to_string());
    };
    let mut doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(yaml)?;
    super::add_service_env_var(
        &mut doc,
        super::secret_slots::PROXY_SERVICE,
        NER_URL_ENV,
        url,
    )?;
    Ok(serde_yaml_ng::to_string(&doc)?)
}

pub(crate) fn ner_render_config(live: &LiveNerService) -> NerRenderConfig {
    NerRenderConfig {
        url: super::workers::worker_gateway_url(live.port),
        token: live.token.clone(),
        min_confidence: DEFAULT_NER_MIN_CONFIDENCE,
        labels: DEFAULT_NER_LABELS.iter().map(|l| l.to_string()).collect(),
    }
}

pub(super) fn validate_ner_url(raw: &str) -> Result<u16, String> {
    let url = url::Url::parse(raw).map_err(|e| format!("not a URL: {e}"))?;
    if url.scheme() != "http" {
        return Err(format!("scheme must be http, got {}", url.scheme()));
    }
    if url.host_str() != Some(consts::HOST_GATEWAY_ALIAS) {
        return Err(format!("host must be {}", consts::HOST_GATEWAY_ALIAS));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("userinfo is not allowed".to_string());
    }
    if !matches!(url.path(), "" | "/") || url.query().is_some() || url.fragment().is_some() {
        return Err("path, query and fragment are not allowed".to_string());
    }
    url.port()
        .ok_or_else(|| "an explicit port is required".to_string())
}

/// Exact match between the detector URL rendered into `compose.yml` and the URL the renderer
/// would write for `live_port`; an unparsable compose never counts as current.
pub fn ner_url_state(compose_yaml: &str, live_port: Option<u16>) -> RenderedUrlState {
    let doc: serde_yaml_ng::Value = match serde_yaml_ng::from_str(compose_yaml) {
        Ok(doc) => doc,
        Err(e) => {
            log::warn!("compose is not parsable ({e}); treating the NER URL as stale");
            return RenderedUrlState::Stale;
        }
    };
    let rendered =
        super::workers::service_env_value(&doc, super::secret_slots::PROXY_SERVICE, NER_URL_ENV);
    match (rendered, live_port) {
        (None, None) => RenderedUrlState::Absent,
        (Some(url), Some(port)) if url == super::workers::worker_gateway_url(port) => {
            RenderedUrlState::Current
        }
        _ => RenderedUrlState::Stale,
    }
}

#[cfg(test)]
pub(super) mod test_support {
    use super::*;

    impl LiveNerService {
        pub(in crate::compose) fn test_new(port: u16, token: &str) -> Self {
            Self {
                port,
                token: token.to_string(),
            }
        }
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test code")]
mod tests {
    use super::*;
    use crate::host_mcp_process::lock::LockFile;

    fn write_lock(dir: &Path, pid: u32, port: u16, token: &str) {
        let lock = LockFile::new(LockService::PiiNer, pid, port, token.to_string());
        lock::write(&dir.join(consts::PII_NER_LOCK_FILE), &lock).unwrap();
    }

    #[test]
    fn live_service_requires_a_live_pid_and_a_token() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(live_service_in(tmp.path()).is_none());

        write_lock(tmp.path(), std::process::id(), 50111, "secret");
        let live = live_service_in(tmp.path()).unwrap();
        assert_eq!(live.port, 50111);
        assert_eq!(live.token, "secret");
        assert!(!format!("{live:?}").contains("secret"));

        write_lock(tmp.path(), std::process::id(), 50111, "");
        assert!(live_service_in(tmp.path()).is_none());

        write_lock(tmp.path(), u32::MAX - 7, 50111, "secret");
        assert!(live_service_in(tmp.path()).is_none());
    }

    #[test]
    fn recorded_service_ignores_the_pid_but_needs_a_token() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(recorded_service_in(tmp.path()).is_none());

        write_lock(tmp.path(), u32::MAX - 7, 50112, "secret");
        let recorded = recorded_service_in(tmp.path()).unwrap();
        assert_eq!(recorded.port, 50112);
        assert!(live_service_in(tmp.path()).is_none());

        write_lock(tmp.path(), u32::MAX - 7, 50112, "");
        assert!(recorded_service_in(tmp.path()).is_none());
    }

    #[test]
    fn a_rendered_compose_with_the_detector_env_has_an_address() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(!rendered_ner_address_in(tmp.path(), "proj"));

        let dir = tmp.path().join("compose").join("proj");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("compose.yml"), proxy_compose_with_ner_url(None)).unwrap();
        assert!(!rendered_ner_address_in(tmp.path(), "proj"));

        let url = super::super::workers::worker_gateway_url(50446);
        std::fs::write(
            dir.join("compose.yml"),
            proxy_compose_with_ner_url(Some(&url)),
        )
        .unwrap();
        assert!(rendered_ner_address_in(tmp.path(), "proj"));
    }

    #[test]
    fn lock_of_another_service_is_ignored() {
        let tmp = tempfile::tempdir().unwrap();
        let lock = LockFile::new(LockService::McpOs, std::process::id(), 5, "t".into());
        lock::write(&tmp.path().join(consts::PII_NER_LOCK_FILE), &lock).unwrap();
        assert!(live_service_in(tmp.path()).is_none());
    }

    #[test]
    fn render_config_carries_gateway_url_defaults_and_token() {
        let live = LiveNerService {
            port: 50222,
            token: "tok".into(),
        };
        let cfg = ner_render_config(&live);
        assert_eq!(validate_ner_url(&cfg.url), Ok(50222));
        assert_eq!(cfg.token, "tok");
        assert_eq!(cfg.labels.len(), DEFAULT_NER_LABELS.len());
        let json = serde_json::to_string(&cfg).unwrap();
        assert!(json.starts_with(r#"{"url":"http://host.docker.internal:50222","token":"tok","min_confidence":0.6,"labels":["SSN","#));
    }

    #[test]
    fn default_labels_exclude_technical_and_organisation_classes() {
        for excluded in ["ORG", "IMEI", "URL", "IP_ADDRESS"] {
            assert!(!DEFAULT_NER_LABELS.contains(&excluded), "{excluded}");
        }
        let mut sorted = DEFAULT_NER_LABELS.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), DEFAULT_NER_LABELS.len());
    }

    #[test]
    fn validate_ner_url_accepts_only_the_bare_gateway_endpoint() {
        assert_eq!(
            validate_ner_url("http://host.docker.internal:4321"),
            Ok(4321)
        );
        assert_eq!(
            validate_ner_url("http://host.docker.internal:4321/"),
            Ok(4321)
        );
        for bad in [
            "https://host.docker.internal:4321",
            "http://host.docker.internal",
            "http://127.0.0.1:4321",
            "http://host.docker.internal:4321/v1/detect",
            "http://host.docker.internal:4321?x=1",
            "http://host.docker.internal:4321#f",
            "http://user@host.docker.internal:4321",
            "host.docker.internal:4321",
            "",
        ] {
            assert!(validate_ner_url(bad).is_err(), "{bad}");
        }
    }

    fn proxy_compose_with_ner_url(url: Option<&str>) -> String {
        let env = url
            .map(|url| format!("    environment:\n      - {NER_URL_ENV}={url}\n"))
            .unwrap_or_default();
        format!("services:\n  proxy:\n    image: proxy\n{env}")
    }

    #[test]
    fn ner_url_state_matches_exactly() {
        let expected = super::super::workers::worker_gateway_url(50333);
        let rendered = proxy_compose_with_ner_url(Some(&expected));
        assert_eq!(
            ner_url_state(&rendered, Some(50333)),
            RenderedUrlState::Current
        );
        assert_eq!(
            ner_url_state(&rendered, Some(5033)),
            RenderedUrlState::Stale
        );
        assert_eq!(ner_url_state(&rendered, None), RenderedUrlState::Stale);
        let without = proxy_compose_with_ner_url(None);
        assert_eq!(
            ner_url_state(&without, Some(50333)),
            RenderedUrlState::Stale
        );
        assert_eq!(ner_url_state(&without, None), RenderedUrlState::Absent);
        assert_eq!(
            ner_url_state("services: [unclosed", None),
            RenderedUrlState::Stale
        );
    }

    #[test]
    fn applying_the_ner_url_env_round_trips_through_the_state_verdict() {
        let url = super::super::workers::worker_gateway_url(50444);
        let yaml = apply_ner_url_env(&proxy_compose_with_ner_url(None), Some(&url)).unwrap();
        assert_eq!(ner_url_state(&yaml, Some(50444)), RenderedUrlState::Current);
        let untouched = apply_ner_url_env(&proxy_compose_with_ner_url(None), None).unwrap();
        assert_eq!(ner_url_state(&untouched, None), RenderedUrlState::Absent);
    }

    #[test]
    fn ner_render_config_debug_hides_the_token() {
        let cfg = ner_render_config(&LiveNerService::test_new(50555, "ner-secret-token"));
        assert!(!format!("{cfg:?}").contains("ner-secret-token"));
    }

    fn declared_confidence(src: &str, pattern: &str) -> Option<f32> {
        let re = regex::Regex::new(pattern).ok()?;
        re.captures(src)?[1].parse().ok()
    }

    #[test]
    fn min_confidence_matches_proxy_ner_rs() {
        let src = include_str!("../../../../containers/proxy/src/ner.rs");
        let proxy = declared_confidence(src, r"const DEFAULT_MIN_CONFIDENCE: f32 = ([0-9.]+);");
        assert_eq!(proxy, Some(DEFAULT_NER_MIN_CONFIDENCE));
    }

    #[test]
    fn min_confidence_matches_pii_ner_default_min_score() {
        let src = include_str!("../../../pii-ner/src/span.rs");
        let detector = declared_confidence(src, r"const DEFAULT_MIN_SCORE: f32 = ([0-9.]+);");
        assert_eq!(detector, Some(DEFAULT_NER_MIN_CONFIDENCE));
    }
}
