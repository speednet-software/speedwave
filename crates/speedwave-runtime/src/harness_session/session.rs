use super::command::SlashCommand;

use super::control::{
    ControlError, ControlQuery, ModelSwitchOutcome, Timeouts, SUBTYPE_APPLY_FLAG_SETTINGS,
    SUBTYPE_GENERATE_SESSION_TITLE, SUBTYPE_SET_MODEL,
};

use super::launch::{assemble, read_inputs, validate_session_id, Plan, Provider};
use crate::compose::SessionEnv;

use super::picker::{parse_session_info, SessionInfo};

use super::replies::{Reply, WaitError};

use super::shared::{lock, ExitInfo, PendingTitle, Shared};

use super::types::SessionEvents;

use super::types::{OpenError, OperationError, OperationFailure, SessionError, SessionEvent};

use crate::config::LlmProviderKind;

use crate::log_file;
use speedwave_llm_config::{ConversationPair, PinDeparture, PinnedDefault};

use serde_json::Value;

use speedwave_harness_protocol::{
    parse_control_command, typed_model, AdapterMessage, AdapterReader, CoreMessage, HistoryMessage,
    Line, LineError, ResumeSnapshot, TypedModel, WireContentBlock, MAX_ANSWER_BYTES,
    MAX_LINE_BYTES, MAX_USER_MESSAGE_BYTES,
};

use std::io::{BufRead, BufReader, Read, Write};

use std::process::Stdio;

use std::sync::atomic::{AtomicBool, Ordering};

use std::sync::mpsc;

use std::sync::{Arc, Mutex, PoisonError};

use std::thread::JoinHandle;

use std::time::{Duration, Instant};

const EXIT_WAIT: Duration = Duration::from_secs(5);

const JOIN_GRACE: Duration = Duration::from_millis(200);

const POLL: Duration = Duration::from_millis(25);

const MAX_EXPORT_MESSAGES: usize = 10_000;

const MAX_EXPORT_BYTES: usize = 32 * 1024 * 1024;

const MAX_STDERR_LINE_BYTES: u64 = 16 * 1024;

const MODEL_SETTING_REFUSED: &str = "this setting would change the model of every new chat of the project; type /model to change the model of this chat";

/// Id of the harness process of the session in the container, shared with whoever has to reap it when the application ends.
#[derive(Clone, Default)]
pub struct InstanceSlot(Arc<Mutex<Option<String>>>);

/// A conversation to resume.
#[derive(Debug, Clone)]
pub struct Resume {
    /// Harness session id.
    pub session_id: String,
    /// Id of the message to resume from; the conversation after it is dropped.
    pub at_message: Option<String>,
}

/// The session log of a chat tab: the file and the tag its lines carry.
pub struct SessionLog {
    file: Option<std::fs::File>,
    tag: String,
}

/// What a session needs to start.
pub struct SessionRequest {
    /// Name of the Speedwave project.
    pub project: String,
    /// The pair the session starts on.
    pub selection: Option<ConversationPair>,
    /// Conversation to resume.
    pub resume: Option<Resume>,
    /// Totals of the conversation to resume, read from its transcript.
    pub resume_snapshot: Option<ResumeSnapshot>,
    /// Claude Code flags this launch adds after the ones of the project.
    pub launch_args: Vec<String>,
    /// Where the adapter's own log lines go.
    pub log: Option<SessionLog>,
    /// The slot the id of the instance in the container is kept in.
    pub instance: InstanceSlot,
}

trait Process: Send {
    fn kill(&mut self);
    fn wait(&mut self, limit: Duration) -> bool;
}

struct ChildProcess(std::process::Child);

struct Transport {
    writer: Box<dyn Write + Send>,
    reader: Box<dyn Read + Send>,
    stderr: Option<Box<dyn Read + Send>>,
    process: Box<dyn Process>,
}

struct Reaping {
    project: String,
    container: String,
    instance: InstanceSlot,
    reap: fn(&str, &str, &str),
}

struct Owner {
    shared: Arc<Shared>,
    process: Mutex<Option<Box<dyn Process>>>,
    threads: Mutex<Vec<JoinHandle<()>>>,
    reaping: Option<Reaping>,
    launched: Launched,
    stopped: AtomicBool,
}

