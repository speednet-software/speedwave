use speedwave_runtime::api::chat::history::{
    ConversationMessage, ConversationSummary, MessageBlock,
};
use speedwave_runtime::api::chat::{
    AccountInfo, ContextCategory, ContextKind, ContextUsage, ExtraUsage, ModelRow,
    ModelScopedWindow, ModelSwitchFailedEvent, ModelSwitchOutcome, PlanUsage, RateLimits,
    RateWindow, SessionInfo, SessionInfoEvent, SessionInfoState, StreamChunk, TabStreamChunk,
    TaskState, TitleChangedEvent, TurnOrigin, WorkflowAgent, WorkflowPhase,
};

#[expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test assertions may unwrap freely"
)]
mod tests {
    use super::*;

    fn session_info() -> SessionInfo {
        SessionInfo {
            models: vec![ModelRow {
                value: "m".to_string(),
                resolved_model: Some("m".to_string()),
                display_name: "M".to_string(),
                description: String::new(),
                supports_effort: true,
                supported_effort_levels: vec!["low".to_string()],
            }],
            account: AccountInfo {
                subscription_type: None,
                api_provider: None,
            },
        }
    }

    fn workflow_chunk_with(text: &str) -> StreamChunk {
        StreamChunk::WorkflowProgress {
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
    fn control_payloads_match_ts_mirrors() {
        use crate::ts_mirror::{rust_fields, ts_interface_fields};
        let ts = include_str!("../../src/src/app/models/claude-control.ts");
        let info = session_info();
        let window = || RateWindow {
            utilization: Some(1.0),
            resets_at: Some("later".to_string()),
        };
        let limits = RateLimits {
            five_hour: Some(window()),
            seven_day: Some(window()),
            seven_day_opus: Some(window()),
            seven_day_sonnet: Some(window()),
            model_scoped: vec![ModelScopedWindow {
                display_name: "m".to_string(),
                utilization: None,
                resets_at: None,
            }],
            extra_usage: Some(ExtraUsage {
                is_enabled: true,
                monthly_limit: None,
                used_credits: None,
                utilization: None,
                currency: None,
            }),
        };
        let usage = PlanUsage {
            subscription_type: None,
            rate_limits_available: true,
            rate_limits: Some(limits.clone()),
        };
        let context = ContextUsage {
            model: "m".to_string(),
            total_tokens: 1,
            max_tokens: 2,
            percentage: 50.0,
            categories: vec![ContextCategory {
                name: "c".to_string(),
                tokens: 1,
                is_deferred: false,
                kind: Some(ContextKind::Used),
            }],
        };

        assert_eq!(
            rust_fields(&info.models[0]),
            ts_interface_fields(ts, "ClaudeModelRow")
        );
        assert_eq!(
            rust_fields(&info.account),
            ts_interface_fields(ts, "ClaudeAccountInfo")
        );
        assert_eq!(
            rust_fields(&info),
            ts_interface_fields(ts, "ClaudeSessionInfo")
        );
        assert_eq!(
            rust_fields(&usage),
            ts_interface_fields(ts, "ClaudePlanUsage")
        );
        assert_eq!(
            rust_fields(&limits),
            ts_interface_fields(ts, "ClaudeRateLimits")
        );
        assert_eq!(
            rust_fields(limits.five_hour.as_ref().unwrap()),
            ts_interface_fields(ts, "ClaudeRateWindow")
        );
        assert_eq!(
            rust_fields(&limits.model_scoped[0]),
            ts_interface_fields(ts, "ClaudeModelScopedWindow")
        );
        assert_eq!(
            rust_fields(limits.extra_usage.as_ref().unwrap()),
            ts_interface_fields(ts, "ClaudeExtraUsage")
        );
        assert_eq!(
            rust_fields(&context),
            ts_interface_fields(ts, "ClaudeContextUsage")
        );
        assert_eq!(
            rust_fields(&context.categories[0]),
            ts_interface_fields(ts, "ClaudeContextCategory")
        );
        assert_eq!(
            rust_fields(&SessionInfoEvent {
                project: "p".to_string(),
                tab_id: "t".to_string(),
                status: SessionInfoState::Pending,
            }),
            ts_interface_fields(ts, "ClaudeSessionInfoEvent")
        );
    }

    #[test]
    fn model_switch_failed_event_matches_ts_mirror() {
        use crate::ts_mirror::{rust_fields, ts_interface_fields};
        let ts = include_str!("../../src/src/app/models/claude-control.ts");
        let event = ModelSwitchFailedEvent {
            project: "p".to_string(),
            tab_id: "t".to_string(),
            model: "m".to_string(),
            reason: "r".to_string(),
        };
        assert_eq!(
            rust_fields(&event),
            ts_interface_fields(ts, "ClaudeModelSwitchFailedEvent")
        );
        assert!(
            ts.contains(&format!(
                "'{}'",
                crate::chat_events::MODEL_SWITCH_FAILED_EVENT
            )),
            "claude-control.ts must name the {} event",
            crate::chat_events::MODEL_SWITCH_FAILED_EVENT
        );
    }

    #[test]
    fn model_switch_outcome_tags_match_ts_union() {
        let ts = include_str!("../../src/src/app/models/claude-control.ts");
        for outcome in [
            ModelSwitchOutcome::Confirmed,
            ModelSwitchOutcome::Unconfirmed,
            ModelSwitchOutcome::Refused {
                reason: String::new(),
            },
        ] {
            let json = serde_json::to_value(&outcome).unwrap();
            let tag = json["outcome"].as_str().unwrap();
            assert!(
                ts.contains(&format!("outcome: '{tag}'")),
                "ModelSwitchOutcome must carry the '{tag}' outcome"
            );
        }
        assert_eq!(
            ts.matches("outcome: '").count(),
            3,
            "ModelSwitchOutcome has an outcome the Rust enum lacks"
        );
        assert!(ts.contains("outcome: 'refused'; reason: string"));
    }

    #[test]
    fn session_info_state_tags_match_ts_union() {
        let ts = include_str!("../../src/src/app/models/claude-control.ts");
        let info = session_info();
        for state in [
            SessionInfoState::Unavailable,
            SessionInfoState::Pending,
            SessionInfoState::Ready { info },
        ] {
            let json = serde_json::to_value(&state).unwrap();
            let tag = json["state"].as_str().unwrap();
            assert!(
                ts.contains(&format!("state: '{tag}'")),
                "ClaudeSessionInfoState must carry the '{tag}' state"
            );
        }
        assert_eq!(
            ts.matches("state: '").count(),
            3,
            "ClaudeSessionInfoState has a state the Rust enum lacks"
        );
        assert!(
            ts.contains(&format!("'{}'", crate::chat_events::SESSION_INFO_EVENT)),
            "claude-control.ts must name the {} event",
            crate::chat_events::SESSION_INFO_EVENT
        );
    }

    #[test]
    fn conversation_message_fields_match_ts_mirror() {
        let ts = include_str!("../../src/src/app/models/chat.ts");
        let message = ConversationMessage {
            role: "assistant".to_string(),
            content: String::new(),
            blocks: Some(Vec::new()),
            timestamp: None,
            uuid: Some("msg_1".to_string()),
            model: Some("claude-a".to_string()),
            usage: Some(speedwave_runtime::api::chat::TurnUsage::default()),
            response_ids: Some(vec!["msg_1".to_string()]),
        };
        let ts_fields: Vec<&str> = crate::ts_mirror::ts_interface_fields(ts, "ConversationMessage")
            .into_iter()
            .map(|f| f.trim_end_matches('?'))
            .collect();
        assert_eq!(crate::ts_mirror::rust_fields(&message), ts_fields);
    }

    #[test]
    fn subagent_call_fields_match_ts_mirror() {
        let ts = include_str!("../../src/src/app/models/chat.ts");
        let call = speedwave_runtime::api::chat::SubagentCall {
            tool_id: String::new(),
            tool_name: String::new(),
            input_json: String::new(),
        };
        assert_eq!(
            crate::ts_mirror::rust_fields(&call),
            crate::ts_mirror::ts_interface_fields(ts, "SubagentCall")
        );
    }

    #[test]
    fn history_tool_use_fields_match_ts_mirror() {
        let ts = include_str!("../../src/src/app/models/state-tree.ts");
        let block = MessageBlock::ToolUse {
            tool_id: "toolu_1".to_string(),
            tool_name: "Read".to_string(),
            input: "{}".to_string(),
            result: None,
            is_error: false,
            activities: Vec::new(),
        };
        let mut expected: Vec<&str> = crate::ts_mirror::ts_interface_fields(ts, "ToolUseState");
        expected.push("type");
        expected.push("activities");
        expected.sort_unstable();
        assert_eq!(crate::ts_mirror::rust_fields(&block), expected);
        assert!(
            include_str!("../../src/src/app/models/chat.ts")
                .contains("  activities: readonly SubagentCall[];"),
            "HistoryToolUse must declare the activities of a subagent call"
        );
    }

    #[test]
    fn history_message_block_variants_match_ts_mirror() {
        let ts = include_str!("../../src/src/app/models/chat.ts");
        let samples = [
            MessageBlock::Text {
                content: String::new(),
            },
            MessageBlock::Thinking {
                content: String::new(),
            },
            MessageBlock::Error {
                content: String::new(),
            },
            MessageBlock::ControlChip {
                command: String::new(),
                argument: String::new(),
            },
            MessageBlock::TurnOrigin {
                origin: speedwave_runtime::api::chat::TurnOrigin::Scheduled,
            },
            MessageBlock::ToolUse {
                tool_id: String::new(),
                tool_name: String::new(),
                input: String::new(),
                result: None,
                is_error: false,
                activities: Vec::new(),
            },
        ];
        let union = crate::ts_mirror::ts_tagged_union(ts, "HistoryMessageBlock");
        assert_eq!(union.named, ["HistoryToolUse"]);
        let mut rust_tags = Vec::new();
        for sample in &samples {
            let json = serde_json::to_value(sample).unwrap();
            let tag = json["type"].as_str().unwrap().to_string();
            if tag == "tool_use" {
                assert!(ts.contains(
                    "export interface HistoryToolUse extends ToolUseState {\n  type: 'tool_use';"
                ));
            } else {
                assert_eq!(
                    union.inline.get(&tag),
                    Some(&crate::ts_mirror::rust_fields(sample)),
                    "HistoryMessageBlock member `{tag}` must carry the fields of the Rust variant"
                );
            }
            rust_tags.push(tag);
        }
        let mut ts_tags: Vec<String> = union.inline.keys().cloned().collect();
        ts_tags.push("tool_use".to_string());
        ts_tags.sort_unstable();
        rust_tags.sort_unstable();
        assert_eq!(rust_tags, ts_tags);
    }

    #[test]
    fn control_chip_tag_matches_ts() {
        let json = serde_json::to_string(&MessageBlock::ControlChip {
            command: "model".to_string(),
            argument: "claude-sonnet-5".to_string(),
        })
        .unwrap();
        assert!(
            json.contains(r#""type":"control_chip""#),
            "Rust MessageBlock::ControlChip must serialize with tag control_chip, got: {json}"
        );

        let ts = include_str!("../../src/src/app/services/chat-session-store.ts");
        assert!(
            ts.contains("'control_chip'"),
            "TS normalizeHistoryBlocks must match the 'control_chip' history tag"
        );
        assert!(
            ts.contains("type: 'chip'"),
            "TS normalizeHistoryBlocks must map control_chip to the chip view-model (type: 'chip')"
        );
    }

    #[test]
    fn conversation_summary_fields_match_ts_mirror() {
        let ts = include_str!("../../src/src/app/models/chat.ts");
        let summary = ConversationSummary {
            session_id: "s1".to_string(),
            timestamp: None,
            title: None,
            preview: String::new(),
            message_count: 0,
        };
        assert_eq!(
            crate::ts_mirror::rust_fields(&summary),
            crate::ts_mirror::ts_interface_fields(ts, "ConversationSummary")
        );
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
            chunk: StreamChunk::Text {
                content: "hi".to_string(),
            },
        };
        let v = serde_json::to_value(&wrapped).unwrap();
        let mut keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["chunk_type", "data", "tab_id"]);
    }

    #[test]
    fn stream_chunk_variant_set_matches_ts_union() {
        let rust_src = include_str!("../../../crates/speedwave-runtime/src/chat/session.rs");
        let start = rust_src
            .find("pub enum StreamChunk {")
            .expect("session.rs must declare `pub enum StreamChunk`");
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
            "TS StreamChunk union must mirror Rust StreamChunk variants"
        );
    }

