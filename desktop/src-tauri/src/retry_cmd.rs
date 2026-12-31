//! Tauri command — retry the last assistant turn via Claude Code's native
//! `--resume-session-at` flag (ADR-046).

use serde::{Deserialize, Serialize};

use tauri::AppHandle;

use crate::chat_registry::{self, SharedChatSessions, TabEntry};

use speedwave_runtime::api::harness_session::{
    check_start, validate_message_id, validate_session_id,
};
use speedwave_runtime::api::llm_selection::ConversationPair;

/// Errors surfaced to the frontend from `retry_last_turn`, serialised as a
/// tagged enum (`{ "kind": "NoAssistantTurn" }` etc.) for kind-only matching.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(tag = "kind", content = "message")]
pub enum RetryError {
    /// The conversation has no assistant turn yet — retry is meaningless.
    NoAssistantTurn,
    /// The given session id is not known or malformed.
    SessionNotFound,
    /// Spawning Claude Code with `--resume-session-at` failed.
    ResumeFailed(String),
}

impl std::fmt::Display for RetryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoAssistantTurn => write!(f, "no assistant turn to retry"),
            Self::SessionNotFound => write!(f, "session id not found or invalid"),
            Self::ResumeFailed(msg) => write!(f, "failed to spawn resume: {msg}"),
        }
    }
}

impl std::error::Error for RetryError {}

pub(crate) trait SessionDriver {
    fn check(&mut self, model: Option<&str>) -> Result<(), String>;
    fn stop(&mut self) -> Result<(), String>;
    fn start_with_retry(
        &mut self,
        session_id: &str,
        user_uuid: &str,
        model: Option<&str>,
    ) -> Result<(), String>;
}

struct ChatSessionDriver<'a> {
    entry: TabEntry,
    tab_id: String,
    registry: SharedChatSessions,
    app_handle: &'a AppHandle,
    conversation: Option<ConversationPair>,
}

impl SessionDriver for ChatSessionDriver<'_> {
    fn check(&mut self, model: Option<&str>) -> Result<(), String> {
        let ran = self.entry.ran_on().map(|ran| ran.pair);
        let checked =
            check_start(&self.entry.project, ran.as_ref(), model).map_err(|e| e.to_string())?;
        self.conversation = checked.conversation().cloned();
        Ok(())
    }

    fn stop(&mut self) -> Result<(), String> {
        let mut old = {
            let mut guard = self
                .entry
                .session
                .lock()
                .map_err(|e| format!("session lock poisoned: {e}"))?;
            let fresh = self.entry.fresh_session(&self.tab_id, guard.ran_on());
            std::mem::replace(&mut *guard, fresh)
        };
        old.stop().map_err(|e| e.to_string())?;
        drop(old);
        Ok(())
    }

    fn start_with_retry(
        &mut self,
        session_id: &str,
        user_uuid: &str,
        model: Option<&str>,
    ) -> Result<(), String> {
        let mut session = self
            .entry
            .session
            .lock()
            .map_err(|e| format!("session lock poisoned: {e}"))?;
        let allow_log_truncate = !self
            .registry
            .other_entry_for_project(&self.entry.project, &self.tab_id);
        session
            .start_with_retry(
                self.app_handle.clone(),
                Some(session_id),
                Some(user_uuid),
                allow_log_truncate,
                model,
                self.conversation.clone(),
            )
            .map_err(|e| e.to_string())
    }
}

/// Tauri command — retry the last assistant turn in the given tab's session, rewinding
/// to the frontend-supplied `session_id`/`user_uuid` (ADR-046).
#[tauri::command]
pub async fn retry_last_turn(
    tab_id: String,
    session_id: String,
    user_uuid: String,
    model: Option<String>,
    app_handle: AppHandle,
    state: tauri::State<'_, SharedChatSessions>,
) -> Result<(), RetryError> {
    log::info!(
        "retry_last_turn: session_id_len={} user_uuid_len={}",
        session_id.len(),
        user_uuid.len()
    );
    let registry = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        let entry = tab_entry_for_retry(&registry, &tab_id)?;
        let serializer = entry.start_serialize.clone();
        let mut driver = ChatSessionDriver {
            entry,
            tab_id,
            registry,
            app_handle: &app_handle,
            conversation: None,
        };
        retry_last_turn_inner(
            &session_id,
            &user_uuid,
            model.as_deref(),
            &serializer,
            &mut driver,
        )
    })
    .await
    .map_err(|e| RetryError::ResumeFailed(format!("join error: {e}")))?
}

