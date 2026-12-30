use crate::claude_history;
use serde::{Deserialize, Serialize};
use speedwave_runtime::api::chat_history::{
    ChatHistory, Conversation, ConversationSummary as StoredSummary, HistoryError,
};
use speedwave_runtime::api::consts;
use speedwave_runtime::api::harness::claude_code_conversation;
use speedwave_runtime::api::harness_session::{
    HistoryBlock, HistoryMessage, HistoryRole, ToolInput, ToolKind, TurnOrigin, TurnUsage,
};
use std::path::Path;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub(crate) struct SubagentCall {
    pub(crate) tool_id: String,
    pub(crate) tool_name: String,
    pub(crate) kind: ToolKind,
    pub(crate) input: ToolInput,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ConversationSummary {
    pub session_id: String,
    pub timestamp: Option<String>,
    pub title: Option<String>,
    pub preview: String,
    pub message_count: usize,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(tag = "type")]
pub enum MessageBlock {
    #[serde(rename = "text")]
    Text { content: String },
    #[serde(rename = "thinking")]
    Thinking { content: String },
    #[serde(rename = "tool_use")]
    ToolUse {
        tool_id: String,
        tool_name: String,
        tool_kind: ToolKind,
        input: ToolInput,
        result: Option<String>,
        is_error: bool,
        #[serde(default)]
        activities: Vec<SubagentCall>,
    },
    #[serde(rename = "error")]
    Error { content: String },
    #[serde(rename = "control_chip")]
    ControlChip { command: String, argument: String },
    #[serde(rename = "turn_origin")]
    TurnOrigin { origin: TurnOrigin },
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ConversationMessage {
    pub role: String,
    pub content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocks: Option<Vec<MessageBlock>>,
    pub timestamp: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uuid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage: Option<TurnUsage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_ids: Option<Vec<String>>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ConversationTranscript {
    pub session_id: String,
    pub messages: Vec<ConversationMessage>,
}

pub fn list_conversations(project: &str) -> anyhow::Result<Vec<ConversationSummary>> {
    list_conversations_in(consts::data_dir(), project)
}

pub fn get_conversation(project: &str, session_id: &str) -> anyhow::Result<ConversationTranscript> {
    get_conversation_in(consts::data_dir(), project, session_id)
}

pub fn delete_conversation(project: &str, session_id: &str) -> anyhow::Result<()> {
    delete_conversation_in(consts::data_dir(), project, session_id)
}

fn list_conversations_in(
    data_dir: &Path,
    project: &str,
) -> anyhow::Result<Vec<ConversationSummary>> {
    let history = ChatHistory::open(data_dir, project)?;
    let kept = history.list().unwrap_or_else(|e| {
        log::warn!("cannot list the chat history of project={project}: {e}");
        Vec::new()
    });
    let legacy = claude_history::list_conversations_impl(data_dir, project).or_else(|e| {
        if kept.is_empty() {
            Err(e)
        } else {
            log::warn!("cannot list the harness conversations of project={project}: {e}");
            Ok(Vec::new())
        }
    })?;
    let mut summaries: Vec<ConversationSummary> = kept
        .into_iter()
        .map(front_summary)
        .chain(
            legacy
                .into_iter()
                .filter(|summary| !history.contains(&summary.session_id)),
        )
        .collect();
    summaries.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));
    Ok(summaries)
}

fn get_conversation_in(
    data_dir: &Path,
    project: &str,
    session_id: &str,
) -> anyhow::Result<ConversationTranscript> {
    match ChatHistory::open(data_dir, project)?.read(session_id) {
        Ok(conversation) => {
            if conversation.skipped_lines > 0 {
                log::warn!(
                    "{} lines of a stored conversation of project={project} could not be read",
                    conversation.skipped_lines
                );
            }
            Ok(front_transcript(conversation))
        }
        Err(HistoryError::NotFound) => legacy_transcript(data_dir, project, session_id),
        Err(e) => Err(e.into()),
    }
}

fn legacy_transcript(
    data_dir: &Path,
    project: &str,
    session_id: &str,
) -> anyhow::Result<ConversationTranscript> {
    let messages = claude_code_conversation(data_dir, project, session_id)?;
    Ok(ConversationTranscript {
        session_id: session_id.to_string(),
        messages: messages.into_iter().map(front_message).collect(),
    })
}

fn delete_conversation_in(data_dir: &Path, project: &str, session_id: &str) -> anyhow::Result<()> {
    ChatHistory::open(data_dir, project)?.delete(session_id)?;
    claude_history::delete_conversation_impl(data_dir, project, session_id)?;
    Ok(())
}

fn front_summary(summary: StoredSummary) -> ConversationSummary {
    ConversationSummary {
        session_id: summary.session_id,
        timestamp: summary.timestamp,
        title: summary.title,
        preview: summary.preview,
        message_count: summary.message_count,
    }
}

fn front_transcript(conversation: Conversation) -> ConversationTranscript {
    ConversationTranscript {
        session_id: conversation.summary.session_id,
        messages: conversation
            .messages
            .into_iter()
            .map(front_message)
            .collect(),
    }
}

fn front_message(message: HistoryMessage) -> ConversationMessage {
    let role = match message.role {
        HistoryRole::User => "user",
        HistoryRole::Assistant => "assistant",
    };
    ConversationMessage {
        role: role.to_string(),
        content: message.content,
        blocks: message
            .blocks
            .map(|blocks| blocks.into_iter().map(front_block).collect()),
        timestamp: message.timestamp,
        uuid: message.uuid,
        model: message.model,
        usage: message.usage,
        response_ids: message.response_ids,
    }
}

fn front_block(block: HistoryBlock) -> MessageBlock {
    match block {
        HistoryBlock::Text { content } => MessageBlock::Text { content },
        HistoryBlock::Thinking { content } => MessageBlock::Thinking { content },
        HistoryBlock::ToolUse {
            tool_id,
            tool_name,
            kind,
            input,
            result,
            is_error,
            activities,
        } => MessageBlock::ToolUse {
            tool_id,
            tool_name,
            tool_kind: kind,
            input: ToolInput::from(input),
            result,
            is_error,
            activities: activities
                .into_iter()
                .map(|call| SubagentCall {
                    tool_id: call.tool_id,
                    tool_name: call.tool_name,
                    kind: call.kind,
                    input: ToolInput::from(call.input),
                })
                .collect(),
        },
        HistoryBlock::Error { content } => MessageBlock::Error { content },
        HistoryBlock::ControlChip { command, argument } => {
            MessageBlock::ControlChip { command, argument }
        }
        HistoryBlock::TurnOrigin { origin } => MessageBlock::TurnOrigin { origin },
    }
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test assertions may unwrap and expect freely"
)]
mod tests {
    use super::*;
    use serde_json::json;
    use speedwave_runtime::api::chat_history::{ExportError, HistoryExport, LegacySession};
    use speedwave_runtime::api::harness::claude_code_sessions_dir;
    use speedwave_runtime::api::harness_session::{NormalizedToolInput, ToolKind};

