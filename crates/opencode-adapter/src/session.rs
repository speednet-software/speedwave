use std::fs::File;
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;
use speedwave_harness_protocol::{
    decode_core_line, encode_adapter_line, parse_control_command, read_line, AdapterMessage,
    CommandInfo, CommandKind, ControlError, ControlResult, CoreMessage, Line, LineError, Operation,
    OperationError, OperationErrorCode, WireContentBlock, MAX_COMMANDS, MAX_LINE_BYTES,
    PROTOCOL_VERSION,
};

use crate::client::{Client, ClientError, CommandEntry, Outcome};
use crate::history::history_chunks;
use crate::llm_file::{parse_llm_file, LlmFile, LLM_FILE_ENV, MAX_LLM_FILE_BYTES};
use crate::messages::current_turn;
use crate::permission::Mode;
use crate::server::{Launch, Server};
use crate::server_config::server_config;
use crate::session_id::check_session_id;
use crate::stream::{spawn_stream, Reconnect, StreamItem, StreamTask};
use crate::turn::{Ending, Turn};
use speedwave_harness_protocol::TurnOrigin;

/// Log filter used when `RUST_LOG` is not set.
pub const DEFAULT_LOG_FILTER: &str = "info";
const OPENCODE_BINARY: &str = "/usr/local/bin/opencode";
const DEFAULT_HOME: &str = "/home/speedwave";
const READY_TIMEOUT: Duration = Duration::from_secs(90);
const CONNECT_WAIT: Duration = Duration::from_secs(10);
const TICK: Duration = Duration::from_millis(250);
const RECONCILE_INTERVAL: Duration = Duration::from_secs(1);
const CHANNEL_CAPACITY: usize = 1024;
const NO_SESSION: &str = "no session is running";
const NOT_SUPPORTED: &str = "OpenCode does not support this request";
const UNSENDABLE: &str = "Speedwave could not pass a message of OpenCode to the core";

/// Settings of one adapter process.
#[derive(Debug, Clone)]
pub struct Config {
    /// Path of the `opencode` binary.
    pub opencode_binary: PathBuf,
    /// Path of the provider file, from the environment variable `LLM_FILE_ENV`.
    pub llm_file: Option<PathBuf>,
    /// Home directory of the container user.
    pub home: String,
    /// How long the server may take to list its providers.
    pub ready_timeout: Duration,
    /// Backoff of the event stream.
    pub reconnect: Reconnect,
}

enum Event {
    Core(Line),
    CoreClosed,
    Stream { generation: u64, item: StreamItem },
}

struct Live {
    generation: u64,
    server: Server,
    client: Client,
    session: String,
    model: String,
    mode: Mode,
    file: LlmFile,
    turn: Turn,
    commands: Vec<CommandEntry>,
    degraded: bool,
    last_reconcile: Instant,
    stop: Arc<AtomicBool>,
}

struct StartRequest<'a> {
    model: Option<&'a str>,
    resume_session_id: Option<&'a str>,
    resume_at_message: Option<&'a str>,
    working_dir: &'a str,
    launch_args: &'a [String],
}

struct Adapter<W: Write> {
    config: Config,
    out: W,
    events: SyncSender<Event>,
    live: Option<Live>,
    generation: u64,
}

impl Config {
    /// Settings read from the container environment.
    pub fn in_container() -> Self {
        let home = std::env::var("HOME")
            .ok()
            .filter(|h| !h.is_empty())
            .unwrap_or_else(|| DEFAULT_HOME.to_string());
        Self {
            opencode_binary: PathBuf::from(OPENCODE_BINARY),
            llm_file: std::env::var_os(LLM_FILE_ENV)
                .filter(|p| !p.is_empty())
                .map(PathBuf::from),
            home,
            ready_timeout: READY_TIMEOUT,
            reconnect: Reconnect::default(),
        }
    }
}

/// Runs the adapter loop until the core closes its input.
pub fn run<R, W>(config: Config, input: R, output: W) -> io::Result<()>
where
    R: BufRead + Send + 'static,
    W: Write,
{
    let (events, inbox) = mpsc::sync_channel(CHANNEL_CAPACITY);
    spawn_core_reader(input, events.clone());
    let mut adapter = Adapter {
        config,
        out: output,
        events,
        live: None,
        generation: 0,
    };
    adapter.send(&AdapterMessage::Ready {
        protocol_version: PROTOCOL_VERSION,
    })?;
    let mut open = true;
    while open {
        match inbox.recv_timeout(TICK) {
            Ok(event) => open = adapter.handle(event)?,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => open = false,
        }
        adapter.tick()?;
    }
    adapter.shutdown()
}

