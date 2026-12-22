use std::sync::{Arc, RwLock};

use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use speedwave_pii_ner::{Detect, DetectOptions, DevicePreference, Span};

use crate::consts;
use crate::host_listener::constant_time_eq;

pub(super) const MAX_BODY_BYTES: usize = 8 * 1024 * 1024;
const MAX_QUEUED_REQUESTS: usize = 32;
const RETRY_AFTER_SECS: &str = "5";

pub(super) trait SpanDetector: Send + Sync {
    fn detect_batch(&self, texts: &[&str]) -> Result<Vec<Vec<Span>>, String>;
    fn description(&self) -> String;
}

pub(super) enum DetectorState {
    Loading,
    Ready(Arc<dyn SpanDetector>),
    Failed,
}

pub(super) struct ServiceState {
    pub(super) detector: RwLock<DetectorState>,
    token: String,
    pub(super) inference: tokio::sync::Semaphore,
    queue: Arc<tokio::sync::Semaphore>,
}

impl ServiceState {
    pub(super) fn new(detector: DetectorState, token: String) -> Arc<Self> {
        Arc::new(Self {
            detector: RwLock::new(detector),
            token,
            inference: tokio::sync::Semaphore::new(1),
            queue: Arc::new(tokio::sync::Semaphore::new(MAX_QUEUED_REQUESTS)),
        })
    }

    pub(super) fn set(&self, state: DetectorState) {
        *self
            .detector
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = state;
    }

    pub(super) fn ready(&self) -> Result<Arc<dyn SpanDetector>, &'static str> {
        match &*self
            .detector
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
        {
            DetectorState::Ready(d) => Ok(Arc::clone(d)),
            DetectorState::Loading => Err("PII detector is still loading"),
            DetectorState::Failed => Err("PII detector failed to load"),
        }
    }
}

#[derive(serde::Deserialize)]
struct DetectRequest {
    texts: Vec<String>,
}

#[derive(serde::Serialize)]
struct DetectResponse {
    spans: Vec<Vec<Span>>,
}

pub(super) type Loader = Box<dyn FnOnce() -> Result<Arc<dyn SpanDetector>, String> + Send>;

pub(super) fn production_loader() -> Loader {
    Box::new(|| {
        let dir = crate::build::resolve_pii_ner_artifact_dir()
            .ok_or_else(|| "PII NER artifact directory not found".to_string())?;
        let preference = device_preference();
        let detector = speedwave_pii_ner::load_auto(&dir, preference).map_err(|e| e.to_string())?;
        Ok(Arc::new(ModelDetector(detector)) as Arc<dyn SpanDetector>)
    })
}

#[cfg(feature = "audio-transcription")]
fn device_preference() -> DevicePreference {
    match crate::transcription::accel::gpu_class() {
        crate::transcription::accel::GpuClass::None => DevicePreference::Cpu,
        _ => DevicePreference::Auto,
    }
}

#[cfg(not(feature = "audio-transcription"))]
fn device_preference() -> DevicePreference {
    if cfg!(target_os = "macos") {
        DevicePreference::Auto
    } else {
        DevicePreference::Cpu
    }
}

struct ModelDetector(Box<dyn Detect>);

impl SpanDetector for ModelDetector {
    fn detect_batch(&self, texts: &[&str]) -> Result<Vec<Vec<Span>>, String> {
        self.0
            .detect_batch(texts, &DetectOptions::default())
            .map_err(|e| e.to_string())
    }

    fn description(&self) -> String {
        format!("{} on {:?}", self.0.description(), self.0.device())
    }
}

pub(super) fn build_router(state: Arc<ServiceState>, max_body: usize) -> Router {
    Router::new()
        .route(
            "/health",
            get(|| async { ([("content-type", "application/json")], r#"{"status":"ok"}"#) }),
        )
        .route("/v1/detect", post(detect))
        .layer(DefaultBodyLimit::max(max_body))
        .with_state(state)
}

async fn detect(
    State(state): State<Arc<ServiceState>>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    match detect_spans(&state, &headers, &body).await {
        Ok(spans) => Json(DetectResponse { spans }).into_response(),
        Err(rejection) => rejection,
    }
}

async fn detect_spans(
    state: &Arc<ServiceState>,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Vec<Vec<Span>>, Response> {
    authorize(headers, &state.token)?;
    let request: DetectRequest = serde_json::from_slice(body).map_err(|_| {
        (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "body must be {\"texts\": [..]}" })),
        )
            .into_response()
    })?;
    let detector = state.ready().map_err(unavailable)?;
    let _queued = Arc::clone(&state.queue)
        .try_acquire_owned()
        .map_err(|_| unavailable("PII detector queue is full"))?;
    let _turn = state
        .inference
        .acquire()
        .await
        .map_err(|_| unavailable("PII detector is shutting down"))?;
    let result = tokio::task::spawn_blocking(move || {
        let refs: Vec<&str> = request.texts.iter().map(String::as_str).collect();
        detector.detect_batch(&refs)
    })
    .await;
    let outcome = match result {
        Ok(Ok(spans)) => Ok(spans),
        Ok(Err(e)) => Err(format!("inference failed: {e}")),
        Err(e) => Err(format!("task panicked: {e}")),
    };
    outcome.map_err(|failure| {
        log::error!("PII detector {failure}");
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": "detection failed" })),
        )
            .into_response()
    })
}

