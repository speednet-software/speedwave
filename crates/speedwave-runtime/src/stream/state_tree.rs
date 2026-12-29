use crate::harness_session::{ToolInput, ToolKind};
use serde::{Deserialize, Serialize};

/// One-slot queued message waiting for the active turn to finish (ADR-045).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct QueuedMessage {
    /// Full text content (not a preview — the UI derives previews).
    pub text: String,
    /// Unix-ms timestamp the queue slot was last set.
    pub queued_at: u64,
}

/// One block inside a conversation entry — aggregated state after delta application, not the
/// raw event. Tagged enum mirrored by `models/state-tree.ts::MessageBlockState` (SSOT alignment).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MessageBlock {
    /// Rendered assistant/user text. Markdown preserved verbatim; rendering
    /// happens in the UI. Streaming appends to `content`.
    Text {
        /// Current text content (may grow during streaming).
        content: String,
    },
    /// Extended thinking / interleaved thinking content.
    Thinking {
        /// Accumulated thinking content.
        content: String,
    },
    /// Tool invocation. The UI renders it by `tool_kind`.
    ToolUse {
        /// Tool-use id from the stream event.
        tool_id: String,
        /// Tool name as the harness reports it.
        tool_name: String,
        /// Kind of the tool, a label for the UI.
        tool_kind: ToolKind,
        /// Input normalized by the harness adapter.
        input: ToolInput,
        /// Final tool result body when available.
        #[serde(default)]
        result: Option<String>,
        /// `true` when the tool reported an error.
        #[serde(default)]
        is_error: bool,
    },
    /// Interactive question(s) from Claude (the `AskUserQuestion` tool). Up to
    /// `MAX_ASK_USER_QUESTIONS`; rendered sequentially, only `current_index` interactive.
    AskUser {
        /// Tool-use id from the stream event.
        tool_id: String,
        /// All questions in order. `len() <= MAX_ASK_USER_QUESTIONS`.
        questions: Vec<AskUserQuestionItem>,
        /// Index of the currently-active question; reaches `questions.len()`
        /// once every `answers` slot is `Some(_)`.
        current_index: usize,
        /// Per-question chosen value; `len() == questions.len()`, `None`
        /// until slot `i` is answered.
        #[serde(default)]
        answers: Vec<Option<String>>,
    },
    /// Terminal error surfaced as a block (rate_limit, network, etc.).
    Error {
        /// Error payload content suitable for display.
        content: String,
    },
    /// User-attached image (metadata only; bytes live on disk per ADR-065).
    Image {
        /// MIME type of the attached image.
        media_type: String,
        /// Optional alt text.
        #[serde(default)]
        alt: Option<String>,
    },
    /// User-attached non-image file (metadata only; bytes live on disk per ADR-094).
    File {
        /// Original filename as the user attached it.
        filename: String,
        /// Size on disk in bytes.
        size_bytes: u64,
    },
}

/// Maximum questions per `AskUserQuestion` control_request; excess is
/// truncated with a warn log.
pub const MAX_ASK_USER_QUESTIONS: usize = 4;

/// Maximum bytes of the serialized `control_response` written to Claude's
/// stdin for an `AskUserQuestion`; the host fails closed above this cap.
pub const MAX_ASK_USER_WIRE_BYTES: usize = 64 * 1024;

/// One question inside an `AskUser` block. SDK ships camelCase; the host translates to
/// snake_case in `StreamParser::parse_ask_user_question` — a new field needs that parser updated.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct AskUserQuestionItem {
    /// Full question text shown to the user. Also doubles as the key in the
    /// final `answers` map written back to Claude (per the SDK contract).
    pub question: String,
    /// Short header shown above the question (UI affordance only).
    pub header: String,
    /// Available options for this question.
    pub options: Vec<AskUserOption>,
    /// Whether more than one option can be selected. For multi-select, the
    /// frontend joins chosen labels with `", "` before submitting.
    pub multi_select: bool,
}

