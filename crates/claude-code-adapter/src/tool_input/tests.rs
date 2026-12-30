#![expect(
    clippy::unwrap_used,
    reason = "test code: panics on failure are acceptable assertions"
)]

use super::*;
use serde_json::json;

fn normalized(tool: &str, input: &str) -> Value {
    serde_json::to_value(normalize_tool_input(tool, input)).unwrap()
}

fn generic_of(input: &str) -> Value {
    json!({"kind": "generic", "raw_json": input})
}

#[test]
fn bash_keeps_the_command() {
    assert_eq!(
        normalized("Bash", r#"{"command":"ls -la"}"#),
        json!({"kind": "bash", "command": "ls -la"})
    );
}

#[test]
fn read_keeps_offset_and_limit() {
    assert_eq!(
        normalized(
            "Read",
            r#"{"file_path":"/src/main.rs","offset":10,"limit":50}"#
        ),
        json!({"kind": "read", "file_path": "/src/main.rs", "offset": 10, "limit": 50})
    );
}

#[test]
fn read_without_optional_fields_leaves_them_out() {
    assert_eq!(
        normalized("Read", r#"{"file_path":"/src/main.rs"}"#),
        json!({"kind": "read", "file_path": "/src/main.rs"})
    );
}

#[test]
fn edit_keeps_both_strings() {
    assert_eq!(
        normalized(
            "Edit",
            r#"{"file_path":"/a.ts","old_string":"foo","new_string":"bar"}"#
        ),
        json!({"kind": "edit", "file_path": "/a.ts", "old_string": "foo", "new_string": "bar"})
    );
}

#[test]
fn write_keeps_the_content() {
    assert_eq!(
        normalized("Write", r#"{"file_path":"/a.ts","content":"hello"}"#),
        json!({"kind": "write", "file_path": "/a.ts", "content": "hello"})
    );
}

#[test]
fn glob_keeps_the_path() {
    assert_eq!(
        normalized("Glob", r#"{"pattern":"**/*.ts","path":"/src"}"#),
        json!({"kind": "glob", "pattern": "**/*.ts", "path": "/src"})
    );
}

#[test]
fn grep_keeps_path_and_include() {
    assert_eq!(
        normalized(
            "Grep",
            r#"{"pattern":"TODO","path":"/src","include":"*.ts"}"#
        ),
        json!({"kind": "grep", "pattern": "TODO", "path": "/src", "include": "*.ts"})
    );
}

#[test]
fn todo_write_maps_each_entry_and_its_active_form() {
    let input =
        json!({"todos": [{"content": "Fix bug", "status": "pending", "activeForm": "Fixing bug"}]});
    assert_eq!(
        normalized("TodoWrite", &input.to_string()),
        json!({"kind": "todo_write", "todos": [
            {"content": "Fix bug", "status": "pending", "active_form": "Fixing bug"}
        ]})
    );
}

#[test]
fn todo_write_without_a_list_has_an_empty_one() {
    assert_eq!(
        normalized("TodoWrite", "{}"),
        json!({"kind": "todo_write", "todos": []})
    );
}

#[test]
fn task_create_maps_the_active_form() {
    assert_eq!(
        normalized(
            "TaskCreate",
            r#"{"subject":"Write the fold","description":"Pure function","activeForm":"Writing the fold"}"#
        ),
        json!({
            "kind": "task_create",
            "subject": "Write the fold",
            "description": "Pure function",
            "active_form": "Writing the fold"
        })
    );
}

#[test]
fn task_create_without_optional_fields_defaults_the_description() {
    assert_eq!(
        normalized("TaskCreate", r#"{"subject":"Ship it"}"#),
        json!({"kind": "task_create", "subject": "Ship it", "description": ""})
    );
}

#[test]
fn task_update_reads_the_task_id_key() {
    assert_eq!(
        normalized("TaskUpdate", r#"{"taskId":"3","status":"in_progress"}"#),
        json!({"kind": "task_update", "task_id": "3", "status": "in_progress"})
    );
}

#[test]
fn a_numeric_task_id_becomes_a_string() {
    assert_eq!(
        normalized("TaskUpdate", r#"{"taskId":7,"subject":"Renamed"}"#),
        json!({"kind": "task_update", "task_id": "7", "subject": "Renamed"})
    );
}

#[test]
fn task_list_has_no_fields() {
    assert_eq!(normalized("TaskList", "{}"), json!({"kind": "task_list"}));
}

#[test]
fn task_get_reads_the_task_id_key() {
    assert_eq!(
        normalized("TaskGet", r#"{"taskId":"2"}"#),
        json!({"kind": "task_get", "task_id": "2"})
    );
}

#[test]
fn web_search_and_web_fetch_keep_their_argument() {
    assert_eq!(
        normalized("WebSearch", r#"{"query":"rust async"}"#),
        json!({"kind": "web_search", "query": "rust async"})
    );
    assert_eq!(
        normalized("WebFetch", r#"{"url":"https://example.com"}"#),
        json!({"kind": "web_fetch", "url": "https://example.com"})
    );
}

#[test]
fn workflow_keeps_name_description_and_args_in_input_order() {
    assert_eq!(
        normalized(
            "Workflow",
            r#"{"name":"release","description":"Ship it","args":{"env":"prod","retries":3}}"#
        ),
        json!({
            "kind": "workflow",
            "title": "release",
            "description": "Ship it",
            "args": [{"key": "env", "value": "prod"}, {"key": "retries", "value": "3"}]
        })
    );
}

#[test]
fn workflow_args_keep_the_order_of_the_input_not_the_alphabet() {
    let normalized = normalize_tool_input(
        "Workflow",
        r#"{"name":"x","args":{"z":"1","a":"2","m":"3"}}"#,
    );
    let NormalizedToolInput::Workflow { args, .. } = normalized else {
        panic!("expected a workflow");
    };
    let keys: Vec<&str> = args.iter().map(|a| a.key.as_str()).collect();
    assert_eq!(keys, ["z", "a", "m"]);
}

#[test]
fn workflow_title_comes_from_meta_in_the_script() {
    let scripts = [
        ("export const meta = { name: 'from-meta' };", "from-meta"),
        (r#"export const meta={name:"dq-name"}"#, "dq-name"),
        (
            "export  const  meta  =  {\n  description: 'x',\n  name :  'spaced'\n}",
            "spaced",
        ),
    ];
    for (script, title) in scripts {
        let result = normalized("Workflow", &json!({"script": script}).to_string());
        assert_eq!(result["kind"], "workflow", "script {script:?}");
        assert_eq!(result["title"], title, "script {script:?}");
        assert_eq!(result["script"], script, "script {script:?}");
    }
}

#[test]
fn workflow_name_wins_over_meta() {
    let input = json!({"name": "saved", "script": "export const meta = { name: 'other' }"});
    assert_eq!(normalized("Workflow", &input.to_string())["title"], "saved");
}

#[test]
fn workflow_blank_name_falls_back_to_meta() {
    let input = json!({"name": "  ", "script": "export const meta = { name: 'm' }"});
    assert_eq!(normalized("Workflow", &input.to_string())["title"], "m");
}

#[test]
fn workflow_without_a_title_is_called_workflow() {
    let result = normalized("Workflow", r#"{"script":"run()"}"#);
    assert_eq!(result["kind"], "workflow");
    assert_eq!(result["title"], "workflow");
    assert_eq!(result["script"], "run()");
}

#[test]
fn workflow_keeps_script_path_and_resume_run() {
    let result = normalized(
        "Workflow",
        r#"{"scriptPath":"wf/a.js","resumeFromRunId":"run-1"}"#,
    );
    assert_eq!(result["kind"], "workflow");
    assert_eq!(result["title"], "workflow");
    assert_eq!(result["script_path"], "wf/a.js");
    assert_eq!(result["resume_from_run_id"], "run-1");
}

#[test]
fn workflow_title_skips_a_name_that_follows_nested_braces_and_strings() {
    let script = "export const meta = { args: { a: { b: '}' } }, name: 'x' };";
    let result = normalized("Workflow", &json!({"script": script}).to_string());
    assert_eq!(result["title"], "x");
}

#[test]
fn workflow_title_ignores_a_name_nested_inside_meta() {
    let script = "export const meta = { args: { name: 'inner' } };";
    let result = normalized("Workflow", &json!({"script": script}).to_string());
    assert_eq!(result["title"], "workflow");
}

#[test]
fn workflow_without_a_usable_name_script_or_script_path_is_generic() {
    let inputs = [
        "{}",
        r#"{"other":"shape"}"#,
        r#"{"description":"d"}"#,
        r#"{"args":{"a":1}}"#,
        r#"{"resumeFromRunId":"run-1"}"#,
        r#"{"name":"","script":" ","scriptPath":""}"#,
    ];
    for input in inputs {
        assert_eq!(normalized("Workflow", input), generic_of(input), "{input}");
    }
}

#[test]
fn workflow_with_odd_types_is_generic() {
    let inputs = [
        r#"{"args":"text","script":42}"#,
        r#"{"args":null,"name":7}"#,
        r#"{"args":[1,2],"script":{"a":1}}"#,
    ];
    for input in inputs {
        assert_eq!(normalized("Workflow", input), generic_of(input), "{input}");
    }
}

#[test]
fn workflow_args_that_are_not_an_object_are_empty() {
    let result = normalized("Workflow", r#"{"name":"x","args":"nope"}"#);
    assert_eq!(result["title"], "x");
    assert_eq!(result["args"], json!([]));
}

#[test]
fn workflow_args_stringify_values_that_are_not_text() {
    let result = normalized("Workflow", r#"{"name":"x","args":{"a":{"b":1},"c":null}}"#);
    assert_eq!(
        result["args"],
        json!([{"key": "a", "value": r#"{"b":1}"#}, {"key": "c", "value": "null"}])
    );
}

#[test]
fn agent_without_a_prompt_keeps_the_description() {
    assert_eq!(
        normalized("Agent", r#"{"description":"search code"}"#),
        json!({"kind": "agent", "description": "search code"})
    );
}

#[test]
fn task_is_an_agent_with_its_type_and_background_flag() {
    let input = json!({
        "description": "search code",
        "subagent_type": "Explore",
        "run_in_background": true,
        "prompt": "find it"
    })
    .to_string();
    let expected = json!({
        "kind": "agent",
        "description": "search code",
        "subagent_type": "Explore",
        "run_in_background": true
    });
    assert_eq!(normalized("Task", &input), expected);
    assert_eq!(normalized("Agent", &input), expected);
}

#[test]
fn agent_background_flag_is_set_only_when_true() {
    assert_eq!(
        normalized("Agent", r#"{"run_in_background":false,"subagent_type":3}"#),
        json!({"kind": "agent", "description": ""})
    );
}

#[test]
fn an_unknown_tool_is_generic_with_the_raw_input() {
    let input = r#"{"custom":"data"}"#;
    assert_eq!(normalized("UnknownTool", input), generic_of(input));
}

#[test]
fn input_that_is_not_json_is_generic() {
    for input in ["not json", "", r#"{"command":"ls -"#, r#"{"command":"#] {
        assert_eq!(normalized("Bash", input), generic_of(input), "{input:?}");
    }
}

#[test]
fn input_that_is_null_or_a_scalar_is_generic() {
    assert_eq!(normalized("Bash", "null"), generic_of("null"));
    assert_eq!(normalized("Read", "42"), generic_of("42"));
    assert_eq!(normalized("Bash", r#""text""#), generic_of(r#""text""#));
}

#[test]
fn missing_fields_take_their_defaults() {
    assert_eq!(
        normalized("Bash", "{}"),
        json!({"kind": "bash", "command": ""})
    );
}

#[test]
fn an_array_input_is_read_as_an_object_without_fields() {
    assert_eq!(
        normalized("Bash", "[1,2]"),
        json!({"kind": "bash", "command": ""})
    );
}

#[test]
fn a_field_of_the_wrong_type_is_shown_as_its_json_text() {
    assert_eq!(
        normalized("Bash", r#"{"command":5}"#),
        json!({"kind": "bash", "command": "5"})
    );
}

#[test]
fn every_tool_name_maps_to_the_kind_of_its_normalized_input() {
    let names = [
        "Bash",
        "Read",
        "Edit",
        "Write",
        "Glob",
        "Grep",
        "TodoWrite",
        "TaskCreate",
        "TaskUpdate",
        "TaskList",
        "TaskGet",
        "WebSearch",
        "WebFetch",
        "Agent",
        "Task",
        "Workflow",
        "Unknown",
    ];
    for name in names {
        assert_eq!(
            tool_kind(name),
            normalize_tool_input(name, r#"{"name":"w"}"#).kind(),
            "{name}"
        );
    }
}

#[test]
fn a_workflow_without_a_usable_input_ends_as_generic_though_its_name_says_workflow() {
    assert_eq!(tool_kind("Workflow"), ToolKind::Workflow);
    assert_eq!(
        normalize_tool_input("Workflow", "{}").kind(),
        ToolKind::Generic
    );
}
