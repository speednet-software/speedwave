use serde::Serialize;
use speedwave_runtime::api::harness_session::{ControlError, SessionInfo};

pub(crate) const SESSION_INFO_EVENT: &str = "chat_session_info";

pub(crate) const MODEL_SWITCH_FAILED_EVENT: &str = "chat_model_switch_failed";

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub(crate) enum SessionInfoState {
    #[default]
    Unavailable,
    Pending,
    Ready {
        info: SessionInfo,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct SessionInfoEvent {
    pub(crate) project: String,
    pub(crate) tab_id: String,
    pub(crate) status: SessionInfoState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct ModelSwitchFailedEvent {
    pub(crate) project: String,
    pub(crate) tab_id: String,
    pub(crate) model: String,
    pub(crate) reason: String,
}

pub(crate) fn session_info_state_from(
    outcome: Result<SessionInfo, ControlError>,
) -> SessionInfoState {
    match outcome {
        Ok(info) => SessionInfoState::Ready { info },
        Err(e) => {
            log::warn!("Claude Code session info unavailable, using the static catalog: {e}");
            SessionInfoState::Unavailable
        }
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
mod tests {
    use super::*;
    use crate::session_usage::test_support::fixture;
    use serde::Deserialize;
    use speedwave_runtime::api::harness_session::ModelSwitchOutcome;

    fn initialize_info() -> SessionInfo {
        SessionInfo::deserialize(&fixture()["run_A"]["initialize"]).unwrap()
    }

    #[test]
    fn session_info_state_is_ready_for_a_session_info() {
        let state = session_info_state_from(Ok(initialize_info()));
        let SessionInfoState::Ready { info } = state else {
            panic!("expected ready, got {state:?}");
        };
        assert_eq!(info.models.len(), 6);
    }

    #[test]
    fn session_info_state_is_unavailable_on_any_failure() {
        assert_eq!(
            session_info_state_from(Err(ControlError::SessionEnded)),
            SessionInfoState::Unavailable
        );
        assert_eq!(SessionInfoState::default(), SessionInfoState::Unavailable);
    }

    #[test]
    fn model_switch_failed_event_matches_ts_mirror() {
        use crate::ts_mirror::{rust_fields, ts_interface_fields};
        let ts = include_str!("../../src/src/app/models/claude-control.ts");
        let event = ModelSwitchFailedEvent {
            project: "p".to_string(),
            tab_id: "t".to_string(),
            model: "m".to_string(),
            reason: "r".to_string(),
        };
        assert_eq!(
            rust_fields(&event),
            ts_interface_fields(ts, "ClaudeModelSwitchFailedEvent")
        );
        assert!(
            ts.contains(&format!("'{MODEL_SWITCH_FAILED_EVENT}'")),
            "claude-control.ts must name the {MODEL_SWITCH_FAILED_EVENT} event"
        );
    }

    #[test]
    fn model_switch_outcome_tags_match_ts_union() {
        let ts = include_str!("../../src/src/app/models/claude-control.ts");
        for outcome in [
            ModelSwitchOutcome::Confirmed,
            ModelSwitchOutcome::Unconfirmed,
            ModelSwitchOutcome::Refused {
                reason: String::new(),
            },
        ] {
            let json = serde_json::to_value(&outcome).unwrap();
            let tag = json["outcome"].as_str().unwrap();
            assert!(
                ts.contains(&format!("outcome: '{tag}'")),
                "ModelSwitchOutcome must carry the '{tag}' outcome"
            );
        }
        assert_eq!(
            ts.matches("outcome: '").count(),
            3,
            "ModelSwitchOutcome has an outcome the Rust enum lacks"
        );
        assert!(ts.contains("outcome: 'refused'; reason: string"));
    }

    #[test]
    fn session_info_state_tags_match_ts_union() {
        let ts = include_str!("../../src/src/app/models/claude-control.ts");
        for state in [
            SessionInfoState::Unavailable,
            SessionInfoState::Pending,
            SessionInfoState::Ready {
                info: initialize_info(),
            },
        ] {
            let json = serde_json::to_value(&state).unwrap();
            let tag = json["state"].as_str().unwrap();
            assert!(
                ts.contains(&format!("state: '{tag}'")),
                "ClaudeSessionInfoState must carry the '{tag}' state"
            );
        }
        assert_eq!(
            ts.matches("state: '").count(),
            3,
            "ClaudeSessionInfoState has a state the Rust enum lacks"
        );
        assert!(
            ts.contains(&format!("'{SESSION_INFO_EVENT}'")),
            "claude-control.ts must name the {SESSION_INFO_EVENT} event"
        );
    }

    #[test]
    fn session_info_payloads_match_ts_mirrors() {
        use crate::ts_mirror::{rust_fields, ts_interface_fields};
        let ts = include_str!("../../src/src/app/models/claude-control.ts");
        let info = initialize_info();

        assert_eq!(
            rust_fields(&info.models[0]),
            ts_interface_fields(ts, "ClaudeModelRow")
        );
        assert_eq!(
            rust_fields(&info.account),
            ts_interface_fields(ts, "ClaudeAccountInfo")
        );
        assert_eq!(
            rust_fields(&info),
            ts_interface_fields(ts, "ClaudeSessionInfo")
        );
        assert_eq!(
            rust_fields(&SessionInfoEvent {
                project: "p".to_string(),
                tab_id: "t".to_string(),
                status: SessionInfoState::Pending,
            }),
            ts_interface_fields(ts, "ClaudeSessionInfoEvent")
        );
    }
}