/// Single option inside an `AskUser` question.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct AskUserOption {
    /// Human-readable label.
    pub label: String,
    /// Value sent back as the answer.
    pub value: String,
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test code asserts via unwrap")]
mod tests {
    use super::*;
    use crate::harness_session::NormalizedToolInput;
    use serde_json::json;

    #[test]
    fn message_block_tag_roundtrip() {
        let blocks = vec![
            MessageBlock::Text {
                content: "hi".into(),
            },
            MessageBlock::Thinking {
                content: "…".into(),
            },
            MessageBlock::ToolUse {
                tool_id: "t1".into(),
                tool_name: "Bash".into(),
                tool_kind: ToolKind::Bash,
                input: ToolInput::from(NormalizedToolInput::Bash {
                    command: "ls".into(),
                }),
                result: Some("/".into()),
                is_error: false,
            },
            MessageBlock::AskUser {
                tool_id: "q1".into(),
                questions: vec![AskUserQuestionItem {
                    question: "q?".into(),
                    header: "h".into(),
                    options: vec![AskUserOption {
                        label: "Yes".into(),
                        value: "yes".into(),
                    }],
                    multi_select: false,
                }],
                current_index: 0,
                answers: vec![None],
            },
            MessageBlock::Error {
                content: "boom".into(),
            },
            MessageBlock::Image {
                media_type: "image/png".into(),
                alt: Some("screenshot.png".into()),
            },
            MessageBlock::File {
                filename: "raport końcowy.xlsx".into(),
                size_bytes: 734_003_200,
            },
        ];
        let encoded = serde_json::to_value(&blocks).unwrap();
        let decoded: Vec<MessageBlock> = serde_json::from_value(encoded).unwrap();
        assert_eq!(blocks, decoded);
    }

    #[test]
    fn file_block_serializes_with_snake_case_kind_and_size() {
        let block = MessageBlock::File {
            filename: "notes.pdf".into(),
            size_bytes: 0,
        };
        let encoded = serde_json::to_value(&block).unwrap();
        assert_eq!(
            encoded,
            json!({
                "kind": "file",
                "filename": "notes.pdf",
                "size_bytes": 0,
            })
        );
    }

    #[test]
    fn file_block_requires_both_fields() {
        let missing_size = serde_json::from_value::<MessageBlock>(json!({
            "kind": "file",
            "filename": "notes.pdf",
        }));
        assert!(missing_size.is_err());
        let missing_name = serde_json::from_value::<MessageBlock>(json!({
            "kind": "file",
            "size_bytes": 12,
        }));
        assert!(missing_name.is_err());
    }

    #[test]
    fn image_block_serializes_with_snake_case_kind() {
        let block = MessageBlock::Image {
            media_type: "image/jpeg".into(),
            alt: Some("diagram.jpg".into()),
        };
        let encoded = serde_json::to_value(&block).unwrap();
        assert_eq!(
            encoded,
            json!({
                "kind": "image",
                "media_type": "image/jpeg",
                "alt": "diagram.jpg",
            })
        );
    }

