use crate::launch::{plan, Launch};
use crate::mapper::Mapper;
use crate::mode::Mode;
use crate::operations;
use crate::rpc::{
    classify, initialize_params, initialized, interrupt_params, open_method, open_params, request,
    turn_start_params, Incoming, OpenThread, Turn,
};
use crate::server_requests::{Outcome, ServerRequests};
use crate::stderr::spawn_forwarder;
use serde_json::{json, Value};
use speedwave_harness_protocol::{
    decode_core_line, encode_adapter_line, read_line, AdapterMessage, ControlError, ControlResult,
    CoreMessage, HistoryMessage, Line, LineError, Operation, OperationError, OperationErrorCode,
    WireContentBlock, MAX_HISTORY_MESSAGES, MAX_LINE_BYTES, PROTOCOL_VERSION,
};
use std::collections::{HashMap, VecDeque};
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

/// The log filter of the adapter binary when `RUST_LOG` is not set.
pub const DEFAULT_LOG_FILTER: &str = "info";
const CODEX_BINARY: &str = "/usr/local/bin/codex";
const CODEX_LINE_LIMIT: usize = 64 * 1024 * 1024;
const IDLE_WAIT: Duration = Duration::from_secs(3600);
const STARTUP_TIMEOUT: Duration = Duration::from_secs(60);
const NO_SESSION: &str = "no session is running";
const UNSUPPORTED_CONTROL: &str = "the Codex adapter does not answer this control request";
const UNSENDABLE: &str = "Speedwave could not pass a message of Codex to the core";
const MAX_REFUSAL_BYTES: usize = 1024;

/// What the adapter needs to know about its surroundings.
#[derive(Debug, Clone)]
pub struct Config {
    /// The `codex` executable.
    pub codex_binary: PathBuf,
    /// How long `initialize` and the thread start may take before the session fails.
    pub startup_timeout: Duration,
}

impl Config {
    /// The configuration inside the harness container.
    pub fn in_container() -> Self {
        Self {
            codex_binary: PathBuf::from(CODEX_BINARY),
            startup_timeout: STARTUP_TIMEOUT,
        }
    }
}

enum Event {
    Core(Line),
    CoreClosed,
    Codex { generation: u64, line: Line },
    CodexClosed { generation: u64 },
}

enum Pending {
    Initialize,
    OpenThread,
    StartTurn,
    Interrupt,
}

struct Live {
    generation: u64,
    child: Child,
    stdin: ChildStdin,
}

struct Spawned {
    child: Child,
    stdin: ChildStdin,
    stdout: ChildStdout,
    stderr: ChildStderr,
}

struct Adapter<W: Write> {
    config: Config,
    out: W,
    events: Sender<Event>,
    live: Option<Live>,
    generation: u64,
    next_id: u64,
    pending: HashMap<u64, Pending>,
    mapper: Mapper,
    requests: ServerRequests,
    mode: Mode,
    opening: Option<OpenThread>,
    deadline: Option<Instant>,
    ready: bool,
    queue: VecDeque<String>,
    model: Option<String>,
    effort: Option<String>,
}

/// Runs the adapter: writes `ready`, then serves the messages of the core on `input` until it closes.
pub fn run<R, W>(config: Config, input: R, output: W) -> io::Result<()>
where
    R: BufRead + Send + 'static,
    W: Write,
{
    let (events, inbox) = mpsc::channel();
    spawn_core_reader(input, events.clone());
    let mut adapter = Adapter::new(config, output, events);
    adapter.send(&AdapterMessage::Ready {
        protocol_version: PROTOCOL_VERSION,
    })?;
    let mut open = true;
    while open {
        let wait = adapter
            .deadline
            .map_or(IDLE_WAIT, |d| d.saturating_duration_since(Instant::now()));
        match inbox.recv_timeout(wait) {
            Ok(event) => open = adapter.handle(event)?,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => open = false,
        }
        adapter.expire()?;
        adapter.pump()?;
    }
    adapter.shutdown()
}