#[derive(Default)]
struct Launched {
    model: Option<String>,
    effort: Option<String>,
    pinned: Option<PinnedDefault>,
    conversation: Option<ConversationPair>,
}

/// A running conversation with a harness.
#[derive(Clone)]
pub struct HarnessSession {
    owner: Arc<Owner>,
}

impl InstanceSlot {
    /// The id of the instance in the container, when one runs.
    pub fn current(&self) -> Option<String> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// A slot that holds the instance `id`, for tests of code that reads slots.
    #[cfg(any(test, feature = "test-support"))]
    pub fn holding_for_test(id: &str) -> Self {
        let slot = Self::default();
        slot.set(id.to_string());
        slot
    }

    fn set(&self, id: String) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(id);
    }

    fn take(&self) -> Option<String> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take()
    }
}

impl SessionLog {
    /// A log that writes to `file`, its lines tagged with the tab `tab_id`.
    pub fn new(file: std::fs::File, tab_id: &str) -> Self {
        Self {
            file: Some(file),
            tag: log_file::tab_tag(tab_id, "ADAPTER"),
        }
    }

    pub(super) fn write(&mut self, line: &str) {
        log_file::write_log_line(&mut self.file, &self.tag, line);
    }
}

impl Process for ChildProcess {
    fn kill(&mut self) {
        if let Err(e) = self.0.kill() {
            log::debug!("the harness adapter process was already gone: {e}");
        }
    }

    fn wait(&mut self, limit: Duration) -> bool {
        let started = Instant::now();
        let mut exited = false;
        let mut timed_out = false;
        while !exited && !timed_out {
            match self.0.try_wait() {
                Ok(Some(_)) | Err(_) => exited = true,
                Ok(None) if started.elapsed() >= limit => timed_out = true,
                Ok(None) => std::thread::sleep(POLL),
            }
        }
        exited
    }
}

/// Starts the adapter of the harness in the container of the project and the session in it.
pub fn open(
    runtime: &crate::runtime::LockedRuntime,
    request: SessionRequest,
) -> Result<(HarnessSession, SessionEvents), OpenError> {
    let plan = assemble(&request, read_inputs(&request)?)?;
    launch(runtime, request, plan, Timeouts::default(), reap_in_engine)
}

fn launch(
    runtime: &crate::runtime::LockedRuntime,
    request: SessionRequest,
    plan: Plan,
    timeouts: Timeouts,
    reap: fn(&str, &str, &str),
) -> Result<(HarnessSession, SessionEvents), OpenError> {
    let reaping = Reaping {
        project: request.project.clone(),
        container: crate::runtime::project_claude_container_name(&request.project),
        instance: request.instance.clone(),
        reap,
    };
    let transport = spawn(
        runtime,
        &reaping,
        &AdapterExec::Session(plan.session_env.as_ref()),
    )?;
    connect(transport, plan, timeouts, request.log, Some(reaping))
}

pub(super) fn list_in_short_lived_adapter(
    runtime: &crate::runtime::LockedRuntime,
    project: &str,
    refresh: bool,
) -> Result<Vec<SlashCommand>, OperationError> {
    list_with(runtime, project, refresh, reap_in_engine)
}

fn list_with(
    runtime: &crate::runtime::LockedRuntime,
    project: &str,
    refresh: bool,
    reap: fn(&str, &str, &str),
) -> Result<Vec<SlashCommand>, OperationError> {
    let unavailable = |e: &dyn std::fmt::Display| {
        OperationError::new(OperationFailure::Unavailable, e.to_string())
    };
    let reaping = Reaping {
        project: project.to_string(),
        container: crate::runtime::project_claude_container_name(project),
        instance: InstanceSlot::default(),
        reap,
    };
    let transport = spawn(runtime, &reaping, &AdapterExec::Listing).map_err(|e| unavailable(&e))?;
    list_over(transport, Timeouts::default(), Some(reaping), refresh)
}