    #[test]
    fn image_block_alt_defaults_to_none_when_missing() {
        let decoded: MessageBlock = serde_json::from_value(json!({
            "kind": "image",
            "media_type": "image/png",
        }))
        .unwrap();
        match decoded {
            MessageBlock::Image { media_type, alt } => {
                assert_eq!(media_type, "image/png");
                assert!(alt.is_none());
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn tool_use_optional_fields_default() {
        let blocks: Vec<MessageBlock> = serde_json::from_value(json!([{
            "kind": "tool_use",
            "tool_id": "t1",
            "tool_name": "Read",
            "tool_kind": "read",
            "input": {"kind": "read", "file_path": "/a"}
        }]))
        .unwrap();
        match &blocks[0] {
            MessageBlock::ToolUse {
                result, is_error, ..
            } => {
                assert!(result.is_none());
                assert!(!*is_error);
            }
            other => panic!("unexpected variant: {:?}", other),
        }
    }

    #[test]
    fn queued_message_roundtrip() {
        let q = QueuedMessage {
            text: "next".into(),
            queued_at: 42,
        };
        let encoded = serde_json::to_value(&q).unwrap();
        let decoded: QueuedMessage = serde_json::from_value(encoded).unwrap();
        assert_eq!(q, decoded);
    }

    fn make_question(text: &str) -> AskUserQuestionItem {
        AskUserQuestionItem {
            question: text.into(),
            header: format!("Header for {text}"),
            options: vec![
                AskUserOption {
                    label: "A".into(),
                    value: "a".into(),
                },
                AskUserOption {
                    label: "B".into(),
                    value: "b".into(),
                },
            ],
            multi_select: false,
        }
    }

    fn make_ask_user_block(n: usize) -> MessageBlock {
        let questions = (0..n).map(|i| make_question(&format!("Q{i}"))).collect();
        MessageBlock::AskUser {
            tool_id: "tool-1".into(),
            questions,
            current_index: 0,
            answers: vec![None; n],
        }
    }

    #[test]
    fn ask_user_block_serializes_with_questions_array() {
        for n in 1..=MAX_ASK_USER_QUESTIONS {
            let block = make_ask_user_block(n);
            let encoded = serde_json::to_value(&block).unwrap();
            let decoded: MessageBlock = serde_json::from_value(encoded).unwrap();
            assert_eq!(block, decoded, "round-trip failed for n={n}");
            match &decoded {
                MessageBlock::AskUser {
                    questions, answers, ..
                } => {
                    assert_eq!(questions.len(), n);
                    assert_eq!(answers.len(), n);
                }
                other => panic!("unexpected variant: {other:?}"),
            }
        }
    }

    #[test]
    fn ask_user_block_unicode_question_text() {
        let block = MessageBlock::AskUser {
            tool_id: "t".into(),
            questions: vec![AskUserQuestionItem {
                question: "Co wolisz? 🌊".into(),
                header: "Pytanie".into(),
                options: vec![AskUserOption {
                    label: "Tak".into(),
                    value: "tak".into(),
                }],
                multi_select: false,
            }],
            current_index: 0,
            answers: vec![None],
        };
        let encoded = serde_json::to_string(&block).unwrap();
        let decoded: MessageBlock = serde_json::from_str(&encoded).unwrap();
        assert_eq!(block, decoded);
    }

    #[test]
    fn ask_user_block_empty_options_per_question() {
        let block = MessageBlock::AskUser {
            tool_id: "t".into(),
            questions: vec![AskUserQuestionItem {
                question: "Free?".into(),
                header: "h".into(),
                options: vec![],
                multi_select: false,
            }],
            current_index: 0,
            answers: vec![None],
        };
        let encoded = serde_json::to_value(&block).unwrap();
        let decoded: MessageBlock = serde_json::from_value(encoded).unwrap();
        assert_eq!(block, decoded);
    }

    #[test]
    fn ask_user_block_partial_answers_preserved() {
        let block = MessageBlock::AskUser {
            tool_id: "t".into(),
            questions: vec![
                make_question("Q0"),
                make_question("Q1"),
                make_question("Q2"),
            ],
            current_index: 1,
            answers: vec![Some("a".into()), None, Some("c".into())],
        };
        let encoded = serde_json::to_value(&block).unwrap();
        let decoded: MessageBlock = serde_json::from_value(encoded).unwrap();
        assert_eq!(block, decoded);
    }

    #[test]
    fn ask_user_block_answers_default_to_empty_when_missing() {
        let decoded: MessageBlock = serde_json::from_value(json!({
            "kind": "ask_user",
            "tool_id": "t",
            "questions": [{
                "question": "q",
                "header": "h",
                "options": [],
                "multi_select": false,
            }],
            "current_index": 0,
        }))
        .unwrap();
        match decoded {
            MessageBlock::AskUser { answers, .. } => assert!(answers.is_empty()),
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn ask_user_max_questions_is_four() {
        assert_eq!(MAX_ASK_USER_QUESTIONS, 4);
    }

    #[test]
    fn ask_user_max_wire_bytes_is_64_kib() {
        assert_eq!(MAX_ASK_USER_WIRE_BYTES, 65_536);
    }
}
