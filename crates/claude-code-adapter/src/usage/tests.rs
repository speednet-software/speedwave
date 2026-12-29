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