fn list_over(
    transport: Transport,
    timeouts: Timeouts,
    reaping: Option<Reaping>,
    refresh: bool,
) -> Result<Vec<SlashCommand>, OperationError> {
    let provider = Provider {
        kind: LlmProviderKind::AnthropicOauth,
        entry_id: String::new(),
        entry_model: None,
        other_entries: Vec::new(),
    };
    let (session, _events) = attach(
        transport,
        provider,
        timeouts,
        None,
        reaping,
        Launched::default(),
    )
    .map_err(|e| OperationError::new(OperationFailure::Unavailable, e.to_string()))?;
    let listed = session.commands(refresh);
    session.stop();
    listed
}

fn connect(
    transport: Transport,
    plan: Plan,
    timeouts: Timeouts,
    log: Option<SessionLog>,
    reaping: Option<Reaping>,
) -> Result<(HarnessSession, SessionEvents), OpenError> {
    let launched = match &plan.start {
        CoreMessage::StartSession { model, effort, .. } => Launched {
            model: model.clone(),
            effort: effort.clone(),
            pinned: plan.pinned.clone(),
            conversation: plan.conversation.clone(),
        },
        _ => Launched::default(),
    };
    let (session, events) = attach(transport, plan.provider, timeouts, log, reaping, launched)?;
    let shared = session.shared();
    match shared.write(&plan.start) {
        Err(e) => {
            session.stop();
            Err(OpenError::Start(e))
        }
        Ok(()) => {
            if let Some(model) = plan.spawn_impose {
                shared.gate.close();
                if !shared.impose(&model, true) {
                    shared.gate.release();
                }
            }
            Ok((session, events))
        }
    }
}

fn attach(
    transport: Transport,
    provider: Provider,
    timeouts: Timeouts,
    log: Option<SessionLog>,
    reaping: Option<Reaping>,
    launched: Launched,
) -> Result<(HarnessSession, SessionEvents), OpenError> {
    let (event_tx, event_rx) = mpsc::channel();
    let shared = Arc::new(Shared::new(
        transport.writer,
        event_tx,
        provider,
        launched.conversation.clone(),
        timeouts,
    ));
    let (ready_tx, ready_rx) = mpsc::channel();
    let mut threads = vec![spawn_reader(
        Arc::clone(&shared),
        transport.reader,
        ready_tx,
    )];
    if let Some(stderr) = transport.stderr {
        threads.push(spawn_stderr_drain(stderr, log));
    }
    let owner = Arc::new(Owner {
        shared: Arc::clone(&shared),
        process: Mutex::new(Some(transport.process)),
        threads: Mutex::new(threads),
        reaping,
        launched,
        stopped: AtomicBool::new(false),
    });
    let session = HarnessSession { owner };
    let ready = match ready_rx.recv_timeout(timeouts.ready) {
        Ok(result) => result,
        Err(mpsc::RecvTimeoutError::Timeout) => Err(OpenError::ReadyTimeout(timeouts.ready)),
        Err(mpsc::RecvTimeoutError::Disconnected) => Err(OpenError::EndedBeforeReady),
    };
    match ready {
        Err(e) => {
            session.stop();
            Err(e)
        }
        Ok(()) => Ok((session, SessionEvents::new(event_rx))),
    }
}

fn spawn_reader(
    shared: Arc<Shared>,
    reader: Box<dyn Read + Send>,
    ready: mpsc::Sender<Result<(), OpenError>>,
) -> JoinHandle<()> {
    std::thread::spawn(move || read_loop(&shared, BufReader::new(reader), &ready))
}

fn read_loop(
    shared: &Arc<Shared>,
    mut reader: impl BufRead,
    ready: &mpsc::Sender<Result<(), OpenError>>,
) {
    let mut adapter = AdapterReader::new();
    let mut announced = false;
    let mut reading = true;
    while reading {
        match next_adapter_line(&mut reader, &mut adapter) {
            Some(Ok(AdapterMessage::Ready { .. })) if !announced => {
                announced = true;
                let _ = ready.send(Ok(()));
            }
            Some(Ok(message)) => shared.on_message(message),
            Some(Err(error)) if announced => shared.bad_line(&error),
            Some(Err(error)) => {
                let _ = ready.send(Err(open_error(error)));
                reading = false;
            }
            None => {
                if announced {
                    shared.end(ExitInfo {
                        exit_code: None,
                        signal: None,
                    });
                } else {
                    let _ = ready.send(Err(OpenError::EndedBeforeReady));
                }
                reading = false;
            }
        }
    }
}

