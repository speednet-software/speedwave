use crate::kind::Kind;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// One LLM configuration. Key values never live here, only presence flags.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Configuration {
    /// Unique slug of the configuration.
    pub id: String,
    /// What the configuration connects to.
    pub kind: Kind,
    /// The name the person sees.
    pub name: String,
    /// Address of a server the person runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// The model the configuration routes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Context window of the model, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_tokens: Option<u32>,
    /// A key is stored.
    #[serde(default)]
    pub has_api_key: bool,
    /// Custom headers are stored.
    #[serde(default)]
    pub has_custom_headers: bool,
}

impl Configuration {
    /// A configuration of `kind` with its default name and no stored values.
    pub fn new(id: impl Into<String>, kind: Kind) -> Self {
        Self {
            id: id.into(),
            kind,
            name: kind.default_name().to_string(),
            base_url: None,
            model: None,
            context_tokens: None,
            has_api_key: false,
            has_custom_headers: false,
        }
    }
}

/// The harness, model and configuration new chats and the CLI start with.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DefaultPair {
    /// Slug of the harness plugin.
    pub harness: String,
    /// The model, or none for the account default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The configuration the harness runs on.
    pub configuration_id: String,
}
