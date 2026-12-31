use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Serialize;
use tokio::sync::broadcast;

use crate::chat::control_channel::{ModelSwitchFailedEvent, SessionInfoEvent};
use crate::chat::session::StreamChunk;
use crate::chat::session_title::TitleChangedEvent;
use crate::session::QueuedMessageService;

/// Events a subscriber may fall behind by before it gets `RecvError::Lagged`.
pub const CHAT_EVENT_CAPACITY: usize = 1024;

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

/// A subscription to the events of the chat service.
pub struct ChatSubscription {
    /// Events published after the subscription was taken.
    pub events: broadcast::Receiver<ChatEvent>,
}

#[derive(Clone)]
pub(crate) struct ChatContext {
    events: broadcast::Sender<ChatEvent>,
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
        Self {
            events,
            host,
            queue,
            data_dir,
        }
    }

    pub(crate) fn publish(&self, event: ChatEvent) {
        let _ = self.events.send(event);
    }

    pub(crate) fn subscribe(&self) -> ChatSubscription {
        ChatSubscription {
            events: self.events.subscribe(),
        }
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

    pub(crate) fn context() -> ChatContext {
        ChatContext::new(
            std::env::temp_dir(),
            Arc::new(NoopHost),
            QueuedMessageService::new(),
        )
    }
}
