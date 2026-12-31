use crate::cap::{capped, safe_id};
use serde_json::{json, Value};
use speedwave_harness_protocol::{NormalizedToolInput, TodoItem, ToolKind};

pub(crate) struct ToolCall {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) kind: ToolKind,
    pub(crate) input: NormalizedToolInput,
}

pub(crate) struct ToolOutcome {
    pub(crate) id: String,
    pub(crate) content: String,
    pub(crate) is_error: bool,
}

pub(crate) fn tool_calls(item: &Value) -> Vec<ToolCall> {
    let Some(id) = item["id"].as_str() else {
        return Vec::new();
    };
    let single = |name: String, input: NormalizedToolInput| {
        vec![ToolCall {
            id: safe_id(id),
            name,
            kind: input.kind(),
            input,
        }]
    };
    match item["type"].as_str() {
        Some("commandExecution") => single(
            "commandExecution".to_string(),
            NormalizedToolInput::Bash {
                command: capped(item["command"].as_str().unwrap_or_default().to_string()),
            },
        ),
        Some("fileChange") => file_changes(id, item),
        Some("mcpToolCall") => single(mcp_tool_name(item), generic(&item["arguments"])),
        Some("dynamicToolCall") => single(dynamic_tool_name(item), generic(&item["arguments"])),
        Some("webSearch") => single(
            "webSearch".to_string(),
            NormalizedToolInput::WebSearch {
                query: search_query(item),
            },
        ),
        Some("collabAgentToolCall") => single(
            item["tool"]
                .as_str()
                .unwrap_or("collabAgentToolCall")
                .to_string(),
            collab_input(item),
        ),
        Some("imageView") => single(
            "imageView".to_string(),
            NormalizedToolInput::Read {
                file_path: item["path"].as_str().unwrap_or_default().to_string(),
                offset: None,
                limit: None,
            },
        ),
        Some("imageGeneration") => single(
            "imageGeneration".to_string(),
            generic(&json!({
                "status": item["status"],
                "revisedPrompt": item["revisedPrompt"],
            })),
        ),
        Some("sleep") => single(
            "sleep".to_string(),
            generic(&json!({ "durationMs": item["durationMs"] })),
        ),
        _ => Vec::new(),
    }
}

