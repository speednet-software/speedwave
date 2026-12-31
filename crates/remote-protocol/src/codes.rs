use speedwave_secure_channel::wire_enum;

/// Direction of a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Direction {
    /// To the server.
    ClientToServer,
    /// To the client.
    ServerToClient,
}

/// Stage of a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Stage {
    /// Before `auth.ok`, frames in plain text.
    Handshake,
    /// From `auth.ok`, sealed frames.
    Session,
}

wire_enum!(
    /// Frame type.
    FrameType {
        ClientHello => "client.hello",
        ServerHello => "server.hello",
        PairRequest => "pair.request",
        PairDone => "pair.done",
        AuthProof => "auth.proof",
        AuthConfirm => "auth.confirm",
        AuthOk => "auth.ok",
        ProjectsList => "projects.list",
        Projects => "projects",
        TabOpen => "tab.open",
        TabOpened => "tab.opened",
        TabClose => "tab.close",
        TabSubscribe => "tab.subscribe",
        TabSnapshot => "tab.snapshot",
        TabUnsubscribe => "tab.unsubscribe",
        TabEvent => "tab.event",
        TabClosed => "tab.closed",
        HistoryPage => "history.page",
        History => "history",
        MessageSend => "message.send",
        QueueSet => "queue.set",
        QueueCancel => "queue.cancel",
        TurnStop => "turn.stop",
        QuestionAnswer => "question.answer",
        ModelSet => "model.set",
        EffortSet => "effort.set",
        DeviceChanged => "device.changed",
        Ok => "ok",
        Error => "error",
        Bye => "bye",
    }
);

impl FrameType {
    /// Whether the type travels in `direction`.
    pub fn travels(self, direction: Direction) -> bool {
        match self {
            Self::Error | Self::Bye => true,
            Self::ClientHello
            | Self::PairRequest
            | Self::AuthProof
            | Self::ProjectsList
            | Self::TabOpen
            | Self::TabClose
            | Self::TabSubscribe
            | Self::TabUnsubscribe
            | Self::HistoryPage
            | Self::MessageSend
            | Self::QueueSet
            | Self::QueueCancel
            | Self::TurnStop
            | Self::QuestionAnswer
            | Self::ModelSet
            | Self::EffortSet => direction == Direction::ClientToServer,
            Self::ServerHello
            | Self::PairDone
            | Self::AuthConfirm
            | Self::AuthOk
            | Self::Projects
            | Self::TabOpened
            | Self::TabSnapshot
            | Self::TabEvent
            | Self::TabClosed
            | Self::History
            | Self::DeviceChanged
            | Self::Ok => direction == Direction::ServerToClient,
        }
    }

    /// The stage the type belongs to, `None` for a type valid in both.
    pub fn stage(self) -> Option<Stage> {
        match self {
            Self::Error | Self::Bye => None,
            Self::ClientHello
            | Self::ServerHello
            | Self::PairRequest
            | Self::PairDone
            | Self::AuthProof
            | Self::AuthConfirm => Some(Stage::Handshake),
            _ => Some(Stage::Session),
        }
    }

    /// Lowest device level that may send the type.
    pub fn required_level(self) -> Option<Level> {
        match self {
            Self::ProjectsList | Self::TabSubscribe | Self::TabUnsubscribe | Self::HistoryPage => {
                Some(Level::Read)
            }
            Self::TabOpen
            | Self::TabClose
            | Self::MessageSend
            | Self::QueueSet
            | Self::QueueCancel
            | Self::TurnStop
            | Self::QuestionAnswer
            | Self::ModelSet
            | Self::EffortSet => Some(Level::Full),
            _ => None,
        }
    }
}

