use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

use crate::chat::cards::{load_cards, CardUpdate};
use crate::chat::control_channel::{ModelSwitchFailedEvent, SessionInfoEvent, SessionInfoState};
use crate::chat::session::{ends_turn, StreamChunk};
use crate::chat::session_title::TitleChangedEvent;
use crate::session::{write_open_cards, OpenCards, QueuedMessageService};

pub(crate) const CHAT_EVENT_CAPACITY: usize = 1024;

pub(super) const MAX_TURN_BUFFER_BYTES: usize = 8 * 1024 * 1024;

/// Moment of a chat session that the user should hear about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionEvent {
    /// The turn ended and the session waits for the next message.
    TurnFinished,
    /// Claude Code asked the user a question.
    AwaitingInput,
    /// The session ended in an error.
    SessionError,
}

/// One event of a chat session, in publication order.
#[derive(Debug, Clone)]
pub enum ChatEvent {
    /// A fragment of a turn.
    Chunk {
        /// Tab the fragment belongs to.
        tab_id: String,
        /// The fragment.
        chunk: StreamChunk,
    },
    /// The session info of a project changed.
    SessionInfo(SessionInfoEvent),
    /// Claude Code did not take a model switch.
    ModelSwitchFailed(ModelSwitchFailedEvent),
    /// The title of a conversation changed.
    TitleChanged(TitleChangedEvent),
    /// A turn ended or the session needs the user.
    SessionEvent {
        /// Project of the session.
        project: String,
        /// Tab of the session.
        tab_id: String,
        /// What happened.
        kind: SessionEvent,
    },
    /// The list of open cards changed.
    CardsChanged(OpenCards),
}

impl ChatEvent {
    pub(crate) fn tab_id(&self) -> Option<&str> {
        match self {
            Self::Chunk { tab_id, .. } | Self::SessionEvent { tab_id, .. } => Some(tab_id),
            Self::SessionInfo(event) => Some(&event.tab_id),
            Self::ModelSwitchFailed(event) => Some(&event.tab_id),
            Self::TitleChanged(event) => Some(&event.tab_id),
            Self::CardsChanged(_) => None,
        }
    }
}

/// An event with the number the module gave it in its card.
#[derive(Debug, Clone)]
pub struct SequencedEvent {
    /// Position in the card's events, from 1; `None` for an event no card owns.
    pub seq: Option<u64>,
    /// The event.
    pub event: ChatEvent,
}

/// What a chat session needs from the process that hosts it.
pub trait ChatHost: Send + Sync {
    /// Prepares the machine before a session starts.
    fn prepare_start(&self, project: &str) -> Result<(), String>;
    /// Keeps the machine awake.
    fn hold_awake(&self, reason: &'static str) -> Box<dyn Send>;
    /// Returns the arguments Claude Code is spawned with.
    fn spawn_args(&self, _tab_id: &str, args: Vec<String>) -> Vec<String> {
        args
    }
    /// Called after Claude Code is spawned.
    fn spawn_started(&self, _tab_id: &str, _awaits_initialize: bool) {}
}

/// The fragments of the running turn of a tab.
#[derive(Debug, Clone, Default, Serialize)]
pub struct TurnBuffer {
    /// Fragments of the running turn.
    pub chunks: Vec<StreamChunk>,
    /// Whether the turn outgrew the buffer.
    pub truncated: bool,
    /// Text of the user's message; empty for a retry, a control command or attachments only, `None` for a self-started or truncated turn.
    pub prompt: Option<String>,
    /// Attachments the message of that turn shows.
    pub attachments: Vec<AttachmentBlock>,
}

/// What the user bubble shows of an attachment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AttachmentBlock {
    /// An image.
    Image {
        /// Media type.
        media_type: String,
        /// File name.
        alt: String,
    },
    /// A file.
    File {
        /// File name.
        filename: String,
        /// Size in bytes.
        size_bytes: u64,
    },
}

