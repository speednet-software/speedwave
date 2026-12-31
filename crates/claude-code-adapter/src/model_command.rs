use crate::model_tracker::SYNTHETIC_MODEL;
use serde_json::Value;
use speedwave_harness_protocol::{
    parse_control_command, AdapterMessage, WireContentBlock, MAX_MODEL_LEN,
};

const SWITCHED_PREFIX: &str = "Set model to ";
const MODEL_COMMAND: &str = "model";

#[derive(Default)]
enum Stage {
    #[default]
    Idle,
    Written(String),
    Running(String),
}

#[derive(Default)]
pub(crate) struct TypedModelCommand {
    stage: Stage,
}

impl TypedModelCommand {
    pub(crate) fn written(&mut self, blocks: &[WireContentBlock]) {
        if let [WireContentBlock::Text { text }] = blocks {
            if let Some((MODEL_COMMAND, model)) = parse_control_command(text) {
                self.stage = Stage::Written(model.to_string());
            }
        }
    }

    pub(crate) fn answer(&mut self, line: &Value) -> Option<AdapterMessage> {
        if line["type"] == "system" && line["subtype"] == "init" {
            self.start();
            None
        } else {
            let text = synthetic_text(line)?;
            self.take_running().and_then(|model| answer_of(model, text))
        }
    }

    fn start(&mut self) {
        self.stage = match std::mem::take(&mut self.stage) {
            Stage::Written(model) => Stage::Running(model),
            other => other,
        };
    }

    fn take_running(&mut self) -> Option<String> {
        match std::mem::take(&mut self.stage) {
            Stage::Running(model) => Some(model),
            other => {
                self.stage = other;
                None
            }
        }
    }
}

fn synthetic_text(line: &Value) -> Option<String> {
    if line["type"] != "assistant" || line["message"]["model"] != SYNTHETIC_MODEL {
        return None;
    }
    let text = line["message"]["content"]
        .as_array()?
        .iter()
        .filter_map(|block| block["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    (!text.is_empty()).then_some(text)
}

fn answer_of(model: String, text: String) -> Option<AdapterMessage> {
    if !text.starts_with(SWITCHED_PREFIX) {
        Some(AdapterMessage::ModelCommandRefused { reason: text })
    } else if model.len() <= MAX_MODEL_LEN {
        Some(AdapterMessage::ModelCommandAccepted { model })
    } else {
        None
    }
}

#[cfg(test)]
mod tests;