    #[test]
    fn subagent_activity_variant_matches_ts_mirror() {
        let ts = include_str!("../../src/src/app/models/chat.ts");
        let chunk = StreamChunk::SubagentActivity {
            parent_tool_id: "p".into(),
            tool_id: "t".into(),
            tool_name: "Read".into(),
            input_json: "{}".into(),
        };
        let v = serde_json::to_value(&chunk).unwrap();
        assert_eq!(v["chunk_type"], "SubagentActivity");
        let mut keys: Vec<&str> = v["data"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            ["input_json", "parent_tool_id", "tool_id", "tool_name"]
        );
        let marker = "chunk_type: 'SubagentActivity';";
        let start = ts
            .find(marker)
            .expect("models/chat.ts must declare SubagentActivity");
        let body = &ts[start..start + ts[start..].find("};").unwrap()];
        for key in keys {
            assert!(
                body.contains(&format!("{key}: string")),
                "SubagentActivity.{key} missing in models/chat.ts"
            );
        }
    }

    #[test]
    fn task_status_variant_matches_ts_mirror() {
        let ts = include_str!("../../src/src/app/models/chat.ts");
        let chunk = StreamChunk::TaskStatus {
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
    fn system_init_chunk_fields_match_ts_mirror() {
        let ts = include_str!("../../src/src/app/models/chat.ts");
        let marker = "chunk_type: 'SystemInit';";
        let idx = ts
            .find(marker)
            .expect("chat.ts must declare the SystemInit arm");
        let arm = &ts[idx..ts[idx..].find("\n  |").map_or(ts.len(), |end| idx + end)];
        let chunk = StreamChunk::SystemInit {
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
        let sample = speedwave_runtime::api::slash::SlashCommand {
            name: "x".to_string(),
            description: None,
            argument_hint: None,
            kind: speedwave_runtime::api::slash::SlashKind::Command,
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
        let chunk = StreamChunk::RateLimit {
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
    fn title_changed_event_matches_its_ts_mirror() {
        let src = include_str!("../../src/src/app/models/chat.ts");
        assert!(
            src.contains(&format!("'{}'", crate::chat_events::TITLE_CHANGED_EVENT)),
            "chat.ts must name the {} event",
            crate::chat_events::TITLE_CHANGED_EVENT
        );
        let sample = TitleChangedEvent {
            project: "proj".into(),
            tab_id: "tab".into(),
            session_id: "s".into(),
            title: None,
        };
        assert_eq!(
            crate::ts_mirror::rust_fields(&sample),
            crate::ts_mirror::ts_interface_fields(src, "ChatTitleChangedEvent")
        );
    }

    #[test]
    fn ts_chunk_type_tags_skips_comment_examples() {
        let body = "  | {\n      /** e.g. { chunk_type: 'Foo' } */\n      chunk_type: 'Bar';\n    }\n  | { chunk_type: 'Baz'; data: { x: string } };";
        assert_eq!(ts_chunk_type_tags(body), vec!["Bar", "Baz"]);
    }

    #[test]
    fn open_cards_match_the_ts_mirror() {
        use speedwave_runtime::api::session::{OpenCard, OpenCards};
        let ts = include_str!("../../src/src/app/models/chat-cards.ts");

        assert_eq!(
            crate::ts_mirror::rust_fields(&OpenCards::default()),
            crate::ts_mirror::ts_interface_fields(ts, "OpenCards")
        );
        assert_eq!(
            crate::ts_mirror::rust_fields(&OpenCard::default()),
            crate::ts_mirror::ts_interface_fields(ts, "OpenCard")
        );
    }

    #[test]
    fn chat_snapshot_matches_the_ts_mirror() {
        use speedwave_runtime::api::chat::{ChatSnapshot, TabSnapshot, TurnBuffer};
        use speedwave_runtime::api::session::OpenCards;
        let ts = include_str!("../../src/src/app/models/chat-cards.ts");
        let tab = TabSnapshot {
            tab_id: "t".to_string(),
            project: "p".to_string(),
            session_id: Some("s".to_string()),
            running: true,
            history_until: Some(1),
            session_info: SessionInfoState::Pending,
            turn: TurnBuffer::default(),
            last_seq: 0,
        };
        let snapshot = ChatSnapshot {
            cards: OpenCards::default(),
            tabs: vec![tab.clone()],
        };

        assert_eq!(
            crate::ts_mirror::rust_fields(&snapshot),
            crate::ts_mirror::ts_interface_fields(ts, "ChatSnapshot")
        );
        assert_eq!(
            crate::ts_mirror::rust_fields(&tab),
            crate::ts_mirror::ts_interface_fields(ts, "TabSnapshot")
        );
        assert_eq!(
            crate::ts_mirror::rust_fields(&tab.turn),
            crate::ts_mirror::ts_interface_fields(ts, "TurnBuffer")
        );
    }

    #[test]
    fn attachment_blocks_match_the_ts_mirror() {
        use speedwave_runtime::api::chat::AttachmentBlock;
        let ts = include_str!("../../src/src/app/models/chat-cards.ts");
        let samples = [
            AttachmentBlock::Image {
                media_type: String::new(),
                alt: String::new(),
            },
            AttachmentBlock::File {
                filename: String::new(),
                size_bytes: 0,
            },
        ];
        let union = crate::ts_mirror::ts_tagged_union(ts, "AttachmentBlock");

        assert!(union.named.is_empty());
        let mut rust_tags = Vec::new();
        for sample in &samples {
            let json = serde_json::to_value(sample).unwrap();
            let tag = json["type"].as_str().unwrap().to_string();
            assert_eq!(
                union.inline.get(&tag),
                Some(&crate::ts_mirror::rust_fields(sample)),
                "AttachmentBlock member `{tag}` must carry the fields of the Rust variant"
            );
            rust_tags.push(tag);
        }
        let mut ts_tags: Vec<String> = union.inline.keys().cloned().collect();
        ts_tags.sort_unstable();
        rust_tags.sort_unstable();
        assert_eq!(rust_tags, ts_tags);
    }

    #[test]
    fn the_event_number_is_the_one_optional_field_the_payloads_gain() {
        let ts = include_str!("../../src/src/app/models/chat-cards.ts");
        let payload = SessionInfoEvent {
            project: "p".to_string(),
            tab_id: "t".to_string(),
            status: SessionInfoState::Pending,
        };
        let plain = crate::ts_mirror::rust_fields(&payload);
        let numbered = crate::ts_mirror::rust_fields(&crate::chat_events::Numbered {
            payload: &payload,
            seq: Some(1),
        });

        let added: Vec<&str> = numbered
            .iter()
            .filter(|f| !plain.contains(f))
            .map(String::as_str)
            .collect();

        assert_eq!(added, ["seq"]);
        assert_eq!(
            crate::ts_mirror::ts_interface_fields(ts, "EventNumber"),
            ["seq?"]
        );
    }

    #[test]
    fn the_resync_event_is_named_in_ts() {
        let ts = include_str!("../../src/src/app/models/chat-cards.ts");
        assert!(
            ts.contains(&format!("'{}'", crate::chat_events::RESYNC_REQUIRED_EVENT)),
            "chat-cards.ts must name the {} event",
            crate::chat_events::RESYNC_REQUIRED_EVENT
        );
    }
}
