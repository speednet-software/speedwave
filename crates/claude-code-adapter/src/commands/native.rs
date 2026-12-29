use speedwave_harness_protocol::CommandKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct NativeSlashCommand {
    name: &'static str,
    pub(super) description: &'static str,
    pub(super) badge: CommandKind,
    pub(super) show: bool,
}

const NATIVE_SLASH_COMMANDS: &[NativeSlashCommand] = &[
    NativeSlashCommand {
        name: "clear",
        description: "Clear the conversation",
        badge: CommandKind::Builtin,
        show: true,
    },
    NativeSlashCommand {
        name: "compact",
        description: "Compact the conversation to save context",
        badge: CommandKind::Builtin,
        show: true,
    },
    NativeSlashCommand {
        name: "context",
        description: "Show the current context window usage",
        badge: CommandKind::Builtin,
        show: true,
    },
    NativeSlashCommand {
        name: "usage",
        description: "Show the current subscription usage",
        badge: CommandKind::Builtin,
        show: true,
    },
    NativeSlashCommand {
        name: "model",
        description: "Show or switch the model for this session",
        badge: CommandKind::Builtin,
        show: true,
    },
    NativeSlashCommand {
        name: "effort",
        description: "Show or set the reasoning effort level",
        badge: CommandKind::Builtin,
        show: true,
    },
    NativeSlashCommand {
        name: "config",
        description: "",
        badge: CommandKind::Builtin,
        show: false,
    },
    NativeSlashCommand {
        name: "doctor",
        description: "",
        badge: CommandKind::Builtin,
        show: false,
    },
    NativeSlashCommand {
        name: "mcp",
        description: "",
        badge: CommandKind::Builtin,
        show: false,
    },
    NativeSlashCommand {
        name: "debug",
        description: "",
        badge: CommandKind::Builtin,
        show: false,
    },
    NativeSlashCommand {
        name: "heapdump",
        description: "",
        badge: CommandKind::Builtin,
        show: false,
    },
    NativeSlashCommand {
        name: "agents",
        description: "",
        badge: CommandKind::Builtin,
        show: false,
    },
    NativeSlashCommand {
        name: "init",
        description: "",
        badge: CommandKind::Builtin,
        show: false,
    },
    NativeSlashCommand {
        name: "insights",
        description: "",
        badge: CommandKind::Builtin,
        show: false,
    },
    NativeSlashCommand {
        name: "extra-usage",
        description: "",
        badge: CommandKind::Builtin,
        show: false,
    },
    NativeSlashCommand {
        name: "fast",
        description: "",
        badge: CommandKind::Builtin,
        show: false,
    },
    NativeSlashCommand {
        name: "color",
        description: "",
        badge: CommandKind::Builtin,
        show: false,
    },
    NativeSlashCommand {
        name: "batch",
        description: "",
        badge: CommandKind::Builtin,
        show: false,
    },
    NativeSlashCommand {
        name: "review",
        description: "",
        badge: CommandKind::Builtin,
        show: false,
    },
    NativeSlashCommand {
        name: "exit",
        description: "",
        badge: CommandKind::Builtin,
        show: false,
    },
    NativeSlashCommand {
        name: "logout",
        description: "",
        badge: CommandKind::Builtin,
        show: false,
    },
    NativeSlashCommand {
        name: "login",
        description: "",
        badge: CommandKind::Builtin,
        show: false,
    },
    NativeSlashCommand {
        name: "resume",
        description: "",
        badge: CommandKind::Builtin,
        show: false,
    },
    NativeSlashCommand {
        name: "memory",
        description: "",
        badge: CommandKind::Builtin,
        show: false,
    },
    NativeSlashCommand {
        name: "help",
        description: "",
        badge: CommandKind::Builtin,
        show: false,
    },
    NativeSlashCommand {
        name: "cost",
        description: "",
        badge: CommandKind::Builtin,
        show: false,
    },
];

