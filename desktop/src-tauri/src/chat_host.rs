use tauri::Manager;

use crate::reconcile::SharedIdeBridge;
use crate::{containers_cmd, ide_bridges, session_refresh, setup_wizard, MSG_NOT_AUTHENTICATED};

pub(crate) struct DesktopChatHost {
    app: tauri::AppHandle,
}

impl DesktopChatHost {
    pub(crate) fn new(app: tauri::AppHandle) -> Self {
        Self { app }
    }
}

impl speedwave_runtime::api::chat::ChatHost for DesktopChatHost {
    fn prepare_start(&self, project: &str) -> Result<(), String> {
        session_refresh::refresh_before_session(&self.app, project);
        ide_bridges::ensure_ide_bridge_running(
            &self.app.state::<SharedIdeBridge>(),
            &self.app,
            project,
        );

        containers_cmd::ensure_images_ready()?;

        log::info!("acquiring compose lock");
        let rt = speedwave_runtime::api::runtime::detect_runtime();
        rt.transaction(project, |_rt| -> anyhow::Result<()> {
            log::info!("compose lock acquired, checking auth");
            let authed = setup_wizard::check_claude_auth(project)?;
            if !authed {
                anyhow::bail!("{}", MSG_NOT_AUTHENTICATED);
            }
            Ok(())
        })
        .map_err(|e| e.to_string())
    }

    fn hold_awake(&self, reason: &'static str) -> Box<dyn Send> {
        Box::new(crate::keep_awake::hold(reason))
    }

    #[cfg(feature = "e2e")]
    fn spawn_args(&self, tab_id: &str, args: Vec<String>) -> Vec<String> {
        let args = crate::e2e_support::with_claude_debug(args);
        crate::e2e_support::record_spawn_args(tab_id, &args);
        args
    }

    #[cfg(feature = "e2e")]
    fn spawn_started(&self, tab_id: &str, awaits_initialize: bool) {
        crate::e2e_support::record_spawn_started(tab_id, awaits_initialize);
    }
}

#[cfg(test)]
pub(crate) fn test_service() -> std::sync::Arc<speedwave_runtime::api::chat::ChatService> {
    use speedwave_runtime::api::chat::{ChatHost, ChatService};
    use speedwave_runtime::api::session::QueuedMessageService;

    struct NoHost;

    impl ChatHost for NoHost {
        fn prepare_start(&self, _project: &str) -> Result<(), String> {
            Ok(())
        }

        fn hold_awake(&self, _reason: &'static str) -> Box<dyn Send> {
            Box::new(())
        }
    }

    ChatService::new(
        std::env::temp_dir(),
        std::sync::Arc::new(NoHost),
        QueuedMessageService::new(),
    )
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test assertions may unwrap/expect freely"
)]
mod tests {
    fn prepare_body() -> &'static str {
        let source = include_str!("chat_host.rs");
        let start = source
            .find("fn prepare_start(")
            .expect("prepare_start must exist");
        let end = source[start..]
            .find("\n    }\n")
            .expect("prepare_start must close");
        &source[start..start + end]
    }

    #[test]
    fn prepare_start_refreshes_before_the_session_and_waits_for_the_images() {
        let body = prepare_body();
        let refresh = body.find("refresh_before_session").unwrap();
        let images = body.find("ensure_images_ready").unwrap();
        let lock = body.find("rt.transaction(").unwrap();
        assert!(refresh < images && images < lock);
    }

    #[test]
    fn prepare_start_checks_the_sign_in_inside_the_compose_lock() {
        let body = prepare_body();
        let lock = body.find("rt.transaction(").unwrap();
        let auth = body.find("check_claude_auth").unwrap();
        assert!(
            lock < auth,
            "the sign-in check runs while the compose lock is held"
        );
    }

    #[test]
    fn the_sign_in_error_says_the_user_is_not_authenticated() {
        assert!(crate::MSG_NOT_AUTHENTICATED.contains("not authenticated"));
    }
}