/// What a late subscriber needs to know about one tab.
#[derive(Debug, Clone, Serialize)]
pub struct TabSnapshot {
    /// Tab id.
    pub tab_id: String,
    /// Project of the tab.
    pub project: String,
    /// Conversation the tab shows.
    pub session_id: Option<String>,
    /// Whether a session runs in the tab.
    pub running: bool,
    /// Transcript size when the running turn started.
    pub history_until: Option<u64>,
    /// Session info of the tab.
    pub session_info: SessionInfoState,
    /// The running turn.
    pub turn: TurnBuffer,
    /// Number of the last event of the tab in the snapshot; 0 when none was published.
    pub last_seq: u64,
}

/// The state of the chat service.
#[derive(Debug, Clone, Serialize)]
pub struct ChatSnapshot {
    /// Open cards.
    pub cards: OpenCards,
    /// Tabs that have a session entry.
    pub tabs: Vec<TabSnapshot>,
}

pub struct ChatSubscription {
    pub snapshot: ChatSnapshot,
    pub events: broadcast::Receiver<SequencedEvent>,
}

pub(crate) struct TabIdentity {
    pub(crate) tab_id: String,
    pub(crate) project: String,
    pub(crate) session_id: Option<String>,
    pub(crate) running: bool,
}

#[derive(Default)]
struct TabState {
    turn: TurnBuffer,
    turn_bytes: usize,
    in_turn: bool,
    start_pending: bool,
    history_until: Option<u64>,
    session_info: SessionInfoState,
}

impl TabState {
    fn record_chunk(&mut self, chunk: &StreamChunk) {
        let ends = ends_turn(chunk);
        if matches!(chunk, StreamChunk::TurnStarted { .. }) {
            if !self.start_pending {
                self.begin(None, Vec::new());
            }
            self.start_pending = false;
        }
        if self.in_turn && !ends && !matches!(chunk, StreamChunk::QueueDrained { .. }) {
            self.push(chunk);
        }
        if ends {
            self.reset_turn();
        }
    }

    fn begin(&mut self, prompt: Option<String>, attachments: Vec<AttachmentBlock>) {
        let attachment_bytes = serde_json::to_vec(&attachments).map_or(0, |bytes| bytes.len());
        self.turn_bytes = prompt
            .as_ref()
            .map_or(0, String::len)
            .saturating_add(attachment_bytes);
        self.turn = TurnBuffer {
            prompt,
            attachments,
            ..TurnBuffer::default()
        };
        self.in_turn = true;
    }

    fn reset_turn(&mut self) {
        self.turn = TurnBuffer::default();
        self.turn_bytes = 0;
        self.in_turn = false;
        self.start_pending = false;
        self.history_until = None;
    }

    fn push(&mut self, chunk: &StreamChunk) {
        if self.turn.truncated {
            return;
        }
        let encoded = serde_json::to_vec(chunk).map_or(usize::MAX, |bytes| bytes.len());
        self.turn_bytes = self.turn_bytes.saturating_add(encoded);
        if self.turn_bytes > MAX_TURN_BUFFER_BYTES {
            self.turn = TurnBuffer {
                truncated: true,
                ..TurnBuffer::default()
            };
        } else {
            self.turn.chunks.push(chunk.clone());
        }
    }
}

#[derive(Default)]
struct ChatState {
    tabs: HashMap<String, TabState>,
    seqs: HashMap<String, u64>,
    generations: HashMap<String, u64>,
    last_generation: u64,
}

impl ChatState {
    fn record(&mut self, event: &ChatEvent) {
        match event {
            ChatEvent::Chunk { tab_id, chunk } => {
                if matches!(chunk, StreamChunk::TurnStarted { .. }) {
                    self.tabs.entry(tab_id.clone()).or_default();
                }
                if let Some(tab) = self.tabs.get_mut(tab_id) {
                    tab.record_chunk(chunk);
                }
            }
            ChatEvent::SessionInfo(info) => {
                let tab = if info.status == SessionInfoState::Unavailable {
                    self.tabs.get_mut(&info.tab_id)
                } else {
                    Some(self.tabs.entry(info.tab_id.clone()).or_default())
                };
                if let Some(tab) = tab {
                    tab.session_info = info.status.clone();
                }
            }
            ChatEvent::ModelSwitchFailed(_)
            | ChatEvent::TitleChanged(_)
            | ChatEvent::SessionEvent { .. }
            | ChatEvent::CardsChanged(_) => {}
        }
    }