fn spawn_core_reader<R: BufRead + Send + 'static>(mut input: R, events: Sender<Event>) {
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
    fn new(config: Config, out: W, events: Sender<Event>) -> Self {
        Self {
            config,
            out,
            events,
            live: None,
            generation: 0,
            next_id: 0,
            pending: HashMap::new(),
            mapper: Mapper::default(),
            requests: ServerRequests::default(),
            mode: Mode::Normal,
            opening: None,
            deadline: None,
            ready: false,
            queue: VecDeque::new(),
            model: None,
            effort: None,
        }
    }

    fn handle(&mut self, event: Event) -> io::Result<bool> {
        let mut open = true;
        match event {
            Event::Core(line) => self.handle_core_line(line)?,
            Event::CoreClosed => open = false,
            Event::Codex { generation, line } => {
                if self.is_current(generation) {
                    self.handle_codex_line(line)?;
                }
            }
            Event::CodexClosed { generation } => {
                if self.is_current(generation) {
                    self.handle_exit()?;
                }
            }
        }
        Ok(open)
    }

    fn is_current(&self, generation: u64) -> bool {
        self.live
            .as_ref()
            .is_some_and(|l| l.generation == generation)
    }

    fn expire(&mut self) -> io::Result<()> {
        if self.deadline.is_some_and(|d| d <= Instant::now()) {
            self.startup_failed("Codex did not answer in time".to_string())?;
        }
        Ok(())
    }

    fn pump(&mut self) -> io::Result<()> {
        if self.ready && !self.mapper.is_open() {
            if let Some(text) = self.queue.pop_front() {
                self.start_turn(&text)?;
            }
        }
        Ok(())
    }

    fn shutdown(&mut self) -> io::Result<()> {
        self.kill_live();
        self.out.flush()
    }

    fn kill_live(&mut self) -> Option<io::Result<ExitStatus>> {
        let mut live = self.live.take()?;
        drop(live.stdin);
        let _ = live.child.kill();
        Some(live.child.wait())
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
                effort,
                resume_session_id,
                resume_at_message,
                working_dir,
                launch_args,
                launch_settings,
                resume_snapshot: _,
            } => self.start(
                Start {
                    model,
                    effort,
                    resume_session_id,
                    resume_at_message,
                    working_dir,
                },
                &launch_args,
                launch_settings.as_deref(),
            ),
            CoreMessage::UserMessage { blocks } => self.user_message(&blocks),
            CoreMessage::InterruptTurn => self.interrupt(),
            CoreMessage::SetModel { request_id, model } => {
                self.set_preference(request_id, |a| &mut a.model, "model", model)
            }
            CoreMessage::SetEffort { request_id, level } => {
                self.set_preference(request_id, |a| &mut a.effort, "level", level)
            }
            CoreMessage::ControlQuery { request_id, .. }
            | CoreMessage::GenerateTitle { request_id, .. } => self.reply(
                request_id,
                ControlResult::Failure {
                    error: ControlError::Rejected {
                        message: UNSUPPORTED_CONTROL.to_string(),
                    },
                },
            ),
            CoreMessage::AnswerQuestion {
                tool_id,
                question_index,
                answer,
            } => self.answer_question(&tool_id, question_index, &answer),
            CoreMessage::AnswerPermission { request_id, .. } => {
                self.fail(format!("no pending permission request {request_id}"))
            }
            CoreMessage::ListCommands { request_id, .. } => match operations::list_commands() {
                Ok(commands) => self.send(&AdapterMessage::CommandList {
                    request_id,
                    commands,
                }),
                Err(error) => self.operation_failed(request_id, Operation::ListCommands, error),
            },
            CoreMessage::ExportHistory {
                request_id,
                session_id,
            } => match operations::export_history(&session_id) {
                Ok(messages) => self.send_history(request_id, messages),
                Err(error) => self.operation_failed(request_id, Operation::ExportHistory, error),
            },
            CoreMessage::CurrentSessionId { request_id } => self.current_session(request_id),
        }
    }

    fn start(
        &mut self,
        start: Start,
        launch_args: &[String],
        launch_settings: Option<&str>,
    ) -> io::Result<()> {
        if self.live.is_some() {
            return self.fail("a session is already running".to_string());
        }
        match self.begin(start, launch_args, launch_settings) {
            Ok(()) => Ok(()),
            Err(message) => {
                self.fail(message)?;
                self.send(&AdapterMessage::SessionEnded {
                    exit_code: None,
                    signal: None,
                })
            }
        }
    }

    fn begin(
        &mut self,
        start: Start,
        launch_args: &[String],
        launch_settings: Option<&str>,
    ) -> Result<(), String> {
        if start.resume_at_message.is_some() {
            return Err("Codex cannot resume a conversation at a message".to_string());
        }
        let Launch { mode, config } = plan(launch_args, launch_settings)
            .map_err(|error| format!("refused to start the session: {error}"))?;
        let spawned = self.spawn_codex(&start.working_dir)?;
        self.attach(spawned);
        self.mode = mode;
        self.model.clone_from(&start.model);
        self.effort = start.effort;
        self.opening = Some(OpenThread {
            cwd: start.working_dir,
            model: start.model,
            resume: start.resume_session_id,
            mode,
            config,
        });
        self.call(Pending::Initialize, "initialize", initialize_params())
            .map_err(|error| format!("could not write to codex: {error}"))?;
        self.deadline = Some(Instant::now() + self.config.startup_timeout);
        Ok(())
    }

    fn spawn_codex(&self, working_dir: &str) -> Result<Spawned, String> {
        // SSOT-allow: the adapter is a standalone crate in the harness container and cannot use the runtime's spawn helpers.
        let mut child = Command::new(&self.config.codex_binary)
            .arg("app-server")
            .current_dir(working_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| {
                log::error!("could not start codex: {}", error.kind());
                format!("could not start codex: {}", error.kind())
            })?;
        match (child.stdin.take(), child.stdout.take(), child.stderr.take()) {
            (Some(stdin), Some(stdout), Some(stderr)) => Ok(Spawned {
                child,
                stdin,
                stdout,
                stderr,
            }),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                Err("could not open the pipes of codex".to_string())
            }
        }
    }

    fn attach(&mut self, spawned: Spawned) {
        self.generation += 1;
        spawn_codex_reader(spawned.stdout, self.generation, self.events.clone());
        spawn_forwarder(spawned.stderr);
        self.pending.clear();
        self.requests.clear();
        self.queue.clear();
        self.mapper.unbind();
        self.ready = false;
        self.live = Some(Live {
            generation: self.generation,
            child: spawned.child,
            stdin: spawned.stdin,
        });
    }

    fn startup_failed(&mut self, message: String) -> io::Result<()> {
        self.deadline = None;
        self.fail(message)?;
        let status = self.kill_live();
        self.end_session(status)
    }

    fn handle_exit(&mut self) -> io::Result<()> {
        let status = self.live.take().map(|mut live| {
            drop(live.stdin);
            live.child.wait()
        });
        self.end_session(status)
    }

    fn end_session(&mut self, status: Option<io::Result<ExitStatus>>) -> io::Result<()> {
        self.deadline = None;
        self.ready = false;
        self.opening = None;
        self.pending.clear();
        self.requests.clear();
        self.queue.clear();
        self.mapper.unbind();
        let (exit_code, signal) = exit_parts(status);
        self.send(&AdapterMessage::SessionEnded { exit_code, signal })
    }

    fn call(&mut self, kind: Pending, method: &str, params: Value) -> io::Result<()> {
        self.next_id += 1;
        let id = self.next_id;
        self.pending.insert(id, kind);
        let written = self.write_codex(&request(id, method, params));
        if written.is_err() {
            self.pending.remove(&id);
        }
        written
    }

    fn write_codex(&mut self, payload: &Value) -> io::Result<()> {
        let Some(live) = self.live.as_mut() else {
            return Err(io::Error::new(io::ErrorKind::NotConnected, NO_SESSION));
        };
        writeln!(live.stdin, "{payload}")?;
        live.stdin.flush()
    }

    fn user_message(&mut self, blocks: &[WireContentBlock]) -> io::Result<()> {
        if self.live.is_none() {
            return self.fail_turn(NO_SESSION.to_string());
        }
        let text = blocks
            .iter()
            .map(|WireContentBlock::Text { text }| text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        self.queue.push_back(text);
        Ok(())
    }

    fn start_turn(&mut self, text: &str) -> io::Result<()> {
        let Some(thread_id) = self.mapper.thread_id().map(str::to_string) else {
            return self.fail_turn(NO_SESSION.to_string());
        };
        let params = turn_start_params(&Turn {
            thread_id: &thread_id,
            text,
            model: self.model.as_deref(),
            effort: self.effort.as_deref(),
            mode: self.mode,
        });
        self.mapper.begin_turn();
        match self.call(Pending::StartTurn, "turn/start", params) {
            Ok(()) => Ok(()),
            Err(error) => {
                self.mapper.abandon();
                self.fail_turn(format!("could not write to codex: {error}"))
            }
        }
    }

    fn interrupt(&mut self) -> io::Result<()> {
        if !self.mapper.is_open() {
            return Ok(());
        }
        if self.mapper.turn_id().is_none() {
            self.mapper.defer_interrupt();
            return Ok(());
        }
        self.write_interrupt()
    }

    fn write_interrupt(&mut self) -> io::Result<()> {
        let (Some(thread), Some(turn)) = (self.mapper.thread_id(), self.mapper.turn_id()) else {
            return Ok(());
        };
        let params = interrupt_params(thread, turn);
        match self.call(Pending::Interrupt, "turn/interrupt", params) {
            Ok(()) => Ok(()),
            Err(error) => self.fail(format!("could not write to codex: {error}")),
        }
    }

    fn abandon_turn(&mut self) -> bool {
        let interrupt = match (self.mapper.thread_id(), self.mapper.turn_id()) {
            (Some(thread), Some(turn)) => Some(interrupt_params(thread, turn)),
            _ => None,
        };
        let was_open = self.mapper.abandon();
        if let (true, Some(params)) = (was_open, interrupt) {
            let _ = self.call(Pending::Interrupt, "turn/interrupt", params);
        }
        was_open
    }

    fn set_preference(
        &mut self,
        request_id: String,
        slot: fn(&mut Self) -> &mut Option<String>,
        key: &str,
        value: String,
    ) -> io::Result<()> {
        let result = if self.live.is_some() {
            *slot(self) = Some(value.clone());
            ControlResult::Success {
                value: json!({ key: value }),
            }
        } else {
            ControlResult::Failure {
                error: ControlError::Write {
                    message: NO_SESSION.to_string(),
                },
            }
        };
        self.reply(request_id, result)
    }

    fn answer_question(
        &mut self,
        tool_id: &str,
        question_index: usize,
        answer: &str,
    ) -> io::Result<()> {
        match self.requests.answer(tool_id, question_index, answer) {
            Ok(None) => Ok(()),
            Ok(Some(response)) => match self.write_codex(&response) {
                Ok(()) => Ok(()),
                Err(error) => self.fail(format!("could not write the answer to codex: {error}")),
            },
            Err(message) => self.fail(message),
        }
    }

    fn current_session(&mut self, request_id: String) -> io::Result<()> {
        match self.mapper.thread_id().map(str::to_string) {
            Some(id) => self.send(&AdapterMessage::CurrentSession {
                request_id,
                session_id: Some(id),
            }),
            None => {
                let error = OperationError {
                    code: OperationErrorCode::NoSession,
                    message: NO_SESSION.to_string(),
                };
                self.operation_failed(request_id, Operation::CurrentSessionId, error)
            }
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

    fn send_history(
        &mut self,
        request_id: String,
        messages: Vec<HistoryMessage>,
    ) -> io::Result<()> {
        let mut chunks: Vec<Vec<HistoryMessage>> = messages
            .chunks(MAX_HISTORY_MESSAGES)
            .map(<[HistoryMessage]>::to_vec)
            .collect();
        if chunks.is_empty() {
            chunks.push(Vec::new());
        }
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

    fn handle_codex_line(&mut self, line: Line) -> io::Result<()> {
        let Line::Text(text) = line else {
            log::warn!("skipped a codex line over the size limit");
            if self.abandon_turn() {
                return self.fail_turn("Codex sent a line over the size limit".to_string());
            }
            return Ok(());
        };
        let Ok(parsed) = serde_json::from_str::<Value>(&text) else {
            log::warn!(
                "skipped a codex line that is not JSON, {} bytes",
                text.len()
            );
            return Ok(());
        };
        match classify(parsed) {
            Some(Incoming::Response { id, outcome }) => self.handle_response(id, outcome),
            Some(Incoming::Request { id, method, params }) => {
                self.handle_server_request(id, &method, &params)
            }
            Some(Incoming::Notification { method, params }) => {
                self.handle_notification(&method, &params)
            }
            None => {
                log::warn!("skipped a codex line of an unknown shape");
                Ok(())
            }
        }
    }

    fn handle_notification(&mut self, method: &str, params: &Value) -> io::Result<()> {
        if method == "serverRequest/resolved" {
            self.requests.resolved(&params["requestId"]);
            return Ok(());
        }
        for message in self.mapper.on_notification(method, params) {
            self.send(&message)?;
        }
        Ok(())
    }

    fn handle_server_request(&mut self, id: Value, method: &str, params: &Value) -> io::Result<()> {
        match self.requests.handle(id, method, params, self.mode) {
            Outcome::Write(response) => self.write_or_fail(&response),
            Outcome::Ask {
                message,
                tool_id,
                rejection,
            } => {
                if !self.deliver(&message)? {
                    self.requests.forget(&tool_id);
                    self.write_or_fail(&rejection)?;
                }
                Ok(())
            }
        }
    }

    fn write_or_fail(&mut self, payload: &Value) -> io::Result<()> {
        match self.write_codex(payload) {
            Ok(()) => Ok(()),
            Err(error) => self.fail(format!("could not write to codex: {error}")),
        }
    }

    fn handle_response(&mut self, id: u64, outcome: Result<Value, String>) -> io::Result<()> {
        let Some(kind) = self.pending.remove(&id) else {
            return Ok(());
        };
        match (kind, outcome) {
            (Pending::Interrupt, _) => Ok(()),
            (Pending::Initialize, Ok(_)) => self.open_thread(),
            (Pending::OpenThread, Ok(result)) => self.thread_opened(&result),
            (Pending::StartTurn, Ok(result)) => self.turn_started(&result),
            (Pending::StartTurn, Err(message)) => {
                self.abandon_turn();
                self.fail_turn(refusal("Codex refused the turn", &message))
            }
            (Pending::Initialize | Pending::OpenThread, Err(message)) => {
                self.startup_failed(refusal("Codex refused to start the session", &message))
            }
        }
    }

    fn open_thread(&mut self) -> io::Result<()> {
        let Some(open) = self.opening.take() else {
            return Ok(());
        };
        let step = self
            .write_codex(&initialized())
            .and_then(|()| self.call(Pending::OpenThread, open_method(&open), open_params(&open)));
        match step {
            Ok(()) => Ok(()),
            Err(error) => self.startup_failed(format!("could not write to codex: {error}")),
        }
    }

    fn thread_opened(&mut self, result: &Value) -> io::Result<()> {
        let Some(thread_id) = result["thread"]["id"].as_str() else {
            return self.startup_failed("Codex answered without a thread id".to_string());
        };
        let model = result["model"]
            .as_str()
            .map(str::to_string)
            .or_else(|| self.model.clone());
        self.deadline = None;
        self.mapper.bind(thread_id.to_string(), model.clone());
        self.ready = true;
        self.send(&AdapterMessage::SessionInit {
            model: model.unwrap_or_else(|| "default".to_string()),
            session_id: Some(thread_id.to_string()),
            slash_commands: None,
        })
    }

    fn turn_started(&mut self, result: &Value) -> io::Result<()> {
        let Some(turn_id) = result["turn"]["id"].as_str() else {
            return Ok(());
        };
        if self.mapper.learn_turn_id(turn_id) {
            self.write_interrupt()?;
        }
        Ok(())
    }

    fn reply(&mut self, request_id: String, result: ControlResult) -> io::Result<()> {
        self.send(&AdapterMessage::ControlReply { request_id, result })
    }

    fn fail(&mut self, content: String) -> io::Result<()> {
        self.send_error(content, false)
    }

    fn fail_turn(&mut self, content: String) -> io::Result<()> {
        self.send_error(content, true)
    }

    fn send_error(&mut self, content: String, turn_ended: bool) -> io::Result<()> {
        self.send(&AdapterMessage::Error {
            content,
            turn_ended,
            kind: None,
            response_ids: Vec::new(),
        })
    }

    fn send(&mut self, message: &AdapterMessage) -> io::Result<()> {
        if !self.deliver(message)? {
            self.report_unsendable(message)?;
        }
        Ok(())
    }

    fn report_unsendable(&mut self, message: &AdapterMessage) -> io::Result<()> {
        let ends_turn = matches!(
            message,
            AdapterMessage::TurnEnd { .. }
                | AdapterMessage::Error {
                    turn_ended: true,
                    ..
                }
        );
        let abandoned = self.abandon_turn();
        self.deliver(&AdapterMessage::Error {
            content: UNSENDABLE.to_string(),
            turn_ended: ends_turn || abandoned,
            kind: None,
            response_ids: Vec::new(),
        })
        .map(|_| ())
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

struct Start {
    model: Option<String>,
    effort: Option<String>,
    resume_session_id: Option<String>,
    resume_at_message: Option<String>,
    working_dir: String,
}

fn refusal(prefix: &str, detail: &str) -> String {
    let mut text = format!("{prefix}: {detail}");
    if text.len() > MAX_REFUSAL_BYTES {
        let mut end = MAX_REFUSAL_BYTES;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    text
}

fn spawn_codex_reader(stdout: ChildStdout, generation: u64, events: Sender<Event>) {
    std::thread::spawn(move || {
        let mut reader = io::BufReader::new(stdout);
        let mut reading = true;
        while reading {
            reading = match read_line(&mut reader, CODEX_LINE_LIMIT) {
                Ok(Some(line)) => events.send(Event::Codex { generation, line }).is_ok(),
                Ok(None) => false,
                Err(error) => {
                    log::warn!("reading codex output failed: {}", error.kind());
                    false
                }
            };
        }
        let _ = events.send(Event::CodexClosed { generation });
    });
}

fn exit_parts(status: Option<io::Result<ExitStatus>>) -> (Option<i32>, Option<i32>) {
    let Some(Ok(status)) = status else {
        return (None, None);
    };
    (status.code(), signal_of(&status))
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
