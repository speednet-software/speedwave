//! The control commands a user types: `/model`, `/effort` and `/rename`.

use speedwave_harness_protocol::parse_control_command;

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
    assert_eq!(parse_control_command("/rename\tAuth fix"), None);
    assert_eq!(parse_control_command("/name Auth fix"), None);
    assert_eq!(parse_control_command("/renamed Auth fix"), None);
}
