mod apply;
mod check;
mod compose_inputs;
mod init;
mod integration;
mod login;
mod logout;
mod pending;
mod pii_ner;
mod plugin;
mod restage;
mod secret;
mod selection;
mod session;
mod settings;
mod update;

use crate::cli_action::CliAction;
use crate::project_command::Prepared;

pub(crate) fn run(action: &CliAction, mut prepared: Prepared) -> anyhow::Result<()> {
    match action {
        CliAction::Run {
            resume,
            harness,
            model,
            ..
        } => session::run(
            prepared.take_project()?,
            prepared.take_runtime()?,
            &session::Request {
                resume: resume.as_deref(),
                harness: harness.as_deref(),
                model: model.as_deref(),
            },
        ),
        CliAction::DefaultShow(_) => selection::show(&prepared.take_project()?.name),
        CliAction::DefaultList(_) => selection::list(&prepared.take_project()?.name),
        CliAction::DefaultSet { harness, model, .. } => {
            selection::set(&prepared.take_project()?.name, harness, model)
        }
        CliAction::Login(_) => login::run(prepared.take_project()?, prepared.take_runtime()?),
        CliAction::Update(_) => update::run(prepared.take_project()?, prepared.take_runtime()?),
        CliAction::Check => check::run(prepared.take_project()?, prepared.take_runtime()?),
        CliAction::Logout(_) => logout::run(&prepared.take_project()?),
        CliAction::Init(custom_name) => init::run(custom_name.as_deref()),
        CliAction::PluginInstall(path) => {
            plugin::install(path, prepared.take_runtime_if_running().as_ref())
        }
        CliAction::PluginList => {
            plugin::list();
            Ok(())
        }
        CliAction::PluginRemove(slug) => {
            plugin::remove(slug, prepared.take_runtime_if_running().as_ref())
        }
        CliAction::PluginEnable { service_id, .. } => {
            plugin::enable(service_id, &prepared.take_project()?.name)
        }
        CliAction::PluginDisable { service_id, .. } => {
            plugin::disable(service_id, &prepared.take_project()?.name)
        }
        CliAction::PluginCredentialSet {
            project,
            slug,
            field,
        } => plugin::credential_set(
            project,
            slug,
            field,
            prepared.take_runtime_if_running().as_ref(),
        ),
        CliAction::SettingsGet { scope, path, json } => {
            settings::get(scope, path.as_deref(), *json)
        }
        CliAction::SettingsSet { scope, path, value } => settings::set(scope, path, value),
        CliAction::SettingsUnset { scope, path } => settings::unset(scope, path),
        CliAction::SettingsSchema(kind) => settings::schema(*kind),
        CliAction::SecretSet {
            project,
            service,
            field,
        } => secret::set(
            project,
            service,
            field,
            prepared.take_runtime_if_running().as_ref(),
        ),
        CliAction::SecretDelete {
            project,
            service,
            field,
        } => secret::delete(
            project,
            service,
            field,
            prepared.take_runtime_if_running().as_ref(),
        ),
        CliAction::IntegrationLogin {
            service,
            client_id,
            tenant_id,
            ..
        } => integration::login(
            &prepared.take_project()?.name,
            service,
            &integration::SharepointApp {
                client_id: client_id.as_deref(),
                tenant_id: tenant_id.as_deref(),
            },
            prepared.take_runtime_if_running().as_ref(),
        ),
        CliAction::IntegrationLogout { service, .. } => integration::logout(
            &prepared.take_project()?.name,
            service,
            prepared.take_runtime_if_running().as_ref(),
        ),
        CliAction::Apply {
            project,
            dry_run,
            yes,
            json,
        } => apply::run(
            project,
            prepared.take_runtime_if_running(),
            &apply::ApplyOptions {
                dry_run: *dry_run,
                yes: *yes,
                json: *json,
            },
        ),
        CliAction::SelfUpdate => Ok(()),
    }
}