wire_enum!(
    /// Error code.
    ErrorCode {
        BadFrame => "BAD_FRAME",
        FrameTooLarge => "FRAME_TOO_LARGE",
        BadTag => "BAD_TAG",
        UpdateServer => "UPDATE_SERVER",
        UpdateClient => "UPDATE_CLIENT",
        AuthFailed => "AUTH_FAILED",
        PairingUnavailable => "PAIRING_UNAVAILABLE",
        PairingRejected => "PAIRING_REJECTED",
        PairingExpired => "PAIRING_EXPIRED",
        PairingLimitReached => "PAIRING_LIMIT_REACHED",
        PermissionDenied => "PERMISSION_DENIED",
        ProjectNotFound => "PROJECT_NOT_FOUND",
        TabNotFound => "TAB_NOT_FOUND",
        TabLimitReached => "TAB_LIMIT_REACHED",
        NoSession => "NO_SESSION",
        SessionBusy => "SESSION_BUSY",
        QuestionNotFound => "QUESTION_NOT_FOUND",
        QuestionAlreadyAnswered => "QUESTION_ALREADY_ANSWERED",
        InvalidArgument => "INVALID_ARGUMENT",
        Internal => "INTERNAL",
    }
);

wire_enum!(
    /// Kind of a turn event.
    EventKind {
        TurnStarted => "turn.started",
        UserMessage => "user.message",
        Text => "text",
        Thinking => "thinking",
        ToolStarted => "tool.started",
        ToolInput => "tool.input",
        ToolResult => "tool.result",
        QuestionAsked => "question.asked",
        QuestionAnswered => "question.answered",
        QueueChanged => "queue.changed",
        SessionChanged => "session.changed",
        TurnError => "turn.error",
        TurnEnded => "turn.ended",
    }
);

wire_enum!(
    /// Reason of a `bye` frame.
    ByeReason {
        Shutdown => "shutdown",
        Revoked => "revoked",
        Policy => "policy",
        Update => "update",
        AuthFailed => "auth_failed",
    }
);

wire_enum!(
    /// Device level.
    Level {
        Read => "read",
        Full => "full",
    }
);

wire_enum!(
    /// Kind of device.
    DeviceKind {
        Phone => "phone",
        Tablet => "tablet",
        Other => "other",
    }
);

wire_enum!(
    /// Mode of a connection.
    HelloMode {
        Pair => "pair",
        Auth => "auth",
    }
);

wire_enum!(
    /// Pairing method.
    PairMethod {
        Qr => "qr",
    }
);

wire_enum!(
    /// Kind of a QR code.
    QrKind {
        Pair => "pair",
        Locate => "locate",
    }
);

wire_enum!(
    /// State of a turn.
    TurnState {
        Idle => "idle",
        Running => "running",
        WaitingAnswer => "waiting_answer",
    }
);

wire_enum!(
    /// Origin of a turn.
    TurnOrigin {
        User => "user",
        Scheduled => "scheduled",
        TaskNotification => "task_notification",
    }
);

wire_enum!(
    /// Author of a message.
    Role {
        User => "user",
        Assistant => "assistant",
    }
);

wire_enum!(
    /// Where a question was answered.
    AnsweredOn {
        Desktop => "desktop",
        Device => "device",
    }
);

