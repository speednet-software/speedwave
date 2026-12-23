use std::collections::hash_map::RandomState;
use std::collections::{HashMap, HashSet};
use std::hash::BuildHasher;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use speedwave_pii_engine::ExternalSpan;

pub const NER_AUTH_HEADER: &str = "x-speedwave-pii-ner-auth";

const HOST_GATEWAY_ALIAS: &str = "host.docker.internal";

const DEFAULT_MIN_CONFIDENCE: f32 = 0.6;

const DETECT_PATH: &str = "/v1/detect";

const MAX_REQUEST_BYTES: usize = 4 * 1024 * 1024;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const WARN_INTERVAL: Duration = Duration::from_secs(60);
const RETRY_WINDOW: Duration = Duration::from_secs(30);
const RETRY_INTERVAL: Duration = Duration::from_secs(1);

const CACHE_GENERATION_ENTRIES: usize = 2048;

fn default_min_confidence() -> f32 {
    DEFAULT_MIN_CONFIDENCE
}

fn default_timeout_ms() -> u64 {
    15000
}

#[derive(Deserialize, Clone)]
pub struct NerConfig {
    pub url: String,
    pub token: String,
    #[serde(default = "default_min_confidence")]
    pub min_confidence: f32,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
}

impl std::fmt::Debug for NerConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NerConfig")
            .field("url", &self.url)
            .field("token", &"[redacted]")
            .field("min_confidence", &self.min_confidence)
            .field("labels", &self.labels)
            .field("timeout_ms", &self.timeout_ms)
            .finish()
    }
}

#[derive(Debug, PartialEq)]
pub enum NerOutcome {
    Spans(Vec<Vec<ExternalSpan>>),
    Unavailable(String),
}

#[derive(Serialize)]
struct DetectRequest<'a> {
    texts: &'a [String],
}

#[derive(Deserialize)]
struct DetectResponse {
    spans: Vec<Vec<WireSpan>>,
}

#[derive(Deserialize)]
struct WireSpan {
    start: usize,
    end: usize,
    label: String,
    confidence: f32,
}

type CacheKey = (usize, u64, u64);

struct SpanCache {
    seed_a: RandomState,
    seed_b: RandomState,
    generations: Mutex<Generations>,
}

#[derive(Default)]
struct Generations {
    young: HashMap<CacheKey, Vec<ExternalSpan>>,
    old: HashMap<CacheKey, Vec<ExternalSpan>>,
}

impl SpanCache {
    fn new() -> Self {
        Self {
            seed_a: RandomState::new(),
            seed_b: RandomState::new(),
            generations: Mutex::new(Generations::default()),
        }
    }

    fn key(&self, text: &str) -> CacheKey {
        (
            text.len(),
            self.seed_a.hash_one(text),
            self.seed_b.hash_one(text),
        )
    }

    fn get(&self, key: &CacheKey) -> Option<Vec<ExternalSpan>> {
        let mut generations = self
            .generations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(spans) = generations.young.get(key) {
            return Some(spans.clone());
        }
        let spans = generations.old.get(key).cloned()?;
        generations.young.insert(*key, spans.clone());
        Some(spans)
    }

    fn put(&self, key: CacheKey, spans: Vec<ExternalSpan>) {
        let mut generations = self
            .generations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if generations.young.len() >= CACHE_GENERATION_ENTRIES {
            generations.old = std::mem::take(&mut generations.young);
        }
        generations.young.insert(key, spans);
    }
}

enum PostError {
    Transport(reqwest::Error),
    Loading(String),
    Rejected(String),
}

impl PostError {
    fn retryable(&self) -> bool {
        !matches!(self, PostError::Rejected(_))
    }

    fn reason(&self) -> String {
        match self {
            PostError::Transport(e) => format!("request failed: {}", error_chain(e)),
            PostError::Loading(reason) | PostError::Rejected(reason) => reason.clone(),
        }
    }
}

