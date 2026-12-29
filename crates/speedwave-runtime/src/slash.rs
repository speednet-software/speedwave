/// True when trimmed `text` is exactly `/` — the slash-menu trigger. SSOT for
/// the "lone slash" rule (mirrored in TS `isBareSlash`, slash.service.ts;
/// consumed by composer `canSubmit` and `chat-session-store.ts`).
pub fn is_bare_slash(text: &str) -> bool {
    text.trim() == "/"
}

pub use speedwave_harness_protocol::parse_control_command;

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
