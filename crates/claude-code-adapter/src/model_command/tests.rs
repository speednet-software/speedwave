use super::*;
use serde_json::json;

fn text(text: &str) -> Vec<WireContentBlock> {
    vec![WireContentBlock::Text {
        text: text.to_string(),
    }]
}

fn init() -> Value {
    json!({"type": "system", "subtype": "init", "model": "opus"})
}

fn synthetic(text: &str) -> Value {
    json!({
        "type": "assistant",
        "message": {"model": "<synthetic>", "content": [{"type": "text", "text": text}]}
    })
}

fn refused(reason: &str) -> Option<AdapterMessage> {
    Some(AdapterMessage::ModelCommandRefused {
        reason: reason.to_string(),
    })
}

fn typed(command: &str) -> TypedModelCommand {
    let mut tracker = TypedModelCommand::default();
    tracker.written(&text(command));
    tracker
}

#[test]
fn a_synthetic_reply_that_confirms_the_switch_accepts_the_model_the_command_named() {
    for command in ["/model opus", "/model\nopus"] {
        let mut tracker = typed(command);
        tracker.answer(&init());

        assert_eq!(
            tracker.answer(&synthetic("Set model to `Opus 5.5` for this session only")),
            Some(AdapterMessage::ModelCommandAccepted {
                model: "opus".to_string()
            })
        );
    }
}

#[test]
fn the_reply_counts_only_after_the_command_started_running() {
    let mut tracker = typed("/model nonsense");

    assert_eq!(
        tracker.answer(&synthetic("Model 'nonsense' not found")),
        None
    );
}

#[test]
fn only_one_reply_is_taken_for_each_typed_command() {
    let mut tracker = typed("/model nonsense");
    tracker.answer(&init());
    tracker.answer(&synthetic("first"));

    assert_eq!(tracker.answer(&synthetic("second")), None);
}

#[test]
fn a_synthetic_reply_without_a_typed_command_is_no_answer() {
    let mut tracker = TypedModelCommand::default();

    tracker.answer(&init());

    assert_eq!(tracker.answer(&synthetic("anything")), None);
}

#[test]
fn an_empty_synthetic_reply_keeps_the_command_waiting_for_its_reply() {
    let mut tracker = typed("/model nonsense");
    tracker.answer(&init());

    assert_eq!(tracker.answer(&synthetic("")), None);
    assert_eq!(tracker.answer(&synthetic("refused")), refused("refused"));
}

#[test]
fn a_reply_of_a_real_model_is_no_answer() {
    let mut tracker = typed("/model nonsense");
    tracker.answer(&init());
    let line = json!({
        "type": "assistant",
        "message": {"model": "opus", "content": [{"type": "text", "text": "hello"}]}
    });

    assert_eq!(tracker.answer(&line), None);
}

#[test]
fn only_a_model_command_with_one_argument_is_tracked() {
    for message in [
        "/model",
        "/model ",
        "/model a b",
        "model x",
        "hello /model x",
        "/rename x",
    ] {
        let mut tracker = typed(message);
        tracker.answer(&init());

        assert_eq!(tracker.answer(&synthetic("reply")), None, "{message}");
    }
}

#[test]
fn a_message_of_several_blocks_is_not_tracked() {
    let mut tracker = TypedModelCommand::default();
    let blocks = vec![
        WireContentBlock::Text {
            text: "/model x".to_string(),
        },
        WireContentBlock::Text {
            text: "more".to_string(),
        },
    ];
    tracker.written(&blocks);
    tracker.answer(&init());

    assert_eq!(tracker.answer(&synthetic("reply")), None);
}
