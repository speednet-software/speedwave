//! The adapter loop against a fake `opencode serve`.

#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: panics on setup failure are acceptable"
)]

use serde_json::{json, Value};
use speedwave_harness_protocol::{
    encode_core_line, AdapterMessage, AdapterReader, ControlError, ControlQuery, ControlResult,
    CoreMessage, Operation, OperationErrorCode, ToolKind, TurnErrorKind, WireContentBlock,
};
use speedwave_opencode_adapter::{run, Config, Reconnect};
use std::io::{pipe, BufRead, BufReader, PipeWriter, Write};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Mutex, Once};
use std::thread::JoinHandle;
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(30);
const SESSION: &str = "ses_fake1";
const MODEL: &str = "claude-sonnet-5-5";

static LOGS: Mutex<Vec<String>> = Mutex::new(Vec::new());
static INIT_LOGGER: Once = Once::new();

struct Capture;

impl log::Log for Capture {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }
    fn log(&self, record: &log::Record<'_>) {
        LOGS.lock().unwrap().push(record.args().to_string());
    }
    fn flush(&self) {}
}

fn capture_logs() {
    INIT_LOGGER.call_once(|| {
        log::set_logger(&Capture).unwrap();
        log::set_max_level(log::LevelFilter::Trace);
    });
}

fn logged() -> String {
    LOGS.lock().unwrap().join("\n")
}

fn llm_file() -> Value {
    json!({"providers": [
        {"name": "sw-anthropic", "kind": "anthropic", "base_url": "http://proxy:4000/v1",
         "caller_token_file": "/run/speedwave/secrets/caller-token",
         "models": [{"id": MODEL, "context_window": 200000}]},
        {"name": "sw-local", "kind": "custom", "base_url": "http://proxy:4000/v1",
         "caller_token_file": "/run/speedwave/secrets/caller-token",
         "models": [{"id": "local/qwen3-32b", "context_window": 32768}]}
    ]})
}

struct Loop {
    to_core: PipeWriter,
    from_adapter: Receiver<String>,
    reader: AdapterReader,
    work: tempfile::TempDir,
    seen: Vec<String>,
    done: Option<JoinHandle<std::io::Result<()>>>,
}

impl Loop {
    fn start(script: Value) -> Self {
        Self::start_with(
            script,
            Some(llm_file().to_string()),
            Duration::from_secs(30),
        )
    }