    const KEPT: &str = "11111111-1111-4111-8111-111111111111";
    const SHARED: &str = "22222222-2222-4222-8222-222222222222";
    const HARNESS_ONLY: &str = "33333333-3333-4333-8333-333333333333";

    struct Exports(Vec<(String, Vec<HistoryMessage>)>);

    impl HistoryExport for Exports {
        fn export_history(&self, session_id: &str) -> Result<Vec<HistoryMessage>, ExportError> {
            self.0
                .iter()
                .find(|(id, _)| id == session_id)
                .map(|(_, messages)| messages.clone())
                .ok_or_else(|| ExportError::Failed("not there".to_string()))
        }
    }

    fn message(role: HistoryRole, text: &str, timestamp: &str) -> HistoryMessage {
        HistoryMessage {
            role,
            content: text.to_string(),
            blocks: Some(vec![HistoryBlock::Text {
                content: text.to_string(),
            }]),
            timestamp: Some(timestamp.to_string()),
            uuid: None,
            model: None,
            usage: None,
            response_ids: None,
        }
    }

    fn store(data_dir: &Path, id: &str, messages: Vec<HistoryMessage>) {
        let report = ChatHistory::open(data_dir, "demo").unwrap().import_legacy(
            "claude-code",
            &[LegacySession {
                session_id: id.to_string(),
                title: Some(format!("title {id}")),
            }],
            &Exports(vec![(id.to_string(), messages)]),
            &|| true,
        );
        assert_eq!(report.imported, 1);
    }

