#![expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]

use super::*;
use serde_json::json;

const TITLE_CAPTURE: &str = include_str!("../../tests/fixtures/cc-session-title.sanitized.json");

fn success_line(request_id: &str, payload: Value) -> Value {
    json!({
        "type": MSG_TYPE_CONTROL_RESPONSE,
        "response": {
            "subtype": "success",
            "request_id": request_id,
            "response": payload,
        }
    })
}

fn waiting(controls: &mut PendingControls, id: &str, request: &Request<'_>, now: Instant) {
    controls
        .register(id, request, &Timeouts::default(), now)
        .unwrap();
}

#[test]
fn a_query_request_matches_the_sdk_envelope() {
    let v = Request::Query(ControlQuery::Initialize).payload("req_x_1");
    assert_eq!(v["type"], "control_request");
    assert_eq!(v["request_id"], "req_x_1");
    assert_eq!(v["request"], json!({ "subtype": "initialize" }));
    let mut keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, vec!["request", "request_id", "type"]);
}

#[test]
fn the_usage_request_skips_the_transcript_scan() {
    let v = Request::Query(ControlQuery::Usage).payload("r");
    assert_eq!(
        v["request"],
        json!({ "subtype": "get_usage", "skip_behaviors": true })
    );
}

#[test]
fn the_context_usage_request_asks_for_the_summary_detail() {
    let v = Request::Query(ControlQuery::ContextUsage).payload("r");
    assert_eq!(
        v["request"],
        json!({ "subtype": "get_context_usage", "detail": "summary" })
    );
}

#[test]
fn the_set_model_request_matches_the_sdk_envelope() {
    let v = Request::SetModel("openrouter/openai/gpt-4o-mini").payload("req_set_model_1");
    assert_eq!(
        v,
        json!({
            "type": "control_request",
            "request_id": "req_set_model_1",
            "request": { "subtype": "set_model", "model": "openrouter/openai/gpt-4o-mini" },
        })
    );
}

#[test]
fn the_effort_request_matches_the_sdk_envelope() {
    let v = Request::ApplyEffort("xhigh").payload("req_apply_flag_settings_1");
    assert_eq!(
        v,
        json!({
            "type": "control_request",
            "request_id": "req_apply_flag_settings_1",
            "request": {
                "subtype": "apply_flag_settings",
                "settings": { "effortLevel": "xhigh" },
            },
        })
    );
}

#[test]
fn the_title_request_matches_the_captured_envelope() {
    let capture: Value = serde_json::from_str(TITLE_CAPTURE).unwrap();
    let recorded = &capture["generate_session_title"]["request"];
    let built = Request::GenerateTitle(recorded["request"]["description"].as_str().unwrap())
        .payload(recorded["request_id"].as_str().unwrap());
    assert_eq!(built, *recorded);
}

#[test]
fn every_operation_has_a_positive_timeout() {
    let timeouts = Timeouts::default();
    for request in [
        Request::Query(ControlQuery::Initialize),
        Request::Query(ControlQuery::Usage),
        Request::Query(ControlQuery::ContextUsage),
        Request::SetModel("m"),
        Request::ApplyEffort("high"),
        Request::GenerateTitle("d"),
    ] {
        assert!(request.timeout(&timeouts) > Duration::ZERO);
    }
}

#[test]
fn a_matching_response_resolves_the_request() {
    let mut controls = PendingControls::default();
    waiting(
        &mut controls,
        "r-1",
        &Request::Query(ControlQuery::ContextUsage),
        Instant::now(),
    );
    match controls.route(&success_line("r-1", json!({ "ok": 1 }))) {
        Routed::Reply { request_id, result } => {
            assert_eq!(request_id, "r-1");
            assert_eq!(
                result,
                ControlResult::Success {
                    value: json!({ "ok": 1 })
                }
            );
        }
        _ => panic!("expected a reply"),
    }
    assert!(controls.next_deadline().is_none());
}

#[test]
fn a_response_with_an_unknown_id_is_dropped_and_leaves_the_pending_ones_alone() {
    let mut controls = PendingControls::default();
    waiting(
        &mut controls,
        "r-1",
        &Request::Query(ControlQuery::Usage),
        Instant::now(),
    );
    let stranger = success_line("req_interrupt_7", Value::Null);
    assert!(matches!(controls.route(&stranger), Routed::Unmatched));
    assert!(controls.next_deadline().is_some());
    assert!(matches!(
        controls.route(&success_line("r-1", json!({}))),
        Routed::Reply { .. }
    ));
}