    fn start_with(script: Value, llm: Option<String>, ready_timeout: Duration) -> Self {
        capture_logs();
        let work = tempfile::tempdir().unwrap();
        std::fs::write(work.path().join("fake-opencode.json"), script.to_string()).unwrap();
        let llm_path = work.path().join("llm.json");
        if let Some(text) = &llm {
            std::fs::write(&llm_path, text).unwrap();
        }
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
            opencode_binary: PathBuf::from(env!("CARGO_BIN_EXE_fake-opencode")),
            llm_file: llm.map(|_| llm_path),
            home: work.path().to_str().unwrap().to_string(),
            ready_timeout,
            reconnect: Reconnect {
                initial: Duration::from_millis(150),
                max: Duration::from_millis(300),
                give_up_after: 50,
            },
        };
        let done = std::thread::spawn(move || run(config, BufReader::new(input), output));
        Self {
            to_core,
            from_adapter,
            reader: AdapterReader::new(),
            work,
            seen: Vec::new(),
            done: Some(done),
        }
    }

    fn send(&mut self, message: &CoreMessage) {
        self.to_core
            .write_all(encode_core_line(message).unwrap().as_bytes())
            .unwrap();
        self.to_core.flush().unwrap();
    }

    fn next(&mut self) -> AdapterMessage {
        let line = self.from_adapter.recv_timeout(WAIT).expect("adapter line");
        self.seen.push(line.clone());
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
        let mut out = Vec::new();
        loop {
            let message = self.next();
            let ends = matches!(
                message,
                AdapterMessage::TurnEnd { .. }
                    | AdapterMessage::Error {
                        turn_ended: true,
                        ..
                    }
            );
            out.push(message);
            if ends {
                return out;
            }
        }
    }

    fn start_session(&mut self, launch_args: Vec<String>) {
        self.start_session_with(Some(MODEL), None, None, launch_args);
    }

    fn start_session_with(
        &mut self,
        model: Option<&str>,
        resume: Option<&str>,
        resume_at: Option<&str>,
        launch_args: Vec<String>,
    ) {
        self.send(&CoreMessage::StartSession {
            model: model.map(str::to_string),
            effort: None,
            resume_session_id: resume.map(str::to_string),
            resume_at_message: resume_at.map(str::to_string),
            working_dir: self.work.path().to_str().unwrap().to_string(),
            launch_args,
            launch_settings: None,
            resume_snapshot: None,
        });
    }

    fn started(script: Value) -> Self {
        let mut session = Self::start(script);
        session.start_session(Vec::new());
        session.next_matching(|m| matches!(m, AdapterMessage::SessionInit { .. }));
        session
    }

    fn say(&mut self, text: &str) {
        self.send(&CoreMessage::UserMessage {
            blocks: vec![WireContentBlock::Text {
                text: text.to_string(),
            }],
        });
    }

    fn requests(&self) -> Vec<Value> {
        let text =
            std::fs::read_to_string(self.work.path().join("requests.ndjson")).unwrap_or_default();
        text.lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    fn requests_to(&self, method: &str, path_end: &str) -> Vec<Value> {
        self.requests()
            .into_iter()
            .filter(|r| r["method"] == method && r["path"].as_str().unwrap().ends_with(path_end))
            .collect()
    }

    fn file(&self, name: &str) -> String {
        std::fs::read_to_string(self.work.path().join(name)).unwrap()
    }

    fn finish(mut self) {
        drop(self.to_core);
        self.done.take().unwrap().join().unwrap().unwrap();
    }
}

fn event(kind: &str, data: Value) -> Value {
    let mut data = data;
    data["sessionID"] = json!(SESSION);
    json!({"emit": {"type": kind, "data": data}})
}

fn text_delta(message: &str, delta: &str) -> Value {
    event(
        "session.text.delta",
        json!({"assistantMessageID": message, "ordinal": 0, "delta": delta}),
    )
}

fn step_ended(message: &str, input: u64, output: u64) -> Value {
    event(
        "session.step.ended",
        json!({"assistantMessageID": message, "finish": "stop", "cost": 0.0,
               "tokens": {"input": input, "output": output, "reasoning": 0, "cache": {"read": 0, "write": 0}}}),
    )
}

fn succeeded() -> Value {
    event("session.execution.succeeded", json!({}))
}

fn user_message() -> Value {
    json!({"id": "msg_u1", "type": "user", "time": {"created": 1}, "text": "hi"})
}

fn assistant(id: &str, completed: bool, content: Value) -> Value {
    let time = if completed {
        json!({"created": 2, "completed": 3})
    } else {
        json!({"created": 2})
    };
    json!({"id": id, "type": "assistant", "time": time, "agent": "build",
           "model": {"id": MODEL, "providerID": "sw-anthropic"}, "content": content,
           "tokens": {"input": 4, "output": 6, "reasoning": 0, "cache": {"read": 0, "write": 0}}})
}

fn script(steps: Vec<Value>) -> Value {
    json!({"turns": [{"steps": steps}]})
}

