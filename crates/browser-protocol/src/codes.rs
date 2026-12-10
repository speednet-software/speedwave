use crate::wire::wire_enum;

/// Which way a frame travels between Desktop and the extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Direction {
    /// Desktop to the extension.
    DesktopToExtension,
    /// The extension, or the native host, to Desktop.
    ExtensionToDesktop,
}

impl Direction {
    /// The largest frame in bytes this direction carries.
    pub fn max_frame_bytes(self) -> usize {
        match self {
            Self::DesktopToExtension => crate::consts::MAX_FRAME_TO_EXTENSION,
            Self::ExtensionToDesktop => crate::consts::MAX_FRAME_TO_DESKTOP,
        }
    }
}

wire_enum!(
    /// Frame `type`, the closed list of protocol v1.
    FrameType {
        HostHello => "host.hello",
        DesktopHello => "desktop.hello",
        ExtHello => "ext.hello",
        PairRequest => "pair.request",
        PairOffer => "pair.offer",
        PairReveal => "pair.reveal",
        PairDone => "pair.done",
        PairRevoke => "pair.revoke",
        AuthHello => "auth.hello",
        AuthChallenge => "auth.challenge",
        AuthResponse => "auth.response",
        AuthOk => "auth.ok",
        SessionRequest => "session.request",
        SessionOpen => "session.open",
        SessionClose => "session.close",
        OpCall => "op.call",
        OpResult => "op.result",
        Event => "event",
        Error => "error",
        Bye => "bye",
    }
);

impl FrameType {
    /// Whether a frame of this type may travel in `direction`.
    pub fn travels(self, direction: Direction) -> bool {
        use Direction::{DesktopToExtension as ToExt, ExtensionToDesktop as ToDesktop};
        match self {
            Self::PairRevoke | Self::Error | Self::Bye => true,
            Self::DesktopHello
            | Self::PairOffer
            | Self::PairDone
            | Self::AuthChallenge
            | Self::AuthOk
            | Self::SessionOpen
            | Self::SessionClose
            | Self::OpCall => direction == ToExt,
            Self::HostHello
            | Self::ExtHello
            | Self::PairRequest
            | Self::PairReveal
            | Self::AuthHello
            | Self::AuthResponse
            | Self::SessionRequest
            | Self::OpResult
            | Self::Event => direction == ToDesktop,
        }
    }
}

wire_enum!(
    /// Error code of the channel: the one closed list for frames, logs and teaching texts.
    ErrorCode {
        BadFrame => "BAD_FRAME",
        UnknownType => "UNKNOWN_TYPE",
        UnknownOp => "UNKNOWN_OP",
        UnsupportedVersion => "UNSUPPORTED_VERSION",
        FrameTooLarge => "FRAME_TOO_LARGE",
        ChunkError => "CHUNK_ERROR",
        DuplicateId => "DUPLICATE_ID",
        NotPaired => "NOT_PAIRED",
        AuthFailed => "AUTH_FAILED",
        Halted => "HALTED",
        NoSession => "NO_SESSION",
        SessionLimit => "SESSION_LIMIT",
        DisabledByPolicy => "DISABLED_BY_POLICY",
        InstanceNotAllowed => "INSTANCE_NOT_ALLOWED",
        UpdateDesktop => "UPDATE_DESKTOP",
        UpdateExtension => "UPDATE_EXTENSION",
        TabNotInSession => "TAB_NOT_IN_SESSION",
        OutOfScope => "OUT_OF_SCOPE",
        FrameOutOfScope => "FRAME_OUT_OF_SCOPE",
        NavBlocked => "NAV_BLOCKED",
        ActionBlockedByPolicy => "ACTION_BLOCKED_BY_POLICY",
        UserStep => "USER_STEP",
        NotPrepared => "NOT_PREPARED",
        PrepareExpired => "PREPARE_EXPIRED",
        TargetChanged => "TARGET_CHANGED",
        StaleRef => "STALE_REF",
        NotActionable => "NOT_ACTIONABLE",
        UserDenied => "USER_DENIED",
        Cancelled => "CANCELLED",
        Timeout => "TIMEOUT",
        TabUnavailable => "TAB_UNAVAILABLE",
        TabNotVisible => "TAB_NOT_VISIBLE",
        DialogOpen => "DIALOG_OPEN",
        CaptureFailed => "CAPTURE_FAILED",
        RedactionFailed => "REDACTION_FAILED",
        Internal => "INTERNAL",
        BrowserNotPaired => "BROWSER_NOT_PAIRED",
        BrowserNotConnected => "BROWSER_NOT_CONNECTED",
        PairingRevoked => "PAIRING_REVOKED",
        OriginForbidden => "ORIGIN_FORBIDDEN",
        IntegrationDisabled => "INTEGRATION_DISABLED",
        DisabledByOrganization => "DISABLED_BY_ORGANIZATION",
        ReadOnly => "READ_ONLY",
        OriginDeniedFixed => "ORIGIN_DENIED_FIXED",
        OriginNotAllowed => "ORIGIN_NOT_ALLOWED",
        ConsentPending => "CONSENT_PENDING",
        ConsentDenied => "CONSENT_DENIED",
        ConsentExpired => "CONSENT_EXPIRED",
        HumanTakeoverRequired => "HUMAN_TAKEOVER_REQUIRED",
        StoppedByUser => "STOPPED_BY_USER",
        DebuggerDetached => "DEBUGGER_DETACHED",
        TargetNotFound => "TARGET_NOT_FOUND",
        NavigationFailed => "NAVIGATION_FAILED",
        PairingNotStarted => "PAIRING_NOT_STARTED",
        BadMac => "BAD_MAC",
        NoProject => "NO_PROJECT",
    }
);