    fn harness_file(data_dir: &Path, id: &str, question: &str, timestamp: &str) {
        let dir = claude_code_sessions_dir(data_dir, "demo");
        std::fs::create_dir_all(&dir).unwrap();
        let line = json!({
            "type": "user",
            "uuid": "u1",
            "timestamp": timestamp,
            "message": {"content": question}
        });
        std::fs::write(dir.join(format!("{id}.jsonl")), line.to_string()).unwrap();
    }

    #[test]
    fn a_stored_conversation_reaches_the_front_in_the_shape_it_reads() {
        let dir = tempfile::tempdir().unwrap();
        let blocks = vec![
            HistoryBlock::Thinking {
                content: "hm".to_string(),
            },
            HistoryBlock::ToolUse {
                tool_id: "t1".to_string(),
                tool_name: "Bash".to_string(),
                kind: ToolKind::Bash,
                input: NormalizedToolInput::Bash {
                    command: "ls".to_string(),
                },
                result: Some("a".to_string()),
                is_error: false,
                activities: vec![speedwave_runtime::api::harness_session::SubagentCall {
                    tool_id: "t2".to_string(),
                    tool_name: "Task".to_string(),
                    kind: ToolKind::Bash,
                    input: NormalizedToolInput::Bash {
                        command: "pwd".to_string(),
                    },
                }],
            },
            HistoryBlock::ControlChip {
                command: "model".to_string(),
                argument: "opus".to_string(),
            },
        ];
        let mut reply = message(HistoryRole::Assistant, "done", "2026-12-01T10:00:05.000Z");
        reply.blocks = Some(blocks);
        store(
            dir.path(),
            KEPT,
            vec![
                message(HistoryRole::User, "run ls", "2026-12-01T10:00:00.000Z"),
                reply,
            ],
        );

        let transcript = get_conversation_in(dir.path(), "demo", KEPT).unwrap();

        let value = serde_json::to_value(&transcript).unwrap();
        assert_eq!(value["session_id"], KEPT);
        assert_eq!(value["messages"][0]["role"], "user");
        assert_eq!(
            value["messages"][0]["blocks"][0],
            json!({"type": "text", "content": "run ls"})
        );
        let assistant = &value["messages"][1];
        assert_eq!(assistant["role"], "assistant");
        assert_eq!(
            assistant["blocks"][0],
            json!({"type": "thinking", "content": "hm"})
        );
        assert_eq!(
            assistant["blocks"][1],
            json!({
                "type": "tool_use",
                "tool_id": "t1",
                "tool_name": "Bash",
                "tool_kind": "bash",
                "input": {"kind": "bash", "command": "ls"},
                "result": "a",
                "is_error": false,
                "activities": [{
                    "tool_id": "t2",
                    "tool_name": "Task",
                    "kind": "bash",
                    "input": {"kind": "bash", "command": "pwd"}
                }]
            })
        );
        assert_eq!(
            assistant["blocks"][2],
            json!({"type": "control_chip", "command": "model", "argument": "opus"})
        );
    }

