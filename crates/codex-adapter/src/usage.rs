use serde_json::Value;
use speedwave_harness_protocol::{TurnUsage, UsageInfo};

#[derive(Debug, Default)]
pub(crate) struct TurnTokens {
    baseline: Option<TurnUsage>,
    total: Option<TurnUsage>,
    last: Option<TurnUsage>,
    window: Option<u64>,
}

impl TurnTokens {
    pub(crate) fn record(&mut self, token_usage: &Value) {
        let total = breakdown(&token_usage["total"]);
        let last = breakdown(&token_usage["last"]);
        if self.baseline.is_none() {
            self.baseline = Some(minus(total, last));
        }
        self.total = Some(total);
        self.last = Some(last);
        self.window = token_usage["modelContextWindow"].as_u64();
    }

    pub(crate) fn usage_info(&self) -> Option<UsageInfo> {
        self.last.map(|last| UsageInfo {
            input_tokens: last.input_tokens,
            output_tokens: last.output_tokens,
            cache_read_tokens: Some(last.cache_read_tokens),
            cache_write_tokens: Some(last.cache_write_tokens),
        })
    }

    pub(crate) fn turn_usage(&self) -> Option<TurnUsage> {
        Some(minus(self.total?, self.baseline?))
    }

    pub(crate) fn context_usage(&self) -> Option<TurnUsage> {
        self.last
    }

    pub(crate) fn window(&self) -> Option<u64> {
        self.window
    }
}

fn breakdown(value: &Value) -> TurnUsage {
    let read = |key: &str| value[key].as_u64().unwrap_or(0);
    let cached = read("cachedInputTokens");
    TurnUsage {
        input_tokens: read("inputTokens").saturating_sub(cached),
        output_tokens: read("outputTokens"),
        cache_read_tokens: cached,
        cache_write_tokens: read("cacheWriteInputTokens"),
    }
}

fn minus(a: TurnUsage, b: TurnUsage) -> TurnUsage {
    TurnUsage {
        input_tokens: a.input_tokens.saturating_sub(b.input_tokens),
        output_tokens: a.output_tokens.saturating_sub(b.output_tokens),
        cache_read_tokens: a.cache_read_tokens.saturating_sub(b.cache_read_tokens),
        cache_write_tokens: a.cache_write_tokens.saturating_sub(b.cache_write_tokens),
    }
}

#[cfg(test)]
mod tests;
