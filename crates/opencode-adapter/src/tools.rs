use serde_json::Value;
use speedwave_harness_protocol::{NormalizedToolInput, TodoItem, ToolKind};

pub(crate) fn kind_of_name(name: &str) -> ToolKind {
    match name {
        "bash" | "shell" => ToolKind::Bash,
        "read" => ToolKind::Read,
        "edit" | "multiedit" | "patch" | "apply_patch" => ToolKind::Edit,
        "write" => ToolKind::Write,
        "glob" => ToolKind::Glob,
        "grep" => ToolKind::Grep,
        "webfetch" => ToolKind::WebFetch,
        "websearch" => ToolKind::WebSearch,
        "todowrite" => ToolKind::TodoWrite,
        "task" | "subagent" => ToolKind::Agent,
        _ => ToolKind::Generic,
    }
}

pub(crate) fn normalize(name: &str, input: &Value) -> NormalizedToolInput {
    let normalized = match kind_of_name(name) {
        ToolKind::Bash => {
            string(input, &["command"]).map(|command| NormalizedToolInput::Bash { command })
        }
        ToolKind::Read => string(input, &["filePath", "file_path", "path"]).map(|file_path| {
            NormalizedToolInput::Read {
                file_path,
                offset: number(input, "offset"),
                limit: number(input, "limit"),
            }
        }),
        ToolKind::Edit => edit(input),
        ToolKind::Write => string(input, &["filePath", "file_path", "path"]).map(|file_path| {
            NormalizedToolInput::Write {
                file_path,
                content: string(input, &["content"]).unwrap_or_default(),
            }
        }),
        ToolKind::Glob => string(input, &["pattern"]).map(|pattern| NormalizedToolInput::Glob {
            pattern,
            path: string(input, &["path"]),
        }),
        ToolKind::Grep => string(input, &["pattern"]).map(|pattern| NormalizedToolInput::Grep {
            pattern,
            path: string(input, &["path"]),
            include: string(input, &["include"]),
        }),
        ToolKind::WebFetch => {
            string(input, &["url"]).map(|url| NormalizedToolInput::WebFetch { url })
        }
        ToolKind::WebSearch => {
            string(input, &["query"]).map(|query| NormalizedToolInput::WebSearch { query })
        }
        ToolKind::TodoWrite => todos(input).map(|todos| NormalizedToolInput::TodoWrite { todos }),
        ToolKind::Agent => {
            string(input, &["description"]).map(|description| NormalizedToolInput::Agent {
                description,
                subagent_type: string(input, &["subagent_type", "subagentType"]),
                run_in_background: None,
            })
        }
        _ => None,
    };
    normalized.unwrap_or_else(|| NormalizedToolInput::Generic {
        raw_json: input.to_string(),
    })
}

fn edit(input: &Value) -> Option<NormalizedToolInput> {
    Some(NormalizedToolInput::Edit {
        file_path: string(input, &["filePath", "file_path", "path"])?,
        old_string: string(input, &["oldString", "old_string"])?,
        new_string: string(input, &["newString", "new_string"])?,
    })
}

fn todos(input: &Value) -> Option<Vec<TodoItem>> {
    input
        .get("todos")?
        .as_array()?
        .iter()
        .map(|item| {
            Some(TodoItem {
                content: string(item, &["content"])?,
                status: string(item, &["status"])?,
                active_form: None,
            })
        })
        .collect()
}

fn string(input: &Value, keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|key| input.get(*key))
        .and_then(Value::as_str)
        .map(str::to_string)
}

fn number(input: &Value, key: &str) -> Option<u64> {
    input.get(key).and_then(Value::as_u64)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn opencode_tools_map_onto_existing_kinds_and_mcp_tools_are_generic() {
        for (name, kind) in [
            ("bash", ToolKind::Bash),
            ("read", ToolKind::Read),
            ("write", ToolKind::Write),
            ("edit", ToolKind::Edit),
            ("glob", ToolKind::Glob),
            ("grep", ToolKind::Grep),
            ("webfetch", ToolKind::WebFetch),
            ("todowrite", ToolKind::TodoWrite),
            ("speedwave_execute_code", ToolKind::Generic),
            ("", ToolKind::Generic),
        ] {
            assert_eq!(kind_of_name(name), kind, "{name}");
        }
    }

    #[test]
    fn inputs_are_normalised_from_the_camel_case_keys_of_opencode() {
        assert_eq!(
            normalize("bash", &json!({"command": "ls", "description": "list"})),
            NormalizedToolInput::Bash {
                command: "ls".into()
            }
        );
        assert_eq!(
            normalize(
                "read",
                &json!({"filePath": "/w/a", "offset": 2, "limit": 5})
            ),
            NormalizedToolInput::Read {
                file_path: "/w/a".into(),
                offset: Some(2),
                limit: Some(5)
            }
        );
        assert_eq!(
            normalize(
                "edit",
                &json!({"filePath": "/w/a", "oldString": "x", "newString": "y"})
            ),
            NormalizedToolInput::Edit {
                file_path: "/w/a".into(),
                old_string: "x".into(),
                new_string: "y".into()
            }
        );
        assert_eq!(
            normalize("grep", &json!({"pattern": "p", "include": "*.rs"})),
            NormalizedToolInput::Grep {
                pattern: "p".into(),
                path: None,
                include: Some("*.rs".into())
            }
        );
    }

    #[test]
    fn an_input_that_does_not_fit_its_kind_stays_generic_with_the_raw_json() {
        let input = json!({"unexpected": 1});

        assert_eq!(
            normalize("bash", &input),
            NormalizedToolInput::Generic {
                raw_json: input.to_string()
            }
        );
        assert_eq!(
            normalize("some_mcp_tool", &input),
            NormalizedToolInput::Generic {
                raw_json: input.to_string()
            }
        );
    }

    #[test]
    fn a_todo_list_keeps_its_entries() {
        let input = json!({"todos": [{"content": "a", "status": "pending", "priority": "high"}]});

        assert_eq!(
            normalize("todowrite", &input),
            NormalizedToolInput::TodoWrite {
                todos: vec![TodoItem {
                    content: "a".into(),
                    status: "pending".into(),
                    active_form: None
                }]
            }
        );
    }
}