#[test]
fn a_response_without_a_request_id_is_malformed() {
    let mut controls = PendingControls::default();
    let empty = json!({ "type": "control_response", "response": {} });
    assert!(matches!(controls.route(&empty), Routed::Malformed));
    let bare = json!({ "type": "control_response" });
    assert!(matches!(controls.route(&bare), Routed::Malformed));
}

#[test]
fn an_error_response_rejects_the_request_with_the_text_of_claude_code() {
    let mut controls = PendingControls::default();
    waiting(
        &mut controls,
        "r-1",
        &Request::Query(ControlQuery::Usage),
        Instant::now(),
    );
    let line = json!({
        "type": "control_response",
        "response": { "subtype": "error", "request_id": "r-1", "error": "Unsupported subtype" }
    });
    match controls.route(&line) {
        Routed::Reply { result, .. } => assert_eq!(
            result,
            failure(ControlError::Rejected {
                message: "Unsupported subtype".to_string()
            })
        ),
        _ => panic!("expected a reply"),
    }
}

#[test]
fn a_response_with_an_unknown_subtype_rejects_instead_of_hanging() {
    let mut controls = PendingControls::default();
    waiting(
        &mut controls,
        "r-1",
        &Request::Query(ControlQuery::Usage),
        Instant::now(),
    );
    let line = json!({
        "type": "control_response",
        "response": { "subtype": "partial", "request_id": "r-1" }
    });
    match controls.route(&line) {
        Routed::Reply { result, .. } => assert!(matches!(
            result,
            ControlResult::Failure {
                error: ControlError::Rejected { .. }
            }
        )),
        _ => panic!("expected a reply"),
    }
}

#[test]
fn an_unanswered_request_times_out_with_its_subtype_and_is_forgotten() {
    let mut controls = PendingControls::default();
    let start = Instant::now();
    waiting(
        &mut controls,
        "r-1",
        &Request::Query(ControlQuery::Usage),
        start,
    );
    let limit = Timeouts::default().usage;

    assert!(controls
        .expire(start + limit - Duration::from_millis(1))
        .is_empty());
    let expired = controls.expire(start + limit);
    assert_eq!(
        expired,
        vec![(
            "r-1".to_string(),
            ControlError::Timeout {
                subtype: "get_usage".to_string(),
                timeout_ms: 10_000,
            }
        )]
    );
    assert!(controls.next_deadline().is_none());
    assert!(matches!(
        controls.route(&success_line("r-1", json!({}))),
        Routed::Unmatched
    ));
}

#[test]
fn the_next_deadline_is_the_earliest_of_the_pending_requests() {
    let mut controls = PendingControls::default();
    let start = Instant::now();
    waiting(&mut controls, "slow", &Request::GenerateTitle("d"), start);
    waiting(
        &mut controls,
        "quick",
        &Request::Query(ControlQuery::ContextUsage),
        start,
    );
    assert_eq!(
        controls.next_deadline(),
        Some(start + Timeouts::default().context_usage)
    );
}

#[test]
fn closing_ends_every_pending_request_and_refuses_new_ones() {
    let mut controls = PendingControls::default();
    waiting(
        &mut controls,
        "r-1",
        &Request::Query(ControlQuery::Initialize),
        Instant::now(),
    );
    assert_eq!(
        controls.close(),
        vec![("r-1".to_string(), ControlError::SessionEnded)]
    );
    let refused = controls.register(
        "r-2",
        &Request::SetModel("m"),
        &Timeouts::default(),
        Instant::now(),
    );
    assert_eq!(refused, Err(ControlError::SessionEnded));

    controls.reopen();
    waiting(
        &mut controls,
        "r-3",
        &Request::SetModel("m"),
        Instant::now(),
    );
}

#[test]
fn a_request_id_that_already_waits_is_refused() {
    let mut controls = PendingControls::default();
    waiting(
        &mut controls,
        "r-1",
        &Request::Query(ControlQuery::Usage),
        Instant::now(),
    );
    let again = controls.register(
        "r-1",
        &Request::Query(ControlQuery::Usage),
        &Timeouts::default(),
        Instant::now(),
    );
    assert!(matches!(again, Err(ControlError::Write { .. })));
}
