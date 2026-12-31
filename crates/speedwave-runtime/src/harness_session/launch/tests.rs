#![expect(
    clippy::expect_used,
    reason = "test assertions may unwrap and expect freely"
)]

use super::super::session::{InstanceSlot, Resume, SessionRequest};
use super::*;
use crate::config::LlmProviderKind;
use speedwave_llm_config::DefaultPair;

fn provider(kind: LlmProviderKind) -> Provider {
    Provider {
        kind,
        entry_id: "anthropic".to_string(),
        entry_model: None,
        other_entries: Vec::new(),
    }
}

fn inputs() -> LaunchInputs {
    LaunchInputs {
        flags: crate::defaults::DEFAULT_FLAGS
            .iter()
            .map(|f| f.to_string())
            .chain(["--extra".to_string()])
            .collect(),
        provider: provider(LlmProviderKind::AnthropicOauth),
        model_pin: Some("opus".to_string()),
        model_picker: None,
        effort_pin: Some("high".to_string()),
        rendered_model: None,
        session_env: None,
        pinned: None,
        conversation: None,
    }
}

fn request() -> SessionRequest {
    SessionRequest {
        project: "acme".to_string(),
        model_override: None,
        selection: None,
        resume: None,
        resume_snapshot: None,
        launch_args: Vec::new(),
        log: None,
        instance: InstanceSlot::default(),
    }
}

fn start_of(plan: Plan) -> serde_json::Value {
    serde_json::to_value(plan.start).expect("serializable")
}

#[test]
fn the_launch_carries_the_pins_and_only_the_flags_the_adapter_does_not_own() {
    let start = start_of(assemble(&request(), inputs()).expect("a plan"));
    assert_eq!(start["model"], "opus");
    assert_eq!(start["effort"], "high");
    assert_eq!(start["working_dir"], "/workspace");
    assert_eq!(start["launch_args"], serde_json::json!(["--extra"]));
}

#[test]
fn the_flags_a_launch_adds_follow_the_flags_of_the_project() {
    let mut adding = request();
    adding.launch_args = vec!["--debug-file".to_string(), "/dev/stderr".to_string()];

    let start = start_of(assemble(&adding, inputs()).expect("a plan"));

    assert_eq!(
        start["launch_args"],
        serde_json::json!(["--extra", "--debug-file", "/dev/stderr"])
    );
}

#[test]
fn a_tab_model_beats_the_pin_and_a_bad_one_is_refused() {
    let mut chosen = request();
    chosen.model_override = Some("sonnet".to_string());
    assert_eq!(
        start_of(assemble(&chosen, inputs()).expect("a plan"))["model"],
        "sonnet"
    );
    chosen.model_override = Some("not a model".to_string());
    let Err(error) = assemble(&chosen, inputs()) else {
        panic!("refused");
    };
    assert_eq!(
        error.to_string(),
        "not an Anthropic model id or alias: not a model"
    );
}

