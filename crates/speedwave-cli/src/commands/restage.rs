use speedwave_runtime::api::build::user_facing_engine_error;
use speedwave_runtime::api::runtime::{project_stack_runs, LockedRuntime};

pub(super) fn stage_secrets(project: &str, runtime: Option<&LockedRuntime>) -> anyhow::Result<()> {
    match runtime.filter(|runtime| project_stack_runs(runtime, project)) {
        Some(runtime) => runtime.stage_project_secrets(project),
        None => Ok(()),
    }
}

pub(super) fn restage_failure(subject: &str, change: &str, error: &anyhow::Error) -> anyhow::Error {
    anyhow::anyhow!(
        "The {subject} is {change} on this computer, but the running containers could not be updated ({}). Restart the project to apply it.",
        user_facing_engine_error(error)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_restage_names_the_subject_and_says_the_change_is_kept() {
        for (subject, change) in [("secret", "saved"), ("sign-in", "removed")] {
            let message =
                restage_failure(subject, change, &anyhow::anyhow!("engine down")).to_string();
            assert!(
                message.starts_with(&format!("The {subject} is {change} on this computer")),
                "{message}"
            );
            assert!(message.contains("Restart the project"), "{message}");
        }
    }
}