pub struct NerClient {
    endpoint: String,
    token: String,
    min_confidence: f32,
    labels: HashSet<String>,
    client: reqwest::Client,
    last_warn: Mutex<Option<Instant>>,
    cache: SpanCache,
    gate: tokio::sync::Semaphore,
    retry_window: Duration,
    retry_interval: Duration,
}

impl std::fmt::Debug for NerClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NerClient")
            .field("endpoint", &self.endpoint)
            .finish_non_exhaustive()
    }
}

impl NerClient {
    pub fn from_config(cfg: NerConfig) -> Result<Self, String> {
        validate_base_url(&cfg.url)?;
        if cfg.token.is_empty() {
            return Err("token must not be empty".to_string());
        }
        Self::build(cfg)
    }

    fn build(cfg: NerConfig) -> Result<Self, String> {
        let client = build_client(Duration::from_millis(cfg.timeout_ms.max(1)))?;
        Ok(Self {
            endpoint: format!("{}{DETECT_PATH}", cfg.url.trim_end_matches('/')),
            token: cfg.token,
            min_confidence: cfg.min_confidence,
            labels: cfg.labels.into_iter().collect(),
            client,
            last_warn: Mutex::new(None),
            cache: SpanCache::new(),
            gate: tokio::sync::Semaphore::new(1),
            retry_window: RETRY_WINDOW,
            retry_interval: RETRY_INTERVAL,
        })
    }

    pub async fn detect_batch(&self, texts: &[String]) -> NerOutcome {
        if texts.is_empty() {
            return NerOutcome::Spans(Vec::new());
        }
        let deadline = Instant::now() + self.retry_window;
        let keys: Vec<Option<CacheKey>> = texts
            .iter()
            .map(|text| (!text.is_empty()).then(|| self.cache.key(text)))
            .collect();
        let mut resolved: Vec<Option<Vec<ExternalSpan>>> = keys
            .iter()
            .map(|key| match key {
                None => Some(Vec::new()),
                Some(key) => self.cache.get(key),
            })
            .collect();
        if let Some(spans) = all_resolved(&resolved) {
            return NerOutcome::Spans(spans);
        }

        let _turn = self.gate.acquire().await;
        for (slot, key) in resolved.iter_mut().zip(&keys) {
            if let (None, Some(key)) = (&slot, key) {
                *slot = self.cache.get(key);
            }
        }
        let mut pending: Vec<String> = Vec::new();
        let mut pending_keys: Vec<CacheKey> = Vec::new();
        for (index, slot) in resolved.iter().enumerate() {
            if slot.is_some() {
                continue;
            }
            let Some(key) = keys[index] else { continue };
            if pending_keys.contains(&key) {
                continue;
            }
            pending_keys.push(key);
            pending.push(texts[index].clone());
        }
        if pending.is_empty() {
            return match all_resolved(&resolved) {
                Some(spans) => NerOutcome::Spans(spans),
                None => NerOutcome::Unavailable("internal: unresolved leaf".to_string()),
            };
        }
        let total: usize = pending.iter().map(String::len).sum();
        if total > MAX_REQUEST_BYTES {
            return NerOutcome::Unavailable(format!(
                "request text of {total} bytes exceeds the {MAX_REQUEST_BYTES} byte cap"
            ));
        }

        let parsed = match self.post_until(&pending, deadline).await {
            Ok(parsed) => parsed,
            Err(reason) => return NerOutcome::Unavailable(reason),
        };
        if parsed.spans.len() != pending.len() {
            return NerOutcome::Unavailable(format!(
                "detector returned {} span lists for {} texts",
                parsed.spans.len(),
                pending.len()
            ));
        }
        let mut fresh: HashMap<CacheKey, Vec<ExternalSpan>> = HashMap::new();
        for (key, list) in pending_keys.into_iter().zip(parsed.spans) {
            let spans = self.filter_spans(list);
            self.cache.put(key, spans.clone());
            fresh.insert(key, spans);
        }
        for (slot, key) in resolved.iter_mut().zip(&keys) {
            if let (None, Some(key)) = (&slot, key) {
                *slot = fresh.get(key).cloned();
            }
        }
        match all_resolved(&resolved) {
            Some(spans) => NerOutcome::Spans(spans),
            None => NerOutcome::Unavailable("detector answer did not cover every text".to_string()),
        }
    }

