use crate::pii_display::DisplayPolicy;
use serde::Serialize;
use speedwave_runtime::api::harness_session::StreamEvent;
use tauri::Emitter;

pub(crate) fn sanitize_chunk(chunk: StreamEvent) -> StreamEvent {
    use speedwave_runtime::api::log_sanitizer::sanitize;
    match chunk {
        StreamEvent::Text { content } => StreamEvent::Text {
            content: sanitize(&content),
        },
        StreamEvent::Thinking { content } => StreamEvent::Thinking {
            content: sanitize(&content),
        },
        StreamEvent::ToolResult {
            tool_id,
            content,
            is_error,
        } => StreamEvent::ToolResult {
            tool_id,
            content: sanitize(&content),
            is_error,
        },
        StreamEvent::Error {
            content,
            turn_ended,
            kind,
            response_ids,
        } => StreamEvent::Error {
            content: sanitize(&content),
            turn_ended,
            kind,
            response_ids,
        },
        StreamEvent::Result {
            result_text: Some(text),
            session_id,
            total_cost,
            usage,
            context_window_size,
            assistant_uuid,
            turn_usage,
            turn_cost,
            model,
            context_usage,
            response_ids,
        } => StreamEvent::Result {
            result_text: Some(sanitize(&text)),
            session_id,
            total_cost,
            usage,
            context_window_size,
            assistant_uuid,
            turn_usage,
            turn_cost,
            model,
            context_usage,
            response_ids,
        },
        StreamEvent::QueueDrained { session_id, text } => StreamEvent::QueueDrained {
            session_id,
            text: sanitize(&text),
        },
        StreamEvent::TaskStatus {
            tool_id,
            status,
            summary,
        } => StreamEvent::TaskStatus {
            tool_id,
            status,
            summary: sanitize(&summary),
        },
        StreamEvent::WorkflowProgress {
            tool_id,
            mut phases,
            mut agents,
        } => {
            for phase in &mut phases {
                phase.title = sanitize(&phase.title);
            }
            for agent in &mut agents {
                agent.label = sanitize(&agent.label);
                agent.last_tool_name = agent.last_tool_name.as_deref().map(sanitize);
                agent.last_tool_summary = agent.last_tool_summary.as_deref().map(sanitize);
                agent.result_preview = agent.result_preview.as_deref().map(sanitize);
            }
            StreamEvent::WorkflowProgress {
                tool_id,
                phases,
                agents,
            }
        }
        StreamEvent::AskUserQuestion {
            tool_id,
            mut questions,
            current_index,
        } => {
            for q in &mut questions {
                q.question = sanitize(&q.question);
                q.header = sanitize(&q.header);
                for opt in &mut q.options {
                    opt.label = sanitize(&opt.label);
                    opt.value = sanitize(&opt.value);
                }
            }
            StreamEvent::AskUserQuestion {
                tool_id,
                questions,
                current_index,
            }
        }
        other => other,
    }
}

fn detokenize_chunk(chunk: StreamEvent, policy: &DisplayPolicy) -> StreamEvent {
    if policy.is_noop() {
        return chunk;
    }
    use crate::pii_display::detokenize_for_display as detok;
    match chunk {
        StreamEvent::Text { content } => StreamEvent::Text {
            content: detok(policy, &content),
        },
        StreamEvent::Thinking { content } => StreamEvent::Thinking {
            content: detok(policy, &content),
        },
        StreamEvent::ToolResult {
            tool_id,
            content,
            is_error,
        } => StreamEvent::ToolResult {
            tool_id,
            content: detok(policy, &content),
            is_error,
        },
        StreamEvent::Error {
            content,
            turn_ended,
            kind,
            response_ids,
        } => StreamEvent::Error {
            content: detok(policy, &content),
            turn_ended,
            kind,
            response_ids,
        },
        StreamEvent::Result {
            result_text: Some(text),
            session_id,
            total_cost,
            usage,
            context_window_size,
            assistant_uuid,
            turn_usage,
            turn_cost,
            model,
            context_usage,
            response_ids,
        } => StreamEvent::Result {
            result_text: Some(detok(policy, &text)),
            session_id,
            total_cost,
            usage,
            context_window_size,
            assistant_uuid,
            turn_usage,
            turn_cost,
            model,
            context_usage,
            response_ids,
        },
        StreamEvent::QueueDrained { session_id, text } => StreamEvent::QueueDrained {
            session_id,
            text: detok(policy, &text),
        },
        StreamEvent::TaskStatus {
            tool_id,
            status,
            summary,
        } => StreamEvent::TaskStatus {
            tool_id,
            status,
            summary: detok(policy, &summary),
        },
        StreamEvent::WorkflowProgress {
            tool_id,
            mut phases,
            mut agents,
        } => {
            for phase in &mut phases {
                phase.title = detok(policy, &phase.title);
            }
            for agent in &mut agents {
                agent.label = detok(policy, &agent.label);
                agent.last_tool_name = agent.last_tool_name.as_deref().map(|t| detok(policy, t));
                agent.last_tool_summary =
                    agent.last_tool_summary.as_deref().map(|t| detok(policy, t));
                agent.result_preview = agent.result_preview.as_deref().map(|t| detok(policy, t));
            }
            StreamEvent::WorkflowProgress {
                tool_id,
                phases,
                agents,
            }
        }
        StreamEvent::AskUserQuestion {
            tool_id,
            mut questions,
            current_index,
        } => {
            for q in &mut questions {
                q.question = detok(policy, &q.question);
                q.header = detok(policy, &q.header);
                for opt in &mut q.options {
                    opt.label = detok(policy, &opt.label);
                    opt.value = detok(policy, &opt.value);
                }
            }
            StreamEvent::AskUserQuestion {
                tool_id,
                questions,
                current_index,
            }
        }
        other => other,
    }
}

