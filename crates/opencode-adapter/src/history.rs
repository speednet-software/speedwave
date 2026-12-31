use serde_json::Value;
use speedwave_harness_protocol::{
    HistoryBlock, HistoryMessage, HistoryRole, TurnUsage, MAX_HISTORY_MESSAGES, MAX_LINE_BYTES,
};

use crate::messages::{Assistant, Message, Part, ToolState, User};
use crate::tools::{kind_of_name, normalize};

const CHUNK_BUDGET_BYTES: usize = MAX_LINE_BYTES / 2;

pub(crate) fn history_chunks(messages: &[Message]) -> Vec<Vec<HistoryMessage>> {
    let mut chunks: Vec<Vec<HistoryMessage>> = Vec::new();
    let mut current: Vec<HistoryMessage> = Vec::new();
    let mut current_bytes = 0usize;
    for message in messages.iter().map(to_history) {
        let size = serde_json::to_string(&message).map_or(usize::MAX, |s| s.len());
        if size > CHUNK_BUDGET_BYTES {
            log::warn!("dropped a history message of {size} bytes, it does not fit one line");
        } else {
            let full = current.len() >= MAX_HISTORY_MESSAGES
                || current_bytes.saturating_add(size) > CHUNK_BUDGET_BYTES;
            if full {
                chunks.push(std::mem::take(&mut current));
                current_bytes = 0;
            }
            current_bytes += size;
            current.push(message);
        }
    }
    if !current.is_empty() || chunks.is_empty() {
        chunks.push(current);
    }
    chunks
}

fn to_history(message: &Message) -> HistoryMessage {
    match message {
        Message::User(user) => user_message(user),
        Message::Assistant(assistant) => assistant_message(assistant),
    }
}

fn user_message(user: &User) -> HistoryMessage {
    HistoryMessage {
        role: HistoryRole::User,
        content: user.text.clone(),
        blocks: None,
        timestamp: user.created.clone(),
        uuid: Some(user.id.clone()),
        model: None,
        usage: None,
        response_ids: None,
    }
}

fn assistant_message(assistant: &Assistant) -> HistoryMessage {
    let mut blocks: Vec<HistoryBlock> = assistant.parts.iter().map(block).collect();
    if let Some(error) = &assistant.error {
        blocks.push(HistoryBlock::Error {
            content: error.message.clone(),
        });
    }
    let content = assistant
        .parts
        .iter()
        .filter_map(|part| match part {
            Part::Text(text) => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    HistoryMessage {
        role: HistoryRole::Assistant,
        content,
        blocks: Some(blocks),
        timestamp: assistant.created.clone(),
        uuid: Some(assistant.id.clone()),
        model: assistant.model.clone(),
        usage: assistant.tokens.map(|t| TurnUsage {
            input_tokens: t.input,
            output_tokens: t.output,
            cache_read_tokens: t.cache_read,
            cache_write_tokens: t.cache_write,
        }),
        response_ids: None,
    }
}

fn block(part: &Part) -> HistoryBlock {
    match part {
        Part::Text(content) => HistoryBlock::Text {
            content: content.clone(),
        },
        Part::Reasoning(content) => HistoryBlock::Thinking {
            content: content.clone(),
        },
        Part::Tool(tool) => {
            let (input, result, is_error) = match &tool.state {
                ToolState::Streaming => (Value::Null, None, false),
                ToolState::Running(input) => (input.clone(), None, false),
                ToolState::Done { input, text } => (input.clone(), Some(text.clone()), false),
                ToolState::Failed { input, message } => {
                    (input.clone(), Some(message.clone()), true)
                }
            };
            HistoryBlock::ToolUse {
                tool_id: tool.id.clone(),
                tool_name: tool.name.clone(),
                kind: kind_of_name(&tool.name),
                input: normalize(&tool.name, &input),
                result,
                is_error,
                activities: Vec::new(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use speedwave_harness_protocol::NormalizedToolInput;

    use super::*;
    use crate::events::Tokens;
    use crate::messages::ToolPart;

    fn user(id: &str, text: &str) -> Message {
        Message::User(User {
            id: id.into(),
            text: text.into(),
            created: Some("1".into()),
        })
    }

    fn assistant(id: &str, parts: Vec<Part>) -> Message {
        Message::Assistant(Assistant {
            id: id.into(),
            parts,
            completed: true,
            tokens: Some(Tokens {
                input: 1,
                output: 2,
                reasoning: 0,
                cache_read: 3,
                cache_write: 4,
            }),
            error: None,
            model: Some("m".into()),
            created: Some("2".into()),
        })
    }

    #[test]
    fn a_conversation_becomes_user_and_assistant_messages_with_blocks() {
        let messages = vec![
            user("msg_1", "hi"),
            assistant(
                "msg_2",
                vec![
                    Part::Reasoning("hm".into()),
                    Part::Text("hello".into()),
                    Part::Tool(ToolPart {
                        id: "t1".into(),
                        name: "bash".into(),
                        state: ToolState::Done {
                            input: json!({"command": "ls"}),
                            text: "out".into(),
                        },
                    }),
                ],
            ),
        ];

        let chunks = history_chunks(&messages);

        assert_eq!(chunks.len(), 1);
        let [first, second] = &chunks[0][..] else {
            panic!("two messages")
        };
        assert_eq!(
            (first.role, first.content.as_str()),
            (HistoryRole::User, "hi")
        );
        assert_eq!(second.content, "hello");
        assert_eq!(second.usage.map(|u| u.cache_write_tokens), Some(4));
        let blocks = second.blocks.as_ref().unwrap_or_else(|| panic!("blocks"));
        assert!(matches!(&blocks[0], HistoryBlock::Thinking { content } if content == "hm"));
        assert!(matches!(
            &blocks[2],
            HistoryBlock::ToolUse { input: NormalizedToolInput::Bash { command }, result: Some(result), is_error: false, .. }
                if command == "ls" && result == "out"
        ));
    }

    #[test]
    fn an_empty_conversation_is_one_empty_last_chunk() {
        assert_eq!(history_chunks(&[]), vec![Vec::new()]);
    }

    #[test]
    fn a_long_conversation_is_split_under_the_message_limit() {
        let messages: Vec<Message> = (0..MAX_HISTORY_MESSAGES + 1)
            .map(|n| user(&format!("msg_{n}"), "x"))
            .collect();

        let chunks = history_chunks(&messages);

        assert_eq!(
            chunks.iter().map(Vec::len).collect::<Vec<_>>(),
            vec![MAX_HISTORY_MESSAGES, 1]
        );
    }
}
