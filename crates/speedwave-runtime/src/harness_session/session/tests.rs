#![expect(
    clippy::expect_used,
    reason = "test assertions may unwrap and expect freely"
)]

use super::super::command::SlashKind;
use super::super::control::Timeouts;
use super::super::launch::{Plan, Provider};
use super::*;
use crate::compose::session_env_test_support::conversation;
use crate::config::LlmProviderKind;
use speedwave_harness_protocol::{
    decode_core_line, read_line, CoreMessage, Line, PermissionDecision, MAX_LINE_BYTES,
    PROTOCOL_VERSION,
};
use std::io::{BufReader, Write};
use std::time::Duration;

struct NoProcess;

impl Process for NoProcess {
    fn kill(&mut self) {}

    fn wait(&mut self, _limit: Duration) -> bool {
        true
    }
}

struct Adapter {
    from_core: BufReader<std::io::PipeReader>,
    to_core: Option<std::io::PipeWriter>,
}

impl Adapter {
    fn say(&mut self, line: &str) {
        let out = self.to_core.as_mut().expect("the adapter is connected");
        out.write_all(line.as_bytes()).expect("write to the core");
        out.write_all(b"\n").expect("write to the core");
    }

    fn say_ready(&mut self) {
        self.say(&format!(
            r#"{{"type":"ready","protocol_version":{PROTOCOL_VERSION}}}"#
        ));
    }

    fn hang_up(&mut self) {
        self.to_core = None;
    }

    fn hear(&mut self) -> CoreMessage {
        match read_line(&mut self.from_core, MAX_LINE_BYTES) {
            Ok(Some(Line::Text(text))) => decode_core_line(&text).expect("a valid core line"),
            other => panic!("expected a line from the core, got {other:?}"),
        }
    }

    fn hear_request_id(&mut self) -> String {
        match self.hear() {
            CoreMessage::ControlQuery { request_id, .. }
            | CoreMessage::SetModel { request_id, .. }
            | CoreMessage::SetEffort { request_id, .. }
            | CoreMessage::GenerateTitle { request_id, .. }
            | CoreMessage::ListCommands { request_id, .. }
            | CoreMessage::ExportHistory { request_id, .. } => request_id,
            other => panic!("expected a request, got {other:?}"),
        }
    }
}

fn plan() -> Plan {
    Plan {
        project: "acme".to_string(),
        start: CoreMessage::StartSession {
            model: None,
            effort: None,
            resume_session_id: None,
            resume_at_message: None,
            working_dir: "/workspace".to_string(),
            launch_args: Vec::new(),
            launch_settings: None,
            resume_snapshot: None,
        },
        provider: provider(LlmProviderKind::AnthropicOauth),
        spawn_impose: None,
        session_env: None,
        pinned: None,
        conversation: conversation("anthropic", None),
    }
}

fn provider(kind: LlmProviderKind) -> Provider {
    Provider {
        kind,
        entry_id: "anthropic".to_string(),
        entry_model: None,
        other_entries: Vec::new(),
    }
}

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn fast() -> Timeouts {
    Timeouts {
        initialize: ms(100),
        usage: ms(100),
        context_usage: ms(100),
        set_model: ms(100),
        apply_effort: ms(100),
        generate_title: ms(100),
        list_commands: ms(500),
        export_history: ms(500),
        margin: ms(50),
        ready: ms(300),
    }
}

fn wire(timeouts: Timeouts) -> (Transport, Adapter) {
    let (core_in, core_writes) = std::io::pipe().expect("pipe");
    let (core_reads, adapter_writes) = std::io::pipe().expect("pipe");
    let transport = Transport {
        writer: Box::new(core_writes),
        reader: Box::new(core_reads),
        stderr: None,
        process: Box::new(NoProcess),
    };
    let _ = timeouts;
    (
        transport,
        Adapter {
            from_core: BufReader::new(core_in),
            to_core: Some(adapter_writes),
        },
    )
}

fn started(timeouts: Timeouts) -> (HarnessSession, SessionEvents, Adapter) {
    let (transport, mut adapter) = wire(timeouts);
    adapter.say_ready();
    let (session, events) =
        connect(transport, plan(), timeouts, None, None).expect("the session starts");
    assert!(matches!(adapter.hear(), CoreMessage::StartSession { .. }));
    (session, events, adapter)
}

fn next(events: &mut SessionEvents) -> SessionEvent {
    events
        .recv_timeout(Duration::from_secs(5))
        .expect("an event")
}

fn next_stream(events: &mut SessionEvents) -> serde_json::Value {
    match next(events) {
        SessionEvent::Stream(event) => serde_json::to_value(event).expect("serializable"),
        other => panic!("expected a stream event, got {other:?}"),
    }
}

fn text(s: &str) -> Vec<WireContentBlock> {
    vec![WireContentBlock::Text {
        text: s.to_string(),
    }]
}

#[test]
fn the_session_waits_for_ready_and_then_sends_the_start() {
    let (transport, mut adapter) = wire(fast());
    adapter.say_ready();
    let (session, _events) = connect(transport, plan(), fast(), None, None).expect("starts");
    match adapter.hear() {
        CoreMessage::StartSession { working_dir, .. } => assert_eq!(working_dir, "/workspace"),
        other => panic!("expected the start, got {other:?}"),
    }
    session.stop();
}

#[test]
fn a_session_reports_the_model_and_the_effort_it_was_started_with() {
    let (transport, mut adapter) = wire(fast());
    adapter.say_ready();
    let mut launched = plan();
    if let CoreMessage::StartSession { model, effort, .. } = &mut launched.start {
        *model = Some("opus".to_string());
        *effort = Some("high".to_string());
    }

    let (session, _events) = connect(transport, launched, fast(), None, None).expect("starts");

    assert_eq!(session.launch_model(), Some("opus"));
    assert_eq!(session.launch_effort(), Some("high"));
    session.stop();
}

