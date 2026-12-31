use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use crate::chat::chat_registry::{
    self, clear_chat_sessions, close_project_chat_sessions, ChatSessions, SharedChatSessions,
};
use crate::chat::control_channel::{
    ContextUsage, ModelSwitchOutcome, PlanUsage, SessionInfo, SessionInfoState,
};
use crate::chat::events::{ChatContext, ChatHost, ChatSubscription};
use crate::chat::history::{self, ConversationSummary, ConversationTranscript};
use crate::chat::operations;
use crate::chat::pii_display::{detokenize_summaries, detokenize_transcript, load_display_policy};
use crate::chat::retry::{self, RetryError};
use crate::chat::session::WireContentBlock;
use crate::session::QueuedMessageService;
use crate::stream::QueuedMessage;

const MAX_QUEUED_LEN: usize = 1_000_000;

/// What the session of a tab reports to a probe.
#[derive(Debug, Clone, PartialEq)]
pub enum TabSessionInfo {
    /// The tab has no session.
    Gone,
    /// Another command holds the session.
    Busy,
    /// The session info of the tab.
    State(SessionInfoState),
}

/// The chat sessions of one process and the events they publish.
pub struct ChatService {
    registry: SharedChatSessions,
    ctx: ChatContext,
}

impl ChatService {
    /// Creates the service; `queue` holds the messages queued behind running turns.
    pub fn new(
        data_dir: PathBuf,
        host: Arc<dyn ChatHost>,
        queue: QueuedMessageService,
    ) -> Arc<Self> {
        Arc::new(Self {
            registry: Arc::new(ChatSessions::default()),
            ctx: ChatContext::new(data_dir, host, queue),
        })
    }

    /// Subscribes to the events published from now on.
    pub fn subscribe(&self) -> ChatSubscription {
        self.ctx.subscribe()
    }

    /// Starts a session in a tab, resuming a conversation when `resume_session_id` is given.
    pub fn start(
        &self,
        project: &str,
        tab_id: &str,
        resume_session_id: Option<&str>,
        model: Option<&str>,
    ) -> Result<(), String> {
        if let Some(session_id) = resume_session_id {
            history::validate_session_id(session_id).map_err(|e| e.to_string())?;
        }
        chat_registry::validate_tab_id(tab_id)?;
        operations::start_session_inner(
            project,
            tab_id,
            resume_session_id,
            model,
            Arc::clone(&self.registry),
            self.ctx.clone(),
        )
    }

    /// Sends a user message to the session of a tab.
    pub fn send_message(
        &self,
        tab_id: &str,
        blocks: &[WireContentBlock],
        display_text: &str,
    ) -> Result<(), String> {
        operations::send_message_inner(&self.registry, &self.ctx, tab_id, blocks, display_text)
    }

    /// Answers a question Claude Code asked in a tab.
    pub fn submit_question_answer(
        &self,
        tab_id: &str,
        tool_use_id: &str,
        question_idx: usize,
        answer: &str,
    ) -> Result<(), String> {
        operations::submit_question_answer_inner(
            &self.registry,
            tab_id,
            tool_use_id,
            question_idx,
            answer,
        )
    }

    /// Interrupts the running turn of a tab.
    pub fn stop(&self, tab_id: &str) -> Result<(), String> {
        operations::stop_chat_tab(&self.registry, tab_id)
    }

    /// Stops and removes the session of a tab.
    pub fn close_tab(&self, tab_id: &str) -> Result<(), String> {
        chat_registry::validate_tab_id(tab_id)?;
        operations::close_chat_tab_inner(&self.registry, tab_id)
    }

    /// Stops and removes every session of a project.
    pub fn close_project(&self, project: &str) {
        close_project_chat_sessions(&self.registry, project);
    }

    /// Stops and removes every session.
    pub fn reset_tabs(&self) {
        clear_chat_sessions(&self.registry);
    }

    /// Returns the tab whose session owns a transcript.
    pub fn tab_owning_transcript(&self, session_id: &str) -> Result<Option<String>, String> {
        history::validate_session_id(session_id).map_err(|e| e.to_string())?;
        Ok(self.registry.tab_owning_transcript(session_id))
    }

    /// Returns the session info of the newest session of a project.
    pub fn session_info(&self, project: &str) -> SessionInfoState {
        operations::session_info_state_inner(&self.registry, project)
    }

    /// Returns the session info once Claude Code has reported it.
    pub fn ready_session_info(&self, project: &str) -> Option<SessionInfo> {
        crate::chat::model_picker::session_info_for(&self.registry, project)
    }