fn next_adapter_line(
    reader: &mut impl BufRead,
    adapter: &mut AdapterReader,
) -> Option<Result<AdapterMessage, LineError>> {
    match speedwave_harness_protocol::read_line(reader, MAX_LINE_BYTES) {
        Ok(Some(Line::Text(text))) => Some(adapter.accept(&text)),
        Ok(Some(Line::TooLong(len))) => Some(Err(LineError::TooLong { len })),
        Ok(None) | Err(_) => None,
    }
}

fn open_error(error: LineError) -> OpenError {
    match error {
        LineError::UnsupportedVersion(version) => OpenError::UnsupportedVersion(version),
        other => OpenError::Handshake(other.to_string()),
    }
}

fn spawn_stderr_drain(stderr: Box<dyn Read + Send>, mut log: Option<SessionLog>) -> JoinHandle<()> {
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stderr);
        let mut line = Vec::new();
        while next_stderr_line(&mut reader, &mut line) {
            let text = String::from_utf8_lossy(&line);
            if let Some(log) = log.as_mut() {
                log.write(text.trim_end_matches(['\n', '\r']));
            }
        }
    })
}

fn spawn(
    runtime: &crate::runtime::LockedRuntime,
    reaping: &Reaping,
    adapter: &AdapterExec<'_>,
) -> Result<Transport, OpenError> {
    let spawn_error = |e: &dyn std::fmt::Display| OpenError::Spawn(e.to_string());
    if let Some(old) = reaping.instance.take() {
        if let Err(e) = crate::session::reap_instance(runtime, &reaping.container, &old) {
            log::warn!("could not reap the previous instance {old}: {e}");
        }
    }
    crate::session::reap_unconfirmed(runtime, &reaping.container).map_err(|e| spawn_error(&e))?;
    let instance_id = crate::session::new_instance_id();
    let argv = adapter.argv(&instance_id);
    let argv_refs: Vec<&str> = argv.iter().map(String::as_str).collect();
    let mut command = runtime
        .container_exec_piped(&reaping.container, &argv_refs)
        .map_err(|e| spawn_error(&e))?;
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| spawn_error(&e))?;
    reaping.instance.set(instance_id);
    let stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    match (stdin, stdout) {
        (Some(writer), Some(reader)) => Ok(Transport {
            writer: Box::new(writer),
            reader: Box::new(reader),
            stderr: stderr.map(|s| Box::new(s) as Box<dyn Read + Send>),
            process: Box::new(ChildProcess(child)),
        }),
        _ => {
            let mut process = ChildProcess(child);
            process.kill();
            Err(OpenError::Spawn(
                "the adapter process has no standard input or output".to_string(),
            ))
        }
    }
}

enum AdapterExec<'a> {
    Listing,
    Session(Option<&'a SessionEnv>),
}

impl AdapterExec<'_> {
    fn argv(&self, instance_id: &str) -> Vec<String> {
        let mut argv = match self {
            Self::Listing => crate::session::listing_env_argv(instance_id),
            Self::Session(env) => {
                let mut argv = crate::session::instance_env_argv(instance_id);
                argv.extend(env.iter().flat_map(|env| env.exec_argv()));
                argv
            }
        };
        argv.extend(
            crate::harness::claude_code()
                .manifest()
                .adapter
                .command
                .iter()
                .cloned(),
        );
        argv
    }
}

fn next_stderr_line(reader: &mut BufReader<Box<dyn Read + Send>>, line: &mut Vec<u8>) -> bool {
    line.clear();
    match (&mut *reader)
        .take(MAX_STDERR_LINE_BYTES)
        .read_until(b'\n', line)
    {
        Ok(0) | Err(_) => false,
        Ok(_) => line.last() == Some(&b'\n') || skip_rest_of_line(reader),
    }
}

fn skip_rest_of_line(reader: &mut BufReader<Box<dyn Read + Send>>) -> bool {
    let mut skipped = Vec::new();
    let mut ended = None;
    while ended.is_none() {
        skipped.clear();
        ended = match (&mut *reader)
            .take(MAX_STDERR_LINE_BYTES)
            .read_until(b'\n', &mut skipped)
        {
            Ok(0) | Err(_) => Some(false),
            Ok(_) if skipped.last() == Some(&b'\n') => Some(true),
            Ok(_) => None,
        };
    }
    ended == Some(true)
}

