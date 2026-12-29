use serde::Serialize;
use serde_json::json;
use speedwave_runtime::api::harness_session::{NormalizedToolInput, TodoItem, WorkflowArg};

type Entry = (String, String);

pub(crate) fn tool_input_json(input: &NormalizedToolInput) -> String {
    match input {
        NormalizedToolInput::Generic { raw_json } => raw_json.clone(),
        NormalizedToolInput::Bash { command } => object([required("command", command)]),
        NormalizedToolInput::Read {
            file_path,
            offset,
            limit,
        } => object([
            required("file_path", file_path),
            optional("offset", offset.as_ref()),
            optional("limit", limit.as_ref()),
        ]),
        NormalizedToolInput::Edit {
            file_path,
            old_string,
            new_string,
        } => object([
            required("file_path", file_path),
            required("old_string", old_string),
            required("new_string", new_string),
        ]),
        NormalizedToolInput::Write { file_path, content } => object([
            required("file_path", file_path),
            required("content", content),
        ]),
        NormalizedToolInput::Glob { pattern, path } => object([
            required("pattern", pattern),
            optional("path", path.as_ref()),
        ]),
        NormalizedToolInput::Grep {
            pattern,
            path,
            include,
        } => object([
            required("pattern", pattern),
            optional("path", path.as_ref()),
            optional("include", include.as_ref()),
        ]),
        NormalizedToolInput::TodoWrite { todos } => {
            let items: Vec<String> = todos.iter().map(todo_json).collect();
            object([Some((
                "todos".to_string(),
                format!("[{}]", items.join(",")),
            ))])
        }
        NormalizedToolInput::TaskCreate {
            subject,
            description,
            active_form,
        } => object([
            required("subject", subject),
            required("description", description),
            optional("activeForm", active_form.as_ref()),
        ]),
        NormalizedToolInput::TaskUpdate {
            task_id,
            status,
            subject,
            active_form,
        } => object([
            required("taskId", task_id),
            optional("status", status.as_ref()),
            optional("subject", subject.as_ref()),
            optional("activeForm", active_form.as_ref()),
        ]),
        NormalizedToolInput::TaskList => object([]),
        NormalizedToolInput::TaskGet { task_id } => object([required("taskId", task_id)]),
        NormalizedToolInput::WebSearch { query } => object([required("query", query)]),
        NormalizedToolInput::WebFetch { url } => object([required("url", url)]),
        NormalizedToolInput::Agent {
            description,
            subagent_type,
            run_in_background,
        } => object([
            required("description", description),
            optional("subagent_type", subagent_type.as_ref()),
            optional("run_in_background", run_in_background.as_ref()),
        ]),
        NormalizedToolInput::Workflow {
            title,
            description,
            args,
            script,
            script_path,
            resume_from_run_id,
        } => object([
            required("name", title),
            optional("description", description.as_ref()),
            Some(("args".to_string(), args_json(args))),
            optional("script", script.as_ref()),
            optional("scriptPath", script_path.as_ref()),
            optional("resumeFromRunId", resume_from_run_id.as_ref()),
        ]),
    }
}

fn todo_json(todo: &TodoItem) -> String {
    object([
        required("content", &todo.content),
        required("status", &todo.status),
        optional("activeForm", todo.active_form.as_ref()),
    ])
}

fn args_json(args: &[WorkflowArg]) -> String {
    object(args.iter().map(|arg| required(&arg.key, &arg.value)))
}

fn required<T: Serialize>(key: &str, value: &T) -> Option<Entry> {
    Some((key.to_string(), json!(value).to_string()))
}

fn optional<T: Serialize>(key: &str, value: Option<&T>) -> Option<Entry> {
    value.and_then(|value| required(key, value))
}

