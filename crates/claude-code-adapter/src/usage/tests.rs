#![expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]

use super::*;
use serde_json::json;

fn usage(input: u64, output: u64, read: u64, write: u64) -> TurnUsage {
    TurnUsage {
        input_tokens: input,
        output_tokens: output,
        cache_read_tokens: read,
        cache_write_tokens: write,
    }
}

fn cumulative(input: u64, output: u64, read: u64, write: u64) -> serde_json::Value {
    json!({"modelUsage": {"m": {
        "inputTokens": input,
        "outputTokens": output,
        "cacheReadInputTokens": read,
        "cacheCreationInputTokens": write,
    }}})
}

#[test]
fn a_cumulative_result_gives_the_difference_field_by_field_and_moves_the_snapshot() {
    let mut snapshot = usage(10, 20, 30, 40);

    let delta = compute_turn_usage_from_result(&cumulative(15, 27, 31, 100), None, &mut snapshot);

    assert_eq!(delta, Some(usage(5, 7, 1, 60)));
    assert_eq!(snapshot, usage(15, 27, 31, 100));
}

#[test]
fn a_cumulative_count_below_the_snapshot_gives_zero_not_a_wrapped_number() {
    let mut snapshot = usage(100, 100, 100, 100);

    let delta = compute_turn_usage_from_result(&cumulative(10, 200, 0, 100), None, &mut snapshot);

    assert_eq!(delta, Some(usage(0, 100, 0, 0)));
    assert_eq!(snapshot, usage(10, 200, 0, 100));
}

#[test]
fn a_flat_usage_is_the_turn_and_is_added_to_the_snapshot() {
    let mut snapshot = usage(1, 2, 3, 4);
    let flat = UsageInfo {
        input_tokens: 10,
        output_tokens: 20,
        cache_read_tokens: Some(30),
        cache_write_tokens: None,
    };

    let delta = compute_turn_usage_from_result(&json!({}), Some(&flat), &mut snapshot);

    assert_eq!(delta, Some(usage(10, 20, 30, 0)));
    assert_eq!(snapshot, usage(11, 22, 33, 4));
}

#[test]
fn counts_that_would_overflow_stop_at_the_maximum() {
    let mut snapshot = usage(u64::MAX, 0, 0, 0);
    let flat = UsageInfo {
        input_tokens: 5,
        output_tokens: 0,
        cache_read_tokens: None,
        cache_write_tokens: None,
    };

    let _ = compute_turn_usage_from_result(&json!({}), Some(&flat), &mut snapshot);

    assert_eq!(snapshot.input_tokens, u64::MAX);
}

#[test]
fn extract_cumulative_usage_sums_multiple_models() {
    let parsed: serde_json::Value = serde_json::from_str(
        r#"{
            "modelUsage": {
                "claude-opus-4-7": {"inputTokens":5,"outputTokens":3,"cacheReadInputTokens":0,"cacheCreationInputTokens":0},
                "claude-sonnet-4-6": {"inputTokens":2,"outputTokens":1,"cacheReadInputTokens":10,"cacheCreationInputTokens":0}
            }
        }"#,
    )
    .unwrap();
    let cumulative = extract_cumulative_usage(&parsed).unwrap();
    assert_eq!(cumulative.input_tokens, 7);
    assert_eq!(cumulative.output_tokens, 4);
    assert_eq!(cumulative.cache_read_tokens, 10);
    assert_eq!(cumulative.cache_write_tokens, 0);
}

#[test]
fn extract_cumulative_usage_counts_json_float_counts() {
    let parsed: serde_json::Value = serde_json::from_str(
        r#"{
            "modelUsage": {
                "claude-opus-4-7": {"inputTokens":7.0,"outputTokens":20.0,"cacheReadInputTokens":5,"cacheCreationInputTokens":-1.0}
            }
        }"#,
    )
    .unwrap();

    let cumulative = extract_cumulative_usage(&parsed).unwrap();

    assert_eq!(
        (
            cumulative.input_tokens,
            cumulative.output_tokens,
            cumulative.cache_read_tokens,
            cumulative.cache_write_tokens
        ),
        (7, 20, 5, 0)
    );
}

#[test]
fn extract_cumulative_usage_returns_none_for_absent_model_usage() {
    let parsed: serde_json::Value = serde_json::from_str(r#"{"modelUsage": {}}"#).unwrap();
    assert!(extract_cumulative_usage(&parsed).is_none());
    let parsed2: serde_json::Value = serde_json::from_str(r#"{}"#).unwrap();
    assert!(extract_cumulative_usage(&parsed2).is_none());
}
