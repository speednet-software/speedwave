use std::io::{BufRead, IsTerminal};

use speedwave_runtime::api::build::user_facing_engine_error;
use speedwave_runtime::api::config::IntegrationConfig;
use speedwave_runtime::api::consts;
use speedwave_runtime::api::http_client::build_hardened_client;
use speedwave_runtime::api::oauth_login::{
    disable_disconnected_service, disconnect_plugin, disconnect_service, BusyPort, DeviceCode,
    GithubLogin, LoginEnd, LoginProgress, LoginRun, PluginLogin, SharepointLogin, SlackLogin,
};
use speedwave_runtime::api::oauth_refresh::service_display_name;
use speedwave_runtime::api::plugin;
use speedwave_runtime::api::runtime::LockedRuntime;
use speedwave_runtime::api::settings::{self, ProjectSettings};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::pending::print_pending;
use super::plugin::find_entry;
use super::restage::stage_secrets;

pub(super) struct SharepointApp<'a> {
    pub(super) client_id: Option<&'a str>,
    pub(super) tenant_id: Option<&'a str>,
}

#[derive(Debug, PartialEq)]
enum Target {
    Slack,
    Sharepoint,
    Github,
    Plugin(String),
}

impl Target {
    fn resolve(service: &str, installed: &[plugin::PluginListEntry]) -> anyhow::Result<Self> {
        match service {
            "slack" => Ok(Target::Slack),
            "sharepoint" => Ok(Target::Sharepoint),
            "github" => Ok(Target::Github),
            other => find_entry(installed, other).map(|entry| Target::Plugin(entry.slug.clone())),
        }
    }

    fn key(&self) -> &str {
        match self {
            Target::Slack => "slack",
            Target::Sharepoint => "sharepoint",
            Target::Github => "github",
            Target::Plugin(slug) => slug,
        }
    }

    fn name(&self) -> String {
        service_display_name(self.key())
    }
}

pub(super) fn login(
    project: &str,
    service: &str,
    sharepoint: &SharepointApp,
    runtime: Option<&LockedRuntime>,
) -> anyhow::Result<()> {
    let target = Target::resolve(service, &plugin::list_for_ui())?;
    let end = block_on(sign_in(project, &target, sharepoint))??;
    finish_login(project, &target, end, runtime)
}

pub(super) fn logout(
    project: &str,
    service: &str,
    runtime: Option<&LockedRuntime>,
) -> anyhow::Result<()> {
    let target = Target::resolve(service, &plugin::list_for_ui())?;
    disconnect(project, &target)?;
    stage_secrets(project, runtime).map_err(|error| restage_failure("removed", &error))?;
    out!("Signed out of {}.", target.name());
    print_pending(project);
    Ok(())
}

fn block_on<T>(future: impl std::future::Future<Output = T>) -> anyhow::Result<T> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    Ok(runtime.block_on(future))
}

async fn sign_in(
    project: &str,
    target: &Target,
    sharepoint: &SharepointApp<'_>,
) -> anyhow::Result<LoginEnd> {
    let client = || {
        build_hardened_client(
            &format!("Speedwave-CLI/{}", env!("SPEEDWAVE_VERSION")),
            None,
        )
        .map_err(anyhow::Error::msg)
    };
    let cancel = CancellationToken::new();
    let end = match target {
        Target::Slack => {
            let login = SlackLogin::begin(client()?, project, None, busy_port_policy())
                .await
                .map_err(anyhow::Error::msg)?;
            warn_busy_port(login.busy_port());
            login.complete(browser_run(&cancel)).await
        }
        Target::Plugin(slug) => {
            let login = PluginLogin::begin(client()?, project, slug, busy_port_policy())
                .await
                .map_err(anyhow::Error::msg)?;
            warn_busy_port(login.busy_port());
            login.complete(browser_run(&cancel)).await
        }
        Target::Sharepoint => {
            let (client_id, tenant_id) = sharepoint_ids(project, sharepoint)?;
            let login = SharepointLogin::begin(client()?, project, &client_id, &tenant_id)
                .await
                .map_err(anyhow::Error::msg)?;
            out!(
                "{}",
                device_code_instructions("Microsoft", login.device_code())
            );
            login.complete(&cancel).await
        }
        Target::Github => {
            let login = GithubLogin::begin(client()?, project)
                .await
                .map_err(anyhow::Error::msg)?;
            out!(
                "{}",
                device_code_instructions("GitHub", login.device_code())
            );
            login.complete(&cancel).await
        }
    };
    Ok(end)
}

fn browser_run(cancel: &CancellationToken) -> LoginRun<'_> {
    LoginRun {
        cancel,
        paste: paste_receiver(),
        progress: &print_progress,
    }
}

fn busy_port_policy() -> BusyPort {
    if std::io::stdin().is_terminal() {
        BusyPort::PasteOnly
    } else {
        BusyPort::Fail
    }
}

