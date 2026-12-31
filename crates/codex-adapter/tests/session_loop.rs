//! The adapter loop against a fake `codex app-server` executable.

#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test code: panics on setup failure are acceptable"
)]

use serde_json::{json, Value};
use speedwave_codex_adapter::{run, Config, Environment};
use speedwave_harness_protocol::{
    encode_core_line, AdapterMessage, AdapterReader, CommandKind, ControlError, ControlQuery,
    ControlResult, CoreMessage, HistoryBlock, Operation, OperationErrorCode, ToolKind,
    TurnErrorKind, WireContentBlock, PROTOCOL_VERSION,
};
use std::io::{pipe, BufRead, BufReader, PipeWriter, Write};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::thread::JoinHandle;
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(30);
const RESPONSES_BASE_URL: &str = "http://proxy:4000/r/cfg-1/v1";

struct Loop {
    to_core: PipeWriter,
    from_adapter: Receiver<String>,
    reader: AdapterReader,
    work: tempfile::TempDir,
    done: Option<JoinHandle<std::io::Result<()>>>,
}

impl Loop {
    fn start(fake: Value) -> Self {
        Self::start_with(
            fake,
            PathBuf::from(env!("CARGO_BIN_EXE_fake-codex")),
            Duration::from_secs(30),
        )
    }

    fn start_with(fake: Value, codex_binary: PathBuf, startup_timeout: Duration) -> Self {
        Self::start_in(fake, codex_binary, startup_timeout, |_| {})
    }

