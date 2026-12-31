mod import;
mod record;
mod store;

#[cfg(test)]
mod tests;

pub use record::Recorder;

use crate::harness_session::{HarnessSession, OperationFailure};
use speedwave_harness_protocol::HistoryMessage;
use speedwave_llm_config::ConversationPair;
use std::path::Path;
use std::time::Duration;
use store::{Change, Store};

const RESUME_IMPORT_WAIT: Duration = Duration::from_secs(10);

/// Why a chat history operation failed.
#[derive(Debug, thiserror::Error)]
pub enum HistoryError {
    /// The conversation id cannot name a conversation.
    #[error("invalid conversation id")]
    InvalidId,
    /// The project name is not valid.
    #[error("invalid project name: {0}")]
    InvalidProject(String),
    /// No such conversation.
    #[error("conversation not found")]
    NotFound,
    /// The conversation was recorded with another harness than the project uses.
    #[error("this conversation was recorded with the harness {recorded}, but the project uses {active}; it can only be resumed with the harness that recorded it")]
    HarnessMismatch {
        /// Slug of the harness that recorded the conversation.
        recorded: String,
        /// Slug of the harness the project uses.
        active: String,
    },
    /// The history could not be read or written.
    #[error("cannot access the chat history: {0}")]
    Io(String),
}

/// One conversation in the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversationSummary {
    /// Harness session id, the id of the conversation.
    pub session_id: String,
    /// Slug of the harness that recorded it, when known.
    pub harness: Option<String>,
    /// Model of the conversation, when known.
    pub model: Option<String>,
    /// Time of the last message.
    pub timestamp: Option<String>,
    /// Title of the conversation.
    pub title: Option<String>,
    /// Start of the first message of the person.
    pub preview: String,
    /// Number of messages.
    pub message_count: usize,
}

/// A stored conversation.
#[derive(Debug, Clone, PartialEq)]
pub struct Conversation {
    /// The entry the list shows for it.
    pub summary: ConversationSummary,
    /// The messages, oldest first.
    pub messages: Vec<HistoryMessage>,
    /// Number of lines of the stored file that could not be read and were left out.
    pub skipped_lines: usize,
}

/// A conversation the harness stored before Speedwave kept its own history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacySession {
    /// Harness session id.
    pub session_id: String,
    /// Title the harness gave it, when it did.
    pub title: Option<String>,
}

/// What an import of earlier conversations did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportReport {
    /// Conversations stored now.
    pub imported: usize,
    /// Conversations that were stored already or have no messages.
    pub skipped: usize,
    /// Conversations the harness could not export or that could not be stored.
    pub failed: usize,
    /// Whether the import stopped before the end of the list.
    pub stopped_early: bool,
}

/// Why the harness could not export a conversation.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ExportError {
    /// The harness cannot export any conversation now.
    #[error("the harness cannot export now: {0}")]
    Unavailable(String),
    /// The harness could not export this conversation.
    #[error("the harness could not export the conversation: {0}")]
    Failed(String),
}

/// Where the messages of a conversation the harness stored come from.
pub trait HistoryExport {
    /// The messages of the conversation `session_id`.
    fn export_history(&self, session_id: &str) -> Result<Vec<HistoryMessage>, ExportError>;
}

impl HistoryExport for HarnessSession {
    fn export_history(&self, session_id: &str) -> Result<Vec<HistoryMessage>, ExportError> {
        HarnessSession::export_history(self, session_id).map_err(|e| match e.kind() {
            OperationFailure::NoSession
            | OperationFailure::Timeout
            | OperationFailure::Unavailable
            | OperationFailure::SessionEnded => ExportError::Unavailable(e.to_string()),
            OperationFailure::InvalidRequest
            | OperationFailure::NotFound
            | OperationFailure::Unreadable => ExportError::Failed(e.to_string()),
        })
    }
}

/// A conversation with the pair it ran on, when one was recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedConversation {
    session_id: String,
    pair: Option<ConversationPair>,
}

impl RecordedConversation {
    /// Harness session id of the conversation.
    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    /// The pair the conversation ran on.
    pub fn pair(&self) -> Option<&ConversationPair> {
        self.pair.as_ref()
    }
}

/// A conversation a session continues.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumeFrom {
    /// Harness session id of the conversation.
    pub session_id: String,
    /// Id of the message the conversation continues from; what follows it is dropped.
    pub at_message: Option<String>,
    /// Title the harness gave the conversation, when it did.
    pub title: Option<String>,
}

/// What the chat history needs to know when a session starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionStart {
    /// The pair the session runs on.
    pub pair: ConversationPair,
    /// The conversation the session continues, when it continues one.
    pub resume: Option<ResumeFrom>,
}

/// The conversations of one project, kept by Speedwave from the events of the sessions.
pub struct ChatHistory {
    store: Store,
}

impl ChatHistory {
    /// Opens the history of `project` in the Speedwave data directory.
    pub fn open(data_dir: &Path, project: &str) -> Result<Self, HistoryError> {
        Ok(Self {
            store: Store::new(data_dir, project)?,
        })
    }