    #[test]
    fn a_stored_and_a_legacy_conversation_give_the_front_the_same_tool_calls() {
        let stored_dir = tempfile::tempdir().unwrap();
        let legacy_dir = tempfile::tempdir().unwrap();
        let stored_block = HistoryBlock::ToolUse {
            tool_id: "t1".to_string(),
            tool_name: "TaskCreate".to_string(),
            kind: ToolKind::TaskCreate,
            input: NormalizedToolInput::TaskCreate {
                subject: "s".to_string(),
                description: "d".to_string(),
                active_form: Some("Doing".to_string()),
            },
            result: None,
            is_error: false,
            activities: Vec::new(),
        };
        let mut stored = message(HistoryRole::Assistant, "", "2026-12-01T10:00:05.000Z");
        stored.blocks = Some(vec![stored_block]);
        store(stored_dir.path(), KEPT, vec![stored]);
        let sessions = claude_code_sessions_dir(legacy_dir.path(), "demo");
        std::fs::create_dir_all(&sessions).unwrap();
        let line = json!({
            "type": "assistant",
            "message": {"role": "assistant", "content": [{
                "type": "tool_use",
                "id": "t1",
                "name": "TaskCreate",
                "input": {"subject": "s", "description": "d", "activeForm": "Doing"}
            }]},
            "timestamp": "2026-12-01T10:00:05.000Z"
        });
        std::fs::write(sessions.join(format!("{KEPT}.jsonl")), line.to_string()).unwrap();

        let from_store = get_conversation_in(stored_dir.path(), "demo", KEPT).unwrap();
        let from_legacy = get_conversation_in(legacy_dir.path(), "demo", KEPT).unwrap();

        let tool_call = |transcript: &ConversationTranscript| {
            let value = serde_json::to_value(transcript).unwrap();
            value["messages"][0]["blocks"][0].clone()
        };
        assert_eq!(tool_call(&from_store), tool_call(&from_legacy));
        assert_eq!(tool_call(&from_store)["input"]["activeForm"], "Doing");
    }

    #[test]
    fn the_list_holds_a_conversation_once_whether_stored_or_only_in_the_harness_files() {
        let dir = tempfile::tempdir().unwrap();
        store(
            dir.path(),
            KEPT,
            vec![message(
                HistoryRole::User,
                "stored only",
                "2026-12-03T10:00:00.000Z",
            )],
        );
        store(
            dir.path(),
            SHARED,
            vec![message(
                HistoryRole::User,
                "stored copy",
                "2026-12-02T10:00:00.000Z",
            )],
        );
        harness_file(
            dir.path(),
            SHARED,
            "harness copy",
            "2026-12-09T10:00:00.000Z",
        );
        harness_file(
            dir.path(),
            HARNESS_ONLY,
            "harness only",
            "2026-12-01T10:00:00.000Z",
        );

        let listed = list_conversations_in(dir.path(), "demo").unwrap();

        let rows: Vec<(&str, &str)> = listed
            .iter()
            .map(|s| (s.session_id.as_str(), s.preview.as_str()))
            .collect();
        assert_eq!(
            rows,
            [
                (KEPT, "stored only"),
                (SHARED, "stored copy"),
                (HARNESS_ONLY, "harness only")
            ]
        );
        assert_eq!(
            listed[0].title.as_deref(),
            Some(format!("title {KEPT}").as_str())
        );
        assert_eq!(listed[0].message_count, 1);
    }

    #[test]
    fn a_conversation_only_the_harness_holds_is_read_from_its_files() {
        let dir = tempfile::tempdir().unwrap();
        harness_file(
            dir.path(),
            HARNESS_ONLY,
            "harness only",
            "2026-12-01T10:00:00.000Z",
        );

        let transcript = get_conversation_in(dir.path(), "demo", HARNESS_ONLY).unwrap();

        assert_eq!(transcript.messages.len(), 1);
        assert_eq!(transcript.messages[0].content, "harness only");
        assert!(get_conversation_in(dir.path(), "demo", SHARED).is_err());
    }