fn spawn_core_reader<R: BufRead + Send + 'static>(mut input: R, events: SyncSender<Event>) {
    std::thread::spawn(move || {
        let mut reading = true;
        while reading {
            reading = match read_line(&mut input, MAX_LINE_BYTES) {
                Ok(Some(line)) => events.send(Event::Core(line)).is_ok(),
                Ok(None) => false,
                Err(error) => {
                    log::warn!("reading the core input failed: {}", error.kind());
                    false
                }
            };
        }
        let _ = events.send(Event::CoreClosed);
    });
}

impl<W: Write> Adapter<W> {
    fn handle(&mut self, event: Event) -> io::Result<bool> {
        let mut open = true;
        match event {
            Event::Core(line) => self.handle_core_line(line)?,
            Event::CoreClosed => open = false,
            Event::Stream { generation, item } => {
                if self
                    .live
                    .as_ref()
                    .is_some_and(|l| l.generation == generation)
                {
                    self.handle_stream(item)?;
                }
            }
        }
        Ok(open)
    }

    fn tick(&mut self) -> io::Result<()> {
        let exited = self.live.as_mut().and_then(|live| live.server.exited());
        let poll = self.live.as_ref().is_some_and(|live| {
            live.degraded
                && live.turn.is_open()
                && live.last_reconcile.elapsed() >= RECONCILE_INTERVAL
        });
        match exited {
            Some(status) => self.server_exited(status),
            None if poll => self.resync(),
            None => Ok(()),
        }
    }

    fn shutdown(&mut self) -> io::Result<()> {
        self.live = None;
        self.out.flush()
    }

    fn handle_core_line(&mut self, line: Line) -> io::Result<()> {
        match line {
            Line::Text(text) => match decode_core_line(&text) {
                Ok(message) => self.handle_core(message),
                Err(LineError::Empty) => Ok(()),
                Err(error) => self.reject(&error),
            },
            Line::TooLong(len) => self.reject(&LineError::TooLong { len }),
        }
    }

    fn reject(&mut self, error: &LineError) -> io::Result<()> {
        log::warn!("rejected a line from the core: {error}");
        self.fail(format!("rejected a line from the core: {error}"))
    }

    fn handle_core(&mut self, message: CoreMessage) -> io::Result<()> {
        match message {
            CoreMessage::StartSession {
                model,
                resume_session_id,
                resume_at_message,
                working_dir,
                launch_args,
                ..
            } => self.start(&StartRequest {
                model: model.as_deref(),
                resume_session_id: resume_session_id.as_deref(),
                resume_at_message: resume_at_message.as_deref(),
                working_dir: &working_dir,
                launch_args: &launch_args,
            }),
            CoreMessage::UserMessage { blocks } => self.user_message(&blocks),
            CoreMessage::InterruptTurn => self.interrupt(),
            CoreMessage::SetModel { request_id, model } => self.set_model(request_id, &model),
            CoreMessage::SetEffort { request_id, .. }
            | CoreMessage::ControlQuery { request_id, .. }
            | CoreMessage::GenerateTitle { request_id, .. } => self.unsupported(request_id),
            CoreMessage::AnswerQuestion { .. } | CoreMessage::AnswerPermission { .. } => {
                self.fail("OpenCode has nothing waiting for an answer of the core".to_string())
            }
            CoreMessage::ListCommands {
                request_id,
                refresh,
            } => self.list_commands(request_id, refresh),
            CoreMessage::ExportHistory {
                request_id,
                session_id,
            } => self.export_history(request_id, &session_id),
            CoreMessage::CurrentSessionId { request_id } => self.current_session(request_id),
        }
    }

    fn start(&mut self, request: &StartRequest<'_>) -> io::Result<()> {
        match self.begin(request) {
            Ok((live, commands)) => {
                let init = AdapterMessage::SessionInit {
                    model: live.model.clone(),
                    session_id: Some(live.session.clone()),
                    slash_commands: Some(commands),
                };
                self.live = Some(live);
                log::info!("the OpenCode session started");
                self.send(&init)
            }
            Err(message) => {
                let still_running = self.live.is_some();
                log::error!("{message}");
                self.fail(message)?;
                if still_running {
                    Ok(())
                } else {
                    self.send(&AdapterMessage::SessionEnded {
                        exit_code: None,
                        signal: None,
                    })
                }
            }
        }
    }