impl HarnessSession {
    fn shared(&self) -> &Arc<Shared> {
        &self.owner.shared
    }

    /// The model the session was started with, when it was started with one.
    pub fn launch_model(&self) -> Option<&str> {
        self.owner.launched.model.as_deref()
    }

    /// The effort level the session was started with, when it was started with one.
    pub fn launch_effort(&self) -> Option<&str> {
        self.owner.launched.effort.as_deref()
    }

    /// The kind of the configuration the session runs on.
    pub fn provider_kind(&self) -> LlmProviderKind {
        self.shared().provider_kind()
    }

    /// The pair the session runs on.
    pub fn conversation(&self) -> Option<ConversationPair> {
        self.shared().conversation()
    }

    /// Sends a user message.
    pub fn send_message(&self, blocks: &[WireContentBlock]) -> Result<(), SessionError> {
        let typed = joined_text(blocks);
        check_message(&typed)?;
        let requested = typed_model(&typed);
        let within_pin = requested
            .map(|requested| self.typed_within_pin(requested))
            .transpose()
            .map_err(SessionError::Invalid)?;
        let shared = self.shared();
        shared.ensure_running()?;
        if requested.is_some() {
            shared.settle_model();
        }
        shared.awaiting_turn();
        let (text, blocks) = match within_pin.flatten() {
            Some(model) => {
                let text = format!("/model {model}");
                (text.clone(), vec![WireContentBlock::Text { text }])
            }
            None => (typed, blocks.to_vec()),
        };
        shared.write(&CoreMessage::UserMessage { blocks })?;
        if let Some(chip) = control_chip(&text) {
            shared.emit(SessionEvent::Stream(Box::new(chip)));
        }
        Ok(())
    }

    /// Sends a message the person queued while the agent worked, then reports it as sent.
    pub fn send_queued_message(&self, session_id: &str, text: &str) -> Result<(), SessionError> {
        let blocks = [WireContentBlock::Text {
            text: text.to_string(),
        }];
        self.send_message(&blocks)?;
        self.shared().emit(SessionEvent::Stream(Box::new(
            super::events::StreamEvent::QueueDrained {
                session_id: session_id.to_string(),
                text: text.to_string(),
            },
        )));
        Ok(())
    }

    /// Interrupts the turn in progress.
    pub fn interrupt(&self) -> Result<(), SessionError> {
        self.shared().write(&CoreMessage::InterruptTurn)
    }

    /// Answers one question of an `AskUserQuestion` event.
    pub fn answer_question(
        &self,
        tool_id: &str,
        question_index: usize,
        answer: &str,
    ) -> Result<(), SessionError> {
        if answer.len() > MAX_ANSWER_BYTES {
            return Err(SessionError::AnswerTooLong {
                limit: MAX_ANSWER_BYTES,
            });
        }
        let shared = self.shared();
        shared.ensure_running()?;
        shared.write(&CoreMessage::AnswerQuestion {
            tool_id: tool_id.to_string(),
            question_index,
            answer: answer.to_string(),
        })
    }

    /// Asks the harness a question about the session.
    pub fn query(&self, query: ControlQuery) -> Result<Value, ControlError> {
        let shared = self.shared();
        if !shared.provider_kind().is_anthropic() {
            return Err(ControlError::NotAnswered {
                subtype: query.subtype().to_string(),
            });
        }
        shared
            .begin_control(
                query.subtype(),
                shared.timeouts.of_query(query),
                |request_id| CoreMessage::ControlQuery {
                    request_id,
                    query: query.wire(),
                },
            )?
            .wait()
    }

    /// Asks the harness for the models and the account of the session.
    pub fn session_info(&self) -> Result<SessionInfo, ControlError> {
        parse_session_info(&self.query(ControlQuery::Initialize)?)
    }