pub(crate) fn retry_last_turn_inner(
    session_id: &str,
    user_uuid: &str,
    model: Option<&str>,
    start_serialize: &std::sync::Mutex<()>,
    driver: &mut dyn SessionDriver,
) -> Result<(), RetryError> {
    if validate_session_id(session_id).is_err() {
        return Err(RetryError::SessionNotFound);
    }
    if validate_message_id(user_uuid).is_err() {
        return Err(RetryError::NoAssistantTurn);
    }

    let _serialize = start_serialize
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    driver.check(model).map_err(RetryError::ResumeFailed)?;
    driver.stop().map_err(RetryError::ResumeFailed)?;
    driver
        .start_with_retry(session_id, user_uuid, model)
        .map_err(RetryError::ResumeFailed)?;
    Ok(())
}

fn tab_entry_for_retry(
    registry: &SharedChatSessions,
    tab_id: &str,
) -> Result<TabEntry, RetryError> {
    if chat_registry::validate_tab_id(tab_id).is_err() {
        return Err(RetryError::SessionNotFound);
    }
    registry.entry(tab_id).ok_or(RetryError::SessionNotFound)
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test assertions may unwrap/expect freely"
)]
mod tests {
    use super::*;

    /// Canned driver that records calls for assertion.
    #[derive(Default)]
    struct MockDriver {
        stop_calls: u32,
        start_calls: Vec<(String, String, Option<String>)>,
        check_err: Option<String>,
        stop_err: Option<String>,
        start_err: Option<String>,
    }

    impl SessionDriver for MockDriver {
        fn check(&mut self, _model: Option<&str>) -> Result<(), String> {
            self.check_err.clone().map_or(Ok(()), Err)
        }

        fn stop(&mut self) -> Result<(), String> {
            self.stop_calls += 1;
            match &self.stop_err {
                Some(e) => Err(e.clone()),
                None => Ok(()),
            }
        }
        fn start_with_retry(
            &mut self,
            session_id: &str,
            user_uuid: &str,
            model: Option<&str>,
        ) -> Result<(), String> {
            self.start_calls.push((
                session_id.to_string(),
                user_uuid.to_string(),
                model.map(str::to_string),
            ));
            match &self.start_err {
                Some(e) => Err(e.clone()),
                None => Ok(()),
            }
        }
    }

    const VALID_SESSION: &str = "550e8400-e29b-41d4-a716-446655440000";
    const VALID_UUID: &str = "msg_01ABCdef";

    #[test]
    fn retry_happy_path_stops_then_starts_with_retry() {
        let mut drv = MockDriver::default();
        let r = retry_last_turn_inner(
            VALID_SESSION,
            VALID_UUID,
            None,
            &std::sync::Mutex::new(()),
            &mut drv,
        );
        assert!(r.is_ok(), "expected Ok, got {r:?}");
        assert_eq!(drv.stop_calls, 1);
        assert_eq!(
            drv.start_calls,
            vec![(VALID_SESSION.to_string(), VALID_UUID.to_string(), None)]
        );
    }

    #[test]
    fn a_retry_the_pair_of_the_conversation_does_not_allow_keeps_the_running_session() {
        let mut drv = MockDriver {
            check_err: Some("the pair cannot start".to_string()),
            ..Default::default()
        };

        let refused = retry_last_turn_inner(
            VALID_SESSION,
            VALID_UUID,
            None,
            &std::sync::Mutex::new(()),
            &mut drv,
        );

        assert_eq!(
            refused,
            Err(RetryError::ResumeFailed("the pair cannot start".into()))
        );
        assert_eq!(drv.stop_calls, 0);
        assert!(drv.start_calls.is_empty());
    }

    #[test]
    fn retry_threads_the_tab_model_override_into_the_respawn() {
        let mut drv = MockDriver::default();
        let r = retry_last_turn_inner(
            VALID_SESSION,
            VALID_UUID,
            Some("claude-opus-4-8"),
            &std::sync::Mutex::new(()),
            &mut drv,
        );
        assert!(r.is_ok());
        assert_eq!(
            drv.start_calls,
            vec![(
                VALID_SESSION.to_string(),
                VALID_UUID.to_string(),
                Some("claude-opus-4-8".to_string()),
            )]
        );
    }

    #[test]
    fn retry_with_invalid_session_returns_session_not_found() {
        let mut drv = MockDriver::default();
        let r = retry_last_turn_inner(
            "not-a-uuid",
            VALID_UUID,
            None,
            &std::sync::Mutex::new(()),
            &mut drv,
        );
        assert_eq!(r, Err(RetryError::SessionNotFound));
        assert_eq!(
            drv.stop_calls, 0,
            "stop must not be called on invalid input"
        );
        assert!(drv.start_calls.is_empty());
    }

