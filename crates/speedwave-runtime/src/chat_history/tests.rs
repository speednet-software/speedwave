#![expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]

use super::*;
use crate::harness_session::{StreamEvent, ToolInput};
use speedwave_harness_protocol::{
    HistoryBlock, HistoryRole, NormalizedToolInput, ToolKind, TurnUsage,
};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

const CLAUDE: &str = "claude-code";
const FIRST: &str = "11111111-1111-4111-8111-111111111111";
const SECOND: &str = "22222222-2222-4222-8222-222222222222";
const THIRD: &str = "33333333-3333-4333-8333-333333333333";

fn history(dir: &tempfile::TempDir) -> ChatHistory {
    ChatHistory::open(dir.path(), "demo").unwrap()
}

fn user(text: &str, uuid: Option<&str>) -> HistoryMessage {
    HistoryMessage {
        role: HistoryRole::User,
        content: text.to_string(),
        blocks: Some(vec![HistoryBlock::Text {
            content: text.to_string(),
        }]),
        timestamp: Some("2026-12-01T10:00:00.000Z".to_string()),
        uuid: uuid.map(str::to_string),
        model: None,
        usage: None,
        response_ids: None,
    }
}

fn assistant(text: &str, uuid: &str) -> HistoryMessage {
    HistoryMessage {
        role: HistoryRole::Assistant,
        content: text.to_string(),
        blocks: Some(vec![HistoryBlock::Text {
            content: text.to_string(),
        }]),
        timestamp: Some("2026-12-01T10:00:05.000Z".to_string()),
        uuid: Some(uuid.to_string()),
        model: Some("claude-sonnet-4-5".to_string()),
        usage: None,
        response_ids: Some(vec![uuid.to_string()]),
    }
}

#[derive(Clone, Default)]
struct FakeExporter {
    sessions: Arc<HashMap<String, Vec<HistoryMessage>>>,
    failure: Option<ExportError>,
    calls: Arc<AtomicUsize>,
}

impl FakeExporter {
    fn with(sessions: &[(&str, Vec<HistoryMessage>)]) -> Self {
        Self {
            sessions: Arc::new(
                sessions
                    .iter()
                    .map(|(id, messages)| (id.to_string(), messages.clone()))
                    .collect(),
            ),
            ..Self::default()
        }
    }

    fn failing(failure: ExportError) -> Self {
        Self {
            failure: Some(failure),
            ..Self::default()
        }
    }

