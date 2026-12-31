use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::Serialize;
use tokio::sync::broadcast;

use crate::chat::cards::{load_cards, CardUpdate};
use crate::chat::control_channel::{ModelSwitchFailedEvent, SessionInfoEvent, SessionInfoState};
use crate::chat::session::{ends_turn, StreamChunk};
use crate::chat::session_title::TitleChangedEvent;
use crate::session::{write_open_cards, OpenCards, QueuedMessageService};

/// Events a subscriber may fall behind by before it gets `RecvError::Lagged`.
pub const CHAT_EVENT_CAPACITY: usize = 1024;

/// Size of the fragments of one turn the service keeps, as the sum of their JSON lengths.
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
    /// A fragment of a turn, already detokenized and sanitized.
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
    /// The list of open cards changed; carries the whole list.
    CardsChanged(OpenCards),
}

/// What a chat session needs from the process that hosts it.
pub trait ChatHost: Send + Sync {
    /// Prepares the machine before a session starts; an error keeps the running session.
    fn prepare_start(&self, project: &str) -> Result<(), String>;
    /// Keeps the machine awake until the returned guard is dropped.
    fn hold_awake(&self, reason: &'static str) -> Box<dyn Send>;
    /// Returns the arguments Claude Code is spawned with.
    fn spawn_args(&self, _tab_id: &str, args: Vec<String>) -> Vec<String> {
        args
    }
    /// Called once Claude Code has been spawned.
    fn spawn_started(&self, _tab_id: &str, _awaits_initialize: bool) {}
}

/// The fragments of the running turn of a tab.
#[derive(Debug, Clone, Default, Serialize)]
pub struct TurnBuffer {
    /// Fragments from the start of the turn; empty between turns and once `truncated`.
    pub chunks: Vec<StreamChunk>,
    /// The turn outgrew the buffer, so `chunks` is empty until the turn ends.
    pub truncated: bool,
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
    /// Transcript size in bytes when the running turn started; `None` between turns.
    pub history_until: Option<u64>,
    /// Session info of the tab.
    pub session_info: SessionInfoState,
    /// The running turn.
    pub turn: TurnBuffer,
}

/// The state of the chat service at the moment of a subscription.
#[derive(Debug, Clone, Serialize)]
pub struct ChatSnapshot {
    /// Open cards.
    pub cards: OpenCards,
    /// Tabs that have a session entry.
    pub tabs: Vec<TabSnapshot>,
}

/// A subscription to the events of the chat service.
///
/// A receiver that gets `RecvError::Lagged` has lost events and calls `subscribe()` again to
/// rebuild its state from the new snapshot.
pub struct ChatSubscription {
    /// State at the moment of the subscription.
    pub snapshot: ChatSnapshot,
    /// Events published after `snapshot` was taken, with no gap and no duplicate.
    pub events: broadcast::Receiver<ChatEvent>,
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
    history_until: Option<u64>,
    session_info: SessionInfoState,
}

impl TabState {
    fn record_chunk(&mut self, chunk: &StreamChunk) {
        let starts = matches!(chunk, StreamChunk::TurnStarted { .. });
        let ends = ends_turn(chunk);
        if starts {
            self.turn = TurnBuffer::default();
            self.turn_bytes = 0;
            self.in_turn = true;
        }
        if self.in_turn && !ends {
            self.push(chunk);
        }
        if ends {
            self.turn = TurnBuffer::default();
            self.turn_bytes = 0;
            self.in_turn = false;
            self.history_until = None;
        }
    }

    fn push(&mut self, chunk: &StreamChunk) {
        if self.turn.truncated {
            return;
        }
        let encoded = serde_json::to_vec(chunk).map_or(usize::MAX, |bytes| bytes.len());
        self.turn_bytes = self.turn_bytes.saturating_add(encoded);
        if self.turn_bytes > MAX_TURN_BUFFER_BYTES {
            self.turn = TurnBuffer {
                chunks: Vec::new(),
                truncated: true,
            };
        } else {
            self.turn.chunks.push(chunk.clone());
        }
    }
}

#[derive(Default)]
struct ChatState {
    tabs: HashMap<String, TabState>,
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

    fn tab_snapshot(&self, identity: TabIdentity) -> TabSnapshot {
        let kept = self.tabs.get(&identity.tab_id);
        TabSnapshot {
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
    events: broadcast::Sender<ChatEvent>,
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

    pub(crate) fn publish(&self, event: ChatEvent) {
        let card_update = match &event {
            ChatEvent::Chunk { tab_id, chunk } => {
                CardUpdate::from_chunk(chunk).map(|update| (tab_id.clone(), update))
            }
            _ => None,
        };
        {
            let mut state = self.lock_state();
            state.record(&event);
            let _ = self.events.send(event);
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
        self.lock_state()
            .tabs
            .entry(tab_id.to_string())
            .or_default()
            .history_until = history_until;
    }

    pub(crate) fn forget_tab(&self, tab_id: &str) {
        self.lock_state().tabs.remove(tab_id);
    }

    pub(crate) fn retain_tabs(&self, keep: impl Fn(&str) -> bool) {
        self.lock_state().tabs.retain(|tab_id, _| keep(tab_id));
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
