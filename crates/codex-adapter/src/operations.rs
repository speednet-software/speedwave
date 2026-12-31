use speedwave_harness_protocol::{CommandInfo, HistoryMessage, OperationError, OperationErrorCode};

const UNAVAILABLE: &str = "the Codex adapter does not provide this yet";

pub(crate) fn list_commands() -> Result<Vec<CommandInfo>, OperationError> {
    Err(unavailable())
}

pub(crate) fn export_history(_session_id: &str) -> Result<Vec<HistoryMessage>, OperationError> {
    Err(unavailable())
}

fn unavailable() -> OperationError {
    OperationError {
        code: OperationErrorCode::Unavailable,
        message: UNAVAILABLE.to_string(),
    }
}

#[cfg(test)]
mod tests;