    fn begin(&mut self, request: &StartRequest<'_>) -> Result<(Live, Vec<CommandInfo>), String> {
        if self.live.is_some() {
            return Err("a session is already running".to_string());
        }
        let mode = Mode::from_launch_args(request.launch_args).map_err(|e| e.to_string())?;
        if request.resume_at_message.is_some() {
            return Err("OpenCode cannot resume from a message".to_string());
        }
        if let Some(id) = request.resume_session_id {
            check_session_id(id).map_err(|e| e.to_string())?;
        }
        let file = self.read_llm_file()?;
        let (provider, model, context) = pick_model(&file, request.model)?;
        let config = server_config(&file, mode);
        let launch = Launch {
            binary: &self.config.opencode_binary,
            working_dir: Path::new(request.working_dir),
            home: &self.config.home,
            config: &config,
            expected_providers: file.providers.iter().map(|p| p.name.clone()).collect(),
            ready_timeout: self.config.ready_timeout,
        };
        let (server, client) = Server::start(&launch).map_err(|e| e.to_string())?;
        self.generation += 1;
        let stop = Arc::new(AtomicBool::new(false));
        self.watch_events(&client, &stop)?;
        let session = open_session(&client, request, &provider, &model)?;
        let commands = client.commands().unwrap_or_default();
        let infos = command_infos(&commands);
        let live = Live {
            generation: self.generation,
            server,
            client,
            session,
            model: model.clone(),
            mode,
            file,
            turn: Turn::new(model, context),
            commands,
            degraded: false,
            last_reconcile: Instant::now(),
            stop,
        };
        Ok((live, infos))
    }

    fn read_llm_file(&self) -> Result<LlmFile, String> {
        let path = self
            .config
            .llm_file
            .as_deref()
            .ok_or_else(|| format!("{LLM_FILE_ENV} is not set"))?;
        let mut text = String::new();
        File::open(path)
            .and_then(|file| {
                file.take(MAX_LLM_FILE_BYTES as u64 + 1)
                    .read_to_string(&mut text)
            })
            .map_err(|error| format!("could not read the provider file: {}", error.kind()))?;
        parse_llm_file(&text).map_err(|error| error.to_string())
    }

    fn watch_events(&self, client: &Client, stop: &Arc<AtomicBool>) -> Result<(), String> {
        let (connected, ready) = mpsc::sync_channel(1);
        let events = self.events.clone();
        let generation = self.generation;
        spawn_stream(
            StreamTask {
                client: client.clone(),
                backoff: self.config.reconnect,
                stop: Arc::clone(stop),
            },
            connected,
            move |item| events.send(Event::Stream { generation, item }).is_ok(),
        );
        ready
            .recv_timeout(CONNECT_WAIT)
            .map_err(|_| "could not open the event stream of OpenCode".to_string())
    }

