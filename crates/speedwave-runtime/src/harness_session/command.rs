use serde::{Deserialize, Serialize};
use speedwave_harness_protocol::{CommandInfo, CommandKind};

/// Classification of a slash command, used by the UI to render an
/// appropriate badge ("skill", "cmd", "plugin:<name>", "agent", "built-in").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SlashKind {
    /// Built into Claude Code itself (`/help`, `/clear`, `/compact`, etc.).
    Builtin,
    /// A skill exposed via `.claude/skills/<name>/SKILL.md`.
    Skill,
    /// A command defined via `.claude/commands/<name>.md`.
    Command,
    /// A plugin-provided command or skill (prefixed in the command name).
    Plugin,
    /// A named subagent exposed through Claude Code.
    Agent,
}

/// One entry in the slash popover.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlashCommand {
    /// Command name exactly as Claude Code accepts it, without the leading
    /// slash.
    pub name: String,
    /// Human-readable one-liner, enriched from the command's on-disk
    /// frontmatter when possible.
    pub description: Option<String>,
    /// Hint shown after the command name when the user presses Tab or
    /// selects the entry (e.g. `[file]`).
    pub argument_hint: Option<String>,
    /// Classification used by the UI to render the badge.
    pub kind: SlashKind,
    /// Owning plugin name when `kind == Plugin`.
    pub plugin: Option<String>,
}

impl From<CommandInfo> for SlashCommand {
    fn from(info: CommandInfo) -> Self {
        let kind = match info.kind {
            CommandKind::Builtin => SlashKind::Builtin,
            CommandKind::Skill => SlashKind::Skill,
            CommandKind::Command => SlashKind::Command,
            CommandKind::Plugin => SlashKind::Plugin,
            CommandKind::Agent => SlashKind::Agent,
        };
        Self {
            name: info.name,
            description: info.description,
            argument_hint: info.argument_hint,
            kind,
            plugin: info.plugin,
        }
    }
}
