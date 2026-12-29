use serde::{Deserialize, Serialize};
use speedwave_runtime::api::harness_session::ControlError;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct RateWindow {
    #[serde(default)]
    pub(crate) utilization: Option<f64>,
    #[serde(default)]
    pub(crate) resets_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct ModelScopedWindow {
    pub(crate) display_name: String,
    #[serde(default)]
    pub(crate) utilization: Option<f64>,
    #[serde(default)]
    pub(crate) resets_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct ExtraUsage {
    pub(crate) is_enabled: bool,
    #[serde(default)]
    pub(crate) monthly_limit: Option<f64>,
    #[serde(default)]
    pub(crate) used_credits: Option<f64>,
    #[serde(default)]
    pub(crate) utilization: Option<f64>,
    #[serde(default)]
    pub(crate) currency: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct RateLimits {
    #[serde(default)]
    pub(crate) five_hour: Option<RateWindow>,
    #[serde(default)]
    pub(crate) seven_day: Option<RateWindow>,
    #[serde(default)]
    pub(crate) seven_day_opus: Option<RateWindow>,
    #[serde(default)]
    pub(crate) seven_day_sonnet: Option<RateWindow>,
    #[serde(default)]
    pub(crate) model_scoped: Vec<ModelScopedWindow>,
    #[serde(default)]
    pub(crate) extra_usage: Option<ExtraUsage>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct PlanUsage {
    #[serde(default)]
    pub(crate) subscription_type: Option<String>,
    pub(crate) rate_limits_available: bool,
    #[serde(default)]
    pub(crate) rate_limits: Option<RateLimits>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ContextKind {
    Used,
    Free,
    Buffer,
    Deferred,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct ContextCategory {
    pub(crate) name: String,
    pub(crate) tokens: u64,
    #[serde(default, rename(deserialize = "isDeferred"), skip_serializing)]
    pub(crate) is_deferred: bool,
    #[serde(default, skip_serializing)]
    pub(crate) kind: Option<ContextKind>,
}

impl ContextCategory {
    fn is_drawn(&self) -> bool {
        self.tokens > 0
            && match self.kind {
                Some(kind) => kind == ContextKind::Used,
                None => self.name != FREE_SPACE_CATEGORY && !self.is_deferred,
            }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct ContextUsage {
    pub(crate) model: String,
    #[serde(rename(deserialize = "totalTokens"))]
    pub(crate) total_tokens: u64,
    #[serde(rename(deserialize = "maxTokens"))]
    pub(crate) max_tokens: u64,
    pub(crate) percentage: f64,
    #[serde(default)]
    pub(crate) categories: Vec<ContextCategory>,
}

const FREE_SPACE_CATEGORY: &str = "Free space";

impl ContextUsage {
    pub(crate) fn drawn_categories_only(mut self) -> Self {
        self.categories.retain(ContextCategory::is_drawn);
        self
    }
}

fn parse_payload<T: serde::de::DeserializeOwned>(
    subtype: &'static str,
    value: &serde_json::Value,
) -> Result<T, ControlError> {
    T::deserialize(value).map_err(|e| ControlError::Malformed(format!("{subtype}: {e}")))
}

pub(crate) fn parse_plan_usage(value: &serde_json::Value) -> Result<PlanUsage, ControlError> {
    parse_payload("get_usage", value)
}

pub(crate) fn parse_context_usage(value: &serde_json::Value) -> Result<ContextUsage, ControlError> {
    parse_payload("get_context_usage", value)
}

#[cfg(test)]
pub(crate) mod test_support {
    const FIXTURE: &str = include_str!("../tests/fixtures/cc-control-responses.sanitized.json");

    #[expect(
        clippy::expect_used,
        reason = "test support: an unreadable fixture is a broken test setup"
    )]
    pub(crate) fn fixture() -> &'static serde_json::Value {
        static PARSED: std::sync::OnceLock<serde_json::Value> = std::sync::OnceLock::new();
        PARSED.get_or_init(|| serde_json::from_str(FIXTURE).expect("fixture is valid JSON"))
    }
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test assertions may unwrap/expect freely"
)]
mod tests {
    use super::test_support::fixture;
    use super::*;

    fn usage_payload() -> serde_json::Value {
        serde_json::json!({
            "subscription_type": "team",
            "rate_limits_available": true,
            "rate_limits": {
                "five_hour": { "utilization": 5, "resets_at": "2026-01-01T11:00:00+00:00", "locked_reason": null },
                "seven_day": { "utilization": 54, "resets_at": "2026-01-04T03:00:00+00:00" },
                "seven_day_opus": null,
                "seven_day_sonnet": null,
                "extra_usage": { "is_enabled": false, "utilization": null, "user_disabled": true },
                "model_scoped": [
                    { "display_name": "Fable", "utilization": 0, "resets_at": "2026-01-04T03:00:00+00:00" }
                ],
                "limits": [{ "kind": "session", "percent": 5 }],
                "spend": { "percent": 0 },
                "weekly_scoped_shares": [{ "limit_index": 2 }]
            }
        })
    }

    #[test]
    fn usage_payload_parses_the_typed_windows() {
        let usage = parse_plan_usage(&usage_payload()).unwrap();

        assert_eq!(usage.subscription_type.as_deref(), Some("team"));
        assert!(usage.rate_limits_available);
        let limits = usage.rate_limits.expect("rate limits");
        assert_eq!(limits.five_hour.expect("five_hour").utilization, Some(5.0));
        assert_eq!(limits.seven_day.unwrap().utilization, Some(54.0));
        assert_eq!(limits.seven_day_opus, None);
        assert_eq!(limits.seven_day_sonnet, None);
        assert_eq!(limits.model_scoped.len(), 1);
        assert_eq!(limits.model_scoped[0].display_name, "Fable");
        assert!(!limits.extra_usage.expect("extra_usage").is_enabled);
    }

    #[test]
    fn usage_ignores_undeclared_keys() {
        let wire = serde_json::to_value(parse_plan_usage(&usage_payload()).unwrap()).unwrap();
        let mut top: Vec<&str> = wire
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        top.sort_unstable();
        assert_eq!(
            top,
            vec!["rate_limits", "rate_limits_available", "subscription_type"]
        );
        let mut windows: Vec<&str> = wire["rate_limits"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        windows.sort_unstable();
        assert_eq!(
            windows,
            vec![
                "extra_usage",
                "five_hour",
                "model_scoped",
                "seven_day",
                "seven_day_opus",
                "seven_day_sonnet"
            ]
        );
    }

    #[test]
    fn usage_with_null_rate_limits_parses_as_unavailable() {
        let usage = parse_plan_usage(&serde_json::json!({
            "subscription_type": null,
            "rate_limits_available": false,
            "rate_limits": null,
            "session": { "total_cost_usd": 0.0 },
            "brand_new_key": [1, 2, 3]
        }))
        .unwrap();
        assert_eq!(usage.subscription_type, None);
        assert!(!usage.rate_limits_available);
        assert_eq!(usage.rate_limits, None);
    }

    #[test]
    fn usage_window_tolerates_null_fields_and_extra_keys() {
        let usage = parse_plan_usage(&serde_json::json!({
            "subscription_type": "pro",
            "rate_limits_available": true,
            "rate_limits": {
                "five_hour": { "utilization": null, "resets_at": null, "locked_reason": "x" },
                "model_scoped": [{ "display_name": "Opus", "utilization": 3.5, "resets_at": null, "id": 9 }],
                "zebra_crossing": { "utilization": 1 }
            }
        }))
        .unwrap();
        let limits = usage.rate_limits.unwrap();
        assert_eq!(
            limits.five_hour,
            Some(RateWindow {
                utilization: None,
                resets_at: None
            })
        );
        assert_eq!(limits.seven_day, None);
        assert_eq!(limits.model_scoped[0].utilization, Some(3.5));
        assert_eq!(limits.extra_usage, None);
    }

    #[test]
    fn usage_with_a_wrong_typed_field_is_not_understood() {
        let err = parse_plan_usage(&serde_json::json!({
            "rate_limits_available": true,
            "rate_limits": { "five_hour": { "utilization": "15%" } }
        }))
        .expect_err("string utilization");
        assert!(matches!(err, ControlError::Malformed(_)));
        assert!(parse_plan_usage(&serde_json::json!({ "rate_limits": null })).is_err());
    }

    #[test]
    fn context_usage_for_display_keeps_only_the_categories_claude_code_marks_used() {
        let raw =
            parse_context_usage(&fixture()["run_A"]["get_context_usage/claude-opus-5"]).unwrap();
        let kinds: Vec<(&str, Option<ContextKind>)> = raw
            .categories
            .iter()
            .map(|c| (c.name.as_str(), c.kind))
            .collect();
        assert_eq!(
            kinds[kinds.len() - 2..],
            [
                ("Autocompact buffer", Some(ContextKind::Buffer)),
                ("Free space", Some(ContextKind::Free)),
            ]
        );
        let total = raw.total_tokens;

        let shown = raw.drawn_categories_only();

        let names: Vec<&str> = shown.categories.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "System prompt",
                "System tools",
                "Custom agents",
                "Memory files",
                "Skills"
            ]
        );
        assert!(shown
            .categories
            .iter()
            .all(|c| c.kind == Some(ContextKind::Used)));
        assert_eq!(shown.total_tokens, total);
        assert_eq!(shown.max_tokens, 1_000_000);
    }

    #[test]
    fn a_response_without_kind_drops_free_space_and_deferred_rows() {
        let usage = parse_context_usage(&serde_json::json!({
            "model": "m", "totalTokens": 50, "maxTokens": 100, "percentage": 50,
            "categories": [
                { "name": "System prompt", "tokens": 10 },
                { "name": "MCP tools (deferred)", "tokens": 900, "isDeferred": true },
                { "name": "Autocompact buffer", "tokens": 30 },
                { "name": "Free space", "tokens": 50 }
            ]
        }))
        .unwrap();

        let shown = usage.drawn_categories_only();

        let names: Vec<&str> = shown.categories.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["System prompt", "Autocompact buffer"]);
    }

    #[test]
    fn kind_decides_over_the_name_and_the_deferred_flag() {
        let usage = parse_context_usage(&serde_json::json!({
            "model": "m", "totalTokens": 50, "maxTokens": 100, "percentage": 50,
            "categories": [
                { "name": "Free space", "tokens": 5, "kind": "used" },
                { "name": "Messages", "tokens": 7, "kind": "used", "isDeferred": true },
                { "name": "System tools", "tokens": 9, "kind": "deferred" },
                { "name": "Reserve", "tokens": 11, "kind": "buffer" },
                { "name": "Room", "tokens": 13, "kind": "free" }
            ]
        }))
        .unwrap();

        let shown = usage.drawn_categories_only();

        let names: Vec<&str> = shown.categories.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["Free space", "Messages"]);
    }

    #[test]
    fn an_unknown_kind_is_not_drawn_and_does_not_break_the_response() {
        let usage = parse_context_usage(&serde_json::json!({
            "model": "m", "totalTokens": 5, "maxTokens": 100, "percentage": 5,
            "categories": [
                { "name": "System prompt", "tokens": 5, "kind": "used" },
                { "name": "Something new", "tokens": 3, "kind": "reserved" }
            ]
        }))
        .expect("an unknown kind must not fail the parse");

        assert_eq!(usage.categories[1].kind, Some(ContextKind::Unknown));
        let shown = usage.drawn_categories_only();
        assert_eq!(shown.categories.len(), 1);
        assert_eq!(shown.categories[0].name, "System prompt");
    }

    #[test]
    fn a_category_without_tokens_is_not_drawn_with_or_without_a_kind() {
        let usage = parse_context_usage(&serde_json::json!({
            "model": "m", "totalTokens": 5, "maxTokens": 100, "percentage": 5,
            "categories": [
                { "name": "Messages", "tokens": 0, "kind": "used" },
                { "name": "Skills", "tokens": 0 },
                { "name": "System prompt", "tokens": 5, "kind": "used" }
            ]
        }))
        .unwrap();

        let shown = usage.drawn_categories_only();

        let names: Vec<&str> = shown.categories.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["System prompt"]);
    }

    #[test]
    fn context_usage_reads_the_deferred_flag_of_a_category() {
        let usage = parse_context_usage(&serde_json::json!({
            "model": "m", "totalTokens": 10, "maxTokens": 100, "percentage": 10,
            "categories": [
                { "name": "System tools", "tokens": 10, "color": "inactive" },
                { "name": "MCP tools (deferred)", "tokens": 900, "color": "inactive", "isDeferred": true }
            ]
        }))
        .unwrap();
        assert!(!usage.categories[0].is_deferred);
        assert!(usage.categories[1].is_deferred);
    }

    #[test]
    fn context_usage_with_only_drawn_categories_is_left_alone() {
        let usage = ContextUsage {
            model: "m".to_string(),
            total_tokens: 1,
            max_tokens: 2,
            percentage: 50.0,
            categories: vec![
                ContextCategory {
                    name: "Messages".to_string(),
                    tokens: 1,
                    is_deferred: false,
                    kind: None,
                },
                ContextCategory {
                    name: "Skills".to_string(),
                    tokens: 1,
                    is_deferred: false,
                    kind: Some(ContextKind::Used),
                },
            ],
        };
        assert_eq!(usage.clone().drawn_categories_only(), usage);
    }

    #[test]
    fn context_usage_tolerates_unknown_keys_and_rejects_a_missing_window() {
        let ok = parse_context_usage(&serde_json::json!({
            "model": "m", "totalTokens": 1, "maxTokens": 2, "percentage": 50,
            "gridRows": [], "apiUsage": null, "somethingNew": true
        }))
        .unwrap();
        assert!(ok.categories.is_empty());
        let err = parse_context_usage(&serde_json::json!({
            "model": "m", "totalTokens": 1, "percentage": 50
        }))
        .expect_err("maxTokens missing");
        assert!(matches!(err, ControlError::Malformed(_)));
    }

    #[test]
    fn usage_payloads_match_ts_mirrors() {
        use crate::ts_mirror::{rust_fields, ts_interface_fields};
        let ts = include_str!("../../src/src/app/models/claude-control.ts");
        let usage = parse_plan_usage(&usage_payload()).unwrap();
        let limits = usage.rate_limits.clone().unwrap();
        let context =
            parse_context_usage(&fixture()["run_A"]["get_context_usage/claude-opus-5"]).unwrap();

        assert_eq!(
            rust_fields(&usage),
            ts_interface_fields(ts, "ClaudePlanUsage")
        );
        assert_eq!(
            rust_fields(&limits),
            ts_interface_fields(ts, "ClaudeRateLimits")
        );
        assert_eq!(
            rust_fields(limits.five_hour.as_ref().unwrap()),
            ts_interface_fields(ts, "ClaudeRateWindow")
        );
        assert_eq!(
            rust_fields(&limits.model_scoped[0]),
            ts_interface_fields(ts, "ClaudeModelScopedWindow")
        );
        assert_eq!(
            rust_fields(limits.extra_usage.as_ref().unwrap()),
            ts_interface_fields(ts, "ClaudeExtraUsage")
        );
        assert_eq!(
            rust_fields(&context),
            ts_interface_fields(ts, "ClaudeContextUsage")
        );
        assert_eq!(
            rust_fields(&context.categories[0]),
            ts_interface_fields(ts, "ClaudeContextCategory")
        );
    }
}
