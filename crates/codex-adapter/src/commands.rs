use crate::cap::capped;
use serde_json::Value;
use speedwave_harness_protocol::{CommandInfo, CommandKind};

pub(crate) fn commands_of(result: &Value) -> Vec<CommandInfo> {
    let mut commands: Vec<CommandInfo> = Vec::new();
    for entry in result["data"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
    {
        for skill in entry["skills"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
        {
            let Some(name) = skill["name"].as_str().filter(|n| !n.is_empty()) else {
                continue;
            };
            if skill["enabled"].as_bool() == Some(false) || commands.iter().any(|c| c.name == name)
            {
                continue;
            }
            let plugin = skill["pluginId"].as_str().map(str::to_string);
            let description = skill["interface"]["shortDescription"]
                .as_str()
                .or_else(|| skill["shortDescription"].as_str())
                .or_else(|| skill["description"].as_str())
                .filter(|d| !d.is_empty());
            commands.push(CommandInfo {
                name: name.to_string(),
                description: description.map(|d| capped(d.to_string())),
                argument_hint: None,
                kind: if plugin.is_some() {
                    CommandKind::Plugin
                } else {
                    CommandKind::Skill
                },
                plugin,
            });
        }
    }
    commands
}
