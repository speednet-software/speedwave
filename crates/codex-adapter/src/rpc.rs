use crate::mode::{Mode, APPROVAL_POLICY};
use serde_json::{json, Map, Value};

const CLIENT_NAME: &str = "speedwave-codex-adapter";
const TURNS_PAGE: u32 = 50;
const METHOD_NOT_FOUND: i64 = -32601;
const SILENCED_NOTIFICATIONS: &[&str] = &[
    "item/commandExecution/outputDelta",
    "item/fileChange/outputDelta",
    "item/fileChange/patchUpdated",
    "item/mcpToolCall/progress",
    "item/plan/delta",
    "turn/diff/updated",
    "thread/status/changed",
];

#[derive(Debug)]
pub(crate) enum Incoming {
    Response {
        id: u64,
        outcome: Result<Value, String>,
    },
    Request {
        id: Value,
        method: String,
        params: Value,
    },
    Notification {
        method: String,
        params: Value,
    },
}

pub(crate) struct OpenThread {
    pub(crate) cwd: String,
    pub(crate) model: Option<String>,
    pub(crate) resume: Option<String>,
    pub(crate) fork_through: Option<String>,
    pub(crate) mode: Mode,
    pub(crate) config: Option<Map<String, Value>>,
}

pub(crate) fn classify(value: Value) -> Option<Incoming> {
    let Value::Object(mut object) = value else {
        return None;
    };
    let method = match object.remove("method") {
        Some(Value::String(method)) => Some(method),
        Some(_) => return None,
        None => None,
    };
    let params = object.remove("params").unwrap_or(Value::Null);
    match (method, object.remove("id")) {
        (Some(method), Some(id)) => Some(Incoming::Request { id, method, params }),
        (Some(method), None) => Some(Incoming::Notification { method, params }),
        (None, Some(id)) => response_of(id.as_u64()?, &mut object),
        (None, None) => None,
    }
}

fn response_of(id: u64, object: &mut Map<String, Value>) -> Option<Incoming> {
    let outcome = match (object.remove("result"), object.remove("error")) {
        (_, Some(error)) => Err(error["message"].as_str().unwrap_or_default().to_string()),
        (Some(result), None) => Ok(result),
        (None, None) => return None,
    };
    Some(Incoming::Response { id, outcome })
}

pub(crate) fn request(id: u64, method: &str, params: Value) -> Value {
    json!({ "id": id, "method": method, "params": params })
}

pub(crate) fn initialized() -> Value {
    json!({ "method": "initialized" })
}

pub(crate) fn response(id: &Value, result: Value) -> Value {
    json!({ "id": id, "result": result })
}

pub(crate) fn unsupported(id: &Value) -> Value {
    json!({
        "id": id,
        "error": { "code": METHOD_NOT_FOUND, "message": "the Speedwave adapter does not handle this request" },
    })
}

pub(crate) fn rejection(id: &Value, message: &str) -> Value {
    json!({ "id": id, "error": { "code": -32000, "message": message } })
}

pub(crate) fn initialize_params() -> Value {
    json!({
        "clientInfo": {
            "name": CLIENT_NAME,
            "title": null,
            "version": env!("CARGO_PKG_VERSION"),
        },
        "capabilities": {
            "experimentalApi": false,
            "requestAttestation": false,
            "optOutNotificationMethods": SILENCED_NOTIFICATIONS,
        },
    })
}

pub(crate) fn open_method(open: &OpenThread) -> &'static str {
    match (&open.resume, &open.fork_through) {
        (Some(_), Some(_)) => "thread/fork",
        (Some(_), None) => "thread/resume",
        _ => "thread/start",
    }
}

pub(crate) fn open_params(open: &OpenThread) -> Value {
    let mut params = json!({
        "cwd": open.cwd,
        "approvalPolicy": APPROVAL_POLICY,
        "sandbox": open.mode.sandbox_mode(),
    });
    if let Some(model) = &open.model {
        params["model"] = json!(model);
    }
    if let Some(config) = &open.config {
        params["config"] = Value::Object(config.clone());
    }
    if let Some(thread_id) = &open.resume {
        params["threadId"] = json!(thread_id);
        params["excludeTurns"] = json!(true);
    }
    if let Some(turn_id) = &open.fork_through {
        params["lastTurnId"] = json!(turn_id);
    }
    params
}

pub(crate) struct Turn<'a> {
    pub(crate) thread_id: &'a str,
    pub(crate) text: &'a str,
    pub(crate) model: Option<&'a str>,
    pub(crate) effort: Option<&'a str>,
    pub(crate) mode: Mode,
}

pub(crate) fn turn_start_params(turn: &Turn<'_>) -> Value {
    let mut params = json!({
        "threadId": turn.thread_id,
        "input": [{ "type": "text", "text": turn.text, "text_elements": [] }],
        "approvalPolicy": APPROVAL_POLICY,
        "sandboxPolicy": turn.mode.sandbox_policy(),
    });
    if let Some(model) = turn.model {
        params["model"] = json!(model);
    }
    if let Some(effort) = turn.effort {
        params["effort"] = json!(effort);
    }
    params
}

pub(crate) fn skills_list_params(cwd: &str, refresh: bool) -> Value {
    json!({ "cwds": [cwd], "forceReload": refresh })
}

pub(crate) fn turns_list_params(thread_id: &str, cursor: Option<&str>) -> Value {
    let mut params = json!({
        "threadId": thread_id,
        "itemsView": "full",
        "sortDirection": "asc",
        "limit": TURNS_PAGE,
    });
    if let Some(cursor) = cursor {
        params["cursor"] = json!(cursor);
    }
    params
}

pub(crate) fn interrupt_params(thread_id: &str, turn_id: &str) -> Value {
    json!({ "threadId": thread_id, "turnId": turn_id })
}

#[cfg(test)]
mod tests;