    async fn post_until(
        &self,
        texts: &[String],
        deadline: Instant,
    ) -> Result<DetectResponse, String> {
        let mut outcome = self.post_before(texts, deadline).await;
        while let Err(failure) = &outcome {
            if !failure.retryable() || Instant::now() + self.retry_interval >= deadline {
                break;
            }
            log::debug!("retrying the PII NER detector after: {}", failure.reason());
            tokio::time::sleep(self.retry_interval).await;
            outcome = self.post_before(texts, deadline).await;
        }
        outcome.map_err(|failure| failure.reason())
    }

    async fn post_before(
        &self,
        texts: &[String],
        deadline: Instant,
    ) -> Result<DetectResponse, PostError> {
        match tokio::time::timeout_at(deadline.into(), self.post(texts)).await {
            Ok(outcome) => outcome,
            Err(_) => Err(PostError::Loading(
                "detector did not answer within the retry window".to_string(),
            )),
        }
    }

    async fn post(&self, texts: &[String]) -> Result<DetectResponse, PostError> {
        let response = self
            .client
            .post(&self.endpoint)
            .header(NER_AUTH_HEADER, &self.token)
            .json(&DetectRequest { texts })
            .send()
            .await
            .map_err(PostError::Transport)?;
        let status = response.status();
        match status {
            reqwest::StatusCode::OK => response
                .json()
                .await
                .map_err(|e| PostError::Rejected(format!("malformed detector response: {e}"))),
            reqwest::StatusCode::SERVICE_UNAVAILABLE => {
                Err(PostError::Loading(format!("detector answered {status}")))
            }
            _ => Err(PostError::Rejected(format!("detector answered {status}"))),
        }
    }

    fn filter_spans(&self, spans: Vec<WireSpan>) -> Vec<ExternalSpan> {
        spans
            .into_iter()
            .filter(|s| s.confidence >= self.min_confidence)
            .filter(|s| self.labels.is_empty() || self.labels.contains(&s.label))
            .map(|s| ExternalSpan {
                start: s.start,
                end: s.end,
                category: s.label,
            })
            .collect()
    }

    pub fn warn_unavailable(&self, reason: &str) {
        let mut last = self
            .last_warn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let due = last.is_none_or(|t| t.elapsed() >= WARN_INTERVAL);
        if due {
            *last = Some(Instant::now());
            log::warn!("PII NER detector unavailable, refusing the request: {reason}");
        }
    }
}

fn validate_base_url(raw: &str) -> Result<(), String> {
    let url = reqwest::Url::parse(raw).map_err(|e| format!("not a URL: {e}"))?;
    if url.scheme() != "http" {
        return Err(format!("scheme must be http, got {}", url.scheme()));
    }
    if url.host_str() != Some(HOST_GATEWAY_ALIAS) {
        return Err(format!("host must be {HOST_GATEWAY_ALIAS}"));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("userinfo is not allowed".to_string());
    }
    if !matches!(url.path(), "" | "/") || url.query().is_some() || url.fragment().is_some() {
        return Err("path, query and fragment are not allowed".to_string());
    }
    if url.port().is_none() {
        return Err("an explicit port is required".to_string());
    }
    Ok(())
}

fn build_client(timeout: Duration) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(timeout)
        .build()
        .map_err(|e| format!("building the detector client: {e}"))
}

fn all_resolved(resolved: &[Option<Vec<ExternalSpan>>]) -> Option<Vec<Vec<ExternalSpan>>> {
    resolved.iter().cloned().collect()
}

