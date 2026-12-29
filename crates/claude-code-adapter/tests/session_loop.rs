//! The adapter loop against a fake `claude` executable.

#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: panics on setup failure are acceptable"
)]

use serde_json::{json, Value};
use speedwave_claude_code_adapter::{run, Config, Timeouts};
use speedwave_harness_protocol::{
    encode_core_line, AdapterMessage, AdapterReader, ControlError, ControlQuery, ControlResult,
    CoreMessage, PermissionDecision, WireContentBlock, MAX_LINE_BYTES,
};
use std::io::{pipe, BufRead, BufReader, PipeWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::thread::JoinHandle;
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(20);
const SESSION: &str = "550e8400-e29b-41d4-a716-446655440000";

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

struct Loop {
    to_core: PipeWriter,
    from_adapter: Receiver<String>,
    reader: AdapterReader,
    work: tempfile::TempDir,
    done: Option<JoinHandle<std::io::Result<()>>>,
}

impl Loop {
    fn start(fake: Value, timeouts: Timeouts) -> Self {
        let work = tempfile::tempdir().unwrap();
        std::fs::write(work.path().join("fake-claude.json"), fake.to_string()).unwrap();
        let (input, to_core) = pipe().unwrap();
        let (adapter_out, output) = pipe().unwrap();
        let (lines, from_adapter) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(adapter_out).lines() {
                if lines.send(line.unwrap()).is_err() {
                    return;
                }
            }
        });
        let config = Config {
            claude_binary: PathBuf::from(env!("CARGO_BIN_EXE_fake-claude")),
            home: work.path().to_path_buf(),
            timeouts,
        };
        let done = std::thread::spawn(move || run(config, BufReader::new(input), output));
        Self {
            to_core,
            from_adapter,
            reader: AdapterReader::new(),
            work,
            done: Some(done),
        }
    }

    fn send(&mut self, message: &CoreMessage) {
        self.send_raw(encode_core_line(message).unwrap().as_bytes());
    }

    fn send_raw(&mut self, bytes: &[u8]) {
        self.to_core.write_all(bytes).unwrap();
        self.to_core.flush().unwrap();
    }

    fn next(&mut self) -> AdapterMessage {
        let line = self.from_adapter.recv_timeout(WAIT).expect("adapter line");
        self.reader.accept(&line).unwrap()
    }

    fn next_matching(&mut self, found: impl Fn(&AdapterMessage) -> bool) -> AdapterMessage {
        loop {
            let message = self.next();
            if found(&message) {
                return message;
            }
        }
    }

    fn start_session(&mut self, resume: Option<(&str, &str)>) {
        self.send(&CoreMessage::StartSession {
            model: Some("claude-sonnet-4-5".to_string()),
            effort: Some("high".to_string()),
            resume_session_id: resume.map(|(session, _)| session.to_string()),
            resume_at_message: resume.map(|(_, message)| message.to_string()),
            working_dir: self.work.path().to_str().unwrap().to_string(),
        });
    }

    fn query(&mut self, request_id: &str, query: ControlQuery) -> ControlResult {
        self.send(&CoreMessage::ControlQuery {
            request_id: request_id.to_string(),
            query,
        });
        let wanted = request_id.to_string();
        match self.next_matching(|m| {
            matches!(m, AdapterMessage::ControlReply { request_id, .. } if *request_id == wanted)
        }) {
            AdapterMessage::ControlReply { result, .. } => result,
            _ => unreachable!(),
        }
    }

    fn recorded_stdin(&self) -> Vec<Value> {
        let text = std::fs::read_to_string(self.work.path().join("stdin.ndjson")).unwrap();
        text.lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    fn recorded_args(&self) -> Vec<String> {
        let text = std::fs::read_to_string(self.work.path().join("args.json")).unwrap();
        serde_json::from_str(&text).unwrap()
    }

    fn finish(mut self) {
        drop(self.to_core);
        self.done.take().unwrap().join().unwrap().unwrap();
    }
}

fn fast_timeouts() -> Timeouts {
    Timeouts {
        usage: Duration::from_millis(150),
        ..Timeouts::default()
    }
}

fn text(content: &str) -> CoreMessage {
    CoreMessage::UserMessage {
        blocks: vec![WireContentBlock::Text {
            text: content.to_string(),
        }],
    }
}

#[test]
fn ready_is_the_first_line_before_the_core_says_anything() {
    let mut session = Loop::start(json!({}), Timeouts::default());
    assert!(matches!(session.next(), AdapterMessage::Ready { .. }));
    session.finish();
}