    fn exports(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl HistoryExport for FakeExporter {
    fn export_history(&self, session_id: &str) -> Result<Vec<HistoryMessage>, ExportError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        match &self.failure {
            Some(failure) => Err(failure.clone()),
            None => self
                .sessions
                .get(session_id)
                .cloned()
                .ok_or_else(|| ExportError::Failed("not found".to_string())),
        }
    }
}

fn pair(model: &str) -> ConversationPair {
    pair_of(CLAUDE, model)
}

fn pair_of(harness: &str, model: &str) -> ConversationPair {
    serde_json::from_value(serde_json::json!({
        "harness": harness,
        "model": model,
        "configuration_id": "openrouter",
        "context_tokens": 8192,
    }))
    .unwrap()
}

fn start(resume: Option<ResumeFrom>) -> SessionStart {
    SessionStart {
        pair: pair("vendor/x"),
        resume,
    }
}

fn resume_of(id: &str, at: Option<&str>) -> Option<ResumeFrom> {
    Some(ResumeFrom {
        session_id: id.to_string(),
        at_message: at.map(str::to_string),
        title: Some("Earlier title".to_string()),
    })
}

fn init(session: &str) -> StreamEvent {
    StreamEvent::SystemInit {
        model: "claude-sonnet-4-5".to_string(),
        session_id: Some(session.to_string()),
        slash_commands: None,
    }
}

fn text(content: &str) -> StreamEvent {
    StreamEvent::Text {
        content: content.to_string(),
    }
}

fn turn_end(session: &str, assistant_uuid: &str) -> StreamEvent {
    StreamEvent::Result {
        session_id: session.to_string(),
        total_cost: None,
        usage: None,
        result_text: None,
        context_window_size: None,
        assistant_uuid: Some(assistant_uuid.to_string()),
        turn_usage: Some(TurnUsage {
            input_tokens: 10,
            output_tokens: 20,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
        }),
        turn_cost: None,
        model: Some("claude-sonnet-4-5".to_string()),
        context_usage: None,
        response_ids: vec![assistant_uuid.to_string()],
    }
}

fn record_turn(recorder: &Recorder, session: &str, question: &str, answer: &str, uuid: &str) {
    recorder.record_user_message(question);
    recorder.record(&StreamEvent::UserMessageCommit {
        uuid: format!("user-{uuid}"),
    });
    recorder.record(&init(session));
    recorder.record(&text(&answer[..answer.len() / 2]));
    recorder.record(&text(&answer[answer.len() / 2..]));
    recorder.record(&turn_end(session, uuid));
}

#[test]
fn a_recorded_turn_is_listed_and_read_back() {
    let dir = tempfile::tempdir().unwrap();
    let history = history(&dir);
    let recorder = history.begin_session(start(None), Box::new(FakeExporter::default()));
    recorder.record_user_message("How do I list files?");
    recorder.record(&StreamEvent::UserMessageCommit {
        uuid: "u1".to_string(),
    });
    recorder.record(&init(FIRST));
    recorder.record(&StreamEvent::Thinking {
        content: "hmm".to_string(),
    });
    recorder.record(&text("Run "));
    recorder.record(&text("ls."));
    recorder.record(&StreamEvent::ToolStart {
        tool_id: "t1".to_string(),
        tool_name: "Bash".to_string(),
        kind: ToolKind::Bash,
    });
    recorder.record(&StreamEvent::ToolInputComplete {
        tool_id: "t1".to_string(),
        input: ToolInput::from(NormalizedToolInput::Bash {
            command: "ls".to_string(),
        }),
    });
    recorder.record(&StreamEvent::ToolResult {
        tool_id: "t1".to_string(),
        content: "a.txt".to_string(),
        is_error: false,
    });
    recorder.record(&turn_end(FIRST, "resp-1"));

    let listed = history.list().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].session_id, FIRST);
    assert_eq!(listed[0].preview, "How do I list files?");
    assert_eq!(listed[0].message_count, 2);
    assert_eq!(listed[0].harness.as_deref(), Some(CLAUDE));
    assert_eq!(listed[0].model.as_deref(), Some("claude-sonnet-4-5"));

    let conversation = history.read(FIRST).unwrap();
    assert_eq!(conversation.skipped_lines, 0);
    let [first, second] = conversation.messages.as_slice() else {
        panic!("two messages expected");
    };
    assert_eq!(first.role, HistoryRole::User);
    assert_eq!(first.uuid.as_deref(), Some("u1"));
    assert_eq!(second.role, HistoryRole::Assistant);
    assert_eq!(second.uuid.as_deref(), Some("resp-1"));
    assert_eq!(second.usage.map(|u| u.output_tokens), Some(20));
    assert_eq!(
        second.response_ids.as_deref(),
        Some(&["resp-1".to_string()][..])
    );
    let blocks = second.blocks.as_deref().unwrap();
    assert!(matches!(&blocks[0], HistoryBlock::Thinking { content } if content == "hmm"));
    assert!(matches!(&blocks[1], HistoryBlock::Text { content } if content == "Run ls."));
    assert!(matches!(
        &blocks[2],
        HistoryBlock::ToolUse {
            kind: ToolKind::Bash,
            input: NormalizedToolInput::Bash { command },
            result: Some(result),
            is_error: false,
            ..
        } if command == "ls" && result == "a.txt"
    ));
}

#[test]
fn a_tool_keeps_the_kind_it_started_with_when_its_input_turns_out_generic() {
    let dir = tempfile::tempdir().unwrap();
    let history = history(&dir);
    let recorder = history.begin_session(start(None), Box::new(FakeExporter::default()));
    recorder.record_user_message("run it");
    recorder.record(&init(FIRST));
    recorder.record(&StreamEvent::ToolStart {
        tool_id: "w1".to_string(),
        tool_name: "Workflow".to_string(),
        kind: ToolKind::Workflow,
    });
    recorder.record(&StreamEvent::ToolInputComplete {
        tool_id: "w1".to_string(),
        input: ToolInput::from(NormalizedToolInput::Generic {
            raw_json: "{\"unusable\":true}".to_string(),
        }),
    });
    recorder.record(&turn_end(FIRST, "resp-1"));

    let conversation = history.read(FIRST).unwrap();

    let blocks = conversation.messages[1].blocks.as_deref().unwrap();
    assert!(matches!(
        &blocks[0],
        HistoryBlock::ToolUse {
            kind: ToolKind::Workflow,
            input: NormalizedToolInput::Generic { .. },
            ..
        }
    ));
}

