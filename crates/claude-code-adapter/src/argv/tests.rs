#![expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]

use super::*;
use crate::flags::MCP_CONFIG_PATH;

fn position(args: &[String], flag: &str) -> usize {
    args.iter().position(|a| a == flag).unwrap_or(usize::MAX)
}

#[test]
fn a_plain_start_has_the_stream_json_arguments_and_the_default_flags() {
    let args = claude_args(&Launch::default()).unwrap();
    assert_eq!(args[0], "-p");
    assert_eq!(args[position(&args, "--output-format") + 1], "stream-json");
    assert_eq!(args[position(&args, "--input-format") + 1], "stream-json");
    assert_eq!(
        args[position(&args, "--permission-prompt-tool") + 1],
        "stdio"
    );
    assert!(args.contains(&"--verbose".to_string()));
    assert!(args.contains(&"--include-partial-messages".to_string()));
    assert!(args.contains(&"--dangerously-skip-permissions".to_string()));
    assert_eq!(args[position(&args, "--mcp-config") + 1], MCP_CONFIG_PATH);
    assert!(!args.contains(&"--resume".to_string()));
    assert!(!args.contains(&"--resume-session-at".to_string()));
    assert!(!args.contains(&"--model".to_string()));
    assert!(!args.contains(&"--effort".to_string()));
    assert!(!args.contains(&"--settings".to_string()));
}

#[test]
fn a_resume_names_the_session() {
    let id = "550e8400-e29b-41d4-a716-446655440000";
    let args = claude_args(&Launch {
        resume_session_id: Some(id),
        ..Launch::default()
    })
    .unwrap();
    assert_eq!(args[position(&args, "--resume") + 1], id);
    assert!(!args.contains(&"--resume-session-at".to_string()));
}

#[test]
fn a_resume_from_a_message_names_the_session_and_the_message() {
    let args = claude_args(&Launch {
        resume_session_id: Some("550e8400-e29b-41d4-a716-446655440000"),
        resume_at_message: Some("msg_retry_anchor"),
        ..Launch::default()
    })
    .unwrap();
    assert_eq!(
        args[position(&args, "--resume-session-at") + 1],
        "msg_retry_anchor"
    );
}

#[test]
fn the_tail_keeps_the_order_flags_effort_model_settings() {
    let extra = vec!["--exclude-dynamic-system-prompt-sections".to_string()];
    let args = claude_args(&Launch {
        model: Some("claude-sonnet-4-6"),
        effort: Some("high"),
        extra_flags: &extra,
        settings: Some("{\"k\":1}"),
        ..Launch::default()
    })
    .unwrap();
    let order = [
        position(&args, "--ide"),
        position(&args, "--exclude-dynamic-system-prompt-sections"),
        position(&args, "--effort"),
        position(&args, "--model"),
        position(&args, "--settings"),
    ];
    assert!(order.windows(2).all(|w| w[0] < w[1]), "{order:?}");
    assert_eq!(args[order[2] + 1], "high");
    assert_eq!(args[order[3] + 1], "claude-sonnet-4-6");
    assert_eq!(args[order[4] + 1], "{\"k\":1}");
}

#[test]
fn the_flag_list_is_the_one_the_runtime_exports() {
    assert_eq!(
        DEFAULT_FLAGS.first(),
        Some(&"--dangerously-skip-permissions")
    );
    let args = claude_args(&Launch::default()).unwrap();
    let start = position(&args, DEFAULT_FLAGS[0]);
    let tail: Vec<&str> = args[start..].iter().map(String::as_str).collect();
    assert_eq!(tail, DEFAULT_FLAGS);
}

#[test]
fn a_value_that_starts_with_a_dash_is_refused() {
    let launches = [
        (
            "model",
            Launch {
                model: Some("--print"),
                ..Launch::default()
            },
        ),
        (
            "effort",
            Launch {
                effort: Some("-x"),
                ..Launch::default()
            },
        ),
        (
            "resume_session_id",
            Launch {
                resume_session_id: Some("--evil"),
                ..Launch::default()
            },
        ),
        (
            "resume_at_message",
            Launch {
                resume_at_message: Some("-m"),
                ..Launch::default()
            },
        ),
    ];
    for (field, launch) in launches {
        assert_eq!(
            claude_args(&launch),
            Err(FlagLikeValue { field }),
            "{field}"
        );
    }
}
