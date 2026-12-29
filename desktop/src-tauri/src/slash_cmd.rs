use crate::chat_registry::SharedChatSessions;
use crate::types::check_project;
use serde::Serialize;
use speedwave_runtime::api::harness_session::SlashCommand;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub(crate) enum DiscoverySource {
    Init,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct SlashDiscovery {
    commands: Vec<SlashCommand>,
    source: DiscoverySource,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
}

impl SlashDiscovery {
    fn unavailable(reason: impl Into<String>) -> Self {
        Self {
            commands: Vec::new(),
            source: DiscoverySource::Unavailable,
            reason: Some(reason.into()),
        }
    }

    fn from_session(commands: Vec<SlashCommand>) -> Self {
        Self {
            commands,
            source: DiscoverySource::Init,
            reason: None,
        }
    }
}

#[tauri::command]
pub(crate) async fn list_slash_commands(
    project_id: String,
    state: tauri::State<'_, SharedChatSessions>,
) -> Result<SlashDiscovery, String> {
    check_project(&project_id)?;
    let registry = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || discover(&registry, &project_id))
        .await
        .map_err(|e| format!("slash discovery task failed: {e}"))
}

fn discover(registry: &SharedChatSessions, project: &str) -> SlashDiscovery {
    let Some(session_arc) = registry.any_for_project(project) else {
        return SlashDiscovery::unavailable("no chat session for this project");
    };
    let harness = match session_arc.try_lock() {
        Ok(session) => session.harness(),
        Err(_) => return SlashDiscovery::unavailable("chat session is busy"),
    };
    match harness.map(|session| session.list_commands()) {
        Ok(Ok(commands)) => SlashDiscovery::from_session(commands),
        Ok(Err(e)) => SlashDiscovery::unavailable(e.to_string()),
        Err(e) => SlashDiscovery::unavailable(e.to_string()),
    }
}

#[tauri::command]
pub(crate) fn invalidate_slash_cache(project_id: String) -> Result<(), String> {
    check_project(&project_id)?;
    Ok(())
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
mod tests {
    use super::*;
    use crate::chat_registry::test_support::registry_with;

    #[test]
    fn invalidate_slash_cache_rejects_invalid_project() {
        let res = invalidate_slash_cache(String::new());
        assert!(res.is_err());
    }

    #[test]
    fn invalidate_slash_cache_accepts_valid_project_name() {
        let res = invalidate_slash_cache("acme".to_string());
        assert!(res.is_ok());
    }

    #[test]
    fn a_project_without_a_chat_session_has_no_discovery() {
        let (registry, _entry) = registry_with("acme");

        let discovery = discover(&registry, "globex");

        assert_eq!(discovery.source, DiscoverySource::Unavailable);
        assert!(discovery.commands.is_empty());
        assert_eq!(
            discovery.reason.as_deref(),
            Some("no chat session for this project")
        );
    }

    #[test]
    fn a_tab_that_was_never_started_has_no_discovery() {
        let (registry, _entry) = registry_with("acme");

        let discovery = discover(&registry, "acme");

        assert_eq!(discovery.source, DiscoverySource::Unavailable);
        assert_eq!(discovery.reason.as_deref(), Some("no active session"));
    }

    #[test]
    fn a_discovery_is_serialized_as_the_front_reads_it() {
        let found = SlashDiscovery::from_session(Vec::new());
        let missing = SlashDiscovery::unavailable("why");

        assert_eq!(
            serde_json::to_value(&found).unwrap(),
            serde_json::json!({"commands": [], "source": "Init"})
        );
        assert_eq!(
            serde_json::to_value(&missing).unwrap(),
            serde_json::json!({"commands": [], "source": "Unavailable", "reason": "why"})
        );
    }
}
