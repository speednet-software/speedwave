/// True when trimmed `text` is exactly `/` — the slash-menu trigger. SSOT for
/// the "lone slash" rule (mirrored in TS `isBareSlash`, slash.service.ts;
/// consumed by composer `canSubmit` and `chat-session-store.ts`).
pub fn is_bare_slash(text: &str) -> bool {
    text.trim() == "/"
}

/// Parses a control command into `(command, argument)`.
pub fn parse_control_command(text: &str) -> Option<(&str, &str)> {
    let trimmed = text.trim();
    parse_rename(trimmed).or_else(|| parse_single_token(trimmed))
}

fn parse_rename(trimmed: &str) -> Option<(&str, &str)> {
    let name = trimmed.strip_prefix("/rename ")?.trim();
    (!name.is_empty()).then_some(("rename", name))
}

fn parse_single_token(trimmed: &str) -> Option<(&str, &str)> {
    let (command, argument) = trimmed
        .strip_prefix("/model ")
        .map(|arg| ("model", arg))
        .or_else(|| trimmed.strip_prefix("/effort ").map(|arg| ("effort", arg)))?;
    let argument = argument.trim_start();
    let single_token = !argument.is_empty() && !argument.contains(char::is_whitespace);
    single_token.then_some((command, argument))
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code asserts via unwrap/expect"
)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[test]
    fn is_bare_slash_matches_lone_slash_with_surrounding_whitespace() {
        assert!(is_bare_slash("/"));
        assert!(is_bare_slash("  /  "));
        assert!(is_bare_slash("\n/\t"));
    }

    #[test]
    fn is_bare_slash_rejects_real_commands_and_text() {
        assert!(!is_bare_slash("/code-review"));
        assert!(!is_bare_slash("/clear"));
        assert!(!is_bare_slash("what is 2/3?"));
        assert!(!is_bare_slash("hej"));
    }

    #[test]
    fn is_bare_slash_rejects_empty() {
        assert!(!is_bare_slash(""));
        assert!(!is_bare_slash("   "));
    }

    #[test]
    fn is_bare_slash_matches_ts_mirror() {
        let src = include_str!("../../../desktop/src/src/app/chat/slash/slash.service.ts");
        let re = regex::Regex::new(
            r"export function isBareSlash\(text: string\): boolean \{\s*return text\.trim\(\) === '/';\s*\}",
        )
        .unwrap();
        assert!(
            re.is_match(src),
            "slash.service.ts::isBareSlash must stay `text.trim() === '/'` to match Rust is_bare_slash"
        );
    }

    #[test]
    fn is_bare_slash_doc_comment_names_its_actual_ts_mirror() {
        let src = include_str!("slash.rs");
        let lines: Vec<&str> = src.lines().collect();
        let doc_window = lines
            .windows(2)
            .find(|w| w[0].contains("SSOT for") && w[1].contains("lone slash"))
            .map(|w| format!("{} {}", w[0], w[1]))
            .expect("is_bare_slash doc comment must exist");
        assert!(
            doc_window.contains("isBareSlash"),
            "doc comment must name the real mirror (slash.service.ts::isBareSlash), \
             not composer canSubmit (canSubmit only consumes it): {doc_window:?}"
        );
    }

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
    fn parse_control_command_matches_ts_is_control_shaped() {
        let src = include_str!("../../../desktop/src/src/app/chat/slash/slash.service.ts");
        let re = regex::Regex::new(
            r"const CONTROL_COMMAND_RE = /\^\\/\(model\|effort\) \+\(\\S\+\)\$/;",
        )
        .unwrap();
        assert!(
            re.is_match(src),
            "slash.service.ts::CONTROL_COMMAND_RE must stay `/^\\/(model|effort) +(\\S+)$/` \
             (literal space) to match Rust parse_control_command's `^/(model|effort) +\\S+$` shape"
        );
        let rename_re =
            regex::Regex::new(r"const RENAME_COMMAND_RE = /\^\\/rename \\s\*\\S/;").unwrap();
        assert!(
            rename_re.is_match(src),
            "slash.service.ts::RENAME_COMMAND_RE must stay `/^\\/rename \\s*\\S/` to match Rust \
             parse_control_command's `strip_prefix(\"/rename \")` plus a trimmed non-empty name"
        );
        let body_re = regex::Regex::new(
            r"export function isControlShaped\(text: string\): boolean \{\s*const trimmed = text\.trim\(\);\s*return CONTROL_COMMAND_RE\.test\(trimmed\) \|\| RENAME_COMMAND_RE\.test\(trimmed\);\s*\}",
        )
        .unwrap();
        assert!(
            body_re.is_match(src),
            "slash.service.ts::isControlShaped must test both patterns against text.trim()"
        );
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

    #[derive(Deserialize)]
    struct ControlShapeCase {
        input: String,
        is_control: bool,
    }

    #[test]
    fn parse_control_command_matches_shared_fixture_table() {
        let raw = include_str!("fixtures/control_command_shape.json");
        let cases: Vec<ControlShapeCase> =
            serde_json::from_str(raw).expect("fixture must be valid JSON");
        assert!(!cases.is_empty(), "fixture table must not be empty");
        for case in cases {
            let got = parse_control_command(&case.input).is_some();
            assert_eq!(
                got, case.is_control,
                "parse_control_command({:?}) = {got}, fixture expects is_control={}",
                case.input, case.is_control
            );
        }
    }
}