    #[test]
    fn retry_with_empty_session_returns_session_not_found() {
        let mut drv = MockDriver::default();
        let r = retry_last_turn_inner("", VALID_UUID, None, &std::sync::Mutex::new(()), &mut drv);
        assert_eq!(r, Err(RetryError::SessionNotFound));
        assert_eq!(drv.stop_calls, 0);
    }

    #[test]
    fn retry_with_empty_uuid_returns_no_assistant_turn() {
        let mut drv = MockDriver::default();
        let r = retry_last_turn_inner(
            VALID_SESSION,
            "",
            None,
            &std::sync::Mutex::new(()),
            &mut drv,
        );
        assert_eq!(r, Err(RetryError::NoAssistantTurn));
        assert_eq!(drv.stop_calls, 0);
    }

    #[test]
    fn retry_with_malformed_uuid_returns_no_assistant_turn() {
        let mut drv = MockDriver::default();
        let r = retry_last_turn_inner(
            VALID_SESSION,
            "foo; rm -rf /",
            None,
            &std::sync::Mutex::new(()),
            &mut drv,
        );
        assert_eq!(r, Err(RetryError::NoAssistantTurn));
        assert_eq!(drv.stop_calls, 0);
    }

    #[test]
    fn retry_stop_failure_returns_resume_failed_without_start() {
        let mut drv = MockDriver {
            stop_err: Some("stop boom".to_string()),
            ..Default::default()
        };
        let r = retry_last_turn_inner(
            VALID_SESSION,
            VALID_UUID,
            None,
            &std::sync::Mutex::new(()),
            &mut drv,
        );
        assert!(matches!(r, Err(RetryError::ResumeFailed(m)) if m.contains("stop boom")));
        assert_eq!(drv.stop_calls, 1);
        assert!(
            drv.start_calls.is_empty(),
            "start must not run after stop failure"
        );
    }

    #[test]
    fn retry_start_failure_propagates_resume_failed() {
        let mut drv = MockDriver {
            start_err: Some("nerdctl exec failed".to_string()),
            ..Default::default()
        };
        let r = retry_last_turn_inner(
            VALID_SESSION,
            VALID_UUID,
            None,
            &std::sync::Mutex::new(()),
            &mut drv,
        );
        assert!(matches!(r, Err(RetryError::ResumeFailed(m)) if m.contains("nerdctl exec failed")));
        assert_eq!(drv.stop_calls, 1);
        assert_eq!(drv.start_calls.len(), 1);
    }

    struct OrderedDriver {
        log: std::sync::Arc<std::sync::Mutex<Vec<&'static str>>>,
        stopped: Option<std::sync::mpsc::Sender<()>>,
    }

    impl SessionDriver for OrderedDriver {
        fn check(&mut self, _model: Option<&str>) -> Result<(), String> {
            Ok(())
        }

        fn stop(&mut self) -> Result<(), String> {
            self.log.lock().unwrap().push("retry stop");
            if let Some(stopped) = self.stopped.take() {
                stopped.send(()).unwrap();
            }
            Ok(())
        }
        fn start_with_retry(
            &mut self,
            _session_id: &str,
            _user_uuid: &str,
            _model: Option<&str>,
        ) -> Result<(), String> {
            std::thread::sleep(std::time::Duration::from_millis(50));
            self.log.lock().unwrap().push("retry start");
            Ok(())
        }
    }

    #[test]
    fn a_retry_waits_for_a_session_start_in_progress() {
        let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let serialize = std::sync::Arc::new(std::sync::Mutex::new(()));
        let start_in_progress = serialize.lock().unwrap();
        let mut drv = OrderedDriver {
            log: log.clone(),
            stopped: None,
        };
        let retry_serialize = serialize.clone();
        let retry = std::thread::spawn(move || {
            retry_last_turn_inner(VALID_SESSION, VALID_UUID, None, &retry_serialize, &mut drv)
        });

        std::thread::sleep(std::time::Duration::from_millis(100));
        log.lock().unwrap().push("other start done");
        drop(start_in_progress);

        assert_eq!(retry.join().unwrap(), Ok(()));
        assert_eq!(
            *log.lock().unwrap(),
            ["other start done", "retry stop", "retry start"]
        );
    }