#[test]
fn turns_append_and_a_subagent_call_lands_on_its_tool() {
    let dir = tempfile::tempdir().unwrap();
    let history = history(&dir);
    let recorder = history.begin_session(start(None), Box::new(FakeExporter::default()));
    record_turn(&recorder, FIRST, "one", "first answer", "r1");
    recorder.record_user_message("two");
    recorder.record(&StreamEvent::ToolStart {
        tool_id: "agent".to_string(),
        tool_name: "Task".to_string(),
        kind: ToolKind::Agent,
    });
    recorder.record(&StreamEvent::SubagentActivity {
        parent_tool_id: "agent".to_string(),
        tool_id: "inner".to_string(),
        tool_name: "Read".to_string(),
        kind: ToolKind::Read,
        input: ToolInput::from(NormalizedToolInput::Read {
            file_path: "a".to_string(),
            offset: None,
            limit: None,
        }),
    });
    recorder.record(&turn_end(FIRST, "r2"));

    let conversation = history.read(FIRST).unwrap();
    assert_eq!(conversation.messages.len(), 4);
    let blocks = conversation.messages[3].blocks.as_deref().unwrap();
    assert!(matches!(
        &blocks[0],
        HistoryBlock::ToolUse { activities, .. } if activities.len() == 1
    ));
}

#[test]
fn an_interrupted_turn_is_written_by_finish_turn() {
    let dir = tempfile::tempdir().unwrap();
    let history = history(&dir);
    let recorder = history.begin_session(start(None), Box::new(FakeExporter::default()));
    recorder.record_user_message("question");
    recorder.record(&init(FIRST));
    recorder.record(&text("half an answ"));
    assert!(history.list().unwrap().is_empty());

    recorder.finish_turn();

    assert_eq!(history.read(FIRST).unwrap().messages.len(), 2);
}

#[test]
fn control_chips_and_self_started_turns_are_markers_that_are_not_counted() {
    let dir = tempfile::tempdir().unwrap();
    let history = history(&dir);
    let recorder = history.begin_session(start(None), Box::new(FakeExporter::default()));
    recorder.record_user_message("hello");
    recorder.record(&init(FIRST));
    recorder.record(&StreamEvent::ControlChip {
        command: "model".to_string(),
        argument: "opus".to_string(),
        uuid: None,
    });
    recorder.record(&StreamEvent::TurnStarted {
        origin: speedwave_harness_protocol::TurnOrigin::Scheduled,
    });
    recorder.record(&text("reply"));
    recorder.record(&turn_end(FIRST, "r1"));

    let conversation = history.read(FIRST).unwrap();
    assert_eq!(conversation.messages.len(), 4);
    assert_eq!(conversation.summary.message_count, 2);
}

#[test]
fn a_conversation_without_messages_and_a_lone_slash_are_not_listed() {
    let dir = tempfile::tempdir().unwrap();
    let history = history(&dir);
    let recorder = history.begin_session(start(None), Box::new(FakeExporter::default()));
    recorder.record_user_message("/");
    recorder.record(&init(FIRST));
    recorder.record(&StreamEvent::ControlChip {
        command: "clear".to_string(),
        argument: String::new(),
        uuid: None,
    });
    recorder.finish_turn();

    assert!(history.contains(FIRST));
    assert!(history.list().unwrap().is_empty());
}

#[test]
fn the_title_is_kept_before_and_after_the_first_write() {
    let dir = tempfile::tempdir().unwrap();
    let history = history(&dir);
    let recorder = history.begin_session(start(None), Box::new(FakeExporter::default()));
    recorder.set_title("  Listing files  ");
    record_turn(&recorder, FIRST, "question", "answer text", "r1");
    assert_eq!(
        history.list().unwrap()[0].title.as_deref(),
        Some("Listing files")
    );

    recorder.set_title("Renamed");

    assert_eq!(history.list().unwrap()[0].title.as_deref(), Some("Renamed"));
}

#[test]
fn the_list_is_newest_first_and_delete_removes_one() {
    let dir = tempfile::tempdir().unwrap();
    let history = history(&dir);
    let old = history.begin_session(start(None), Box::new(FakeExporter::default()));
    let new = history.begin_session(start(None), Box::new(FakeExporter::default()));
    old.record_user_message("old");
    old.record(&init(FIRST));
    old.record(&text("a"));
    old.record(&turn_end(FIRST, "r1"));
    new.record_user_message("new");
    new.record(&init(SECOND));
    new.record(&text("b"));
    new.record(&turn_end(SECOND, "r2"));
    history.import_legacy(
        CLAUDE,
        &[LegacySession {
            session_id: THIRD.to_string(),
            title: None,
        }],
        &FakeExporter::with(&[(THIRD, vec![user("ancient", None), assistant("x", "r0")])]),
        &|| true,
    );

    let ids: Vec<String> = history
        .list()
        .unwrap()
        .into_iter()
        .map(|s| s.session_id)
        .collect();
    assert_eq!(ids.len(), 3);
    assert_eq!(ids.last().map(String::as_str), Some(THIRD));

    history.delete(FIRST).unwrap();
    history.delete(FIRST).unwrap();
    assert!(!history.contains(FIRST));
    assert_eq!(history.list().unwrap().len(), 2);
    assert!(matches!(history.read(FIRST), Err(HistoryError::NotFound)));
}