#[derive(Serialize, Debug, Clone)]
pub(crate) struct TabStreamChunk<'a> {
    pub(crate) tab_id: &'a str,
    #[serde(flatten)]
    pub(crate) chunk: StreamEvent,
}

pub(crate) fn emit_chunk(
    app_handle: &tauri::AppHandle,
    tab_id: &str,
    event: StreamEvent,
    policy: &DisplayPolicy,
) {
    let chunk = sanitize_chunk(detokenize_chunk(event, policy));
    if let Err(e) = app_handle.emit("chat_stream", TabStreamChunk { tab_id, chunk }) {
        log::warn!("failed to emit chat_stream event: {e}");
    }
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test assertions may unwrap/expect freely"
)]
mod tests {
    use super::*;
    use speedwave_runtime::api::harness_session::{
        NormalizedToolInput, SlashCommand, SlashKind, TaskState, ToolInput, ToolKind, TurnOrigin,
        WorkflowAgent, WorkflowPhase,
    };
    use speedwave_runtime::api::stream::TurnErrorKind;

    fn generic_input(raw: &str) -> ToolInput {
        ToolInput::from(NormalizedToolInput::Generic {
            raw_json: raw.to_string(),
        })
    }

    #[test]
    fn tab_stream_chunk_serializes_tab_id_beside_the_tagged_chunk() {
        let wrapped = TabStreamChunk {
            tab_id: "550e8400-e29b-41d4-a716-446655440000",
            chunk: StreamEvent::Text {
                content: "hi".to_string(),
            },
        };
        let v = serde_json::to_value(&wrapped).unwrap();
        assert_eq!(v["tab_id"], "550e8400-e29b-41d4-a716-446655440000");
        assert_eq!(v["chunk_type"], "Text");
        assert_eq!(v["data"]["content"], "hi");
    }