    #[test]
    fn deleting_a_conversation_removes_the_stored_copy_and_the_harness_file() {
        let dir = tempfile::tempdir().unwrap();
        store(
            dir.path(),
            SHARED,
            vec![message(
                HistoryRole::User,
                "stored copy",
                "2026-12-02T10:00:00.000Z",
            )],
        );
        harness_file(
            dir.path(),
            SHARED,
            "harness copy",
            "2026-12-02T10:00:00.000Z",
        );

        delete_conversation_in(dir.path(), "demo", SHARED).unwrap();

        assert!(list_conversations_in(dir.path(), "demo")
            .unwrap()
            .is_empty());
        assert!(get_conversation_in(dir.path(), "demo", SHARED).is_err());
    }

    #[test]
    fn a_failed_delete_of_the_harness_file_leaves_no_stored_copy_without_its_transcript() {
        let dir = tempfile::tempdir().unwrap();
        store(
            dir.path(),
            SHARED,
            vec![message(
                HistoryRole::User,
                "stored copy",
                "2026-12-02T10:00:00.000Z",
            )],
        );
        let blocked = claude_code_sessions_dir(dir.path(), "demo").join(format!("{SHARED}.jsonl"));
        std::fs::create_dir_all(blocked.join("inner")).unwrap();

        assert!(delete_conversation_in(dir.path(), "demo", SHARED).is_err());

        assert!(blocked.is_dir());
        assert!(matches!(
            ChatHistory::open(dir.path(), "demo").unwrap().read(SHARED),
            Err(HistoryError::NotFound)
        ));
    }

    #[test]
    fn conversation_message_fields_match_ts_mirror() {
        let ts = include_str!("../../src/src/app/models/chat.ts");
        let message = ConversationMessage {
            role: "assistant".to_string(),
            content: String::new(),
            blocks: Some(Vec::new()),
            timestamp: None,
            uuid: Some("msg_1".to_string()),
            model: Some("claude-a".to_string()),
            usage: Some(TurnUsage::default()),
            response_ids: Some(vec!["msg_1".to_string()]),
        };
        let ts_fields: Vec<&str> = crate::ts_mirror::ts_interface_fields(ts, "ConversationMessage")
            .into_iter()
            .map(|f| f.trim_end_matches('?'))
            .collect();
        assert_eq!(crate::ts_mirror::rust_fields(&message), ts_fields);
    }

    #[test]
    fn subagent_call_fields_match_ts_mirror() {
        let ts = include_str!("../../src/src/app/models/chat.ts");
        let call = SubagentCall {
            tool_id: String::new(),
            tool_name: String::new(),
            kind: ToolKind::TaskList,
            input: ToolInput::from(NormalizedToolInput::TaskList),
        };
        assert_eq!(
            crate::ts_mirror::rust_fields(&call),
            crate::ts_mirror::ts_interface_fields(ts, "SubagentCall")
        );
    }

    #[test]
    fn history_tool_use_fields_match_ts_mirror() {
        let ts = include_str!("../../src/src/app/models/state-tree.ts");
        let block = MessageBlock::ToolUse {
            tool_id: "toolu_1".to_string(),
            tool_name: "Read".to_string(),
            tool_kind: ToolKind::TaskList,
            input: ToolInput::from(NormalizedToolInput::TaskList),
            result: None,
            is_error: false,
            activities: Vec::new(),
        };
        let mut expected: Vec<&str> = crate::ts_mirror::ts_interface_fields(ts, "ToolUseState");
        expected.push("type");
        expected.push("activities");
        expected.sort_unstable();
        assert_eq!(crate::ts_mirror::rust_fields(&block), expected);
        assert!(
            include_str!("../../src/src/app/models/chat.ts")
                .contains("  activities: readonly SubagentCall[];"),
            "HistoryToolUse must declare the activities of a subagent call"
        );
    }