fn paste_receiver() -> Option<mpsc::Receiver<String>> {
    let stdin = std::io::stdin();
    if !stdin.is_terminal() {
        return None;
    }
    let (sender, receiver) = mpsc::channel(4);
    std::thread::spawn(move || {
        for line in stdin.lock().lines().map_while(Result::ok) {
            if !line.trim().is_empty() && sender.blocking_send(line).is_err() {
                break;
            }
        }
    });
    Some(receiver)
}

fn warn_busy_port(busy: Option<u16>) {
    if let Some(port) = busy {
        err!("{}", busy_port_notice(port));
    }
}

fn busy_port_notice(port: u16) -> String {
    format!(
        "Port {port} is already in use, so the browser cannot return to Speedwave by itself. \
         Finish the sign-in in the browser, then paste the address the browser ends on and press Enter. \
         To use the automatic return, close the program that uses port {port} and run the command again."
    )
}

fn print_progress(progress: LoginProgress) {
    match progress {
        LoginProgress::AwaitingRedirect {
            authorize_url,
            redirect_uri,
        } => {
            out!("Open this address in a browser to sign in:");
            out!("{authorize_url}");
            if let Err(error) = open::that(&authorize_url) {
                err!("The browser could not be opened automatically ({error}).");
            }
            out!(
                "Waiting for the browser to return to {redirect_uri}. If the browser is on another computer, \
                 paste the address it ends on here and press Enter."
            );
        }
        LoginProgress::Exchanging => out!("Completing the sign-in."),
        LoginProgress::PastedAddressRejected(reason) => err!("{reason}"),
    }
}

fn device_code_instructions(provider: &str, code: &DeviceCode) -> String {
    format!(
        "Open {} and enter the code {} to sign in to {provider}. The code expires in {} minutes.",
        code.verification_uri,
        code.user_code,
        code.expires_in.div_ceil(60)
    )
}

fn sharepoint_ids(project: &str, given: &SharepointApp<'_>) -> anyhow::Result<(String, String)> {
    let stored = std::fs::read_to_string(plugin::oauth_state_file_in(
        consts::data_dir(),
        project,
        "sharepoint",
    ))
    .ok()
    .map(|raw| ids_from_state(&raw));
    pick_sharepoint_ids(given, stored.unwrap_or_default())
}

fn ids_from_state(raw: &str) -> (Option<String>, Option<String>) {
    let state: serde_json::Value = serde_json::from_str(raw).unwrap_or_default();
    let field = |key: &str| {
        state["providerData"][key]
            .as_str()
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    (field("clientId"), field("tenantId"))
}

fn pick_sharepoint_ids(
    given: &SharepointApp<'_>,
    stored: (Option<String>, Option<String>),
) -> anyhow::Result<(String, String)> {
    let client_id = given.client_id.map(str::to_string).or(stored.0);
    let tenant_id = given.tenant_id.map(str::to_string).or(stored.1);
    match (client_id, tenant_id) {
        (Some(client_id), Some(tenant_id)) => Ok((client_id, tenant_id)),
        _ => Err(anyhow::anyhow!(
            "SharePoint needs the application (client) id and the tenant id of its Microsoft app. \
             Pass --client-id <UUID> and --tenant-id <TENANT>; they are remembered for the next sign-in."
        )),
    }
}

fn finish_login(
    project: &str,
    target: &Target,
    end: LoginEnd,
    runtime: Option<&LockedRuntime>,
) -> anyhow::Result<()> {
    match end {
        LoginEnd::Done { warning } => {
            if let Some(warning) = warning {
                err!("{warning}");
            }
            enable_after_login(project, target)?;
            stage_secrets(project, runtime).map_err(|error| restage_failure("saved", &error))?;
            out!("Signed in to {}.", target.name());
            print_pending(project);
            Ok(())
        }
        LoginEnd::Cancelled => Err(anyhow::anyhow!("The sign-in was cancelled.")),
        LoginEnd::Expired(message) | LoginEnd::Failed(message) => Err(anyhow::anyhow!(message)),
    }
}

fn enable_after_login(project: &str, target: &Target) -> anyhow::Result<()> {
    if !matches!(target, Target::Plugin(_)) {
        settings::update(project, |stored| mark_enabled(stored, target.key()))?;
    }
    Ok(())
}

fn mark_enabled(stored: &mut ProjectSettings, key: &str) {
    stored
        .integrations
        .get_or_insert_with(Default::default)
        .set_service(
            key,
            IntegrationConfig {
                enabled: Some(true),
                ..Default::default()
            },
        );
}

fn disconnect(project: &str, target: &Target) -> anyhow::Result<()> {
    match target {
        Target::Plugin(slug) => {
            let service_id = disconnect_plugin(project, slug).map_err(anyhow::Error::msg)?;
            plugin::set_plugin_enabled(project, &service_id, false)?;
        }
        builtin => {
            disconnect_service(project, builtin.key()).map_err(anyhow::Error::msg)?;
            disable_disconnected_service(project, builtin.key())?;
        }
    }
    Ok(())
}

fn restage_failure(change: &str, error: &anyhow::Error) -> anyhow::Error {
    anyhow::anyhow!(
        "The sign-in is {change} on this computer, but the running containers could not be updated ({}). Restart the project to apply it.",
        user_facing_engine_error(error)
    )
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test fixtures assert on setup that must not silently fail"
)]
mod tests {
    use super::*;

