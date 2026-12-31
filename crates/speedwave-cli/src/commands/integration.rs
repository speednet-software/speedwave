use std::io::{BufRead, IsTerminal};

use speedwave_runtime::api::config::IntegrationConfig;
use speedwave_runtime::api::http_client::build_hardened_client;
use speedwave_runtime::api::oauth_login::{
    disable_disconnected_service, disconnect_plugin, disconnect_service, stored_app_ids, BusyPort,
    DeviceCode, GithubLogin, LoginEnd, LoginProgress, LoginRun, PluginLogin, SharepointLogin,
    SlackLogin,
};
use speedwave_runtime::api::oauth_refresh::service_display_name;
use speedwave_runtime::api::plugin;
use speedwave_runtime::api::runtime::LockedRuntime;
use speedwave_runtime::api::settings::{self, ProjectSettings};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::pending::print_pending;
use super::plugin::find_entry;
use super::restage::{restage_failure, stage_secrets};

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
    reject_sharepoint_flags(&target, sharepoint)?;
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
    stage_secrets(project, runtime)
        .map_err(|error| restage_failure("sign-in", "removed", &error))?;
    out!("Signed out of {}.", target.name());
    print_pending(project);
    Ok(())
}

fn reject_sharepoint_flags(target: &Target, app: &SharepointApp<'_>) -> anyhow::Result<()> {
    if *target != Target::Sharepoint && (app.client_id.is_some() || app.tenant_id.is_some()) {
        Err(anyhow::anyhow!(
            "--client-id and --tenant-id are for sharepoint only"
        ))
    } else {
        Ok(())
    }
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
            let login = SlackLogin::prepare(project, None)
                .map_err(anyhow::Error::msg)?
                .begin(client()?, busy_port_policy())
                .await
                .map_err(anyhow::Error::msg)?;
            let busy = login.busy_port();
            warn_busy_port(busy);
            let paste = paste_receiver();
            let hints = RedirectHints {
                browser_can_return: busy.is_none(),
                can_paste: paste.is_some(),
            };
            let progress = move |progress| print_progress(progress, &hints);
            login.complete(browser_run(&cancel, paste, &progress)).await
        }
        Target::Plugin(slug) => {
            let login = PluginLogin::prepare(project, slug)
                .map_err(anyhow::Error::msg)?
                .begin(client()?)
                .await
                .map_err(anyhow::Error::msg)?;
            let paste = paste_receiver();
            let hints = RedirectHints {
                browser_can_return: true,
                can_paste: paste.is_some(),
            };
            let progress = move |progress| print_progress(progress, &hints);
            login.complete(browser_run(&cancel, paste, &progress)).await
        }
        Target::Sharepoint => {
            let (client_id, tenant_id) = pick_sharepoint_ids(sharepoint, stored_app_ids(project))?;
            let login = SharepointLogin::prepare(project, &client_id, &tenant_id)
                .map_err(anyhow::Error::msg)?
                .begin(client()?)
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

fn busy_port_policy() -> BusyPort {
    if std::io::stdin().is_terminal() {
        BusyPort::PasteOnly
    } else {
        BusyPort::Fail
    }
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

fn browser_run<'a>(
    cancel: &'a CancellationToken,
    paste: Option<mpsc::Receiver<String>>,
    progress: &'a (dyn Fn(LoginProgress) + Send + Sync),
) -> LoginRun<'a> {
    LoginRun {
        cancel,
        paste,
        progress,
    }
}

pub(super) fn paste_receiver() -> Option<mpsc::Receiver<String>> {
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

struct RedirectHints {
    browser_can_return: bool,
    can_paste: bool,
}

fn print_progress(progress: LoginProgress, hints: &RedirectHints) {
    match progress {
        LoginProgress::AwaitingRedirect {
            authorize_url,
            redirect_uri,
        } => {
            out!("Open this address in a browser to sign in:");
            out_raw!("{authorize_url}");
            if let Err(error) = open::that_detached(&authorize_url) {
                err!("The browser could not be opened automatically ({error}).");
            }
            if let Some(line) = redirect_hint(&redirect_uri, hints) {
                out!("{line}");
            }
        }
        LoginProgress::Exchanging => out!("Completing the sign-in."),
        LoginProgress::PastedAddressRejected(reason) => err!("{reason}"),
    }
}

fn redirect_hint(redirect_uri: &str, hints: &RedirectHints) -> Option<String> {
    match (hints.browser_can_return, hints.can_paste) {
        (true, true) => Some(format!(
            "Waiting for the browser to return to {redirect_uri}. If the browser is on another computer, paste the address it ends on here and press Enter."
        )),
        (true, false) => Some(format!(
            "Waiting for the browser to return to {redirect_uri}."
        )),
        (false, _) => None,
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
            stage_secrets(project, runtime)
                .map_err(|error| restage_failure("sign-in", "saved", &error))?;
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
    fn the_paste_hint_is_printed_only_when_pasting_is_possible() {
        let hint = |browser_can_return, can_paste| {
            redirect_hint(
                "http://localhost:41739/callback",
                &RedirectHints {
                    browser_can_return,
                    can_paste,
                },
            )
        };
        assert!(hint(true, true).unwrap().contains("paste the address"));
        let without_paste = hint(true, false).unwrap();
        assert!(!without_paste.contains("paste"), "{without_paste}");
        assert!(without_paste.contains("localhost:41739"));
        assert_eq!(hint(false, true), None);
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
    fn the_sharepoint_flags_are_refused_for_other_services() {
        let flags = app(Some("c"), None);
        for target in [
            Target::Slack,
            Target::Github,
            Target::Plugin("plug".to_string()),
        ] {
            let error = reject_sharepoint_flags(&target, &flags).unwrap_err();
            assert!(error.to_string().contains("sharepoint only"), "{error}");
        }
        assert!(reject_sharepoint_flags(&Target::Sharepoint, &flags).is_ok());
        assert!(reject_sharepoint_flags(&Target::Slack, &app(None, None)).is_ok());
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
    fn enabling_a_built_in_service_marks_it_enabled() {
        for key in ["slack", "sharepoint", "github"] {
            let mut stored = ProjectSettings::default();
            mark_enabled(&mut stored, key);
            let json = serde_json::to_value(&stored).unwrap();
            assert_eq!(json["integrations"][key]["enabled"], true, "{key}");
        }
    }
}