#[test]
fn a_resumed_session_starts_claude_with_the_resume_arguments() {
    let mut session = Loop::start(json!({}), Timeouts::default());
    session.start_session(Some((SESSION, "msg-1")));
    session.query("r-1", ControlQuery::Initialize);

    let args = session.recorded_args();
    let at = |flag: &str| args.iter().position(|a| a == flag).unwrap();
    assert_eq!(args[at("--resume") + 1], SESSION);
    assert_eq!(args[at("--resume-session-at") + 1], "msg-1");
    assert_eq!(args[at("--model") + 1], "claude-sonnet-4-5");
    assert_eq!(args[at("--effort") + 1], "high");
    assert!(at("--resume") < at("--resume-session-at"));
    session.finish();
}

#[test]
fn a_user_message_goes_to_claude_and_the_turn_comes_back() {
    let fake = json!({ "turn": fixture("full_turn.ndjson") });
    let mut session = Loop::start(fake, Timeouts::default());
    session.start_session(None);
    session.send(&text("read the file"));

    let mut seen = Vec::new();
    let end = loop {
        let message = session.next();
        if matches!(message, AdapterMessage::TurnEnd { .. }) {
            break message;
        }
        seen.push(message);
    };
    assert!(seen
        .iter()
        .any(|m| matches!(m, AdapterMessage::Text { content } if content == "I'll read ")));
    assert!(seen
        .iter()
        .any(|m| matches!(m, AdapterMessage::ToolStart { tool_name, .. } if tool_name == "Read")));
    assert!(matches!(
        end,
        AdapterMessage::TurnEnd { session_id: Some(id), .. } if id == SESSION
    ));

    let user_line = &session.recorded_stdin()[0];
    assert_eq!(user_line["type"], "user");
    assert_eq!(user_line["message"]["content"][0]["text"], "read the file");

    session.send(&CoreMessage::CurrentSessionId {
        request_id: "r-2".to_string(),
    });
    let current = session.next_matching(|m| matches!(m, AdapterMessage::CurrentSession { .. }));
    assert_eq!(
        current,
        AdapterMessage::CurrentSession {
            request_id: "r-2".to_string(),
            session_id: Some(SESSION.to_string()),
        }
    );
    session.finish();
}

#[test]
fn a_control_query_is_answered_and_an_unanswered_one_times_out() {
    let fake = json!({ "silent": ["get_usage"] });
    let mut session = Loop::start(fake, fast_timeouts());
    session.start_session(None);

    let answered = session.query("r-1", ControlQuery::Initialize);
    assert_eq!(
        answered,
        ControlResult::Success {
            value: json!({ "echo": "initialize" })
        }
    );
    let timed_out = session.query("r-2", ControlQuery::Usage);
    assert_eq!(
        timed_out,
        ControlResult::Failure {
            error: ControlError::Timeout {
                subtype: "get_usage".to_string(),
                timeout_ms: 150,
            }
        }
    );
    session.finish();
}

#[test]
fn a_control_query_without_a_session_fails_at_once() {
    let mut session = Loop::start(json!({}), Timeouts::default());
    let result = session.query("r-1", ControlQuery::Initialize);
    assert_eq!(
        result,
        ControlResult::Failure {
            error: ControlError::SessionEnded
        }
    );
    session.finish();
}

#[test]
fn an_interrupt_reaches_claude_as_an_interrupt_control_request() {
    let mut session = Loop::start(json!({}), Timeouts::default());
    session.start_session(None);
    session.send(&CoreMessage::InterruptTurn);
    session.query("r-1", ControlQuery::Initialize);

    let lines = session.recorded_stdin();
    assert_eq!(lines[0]["type"], "control_request");
    assert_eq!(lines[0]["request"]["subtype"], "interrupt");
    assert_eq!(lines[1]["request"]["subtype"], "initialize");
    session.finish();
}

#[test]
fn a_line_that_is_not_a_message_is_reported_and_the_loop_goes_on() {
    let mut session = Loop::start(json!({}), Timeouts::default());
    session.send_raw(b"this is not json\n");
    session.send_raw(b"{\"type\":\"unheard_of\"}\n");

    for _ in 0..2 {
        let message = session.next_matching(|m| matches!(m, AdapterMessage::Error { .. }));
        assert!(matches!(
            message,
            AdapterMessage::Error {
                turn_ended: false,
                ..
            }
        ));
    }
    session.send(&CoreMessage::ListCommands {
        request_id: "r-1".to_string(),
    });
    assert!(matches!(
        session.next_matching(|m| matches!(m, AdapterMessage::CommandList { .. })),
        AdapterMessage::CommandList { commands, .. } if commands.is_empty()
    ));
    session.finish();
}

