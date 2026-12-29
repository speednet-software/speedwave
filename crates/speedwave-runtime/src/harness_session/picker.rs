use super::control::{ControlError, SUBTYPE_INITIALIZE};
use serde::{Deserialize, Serialize};

/// One model the harness lists for the session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelRow {
    /// Value to pass when the model is chosen.
    pub value: String,
    /// Model the value resolves to.
    #[serde(default, rename(deserialize = "resolvedModel"))]
    pub resolved_model: Option<String>,
    /// Name to show.
    #[serde(default, rename(deserialize = "displayName"))]
    pub display_name: String,
    /// Description to show.
    #[serde(default)]
    pub description: String,
    /// Whether the model takes an effort level.
    #[serde(default, rename(deserialize = "supportsEffort"))]
    pub supports_effort: bool,
    /// Effort levels the model takes.
    #[serde(default, rename(deserialize = "supportedEffortLevels"))]
    pub supported_effort_levels: Vec<String>,
}

/// Account the session runs on.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AccountInfo {
    /// Subscription type of the account.
    #[serde(default, rename(deserialize = "subscriptionType"))]
    pub subscription_type: Option<String>,
    /// Provider the account belongs to.
    #[serde(default, rename(deserialize = "apiProvider"))]
    pub api_provider: Option<String>,
}

/// What the harness reports about the session and its account.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionInfo {
    /// Models the session can use.
    pub models: Vec<ModelRow>,
    /// The account.
    #[serde(default)]
    pub account: AccountInfo,
}

pub(super) fn parse_session_info(value: &serde_json::Value) -> Result<SessionInfo, ControlError> {
    SessionInfo::deserialize(value)
        .map_err(|e| ControlError::Malformed(format!("{SUBTYPE_INITIALIZE}: {e}")))
}