    #[test]
    fn a_session_start_waits_until_a_retry_has_spawned_its_session() {
        let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let (stopped, retry_stopped) = std::sync::mpsc::channel();
        let serialize = std::sync::Arc::new(std::sync::Mutex::new(()));
        let mut drv = OrderedDriver {
            log: log.clone(),
            stopped: Some(stopped),
        };
        let retry_serialize = serialize.clone();
        let retry = std::thread::spawn(move || {
            retry_last_turn_inner(VALID_SESSION, VALID_UUID, None, &retry_serialize, &mut drv)
        });

        retry_stopped.recv().unwrap();
        let other_start = serialize.lock().unwrap();
        log.lock().unwrap().push("other start");
        drop(other_start);

        assert_eq!(retry.join().unwrap(), Ok(()));
        assert_eq!(
            *log.lock().unwrap(),
            ["retry stop", "retry start", "other start"]
        );
    }

    #[test]
    fn retry_error_serialises_as_tagged_kind() {
        let v = serde_json::to_value(RetryError::NoAssistantTurn).unwrap();
        assert_eq!(v["kind"], "NoAssistantTurn");
        let v = serde_json::to_value(RetryError::ResumeFailed("bad".into())).unwrap();
        assert_eq!(v["kind"], "ResumeFailed");
        assert_eq!(v["message"], "bad");
    }

    #[test]
    fn retry_error_round_trips() {
        let cases = [
            RetryError::NoAssistantTurn,
            RetryError::SessionNotFound,
            RetryError::ResumeFailed("boom".into()),
        ];
        for original in cases {
            let json = serde_json::to_string(&original).unwrap();
            let decoded: RetryError = serde_json::from_str(&json).unwrap();
            assert_eq!(decoded, original);
        }
    }

    #[test]
    fn retry_does_not_open_session_jsonl_in_mock_driver() {
        let mut drv = MockDriver::default();
        let r = retry_last_turn_inner(
            VALID_SESSION,
            VALID_UUID,
            None,
            &std::sync::Mutex::new(()),
            &mut drv,
        );
        assert!(r.is_ok());
        assert_eq!(drv.stop_calls, 1);
    }

    const TAB_A: &str = "550e8400-e29b-41d4-a716-446655440000";

    #[test]
    fn an_unknown_or_malformed_tab_is_session_not_found() {
        let reg: SharedChatSessions =
            std::sync::Arc::new(crate::chat_registry::ChatSessions::default());
        assert_eq!(
            tab_entry_for_retry(&reg, TAB_A).err(),
            Some(RetryError::SessionNotFound)
        );
        assert_eq!(
            tab_entry_for_retry(&reg, "not-a-uuid").err(),
            Some(RetryError::SessionNotFound)
        );
    }

    #[test]
    fn a_prepared_tab_resolves_to_its_entry() {
        let (reg, entry) = crate::chat_registry::test_support::registry_with("acme");
        let resolved = tab_entry_for_retry(&reg, TAB_A).unwrap();
        assert!(std::sync::Arc::ptr_eq(&resolved.session, &entry.session));
        assert_eq!(resolved.project, "acme");
    }

    #[test]
    fn the_retry_driver_gates_truncation_on_the_sibling_check() {
        let source = include_str!("retry_cmd.rs");
        let impl_block = source
            .split("impl SessionDriver for ChatSessionDriver<'_> {")
            .nth(1)
            .unwrap();
        let body = &impl_block[..impl_block
            .find("\nfn tab_entry_for_retry")
            .unwrap_or(impl_block.len())];
        let sibling_pos = body.find("other_entry_for_project").expect(
            "ChatSessionDriver::start_with_retry must compute allow_log_truncate via other_entry_for_project",
        );
        let call_pos = body
            .find(".start_with_retry(")
            .expect("ChatSessionDriver must call session.start_with_retry");
        assert!(
            sibling_pos < call_pos,
            "the sibling check must run before the session start call"
        );
        assert!(body.contains("allow_log_truncate"));
    }

    #[test]
    fn retry_holds_the_tab_serializer_for_the_whole_stop_and_start() {
        let source = include_str!("retry_cmd.rs");
        let command = source
            .split("pub async fn retry_last_turn(")
            .nth(1)
            .unwrap();
        let body = &command[..command.find("\nmod tests").unwrap_or(command.len())];
        let guard_pos = body.find("start_serialize").unwrap();
        let inner_pos = body.find("retry_last_turn_inner").unwrap();
        assert!(
            guard_pos < inner_pos,
            "the serializer must be held before the stop+start sequence runs"
        );
    }
}
