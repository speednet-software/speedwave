use crate::control::MSG_TYPE_CONTROL_REQUEST;
use crate::control_request::ControlRequest;
use serde_json::{json, Value};
use speedwave_harness_protocol::{PermissionDecision, Question, WireContentBlock};
use std::collections::HashSet;
use std::fmt;

const SUBTYPE_INTERRUPT: &str = "interrupt";

pub(crate) const MAX_ASK_USER_WIRE_BYTES: usize = 64 * 1024;

#[derive(Debug)]
pub(crate) struct AnswerError(String);

impl fmt::Display for AnswerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for AnswerError {}

fn refuse(message: impl Into<String>) -> AnswerError {
    AnswerError(message.into())
}

#[derive(Debug, Clone)]
pub(crate) struct PartialAnswers {
    request: ControlRequest,
    questions: Vec<Question>,
    answers: Vec<Option<String>>,
}

#[derive(Debug)]
pub(crate) enum Fill {
    Pending,
    Complete,
}

impl PartialAnswers {
    pub(crate) fn new(request: ControlRequest, questions: Vec<Question>) -> Self {
        let answers = vec![None; questions.len()];
        Self {
            request,
            questions,
            answers,
        }
    }

    pub(crate) fn fill(
        &mut self,
        question_index: usize,
        answer: &str,
    ) -> Result<Fill, AnswerError> {
        match self.fill_refusal(question_index) {
            Some(reason) => Err(refuse(reason)),
            None => {
                if let Some(slot) = self.answers.get_mut(question_index) {
                    *slot = Some(answer.to_string());
                }
                let complete = self.answers.iter().all(Option::is_some);
                Ok(if complete {
                    Fill::Complete
                } else {
                    Fill::Pending
                })
            }
        }
    }

    fn fill_refusal(&self, question_index: usize) -> Option<String> {
        let tool_use_id = &self.request.tool_use_id;
        if question_index >= self.questions.len() {
            Some(format!(
                "invalid question index {question_index} for tool_use_id: {tool_use_id}"
            ))
        } else {
            match self.answers.get(question_index) {
                None => Some(format!(
                    "answers/questions length mismatch for tool_use_id: {tool_use_id}"
                )),
                Some(Some(_)) => Some(format!(
                    "question {question_index} already answered for tool_use_id: {tool_use_id}"
                )),
                Some(None) => None,
            }
        }
    }

    pub(crate) fn clear(&mut self, question_index: usize) {
        if let Some(slot) = self.answers.get_mut(question_index) {
            *slot = None;
        }
    }

    pub(crate) fn response(&self) -> Result<Value, AnswerError> {
        let mut updated_input = self.request.input.clone();
        updated_input["answers"] = Value::Object(self.answers_map()?);
        let response = json!({
            "type": "control_response",
            "response": {
                "subtype": "success",
                "request_id": self.request.request_id,
                "response": {
                    "behavior": "allow",
                    "updatedInput": updated_input
                }
            }
        });
        let size = response.to_string().len();
        if size > MAX_ASK_USER_WIRE_BYTES {
            Err(refuse(format!(
                "AskUserQuestion response exceeds {MAX_ASK_USER_WIRE_BYTES} byte cap (got {size})"
            )))
        } else {
            Ok(response)
        }
    }

    fn answers_map(&self) -> Result<serde_json::Map<String, Value>, AnswerError> {
        let mut answers = serde_json::Map::with_capacity(self.questions.len());
        let mut seen_keys: HashSet<&str> = HashSet::new();
        self.questions
            .iter()
            .zip(self.answers.iter())
            .try_for_each(|(question, slot)| {
                let key = question.question.as_str();
                if seen_keys.insert(key) {
                    answers.insert(
                        key.to_string(),
                        Value::String(slot.as_deref().unwrap_or("").to_string()),
                    );
                    Ok(())
                } else {
                    log::warn!(
                        "AskUserQuestion request has duplicate question text, refusing to emit a lossy answers map"
                    );
                    Err(refuse(
                        "AskUserQuestion request contained duplicate question text, cannot build a complete answers map",
                    ))
                }
            })?;
        Ok(answers)
    }
}

pub(crate) fn permission_response(
    request: &ControlRequest,
    decision: &PermissionDecision,
) -> Value {
    let body = match decision {
        PermissionDecision::Allow => json!({
            "behavior": "allow",
            "updatedInput": request.input
        }),
        PermissionDecision::Deny { message } => json!({
            "behavior": "deny",
            "message": message,
        }),
    };
    json!({
        "type": "control_response",
        "response": {
            "subtype": "success",
            "request_id": request.request_id,
            "response": body
        }
    })
}

pub(crate) fn interrupt_request(request_id: &str) -> Value {
    json!({
        "type": MSG_TYPE_CONTROL_REQUEST,
        "request_id": request_id,
        "request": { "subtype": SUBTYPE_INTERRUPT },
    })
}

pub(crate) fn user_message(blocks: &[WireContentBlock]) -> Value {
    json!({
        "type": "user",
        "message": {
            "role": "user",
            "content": blocks,
        }
    })
}

#[cfg(test)]
mod tests;
