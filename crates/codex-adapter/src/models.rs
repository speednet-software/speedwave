use serde_json::{json, Value};

struct Model {
    id: &'static str,
    name: &'static str,
    description: &'static str,
    efforts: &'static [&'static str],
}

const MODELS: &[Model] = &[
    Model {
        id: "gpt-6.3-astra",
        name: "GPT-6.3-Astra",
        description: "Our most capable and intuitive model.",
        efforts: &[
            "low",
            "medium",
            "high",
            "xhigh",
            "max",
            "ultra",
            "persistent",
        ],
    },
    Model {
        id: "gpt-6.2-sol",
        name: "GPT-6.2-Sol",
        description: "Fast, go-to model for coding and everyday work.",
        efforts: &["low", "medium", "high", "xhigh", "max", "ultra"],
    },
    Model {
        id: "gpt-6.2-astra",
        name: "GPT-6.2-Astra",
        description: "Previous generation model for complex coding and professional work.",
        efforts: &["low", "medium", "high", "xhigh", "max", "ultra"],
    },
    Model {
        id: "gpt-6.1-terra",
        name: "GPT-6.1 Terra",
        description: "Efficient model that excels at visual understanding and computer use.",
        efforts: &["low", "medium", "high", "xhigh", "max", "ultra"],
    },
    Model {
        id: "gpt-6.1-sol",
        name: "GPT-6.1-Sol",
        description: "Previous generation model for coding and everyday work.",
        efforts: &["low", "medium", "high", "xhigh", "max", "ultra"],
    },
    Model {
        id: "gpt-6-astra",
        name: "GPT-6-Astra",
        description: "Previous generation model for complex coding and professional work.",
        efforts: &["low", "medium", "high", "xhigh", "max", "ultra"],
    },
    Model {
        id: "gpt-6-sol",
        name: "GPT-6-Sol",
        description: "Legacy model for coding and everyday work.",
        efforts: &["low", "medium", "high", "xhigh", "max", "ultra"],
    },
    Model {
        id: "gpt-6-luna",
        name: "GPT-6-Luna",
        description: "Fast and affordable model for easier tasks.",
        efforts: &["low", "medium", "high", "xhigh", "max"],
    },
    Model {
        id: "gpt-5.6-sol",
        name: "GPT-5.6-Sol",
        description: "Legacy model for coding and everyday work.",
        efforts: &["low", "medium", "high", "xhigh", "max", "ultra"],
    },
    Model {
        id: "gpt-5.6-terra",
        name: "GPT-5.6-Terra",
        description: "Legacy balanced model for agentic coding.",
        efforts: &["low", "medium", "high", "xhigh", "max", "ultra"],
    },
    Model {
        id: "gpt-5.6-luna",
        name: "GPT-5.6-Luna",
        description: "Legacy fast model for simpler tasks.",
        efforts: &["low", "medium", "high", "xhigh", "max"],
    },
    Model {
        id: "gpt-5.5",
        name: "GPT-5.5",
        description: "Legacy coding model.",
        efforts: &["low", "medium", "high", "xhigh"],
    },
];

pub(crate) fn session_info() -> Value {
    let rows: Vec<Value> = MODELS
        .iter()
        .map(|model| {
            json!({
                "value": model.id,
                "displayName": model.name,
                "description": model.description,
                "supportsEffort": !model.efforts.is_empty(),
                "supportedEffortLevels": model.efforts,
            })
        })
        .collect();
    json!({ "models": rows, "account": {} })
}
