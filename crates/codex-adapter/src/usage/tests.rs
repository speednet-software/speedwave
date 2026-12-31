use super::*;
use serde_json::json;

fn update(total_in: u64, total_out: u64, last_in: u64, last_out: u64, cached: u64) -> Value {
    json!({
        "total": {"inputTokens": total_in, "cachedInputTokens": cached, "outputTokens": total_out},
        "last": {"inputTokens": last_in, "cachedInputTokens": cached, "outputTokens": last_out},
        "modelContextWindow": 200000,
    })
}

#[test]
fn nothing_recorded_gives_no_usage() {
    let tokens = TurnTokens::default();
    assert!(tokens.usage_info().is_none());
    assert!(tokens.turn_usage().is_none());
    assert!(tokens.window().is_none());
}

#[test]
fn input_excludes_the_cached_tokens_codex_counts_inside_it() {
    let mut tokens = TurnTokens::default();
    tokens.record(&update(100, 10, 100, 10, 40));
    let info = tokens.usage_info();
    assert_eq!(info.as_ref().map(|u| u.input_tokens), Some(60));
    assert_eq!(info.as_ref().and_then(|u| u.cache_read_tokens), Some(40));
    assert_eq!(tokens.window(), Some(200000));
}

#[test]
fn the_turn_is_charged_only_for_what_the_session_total_gained() {
    let mut tokens = TurnTokens::default();
    tokens.record(&update(1000, 100, 30, 5, 0));
    tokens.record(&update(1060, 112, 60, 12, 0));
    let turn = tokens.turn_usage();
    assert_eq!(turn.map(|t| t.input_tokens), Some(90));
    assert_eq!(turn.map(|t| t.output_tokens), Some(17));
    assert_eq!(tokens.context_usage().map(|t| t.input_tokens), Some(60));
}
