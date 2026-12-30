use serde_json::{json, Value};
use speedwave_harness_protocol::{ControlError, ControlQuery, ControlResult};
use std::collections::HashMap;
use std::time::{Duration, Instant};

pub(crate) const MSG_TYPE_CONTROL_REQUEST: &str = "control_request";
const MSG_TYPE_CONTROL_RESPONSE: &str = "control_response";

const SUBTYPE_INITIALIZE: &str = "initialize";
const SUBTYPE_GET_USAGE: &str = "get_usage";
const SUBTYPE_GET_CONTEXT_USAGE: &str = "get_context_usage";
const SUBTYPE_SET_MODEL: &str = "set_model";
const SUBTYPE_APPLY_FLAG_SETTINGS: &str = "apply_flag_settings";
const SUBTYPE_GENERATE_SESSION_TITLE: &str = "generate_session_title";

/// How long the adapter waits for the answer to each control operation.
#[derive(Debug, Clone, Copy)]
pub struct Timeouts {
    /// Session and account information.
    pub initialize: Duration,
    /// Plan usage.
    pub usage: Duration,
    /// Context usage.
    pub context_usage: Duration,
    /// Model switch.
    pub set_model: Duration,
    /// Effort change.
    pub apply_effort: Duration,
    /// Title generation.
    pub generate_title: Duration,
}

#[derive(Clone, Copy)]
pub(crate) enum Request<'a> {
    Query(ControlQuery),
    SetModel(&'a str),
    ApplyEffort(&'a str),
    GenerateTitle(&'a str),
}

struct Waiting {
    subtype: &'static str,
    timeout: Duration,
    deadline: Instant,
}

pub(crate) enum Routed {
    Reply {
        request_id: String,
        result: ControlResult,
    },
    Unmatched,
    Malformed,
}

#[derive(Default)]
pub(crate) struct PendingControls {
    by_id: HashMap<String, Waiting>,
    closed: bool,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            initialize: Duration::from_secs(15),
            usage: Duration::from_secs(10),
            context_usage: Duration::from_secs(5),
            set_model: Duration::from_secs(20),
            apply_effort: Duration::from_secs(10),
            generate_title: Duration::from_secs(30),
        }
    }
}

impl Request<'_> {
    fn subtype(&self) -> &'static str {
        match self {
            Self::Query(ControlQuery::Initialize) => SUBTYPE_INITIALIZE,
            Self::Query(ControlQuery::Usage) => SUBTYPE_GET_USAGE,
            Self::Query(ControlQuery::ContextUsage) => SUBTYPE_GET_CONTEXT_USAGE,
            Self::SetModel(_) => SUBTYPE_SET_MODEL,
            Self::ApplyEffort(_) => SUBTYPE_APPLY_FLAG_SETTINGS,
            Self::GenerateTitle(_) => SUBTYPE_GENERATE_SESSION_TITLE,
        }
    }

    fn timeout(&self, timeouts: &Timeouts) -> Duration {
        match self {
            Self::Query(ControlQuery::Initialize) => timeouts.initialize,
            Self::Query(ControlQuery::Usage) => timeouts.usage,
            Self::Query(ControlQuery::ContextUsage) => timeouts.context_usage,
            Self::SetModel(_) => timeouts.set_model,
            Self::ApplyEffort(_) => timeouts.apply_effort,
            Self::GenerateTitle(_) => timeouts.generate_title,
        }
    }

    pub(crate) fn payload(&self, request_id: &str) -> Value {
        json!({
            "type": MSG_TYPE_CONTROL_REQUEST,
            "request_id": request_id,
            "request": self.body(),
        })
    }

    fn body(&self) -> Value {
        match self {
            Self::Query(ControlQuery::Initialize) => json!({ "subtype": SUBTYPE_INITIALIZE }),
            Self::Query(ControlQuery::Usage) => json!({
                "subtype": SUBTYPE_GET_USAGE,
                "skip_behaviors": true,
            }),
            Self::Query(ControlQuery::ContextUsage) => json!({
                "subtype": SUBTYPE_GET_CONTEXT_USAGE,
                "detail": "summary",
            }),
            Self::SetModel(model) => json!({ "subtype": SUBTYPE_SET_MODEL, "model": model }),
            Self::ApplyEffort(level) => json!({
                "subtype": SUBTYPE_APPLY_FLAG_SETTINGS,
                "settings": { "effortLevel": level },
            }),
            Self::GenerateTitle(description) => json!({
                "subtype": SUBTYPE_GENERATE_SESSION_TITLE,
                "description": description,
                "persist": true,
            }),
        }
    }
}