    #[test]
    fn history_message_block_variants_match_ts_mirror() {
        let ts = include_str!("../../src/src/app/models/chat.ts");
        let samples = [
            MessageBlock::Text {
                content: String::new(),
            },
            MessageBlock::Thinking {
                content: String::new(),
            },
            MessageBlock::Error {
                content: String::new(),
            },
            MessageBlock::ControlChip {
                command: String::new(),
                argument: String::new(),
            },
            MessageBlock::TurnOrigin {
                origin: TurnOrigin::Scheduled,
            },
            MessageBlock::ToolUse {
                tool_id: String::new(),
                tool_name: String::new(),
                tool_kind: ToolKind::TaskList,
                input: ToolInput::from(NormalizedToolInput::TaskList),
                result: None,
                is_error: false,
                activities: Vec::new(),
            },
        ];
        let union = crate::ts_mirror::ts_tagged_union(ts, "HistoryMessageBlock");
        assert_eq!(union.named, ["HistoryToolUse"]);
        let mut rust_tags = Vec::new();
        for sample in &samples {
            let json = serde_json::to_value(sample).unwrap();
            let tag = json["type"].as_str().unwrap().to_string();
            if tag == "tool_use" {
                assert!(ts.contains(
                    "export interface HistoryToolUse extends ToolUseState {\n  type: 'tool_use';"
                ));
            } else {
                assert_eq!(
                    union.inline.get(&tag),
                    Some(&crate::ts_mirror::rust_fields(sample)),
                    "HistoryMessageBlock member `{tag}` must carry the fields of the Rust variant"
                );
            }
            rust_tags.push(tag);
        }
        let mut ts_tags: Vec<String> = union.inline.keys().cloned().collect();
        ts_tags.push("tool_use".to_string());
        ts_tags.sort_unstable();
        rust_tags.sort_unstable();
        assert_eq!(rust_tags, ts_tags);
    }

    #[test]
    fn conversation_summary_fields_match_ts_mirror() {
        let ts = include_str!("../../src/src/app/models/chat.ts");
        let summary = ConversationSummary {
            session_id: "s1".to_string(),
            timestamp: None,
            title: None,
            preview: String::new(),
            message_count: 0,
        };
        assert_eq!(
            crate::ts_mirror::rust_fields(&summary),
            crate::ts_mirror::ts_interface_fields(ts, "ConversationSummary")
        );
    }

    #[test]
    fn a_legacy_conversation_is_read_tokenized_and_detokenized_only_in_the_returned_copy() {
        use speedwave_pii_engine::{compile_policy_v3, default_policy_json, scan_text, EngineKey};

        let tmp = tempfile::tempdir().unwrap();
        let dir = claude_code_sessions_dir(tmp.path(), "proj");
        std::fs::create_dir_all(&dir).unwrap();
        let id = "abcdef01-2345-6789-abcd-ef0123456789";

        speedwave_runtime::api::pii_key::ensure_project_key_in(tmp.path(), "proj").unwrap();
        let key_bytes =
            speedwave_runtime::api::pii_key::read_project_key_in(tmp.path(), "proj").unwrap();
        let key = EngineKey::from_bytes(key_bytes);
        let policy = compile_policy_v3(&default_policy_json()).unwrap();
        let tokenized = scan_text(&policy, &key, "contact jan@example.com")
            .unwrap()
            .text;
        assert!(
            tokenized.contains("TOKEN_"),
            "fixture must actually tokenize"
        );

        let line =
            format!(r#"{{"type":"user","message":{{"role":"user","content":"{tokenized}"}}}}"#);
        std::fs::write(dir.join(format!("{id}.jsonl")), &line).unwrap();

        let mut transcript = get_conversation_in(tmp.path(), "proj", id).unwrap();
        assert!(
            transcript.messages[0].content.contains("TOKEN_"),
            "the legacy read must return the tokenized source as-is"
        );

        crate::pii_display::detokenize_transcript(
            &mut transcript,
            &crate::pii_display::DisplayPolicy::new(Some(key), Vec::new()),
        );
        assert_eq!(transcript.messages[0].content, "contact jan@example.com");

        let raw = std::fs::read_to_string(dir.join(format!("{id}.jsonl"))).unwrap();
        assert!(
            raw.contains("TOKEN_"),
            "source JSONL must never be rewritten with a detokenized value"
        );
    }
}
