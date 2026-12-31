use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use crate::chat::cards::{
    open_card, remove_card, remove_project_cards, reorder_cards, set_active_card,
};
use crate::chat::chat_registry::{
    self, close_project_chat_sessions, ChatSessions, SharedChatSessions,
};
use crate::chat::control_channel::{
    ContextUsage, ModelSwitchOutcome, PlanUsage, SessionInfo, SessionInfoState,
};
use crate::chat::events::{AttachmentBlock, ChatContext, ChatHost, ChatSubscription};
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
    /// Creates the service.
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

    /// Subscribes to the events.
    pub fn subscribe(&self) -> ChatSubscription {
        self.ctx.subscribe(|| self.registry.tab_identities())
    }

    /// Adds a card to the open cards.
    pub fn open_card(&self, tab_id: &str, project: &str) -> Result<(), String> {
        self.ctx.edit_cards(|open| open_card(open, tab_id, project))
    }

    /// Marks a card on the list as the one in view.
    pub fn set_active_card(&self, tab_id: &str) -> Result<(), String> {
        self.ctx.edit_cards(|open| set_active_card(open, tab_id))
    }

    /// Saves the order of the cards.
    pub fn reorder_cards(&self, tab_ids: &[String]) -> Result<(), String> {
        self.ctx.edit_cards(|open| reorder_cards(open, tab_ids))
    }

    /// Starts a session in a tab.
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
        attachments: &[AttachmentBlock],
    ) -> Result<(), String> {
        operations::send_message_inner(
            &self.registry,
            &self.ctx,
            tab_id,
            blocks,
            display_text,
            attachments,
        )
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
        let closed = operations::close_chat_tab_inner(&self.registry, tab_id);
        self.ctx.retire_tab(tab_id);
        let saved = self.ctx.edit_cards(|open| Ok(remove_card(open, tab_id)));
        closed.and(saved)
    }

    /// Stops and removes every session of a project.
    pub fn close_project(&self, project: &str) {
        close_project_chat_sessions(&self.registry, project);
        self.forget_closed_tabs();
        let _ = self
            .ctx
            .edit_cards(|open| Ok(remove_project_cards(open, project)));
    }

    fn forget_closed_tabs(&self) {
        self.ctx
            .retain_tabs(|tab_id| self.registry.entry(tab_id).is_some());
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

    /// Returns the session info of a project when it is ready.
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

    /// Queues a message behind the running turn.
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

    /// Drops the message queued for a session.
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

    /// Reads a conversation.
    pub fn conversation(
        &self,
        project: &str,
        session_id: &str,
        until_offset: Option<u64>,
    ) -> Result<ConversationTranscript, String> {
        log::info!("getting conversation for project={project}");
        let mut transcript =
            history::get_conversation(project, session_id, until_offset).map_err(|e| {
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
    use crate::chat::control_channel::SessionInfoEvent;
    use crate::chat::events::test_support::NoopHost;
    use crate::chat::events::{
        AttachmentBlock, ChatEvent, SequencedEvent, SessionEvent, TabSnapshot, CHAT_EVENT_CAPACITY,
        MAX_TURN_BUFFER_BYTES,
    };
    use crate::chat::pii_display::DisplayPolicy;
    use crate::chat::session::{emit_sanitized_chunk, StreamChunk, TurnOrigin};
    use crate::session::{OpenCard, OpenCards};
    use tokio::sync::broadcast;
    use tokio::sync::broadcast::error::TryRecvError;

    fn service() -> Arc<ChatService> {
        service_in(tempfile::tempdir().unwrap().keep())
    }

    fn service_in(data_dir: PathBuf) -> Arc<ChatService> {
        ChatService::new(data_dir, Arc::new(NoopHost), QueuedMessageService::new())
    }

    fn saved_cards(dir: &std::path::Path) -> OpenCards {
        crate::session::read_open_cards(dir)
    }

    fn drain_cards_changed(events: &mut broadcast::Receiver<SequencedEvent>) -> Vec<OpenCards> {
        let mut seen = Vec::new();
        while let Ok(event) = events.try_recv() {
            if let ChatEvent::CardsChanged(open) = event.event {
                seen.push(open);
            }
        }
        seen
    }

    fn publish_chunk(chat: &ChatService, chunk: StreamChunk) {
        emit_sanitized_chunk(&chat.ctx, TEST_TAB_ID, chunk, &DisplayPolicy::default());
    }

    fn turn_started() -> StreamChunk {
        StreamChunk::TurnStarted {
            origin: TurnOrigin::User,
        }
    }

    fn text(content: &str) -> StreamChunk {
        StreamChunk::Text {
            content: content.to_string(),
        }
    }

    fn result() -> StreamChunk {
        result_for("s")
    }

    fn result_for(session_id: &str) -> StreamChunk {
        StreamChunk::Result {
            session_id: session_id.to_string(),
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
        }
    }

    fn publish_turn(chat: &ChatService) {
        publish_chunk(chat, turn_started());
        publish_chunk(chat, text("hello"));
        publish_chunk(chat, result());
    }

    fn tab_snapshot(chat: &ChatService, tab_id: &str) -> Option<TabSnapshot> {
        chat.subscribe()
            .snapshot
            .tabs
            .into_iter()
            .find(|tab| tab.tab_id == tab_id)
    }

    fn snapshot_chunk_types(tab: &TabSnapshot) -> Vec<String> {
        tab.turn
            .chunks
            .iter()
            .map(|chunk| {
                let value = serde_json::to_value(chunk).unwrap();
                value["chunk_type"].as_str().unwrap().to_string()
            })
            .collect()
    }

    fn chunk_names(events: &mut broadcast::Receiver<SequencedEvent>) -> Vec<String> {
        let mut names = Vec::new();
        while let Ok(event) = events.try_recv() {
            if let ChatEvent::Chunk { tab_id, chunk } = event.event {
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

    const OTHER_TAB_ID: &str = "550e8400-e29b-41d4-a716-446655440001";

    #[test]
    fn the_snapshot_holds_the_running_turn_in_publication_order() {
        let chat = service();
        chat.registry.prepare(TEST_TAB_ID, "proj").unwrap();
        publish_chunk(&chat, turn_started());
        publish_chunk(&chat, text("one"));
        publish_chunk(&chat, text("two"));

        let tab = tab_snapshot(&chat, TEST_TAB_ID).unwrap();

        assert_eq!(snapshot_chunk_types(&tab), ["TurnStarted", "Text", "Text"]);
        assert!(!tab.turn.truncated);
        assert_eq!(tab.project, "proj");
    }

    #[test]
    fn the_snapshot_turn_is_empty_once_the_turn_ended() {
        let chat = service();
        chat.registry.prepare(TEST_TAB_ID, "proj").unwrap();
        publish_turn(&chat);

        let tab = tab_snapshot(&chat, TEST_TAB_ID).unwrap();

        assert!(tab.turn.chunks.is_empty());
        assert!(!tab.turn.truncated);
    }

    #[test]
    fn a_turn_that_ends_in_an_error_empties_the_snapshot_turn_and_other_errors_do_not() {
        let chat = service();
        chat.registry.prepare(TEST_TAB_ID, "proj").unwrap();
        let error = |turn_ended| StreamChunk::Error {
            content: "failed".to_string(),
            turn_ended,
            kind: None,
            response_ids: Vec::new(),
        };
        publish_chunk(&chat, turn_started());
        publish_chunk(&chat, error(false));
        assert_eq!(
            snapshot_chunk_types(&tab_snapshot(&chat, TEST_TAB_ID).unwrap()),
            ["TurnStarted", "Error"]
        );

        publish_chunk(&chat, error(true));

        assert!(tab_snapshot(&chat, TEST_TAB_ID)
            .unwrap()
            .turn
            .chunks
            .is_empty());
    }

    #[test]
    fn a_new_turn_starts_a_fresh_buffer() {
        let chat = service();
        chat.registry.prepare(TEST_TAB_ID, "proj").unwrap();
        publish_chunk(&chat, turn_started());
        publish_chunk(&chat, text("cut off"));
        publish_chunk(&chat, turn_started());

        let tab = tab_snapshot(&chat, TEST_TAB_ID).unwrap();

        assert_eq!(snapshot_chunk_types(&tab), ["TurnStarted"]);
    }

    #[test]
    fn closing_a_tab_removes_it_and_its_buffer_from_the_snapshot() {
        let chat = service();
        chat.registry.prepare(TEST_TAB_ID, "proj").unwrap();
        publish_chunk(&chat, turn_started());
        publish_chunk(&chat, text("one"));

        chat.close_tab(TEST_TAB_ID).unwrap();

        assert!(tab_snapshot(&chat, TEST_TAB_ID).is_none());
        chat.registry.prepare(TEST_TAB_ID, "proj").unwrap();
        let reopened = tab_snapshot(&chat, TEST_TAB_ID).unwrap();
        assert!(reopened.turn.chunks.is_empty());
        assert_eq!(reopened.history_until, None);
    }

    #[test]
    fn closing_a_project_drops_the_buffers_of_its_tabs() {
        let chat = service();
        chat.registry.prepare(TEST_TAB_ID, "proj").unwrap();
        publish_chunk(&chat, turn_started());

        chat.close_project("proj");
        chat.registry.prepare(TEST_TAB_ID, "proj").unwrap();

        assert!(tab_snapshot(&chat, TEST_TAB_ID)
            .unwrap()
            .turn
            .chunks
            .is_empty());
    }

    #[test]
    fn a_turn_over_the_byte_limit_is_dropped_and_stays_truncated_until_the_turn_ends() {
        let chat = service();
        chat.registry.prepare(TEST_TAB_ID, "proj").unwrap();
        let megabyte = "word ".repeat(209_716);
        publish_chunk(&chat, turn_started());
        for _ in 0..7 {
            publish_chunk(&chat, text(&megabyte));
        }
        let before = tab_snapshot(&chat, TEST_TAB_ID).unwrap();
        assert_eq!(before.turn.chunks.len(), 8);
        assert!(!before.turn.truncated);

        publish_chunk(&chat, text(&megabyte));
        publish_chunk(&chat, text(&megabyte));
        let over = tab_snapshot(&chat, TEST_TAB_ID).unwrap();
        publish_chunk(&chat, text("short"));
        let still_over = tab_snapshot(&chat, TEST_TAB_ID).unwrap();
        publish_chunk(&chat, result());
        let after = tab_snapshot(&chat, TEST_TAB_ID).unwrap();

        assert_eq!(MAX_TURN_BUFFER_BYTES, 8_388_608);
        assert!(over.turn.chunks.is_empty() && over.turn.truncated);
        assert!(still_over.turn.chunks.is_empty() && still_over.turn.truncated);
        assert!(after.turn.chunks.is_empty() && !after.turn.truncated);
    }

    #[test]
    fn the_history_mark_lives_from_the_turn_start_to_the_turn_end() {
        let chat = service();
        chat.registry.prepare(TEST_TAB_ID, "proj").unwrap();
        chat.ctx.mark_history_until(TEST_TAB_ID, Some(18234));
        publish_chunk(&chat, turn_started());
        assert_eq!(
            tab_snapshot(&chat, TEST_TAB_ID).unwrap().history_until,
            Some(18234)
        );

        publish_chunk(&chat, result());

        assert_eq!(
            tab_snapshot(&chat, TEST_TAB_ID).unwrap().history_until,
            None
        );
    }

    #[test]
    fn the_snapshot_carries_the_session_info_the_events_announced() {
        let chat = service();
        chat.registry.prepare(TEST_TAB_ID, "proj").unwrap();
        chat.ctx.publish(ChatEvent::SessionInfo(SessionInfoEvent {
            project: "proj".to_string(),
            tab_id: TEST_TAB_ID.to_string(),
            status: SessionInfoState::Pending,
        }));

        let tab = tab_snapshot(&chat, TEST_TAB_ID).unwrap();

        assert_eq!(tab.session_info, SessionInfoState::Pending);
    }

    #[test]
    fn the_receiver_continues_exactly_where_the_snapshot_stopped() {
        let chat = service();
        chat.registry.prepare(TEST_TAB_ID, "proj").unwrap();
        publish_chunk(&chat, turn_started());

        let mut subscription = chat.subscribe();
        publish_chunk(&chat, text("live"));

        let tab = subscription
            .snapshot
            .tabs
            .iter()
            .find(|tab| tab.tab_id == TEST_TAB_ID)
            .unwrap();
        assert_eq!(snapshot_chunk_types(tab), ["TurnStarted"]);
        assert_eq!(
            chunk_names(&mut subscription.events),
            [format!("{TEST_TAB_ID}:Text")]
        );
    }

    #[test]
    fn resubscribing_after_lagging_returns_the_current_turn() {
        let chat = service();
        chat.registry.prepare(TEST_TAB_ID, "proj").unwrap();
        let mut slow = chat.subscribe().events;
        publish_chunk(&chat, turn_started());
        publish_chunk(&chat, text("one"));
        for _ in 0..=CHAT_EVENT_CAPACITY {
            chat.ctx.publish(ChatEvent::SessionEvent {
                project: "proj".to_string(),
                tab_id: TEST_TAB_ID.to_string(),
                kind: SessionEvent::TurnFinished,
            });
        }
        assert!(matches!(slow.try_recv(), Err(TryRecvError::Lagged(_))));

        let tab = tab_snapshot(&chat, TEST_TAB_ID).unwrap();

        assert_eq!(snapshot_chunk_types(&tab), ["TurnStarted", "Text"]);
    }

    #[test]
    fn subscribing_stops_no_session_and_lists_every_running_tab() {
        let chat = service();
        let first = chat.registry.prepare(TEST_TAB_ID, "proj").unwrap();
        let second = chat.registry.prepare(OTHER_TAB_ID, "proj").unwrap();
        for entry in [&first, &second] {
            entry
                .running
                .store(true, std::sync::atomic::Ordering::SeqCst);
        }

        let tabs = chat.subscribe().snapshot.tabs;
        let again = chat.subscribe().snapshot.tabs;

        assert_eq!(tabs.len(), 2);
        assert!(tabs.iter().chain(&again).all(|tab| tab.running));
        for entry in [&first, &second] {
            assert!(entry.running.load(std::sync::atomic::Ordering::SeqCst));
        }
        assert!(chat.registry.entry(TEST_TAB_ID).is_some());
        assert!(chat.registry.entry(OTHER_TAB_ID).is_some());
    }

    #[test]
    fn a_tab_without_a_running_session_is_listed_as_not_running() {
        let chat = service();
        chat.registry.prepare(TEST_TAB_ID, "proj").unwrap();

        assert!(!tab_snapshot(&chat, TEST_TAB_ID).unwrap().running);
    }

    const CARD_ID: &str = "550e8400-e29b-41d4-a716-446655440000";
    const SESSION_ID: &str = "6ba7b810-9dad-11d1-80b4-00c04fd430c8";
    const OTHER_SESSION_ID: &str = "6ba7b811-9dad-11d1-80b4-00c04fd430c8";

    #[test]
    fn opening_a_card_writes_it_to_the_file_and_publishes_the_list() {
        let dir = tempfile::tempdir().unwrap();
        let chat = service_in(dir.path().to_path_buf());
        let mut events = chat.subscribe().events;

        chat.open_card(CARD_ID, "acme").unwrap();

        let expected = OpenCards {
            cards: vec![OpenCard {
                card_id: CARD_ID.to_string(),
                project: "acme".to_string(),
                session_id: None,
                turn_in_progress: false,
            }],
            active_card_id: None,
        };
        assert_eq!(saved_cards(dir.path()), expected);
        assert_eq!(
            drain_cards_changed(&mut events),
            std::slice::from_ref(&expected)
        );
        assert_eq!(chat.subscribe().snapshot.cards, expected);
    }

    #[test]
    fn setting_the_active_card_writes_the_active_id() {
        let dir = tempfile::tempdir().unwrap();
        let chat = service_in(dir.path().to_path_buf());
        chat.open_card(CARD_ID, "acme").unwrap();
        let mut events = chat.subscribe().events;

        chat.set_active_card(CARD_ID).unwrap();

        assert_eq!(
            saved_cards(dir.path()).active_card_id.as_deref(),
            Some(CARD_ID)
        );
        assert_eq!(drain_cards_changed(&mut events).len(), 1);
    }

    #[test]
    fn reordering_the_cards_writes_the_order_and_publishes_it() {
        let dir = tempfile::tempdir().unwrap();
        let chat = service_in(dir.path().to_path_buf());
        chat.open_card(CARD_ID, "acme").unwrap();
        chat.open_card(OTHER_TAB_ID, "acme").unwrap();
        chat.set_active_card(CARD_ID).unwrap();
        let mut events = chat.subscribe().events;

        chat.reorder_cards(&[OTHER_TAB_ID.to_string(), CARD_ID.to_string()])
            .unwrap();

        let saved = saved_cards(dir.path());
        let order: Vec<&str> = saved.cards.iter().map(|c| c.card_id.as_str()).collect();
        assert_eq!(order, vec![OTHER_TAB_ID, CARD_ID]);
        assert_eq!(saved.active_card_id.as_deref(), Some(CARD_ID));
        assert_eq!(chat.subscribe().snapshot.cards, saved);
        assert_eq!(drain_cards_changed(&mut events), vec![saved]);
    }

    #[test]
    fn a_rejected_reorder_publishes_nothing_and_does_not_rewrite_the_cards_file() {
        let dir = tempfile::tempdir().unwrap();
        let chat = service_in(dir.path().to_path_buf());
        chat.open_card(CARD_ID, "acme").unwrap();
        chat.open_card(OTHER_TAB_ID, "acme").unwrap();
        let before = chat.subscribe().snapshot.cards;
        let file = dir.path().join("open-cards.json");
        std::fs::remove_file(&file).unwrap();
        let mut events = chat.subscribe().events;
        let unknown = "550e8400-e29b-41d4-a716-4466554400ff".to_string();
        let lists = [
            vec![
                CARD_ID.to_string(),
                OTHER_TAB_ID.to_string(),
                CARD_ID.to_string(),
            ],
            vec![OTHER_TAB_ID.to_string(), unknown],
            vec![OTHER_TAB_ID.to_string(), OTHER_TAB_ID.to_string()],
        ];

        for list in lists {
            assert!(chat.reorder_cards(&list).is_err());
        }

        assert!(!file.exists());
        assert!(drain_cards_changed(&mut events).is_empty());
        assert_eq!(chat.subscribe().snapshot.cards, before);
    }

    #[test]
    fn reordering_to_the_same_order_writes_and_publishes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let chat = service_in(dir.path().to_path_buf());
        chat.open_card(CARD_ID, "acme").unwrap();
        chat.open_card(OTHER_TAB_ID, "acme").unwrap();
        let mut events = chat.subscribe().events;

        chat.reorder_cards(&[CARD_ID.to_string(), OTHER_TAB_ID.to_string()])
            .unwrap();

        assert!(drain_cards_changed(&mut events).is_empty());
    }

    #[test]
    fn a_failed_write_of_a_reorder_keeps_the_new_order_in_memory_and_reports_the_error() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir(&data_dir).unwrap();
        let chat = service_in(data_dir.clone());
        chat.open_card(CARD_ID, "acme").unwrap();
        chat.open_card(OTHER_TAB_ID, "acme").unwrap();
        std::fs::remove_dir_all(&data_dir).unwrap();
        std::fs::write(&data_dir, "not a directory").unwrap();
        let mut events = chat.subscribe().events;

        let err = chat
            .reorder_cards(&[OTHER_TAB_ID.to_string(), CARD_ID.to_string()])
            .unwrap_err();

        assert!(
            err.starts_with("the open cards could not be saved"),
            "{err}"
        );
        let shown = chat.subscribe().snapshot.cards;
        assert_eq!(shown.cards[0].card_id, OTHER_TAB_ID);
        assert_eq!(drain_cards_changed(&mut events), vec![shown]);
    }

    #[test]
    fn an_unknown_card_cannot_become_active() {
        let chat = service();

        assert_eq!(
            chat.set_active_card(CARD_ID).unwrap_err(),
            "unknown chat card"
        );
    }

    #[test]
    fn closing_a_tab_removes_its_card_from_the_file_and_the_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let chat = service_in(dir.path().to_path_buf());
        chat.open_card(CARD_ID, "acme").unwrap();
        chat.set_active_card(CARD_ID).unwrap();
        let mut events = chat.subscribe().events;

        chat.close_tab(CARD_ID).unwrap();

        assert_eq!(saved_cards(dir.path()), OpenCards::default());
        assert!(chat.subscribe().snapshot.cards.cards.is_empty());
        assert_eq!(drain_cards_changed(&mut events).len(), 1);
    }

    #[test]
    fn closing_a_project_removes_its_cards() {
        let dir = tempfile::tempdir().unwrap();
        let chat = service_in(dir.path().to_path_buf());
        chat.open_card(CARD_ID, "acme").unwrap();
        chat.open_card(OTHER_TAB_ID, "resql").unwrap();

        chat.close_project("acme");

        let left = saved_cards(dir.path());
        assert_eq!(left.cards.len(), 1);
        assert_eq!(left.cards[0].card_id, OTHER_TAB_ID);
    }

    #[test]
    fn the_eleventh_card_is_refused_and_leaves_the_file_alone() {
        let dir = tempfile::tempdir().unwrap();
        let chat = service_in(dir.path().to_path_buf());
        for i in 0..10 {
            chat.open_card(&format!("550e8400-e29b-41d4-a716-{i:012}"), "acme")
                .unwrap();
        }

        let err = chat.open_card(CARD_ID, "acme").unwrap_err();

        assert_eq!(err, "tab limit reached");
        assert_eq!(saved_cards(dir.path()).cards.len(), 10);
    }

    #[test]
    fn a_card_with_a_path_traversal_id_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let chat = service_in(dir.path().to_path_buf());

        assert!(chat.open_card("../x", "acme").is_err());
        assert!(chat.open_card(CARD_ID, "../x").is_err());
        assert_eq!(saved_cards(dir.path()), OpenCards::default());
    }

    #[test]
    fn the_session_id_and_the_turn_flag_of_a_card_follow_its_chunks() {
        let dir = tempfile::tempdir().unwrap();
        let chat = service_in(dir.path().to_path_buf());
        chat.open_card(TEST_TAB_ID, "acme").unwrap();

        publish_chunk(&chat, turn_started());
        assert!(saved_cards(dir.path()).cards[0].turn_in_progress);
        publish_chunk(&chat, result_for(SESSION_ID));

        let card = saved_cards(dir.path()).cards.remove(0);
        assert_eq!(card.session_id.as_deref(), Some(SESSION_ID));
        assert!(!card.turn_in_progress);
    }

    #[test]
    fn a_resumed_session_gives_its_card_the_conversation_id() {
        let dir = tempfile::tempdir().unwrap();
        let chat = service_in(dir.path().to_path_buf());
        chat.open_card(TEST_TAB_ID, "acme").unwrap();
        let mut events = chat.subscribe().events;

        chat.ctx.session_started(TEST_TAB_ID, Some(SESSION_ID));

        let saved = saved_cards(dir.path()).cards.remove(0);
        let shown = chat.subscribe().snapshot.cards.cards.remove(0);
        assert_eq!(saved.session_id.as_deref(), Some(SESSION_ID));
        assert_eq!(shown.session_id.as_deref(), Some(SESSION_ID));
        assert_eq!(drain_cards_changed(&mut events).len(), 1);
    }

    #[test]
    fn a_fresh_session_clears_the_conversation_id_of_its_card() {
        let dir = tempfile::tempdir().unwrap();
        let chat = service_in(dir.path().to_path_buf());
        chat.open_card(TEST_TAB_ID, "acme").unwrap();
        publish_chunk(&chat, result_for(SESSION_ID));
        let mut events = chat.subscribe().events;

        chat.ctx.session_started(TEST_TAB_ID, None);

        assert_eq!(saved_cards(dir.path()).cards[0].session_id, None);
        assert_eq!(chat.subscribe().snapshot.cards.cards[0].session_id, None);
        assert_eq!(drain_cards_changed(&mut events).len(), 1);
    }

    fn system_init() -> StreamChunk {
        StreamChunk::SystemInit {
            model: "m".to_string(),
            session_id: None,
            slash_commands: None,
        }
    }

    fn turn_started_by(origin: TurnOrigin) -> StreamChunk {
        StreamChunk::TurnStarted { origin }
    }

    #[test]
    fn a_snapshot_taken_before_system_init_holds_the_turn_and_the_prompt() {
        let chat = service();
        chat.registry.prepare(TEST_TAB_ID, "proj").unwrap();

        chat.ctx
            .begin_turn(TEST_TAB_ID, "fix the build", &[], Some(120));
        let tab = tab_snapshot(&chat, TEST_TAB_ID).unwrap();

        assert_eq!(tab.turn.prompt.as_deref(), Some("fix the build"));
        assert!(tab.turn.chunks.is_empty());
        assert_eq!(tab.history_until, Some(120));
    }

    #[test]
    fn system_init_and_the_turn_start_join_the_turn_the_prompt_began() {
        let chat = service();
        chat.registry.prepare(TEST_TAB_ID, "proj").unwrap();
        chat.ctx
            .begin_turn(TEST_TAB_ID, "fix the build", &[], Some(120));

        publish_chunk(&chat, system_init());
        publish_chunk(&chat, turn_started());
        publish_chunk(&chat, text("on it"));
        let tab = tab_snapshot(&chat, TEST_TAB_ID).unwrap();

        assert_eq!(tab.turn.prompt.as_deref(), Some("fix the build"));
        assert_eq!(
            snapshot_chunk_types(&tab),
            ["SystemInit", "TurnStarted", "Text"]
        );
        assert_eq!(tab.history_until, Some(120));
    }

    #[test]
    fn the_end_of_the_turn_takes_the_prompt_with_it() {
        let chat = service();
        chat.registry.prepare(TEST_TAB_ID, "proj").unwrap();
        chat.ctx
            .begin_turn(TEST_TAB_ID, "fix the build", &[], Some(120));
        publish_chunk(&chat, turn_started());
        publish_chunk(&chat, result());

        let tab = tab_snapshot(&chat, TEST_TAB_ID).unwrap();

        assert_eq!(tab.turn.prompt, None);
        assert!(tab.turn.chunks.is_empty());
        assert_eq!(tab.history_until, None);
    }

    #[test]
    fn a_control_command_begins_a_turn_with_an_empty_prompt() {
        let chat = service();
        chat.registry.prepare(TEST_TAB_ID, "proj").unwrap();

        chat.ctx
            .begin_turn(TEST_TAB_ID, "/model opus", &[], Some(0));

        let tab = tab_snapshot(&chat, TEST_TAB_ID).unwrap();
        assert_eq!(tab.turn.prompt.as_deref(), Some(""));
    }

    #[test]
    fn a_queued_message_begins_the_turn_and_its_drain_chunk_is_not_buffered() {
        let chat = service();
        chat.registry.prepare(TEST_TAB_ID, "proj").unwrap();
        publish_chunk(&chat, turn_started());
        publish_chunk(&chat, result());

        chat.ctx
            .begin_turn(TEST_TAB_ID, "and then the docs", &[], Some(900));
        publish_chunk(
            &chat,
            StreamChunk::QueueDrained {
                session_id: SESSION_ID.to_string(),
                text: "and then the docs".to_string(),
            },
        );
        let tab = tab_snapshot(&chat, TEST_TAB_ID).unwrap();

        assert_eq!(tab.turn.prompt.as_deref(), Some("and then the docs"));
        assert!(tab.turn.chunks.is_empty());
        assert_eq!(tab.history_until, Some(900));
    }

    #[test]
    fn a_turn_the_module_began_keeps_the_attachments_the_bubble_shows() {
        let chat = service();
        chat.registry.prepare(TEST_TAB_ID, "proj").unwrap();
        let shown = [
            AttachmentBlock::Image {
                media_type: "image/png".to_string(),
                alt: "shot.png".to_string(),
            },
            AttachmentBlock::File {
                filename: "notes.md".to_string(),
                size_bytes: 2048,
            },
        ];

        chat.ctx
            .begin_turn(TEST_TAB_ID, "what is this?", &shown, Some(10));
        let tab = tab_snapshot(&chat, TEST_TAB_ID).unwrap();

        assert_eq!(tab.turn.prompt.as_deref(), Some("what is this?"));
        assert_eq!(tab.turn.attachments, shown);
        publish_chunk(&chat, result());
        assert!(tab_snapshot(&chat, TEST_TAB_ID)
            .unwrap()
            .turn
            .attachments
            .is_empty());
    }

    #[test]
    fn a_message_of_attachments_only_begins_a_turn_with_an_empty_prompt_and_its_attachments() {
        let chat = service();
        chat.registry.prepare(TEST_TAB_ID, "proj").unwrap();
        let shown = [AttachmentBlock::File {
            filename: "report.pdf".to_string(),
            size_bytes: 9,
        }];

        chat.ctx.begin_turn(TEST_TAB_ID, "", &shown, Some(10));
        let tab = tab_snapshot(&chat, TEST_TAB_ID).unwrap();

        assert_eq!(tab.turn.prompt.as_deref(), Some(""));
        assert_eq!(tab.turn.attachments, shown);
    }

    #[test]
    fn a_retry_begins_a_turn_whose_prompt_the_history_holds() {
        let chat = service();
        chat.registry.prepare(TEST_TAB_ID, "proj").unwrap();

        chat.ctx.begin_turn(TEST_TAB_ID, "", &[], Some(640));
        let tab = tab_snapshot(&chat, TEST_TAB_ID).unwrap();

        assert_eq!(tab.turn.prompt.as_deref(), Some(""));
        assert_eq!(tab.history_until, Some(640));
        publish_chunk(&chat, turn_started());
        assert_eq!(
            snapshot_chunk_types(&tab_snapshot(&chat, TEST_TAB_ID).unwrap()),
            ["TurnStarted"]
        );
    }

    #[test]
    fn a_turn_claude_code_starts_on_its_own_has_no_prompt_and_begins_at_its_start() {
        let chat = service();
        chat.registry.prepare(TEST_TAB_ID, "proj").unwrap();

        publish_chunk(&chat, system_init());
        publish_chunk(&chat, turn_started_by(TurnOrigin::Scheduled));
        let tab = tab_snapshot(&chat, TEST_TAB_ID).unwrap();

        assert_eq!(tab.turn.prompt, None);
        assert_eq!(snapshot_chunk_types(&tab), ["TurnStarted"]);
    }

    #[test]
    fn a_second_turn_start_without_an_end_starts_a_fresh_buffer_without_the_old_prompt() {
        let chat = service();
        chat.registry.prepare(TEST_TAB_ID, "proj").unwrap();
        chat.ctx.begin_turn(TEST_TAB_ID, "first", &[], Some(1));
        publish_chunk(&chat, turn_started());
        publish_chunk(&chat, text("cut off"));

        publish_chunk(&chat, turn_started());
        let tab = tab_snapshot(&chat, TEST_TAB_ID).unwrap();

        assert_eq!(tab.turn.prompt, None);
        assert_eq!(snapshot_chunk_types(&tab), ["TurnStarted"]);
    }

    #[test]
    fn a_turn_over_the_limit_drops_its_prompt_with_its_chunks() {
        let chat = service();
        chat.registry.prepare(TEST_TAB_ID, "proj").unwrap();
        chat.ctx.begin_turn(TEST_TAB_ID, "long one", &[], Some(7));
        publish_chunk(&chat, turn_started());

        let megabyte = "word ".repeat(209_716);
        for _ in 0..9 {
            publish_chunk(&chat, text(&megabyte));
        }
        let tab = tab_snapshot(&chat, TEST_TAB_ID).unwrap();

        assert!(tab.turn.truncated);
        assert_eq!(tab.turn.prompt, None);
        assert!(tab.turn.chunks.is_empty());
    }

    fn publish_text_chunks_totalling(chat: &ChatService, bytes: usize) {
        let piece = text(&"x".repeat(50_000));
        let piece_bytes = serde_json::to_vec(&piece).unwrap().len();
        let mut sent = 0;
        while sent < bytes {
            publish_chunk(chat, piece.clone());
            sent += piece_bytes;
        }
    }

    #[test]
    fn the_attachments_of_a_turn_count_toward_the_byte_limit_and_go_with_a_truncated_turn() {
        let chat = service();
        chat.registry.prepare(TEST_TAB_ID, "proj").unwrap();
        let attachments = [AttachmentBlock::File {
            filename: "x".repeat(crate::chat::session::MAX_MESSAGE_LEN - 100),
            size_bytes: 1,
        }];
        let attachment_bytes = serde_json::to_vec(&attachments).unwrap().len();
        chat.ctx
            .begin_turn(TEST_TAB_ID, "short", &attachments, Some(7));
        publish_chunk(&chat, turn_started());

        publish_text_chunks_totalling(&chat, MAX_TURN_BUFFER_BYTES - attachment_bytes / 2);
        let tab = tab_snapshot(&chat, TEST_TAB_ID).unwrap();

        assert!(tab.turn.truncated);
        assert_eq!(tab.turn.prompt, None);
        assert!(tab.turn.attachments.is_empty());
    }

    #[test]
    fn the_prompt_of_a_turn_counts_toward_the_byte_limit() {
        let chat = service();
        chat.registry.prepare(TEST_TAB_ID, "proj").unwrap();
        let prompt = "p".repeat(crate::chat::session::MAX_MESSAGE_LEN);
        chat.ctx.begin_turn(TEST_TAB_ID, &prompt, &[], Some(7));
        publish_chunk(&chat, turn_started());

        publish_text_chunks_totalling(&chat, MAX_TURN_BUFFER_BYTES - prompt.len() / 2);
        let tab = tab_snapshot(&chat, TEST_TAB_ID).unwrap();

        assert!(tab.turn.truncated);
        assert_eq!(tab.turn.prompt, None);
        assert!(tab.turn.attachments.is_empty());
    }

    #[test]
    fn a_control_command_sent_with_an_attachment_keeps_its_text_in_the_turn() {
        let chat = service();
        chat.registry.prepare(TEST_TAB_ID, "proj").unwrap();
        let shown = [AttachmentBlock::File {
            filename: "notes.md".to_string(),
            size_bytes: 2048,
        }];

        chat.ctx
            .begin_turn(TEST_TAB_ID, "/model opus", &shown, Some(1));
        let with_file = tab_snapshot(&chat, TEST_TAB_ID).unwrap();
        chat.ctx
            .begin_turn(TEST_TAB_ID, "/model opus", &[], Some(1));
        let alone = tab_snapshot(&chat, TEST_TAB_ID).unwrap();

        assert_eq!(with_file.turn.prompt.as_deref(), Some("/model opus"));
        assert_eq!(alone.turn.prompt.as_deref(), Some(""));
    }

    #[test]
    fn a_restart_in_the_same_card_drops_the_turn_and_the_prompt_of_the_replaced_session() {
        let chat = service();
        chat.registry.prepare(TEST_TAB_ID, "proj").unwrap();
        chat.ctx
            .begin_turn(TEST_TAB_ID, "old prompt", &[], Some(18234));
        publish_chunk(&chat, turn_started());

        chat.ctx.reset_turn(TEST_TAB_ID);
        let tab = tab_snapshot(&chat, TEST_TAB_ID).unwrap();

        assert_eq!(tab.turn.prompt, None);
        assert!(tab.turn.chunks.is_empty());
        assert_eq!(tab.history_until, None);
        publish_chunk(&chat, turn_started());
        assert_eq!(
            tab_snapshot(&chat, TEST_TAB_ID).unwrap().turn.prompt,
            None,
            "a replaced session's turn start does not inherit the old prompt"
        );
    }

    #[test]
    fn replacing_the_session_of_a_tab_drops_the_turn_of_the_old_one() {
        let chat = service();
        chat.registry.prepare(TEST_TAB_ID, "proj").unwrap();
        chat.ctx.publish(ChatEvent::SessionInfo(SessionInfoEvent {
            project: "proj".to_string(),
            tab_id: TEST_TAB_ID.to_string(),
            status: SessionInfoState::Pending,
        }));
        chat.ctx.mark_history_until(TEST_TAB_ID, Some(18234));
        publish_chunk(&chat, turn_started());
        publish_chunk(&chat, text("old"));

        chat.ctx.reset_turn(TEST_TAB_ID);
        publish_chunk(&chat, text("after the swap, outside a turn"));

        let tab = tab_snapshot(&chat, TEST_TAB_ID).unwrap();
        assert!(tab.turn.chunks.is_empty());
        assert!(!tab.turn.truncated);
        assert_eq!(tab.history_until, None);
        assert_eq!(tab.session_info, SessionInfoState::Pending);
    }

    fn drain_events(events: &mut broadcast::Receiver<SequencedEvent>) -> Vec<SequencedEvent> {
        let mut seen = Vec::new();
        while let Ok(event) = events.try_recv() {
            seen.push(event);
        }
        seen
    }

    fn seqs_of(events: &[SequencedEvent], tab_id: &str) -> Vec<u64> {
        events
            .iter()
            .filter(|published| published.event.tab_id() == Some(tab_id))
            .map(|published| published.seq.unwrap())
            .collect()
    }

    fn session_event(tab_id: &str) -> ChatEvent {
        ChatEvent::SessionEvent {
            project: "proj".to_string(),
            tab_id: tab_id.to_string(),
            kind: SessionEvent::TurnFinished,
        }
    }

    #[test]
    fn the_events_of_a_card_are_numbered_from_one_in_the_order_they_are_delivered() {
        let chat = service();
        let mut events = chat.subscribe().events;

        publish_chunk(&chat, turn_started());
        chat.ctx.publish(session_event(TEST_TAB_ID));
        chat.ctx.publish(ChatEvent::SessionInfo(SessionInfoEvent {
            project: "proj".to_string(),
            tab_id: TEST_TAB_ID.to_string(),
            status: SessionInfoState::Pending,
        }));
        publish_chunk(&chat, text("hello"));

        let seen = drain_events(&mut events);
        assert_eq!(seqs_of(&seen, TEST_TAB_ID), [1, 2, 3, 4]);
    }

    #[test]
    fn each_card_counts_its_own_events() {
        let chat = service();
        let mut events = chat.subscribe().events;

        publish_chunk(&chat, turn_started());
        chat.ctx.publish(session_event(OTHER_TAB_ID));
        publish_chunk(&chat, text("hello"));
        chat.ctx.publish(session_event(OTHER_TAB_ID));

        let seen = drain_events(&mut events);
        assert_eq!(seqs_of(&seen, TEST_TAB_ID), [1, 2]);
        assert_eq!(seqs_of(&seen, OTHER_TAB_ID), [1, 2]);
    }

    #[test]
    fn the_list_of_cards_belongs_to_no_card_and_carries_no_number() {
        let chat = service();
        let mut events = chat.subscribe().events;

        chat.open_card(CARD_ID, "acme").unwrap();

        let seen = drain_events(&mut events);
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].seq, None);
    }

    #[test]
    fn the_snapshot_carries_the_last_number_and_the_receiver_continues_after_it() {
        let chat = service();
        chat.registry.prepare(TEST_TAB_ID, "proj").unwrap();
        publish_chunk(&chat, turn_started());
        publish_chunk(&chat, text("one"));

        let mut subscription = chat.subscribe();
        publish_chunk(&chat, text("two"));

        let tab = subscription
            .snapshot
            .tabs
            .iter()
            .find(|tab| tab.tab_id == TEST_TAB_ID)
            .unwrap();
        assert_eq!(tab.last_seq, 2);
        assert_eq!(snapshot_chunk_types(tab), ["TurnStarted", "Text"]);
        let seen = drain_events(&mut subscription.events);
        assert_eq!(seqs_of(&seen, TEST_TAB_ID), [3]);
    }

    #[test]
    fn a_card_that_published_nothing_has_the_number_zero() {
        let chat = service();
        chat.registry.prepare(TEST_TAB_ID, "proj").unwrap();

        assert_eq!(tab_snapshot(&chat, TEST_TAB_ID).unwrap().last_seq, 0);
    }

    #[test]
    fn the_counter_of_a_card_keeps_counting_after_the_card_is_closed_and_reopened() {
        let chat = service();
        chat.registry.prepare(TEST_TAB_ID, "proj").unwrap();
        let mut events = chat.subscribe().events;
        publish_chunk(&chat, turn_started());
        publish_chunk(&chat, text("one"));

        chat.close_tab(TEST_TAB_ID).unwrap();
        chat.registry.prepare(TEST_TAB_ID, "proj").unwrap();
        publish_chunk(&chat, turn_started());

        let seen = drain_events(&mut events);
        assert_eq!(seqs_of(&seen, TEST_TAB_ID), [1, 2, 3]);
        assert_eq!(tab_snapshot(&chat, TEST_TAB_ID).unwrap().last_seq, 3);
    }

    #[test]
    fn the_counter_of_a_card_keeps_counting_when_a_new_session_replaces_the_old_one() {
        let chat = service();
        chat.registry.prepare(TEST_TAB_ID, "proj").unwrap();
        let mut events = chat.subscribe().events;
        let first = chat.ctx.begin_generation(TEST_TAB_ID);
        emit_sanitized_chunk(
            &first,
            TEST_TAB_ID,
            turn_started(),
            &DisplayPolicy::default(),
        );
        emit_sanitized_chunk(&first, TEST_TAB_ID, text("one"), &DisplayPolicy::default());

        let second = chat.ctx.begin_generation(TEST_TAB_ID);
        emit_sanitized_chunk(
            &second,
            TEST_TAB_ID,
            turn_started(),
            &DisplayPolicy::default(),
        );

        let seen = drain_events(&mut events);
        assert_eq!(seqs_of(&seen, TEST_TAB_ID), [1, 2, 3]);
        assert_eq!(tab_snapshot(&chat, TEST_TAB_ID).unwrap().last_seq, 3);
    }

    #[test]
    fn a_replaced_session_cannot_publish_or_touch_the_buffer_of_the_new_turn() {
        let chat = service();
        chat.registry.prepare(TEST_TAB_ID, "proj").unwrap();
        let policy = DisplayPolicy::default();
        let old = chat.ctx.begin_generation(TEST_TAB_ID);
        emit_sanitized_chunk(&old, TEST_TAB_ID, turn_started(), &policy);
        let new = chat.ctx.begin_generation(TEST_TAB_ID);
        new.begin_turn(TEST_TAB_ID, "new prompt", &[], Some(7));
        let mut events = chat.subscribe().events;
        emit_sanitized_chunk(&new, TEST_TAB_ID, turn_started(), &policy);
        emit_sanitized_chunk(&new, TEST_TAB_ID, text("new"), &policy);

        emit_sanitized_chunk(&old, TEST_TAB_ID, text("late"), &policy);
        emit_sanitized_chunk(&old, TEST_TAB_ID, system_init(), &policy);
        emit_sanitized_chunk(&old, TEST_TAB_ID, result(), &policy);
        old.publish(session_event(TEST_TAB_ID));
        old.publish(ChatEvent::SessionInfo(SessionInfoEvent {
            project: "proj".to_string(),
            tab_id: TEST_TAB_ID.to_string(),
            status: SessionInfoState::Unavailable,
        }));
        old.begin_turn(TEST_TAB_ID, "old prompt", &[], Some(1));
        old.mark_history_until(TEST_TAB_ID, Some(2));
        old.reset_turn(TEST_TAB_ID);
        old.forget_tab(TEST_TAB_ID);

        let seen = drain_events(&mut events);
        assert_eq!(
            chunk_names_of(&seen),
            [
                format!("{TEST_TAB_ID}:TurnStarted"),
                format!("{TEST_TAB_ID}:Text")
            ]
        );
        assert_eq!(seen.len(), 2);
        let tab = tab_snapshot(&chat, TEST_TAB_ID).unwrap();
        assert_eq!(tab.turn.prompt.as_deref(), Some("new prompt"));
        assert_eq!(snapshot_chunk_types(&tab), ["TurnStarted", "Text"]);
        assert_eq!(tab.history_until, Some(7));
        assert_eq!(tab.session_info, SessionInfoState::Unavailable);
        assert_eq!(tab.last_seq, 3);
    }

    #[test]
    fn a_dropped_event_takes_no_number_and_changes_no_card() {
        let chat = service();
        let policy = DisplayPolicy::default();
        let old = chat.ctx.begin_generation(TEST_TAB_ID);
        let new = chat.ctx.begin_generation(TEST_TAB_ID);
        chat.open_card(TEST_TAB_ID, "proj").unwrap();

        emit_sanitized_chunk(&old, TEST_TAB_ID, result_for(SESSION_ID), &policy);
        emit_sanitized_chunk(&new, TEST_TAB_ID, result_for(OTHER_SESSION_ID), &policy);

        let shown = chat.subscribe().snapshot.cards.cards.remove(0);
        assert_eq!(shown.session_id.as_deref(), Some(OTHER_SESSION_ID));
        let mut events = chat.subscribe().events;
        emit_sanitized_chunk(&new, TEST_TAB_ID, text("x"), &policy);
        assert_eq!(seqs_of(&drain_events(&mut events), TEST_TAB_ID), [2]);
    }

    #[test]
    fn a_session_of_a_closed_card_publishes_nothing_after_the_close() {
        let chat = service();
        chat.registry.prepare(TEST_TAB_ID, "proj").unwrap();
        let session = chat.ctx.begin_generation(TEST_TAB_ID);
        let mut events = chat.subscribe().events;

        chat.close_tab(TEST_TAB_ID).unwrap();
        emit_sanitized_chunk(
            &session,
            TEST_TAB_ID,
            turn_started(),
            &DisplayPolicy::default(),
        );

        assert!(chunk_names(&mut events).is_empty());
    }

    #[test]
    fn a_session_the_service_did_not_scope_is_never_dropped() {
        let chat = service();
        let mut events = chat.subscribe().events;
        let scoped = chat.ctx.begin_generation(TEST_TAB_ID);

        publish_chunk(&chat, turn_started());
        scoped.publish(session_event(TEST_TAB_ID));

        assert_eq!(seqs_of(&drain_events(&mut events), TEST_TAB_ID), [1, 2]);
    }

    fn chunk_names_of(events: &[SequencedEvent]) -> Vec<String> {
        events
            .iter()
            .filter_map(|published| match &published.event {
                ChatEvent::Chunk { tab_id, chunk } => {
                    let value = serde_json::to_value(chunk).unwrap();
                    Some(format!(
                        "{tab_id}:{}",
                        value["chunk_type"].as_str().unwrap()
                    ))
                }
                _ => None,
            })
            .collect()
    }
}
