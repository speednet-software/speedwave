use crate::codec::{Observation, UsageReport};
use serde::Serialize;
use std::path::Path;

#[derive(Debug, Serialize)]
pub struct UsageLine {
    pub ts: String,
    pub status: String,
    pub model: Option<String>,
    pub response_id: Option<String>,
    pub provider_kind: String,
    pub provider_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gen_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_hash: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    pub latency_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ttft_ms: Option<u64>,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_tokens: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InBandError {
    pub kind: String,
    pub message: String,
}

#[derive(Default)]
pub struct UsageAcc {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub reasoning_tokens: Option<u64>,
    pub response_id: Option<String>,
    pub gen_id: Option<String>,
    pub saw_usage: bool,
    pub ttft_ms: Option<u64>,
    pub in_band_error: Option<InBandError>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestStatus {
    Success,
    Failure,
}

impl RequestStatus {
    fn as_wire(self) -> &'static str {
        match self {
            RequestStatus::Success => "success",
            RequestStatus::Failure => "failure",
        }
    }
}

impl UsageAcc {
    pub(crate) fn absorb(&mut self, seen: Observation, started: std::time::Instant) {
        if self.gen_id.is_none() {
            self.gen_id = seen.gen_id;
        }
        if seen.response_id.is_some() {
            self.response_id = seen.response_id;
        }
        if let Some(report) = seen.usage {
            self.saw_usage = true;
            self.apply(report);
        }
        if seen.text && self.ttft_ms.is_none() {
            self.ttft_ms = Some(started.elapsed().as_millis() as u64);
        }
        if self.in_band_error.is_none() {
            self.in_band_error = seen.error;
        }
    }

    pub(crate) fn keep_line(&mut self) {
        self.saw_usage = true;
    }

    fn apply(&mut self, report: UsageReport) {
        let UsageReport {
            counts,
            ignore_zero,
        } = report;
        let take = |slot: &mut u64, value: Option<u64>| {
            if let Some(v) = value.filter(|v| !(ignore_zero && *v == 0)) {
                *slot = v;
            }
        };
        take(&mut self.prompt_tokens, counts.prompt);
        take(&mut self.completion_tokens, counts.completion);
        take(&mut self.cache_read, counts.cache_read);
        take(&mut self.cache_write, counts.cache_write);
        if counts.reasoning.is_some() {
            self.reasoning_tokens = counts.reasoning;
        }
    }

    pub fn finish(
        self,
        model: &str,
        latency_ms: u64,
        provider_kind: &str,
        provider_id: &str,
        status: RequestStatus,
    ) -> Option<UsageLine> {
        if !self.saw_usage {
            return None;
        }
        let ts = chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, false);
        let response_id = self.response_id.or_else(|| self.gen_id.clone());
        Some(UsageLine {
            ts,
            status: status.as_wire().to_string(),
            model: Some(model.to_string()),
            response_id,
            provider_kind: provider_kind.to_string(),
            provider_id: provider_id.to_string(),
            gen_id: self.gen_id,
            session_hash: None,
            cost_usd: None,
            latency_ms,
            ttft_ms: self.ttft_ms,
            prompt_tokens: self.prompt_tokens,
            completion_tokens: self.completion_tokens,
            cache_read: self.cache_read,
            cache_write: self.cache_write,
            reasoning_tokens: self.reasoning_tokens,
        })
    }
}

pub fn append_usage(path: &Path, line: &UsageLine) {
    if let Err(e) = append_usage_inner(path, line) {
        log::warn!("usage append failed ({}): {e}", path.display());
    }
}