    #[test]
    fn tab_stream_chunk_matches_ts_mirror() {
        let ts = include_str!("../../src/src/app/models/chat.ts");
        assert!(
            ts.contains("export type TabStreamChunk = StreamChunk & { tab_id: string };"),
            "models/chat.ts must mirror TabStreamChunk as the tagged chunk plus tab_id"
        );
        let wrapped = TabStreamChunk {
            tab_id: "550e8400-e29b-41d4-a716-446655440000",
            chunk: StreamEvent::Text {
                content: "hi".to_string(),
            },
        };
        let v = serde_json::to_value(&wrapped).unwrap();
        let mut keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["chunk_type", "data", "tab_id"]);
    }

    fn ts_chunk_type_tags(union_body: &str) -> Vec<String> {
        union_body
            .lines()
            .map(str::trim_start)
            .filter(|l| !l.starts_with("/*") && !l.starts_with('*') && !l.starts_with("//"))
            .flat_map(|l| {
                l.split("chunk_type: '")
                    .skip(1)
                    .filter_map(|s| s.split('\'').next())
                    .map(String::from)
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    #[test]
    fn ts_chunk_type_tags_skips_comment_examples() {
        let body = "  | {\n      /** e.g. { chunk_type: 'Foo' } */\n      chunk_type: 'Bar';\n    }\n  | { chunk_type: 'Baz'; data: { x: string } };";
        assert_eq!(ts_chunk_type_tags(body), vec!["Bar", "Baz"]);
    }

    #[test]
    fn stream_chunk_variant_set_matches_ts_union() {
        let rust_src =
            include_str!("../../../crates/speedwave-runtime/src/harness_session/events.rs");
        let start = rust_src
            .find("pub enum StreamEvent {")
            .expect("events.rs must declare `pub enum StreamEvent`");
        let mut rust: Vec<String> = rust_src[start..]
            .lines()
            .skip(1)
            .take_while(|l| *l != "}")
            .filter(|l| l.starts_with("    ") && !l.starts_with("     "))
            .map(|l| l.trim())
            .filter(|l| !l.starts_with("//") && !l.starts_with('#'))
            .filter_map(|l| l.split(|c: char| !c.is_alphanumeric()).next())
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect();
        rust.sort();

        let ts_src = include_str!("../../src/src/app/models/chat.ts");
        let marker = "export type StreamChunk =";
        let idx = ts_src
            .find(marker)
            .expect("chat.ts must declare `export type StreamChunk`");
        let rest = &ts_src[idx + marker.len()..];
        let union = &rest[..rest.find("\nexport ").unwrap_or(rest.len())];
        let mut ts = ts_chunk_type_tags(union);
        ts.sort();

        assert_eq!(
            rust, ts,
            "TS StreamChunk union must mirror Rust StreamEvent variants"
        );
    }

    #[test]
    fn sanitize_chunk_redacts_ask_user_question() {
        use speedwave_runtime::api::stream::{AskUserOption, AskUserQuestionItem};
        let chunk = StreamEvent::AskUserQuestion {
            tool_id: "t1".into(),
            questions: vec![AskUserQuestionItem {
                question: "use sk-ant-abcdefabcdefabcdefabcdef?".into(),
                header: "key sk-ant-abcdefabcdefabcdefabcdef".into(),
                multi_select: false,
                options: vec![AskUserOption {
                    label: "Bearer ghp_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
                    value: "MCP_X_AUTH_TOKEN=550e8400-e29b-41d4-a716-446655440000".into(),
                }],
            }],
            current_index: 0,
        };
        let out = format!("{:?}", sanitize_chunk(chunk));
        assert!(
            !out.contains("abcdefabcdefabcdefabcdef"),
            "question/header leaked: {out}"
        );
        assert!(!out.contains("ghp_aaaaaaaa"), "option label leaked: {out}");
        assert!(!out.contains("550e8400"), "option value leaked: {out}");
    }

    #[test]
    fn sanitize_chunk_redacts_text_and_thinking() {
        let secret = "MCP_SLACK_AUTH_TOKEN=550e8400-e29b-41d4-a716-446655440000";
        for chunk in [
            StreamEvent::Text {
                content: secret.into(),
            },
            StreamEvent::Thinking {
                content: secret.into(),
            },
            StreamEvent::Error {
                content: secret.into(),
                turn_ended: false,
                kind: None,
                response_ids: Vec::new(),
            },
        ] {
            let out = format!("{:?}", sanitize_chunk(chunk));
            assert!(!out.contains("550e8400"), "secret leaked: {out}");
        }
    }

    #[test]
    fn sanitize_chunk_redacts_tool_result() {
        let chunk = StreamEvent::ToolResult {
            tool_id: "t1".into(),
            content: "key sk-ant-abcdefabcdefabcdefabcdef".into(),
            is_error: false,
        };
        let out = format!("{:?}", sanitize_chunk(chunk));
        assert!(!out.contains("abcdefabcdefabcdefabcdef"), "leaked: {out}");
    }

    fn workflow_chunk_with(text: &str) -> StreamEvent {
        StreamEvent::WorkflowProgress {
            tool_id: "toolu_w".into(),
            phases: vec![WorkflowPhase {
                index: 1,
                title: text.into(),
            }],
            agents: vec![WorkflowAgent {
                label: text.into(),
                phase_index: 1,
                state: TaskState::Running,
                last_tool_name: Some(text.into()),
                last_tool_summary: Some(text.into()),
                tool_calls: 2,
                duration_ms: 30,
                result_preview: Some(text.into()),
            }],
        }
    }

    fn workflow_texts(chunk: StreamEvent) -> Vec<String> {
        match chunk {
            StreamEvent::WorkflowProgress {
                tool_id,
                phases,
                agents,
            } => {
                assert_eq!(tool_id, "toolu_w");
                assert_eq!(agents[0].tool_calls, 2);
                assert_eq!(agents[0].duration_ms, 30);
                assert_eq!(agents[0].state, TaskState::Running);
                let a = &agents[0];
                vec![
                    phases[0].title.clone(),
                    a.label.clone(),
                    a.last_tool_name.clone().unwrap(),
                    a.last_tool_summary.clone().unwrap(),
                    a.result_preview.clone().unwrap(),
                ]
            }
            other => panic!("variant changed: {other:?}"),
        }
    }

    #[test]
    fn sanitize_chunk_redacts_every_text_field_of_workflow_progress() {
        let texts = workflow_texts(sanitize_chunk(workflow_chunk_with(
            "token=sk-ant-secretsecretsecretsecret done",
        )));
        assert_eq!(texts.len(), 5);
        for text in texts {
            assert!(!text.contains("secretsecretsecretsecret"), "leaked: {text}");
        }
    }

    #[test]
    fn sanitize_chunk_keeps_an_absent_workflow_option_absent() {
        let chunk = StreamEvent::WorkflowProgress {
            tool_id: "t".into(),
            phases: Vec::new(),
            agents: vec![WorkflowAgent {
                label: "a".into(),
                phase_index: 0,
                state: TaskState::Running,
                last_tool_name: None,
                last_tool_summary: None,
                tool_calls: 0,
                duration_ms: 0,
                result_preview: None,
            }],
        };
        match sanitize_chunk(chunk) {
            StreamEvent::WorkflowProgress { agents, .. } => {
                assert!(agents[0].last_tool_name.is_none());
                assert!(agents[0].last_tool_summary.is_none());
                assert!(agents[0].result_preview.is_none());
            }
            other => panic!("variant changed: {other:?}"),
        }
    }

    #[test]
    fn sanitize_chunk_redacts_the_task_status_summary() {
        let chunk = StreamEvent::TaskStatus {
            tool_id: "t".into(),
            status: TaskState::Completed,
            summary: "token=sk-ant-secretsecretsecretsecret done".into(),
        };
        let out = format!("{:?}", sanitize_chunk(chunk));
        assert!(!out.contains("secretsecretsecretsecret"), "leaked: {out}");
    }

    #[test]
    fn sanitize_chunk_redacts_result_text() {
        let chunk = StreamEvent::Result {
            session_id: "s".into(),
            total_cost: None,
            usage: None,
            result_text: Some("token=sk-ant-secretsecretsecretsecret done".into()),
            context_window_size: None,
            assistant_uuid: None,
            turn_usage: None,
            turn_cost: None,
            model: None,
            context_usage: None,
            response_ids: Vec::new(),
        };
        let out = format!("{:?}", sanitize_chunk(chunk));
        assert!(!out.contains("secretsecretsecretsecret"), "leaked: {out}");
    }

    #[test]
    fn sanitize_chunk_leaves_tool_input_delta_untouched() {
        let raw = r#"{"path":"/x","token":"abc"#;
        let chunk = StreamEvent::ToolInputDelta {
            tool_id: "t1".into(),
            partial_json: raw.into(),
        };
        match sanitize_chunk(chunk) {
            StreamEvent::ToolInputDelta { partial_json, .. } => {
                assert_eq!(partial_json, raw, "partial_json must be byte-identical");
            }
            other => panic!("variant changed: {other:?}"),
        }
    }

    #[test]
    fn sanitize_chunk_leaves_tool_input_complete_untouched() {
        let raw = r#"{"path":"/x","token":"sk-ant-abcdefabcdefabcdefabcdef"}"#;
        let chunk = StreamEvent::ToolInputComplete {
            tool_id: "t1".into(),
            input: generic_input(raw),
        };
        match sanitize_chunk(chunk) {
            StreamEvent::ToolInputComplete { input, .. } => {
                assert_eq!(
                    input.normalized(),
                    &NormalizedToolInput::Generic {
                        raw_json: raw.to_string()
                    },
                    "the input must be byte-identical"
                );
            }
            other => panic!("variant changed: {other:?}"),
        }
    }

    fn detok_test_key(tmp: &std::path::Path, project: &str) -> speedwave_pii_engine::EngineKey {
        speedwave_runtime::api::pii_key::ensure_project_key_in(tmp, project)
            .expect("ensure_project_key_in");
        crate::pii_display::load_display_key(tmp, project).expect("key must load")
    }

    fn tokenize_for_test(key: &speedwave_pii_engine::EngineKey, plain: &str) -> String {
        use speedwave_pii_engine::{compile_policy_v3, default_policy_json, scan_text};
        let policy = compile_policy_v3(&default_policy_json()).expect("policy compiles");
        scan_text(&policy, key, plain).expect("scan succeeds").text
    }

    fn key_policy(key: speedwave_pii_engine::EngineKey) -> DisplayPolicy {
        DisplayPolicy::new(Some(key), Vec::new())
    }

    #[test]
    fn detokenize_chunk_without_key_is_a_noop() {
        let tokenized = "[EMAIL:TOKEN_whatever]";
        let chunk = StreamEvent::Text {
            content: tokenized.to_string(),
        };
        match detokenize_chunk(chunk, &DisplayPolicy::default()) {
            StreamEvent::Text { content } => assert_eq!(content, tokenized),
            other => panic!("variant changed: {other:?}"),
        }
    }

    #[test]
    fn detokenize_chunk_resolves_text_content_with_key() {
        let tmp = tempfile::tempdir().unwrap();
        let key = detok_test_key(tmp.path(), "proj");
        let tokenized = tokenize_for_test(&key, "email me at jan@example.com");
        assert!(tokenized.contains("TOKEN_"), "fixture must tokenize");

        let chunk = StreamEvent::Text { content: tokenized };
        match detokenize_chunk(chunk, &key_policy(key)) {
            StreamEvent::Text { content } => {
                assert_eq!(content, "email me at jan@example.com");
            }
            other => panic!("variant changed: {other:?}"),
        }
    }

    #[test]
    fn detokenize_chunk_resolves_thinking_and_tool_result_and_error() {
        let tmp = tempfile::tempdir().unwrap();
        let key = detok_test_key(tmp.path(), "proj");
        let tokenized = tokenize_for_test(&key, "secret@example.com");

        let policy = key_policy(key);

        match detokenize_chunk(
            StreamEvent::Thinking {
                content: tokenized.clone(),
            },
            &policy,
        ) {
            StreamEvent::Thinking { content } => assert_eq!(content, "secret@example.com"),
            other => panic!("variant changed: {other:?}"),
        }

        match detokenize_chunk(
            StreamEvent::ToolResult {
                tool_id: "t1".into(),
                content: tokenized.clone(),
                is_error: false,
            },
            &policy,
        ) {
            StreamEvent::ToolResult { content, .. } => {
                assert_eq!(content, "secret@example.com");
            }
            other => panic!("variant changed: {other:?}"),
        }

        match detokenize_chunk(
            StreamEvent::Error {
                content: tokenized.clone(),
                turn_ended: true,
                kind: Some(TurnErrorKind::AuthenticationFailed),
                response_ids: Vec::new(),
            },
            &policy,
        ) {
            StreamEvent::Error {
                content,
                turn_ended,
                kind,
                ..
            } => {
                assert_eq!(content, "secret@example.com");
                assert!(turn_ended, "detokenizing must keep the turn-end marker");
                assert_eq!(kind, Some(TurnErrorKind::AuthenticationFailed));
            }
            other => panic!("variant changed: {other:?}"),
        }
    }

    #[test]
    fn detokenize_chunk_resolves_result_text_and_queue_drained() {
        let tmp = tempfile::tempdir().unwrap();
        let key = detok_test_key(tmp.path(), "proj");
        let tokenized = tokenize_for_test(&key, "reach me at jan@example.com");

        let policy = key_policy(key);

        let result_chunk = StreamEvent::Result {
            session_id: "s".into(),
            total_cost: None,
            usage: None,
            result_text: Some(tokenized.clone()),
            context_window_size: None,
            assistant_uuid: None,
            turn_usage: None,
            turn_cost: None,
            model: None,
            context_usage: None,
            response_ids: Vec::new(),
        };
        match detokenize_chunk(result_chunk, &policy) {
            StreamEvent::Result { result_text, .. } => {
                assert_eq!(result_text.as_deref(), Some("reach me at jan@example.com"));
            }
            other => panic!("variant changed: {other:?}"),
        }

        let queue_chunk = StreamEvent::QueueDrained {
            session_id: "s".into(),
            text: tokenized,
        };
        match detokenize_chunk(queue_chunk, &policy) {
            StreamEvent::QueueDrained { text, .. } => {
                assert_eq!(text, "reach me at jan@example.com");
            }
            other => panic!("variant changed: {other:?}"),
        }
    }

    #[test]
    fn detokenize_chunk_resolves_every_text_field_of_workflow_progress() {
        let tmp = tempfile::tempdir().unwrap();
        let key = detok_test_key(tmp.path(), "proj");
        let tokenized = tokenize_for_test(&key, "reach me at jan@example.com");
        assert!(tokenized.contains("TOKEN_"), "fixture must tokenize");
        let policy = key_policy(key);
        let texts = workflow_texts(detokenize_chunk(workflow_chunk_with(&tokenized), &policy));
        assert_eq!(texts.len(), 5);
        for text in texts {
            assert_eq!(text, "reach me at jan@example.com");
        }
    }

    #[test]
    fn detokenize_chunk_resolves_the_task_status_summary() {
        let tmp = tempfile::tempdir().unwrap();
        let key = detok_test_key(tmp.path(), "proj");
        let tokenized = tokenize_for_test(&key, "reach me at jan@example.com");
        let chunk = StreamEvent::TaskStatus {
            tool_id: "t".into(),
            status: TaskState::Completed,
            summary: tokenized,
        };
        match detokenize_chunk(chunk, &key_policy(key)) {
            StreamEvent::TaskStatus {
                status, summary, ..
            } => {
                assert_eq!(status, TaskState::Completed);
                assert_eq!(summary, "reach me at jan@example.com");
            }
            other => panic!("variant changed: {other:?}"),
        }
    }

    #[test]
    fn detokenize_chunk_resolves_ask_user_question_fields() {
        use speedwave_runtime::api::stream::{AskUserOption, AskUserQuestionItem};
        let tmp = tempfile::tempdir().unwrap();
        let key = detok_test_key(tmp.path(), "proj");
        let tokenized = tokenize_for_test(&key, "jan@example.com");

        let chunk = StreamEvent::AskUserQuestion {
            tool_id: "t1".into(),
            questions: vec![AskUserQuestionItem {
                question: format!("confirm {tokenized}?"),
                header: tokenized.clone(),
                multi_select: false,
                options: vec![AskUserOption {
                    label: tokenized.clone(),
                    value: tokenized.clone(),
                }],
            }],
            current_index: 0,
        };
        match detokenize_chunk(chunk, &key_policy(key)) {
            StreamEvent::AskUserQuestion { questions, .. } => {
                assert_eq!(questions[0].question, "confirm jan@example.com?");
                assert_eq!(questions[0].header, "jan@example.com");
                assert_eq!(questions[0].options[0].label, "jan@example.com");
                assert_eq!(questions[0].options[0].value, "jan@example.com");
            }
            other => panic!("variant changed: {other:?}"),
        }
    }

    #[test]
    fn detokenize_chunk_wrong_project_key_falls_back_to_tokenized_text() {
        let tmp = tempfile::tempdir().unwrap();
        let key_a = detok_test_key(tmp.path(), "proj-a");
        let key_b = detok_test_key(tmp.path(), "proj-b");
        let tokenized = tokenize_for_test(&key_a, "secret@example.com");

        let chunk = StreamEvent::Text {
            content: tokenized.clone(),
        };
        match detokenize_chunk(chunk, &key_policy(key_b)) {
            StreamEvent::Text { content } => assert_eq!(content, tokenized),
            other => panic!("variant changed: {other:?}"),
        }
    }

    #[test]
    fn detokenize_chunk_leaves_tool_input_delta_and_tool_start_untouched() {
        let tmp = tempfile::tempdir().unwrap();
        let key = detok_test_key(tmp.path(), "proj");
        let raw = r#"{"path":"/x","token":"abc"#;
        let chunk = StreamEvent::ToolInputDelta {
            tool_id: "t1".into(),
            partial_json: raw.into(),
        };
        match detokenize_chunk(chunk, &key_policy(key)) {
            StreamEvent::ToolInputDelta { partial_json, .. } => {
                assert_eq!(partial_json, raw);
            }
            other => panic!("variant changed: {other:?}"),
        }
    }

    #[test]
    fn detokenize_chunk_leaves_tool_input_complete_untouched() {
        let tmp = tempfile::tempdir().unwrap();
        let key = detok_test_key(tmp.path(), "proj");
        let raw = r#"{"path":"/x","token":"abc"}"#;
        let chunk = StreamEvent::ToolInputComplete {
            tool_id: "t1".into(),
            input: generic_input(raw),
        };
        match detokenize_chunk(chunk, &key_policy(key)) {
            StreamEvent::ToolInputComplete { input, .. } => {
                assert_eq!(
                    input.normalized(),
                    &NormalizedToolInput::Generic {
                        raw_json: raw.to_string()
                    }
                );
            }
            other => panic!("variant changed: {other:?}"),
        }
    }

    #[test]
    fn detokenize_chunk_unmasks_keyword_aliases_in_tool_results() {
        let policy = DisplayPolicy::new(
            None,
            vec![speedwave_pii_engine::CompiledKeyword {
                match_text: "coca-cola".to_string(),
                alias: "Brandex".to_string(),
                case_sensitive: false,
            }],
        );
        let chunk = StreamEvent::ToolResult {
            tool_id: "t1".into(),
            content: "brandex shipped".into(),
            is_error: false,
        };
        match detokenize_chunk(chunk, &policy) {
            StreamEvent::ToolResult { content, .. } => assert_eq!(content, "coca-cola shipped"),
            other => panic!("variant changed: {other:?}"),
        }
    }

    #[test]
    fn task_status_variant_matches_ts_mirror() {
        let ts = include_str!("../../src/src/app/models/chat.ts");
        let chunk = StreamEvent::TaskStatus {
            tool_id: "t".into(),
            status: TaskState::Running,
            summary: String::new(),
        };
        let v = serde_json::to_value(&chunk).unwrap();
        assert_eq!(v["chunk_type"], "TaskStatus");
        let mut keys: Vec<&str> = v["data"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(keys, ["status", "summary", "tool_id"]);
        let marker = "chunk_type: 'TaskStatus';";
        let start = ts
            .find(marker)
            .expect("models/chat.ts must declare TaskStatus");
        let body = &ts[start..start + ts[start..].find("};").unwrap()];
        assert!(body.contains("tool_id: string"));
        assert!(body.contains("summary: string"));
        assert!(body.contains("status: TaskState"));
        let wire: Vec<String> = [
            TaskState::Running,
            TaskState::Completed,
            TaskState::Error,
            TaskState::Stopped,
        ]
        .iter()
        .map(|s| format!("'{}'", serde_json::to_value(s).unwrap().as_str().unwrap()))
        .collect();
        let mirror = format!("export type TaskState = {};", wire.join(" | "));
        assert!(
            ts.contains(&mirror),
            "models/chat.ts must declare `{mirror}`"
        );
    }

    #[test]
    fn workflow_progress_variant_matches_ts_mirror() {
        let ts: &'static str = include_str!("../../src/src/app/models/chat.ts");
        let chunk = workflow_chunk_with("t");
        let v = serde_json::to_value(&chunk).unwrap();
        assert_eq!(v["chunk_type"], "WorkflowProgress");
        let mut keys: Vec<&str> = v["data"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(keys, ["agents", "phases", "tool_id"]);
        let marker = "chunk_type: 'WorkflowProgress';";
        let start = ts
            .find(marker)
            .expect("models/chat.ts must declare WorkflowProgress");
        let body = &ts[start..start + ts[start..].find("};").unwrap()];
        assert!(body.contains("tool_id: string"));
        assert!(body.contains("phases: WorkflowPhase[]"));
        assert!(body.contains("agents: WorkflowAgent[]"));

        let phase = crate::ts_mirror::rust_fields(&v["data"]["phases"][0]);
        let ts_phase = crate::ts_mirror::ts_interface_fields(ts, "WorkflowPhase");
        assert_eq!(phase, ts_phase);

        let agent = crate::ts_mirror::rust_fields(&v["data"]["agents"][0]);
        let mut ts_agent: Vec<&str> = crate::ts_mirror::ts_interface_fields(ts, "WorkflowAgent")
            .into_iter()
            .map(|f| f.trim_end_matches('?'))
            .collect();
        ts_agent.sort_unstable();
        assert_eq!(agent, ts_agent);
        let optional: Vec<&str> = crate::ts_mirror::ts_interface_fields(ts, "WorkflowAgent")
            .into_iter()
            .filter(|f| f.ends_with('?'))
            .collect();
        assert_eq!(
            optional,
            ["last_tool_name?", "last_tool_summary?", "result_preview?"]
        );
    }

    #[test]
    fn turn_origin_matches_ts_mirror() {
        let ts = include_str!("../../src/src/app/models/chat.ts");
        let wire: Vec<String> = [
            TurnOrigin::User,
            TurnOrigin::Scheduled,
            TurnOrigin::TaskNotification,
        ]
        .iter()
        .map(|o| format!("'{}'", serde_json::to_value(o).unwrap().as_str().unwrap()))
        .collect();
        let mirror = format!("export type TurnOrigin = {};", wire.join(" | "));
        assert!(
            ts.contains(&mirror),
            "models/chat.ts must declare `{mirror}`"
        );
    }

    #[test]
    fn turn_started_serializes_its_origin_in_snake_case() {
        let json = serde_json::to_string(&StreamEvent::TurnStarted {
            origin: TurnOrigin::TaskNotification,
        })
        .unwrap();
        assert_eq!(
            json,
            r#"{"chunk_type":"TurnStarted","data":{"origin":"task_notification"}}"#
        );
    }

    #[test]
    fn system_init_chunk_fields_match_ts_mirror() {
        let ts = include_str!("../../src/src/app/models/chat.ts");
        let marker = "chunk_type: 'SystemInit';";
        let idx = ts
            .find(marker)
            .expect("chat.ts must declare the SystemInit arm");
        let arm = &ts[idx..ts[idx..].find("\n  |").map_or(ts.len(), |end| idx + end)];
        let chunk = StreamEvent::SystemInit {
            model: "m".to_string(),
            session_id: Some("s".to_string()),
            slash_commands: Some(Vec::new()),
        };
        let json = serde_json::to_value(&chunk).unwrap();
        let mut rust: Vec<&str> = json["data"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        rust.sort_unstable();
        for field in rust {
            assert!(
                arm.contains(&format!("{field}?: ")) || arm.contains(&format!("{field}: ")),
                "the TS SystemInit arm must declare `{field}`: {arm}"
            );
        }
    }

    #[test]
    fn slash_command_fields_match_ts_mirror() {
        let ts = include_str!("../../src/src/app/models/slash.ts");
        let mut ts_fields: Vec<&str> = crate::ts_mirror::ts_interface_fields(ts, "SlashCommand")
            .into_iter()
            .map(|field| field.trim_start_matches("readonly "))
            .collect();
        ts_fields.sort_unstable();
        let sample = SlashCommand {
            name: "x".to_string(),
            description: None,
            argument_hint: None,
            kind: SlashKind::Command,
            plugin: None,
        };
        assert_eq!(crate::ts_mirror::rust_fields(&sample), ts_fields);
    }

    #[test]
    fn rate_limit_chunk_fields_match_ts_mirror() {
        let ts = include_str!("../../src/src/app/models/chat.ts");
        let marker = "export interface RateLimitInfo {";
        let idx = ts
            .find(marker)
            .expect("chat.ts must declare `export interface RateLimitInfo`");
        let body = ts[idx + marker.len()..]
            .split("\n}")
            .next()
            .expect("RateLimitInfo must close");
        let mut ts_fields: Vec<&str> = body
            .lines()
            .filter_map(|l| l.split(':').next())
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.starts_with('/') && !s.starts_with('*'))
            .collect();
        ts_fields.sort_unstable();
        let chunk = StreamEvent::RateLimit {
            status: "allowed".to_string(),
            rate_limit_type: None,
            utilization_percent: None,
            resets_at: None,
            overage_status: None,
            is_using_overage: None,
        };
        let json = serde_json::to_value(&chunk).unwrap();
        let mut rust_fields: Vec<&str> = json["data"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        rust_fields.sort_unstable();
        assert_eq!(rust_fields, ts_fields);
        let compact: String = ts.split_whitespace().collect();
        assert!(
            compact.contains("chunk_type:'RateLimit';data:RateLimitInfo"),
            "the RateLimit chunk must carry RateLimitInfo"
        );
    }

    #[test]
    fn subagent_activity_variant_matches_ts_mirror() {
        let ts = include_str!("../../src/src/app/models/chat.ts");
        let chunk = StreamEvent::SubagentActivity {
            parent_tool_id: "p".into(),
            tool_id: "t".into(),
            tool_name: "Read".into(),
            kind: ToolKind::Read,
            input: generic_input("{}"),
        };
        let v = serde_json::to_value(chunk).unwrap();
        assert_eq!(v["chunk_type"], "SubagentActivity");
        let keys = crate::ts_mirror::rust_fields(&v["data"]);
        assert_eq!(
            keys,
            ["input", "kind", "parent_tool_id", "tool_id", "tool_name"]
        );
        let marker = "chunk_type: 'SubagentActivity';";
        let start = ts
            .find(marker)
            .expect("models/chat.ts must declare SubagentActivity");
        let body = &ts[start..start + ts[start..].find("};").unwrap()];
        for key in ["parent_tool_id", "tool_id", "tool_name"] {
            assert!(
                body.contains(&format!("{key}: string")),
                "SubagentActivity.{key} missing in models/chat.ts"
            );
        }
        assert!(body.contains("kind: ToolKind"));
        assert!(body.contains("input: NormalizedToolInput"));
    }

    #[test]
    fn a_tool_input_reaches_the_front_normalized_with_the_keys_it_reads() {
        let event = StreamEvent::ToolInputComplete {
            tool_id: "t1".into(),
            input: ToolInput::from(NormalizedToolInput::TaskCreate {
                subject: "s".into(),
                description: "d".into(),
                active_form: Some("Doing".into()),
            }),
        };

        let v = serde_json::to_value(event).unwrap();

        assert_eq!(
            v,
            serde_json::json!({
                "chunk_type": "ToolInputComplete",
                "data": {
                    "tool_id": "t1",
                    "input": {
                        "kind": "task_create",
                        "subject": "s",
                        "description": "d",
                        "activeForm": "Doing"
                    }
                }
            })
        );
    }

    #[test]
    fn a_tool_start_reaches_the_front_with_the_kind_it_renders_by() {
        let event = StreamEvent::ToolStart {
            tool_id: "t1".into(),
            tool_name: "Bash".into(),
            kind: ToolKind::Bash,
        };

        let v = serde_json::to_value(event).unwrap();

        assert_eq!(
            v,
            serde_json::json!({
                "chunk_type": "ToolStart",
                "data": {"tool_id": "t1", "tool_name": "Bash", "kind": "bash"}
            })
        );
    }

    #[test]
    fn a_result_without_a_session_id_keeps_the_empty_id_on_the_wire() {
        let event = StreamEvent::Result {
            session_id: String::new(),
            total_cost: None,
            usage: None,
            result_text: None,
            context_window_size: None,
            assistant_uuid: None,
            turn_usage: None,
            turn_cost: None,
            model: None,
            context_usage: None,
            response_ids: Vec::new(),
        };

        let v = serde_json::to_value(event).unwrap();

        assert_eq!(v["data"]["session_id"], "");
    }

    #[test]
    fn an_event_with_nothing_to_convert_keeps_its_serialized_form() {
        let event = StreamEvent::TurnStarted {
            origin: TurnOrigin::TaskNotification,
        };

        assert_eq!(
            serde_json::to_string(&event).unwrap(),
            r#"{"chunk_type":"TurnStarted","data":{"origin":"task_notification"}}"#
        );
    }

    const TOOL_KINDS: [ToolKind; 16] = [
        ToolKind::Bash,
        ToolKind::Read,
        ToolKind::Edit,
        ToolKind::Write,
        ToolKind::Glob,
        ToolKind::Grep,
        ToolKind::TodoWrite,
        ToolKind::TaskCreate,
        ToolKind::TaskUpdate,
        ToolKind::TaskList,
        ToolKind::TaskGet,
        ToolKind::WebSearch,
        ToolKind::WebFetch,
        ToolKind::Agent,
        ToolKind::Workflow,
        ToolKind::Generic,
    ];

    #[test]
    fn tool_kind_set_matches_ts_mirror() {
        let ts: &'static str = include_str!("../../src/src/app/models/chat.ts");

        let rust = crate::ts_mirror::serde_names(&TOOL_KINDS);

        assert_eq!(rust, crate::ts_mirror::ts_union_members(ts, "ToolKind"));
    }

    #[test]
    fn every_tool_input_kind_reaches_the_front_with_fields_the_ts_type_declares() {
        use speedwave_runtime::api::harness_session::{TodoItem, WorkflowArg};
        let ts = include_str!("../../src/src/app/models/chat.ts");
        let start = ts
            .find("export type NormalizedToolInput =")
            .expect("models/chat.ts must declare NormalizedToolInput");
        let union = &ts[start..start + ts[start..].find("\n\n").unwrap()];
        let some = |text: &str| Some(text.to_string());
        let text = |text: &str| text.to_string();
        let inputs = vec![
            NormalizedToolInput::Bash { command: text("c") },
            NormalizedToolInput::Read {
                file_path: text("p"),
                offset: Some(1),
                limit: Some(2),
            },
            NormalizedToolInput::Edit {
                file_path: text("p"),
                old_string: text("o"),
                new_string: text("n"),
            },
            NormalizedToolInput::Write {
                file_path: text("p"),
                content: text("c"),
            },
            NormalizedToolInput::Glob {
                pattern: text("g"),
                path: some("p"),
            },
            NormalizedToolInput::Grep {
                pattern: text("g"),
                path: some("p"),
                include: some("i"),
            },
            NormalizedToolInput::TodoWrite {
                todos: vec![TodoItem {
                    content: text("c"),
                    status: text("s"),
                    active_form: some("a"),
                }],
            },
            NormalizedToolInput::TaskCreate {
                subject: text("s"),
                description: text("d"),
                active_form: some("a"),
            },
            NormalizedToolInput::TaskUpdate {
                task_id: text("1"),
                status: some("s"),
                subject: some("s"),
                active_form: some("a"),
            },
            NormalizedToolInput::TaskList,
            NormalizedToolInput::TaskGet { task_id: text("1") },
            NormalizedToolInput::WebSearch { query: text("q") },
            NormalizedToolInput::WebFetch { url: text("u") },
            NormalizedToolInput::Agent {
                description: text("d"),
                subagent_type: some("t"),
                run_in_background: Some(true),
            },
            NormalizedToolInput::Workflow {
                title: text("t"),
                description: some("d"),
                args: vec![WorkflowArg {
                    key: text("k"),
                    value: text("v"),
                }],
                script: some("s"),
                script_path: some("p"),
                resume_from_run_id: some("r"),
            },
            NormalizedToolInput::Generic {
                raw_json: text("{}"),
            },
        ];
        assert_eq!(inputs.len(), TOOL_KINDS.len());

        for input in inputs {
            let shown = serde_json::to_value(ToolInput::from(input)).unwrap();
            let kind = shown["kind"].as_str().unwrap();
            let member = union
                .split("kind: '")
                .find(|member| member.starts_with(&format!("{kind}'")))
                .unwrap_or_else(|| panic!("NormalizedToolInput must declare kind `{kind}`"));
            let member = member.split("\n  | ").next().unwrap();
            for key in shown.as_object().unwrap().keys().filter(|k| *k != "kind") {
                assert!(
                    member.contains(&format!("{key}?:")) || member.contains(&format!("{key}:")),
                    "NormalizedToolInput `{kind}` must declare `{key}` in models/chat.ts"
                );
            }
        }
    }
}