#[test]
fn a_damaged_file_gives_the_messages_that_can_be_read() {
    let dir = tempfile::tempdir().unwrap();
    let history = history(&dir);
    let recorder = history.begin_session(start(None), Box::new(FakeExporter::default()));
    record_turn(&recorder, FIRST, "question", "answer text", "r1");
    let path = dir
        .path()
        .join("chat-history")
        .join("demo")
        .join(format!("{FIRST}.jsonl"));
    let stored = std::fs::read_to_string(&path).unwrap();
    let mut damaged: Vec<&str> = stored.lines().collect();
    damaged.insert(1, "{not json");
    let mut bytes = damaged.join("\n").into_bytes();
    bytes.extend_from_slice(b"\n\xff\xfe broken utf8\n{\"line\":\"message\",\"role\":\"us");
    std::fs::write(&path, bytes).unwrap();

    let conversation = history.read(FIRST).unwrap();

    assert_eq!(conversation.messages.len(), 2);
    assert_eq!(conversation.skipped_lines, 3);
    assert_eq!(conversation.summary.session_id, FIRST);
    assert_eq!(history.list().unwrap().len(), 1);
}

#[test]
fn a_file_without_a_header_is_listed_from_its_messages() {
    let dir = tempfile::tempdir().unwrap();
    let history = history(&dir);
    let recorder = history.begin_session(start(None), Box::new(FakeExporter::default()));
    record_turn(&recorder, FIRST, "question", "answer text", "r1");
    let path = dir
        .path()
        .join("chat-history")
        .join("demo")
        .join(format!("{FIRST}.jsonl"));
    let stored = std::fs::read_to_string(&path).unwrap();
    let without_header: Vec<&str> = stored.lines().skip(1).collect();
    std::fs::write(&path, without_header.join("\n")).unwrap();

    let listed = history.list().unwrap();

    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].preview, "question");
    assert_eq!(listed[0].harness, None);
    assert_eq!(history.recorded(FIRST, None).unwrap().pair(), None);
}

#[test]
fn an_over_long_line_is_shortened_and_the_file_stays_within_its_limit() {
    let dir = tempfile::tempdir().unwrap();
    let history = history(&dir);
    let recorder = history.begin_session(start(None), Box::new(FakeExporter::default()));
    recorder.record_user_message("run it");
    recorder.record(&init(FIRST));
    recorder.record(&StreamEvent::ToolStart {
        tool_id: "t1".to_string(),
        tool_name: "Bash".to_string(),
        kind: ToolKind::Bash,
    });
    recorder.record(&StreamEvent::ToolResult {
        tool_id: "t1".to_string(),
        content: "x".repeat(3 * 1024 * 1024),
        is_error: false,
    });
    recorder.record(&turn_end(FIRST, "r1"));

    let conversation = history.read(FIRST).unwrap();

    assert_eq!(conversation.messages.len(), 2);
    let Some(HistoryBlock::ToolUse {
        result: Some(result),
        ..
    }) = conversation.messages[1].blocks.as_deref().unwrap().first()
    else {
        panic!("the tool call is expected");
    };
    assert!(result.len() < store::MAX_LINE_BYTES);
    assert!(result.ends_with("[truncated]"));
}

#[test]
fn the_oldest_messages_go_when_the_file_would_pass_its_limit() {
    let dir = tempfile::tempdir().unwrap();
    let history = history(&dir);
    let big = "y".repeat(400 * 1024);
    let messages: Vec<HistoryMessage> = (0..100)
        .map(|n| {
            if n % 2 == 0 {
                user(&format!("question {n} {big}"), None)
            } else {
                assistant(&format!("answer {n} {big}"), &format!("r{n}"))
            }
        })
        .collect();

    let report = history.import_legacy(
        CLAUDE,
        &[LegacySession {
            session_id: FIRST.to_string(),
            title: None,
        }],
        &FakeExporter::with(&[(FIRST, messages)]),
        &|| true,
    );

    assert_eq!(report.imported, 1);
    let size = std::fs::metadata(
        dir.path()
            .join("chat-history")
            .join("demo")
            .join(format!("{FIRST}.jsonl")),
    )
    .unwrap()
    .len();
    assert!(size <= store::MAX_FILE_BYTES as u64);
    let kept = history.read(FIRST).unwrap().messages;
    assert!(kept.len() < 100);
    assert!(kept.last().unwrap().content.starts_with("answer 99"));
}