pub(super) fn native_command(name: &str) -> Option<&'static NativeSlashCommand> {
    NATIVE_SLASH_COMMANDS.iter().find(|c| c.name == name)
}

#[cfg(test)]
#[expect(clippy::expect_used, reason = "test code asserts via expect")]
mod tests {
    use super::*;

    const VISIBLE_NAMES: &[&str] = &["clear", "compact", "context", "usage", "model", "effort"];

    const HIDDEN_NAMES: &[&str] = &[
        "config",
        "doctor",
        "mcp",
        "debug",
        "heapdump",
        "agents",
        "init",
        "insights",
        "extra-usage",
        "fast",
        "color",
        "batch",
        "review",
        "exit",
        "logout",
        "login",
        "resume",
        "memory",
        "help",
        "cost",
    ];

    #[test]
    fn native_command_finds_known_entries() {
        let clear = native_command("clear").expect("clear must be registered");
        assert_eq!(clear.name, "clear");
        assert!(clear.show);

        let doctor = native_command("doctor").expect("doctor must be registered");
        assert!(!doctor.show);
    }

    #[test]
    fn native_command_returns_none_for_unknown_name() {
        assert!(native_command("not-a-real-native-command").is_none());
        assert!(native_command("").is_none());
    }

    #[test]
    fn visible_set_is_exactly_the_expected_six() {
        let visible: Vec<&str> = NATIVE_SLASH_COMMANDS
            .iter()
            .filter(|c| c.show)
            .map(|c| c.name)
            .collect();
        let mut visible_sorted = visible.clone();
        visible_sorted.sort_unstable();
        let mut expected_sorted = VISIBLE_NAMES.to_vec();
        expected_sorted.sort_unstable();
        assert_eq!(visible_sorted, expected_sorted);
    }

    #[test]
    fn every_visible_entry_has_non_empty_description() {
        for name in VISIBLE_NAMES {
            let entry = native_command(name).unwrap_or_else(|| panic!("missing entry: {name}"));
            assert!(
                !entry.description.is_empty(),
                "visible entry '{name}' must have a non-empty description"
            );
        }
    }

    #[test]
    fn hidden_entries_are_all_present_with_show_false() {
        for name in HIDDEN_NAMES {
            let entry = native_command(name).unwrap_or_else(|| panic!("missing entry: {name}"));
            assert!(!entry.show, "hidden entry '{name}' must have show=false");
        }
    }

    #[test]
    fn no_duplicate_names_in_table() {
        let mut names: Vec<&str> = NATIVE_SLASH_COMMANDS.iter().map(|c| c.name).collect();
        let original_len = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(
            names.len(),
            original_len,
            "duplicate name in NATIVE_SLASH_COMMANDS"
        );
    }

    #[test]
    fn table_contains_no_unexpected_extra_entries() {
        let all_expected: Vec<&str> = VISIBLE_NAMES
            .iter()
            .chain(HIDDEN_NAMES.iter())
            .copied()
            .collect();
        for entry in NATIVE_SLASH_COMMANDS {
            assert!(
                all_expected.contains(&entry.name),
                "unexpected entry '{}' not in either VISIBLE_NAMES or HIDDEN_NAMES",
                entry.name
            );
        }
    }

    #[test]
    fn native_slash_commands_name_set_is_pinned() {
        let mut actual: Vec<&str> = NATIVE_SLASH_COMMANDS.iter().map(|c| c.name).collect();
        actual.sort_unstable();
        let mut expected: Vec<&str> = VISIBLE_NAMES
            .iter()
            .chain(HIDDEN_NAMES.iter())
            .copied()
            .collect();
        expected.sort_unstable();
        assert_eq!(
            actual, expected,
            "NATIVE_SLASH_COMMANDS name set changed: if Claude Code added a new \
             built-in slash command, add it here deliberately (show=true only if \
             the popover should surface it); if this is a removal, update VISIBLE_NAMES/HIDDEN_NAMES too"
        );
    }
}
