use crate::cap::{capped, safe_id};
use crate::mapper::reasoning_text;
use crate::tools::{tool_calls, tool_outcomes};
use serde_json::Value;
use speedwave_harness_protocol::{HistoryBlock, HistoryMessage, HistoryRole};

const SEPARATOR: &str = "\n\n";

pub(crate) fn messages_of(turns: &[Value]) -> Vec<HistoryMessage> {
    let mut messages = Vec::new();
    for turn in turns {
        let stamp = turn["completedAt"]
            .as_i64()
            .or_else(|| turn["startedAt"].as_i64())
            .map(rfc3339);
        let mut reply = Reply::default();
        for item in turn["items"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
        {
            match item["type"].as_str() {
                Some("userMessage") => {
                    messages.extend(reply.finish(stamp.clone()));
                    messages.extend(user_message(item, stamp.clone()));
                }
                _ => reply.add(item),
            }
        }
        if let Some(message) = turn["error"]["message"].as_str() {
            reply.blocks.push(HistoryBlock::Error {
                content: capped(message.to_string()),
            });
        }
        messages.extend(reply.finish(stamp));
    }
    messages
}

pub(crate) fn turn_of_message(turns: &[Value], uuid: &str) -> Option<String> {
    turns
        .iter()
        .find(|turn| {
            turn["items"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default()
                .iter()
                .any(|item| {
                    item["type"].as_str() == Some("agentMessage")
                        && item["id"].as_str().is_some_and(|id| safe_id(id) == uuid)
                })
        })
        .and_then(|turn| turn["id"].as_str().map(str::to_string))
}

#[derive(Default)]
struct Reply {
    blocks: Vec<HistoryBlock>,
    texts: Vec<String>,
    last_message: Option<String>,
}

impl Reply {
    fn add(&mut self, item: &Value) {
        match item["type"].as_str() {
            Some("agentMessage") => {
                let text = item["text"].as_str().unwrap_or_default();
                if !text.is_empty() {
                    self.texts.push(text.to_string());
                    self.blocks.push(HistoryBlock::Text {
                        content: capped(text.to_string()),
                    });
                }
                if let Some(id) = item["id"].as_str() {
                    self.last_message = Some(safe_id(id));
                }
            }
            Some("reasoning") => {
                if let Some(text) = reasoning_text(item) {
                    self.blocks.push(HistoryBlock::Thinking {
                        content: capped(text),
                    });
                }
            }
            Some("plan") => {
                if let Some(text) = item["text"].as_str().filter(|t| !t.is_empty()) {
                    self.blocks.push(HistoryBlock::Text {
                        content: capped(text.to_string()),
                    });
                }
            }
            _ => self.add_tools(item),
        }
    }

    fn add_tools(&mut self, item: &Value) {
        let outcomes = tool_outcomes(item);
        for call in tool_calls(item) {
            let outcome = outcomes.iter().find(|o| o.id == call.id);
            self.blocks.push(HistoryBlock::ToolUse {
                tool_id: call.id,
                tool_name: call.name,
                kind: call.kind,
                input: call.input,
                result: outcome.map(|o| o.content.clone()),
                is_error: outcome.is_some_and(|o| o.is_error),
                activities: Vec::new(),
            });
        }
    }

    fn finish(&mut self, timestamp: Option<String>) -> Option<HistoryMessage> {
        let reply = std::mem::take(self);
        if reply.blocks.is_empty() {
            return None;
        }
        let only_text = matches!(reply.blocks.as_slice(), [HistoryBlock::Text { .. }]);
        Some(HistoryMessage {
            role: HistoryRole::Assistant,
            content: capped(reply.texts.join(SEPARATOR)),
            blocks: (!only_text).then_some(reply.blocks),
            timestamp,
            uuid: reply.last_message,
            model: None,
            usage: None,
            response_ids: None,
        })
    }
}

fn user_message(item: &Value, timestamp: Option<String>) -> Option<HistoryMessage> {
    let text = item["content"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter(|part| part["type"].as_str() == Some("text"))
        .filter_map(|part| part["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    if text.is_empty() {
        return None;
    }
    Some(HistoryMessage {
        role: HistoryRole::User,
        content: capped(text),
        blocks: None,
        timestamp,
        uuid: item["id"].as_str().map(safe_id),
        model: None,
        usage: None,
        response_ids: None,
    })
}

fn rfc3339(seconds: i64) -> String {
    let days = seconds.div_euclid(86_400);
    let rest = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_date(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.000Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

fn civil_date(days_since_epoch: i64) -> (i64, i64, i64) {
    let z = days_since_epoch + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}