#[test]
fn another_provider_gets_no_model_effort_pin_is_checked_and_the_resume_ids_are_validated() {
    let mut other = inputs();
    other.provider = provider(LlmProviderKind::Local);
    other.effort_pin = Some("turbo".to_string());
    let start = start_of(assemble(&request(), other).expect("a plan"));
    assert!(start.get("model").is_none());
    assert!(start.get("effort").is_none());

    let mut resuming = request();
    resuming.resume = Some(Resume {
        session_id: "550e8400-e29b-41d4-a716-446655440000".to_string(),
        at_message: Some("bad id!".to_string()),
    });
    let Err(error) = assemble(&resuming, inputs()) else {
        panic!("refused");
    };
    assert!(error
        .to_string()
        .contains("retry uuid contains invalid character"));
    resuming.resume = Some(Resume {
        session_id: "../x".to_string(),
        at_message: None,
    });
    assert!(assemble(&resuming, inputs()).is_err());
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

fn selection(harness: &str, model: Option<&str>, configuration: &str) -> DefaultPair {
    DefaultPair {
        harness: harness.to_string(),
        model: model.map(str::to_string),
        configuration_id: configuration.to_string(),
    }
}

#[test]
fn the_model_of_the_pair_launches_the_session_unless_the_tab_chose_another() {
    let on_sonnet = || LaunchInputs {
        conversation: Some(selection("claude-code", Some("sonnet"), "anthropic").into()),
        ..inputs()
    };
    let mut choosing = request();
    choosing.model_override = Some("haiku".to_string());

    let of_the_pair = start_of(assemble(&request(), on_sonnet()).expect("a plan"));
    let of_the_tab = start_of(assemble(&choosing, on_sonnet()).expect("a plan"));

    assert_eq!(of_the_pair["model"], "sonnet");
    assert_eq!(of_the_tab["model"], "haiku");
}

fn start_on(
    applied: crate::config::LlmConfig,
    switch_to: Option<ConversationPair>,
) -> LaunchInputs {
    let switch = switch_to.as_ref().map(|conversation| {
        crate::compose::session_switch(&applied, conversation)
            .expect("served")
            .expect("a switch")
    });
    let dir = tempfile::tempdir().expect("a directory");
    inputs_of(
        dir.path(),
        "acme",
        TabStart {
            plugin: claude_code(),
            conversation: switch_to,
            switch,
            applied,
            flags: vec!["--project-only".to_string()],
            effort_pin: None,
            pinned: None,
        },
    )
}

#[test]
fn a_session_on_its_own_environment_runs_its_provider_without_the_project_flags_model_or_impose() {
    let applied = crate::compose::session_env_test_support::project("anthropic");
    let on_openrouter = selection("claude-code", Some("vendor/x"), "openrouter");

    let plan = assemble(&request(), start_on(applied, Some(on_openrouter.into()))).expect("a plan");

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
fn a_session_in_the_environment_of_the_container_keeps_the_project_flags_and_the_default_provider()
{
    let applied = crate::compose::session_env_test_support::project("anthropic");

    let plan = assemble(&request(), start_on(applied, None)).expect("a plan");

    assert!(plan.session_env.is_none());
    assert_eq!(plan.provider.entry_id, "anthropic");
    assert_eq!(
        start_of(plan)["launch_args"],
        serde_json::json!(["--project-only"])
    );
}

#[test]
fn a_routed_session_runs_on_the_model_and_the_window_it_is_served_with() {
    let applied = crate::compose::session_env_test_support::project("anthropic");
    let on_local = selection("claude-code", None, "local");

    let plan = assemble(&request(), start_on(applied, Some(on_local.into()))).expect("a plan");

    assert_eq!(
        plan.conversation,
        Some(ConversationPair {
            pair: selection("claude-code", Some("qwen3"), "local"),
            context_tokens: Some(32_768),
        })
    );
}

#[test]
fn an_anthropic_session_runs_on_the_model_it_launched_with() {
    let conversation_of = |tab_model| {
        let on_the_account_default = LaunchInputs {
            conversation: Some(selection("claude-code", None, "anthropic").into()),
            model_pin: Some("claude-sonnet-5".to_string()),
            ..inputs()
        };
        started_with(tab_model, on_the_account_default)
            .expect("a plan")
            .conversation
            .expect("a pair")
            .pair
            .model
    };

    assert_eq!(conversation_of(None).as_deref(), Some("claude-sonnet-5"));
    assert_eq!(
        conversation_of(Some("claude-opus-5[1m]")).as_deref(),
        Some("claude-opus-5[1m]")
    );
    assert_eq!(conversation_of(Some("default")).as_deref(), Some("default"));
    assert_eq!(
        conversation_of(Some("fable")).as_deref(),
        Some("claude-fable-5-2")
    );
}

fn pinned_model(model: &str) -> speedwave_llm_config::PinnedDefault {
    speedwave_llm_config::PinnedDefault::of(
        Some(&selection("claude-code", Some(model), "anthropic")),
        speedwave_llm_config::PinnedFields {
            harness: true,
            model: true,
            configuration: true,
        },
    )
    .expect("a pin")
}

fn under_a_pin_of(model: &str) -> LaunchInputs {
    LaunchInputs {
        pinned: Some(pinned_model(model)),
        conversation: Some(selection("claude-code", Some(model), "anthropic").into()),
        ..inputs()
    }
}

fn started_with(tab_model: Option<&str>, inputs: LaunchInputs) -> Result<Plan, String> {
    let mut asking = request();
    asking.model_override = tab_model.map(str::to_string);
    assemble(&asking, inputs).map_err(|e| e.to_string())
}

#[test]
fn a_tab_model_off_the_organization_pin_of_the_model_is_refused_and_names_the_policy() {
    let Err(error) = started_with(Some("claude-sonnet-5"), under_a_pin_of("claude-opus-5")) else {
        panic!("refused");
    };

    assert_eq!(
        error,
        "the policy of your organization sets the model of this project to 'claude-opus-5', so a session cannot start on another one"
    );
}

#[test]
fn the_pinned_model_runs_whatever_the_project_saved_and_the_session_keeps_the_pin() {
    let mut saved_elsewhere = under_a_pin_of("claude-opus-5");
    saved_elsewhere.model_pin = Some("claude-sonnet-5".to_string());

    let plan = started_with(None, saved_elsewhere).expect("a plan");

    assert_eq!(plan.pinned, Some(pinned_model("claude-opus-5")));
    assert_eq!(start_of(plan)["model"], "claude-opus-5");
}

#[test]
fn a_tab_model_that_names_the_pinned_one_differently_starts_under_the_pin() {
    let launched = |model| {
        start_of(started_with(Some(model), under_a_pin_of("claude-opus-5")).expect("a plan"))
            ["model"]
            .clone()
    };

    assert_eq!(launched("claude-opus-5[1m]"), "claude-opus-5[1m]");
    assert_eq!(launched("default"), "claude-opus-5");
}
