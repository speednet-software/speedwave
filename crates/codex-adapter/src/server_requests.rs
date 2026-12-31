use crate::cap::{capped, safe_id};
use crate::mode::Mode;
use crate::rpc::{rejection, response, unsupported};
use serde_json::{json, Map, Value};
use speedwave_harness_protocol::{
    AdapterMessage, Question, QuestionOption, MAX_OPTIONS, MAX_QUESTIONS,
};
use std::collections::HashMap;

const REFUSED_BY_ADAPTER: &str = "Speedwave cannot answer this request";
const NO_PENDING: &str = "no pending question for this tool call";

pub(crate) enum Outcome {
    Write(Value),
    Ask {
        message: Box<AdapterMessage>,
        tool_id: String,
        rejection: Value,
    },
}

#[derive(Default)]
pub(crate) struct ServerRequests {
    pending: HashMap<String, Pending>,
}

struct Pending {
    rpc_id: Value,
    question_ids: Vec<String>,
    answers: Vec<Option<String>>,
}

impl ServerRequests {
    pub(crate) fn handle(
        &mut self,
        id: Value,
        method: &str,
        params: &Value,
        mode: Mode,
    ) -> Outcome {
        match method {
            "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
                Outcome::Write(response(
                    &id,
                    json!({ "decision": verdict(mode, "accept", "decline") }),
                ))
            }
            "execCommandApproval" | "applyPatchApproval" => Outcome::Write(response(
                &id,
                json!({ "decision": if mode.permits() { json!("approved") } else { json!({ "denied": { "rejection": "read-only mode" } }) } }),
            )),
            "item/permissions/requestApproval" => Outcome::Write(response(
                &id,
                json!({
                    "permissions": if mode.permits() { params["permissions"].clone() } else { json!({}) },
                    "scope": "turn",
                }),
            )),
            "mcpServer/elicitation/request" => Outcome::Write(response(
                &id,
                json!({ "action": "decline", "content": null, "_meta": null }),
            )),
            "item/tool/call" => Outcome::Write(response(
                &id,
                json!({
                    "contentItems": [{ "type": "inputText", "text": REFUSED_BY_ADAPTER }],
                    "success": false,
                }),
            )),
            "item/tool/requestUserInput" => self.ask(id, params),
            "account/chatgptAuthTokens/refresh" | "attestation/generate" => {
                Outcome::Write(rejection(&id, REFUSED_BY_ADAPTER))
            }
            _ => Outcome::Write(unsupported(&id)),
        }
    }

    pub(crate) fn answer(
        &mut self,
        tool_id: &str,
        question_index: usize,
        answer: &str,
    ) -> Result<Option<Value>, String> {
        let pending = self.pending.get_mut(tool_id).ok_or(NO_PENDING)?;
        let slot = pending
            .answers
            .get_mut(question_index)
            .ok_or("invalid question index")?;
        if slot.is_some() {
            return Err("the question is already answered".to_string());
        }
        *slot = Some(answer.to_string());
        if pending.answers.iter().any(Option::is_none) {
            return Ok(None);
        }
        let Some(done) = self.pending.remove(tool_id) else {
            return Err(NO_PENDING.to_string());
        };
        Ok(Some(response(&done.rpc_id, answers_result(&done))))
    }

    pub(crate) fn forget(&mut self, tool_id: &str) {
        self.pending.remove(tool_id);
    }

    pub(crate) fn resolved(&mut self, rpc_id: &Value) {
        self.pending.retain(|_, pending| pending.rpc_id != *rpc_id);
    }

    pub(crate) fn clear(&mut self) {
        self.pending.clear();
    }

    fn ask(&mut self, id: Value, params: &Value) -> Outcome {
        let refused = || Outcome::Write(rejection(&id, REFUSED_BY_ADAPTER));
        let (Some(item_id), Some(raw)) =
            (params["itemId"].as_str(), params["questions"].as_array())
        else {
            return refused();
        };
        if raw.is_empty() || raw.len() > MAX_QUESTIONS {
            return refused();
        }
        let tool_id = safe_id(item_id);
        if self.pending.contains_key(&tool_id) {
            return refused();
        }
        let questions: Vec<Question> = raw.iter().map(question).collect();
        let question_ids = raw
            .iter()
            .map(|q| q["id"].as_str().unwrap_or_default().to_string())
            .collect();
        let rejection = rejection(&id, REFUSED_BY_ADAPTER);
        self.pending.insert(
            tool_id.clone(),
            Pending {
                rpc_id: id,
                question_ids,
                answers: vec![None; questions.len()],
            },
        );
        Outcome::Ask {
            message: Box::new(AdapterMessage::AskUserQuestion {
                tool_id: tool_id.clone(),
                questions,
                current_index: 0,
            }),
            tool_id,
            rejection,
        }
    }
}

fn verdict(mode: Mode, allow: &'static str, deny: &'static str) -> &'static str {
    if mode.permits() {
        allow
    } else {
        deny
    }
}

fn question(raw: &Value) -> Question {
    let options = raw["options"]
        .as_array()
        .map(|options| {
            options
                .iter()
                .take(MAX_OPTIONS)
                .filter_map(|o| o["label"].as_str())
                .map(|label| QuestionOption {
                    label: capped(label.to_string()),
                    value: capped(label.to_string()),
                })
                .collect()
        })
        .unwrap_or_default();
    Question {
        question: capped(raw["question"].as_str().unwrap_or_default().to_string()),
        header: capped(raw["header"].as_str().unwrap_or_default().to_string()),
        options,
        multi_select: false,
    }
}

fn answers_result(done: &Pending) -> Value {
    let mut answers = Map::new();
    for (id, answer) in done.question_ids.iter().zip(&done.answers) {
        let text = answer.clone().unwrap_or_default();
        answers.insert(id.clone(), json!({ "answers": [text] }));
    }
    json!({ "answers": answers })
}

#[cfg(test)]
mod tests;
