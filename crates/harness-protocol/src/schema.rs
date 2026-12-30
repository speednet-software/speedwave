use schemars::generate::SchemaSettings;
use schemars::JsonSchema;
use serde_json::{json, Value};

use crate::consts::{
    MAX_ANSWER_BYTES, MAX_COMMANDS, MAX_EFFORT_LEN, MAX_ERROR_MESSAGE_BYTES, MAX_HISTORY_MESSAGES,
    MAX_ID_LEN, MAX_LAUNCH_ARGS, MAX_LAUNCH_ARG_BYTES, MAX_LAUNCH_SETTINGS_BYTES, MAX_LINE_BYTES,
    MAX_MODEL_LEN, MAX_OPTIONS, MAX_QUESTIONS, MAX_USER_BLOCKS, MAX_USER_MESSAGE_BYTES,
    MAX_WORKFLOW_ENTRIES, MAX_WORKING_DIR_LEN, PROTOCOL_VERSION,
};
use crate::to_adapter::CoreMessage;
use crate::to_core::AdapterMessage;

#[derive(JsonSchema)]
struct Messages {
    #[schemars(rename = "adapter_to_core")]
    _adapter_to_core: AdapterMessage,
    #[schemars(rename = "core_to_adapter")]
    _core_to_adapter: CoreMessage,
}

/// JSON Schema of the protocol: both message directions and the limits the core enforces.
pub fn protocol_schema() -> Value {
    let generator = SchemaSettings::draft2020_12().into_generator();
    let mut root = generator.into_root_schema_for::<Messages>().to_value();
    if let Value::Object(object) = &mut root {
        object.insert("title".into(), "Speedwave harness protocol".into());
        object.insert("x-protocol-version".into(), PROTOCOL_VERSION.into());
        object.insert(
            "x-limits".into(),
            json!({
                "max_line_bytes": MAX_LINE_BYTES,
                "max_id_len": MAX_ID_LEN,
                "max_model_len": MAX_MODEL_LEN,
                "max_effort_len": MAX_EFFORT_LEN,
                "max_working_dir_len": MAX_WORKING_DIR_LEN,
                "max_user_message_bytes": MAX_USER_MESSAGE_BYTES,
                "max_user_blocks": MAX_USER_BLOCKS,
                "max_answer_bytes": MAX_ANSWER_BYTES,
                "max_questions": MAX_QUESTIONS,
                "max_options": MAX_OPTIONS,
                "max_commands": MAX_COMMANDS,
                "max_history_messages": MAX_HISTORY_MESSAGES,
                "max_workflow_entries": MAX_WORKFLOW_ENTRIES,
                "max_launch_args": MAX_LAUNCH_ARGS,
                "max_launch_arg_bytes": MAX_LAUNCH_ARG_BYTES,
                "max_launch_settings_bytes": MAX_LAUNCH_SETTINGS_BYTES,
                "max_error_message_bytes": MAX_ERROR_MESSAGE_BYTES,
            }),
        );
    }
    root
}