fn texts(messages: &[AdapterMessage]) -> Vec<String> {
    messages
        .iter()
        .filter_map(|m| match m {
            AdapterMessage::Text { content } => Some(content.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn ready_is_the_first_line_and_the_session_starts_once_the_providers_are_listed() {
    let mut session = Loop::start(
        json!({"ready_after_ms": 700, "commands": [{"name": "init", "description": "d"}]}),
    );
    assert!(matches!(
        session.next(),
        AdapterMessage::Ready {
            protocol_version: 1
        }
    ));

    session.start_session(Vec::new());
    let init = session.next_matching(|m| matches!(m, AdapterMessage::SessionInit { .. }));

    let AdapterMessage::SessionInit {
        model,
        session_id,
        slash_commands,
    } = init
    else {
        unreachable!()
    };
    assert_eq!(model, MODEL);
    assert_eq!(session_id.as_deref(), Some(SESSION));
    assert_eq!(slash_commands.unwrap()[0].name, "init");
    assert!(session.requests_to("GET", "/api/provider").len() >= 2);
    let create = &session.requests_to("POST", "/api/session")[0];
    assert_eq!(
        create["body"]["model"],
        json!({"id": MODEL, "providerID": "sw-anthropic"})
    );
    assert_eq!(
        create["body"]["location"]["directory"],
        session.work.path().to_str().unwrap()
    );
    session.finish();
}

#[test]
fn a_provider_list_that_never_fills_ends_the_start_with_a_visible_error() {
    let mut session = Loop::start_with(
        json!({"ready_never": true}),
        Some(llm_file().to_string()),
        Duration::from_millis(700),
    );
    session.start_session(Vec::new());

    let error = session.next_matching(|m| matches!(m, AdapterMessage::Error { .. }));

    assert!(
        matches!(&error, AdapterMessage::Error { content, turn_ended: false, .. } if content.contains("did not list its providers"))
    );
    assert!(matches!(
        session.next(),
        AdapterMessage::SessionEnded { .. }
    ));
    session.finish();
}

#[test]
fn rejected_credentials_end_the_start_without_waiting_for_the_timeout() {
    let mut session = Loop::start(json!({"unauthorized": true}));
    session.start_session(Vec::new());

    let error = session.next_matching(|m| matches!(m, AdapterMessage::Error { .. }));

    assert!(
        matches!(&error, AdapterMessage::Error { content, .. } if content.contains("credentials"))
    );
    assert!(matches!(
        session.next(),
        AdapterMessage::SessionEnded { .. }
    ));
    session.finish();
}

#[test]
fn a_server_that_exits_before_it_is_ready_is_reported_with_its_exit_code() {
    let mut session = Loop::start(json!({"exit_on_start": 2}));
    session.start_session(Vec::new());

    let error = session.next_matching(|m| matches!(m, AdapterMessage::Error { .. }));

    assert!(matches!(&error, AdapterMessage::Error { content, .. } if content.contains("code 2")));
    session.finish();
}

#[test]
fn a_missing_or_invalid_provider_file_is_a_visible_error_that_does_not_echo_it() {
    let mut missing = Loop::start_with(json!({}), None, Duration::from_secs(5));
    missing.start_session(Vec::new());
    let error = missing.next_matching(|m| matches!(m, AdapterMessage::Error { .. }));
    assert!(
        matches!(&error, AdapterMessage::Error { content, .. } if content.contains("SPEEDWAVE_OPENCODE_LLM_FILE"))
    );
    missing.finish();

    let bad = json!({"providers": [{"name": "evil-sentinel-1", "kind": "custom", "base_url": "http://x",
        "caller_token_file": "/t", "models": [{"id": "m", "context_window": 1}]}]});
    let mut invalid = Loop::start_with(json!({}), Some(bad.to_string()), Duration::from_secs(5));
    invalid.start_session(Vec::new());
    let error = invalid.next_matching(|m| matches!(m, AdapterMessage::Error { .. }));
    assert!(
        matches!(&error, AdapterMessage::Error { content, .. } if content.contains("name") && !content.contains("evil-sentinel-1"))
    );
    assert!(!logged().contains("evil-sentinel-1"));
    invalid.finish();
}

#[test]
fn the_server_gets_a_random_password_in_its_environment_and_never_in_argv_logs_or_output() {
    let mut session = Loop::started(script(vec![
        text_delta("msg_a1", "ok"),
        step_ended("msg_a1", 1, 1),
        succeeded(),
    ]));
    session.say("hi");
    session.until_turn_ends();

    let password = session.file("password.txt");
    let args = session.file("args.json");
    assert_eq!(password.len(), 64);
    assert!(!args.contains(&password));
    assert!(args.contains("127.0.0.1") && args.contains("serve"));
    assert!(!logged().contains(&password));
    assert!(session.seen.iter().all(|line| !line.contains(&password)));
    let env: Value = serde_json::from_str(&session.file("env.json")).unwrap();
    assert!(!env["config"].as_str().unwrap().contains(&password));
    assert_eq!(env["anthropic_key_present"], false);
    assert_eq!(env["project_config_disabled"], "1");
    session.finish();
}

#[test]
fn the_generated_configuration_reaches_the_server_with_the_permissions_of_the_mode() {
    let allow = Loop::started(json!({}));
    let config: Value = serde_json::from_str(allow.file("env.json").as_str()).unwrap();
    let config: Value = serde_json::from_str(config["config"].as_str().unwrap()).unwrap();
    assert_eq!(
        config["providers"]["sw-local"]["models"]["local/qwen3-32b"]["limit"]["context"],
        32768
    );
    assert_eq!(config["permissions"].as_array().unwrap().len(), 1);
    allow.finish();

    let mut read_only = Loop::start(json!({}));
    read_only.start_session(vec!["--read-only".to_string()]);
    read_only.next_matching(|m| matches!(m, AdapterMessage::SessionInit { .. }));
    let env: Value = serde_json::from_str(read_only.file("env.json").as_str()).unwrap();
    let config: Value = serde_json::from_str(env["config"].as_str().unwrap()).unwrap();
    assert_eq!(
        config["permissions"][1],
        json!({"action": "edit", "resource": "*", "effect": "deny"})
    );
    assert_eq!(
        config["permissions"][2],
        json!({"action": "shell", "resource": "*", "effect": "deny"})
    );
    read_only.finish();
}

#[test]
fn a_text_turn_streams_text_and_ends_with_usage_and_no_cost() {
    let mut session = Loop::started(script(vec![
        text_delta("msg_a1", "Hel"),
        text_delta("msg_a1", "lo"),
        step_ended("msg_a1", 11, 5),
        succeeded(),
        event("session.idle", json!({})),
    ]));

    session.say("hi");
    let turn = session.until_turn_ends();

    assert!(matches!(turn[0], AdapterMessage::TurnStarted { .. }));
    assert_eq!(texts(&turn), vec!["Hel", "lo"]);
    let AdapterMessage::TurnEnd {
        session_id,
        total_cost,
        turn_cost,
        usage,
        turn_usage,
        result_text,
        model,
        context_window_size,
        ..
    } = turn.last().unwrap()
    else {
        panic!("turn end")
    };
    assert_eq!(session_id.as_deref(), Some(SESSION));
    assert_eq!((*total_cost, *turn_cost), (None, None));
    assert_eq!(usage.as_ref().unwrap().input_tokens, 11);
    assert_eq!(turn_usage.unwrap().output_tokens, 5);
    assert_eq!(result_text.as_deref(), Some("Hello"));
    assert_eq!(model.as_deref(), Some(MODEL));
    assert_eq!(*context_window_size, Some(200000));
    assert_eq!(
        session.requests_to("POST", "/prompt")[0]["body"],
        json!({"text": "hi"})
    );
    session.say("again");
    assert!(session
        .from_adapter
        .recv_timeout(Duration::from_millis(600))
        .is_ok());
    session.finish();
}

#[test]
fn a_tool_turn_and_reasoning_map_onto_the_protocol_kinds() {
    let mut session = Loop::started(script(vec![
        event(
            "session.reasoning.delta",
            json!({"assistantMessageID": "msg_a1", "ordinal": 0, "delta": "think"}),
        ),
        event(
            "session.tool.input.started",
            json!({"assistantMessageID": "msg_a1", "id": "toolu_1", "name": "bash"}),
        ),
        event(
            "session.tool.input.delta",
            json!({"assistantMessageID": "msg_a1", "id": "toolu_1", "delta": "{\"command\""}),
        ),
        event(
            "session.tool.called",
            json!({"assistantMessageID": "msg_a1", "id": "toolu_1", "input": {"command": "ls"}, "executed": true}),
        ),
        event(
            "session.tool.success",
            json!({"assistantMessageID": "msg_a1", "id": "toolu_1", "content": [{"type": "text", "text": "a.txt"}]}),
        ),
        event(
            "session.tool.called",
            json!({"assistantMessageID": "msg_a1", "id": "toolu_2", "input": {"x": 1}, "executed": true}),
        ),
        event(
            "session.tool.failed",
            json!({"assistantMessageID": "msg_a1", "id": "toolu_2", "error": {"type": "tool", "message": "boom"}}),
        ),
        step_ended("msg_a1", 1, 1),
        succeeded(),
    ]));

    session.say("list");
    let turn = session.until_turn_ends();

    assert!(turn
        .iter()
        .any(|m| matches!(m, AdapterMessage::Thinking { content } if content == "think")));
    assert!(turn.iter().any(|m| matches!(m, AdapterMessage::ToolStart { tool_id, kind: ToolKind::Bash, .. } if tool_id == "toolu_1")));
    assert!(turn.iter().any(|m| matches!(m, AdapterMessage::ToolInputComplete { tool_id, input } if tool_id == "toolu_1" && matches!(input, speedwave_harness_protocol::NormalizedToolInput::Bash { command } if command == "ls"))));
    assert!(turn.iter().any(|m| matches!(m, AdapterMessage::ToolResult { tool_id, content, is_error: false } if tool_id == "toolu_1" && content == "a.txt")));
    assert!(turn.iter().any(|m| matches!(m, AdapterMessage::ToolResult { tool_id, content, is_error: true } if tool_id == "toolu_2" && content == "boom")));
    session.finish();
}

#[test]
fn a_failed_run_with_a_rejected_key_ends_the_turn_as_an_authentication_error() {
    let mut session = Loop::started(script(vec![event(
        "session.execution.failed",
        json!({"error": {"type": "api", "message": "invalid x-api-key", "status": 401}}),
    )]));

    session.say("hi");
    let turn = session.until_turn_ends();

    assert!(matches!(
        turn.last().unwrap(),
        AdapterMessage::Error {
            turn_ended: true,
            kind: Some(TurnErrorKind::AuthenticationFailed),
            ..
        }
    ));
    session.finish();
}

#[test]
fn a_prompt_for_a_permission_is_answered_by_the_mode_and_the_turn_goes_on() {
    let asked = |id: &str, action: &str| {
        event(
            "permission.asked",
            json!({"id": id, "action": action, "resources": ["/w/.env"]}),
        )
    };
    let steps = vec![
        asked("per_1", "read"),
        asked("per_2", "shell"),
        json!({"await_replies": 2}),
        text_delta("msg_a1", "done"),
        succeeded(),
    ];
    let mut allow = Loop::started(script(steps.clone()));
    allow.say("go");
    allow.until_turn_ends();
    let replies: Vec<Value> = allow
        .requests()
        .into_iter()
        .filter(|r| r["path"].as_str().unwrap().contains("/permission/"))
        .collect();
    assert_eq!(
        replies
            .iter()
            .map(|r| r["body"]["decision"].clone())
            .collect::<Vec<_>>(),
        vec![json!("once"), json!("once")]
    );
    allow.finish();

    let mut read_only = Loop::start(script(steps));
    read_only.start_session(vec!["--read-only".to_string()]);
    read_only.next_matching(|m| matches!(m, AdapterMessage::SessionInit { .. }));
    read_only.say("go");
    let turn = read_only.until_turn_ends();
    let replies: Vec<Value> = read_only
        .requests()
        .into_iter()
        .filter(|r| r["path"].as_str().unwrap().contains("/permission/"))
        .collect();
    assert_eq!(
        replies[0]["path"].as_str().unwrap(),
        format!("/api/session/{SESSION}/permission/per_1/reply")
    );
    assert_eq!(
        replies
            .iter()
            .map(|r| r["body"]["decision"].clone())
            .collect::<Vec<_>>(),
        vec![json!("once"), json!("reject")]
    );
    assert!(turn
        .iter()
        .any(|m| matches!(m, AdapterMessage::Text { content } if content == "done")));
    read_only.finish();
}

#[test]
fn an_interrupt_reaches_the_server_and_the_turn_ends() {
    let mut config = script(vec![
        text_delta("msg_a1", "working"),
        json!({"sleep_ms": 20000}),
    ]);
    config["on_interrupt"] = json!([event(
        "session.execution.interrupted",
        json!({"reason": "user"})
    )]);
    let mut session = Loop::started(config);

    session.say("long");
    session.next_matching(|m| matches!(m, AdapterMessage::Text { .. }));
    session.send(&CoreMessage::InterruptTurn);
    let turn = session.until_turn_ends();

    assert!(matches!(
        turn.last().unwrap(),
        AdapterMessage::TurnEnd { .. }
    ));
    assert_eq!(session.requests_to("POST", "/interrupt").len(), 1);
    session.finish();
}

#[test]
fn the_model_is_switched_by_request_and_by_a_typed_command() {
    let mut session = Loop::started(json!({}));

    session.send(&CoreMessage::SetModel {
        request_id: "r1".into(),
        model: "local/qwen3-32b".into(),
    });
    let reply = session.next_matching(|m| matches!(m, AdapterMessage::ControlReply { .. }));
    assert!(matches!(
        reply,
        AdapterMessage::ControlReply {
            result: ControlResult::Success { .. },
            ..
        }
    ));
    session.send(&CoreMessage::SetModel {
        request_id: "r2".into(),
        model: "nope".into(),
    });
    let reply = session.next_matching(
        |m| matches!(m, AdapterMessage::ControlReply { request_id, .. } if request_id == "r2"),
    );
    assert!(matches!(
        reply,
        AdapterMessage::ControlReply {
            result: ControlResult::Failure {
                error: ControlError::Rejected { .. }
            },
            ..
        }
    ));

    session.say(&format!("/model {MODEL}"));
    let turn = session.until_turn_ends();
    assert!(
        matches!(turn.last().unwrap(), AdapterMessage::TurnEnd { model: Some(m), .. } if m == MODEL)
    );
    session.say("/model unknown-model");
    let turn = session.until_turn_ends();
    assert!(turn
        .iter()
        .any(|m| matches!(m, AdapterMessage::ModelCommandRefused { .. })));

    let switches = session.requests_to("POST", "/model");
    assert_eq!(
        switches[0]["body"],
        json!({"model": {"id": "local/qwen3-32b", "providerID": "sw-local"}})
    );
    assert_eq!(switches.len(), 2);
    assert!(session.requests_to("POST", "/prompt").is_empty());
    session.finish();
}

#[test]
fn a_stream_cut_mid_turn_is_repaired_from_the_conversation_without_loss_or_repeats() {
    let partial = assistant(
        "msg_a1",
        false,
        json!([{"type": "text", "text": "Hello wor"}]),
    );
    let complete = assistant(
        "msg_a1",
        true,
        json!([{"type": "text", "text": "Hello world"}]),
    );
    let mut session = Loop::started(script(vec![
        text_delta("msg_a1", "Hel"),
        json!({"sleep_ms": 100}),
        json!({"cut": true}),
        text_delta("msg_a1", "lo wor"),
        json!({"store": [user_message(), partial]}),
        json!({"sleep_ms": 700}),
        text_delta("msg_a1", "ld"),
        json!({"store": [complete]}),
        step_ended("msg_a1", 9, 9),
        json!({"idle": true}),
        succeeded(),
    ]));

    session.say("hi");
    let turn = session.until_turn_ends();

    assert_eq!(texts(&turn), vec!["Hel", "lo wor", "ld"]);
    let AdapterMessage::TurnEnd {
        result_text,
        turn_usage,
        ..
    } = turn.last().unwrap()
    else {
        panic!("turn end")
    };
    assert_eq!(result_text.as_deref(), Some("Hello world"));
    assert_eq!(turn_usage.unwrap().input_tokens, 4);
    session.finish();
}

#[test]
fn a_turn_that_ended_while_the_stream_was_down_is_ended_from_the_session_state() {
    let complete = assistant(
        "msg_a1",
        true,
        json!([
            {"type": "text", "text": "Done."},
            {"type": "tool", "id": "toolu_9", "name": "read", "state": {"status": "completed", "input": {"filePath": "/w/a"}, "content": [{"type": "text", "text": "body"}]}}
        ]),
    );
    let mut session = Loop::started(script(vec![
        json!({"cut": true}),
        json!({"store": [user_message(), complete]}),
        json!({"idle": true}),
    ]));

    session.say("hi");
    let turn = session.until_turn_ends();

    assert!(turn.iter().any(|m| matches!(
        m,
        AdapterMessage::ToolStart {
            kind: ToolKind::Read,
            ..
        }
    )));
    assert!(turn
        .iter()
        .any(|m| matches!(m, AdapterMessage::ToolResult { content, .. } if content == "body")));
    assert_eq!(texts(&turn), vec!["Done."]);
    assert!(matches!(
        turn.last().unwrap(),
        AdapterMessage::TurnEnd { .. }
    ));
    session.finish();
}

#[test]
fn garbage_and_oversize_events_are_survived_and_never_logged() {
    let complete = assistant("msg_a1", true, json!([{"type": "text", "text": "Hello"}]));
    let mut session = Loop::started(script(vec![
        json!({"emit_raw": "SECRET-SENTINEL-2 not json"}),
        text_delta("msg_a1", "He"),
        json!({"emit_oversize": 9 * 1024 * 1024}),
        json!({"store": [user_message(), complete]}),
        json!({"idle": true}),
        succeeded(),
    ]));

    session.say("hi");
    let turn = session.until_turn_ends();

    assert_eq!(texts(&turn), vec!["He", "llo"]);
    assert!(matches!(
        turn.last().unwrap(),
        AdapterMessage::TurnEnd { .. }
    ));
    assert!(!logged().contains("SECRET-SENTINEL-2"));
    session.finish();
}

#[test]
fn a_server_that_dies_during_a_turn_ends_the_turn_and_the_session() {
    let mut config = script(vec![text_delta("msg_a1", "x"), json!({"sleep_ms": 20000})]);
    config["exit_after_ms"] = json!(2500);
    let mut session = Loop::started(config);

    session.say("hi");
    let turn = session.until_turn_ends();
    let ended = session.next_matching(|m| matches!(m, AdapterMessage::SessionEnded { .. }));

    assert!(matches!(
        turn.last().unwrap(),
        AdapterMessage::Error {
            turn_ended: true,
            ..
        }
    ));
    assert!(matches!(
        ended,
        AdapterMessage::SessionEnded {
            exit_code: Some(3),
            ..
        }
    ));
    session.finish();
}

#[test]
fn commands_session_id_and_history_are_answered_and_unsupported_queries_are_refused() {
    let messages = vec![
        user_message(),
        assistant("msg_a1", true, json!([{"type": "text", "text": "one"}])),
        json!({"id": "msg_u2", "type": "user", "time": {"created": 4}, "text": "two"}),
    ];
    let mut config = json!({"commands": [{"name": "init"}, {"name": "review", "description": "r"}], "page_size": 2});
    config["turns"] = json!([{"steps": [json!({"store": messages})]}]);
    let mut session = Loop::started(config);
    session.say("seed");
    session.next_matching(|m| matches!(m, AdapterMessage::TurnStarted { .. }));
    std::thread::sleep(Duration::from_millis(300));

    session.send(&CoreMessage::ListCommands {
        request_id: "c1".into(),
        refresh: true,
    });
    let list = session.next_matching(|m| matches!(m, AdapterMessage::CommandList { .. }));
    assert!(
        matches!(&list, AdapterMessage::CommandList { commands, .. } if commands.len() == 2 && commands[1].description.as_deref() == Some("r"))
    );

    session.send(&CoreMessage::CurrentSessionId {
        request_id: "s1".into(),
    });
    let current = session.next_matching(|m| matches!(m, AdapterMessage::CurrentSession { .. }));
    assert!(
        matches!(current, AdapterMessage::CurrentSession { session_id: Some(id), .. } if id == SESSION)
    );

    session.send(&CoreMessage::ExportHistory {
        request_id: "h1".into(),
        session_id: SESSION.into(),
    });
    let chunk = session.next_matching(|m| matches!(m, AdapterMessage::HistoryChunk { .. }));
    let AdapterMessage::HistoryChunk { messages, last, .. } = chunk else {
        unreachable!()
    };
    assert_eq!(messages.len(), 3);
    assert!(last);

    session.send(&CoreMessage::ExportHistory {
        request_id: "h2".into(),
        session_id: "nosuch".into(),
    });
    let failed = session.next_matching(|m| matches!(m, AdapterMessage::OperationFailed { .. }));
    assert!(
        matches!(failed, AdapterMessage::OperationFailed { operation: Operation::ExportHistory, error, .. } if error.code == OperationErrorCode::InvalidRequest)
    );

    for query in [
        CoreMessage::ControlQuery {
            request_id: "q1".into(),
            query: ControlQuery::Usage,
        },
        CoreMessage::SetEffort {
            request_id: "q2".into(),
            level: "high".into(),
        },
        CoreMessage::GenerateTitle {
            request_id: "q3".into(),
            description: "d".into(),
        },
    ] {
        session.send(&query);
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
    session.finish();
}

#[test]
fn a_slash_command_of_the_server_runs_as_a_command_and_other_text_as_a_prompt() {
    let mut session = Loop::started(json!({"commands": [{"name": "review"}]}));

    session.say("/review the diff");
    session.next_matching(|m| matches!(m, AdapterMessage::TurnStarted { .. }));
    let command = session.requests_to("POST", "/command");
    assert_eq!(
        command[0]["body"],
        json!({"name": "review", "text": "the diff"})
    );
    session.say("/unknown thing");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(session.requests_to("POST", "/prompt").len(), 1);
    session.finish();
}

#[test]
fn a_resumed_session_is_looked_up_and_not_created_and_a_resume_from_a_message_is_refused() {
    let mut session = Loop::start(json!({}));
    session.start_session_with(Some(MODEL), Some("ses_old"), None, Vec::new());
    session.next_matching(|m| matches!(m, AdapterMessage::SessionInit { .. }));
    assert!(session.requests_to("POST", "/api/session").is_empty());
    assert_eq!(session.requests_to("GET", "/api/session/ses_old").len(), 1);
    assert_eq!(
        session
            .requests_to("POST", "/api/session/ses_old/model")
            .len(),
        1
    );
    session.finish();

    let mut refused = Loop::start(json!({}));
    refused.start_session_with(None, Some("ses_old"), Some("msg_1"), Vec::new());
    let error = refused.next_matching(|m| matches!(m, AdapterMessage::Error { .. }));
    assert!(matches!(&error, AdapterMessage::Error { content, .. } if content.contains("resume")));
    refused.finish();

    let mut unknown = Loop::start(json!({}));
    unknown.start_session(vec!["--debug".to_string()]);
    let error = unknown.next_matching(|m| matches!(m, AdapterMessage::Error { .. }));
    assert!(
        matches!(&error, AdapterMessage::Error { content, .. } if content.contains("launch_args"))
    );
    unknown.finish();
}

#[test]
fn a_message_before_a_session_is_a_visible_error_that_ends_the_turn() {
    let mut session = Loop::start(json!({}));

    session.say("hi");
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
