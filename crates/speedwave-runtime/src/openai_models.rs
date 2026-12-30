use crate::usage::UsageRecord;

pub(crate) const CHATGPT_KIND: &str = "openai_chatgpt";
pub(crate) const API_KEY_KIND: &str = "openai_api_key";

const PRICING_URL: &str = "https://developers.openai.com/api/docs/pricing";
const PRICED_ON: &str = "2026-12-30";
const LONG_PROMPT_THRESHOLD: u64 = 272_000;

struct Rates {
    input: f64,
    cached_input: f64,
    output: f64,
}

struct OpenAiModel {
    id: &'static str,
    rates: Rates,
    long_prompt: Option<Rates>,
    source: &'static str,
    priced_on: &'static str,
}

const fn rates(input: f64, cached_input: f64, output: f64) -> Rates {
    Rates {
        input,
        cached_input,
        output,
    }
}

const fn single_rate(id: &'static str, rates: Rates) -> OpenAiModel {
    OpenAiModel {
        id,
        rates,
        long_prompt: None,
        source: PRICING_URL,
        priced_on: PRICED_ON,
    }
}

const fn tiered(id: &'static str, rates: Rates, long_prompt: Rates) -> OpenAiModel {
    OpenAiModel {
        id,
        rates,
        long_prompt: Some(long_prompt),
        source: PRICING_URL,
        priced_on: PRICED_ON,
    }
}

const MODELS: &[OpenAiModel] = &[
    tiered("gpt-5.5", rates(5.0, 0.5, 30.0), rates(10.0, 1.0, 45.0)),
    tiered("gpt-5.4", rates(2.5, 0.25, 15.0), rates(5.0, 0.5, 22.5)),
    single_rate("gpt-5.4-mini", rates(0.75, 0.075, 4.5)),
    single_rate("gpt-5.4-nano", rates(0.2, 0.02, 1.25)),
    single_rate("gpt-5.2", rates(1.75, 0.175, 14.0)),
    single_rate("gpt-5.1", rates(1.25, 0.125, 10.0)),
];

pub(crate) fn cost(record: &UsageRecord) -> Option<f64> {
    let model = MODELS
        .iter()
        .find(|m| Some(m.id) == record.model.as_deref())?;
    if record.cache_write.unwrap_or(0) > 0 {
        return None;
    }
    let prompt = record.prompt_tokens.unwrap_or(0);
    let cached = record.cache_read.unwrap_or(0);
    let applied = match &model.long_prompt {
        Some(long) if prompt.saturating_add(cached) > LONG_PROMPT_THRESHOLD => long,
        _ => &model.rates,
    };
    log::debug!(
        "priced {} from {} ({})",
        model.id,
        model.source,
        model.priced_on
    );
    Some(
        (prompt as f64 * applied.input
            + cached as f64 * applied.cached_input
            + record.completion_tokens.unwrap_or(0) as f64 * applied.output)
            / 1_000_000.0,
    )
}
