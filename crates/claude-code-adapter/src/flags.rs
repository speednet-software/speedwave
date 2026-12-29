/// Path of the Claude Code binary inside the harness container.
pub(crate) const CLAUDE_BINARY: &str = "/usr/local/bin/claude";

/// Working directory of the project inside the harness container.
pub const CONTAINER_PROJECT_DIR: &str = "/workspace";

/// Path of the MCP server list Claude Code reads.
pub const MCP_CONFIG_PATH: &str = "/home/speedwave/.claude/mcp-config.json";

/// Claude Code flags applied to every session.
pub const DEFAULT_FLAGS: &[&str] = &[
    "--dangerously-skip-permissions",
    "--mcp-config",
    MCP_CONFIG_PATH,
    "--strict-mcp-config",
    "--thinking-display",
    "summarized",
    "--ide",
];
