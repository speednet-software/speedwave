use speedwave_secure_channel::wire_enum;

/// Direction of a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Direction {
    /// To the extension.
    DesktopToExtension,
    /// To Desktop.
    ExtensionToDesktop,
}

impl Direction {
    /// Frame limit in bytes.
    pub fn max_frame_bytes(self) -> usize {
        match self {
            Self::DesktopToExtension => crate::consts::MAX_FRAME_TO_EXTENSION,
            Self::ExtensionToDesktop => crate::consts::MAX_FRAME_TO_DESKTOP,
        }
    }
}

wire_enum!(
    /// Frame type.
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
        ProjectActive => "project.active",
        SessionRequest => "session.request",
        SessionOpen => "session.open",
        SessionPolicy => "session.policy",
        SessionPages => "session.pages",
        SessionStop => "session.stop",
        SessionClose => "session.close",
        OpCall => "op.call",
        OpResult => "op.result",
        OpPrepare => "op.prepare",
        OpPrepared => "op.prepared",
        OpCommit => "op.commit",
        OpCancel => "op.cancel",
        ConsentRequest => "consent.request",
        ConsentAnswer => "consent.answer",
        SiteRequest => "site.request",
        Event => "event",
        Error => "error",
        Bye => "bye",
    }
);

impl FrameType {
    /// Whether the type travels in `direction`.
    pub fn travels(self, direction: Direction) -> bool {
        use Direction::{DesktopToExtension as ToExt, ExtensionToDesktop as ToDesktop};
        match self {
            Self::PairRevoke | Self::SessionClose | Self::Error | Self::Bye => true,
            Self::DesktopHello
            | Self::PairOffer
            | Self::PairDone
            | Self::AuthChallenge
            | Self::AuthOk
            | Self::ProjectActive
            | Self::SessionOpen
            | Self::SessionPolicy
            | Self::SessionPages
            | Self::SessionStop
            | Self::OpCall
            | Self::OpPrepare
            | Self::OpCommit
            | Self::OpCancel
            | Self::ConsentRequest
            | Self::SiteRequest => direction == ToExt,
            Self::HostHello
            | Self::ExtHello
            | Self::PairRequest
            | Self::PairReveal
            | Self::AuthHello
            | Self::AuthResponse
            | Self::SessionRequest
            | Self::OpResult
            | Self::OpPrepared
            | Self::ConsentAnswer
            | Self::Event => direction == ToDesktop,
        }
    }

    pub(crate) fn needs_session(self) -> bool {
        matches!(
            self,
            Self::SessionPages
                | Self::SessionStop
                | Self::OpPrepare
                | Self::OpPrepared
                | Self::OpCommit
                | Self::OpCancel
                | Self::ConsentRequest
                | Self::ConsentAnswer
                | Self::SiteRequest
        )
    }
}

wire_enum!(
    /// Error code.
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
        SessionBusy => "SESSION_BUSY",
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
        TargetObscured => "TARGET_OBSCURED",
        InputUnconfirmed => "INPUT_UNCONFIRMED",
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
        ScreenshotDisabled => "SCREENSHOT_DISABLED",
        ScreenshotBlockedByPiiPolicy => "SCREENSHOT_BLOCKED_BY_PII_POLICY",
        InvalidArgument => "INVALID_ARGUMENT",
        BlockedByOtherExtension => "BLOCKED_BY_OTHER_EXTENSION",
        AuditUnavailable => "AUDIT_UNAVAILABLE",
        ProjectNotActive => "PROJECT_NOT_ACTIVE",
        UrlNotFromPage => "URL_NOT_FROM_PAGE",
        BrowseDisabled => "BROWSE_DISABLED",
        TabNotOpenedByAgent => "TAB_NOT_OPENED_BY_AGENT",
        ActDisabled => "ACT_DISABLED",
        ActionFailed => "ACTION_FAILED",
        ScreenshotOutdated => "SCREENSHOT_OUTDATED",
        ScreenshotBlockedByBrowserPolicy => "SCREENSHOT_BLOCKED_BY_BROWSER_POLICY",
    }
);