    fn accepts(&self, generation: Option<u64>, tab_id: Option<&str>) -> bool {
        match (generation, tab_id) {
            (Some(generation), Some(tab_id)) => self.generations.get(tab_id) == Some(&generation),
            _ => true,
        }
    }

    fn next_seq(&mut self, tab_id: &str) -> u64 {
        let seq = self.seqs.entry(tab_id.to_string()).or_insert(0);
        *seq += 1;
        *seq
    }

    fn tab_snapshot(&self, identity: TabIdentity) -> TabSnapshot {
        let kept = self.tabs.get(&identity.tab_id);
        TabSnapshot {
            last_seq: self.seqs.get(&identity.tab_id).copied().unwrap_or(0),
            tab_id: identity.tab_id,
            project: identity.project,
            session_id: identity.session_id,
            running: identity.running,
            history_until: kept.and_then(|tab| tab.history_until),
            session_info: kept.map(|tab| tab.session_info.clone()).unwrap_or_default(),
            turn: kept.map(|tab| tab.turn.clone()).unwrap_or_default(),
        }
    }
}

#[derive(Clone)]
pub(crate) struct ChatContext {
    events: broadcast::Sender<SequencedEvent>,
    generation: Option<u64>,
    state: Arc<Mutex<ChatState>>,
    cards: Arc<Mutex<OpenCards>>,
    host: Arc<dyn ChatHost>,
    queue: QueuedMessageService,
    data_dir: PathBuf,
}

impl ChatContext {
    pub(crate) fn new(
        data_dir: PathBuf,
        host: Arc<dyn ChatHost>,
        queue: QueuedMessageService,
    ) -> Self {
        let (events, _) = broadcast::channel(CHAT_EVENT_CAPACITY);
        let cards = load_cards(&data_dir);
        Self {
            events,
            generation: None,
            state: Arc::default(),
            cards: Arc::new(Mutex::new(cards)),
            host,
            queue,
            data_dir,
        }
    }