#[test]
fn a_conversation_of_another_harness_is_not_resumed() {
    let dir = tempfile::tempdir().unwrap();
    let history = history(&dir);
    let recorder = history.begin_session(
        SessionStart {
            pair: pair_of("other", "vendor/x"),
            resume: None,
        },
        Box::new(FakeExporter::default()),
    );
    record_turn(&recorder, FIRST, "question", "answer text", "r1");

    let error = history.recorded(FIRST, None).unwrap_err();

    assert!(matches!(
        &error,
        HistoryError::HarnessMismatch { recorded, active } if recorded == "other" && active == CLAUDE
    ));
    assert!(error.to_string().contains("other"));
}

#[test]
fn a_conversation_the_history_does_not_hold_has_only_the_pair_its_tab_knows() {
    let dir = tempfile::tempdir().unwrap();
    let history = history(&dir);

    let unknown = history.recorded(FIRST, None).unwrap();
    let known = history.recorded(FIRST, Some(pair("vendor/x"))).unwrap();

    assert_eq!(unknown.session_id(), FIRST);
    assert_eq!(unknown.pair(), None);
    assert_eq!(known.pair(), Some(&pair("vendor/x")));
    assert!(matches!(
        history.recorded("../x", None),
        Err(HistoryError::InvalidId)
    ));
}

fn header_of(dir: &tempfile::TempDir, session: &str) -> (std::path::PathBuf, serde_json::Value) {
    let path = dir
        .path()
        .join(crate::consts::CHAT_HISTORY_SUBDIR)
        .join("demo")
        .join(format!("{session}.jsonl"));
    let stored = std::fs::read_to_string(&path).unwrap();
    let header = serde_json::from_str(stored.lines().next().unwrap()).unwrap();
    (path, header)
}

#[test]
fn a_conversation_keeps_the_pair_it_ran_on_after_its_tab_is_gone() {
    let dir = tempfile::tempdir().unwrap();
    let recorder = history(&dir).begin_session(start(None), Box::new(FakeExporter::default()));
    record_turn(&recorder, FIRST, "question", "answer text", "r1");
    drop(recorder);

    let recorded = history(&dir).recorded(FIRST, None).unwrap();

    assert_eq!(recorded.pair(), Some(&pair("vendor/x")));
}

#[test]
fn a_switch_after_the_last_turn_is_recorded_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let recorder = history(&dir).begin_session(start(None), Box::new(FakeExporter::default()));
    record_turn(&recorder, FIRST, "question", "answer text", "r1");

    recorder.record_pair(pair("vendor/y"));

    let recorded = history(&dir).recorded(FIRST, None).unwrap();
    assert_eq!(recorded.pair(), Some(&pair("vendor/y")));
}

#[test]
fn a_conversation_from_before_the_pair_was_recorded_gets_one_when_it_goes_on() {
    let dir = tempfile::tempdir().unwrap();
    let history = history(&dir);
    history.import_legacy(
        CLAUDE,
        &[LegacySession {
            session_id: FIRST.to_string(),
            title: None,
        }],
        &FakeExporter::with(&[(FIRST, vec![user("earlier", None)])]),
        &|| true,
    );
    let before = history.recorded(FIRST, None).unwrap();

    let _recorder = history.begin_session(
        start(resume_of(FIRST, None)),
        Box::new(FakeExporter::default()),
    );

    assert_eq!(before.pair(), None);
    let after = history.recorded(FIRST, None).unwrap();
    assert_eq!(after.pair(), Some(&pair("vendor/x")));
}

#[test]
fn a_stored_pair_that_is_not_valid_counts_as_never_recorded_and_the_conversation_stays() {
    let dir = tempfile::tempdir().unwrap();
    let recorder = history(&dir).begin_session(start(None), Box::new(FakeExporter::default()));
    record_turn(&recorder, FIRST, "question", "answer text", "r1");
    drop(recorder);
    let (path, mut header) = header_of(&dir, FIRST);
    let messages: String = std::fs::read_to_string(&path)
        .unwrap()
        .lines()
        .skip(1)
        .map(|line| format!("{line}\n"))
        .collect();

    for invalid in [
        serde_json::json!(7),
        serde_json::json!({"harness": "", "configuration_id": "openrouter"}),
        serde_json::json!({"harness": CLAUDE, "configuration_id": "openrouter", "model": "--flag"}),
    ] {
        header["pair"] = invalid;
        std::fs::write(&path, format!("{header}\n{messages}")).unwrap();

        assert_eq!(history(&dir).recorded(FIRST, None).unwrap().pair(), None);
        assert_eq!(history(&dir).list().unwrap().len(), 1);
    }
}

