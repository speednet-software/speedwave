use serde_json::{json, Value};

pub(crate) const APPROVAL_POLICY: &str = "never";

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    #[default]
    Normal,
    ReadOnly,
}

impl Mode {
    pub(crate) fn sandbox_mode(self) -> &'static str {
        match self {
            Self::Normal => "danger-full-access",
            Self::ReadOnly => "read-only",
        }
    }

    pub(crate) fn sandbox_policy(self) -> Value {
        match self {
            Self::Normal => json!({ "type": "dangerFullAccess" }),
            Self::ReadOnly => json!({ "type": "readOnly", "networkAccess": false }),
        }
    }

    pub(crate) fn permits(self) -> bool {
        self == Self::Normal
    }
}
