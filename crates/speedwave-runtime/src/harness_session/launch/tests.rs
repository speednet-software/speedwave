#![expect(
    clippy::expect_used,
    reason = "test assertions may unwrap and expect freely"
)]

use super::super::session::InstanceSlot;
use super::*;
use crate::compose::session_env_test_support::{conversation, project};
use crate::compose::{session_provider, Container};
use speedwave_llm_config::{DefaultPair, PinnedFields};

fn request() -> SessionRequest {
    SessionRequest {
        resume_snapshot: None,
        launch_args: Vec::new(),
        log: None,
        instance: InstanceSlot::default(),
    }
}

fn starting(default: &str, conversation: ConversationPair) -> TabStart {
    let llm = project(default);
    let entry = session_provider(&llm, &Container::AsConfigured, &conversation)
        .expect("served")
        .entry;
    TabStart {
        settled: SettledPair {
            plugin: claude_code(),
            conversation,
            entry,
            llm,
        },
        left: None,
        effort_pin: Some("high".to_string()),
        pinned: None,
    }
}

fn on_the_subscription(model: Option<&str>) -> TabStart {
    starting("anthropic", conversation("anthropic", model))
}

fn checked(start: TabStart, saved: Option<&str>) -> Result<CheckedStart, OpenError> {
    let dir = tempfile::tempdir().expect("a directory");
    if let Some(saved) = saved {
        let config = crate::claude_home::claude_config_dir(dir.path(), "acme");
        std::fs::create_dir_all(&config).expect("a directory");
        std::fs::write(
            config.join("settings.json"),
            serde_json::json!({ "model": saved }).to_string(),
        )
        .expect("a file");
    }
    CheckedStart::of(dir.path(), "acme", start, None)
}

fn planned(checked: CheckedStart, request: &SessionRequest) -> Plan {
    let served = checked
        .settled
        .served_by(&Container::AsConfigured)
        .expect("served");
    checked.planned(served, None, request)
}

fn plan_of(start: TabStart, saved: Option<&str>) -> Plan {
    planned(checked(start, saved).expect("a start"), &request())
}

fn start_of(plan: Plan) -> serde_json::Value {
    serde_json::to_value(plan.start).expect("serializable")
}

#[test]
fn the_launch_carries_the_model_the_effort_and_no_flag_the_adapter_owns() {
    let start = start_of(plan_of(on_the_subscription(Some("opus")), None));

    assert_eq!(start["model"], "opus");
    assert_eq!(start["effort"], "high");
    assert_eq!(start["working_dir"], "/workspace");
    assert_eq!(start.get("launch_args"), None);
}

#[test]
fn the_flags_a_launch_adds_follow_the_flags_of_the_configuration() {
    let mut adding = request();
    adding.launch_args = vec!["--debug-file".to_string(), "/dev/stderr".to_string()];
    let on_local = starting("anthropic", conversation("local", None));

    let start = start_of(planned(checked(on_local, None).expect("a start"), &adding));

    let args = start["launch_args"].as_array().expect("arguments");
    assert_eq!(args[0], "--exclude-dynamic-system-prompt-sections");
    assert_eq!(args[args.len() - 2..], ["--debug-file", "/dev/stderr"]);
}

#[test]
fn the_model_of_the_pair_beats_the_saved_one_and_a_bad_one_is_refused() {
    let plan = plan_of(on_the_subscription(Some("sonnet")), Some("opus"));
    assert_eq!(start_of(plan)["model"], "sonnet");

    let Err(error) = checked(on_the_subscription(Some("not a model")), None) else {
        panic!("refused");
    };
    assert_eq!(
        error.to_string(),
        "not an Anthropic model id or alias: not a model"
    );
}

#[test]
fn a_conversation_on_the_account_default_ignores_the_saved_model() {
    let plan = plan_of(on_the_subscription(Some("default")), Some("opus"));

    assert_eq!(start_of(plan)["model"], "default");
}

#[test]
fn a_routed_configuration_gets_no_model_and_an_unknown_effort_pin_is_dropped() {
    let mut routed = starting("local", conversation("local", None));
    routed.effort_pin = Some("turbo".to_string());

    let start = start_of(plan_of(routed, Some("opus")));

    assert!(start.get("model").is_none());
    assert!(start.get("effort").is_none());
}

fn continuing(session_id: &str, at_message: Option<&str>) -> Result<Option<Resumed>, String> {
    let dir = tempfile::tempdir().expect("a directory");
    let history = crate::chat_history::ChatHistory::open(dir.path(), "acme").expect("a history");
    resumed(&Start::Continue {
        conversation: history.recorded(session_id, None).expect("a conversation"),
        pick: None,
        at_message: at_message.map(str::to_string),
    })
}

#[test]
fn a_conversation_continues_only_from_valid_ids() {
    const SESSION: &str = "550e8400-e29b-41d4-a716-446655440000";

    let from_a_message = continuing(SESSION, Some("msg_01"))
        .expect("valid")
        .expect("a conversation");
    assert_eq!(from_a_message.session_id, SESSION);
    assert_eq!(from_a_message.at_message.as_deref(), Some("msg_01"));
    assert!(continuing(SESSION, Some("bad id!"))
        .err()
        .is_some_and(|e| e.contains("retry uuid contains invalid character")));
    assert!(continuing("not-a-session", None).is_err());
    assert!(matches!(resumed(&Start::NewChat { pick: None }), Ok(None)));
}