    /// Switches the model of the session.
    pub fn switch_model(
        &self,
        model: &str,
        context_tokens: Option<u32>,
    ) -> Result<ModelSwitchOutcome, ControlError> {
        match self.model_within_pin(model) {
            Ok(model) => {
                let outcome = self.ask_for_model(&model)?;
                if !matches!(outcome, ModelSwitchOutcome::Refused { .. }) {
                    self.shared().note_model(&model, context_tokens);
                }
                Ok(outcome)
            }
            Err(departure) => Ok(ModelSwitchOutcome::Refused {
                reason: departure.to_string(),
            }),
        }
    }

    fn typed_within_pin(&self, requested: TypedModel<'_>) -> Result<Option<String>, String> {
        let pinned_model = self
            .owner
            .launched
            .pinned
            .as_ref()
            .and_then(PinnedDefault::model);
        match (requested, pinned_model) {
            (TypedModel::Setting(_), Some(pinned)) => {
                Err(PinDeparture::Model(pinned.to_string()).to_string())
            }
            (TypedModel::Setting(asked), None) => Err(self
                .model_within_pin(asked)
                .err()
                .map_or(MODEL_SETTING_REFUSED.to_string(), |departure| {
                    departure.to_string()
                })),
            (TypedModel::Command(asked), _) => self
                .model_within_pin(asked)
                .map(|model| Some(model).filter(|model| model != asked))
                .map_err(|departure| departure.to_string()),
        }
    }

    fn model_within_pin(&self, asked: &str) -> Result<String, PinDeparture> {
        let shared = self.shared();
        let named = shared.catalog_id(asked);
        let runs = match &self.owner.launched.pinned {
            Some(pin) => {
                pin.check_route(asked, shared.other_entries())?;
                pin.model_to_run(Some(&named))?.unwrap_or(&named)
            }
            None => &named,
        };
        Ok(if runs == named {
            asked.to_string()
        } else {
            shared.wire_id(runs)
        })
    }

    fn ask_for_model(&self, model: &str) -> Result<ModelSwitchOutcome, ControlError> {
        let shared = self.shared();
        shared.settle_model();
        let pending =
            shared.begin_control(SUBTYPE_SET_MODEL, shared.timeouts.set_model, |request_id| {
                CoreMessage::SetModel {
                    request_id,
                    model: model.to_string(),
                }
            })?;
        ModelSwitchOutcome::of(pending.wait())
    }

    /// Applies an effort level to the session.
    pub fn apply_effort(&self, level: &str) -> Result<(), ControlError> {
        let shared = self.shared();
        shared
            .begin_control(
                SUBTYPE_APPLY_FLAG_SETTINGS,
                shared.timeouts.apply_effort,
                |request_id| CoreMessage::SetEffort {
                    request_id,
                    level: level.to_string(),
                },
            )?
            .wait()
            .map(|_| ())
    }

    /// Starts generating a title for the conversation from a description of it.
    pub fn generate_title(&self, description: &str) -> Result<PendingTitle, ControlError> {
        let shared = self.shared();
        shared
            .begin_control(
                SUBTYPE_GENERATE_SESSION_TITLE,
                shared.timeouts.generate_title,
                |request_id| CoreMessage::GenerateTitle {
                    request_id,
                    description: description.to_string(),
                },
            )
            .map(PendingTitle)
    }

    pub(super) fn commands(&self, refresh: bool) -> Result<Vec<SlashCommand>, OperationError> {
        let shared = self.shared();
        let pending =
            shared.operation("list_commands", |request_id| CoreMessage::ListCommands {
                request_id,
                refresh,
            })?;
        match pending.next(shared.timeouts.list_commands) {
            Ok(Reply::Commands(commands)) => {
                Ok(commands.into_iter().map(SlashCommand::from).collect())
            }
            other => Err(operation_failure(other)),
        }
    }