#[test]
fn the_header_holds_the_pair_and_nothing_else_of_the_configuration() {
    let dir = tempfile::tempdir().unwrap();
    let recorder = history(&dir).begin_session(start(None), Box::new(FakeExporter::default()));
    record_turn(&recorder, FIRST, "question", "answer text", "r1");

    let (_, header) = header_of(&dir, FIRST);

    assert_eq!(
        header["pair"],
        serde_json::json!({
            "harness": CLAUDE,
            "model": "vendor/x",
            "configuration_id": "openrouter",
            "context_tokens": 8192,
        })
    );
}

#[test]
fn resuming_a_conversation_the_history_lacks_imports_it_before_recording() {
    let dir = tempfile::tempdir().unwrap();
    let history = history(&dir);
    let exporter = FakeExporter::with(&[(
        FIRST,
        vec![
            user("earlier question", Some("u0")),
            assistant("earlier answer", "r0"),
        ],
    )]);
    let recorder = history.begin_session(start(resume_of(FIRST, None)), Box::new(exporter.clone()));

    record_turn(&recorder, FIRST, "next question", "next answer", "r1");

    let conversation = history.read(FIRST).unwrap();
    assert_eq!(conversation.messages.len(), 4);
    assert_eq!(conversation.summary.title.as_deref(), Some("Earlier title"));
    assert_eq!(conversation.summary.preview, "earlier question");
    assert_eq!(exporter.exports(), 1);
}

#[test]
fn resuming_a_conversation_the_history_holds_does_not_export_it_again() {
    let dir = tempfile::tempdir().unwrap();
    let history = history(&dir);
    let exporter = FakeExporter::with(&[(FIRST, vec![user("q", None), assistant("a", "r0")])]);
    let first = history.begin_session(start(resume_of(FIRST, None)), Box::new(exporter.clone()));
    first.finish_turn();

    let second = history.begin_session(start(resume_of(FIRST, None)), Box::new(exporter.clone()));
    record_turn(&second, FIRST, "more", "answer text", "r1");

    assert_eq!(exporter.exports(), 1);
    assert_eq!(history.read(FIRST).unwrap().messages.len(), 4);
}

#[test]
fn a_session_whose_resume_cannot_be_imported_is_not_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let history = history(&dir);
    let recorder = history.begin_session(
        start(resume_of(FIRST, None)),
        Box::new(FakeExporter::failing(ExportError::Failed(
            "unreadable".to_string(),
        ))),
    );

    record_turn(&recorder, FIRST, "question", "answer text", "r1");

    assert!(!history.contains(FIRST));
    assert!(history.list().unwrap().is_empty());
}

#[test]
fn resuming_from_a_message_drops_what_follows_it() {
    let dir = tempfile::tempdir().unwrap();
    let history = history(&dir);
    let exporter = FakeExporter::with(&[(
        FIRST,
        vec![
            user("one", Some("u1")),
            assistant("answer one", "r1"),
            user("two", Some("u2")),
            assistant("answer two", "r2"),
        ],
    )]);
    let recorder = history.begin_session(start(resume_of(FIRST, Some("u2"))), Box::new(exporter));

    recorder.record(&init(FIRST));
    recorder.record(&text("a fresh answer two"));
    recorder.record(&turn_end(FIRST, "r2b"));

    let contents: Vec<String> = history
        .read(FIRST)
        .unwrap()
        .messages
        .into_iter()
        .map(|m| m.content)
        .collect();
    assert_eq!(contents, ["one", "answer one", "two", "a fresh answer two"]);
}

#[test]
fn an_unknown_message_to_resume_from_drops_the_stored_copy_and_stops_recording() {
    let dir = tempfile::tempdir().unwrap();
    let history = history(&dir);
    let exporter =
        FakeExporter::with(&[(FIRST, vec![user("one", Some("u1")), assistant("a", "r1")])]);
    let recorder =
        history.begin_session(start(resume_of(FIRST, Some("missing"))), Box::new(exporter));

    record_turn(&recorder, FIRST, "next", "answer text", "r2");

    assert!(!history.contains(FIRST));
}

