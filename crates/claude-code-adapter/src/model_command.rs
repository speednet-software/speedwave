use serde_json::Value;
use speedwave_harness_protocol::WireContentBlock;

const SYNTHETIC_MODEL: &str = "<synthetic>";
const SWITCHED_PREFIX: &str = "Set model to ";
const MODEL_COMMAND: &str = "/model ";

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Stage {
    #[default]
    Idle,
    Written,
    Running,
}

#[derive(Default)]
pub(crate) struct TypedModelCommand {
    stage: Stage,
}

impl TypedModelCommand {
    pub(crate) fn written(&mut self, blocks: &[WireContentBlock]) {
        if let [WireContentBlock::Text { text }] = blocks {
            if is_model_command(text) {
                self.stage = Stage::Written;
            }
        }
    }

    pub(crate) fn refusal(&mut self, line: &Value) -> Option<String> {
        if line["type"] == "system" && line["subtype"] == "init" {
            if self.stage == Stage::Written {
                self.stage = Stage::Running;
            }
            None
        } else {
            self.refused_text(line)
        }
    }

    fn refused_text(&mut self, line: &Value) -> Option<String> {
        if line["type"] != "assistant" || line["message"]["model"] != SYNTHETIC_MODEL {
            return None;
        }
        let text = line["message"]["content"]
            .as_array()?
            .iter()
            .filter_map(|block| block["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let refused = !text.is_empty() && self.stage == Stage::Running;
        if refused {
            self.stage = Stage::Idle;
        }
        (refused && !text.starts_with(SWITCHED_PREFIX)).then_some(text)
    }
}

fn is_model_command(text: &str) -> bool {
    let argument = text.trim().strip_prefix(MODEL_COMMAND).map(str::trim_start);
    argument.is_some_and(|a| !a.is_empty() && !a.contains(char::is_whitespace))
}

#[cfg(test)]
mod tests;