    fn lock_state(&self) -> MutexGuard<'_, ChatState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lock_cards(&self) -> MutexGuard<'_, OpenCards> {
        self.cards.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn begin_generation(&self, tab_id: &str) -> Self {
        let mut state = self.lock_state();
        state.last_generation += 1;
        let generation = state.last_generation;
        state.generations.insert(tab_id.to_string(), generation);
        if let Some(tab) = state.tabs.get_mut(tab_id) {
            tab.reset_turn();
        }
        Self {
            generation: Some(generation),
            ..self.clone()
        }
    }

    pub(crate) fn publish(&self, event: ChatEvent) {
        let card_update = match &event {
            ChatEvent::Chunk { tab_id, chunk } => {
                CardUpdate::from_chunk(chunk).map(|update| (tab_id.clone(), update))
            }
            _ => None,
        };
        {
            let mut state = self.lock_state();
            if !state.accepts(self.generation, event.tab_id()) {
                return;
            }
            let seq = event.tab_id().map(|tab_id| state.next_seq(tab_id));
            state.record(&event);
            let _ = self.events.send(SequencedEvent { seq, event });
        }
        if let Some((tab_id, update)) = card_update {
            let _ = self.edit_cards(|open| Ok(update.apply(open, &tab_id)));
        }
    }

    pub(crate) fn edit_cards(
        &self,
        edit: impl FnOnce(&mut OpenCards) -> Result<bool, String>,
    ) -> Result<(), String> {
        let mut open = self.lock_cards();
        let changed = edit(&mut open)?;
        let mut written = Ok(());
        if changed {
            written = write_open_cards(&self.data_dir, &open).map_err(|e| {
                log::error!("open cards file not written: {e}");
                format!("the open cards could not be saved: {e}")
            });
            self.publish(ChatEvent::CardsChanged(open.clone()));
        }
        written
    }

    pub(crate) fn subscribe(&self, tabs: impl FnOnce() -> Vec<TabIdentity>) -> ChatSubscription {
        let cards = self.lock_cards();
        let state = self.lock_state();
        let events = self.events.subscribe();
        let tabs = tabs()
            .into_iter()
            .map(|identity| state.tab_snapshot(identity))
            .collect();
        ChatSubscription {
            snapshot: ChatSnapshot {
                cards: cards.clone(),
                tabs,
            },
            events,
        }
    }

    pub(crate) fn mark_history_until(&self, tab_id: &str, history_until: Option<u64>) {
        let mut state = self.lock_state();
        if state.accepts(self.generation, Some(tab_id)) {
            state
                .tabs
                .entry(tab_id.to_string())
                .or_default()
                .history_until = history_until;
        }
    }

    pub(crate) fn begin_turn(
        &self,
        tab_id: &str,
        prompt: &str,
        attachments: &[AttachmentBlock],
        history_until: Option<u64>,
    ) {
        let mut state = self.lock_state();
        if !state.accepts(self.generation, Some(tab_id)) {
            return;
        }
        let tab = state.tabs.entry(tab_id.to_string()).or_default();
        let shown =
            if attachments.is_empty() && crate::slash::parse_control_command(prompt).is_some() {
                String::new()
            } else {
                prompt.to_string()
            };
        tab.begin(Some(shown), attachments.to_vec());
        tab.start_pending = true;
        tab.history_until = history_until;
    }

    pub(crate) fn reset_turn(&self, tab_id: &str) {
        let mut state = self.lock_state();
        if !state.accepts(self.generation, Some(tab_id)) {
            return;
        }
        if let Some(tab) = state.tabs.get_mut(tab_id) {
            tab.reset_turn();
        }
    }

    pub(crate) fn session_started(&self, tab_id: &str, resumed: Option<&str>) {
        let _ =
            self.edit_cards(|open| Ok(CardUpdate::session_started(resumed).apply(open, tab_id)));
    }

    pub(crate) fn forget_tab(&self, tab_id: &str) {
        let mut state = self.lock_state();
        if state.accepts(self.generation, Some(tab_id)) {
            state.tabs.remove(tab_id);
        }
    }

    pub(crate) fn retire_tab(&self, tab_id: &str) {
        let mut state = self.lock_state();
        state.tabs.remove(tab_id);
        state.generations.remove(tab_id);
    }

    pub(crate) fn retain_tabs(&self, keep: impl Fn(&str) -> bool) {
        let mut state = self.lock_state();
        state.tabs.retain(|tab_id, _| keep(tab_id));
        state.generations.retain(|tab_id, _| keep(tab_id));
    }

    pub(crate) fn host(&self) -> &dyn ChatHost {
        self.host.as_ref()
    }

    pub(crate) fn queue(&self) -> &QueuedMessageService {
        &self.queue
    }

    pub(crate) fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub(crate) fn hold_awake_for_turn(&self) -> Arc<dyn Fn() -> Box<dyn Send> + Send + Sync> {
        let host = Arc::clone(&self.host);
        Arc::new(move || host.hold_awake("a chat turn"))
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::{ChatContext, ChatHost};
    use crate::session::QueuedMessageService;
    use std::sync::Arc;

    pub(crate) struct NoopHost;

    impl ChatHost for NoopHost {
        fn prepare_start(&self, _project: &str) -> Result<(), String> {
            Ok(())
        }

        fn hold_awake(&self, _reason: &'static str) -> Box<dyn Send> {
            Box::new(())
        }
    }

    #[expect(clippy::unwrap_used, reason = "test setup may unwrap freely")]
    pub(crate) fn context() -> ChatContext {
        ChatContext::new(
            tempfile::tempdir().unwrap().keep(),
            Arc::new(NoopHost),
            QueuedMessageService::new(),
        )
    }
}
