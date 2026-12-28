use std::io::IsTerminal;

use speedwave_runtime::api::build::user_facing_engine_error;
use speedwave_runtime::api::consts;
use speedwave_runtime::api::runtime::{project_stack_runs, LockedRuntime};
use speedwave_secret_store::{SecretName, SecretStore};

use super::pending::print_pending;
use crate::stdin_input;

pub(super) fn set(
    project: &str,
    service: &str,
    field: &str,
    runtime: Option<&LockedRuntime>,
) -> anyhow::Result<()> {
    let name = SecretName::integration(project, service, field)?;
    let value = read_value()?;
    SecretStore::open(consts::data_dir())?.write(&name, &value)?;
    restage(project, runtime, "saved")?;
    out!("Secret saved.");
    print_pending(project);
    Ok(())
}

pub(super) fn delete(
    project: &str,
    service: &str,
    field: &str,
    runtime: Option<&LockedRuntime>,
) -> anyhow::Result<()> {
    let name = SecretName::integration(project, service, field)?;
    let store = SecretStore::open(consts::data_dir())?;
    if store.exists(&name) {
        store.delete(&name)?;
        restage(project, runtime, "deleted")?;
        out!("Secret deleted.");
        print_pending(project);
    } else {
        out!("No such secret.");
    }
    Ok(())
}

fn read_value() -> anyhow::Result<String> {
    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        rpassword::prompt_password("Secret value: ")
            .map_err(Into::into)
            .and_then(stdin_input::non_empty)
    } else {
        stdin_input::read_secret(stdin.lock())
    }
}

fn restage(project: &str, runtime: Option<&LockedRuntime>, change: &str) -> anyhow::Result<()> {
    match runtime.filter(|runtime| project_stack_runs(runtime, project)) {
        Some(runtime) => runtime
            .stage_project_secrets(project)
            .map_err(|error| restage_failure(change, &error)),
        None => Ok(()),
    }
}

fn restage_failure(change: &str, error: &anyhow::Error) -> anyhow::Error {
    anyhow::anyhow!(
        "The secret is {change} on this computer, but the running containers could not be updated ({}). Restart the project to apply it.",
        user_facing_engine_error(error)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exit_code::exit_code;

    #[test]
    fn a_failed_restage_says_the_change_is_kept_and_exits_with_1() {
        for change in ["saved", "deleted"] {
            let error = restage_failure(change, &anyhow::anyhow!("engine down"));
            let message = error.to_string();
            assert!(
                message.starts_with(&format!("The secret is {change} on this computer")),
                "{message}"
            );
            assert!(message.contains("Restart the project"), "{message}");
            assert_eq!(exit_code(&error), 1);
        }
    }

    #[test]
    fn without_a_runtime_there_is_nothing_to_restage() {
        assert!(restage("demo", None, "saved").is_ok());
    }
}
