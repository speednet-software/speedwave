use speedwave_secure_channel::{OlderSide, VersionRange};

use crate::codes::ErrorCode;
use crate::consts::{PROTOCOL_CURRENT, PROTOCOL_PREVIOUS};

/// Side to update.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateSide {
    /// The extension.
    Extension,
    /// Desktop.
    Desktop,
}

impl UpdateSide {
    /// The error code.
    pub fn error_code(self) -> ErrorCode {
        match self {
            Self::Extension => ErrorCode::UpdateExtension,
            Self::Desktop => ErrorCode::UpdateDesktop,
        }
    }
}

/// The version range of this build.
pub fn local_version_range() -> VersionRange {
    VersionRange {
        min: PROTOCOL_PREVIOUS.unwrap_or(PROTOCOL_CURRENT),
        max: PROTOCOL_CURRENT,
    }
}

/// Negotiates the version.
pub fn negotiate(desktop: VersionRange, extension: VersionRange) -> Result<u32, UpdateSide> {
    speedwave_secure_channel::negotiate(desktop, extension).map_err(|older| match older {
        OlderSide::Peer => UpdateSide::Extension,
        OlderSide::Local => UpdateSide::Desktop,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn range(min: u32, max: u32) -> VersionRange {
        VersionRange { min, max }
    }

    #[test]
    fn local_range_is_v1_only() {
        assert_eq!(local_version_range(), range(1, 1));
        assert_eq!(
            negotiate(local_version_range(), local_version_range()),
            Ok(1)
        );
    }

    #[test]
    fn the_highest_common_version_wins() {
        assert_eq!(negotiate(range(1, 2), range(1, 2)), Ok(2));
        assert_eq!(negotiate(range(2, 3), range(1, 2)), Ok(2));
        assert_eq!(negotiate(range(1, 2), range(2, 3)), Ok(2));
        assert_eq!(negotiate(range(1, 3), range(2, 2)), Ok(2));
    }

    #[test]
    fn current_and_previous_cover_one_release_of_skew() {
        let desktop_v3 = range(2, 3);
        assert_eq!(negotiate(desktop_v3, range(1, 2)), Ok(2));
        assert_eq!(negotiate(desktop_v3, range(3, 4)), Ok(3));
    }

    #[test]
    fn no_overlap_names_the_older_side() {
        assert_eq!(
            negotiate(range(3, 4), range(1, 2)),
            Err(UpdateSide::Extension)
        );
        assert_eq!(
            negotiate(range(1, 2), range(3, 4)),
            Err(UpdateSide::Desktop)
        );
        assert_eq!(
            UpdateSide::Extension.error_code(),
            ErrorCode::UpdateExtension
        );
        assert_eq!(UpdateSide::Desktop.error_code(), ErrorCode::UpdateDesktop);
    }

    #[test]
    fn an_empty_range_never_negotiates() {
        assert!(negotiate(range(1, 1), range(2, 1)).is_err());
        assert!(negotiate(range(2, 1), range(1, 1)).is_err());
    }
}
