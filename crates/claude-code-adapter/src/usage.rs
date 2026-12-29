use speedwave_harness_protocol::{TurnUsage, UsageInfo};

const USAGE_INPUT_TOKENS: &str = "input_tokens";

const USAGE_OUTPUT_TOKENS: &str = "output_tokens";

const USAGE_CACHE_READ_TOKENS: &str = "cache_read_input_tokens";

const USAGE_CACHE_WRITE_TOKENS: &str = "cache_creation_input_tokens";

const USAGE_CACHE_READ_TOKENS_LEGACY: &str = "cache_read_tokens";

const USAGE_CACHE_WRITE_TOKENS_LEGACY: &str = "cache_write_tokens";

pub(crate) fn turn_usage_from_jsonl(usage: &serde_json::Value) -> Option<TurnUsage> {
    let obj = usage.as_object()?;
    let read = |k: &str| obj.get(k).and_then(serde_json::Value::as_u64).unwrap_or(0);
    Some(TurnUsage {
        input_tokens: read(USAGE_INPUT_TOKENS),
        output_tokens: read(USAGE_OUTPUT_TOKENS),
        cache_read_tokens: read(USAGE_CACHE_READ_TOKENS),
        cache_write_tokens: read(USAGE_CACHE_WRITE_TOKENS),
    })
}

pub(crate) fn usage_info_from_result(usage: &serde_json::Value) -> Option<UsageInfo> {
    usage.is_object().then(|| UsageInfo {
        input_tokens: usage[USAGE_INPUT_TOKENS].as_u64().unwrap_or(0),
        output_tokens: usage[USAGE_OUTPUT_TOKENS].as_u64().unwrap_or(0),
        cache_read_tokens: usage[USAGE_CACHE_READ_TOKENS]
            .as_u64()
            .or_else(|| usage[USAGE_CACHE_READ_TOKENS_LEGACY].as_u64()),
        cache_write_tokens: usage[USAGE_CACHE_WRITE_TOKENS]
            .as_u64()
            .or_else(|| usage[USAGE_CACHE_WRITE_TOKENS_LEGACY].as_u64()),
    })
}

pub(crate) fn compute_turn_usage_from_result(
    parsed: &serde_json::Value,
    flat: Option<&UsageInfo>,
    snapshot: &mut TurnUsage,
) -> Option<TurnUsage> {
    match flat {
        Some(u) => {
            let delta = turn_usage_from_info(u);
            snapshot.input_tokens = snapshot.input_tokens.saturating_add(delta.input_tokens);
            snapshot.output_tokens = snapshot.output_tokens.saturating_add(delta.output_tokens);
            snapshot.cache_read_tokens = snapshot
                .cache_read_tokens
                .saturating_add(delta.cache_read_tokens);
            snapshot.cache_write_tokens = snapshot
                .cache_write_tokens
                .saturating_add(delta.cache_write_tokens);
            Some(delta)
        }
        None => {
            let cumulative = extract_cumulative_usage(parsed)?;
            let delta = turn_usage_delta(&cumulative, snapshot);
            *snapshot = cumulative;
            Some(delta)
        }
    }
}

fn turn_usage_delta(current: &TurnUsage, previous: &TurnUsage) -> TurnUsage {
    TurnUsage {
        input_tokens: current.input_tokens.saturating_sub(previous.input_tokens),
        output_tokens: current.output_tokens.saturating_sub(previous.output_tokens),
        cache_read_tokens: current
            .cache_read_tokens
            .saturating_sub(previous.cache_read_tokens),
        cache_write_tokens: current
            .cache_write_tokens
            .saturating_sub(previous.cache_write_tokens),
    }
}

fn turn_usage_from_info(usage: &UsageInfo) -> TurnUsage {
    TurnUsage {
        input_tokens: usage.input_tokens,
        output_tokens: usage.output_tokens,
        cache_read_tokens: usage.cache_read_tokens.unwrap_or(0),
        cache_write_tokens: usage.cache_write_tokens.unwrap_or(0),
    }
}

pub(crate) fn extract_cumulative_usage(parsed: &serde_json::Value) -> Option<TurnUsage> {
    let model_usage = parsed["modelUsage"]
        .as_object()
        .filter(|usage| !usage.is_empty())?;
    let mut total = TurnUsage::default();
    let mut any_field = false;
    for stats in model_usage.values() {
        for (key, target) in [
            ("inputTokens", &mut total.input_tokens),
            ("outputTokens", &mut total.output_tokens),
            ("cacheReadInputTokens", &mut total.cache_read_tokens),
            ("cacheCreationInputTokens", &mut total.cache_write_tokens),
        ] {
            if let Some(n) = model_usage_count(&stats[key]) {
                *target = target.saturating_add(n);
                any_field = true;
            }
        }
    }
    if any_field {
        Some(total)
    } else {
        None
    }
}

pub(crate) fn dominant_model_by_output_tokens(
    model_usage: Option<&serde_json::Map<String, serde_json::Value>>,
) -> Option<String> {
    model_usage.and_then(|mu| {
        mu.iter()
            .max_by_key(|(_, stats)| model_usage_count(&stats["outputTokens"]).unwrap_or(0))
            .map(|(k, _)| k.clone())
    })
}

fn model_usage_count(value: &serde_json::Value) -> Option<u64> {
    value.as_u64().or_else(|| {
        value
            .as_f64()
            .filter(|n| n.is_finite() && *n >= 0.0)
            .map(|n| n.round() as u64)
    })
}

#[cfg(test)]
mod tests;