#[test]
fn a_resumed_conversation_that_continues_under_a_new_id_keeps_its_earlier_messages() {
    let dir = tempfile::tempdir().unwrap();
    let history = history(&dir);
    let exporter =
        FakeExporter::with(&[(FIRST, vec![user("one", Some("u1")), assistant("a", "r1")])]);
    let recorder = history.begin_session(start(resume_of(FIRST, None)), Box::new(exporter));

    record_turn(&recorder, SECOND, "two", "answer text", "r2");

    assert_eq!(history.read(SECOND).unwrap().messages.len(), 4);
    assert_eq!(history.read(FIRST).unwrap().messages.len(), 2);
}

fn legacy(ids: &[&str]) -> Vec<LegacySession> {
    ids.iter()
        .map(|id| LegacySession {
            session_id: id.to_string(),
            title: Some(format!("title of {id}")),
        })
        .collect()
}

#[test]
fn importing_twice_stores_each_conversation_once() {
    let dir = tempfile::tempdir().unwrap();
    let history = history(&dir);
    let exporter = FakeExporter::with(&[
        (FIRST, vec![user("one", None), assistant("a", "r1")]),
        (SECOND, vec![user("two", None), assistant("b", "r2")]),
    ]);
    let sessions = legacy(&[FIRST, SECOND]);

    let first = history.import_legacy(CLAUDE, &sessions, &exporter, &|| true);
    let second = history.import_legacy(CLAUDE, &sessions, &exporter, &|| true);

    assert_eq!((first.imported, first.skipped, first.failed), (2, 0, 0));
    assert_eq!((second.imported, second.skipped, second.failed), (0, 2, 0));
    assert_eq!(exporter.exports(), 2);
    let listed = history.list().unwrap();
    assert_eq!(listed.len(), 2);
    assert!(listed
        .iter()
        .all(|s| s.title.as_deref().unwrap().starts_with("title of")));
    assert_eq!(listed[0].harness.as_deref(), Some(CLAUDE));
}

#[test]
fn an_interrupted_import_continues_with_what_is_missing() {
    let dir = tempfile::tempdir().unwrap();
    let history = history(&dir);
    let exporter = FakeExporter::with(&[
        (FIRST, vec![user("one", None), assistant("a", "r1")]),
        (SECOND, vec![user("two", None), assistant("b", "r2")]),
    ]);
    let sessions = legacy(&[FIRST, SECOND]);
    let allowed = AtomicUsize::new(1);
    let stop_after_one = || allowed.fetch_sub(1, Ordering::SeqCst) > 0;

    let interrupted = history.import_legacy(CLAUDE, &sessions, &exporter, &stop_after_one);
    let resumed = history.import_legacy(CLAUDE, &sessions, &exporter, &|| true);

    assert!(interrupted.stopped_early);
    assert_eq!(interrupted.imported, 1);
    assert_eq!((resumed.imported, resumed.skipped), (1, 1));
    assert_eq!(history.list().unwrap().len(), 2);
}

#[test]
fn an_import_skips_a_conversation_that_cannot_be_exported_and_stops_when_the_harness_is_gone() {
    let dir = tempfile::tempdir().unwrap();
    let history = history(&dir);
    let sessions = legacy(&[FIRST, SECOND]);

    let unreadable = history.import_legacy(
        CLAUDE,
        &sessions,
        &FakeExporter::failing(ExportError::Failed("unreadable".to_string())),
        &|| true,
    );
    let gone = history.import_legacy(
        CLAUDE,
        &sessions,
        &FakeExporter::failing(ExportError::Unavailable("ended".to_string())),
        &|| true,
    );

    assert_eq!((unreadable.failed, unreadable.stopped_early), (2, false));
    assert_eq!((gone.failed, gone.stopped_early), (0, true));
    assert!(history.list().unwrap().is_empty());
}

#[test]
fn an_exported_conversation_with_no_messages_is_not_stored() {
    let dir = tempfile::tempdir().unwrap();
    let history = history(&dir);

    let report = history.import_legacy(
        CLAUDE,
        &legacy(&[FIRST]),
        &FakeExporter::with(&[(FIRST, Vec::new())]),
        &|| true,
    );

    assert_eq!((report.imported, report.skipped), (0, 1));
    assert!(!history.contains(FIRST));
}

#[test]
fn an_export_failure_is_described_without_the_text_the_adapter_sent() {
    for error in [
        ExportError::Unavailable("SENTINEL-997-unavailable".to_string()),
        ExportError::Failed("SENTINEL-997-failed".to_string()),
    ] {
        let text = import::export_failure_text(&error);

        assert!(!text.contains("SENTINEL-997"), "{text}");
        assert!(!text.is_empty());
    }
}

