use super::*;

#[test]
fn listing_commands_is_unavailable() {
    assert_eq!(
        list_commands().err().map(|e| e.code),
        Some(OperationErrorCode::Unavailable)
    );
}

#[test]
fn exporting_history_is_unavailable() {
    assert_eq!(
        export_history("t").err().map(|e| e.code),
        Some(OperationErrorCode::Unavailable)
    );
}
