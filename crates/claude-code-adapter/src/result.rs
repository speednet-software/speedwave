use crate::parser::{LogEntry, StreamParser};
use crate::usage::{
    compute_turn_usage_from_result, dominant_model_by_output_tokens, usage_info_from_result,
};
use speedwave_harness_protocol::{AdapterMessage, TurnErrorKind};

impl StreamParser {
    pub(crate) fn parse_result(
        &mut self,
        parsed: &serde_json::Value,
    ) -> (Option<AdapterMessage>, Option<LogEntry>) {
        let assistant_uuid = self.pending_assistant_uuid.take();
        let response_ids = std::mem::take(&mut self.pending_response_ids);
        let turn_error_kind = self.pending_turn_error_kind.take();

        let is_error = parsed["is_error"].as_bool().unwrap_or(false);

        if is_error {
            Self::error_result(parsed, turn_error_kind, response_ids)
        } else {
            self.turn_end_result(parsed, assistant_uuid, response_ids)
        }
    }

    fn error_result(
        parsed: &serde_json::Value,
        turn_error_kind: Option<TurnErrorKind>,
        response_ids: Vec<String>,
    ) -> (Option<AdapterMessage>, Option<LogEntry>) {
        let result_text = parsed["result"].as_str().unwrap_or("");
        let error_text = if result_text.trim().is_empty() {
            if let Some(message) = startup_failure_message(parsed) {
                log::warn!("result message reports a startup failure");
                message
            } else {
                log::warn!(
                    "result message has is_error=true but empty result text; \
                 returning placeholder error message"
                );
                log::debug!(
                    "empty-error result payload: subtype={:?} fields={:?}",
                    parsed["subtype"].as_str(),
                    parsed
                        .as_object()
                        .map(|o| o.keys().cloned().collect::<Vec<_>>())
                        .unwrap_or_default()
                );
                "The LLM returned an error without details. \
                 Check the provider server logs or try a different model."
                    .to_string()
            }
        } else {
            log::warn!(
                "turn ended with an API error ({} chars)",
                result_text.chars().count()
            );
            result_text.to_string()
        };
        let log_message = format!(
            "error: {} chars, kind={turn_error_kind:?}",
            error_text.chars().count()
        );
        (
            Some(AdapterMessage::Error {
                content: error_text,
                turn_ended: true,
                kind: turn_error_kind,
                response_ids,
            }),
            Some(LogEntry {
                prefix: "RESULT",
                message: log_message,
            }),
        )
    }

    fn turn_end_result(
        &mut self,
        parsed: &serde_json::Value,
        assistant_uuid: Option<String>,
        response_ids: Vec<String>,
    ) -> (Option<AdapterMessage>, Option<LogEntry>) {
        let session_id = parsed["session_id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if session_id.is_none() {
            log::warn!("result message missing 'session_id'");
        }

        let total_cost = parsed["total_cost_usd"]
            .as_f64()
            .or_else(|| parsed["total_cost"].as_f64());

        let model_usage = parsed["modelUsage"].as_object();

        let model = self
            .model_tracker
            .resolve()
            .map(str::to_string)
            .or_else(|| dominant_model_by_output_tokens(model_usage));
        if self.model_tracker.resolve().is_none() {
            if let Some(m) = model.as_deref() {
                self.model_tracker.observe_assistant(m);
            }
        }

        let context_window_size = model
            .as_deref()
            .and_then(|m| model_usage.and_then(|mu| mu.get(m)))
            .and_then(|stats| stats["contextWindow"].as_u64());

        let usage = usage_info_from_result(&parsed["usage"]);

        let turn_usage = compute_turn_usage_from_result(
            parsed,
            usage.as_ref(),
            &mut self.previous_session_usage,
        );

        let turn_cost = match (total_cost, self.previous_session_cost) {
            (Some(current), Some(prev)) if current >= prev => Some(current - prev),
            (Some(current), None) => Some(current),
            _ => None,
        };
        if let Some(t) = total_cost {
            self.previous_session_cost = Some(t);
        }

        let result_text = parsed["result"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(String::from);

        let log_entry = Some(LogEntry {
            prefix: "RESULT",
            message: "turn complete".to_string(),
        });

        (
            Some(AdapterMessage::TurnEnd {
                session_id,
                total_cost,
                usage,
                result_text,
                context_window_size,
                assistant_uuid,
                turn_usage,
                turn_cost,
                model,
                context_usage: self.last_context_usage,
                response_ids,
            }),
            log_entry,
        )
    }

    pub(crate) fn parse_rate_limit_event(
        parsed: &serde_json::Value,
    ) -> (Option<AdapterMessage>, Option<LogEntry>) {
        let info = &parsed["rate_limit_info"];
        let status = info["status"].as_str().unwrap_or("unknown").to_string();
        let rate_limit_type = info["rateLimitType"].as_str().map(str::to_string);
        let utilization_percent = info["utilization"]
            .as_f64()
            .and_then(utilization_fraction_to_percent);
        let resets_at = info["resetsAt"]
            .as_u64()
            .or_else(|| info["resets_at"].as_u64());
        let overage_status = info["overageStatus"].as_str().map(str::to_string);
        let is_using_overage = info["isUsingOverage"].as_bool();

        let log_entry = Some(LogEntry {
            prefix: "RATE_LIMIT",
            message: format!(
                "status={status} type={} utilization={} resets_at={} overage={}",
                rate_limit_type.as_deref().unwrap_or("none"),
                utilization_percent.map_or("none".to_string(), |v| format!("{v:.0}%")),
                resets_at.map_or("none".to_string(), |v| v.to_string()),
                overage_status.as_deref().unwrap_or("none"),
            ),
        });

        (
            Some(AdapterMessage::RateLimit {
                status,
                rate_limit_type,
                utilization_percent,
                resets_at,
                overage_status,
                is_using_overage,
            }),
            log_entry,
        )
    }
}

fn startup_failure_message(parsed: &serde_json::Value) -> Option<String> {
    let reason = parsed["startup_failure_reason"].as_str()?;
    let details = parsed["errors"]
        .as_array()
        .map(|errors| {
            errors
                .iter()
                .filter_map(|e| e.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default();
    Some(if details.is_empty() {
        format!("Claude Code failed to start: {reason}")
    } else {
        format!("Claude Code failed to start ({reason}): {details}")
    })
}

fn utilization_fraction_to_percent(fraction: f64) -> Option<f64> {
    if (0.0..=1.0).contains(&fraction) {
        Some(fraction * 100.0)
    } else {
        log::debug!("ignored a rate_limit_event utilization outside the 0-1 fraction: {fraction}");
        None
    }
}

#[cfg(test)]
mod tests;