fn object(entries: impl IntoIterator<Item = Option<Entry>>) -> String {
    let members: Vec<String> = entries
        .into_iter()
        .flatten()
        .map(|(key, value)| format!("{}:{value}", json!(key)))
        .collect();
    format!("{{{}}}", members.join(","))
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
mod tests {
    use super::*;
    use serde_json::Value;

    fn parsed(input: NormalizedToolInput) -> Value {
        serde_json::from_str(&tool_input_json(&input)).unwrap()
    }

    #[test]
    fn a_generic_input_keeps_the_raw_text_the_harness_sent() {
        let raw = r#"{"b":1, "a":[2,3]}"#;
        let input = NormalizedToolInput::Generic {
            raw_json: raw.to_string(),
        };

        assert_eq!(tool_input_json(&input), raw);
    }

    #[test]
    fn file_and_shell_inputs_use_the_field_names_claude_code_sends() {
        assert_eq!(
            parsed(NormalizedToolInput::Bash {
                command: "ls".to_string()
            }),
            json!({"command": "ls"})
        );
        assert_eq!(
            parsed(NormalizedToolInput::Read {
                file_path: "/a".to_string(),
                offset: Some(3),
                limit: None
            }),
            json!({"file_path": "/a", "offset": 3})
        );
        assert_eq!(
            parsed(NormalizedToolInput::Edit {
                file_path: "/a".to_string(),
                old_string: "x".to_string(),
                new_string: "y".to_string()
            }),
            json!({"file_path": "/a", "old_string": "x", "new_string": "y"})
        );
        assert_eq!(
            parsed(NormalizedToolInput::Write {
                file_path: "/a".to_string(),
                content: "c".to_string()
            }),
            json!({"file_path": "/a", "content": "c"})
        );
        assert_eq!(
            parsed(NormalizedToolInput::Glob {
                pattern: "*.rs".to_string(),
                path: Some("src".to_string())
            }),
            json!({"pattern": "*.rs", "path": "src"})
        );
        assert_eq!(
            parsed(NormalizedToolInput::Grep {
                pattern: "p".to_string(),
                path: None,
                include: Some("*.ts".to_string())
            }),
            json!({"pattern": "p", "include": "*.ts"})
        );
    }

    #[test]
    fn task_inputs_use_the_camel_case_names_the_front_reads() {
        assert_eq!(
            parsed(NormalizedToolInput::TaskCreate {
                subject: "s".to_string(),
                description: "d".to_string(),
                active_form: Some("Doing".to_string())
            }),
            json!({"subject": "s", "description": "d", "activeForm": "Doing"})
        );
        assert_eq!(
            parsed(NormalizedToolInput::TaskUpdate {
                task_id: "7".to_string(),
                status: Some("completed".to_string()),
                subject: None,
                active_form: None
            }),
            json!({"taskId": "7", "status": "completed"})
        );
        assert_eq!(
            parsed(NormalizedToolInput::TaskGet {
                task_id: "7".to_string()
            }),
            json!({"taskId": "7"})
        );
        assert_eq!(parsed(NormalizedToolInput::TaskList), json!({}));
        assert_eq!(tool_input_json(&NormalizedToolInput::TaskList), "{}");
    }

    #[test]
    fn a_todo_list_keeps_its_order_and_the_camel_case_active_form() {
        let input = NormalizedToolInput::TodoWrite {
            todos: vec![
                TodoItem {
                    content: "one".to_string(),
                    status: "pending".to_string(),
                    active_form: Some("Doing one".to_string()),
                },
                TodoItem {
                    content: "two".to_string(),
                    status: "completed".to_string(),
                    active_form: None,
                },
            ],
        };

        assert_eq!(
            parsed(input),
            json!({"todos": [
                {"content": "one", "status": "pending", "activeForm": "Doing one"},
                {"content": "two", "status": "completed"}
            ]})
        );
    }

    #[test]
    fn web_and_agent_inputs_use_the_field_names_claude_code_sends() {
        assert_eq!(
            parsed(NormalizedToolInput::WebSearch {
                query: "q".to_string()
            }),
            json!({"query": "q"})
        );
        assert_eq!(
            parsed(NormalizedToolInput::WebFetch {
                url: "https://example.test".to_string()
            }),
            json!({"url": "https://example.test"})
        );
        assert_eq!(
            parsed(NormalizedToolInput::Agent {
                description: "d".to_string(),
                subagent_type: Some("explorer".to_string()),
                run_in_background: Some(true)
            }),
            json!({"description": "d", "subagent_type": "explorer", "run_in_background": true})
        );
    }

    #[test]
    fn a_workflow_keeps_the_order_of_its_arguments() {
        let input = NormalizedToolInput::Workflow {
            title: "Release".to_string(),
            description: Some("ships".to_string()),
            args: vec![
                WorkflowArg {
                    key: "zeta".to_string(),
                    value: "1".to_string(),
                },
                WorkflowArg {
                    key: "alpha".to_string(),
                    value: "two words".to_string(),
                },
            ],
            script: None,
            script_path: Some("flows/release.js".to_string()),
            resume_from_run_id: Some("run-1".to_string()),
        };

        let text = tool_input_json(&input);

        assert_eq!(
            text,
            r#"{"name":"Release","description":"ships","args":{"zeta":"1","alpha":"two words"},"scriptPath":"flows/release.js","resumeFromRunId":"run-1"}"#
        );
    }

    #[test]
    fn text_with_quotes_and_control_characters_stays_valid_json() {
        let value = parsed(NormalizedToolInput::Bash {
            command: "echo \"a\"\n\t\\".to_string(),
        });

        assert_eq!(value["command"], "echo \"a\"\n\t\\");
    }
}