    /// Returns what the session of a tab reports.
    pub fn tab_session_info(&self, tab_id: &str) -> TabSessionInfo {
        let Some(entry) = self.registry.entry(tab_id) else {
            return TabSessionInfo::Gone;
        };
        let Ok(session) = entry.session.try_lock() else {
            return TabSessionInfo::Busy;
        };
        TabSessionInfo::State(session.session_info_state())
    }

    /// Returns the instance ids of the sessions of a project.
    pub fn instance_ids_of_project(&self, project: &str) -> BTreeSet<String> {
        self.registry.instance_ids_of_project(project)
    }

    /// Switches the model of the session of a tab.
    pub fn switch_model(
        &self,
        project: &str,
        tab_id: &str,
        model: &str,
    ) -> Result<ModelSwitchOutcome, String> {
        operations::switch_chat_model_inner(&self.registry, project, tab_id, model)
    }

    /// Applies an effort level to the session of a tab.
    pub fn apply_effort(&self, project: &str, tab_id: &str, level: &str) -> Result<(), String> {
        operations::apply_chat_effort_inner(&self.registry, project, tab_id, level)
    }

    /// Asks Claude Code for the plan usage of a project.
    pub fn plan_usage(&self, project: &str) -> Result<PlanUsage, String> {
        operations::plan_usage_inner(&self.registry, project)
    }

    /// Asks Claude Code for the context usage of the session of a tab.
    pub fn context_usage(&self, project: &str, tab_id: &str) -> Result<ContextUsage, String> {
        operations::get_context_usage_inner(&self.registry, project, tab_id)
    }

    /// Restarts the session of a tab from an earlier turn.
    pub fn retry_last_turn(
        &self,
        tab_id: &str,
        session_id: &str,
        user_uuid: &str,
        model: Option<&str>,
    ) -> Result<(), RetryError> {
        retry::retry_last_turn(
            &self.registry,
            &self.ctx,
            tab_id,
            session_id,
            user_uuid,
            model,
        )
    }

    /// Queues a message behind the running turn; returns the message it displaced.
    pub fn queue_message(
        &self,
        session_id: &str,
        text: String,
    ) -> Result<Option<QueuedMessage>, String> {
        if text.len() > MAX_QUEUED_LEN {
            return Err("Message too long".to_string());
        }
        if session_id.is_empty() {
            return Err("session_id required".to_string());
        }
        let queued_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        Ok(self
            .ctx
            .queue()
            .queue(session_id, QueuedMessage { text, queued_at }))
    }

    /// Drops the message queued for a session; returns whether there was one.
    pub fn cancel_queued_message(&self, session_id: &str) -> Result<bool, String> {
        if session_id.is_empty() {
            return Err("session_id required".to_string());
        }
        Ok(self.ctx.queue().cancel(session_id))
    }

    /// Lists the conversations of a project.
    pub fn list_conversations(&self, project: &str) -> Result<Vec<ConversationSummary>, String> {
        log::info!("listing conversations for project={project}");
        let mut summaries = history::list_conversations(project).map_err(|e| {
            log::error!("failed to list conversations for project={project}: {e}");
            e.to_string()
        })?;
        let policy = load_display_policy(self.ctx.data_dir(), project);
        detokenize_summaries(&mut summaries, &policy);
        Ok(summaries)
    }

    /// Reads a conversation, detokenized for display.
    pub fn conversation(
        &self,
        project: &str,
        session_id: &str,
    ) -> Result<ConversationTranscript, String> {
        log::info!("getting conversation for project={project}");
        let mut transcript = history::get_conversation(project, session_id).map_err(|e| {
            log::error!("failed to get conversation for project={project}: {e}");
            e.to_string()
        })?;
        let policy = load_display_policy(self.ctx.data_dir(), project);
        detokenize_transcript(&mut transcript, &policy);
        Ok(transcript)
    }

    /// Deletes a conversation.
    pub fn delete_conversation(&self, project: &str, session_id: &str) -> Result<(), String> {
        log::info!("deleting conversation for project={project}");
        history::delete_conversation(project, session_id).map_err(|e| {
            log::error!("failed to delete conversation for project={project}: {e}");
            e.to_string()
        })
    }

