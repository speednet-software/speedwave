use serde_json::Value;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Tokens {
    pub input: u64,
    pub output: u64,
    pub reasoning: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ServerError {
    pub message: String,
    pub status: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ServerEvent {
    TextDelta {
        session: String,
        message: String,
        delta: String,
    },
    ReasoningDelta {
        session: String,
        message: String,
        delta: String,
    },
    ToolInputStarted {
        session: String,
        id: String,
        name: String,
    },
    ToolInputDelta {
        session: String,
        id: String,
        delta: String,
    },
    ToolCalled {
        session: String,
        id: String,
        input: Value,
    },
    ToolSucceeded {
        session: String,
        id: String,
        text: String,
    },
    ToolFailed {
        session: String,
        id: String,
        message: String,
    },
    StepEnded {
        session: String,
        message: String,
        tokens: Tokens,
    },
    StepFailed {
        session: String,
        error: ServerError,
    },
    ExecutionSucceeded {
        session: String,
    },
    ExecutionFailed {
        session: String,
        error: Option<ServerError>,
    },
    ExecutionInterrupted {
        session: String,
    },
    Idle {
        session: String,
    },
    PermissionAsked {
        session: String,
        id: String,
        action: String,
    },
}

impl ServerEvent {
    pub(crate) fn session(&self) -> &str {
        match self {
            Self::TextDelta { session, .. }
            | Self::ReasoningDelta { session, .. }
            | Self::ToolInputStarted { session, .. }
            | Self::ToolInputDelta { session, .. }
            | Self::ToolCalled { session, .. }
            | Self::ToolSucceeded { session, .. }
            | Self::ToolFailed { session, .. }
            | Self::StepEnded { session, .. }
            | Self::StepFailed { session, .. }
            | Self::ExecutionSucceeded { session }
            | Self::ExecutionFailed { session, .. }
            | Self::ExecutionInterrupted { session }
            | Self::Idle { session }
            | Self::PermissionAsked { session, .. } => session,
        }
    }
}

pub(crate) fn parse_event(frame: &str) -> Option<ServerEvent> {
    let envelope: Value = serde_json::from_str(frame).ok()?;
    let kind = envelope.get("type")?.as_str()?;
    let data = envelope.get("data")?;
    let session = text(data, "sessionID")?;
    let event = match kind {
        "session.text.delta" => ServerEvent::TextDelta {
            message: text(data, "assistantMessageID")?,
            delta: text(data, "delta")?,
            session,
        },
        "session.reasoning.delta" => ServerEvent::ReasoningDelta {
            message: text(data, "assistantMessageID")?,
            delta: text(data, "delta")?,
            session,
        },
        "session.tool.input.started" => ServerEvent::ToolInputStarted {
            id: text(data, "id")?,
            name: text(data, "name")?,
            session,
        },
        "session.tool.input.delta" => ServerEvent::ToolInputDelta {
            id: text(data, "id")?,
            delta: text(data, "delta")?,
            session,
        },
        "session.tool.called" => ServerEvent::ToolCalled {
            id: text(data, "id")?,
            input: data.get("input").cloned().unwrap_or(Value::Null),
            session,
        },
        "session.tool.success" => ServerEvent::ToolSucceeded {
            id: text(data, "id")?,
            text: content_text(data.get("content")),
            session,
        },
        "session.tool.failed" => ServerEvent::ToolFailed {
            id: text(data, "id")?,
            message: data
                .get("error")
                .and_then(parse_error)
                .map(|e| e.message)
                .unwrap_or_default(),
            session,
        },
        "session.step.ended" => ServerEvent::StepEnded {
            message: text(data, "assistantMessageID")?,
            tokens: parse_tokens(data.get("tokens")),
            session,
        },
        "session.step.failed" => ServerEvent::StepFailed {
            error: data.get("error").and_then(parse_error)?,
            session,
        },
        "session.execution.succeeded" => ServerEvent::ExecutionSucceeded { session },
        "session.execution.failed" => ServerEvent::ExecutionFailed {
            error: data.get("error").and_then(parse_error),
            session,
        },
        "session.execution.interrupted" => ServerEvent::ExecutionInterrupted { session },
        "session.idle" => ServerEvent::Idle { session },
        "permission.asked" => ServerEvent::PermissionAsked {
            id: text(data, "id")?,
            action: text(data, "action")?,
            session,
        },
        _ => return None,
    };
    Some(event)
}

pub(crate) fn parse_tokens(value: Option<&Value>) -> Tokens {
    let number = |v: Option<&Value>| v.and_then(Value::as_u64).unwrap_or(0);
    let Some(tokens) = value else {
        return Tokens::default();
    };
    Tokens {
        input: number(tokens.get("input")),
        output: number(tokens.get("output")),
        reasoning: number(tokens.get("reasoning")),
        cache_read: number(tokens.pointer("/cache/read")),
        cache_write: number(tokens.pointer("/cache/write")),
    }
}

pub(crate) fn parse_error(value: &Value) -> Option<ServerError> {
    let message = value.get("message")?.as_str()?.to_string();
    Some(ServerError {
        message,
        status: value.get("status").and_then(Value::as_u64),
    })
}

pub(crate) fn content_text(content: Option<&Value>) -> String {
    let parts = content.and_then(Value::as_array).into_iter().flatten();
    parts
        .map(|part| match part.get("type").and_then(Value::as_str) {
            Some("text") => part
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            _ => format!(
                "[file {}]",
                part.get("name")
                    .and_then(Value::as_str)
                    .or_else(|| part.get("mime").and_then(Value::as_str))
                    .unwrap_or("attachment")
            ),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn text(data: &Value, key: &str) -> Option<String> {
    data.get(key)?.as_str().map(str::to_string)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn frame(kind: &str, data: Value) -> String {
        json!({"id": "evt_1", "created": 1, "type": kind, "location": {"directory": "/w"}, "data": data})
            .to_string()
    }

    #[test]
    fn a_text_delta_carries_its_message_and_text() {
        let event = parse_event(&frame(
            "session.text.delta",
            json!({"sessionID": "ses_1", "assistantMessageID": "msg_2", "ordinal": 0, "delta": "Hi"}),
        ));

        assert_eq!(
            event,
            Some(ServerEvent::TextDelta {
                session: "ses_1".into(),
                message: "msg_2".into(),
                delta: "Hi".into()
            })
        );
    }

    #[test]
    fn tool_events_carry_the_input_and_the_joined_result_text() {
        let called = parse_event(&frame(
            "session.tool.called",
            json!({"sessionID": "ses_1", "assistantMessageID": "m", "id": "t1", "input": {"command": "ls"}, "executed": true}),
        ));
        let success = parse_event(&frame(
            "session.tool.success",
            json!({"sessionID": "ses_1", "assistantMessageID": "m", "id": "t1",
                   "content": [{"type": "text", "text": "a"}, {"type": "file", "uri": "u", "mime": "image/png", "name": "x.png"}]}),
        ));

        assert_eq!(
            called,
            Some(ServerEvent::ToolCalled {
                session: "ses_1".into(),
                id: "t1".into(),
                input: json!({"command": "ls"})
            })
        );
        assert_eq!(
            success,
            Some(ServerEvent::ToolSucceeded {
                session: "ses_1".into(),
                id: "t1".into(),
                text: "a\n[file x.png]".into()
            })
        );
    }

    #[test]
    fn a_step_end_carries_the_token_counts() {
        let event = parse_event(&frame(
            "session.step.ended",
            json!({"sessionID": "s", "assistantMessageID": "m", "finish": "stop", "cost": 0.5,
                   "tokens": {"input": 10, "output": 20, "reasoning": 3, "cache": {"read": 4, "write": 5}}}),
        ));

        assert_eq!(
            event,
            Some(ServerEvent::StepEnded {
                session: "s".into(),
                message: "m".into(),
                tokens: Tokens {
                    input: 10,
                    output: 20,
                    reasoning: 3,
                    cache_read: 4,
                    cache_write: 5
                }
            })
        );
    }

    #[test]
    fn the_end_of_run_events_and_permission_requests_are_recognised() {
        let failed = parse_event(&frame(
            "session.execution.failed",
            json!({"sessionID": "s", "error": {"type": "api", "message": "denied", "status": 401}}),
        ));

        assert_eq!(
            failed,
            Some(ServerEvent::ExecutionFailed {
                session: "s".into(),
                error: Some(ServerError {
                    message: "denied".into(),
                    status: Some(401)
                })
            })
        );
        assert!(matches!(
            parse_event(&frame("session.idle", json!({"sessionID": "s"}))),
            Some(ServerEvent::Idle { .. })
        ));
        assert!(matches!(
            parse_event(&frame(
                "permission.asked",
                json!({"id": "per_1", "sessionID": "s", "action": "read", "resources": ["/w/.env"]})
            )),
            Some(ServerEvent::PermissionAsked { .. })
        ));
    }

    #[test]
    fn unknown_malformed_or_incomplete_frames_are_ignored() {
        assert_eq!(
            parse_event(&frame("session.created", json!({"sessionID": "s"}))),
            None
        );
        assert_eq!(parse_event("not json"), None);
        assert_eq!(
            parse_event(&frame("session.text.delta", json!({"sessionID": "s"}))),
            None
        );
        assert_eq!(
            parse_event(&json!({"type": "session.idle"}).to_string()),
            None
        );
    }
}
