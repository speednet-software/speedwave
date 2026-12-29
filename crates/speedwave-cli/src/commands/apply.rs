use std::io::{BufRead, IsTerminal};

use serde_json::json;
use speedwave_runtime::api::runtime::LockedRuntime;
use speedwave_runtime::api::settings::{self, Applied, ApplyError, Plan};

use crate::exit_code::UsageError;
use crate::plan_render::{has_pending, render_applied, render_plan};

const PLAN_CHANGED: &str =
    "The plan changed before it was applied. Run `speedwave apply --dry-run` to see the new one.";

pub(super) struct ApplyOptions {
    pub(super) dry_run: bool,
    pub(super) yes: bool,
    pub(super) json: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum Step {
    Finish,
    Confirm,
    Proceed,
}

struct Facts {
    dry_run: bool,
    pending: bool,
    stack_running: bool,
    yes: bool,
    terminal: bool,
}

pub(super) fn run(
    project: &str,
    runtime: Option<LockedRuntime>,
    options: &ApplyOptions,
) -> anyhow::Result<()> {
    let plan = settings::plan(project)?;
    let facts = Facts {
        dry_run: options.dry_run,
        pending: has_pending(&plan),
        stack_running: plan.stack_running && runtime.is_some(),
        yes: options.yes,
        terminal: std::io::stdin().is_terminal(),
    };
    let step = next_step(&facts)?;
    show_plan(&plan, &step, options.json)?;
    let proceed = match step {
        Step::Finish => false,
        Step::Confirm => confirmed()?,
        Step::Proceed => true,
    };
    if proceed {
        apply_and_report(project, runtime.as_ref(), &plan, options.json)
    } else {
        Ok(())
    }
}

fn next_step(facts: &Facts) -> Result<Step, UsageError> {
    if facts.dry_run || !facts.pending || !facts.stack_running {
        Ok(Step::Finish)
    } else if facts.yes {
        Ok(Step::Proceed)
    } else if facts.terminal {
        Ok(Step::Confirm)
    } else {
        Err(UsageError::new(
            "speedwave apply asks for confirmation and stdin is not a terminal. Pass --yes to apply without asking, or run `speedwave apply --dry-run` to see the plan.",
        ))
    }
}

fn show_plan(plan: &Plan, step: &Step, json: bool) -> anyhow::Result<()> {
    match (json, step) {
        (true, Step::Finish) => out_raw!("{}", serde_json::to_string_pretty(plan)?),
        (true, Step::Confirm) => err!("{}", render_plan(plan)),
        (true, Step::Proceed) => {}
        (false, _) => out!("{}", render_plan(plan)),
    }
    Ok(())
}

fn confirmed() -> anyhow::Result<bool> {
    err!("Apply these changes? [y/N]");
    let mut answer = String::new();
    std::io::stdin().lock().read_line(&mut answer)?;
    let yes = is_yes(&answer);
    if !yes {
        err!("Cancelled.");
    }
    Ok(yes)
}

fn is_yes(answer: &str) -> bool {
    matches!(answer.trim().to_lowercase().as_str(), "y" | "yes")
}

fn apply_and_report(
    project: &str,
    runtime: Option<&LockedRuntime>,
    plan: &Plan,
    json: bool,
) -> anyhow::Result<()> {
    let runtime = runtime.ok_or_else(|| {
        anyhow::anyhow!("internal error: the command needs a runtime that was not prepared")
    })?;
    let applied = settings::apply(runtime, project, Some(plan.id.clone())).map_err(explain)?;
    let body = report(plan, &applied, json)?;
    if json {
        out_raw!("{body}");
    } else {
        out!("{body}");
    }
    Ok(())
}

fn explain(error: ApplyError) -> anyhow::Error {
    let plan_changed = matches!(
        error,
        ApplyError::PlanChanged | ApplyError::PlanChangedByBuild
    );
    let error = anyhow::Error::new(error);
    if plan_changed {
        error.context(PLAN_CHANGED)
    } else {
        error
    }
}

fn report(plan: &Plan, applied: &Applied, json: bool) -> anyhow::Result<String> {
    if json {
        Ok(serde_json::to_string_pretty(&json!({
            "plan": plan,
            "applied": applied.applied,
            "note": applied.note,
            "images_built": applied.images_built,
        }))?)
    } else {
        Ok(render_applied(
            &applied.applied,
            applied.note.as_deref(),
            applied.images_built,
        ))
    }
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test fixtures assert on setup that must not silently fail"
)]
mod tests {
    use super::*;
    use crate::exit_code::exit_code;

    fn facts() -> Facts {
        Facts {
            dry_run: false,
            pending: true,
            stack_running: true,
            yes: false,
            terminal: true,
        }
    }

    #[test]
    fn a_dry_run_stops_after_the_plan() {
        let dry = Facts {
            dry_run: true,
            yes: true,
            ..facts()
        };
        assert_eq!(next_step(&dry).unwrap(), Step::Finish);
    }

    #[test]
    fn nothing_pending_stops_after_the_plan() {
        let idle = Facts {
            pending: false,
            yes: true,
            ..facts()
        };
        assert_eq!(next_step(&idle).unwrap(), Step::Finish);
    }

    #[test]
    fn a_stack_that_is_not_running_is_left_alone() {
        let stopped = Facts {
            stack_running: false,
            yes: true,
            ..facts()
        };
        assert_eq!(next_step(&stopped).unwrap(), Step::Finish);
    }

    #[test]
    fn yes_applies_without_asking_with_or_without_a_terminal() {
        for terminal in [true, false] {
            let eager = Facts {
                yes: true,
                terminal,
                ..facts()
            };
            assert_eq!(next_step(&eager).unwrap(), Step::Proceed);
        }
    }

    #[test]
    fn a_terminal_without_yes_asks() {
        assert_eq!(next_step(&facts()).unwrap(), Step::Confirm);
    }

    #[test]
    fn no_terminal_without_yes_is_a_usage_error() {
        let piped = Facts {
            terminal: false,
            ..facts()
        };
        let error = anyhow::Error::new(next_step(&piped).unwrap_err());
        assert_eq!(exit_code(&error), 2);
        assert!(error.to_string().contains("--yes"), "{error}");
    }

    #[test]
    fn no_terminal_without_yes_is_fine_when_nothing_would_be_applied() {
        let piped_dry_run = Facts {
            terminal: false,
            dry_run: true,
            ..facts()
        };
        assert_eq!(next_step(&piped_dry_run).unwrap(), Step::Finish);
    }

    #[test]
    fn only_y_and_yes_confirm() {
        for answer in ["y", "Y", "yes", "YES", " y \n", "Yes\r\n"] {
            assert!(is_yes(answer), "{answer:?}");
        }
        for answer in ["", "\n", "n", "no", "yep", "ye", "sure"] {
            assert!(!is_yes(answer), "{answer:?}");
        }
    }

    #[test]
    fn a_changed_plan_exits_with_4_and_points_to_the_dry_run() {
        for error in [ApplyError::PlanChanged, ApplyError::PlanChangedByBuild] {
            let explained = explain(error);
            assert_eq!(exit_code(&explained), 4);
            let shown = format!("{explained:?}");
            assert!(shown.contains("speedwave apply --dry-run"), "{shown}");
        }
    }

    #[test]
    fn another_apply_error_keeps_its_text_and_exits_with_1() {
        let explained = explain(ApplyError::Prepare(anyhow::anyhow!("no bundle")));
        assert_eq!(exit_code(&explained), 1);
        assert_eq!(explained.to_string(), "no bundle");
    }
}
