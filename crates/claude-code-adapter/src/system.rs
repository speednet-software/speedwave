use crate::parser::{option_to_vec, LogEntry, StreamParser};
use crate::workflow_progress::{self, WorkflowTracker};
use speedwave_harness_protocol::{AdapterMessage, TaskState, TurnOrigin};

pub(crate) struct TrackedTask {
    tool_id: String,
    kind: TaskKind,
}

enum TaskKind {
    Agent,
    Workflow(WorkflowTracker),
}

impl StreamParser {
    const ACTIONABLE_PATTERNS: &'static [&'static str] = &[
        "hit your limit",
        "rate limit",
        "quota exceeded",
        "context length",
        "maximum length",
        "billing",
        "Error:",
    ];

    pub(crate) fn parse_system_line(
        &mut self,
        parsed: &serde_json::Value,
    ) -> (Vec<AdapterMessage>, Option<LogEntry>) {
        let subtype = parsed["subtype"].as_str();
        if subtype == Some("task_notification") {
            self.next_turn_origin = Some(TurnOrigin::TaskNotification);
        }
        let (mut messages, log) = option_to_vec(self.parse_system_message(parsed));
        messages.extend(self.task_messages(parsed));
        if subtype == Some("init") {
            messages.push(AdapterMessage::TurnStarted {
                origin: self.next_turn_origin.take().unwrap_or(TurnOrigin::User),
            });
        }
        (messages, log)
    }

    fn task_messages(&mut self, parsed: &serde_json::Value) -> Vec<AdapterMessage> {
        let Some(task_id) = parsed["task_id"].as_str().filter(|s| !s.is_empty()) else {
            return Vec::new();
        };
        match parsed["subtype"].as_str() {
            Some("task_started") => self.task_started(task_id, parsed),
            Some("task_updated") => {
                let status = parsed["patch"]["status"]
                    .as_str()
                    .and_then(task_state_from_status);
                match status {
                    Some(status) => self.task_ended(task_id, status, String::new(), false),
                    None => Vec::new(),
                }
            }
            Some("task_notification") => {
                let status = parsed["status"]
                    .as_str()
                    .and_then(task_state_from_status)
                    .unwrap_or(TaskState::Completed);
                let summary = parsed["summary"].as_str().unwrap_or_default().to_string();
                self.task_ended(task_id, status, summary, true)
            }
            Some("task_progress") => self.task_progress(task_id, parsed),
            _ => Vec::new(),
        }
    }

    fn task_started(&mut self, task_id: &str, parsed: &serde_json::Value) -> Vec<AdapterMessage> {
        let kind = match parsed["task_type"].as_str() {
            Some("local_agent") => Some(TaskKind::Agent),
            Some("local_workflow") => Some(TaskKind::Workflow(WorkflowTracker::default())),
            _ => None,
        };
        let tool_id = parsed["tool_use_id"].as_str().filter(|s| !s.is_empty());
        match (kind, tool_id) {
            (Some(kind), Some(tool_id)) => {
                self.tracked_tasks.insert(
                    task_id.to_string(),
                    TrackedTask {
                        tool_id: tool_id.to_string(),
                        kind,
                    },
                );
                vec![AdapterMessage::TaskStatus {
                    tool_id: tool_id.to_string(),
                    status: TaskState::Running,
                    summary: String::new(),
                }]
            }
            _ => Vec::new(),
        }
    }

    fn task_ended(
        &mut self,
        task_id: &str,
        status: TaskState,
        summary: String,
        forget: bool,
    ) -> Vec<AdapterMessage> {
        let Some(task) = self.tracked_tasks.get_mut(task_id) else {
            return Vec::new();
        };
        let tool_id = task.tool_id.clone();
        let mut messages = vec![AdapterMessage::TaskStatus {
            tool_id: tool_id.clone(),
            status,
            summary,
        }];
        if let TaskKind::Workflow(workflow) = &mut task.kind {
            if workflow.finish(status) {
                messages.push(workflow.message(&tool_id));
            }
        }
        if forget {
            self.tracked_tasks.remove(task_id);
        }
        messages
    }

    fn task_progress(&mut self, task_id: &str, parsed: &serde_json::Value) -> Vec<AdapterMessage> {
        match (
            self.tracked_tasks.get_mut(task_id),
            workflow_progress::parse(parsed),
        ) {
            (
                Some(TrackedTask {
                    tool_id,
                    kind: TaskKind::Workflow(workflow),
                }),
                Some((phases, agents)),
            ) => {
                workflow.replace(phases, agents);
                vec![workflow.message(tool_id)]
            }
            _ => Vec::new(),
        }
    }

    fn parse_system_message(
        &mut self,
        parsed: &serde_json::Value,
    ) -> (Option<AdapterMessage>, Option<LogEntry>) {
        let init = (parsed["subtype"].as_str() == Some("init"))
            .then(|| self.parse_init(parsed))
            .flatten();
        match init {
            Some(init) => init,
            None => self.parse_notice(parsed),
        }
    }

    fn parse_init(
        &mut self,
        parsed: &serde_json::Value,
    ) -> Option<(Option<AdapterMessage>, Option<LogEntry>)> {
        let session_id = parsed["session_id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(String::from);
        let slash_commands = self
            .command_source
            .as_ref()
            .and_then(|source| source(parsed));
        match parsed["model"].as_str().filter(|m| !m.is_empty()) {
            Some(model) => {
                self.model_tracker.observe_init(model);
                Some((
                    Some(AdapterMessage::SessionInit {
                        model: model.to_string(),
                        session_id,
                        slash_commands,
                    }),
                    Some(LogEntry {
                        prefix: "SYSTEM",
                        message: format!("init: model={model}"),
                    }),
                ))
            }
            None => session_id.is_some().then(|| {
                (
                    Some(AdapterMessage::SessionInit {
                        model: String::new(),
                        session_id,
                        slash_commands,
                    }),
                    Some(LogEntry {
                        prefix: "SYSTEM",
                        message: "init".to_string(),
                    }),
                )
            }),
        }
    }

    fn parse_notice(
        &self,
        parsed: &serde_json::Value,
    ) -> (Option<AdapterMessage>, Option<LogEntry>) {
        let message = parsed["message"]
            .as_str()
            .or_else(|| parsed["content"].as_str())
            .unwrap_or("");

        if message.is_empty() {
            (None, None)
        } else {
            let matched_pattern = Self::ACTIONABLE_PATTERNS
                .iter()
                .find(|p| message.contains(**p));
            let log_entry = Some(LogEntry {
                prefix: "SYSTEM",
                message: format!(
                    "message: {} chars, actionable pattern: {}",
                    message.chars().count(),
                    matched_pattern.unwrap_or(&"none")
                ),
            });
            let error = matched_pattern.map(|_| AdapterMessage::Error {
                content: message.to_string(),
                turn_ended: false,
                kind: None,
                response_ids: Vec::new(),
            });
            (error, log_entry)
        }
    }
}

fn task_state_from_status(status: &str) -> Option<TaskState> {
    match status {
        "running" | "pending" => Some(TaskState::Running),
        "completed" => Some(TaskState::Completed),
        "failed" | "error" => Some(TaskState::Error),
        "stopped" | "killed" | "cancelled" => Some(TaskState::Stopped),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
