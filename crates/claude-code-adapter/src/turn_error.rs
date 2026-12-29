use speedwave_harness_protocol::TurnErrorKind;

pub(crate) fn classify_turn_error(code: &str) -> Option<TurnErrorKind> {
    match code {
        "authentication_failed" => Some(TurnErrorKind::AuthenticationFailed),
        _ => None,
    }
}
