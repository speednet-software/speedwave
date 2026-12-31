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
    let applied = crate::compose::session_env_test_support::project("anthropic");
    let pinned = selection("codex", None, "chatgpt");

    let Err(error) = served_by(&applied, Vec::new(), Some(&pinned), None) else {
        panic!("refused");
    };

    assert_eq!(
        error,
        "the harness 'codex' cannot start sessions yet; only Claude Code does"
    );
}

#[test]
fn a_tab_pinned_to_another_configuration_starts_on_it_without_the_project_flags() {
    let applied = crate::compose::session_env_test_support::project("anthropic");
    let pinned = selection("claude-code", Some("qwen3"), "local");
    let project_flags = vec!["--project-only".to_string()];

    let served = served_by(&applied, project_flags, Some(&pinned), None).expect("served");

    assert_eq!(served.provider.kind, LlmProviderKind::Local);
    assert_eq!(served.provider.entry_id, "local");
    assert_eq!(served.provider.entry_model.as_deref(), Some("qwen3"));
    assert_eq!(
        served.flags,
        crate::config::session_flags(Some(LlmProviderKind::Local))
    );
    let env = served.session_env.expect("an environment").exec_argv();
    assert!(
        env.contains(&"ANTHROPIC_MODEL=local/qwen3".to_string()),
        "{env:?}"
    );
    assert!(
        env.contains(&"ANTHROPIC_BASE_URL=http://proxy:4000".to_string()),
        "{env:?}"
    );
}

#[test]
fn a_tab_pinned_to_a_routed_configuration_launches_without_a_model_argument_or_impose() {
    let applied = crate::compose::session_env_test_support::project("anthropic");
    let mut selecting = request();
    selecting.selection = Some(selection("claude-code", Some("vendor/x"), "openrouter"));
    let served =
        served_by(&applied, Vec::new(), selecting.selection.as_ref(), None).expect("served");
    let mut pinned = inputs();
    pinned.provider = served.provider;
    pinned.flags = served.flags;
    pinned.session_env = served.session_env;

    let plan = assemble(&selecting, pinned).expect("a plan");

    assert!(plan.session_env.is_some());
    assert!(plan.spawn_impose.is_none());
    assert_eq!(plan.provider.kind, LlmProviderKind::OpenRouter);
    let start = start_of(plan);
    assert_eq!(start["model"], serde_json::Value::Null);
    assert_eq!(start.get("launch_args"), None);
}

#[test]
fn a_tab_on_the_default_configuration_keeps_the_project_flags_and_the_container_environment() {
    let applied = crate::compose::session_env_test_support::project("anthropic");
    let pinned = selection("claude-code", Some("opus"), "anthropic");
    let project_flags = vec!["--project-only".to_string()];

    let chosen = served_by(&applied, project_flags.clone(), Some(&pinned), None).expect("served");
    let unpinned = served_by(&applied, project_flags.clone(), None, None).expect("served");

    for served in [chosen, unpinned] {
        assert!(served.session_env.is_none());
        assert_eq!(served.flags, project_flags);
        assert_eq!(served.provider.entry_id, "anthropic");
    }
}

#[test]
fn a_tab_pinned_to_a_configuration_the_stack_cannot_serve_is_refused_with_the_reason() {
    let mut applied = crate::compose::session_env_test_support::project("anthropic");
    applied.proxy_enabled = Some(false);
    let pinned = selection("claude-code", Some("vendor/x"), "openrouter");

    let Err(error) = served_by(&applied, Vec::new(), Some(&pinned), None) else {
        panic!("refused");
    };

    assert!(
        error.contains("only on the default configuration"),
        "{error}"
    );
}

fn pinned_configuration(configuration: &str) -> speedwave_llm_config::PinnedDefault {
    speedwave_llm_config::PinnedDefault::of(
        Some(&selection("claude-code", None, configuration)),
        speedwave_llm_config::PinnedFields {
            harness: true,
            model: false,
            configuration: true,
        },
    )
    .expect("a pin")
}

#[test]
fn a_tab_pinned_to_a_pair_off_the_organization_pin_is_refused_and_names_the_policy() {
    let applied = crate::compose::session_env_test_support::project("anthropic");
    let pin = pinned_configuration("anthropic");
    let other = selection("claude-code", Some("vendor/x"), "openrouter");

    let Err(error) = served_by(&applied, Vec::new(), Some(&other), Some(&pin)) else {
        panic!("refused");
    };

    assert_eq!(
        error,
        "the policy of your organization sets the LLM configuration of this project to 'anthropic', so a session cannot start on another one"
    );
}

#[test]
fn a_tab_on_the_pinned_configuration_or_without_a_pair_starts_under_the_organization_pin() {
    let applied = crate::compose::session_env_test_support::project("anthropic");
    let pin = pinned_configuration("anthropic");
    let same = selection("claude-code", Some("opus"), "anthropic");

    let chosen = served_by(&applied, Vec::new(), Some(&same), Some(&pin)).expect("served");
    let unpinned = served_by(&applied, Vec::new(), None, Some(&pin)).expect("served");

    assert_eq!(chosen.provider.entry_id, "anthropic");
    assert_eq!(unpinned.provider.entry_id, "anthropic");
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

#[test]
fn a_tab_model_off_the_organization_pin_of_the_model_is_refused_and_names_the_policy() {
    let mut under_pin = inputs();
    under_pin.pinned = Some(pinned_model("opus"));
    let mut chosen = request();
    chosen.model_override = Some("sonnet".to_string());

    let Err(error) = assemble(&chosen, under_pin) else {
        panic!("refused");
    };

    assert_eq!(
        error.to_string(),
        "the policy of your organization sets the model of this project to 'opus', so a session cannot start on another one"
    );
}

#[test]
fn a_model_saved_in_the_project_off_the_organization_pin_is_refused_without_a_tab_model() {
    let mut under_pin = inputs();
    under_pin.model_pin = Some("sonnet".to_string());
    under_pin.pinned = Some(pinned_model("opus"));

    let Err(error) = assemble(&request(), under_pin) else {
        panic!("refused");
    };

    assert!(error.to_string().contains("'opus'"), "{error}");
}

#[test]
fn the_pinned_model_itself_starts_under_the_organization_pin_and_the_session_keeps_the_pin() {
    let mut under_pin = inputs();
    under_pin.pinned = Some(pinned_model("opus"));
    let mut chosen = request();
    chosen.model_override = Some("opus".to_string());

    let plan = assemble(&chosen, under_pin).expect("a plan");

    assert_eq!(plan.pinned, Some(pinned_model("opus")));
    assert_eq!(start_of(plan)["model"], "opus");
}