    fn start_in(
        fake: Value,
        codex_binary: PathBuf,
        startup_timeout: Duration,
        adjust: impl FnOnce(&mut Environment),
    ) -> Self {
        let work = tempfile::tempdir().unwrap();
        std::fs::write(work.path().join("fake-codex.json"), fake.to_string()).unwrap();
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
        let mut environment = Environment {
            codex_home: Some(work.path().to_path_buf()),
            responses_base_url: Some(RESPONSES_BASE_URL.to_string()),
            mcp_hub_port: Some("4000".to_string()),
            responses_access: Some("chatgpt".to_string()),
        };
        adjust(&mut environment);
        let config = Config {
            codex_binary,
            startup_timeout,
            environment,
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
        let line = encode_core_line(message).unwrap();
        self.to_core.write_all(line.as_bytes()).unwrap();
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

    fn until_turn_ends(&mut self) -> Vec<AdapterMessage> {
        let mut seen = Vec::new();
        loop {
            let message = self.next();
            let ended = matches!(
                message,
                AdapterMessage::TurnEnd { .. }
                    | AdapterMessage::Error {
                        turn_ended: true,
                        ..
                    }
            );
            seen.push(message);
            if ended {
                return seen;
            }
        }
    }

    fn start_session(&mut self, launch_args: &[&str]) {
        self.start_session_with(None, None, launch_args, None);
    }

    fn start_session_with(
        &mut self,
        resume: Option<&str>,
        resume_at: Option<&str>,
        launch_args: &[&str],
        launch_settings: Option<&str>,
    ) {
        self.send(&CoreMessage::StartSession {
            model: Some("gpt-test".to_string()),
            effort: Some("high".to_string()),
            resume_session_id: resume.map(str::to_string),
            resume_at_message: resume_at.map(str::to_string),
            working_dir: self.work.path().to_str().unwrap().to_string(),
            launch_args: launch_args.iter().map(|a| (*a).to_string()).collect(),
            launch_settings: launch_settings.map(str::to_string),
            resume_snapshot: None,
        });
    }

    fn ready_session(fake: Value) -> Self {
        let mut session = Self::start(fake);
        session.start_session(&[]);
        session.next_matching(|m| matches!(m, AdapterMessage::SessionInit { .. }));
        session
    }

    fn recorded(&self) -> Vec<Value> {
        let text = std::fs::read_to_string(self.work.path().join("stdin.ndjson")).unwrap();
        text.lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    fn recorded_call(&self, method: &str) -> Vec<Value> {
        self.recorded()
            .into_iter()
            .filter(|m| m["method"] == method)
            .collect()
    }

    fn finish(mut self) {
        drop(self.to_core);
        self.done.take().unwrap().join().unwrap().unwrap();
    }
}

fn text(content: &str) -> CoreMessage {
    CoreMessage::UserMessage {
        blocks: vec![WireContentBlock::Text {
            text: content.to_string(),
        }],
    }
}

fn notify(method: &str, params: Value) -> Value {
    let mut params = params;
    params["threadId"] = json!("thread-1");
    params["turnId"] = json!("turn-1");
    json!({ "method": method, "params": params })
}

fn delta(item: &str, content: &str) -> Value {
    notify(
        "item/agentMessage/delta",
        json!({ "itemId": item, "delta": content }),
    )
}

fn completed(status: &str) -> Value {
    json!({ "method": "turn/completed", "params": {
        "threadId": "thread-1", "turn": { "id": "turn-1", "status": status } } })
}

fn item_done(item: Value) -> Value {
    notify("item/completed", json!({ "item": item }))
}

fn simple_turn() -> Value {
    json!({ "after": { "turn/start": [delta("m", "hi"), completed("completed")] } })
}

#[test]
fn ready_is_the_first_line_before_the_core_says_anything() {
    let mut session = Loop::start(json!({}));
    assert_eq!(
        session.next(),
        AdapterMessage::Ready {
            protocol_version: PROTOCOL_VERSION
        }
    );
    session.finish();
}

#[test]
fn a_session_runs_initialize_then_initialized_then_thread_start_and_reports_the_thread() {
    let mut session = Loop::start(json!({}));
    session.start_session(&[]);
    let init = session.next_matching(|m| matches!(m, AdapterMessage::SessionInit { .. }));
    assert_eq!(
        init,
        AdapterMessage::SessionInit {
            model: "fake-model".to_string(),
            session_id: Some("thread-1".to_string()),
            slash_commands: None,
        }
    );
    let methods: Vec<String> = session
        .recorded()
        .iter()
        .map(|m| m["method"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(methods, ["initialize", "initialized", "thread/start"]);
    let start = &session.recorded_call("thread/start")[0]["params"];
    assert_eq!(start["approvalPolicy"], "never");
    assert_eq!(start["sandbox"], "danger-full-access");
    assert_eq!(start["model"], "gpt-test");
    assert_eq!(start["cwd"], session.work.path().to_str().unwrap());
    let launched: Value = serde_json::from_str(
        &std::fs::read_to_string(session.work.path().join("args.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(launched["args"], json!(["app-server"]));
    session.finish();
}

#[test]
fn a_text_turn_streams_text_and_ends_with_usage_and_the_model() {
    let fake = json!({ "after": { "turn/start": [
        delta("m", "Hel"),
        delta("m", "lo"),
        item_done(json!({"type": "agentMessage", "id": "m", "text": "Hello"})),
        notify("thread/tokenUsage/updated", json!({"tokenUsage": {
            "total": {"inputTokens": 100, "cachedInputTokens": 40, "outputTokens": 7},
            "last": {"inputTokens": 100, "cachedInputTokens": 40, "outputTokens": 7},
            "modelContextWindow": 5000}})),
        completed("completed"),
    ]}});
    let mut session = Loop::ready_session(fake);
    session.send(&text("hello there"));
    let seen = session.until_turn_ends();
    assert_eq!(
        seen[0],
        AdapterMessage::Text {
            content: "Hel".to_string()
        }
    );
    assert_eq!(
        seen[1],
        AdapterMessage::Text {
            content: "lo".to_string()
        }
    );
    let AdapterMessage::TurnEnd {
        session_id,
        usage,
        result_text,
        context_window_size,
        model,
        ..
    } = seen.last().unwrap()
    else {
        panic!("the turn did not end normally");
    };
    assert_eq!(session_id.as_deref(), Some("thread-1"));
    assert_eq!(result_text.as_deref(), Some("Hello"));
    assert_eq!(
        usage
            .as_ref()
            .map(|u| (u.input_tokens, u.cache_read_tokens)),
        Some((60, Some(40)))
    );
    assert_eq!(*context_window_size, Some(5000));
    assert_eq!(model.as_deref(), Some("fake-model"));
    let params = &session.recorded_call("turn/start")[0]["params"];
    assert_eq!(params["threadId"], "thread-1");
    assert_eq!(params["input"][0]["text"], "hello there");
    assert_eq!(params["model"], "gpt-test");
    assert_eq!(params["effort"], "high");
    assert_eq!(params["approvalPolicy"], "never");
    assert_eq!(params["sandboxPolicy"], json!({"type": "dangerFullAccess"}));
    session.finish();
}

#[test]
fn command_file_mcp_and_web_search_items_map_to_their_tool_kinds() {
    let fake = json!({ "after": { "turn/start": [
        notify("item/started", json!({"item": {"type": "commandExecution", "id": "c1", "command": "ls", "status": "inProgress"}})),
        item_done(json!({"type": "commandExecution", "id": "c1", "command": "ls", "status": "completed", "aggregatedOutput": "a b", "exitCode": 0})),
        item_done(json!({"type": "fileChange", "id": "f1", "status": "completed", "changes": [
            {"path": "n.txt", "kind": {"type": "add"}, "diff": "body"},
            {"path": "o.txt", "kind": {"type": "update", "move_path": null}, "diff": "@@ -1 +1 @@\n-a\n+b\n"}]})),
        item_done(json!({"type": "mcpToolCall", "id": "m1", "server": "hub", "tool": "search", "status": "completed",
            "arguments": {"q": 1}, "result": {"content": [{"type": "text", "text": "found"}]}, "error": null})),
        item_done(json!({"type": "webSearch", "id": "w1", "query": "rust", "action": null})),
        completed("completed"),
    ]}});
    let mut session = Loop::ready_session(fake);
    session.send(&text("go"));
    let seen = session.until_turn_ends();
    let starts: Vec<(String, ToolKind)> = seen
        .iter()
        .filter_map(|m| match m {
            AdapterMessage::ToolStart { tool_id, kind, .. } => Some((tool_id.clone(), *kind)),
            _ => None,
        })
        .collect();
    assert_eq!(
        starts,
        [
            ("c1".to_string(), ToolKind::Bash),
            ("f1:0".to_string(), ToolKind::Write),
            ("f1:1".to_string(), ToolKind::Edit),
            ("m1".to_string(), ToolKind::Generic),
            ("w1".to_string(), ToolKind::WebSearch),
        ]
    );
    let results: Vec<(String, String, bool)> = seen
        .iter()
        .filter_map(|m| match m {
            AdapterMessage::ToolResult {
                tool_id,
                content,
                is_error,
            } => Some((tool_id.clone(), content.clone(), *is_error)),
            _ => None,
        })
        .collect();
    assert_eq!(results[0], ("c1".to_string(), "a b".to_string(), false));
    assert_eq!(results[3], ("m1".to_string(), "found".to_string(), false));
    assert_eq!(results.len(), 5);
    session.finish();
}

#[test]
fn reasoning_arrives_as_thinking() {
    let fake = json!({ "after": { "turn/start": [
        notify("item/reasoning/summaryTextDelta", json!({"itemId": "r", "delta": "pondering", "summaryIndex": 0})),
        completed("completed"),
    ]}});
    let mut session = Loop::ready_session(fake);
    session.send(&text("think"));
    let seen = session.until_turn_ends();
    assert_eq!(
        seen[0],
        AdapterMessage::Thinking {
            content: "pondering".to_string()
        }
    );
    session.finish();
}

#[test]
fn an_interrupt_sends_turn_interrupt_with_the_turn_id_and_the_turn_ends() {
    let fake = json!({ "after": { "turn/start": [
        delta("m", "working"),
        {"$await_request": "turn/interrupt"},
        completed("interrupted"),
    ]}});
    let mut session = Loop::ready_session(fake);
    session.send(&text("long job"));
    session.next_matching(|m| matches!(m, AdapterMessage::Text { .. }));
    session.send(&CoreMessage::InterruptTurn);
    session.until_turn_ends();
    let interrupt = &session.recorded_call("turn/interrupt")[0]["params"];
    assert_eq!(
        interrupt,
        &json!({"threadId": "thread-1", "turnId": "turn-1"})
    );
    session.finish();
}

#[test]
fn an_interrupt_without_a_turn_does_nothing() {
    let mut session = Loop::ready_session(json!({}));
    session.send(&CoreMessage::InterruptTurn);
    let reply = ask_session_id(&mut session, "r1");
    assert!(matches!(reply, AdapterMessage::CurrentSession { .. }));
    assert!(session.recorded_call("turn/interrupt").is_empty());
    session.finish();
}

fn ask_session_id(session: &mut Loop, request_id: &str) -> AdapterMessage {
    session.send(&CoreMessage::CurrentSessionId {
        request_id: request_id.to_string(),
    });
    session.next_matching(|m| {
        matches!(
            m,
            AdapterMessage::CurrentSession { .. } | AdapterMessage::OperationFailed { .. }
        )
    })
}

#[test]
fn a_model_and_effort_change_applies_to_the_next_turn() {
    let mut session = Loop::ready_session(simple_turn());
    session.send(&CoreMessage::SetModel {
        request_id: "r1".to_string(),
        model: "gpt-other".to_string(),
    });
    let reply = session.next_matching(|m| matches!(m, AdapterMessage::ControlReply { .. }));
    assert_eq!(
        reply,
        AdapterMessage::ControlReply {
            request_id: "r1".to_string(),
            result: ControlResult::Success {
                value: json!({"model": "gpt-other"})
            },
        }
    );
    session.send(&CoreMessage::SetEffort {
        request_id: "r2".to_string(),
        level: "low".to_string(),
    });
    session.next_matching(|m| matches!(m, AdapterMessage::ControlReply { .. }));
    session.send(&text("again"));
    session.until_turn_ends();
    let params = &session.recorded_call("turn/start")[0]["params"];
    assert_eq!(params["model"], "gpt-other");
    assert_eq!(params["effort"], "low");
    session.finish();
}

#[test]
fn a_model_change_without_a_session_fails_the_reply() {
    let mut session = Loop::start(json!({}));
    session.send(&CoreMessage::SetModel {
        request_id: "r1".to_string(),
        model: "m".to_string(),
    });
    let reply = session.next_matching(|m| matches!(m, AdapterMessage::ControlReply { .. }));
    assert!(matches!(
        reply,
        AdapterMessage::ControlReply {
            result: ControlResult::Failure { .. },
            ..
        }
    ));
    session.finish();
}

#[test]
fn a_resumed_session_sends_thread_resume_with_the_thread_id() {
    let mut session = Loop::start(
        json!({ "results": { "thread/resume": {"thread": {"id": "old-thread"}, "model": "m"} } }),
    );
    session.start_session_with(Some("old-thread"), None, &[], None);
    let init = session.next_matching(|m| matches!(m, AdapterMessage::SessionInit { .. }));
    assert!(
        matches!(init, AdapterMessage::SessionInit { session_id: Some(ref id), .. } if id == "old-thread")
    );
    let resume = &session.recorded_call("thread/resume")[0]["params"];
    assert_eq!(resume["threadId"], "old-thread");
    assert!(session.recorded_call("thread/start").is_empty());
    session.finish();
}

fn approval_turn(method: &str) -> Value {
    json!({ "after": { "turn/start": [
        {"id": 100, "method": method, "params": {"itemId": "c1", "threadId": "thread-1", "turnId": "turn-1"}},
        {"$await_response": 100},
        completed("completed"),
    ]}})
}

#[test]
fn an_approval_request_is_accepted_without_reaching_the_core_in_normal_mode() {
    let mut session = Loop::ready_session(approval_turn("item/commandExecution/requestApproval"));
    session.send(&text("run it"));
    let seen = session.until_turn_ends();
    assert!(seen.iter().all(|m| !matches!(
        m,
        AdapterMessage::PermissionRequest { .. } | AdapterMessage::AskUserQuestion { .. }
    )));
    let answer = session
        .recorded()
        .into_iter()
        .find(|m| m["id"] == 100)
        .unwrap();
    assert_eq!(answer["result"]["decision"], "accept");
    session.finish();
}

#[test]
fn an_approval_request_is_declined_in_read_only_mode_and_the_sandbox_is_read_only() {
    let mut session = Loop::start(approval_turn("item/fileChange/requestApproval"));
    session.start_session(&["--sandbox", "read-only"]);
    session.next_matching(|m| matches!(m, AdapterMessage::SessionInit { .. }));
    session.send(&text("write it"));
    session.until_turn_ends();
    let answer = session
        .recorded()
        .into_iter()
        .find(|m| m["id"] == 100)
        .unwrap();
    assert_eq!(answer["result"]["decision"], "decline");
    assert_eq!(
        session.recorded_call("thread/start")[0]["params"]["sandbox"],
        "read-only"
    );
    assert_eq!(
        session.recorded_call("turn/start")[0]["params"]["sandboxPolicy"],
        json!({"type": "readOnly", "networkAccess": false})
    );
    session.finish();
}

#[test]
fn a_user_input_request_becomes_a_question_and_the_answer_goes_back_to_codex() {
    let fake = json!({ "after": { "turn/start": [
        {"id": 200, "method": "item/tool/requestUserInput", "params": {
            "itemId": "q1", "threadId": "thread-1", "turnId": "turn-1",
            "questions": [{"id": "color", "header": "Color", "question": "Which?",
                "options": [{"label": "red", "description": ""}, {"label": "blue", "description": ""}]}]}},
        {"$await_response": 200},
        completed("completed"),
    ]}});
    let mut session = Loop::ready_session(fake);
    session.send(&text("ask me"));
    let asked = session.next_matching(|m| matches!(m, AdapterMessage::AskUserQuestion { .. }));
    let AdapterMessage::AskUserQuestion {
        tool_id, questions, ..
    } = asked
    else {
        unreachable!()
    };
    assert_eq!(tool_id, "q1");
    assert_eq!(questions[0].options.len(), 2);
    session.send(&CoreMessage::AnswerQuestion {
        tool_id,
        question_index: 0,
        answer: "blue".to_string(),
    });
    session.until_turn_ends();
    let answer = session
        .recorded()
        .into_iter()
        .find(|m| m["id"] == 200)
        .unwrap();
    assert_eq!(
        answer["result"],
        json!({"answers": {"color": {"answers": ["blue"]}}})
    );
    session.finish();
}

#[test]
fn a_malformed_line_from_codex_is_skipped_and_the_turn_goes_on() {
    let fake = json!({ "after": { "turn/start": [
        {"$raw": "this is not json"},
        {"$raw": "[1, 2]"},
        delta("m", "still here"),
        completed("completed"),
    ]}});
    let mut session = Loop::ready_session(fake);
    session.send(&text("go"));
    let seen = session.until_turn_ends();
    assert_eq!(
        seen[0],
        AdapterMessage::Text {
            content: "still here".to_string()
        }
    );
    assert!(matches!(seen.last(), Some(AdapterMessage::TurnEnd { .. })));
    session.finish();
}

#[test]
fn codex_exiting_mid_turn_ends_the_session_with_its_exit_code() {
    let fake = json!({ "after": { "turn/start": [delta("m", "partial"), {"$exit": 3}]}});
    let mut session = Loop::ready_session(fake);
    session.send(&text("go"));
    let ended = session.next_matching(|m| matches!(m, AdapterMessage::SessionEnded { .. }));
    assert_eq!(
        ended,
        AdapterMessage::SessionEnded {
            exit_code: Some(3),
            signal: None
        }
    );
    session.finish();
}

#[test]
fn a_line_over_the_limit_ends_the_turn_with_an_error_and_interrupts_codex() {
    let fake = json!({ "after": { "turn/start": [
        delta("m", "before"),
        {"$raw_repeat": 64 * 1024 * 1024 + 1},
        {"$await_request": "turn/interrupt"},
    ]}});
    let mut session = Loop::ready_session(fake);
    session.send(&text("go"));
    let error = session.next_matching(|m| matches!(m, AdapterMessage::Error { .. }));
    assert!(matches!(
        error,
        AdapterMessage::Error {
            turn_ended: true,
            ..
        }
    ));
    let interrupt_seen = std::time::Instant::now();
    while session.recorded_call("turn/interrupt").is_empty() && interrupt_seen.elapsed() < WAIT {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(session.recorded_call("turn/interrupt").len(), 1);
    session.finish();
}

#[test]
fn a_codex_that_never_answers_initialize_fails_the_start_and_ends_the_session() {
    let mut session = Loop::start_with(
        json!({ "silent_initialize": true }),
        PathBuf::from(env!("CARGO_BIN_EXE_fake-codex")),
        Duration::from_millis(300),
    );
    session.start_session(&[]);
    let error = session.next_matching(|m| matches!(m, AdapterMessage::Error { .. }));
    assert!(matches!(
        error,
        AdapterMessage::Error {
            turn_ended: false,
            ..
        }
    ));
    let ended = session.next_matching(|m| matches!(m, AdapterMessage::SessionEnded { .. }));
    assert!(matches!(ended, AdapterMessage::SessionEnded { .. }));
    session.finish();
}

#[test]
fn a_rejected_thread_start_fails_the_start_and_ends_the_session() {
    let mut session = Loop::start(json!({ "results": { "thread/start": {"$error": "bad cwd"} } }));
    session.start_session(&[]);
    let error = session.next_matching(|m| matches!(m, AdapterMessage::Error { .. }));
    assert!(
        matches!(error, AdapterMessage::Error { ref content, .. } if content.contains("bad cwd"))
    );
    session.next_matching(|m| matches!(m, AdapterMessage::SessionEnded { .. }));
    session.finish();
}

#[test]
fn a_rejected_turn_start_ends_the_turn_with_an_error() {
    let mut session =
        Loop::ready_session(json!({ "results": { "turn/start": {"$error": "no model"} } }));
    session.send(&text("go"));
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
fn a_failed_turn_with_a_401_is_an_authentication_error() {
    let fake = json!({ "after": { "turn/start": [
        notify("error", json!({"willRetry": false, "error": {"message": "unauthorized", "codexErrorInfo": {"httpConnectionFailed": {"httpStatusCode": 401}}}})),
        json!({ "method": "turn/completed", "params": {"threadId": "thread-1", "turn": {"id": "turn-1", "status": "failed", "error": null}} }),
    ]}});
    let mut session = Loop::ready_session(fake);
    session.send(&text("go"));
    let seen = session.until_turn_ends();
    assert!(matches!(
        seen.last(),
        Some(AdapterMessage::Error {
            turn_ended: true,
            kind: Some(TurnErrorKind::AuthenticationFailed),
            ..
        })
    ));
    session.finish();
}

#[test]
fn a_second_message_waits_for_the_turn_in_progress() {
    let mut session = Loop::ready_session(simple_turn());
    session.send(&text("one"));
    session.send(&text("two"));
    session.until_turn_ends();
    session.until_turn_ends();
    let sent: Vec<Value> = session
        .recorded_call("turn/start")
        .iter()
        .map(|m| m["params"]["input"][0]["text"].clone())
        .collect();
    assert_eq!(sent, [json!("one"), json!("two")]);
    session.finish();
}

#[test]
fn launch_arguments_the_adapter_does_not_know_are_refused_before_codex_starts() {
    let mut session = Loop::start(json!({}));
    session.start_session(&["--yolo"]);
    session.next_matching(|m| matches!(m, AdapterMessage::Error { .. }));
    session.next_matching(|m| matches!(m, AdapterMessage::SessionEnded { .. }));
    assert!(!session.work.path().join("args.json").exists());
    session.finish();
}

#[test]
fn launch_settings_reach_thread_start_as_the_config_map() {
    let mut session = Loop::start(json!({}));
    session.start_session_with(
        None,
        None,
        &[],
        Some("{\"model_reasoning_summary\": \"auto\"}"),
    );
    session.next_matching(|m| matches!(m, AdapterMessage::SessionInit { .. }));
    let config = &session.recorded_call("thread/start")[0]["params"]["config"];
    assert_eq!(config, &json!({"model_reasoning_summary": "auto"}));
    session.finish();
}

#[test]
fn a_missing_codex_binary_fails_the_start_and_ends_the_session() {
    let mut session = Loop::start_with(
        json!({}),
        PathBuf::from("/nonexistent/codex"),
        Duration::from_secs(5),
    );
    session.start_session(&[]);
    session.next_matching(|m| matches!(m, AdapterMessage::Error { .. }));
    session.next_matching(|m| matches!(m, AdapterMessage::SessionEnded { .. }));
    session.finish();
}

#[test]
fn a_second_start_while_a_session_runs_is_refused_and_keeps_the_session() {
    let mut session = Loop::ready_session(simple_turn());
    session.start_session(&[]);
    let error = session.next_matching(|m| matches!(m, AdapterMessage::Error { .. }));
    assert!(matches!(
        error,
        AdapterMessage::Error {
            turn_ended: false,
            ..
        }
    ));
    session.send(&text("still works"));
    let seen = session.until_turn_ends();
    assert!(matches!(seen.last(), Some(AdapterMessage::TurnEnd { .. })));
    session.finish();
}

#[test]
fn the_current_session_id_is_the_thread_id_once_a_session_runs() {
    let mut session = Loop::start(json!({}));
    let before = ask_session_id(&mut session, "a");
    assert!(
        matches!(before, AdapterMessage::OperationFailed { ref error, .. } if error.code == OperationErrorCode::NoSession)
    );
    session.start_session(&[]);
    session.next_matching(|m| matches!(m, AdapterMessage::SessionInit { .. }));
    let after = ask_session_id(&mut session, "b");
    assert_eq!(
        after,
        AdapterMessage::CurrentSession {
            request_id: "b".to_string(),
            session_id: Some("thread-1".to_string()),
        }
    );
    session.finish();
}

fn parsed_config(session: &Loop) -> Value {
    let text = std::fs::read_to_string(session.work.path().join("config-parsed.json")).unwrap();
    serde_json::from_str(&text).unwrap()
}

fn all_strings(value: &Value, found: &mut Vec<String>) {
    match value {
        Value::String(s) => found.push(s.clone()),
        Value::Array(items) => items.iter().for_each(|v| all_strings(v, found)),
        Value::Object(map) => map.values().for_each(|v| all_strings(v, found)),
        _ => {}
    }
}

#[test]
fn codex_starts_with_a_config_that_routes_to_the_speedwave_proxy_and_turns_telemetry_off() {
    let session = Loop::ready_session(json!({}));
    let parsed = parsed_config(&session);
    let config = &parsed["config"];
    assert_eq!(config["model_provider"], "speedwave");
    let provider = &config["model_providers"]["speedwave"];
    assert_eq!(provider["base_url"], RESPONSES_BASE_URL);
    assert_eq!(provider["wire_api"], "responses");
    assert_eq!(provider["requires_openai_auth"], true);
    assert_eq!(provider["supports_websockets"], false);
    assert_eq!(config["projects"]["/workspace"]["trust_level"], "trusted");
    assert_eq!(config["analytics"]["enabled"], false);
    assert_eq!(config["feedback"]["enabled"], false);
    assert_eq!(config["check_for_update_on_startup"], false);
    assert_eq!(config["otel"]["metrics_exporter"], "none");
    assert_eq!(config["features"]["apps"], false);
    assert_eq!(
        config["project_doc_fallback_filenames"],
        json!(["CLAUDE.md"])
    );
    assert_eq!(
        config["mcp_servers"]["speedwave-hub"]["url"],
        "http://mcp-hub:4000"
    );
    assert_eq!(parsed["codex_home"], session.work.path().to_str().unwrap());
    session.finish();
}

#[test]
fn the_caller_token_reaches_codex_through_its_environment_and_never_the_config_file() {
    const SENTINEL: &str = "caller-token-sentinel-4711";
    std::env::set_var("SPEEDWAVE_CALLER_TOKEN", SENTINEL);
    let session = Loop::ready_session(json!({}));
    std::env::remove_var("SPEEDWAVE_CALLER_TOKEN");
    let parsed = parsed_config(&session);
    let header = "x-speedwave-proxy-auth";
    assert_eq!(parsed["resolved_headers"]["provider"][header], SENTINEL);
    assert_eq!(parsed["resolved_headers"]["hub"][header], SENTINEL);
    let mut strings = Vec::new();
    all_strings(&parsed["config"], &mut strings);
    assert!(strings.iter().all(|s| !s.contains(SENTINEL)));
    session.finish();
}

#[cfg(unix)]
#[test]
fn the_config_file_is_private_to_the_owner() {
    use std::os::unix::fs::PermissionsExt;
    let session = Loop::ready_session(json!({}));
    let mode = std::fs::metadata(session.work.path().join("config.toml"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    session.finish();
}

fn refused_start(adjust: impl FnOnce(&mut Environment)) -> Loop {
    let mut session = Loop::start_in(
        json!({}),
        PathBuf::from(env!("CARGO_BIN_EXE_fake-codex")),
        Duration::from_secs(30),
        adjust,
    );
    session.start_session(&[]);
    let error = session.next_matching(|m| matches!(m, AdapterMessage::Error { .. }));
    assert!(matches!(
        error,
        AdapterMessage::Error {
            turn_ended: false,
            ..
        }
    ));
    session.next_matching(|m| matches!(m, AdapterMessage::SessionEnded { .. }));
    assert!(!session.work.path().join("args.json").exists());
    session
}

#[test]
fn a_missing_or_malformed_responses_url_fails_the_start_before_codex_runs() {
    refused_start(|env| env.responses_base_url = None).finish();
    refused_start(|env| env.responses_base_url = Some("ftp://proxy/v1".to_string())).finish();
    refused_start(|env| env.mcp_hub_port = None).finish();
    refused_start(|env| env.responses_access = None).finish();
    refused_start(|env| env.responses_access = Some("password".to_string())).finish();
}

#[test]
fn the_chatgpt_access_leaves_the_provider_key_to_codex_and_approves_hub_tools() {
    let session = Loop::ready_session(json!({}));
    let parsed = parsed_config(&session);
    let provider = &parsed["config"]["model_providers"]["speedwave"];
    assert_eq!(provider["requires_openai_auth"], true);
    assert!(provider.get("env_key").is_none());
    assert!(parsed["provider_key"].is_null());
    assert_eq!(
        parsed["config"]["mcp_servers"]["speedwave-hub"]["default_tools_approval_mode"],
        "approve"
    );
    session.finish();
}

#[test]
fn the_api_key_access_gives_codex_a_placeholder_bearer_for_the_proxy_to_swap() {
    let mut session = Loop::start_in(
        json!({}),
        PathBuf::from(env!("CARGO_BIN_EXE_fake-codex")),
        Duration::from_secs(30),
        |env| env.responses_access = Some("api_key".to_string()),
    );
    session.start_session(&[]);
    session.next_matching(|m| matches!(m, AdapterMessage::SessionInit { .. }));
    let parsed = parsed_config(&session);
    let provider = &parsed["config"]["model_providers"]["speedwave"];
    assert_eq!(provider["requires_openai_auth"], false);
    assert_eq!(provider["env_key"], "OPENAI_API_KEY");
    assert_eq!(parsed["provider_key"], "speedwave-proxy-placeholder");
    session.finish();
}

#[test]
fn the_initialize_query_answers_with_the_static_model_list() {
    let mut session = Loop::start(json!({}));
    session.send(&CoreMessage::ControlQuery {
        request_id: "q".to_string(),
        query: ControlQuery::Initialize,
    });
    let reply = session.next_matching(|m| matches!(m, AdapterMessage::ControlReply { .. }));
    let AdapterMessage::ControlReply {
        result: ControlResult::Success { value },
        ..
    } = reply
    else {
        panic!("expected a success");
    };
    let models = value["models"].as_array().unwrap();
    assert!(!models.is_empty());
    assert!(models.iter().all(|m| m["value"].is_string()
        && m["displayName"].is_string()
        && m["supportedEffortLevels"].is_array()));
    session.finish();
}

#[test]
fn usage_queries_and_title_generation_are_rejected_with_a_message() {
    let mut session = Loop::start(json!({}));
    for query in [ControlQuery::Usage, ControlQuery::ContextUsage] {
        session.send(&CoreMessage::ControlQuery {
            request_id: "q".to_string(),
            query,
        });
        let reply = session.next_matching(|m| matches!(m, AdapterMessage::ControlReply { .. }));
        assert!(matches!(
            reply,
            AdapterMessage::ControlReply {
                result: ControlResult::Failure {
                    error: ControlError::Rejected { .. }
                },
                ..
            }
        ));
    }
    session.send(&CoreMessage::GenerateTitle {
        request_id: "t".to_string(),
        description: "hello".to_string(),
    });
    let reply = session.next_matching(|m| matches!(m, AdapterMessage::ControlReply { .. }));
    assert!(matches!(
        reply,
        AdapterMessage::ControlReply {
            result: ControlResult::Failure {
                error: ControlError::Rejected { .. }
            },
            ..
        }
    ));
    session.finish();
}

fn list_commands(session: &mut Loop, refresh: bool) -> AdapterMessage {
    session.send(&CoreMessage::ListCommands {
        request_id: "l".to_string(),
        refresh,
    });
    session.next_matching(|m| {
        matches!(
            m,
            AdapterMessage::CommandList { .. } | AdapterMessage::OperationFailed { .. }
        )
    })
}

#[test]
fn skills_become_commands_and_disabled_ones_are_left_out() {
    let skills = json!({ "data": [{ "cwd": "/w", "errors": [], "skills": [
        { "name": "review", "description": "long", "enabled": true, "path": "/p", "scope": "user",
          "interface": { "shortDescription": "Review code" } },
        { "name": "off", "description": "x", "enabled": false, "path": "/p", "scope": "user" },
        { "name": "deploy", "description": "Ship it", "enabled": true, "path": "/p", "scope": "repo",
          "pluginId": "ops" }
    ] }] });
    let mut session = Loop::ready_session(json!({ "results": { "skills/list": skills } }));
    let AdapterMessage::CommandList { commands, .. } = list_commands(&mut session, true) else {
        panic!("expected a command list");
    };
    let names: Vec<&str> = commands.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["review", "deploy"]);
    assert_eq!(commands[0].description.as_deref(), Some("Review code"));
    assert_eq!(commands[0].kind, CommandKind::Skill);
    assert_eq!(commands[1].kind, CommandKind::Plugin);
    assert_eq!(commands[1].plugin.as_deref(), Some("ops"));
    let call = &session.recorded_call("skills/list")[0]["params"];
    assert_eq!(call["forceReload"], true);
    assert_eq!(call["cwds"], json!([session.work.path().to_str().unwrap()]));
    session.finish();
}

#[test]
fn listing_commands_without_a_session_fails_with_no_session() {
    let mut session = Loop::start(json!({}));
    let reply = list_commands(&mut session, false);
    assert!(matches!(
        reply,
        AdapterMessage::OperationFailed { operation: Operation::ListCommands, ref error, .. }
            if error.code == OperationErrorCode::NoSession
    ));
    session.finish();
}

fn history_turns() -> Value {
    json!({ "$pages": [
        { "data": [{ "id": "turn-a", "status": "completed", "startedAt": 1_700_000_000,
            "completedAt": 1_700_000_060, "items": [
            { "type": "userMessage", "id": "u1",
              "content": [{ "type": "text", "text": "list files", "text_elements": [] }] },
            { "type": "reasoning", "id": "r1", "summary": ["thinking hard"], "content": [] },
            { "type": "commandExecution", "id": "c1", "command": "ls", "cwd": "/w",
              "status": "completed", "aggregatedOutput": "a b", "exitCode": 0,
              "commandActions": [] },
            { "type": "agentMessage", "id": "m1", "text": "two files" }
        ] }], "nextCursor": "page-2" },
        { "data": [{ "id": "turn-b", "status": "completed", "startedAt": 1_700_000_100,
            "completedAt": 1_700_000_110, "items": [
            { "type": "userMessage", "id": "u2",
              "content": [{ "type": "text", "text": "thanks", "text_elements": [] }] },
            { "type": "agentMessage", "id": "m2", "text": "welcome" }
        ] }] }
    ] })
}

fn export(session: &mut Loop, id: &str) -> Vec<AdapterMessage> {
    session.send(&CoreMessage::ExportHistory {
        request_id: "e".to_string(),
        session_id: id.to_string(),
    });
    let mut seen = Vec::new();
    loop {
        let message = session.next_matching(|m| {
            matches!(
                m,
                AdapterMessage::HistoryChunk { .. } | AdapterMessage::OperationFailed { .. }
            )
        });
        let last = matches!(
            message,
            AdapterMessage::HistoryChunk { last: true, .. }
                | AdapterMessage::OperationFailed { .. }
        );
        seen.push(message);
        if last {
            return seen;
        }
    }
}

#[test]
fn an_export_reads_every_page_of_turns_without_a_running_session() {
    let mut session = Loop::start(json!({ "results": { "thread/turns/list": history_turns() } }));
    let seen = export(&mut session, "thread-1");
    let AdapterMessage::HistoryChunk { messages, .. } = &seen[0] else {
        panic!("expected a chunk");
    };
    let roles: Vec<_> = messages.iter().map(|m| format!("{:?}", m.role)).collect();
    assert_eq!(roles, ["User", "Assistant", "User", "Assistant"]);
    assert_eq!(messages[0].content, "list files");
    assert_eq!(messages[1].content, "two files");
    assert_eq!(messages[3].content, "welcome");
    assert_eq!(
        messages[1].timestamp.as_deref(),
        Some("2023-11-14T22:14:20.000Z")
    );
    let blocks = messages[1].blocks.as_ref().unwrap();
    assert!(matches!(blocks[0], HistoryBlock::Thinking { .. }));
    assert!(matches!(
        blocks[1],
        HistoryBlock::ToolUse { ref tool_id, kind: ToolKind::Bash, .. } if tool_id == "c1"
    ));
    assert!(matches!(blocks[2], HistoryBlock::Text { .. }));
    assert!(messages[3].blocks.is_none());
    let pages = session.recorded_call("thread/turns/list");
    assert_eq!(pages.len(), 2);
    assert_eq!(pages[0]["params"]["threadId"], "thread-1");
    assert_eq!(pages[1]["params"]["cursor"], "page-2");
    session.finish();
}

#[test]
fn an_export_of_an_unknown_thread_fails_as_not_found() {
    let mut session = Loop::start(
        json!({ "results": { "thread/turns/list": { "$error": "thread not found: x" } } }),
    );
    let seen = export(&mut session, "x");
    assert!(matches!(
        seen.last(),
        Some(AdapterMessage::OperationFailed { operation: Operation::ExportHistory, error, .. })
            if error.code == OperationErrorCode::NotFound
    ));
    session.finish();
}

#[test]
fn a_start_that_resumes_at_a_message_forks_the_thread_through_that_turn() {
    let mut session = Loop::start(json!({
        "results": {
            "thread/turns/list": history_turns(),
            "thread/fork": { "thread": { "id": "forked" }, "model": "m" }
        }
    }));
    session.start_session_with(Some("thread-1"), Some("m1"), &[], None);
    let init = session.next_matching(|m| matches!(m, AdapterMessage::SessionInit { .. }));
    assert!(
        matches!(init, AdapterMessage::SessionInit { session_id: Some(ref id), .. } if id == "forked")
    );
    let fork = &session.recorded_call("thread/fork")[0]["params"];
    assert_eq!(fork["threadId"], "thread-1");
    assert_eq!(fork["lastTurnId"], "turn-a");
    assert_eq!(fork["excludeTurns"], true);
    assert!(session.recorded_call("thread/resume").is_empty());
    session.finish();
}

#[test]
fn resuming_at_a_message_the_thread_does_not_have_fails_the_start() {
    let mut session = Loop::start(json!({ "results": { "thread/turns/list": history_turns() } }));
    session.start_session_with(Some("thread-1"), Some("nope"), &[], None);
    session.next_matching(|m| matches!(m, AdapterMessage::Error { .. }));
    session.next_matching(|m| matches!(m, AdapterMessage::SessionEnded { .. }));
    assert!(session.recorded_call("thread/fork").is_empty());
    session.finish();
}