#[test]
fn ids_and_projects_that_could_name_a_path_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let history = history(&dir);

    for id in [
        "", "..", "a/b", "a\\b", "a:b", "a.b", "con", "NUL", "com1", "Lpt9",
    ] {
        assert!(
            matches!(history.read(id), Err(HistoryError::InvalidId)),
            "{id}"
        );
        assert!(
            matches!(history.delete(id), Err(HistoryError::InvalidId)),
            "{id}"
        );
    }
    assert!(ChatHistory::open(dir.path(), "../x").is_err());
}

#[cfg(unix)]
#[test]
fn the_history_is_owner_only() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let history = history(&dir);
    let recorder = history.begin_session(start(None), Box::new(FakeExporter::default()));
    record_turn(&recorder, FIRST, "question", "answer text", "r1");
    let project_dir = dir.path().join("chat-history").join("demo");

    let mode =
        |path: &std::path::Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;

    assert_eq!(mode(&dir.path().join("chat-history")), 0o700);
    assert_eq!(mode(&project_dir), 0o700);
    assert_eq!(mode(&project_dir.join(format!("{FIRST}.jsonl"))), 0o600);
}

#[test]
fn a_message_that_did_not_reach_the_harness_can_be_taken_back() {
    let dir = tempfile::tempdir().unwrap();
    let history = history(&dir);
    let recorder = history.begin_session(start(None), Box::new(FakeExporter::default()));
    recorder.record_user_message("sent");
    recorder.record(&init(FIRST));
    recorder.record(&text("reply"));
    recorder.record(&turn_end(FIRST, "r1"));
    recorder.record_user_message("never delivered");

    recorder.forget_last_user_message();
    recorder.finish_turn();

    let contents: Vec<String> = history
        .read(FIRST)
        .unwrap()
        .messages
        .into_iter()
        .map(|m| m.content)
        .collect();
    assert_eq!(contents, ["sent", "reply"]);
}

#[cfg(unix)]
#[test]
fn a_header_is_not_read_from_a_file_that_is_not_a_regular_one() {
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    let history = history(&dir);
    let recorder = history.begin_session(
        SessionStart {
            pair: pair_of("other", "vendor/x"),
            resume: None,
        },
        Box::new(FakeExporter::default()),
    );
    record_turn(&recorder, FIRST, "question", "answer text", "r1");
    drop(recorder);
    let path = dir
        .path()
        .join(crate::consts::CHAT_HISTORY_SUBDIR)
        .join("demo")
        .join(format!("{FIRST}.jsonl"));
    let content = std::fs::read(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    rustix::fs::mknodat(
        rustix::fs::CWD,
        &path,
        rustix::fs::FileType::Fifo,
        rustix::fs::Mode::from_raw_mode(0o600),
        0,
    )
    .unwrap();
    let feeder_path = path.clone();
    std::thread::spawn(move || {
        while let Ok(mut fifo) = std::fs::OpenOptions::new().write(true).open(&feeder_path) {
            let _ = fifo.write_all(&content);
        }
    });

    let outcome = history.recorded(FIRST, None);
    std::fs::remove_file(&path).unwrap();

    outcome.unwrap();
}

#[cfg(unix)]
#[test]
fn a_fifo_in_the_history_directory_is_not_opened() {
    let dir = tempfile::tempdir().unwrap();
    let history = history(&dir);
    let recorder = history.begin_session(start(None), Box::new(FakeExporter::default()));
    record_turn(&recorder, FIRST, "question", "answer text", "r1");
    drop(recorder);
    let path = dir
        .path()
        .join(crate::consts::CHAT_HISTORY_SUBDIR)
        .join("demo")
        .join(format!("{FIRST}.jsonl"));
    std::fs::remove_file(&path).unwrap();
    rustix::fs::mknodat(
        rustix::fs::CWD,
        &path,
        rustix::fs::FileType::Fifo,
        rustix::fs::Mode::from_raw_mode(0o600),
        0,
    )
    .unwrap();
    let (done, finished) = std::sync::mpsc::channel();

    std::thread::spawn(move || {
        let outcome = (
            history.recorded(FIRST, None).is_ok(),
            history.read(FIRST).is_err(),
        );
        let _ = done.send(outcome);
    });

    let outcome = finished.recv_timeout(std::time::Duration::from_secs(10));
    assert_eq!(outcome, Ok((true, true)), "the read blocked on the FIFO");
}
