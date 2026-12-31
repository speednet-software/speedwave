use super::*;

fn only(calls: Vec<ToolCall>) -> ToolCall {
    assert_eq!(calls.len(), 1);
    calls.into_iter().next().unwrap_or_else(|| unreachable!())
}

#[test]
fn a_command_is_a_bash_call_and_a_failed_exit_is_an_error() {
    let item = json!({
        "type": "commandExecution", "id": "c1", "command": "ls", "status": "completed",
        "aggregatedOutput": "out", "exitCode": 2,
    });
    let call = only(tool_calls(&item));
    assert_eq!(call.kind, ToolKind::Bash);
    assert_eq!(
        call.input,
        NormalizedToolInput::Bash {
            command: "ls".to_string()
        }
    );
    let outcomes = tool_outcomes(&item);
    assert_eq!(outcomes[0].content, "out");
    assert!(outcomes[0].is_error);
}

#[test]
fn an_added_file_is_a_write_and_an_update_is_an_edit_of_the_hunk_sides() {
    let add = json!({"type": "fileChange", "id": "f1", "status": "completed",
        "changes": [{"path": "a.txt", "kind": {"type": "add"}, "diff": "hello"}]});
    assert_eq!(
        only(tool_calls(&add)).input,
        NormalizedToolInput::Write {
            file_path: "a.txt".to_string(),
            content: "hello".to_string()
        }
    );
    let update = json!({"type": "fileChange", "id": "f2", "status": "completed",
        "changes": [{"path": "b.txt", "kind": {"type": "update", "move_path": null},
            "diff": "@@ -1,2 +1,2 @@\n keep\n-old\n+new\n"}]});
    assert_eq!(
        only(tool_calls(&update)).input,
        NormalizedToolInput::Edit {
            file_path: "b.txt".to_string(),
            old_string: "keep\nold".to_string(),
            new_string: "keep\nnew".to_string(),
        }
    );
}

#[test]
fn a_patch_of_several_files_gives_one_call_per_file_with_its_own_id() {
    let item = json!({"type": "fileChange", "id": "f3", "status": "failed",
        "changes": [
            {"path": "a", "kind": {"type": "add"}, "diff": "x"},
            {"path": "b", "kind": {"type": "delete"}, "diff": "y"}]});
    let ids: Vec<String> = tool_calls(&item).into_iter().map(|c| c.id).collect();
    assert_eq!(ids, ["f3:0", "f3:1"]);
    let outcomes = tool_outcomes(&item);
    assert_eq!(outcomes.len(), 2);
    assert!(outcomes.iter().all(|o| o.is_error));
}

#[test]
fn an_mcp_call_is_generic_with_the_server_and_tool_in_its_name() {
    let item = json!({"type": "mcpToolCall", "id": "m1", "server": "hub", "tool": "search",
        "status": "completed", "arguments": {"q": 1},
        "result": {"content": [{"type": "text", "text": "found"}]}, "error": null});
    let call = only(tool_calls(&item));
    assert_eq!(call.name, "mcp__hub__search");
    assert_eq!(call.kind, ToolKind::Generic);
    assert_eq!(
        call.input,
        NormalizedToolInput::Generic {
            raw_json: "{\"q\":1}".to_string()
        }
    );
    assert_eq!(tool_outcomes(&item)[0].content, "found");
}

#[test]
fn an_mcp_error_is_an_error_result() {
    let item = json!({"type": "mcpToolCall", "id": "m2", "server": "s", "tool": "t",
        "status": "failed", "arguments": {}, "result": null, "error": {"message": "boom"}});
    let outcome = tool_outcomes(&item).remove(0);
    assert_eq!(outcome.content, "boom");
    assert!(outcome.is_error);
}

#[test]
fn a_web_search_takes_its_query_from_the_item_or_its_action() {
    let direct = json!({"type": "webSearch", "id": "w1", "query": "rust", "action": null});
    assert_eq!(
        only(tool_calls(&direct)).input,
        NormalizedToolInput::WebSearch {
            query: "rust".to_string()
        }
    );
    let action = json!({"type": "webSearch", "id": "w2", "query": "",
        "action": {"type": "search", "query": null, "queries": ["a", "b"]}});
    assert_eq!(
        only(tool_calls(&action)).input,
        NormalizedToolInput::WebSearch {
            query: "a".to_string()
        }
    );
}

#[test]
fn items_that_are_no_tool_give_no_call() {
    for kind in [
        "agentMessage",
        "reasoning",
        "userMessage",
        "contextCompaction",
    ] {
        assert!(tool_calls(&json!({"type": kind, "id": "x"})).is_empty());
        assert!(tool_outcomes(&json!({"type": kind, "id": "x"})).is_empty());
    }
}

#[test]
fn a_tool_id_with_characters_the_protocol_refuses_is_made_safe() {
    let item = json!({"type": "commandExecution", "id": "a b/c", "command": "x"});
    assert_eq!(only(tool_calls(&item)).id, "a_b_c");
}

#[test]
fn a_plan_becomes_todos_with_the_status_names_of_the_todo_list() {
    let todos = plan_todos(&json!([
        {"step": "one", "status": "completed"},
        {"step": "two", "status": "inProgress"},
        {"step": "three", "status": "pending"}]));
    let statuses: Vec<&str> = todos.iter().map(|t| t.status.as_str()).collect();
    assert_eq!(statuses, ["completed", "in_progress", "pending"]);
}