#[test]
fn a_line_over_the_size_limit_is_refused_and_the_next_line_is_read() {
    let mut session = Loop::start(json!({}), Timeouts::default());
    let mut oversize = vec![b'x'; MAX_LINE_BYTES + 10];
    oversize.push(b'\n');
    session.send_raw(&oversize);

    let error = session.next_matching(|m| matches!(m, AdapterMessage::Error { .. }));
    assert!(matches!(
        error,
        AdapterMessage::Error { content, .. } if content.contains("byte limit")
    ));
    session.send(&CoreMessage::ListCommands {
        request_id: "r-1".to_string(),
    });
    session.next_matching(|m| matches!(m, AdapterMessage::CommandList { .. }));
    session.finish();
}

#[test]
fn an_answer_to_a_question_reaches_claude_as_a_control_response() {
    let fake = json!({ "turn": fixture("control_request_turn.ndjson") });
    let mut session = Loop::start(fake, Timeouts::default());
    session.start_session(None);
    session.send(&text("ask me"));

    let asked = session.next_matching(|m| matches!(m, AdapterMessage::AskUserQuestion { .. }));
    assert!(matches!(
        asked,
        AdapterMessage::AskUserQuestion { tool_id, .. } if tool_id == "toolu_ask_ctrl1"
    ));
    session.send(&CoreMessage::AnswerQuestion {
        tool_id: "toolu_ask_ctrl1".to_string(),
        question_index: 0,
        answer: "yes".to_string(),
    });
    session.query("r-1", ControlQuery::Initialize);

    let response = session
        .recorded_stdin()
        .into_iter()
        .find(|l| l["type"] == "control_response")
        .unwrap();
    assert_eq!(response["response"]["request_id"], "req_ctrl1");
    assert_eq!(response["response"]["response"]["behavior"], "allow");
    assert_eq!(
        response["response"]["response"]["updatedInput"]["answers"]["Allow file read?"],
        "yes"
    );
    session.finish();
}

#[test]
fn a_permission_decision_reaches_claude_as_a_control_response() {
    let work_turn = tempfile::tempdir().unwrap();
    let turn = work_turn.path().join("turn.ndjson");
    std::fs::write(
        &turn,
        "{\"type\":\"control_request\",\"request_id\":\"req_perm1\",\"request\":{\"subtype\":\"can_use_tool\",\"tool_name\":\"Bash\",\"tool_use_id\":\"toolu_bash1\",\"input\":{\"command\":\"ls\"}}}\n",
    )
    .unwrap();
    let mut session = Loop::start(json!({ "turn": turn }), Timeouts::default());
    session.start_session(None);
    session.send(&text("run it"));

    let request = session.next_matching(|m| matches!(m, AdapterMessage::PermissionRequest { .. }));
    assert!(matches!(
        request,
        AdapterMessage::PermissionRequest { request_id, tool_name, .. }
            if request_id == "req_perm1" && tool_name == "Bash"
    ));
    session.send(&CoreMessage::AnswerPermission {
        request_id: "req_perm1".to_string(),
        decision: PermissionDecision::Deny {
            message: "not now".to_string(),
        },
    });
    session.query("r-1", ControlQuery::Initialize);

    let response = session
        .recorded_stdin()
        .into_iter()
        .find(|l| l["type"] == "control_response")
        .unwrap();
    assert_eq!(response["response"]["request_id"], "req_perm1");
    assert_eq!(response["response"]["response"]["behavior"], "deny");
    assert_eq!(response["response"]["response"]["message"], "not now");
    session.finish();
}

#[test]
fn an_exported_conversation_arrives_as_chunks_ending_with_a_last_one() {
    let mut session = Loop::start(json!({}), Timeouts::default());
    let projects = session.work.path().join(".claude/projects/-workspace");
    std::fs::create_dir_all(&projects).unwrap();
    std::fs::write(
        projects.join(format!("{SESSION}.jsonl")),
        concat!(
            "{\"type\":\"user\",\"uuid\":\"u-1\",\"message\":{\"role\":\"user\",\"content\":\"hello\"}}\n",
            "{\"type\":\"assistant\",\"uuid\":\"a-1\",\"message\":{\"id\":\"msg_1\",\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"hi\"}]}}\n",
        ),
    )
    .unwrap();
    session.send(&CoreMessage::ExportHistory {
        request_id: "r-1".to_string(),
        session_id: SESSION.to_string(),
    });

    let chunk = session.next_matching(|m| matches!(m, AdapterMessage::HistoryChunk { .. }));
    match chunk {
        AdapterMessage::HistoryChunk { messages, last, .. } => {
            assert!(last);
            assert_eq!(messages.len(), 2);
            assert_eq!(messages[0].content, "hello");
        }
        _ => unreachable!(),
    }
    session.finish();
}
