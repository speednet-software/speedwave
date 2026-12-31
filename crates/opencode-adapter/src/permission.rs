use std::fmt;

use serde_json::{json, Value};

const READ_ONLY_FLAG: &str = "--read-only";
const READ_ACTIONS: &[&str] = &[
    "read",
    "glob",
    "grep",
    "list",
    "webfetch",
    "websearch",
    "skill",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    AllowAll,
    ReadOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reply {
    Once,
    Reject,
}

impl Reply {
    pub(crate) fn decision(self) -> &'static str {
        match self {
            Self::Once => "once",
            Self::Reject => "reject",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LaunchRefused;

impl fmt::Display for LaunchRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "launch_args holds an argument the OpenCode adapter does not know"
        )
    }
}

impl std::error::Error for LaunchRefused {}

impl Mode {
    pub(crate) fn from_launch_args(args: &[String]) -> Result<Self, LaunchRefused> {
        let unknown = args.iter().any(|a| a != READ_ONLY_FLAG);
        if unknown {
            Err(LaunchRefused)
        } else if args.is_empty() {
            Ok(Self::AllowAll)
        } else {
            Ok(Self::ReadOnly)
        }
    }

    pub(crate) fn rules(self) -> Vec<Value> {
        let mut rules = vec![rule("*", "allow")];
        if self == Self::ReadOnly {
            rules.push(rule("edit", "deny"));
            rules.push(rule("shell", "deny"));
        }
        rules
    }

    pub(crate) fn reply_to_ask(self, action: &str) -> Reply {
        if self == Self::AllowAll || READ_ACTIONS.contains(&action) {
            Reply::Once
        } else {
            Reply::Reject
        }
    }
}

fn rule(action: &str, effect: &str) -> Value {
    json!({ "action": action, "resource": "*", "effect": effect })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|v| v.to_string()).collect()
    }

    #[test]
    fn no_launch_argument_means_everything_is_allowed() {
        assert_eq!(Mode::from_launch_args(&[]), Ok(Mode::AllowAll));
    }

    #[test]
    fn the_read_only_flag_selects_read_only_and_anything_else_is_refused() {
        assert_eq!(
            Mode::from_launch_args(&args(&["--read-only"])),
            Ok(Mode::ReadOnly)
        );
        assert_eq!(
            Mode::from_launch_args(&args(&["--read-only", "--model", "x"])),
            Err(LaunchRefused)
        );
        assert_eq!(
            Mode::from_launch_args(&args(&["--debug"])),
            Err(LaunchRefused)
        );
    }

    #[test]
    fn allow_all_has_one_blanket_allow_that_also_covers_env_files() {
        assert_eq!(
            Mode::AllowAll.rules(),
            vec![json!({"action": "*", "resource": "*", "effect": "allow"})]
        );
    }

    #[test]
    fn read_only_denies_edit_and_shell_after_the_blanket_allow() {
        let rules = Mode::ReadOnly.rules();

        assert_eq!(rules.len(), 3);
        assert_eq!(rules[0]["effect"], "allow");
        assert_eq!(
            (rules[1]["action"].clone(), rules[1]["effect"].clone()),
            (json!("edit"), json!("deny"))
        );
        assert_eq!(
            (rules[2]["action"].clone(), rules[2]["effect"].clone()),
            (json!("shell"), json!("deny"))
        );
    }

    #[test]
    fn a_prompt_is_answered_by_the_mode_so_it_never_waits() {
        assert_eq!(Mode::AllowAll.reply_to_ask("read"), Reply::Once);
        assert_eq!(Mode::AllowAll.reply_to_ask("shell"), Reply::Once);
        assert_eq!(Mode::ReadOnly.reply_to_ask("read"), Reply::Once);
        assert_eq!(Mode::ReadOnly.reply_to_ask("shell"), Reply::Reject);
        assert_eq!(Mode::ReadOnly.reply_to_ask("edit"), Reply::Reject);
        assert_eq!(Mode::ReadOnly.reply_to_ask("figma_write"), Reply::Reject);
    }

    #[test]
    fn replies_use_the_decision_words_of_the_server() {
        assert_eq!(Reply::Once.decision(), "once");
        assert_eq!(Reply::Reject.decision(), "reject");
    }
}
