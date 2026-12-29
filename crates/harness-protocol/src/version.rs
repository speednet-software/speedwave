use std::fmt;

use crate::consts::PROTOCOL_VERSION;

/// An adapter announced a version this build does not speak.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VersionError {
    /// Version the adapter announced.
    pub announced: u32,
    /// Version this build speaks.
    pub supported: u32,
}

impl fmt::Display for VersionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "the adapter speaks protocol version {}, this build speaks {}",
            self.announced, self.supported
        )
    }
}

impl std::error::Error for VersionError {}

/// Accepts the version of the adapter's `ready` message or rejects it.
pub(crate) fn check_version(announced: u32) -> Result<(), VersionError> {
    if announced != PROTOCOL_VERSION {
        return Err(VersionError {
            announced,
            supported: PROTOCOL_VERSION,
        });
    }
    Ok(())
}
