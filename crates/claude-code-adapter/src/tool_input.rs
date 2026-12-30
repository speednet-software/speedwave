use serde::de::{IgnoredAny, MapAccess, Visitor};

use serde::{Deserialize, Deserializer};

use serde_json::Value;

use speedwave_harness_protocol::{NormalizedToolInput, TodoItem, ToolKind, WorkflowArg};

use std::fmt;

const WORKFLOW_FALLBACK_TITLE: &str = "workflow";

struct OrderedPairs(Vec<(String, Value)>);

#[derive(Deserialize)]
#[serde(untagged)]
enum ArgsField {
    Pairs(OrderedPairs),
    Other(IgnoredAny),
}

#[derive(Deserialize)]
struct WorkflowArgsOnly {
    #[serde(default)]
    args: Option<ArgsField>,
}

impl<'de> Deserialize<'de> for OrderedPairs {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Pairs;
        impl<'de> Visitor<'de> for Pairs {
            type Value = OrderedPairs;

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("an object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<OrderedPairs, A::Error> {
                let mut pairs: Vec<(String, Value)> = Vec::new();
                while let Some((key, value)) = map.next_entry::<String, Value>()? {
                    match pairs.iter_mut().find(|(known, _)| *known == key) {
                        Some(slot) => slot.1 = value,
                        None => pairs.push((key, value)),
                    }
                }
                Ok(OrderedPairs(pairs))
            }
        }
        deserializer.deserialize_map(Pairs)
    }
}

/// Kind of a Claude Code tool by its name, `generic` for a name outside the list.
pub(crate) fn tool_kind(tool_name: &str) -> ToolKind {
    match tool_name {
        "Bash" => ToolKind::Bash,
        "Read" => ToolKind::Read,
        "Edit" => ToolKind::Edit,
        "Write" => ToolKind::Write,
        "Glob" => ToolKind::Glob,
        "Grep" => ToolKind::Grep,
        "TodoWrite" => ToolKind::TodoWrite,
        "TaskCreate" => ToolKind::TaskCreate,
        "TaskUpdate" => ToolKind::TaskUpdate,
        "TaskList" => ToolKind::TaskList,
        "TaskGet" => ToolKind::TaskGet,
        "WebSearch" => ToolKind::WebSearch,
        "WebFetch" => ToolKind::WebFetch,
        "Agent" | "Task" => ToolKind::Agent,
        "Workflow" => ToolKind::Workflow,
        _ => ToolKind::Generic,
    }
}

/// Input of a Claude Code tool for display, `generic` with the raw text when it does not fit the tool.
pub(crate) fn normalize_tool_input(tool_name: &str, input_json: &str) -> NormalizedToolInput {
    let parsed = serde_json::from_str::<Value>(input_json)
        .ok()
        .filter(|value| value.is_object() || value.is_array());
    match parsed {
        Some(parsed) => normalize_parsed(tool_name, &parsed, input_json),
        None => generic(input_json),
    }
}

fn normalize_parsed(tool_name: &str, parsed: &Value, input_json: &str) -> NormalizedToolInput {
    let text = |key: &str| text_or_empty(&parsed[key]);
    let optional = |key: &str| optional_text(&parsed[key]);
    let strict = |key: &str| strict_string(&parsed[key]);
    match tool_name {
        "Bash" => NormalizedToolInput::Bash {
            command: text("command"),
        },
        "Read" => NormalizedToolInput::Read {
            file_path: text("file_path"),
            offset: parsed["offset"].as_u64(),
            limit: parsed["limit"].as_u64(),
        },
        "Edit" => NormalizedToolInput::Edit {
            file_path: text("file_path"),
            old_string: text("old_string"),
            new_string: text("new_string"),
        },
        "Write" => NormalizedToolInput::Write {
            file_path: text("file_path"),
            content: text("content"),
        },
        "Glob" => NormalizedToolInput::Glob {
            pattern: text("pattern"),
            path: optional("path"),
        },
        "Grep" => NormalizedToolInput::Grep {
            pattern: text("pattern"),
            path: optional("path"),
            include: optional("include"),
        },
        "TodoWrite" => NormalizedToolInput::TodoWrite {
            todos: todo_items(&parsed["todos"]),
        },
        "TaskCreate" => NormalizedToolInput::TaskCreate {
            subject: text("subject"),
            description: text("description"),
            active_form: optional("activeForm"),
        },
        "TaskUpdate" => NormalizedToolInput::TaskUpdate {
            task_id: text("taskId"),
            status: optional("status"),
            subject: optional("subject"),
            active_form: optional("activeForm"),
        },
        "TaskList" => NormalizedToolInput::TaskList,
        "TaskGet" => NormalizedToolInput::TaskGet {
            task_id: text("taskId"),
        },
        "WebSearch" => NormalizedToolInput::WebSearch {
            query: text("query"),
        },
        "WebFetch" => NormalizedToolInput::WebFetch { url: text("url") },
        "Agent" | "Task" => NormalizedToolInput::Agent {
            description: text("description"),
            subagent_type: strict("subagent_type"),
            run_in_background: (parsed["run_in_background"] == Value::Bool(true)).then_some(true),
        },
        "Workflow" => normalize_workflow(parsed, input_json).unwrap_or_else(|| generic(input_json)),
        _ => generic(input_json),
    }
}

