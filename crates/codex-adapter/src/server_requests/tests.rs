use super::*;

fn write(outcome: Outcome) -> Value {
    match outcome {
        Outcome::Write(value) => value,
        Outcome::Ask { .. } => json!("asked"),
    }
}

fn user_input() -> Value {
    json!({
        "itemId": "call 1",
        "questions": [
            {"id": "a", "header": "H", "question": "Q1", "options": [{"label": "yes", "description": ""}]},
            {"id": "b", "header": "H", "question": "Q2", "options": null},
        ],
    })
}

#[test]
fn a_command_approval_is_accepted_in_normal_mode_and_declined_in_read_only_mode() {
    let mut requests = ServerRequests::default();
    let method = "item/commandExecution/requestApproval";
    let normal = write(requests.handle(json!(7), method, &Value::Null, Mode::Normal));
    let read_only = write(requests.handle(json!("x"), method, &Value::Null, Mode::ReadOnly));
    assert_eq!(normal, json!({"id": 7, "result": {"decision": "accept"}}));
    assert_eq!(
        read_only,
        json!({"id": "x", "result": {"decision": "decline"}})
    );
}

#[test]
fn a_file_change_approval_follows_the_mode() {
    let mut requests = ServerRequests::default();
    let method = "item/fileChange/requestApproval";
    let read_only = write(requests.handle(json!(1), method, &Value::Null, Mode::ReadOnly));
    assert_eq!(read_only["result"]["decision"], "decline");
}

#[test]
fn legacy_approvals_use_their_own_vocabulary() {
    let mut requests = ServerRequests::default();
    let normal =
        write(requests.handle(json!(1), "execCommandApproval", &Value::Null, Mode::Normal));
    let denied =
        write(requests.handle(json!(2), "applyPatchApproval", &Value::Null, Mode::ReadOnly));
    assert_eq!(normal["result"]["decision"], "approved");
    assert!(denied["result"]["decision"]["denied"].is_object());
}

#[test]
fn a_permissions_request_grants_the_profile_only_in_normal_mode() {
    let mut requests = ServerRequests::default();
    let params = json!({"permissions": {"network": {"enabled": true}}});
    let method = "item/permissions/requestApproval";
    let normal = write(requests.handle(json!(1), method, &params, Mode::Normal));
    let read_only = write(requests.handle(json!(2), method, &params, Mode::ReadOnly));
    assert_eq!(normal["result"]["permissions"], params["permissions"]);
    assert_eq!(read_only["result"]["permissions"], json!({}));
    assert_eq!(read_only["result"]["scope"], "turn");
}

#[test]
fn an_elicitation_is_declined() {
    let mut requests = ServerRequests::default();
    let out = write(requests.handle(
        json!(3),
        "mcpServer/elicitation/request",
        &Value::Null,
        Mode::Normal,
    ));
    assert_eq!(out["result"]["action"], "decline");
}

#[test]
fn an_unknown_request_gets_method_not_found() {
    let mut requests = ServerRequests::default();
    let out = write(requests.handle(json!(3), "something/new", &Value::Null, Mode::Normal));
    assert_eq!(out["error"]["code"], -32601);
}

#[test]
fn user_input_is_asked_and_answered_once_every_question_has_an_answer() {
    let mut requests = ServerRequests::default();
    let outcome = requests.handle(
        json!(9),
        "item/tool/requestUserInput",
        &user_input(),
        Mode::Normal,
    );
    let Outcome::Ask {
        message, tool_id, ..
    } = outcome
    else {
        panic!("the request was not surfaced");
    };
    assert_eq!(tool_id, "call_1");
    let AdapterMessage::AskUserQuestion { questions, .. } = *message else {
        panic!("not a question");
    };
    assert_eq!(questions.len(), 2);
    assert_eq!(questions[0].options[0].value, "yes");
    assert!(questions[1].options.is_empty());
    assert_eq!(requests.answer("call_1", 0, "yes"), Ok(None));
    let done = requests.answer("call_1", 1, "free text");
    assert_eq!(
        done,
        Ok(Some(json!({"id": 9, "result": {"answers": {
            "a": {"answers": ["yes"]},
            "b": {"answers": ["free text"]},
        }}})))
    );
    assert!(requests.answer("call_1", 0, "again").is_err());
}

#[test]
fn an_answer_twice_or_out_of_range_is_refused_and_keeps_the_question_open() {
    let mut requests = ServerRequests::default();
    let _ = requests.handle(
        json!(9),
        "item/tool/requestUserInput",
        &user_input(),
        Mode::Normal,
    );
    assert!(requests.answer("call_1", 5, "x").is_err());
    assert_eq!(requests.answer("call_1", 0, "yes"), Ok(None));
    assert!(requests.answer("call_1", 0, "again").is_err());
    assert_eq!(
        requests.answer("call_1", 1, "z").map(|v| v.is_some()),
        Ok(true)
    );
}

#[test]
fn more_questions_than_the_protocol_allows_are_rejected() {
    let mut requests = ServerRequests::default();
    let many: Vec<Value> = (0..=MAX_QUESTIONS)
        .map(|i| json!({"id": i.to_string(), "question": "q"}))
        .collect();
    let params = json!({"itemId": "i", "questions": many});
    let out = write(requests.handle(
        json!(1),
        "item/tool/requestUserInput",
        &params,
        Mode::Normal,
    ));
    assert!(out["error"].is_object());
}

#[test]
fn a_resolved_request_drops_its_questions() {
    let mut requests = ServerRequests::default();
    let _ = requests.handle(
        json!(9),
        "item/tool/requestUserInput",
        &user_input(),
        Mode::Normal,
    );
    requests.resolved(&json!(9));
    assert!(requests.answer("call_1", 0, "yes").is_err());
}
