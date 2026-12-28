use std::io::IsTerminal;

use speedwave_runtime::api::consts;
use speedwave_secret_store::{SecretName, SecretStore};

use super::pending::print_pending;
use crate::secret_input;

pub(super) fn set(project: &str, service: &str, field: &str) -> anyhow::Result<()> {
    let name = SecretName::integration(project, service, field)?;
    let value = read_value()?;
    SecretStore::open(consts::data_dir())?.write(&name, &value)?;
    out!("Secret saved.");
    print_pending(project);
    Ok(())
}

pub(super) fn delete(project: &str, service: &str, field: &str) -> anyhow::Result<()> {
    let name = SecretName::integration(project, service, field)?;
    SecretStore::open(consts::data_dir())?.delete(&name)?;
    out!("Secret deleted.");
    print_pending(project);
    Ok(())
}

fn read_value() -> anyhow::Result<String> {
    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        rpassword::prompt_password("Secret value: ")
            .map_err(Into::into)
            .and_then(secret_input::non_empty)
    } else {
        secret_input::read_value(stdin.lock())
    }
}