fn generic(input_json: &str) -> NormalizedToolInput {
    NormalizedToolInput::Generic {
        raw_json: input_json.to_string(),
    }
}

fn todo_items(value: &Value) -> Vec<TodoItem> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter(|item| item.is_object())
                .map(|item| TodoItem {
                    content: text_or_empty(&item["content"]),
                    status: text_or_empty(&item["status"]),
                    active_form: optional_text(&item["activeForm"]),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn optional_text(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        other => Some(text_or_empty(other)),
    }
}

fn text_or_empty(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn normalize_workflow(parsed: &Value, input_json: &str) -> Option<NormalizedToolInput> {
    let name = strict_string(&parsed["name"]);
    let script = strict_string(&parsed["script"]);
    let script_path = strict_string(&parsed["scriptPath"]);
    let usable = [&name, &script, &script_path]
        .iter()
        .any(|value| usable_string(value.as_deref()));
    usable.then(|| {
        let script_name = script.as_deref().and_then(meta_name);
        let title = if usable_string(name.as_deref()) {
            name
        } else {
            script_name
        }
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| WORKFLOW_FALLBACK_TITLE.to_string());
        NormalizedToolInput::Workflow {
            title,
            description: strict_string(&parsed["description"]),
            args: workflow_args(input_json),
            script,
            script_path,
            resume_from_run_id: strict_string(&parsed["resumeFromRunId"]),
        }
    })
}

fn strict_string(value: &Value) -> Option<String> {
    value.as_str().map(str::to_string)
}

fn usable_string(value: Option<&str>) -> bool {
    value.is_some_and(|text| !text.trim_matches(is_js_space).is_empty())
}

fn is_js_space(c: char) -> bool {
    c.is_whitespace() || c == '\u{feff}'
}

fn workflow_args(input_json: &str) -> Vec<WorkflowArg> {
    let pairs = match serde_json::from_str::<WorkflowArgsOnly>(input_json) {
        Ok(WorkflowArgsOnly {
            args: Some(ArgsField::Pairs(OrderedPairs(pairs))),
        }) => pairs,
        _ => Vec::new(),
    };
    pairs
        .into_iter()
        .map(|(key, value)| WorkflowArg {
            key,
            value: match value {
                Value::String(text) => text,
                other => other.to_string(),
            },
        })
        .collect()
}

fn meta_name(script: &str) -> Option<String> {
    let chars: Vec<char> = script.chars().collect();
    let mut i = meta_body_start(&chars)?;
    let mut depth = 1usize;
    let mut found = None;
    while i < chars.len() && depth > 0 && found.is_none() {
        let ch = chars[i];
        if matches!(ch, '"' | '\'' | '`') {
            i = closing_quote(&chars, i);
        } else if ch == '{' {
            depth += 1;
        } else if ch == '}' {
            depth -= 1;
        } else if depth == 1 && ch == 'n' && !(i > 0 && is_word(chars[i - 1])) {
            found = name_at(&chars, i);
        }
        i += 1;
    }
    found
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn meta_body_start(chars: &[char]) -> Option<usize> {
    (0..chars.len()).find_map(|start| meta_start_at(chars, start))
}

fn meta_start_at(chars: &[char], start: usize) -> Option<usize> {
    let mut i = literal_at(chars, start, "export")?;
    i = skip_space(chars, i, 1)?;
    i = literal_at(chars, i, "const")?;
    i = skip_space(chars, i, 1)?;
    i = literal_at(chars, i, "meta")?;
    i = skip_space(chars, i, 0)?;
    i = literal_at(chars, i, "=")?;
    i = skip_space(chars, i, 0)?;
    literal_at(chars, i, "{")
}

fn name_at(chars: &[char], at: usize) -> Option<String> {
    let mut i = literal_at(chars, at, "name")?;
    i = skip_space(chars, i, 0)?;
    i = literal_at(chars, i, ":")?;
    i = skip_space(chars, i, 0)?;
    let quote = *chars.get(i).filter(|c| matches!(c, '"' | '\''))?;
    let body = i + 1;
    let end = (body..chars.len()).find(|&j| chars[j] == quote)?;
    Some(chars[body..end].iter().collect())
}

fn skip_space(chars: &[char], at: usize, least: usize) -> Option<usize> {
    let mut i = at;
    while chars.get(i).is_some_and(|c| c.is_whitespace()) {
        i += 1;
    }
    (i - at >= least).then_some(i)
}

fn literal_at(chars: &[char], at: usize, literal: &str) -> Option<usize> {
    let matches = literal
        .chars()
        .enumerate()
        .all(|(offset, expected)| chars.get(at + offset) == Some(&expected));
    matches.then(|| at + literal.chars().count())
}

fn closing_quote(chars: &[char], open: usize) -> usize {
    let quote = chars[open];
    let mut i = open + 1;
    while i < chars.len() && chars[i] != quote {
        i += if chars[i] == '\\' { 2 } else { 1 };
    }
    i
}

#[cfg(test)]
mod tests;
