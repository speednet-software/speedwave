/// Protocol version range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VersionRange {
    /// Lowest version.
    pub min: u32,
    /// Highest version.
    pub max: u32,
}

/// Side that runs the older protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OlderSide {
    /// This side.
    Local,
    /// The other side.
    Peer,
}

/// Negotiates the version.
pub fn negotiate(local: VersionRange, peer: VersionRange) -> Result<u32, OlderSide> {
    let low = local.min.max(peer.min);
    let high = local.max.min(peer.max);
    if local.min <= local.max && peer.min <= peer.max && low <= high {
        Ok(high)
    } else if peer.max < local.max {
        Err(OlderSide::Peer)
    } else {
        Err(OlderSide::Local)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn range(min: u32, max: u32) -> VersionRange {
        VersionRange { min, max }
    }

    #[test]
    fn the_highest_common_version_wins() {
        assert_eq!(negotiate(range(1, 1), range(1, 1)), Ok(1));
        assert_eq!(negotiate(range(1, 2), range(1, 2)), Ok(2));
        assert_eq!(negotiate(range(2, 3), range(1, 2)), Ok(2));
        assert_eq!(negotiate(range(1, 2), range(2, 3)), Ok(2));
        assert_eq!(negotiate(range(1, 3), range(2, 2)), Ok(2));
    }

    #[test]
    fn current_and_previous_cover_one_release_of_skew() {
        let local_v3 = range(2, 3);
        assert_eq!(negotiate(local_v3, range(1, 2)), Ok(2));
        assert_eq!(negotiate(local_v3, range(3, 4)), Ok(3));
    }

    #[test]
    fn no_overlap_names_the_older_side() {
        assert_eq!(negotiate(range(3, 4), range(1, 2)), Err(OlderSide::Peer));
        assert_eq!(negotiate(range(1, 2), range(3, 4)), Err(OlderSide::Local));
    }

    #[test]
    fn an_empty_range_never_negotiates() {
        assert!(negotiate(range(1, 1), range(2, 1)).is_err());
        assert!(negotiate(range(2, 1), range(1, 1)).is_err());
    }
}