    /// The messages of a stored conversation.
    pub fn export_history(&self, session_id: &str) -> Result<Vec<HistoryMessage>, OperationError> {
        validate_session_id(session_id)
            .map_err(|e| OperationError::new(OperationFailure::InvalidRequest, e))?;
        let shared = self.shared();
        let pending =
            shared.operation("export_history", |request_id| CoreMessage::ExportHistory {
                request_id,
                session_id: session_id.to_string(),
            })?;
        let deadline = Instant::now() + shared.timeouts.export_history;
        let mut collected = Vec::new();
        let mut bytes = 0usize;
        let mut ended = None;
        while ended.is_none() {
            let left = deadline.saturating_duration_since(Instant::now());
            ended = match pending.next(left) {
                Ok(Reply::History { messages, last }) => {
                    bytes = messages.iter().fold(bytes, |sum, message| {
                        sum.saturating_add(
                            serde_json::to_string(message).map_or(usize::MAX, |s| s.len()),
                        )
                    });
                    collected.extend(messages);
                    if collected.len() > MAX_EXPORT_MESSAGES || bytes > MAX_EXPORT_BYTES {
                        Some(Err(OperationError::new(
                            OperationFailure::Unreadable,
                            "the conversation is larger than the export limit",
                        )))
                    } else {
                        last.then_some(Ok(()))
                    }
                }
                other => Some(Err(operation_failure(other))),
            };
        }
        ended.unwrap_or(Ok(())).map(|()| collected)
    }

    /// Waits until a model switch Speedwave started has an answer, at most `limit`.
    pub fn wait_until_settled(&self, limit: Duration) -> bool {
        self.shared().gate.wait(limit)
    }

    /// Ends the session and the harness process.
    pub fn stop(&self) {
        self.owner.stop();
    }
}

impl Owner {
    fn stop(&self) {
        if self.stopped.swap(true, Ordering::SeqCst) {
            return;
        }
        self.shared.mark_stopping();
        let mut process = lock(&self.process).take();
        if let Some(process) = process.as_mut() {
            process.kill();
        }
        self.shared.close_writer();
        self.shared.replies.close();
        if let Some(reaping) = &self.reaping {
            if let Some(id) = reaping.instance.take() {
                (reaping.reap)(&reaping.project, &reaping.container, &id);
            }
        }
        if let Some(mut process) = process {
            if !process.wait(EXIT_WAIT) {
                log::warn!("the harness adapter process did not exit within {EXIT_WAIT:?}");
            }
        }
        self.join_threads();
        self.shared.end(ExitInfo {
            exit_code: None,
            signal: None,
        });
    }

    fn join_threads(&self) {
        let threads: Vec<JoinHandle<()>> = lock(&self.threads).drain(..).collect();
        let started = Instant::now();
        for thread in threads {
            while !thread.is_finished() && started.elapsed() < JOIN_GRACE {
                std::thread::sleep(Duration::from_millis(5));
            }
            if thread.is_finished() {
                let _ = thread.join();
            }
        }
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        self.stop();
    }
}

fn reap_in_engine(project: &str, container: &str, id: &str) {
    let runtime = crate::runtime::detect_runtime();
    if let Err(e) = crate::session::reap_instance(&runtime, container, id) {
        log::error!("could not reap instance {id} in {container}: {e}");
    }
    crate::session::remove_current_session_id(crate::consts::data_dir(), project, id);
}

fn joined_text(blocks: &[WireContentBlock]) -> String {
    blocks
        .iter()
        .map(|WireContentBlock::Text { text }| text.as_str())
        .collect()
}

fn check_message(text: &str) -> Result<(), SessionError> {
    if text.trim().is_empty() || crate::slash::is_bare_slash(text) {
        return Err(SessionError::EmptyMessage);
    }
    if text.len() > MAX_USER_MESSAGE_BYTES {
        return Err(SessionError::MessageTooLarge {
            bytes: text.len(),
            limit: MAX_USER_MESSAGE_BYTES,
        });
    }
    Ok(())
}

fn control_chip(text: &str) -> Option<super::events::StreamEvent> {
    parse_control_command(text).map(
        |(command, argument)| super::events::StreamEvent::ControlChip {
            command: command.to_string(),
            argument: argument.to_string(),
            uuid: None,
        },
    )
}

fn operation_failure(outcome: Result<Reply, WaitError>) -> OperationError {
    match outcome {
        Ok(Reply::Failed(error)) => OperationError::from_wire(error),
        Ok(_) => OperationError::unexpected(),
        Err(WaitError::Closed) => OperationError::ended(),
        Err(WaitError::TimedOut) => OperationError::timed_out(),
    }
}

#[cfg(test)]
mod tests;
