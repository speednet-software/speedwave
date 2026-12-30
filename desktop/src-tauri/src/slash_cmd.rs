use crate::types::check_project;
use serde::Serialize;
use speedwave_runtime::api::harness_session::{self, OperationError, SlashCommand};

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

    fn listed(commands: Vec<SlashCommand>) -> Self {
        Self {
            commands,
            source: DiscoverySource::Init,
            reason: None,
        }
    }
}

#[tauri::command]
pub(crate) async fn list_slash_commands(project_id: String) -> Result<SlashDiscovery, String> {
    check_project(&project_id)?;
    tauri::async_runtime::spawn_blocking(move || {
        let rt = speedwave_runtime::api::runtime::detect_runtime();
        discovery_of(harness_session::list_commands_without_session(
            &rt,
            &project_id,
        ))
    })
    .await
    .map_err(|e| format!("slash discovery task failed: {e}"))
}

fn discovery_of(listed: Result<Vec<SlashCommand>, OperationError>) -> SlashDiscovery {
    match listed {
        Ok(commands) => SlashDiscovery::listed(commands),
        Err(e) => SlashDiscovery::unavailable(e.to_string()),
    }
}

#[tauri::command]
pub(crate) fn invalidate_slash_cache(project_id: String) -> Result<(), String> {
    check_project(&project_id)?;
    harness_session::invalidate_commands(&project_id);
    Ok(())
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
mod tests {
    use super::*;
    use speedwave_runtime::api::harness_session::OperationFailure;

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
    fn a_listing_becomes_a_discovery_of_the_front() {
        let discovery = discovery_of(Ok(Vec::new()));

        assert_eq!(discovery.source, DiscoverySource::Init);
        assert!(discovery.reason.is_none());
    }

    #[test]
    fn a_failed_listing_keeps_its_reason_in_the_unavailable_discovery() {
        let failure = OperationError::for_test(
            OperationFailure::Unavailable,
            "claude exited without output",
        );

        let discovery = discovery_of(Err(failure));

        assert_eq!(discovery.source, DiscoverySource::Unavailable);
        assert!(discovery.commands.is_empty());
        assert_eq!(
            discovery.reason.as_deref(),
            Some("claude exited without output")
        );
    }

    #[test]
    fn a_discovery_is_serialized_as_the_front_reads_it() {
        let found = SlashDiscovery::listed(Vec::new());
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