#[test]
fn an_unknown_protocol_version_ends_the_start_with_a_message_naming_both_versions() {
    let (transport, mut adapter) = wire(fast());
    adapter.say(r#"{"type":"ready","protocol_version":999}"#);
    let Err(error) = connect(transport, plan(), fast(), None, None) else {
        panic!("the start must fail");
    };
    assert!(matches!(error, OpenError::UnsupportedVersion(_)));
    let shown = error.to_string();
    assert!(shown.contains("999"), "{shown}");
    assert!(shown.contains(&PROTOCOL_VERSION.to_string()), "{shown}");
}

#[test]
fn a_first_message_that_is_not_ready_ends_the_start() {
    let (transport, mut adapter) = wire(fast());
    adapter.say(r#"{"type":"text","content":"hi"}"#);
    let Err(error) = connect(transport, plan(), fast(), None, None) else {
        panic!("the start must fail");
    };
    assert!(matches!(error, OpenError::Handshake(_)), "{error}");
}

#[test]
fn an_adapter_that_closes_its_output_before_ready_ends_the_start() {
    let (transport, mut adapter) = wire(fast());
    adapter.hang_up();
    let Err(error) = connect(transport, plan(), fast(), None, None) else {
        panic!("the start must fail");
    };
    assert!(matches!(error, OpenError::EndedBeforeReady), "{error}");
}

#[test]
fn a_silent_adapter_ends_the_start_after_the_ready_wait() {
    let (transport, _adapter) = wire(fast());
    let Err(error) = connect(transport, plan(), fast(), None, None) else {
        panic!("the start must fail");
    };
    assert!(matches!(error, OpenError::ReadyTimeout(_)), "{error}");
}

#[test]
fn an_invalid_line_gives_an_error_event_without_its_content_and_the_session_goes_on() {
    let (session, mut events, mut adapter) = started(fast());
    adapter.say("secret-customer-text is not json");
    adapter.say(r#"{"type":"text","content":"after"}"#);

    let error = next_stream(&mut events);
    assert_eq!(error["chunk_type"], "Error");
    assert!(
        !error.to_string().contains("secret-customer-text"),
        "{error}"
    );
    assert!(error["data"].get("turn_ended").is_none());
    let after = next_stream(&mut events);
    assert_eq!(after["data"]["content"], "after");
    session.stop();
}

#[test]
fn an_invalid_line_during_a_turn_ends_the_turn_with_a_visible_error() {
    let (session, mut events, mut adapter) = started(fast());
    session.send_message(&text("hello")).expect("sent");
    assert!(matches!(adapter.hear(), CoreMessage::UserMessage { .. }));

    adapter.say("not json, maybe the turn end");

    let error = next_stream(&mut events);
    assert_eq!(error["chunk_type"], "Error");
    assert_eq!(error["data"]["turn_ended"], true);
    session.stop();
}

#[test]
fn an_invalid_line_during_a_turn_the_harness_started_ends_that_turn() {
    let (session, mut events, mut adapter) = started(fast());
    adapter.say(r#"{"type":"turn_started","origin":"scheduled"}"#);
    assert_eq!(next_stream(&mut events)["chunk_type"], "TurnStarted");

    adapter.say("not json, maybe the turn end");

    let error = next_stream(&mut events);
    assert_eq!(error["chunk_type"], "Error");
    assert_eq!(error["data"]["turn_ended"], true);
    session.stop();
}

#[test]
fn the_rest_of_a_turn_that_ended_on_an_invalid_line_is_dropped_until_the_next_turn_starts() {
    let (session, mut events, mut adapter) = started(fast());
    session.send_message(&text("hello")).expect("sent");
    assert!(matches!(adapter.hear(), CoreMessage::UserMessage { .. }));
    adapter.say("not json, maybe the turn end");
    assert_eq!(next_stream(&mut events)["data"]["turn_ended"], true);

    adapter.say(r#"{"type":"text","content":"late"}"#);
    adapter.say(r#"{"type":"turn_end","total_cost":null,"usage":null}"#);
    adapter.say(r#"{"type":"user_message_commit","uuid":"u-1"}"#);
    assert_eq!(next_stream(&mut events)["chunk_type"], "UserMessageCommit");

    adapter.say(r#"{"type":"turn_started","origin":"task_notification"}"#);
    adapter.say(r#"{"type":"text","content":"next turn"}"#);
    assert_eq!(next_stream(&mut events)["chunk_type"], "TurnStarted");
    assert_eq!(next_stream(&mut events)["data"]["content"], "next turn");
    session.stop();
}

#[test]
fn a_message_the_person_sends_after_an_ended_turn_opens_the_next_one() {
    let (session, mut events, mut adapter) = started(fast());
    session.send_message(&text("hello")).expect("sent");
    assert!(matches!(adapter.hear(), CoreMessage::UserMessage { .. }));
    adapter.say("not json, maybe the turn end");
    assert_eq!(next_stream(&mut events)["data"]["turn_ended"], true);

    session.send_message(&text("again")).expect("sent");
    assert!(matches!(adapter.hear(), CoreMessage::UserMessage { .. }));
    adapter.say(r#"{"type":"text","content":"answer"}"#);

    assert_eq!(next_stream(&mut events)["data"]["content"], "answer");
    session.stop();
}

#[test]
fn a_second_invalid_line_after_the_ended_turn_does_not_end_another_turn() {
    let (session, mut events, mut adapter) = started(fast());
    session.send_message(&text("hello")).expect("sent");
    assert!(matches!(adapter.hear(), CoreMessage::UserMessage { .. }));

    adapter.say("garbage one");
    adapter.say("garbage two");

    assert_eq!(next_stream(&mut events)["data"]["turn_ended"], true);
    assert!(next_stream(&mut events)["data"].get("turn_ended").is_none());
    session.stop();
}

#[test]
fn an_oversize_line_is_dropped_with_an_error_event_and_the_next_line_is_read() {
    let (session, mut events, mut adapter) = started(fast());
    let mut out = adapter.to_core.take().expect("connected");
    let writer = std::thread::spawn(move || {
        let big = vec![b'a'; MAX_LINE_BYTES + 10];
        out.write_all(&big).expect("write");
        out.write_all(b"\n{\"type\":\"text\",\"content\":\"next\"}\n")
            .expect("write");
        out
    });

    assert_eq!(next_stream(&mut events)["chunk_type"], "Error");
    assert_eq!(next_stream(&mut events)["data"]["content"], "next");
    session.stop();
    drop(writer.join().expect("writer thread"));
}

#[test]
fn events_reach_the_front_in_the_shape_of_the_stream_chunks() {
    let (session, mut events, mut adapter) = started(fast());
    adapter.say(r#"{"type":"tool_start","tool_id":"t1","tool_name":"Bash","kind":"bash"}"#);
    adapter.say(
        r#"{"type":"tool_input_complete","tool_id":"t2","input":{"kind":"todo_write","todos":[{"content":"c","status":"pending","active_form":"Doing"}]}}"#,
    );
    adapter.say(r#"{"type":"turn_end","total_cost":0.5,"usage":null}"#);
    adapter.say(
        r#"{"type":"error","content":"bad","turn_ended":true,"kind":"authentication_failed"}"#,
    );

    let start = next_stream(&mut events);
    assert_eq!(
        start,
        serde_json::json!({"chunk_type":"ToolStart","data":{"tool_id":"t1","tool_name":"Bash","kind":"bash"}})
    );
    let input = next_stream(&mut events);
    assert_eq!(input["chunk_type"], "ToolInputComplete");
    assert_eq!(input["data"]["input"]["todos"][0]["activeForm"], "Doing");
    assert!(input["data"]["input"]["todos"][0]
        .get("active_form")
        .is_none());
    let result = next_stream(&mut events);
    assert_eq!(result["chunk_type"], "Result");
    assert_eq!(result["data"]["session_id"], "");
    assert_eq!(result["data"]["total_cost"], 0.5);
    let error = next_stream(&mut events);
    assert_eq!(error["data"]["turn_ended"], true);
    assert_eq!(error["data"]["kind"], "authentication_failed");
    session.stop();
}

#[test]
fn a_refused_typed_model_command_reaches_the_front_as_an_error_that_does_not_end_the_turn() {
    let (session, mut events, mut adapter) = started(fast());
    adapter.say(r#"{"type":"model_command_refused","reason":"no such model"}"#);

    let error = next_stream(&mut events);

    assert_eq!(
        error,
        serde_json::json!({"chunk_type":"Error","data":{"content":"no such model"}})
    );
    session.stop();
}

#[test]
fn a_command_list_in_the_session_init_keeps_the_names_the_front_reads() {
    let (session, mut events, mut adapter) = started(fast());
    adapter.say(
        r#"{"type":"session_init","model":"m","session_id":"s1","slash_commands":[{"name":"deploy","description":"d","argument_hint":null,"kind":"skill","plugin":null}]}"#,
    );
    let init = next_stream(&mut events);
    assert_eq!(init["chunk_type"], "SystemInit");
    assert_eq!(init["data"]["slash_commands"][0]["kind"], "Skill");
    assert_eq!(init["data"]["slash_commands"][0]["name"], "deploy");
    session.stop();
}

#[test]
fn a_control_query_round_trips_through_the_adapter() {
    let (session, _events, mut adapter) = started(fast());
    let asking = session.clone();
    let query = std::thread::spawn(move || asking.query(ControlQuery::Usage));
    let request_id = adapter.hear_request_id();
    adapter.say(&format!(
        r#"{{"type":"control_reply","request_id":"{request_id}","result":{{"status":"success","value":{{"five_hour":1}}}}}}"#
    ));
    let value = query.join().expect("thread").expect("an answer");
    assert_eq!(value["five_hour"], 1);
    session.stop();
}

#[test]
fn a_control_query_nobody_answers_times_out_with_todays_text() {
    let (session, _events, mut adapter) = started(fast());
    let error = session
        .query(ControlQuery::Initialize)
        .expect_err("no answer");
    let _ = adapter.hear_request_id();
    assert_eq!(
        error.to_string(),
        "control request 'initialize' got no response within 100 ms"
    );
    session.stop();
}

#[test]
fn a_failure_the_adapter_reports_keeps_its_class_and_text() {
    let (session, _events, mut adapter) = started(fast());
    let asking = session.clone();
    let switch = std::thread::spawn(move || asking.switch_model("claude-x", None));
    let request_id = adapter.hear_request_id();
    adapter.say(&format!(
        r#"{{"type":"control_reply","request_id":"{request_id}","result":{{"status":"failure","error":{{"class":"rejected","message":"unknown model"}}}}}}"#
    ));
    let outcome = switch.join().expect("thread").expect("an outcome");
    assert_eq!(
        outcome,
        ModelSwitchOutcome::Refused {
            reason: "unknown model".to_string()
        }
    );
    session.stop();
}

#[test]
fn a_timeout_the_adapter_reports_is_an_unconfirmed_model_switch() {
    let (session, _events, mut adapter) = started(fast());
    let asking = session.clone();
    let switch = std::thread::spawn(move || asking.switch_model("claude-x", None));
    let request_id = adapter.hear_request_id();
    adapter.say(&format!(
        r#"{{"type":"control_reply","request_id":"{request_id}","result":{{"status":"failure","error":{{"class":"timeout","subtype":"set_model","timeout_ms":20000}}}}}}"#
    ));
    assert_eq!(
        switch.join().expect("thread").expect("an outcome"),
        ModelSwitchOutcome::Unconfirmed
    );
    session.stop();
}

const MODEL_PINNED_TO_OPUS: &str = "the policy of your organization sets the model of this project to 'opus', so a session cannot start on another one";

fn started_under_a_pin_of(
    model: &str,
    provider: Provider,
) -> (HarnessSession, SessionEvents, Adapter) {
    started_under(Some(model), provider)
}

fn started_under(
    model: Option<&str>,
    provider: Provider,
) -> (HarnessSession, SessionEvents, Adapter) {
    let (transport, mut adapter) = wire(fast());
    adapter.say_ready();
    let mut plan = plan();
    plan.pinned = speedwave_llm_config::PinnedDefault::of(
        Some(&speedwave_llm_config::DefaultPair {
            harness: "claude-code".to_string(),
            model: model.map(str::to_string),
            configuration_id: provider.entry_id.clone(),
        }),
        speedwave_llm_config::PinnedFields {
            harness: true,
            model: model.is_some(),
            configuration: true,
        },
    );
    plan.provider = provider;
    let (session, events) = connect(transport, plan, fast(), None, None).expect("starts");
    assert!(matches!(adapter.hear(), CoreMessage::StartSession { .. }));
    (session, events, adapter)
}

#[test]
fn a_switch_to_a_model_off_the_organization_pin_is_refused_before_the_adapter() {
    let (session, _events, mut adapter) =
        started_under_a_pin_of("opus", provider(LlmProviderKind::AnthropicOauth));

    let outcome = session.switch_model("sonnet", None).expect("an outcome");

    assert_eq!(
        outcome,
        ModelSwitchOutcome::Refused {
            reason: MODEL_PINNED_TO_OPUS.to_string()
        }
    );
    session.interrupt().expect("sent");
    assert_eq!(adapter.hear(), CoreMessage::InterruptTurn);
    session.stop();
}

fn asked_of_the_adapter(session: &HarnessSession, adapter: &mut Adapter, model: &str) -> String {
    let asking = session.clone();
    let wanted = model.to_string();
    let switch = std::thread::spawn(move || asking.switch_model(&wanted, None));
    let CoreMessage::SetModel { request_id, model } = adapter.hear() else {
        panic!("expected set_model");
    };
    adapter.say(&format!(
        r#"{{"type":"control_reply","request_id":"{request_id}","result":{{"status":"failure","error":{{"class":"timeout","subtype":"set_model","timeout_ms":20000}}}}}}"#
    ));
    assert_eq!(
        switch.join().expect("thread").expect("an outcome"),
        ModelSwitchOutcome::Unconfirmed
    );
    model
}

#[test]
fn a_switch_to_the_pinned_model_or_the_default_reaches_the_adapter_under_the_wire_id() {
    let routed = Provider {
        kind: LlmProviderKind::OpenRouter,
        entry_id: "openrouter".to_string(),
        entry_model: Some("vendor/x".to_string()),
        other_entries: Vec::new(),
    };
    let (session, _events, mut adapter) = started_under_a_pin_of("vendor/x", routed);

    for model in ["openrouter/vendor/x", "default"] {
        assert_eq!(
            asked_of_the_adapter(&session, &mut adapter, model),
            "openrouter/vendor/x"
        );
    }
    session.stop();
}

fn started_on(kind: LlmProviderKind, model: &str) -> (HarnessSession, SessionEvents, Adapter) {
    let (transport, mut adapter) = wire(fast());
    adapter.say_ready();
    let mut plan = plan();
    plan.provider = provider(kind);
    plan.conversation = conversation("anthropic", Some(model));
    let (session, events) = connect(transport, plan, fast(), None, None).expect("starts");
    assert!(matches!(adapter.hear(), CoreMessage::StartSession { .. }));
    (session, events, adapter)
}

#[test]
fn a_session_keeps_the_pair_it_started_on_until_a_switch_changes_its_model() {
    let (session, mut events, mut adapter) = started_on(LlmProviderKind::OpenRouter, "vendor/x");
    let started = session.running_on().pair;
    let asking = session.clone();

    let switch = std::thread::spawn(move || asking.switch_model("anthropic/vendor/y", Some(8_192)));
    let request_id = adapter.hear_request_id();
    adapter.say(&format!(
        r#"{{"type":"control_reply","request_id":"{request_id}","result":{{"status":"failure","error":{{"class":"timeout","subtype":"set_model","timeout_ms":20000}}}}}}"#
    ));
    switch.join().expect("thread").expect("an outcome");

    let switched = session.running_on().pair;
    assert_eq!(started.model(), Some("vendor/x"));
    assert_eq!(switched.model(), Some("vendor/y"));
    assert_eq!(switched.context_tokens(), Some(8_192));
    assert_eq!(switched.configuration_id(), started.configuration_id());
    match next(&mut events) {
        SessionEvent::Switched(running) => assert_eq!(running, session.running_on()),
        other => panic!("expected the switch, got {other:?}"),
    }
    session.stop();
}

#[test]
fn a_refused_switch_leaves_the_pair_of_the_session() {
    let (session, _events, mut adapter) =
        started_on(LlmProviderKind::AnthropicOauth, "claude-opus-5");
    let started = session.running_on();
    let asking = session.clone();

    let switch = std::thread::spawn(move || asking.switch_model("claude-sonnet-5", None));
    let request_id = adapter.hear_request_id();
    adapter.say(&format!(
        r#"{{"type":"control_reply","request_id":"{request_id}","result":{{"status":"failure","error":{{"class":"rejected","message":"unknown model"}}}}}}"#
    ));
    switch.join().expect("thread").expect("an outcome");

    assert_eq!(session.running_on(), started);
    session.stop();
}

#[test]
fn a_routed_session_is_never_asked_what_only_anthropic_answers() {
    let (session, _events, mut adapter) = started_on(LlmProviderKind::OpenRouter, "vendor/x");

    for query in [
        ControlQuery::Initialize,
        ControlQuery::Usage,
        ControlQuery::ContextUsage,
    ] {
        assert!(matches!(
            session.query(query),
            Err(ControlError::NotAnswered { .. })
        ));
    }

    session.interrupt().expect("sent");
    assert_eq!(adapter.hear(), CoreMessage::InterruptTurn);
    session.stop();
}

#[test]
fn a_switch_to_the_1m_spelling_of_the_pinned_model_is_no_other_model() {
    let (session, _events, mut adapter) =
        started_under_a_pin_of("claude-opus-5", provider(LlmProviderKind::AnthropicOauth));

    assert_eq!(
        asked_of_the_adapter(&session, &mut adapter, "claude-opus-5[1m]"),
        "claude-opus-5[1m]"
    );
    session.stop();
}

#[test]
fn a_typed_default_model_runs_the_pinned_one() {
    let (session, _events, mut adapter) =
        started_under_a_pin_of("claude-opus-5", provider(LlmProviderKind::AnthropicOauth));

    session.send_message(&text("/model default")).expect("sent");

    assert_eq!(
        adapter.hear(),
        CoreMessage::UserMessage {
            blocks: text("/model claude-opus-5")
        }
    );
    session.stop();
}

#[test]
fn a_typed_model_command_off_the_organization_pin_is_refused_before_the_adapter() {
    let (session, _events, mut adapter) =
        started_under_a_pin_of("opus", provider(LlmProviderKind::AnthropicOauth));

    let refused = session.send_message(&text("/model sonnet"));

    assert_eq!(
        refused.expect_err("refused").to_string(),
        MODEL_PINNED_TO_OPUS
    );
    session.send_message(&text("/model opus")).expect("sent");
    assert_eq!(
        adapter.hear(),
        CoreMessage::UserMessage {
            blocks: text("/model opus")
        }
    );
    session.stop();
}

fn beside_openrouter() -> Provider {
    Provider {
        other_entries: vec![("openrouter".to_string(), LlmProviderKind::OpenRouter)],
        ..provider(LlmProviderKind::AnthropicOauth)
    }
}

#[test]
fn every_way_to_type_another_model_is_refused_under_a_pinned_model() {
    let (session, _events, mut adapter) =
        started_under_a_pin_of("opus", provider(LlmProviderKind::AnthropicOauth));

    for typed in [
        "/model\nsonnet",
        "/model opus extra",
        "/config model=sonnet",
        "/settings theme=dark MODEL=opus",
    ] {
        assert_eq!(
            session
                .send_message(&text(typed))
                .expect_err("refused")
                .to_string(),
            MODEL_PINNED_TO_OPUS,
            "{typed:?}"
        );
    }

    session
        .send_message(&text("/config theme=dark"))
        .expect("sent");
    assert_eq!(
        adapter.hear(),
        CoreMessage::UserMessage {
            blocks: text("/config theme=dark")
        }
    );
    session.stop();
}

#[test]
fn a_typed_setting_of_the_model_every_new_chat_starts_is_refused_and_leaves_the_pair() {
    let (session, _events, mut adapter) =
        started_on(LlmProviderKind::AnthropicOauth, "claude-opus-5");
    let started = session.running_on();

    for typed in ["/config model=sonnet", "/settings theme=dark Model=default"] {
        let refused = session.send_message(&text(typed)).expect_err("refused");

        assert!(refused.to_string().contains("/model"), "{refused}");
    }

    session.send_message(&text("/model sonnet")).expect("sent");
    assert_eq!(
        adapter.hear(),
        CoreMessage::UserMessage {
            blocks: text("/model sonnet")
        }
    );
    assert_eq!(session.running_on(), started);
    session.stop();
}

#[test]
fn a_pinned_configuration_refuses_a_model_of_another_configuration_picked_or_typed() {
    const PINNED: &str = "the policy of your organization sets the LLM configuration of this project to 'anthropic', so a session cannot start on another one";
    let (session, _events, mut adapter) = started_under(None, beside_openrouter());

    let picked = session
        .switch_model("openrouter/vendor/x", None)
        .expect("an outcome");

    assert_eq!(
        picked,
        ModelSwitchOutcome::Refused {
            reason: PINNED.to_string()
        }
    );
    for typed in [
        "/model openrouter/vendor/x",
        "/config model=openrouter/vendor/x",
    ] {
        assert_eq!(
            session
                .send_message(&text(typed))
                .expect_err("refused")
                .to_string(),
            PINNED,
            "{typed}"
        );
    }
    session.send_message(&text("/model sonnet")).expect("sent");
    assert_eq!(
        adapter.hear(),
        CoreMessage::UserMessage {
            blocks: text("/model sonnet")
        }
    );
    session.stop();
}

fn after_an_answer(
    session: &HarnessSession,
    events: &mut SessionEvents,
    adapter: &mut Adapter,
    answer: &str,
) -> RunningOn {
    adapter.say(answer);
    adapter.say(r#"{"type":"text","content":"after"}"#);
    let mut answered = false;
    while !answered {
        answered = match next(events) {
            SessionEvent::Stream(event) => {
                serde_json::to_value(event).expect("serializable")["data"]["content"] == "after"
            }
            _ => false,
        };
    }
    session.running_on()
}

#[test]
fn a_typed_model_becomes_the_model_of_the_conversation_only_when_the_harness_accepts_it() {
    let (session, mut events, mut adapter) =
        started_on(LlmProviderKind::AnthropicOauth, "claude-opus-5");
    session
        .send_message(&text("/model claude-sonnet-5"))
        .expect("sent");

    let sent = session.running_on();
    let refused = after_an_answer(
        &session,
        &mut events,
        &mut adapter,
        r#"{"type":"model_command_refused","reason":"no such model"}"#,
    );
    let accepted = after_an_answer(
        &session,
        &mut events,
        &mut adapter,
        r#"{"type":"model_command_accepted","model":"claude-sonnet-5"}"#,
    );
    let account_default = after_an_answer(
        &session,
        &mut events,
        &mut adapter,
        r#"{"type":"model_command_accepted","model":"default"}"#,
    );

    assert_eq!(sent.pair.model(), Some("claude-opus-5"));
    assert_eq!(refused.pair.model(), Some("claude-opus-5"));
    assert_eq!(accepted.pair.model(), Some("claude-sonnet-5"));
    assert_eq!(account_default.pair.model(), Some("default"));
    session.stop();
}

#[test]
fn a_typed_model_of_another_configuration_moves_the_pair_there_and_an_alias_brings_it_back() {
    let (transport, mut adapter) = wire(fast());
    adapter.say_ready();
    let mut plan = plan();
    plan.provider = Provider {
        kind: LlmProviderKind::Local,
        entry_id: "local".to_string(),
        entry_model: Some("qwen3".to_string()),
        other_entries: vec![("openrouter".to_string(), LlmProviderKind::OpenRouter)],
    };
    plan.conversation = conversation("local", Some("qwen3"));
    let (session, mut events) = connect(transport, plan, fast(), None, None).expect("starts");
    let started = session.running_on();

    let elsewhere = after_an_answer(
        &session,
        &mut events,
        &mut adapter,
        r#"{"type":"model_command_accepted","model":"openrouter/vendor/x"}"#,
    );
    let back = after_an_answer(
        &session,
        &mut events,
        &mut adapter,
        r#"{"type":"model_command_accepted","model":"opus"}"#,
    );

    assert_eq!(elsewhere.pair.configuration_id(), "openrouter");
    assert_eq!(elsewhere.pair.model(), Some("vendor/x"));
    assert_eq!(elsewhere.kind, LlmProviderKind::OpenRouter);
    assert_eq!(started.kind, LlmProviderKind::Local);
    assert_eq!(back, started);
    session.stop();
}

#[test]
fn the_end_of_the_session_releases_a_waiting_control_query() {
    let (session, mut events, mut adapter) = started(fast());
    let asking = session.clone();
    let query = std::thread::spawn(move || asking.query(ControlQuery::ContextUsage));
    let _ = adapter.hear_request_id();
    adapter.say(r#"{"type":"session_ended","exit_code":3}"#);

    let error = query.join().expect("thread").expect_err("ended");
    assert_eq!(error, ControlError::SessionEnded);
    assert_eq!(
        error.to_string(),
        "chat session ended before the control response"
    );
    assert_eq!(next_stream(&mut events)["chunk_type"], "Error");
    match next(&mut events) {
        SessionEvent::Ended(end) => {
            assert_eq!(end.exit_code, Some(3));
            assert!(end.error_surfaced);
            assert!(!end.stop_requested);
        }
        other => panic!("expected the end, got {other:?}"),
    }
    let refused = session.send_message(&text("hi")).expect_err("ended");
    assert_eq!(refused.to_string(), "session exited (exit status: 3)");
}

#[test]
fn an_error_that_leaves_the_turn_open_does_not_hide_a_later_death_of_the_adapter() {
    let (_session, mut events, mut adapter) = started(fast());
    adapter.say(r#"{"type":"error","content":"slow down"}"#);
    assert_eq!(next_stream(&mut events)["chunk_type"], "Error");

    adapter.say(r#"{"type":"session_ended","exit_code":1}"#);
    assert_eq!(next_stream(&mut events)["chunk_type"], "Error");
    match next(&mut events) {
        SessionEvent::Ended(end) => assert!(end.error_surfaced),
        other => panic!("expected the end, got {other:?}"),
    }
}

#[test]
fn a_session_id_the_harness_rules_refuse_never_reaches_the_events() {
    let (session, mut events, mut adapter) = started(fast());
    adapter.say(r#"{"type":"session_init","model":"m","session_id":"not-a-uuid"}"#);
    assert!(next_stream(&mut events)["data"]["session_id"].is_null());

    adapter.say(r#"{"type":"turn_end","session_id":"s1","total_cost":null,"usage":null}"#);
    let result = next_stream(&mut events);
    assert_eq!(result["chunk_type"], "Result");
    assert_eq!(result["data"]["session_id"], "");

    let valid = "550e8400-e29b-41d4-a716-446655440000";
    adapter.say(&format!(
        r#"{{"type":"turn_end","session_id":"{valid}","total_cost":null,"usage":null}}"#
    ));
    assert_eq!(next_stream(&mut events)["data"]["session_id"], valid);
    session.stop();
}

#[test]
fn an_end_between_turns_surfaces_no_error() {
    let (_session, mut events, mut adapter) = started(fast());
    adapter.say(r#"{"type":"turn_end","total_cost":null,"usage":null}"#);
    assert_eq!(next_stream(&mut events)["chunk_type"], "Result");
    adapter.say(r#"{"type":"session_ended","signal":15}"#);
    match next(&mut events) {
        SessionEvent::Ended(end) => assert!(!end.error_surfaced),
        other => panic!("expected the end, got {other:?}"),
    }
}

#[test]
fn an_error_between_turns_does_not_make_a_later_end_unexpected() {
    let (_session, mut events, mut adapter) = started(fast());
    adapter.say(r#"{"type":"turn_end","total_cost":null,"usage":null}"#);
    assert_eq!(next_stream(&mut events)["chunk_type"], "Result");
    adapter.say(r#"{"type":"error","content":"slow down"}"#);
    assert_eq!(next_stream(&mut events)["chunk_type"], "Error");

    adapter.say(r#"{"type":"session_ended","exit_code":0}"#);
    match next(&mut events) {
        SessionEvent::Ended(end) => assert!(!end.error_surfaced),
        other => panic!("expected the end, got {other:?}"),
    }
}

#[test]
fn an_empty_session_id_in_the_session_init_is_no_id() {
    let (session, mut events, mut adapter) = started(fast());
    adapter.say(r#"{"type":"session_init","model":"m","session_id":""}"#);

    assert!(next_stream(&mut events)["data"]["session_id"].is_null());
    session.stop();
}

#[test]
fn a_requested_stop_ends_the_events_without_an_error() {
    let (session, mut events, _adapter) = started(fast());
    session.stop();
    match next(&mut events) {
        SessionEvent::Ended(end) => {
            assert!(end.stop_requested);
            assert!(!end.error_surfaced);
        }
        other => panic!("expected the end, got {other:?}"),
    }
    assert!(events.recv().is_none());
}

#[test]
fn an_oom_kill_is_reported_with_the_memory_message() {
    let (session, mut events, mut adapter) = started(fast());
    adapter.say(r#"{"type":"session_ended","exit_code":137}"#);
    let _ = next(&mut events);
    let _ = next(&mut events);
    let refused = session.send_message(&text("hi")).expect_err("ended");
    assert_eq!(refused.to_string(), crate::resources::OOM_MESSAGE);
}

fn permission_request(held: Option<&str>) -> String {
    let held = held
        .map(|reason| format!(r#","held_reason":"{reason}""#))
        .unwrap_or_default();
    format!(
        r#"{{"type":"permission_request","request_id":"p1","tool_id":"t1","tool_name":"Bash","kind":"bash","input":{{"kind":"bash","command":"ls"}}{held}}}"#
    )
}

#[test]
fn a_permission_request_is_allowed() {
    let (session, _events, mut adapter) = started(fast());
    adapter.say(&permission_request(None));
    assert_eq!(
        adapter.hear(),
        CoreMessage::AnswerPermission {
            request_id: "p1".to_string(),
            decision: PermissionDecision::Allow,
        }
    );
    session.stop();
}

#[test]
fn a_call_the_safety_check_holds_is_declined_with_its_reason() {
    let (session, _events, mut adapter) = started(fast());
    adapter.say(&permission_request(Some("path is outside the project")));
    match adapter.hear() {
        CoreMessage::AnswerPermission {
            decision: PermissionDecision::Deny { message },
            ..
        } => {
            assert!(message.contains("declines every call"), "{message}");
            assert!(
                message.ends_with("Claude Code's reason: path is outside the project"),
                "{message}"
            );
        }
        other => panic!("expected a denial, got {other:?}"),
    }
    session.stop();
}

#[test]
fn a_message_goes_out_as_blocks_and_a_control_command_shows_its_chip() {
    let (session, mut events, mut adapter) = started(fast());
    session.send_message(&text("/model sonnet")).expect("sent");
    assert_eq!(
        adapter.hear(),
        CoreMessage::UserMessage {
            blocks: text("/model sonnet")
        }
    );
    let chip = next_stream(&mut events);
    assert_eq!(chip["chunk_type"], "ControlChip");
    assert_eq!(chip["data"]["command"], "model");
    assert_eq!(chip["data"]["argument"], "sonnet");
    session.stop();
}

#[test]
fn a_queued_message_shows_its_chip_and_then_the_drain() {
    let (session, mut events, mut adapter) = started(fast());
    session
        .send_queued_message("s1", "/effort high")
        .expect("sent");
    let _ = adapter.hear();
    assert_eq!(next_stream(&mut events)["chunk_type"], "ControlChip");
    let drained = next_stream(&mut events);
    assert_eq!(drained["chunk_type"], "QueueDrained");
    assert_eq!(drained["data"]["text"], "/effort high");
    session.stop();
}

#[test]
fn empty_and_oversize_messages_and_answers_are_refused_before_the_adapter() {
    let (session, _events, _adapter) = started(fast());
    assert_eq!(
        session
            .send_message(&text("  "))
            .expect_err("blank")
            .to_string(),
        "empty message"
    );
    assert_eq!(
        session
            .send_message(&text("/"))
            .expect_err("bare slash")
            .to_string(),
        "empty message"
    );
    let big = "a".repeat(speedwave_harness_protocol::MAX_USER_MESSAGE_BYTES + 1);
    assert_eq!(
        session
            .send_message(&text(&big))
            .expect_err("big")
            .to_string(),
        format!(
            "user message too large: {} bytes exceeds 1000000 byte limit",
            big.len()
        )
    );
    let long = "a".repeat(12 * 1024 + 1);
    assert_eq!(
        session
            .answer_question("t", 0, &long)
            .expect_err("long")
            .to_string(),
        "answer too long (max 12288 bytes)"
    );
    session.stop();
}

#[test]
fn an_answer_and_an_interrupt_reach_the_adapter() {
    let (session, _events, mut adapter) = started(fast());
    session.answer_question("t1", 1, "yes").expect("sent");
    session.interrupt().expect("sent");
    assert_eq!(
        adapter.hear(),
        CoreMessage::AnswerQuestion {
            tool_id: "t1".to_string(),
            question_index: 1,
            answer: "yes".to_string(),
        }
    );
    assert_eq!(adapter.hear(), CoreMessage::InterruptTurn);
    session.stop();
}

#[test]
fn the_history_of_a_session_is_collected_from_its_chunks() {
    let (session, _events, mut adapter) = started(fast());
    let id = "550e8400-e29b-41d4-a716-446655440000";
    let asking = session.clone();
    let export = std::thread::spawn(move || asking.export_history(id));
    let request_id = adapter.hear_request_id();
    for (content, last) in [("one", false), ("two", true)] {
        adapter.say(&format!(
            r#"{{"type":"history_chunk","request_id":"{request_id}","messages":[{{"role":"user","content":"{content}","timestamp":null}}],"last":{last}}}"#
        ));
    }
    let messages = export.join().expect("thread").expect("the history");
    let contents: Vec<&str> = messages.iter().map(|m| m.content.as_str()).collect();
    assert_eq!(contents, ["one", "two"]);
    session.stop();
}

fn history_chunk_line(request_id: &str, contents: &[String], last: bool) -> String {
    let messages: Vec<String> = contents
        .iter()
        .map(|c| format!(r#"{{"role":"user","content":"{c}","timestamp":null}}"#))
        .collect();
    format!(
        r#"{{"type":"history_chunk","request_id":"{request_id}","messages":[{}],"last":{last}}}"#,
        messages.join(",")
    )
}

fn export_ending_with(
    send: impl FnOnce(&mut Adapter, &str),
) -> Result<Vec<speedwave_harness_protocol::HistoryMessage>, OperationError> {
    let (session, _events, mut adapter) = started(fast());
    let id = "550e8400-e29b-41d4-a716-446655440000";
    let asking = session.clone();
    let export = std::thread::spawn(move || asking.export_history(id));
    let request_id = adapter.hear_request_id();
    send(&mut adapter, &request_id);
    let outcome = export.join().expect("thread");
    session.stop();
    outcome
}

#[test]
fn an_export_with_more_messages_than_the_limit_ends_with_an_error() {
    let outcome = export_ending_with(|adapter, request_id| {
        let chunk = vec!["x".to_string(); 500];
        for _ in 0..21 {
            adapter.say(&history_chunk_line(request_id, &chunk, false));
        }
    });
    let error = outcome.expect_err("over the limit");
    assert_eq!(error.kind(), OperationFailure::Unreadable);
    assert_eq!(
        error.to_string(),
        "the conversation is larger than the export limit"
    );
}

#[test]
fn an_export_with_more_bytes_than_the_limit_ends_with_an_error() {
    let outcome = export_ending_with(|adapter, request_id| {
        let big = vec!["a".repeat(3 * 1024 * 1024)];
        for _ in 0..12 {
            adapter.say(&history_chunk_line(request_id, &big, false));
        }
    });
    assert_eq!(
        outcome.expect_err("over the limit").kind(),
        OperationFailure::Unreadable
    );
}

#[test]
fn chunks_that_trickle_in_do_not_extend_the_export_timeout() {
    let outcome = export_ending_with(|adapter, request_id| {
        for _ in 0..5 {
            std::thread::sleep(ms(200));
            adapter.say(&history_chunk_line(request_id, &["x".to_string()], false));
        }
        adapter.say(&history_chunk_line(request_id, &["y".to_string()], true));
    });
    assert_eq!(
        outcome.expect_err("too slow").kind(),
        OperationFailure::Timeout
    );
}

#[test]
fn an_adapter_stderr_line_without_an_end_is_cut_in_the_log() {
    let tmp = tempfile::tempdir().expect("dir");
    let log_path = tmp.path().join("adapter.log");
    let log = SessionLog::new(
        std::fs::File::create(&log_path).expect("log"),
        "550e8400-e29b-41d4-a716-446655440000",
    );
    let (mut transport, mut adapter) = wire(fast());
    let mut noise = vec![b'z'; 5 * 1024 * 1024];
    noise.extend_from_slice(b"\nafter\n");
    transport.stderr = Some(Box::new(std::io::Cursor::new(noise)));
    adapter.say_ready();
    let (session, _events) =
        connect(transport, plan(), fast(), Some(log), None).expect("the session starts");
    let started_at = std::time::Instant::now();
    let mut content = std::fs::read_to_string(&log_path).expect("log text");
    while !content.contains("after") && started_at.elapsed() <= Duration::from_secs(5) {
        std::thread::sleep(ms(20));
        content = std::fs::read_to_string(&log_path).expect("log text");
    }
    session.stop();
    assert!(content.contains("ADAPTER:550e8400: after"));
    assert!(content.lines().all(|line| line.len() < 20 * 1024));
}

#[test]
fn two_tabs_on_one_log_file_keep_the_lines_of_each_under_its_own_tag() {
    let tmp = tempfile::tempdir().expect("dir");
    let log_path = tmp.path().join("adapter.log");
    let mut sessions = Vec::new();
    for (tab, line) in [
        ("aaaaaaaa-0000-0000-0000-000000000000", "from the first"),
        ("bbbbbbbb-1111-1111-1111-111111111111", "from the second"),
    ] {
        let log = SessionLog::new(crate::log_file::open_log_file(&log_path).expect("log"), tab);
        let (mut transport, mut adapter) = wire(fast());
        transport.stderr = Some(Box::new(std::io::Cursor::new(format!("{line}\n"))));
        adapter.say_ready();
        let (session, _events) =
            connect(transport, plan(), fast(), Some(log), None).expect("the session starts");
        sessions.push((session, adapter));
    }
    let started_at = std::time::Instant::now();
    let mut content = String::new();
    while content.lines().count() < 2 && started_at.elapsed() <= Duration::from_secs(5) {
        std::thread::sleep(ms(20));
        content = std::fs::read_to_string(&log_path).expect("log text");
    }
    for (session, _adapter) in &sessions {
        session.stop();
    }
    assert!(
        content.contains("ADAPTER:aaaaaaaa: from the first"),
        "{content}"
    );
    assert!(
        content.contains("ADAPTER:bbbbbbbb: from the second"),
        "{content}"
    );
}

#[test]
fn a_history_request_with_a_malformed_id_is_refused_before_the_adapter() {
    let (session, _events, _adapter) = started(fast());
    let error = session.export_history("../etc").expect_err("refused");
    assert_eq!(error.kind(), OperationFailure::InvalidRequest);
    assert_eq!(
        error.to_string(),
        "invalid session id: expected UUID format"
    );
    session.stop();
}

#[test]
fn a_failed_operation_keeps_the_kind_and_the_adapters_text() {
    let (session, _events, mut adapter) = started(fast());
    let asking = session.clone();
    let listing = std::thread::spawn(move || asking.commands(false));
    let request_id = adapter.hear_request_id();
    adapter.say(&format!(
        r#"{{"type":"operation_failed","request_id":"{request_id}","operation":"list_commands","error":{{"code":"no_session","message":"no session is running"}}}}"#
    ));
    let error = listing.join().expect("thread").expect_err("failed");
    assert_eq!(error.kind(), OperationFailure::NoSession);
    assert_eq!(error.to_string(), "no session is running");
    session.stop();
}

const COMMAND_LIST: &str = r#"{"type":"command_list","request_id":"REQ","commands":[{"name":"review","description":null,"argument_hint":null,"kind":"skill","plugin":null}]}"#;

fn answer_listing(adapter: &mut Adapter, request_id: &str) {
    adapter.say(&COMMAND_LIST.replace("REQ", request_id));
}

#[test]
fn commands_are_listed_by_an_adapter_that_never_got_a_session_start() {
    let (transport, mut adapter) = wire(fast());
    adapter.say_ready();
    let listing = std::thread::spawn(move || list_over(transport, fast(), None, false));

    match adapter.hear() {
        CoreMessage::ListCommands {
            request_id,
            refresh,
        } => {
            assert!(!refresh);
            answer_listing(&mut adapter, &request_id);
        }
        other => panic!("expected the listing request before anything else, got {other:?}"),
    }

    let commands = listing.join().expect("thread").expect("the commands");
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].name, "review");
}

#[test]
fn a_refreshing_listing_carries_the_flag_to_the_adapter() {
    let (transport, mut adapter) = wire(fast());
    adapter.say_ready();
    let listing = std::thread::spawn(move || list_over(transport, fast(), None, true));

    match adapter.hear() {
        CoreMessage::ListCommands {
            request_id,
            refresh,
        } => {
            assert!(refresh);
            answer_listing(&mut adapter, &request_id);
        }
        other => panic!("expected the listing request, got {other:?}"),
    }

    listing.join().expect("thread").expect("the commands");
}

#[test]
fn commands_are_listed_while_a_chat_session_is_in_the_middle_of_a_turn() {
    let (session, _events, mut busy_adapter) = started(fast());
    session.send_message(&text("hello")).expect("sent");
    assert!(matches!(
        busy_adapter.hear(),
        CoreMessage::UserMessage { .. }
    ));
    let (transport, mut adapter) = wire(fast());
    adapter.say_ready();
    let listing = std::thread::spawn(move || list_over(transport, fast(), None, false));

    let request_id = adapter.hear_request_id();
    answer_listing(&mut adapter, &request_id);

    assert_eq!(
        listing.join().expect("thread").expect("the commands")[0].name,
        "review"
    );
    session.stop();
}

#[test]
fn a_listing_fails_with_the_adapters_reason_when_discovery_fails() {
    let (transport, mut adapter) = wire(fast());
    adapter.say_ready();
    let listing = std::thread::spawn(move || list_over(transport, fast(), None, false));
    let request_id = adapter.hear_request_id();

    adapter.say(&format!(
        r#"{{"type":"operation_failed","request_id":"{request_id}","operation":"list_commands","error":{{"code":"unavailable","message":"claude exited without output (exit status 3)"}}}}"#
    ));

    let error = listing.join().expect("thread").expect_err("failed");
    assert_eq!(error.kind(), OperationFailure::Unavailable);
    assert_eq!(
        error.to_string(),
        "claude exited without output (exit status 3)"
    );
}

#[test]
fn the_commands_come_back_typed() {
    let (session, _events, mut adapter) = started(fast());
    let asking = session.clone();
    let commands = std::thread::spawn(move || asking.commands(false));
    let request_id = adapter.hear_request_id();
    adapter.say(&format!(
        r#"{{"type":"command_list","request_id":"{request_id}","commands":[{{"name":"help","description":null,"argument_hint":null,"kind":"builtin","plugin":null}}]}}"#
    ));
    let listed = commands.join().expect("thread").expect("commands");
    assert_eq!(listed[0].name, "help");
    assert_eq!(listed[0].kind, SlashKind::Builtin);
    session.stop();
}

#[test]
fn the_model_a_provider_needs_is_imposed_after_the_session_init_and_a_failure_is_reported() {
    let (transport, mut adapter) = wire(fast());
    adapter.say_ready();
    let mut plan = plan();
    plan.provider = Provider {
        kind: LlmProviderKind::Local,
        entry_id: "local-1".to_string(),
        entry_model: Some("qwen".to_string()),
        other_entries: Vec::new(),
    };
    let (session, mut events) = connect(transport, plan, fast(), None, None).expect("starts");
    let _ = adapter.hear();
    adapter.say(r#"{"type":"session_init","model":"something-else"}"#);

    assert_eq!(next_stream(&mut events)["chunk_type"], "SystemInit");
    match adapter.hear() {
        CoreMessage::SetModel { request_id, model } => {
            assert!(model.contains("qwen"), "{model}");
            adapter.say(&format!(
                r#"{{"type":"control_reply","request_id":"{request_id}","result":{{"status":"failure","error":{{"class":"rejected","message":"no such model"}}}}}}"#
            ));
        }
        other => panic!("expected set_model, got {other:?}"),
    }
    match next(&mut events) {
        SessionEvent::ModelSwitchFailed { reason, .. } => assert_eq!(reason, "no such model"),
        other => panic!("expected the failure, got {other:?}"),
    }
    session.stop();
}

#[test]
fn opening_a_session_runs_the_adapter_in_the_project_container_under_the_exec_wrapper() {
    let (runtime, handles) = crate::runtime::mock_runtime::MockRuntimeBuilder::new().build();
    let request = SessionRequest {
        resume_snapshot: None,
        launch_args: Vec::new(),
        log: None,
        instance: InstanceSlot::default(),
    };
    let instance = request.instance.clone();

    let Err(error) = launch(&runtime, request, plan(), fast(), |_, _, _| {}) else {
        panic!("the mock adapter exits at once");
    };

    assert!(matches!(error, OpenError::EndedBeforeReady), "{error}");
    let calls = handles.exec_calls.lock().expect("calls").clone();
    let call = calls.last().expect("the adapter was started");
    assert_eq!(
        call.container,
        crate::runtime::project_claude_container_name("acme")
    );
    assert_eq!(call.argv[0], crate::consts::SPEEDWAVE_EXEC_WRAPPER);
    assert!(call.argv[1].starts_with("SPW_SESSION_INSTANCE_ID="));
    let adapter = &crate::harness::claude_code().manifest().adapter.command;
    assert_eq!(&call.argv[2..], adapter.as_slice());
    assert_eq!(instance.current(), None);
}

#[test]
fn the_short_lived_adapter_that_lists_commands_is_marked_so_the_session_count_skips_it() {
    let (runtime, handles) = crate::runtime::mock_runtime::MockRuntimeBuilder::new().build();

    let result = list_with(&runtime, "acme", false, |_, _, _| {});

    assert!(result.is_err(), "the mock adapter exits at once");
    let calls = handles.exec_calls.lock().expect("calls").clone();
    let call = calls.last().expect("the adapter was started");
    assert!(call.argv[1].starts_with("SPW_SESSION_INSTANCE_ID="));
    assert_eq!(call.argv[2], "SPW_SESSION_DISCOVERY=1");
}

#[test]
fn a_tab_on_another_configuration_starts_its_adapter_under_the_environment_of_that_configuration() {
    let applied = crate::compose::session_env_test_support::project("anthropic");
    let served = crate::compose::session_provider(
        &applied,
        &crate::compose::Container::AsConfigured,
        &conversation("openrouter", None),
    )
    .expect("served");
    let env = served.exec_env();

    let pinned = AdapterExec::Session(served.env.as_ref()).argv("abc");
    let default = AdapterExec::Session(None).argv("abc");

    let marker = crate::session::instance_env_argv("abc");
    let adapter = &crate::harness::claude_code().manifest().adapter.command;
    assert_eq!(pinned[..marker.len()], marker);
    assert_eq!(pinned[marker.len()..marker.len() + env.len()], env);
    assert_eq!(&pinned[marker.len() + env.len()..], adapter.as_slice());
    assert!(pinned.contains(&"ANTHROPIC_MODEL=openrouter/vendor/x".to_string()));
    assert_eq!(default, [marker, adapter.clone()].concat());
}