    fn app<'a>(client_id: Option<&'a str>, tenant_id: Option<&'a str>) -> SharepointApp<'a> {
        SharepointApp {
            client_id,
            tenant_id,
        }
    }

    #[test]
    fn the_built_in_services_resolve_without_a_plugin_lookup() {
        assert_eq!(Target::resolve("slack", &[]).unwrap(), Target::Slack);
        assert_eq!(
            Target::resolve("sharepoint", &[]).unwrap(),
            Target::Sharepoint
        );
        assert_eq!(Target::resolve("github", &[]).unwrap(), Target::Github);
    }

    #[test]
    fn an_unknown_service_points_at_the_plugin_list() {
        let error = Target::resolve("no-such-service", &[]).unwrap_err();
        assert!(
            error.to_string().contains("speedwave plugin list"),
            "{error}"
        );
    }

    #[test]
    fn the_busy_port_notice_names_the_port_and_the_paste() {
        let notice = busy_port_notice(41739);
        assert!(notice.contains("Port 41739 is already in use"), "{notice}");
        assert!(notice.contains("paste the address"), "{notice}");
    }

    #[test]
    fn the_device_code_instructions_carry_the_code_the_address_and_the_minutes() {
        let text = device_code_instructions(
            "GitHub",
            &DeviceCode {
                user_code: "ABCD-1234".to_string(),
                verification_uri: "https://github.com/login/device".to_string(),
                expires_in: 899,
            },
        );
        assert_eq!(
            text,
            "Open https://github.com/login/device and enter the code ABCD-1234 to sign in to GitHub. The code expires in 15 minutes."
        );
    }

    #[test]
    fn the_stored_sharepoint_ids_come_from_the_provider_data() {
        let raw = r#"{"provider":"microsoft","providerData":{"clientId":"cid","tenantId":"tid"}}"#;
        assert_eq!(
            ids_from_state(raw),
            (Some("cid".to_string()), Some("tid".to_string()))
        );
        assert_eq!(ids_from_state("not json"), (None, None));
        assert_eq!(
            ids_from_state(r#"{"providerData":{"clientId":""}}"#),
            (None, None)
        );
    }

    #[test]
    fn the_flags_win_over_the_stored_sharepoint_ids() {
        let stored = (Some("old-c".to_string()), Some("old-t".to_string()));
        assert_eq!(
            pick_sharepoint_ids(&app(Some("c"), None), stored.clone()).unwrap(),
            ("c".to_string(), "old-t".to_string())
        );
        assert_eq!(
            pick_sharepoint_ids(&app(None, None), stored).unwrap(),
            ("old-c".to_string(), "old-t".to_string())
        );
    }

    #[test]
    fn missing_sharepoint_ids_name_the_flags() {
        let error = pick_sharepoint_ids(&app(Some("c"), None), (None, None)).unwrap_err();
        let message = error.to_string();
        assert!(message.contains("--client-id"), "{message}");
        assert!(message.contains("--tenant-id"), "{message}");
    }

    #[test]
    fn a_login_that_did_not_finish_is_an_error_with_its_reason() {
        let cancelled = finish_login("p", &Target::Slack, LoginEnd::Cancelled, None).unwrap_err();
        assert_eq!(cancelled.to_string(), "The sign-in was cancelled.");
        for end in [
            LoginEnd::Failed("refused".to_string()),
            LoginEnd::Expired("refused".to_string()),
        ] {
            let error = finish_login("p", &Target::Github, end, None).unwrap_err();
            assert_eq!(error.to_string(), "refused");
        }
    }

    #[test]
    fn enabling_after_a_login_turns_the_service_on_and_keeps_the_rest() {
        for key in ["slack", "sharepoint", "github"] {
            let mut stored = ProjectSettings::default();
            mark_enabled(&mut stored, key);
            let json = serde_json::to_value(&stored).unwrap();
            assert_eq!(json["integrations"][key]["enabled"], true, "{key}");
        }
    }

    #[test]
    fn a_failed_restage_says_the_change_is_kept() {
        let message = restage_failure("saved", &anyhow::anyhow!("engine down")).to_string();
        assert!(
            message.starts_with("The sign-in is saved on this computer"),
            "{message}"
        );
        assert!(message.contains("Restart the project"), "{message}");
    }
}
