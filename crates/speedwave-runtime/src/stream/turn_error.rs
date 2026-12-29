use serde::{Deserialize, Serialize};

/// Kind of a turn error.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TurnErrorKind {
    /// The provider rejected the credentials.
    AuthenticationFailed,
}