    fn user_message(&mut self, blocks: &[WireContentBlock]) -> io::Result<()> {
        let text = blocks
            .iter()
            .map(|WireContentBlock::Text { text }| text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let typed = parse_control_command(&text)
            .filter(|(command, _)| *command == "model")
            .map(|(_, argument)| argument.to_string());
        let began = self.live.as_mut().map(|live| {
            let began = !live.turn.is_open();
            if began {
                live.turn.start();
            }
            began
        });
        match (began, typed) {
            (None, _) => self.fail_turn(NO_SESSION.to_string()),
            (Some(began), Some(argument)) => self.typed_model(&argument, began),
            (Some(began), None) => self.send_prompt(&text, began),
        }
    }

    fn send_prompt(&mut self, text: &str, began: bool) -> io::Result<()> {
        let result = self.live.as_mut().map(|live| deliver_prompt(live, text));
        match result {
            Some(Ok(())) if began => self.send(&AdapterMessage::TurnStarted {
                origin: TurnOrigin::User,
            }),
            Some(Err(error)) => {
                if let Some(live) = self.live.as_mut().filter(|_| began) {
                    live.turn.end(&live.session, Ending::Interrupted);
                }
                self.fail_turn(format!(
                    "OpenCode did not accept the message: {}",
                    describe(error)
                ))
            }
            _ => Ok(()),
        }
    }

    fn typed_model(&mut self, argument: &str, began: bool) -> io::Result<()> {
        let refused = self.switch_model(argument).err();
        let mut out = Vec::new();
        if began {
            out.push(AdapterMessage::TurnStarted {
                origin: TurnOrigin::User,
            });
        }
        if let Some(reason) = refused {
            out.push(AdapterMessage::ModelCommandRefused { reason });
        }
        if let Some(live) = self.live.as_mut() {
            out.extend(live.turn.end(&live.session, Ending::Succeeded));
        }
        self.send_all(out)
    }

    fn interrupt(&mut self) -> io::Result<()> {
        let result = match self.live.as_ref() {
            Some(live) => live.client.interrupt(&live.session).map_err(describe),
            None => Err(NO_SESSION),
        };
        match result {
            Ok(()) => Ok(()),
            Err(reason) => self.fail(format!("could not interrupt OpenCode: {reason}")),
        }
    }

    fn set_model(&mut self, request_id: String, model: &str) -> io::Result<()> {
        let result = match self.switch_model(model) {
            Ok(()) => ControlResult::Success { value: json!({}) },
            Err(message) => ControlResult::Failure {
                error: ControlError::Rejected { message },
            },
        };
        self.send(&AdapterMessage::ControlReply { request_id, result })
    }

    fn switch_model(&mut self, model: &str) -> Result<(), String> {
        let live = self.live.as_mut().ok_or(NO_SESSION)?;
        let (provider, entry) = live
            .file
            .find_model(model)
            .map(|(p, m)| (p.name.clone(), m.clone()))
            .ok_or_else(|| "this model is not in the list of OpenCode".to_string())?;
        live.client
            .set_model(&live.session, &provider, &entry.id)
            .map_err(|error| format!("OpenCode refused the model: {}", describe(error)))?;
        live.model.clone_from(&entry.id);
        live.turn.set_model(entry.id, Some(entry.context_window));
        Ok(())
    }

    fn unsupported(&mut self, request_id: String) -> io::Result<()> {
        self.send(&AdapterMessage::ControlReply {
            request_id,
            result: ControlResult::Failure {
                error: ControlError::Rejected {
                    message: NOT_SUPPORTED.to_string(),
                },
            },
        })
    }

    fn list_commands(&mut self, request_id: String, refresh: bool) -> io::Result<()> {
        let result = match self.live.as_mut() {
            None => Err(operation_error(OperationErrorCode::NoSession, NO_SESSION)),
            Some(live) => {
                let refreshed = if refresh {
                    live.client.commands().map(|c| live.commands = c)
                } else {
                    Ok(())
                };
                refreshed
                    .map(|()| command_infos(&live.commands))
                    .map_err(|error| failed_operation(error, "could not list the commands"))
            }
        };
        match result {
            Ok(commands) => self.send(&AdapterMessage::CommandList {
                request_id,
                commands,
            }),
            Err(error) => self.operation_failed(request_id, Operation::ListCommands, error),
        }
    }

    fn export_history(&mut self, request_id: String, session_id: &str) -> io::Result<()> {
        let result = match self.live.as_ref() {
            None => Err(operation_error(OperationErrorCode::NoSession, NO_SESSION)),
            Some(_) if check_session_id(session_id).is_err() => Err(operation_error(
                OperationErrorCode::InvalidRequest,
                "the session id is not valid",
            )),
            Some(live) => live
                .client
                .messages(session_id)
                .map_err(|error| failed_operation(error, "could not read the conversation")),
        };
        match result {
            Ok(messages) => self.send_history(request_id, &messages),
            Err(error) => self.operation_failed(request_id, Operation::ExportHistory, error),
        }
    }

    fn send_history(
        &mut self,
        request_id: String,
        messages: &[crate::messages::Message],
    ) -> io::Result<()> {
        let chunks = history_chunks(messages);
        let total = chunks.len();
        for (index, messages) in chunks.into_iter().enumerate() {
            self.send(&AdapterMessage::HistoryChunk {
                request_id: request_id.clone(),
                messages,
                last: index + 1 == total,
            })?;
        }
        Ok(())
    }

    fn current_session(&mut self, request_id: String) -> io::Result<()> {
        match self.live.as_ref().map(|live| live.session.clone()) {
            Some(session) => self.send(&AdapterMessage::CurrentSession {
                request_id,
                session_id: Some(session),
            }),
            None => self.operation_failed(
                request_id,
                Operation::CurrentSessionId,
                operation_error(OperationErrorCode::NoSession, NO_SESSION),
            ),
        }
    }

    fn operation_failed(
        &mut self,
        request_id: String,
        operation: Operation,
        error: OperationError,
    ) -> io::Result<()> {
        self.send(&AdapterMessage::OperationFailed {
            request_id,
            operation,
            error,
        })
    }

    fn handle_stream(&mut self, item: StreamItem) -> io::Result<()> {
        match item {
            StreamItem::Event(event) => self.server_event(&event),
            StreamItem::Reconnected => self.mark_degraded_and_resync(),
            StreamItem::Oversize => {
                log::warn!("skipped an event of OpenCode over the size limit");
                self.mark_degraded_and_resync()
            }
            StreamItem::Lost => self.stream_lost(),
        }
    }

    fn server_event(&mut self, event: &crate::events::ServerEvent) -> io::Result<()> {
        use crate::events::ServerEvent as E;
        let Some(live) = self.live.as_mut() else {
            return Ok(());
        };
        if event.session() != live.session {
            return Ok(());
        }
        match event {
            E::PermissionAsked { id, action, .. } => self.answer_permission(id, action),
            E::ExecutionSucceeded { .. } => self.finish(Ending::Succeeded),
            E::Idle { .. } if live.turn.is_active() => self.finish(Ending::Succeeded),
            E::Idle { .. } => Ok(()),
            E::ExecutionFailed { error, .. } => self.finish(Ending::Failed(error.clone())),
            E::ExecutionInterrupted { .. } => self.finish(Ending::Interrupted),
            content => {
                let out = live.turn.event(content);
                self.send_all(out)
            }
        }
    }

    fn answer_permission(&mut self, request: &str, action: &str) -> io::Result<()> {
        let Some(live) = self.live.as_ref() else {
            return Ok(());
        };
        let reply = live.mode.reply_to_ask(action);
        let answered = live
            .client
            .reply_permission(&live.session, request, reply.decision());
        match answered {
            Ok(()) => Ok(()),
            Err(error) => self.fail(format!(
                "could not answer a permission request of OpenCode: {}",
                describe(error)
            )),
        }
    }

    fn finish(&mut self, ending: Ending) -> io::Result<()> {
        let Some(live) = self.live.as_ref() else {
            return Ok(());
        };
        if !live.turn.is_open() {
            return Ok(());
        }
        if live.degraded {
            self.sync_content()?;
        }
        let out = match self.live.as_mut() {
            Some(live) => {
                live.degraded = false;
                live.turn.end(&live.session, ending)
            }
            None => Vec::new(),
        };
        self.send_all(out)
    }

    fn mark_degraded_and_resync(&mut self) -> io::Result<()> {
        let open = self.live.as_ref().is_some_and(|live| live.turn.is_open());
        if !open {
            return Ok(());
        }
        if let Some(live) = self.live.as_mut() {
            live.degraded = true;
        }
        self.resync()
    }

    fn resync(&mut self) -> io::Result<()> {
        self.sync_content()?;
        let state = self
            .live
            .as_ref()
            .map(|live| live.client.session_state(&live.session));
        let ending = match state {
            Some(Ok(state)) if !state.busy => Some(match state.outcome {
                Some(Outcome::Failed) => Ending::Failed(None),
                Some(Outcome::Interrupted) => Ending::Interrupted,
                _ => Ending::Succeeded,
            }),
            _ => None,
        };
        match ending {
            Some(ending) => self.finish(ending),
            None => Ok(()),
        }
    }

    fn sync_content(&mut self) -> io::Result<()> {
        let Some(live) = self.live.as_mut() else {
            return Ok(());
        };
        live.last_reconcile = Instant::now();
        let out = match live.client.messages(&live.session) {
            Ok(messages) => live.turn.reconcile(&current_turn(&messages)),
            Err(error) => {
                log::warn!(
                    "could not read the conversation of OpenCode: {}",
                    describe(error)
                );
                Vec::new()
            }
        };
        self.send_all(out)
    }

    fn stream_lost(&mut self) -> io::Result<()> {
        let turn_open = self.live.as_ref().is_some_and(|live| live.turn.is_open());
        if turn_open {
            self.fail_turn("the event stream of OpenCode was lost".to_string())?;
        }
        self.live = None;
        self.send(&AdapterMessage::SessionEnded {
            exit_code: None,
            signal: None,
        })
    }

    fn server_exited(&mut self, status: ExitStatus) -> io::Result<()> {
        let turn_open = self.live.as_ref().is_some_and(|live| live.turn.is_open());
        self.live = None;
        if turn_open {
            self.fail_turn("OpenCode stopped during the turn".to_string())?;
        }
        self.send(&AdapterMessage::SessionEnded {
            exit_code: status.code(),
            signal: signal_of(&status),
        })
    }

    fn fail(&mut self, content: String) -> io::Result<()> {
        self.send(&AdapterMessage::Error {
            content,
            turn_ended: false,
            kind: None,
            response_ids: Vec::new(),
        })
    }

    fn fail_turn(&mut self, content: String) -> io::Result<()> {
        self.send(&AdapterMessage::Error {
            content,
            turn_ended: true,
            kind: None,
            response_ids: Vec::new(),
        })
    }

    fn send_all(&mut self, messages: Vec<AdapterMessage>) -> io::Result<()> {
        messages.iter().try_for_each(|message| self.send(message))
    }

    fn send(&mut self, message: &AdapterMessage) -> io::Result<()> {
        if !self.deliver(message)? {
            let turn_ended = self.live.as_ref().is_some_and(|live| live.turn.is_open());
            self.deliver(&AdapterMessage::Error {
                content: UNSENDABLE.to_string(),
                turn_ended,
                kind: None,
                response_ids: Vec::new(),
            })?;
        }
        Ok(())
    }

    fn deliver(&mut self, message: &AdapterMessage) -> io::Result<bool> {
        match encode_adapter_line(message) {
            Ok(line) => {
                self.out.write_all(line.as_bytes())?;
                self.out.flush()?;
                Ok(true)
            }
            Err(error) => {
                log::warn!("the protocol rejects a message of the adapter: {error}");
                Ok(false)
            }
        }
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.server.kill();
    }
}

fn pick_model(
    file: &LlmFile,
    wanted: Option<&str>,
) -> Result<(String, String, Option<u64>), String> {
    let found = match wanted {
        Some(id) => file.find_model(id),
        None => file.first_model(),
    };
    found
        .map(|(provider, model)| {
            (
                provider.name.clone(),
                model.id.clone(),
                Some(model.context_window),
            )
        })
        .ok_or_else(|| "this model is not in the list of OpenCode".to_string())
}

fn open_session(
    client: &Client,
    request: &StartRequest<'_>,
    provider: &str,
    model: &str,
) -> Result<String, String> {
    let session = match request.resume_session_id {
        Some(id) => client
            .session_state(id)
            .map(|_| id.to_string())
            .and_then(|id| client.set_model(&id, provider, model).map(|()| id)),
        None => client.create_session(request.working_dir, Some((provider, model))),
    };
    session.map_err(|error| format!("could not open the OpenCode session: {}", describe(error)))
}

fn deliver_prompt(live: &mut Live, text: &str) -> Result<(), ClientError> {
    let command = text.strip_prefix('/').and_then(|rest| {
        let (name, arguments) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        live.commands
            .iter()
            .any(|entry| entry.name == name)
            .then(|| (name.to_string(), arguments.trim().to_string()))
    });
    match command {
        Some((name, arguments)) => live.client.run_command(&live.session, &name, &arguments),
        None => live.client.prompt(&live.session, text),
    }
}

fn command_infos(commands: &[CommandEntry]) -> Vec<CommandInfo> {
    commands
        .iter()
        .take(MAX_COMMANDS)
        .map(|entry| CommandInfo {
            name: entry.name.clone(),
            description: entry.description.clone(),
            argument_hint: None,
            kind: CommandKind::Command,
            plugin: None,
        })
        .collect()
}

fn describe(error: ClientError) -> &'static str {
    match error {
        ClientError::Unauthorized => "the server rejected the credentials",
        ClientError::NotFound => "the server does not know it",
        ClientError::Status(_) => "the server answered with an error",
        ClientError::Transport => "the server did not answer",
        ClientError::TooLarge => "the answer was too large",
        ClientError::Malformed => "the answer was not understood",
        ClientError::Refused => "the request was refused before it was sent",
    }
}

fn operation_error(code: OperationErrorCode, message: &str) -> OperationError {
    OperationError {
        code,
        message: message.to_string(),
    }
}

fn failed_operation(error: ClientError, message: &str) -> OperationError {
    let code = match error {
        ClientError::NotFound => OperationErrorCode::NotFound,
        ClientError::Refused => OperationErrorCode::InvalidRequest,
        ClientError::Transport => OperationErrorCode::Timeout,
        _ => OperationErrorCode::Unavailable,
    };
    operation_error(code, message)
}

#[cfg(unix)]
fn signal_of(status: &ExitStatus) -> Option<i32> {
    use std::os::unix::process::ExitStatusExt;
    status.signal()
}

#[cfg(not(unix))]
fn signal_of(_status: &ExitStatus) -> Option<i32> {
    None
}