impl PendingControls {
    pub(crate) fn register(
        &mut self,
        request_id: &str,
        request: &Request<'_>,
        timeouts: &Timeouts,
        now: Instant,
    ) -> Result<(), ControlError> {
        if self.closed {
            return Err(ControlError::SessionEnded);
        }
        if self.by_id.contains_key(request_id) {
            return Err(ControlError::Write {
                message: "request id already waits for an answer".to_string(),
            });
        }
        let timeout = request.timeout(timeouts);
        self.by_id.insert(
            request_id.to_string(),
            Waiting {
                subtype: request.subtype(),
                timeout,
                deadline: now + timeout,
            },
        );
        Ok(())
    }

    pub(crate) fn forget(&mut self, request_id: &str) {
        self.by_id.remove(request_id);
    }

    pub(crate) fn route(&mut self, parsed: &Value) -> Routed {
        let response = &parsed["response"];
        match response["request_id"].as_str() {
            Some(request_id) => self.route_response(request_id, response),
            None => {
                log::debug!("dropped a control_response without a request id");
                Routed::Malformed
            }
        }
    }

    fn route_response(&mut self, request_id: &str, response: &Value) -> Routed {
        match self.by_id.remove(request_id) {
            Some(_) => Routed::Reply {
                request_id: request_id.to_string(),
                result: response_result(response),
            },
            None => {
                log::debug!("dropped a control_response for an unknown request id");
                Routed::Unmatched
            }
        }
    }

    pub(crate) fn next_deadline(&self) -> Option<Instant> {
        self.by_id.values().map(|w| w.deadline).min()
    }

    pub(crate) fn expire(&mut self, now: Instant) -> Vec<(String, ControlError)> {
        let due: Vec<String> = self
            .by_id
            .iter()
            .filter(|(_, w)| w.deadline <= now)
            .map(|(id, _)| id.clone())
            .collect();
        due.into_iter()
            .filter_map(|id| {
                let waiting = self.by_id.remove(&id)?;
                let error = ControlError::Timeout {
                    subtype: waiting.subtype.to_string(),
                    timeout_ms: u64::try_from(waiting.timeout.as_millis()).unwrap_or(u64::MAX),
                };
                Some((id, error))
            })
            .collect()
    }

    pub(crate) fn close(&mut self) -> Vec<(String, ControlError)> {
        self.closed = true;
        self.by_id
            .drain()
            .map(|(id, _)| (id, ControlError::SessionEnded))
            .collect()
    }

    pub(crate) fn reopen(&mut self) {
        self.closed = false;
    }
}

pub(crate) fn is_control_response(parsed: &Value) -> bool {
    parsed["type"].as_str() == Some(MSG_TYPE_CONTROL_RESPONSE)
}

fn response_result(response: &Value) -> ControlResult {
    match response["subtype"].as_str() {
        Some("success") => ControlResult::Success {
            value: response["response"].clone(),
        },
        Some("error") => failure(ControlError::Rejected {
            message: response["error"]
                .as_str()
                .unwrap_or("no error text")
                .to_string(),
        }),
        other => failure(ControlError::Rejected {
            message: format!(
                "unknown control_response subtype {}",
                other.unwrap_or("<none>")
            ),
        }),
    }
}

pub(crate) fn failure(error: ControlError) -> ControlResult {
    ControlResult::Failure { error }
}

#[cfg(test)]
mod tests;
