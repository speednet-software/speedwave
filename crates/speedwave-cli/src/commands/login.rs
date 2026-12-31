use speedwave_runtime::api::harness::{self, Interactive};
use speedwave_runtime::api::llm_configurations;
use speedwave_runtime::api::runtime::LockedRuntime;

use super::session;
use crate::project_command::ProjectContext;
use crate::{cli_logger, terminal_restore};

#[cfg(windows)]
const LOGIN_PASTE_STEP: &[&str] = &[
    "2. Paste it at the \"Paste code here\" prompt with Ctrl+Shift+V",
    "   or a right-click, then press Enter. Plain Ctrl+V may not paste there.",
];

#[cfg(not(windows))]
const LOGIN_PASTE_STEP: &[&str] =
    &["2. Paste it at the \"Paste code here\" prompt with Cmd+V, then press Enter."];

pub(super) fn run(project: ProjectContext, runtime: LockedRuntime) -> anyhow::Result<()> {
    let became_default = llm_configurations::adopt_subscription(&project.name)
        .map_err(|e| anyhow::anyhow!("Login failed: {e}"))?;
    let mut started = if became_default {
        session::bring_up(&project, &runtime)?
    } else {
        session::attach_or_bring_up(&project, &runtime)?
    };

    err!("{}", login_instructions());
    let interactive = Interactive::login(harness::claude_code());
    let terminal = cli_logger::hand_over_terminal();
    let status_result = interactive.run(&runtime, &started.container_name);
    terminal_restore::sanitize_host_terminal();
    drop(terminal);
    session::reap_instance(&interactive, &runtime, &started.container_name);
    started.release_detector_at_exit();
    let status = status_result?;
    std::process::exit(
        status
            .code()
            .unwrap_or(if status.success() { 0 } else { 1 }),
    )
}

fn login_instructions() -> String {
    let mut lines = vec![
        "Anthropic sign-in".to_string(),
        String::new(),
        "1. Open the link printed below, sign in and copy the code it shows.".to_string(),
    ];
    lines.extend(LOGIN_PASTE_STEP.iter().map(|line| line.to_string()));
    lines.push("3. Close this terminal when sign-in is done.".to_string());
    framed(&lines)
}

fn framed(lines: &[String]) -> String {
    let width = lines
        .iter()
        .map(|line| line.chars().count())
        .max()
        .unwrap_or(0);
    let rule = "─".repeat(width + 2);
    let body: String = lines
        .iter()
        .map(|line| format!("│ {line:<width$} │\n"))
        .collect();
    format!("┌{rule}┐\n{body}└{rule}┘")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn framed_pads_every_line_to_the_widest_one() {
        let boxed = framed(&["ab".to_string(), "abcd".to_string(), String::new()]);
        let rows: Vec<&str> = boxed.lines().collect();
        assert_eq!(
            rows,
            ["┌──────┐", "│ ab   │", "│ abcd │", "│      │", "└──────┘"]
        );
    }

    #[test]
    fn framed_counts_characters_not_bytes() {
        let boxed = framed(&["zażółć".to_string(), "abcdef".to_string()]);
        let widths: Vec<usize> = boxed.lines().map(|row| row.chars().count()).collect();
        assert!(widths.iter().all(|w| *w == widths[0]), "{boxed}");
    }

    #[test]
    fn framed_without_lines_is_an_empty_box() {
        assert_eq!(framed(&[]), "┌──┐\n└──┘");
    }

    #[test]
    fn login_instructions_fit_an_80_column_terminal() {
        let boxed = login_instructions();
        let widest = boxed.lines().map(|row| row.chars().count()).max();
        assert!(widest.is_some_and(|w| w <= 80), "{boxed}");
    }
}