    /// Reads the project memory file.
    pub fn project_memory(&self, project: &str) -> Result<String, String> {
        log::info!("getting project memory for project={project}");
        history::get_project_memory(project).map_err(|e| {
            log::error!("failed to get project memory for project={project}: {e}");
            e.to_string()
        })
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
mod tests {
    use super::*;
    use crate::chat::chat_registry::test_support::TEST_TAB_ID;
    use crate::chat::events::test_support::NoopHost;
    use crate::chat::events::{ChatEvent, SessionEvent, CHAT_EVENT_CAPACITY};
    use crate::chat::pii_display::DisplayPolicy;
    use crate::chat::session::{emit_sanitized_chunk, StreamChunk, TurnOrigin};
    use tokio::sync::broadcast;
    use tokio::sync::broadcast::error::TryRecvError;

    fn service() -> Arc<ChatService> {
        ChatService::new(
            std::env::temp_dir(),
            Arc::new(NoopHost),
            QueuedMessageService::new(),
        )
    }

    fn publish_turn(chat: &ChatService) {
        let policy = DisplayPolicy::default();
        emit_sanitized_chunk(
            &chat.ctx,
            TEST_TAB_ID,
            StreamChunk::TurnStarted {
                origin: TurnOrigin::User,
            },
            &policy,
        );
        emit_sanitized_chunk(
            &chat.ctx,
            TEST_TAB_ID,
            StreamChunk::Text {
                content: "hello".to_string(),
            },
            &policy,
        );
        emit_sanitized_chunk(
            &chat.ctx,
            TEST_TAB_ID,
            StreamChunk::Result {
                session_id: "s".to_string(),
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
            },
            &policy,
        );
    }

    fn chunk_names(events: &mut broadcast::Receiver<ChatEvent>) -> Vec<String> {
        let mut names = Vec::new();
        while let Ok(event) = events.try_recv() {
            if let ChatEvent::Chunk { tab_id, chunk } = event {
                let value = serde_json::to_value(&chunk).unwrap();
                names.push(format!(
                    "{tab_id}:{}",
                    value["chunk_type"].as_str().unwrap()
                ));
            }
        }
        names
    }

    #[test]
    fn two_subscribers_see_the_same_events_in_the_same_order() {
        let chat = service();
        let mut first = chat.subscribe().events;
        let mut second = chat.subscribe().events;
        publish_turn(&chat);
        let seen = chunk_names(&mut first);
        assert_eq!(
            seen,
            [
                format!("{TEST_TAB_ID}:TurnStarted"),
                format!("{TEST_TAB_ID}:Text"),
                format!("{TEST_TAB_ID}:Result"),
            ]
        );
        assert_eq!(chunk_names(&mut second), seen);
    }

    #[test]
    fn a_subscriber_sees_only_the_events_published_after_it_subscribed() {
        let chat = service();
        publish_turn(&chat);
        let mut late = chat.subscribe().events;
        assert!(matches!(late.try_recv(), Err(TryRecvError::Empty)));
    }

    #[test]
    fn a_subscriber_that_falls_further_behind_than_the_capacity_gets_lagged() {
        let chat = service();
        let mut slow = chat.subscribe().events;
        for _ in 0..=CHAT_EVENT_CAPACITY {
            chat.ctx.publish(ChatEvent::SessionEvent {
                project: "proj".to_string(),
                tab_id: TEST_TAB_ID.to_string(),
                kind: SessionEvent::TurnFinished,
            });
        }
        assert!(matches!(slow.try_recv(), Err(TryRecvError::Lagged(1))));
        let mut rest = 0;
        while slow.try_recv().is_ok() {
            rest += 1;
        }
        assert_eq!(rest, CHAT_EVENT_CAPACITY);
    }

    #[test]
    fn publishing_without_a_subscriber_is_not_an_error() {
        let chat = service();
        publish_turn(&chat);
        let mut events = chat.subscribe().events;
        assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));
    }

    #[test]
    fn a_tab_without_a_session_reports_gone_and_a_prepared_one_reports_unavailable() {
        let chat = service();
        assert_eq!(chat.tab_session_info(TEST_TAB_ID), TabSessionInfo::Gone);
        chat.registry.prepare(TEST_TAB_ID, "proj").unwrap();
        assert_eq!(
            chat.tab_session_info(TEST_TAB_ID),
            TabSessionInfo::State(SessionInfoState::Unavailable)
        );
    }

    #[test]
    fn a_queued_message_over_the_limit_is_refused() {
        let chat = service();
        let err = chat
            .queue_message("session", "x".repeat(MAX_QUEUED_LEN + 1))
            .unwrap_err();
        assert_eq!(err, "Message too long");
        assert_eq!(
            chat.queue_message("", "hi".to_string()).unwrap_err(),
            "session_id required"
        );
    }
}
