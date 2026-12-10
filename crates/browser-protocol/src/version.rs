use crate::codes::ErrorCode;
use crate::consts::{PROTOCOL_CURRENT, PROTOCOL_PREVIOUS};

/// Inclusive range of protocol versions one side speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VersionRange {
    /// Lowest version spoken.
    pub min: u32,
    /// Highest version spoken.
    pub max: u32,
}

impl VersionRange {
    /// The range of this build: the previous version when there is one, up to the current one.
    pub fn local() -> Self {
        Self {
            min: PROTOCOL_PREVIOUS.unwrap_or(PROTOCOL_CURRENT),
            max: PROTOCOL_CURRENT,
        }
    }
}

/// The side that must be updated when the two ranges share no version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateSide {
    /// The extension speaks only older versions.
    Extension,
    /// Desktop speaks only older versions.
    Desktop,
}

impl UpdateSide {
    /// The error code that tells the person which side to update.
    pub fn error_code(self) -> ErrorCode {
        match self {
            Self::Extension => ErrorCode::UpdateExtension,
            Self::Desktop => ErrorCode::UpdateDesktop,
        }
    }
}

/// Highest version both sides speak, or the side to update.
pub fn negotiate(desktop: VersionRange, extension: VersionRange) -> Result<u32, UpdateSide> {
    let low = desktop.min.max(extension.min);
    let high = desktop.max.min(extension.max);
    if desktop.min <= desktop.max && extension.min <= extension.max && low <= high {
        Ok(high)
    } else if extension.max < desktop.max {
        Err(UpdateSide::Extension)
    } else {
        Err(UpdateSide::Desktop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn range(min: u32, max: u32) -> VersionRange {
        VersionRange { min, max }
    }

    #[test]
    fn local_range_is_v1_only() {
        assert_eq!(VersionRange::local(), range(1, 1));
        assert_eq!(
            negotiate(VersionRange::local(), VersionRange::local()),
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
