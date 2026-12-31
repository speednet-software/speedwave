//! The adapter loop against a fake `claude` executable.

#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: panics on setup failure are acceptable"
)]

use serde_json::{json, Value};
use speedwave_claude_code_adapter::{run, Config, Timeouts, DEFAULT_LOG_FILTER};
use speedwave_harness_protocol::{
    encode_core_line, AdapterMessage, AdapterReader, CommandKind, ControlError, ControlQuery,
    ControlResult, CoreMessage, Operation, OperationErrorCode, PermissionDecision, ResumeSnapshot,
    TurnUsage, WireContentBlock, MAX_LINE_BYTES, MAX_QUESTIONS,
};
use std::io::{pipe, BufRead, BufReader, PipeWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Mutex, Once};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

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
        Self::start_with_binary(
            fake,
            timeouts,
            PathBuf::from(env!("CARGO_BIN_EXE_fake-claude")),
        )
    }

    fn start_with_binary(fake: Value, timeouts: Timeouts, claude_binary: PathBuf) -> Self {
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
            claude_binary,
            home: work.path().to_path_buf(),
            timeouts,
            project_dir: work.path().to_path_buf(),
            resources_dir: work.path().join("resources"),
            plugin_dirs: Vec::new(),
            discovery_timeout: Duration::from_millis(1500),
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
        let mut message = self.next();
        while !found(&message) {
            message = self.next();
        }
        message
    }

    fn start_session(&mut self, resume: Option<(&str, &str)>) {
        self.start_session_with(resume, Vec::new(), None);
    }

    fn start_session_with(
        &mut self,
        resume: Option<(&str, &str)>,
        launch_args: Vec<String>,
        launch_settings: Option<String>,
    ) {
        self.send(&CoreMessage::StartSession {
            model: Some("claude-sonnet-4-5".to_string()),
            effort: Some("high".to_string()),
            resume_session_id: resume.map(|(session, _)| session.to_string()),
            resume_at_message: resume.map(|(_, message)| message.to_string()),
            working_dir: self.work.path().to_str().unwrap().to_string(),
            launch_args,
            launch_settings,
            resume_snapshot: None,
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

    fn discovery_runs(&self) -> Vec<Value> {
        let Ok(text) = std::fs::read_to_string(self.work.path().join("discovery-runs.ndjson"))
        else {
            return Vec::new();
        };
        text.lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    fn list_commands(&mut self, request_id: &str) -> AdapterMessage {
        self.list_commands_with(request_id, false)
    }

    fn list_commands_with(&mut self, request_id: &str, refresh: bool) -> AdapterMessage {
        self.send(&CoreMessage::ListCommands {
            request_id: request_id.to_string(),
            refresh,
        });
        let wanted = request_id.to_string();
        self.next_matching(|m| match m {
            AdapterMessage::CommandList { request_id, .. }
            | AdapterMessage::OperationFailed { request_id, .. } => *request_id == wanted,
            _ => false,
        })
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
fn a_resumed_session_reports_the_cost_of_its_first_turn_without_the_cost_so_far() {
    let fake = json!({ "turn": fixture("full_turn.ndjson") });
    let mut session = Loop::start(fake, Timeouts::default());
    session.send(&CoreMessage::StartSession {
        model: None,
        effort: None,
        resume_session_id: Some(SESSION.to_string()),
        resume_at_message: None,
        working_dir: session.work.path().to_str().unwrap().to_string(),
        launch_args: Vec::new(),
        launch_settings: None,
        resume_snapshot: Some(Box::new(ResumeSnapshot {
            usage: TurnUsage::default(),
            total_cost: Some(0.001),
            model: None,
            context_usage: None,
        })),
    });
    session.send(&text("read the file"));

    let end = session.next_matching(|m| matches!(m, AdapterMessage::TurnEnd { .. }));
    let AdapterMessage::TurnEnd { turn_cost, .. } = end else {
        unreachable!()
    };
    assert!((turn_cost.unwrap() - 0.002).abs() < 1e-9);
    session.finish();
}

#[test]
fn a_user_message_goes_to_claude_and_the_turn_comes_back() {
    let fake = json!({ "turn": fixture("full_turn.ndjson") });
    let mut session = Loop::start(fake, Timeouts::default());
    session.start_session(None);
    session.send(&text("read the file"));

    let mut seen = Vec::new();
    let mut end = session.next();
    while !matches!(end, AdapterMessage::TurnEnd { .. }) {
        seen.push(end);
        end = session.next();
    }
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
fn a_typed_model_command_that_claude_answers_with_a_synthetic_reply_is_reported_as_refused() {
    let fake = json!({ "turn": fixture("model_refusal_turn.ndjson") });
    let mut session = Loop::start(fake, Timeouts::default());
    session.start_session(None);
    session.send(&text("/model nonsense"));

    let refused =
        session.next_matching(|m| matches!(m, AdapterMessage::ModelCommandRefused { .. }));

    assert!(matches!(
        refused,
        AdapterMessage::ModelCommandRefused { reason } if reason.contains("issue with the selected model")
    ));
    session.finish();
}

#[test]
fn a_typed_model_command_claude_confirms_is_reported_with_the_model_it_named() {
    let fake = json!({ "turn": fixture("model_confirmed_turn.ndjson") });
    let mut session = Loop::start(fake, Timeouts::default());
    session.start_session(None);
    session.send(&text("/model\nhaiku"));

    let accepted =
        session.next_matching(|m| matches!(m, AdapterMessage::ModelCommandAccepted { .. }));

    assert_eq!(
        accepted,
        AdapterMessage::ModelCommandAccepted {
            model: "haiku".to_string()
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
    assert_eq!(
        session.query("r-1", ControlQuery::Initialize),
        ControlResult::Failure {
            error: ControlError::SessionEnded
        }
    );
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
    assert_eq!(
        session.query("r-1", ControlQuery::Initialize),
        ControlResult::Failure {
            error: ControlError::SessionEnded
        }
    );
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

fn project_command(session: &Loop, name: &str, description: &str) {
    let dir = session.work.path().join(".claude/commands");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(format!("{name}.md")),
        format!("---\ndescription: {description}\n---\nbody\n"),
    )
    .unwrap();
}

fn discovery_init(names: &[&str]) -> Value {
    json!({ "type": "system", "subtype": "init", "slash_commands": names })
}

#[test]
fn launch_options_sit_between_the_default_flags_and_the_effort() {
    let mut session = Loop::start(json!({}), Timeouts::default());
    let settings = "{\"modelPicker\":{\"rows\":[]}}".to_string();
    session.start_session_with(
        None,
        vec![
            "--append-system-prompt".to_string(),
            "extra".to_string(),
            "--exclude-dynamic-system-prompt-sections".to_string(),
        ],
        Some(settings.clone()),
    );
    session.query("r-1", ControlQuery::Initialize);

    let args = session.recorded_args();
    let at = |flag: &str| args.iter().position(|a| a == flag).unwrap();
    assert_eq!(args[at("--append-system-prompt") + 1], "extra");
    assert_eq!(args[at("--settings") + 1], settings);
    assert!(at("--append-system-prompt") < at("--effort"));
    assert!(at("--effort") < at("--model"));
    assert!(at("--model") < at("--settings"));
    session.finish();
}

#[test]
fn a_launch_option_that_collides_with_an_adapter_flag_is_refused_without_starting_claude() {
    let mut session = Loop::start(json!({}), Timeouts::default());
    session.start_session_with(None, vec!["--model".to_string(), "other".to_string()], None);

    let error = session.next_matching(|m| matches!(m, AdapterMessage::Error { .. }));
    assert!(matches!(error, AdapterMessage::Error { .. }));
    assert_eq!(
        session.next(),
        AdapterMessage::SessionEnded {
            exit_code: None,
            signal: None
        }
    );
    assert!(!session.work.path().join("args.json").exists());
    session.finish();
}

#[test]
fn a_claude_that_cannot_start_ends_the_session_and_a_message_after_it_ends_its_turn_with_an_error()
{
    let mut session = Loop::start_with_binary(
        json!({}),
        Timeouts::default(),
        PathBuf::from("/nonexistent/claude"),
    );
    session.start_session(None);
    session.next_matching(|m| matches!(m, AdapterMessage::Error { .. }));
    assert!(matches!(
        session.next(),
        AdapterMessage::SessionEnded { .. }
    ));

    session.send(&text("hello"));
    let error = session.next_matching(|m| matches!(m, AdapterMessage::Error { .. }));
    assert!(matches!(
        error,
        AdapterMessage::Error {
            turn_ended: true,
            ..
        }
    ));
    session.finish();
}

#[test]
fn commands_are_listed_before_any_session_and_the_second_list_is_cached() {
    let fake = json!({ "discovery": { "init": discovery_init(&["deploy", "ghost"]) } });
    let mut session = Loop::start(fake, Timeouts::default());
    project_command(&session, "deploy", "ship it");

    let first = session.list_commands("r-1");
    match first {
        AdapterMessage::CommandList { commands, .. } => {
            assert_eq!(commands.len(), 1);
            assert_eq!(commands[0].name, "deploy");
            assert_eq!(commands[0].description.as_deref(), Some("ship it"));
            assert_eq!(commands[0].kind, CommandKind::Command);
        }
        other => panic!("unexpected {other:?}"),
    }
    assert!(matches!(
        session.list_commands("r-2"),
        AdapterMessage::CommandList { .. }
    ));

    let runs = session.discovery_runs();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0]["marker"], "1");
    assert_eq!(runs[0]["base_url"], "http://127.0.0.1:1");
    let args: Vec<&str> = runs[0]["args"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap())
        .collect();
    assert_eq!(args.last(), Some(&"/"));
    assert!(args.contains(&"--max-turns"));
    session.finish();
}

#[test]
fn concurrent_list_requests_share_one_discovery() {
    let fake = json!({ "discovery": { "init": discovery_init(&[]), "linger": true } });
    let mut session = Loop::start(fake, Timeouts::default());
    session.send(&CoreMessage::ListCommands {
        request_id: "r-1".to_string(),
        refresh: false,
    });
    session.send(&CoreMessage::ListCommands {
        request_id: "r-2".to_string(),
        refresh: false,
    });

    for _ in 0..2 {
        session.next_matching(|m| matches!(m, AdapterMessage::CommandList { .. }));
    }
    assert_eq!(session.discovery_runs().len(), 1);
    session.finish();
}

#[test]
fn a_refresh_request_runs_the_discovery_again_where_a_plain_one_is_cached() {
    let fake = json!({ "discovery": { "init": discovery_init(&[]) } });
    let mut session = Loop::start(fake, Timeouts::default());

    session.list_commands("r-1");
    session.list_commands("r-2");
    assert_eq!(session.discovery_runs().len(), 1);
    session.list_commands_with("r-3", true);

    assert_eq!(session.discovery_runs().len(), 2);
    session.finish();
}

#[test]
fn listing_commands_fails_when_claude_exits_without_output() {
    let fake = json!({ "discovery": { "exit_code": 3 } });
    let mut session = Loop::start(fake, Timeouts::default());

    match session.list_commands("r-1") {
        AdapterMessage::OperationFailed {
            operation, error, ..
        } => {
            assert_eq!(operation, Operation::ListCommands);
            assert_eq!(error.code, OperationErrorCode::Unavailable);
            assert!(error.message.contains("exit status 3"));
        }
        other => panic!("unexpected {other:?}"),
    }
    session.finish();
}

#[cfg(unix)]
#[test]
fn listing_commands_reports_the_exit_status_of_claude_that_closed_its_output_first() {
    let fake = json!({ "discovery": { "exit_after_closing_stdout": 3 } });
    let mut session = Loop::start(fake, Timeouts::default());

    match session.list_commands("r-1") {
        AdapterMessage::OperationFailed { error, .. } => {
            assert!(error.message.contains("exit status 3"), "{}", error.message);
        }
        other => panic!("unexpected {other:?}"),
    }
    session.finish();
}

#[test]
fn listing_commands_times_out_when_claude_prints_no_init() {
    let fake = json!({ "discovery": { "block": true } });
    let mut session = Loop::start(fake, Timeouts::default());

    match session.list_commands("r-1") {
        AdapterMessage::OperationFailed { error, .. } => {
            assert_eq!(error.code, OperationErrorCode::Timeout);
        }
        other => panic!("unexpected {other:?}"),
    }
    assert!(matches!(
        session.list_commands("r-2"),
        AdapterMessage::OperationFailed { .. }
    ));
    assert_eq!(session.discovery_runs().len(), 1);
    session.finish();
}

#[test]
fn exporting_a_missing_conversation_fails_with_not_found() {
    let mut session = Loop::start(json!({}), Timeouts::default());
    session.send(&CoreMessage::ExportHistory {
        request_id: "r-1".to_string(),
        session_id: SESSION.to_string(),
    });

    match session.next_matching(|m| matches!(m, AdapterMessage::OperationFailed { .. })) {
        AdapterMessage::OperationFailed {
            request_id,
            operation,
            error,
        } => {
            assert_eq!(request_id, "r-1");
            assert_eq!(operation, Operation::ExportHistory);
            assert_eq!(error.code, OperationErrorCode::NotFound);
            assert!(!error.message.contains(SESSION));
        }
        _ => unreachable!(),
    }
    session.finish();
}

#[test]
fn the_session_id_is_unavailable_before_any_session_started() {
    let mut session = Loop::start(json!({}), Timeouts::default());
    session.send(&CoreMessage::CurrentSessionId {
        request_id: "r-1".to_string(),
    });

    match session.next_matching(|m| matches!(m, AdapterMessage::OperationFailed { .. })) {
        AdapterMessage::OperationFailed {
            operation, error, ..
        } => {
            assert_eq!(operation, Operation::CurrentSessionId);
            assert_eq!(error.code, OperationErrorCode::NoSession);
        }
        _ => unreachable!(),
    }
    session.finish();
}

#[test]
fn an_exit_of_claude_is_reported_as_the_end_of_the_session_with_its_status() {
    let fake = json!({ "exit_after_turn": 7 });
    let mut session = Loop::start(fake, Timeouts::default());
    session.start_session(None);
    session.send(&text("go"));

    let ended = session.next_matching(|m| matches!(m, AdapterMessage::SessionEnded { .. }));
    assert_eq!(
        ended,
        AdapterMessage::SessionEnded {
            exit_code: Some(7),
            signal: None,
        }
    );
    session.finish();
}

const RESULT_LINE: &str = "{\"type\":\"result\",\"session_id\":\"550e8400-e29b-41d4-a716-446655440000\",\"total_cost_usd\":0.001,\"usage\":{\"input_tokens\":1,\"output_tokens\":1},\"is_error\":false,\"result\":\"\"}\n";

fn turn_of(lines: &[String]) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let turn = dir.path().join("turn.ndjson");
    std::fs::write(&turn, lines.concat()).unwrap();
    (dir, turn)
}

fn tool_result_line(tool_id: &str, content: &str) -> String {
    format!(
        "{}\n",
        json!({"type": "user", "message": {"role": "user", "content": [
            {"type": "tool_result", "tool_use_id": tool_id, "content": content}
        ]}})
    )
}

fn control_request_line(request: Value) -> String {
    format!(
        "{}\n",
        json!({"type": "control_request", "request_id": "req_1", "request": request})
    )
}

fn denials(session: &Loop) -> Vec<Value> {
    let deadline = Instant::now() + WAIT;
    loop {
        let responses: Vec<Value> = session
            .recorded_stdin()
            .into_iter()
            .filter(|l| l["type"] == "control_response")
            .collect();
        if !responses.is_empty() || Instant::now() >= deadline {
            return responses;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_tool_result_over_the_line_limit_arrives_cut_with_a_mark_and_the_turn_goes_on() {
    let huge = "r".repeat(MAX_LINE_BYTES + 1);
    let (_dir, turn) = turn_of(&[
        tool_result_line("toolu_big", &huge),
        RESULT_LINE.to_string(),
    ]);
    let mut session = Loop::start(json!({ "turn": turn }), Timeouts::default());
    session.start_session(None);
    session.send(&text("run it"));

    let result = session.next_matching(|m| matches!(m, AdapterMessage::ToolResult { .. }));
    let AdapterMessage::ToolResult {
        tool_id, content, ..
    } = result
    else {
        unreachable!()
    };
    assert_eq!(tool_id, "toolu_big");
    assert!(content.len() < MAX_LINE_BYTES);
    assert!(content.starts_with("rrrr"));
    assert!(content.ends_with("[truncated]"));
    session.next_matching(|m| matches!(m, AdapterMessage::TurnEnd { .. }));
    session.finish();
}

#[test]
fn a_claude_line_over_the_size_limit_ends_the_open_turn_with_an_error() {
    let oversize = "x".repeat(64 * 1024 * 1024 + 1);
    let (_dir, turn) = turn_of(&[format!("{oversize}\n"), RESULT_LINE.to_string()]);
    let mut session = Loop::start(json!({ "turn": turn }), Timeouts::default());
    session.start_session(None);
    session.send(&text("run it"));

    let error = session.next_matching(|m| matches!(m, AdapterMessage::Error { .. }));
    assert!(matches!(
        error,
        AdapterMessage::Error {
            turn_ended: true,
            ..
        }
    ));
    session.finish();
}

#[test]
fn a_tool_result_of_control_characters_that_the_line_limit_cannot_hold_is_still_delivered() {
    let escaped_heavy = "\u{1}".repeat(MAX_LINE_BYTES / 2);
    let (_dir, turn) = turn_of(&[
        tool_result_line("toolu_ctl", &escaped_heavy),
        RESULT_LINE.to_string(),
    ]);
    let mut session = Loop::start(json!({ "turn": turn }), Timeouts::default());
    session.start_session(None);
    session.send(&text("run it"));

    let result = session.next_matching(|m| matches!(m, AdapterMessage::ToolResult { .. }));
    assert!(matches!(
        result,
        AdapterMessage::ToolResult { content, .. } if content.ends_with("[truncated]")
    ));
    session.finish();
}

#[test]
fn a_message_the_protocol_rejects_ends_the_open_turn_with_a_visible_error() {
    let (_dir, turn) = turn_of(&[
        tool_result_line(&"t".repeat(300), "done"),
        RESULT_LINE.to_string(),
    ]);
    let mut session = Loop::start(json!({ "turn": turn }), Timeouts::default());
    session.start_session(None);
    session.send(&text("run it"));

    let error = session.next_matching(|m| matches!(m, AdapterMessage::Error { .. }));
    assert!(matches!(
        error,
        AdapterMessage::Error { turn_ended: true, content, .. } if content.contains("could not pass")
    ));
    session.finish();
}

#[test]
fn a_permission_request_the_protocol_rejects_is_denied_to_claude() {
    let (_dir, turn) = turn_of(&[control_request_line(json!({
        "subtype": "can_use_tool",
        "tool_name": "Bash",
        "tool_use_id": "t".repeat(300),
        "input": {"command": "ls"},
    }))]);
    let mut session = Loop::start(json!({ "turn": turn }), Timeouts::default());
    session.start_session(None);
    session.send(&text("run it"));
    session.query("r-1", ControlQuery::Initialize);

    let responses = denials(&session);
    assert_eq!(responses.len(), 1);
    assert_eq!(responses[0]["response"]["request_id"], "req_1");
    assert_eq!(responses[0]["response"]["response"]["behavior"], "deny");
    session.finish();
}

#[test]
fn a_question_the_protocol_rejects_is_denied_to_claude() {
    let (_dir, turn) = turn_of(&[control_request_line(json!({
        "subtype": "can_use_tool",
        "tool_name": "AskUserQuestion",
        "tool_use_id": "t".repeat(300),
        "input": {"question": "Allow?", "options": [{"label": "Yes"}]},
    }))]);
    let mut session = Loop::start(json!({ "turn": turn }), Timeouts::default());
    session.start_session(None);
    session.send(&text("ask me"));
    session.query("r-1", ControlQuery::Initialize);

    let responses = denials(&session);
    assert_eq!(responses.len(), 1);
    assert_eq!(responses[0]["response"]["response"]["behavior"], "deny");
    session.finish();
}

#[test]
fn more_questions_than_the_protocol_carries_are_cut_to_its_limit_and_all_of_them_get_answered() {
    let questions: Vec<Value> = (0..MAX_QUESTIONS + 2)
        .map(|n| json!({"question": format!("Question {n}?"), "options": [{"label": "Yes"}]}))
        .collect();
    let (_dir, turn) = turn_of(&[control_request_line(json!({
        "subtype": "can_use_tool",
        "tool_name": "AskUserQuestion",
        "tool_use_id": "toolu_many",
        "input": {"questions": questions},
    }))]);
    let mut session = Loop::start(json!({ "turn": turn }), Timeouts::default());
    session.start_session(None);
    session.send(&text("ask me"));

    let asked = session.next_matching(|m| matches!(m, AdapterMessage::AskUserQuestion { .. }));
    let AdapterMessage::AskUserQuestion { questions, .. } = asked else {
        unreachable!()
    };
    assert_eq!(questions.len(), MAX_QUESTIONS);
    for index in 0..MAX_QUESTIONS {
        session.send(&CoreMessage::AnswerQuestion {
            tool_id: "toolu_many".to_string(),
            question_index: index,
            answer: "Yes".to_string(),
        });
    }
    session.query("r-1", ControlQuery::Initialize);

    let responses = denials(&session);
    assert_eq!(responses.len(), 1);
    assert_eq!(responses[0]["response"]["response"]["behavior"], "allow");
    session.finish();
}

static LOGGED: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct Capture;

impl log::Log for Capture {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &log::Record<'_>) {
        LOGGED.lock().unwrap().push(record.args().to_string());
        let _ = writeln!(std::io::stderr(), "{}", record.args());
    }

    fn flush(&self) {}
}

fn capture_at_the_default_filter() {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        log::set_logger(&Capture).unwrap();
        log::set_max_level(DEFAULT_LOG_FILTER.parse::<log::LevelFilter>().unwrap());
    });
}

fn logged_with(marker: &str) -> Vec<String> {
    LOGGED
        .lock()
        .unwrap()
        .iter()
        .filter(|line| line.contains(marker))
        .cloned()
        .collect()
}

#[test]
fn a_turn_leaves_its_stream_entries_control_requests_and_http_summaries_in_the_log_without_content()
{
    const SENTINEL: &str = "SENTINEL-997-session";
    capture_at_the_default_filter();
    let (_dir, turn) = turn_of(&[
        format!(
            "{}\n",
            json!({"type":"stream_event","event":{"type":"content_block_start","index":0,
                "content_block":{"type":"tool_use","id":"toolu_log1","name":"Bash","input":{"command":SENTINEL}}}})
        ),
        control_request_line(json!({
            "subtype": "can_use_tool", "tool_name": "Bash", "tool_use_id": "toolu_log1",
            "input": {"command": SENTINEL},
        })),
        "[log_ab12] sending request {\n".to_string(),
        "  method: \"post\",\n".to_string(),
        format!("  url: \"http://proxy/v1/messages?q={SENTINEL}\",\n"),
        format!("  body: \"{SENTINEL}\",\n"),
        "}\n".to_string(),
        RESULT_LINE.to_string(),
    ]);
    let mut session = Loop::start(json!({ "turn": turn }), Timeouts::default());
    session.start_session(None);
    session.send(&text("go"));

    session.next_matching(|m| matches!(m, AdapterMessage::TurnEnd { .. }));
    session.finish();

    let lines = logged_with("toolu_log1");
    assert!(
        lines.contains(&"TOOL event, start: Bash (toolu_log1)".to_string()),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"control request Bash (toolu_log1)".to_string()),
        "{lines:?}"
    );
    let http = logged_with("[log_ab12]");
    assert_eq!(http.len(), 1, "{http:?}");
    assert!(http[0].starts_with("http debug, → POST http://proxy/v1/messages"));
    assert!(logged_with("SENTINEL-997").is_empty());
}

#[test]
fn a_turn_completes_while_the_logger_writes_to_the_process_stderr() {
    capture_at_the_default_filter();
    let fake = json!({ "turn": fixture("full_turn.ndjson") });
    let mut session = Loop::start(fake, Timeouts::default());
    session.start_session(None);
    session.send(&text("go"));

    let ended = session.next_matching(|m| matches!(m, AdapterMessage::TurnEnd { .. }));

    assert!(matches!(ended, AdapterMessage::TurnEnd { .. }));
    session.finish();
}