fn authorize(headers: &HeaderMap, token: &str) -> Result<(), Response> {
    let presented = headers
        .get(consts::PII_NER_AUTH_HEADER)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if constant_time_eq(presented, token) {
        Ok(())
    } else {
        Err(StatusCode::UNAUTHORIZED.into_response())
    }
}

fn unavailable(reason: &str) -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        [(axum::http::header::RETRY_AFTER, RETRY_AFTER_SECS)],
        Json(serde_json::json!({ "error": reason })),
    )
        .into_response()
}

#[cfg(test)]
pub(super) mod fake {
    use super::{Span, SpanDetector};
    use speedwave_pii_ner::Label;

    pub(in crate::pii_ner_service) struct FakeDetector;

    impl SpanDetector for FakeDetector {
        fn detect_batch(&self, texts: &[&str]) -> Result<Vec<Vec<Span>>, String> {
            Ok(texts
                .iter()
                .map(|t| {
                    t.find("Kowalski")
                        .map(|start| {
                            vec![Span {
                                start,
                                end: start + "Kowalski".len(),
                                label: Label::Surname,
                                confidence: 0.99,
                            }]
                        })
                        .unwrap_or_default()
                })
                .collect())
        }

        fn description(&self) -> String {
            "fake".into()
        }
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test code")]
mod tests {
    use super::fake::FakeDetector;
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    fn ready_state() -> Arc<ServiceState> {
        ServiceState::new(DetectorState::Ready(Arc::new(FakeDetector)), "tok".into())
    }

    async fn call(
        state: Arc<ServiceState>,
        max_body: usize,
        token: Option<&str>,
        body: &str,
    ) -> (StatusCode, HeaderMap, serde_json::Value) {
        let mut req = Request::builder()
            .method("POST")
            .uri("/v1/detect")
            .header("content-type", "application/json");
        if let Some(t) = token {
            req = req.header(consts::PII_NER_AUTH_HEADER, t);
        }
        let resp = build_router(state, max_body)
            .oneshot(req.body(Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
        let status = resp.status();
        let headers = resp.headers().clone();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let json = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
        (status, headers, json)
    }

    #[tokio::test]
    async fn ready_detector_answers_one_span_list_per_text() {
        let (status, _, json) = call(
            ready_state(),
            MAX_BODY_BYTES,
            Some("tok"),
            r#"{"texts":["Jan Kowalski","nic"]}"#,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json["spans"].as_array().unwrap().len(), 2);
        assert_eq!(json["spans"][0][0]["start"], 4);
        assert_eq!(json["spans"][0][0]["end"], 12);
        assert_eq!(json["spans"][0][0]["label"], "SURNAME");
        assert!(json["spans"][1].as_array().unwrap().is_empty());
    }

    #[tokio::test]
    async fn wrong_or_missing_token_is_unauthorized() {
        for token in [None, Some(""), Some("other")] {
            let (status, _, _) =
                call(ready_state(), MAX_BODY_BYTES, token, r#"{"texts":["x"]}"#).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{token:?}");
        }
    }

    #[tokio::test]
    async fn malformed_body_is_bad_request_and_oversized_is_too_large() {
        let (status, _, _) = call(ready_state(), MAX_BODY_BYTES, Some("tok"), "{}").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let (status, _, _) = call(ready_state(), MAX_BODY_BYTES, Some("tok"), "nope").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let (status, _, _) = call(
            ready_state(),
            16,
            Some("tok"),
            r#"{"texts":["too long body"]}"#,
        )
        .await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    }

    #[tokio::test]
    async fn loading_and_failed_detectors_answer_503_with_retry_after() {
        for state in [DetectorState::Loading, DetectorState::Failed] {
            let state = ServiceState::new(state, "tok".into());
            let (status, headers, _) =
                call(state, MAX_BODY_BYTES, Some("tok"), r#"{"texts":["x"]}"#).await;
            assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
            assert_eq!(
                headers.get(axum::http::header::RETRY_AFTER).unwrap(),
                RETRY_AFTER_SECS
            );
        }
    }

    #[tokio::test]
    async fn health_reports_only_status() {
        let resp = build_router(ready_state(), MAX_BODY_BYTES)
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(&bytes[..], br#"{"status":"ok"}"#);
    }

    #[test]
    fn default_ner_labels_are_model_labels() {
        for label in crate::compose::DEFAULT_NER_LABELS {
            assert!(label.parse::<speedwave_pii_ner::Label>().is_ok(), "{label}");
        }
    }
}
