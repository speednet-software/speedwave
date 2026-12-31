//! The control commands a user types: `/model`, `/effort` and `/rename`.

use speedwave_harness_protocol::{parse_control_command, typed_model, TypedModel};

#[test]
fn parse_control_command_matches_model_with_argument() {
    assert_eq!(
        parse_control_command("/model claude-sonnet-5"),
        Some(("model", "claude-sonnet-5"))
    );
}

#[test]
fn parse_control_command_matches_effort_with_argument() {
    assert_eq!(
        parse_control_command("/effort high"),
        Some(("effort", "high"))
    );
}

#[test]
fn parse_control_command_trims_surrounding_whitespace() {
    assert_eq!(
        parse_control_command("  /model opus-4-8  "),
        Some(("model", "opus-4-8"))
    );
}

#[test]
fn parse_control_command_accepts_unicode_argument() {
    assert_eq!(
        parse_control_command("/model modèle-🌊"),
        Some(("model", "modèle-🌊"))
    );
}

#[test]
fn parse_control_command_rejects_extra_spaces_mid_argument() {
    assert_eq!(parse_control_command("/model claude sonnet"), None);
}

#[test]
fn parse_control_command_rejects_multi_word_argument_generally() {
    assert_eq!(parse_control_command("/effort very high please"), None);
}

#[test]
fn parse_control_command_rejects_unknown_command_name() {
    assert_eq!(parse_control_command("/modelx claude-sonnet-5"), None);
    assert_eq!(parse_control_command("/effortx high"), None);
}

#[test]
fn parse_control_command_rejects_missing_argument() {
    assert_eq!(parse_control_command("/model"), None);
    assert_eq!(parse_control_command("/model "), None);
}

#[test]
fn parse_control_command_rejects_plain_text_and_other_commands() {
    assert_eq!(parse_control_command("hello there"), None);
    assert_eq!(parse_control_command("/clear"), None);
    assert_eq!(parse_control_command("/help"), None);
}

#[test]
fn parse_control_command_rejects_empty_and_bare_slash() {
    assert_eq!(parse_control_command(""), None);
    assert_eq!(parse_control_command("/"), None);
}

#[test]
fn parse_control_command_accepts_a_multi_word_rename() {
    assert_eq!(
        parse_control_command("/rename Auth fix"),
        Some(("rename", "Auth fix"))
    );
    assert_eq!(
        parse_control_command("  /rename   Poprawka logowania w auth.rs  "),
        Some(("rename", "Poprawka logowania w auth.rs"))
    );
    assert_eq!(parse_control_command("/rename \tx"), Some(("rename", "x")));
}

#[test]
fn parse_control_command_rejects_a_bare_rename_and_the_name_alias() {
    assert_eq!(parse_control_command("/rename"), None);
    assert_eq!(parse_control_command("/rename   "), None);
    assert_eq!(parse_control_command("/name Auth fix"), None);
    assert_eq!(parse_control_command("/renamed Auth fix"), None);
}

#[test]
fn a_command_ends_at_any_whitespace_claude_code_ends_it_at() {
    for space in ["\t", "\n", "\u{a0}", "\u{2028}", "\u{feff}"] {
        assert_eq!(
            parse_control_command(&format!("/model{space}haiku")),
            Some(("model", "haiku")),
            "{space:?}"
        );
    }
    assert_eq!(
        parse_control_command("/rename\tAuth fix"),
        Some(("rename", "Auth fix"))
    );
    assert_eq!(parse_control_command("/model\u{85}haiku"), None);
}

#[test]
fn a_typed_model_is_the_whole_argument_of_the_command() {
    assert_eq!(
        typed_model("/model\nhaiku"),
        Some(TypedModel::Command("haiku"))
    );
    assert_eq!(
        typed_model("/model haiku extra"),
        Some(TypedModel::Command("haiku extra"))
    );
    for other in ["/model", "/modelx a", "say /model a", "/effort high"] {
        assert_eq!(typed_model(other), None, "{other}");
    }
}

#[test]
fn a_model_set_through_the_settings_command_is_found_among_its_settings() {
    for command in [
        "/config model=sonnet",
        "/settings model=sonnet",
        "/config theme=dark\nMODEL=sonnet",
        "/config\u{a0}model=sonnet",
    ] {
        assert_eq!(
            typed_model(command),
            Some(TypedModel::Setting("sonnet")),
            "{command:?}"
        );
    }
    for other in ["/config", "/config theme=dark", "/config help model"] {
        assert_eq!(typed_model(other), None, "{other}");
    }
}