fn append_usage_inner(path: &Path, line: &UsageLine) -> std::io::Result<()> {
    use std::io::Write;
    let mut buf = serde_json::to_vec(line).map_err(std::io::Error::other)?;
    buf.push(b'\n');
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(path)?;
    file.write_all(&buf)
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::unwrap_used,
        reason = "test fixture setup, failure aborts the test"
    )]
    use super::*;
    use crate::codec::Format;
    use serde_json::{json, Value};

    fn observe(frame: &Value, acc: &mut UsageAcc) {
        acc.absorb(
            Format::Messages.codec().observe(frame),
            std::time::Instant::now(),
        );
    }

    fn note_first_text_delta(frame: &Value, started: std::time::Instant, acc: &mut UsageAcc) {
        acc.absorb(Format::Messages.codec().observe(frame), started);
    }

    fn fixture_line() -> UsageLine {
        UsageLine {
            ts: "2026-06-25T10:00:00.000+02:00".to_string(),
            status: "success".to_string(),
            model: Some("claude-haiku-4-5".to_string()),
            response_id: Some("msg_abc123".to_string()),
            provider_kind: "anthropic_oauth".to_string(),
            provider_id: "anthropic".to_string(),
            gen_id: None,
            session_hash: None,
            cost_usd: None,
            latency_ms: 900,
            ttft_ms: None,
            prompt_tokens: 100,
            completion_tokens: 50,
            cache_read: 0,
            cache_write: 0,
            reasoning_tokens: None,
        }
    }

    #[test]
    fn usage_line_serializes_provider_kind_and_gen_id() {
        let line = UsageLine {
            provider_kind: "openrouter".into(),
            provider_id: "openrouter".into(),
            gen_id: Some("gen-abc".into()),
            ..fixture_line()
        };
        let s = serde_json::to_string(&line).unwrap();
        assert!(s.contains(r#""provider_kind":"openrouter""#));
        assert!(s.contains(r#""gen_id":"gen-abc""#));
    }

    #[test]
    fn observe_captures_openrouter_gen_id_from_top_level_id() {
        let mut a = UsageAcc::default();
        observe(
            &json!({"type":"message_start","id":"gen-xyz","message":{"id":"msg_3","usage":{"input_tokens":1}}}),
            &mut a,
        );
        assert_eq!(a.gen_id.unwrap(), "gen-xyz");
        assert_eq!(a.response_id.unwrap(), "msg_3");
    }

    #[test]
    fn observe_leaves_gen_id_none_without_gen_prefix() {
        let mut a = UsageAcc::default();
        observe(
            &json!({"type":"message_start","message":{"id":"msg_4","usage":{"input_tokens":1}}}),
            &mut a,
        );
        assert!(a.gen_id.is_none());
    }

    #[test]
    fn input_from_message_delta_overrides_message_start() {
        let mut a = UsageAcc::default();
        observe(
            &json!({"type":"message_start","message":{"id":"msg_1","usage":{"input_tokens":0}}}),
            &mut a,
        );
        observe(
            &json!({"type":"message_delta","usage":{"input_tokens":1234,"output_tokens":50}}),
            &mut a,
        );
        let line = a
            .finish("m", 500, "openrouter", "openrouter", RequestStatus::Success)
            .unwrap();
        assert_eq!(line.prompt_tokens, 1234);
        assert_eq!(line.completion_tokens, 50);
    }

    #[test]
    fn skips_when_no_usage_seen() {
        let mut a = UsageAcc::default();
        observe(
            &json!({"type":"content_block_delta","delta":{"text":"hi"}}),
            &mut a,
        );
        assert!(a
            .finish(
                "m",
                0,
                "anthropic_oauth",
                "anthropic",
                RequestStatus::Success
            )
            .is_none());
    }

    #[test]
    fn emits_openrouter_zero_cache_not_skipped() {
        let mut a = UsageAcc::default();
        observe(
            &json!({"type":"message_start","message":{"id":"x","usage":{"input_tokens":0}}}),
            &mut a,
        );
        observe(
            &json!({"type":"message_delta","usage":{"output_tokens":0}}),
            &mut a,
        );
        let line = a
            .finish("m", 0, "openrouter", "openrouter", RequestStatus::Success)
            .unwrap();
        assert_eq!(line.cache_read, 0);
    }

    #[test]
    fn serialized_line_has_no_cost_usd_for_mvp() {
        let line = UsageLine {
            cost_usd: None,
            ..fixture_line()
        };
        let s = serde_json::to_string(&line).unwrap();
        assert!(!s.contains("cost_usd"));
    }

    #[test]
    fn null_response_id_still_serializes() {
        let line = UsageLine {
            response_id: None,
            ..fixture_line()
        };
        assert!(serde_json::to_string(&line)
            .unwrap()
            .contains("\"response_id\":null"));
    }

    #[test]
    fn cross_aggregator_round_trip_bytes_match() {
        let line = UsageLine {
            ts: "2026-06-12T10:00:00.000+02:00".to_string(),
            status: "success".to_string(),
            model: Some("claude-haiku-4-5".to_string()),
            response_id: Some("msg_abc".to_string()),
            provider_kind: "anthropic_oauth".to_string(),
            provider_id: "anthropic".to_string(),
            gen_id: None,
            session_hash: None,
            cost_usd: None,
            latency_ms: 900,
            ttft_ms: None,
            prompt_tokens: 50000,
            completion_tokens: 10,
            cache_read: 0,
            cache_write: 0,
            reasoning_tokens: None,
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("usage.jsonl");
        append_usage(&path, &line);
        let written = std::fs::read_to_string(&path).unwrap();
        let trimmed = written.trim_end_matches('\n');
        let parsed: serde_json::Value = serde_json::from_str(trimmed).unwrap();
        assert_eq!(parsed["ts"], "2026-06-12T10:00:00.000+02:00");
        assert_eq!(parsed["status"], "success");
        assert_eq!(parsed["model"], "claude-haiku-4-5");
        assert_eq!(parsed["response_id"], "msg_abc");
        assert_eq!(
            parsed["latency_ms"], 900,
            "latency_ms must be emitted for throughput parity"
        );
        assert_eq!(parsed["prompt_tokens"], 50000);
        assert_eq!(parsed["completion_tokens"], 10);
        assert_eq!(parsed["cache_read"], 0);
        assert_eq!(parsed["cache_write"], 0);
        assert_eq!(parsed["provider_kind"], "anthropic_oauth");
        assert_eq!(parsed["provider_id"], "anthropic");
        assert!(parsed.get("gen_id").is_none(), "gen_id must be absent");
        assert!(parsed.get("cost_usd").is_none(), "cost_usd must be absent");
        assert!(
            parsed.get("ttft_ms").is_none(),
            "ttft_ms must be absent when None"
        );
        assert!(written.ends_with('\n'));
    }

    #[test]
    fn concurrent_appends_produce_intact_lines() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("usage.jsonl");
        let threads: Vec<_> = (0..16)
            .map(|i| {
                let path = path.clone();
                std::thread::spawn(move || {
                    let mut line = fixture_line();
                    line.response_id = Some(format!("msg_{i}"));
                    for _ in 0..64 {
                        append_usage(&path, &line);
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        let written = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = written.lines().collect();
        assert_eq!(lines.len(), 16 * 64, "no lines lost or merged");
        for line in lines {
            serde_json::from_str::<serde_json::Value>(line)
                .unwrap_or_else(|e| panic!("corrupted usage line {line:?}: {e}"));
        }
    }

    #[test]
    fn ttft_ms_serializes_when_some() {
        let line = UsageLine {
            ts: "2026-06-12T10:00:00.000+02:00".to_string(),
            status: "success".to_string(),
            model: Some("local/q".to_string()),
            response_id: Some("msg_1".to_string()),
            provider_kind: "local".to_string(),
            provider_id: "local".to_string(),
            gen_id: None,
            session_hash: None,
            cost_usd: None,
            latency_ms: 900,
            ttft_ms: Some(150),
            prompt_tokens: 1,
            completion_tokens: 1,
            cache_read: 0,
            cache_write: 0,
            reasoning_tokens: None,
        };
        let parsed: serde_json::Value =
            serde_json::from_str(&serde_json::to_string(&line).unwrap()).unwrap();
        assert_eq!(parsed["ttft_ms"], 150);
    }

    #[test]
    fn output_tokens_captured_from_message_start_only_stream() {
        let mut a = UsageAcc::default();
        observe(
            &json!({"type":"message_start","message":{"id":"x","usage":{
                "input_tokens":10,
                "output_tokens":42
            }}}),
            &mut a,
        );
        let line = a
            .finish("m", 0, "local", "local", RequestStatus::Success)
            .unwrap();
        assert_eq!(line.prompt_tokens, 10);
        assert_eq!(line.completion_tokens, 42);
    }

    #[test]
    fn message_delta_output_overrides_message_start_output() {
        let mut a = UsageAcc::default();
        observe(
            &json!({"type":"message_start","message":{"id":"x","usage":{"input_tokens":5,"output_tokens":1}}}),
            &mut a,
        );
        observe(
            &json!({"type":"message_delta","usage":{"output_tokens":99}}),
            &mut a,
        );
        let line = a
            .finish(
                "m",
                0,
                "anthropic_oauth",
                "anthropic",
                RequestStatus::Success,
            )
            .unwrap();
        assert_eq!(line.completion_tokens, 99);
    }

    #[test]
    fn zero_output_delta_does_not_wipe_message_start_output() {
        let mut a = UsageAcc::default();
        observe(
            &json!({"type":"message_start","message":{"id":"x","usage":{"output_tokens":42}}}),
            &mut a,
        );
        observe(
            &json!({"type":"message_delta","usage":{"output_tokens":0}}),
            &mut a,
        );
        let line = a
            .finish(
                "m",
                0,
                "anthropic_oauth",
                "anthropic",
                RequestStatus::Success,
            )
            .unwrap();
        assert_eq!(
            line.completion_tokens, 42,
            "zero delta must not wipe output"
        );
    }

    #[test]
    fn zero_cache_delta_does_not_wipe_message_start_cache() {
        let mut a = UsageAcc::default();
        observe(
            &json!({"type":"message_start","message":{"id":"x","usage":{
                "input_tokens":100,
                "cache_read_input_tokens":40,
                "cache_creation_input_tokens":20
            }}}),
            &mut a,
        );
        observe(
            &json!({"type":"message_delta","usage":{
                "output_tokens":7,
                "cache_read_input_tokens":0,
                "cache_creation_input_tokens":0
            }}),
            &mut a,
        );
        let line = a
            .finish(
                "m",
                0,
                "anthropic_oauth",
                "anthropic",
                RequestStatus::Success,
            )
            .unwrap();
        assert_eq!(line.cache_read, 40, "zero delta must not wipe cache_read");
        assert_eq!(line.cache_write, 20, "zero delta must not wipe cache_write");
        assert_eq!(line.completion_tokens, 7);
    }

    #[test]
    fn nonzero_cache_delta_still_overrides() {
        let mut a = UsageAcc::default();
        observe(
            &json!({"type":"message_start","message":{"id":"x","usage":{"cache_read_input_tokens":40}}}),
            &mut a,
        );
        observe(
            &json!({"type":"message_delta","usage":{"cache_read_input_tokens":55}}),
            &mut a,
        );
        let line = a
            .finish(
                "m",
                0,
                "anthropic_oauth",
                "anthropic",
                RequestStatus::Success,
            )
            .unwrap();
        assert_eq!(line.cache_read, 55);
    }

    #[test]
    fn message_start_populates_cache_fields() {
        let mut a = UsageAcc::default();
        observe(
            &json!({"type":"message_start","message":{"id":"msg_2","usage":{
                "input_tokens":100,
                "cache_read_input_tokens":40,
                "cache_creation_input_tokens":20
            }}}),
            &mut a,
        );
        let line = a
            .finish(
                "m",
                750,
                "anthropic_oauth",
                "anthropic",
                RequestStatus::Success,
            )
            .unwrap();
        assert_eq!(line.cache_read, 40);
        assert_eq!(line.cache_write, 20);
        assert_eq!(line.response_id.unwrap(), "msg_2");
    }

    #[test]
    fn append_usage_swallows_bad_path() {
        let line = fixture_line();
        append_usage(
            Path::new("/nonexistent/dir/that/cannot/exist/usage.jsonl"),
            &line,
        );
    }

    #[test]
    fn finish_returns_none_when_only_non_usage_events_seen() {
        let mut a = UsageAcc::default();
        observe(&json!({"type":"ping"}), &mut a);
        observe(
            &json!({"type":"content_block_start","content_block":{"type":"text"}}),
            &mut a,
        );
        assert!(a
            .finish(
                "model",
                0,
                "anthropic_oauth",
                "anthropic",
                RequestStatus::Success
            )
            .is_none());
    }

    #[test]
    fn failure_status_serializes_to_wire() {
        let mut a = UsageAcc::default();
        observe(
            &json!({"type":"message_start","message":{"id":"x","usage":{"input_tokens":1}}}),
            &mut a,
        );
        let line = a
            .finish(
                "m",
                0,
                "anthropic_api_key",
                "anthropic",
                RequestStatus::Failure,
            )
            .unwrap();
        assert_eq!(line.status, "failure");
    }

    #[test]
    fn response_id_falls_back_to_gen_id_when_message_id_absent() {
        let mut a = UsageAcc::default();
        observe(
            &json!({"type":"message_start","id":"gen-xyz","message":{"usage":{"input_tokens":1}}}),
            &mut a,
        );
        let line = a
            .finish("m", 0, "openrouter", "openrouter", RequestStatus::Success)
            .unwrap();
        assert_eq!(line.response_id.as_deref(), Some("gen-xyz"));
        assert_eq!(line.gen_id.as_deref(), Some("gen-xyz"));
    }

    #[test]
    fn message_id_preferred_over_gen_id_for_response_id() {
        let mut a = UsageAcc::default();
        observe(
            &json!({"type":"message_start","id":"gen-xyz","message":{"id":"msg_1","usage":{"input_tokens":1}}}),
            &mut a,
        );
        let line = a
            .finish("m", 0, "openrouter", "openrouter", RequestStatus::Success)
            .unwrap();
        assert_eq!(line.response_id.as_deref(), Some("msg_1"));
        assert_eq!(line.gen_id.as_deref(), Some("gen-xyz"));
    }

    #[test]
    fn ttft_set_on_first_text_delta_only() {
        use std::time::Instant;
        let mut acc = UsageAcc::default();
        let start = Instant::now();
        note_first_text_delta(&json!({"type":"message_start"}), start, &mut acc);
        note_first_text_delta(
            &json!({"type":"content_block_delta","delta":{"type":"text_delta","text":""}}),
            start,
            &mut acc,
        );
        assert!(
            acc.ttft_ms.is_none(),
            "empty/other frames must not set ttft"
        );
        note_first_text_delta(
            &json!({"type":"content_block_delta","delta":{"type":"text_delta","text":"Hi"}}),
            start,
            &mut acc,
        );
        let first = acc.ttft_ms;
        assert!(first.is_some(), "first text_delta must set ttft");
        note_first_text_delta(
            &json!({"type":"content_block_delta","delta":{"type":"text_delta","text":"!"}}),
            start,
            &mut acc,
        );
        assert_eq!(acc.ttft_ms, first, "ttft must latch on the first token");
    }

    #[test]
    fn observe_captures_in_band_error_type_and_message() {
        let mut a = UsageAcc::default();
        observe(
            &json!({"type":"error","error":{"type":"api_error","message":"Internal server error"}}),
            &mut a,
        );
        let err = a.in_band_error.unwrap();
        assert_eq!(err.kind, "api_error");
        assert_eq!(err.message, "Internal server error");
    }

    #[test]
    fn observe_in_band_error_falls_back_to_unknown_on_missing_fields() {
        let mut a = UsageAcc::default();
        observe(&json!({"type":"error"}), &mut a);
        let err = a.in_band_error.unwrap();
        assert_eq!(err.kind, "unknown");
        assert_eq!(err.message, "unknown");
    }

    #[test]
    fn observe_in_band_error_falls_back_to_unknown_when_error_field_is_a_string() {
        let mut a = UsageAcc::default();
        observe(&json!({"type":"error","error":"boom"}), &mut a);
        let err = a.in_band_error.unwrap();
        assert_eq!(err.kind, "unknown");
        assert_eq!(err.message, "unknown");
    }

    #[test]
    fn observe_in_band_error_falls_back_to_unknown_when_error_field_is_a_number() {
        let mut a = UsageAcc::default();
        observe(&json!({"type":"error","error":42}), &mut a);
        let err = a.in_band_error.unwrap();
        assert_eq!(err.kind, "unknown");
        assert_eq!(err.message, "unknown");
    }

    #[test]
    fn observe_first_in_band_error_wins() {
        let mut a = UsageAcc::default();
        observe(
            &json!({"type":"error","error":{"type":"first","message":"m1"}}),
            &mut a,
        );
        observe(
            &json!({"type":"error","error":{"type":"second","message":"m2"}}),
            &mut a,
        );
        let err = a.in_band_error.unwrap();
        assert_eq!(err.kind, "first", "first in-band error must win");
    }

    #[test]
    fn observe_non_error_frames_leave_in_band_error_none() {
        let mut a = UsageAcc::default();
        observe(
            &json!({"type":"message_start","message":{"id":"x","usage":{"input_tokens":1}}}),
            &mut a,
        );
        assert!(a.in_band_error.is_none());
    }

    #[test]
    fn observe_message_delta_never_sets_in_band_error() {
        let mut a = UsageAcc::default();
        observe(
            &json!({"type":"message_delta","usage":{"output_tokens":5}}),
            &mut a,
        );
        assert!(a.in_band_error.is_none());
    }

    fn responses_acc(frames: &[Value]) -> UsageAcc {
        let mut acc = UsageAcc::default();
        for frame in frames {
            acc.absorb(
                Format::Responses.codec().observe(frame),
                std::time::Instant::now(),
            );
        }
        acc
    }

    fn completed(usage: Value) -> Value {
        json!({"type": "response.completed", "response": {"id": "resp_1", "usage": usage}})
    }

    #[test]
    fn responses_line_carries_id_counts_ttft_and_reasoning() {
        let acc = responses_acc(&[
            json!({"type": "response.created", "response": {"id": "resp_1", "usage": null}}),
            json!({"type": "response.output_text.delta", "item_id": "m", "delta": "Hi"}),
            completed(json!({
                "input_tokens": 1000,
                "input_tokens_details": {"cached_tokens": 400},
                "output_tokens": 50,
                "output_tokens_details": {"reasoning_tokens": 30},
                "total_tokens": 1050
            })),
        ]);

        let line = acc
            .finish(
                "gpt-5.5",
                9,
                "openai_api_key",
                "openai",
                RequestStatus::Success,
            )
            .unwrap();

        assert_eq!(line.response_id.as_deref(), Some("resp_1"));
        assert_eq!(line.prompt_tokens, 600);
        assert_eq!(line.cache_read, 400);
        assert_eq!(line.completion_tokens, 50);
        assert_eq!(line.reasoning_tokens, Some(30));
        assert!(line.ttft_ms.is_some());
    }

    #[test]
    fn responses_cache_writes_are_not_charged_as_plain_input() {
        let acc = responses_acc(&[completed(json!({
            "input_tokens": 1000,
            "input_tokens_details": {"cached_tokens": 300, "cache_write_tokens": 200},
            "output_tokens": 5
        }))]);

        let line = acc
            .finish("m", 1, "openai_api_key", "openai", RequestStatus::Success)
            .unwrap();

        assert_eq!(
            (line.prompt_tokens, line.cache_read, line.cache_write),
            (500, 300, 200)
        );
    }

    #[test]
    fn responses_ttft_ignores_empty_deltas_and_non_text_frames() {
        let acc = responses_acc(&[
            json!({"type": "response.output_text.delta", "item_id": "m", "delta": ""}),
            json!({"type": "response.function_call_arguments.delta", "item_id": "f", "delta": "{"}),
            json!({"type": "response.reasoning_text.delta", "item_id": "r", "delta": "hm"}),
        ]);

        assert_eq!(acc.ttft_ms, None);
    }

    #[test]
    fn responses_created_with_null_usage_is_no_usage() {
        let acc = responses_acc(&[json!({
            "type": "response.created",
            "response": {"id": "resp_1", "usage": null}
        })]);

        assert!(!acc.saw_usage);
        assert_eq!(acc.response_id.as_deref(), Some("resp_1"));
    }

    #[test]
    fn responses_failures_are_recorded_as_in_band_errors() {
        let error_of = |frame: Value| responses_acc(&[frame]).in_band_error.unwrap();

        let stream_error = error_of(
            json!({"type": "error", "code": "rate_limit_exceeded", "message": "slow down"}),
        );
        assert_eq!(
            (stream_error.kind.as_str(), stream_error.message.as_str()),
            ("rate_limit_exceeded", "slow down")
        );
        let failed = error_of(
            json!({"type": "response.failed", "response": {"error": {"code": "server_error", "message": "boom"}}}),
        );
        assert_eq!(
            (failed.kind.as_str(), failed.message.as_str()),
            ("server_error", "boom")
        );
        let incomplete = error_of(
            json!({"type": "response.incomplete", "response": {"incomplete_details": {"reason": "max_output_tokens"}}}),
        );
        assert_eq!(
            (incomplete.kind.as_str(), incomplete.message.as_str()),
            ("incomplete", "max_output_tokens")
        );
        let unnamed = error_of(json!({"type": "error"}));
        assert_eq!(unnamed.kind, "unknown");
        assert!(
            responses_acc(&[completed(json!({"input_tokens": 1, "output_tokens": 1}))])
                .in_band_error
                .is_none()
        );
    }

    #[test]
    fn reasoning_tokens_serialize_only_when_reported() {
        let with = UsageLine {
            reasoning_tokens: Some(7),
            ..fixture_line()
        };
        assert!(serde_json::to_string(&with)
            .unwrap()
            .contains(r#""reasoning_tokens":7"#));
        assert!(!serde_json::to_string(&fixture_line())
            .unwrap()
            .contains("reasoning_tokens"));
    }
}