wire_enum!(
    /// Kind of an `event` frame, the closed list of protocol v1.
    EventKind {
        TabOffered => "tab.offered",
        TabAdded => "tab.added",
        TabRemoved => "tab.removed",
        NavNavigated => "nav.navigated",
        NavBlocked => "nav.blocked",
        ScopeRequest => "scope.request",
        DownloadBlocked => "download.blocked",
        DialogOpened => "dialog.opened",
        Stop => "stop",
        DebuggerDetached => "debugger.detached",
        RuleDenied => "rule.denied",
        HumanTakeover => "human.takeover",
        PolicyChanged => "policy.changed",
        UpdatePending => "update.pending",
    }
);

wire_enum!(
    /// Release channel of the extension build.
    Channel {
        Dev => "dev",
        Beta => "beta",
        Store => "store",
    }
);

wire_enum!(
    /// Reason of a `bye` frame.
    ByeReason {
        Update => "update",
        Policy => "policy",
        AuthFailed => "auth_failed",
        Shutdown => "shutdown",
        Revoked => "revoked",
    }
);

wire_enum!(
    /// Reason of a `session.close` frame.
    SessionCloseReason {
        Closed => "closed",
        ProjectChanged => "project_changed",
        IntegrationDisabled => "integration_disabled",
        Shutdown => "shutdown",
    }
);

wire_enum!(
    /// Operation of an `op.call` frame.
    Op {
        ListTabs => "list_tabs",
        ReadPage => "read_page",
    }
);

wire_enum!(
    /// Access level of a session.
    Level {
        View => "view",
    }
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_codes_are_unique_screaming_snake() {
        let mut seen = std::collections::BTreeSet::new();
        for code in ErrorCode::ALL {
            let text = code.as_str();
            assert!(seen.insert(text), "{text} listed twice");
            assert!(text.bytes().all(|b| b.is_ascii_uppercase() || b == b'_'));
            assert_eq!(ErrorCode::from_wire(text), Some(*code));
        }
        for required in ["PAIRING_NOT_STARTED", "BAD_MAC", "NO_SESSION", "NO_PROJECT"] {
            assert!(ErrorCode::from_wire(required).is_some(), "{required}");
        }
    }

    #[test]
    fn every_closed_enum_round_trips_through_json() {
        for code in ErrorCode::ALL {
            let json = serde_json::to_string(code).unwrap_or_default();
            assert_eq!(serde_json::from_str::<ErrorCode>(&json).ok(), Some(*code));
        }
        for kind in EventKind::ALL {
            let json = serde_json::to_string(kind).unwrap_or_default();
            assert_eq!(serde_json::from_str::<EventKind>(&json).ok(), Some(*kind));
        }
        assert!(serde_json::from_str::<EventKind>("\"tab.unknown\"").is_err());
        assert!(serde_json::from_str::<ErrorCode>("\"bad_frame\"").is_err());
    }

    #[test]
    fn every_type_travels_at_least_one_way() {
        for t in FrameType::ALL {
            assert!(
                t.travels(Direction::DesktopToExtension)
                    || t.travels(Direction::ExtensionToDesktop),
                "{t}"
            );
        }
        assert!(FrameType::OpCall.travels(Direction::DesktopToExtension));
        assert!(!FrameType::OpCall.travels(Direction::ExtensionToDesktop));
        assert!(FrameType::Error.travels(Direction::ExtensionToDesktop));
    }
}