wire_enum!(
    /// Event kind.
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
        TabPaused => "tab.paused",
        TabResumed => "tab.resumed",
        Resume => "resume",
        SiteApproved => "site.approved",
        SiteDenied => "site.denied",
        ConsentPending => "consent.pending",
        ActionStarted => "action.started",
        ScreenshotsRequest => "screenshots.request",
    }
);

wire_enum!(
    /// Release channel.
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
        Ended => "ended",
        TabsClosed => "tabs_closed",
    }
);

wire_enum!(
    /// Operation of an `op.call` frame.
    Op {
        ListTabs => "list_tabs",
        ReadPage => "read_page",
        Screenshot => "screenshot",
        Navigate => "navigate",
        OpenTab => "open_tab",
        CloseTab => "close_tab",
        Scroll => "scroll",
    }
);

wire_enum!(
    /// Why `read_page` left a frame out.
    SkipReason {
        OriginNotAllowed => "origin_not_allowed",
        Ad => "ad",
        Unavailable => "unavailable",
    }
);

wire_enum!(
    /// Access level of a session.
    Level {
        View => "view",
        Browse => "browse",
        Act => "act",
    }
);

wire_enum!(
    /// Which actions ask the person, shown in the panel.
    ConsentMode {
        Ask => "ask",
        Relaxed => "relaxed",
    }
);

wire_enum!(
    /// How a sites policy treats a site outside its rules.
    SitesMode {
        List => "list",
        Ask => "ask",
    }
);

wire_enum!(
    /// Scroll direction.
    ScrollDirection {
        Up => "up",
        Down => "down",
    }
);

wire_enum!(
    /// Action kind.
    ActionKind {
        Read => "read",
        Interact => "interact",
        Navigate => "navigate",
        Input => "input",
        Submit => "submit",
        Delete => "delete",
        Upload => "upload",
    }
);

wire_enum!(
    /// User step reason.
    UserStep {
        Password => "password",
        OneTimeCode => "one_time_code",
        Payment => "payment",
        Captcha => "captcha",
        Grant => "grant",
        ShowPassword => "show_password",
        CredentialPage => "credential_page",
        SensitivePage => "sensitive_page",
    }
);

impl UserStep {
    /// Whether the step is the person's own entry in a field.
    pub fn is_field_step(self, kind: ActionKind) -> bool {
        kind == ActionKind::Input
            && matches!(self, Self::Password | Self::OneTimeCode | Self::Payment)
    }
}

wire_enum!(
    /// Consent answer.
    ConsentAnswer {
        Deny => "deny",
        Once => "once",
        Task => "task",
    }
);

wire_enum!(
    /// Mouse button.
    MouseButton {
        Left => "left",
        Right => "right",
    }
);

wire_enum!(
    /// Key.
    Key {
        ArrowUp => "ArrowUp",
        ArrowDown => "ArrowDown",
        ArrowLeft => "ArrowLeft",
        ArrowRight => "ArrowRight",
        Escape => "Escape",
        PageUp => "PageUp",
        PageDown => "PageDown",
        Home => "Home",
        End => "End",
        Enter => "Enter",
        Backspace => "Backspace",
        Delete => "Delete",
    }
);

wire_enum!(
    /// Modifier of a click at a point.
    Modifier {
        Shift => "shift",
    }
);

wire_enum!(
    /// Key chord of the screenshot mode.
    Chord {
        Tab => "Tab",
        ShiftTab => "Shift+Tab",
        ShiftEnter => "Shift+Enter",
        CtrlHome => "Ctrl+Home",
        CtrlEnd => "Ctrl+End",
        CtrlArrowUp => "Ctrl+ArrowUp",
        CtrlArrowDown => "Ctrl+ArrowDown",
        CtrlArrowLeft => "Ctrl+ArrowLeft",
        CtrlArrowRight => "Ctrl+ArrowRight",
        ShiftArrowUp => "Shift+ArrowUp",
        ShiftArrowDown => "Shift+ArrowDown",
        ShiftArrowLeft => "Shift+ArrowLeft",
        ShiftArrowRight => "Shift+ArrowRight",
        CtrlShiftArrowUp => "Ctrl+Shift+ArrowUp",
        CtrlShiftArrowDown => "Ctrl+Shift+ArrowDown",
        CtrlShiftArrowLeft => "Ctrl+Shift+ArrowLeft",
        CtrlShiftArrowRight => "Ctrl+Shift+ArrowRight",
        CtrlA => "Ctrl+A",
        F2 => "F2",
        CtrlZ => "Ctrl+Z",
        CtrlY => "Ctrl+Y",
        CtrlB => "Ctrl+B",
        CtrlI => "Ctrl+I",
        CtrlU => "Ctrl+U",
        CtrlShift5 => "Ctrl+Shift+5",
    }
);

