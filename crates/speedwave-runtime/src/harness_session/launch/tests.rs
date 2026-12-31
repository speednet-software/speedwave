#![expect(
    clippy::expect_used,
    reason = "test assertions may unwrap and expect freely"
)]

use super::super::session::{InstanceSlot, Resume, SessionRequest};
use super::*;
use crate::config::LlmProviderKind;
use crate::llm_selection::LaunchSelection;

fn provider(kind: LlmProviderKind) -> Provider {
    Provider {
        kind,
        entry_id: "anthropic".to_string(),
        entry_model: None,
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

fn selection(harness: &str, model: Option<&str>, configuration: &str) -> LaunchSelection {
    LaunchSelection {
        harness: harness.to_string(),
        model: model.map(str::to_string),
        configuration_id: configuration.to_string(),
    }
}

#[test]
fn the_migrated_default_pair_starts_exactly_as_a_request_without_a_selection() {
    let mut selecting = request();
    selecting.selection = Some(selection("claude-code", None, "anthropic"));

    let with = start_of(assemble(&selecting, inputs()).expect("a plan"));
    let without = start_of(assemble(&request(), inputs()).expect("a plan"));

    assert_eq!(with, without);
}

#[test]
fn a_selected_model_launches_the_session_unless_the_tab_chose_another() {
    let mut selecting = request();
    selecting.selection = Some(selection("claude-code", Some("sonnet"), "anthropic"));
    assert_eq!(
        start_of(assemble(&selecting, inputs()).expect("a plan"))["model"],
        "sonnet"
    );

    selecting.model_override = Some("haiku".to_string());
    assert_eq!(
        start_of(assemble(&selecting, inputs()).expect("a plan"))["model"],
        "haiku"
    );
}

#[test]
fn a_selection_of_another_harness_is_refused() {
    let mut selecting = request();
    selecting.selection = Some(selection("codex", None, "chatgpt"));

    let Err(error) = assemble(&selecting, inputs()) else {
        panic!("refused");
    };

    assert!(error.to_string().contains("cannot start sessions yet"));
}

#[test]
fn a_selection_of_a_configuration_the_project_has_not_applied_is_refused() {
    let mut selecting = request();
    selecting.selection = Some(selection("claude-code", None, "openrouter"));

    let Err(error) = assemble(&selecting, inputs()) else {
        panic!("refused");
    };

    assert!(error.to_string().contains("apply"));
}
