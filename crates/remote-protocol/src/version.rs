use speedwave_secure_channel::{OlderSide, VersionRange};

use crate::codes::ErrorCode;
use crate::consts::{PROTOCOL_CURRENT, PROTOCOL_PREVIOUS};

/// Side to update.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateSide {
    /// The server.
    Server,
    /// The client.
    Client,
}

impl UpdateSide {
    /// The error code.
    pub fn error_code(self) -> ErrorCode {
        match self {
            Self::Server => ErrorCode::UpdateServer,
            Self::Client => ErrorCode::UpdateClient,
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
pub fn negotiate(server: VersionRange, client: VersionRange) -> Result<u32, UpdateSide> {
    speedwave_secure_channel::negotiate(server, client).map_err(|older| match older {
        OlderSide::Peer => UpdateSide::Client,
        OlderSide::Local => UpdateSide::Server,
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
        let server_v3 = range(2, 3);
        assert_eq!(negotiate(server_v3, range(1, 2)), Ok(2));
        assert_eq!(negotiate(server_v3, range(3, 4)), Ok(3));
    }

    #[test]
    fn no_overlap_names_the_older_side() {
        assert_eq!(negotiate(range(3, 4), range(1, 2)), Err(UpdateSide::Client));
        assert_eq!(negotiate(range(1, 2), range(3, 4)), Err(UpdateSide::Server));
        assert_eq!(UpdateSide::Client.error_code(), ErrorCode::UpdateClient);
        assert_eq!(UpdateSide::Server.error_code(), ErrorCode::UpdateServer);
        assert_eq!(UpdateSide::Client.error_code().as_str(), "UPDATE_CLIENT");
        assert_eq!(UpdateSide::Server.error_code().as_str(), "UPDATE_SERVER");
    }

    #[test]
    fn an_empty_range_never_negotiates() {
        assert!(negotiate(range(1, 1), range(2, 1)).is_err());
        assert!(negotiate(range(2, 1), range(1, 1)).is_err());
    }

    #[test]
    fn a_client_that_is_newer_than_the_server_updates_the_server() {
        assert_eq!(negotiate(range(1, 1), range(2, 2)), Err(UpdateSide::Server));
        assert_eq!(negotiate(range(2, 2), range(1, 1)), Err(UpdateSide::Client));
        assert_eq!(negotiate(range(1, 1), range(1, 1)), Ok(1));
    }
}