wire_enum!(
    /// Type of a message block.
    BlockKind {
        Text => "text",
        Thinking => "thinking",
        Tool => "tool",
        Image => "image",
    }
);

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test code asserts via unwrap")]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    const CLIENT_TO_SERVER: [&str; 16] = [
        "client.hello",
        "pair.request",
        "auth.proof",
        "projects.list",
        "tab.open",
        "tab.close",
        "tab.subscribe",
        "tab.unsubscribe",
        "history.page",
        "message.send",
        "queue.set",
        "queue.cancel",
        "turn.stop",
        "question.answer",
        "model.set",
        "effort.set",
    ];

    #[test]
    fn frame_types_have_the_wire_names_of_the_table() {
        let names: Vec<&str> = FrameType::ALL.iter().map(|t| t.as_str()).collect();
        assert_eq!(
            names,
            [
                "client.hello",
                "server.hello",
                "pair.request",
                "pair.done",
                "auth.proof",
                "auth.confirm",
                "auth.ok",
                "projects.list",
                "projects",
                "tab.open",
                "tab.opened",
                "tab.close",
                "tab.subscribe",
                "tab.snapshot",
                "tab.unsubscribe",
                "tab.event",
                "tab.closed",
                "history.page",
                "history",
                "message.send",
                "queue.set",
                "queue.cancel",
                "turn.stop",
                "question.answer",
                "model.set",
                "effort.set",
                "device.changed",
                "ok",
                "error",
                "bye",
            ]
        );
        for t in FrameType::ALL {
            assert_eq!(FrameType::from_wire(t.as_str()), Some(*t));
        }
        assert_eq!(FrameType::from_wire("Client.Hello"), None);
        assert_eq!(FrameType::from_wire("ping"), None);
    }

    #[test]
    fn every_type_travels_one_way_except_error_and_bye() {
        for t in FrameType::ALL {
            let to_server = t.travels(Direction::ClientToServer);
            let to_client = t.travels(Direction::ServerToClient);
            let both = matches!(t, FrameType::Error | FrameType::Bye);
            assert_eq!(to_server && to_client, both, "{t}");
            assert!(to_server || to_client, "{t}");
            assert_eq!(
                to_server && !both,
                CLIENT_TO_SERVER.contains(&t.as_str()),
                "{t}"
            );
        }
    }

    #[test]
    fn the_stage_follows_auth_ok_and_error_and_bye_have_none() {
        for name in [
            "client.hello",
            "server.hello",
            "pair.request",
            "pair.done",
            "auth.proof",
            "auth.confirm",
        ] {
            let t = FrameType::from_wire(name).unwrap();
            assert_eq!(t.stage(), Some(Stage::Handshake), "{name}");
        }
        for t in [FrameType::Error, FrameType::Bye] {
            assert_eq!(t.stage(), None);
        }
        assert_eq!(FrameType::AuthOk.stage(), Some(Stage::Session));
        assert_eq!(FrameType::Ok.stage(), Some(Stage::Session));
        assert_eq!(FrameType::TabEvent.stage(), Some(Stage::Session));
        let handshake = FrameType::ALL
            .iter()
            .filter(|t| t.stage() == Some(Stage::Handshake))
            .count();
        assert_eq!(handshake, 6);
    }

    #[test]
    fn required_levels_match_the_table() {
        let read = [
            FrameType::ProjectsList,
            FrameType::TabSubscribe,
            FrameType::TabUnsubscribe,
            FrameType::HistoryPage,
        ];
        let full = [
            FrameType::TabOpen,
            FrameType::TabClose,
            FrameType::MessageSend,
            FrameType::QueueSet,
            FrameType::QueueCancel,
            FrameType::TurnStop,
            FrameType::QuestionAnswer,
            FrameType::ModelSet,
            FrameType::EffortSet,
        ];
        for t in FrameType::ALL {
            let expected = if read.contains(t) {
                Some(Level::Read)
            } else if full.contains(t) {
                Some(Level::Full)
            } else {
                None
            };
            assert_eq!(t.required_level(), expected, "{t}");
        }
    }

    #[test]
    fn a_level_is_required_only_for_session_requests_of_the_client() {
        for t in FrameType::ALL {
            if t.required_level().is_some() {
                assert!(t.travels(Direction::ClientToServer), "{t}");
                assert_eq!(t.stage(), Some(Stage::Session), "{t}");
            }
        }
        for name in CLIENT_TO_SERVER {
            let t = FrameType::from_wire(name).unwrap();
            let handshake = t.stage() == Some(Stage::Handshake);
            assert_eq!(t.required_level().is_some(), !handshake, "{name}");
        }
    }

    #[test]
    fn error_codes_are_unique_screaming_snake() {
        let mut seen = BTreeSet::new();
        for code in ErrorCode::ALL {
            let text = code.as_str();
            assert!(seen.insert(text), "{text} listed twice");
            assert!(text.bytes().all(|b| b.is_ascii_uppercase() || b == b'_'));
            assert_eq!(ErrorCode::from_wire(text), Some(*code));
        }
        assert_eq!(ErrorCode::ALL.len(), 20);
        for required in [
            "BAD_FRAME",
            "FRAME_TOO_LARGE",
            "BAD_TAG",
            "UPDATE_SERVER",
            "UPDATE_CLIENT",
            "AUTH_FAILED",
            "PAIRING_UNAVAILABLE",
            "PAIRING_REJECTED",
            "PAIRING_EXPIRED",
            "PAIRING_LIMIT_REACHED",
            "PERMISSION_DENIED",
            "PROJECT_NOT_FOUND",
            "TAB_NOT_FOUND",
            "TAB_LIMIT_REACHED",
            "NO_SESSION",
            "SESSION_BUSY",
            "QUESTION_NOT_FOUND",
            "QUESTION_ALREADY_ANSWERED",
            "INVALID_ARGUMENT",
            "INTERNAL",
        ] {
            assert!(ErrorCode::from_wire(required).is_some(), "{required}");
        }
        assert_eq!(
            ErrorCode::from_wire("PAIRING_LIMIT_REACHED"),
            Some(ErrorCode::PairingLimitReached)
        );
        assert_eq!(ErrorCode::from_wire("bad_frame"), None);
        assert_eq!(ErrorCode::from_wire("BAD_FRAME "), None);
    }

    #[test]
    fn event_kinds_are_the_thirteen_of_a_turn() {
        let names: Vec<&str> = EventKind::ALL.iter().map(|k| k.as_str()).collect();
        assert_eq!(
            names,
            [
                "turn.started",
                "user.message",
                "text",
                "thinking",
                "tool.started",
                "tool.input",
                "tool.result",
                "question.asked",
                "question.answered",
                "queue.changed",
                "session.changed",
                "turn.error",
                "turn.ended",
            ]
        );
    }

    #[test]
    fn small_closed_lists_have_their_wire_names() {
        fn wires<T: Copy>(all: &[T], name: fn(T) -> &'static str) -> Vec<&'static str> {
            all.iter().map(|v| name(*v)).collect()
        }
        assert_eq!(
            wires(ByeReason::ALL, ByeReason::as_str),
            ["shutdown", "revoked", "policy", "update", "auth_failed"]
        );
        assert_eq!(wires(Level::ALL, Level::as_str), ["read", "full"]);
        assert_eq!(
            wires(DeviceKind::ALL, DeviceKind::as_str),
            ["phone", "tablet", "other"]
        );
        assert_eq!(wires(HelloMode::ALL, HelloMode::as_str), ["pair", "auth"]);
        assert_eq!(wires(PairMethod::ALL, PairMethod::as_str), ["qr"]);
        assert_eq!(wires(QrKind::ALL, QrKind::as_str), ["pair", "locate"]);
        assert_eq!(
            wires(TurnState::ALL, TurnState::as_str),
            ["idle", "running", "waiting_answer"]
        );
        assert_eq!(
            wires(TurnOrigin::ALL, TurnOrigin::as_str),
            ["user", "scheduled", "task_notification"]
        );
        assert_eq!(wires(Role::ALL, Role::as_str), ["user", "assistant"]);
        assert_eq!(
            wires(AnsweredOn::ALL, AnsweredOn::as_str),
            ["desktop", "device"]
        );
        assert_eq!(
            wires(BlockKind::ALL, BlockKind::as_str),
            ["text", "thinking", "tool", "image"]
        );
    }

    #[test]
    fn levels_are_ordered_read_below_full() {
        assert!(Level::Read < Level::Full);
    }

    #[test]
    fn every_closed_enum_round_trips_through_json_and_refuses_the_unknown() {
        for code in ErrorCode::ALL {
            let json = serde_json::to_string(code).unwrap();
            assert_eq!(serde_json::from_str::<ErrorCode>(&json).ok(), Some(*code));
        }
        for kind in EventKind::ALL {
            let json = serde_json::to_string(kind).unwrap();
            assert_eq!(serde_json::from_str::<EventKind>(&json).ok(), Some(*kind));
        }
        for t in FrameType::ALL {
            let json = serde_json::to_string(t).unwrap();
            assert_eq!(serde_json::from_str::<FrameType>(&json).ok(), Some(*t));
        }
        assert!(serde_json::from_str::<EventKind>("\"tab.unknown\"").is_err());
        assert!(serde_json::from_str::<ErrorCode>("\"bad_frame\"").is_err());
        assert!(serde_json::from_str::<Level>("\"admin\"").is_err());
        assert!(serde_json::from_str::<PairMethod>("\"code\"").is_err());
        assert!(serde_json::from_str::<Role>("1").is_err());
    }
}