#[test]
fn a_provider_without_its_model_gets_it_imposed_only_when_the_observed_one_differs() {
    let kind = LlmProviderKind::Local;
    let wanted = soft_impose_target(kind, "local-1", Some("qwen"), "other").expect("a target");
    assert!(wanted.contains("qwen"));
    assert_eq!(
        soft_impose_target(kind, "local-1", Some("qwen"), &wanted),
        None
    );
    assert_eq!(
        soft_impose_target(LlmProviderKind::AnthropicOauth, "anthropic", Some("x"), "y"),
        None
    );
}

#[test]
fn the_soft_impose_target_is_the_configured_wire_id_and_only_for_a_mismatch_of_a_routed_provider() {
    for kind in [LlmProviderKind::Local, LlmProviderKind::OpenRouter] {
        let wanted = soft_impose_target(kind, "p-1", Some("qwen"), "other").expect("a target");
        assert_eq!(wanted, "p-1/qwen");
        assert_eq!(soft_impose_target(kind, "p-1", Some("qwen"), &wanted), None);
        assert_eq!(
            soft_impose_target(kind, "p-1", Some("p-1/qwen"), "qwen"),
            None
        );
        assert_eq!(
            soft_impose_target(kind, "p-1", Some("p-1/qwen"), "other").as_deref(),
            Some("p-1/qwen")
        );
        assert_eq!(soft_impose_target(kind, "p-1", None, "other"), None);
    }
    for kind in [
        LlmProviderKind::AnthropicOauth,
        LlmProviderKind::AnthropicApiKey,
    ] {
        assert_eq!(soft_impose_target(kind, "a", Some("x"), "y"), None);
    }
}

#[test]
fn a_message_id_to_resume_from_is_a_short_word_of_letters_digits_dash_and_underscore() {
    assert!(validate_message_id("550e8400-e29b-41d4-a716-446655440000").is_ok());
    assert!(validate_message_id("msg_01AbC-x").is_ok());
    for refused in ["", "a;b", "a b", "../x", "a$(id)", "a\nb"] {
        assert!(validate_message_id(refused).is_err(), "{refused:?}");
    }
    assert!(validate_message_id(&"a".repeat(129)).is_err());
}

#[test]
fn a_session_on_its_own_environment_runs_its_provider_without_a_model_or_an_impose() {
    let on_openrouter = starting("anthropic", conversation("openrouter", Some("vendor/x")));

    let plan = plan_of(on_openrouter, None);

    assert!(plan.session_env.is_some());
    assert!(plan.spawn_impose.is_none());
    assert_eq!(plan.provider.kind, LlmProviderKind::OpenRouter);
    assert_eq!(plan.provider.entry_id, "openrouter");
    assert_eq!(plan.provider.entry_model.as_deref(), Some("vendor/x"));
    let start = start_of(plan);
    assert_eq!(start["model"], serde_json::Value::Null);
    assert_eq!(start.get("launch_args"), None);
}

#[test]
fn a_session_in_the_environment_of_the_container_gets_a_model_the_container_misses_imposed() {
    let checked = checked(starting("local", conversation("local", None)), None).expect("a start");
    let served = checked
        .settled
        .served_by(&Container::AsConfigured)
        .expect("served");

    let plan = checked.planned(served, Some("local/other"), &request());

    assert!(plan.session_env.is_none());
    assert_eq!(plan.spawn_impose.as_deref(), Some("local/qwen3"));
}

#[test]
fn an_anthropic_session_runs_on_the_model_it_launched_with() {
    for (asked, saved, runs) in [
        (None, Some("claude-sonnet-5"), "claude-sonnet-5"),
        (None, Some("fable"), "claude-fable-5-2"),
        (None, None, "default"),
        (Some("claude-opus-5[1m]"), None, "claude-opus-5[1m]"),
    ] {
        let plan = plan_of(on_the_subscription(asked), saved);

        assert_eq!(plan.conversation.model(), Some(runs));
        assert_eq!(plan.conversation.configuration_id(), "anthropic");
    }
}

fn pinned_model(model: &str) -> PinnedDefault {
    PinnedDefault::of(
        Some(&DefaultPair {
            harness: "claude-code".to_string(),
            model: Some(model.to_string()),
            configuration_id: "anthropic".to_string(),
        }),
        PinnedFields {
            harness: true,
            model: true,
            configuration: true,
        },
    )
    .expect("a pin")
}

fn under_a_pin_of(pinned: &str, asked: Option<&str>) -> TabStart {
    TabStart {
        pinned: Some(pinned_model(pinned)),
        ..on_the_subscription(asked)
    }
}

#[test]
fn a_model_off_the_organization_pin_of_the_model_is_refused_and_names_the_policy() {
    let Err(error) = checked(
        under_a_pin_of("claude-opus-5", Some("claude-sonnet-5")),
        None,
    ) else {
        panic!("refused");
    };

    assert_eq!(
        error.to_string(),
        "the policy of your organization sets the model of this project to 'claude-opus-5', so a session cannot start on another one"
    );
}

#[test]
fn the_pinned_model_runs_whatever_the_project_saved_and_the_session_keeps_the_pin() {
    let plan = plan_of(
        under_a_pin_of("claude-opus-5", None),
        Some("claude-sonnet-5"),
    );

    assert_eq!(plan.pinned, Some(pinned_model("claude-opus-5")));
    assert_eq!(start_of(plan)["model"], "claude-opus-5");
}

#[test]
fn a_model_that_names_the_pinned_one_differently_starts_under_the_pin() {
    let launched = |model| {
        start_of(plan_of(under_a_pin_of("claude-opus-5", Some(model)), None))["model"].clone()
    };

    assert_eq!(launched("claude-opus-5[1m]"), "claude-opus-5[1m]");
    assert_eq!(launched("default"), "claude-opus-5");
}