pub(crate) fn tool_outcomes(item: &Value) -> Vec<ToolOutcome> {
    let Some(id) = item["id"].as_str() else {
        return Vec::new();
    };
    let status = item["status"].as_str().unwrap_or_default();
    let failed = matches!(status, "failed" | "declined");
    let outcome = |ids: Vec<String>, content: String, is_error: bool| {
        ids.into_iter()
            .map(|id| ToolOutcome {
                id,
                content: capped(content.clone()),
                is_error,
            })
            .collect()
    };
    let ids = || {
        tool_calls(item)
            .into_iter()
            .map(|c| c.id)
            .collect::<Vec<_>>()
    };
    match item["type"].as_str() {
        Some("commandExecution") => {
            let nonzero = item["exitCode"].as_i64().is_some_and(|code| code != 0);
            outcome(
                vec![safe_id(id)],
                item["aggregatedOutput"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                failed || nonzero,
            )
        }
        Some("mcpToolCall") => mcp_outcome(item, id, failed),
        Some("dynamicToolCall") => outcome(
            vec![safe_id(id)],
            dynamic_text(item),
            failed || item["success"].as_bool() == Some(false),
        ),
        Some("fileChange" | "collabAgentToolCall") => {
            outcome(ids(), status.to_string(), failed || status == "interrupted")
        }
        Some("imageGeneration") => outcome(vec![safe_id(id)], status.to_string(), failed),
        Some("webSearch" | "imageView" | "sleep") => {
            outcome(vec![safe_id(id)], String::new(), false)
        }
        _ => Vec::new(),
    }
}

pub(crate) fn plan_todos(plan: &Value) -> Vec<TodoItem> {
    plan.as_array()
        .map(|steps| {
            steps
                .iter()
                .map(|step| TodoItem {
                    content: capped(step["step"].as_str().unwrap_or_default().to_string()),
                    status: match step["status"].as_str() {
                        Some("inProgress") => "in_progress",
                        Some("completed") => "completed",
                        _ => "pending",
                    }
                    .to_string(),
                    active_form: None,
                })
                .collect()
        })
        .unwrap_or_default()
}

fn generic(value: &Value) -> NormalizedToolInput {
    NormalizedToolInput::Generic {
        raw_json: capped(value.to_string()),
    }
}

fn mcp_tool_name(item: &Value) -> String {
    format!(
        "mcp__{}__{}",
        item["server"].as_str().unwrap_or_default(),
        item["tool"].as_str().unwrap_or_default()
    )
}

fn dynamic_tool_name(item: &Value) -> String {
    let tool = item["tool"].as_str().unwrap_or_default();
    match item["namespace"].as_str() {
        Some(namespace) => format!("{namespace}__{tool}"),
        None => tool.to_string(),
    }
}

fn search_query(item: &Value) -> String {
    let query = item["query"].as_str().filter(|q| !q.is_empty());
    let action = &item["action"];
    query
        .or_else(|| action["query"].as_str())
        .or_else(|| action["queries"][0].as_str())
        .or_else(|| action["url"].as_str())
        .unwrap_or_default()
        .to_string()
}

fn collab_input(item: &Value) -> NormalizedToolInput {
    if item["tool"].as_str() == Some("spawnAgent") {
        NormalizedToolInput::Agent {
            description: capped(item["prompt"].as_str().unwrap_or_default().to_string()),
            subagent_type: None,
            run_in_background: None,
        }
    } else {
        generic(&json!({
            "tool": item["tool"],
            "receiverThreadIds": item["receiverThreadIds"],
        }))
    }
}

fn file_changes(id: &str, item: &Value) -> Vec<ToolCall> {
    let changes = item["changes"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let many = changes.len() > 1;
    changes
        .iter()
        .enumerate()
        .map(|(index, change)| {
            let input = file_input(change);
            ToolCall {
                id: if many {
                    format!("{}:{index}", safe_id(id))
                } else {
                    safe_id(id)
                },
                name: "fileChange".to_string(),
                kind: input.kind(),
                input,
            }
        })
        .collect()
}

fn file_input(change: &Value) -> NormalizedToolInput {
    let file_path = change["path"].as_str().unwrap_or_default().to_string();
    let diff = change["diff"].as_str().unwrap_or_default();
    match change["kind"]["type"].as_str() {
        Some("add") => NormalizedToolInput::Write {
            file_path,
            content: capped(diff.to_string()),
        },
        Some("delete") => NormalizedToolInput::Edit {
            file_path,
            old_string: capped(diff.to_string()),
            new_string: String::new(),
        },
        _ => {
            let (old_string, new_string) = diff_sides(diff);
            NormalizedToolInput::Edit {
                file_path,
                old_string: capped(old_string),
                new_string: capped(new_string),
            }
        }
    }
}

fn diff_sides(diff: &str) -> (String, String) {
    let mut old: Vec<&str> = Vec::new();
    let mut new: Vec<&str> = Vec::new();
    let mut in_hunk = false;
    for line in diff.lines() {
        if line.starts_with("@@") {
            in_hunk = true;
        } else if in_hunk {
            if let Some(rest) = line.strip_prefix('-') {
                old.push(rest);
            } else if let Some(rest) = line.strip_prefix('+') {
                new.push(rest);
            } else if let Some(rest) = line.strip_prefix(' ') {
                old.push(rest);
                new.push(rest);
            }
        }
    }
    (old.join("\n"), new.join("\n"))
}

fn mcp_outcome(item: &Value, id: &str, failed: bool) -> Vec<ToolOutcome> {
    let error = item["error"]["message"].as_str();
    let content = match error {
        Some(message) => message.to_string(),
        None => item["result"]["content"]
            .as_array()
            .map(|parts| {
                parts
                    .iter()
                    .map(|part| match part["text"].as_str() {
                        Some(text) => text.to_string(),
                        None => part.to_string(),
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default(),
    };
    vec![ToolOutcome {
        id: safe_id(id),
        content: capped(content),
        is_error: failed || error.is_some(),
    }]
}

fn dynamic_text(item: &Value) -> String {
    item["contentItems"]
        .as_array()
        .map(|parts| {
            parts
                .iter()
                .filter_map(|part| part["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests;
