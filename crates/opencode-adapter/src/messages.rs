use serde_json::Value;

use crate::events::{content_text, parse_error, parse_tokens, ServerError, Tokens};

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ToolState {
    Streaming,
    Running(Value),
    Done { input: Value, text: String },
    Failed { input: Value, message: String },
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ToolPart {
    pub id: String,
    pub name: String,
    pub state: ToolState,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Part {
    Text(String),
    Reasoning(String),
    Tool(ToolPart),
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Assistant {
    pub id: String,
    pub parts: Vec<Part>,
    pub completed: bool,
    pub tokens: Option<Tokens>,
    pub error: Option<ServerError>,
    pub model: Option<String>,
    pub created: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct User {
    pub id: String,
    pub text: String,
    pub created: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Message {
    User(User),
    Assistant(Assistant),
}

pub(crate) fn parse_page(page: &Value) -> Vec<Message> {
    page.get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(parse_message)
        .collect()
}

pub(crate) fn next_cursor(page: &Value) -> Option<String> {
    page.pointer("/cursor/next")?.as_str().map(str::to_string)
}

pub(crate) fn current_turn(messages: &[Message]) -> Vec<&Assistant> {
    let after = messages
        .iter()
        .rposition(|m| matches!(m, Message::User(_)))
        .map_or(0, |at| at + 1);
    messages[after..]
        .iter()
        .filter_map(|m| match m {
            Message::Assistant(a) => Some(a),
            Message::User(_) => None,
        })
        .collect()
}

fn parse_message(value: &Value) -> Option<Message> {
    let id = value.get("id")?.as_str()?.to_string();
    let created = value
        .pointer("/time/created")
        .and_then(Value::as_u64)
        .map(|ms| ms.to_string());
    match value.get("type")?.as_str()? {
        "user" => Some(Message::User(User {
            id,
            text: value.get("text")?.as_str()?.to_string(),
            created,
        })),
        "assistant" => Some(Message::Assistant(Assistant {
            id,
            parts: value
                .get("content")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(parse_part)
                .collect(),
            completed: value
                .pointer("/time/completed")
                .is_some_and(|v| !v.is_null()),
            tokens: value.get("tokens").map(|t| parse_tokens(Some(t))),
            error: value.get("error").and_then(parse_error),
            model: value
                .pointer("/model/id")
                .and_then(Value::as_str)
                .map(str::to_string),
            created,
        })),
        _ => None,
    }
}

fn parse_part(value: &Value) -> Option<Part> {
    let text = || value.get("text")?.as_str().map(str::to_string);
    match value.get("type")?.as_str()? {
        "text" => text().map(Part::Text),
        "reasoning" => text().map(Part::Reasoning),
        "tool" => Some(Part::Tool(ToolPart {
            id: value.get("id")?.as_str()?.to_string(),
            name: value.get("name")?.as_str()?.to_string(),
            state: parse_state(value.get("state")?)?,
        })),
        _ => None,
    }
}

fn parse_state(state: &Value) -> Option<ToolState> {
    let input = || state.get("input").cloned().unwrap_or(Value::Null);
    match state.get("status")?.as_str()? {
        "streaming" => Some(ToolState::Streaming),
        "running" => Some(ToolState::Running(input())),
        "completed" => Some(ToolState::Done {
            input: input(),
            text: content_text(state.get("content")),
        }),
        "error" => Some(ToolState::Failed {
            input: input(),
            message: state
                .get("error")
                .and_then(parse_error)
                .map(|e| e.message)
                .unwrap_or_default(),
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn assistant(id: &str, completed: bool, content: Value) -> Value {
        let time = if completed {
            json!({"created": 5, "completed": 9})
        } else {
            json!({"created": 5})
        };
        json!({"id": id, "type": "assistant", "time": time, "agent": "build",
               "model": {"id": "m", "providerID": "sw-x"}, "content": content,
               "tokens": {"input": 1, "output": 2, "reasoning": 0, "cache": {"read": 0, "write": 0}}})
    }

    #[test]
    fn a_page_is_read_into_user_and_assistant_messages() {
        let page = json!({"data": [
            {"id": "msg_1", "type": "user", "time": {"created": 1}, "text": "hi"},
            {"id": "msg_x", "type": "model-switched", "time": {"created": 1}},
            assistant("msg_2", true, json!([
                {"type": "reasoning", "text": "think"},
                {"type": "text", "text": "hello"},
                {"type": "tool", "id": "t1", "name": "bash", "state": {"status": "completed", "input": {"command": "ls"},
                    "content": [{"type": "text", "text": "out"}]}}
            ]))
        ], "cursor": {"next": "c2"}});

        let messages = parse_page(&page);

        assert_eq!(messages.len(), 2);
        let Message::Assistant(a) = &messages[1] else {
            panic!("assistant")
        };
        assert!(a.completed);
        assert_eq!(a.model.as_deref(), Some("m"));
        assert_eq!(
            a.parts[2],
            Part::Tool(ToolPart {
                id: "t1".into(),
                name: "bash".into(),
                state: ToolState::Done {
                    input: json!({"command": "ls"}),
                    text: "out".into()
                }
            })
        );
        assert_eq!(next_cursor(&page).as_deref(), Some("c2"));
    }

    #[test]
    fn the_current_turn_is_what_follows_the_last_user_message() {
        let page = json!({"data": [
            {"id": "msg_1", "type": "user", "time": {"created": 1}, "text": "a"},
            assistant("msg_2", true, json!([])),
            {"id": "msg_3", "type": "user", "time": {"created": 2}, "text": "b"},
            assistant("msg_4", false, json!([])),
            assistant("msg_5", false, json!([]))
        ]});
        let messages = parse_page(&page);

        let ids: Vec<&str> = current_turn(&messages)
            .iter()
            .map(|a| a.id.as_str())
            .collect();

        assert_eq!(ids, vec!["msg_4", "msg_5"]);
    }

    #[test]
    fn parts_and_messages_that_do_not_parse_are_skipped_without_failing_the_page() {
        let page = json!({"data": [
            {"id": 7, "type": "user", "text": "x"},
            assistant("msg_2", false, json!([{"type": "tool", "id": "t"}, {"type": "text", "text": "ok"}])),
        ]});

        let messages = parse_page(&page);

        assert_eq!(messages.len(), 1);
        let Message::Assistant(a) = &messages[0] else {
            panic!("assistant")
        };
        assert_eq!(a.parts, vec![Part::Text("ok".into())]);
        assert_eq!(next_cursor(&page), None);
    }
}