    /// The conversations that have messages, newest first.
    pub fn list(&self) -> Result<Vec<ConversationSummary>, HistoryError> {
        self.store.sweep_temp_files();
        let mut summaries: Vec<ConversationSummary> = self
            .store
            .ids()
            .into_iter()
            .filter_map(|id| self.meta_of(&id))
            .filter(store::Meta::is_listed)
            .map(summary_of)
            .collect();
        summaries.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));
        Ok(summaries)
    }

    /// The conversation `session_id`, with every line that could be read.
    pub fn read(&self, session_id: &str) -> Result<Conversation, HistoryError> {
        let stored = self.store.read(session_id)?.ok_or(HistoryError::NotFound)?;
        Ok(Conversation {
            summary: summary_of(stored.meta),
            messages: stored.messages,
            skipped_lines: stored.skipped_lines,
        })
    }

    /// Whether the history holds the conversation, which is also what counts a conversation of the harness as imported.
    pub fn contains(&self, session_id: &str) -> bool {
        self.store.contains(session_id)
    }

    /// Removes the conversation.
    pub fn delete(&self, session_id: &str) -> Result<(), HistoryError> {
        self.store.update(session_id, |_| (Change::Remove, ()))
    }

    /// The conversation to go on with, on the pair `ran` or else the recorded one.
    pub fn recorded(
        &self,
        session_id: &str,
        ran: Option<ConversationPair>,
    ) -> Result<RecordedConversation, HistoryError> {
        let meta = self.meta_of_checked(session_id)?;
        let active = &crate::harness::claude_code().manifest().slug;
        match meta.as_ref().and_then(|meta| meta.harness.as_ref()) {
            Some(recorded) if recorded != active => Err(HistoryError::HarnessMismatch {
                recorded: recorded.clone(),
                active: active.clone(),
            }),
            _ => Ok(RecordedConversation {
                session_id: session_id.to_string(),
                pair: ran.or(meta.and_then(|meta| meta.pair)),
            }),
        }
    }

    /// Starts recording a session.
    pub fn begin_session(
        &self,
        start: SessionStart,
        exporter: Box<dyn HistoryExport + Send>,
    ) -> Recorder {
        let store = self.store.clone();
        match start.resume {
            None => Recorder::new(store, start.pair, None, false),
            Some(resume) => {
                let prepared = self.prepare_resume(start.pair.harness(), &resume, exporter);
                let pair = start.pair.clone();
                let recorder = Recorder::new(store, start.pair, Some(resume.session_id), !prepared);
                recorder.record_pair(pair);
                recorder
            }
        }
    }

    /// Imports the conversations the harness stored before Speedwave kept its own history.
    pub fn import_legacy(
        &self,
        harness: &str,
        sessions: &[LegacySession],
        exporter: &dyn HistoryExport,
        keep_going: &dyn Fn() -> bool,
    ) -> ImportReport {
        import::import_all(&self.store, harness, sessions, exporter, keep_going)
    }

    fn prepare_resume(
        &self,
        harness: &str,
        resume: &ResumeFrom,
        exporter: Box<dyn HistoryExport + Send>,
    ) -> bool {
        if !self.contains(&resume.session_id) && !self.import_resumed(harness, resume, exporter) {
            false
        } else {
            match &resume.at_message {
                None => true,
                Some(at_message) => self.cut_at(&resume.session_id, at_message),
            }
        }
    }

    fn cut_at(&self, id: &str, at_message: &str) -> bool {
        let cut = self.store.update(id, |stored| {
            match stored
                .messages
                .iter()
                .position(|m| m.uuid.as_deref() == Some(at_message))
            {
                None => (Change::Keep, false),
                Some(at) => {
                    stored.messages.truncate(at + 1);
                    (Change::Save, true)
                }
            }
        });
        match cut {
            Ok(true) => true,
            Ok(false) => {
                log::warn!("the message to resume from is not in the chat history, dropped the stored copy");
                if let Err(e) = self.delete(id) {
                    log::warn!("could not drop the stored copy: {e}");
                }
                false
            }
            Err(e) => {
                log::warn!("could not cut the chat history at the message to resume from: {e}");
                false
            }
        }
    }

    fn import_resumed(
        &self,
        harness: &str,
        resume: &ResumeFrom,
        exporter: Box<dyn HistoryExport + Send>,
    ) -> bool {
        match import::export_within(exporter, &resume.session_id, RESUME_IMPORT_WAIT) {
            Some(exported) => self.store_resumed(harness, resume, exported),
            None => {
                log::warn!("the harness did not export the conversation to resume in time");
                false
            }
        }
    }

    fn store_resumed(
        &self,
        harness: &str,
        resume: &ResumeFrom,
        exported: Result<Vec<HistoryMessage>, ExportError>,
    ) -> bool {
        let stored = match exported {
            Ok(messages) => import::import_session(
                &self.store,
                harness,
                &resume.session_id,
                resume.title.as_deref(),
                messages,
            )
            .map_err(|e| e.to_string()),
            Err(e) => Err(import::export_failure_text(&e).to_string()),
        };
        match stored {
            Ok(import::Imported::Written | import::Imported::Present) => true,
            Ok(import::Imported::Empty) => {
                log::warn!("the conversation to resume has no messages to import");
                false
            }
            Err(e) => {
                log::warn!("could not import the conversation to resume: {e}");
                false
            }
        }
    }

    fn meta_of_checked(&self, id: &str) -> Result<Option<store::Meta>, HistoryError> {
        store::check_id(id)?;
        Ok(self.meta_of(id))
    }

    fn meta_of(&self, id: &str) -> Option<store::Meta> {
        self.store
            .header(id)
            .or_else(|| self.store.read(id).ok().flatten().map(|stored| stored.meta))
    }
}

fn summary_of(meta: store::Meta) -> ConversationSummary {
    ConversationSummary {
        session_id: meta.session_id,
        harness: meta.harness,
        model: meta.model,
        timestamp: meta.timestamp,
        title: meta.title,
        preview: meta.preview,
        message_count: meta.message_count,
    }
}
