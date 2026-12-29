use crate::tool_input::{normalize_tool_input, tool_kind};
use serde_json::Value;
use speedwave_harness_protocol::{
    AdapterMessage, Question, QuestionOption, MAX_OPTIONS, MAX_QUESTIONS,
};

pub(crate) const ASK_USER_TOOL_NAME: &str = "AskUserQuestion";

const SAFETY_CHECK: &str = "safetyCheck";

/// A `control_request` line: Claude Code asks the host to decide on a tool call.
#[derive(Debug, Clone)]
pub(crate) struct ControlRequest {
    /// Id the answer carries.
    pub request_id: String,
    /// Tool the request is about.
    pub tool_name: String,
    /// Input of the tool call.
    pub input: Value,
    /// Tool call id.
    pub tool_use_id: String,
    /// Reason of Claude Code's safety check, when it holds the call.
    pub safety_check: Option<String>,
}

/// Reads a `control_request` line, `None` for any other line or a request without its ids.
pub(crate) fn try_parse_control_request(parsed: &Value) -> Option<ControlRequest> {
    if parsed["type"].as_str() != Some("control_request") {
        return None;
    }
    let request_id = parsed["request_id"].as_str()?.to_string();
    let request = &parsed["request"];
    let tool_name = request["tool_name"].as_str()?.to_string();
    let input = request["input"].clone();
    let tool_use_id = request["tool_use_id"].as_str()?.to_string();
    let held_by_safety_check = request["decision_reason_type"].as_str() == Some(SAFETY_CHECK)
        || request["classifier_approvable"].is_boolean();
    let safety_check = held_by_safety_check.then(|| {
        request["decision_reason"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    });
    Some(ControlRequest {
        request_id,
        tool_name,
        input,
        tool_use_id,
        safety_check,
    })
}

/// The protocol message for a control request: the question event for `AskUserQuestion`, a permission request for every other tool.
/// `None` when an `AskUserQuestion` has no usable question.
pub(crate) fn control_request_message(request: &ControlRequest) -> Option<AdapterMessage> {
    if request.tool_name == ASK_USER_TOOL_NAME {
        ask_user_message(request)
    } else {
        Some(permission_request_message(request))
    }
}

/// The questions of an `AskUserQuestion` request, at most `MAX_QUESTIONS`, each with at most `MAX_OPTIONS` options.
pub(crate) fn parse_ask_user_questions(request: &ControlRequest) -> Vec<Question> {
    let parsed = &request.input;

    let raw_questions: Vec<Value> = if let Some(arr) = parsed["questions"].as_array() {
        arr.clone()
    } else {
        vec![parsed.clone()]
    };

    let total = raw_questions.len();
    let bounded = if total > MAX_QUESTIONS {
        log::warn!("received {total} AskUserQuestion questions, truncating to {MAX_QUESTIONS}");
        &raw_questions[..MAX_QUESTIONS]
    } else {
        &raw_questions[..]
    };

    bounded.iter().filter_map(parse_ask_user_question).collect()
}

fn ask_user_message(request: &ControlRequest) -> Option<AdapterMessage> {
    let questions = parse_ask_user_questions(request);
    if questions.is_empty() {
        log::warn!("AskUserQuestion control_request had no usable questions");
        return None;
    }
    Some(AdapterMessage::AskUserQuestion {
        tool_id: request.tool_use_id.clone(),
        questions,
        current_index: 0,
    })
}

fn permission_request_message(request: &ControlRequest) -> AdapterMessage {
    AdapterMessage::PermissionRequest {
        request_id: request.request_id.clone(),
        tool_id: request.tool_use_id.clone(),
        kind: tool_kind(&request.tool_name),
        input: normalize_tool_input(&request.tool_name, &request.input.to_string()),
        tool_name: request.tool_name.clone(),
        held_reason: request.safety_check.clone(),
    }
}

fn parse_ask_user_question(v: &Value) -> Option<Question> {
    let question = v["question"].as_str().unwrap_or("").to_string();
    let header = v["header"].as_str().unwrap_or("").to_string();
    let multi_select = v["multiSelect"].as_bool().unwrap_or(false);
    let options: Vec<QuestionOption> = v["options"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|opt| {
                    let label = opt["label"].as_str()?.to_string();
                    let value = opt["value"].as_str().unwrap_or(&label).to_string();
                    Some(QuestionOption { label, value })
                })
                .take(MAX_OPTIONS)
                .collect()
        })
        .unwrap_or_default();
    if question.trim().is_empty() {
        log::warn!(
            "dropping AskUserQuestion entry with empty question text \
             (header_present={}, options={})",
            !header.is_empty(),
            options.len()
        );
        return None;
    }
    Some(Question {
        question,
        header,
        options,
        multi_select,
    })
}

#[cfg(test)]
mod tests;