fn error_chain(error: &reqwest::Error) -> String {
    let mut parts = vec![error.to_string()];
    let mut source = std::error::Error::source(error);
    while let Some(cause) = source {
        parts.push(cause.to_string());
        source = cause.source();
    }
    parts.join(": ")
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;

    impl NerClient {
        pub(crate) fn for_test(cfg: NerConfig) -> Self {
            Self::for_test_retrying(cfg, Duration::from_millis(300), Duration::from_millis(20))
        }

        pub(super) fn for_test_retrying(
            cfg: NerConfig,
            retry_window: Duration,
            retry_interval: Duration,
        ) -> Self {
            let mut client = Self::build(cfg).unwrap_or_else(|e| panic!("test client: {e}"));
            client.retry_window = retry_window;
            client.retry_interval = retry_interval;
            client
        }
    }
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::unwrap_used,
        reason = "test fixture setup, failure aborts the test"
    )]
    use super::*;

    fn cfg(url: &str) -> NerConfig {
        NerConfig {
            url: url.to_string(),
            token: "t".to_string(),
            min_confidence: 0.6,
            labels: vec!["SURNAME".into(), "CITY".into()],
            timeout_ms: 5000,
        }
    }

    #[test]
    fn base_url_must_be_the_bare_gateway_endpoint() {
        assert!(validate_base_url("http://host.docker.internal:50123").is_ok());
        assert!(validate_base_url("http://host.docker.internal:50123/").is_ok());
        for bad in [
            "https://host.docker.internal:50123",
            "http://host.docker.internal",
            "http://10.0.0.1:50123",
            "http://host.docker.internal:50123/v1/detect",
            "http://host.docker.internal:50123?a=b",
            "http://x@host.docker.internal:50123",
            "",
        ] {
            assert!(validate_base_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn from_config_rejects_bad_urls_and_empty_tokens_but_accepts_the_rendered_shape() {
        assert!(NerClient::from_config(cfg("http://10.0.0.1:1")).is_err());
        let mut empty = cfg("http://host.docker.internal:50123");
        empty.token.clear();
        assert!(NerClient::from_config(empty).is_err());
        let client = NerClient::from_config(cfg("http://host.docker.internal:50123/")).unwrap();
        assert_eq!(
            client.endpoint,
            "http://host.docker.internal:50123/v1/detect"
        );
    }

    #[test]
    fn filter_keeps_configured_labels_above_the_threshold() {
        let client = NerClient::for_test(cfg("http://127.0.0.1:1"));
        let spans = vec![
            WireSpan {
                start: 0,
                end: 3,
                label: "SURNAME".into(),
                confidence: 0.95,
            },
            WireSpan {
                start: 4,
                end: 8,
                label: "SURNAME".into(),
                confidence: 0.59,
            },
            WireSpan {
                start: 9,
                end: 12,
                label: "URL".into(),
                confidence: 0.99,
            },
            WireSpan {
                start: 13,
                end: 20,
                label: "CITY".into(),
                confidence: 0.6,
            },
        ];
        let kept = client.filter_spans(spans);
        assert_eq!(kept.len(), 2);
        assert_eq!(
            (kept[0].start, kept[0].end, kept[0].category.as_str()),
            (0, 3, "SURNAME")
        );
        assert_eq!(kept[1].category, "CITY");

        let mut any = cfg("http://127.0.0.1:1");
        any.labels.clear();
        let client = NerClient::for_test(any);
        let kept = client.filter_spans(vec![WireSpan {
            start: 0,
            end: 1,
            label: "URL".into(),
            confidence: 0.9,
        }]);
        assert_eq!(kept.len(), 1);
    }

    #[test]
    fn debug_output_never_carries_the_token() {
        let rendered = format!("{:?}", cfg("http://host.docker.internal:50123"));
        assert!(rendered.contains("[redacted]") && !rendered.contains("\"t\""));
        let client = NerClient::for_test(cfg("http://127.0.0.1:1"));
        assert!(!format!("{client:?}").contains("token"));
    }

    #[tokio::test]
    async fn empty_and_oversized_batches_short_circuit() {
        let client = NerClient::for_test(cfg("http://127.0.0.1:1"));
        assert_eq!(
            client.detect_batch(&[]).await,
            NerOutcome::Spans(Vec::new())
        );
        let huge = vec!["x".repeat(MAX_REQUEST_BYTES + 1)];
        assert!(matches!(
            client.detect_batch(&huge).await,
            NerOutcome::Unavailable(_)
        ));
    }

    struct FakeDetector {
        port: u16,
        batches: std::sync::Arc<Mutex<Vec<usize>>>,
    }

    #[derive(Deserialize)]
    struct WireRequest {
        texts: Vec<String>,
    }

    impl FakeDetector {
        async fn spawn(drop_first_connection: bool) -> Self {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let batches = std::sync::Arc::new(Mutex::new(Vec::new()));
            let recorded = std::sync::Arc::clone(&batches);
            tokio::spawn(async move {
                let mut drop_next = drop_first_connection;
                while let Ok((mut stream, _)) = listener.accept().await {
                    if drop_next {
                        drop_next = false;
                        drop(stream);
                        continue;
                    }
                    let Some(texts) = read_texts(&mut stream).await else {
                        continue;
                    };
                    recorded
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .push(texts.len());
                    let spans: Vec<serde_json::Value> = texts
                        .iter()
                        .map(|text| {
                            serde_json::json!([{
                                "start": 0,
                                "end": text.len().min(3),
                                "label": "SURNAME",
                                "confidence": 0.9,
                            }])
                        })
                        .collect();
                    let body = serde_json::json!({ "spans": spans }).to_string();
                    let response = format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
                        body.len()
                    );
                    use tokio::io::AsyncWriteExt;
                    let _ = stream.write_all(response.as_bytes()).await;
                    let _ = stream.flush().await;
                }
            });
            Self { port, batches }
        }

        fn url(&self) -> String {
            format!("http://127.0.0.1:{}", self.port)
        }

        fn batches(&self) -> Vec<usize> {
            self.batches
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
        }
    }

    async fn read_texts(stream: &mut tokio::net::TcpStream) -> Option<Vec<String>> {
        use tokio::io::AsyncReadExt;
        let mut buffer = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            let read = stream.read(&mut chunk).await.ok()?;
            if read == 0 {
                return None;
            }
            buffer.extend_from_slice(&chunk[..read]);
            let Some(head) = buffer
                .windows(4)
                .position(|w| w == b"\r\n\r\n")
                .map(|at| at + 4)
            else {
                continue;
            };
            let headers = String::from_utf8_lossy(&buffer[..head]).to_lowercase();
            let length: usize = headers
                .lines()
                .find_map(|line| line.strip_prefix("content-length:"))
                .and_then(|value| value.trim().parse().ok())?;
            if buffer.len() >= head + length {
                let parsed: WireRequest =
                    serde_json::from_slice(&buffer[head..head + length]).ok()?;
                return Some(parsed.texts);
            }
        }
    }

    #[tokio::test]
    async fn a_repeated_text_is_detected_once_and_then_served_from_the_cache() {
        let detector = FakeDetector::spawn(false).await;
        let client = NerClient::for_test(cfg(&detector.url()));
        let leaves = vec!["Kowalski".to_string(), "Kowalski".to_string()];

        let first = client.detect_batch(&leaves).await;
        let NerOutcome::Spans(spans) = &first else {
            panic!("{first:?}")
        };
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0], spans[1]);
        assert_eq!(spans[0].len(), 1);

        let second = client.detect_batch(&leaves).await;
        assert_eq!(first, second);
        assert_eq!(
            detector.batches(),
            vec![1],
            "one round trip with one text: the repeat inside the batch and the second call are cached"
        );
    }

    #[tokio::test]
    async fn blank_leaves_never_reach_the_detector_but_keep_their_slot() {
        let detector = FakeDetector::spawn(false).await;
        let client = NerClient::for_test(cfg(&detector.url()));

        let outcome = client
            .detect_batch(&[String::new(), "Kowalski".to_string(), String::new()])
            .await;
        let NerOutcome::Spans(spans) = &outcome else {
            panic!("{outcome:?}")
        };
        assert_eq!(spans.len(), 3);
        assert!(spans[0].is_empty() && spans[2].is_empty());
        assert_eq!(spans[1].len(), 1);
        assert_eq!(detector.batches(), vec![1]);
    }

    #[tokio::test]
    async fn a_dropped_connection_is_retried_before_degrading_to_rules_only() {
        let detector = FakeDetector::spawn(true).await;
        let client = NerClient::for_test(cfg(&detector.url()));

        let outcome = client.detect_batch(&["Kowalski".to_string()]).await;
        let NerOutcome::Spans(spans) = &outcome else {
            panic!("{outcome:?}")
        };
        assert_eq!(spans[0].len(), 1);
        assert_eq!(detector.batches(), vec![1]);
    }

    async fn spawn_loading_detector(loading_answers: usize) -> (u16, std::sync::Arc<Mutex<usize>>) {
        use tokio::io::AsyncWriteExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let calls = std::sync::Arc::new(Mutex::new(0usize));
        let counted = std::sync::Arc::clone(&calls);
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let Some(texts) = read_texts(&mut stream).await else {
                    continue;
                };
                let call = {
                    let mut calls = counted
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    *calls += 1;
                    *calls
                };
                let (status, body) = if call <= loading_answers {
                    (
                        "503 Service Unavailable",
                        r#"{"error":"loading"}"#.to_string(),
                    )
                } else {
                    let spans: Vec<serde_json::Value> =
                        texts.iter().map(|_| serde_json::json!([])).collect();
                    ("200 OK", serde_json::json!({ "spans": spans }).to_string())
                };
                let response = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes()).await;
                let _ = stream.flush().await;
            }
        });
        (port, calls)
    }

    fn calls_made(calls: &std::sync::Arc<Mutex<usize>>) -> usize {
        *calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    #[tokio::test]
    async fn a_detector_that_is_still_loading_is_asked_again_until_it_answers() {
        let (port, calls) = spawn_loading_detector(3).await;
        let client = NerClient::for_test_retrying(
            cfg(&format!("http://127.0.0.1:{port}")),
            Duration::from_secs(5),
            Duration::from_millis(10),
        );

        let outcome = client.detect_batch(&["Kowalski".to_string()]).await;

        assert_eq!(outcome, NerOutcome::Spans(vec![vec![]]));
        assert_eq!(calls_made(&calls), 4);
    }

    #[tokio::test]
    async fn a_detector_that_stays_unavailable_is_asked_until_the_window_closes() {
        let (port, calls) = spawn_loading_detector(usize::MAX).await;
        let client = NerClient::for_test_retrying(
            cfg(&format!("http://127.0.0.1:{port}")),
            Duration::from_millis(300),
            Duration::from_millis(20),
        );
        let started = Instant::now();

        let outcome = client.detect_batch(&["Kowalski".to_string()]).await;

        assert!(matches!(outcome, NerOutcome::Unavailable(_)), "{outcome:?}");
        assert!(calls_made(&calls) > 2);
        assert!(started.elapsed() >= Duration::from_millis(250));
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[tokio::test]
    async fn the_cache_survives_a_generation_rotation_for_a_text_that_keeps_coming_back() {
        let client = NerClient::for_test(cfg("http://127.0.0.1:1"));
        let hot = client.cache.key("system prompt");
        client.cache.put(hot, vec![]);
        for filler in 0..CACHE_GENERATION_ENTRIES {
            let key = client.cache.key(&format!("leaf {filler}"));
            client.cache.put(key, vec![]);
            assert!(client.cache.get(&hot).is_some(), "rotation {filler}");
        }
    }

    #[tokio::test]
    async fn connection_failure_is_unavailable() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let client = NerClient::for_test(cfg(&format!("http://127.0.0.1:{port}")));
        let outcome = client.detect_batch(&["Jan".to_string()]).await;
        assert!(matches!(outcome, NerOutcome::Unavailable(_)), "{outcome:?}");
        client.warn_unavailable("first");
        client.warn_unavailable("second is suppressed");
        assert!(client.last_warn.lock().unwrap().is_some());
    }
}