wire_enum!(
    /// History step.
    HistoryStep {
        Back => "back",
        Forward => "forward",
        Reload => "reload",
    }
);

wire_enum!(
    /// Action effect.
    ActionEffect {
        None => "none",
        Navigated => "navigated",
        NewTab => "new_tab",
        Dialog => "dialog",
    }
);

wire_enum!(
    /// Form control state.
    ControlState {
        Checked => "checked",
        Unchecked => "unchecked",
        Mixed => "mixed",
        Expanded => "expanded",
        Collapsed => "collapsed",
    }
);

wire_enum!(
    /// Dialog kind.
    DialogKind {
        Alert => "alert",
        Confirm => "confirm",
        Prompt => "prompt",
        BeforeUnload => "beforeunload",
    }
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn act_frames_travel_their_one_way_and_act_lists_have_their_wire_names() {
        use Direction::{DesktopToExtension as ToExt, ExtensionToDesktop as ToDesktop};
        for (wire, to_extension) in [
            ("op.prepare", true),
            ("op.prepared", false),
            ("op.commit", true),
            ("op.cancel", true),
            ("consent.request", true),
            ("consent.answer", false),
        ] {
            let t = FrameType::from_wire(wire).unwrap_or(FrameType::Bye);
            assert_eq!(t.as_str(), wire);
            assert_eq!(t.travels(ToExt), to_extension, "{wire}");
            assert_eq!(t.travels(ToDesktop), !to_extension, "{wire}");
        }
        assert_eq!(Level::from_wire("act"), Some(Level::Act));
        for kind in ["consent.pending", "action.started"] {
            assert!(EventKind::from_wire(kind).is_some(), "{kind}");
        }
        assert_eq!(ConsentAnswer::from_wire("deny"), Some(ConsentAnswer::Deny));
        assert_eq!(ConsentAnswer::from_wire("once"), Some(ConsentAnswer::Once));
        assert_eq!(ConsentAnswer::from_wire("task"), Some(ConsentAnswer::Task));
        assert_eq!(ConsentAnswer::from_wire("always"), None);
        let keys: Vec<&str> = Key::ALL.iter().map(|k| k.as_str()).collect();
        assert_eq!(
            keys,
            [
                "ArrowUp",
                "ArrowDown",
                "ArrowLeft",
                "ArrowRight",
                "Escape",
                "PageUp",
                "PageDown",
                "Home",
                "End",
                "Enter",
                "Backspace",
                "Delete",
            ]
        );
        for refused in ["Tab", "a", "Control+a", "Meta+c", " "] {
            assert_eq!(Key::from_wire(refused), None, "{refused}");
        }
        assert_eq!(MouseButton::from_wire("middle"), None);
        assert_eq!(HistoryStep::from_wire("reload"), Some(HistoryStep::Reload));
        assert_eq!(ActionKind::from_wire("delete"), Some(ActionKind::Delete));
        assert_eq!(UserStep::from_wire("grant"), Some(UserStep::Grant));
        assert_eq!(
            ActionEffect::from_wire("new_tab"),
            Some(ActionEffect::NewTab)
        );
        assert_eq!(
            DialogKind::from_wire("beforeunload"),
            Some(DialogKind::BeforeUnload)
        );
    }

    #[test]
    fn error_codes_are_unique_screaming_snake() {
        let mut seen = std::collections::BTreeSet::new();
        for code in ErrorCode::ALL {
            let text = code.as_str();
            assert!(seen.insert(text), "{text} listed twice");
            assert!(text.bytes().all(|b| b.is_ascii_uppercase() || b == b'_'));
            assert_eq!(ErrorCode::from_wire(text), Some(*code));
        }
        for required in [
            "PAIRING_NOT_STARTED",
            "BAD_MAC",
            "NO_SESSION",
            "NO_PROJECT",
            "SCREENSHOT_DISABLED",
            "SCREENSHOT_BLOCKED_BY_PII_POLICY",
            "INVALID_ARGUMENT",
            "TAB_NOT_VISIBLE",
            "CAPTURE_FAILED",
            "REDACTION_FAILED",
            "BLOCKED_BY_OTHER_EXTENSION",
            "AUDIT_UNAVAILABLE",
            "PROJECT_NOT_ACTIVE",
            "URL_NOT_FROM_PAGE",
            "BROWSE_DISABLED",
            "TAB_NOT_OPENED_BY_AGENT",
            "ACT_DISABLED",
            "ACTION_FAILED",
        ] {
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
        for kind in [
            "tab.paused",
            "tab.resumed",
            "resume",
            "site.approved",
            "site.denied",
        ] {
            assert!(EventKind::from_wire(kind).is_some(), "{kind}");
        }
        for reason in ["ended", "tabs_closed"] {
            assert!(SessionCloseReason::from_wire(reason).is_some(), "{reason}");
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
        assert!(FrameType::SessionClose.travels(Direction::DesktopToExtension));
        assert!(FrameType::SessionClose.travels(Direction::ExtensionToDesktop));
        assert!(FrameType::SessionPolicy.travels(Direction::DesktopToExtension));
        assert!(!FrameType::SessionPolicy.travels(Direction::ExtensionToDesktop));
        assert!(FrameType::SessionPages.travels(Direction::DesktopToExtension));
        assert!(!FrameType::SessionPages.travels(Direction::ExtensionToDesktop));
        assert!(FrameType::SessionPages.needs_session());
        assert_eq!(
            FrameType::from_wire("session.stop"),
            Some(FrameType::SessionStop)
        );
        assert!(FrameType::SessionStop.travels(Direction::DesktopToExtension));
        assert!(!FrameType::SessionStop.travels(Direction::ExtensionToDesktop));
        assert!(FrameType::SessionStop.needs_session());
        assert_eq!(
            FrameType::from_wire("site.request"),
            Some(FrameType::SiteRequest)
        );
        assert!(FrameType::SiteRequest.travels(Direction::DesktopToExtension));
        assert!(!FrameType::SiteRequest.travels(Direction::ExtensionToDesktop));
        assert!(FrameType::SiteRequest.needs_session());
    }

    #[test]
    fn browse_ops_modes_and_directions_have_their_wire_names() {
        for (op, wire) in [
            (Op::Navigate, "navigate"),
            (Op::OpenTab, "open_tab"),
            (Op::CloseTab, "close_tab"),
            (Op::Scroll, "scroll"),
        ] {
            assert_eq!(Op::from_wire(wire), Some(op));
        }
        assert_eq!(Level::from_wire("browse"), Some(Level::Browse));
        assert_eq!(SitesMode::from_wire("list"), Some(SitesMode::List));
        assert_eq!(SitesMode::from_wire("ask"), Some(SitesMode::Ask));
        assert_eq!(SitesMode::from_wire("always"), None);
        assert_eq!(ConsentMode::from_wire("ask"), Some(ConsentMode::Ask));
        assert_eq!(
            ConsentMode::from_wire("relaxed"),
            Some(ConsentMode::Relaxed)
        );
        assert_eq!(ConsentMode::from_wire("careful"), None);
        assert_eq!(ScrollDirection::from_wire("up"), Some(ScrollDirection::Up));
        assert_eq!(
            ScrollDirection::from_wire("down"),
            Some(ScrollDirection::Down)
        );
        assert_eq!(ScrollDirection::from_wire("left"), None);
    }
}
