use crate::answers::{interrupt_request, permission_response, user_message, Fill, PartialAnswers};
use crate::argv::{claude_args, Launch};
use crate::commands::{CommandCatalog, CommandRoots};
use crate::control::{failure, is_control_response, PendingControls, Request, Routed, Timeouts};
use crate::control_request::{control_request_message, try_parse_control_request, ControlRequest};
use crate::export::history_chunks;
use crate::flags::CLAUDE_BINARY;
use crate::history::read_conversation;
use crate::input::{read_line, Line};
use crate::parser::StreamParser;
use serde_json::Value;
use speedwave_harness_protocol::{
    decode_core_line, encode_adapter_line, AdapterMessage, CommandInfo, ControlError,
    ControlResult, CoreMessage, LineError, PermissionDecision, MAX_LINE_BYTES, PROTOCOL_VERSION,
};
use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

const CLAUDE_LINE_LIMIT: usize = 64 * 1024 * 1024;
const IDLE_WAIT: Duration = Duration::from_secs(3600);
const DEFAULT_HOME: &str = "/home/speedwave";
const NO_SESSION: &str = "no session is running";
const UNDELIVERABLE: &str = "Speedwave could not pass this request to the core";

/// What the adapter needs to know about its surroundings.
#[derive(Debug, Clone)]
pub struct Config {
    /// The `claude` executable.
    pub claude_binary: PathBuf,
    /// Home directory of the user that runs `claude`.
    pub home: PathBuf,
    /// Time limits of the control operations.
    pub timeouts: Timeouts,
}

impl Config {
    /// The configuration inside the harness container.
    pub fn in_container() -> Self {
        let home = std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .map_or_else(|| PathBuf::from(DEFAULT_HOME), PathBuf::from);
        Self {
            claude_binary: PathBuf::from(CLAUDE_BINARY),
            home,
            timeouts: Timeouts::default(),
        }
    }
}

enum Event {
    Core(Line),
    CoreClosed,
    Claude { generation: u64, line: Line },
    ClaudeClosed { generation: u64 },
}

struct Live {
    generation: u64,
    child: Child,
    stdin: ChildStdin,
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
            .pending
            .next_deadline()
            .map_or(IDLE_WAIT, |d| d.saturating_duration_since(Instant::now()));
        match inbox.recv_timeout(wait) {
            Ok(event) => open = adapter.handle(event)?,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => open = false,
        }
        adapter.expire()?;
    }
    adapter.shutdown()
}

fn spawn_core_reader<R: BufRead + Send + 'static>(mut input: R, events: Sender<Event>) {
    std::thread::spawn(move || {
        loop {
            match read_line(&mut input, MAX_LINE_BYTES) {
                Ok(Some(line)) => {
                    if events.send(Event::Core(line)).is_err() {
                        return;
                    }
                }
                Ok(None) => break,
                Err(error) => {
                    log::warn!("reading the core input failed: {}", error.kind());
                    break;
                }
            }
        }
        let _ = events.send(Event::CoreClosed);
    });
}

fn spawn_claude_reader(stdout: std::process::ChildStdout, generation: u64, events: Sender<Event>) {
    std::thread::spawn(move || {
        let mut reader = io::BufReader::new(stdout);
        loop {
            match read_line(&mut reader, CLAUDE_LINE_LIMIT) {
                Ok(Some(line)) => {
                    if events.send(Event::Claude { generation, line }).is_err() {
                        return;
                    }
                }
                Ok(None) => break,
                Err(error) => {
                    log::warn!("reading claude output failed: {}", error.kind());
                    break;
                }
            }
        }
        let _ = events.send(Event::ClaudeClosed { generation });
    });
}

fn spawn_claude_stderr_drain(stderr: std::process::ChildStderr) {
    std::thread::spawn(move || {
        let mut stderr = stderr;
        let _ = io::copy(&mut stderr, &mut io::sink());
    });
}

struct Adapter<W: Write> {
    config: Config,
    out: W,
    events: Sender<Event>,
    live: Option<Live>,
    generation: u64,
    parser: StreamParser,
    pending: PendingControls,
    questions: HashMap<String, PartialAnswers>,
    permissions: HashMap<String, ControlRequest>,
    commands: Option<Vec<CommandInfo>>,
    session_id: Option<String>,
    interrupts: u64,
}

impl<W: Write> Adapter<W> {
    fn new(config: Config, out: W, events: Sender<Event>) -> Self {
        let mut pending = PendingControls::default();
        pending.close();
        Self {
            config,
            out,
            events,
            live: None,
            generation: 0,
            parser: StreamParser::new(),
            pending,
            questions: HashMap::new(),
            permissions: HashMap::new(),
            commands: None,
            session_id: None,
            interrupts: 0,
        }
    }

    fn handle(&mut self, event: Event) -> io::Result<bool> {
        match event {
            Event::Core(line) => self.handle_core_line(line)?,
            Event::CoreClosed => return Ok(false),
            Event::Claude { generation, line } => {
                if self.is_current(generation) {
                    self.handle_claude_line(line)?;
                }
            }
            Event::ClaudeClosed { generation } => {
                if self.is_current(generation) {
                    self.handle_claude_exit()?;
                }
            }
        }
        Ok(true)
    }

    fn is_current(&self, generation: u64) -> bool {
        self.live
            .as_ref()
            .is_some_and(|l| l.generation == generation)
    }

    fn expire(&mut self) -> io::Result<()> {
        for (request_id, error) in self.pending.expire(Instant::now()) {
            self.reply(request_id, failure(error))?;
        }
        Ok(())
    }

    fn shutdown(&mut self) -> io::Result<()> {
        if let Some(mut live) = self.live.take() {
            drop(live.stdin);
            let _ = live.child.kill();
            let _ = live.child.wait();
        }
        self.out.flush()
    }

    fn handle_core_line(&mut self, line: Line) -> io::Result<()> {
        let text = match line {
            Line::Text(text) => text,
            Line::TooLong(len) => {
                return self.reject(&LineError::TooLong { len });
            }
        };
        match decode_core_line(&text) {
            Ok(message) => self.handle_core(message),
            Err(LineError::Empty) => Ok(()),
            Err(error) => self.reject(&error),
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
            } => self.start(
                &Launch {
                    model: model.as_deref(),
                    effort: effort.as_deref(),
                    resume_session_id: resume_session_id.as_deref(),
                    resume_at_message: resume_at_message.as_deref(),
                    extra_flags: &[],
                    settings: None,
                },
                &working_dir,
            ),
            CoreMessage::UserMessage { blocks } => self.forward(&user_message(&blocks)),
            CoreMessage::InterruptTurn => {
                self.interrupts += 1;
                let id = format!("req_interrupt_{}", self.interrupts);
                self.forward(&interrupt_request(&id))
            }
            CoreMessage::SetModel { request_id, model } => {
                self.control(request_id, &Request::SetModel(&model))
            }
            CoreMessage::SetEffort { request_id, level } => {
                self.control(request_id, &Request::ApplyEffort(&level))
            }
            CoreMessage::ControlQuery { request_id, query } => {
                self.control(request_id, &Request::Query(query))
            }
            CoreMessage::GenerateTitle {
                request_id,
                description,
            } => self.control(request_id, &Request::GenerateTitle(&description)),
            CoreMessage::AnswerQuestion {
                tool_id,
                question_index,
                answer,
            } => self.answer_question(&tool_id, question_index, &answer),
            CoreMessage::AnswerPermission {
                request_id,
                decision,
            } => self.answer_permission(&request_id, &decision),
            CoreMessage::ListCommands { request_id } => {
                let commands = self.commands.clone().unwrap_or_default();
                self.send(&AdapterMessage::CommandList {
                    request_id,
                    commands,
                })
            }
            CoreMessage::ExportHistory {
                request_id,
                session_id,
            } => self.export_history(request_id, &session_id),
            CoreMessage::CurrentSessionId { request_id } => {
                let session_id = self.session_id.clone();
                self.send(&AdapterMessage::CurrentSession {
                    request_id,
                    session_id,
                })
            }
        }
    }

    fn start(&mut self, launch: &Launch<'_>, working_dir: &str) -> io::Result<()> {
        if self.live.is_some() {
            return self.fail("a session is already running".to_string());
        }
        let args = match claude_args(launch) {
            Ok(args) => args,
            Err(error) => return self.fail(format!("refused to start the session: {error}")),
        };
        let spawned = Command::new(&self.config.claude_binary)
            .args(args)
            .current_dir(working_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        let mut child = match spawned {
            Ok(child) => child,
            Err(error) => {
                log::error!("could not start claude: {}", error.kind());
                return self.fail(format!("could not start claude: {}", error.kind()));
            }
        };
        let (Some(stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            let _ = child.kill();
            let _ = child.wait();
            return self.fail("could not open the pipes of claude".to_string());
        };
        self.generation += 1;
        spawn_claude_reader(stdout, self.generation, self.events.clone());
        spawn_claude_stderr_drain(stderr);
        self.parser = self.new_parser();
        self.pending.reopen();
        self.session_id = None;
        self.live = Some(Live {
            generation: self.generation,
            child,
            stdin,
        });
        Ok(())
    }

    fn new_parser(&self) -> StreamParser {
        let mut parser = StreamParser::new();
        let catalog = CommandCatalog::new(CommandRoots::in_container(&self.config.home));
        parser.set_command_source(move |init| catalog.for_init(init));
        parser
    }

    fn forward(&mut self, payload: &Value) -> io::Result<()> {
        match self.write_claude(payload) {
            Ok(()) => Ok(()),
            Err(error) => self.fail(format!("could not write to claude: {error}")),
        }
    }

    fn write_claude(&mut self, payload: &Value) -> io::Result<()> {
        let Some(live) = self.live.as_mut() else {
            return Err(io::Error::new(io::ErrorKind::NotConnected, NO_SESSION));
        };
        writeln!(live.stdin, "{payload}")?;
        live.stdin.flush()
    }

    fn control(&mut self, request_id: String, request: &Request<'_>) -> io::Result<()> {
        let registered =
            self.pending
                .register(&request_id, request, &self.config.timeouts, Instant::now());
        if let Err(error) = registered {
            return self.reply(request_id, failure(error));
        }
        if let Err(error) = self.write_claude(&request.payload(&request_id)) {
            self.pending.forget(&request_id);
            let error = ControlError::Write {
                message: error.to_string(),
            };
            return self.reply(request_id, failure(error));
        }
        Ok(())
    }

    fn reply(&mut self, request_id: String, result: ControlResult) -> io::Result<()> {
        self.send(&AdapterMessage::ControlReply { request_id, result })
    }

    fn answer_question(
        &mut self,
        tool_id: &str,
        question_index: usize,
        answer: &str,
    ) -> io::Result<()> {
        let Some(mut partial) = self.questions.remove(tool_id) else {
            return self.fail(format!("no pending question for tool call {tool_id}"));
        };
        let filled = match partial.fill(question_index, answer) {
            Ok(filled) => filled,
            Err(error) => {
                self.questions.insert(tool_id.to_string(), partial);
                return self.fail(error.to_string());
            }
        };
        if matches!(filled, Fill::Pending) {
            self.questions.insert(tool_id.to_string(), partial);
            return Ok(());
        }
        let written = partial
            .response()
            .map_err(|error| error.to_string())
            .and_then(|response| {
                self.write_claude(&response)
                    .map_err(|error| format!("could not write the answer to claude: {error}"))
            });
        if let Err(message) = written {
            partial.clear(question_index);
            self.questions.insert(tool_id.to_string(), partial);
            return self.fail(message);
        }
        Ok(())
    }

    fn answer_permission(
        &mut self,
        request_id: &str,
        decision: &PermissionDecision,
    ) -> io::Result<()> {
        let Some(request) = self.permissions.remove(request_id) else {
            return self.fail(format!("no pending permission request {request_id}"));
        };
        let response = permission_response(&request, decision);
        if let Err(error) = self.write_claude(&response) {
            self.permissions.insert(request_id.to_string(), request);
            return self.fail(format!("could not write the decision to claude: {error}"));
        }
        Ok(())
    }

    fn export_history(&mut self, request_id: String, session_id: &str) -> io::Result<()> {
        let config_dir = self.config.home.join(".claude");
        let messages = match read_conversation(&config_dir, session_id) {
            Ok(messages) => messages,
            Err(error) => {
                self.fail(format!("could not read the conversation: {error}"))?;
                Vec::new()
            }
        };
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

    fn handle_claude_line(&mut self, line: Line) -> io::Result<()> {
        let Line::Text(text) = line else {
            log::warn!("skipped a stream-json line over the size limit");
            return Ok(());
        };
        let Ok(parsed) = serde_json::from_str::<Value>(&text) else {
            log::debug!(
                "skipped a stream-json line that is not JSON ({} bytes)",
                text.len()
            );
            return Ok(());
        };
        if is_control_response(&parsed) {
            return self.route_control_response(&parsed);
        }
        if let Some(request) = try_parse_control_request(&parsed) {
            return self.handle_control_request(request);
        }
        let (messages, entry) = self.parser.parse_line(&parsed);
        if let Some(entry) = entry {
            log::debug!("{}: {}", entry.prefix, entry.message);
        }
        for message in &messages {
            self.remember(message);
            self.send(message)?;
        }
        Ok(())
    }

    fn remember(&mut self, message: &AdapterMessage) {
        match message {
            AdapterMessage::SessionInit {
                session_id,
                slash_commands,
                ..
            } => {
                if session_id.is_some() {
                    self.session_id.clone_from(session_id);
                }
                if slash_commands.is_some() {
                    self.commands.clone_from(slash_commands);
                }
            }
            AdapterMessage::TurnEnd {
                session_id: Some(id),
                ..
            } => self.session_id = Some(id.clone()),
            _ => {}
        }
    }

    fn route_control_response(&mut self, parsed: &Value) -> io::Result<()> {
        match self.pending.route(parsed) {
            Routed::Reply { request_id, result } => self.reply(request_id, result),
            Routed::Unmatched | Routed::Malformed => Ok(()),
        }
    }

    fn handle_control_request(&mut self, request: ControlRequest) -> io::Result<()> {
        let Some(message) = control_request_message(&request) else {
            return Ok(());
        };
        match &message {
            AdapterMessage::AskUserQuestion {
                tool_id, questions, ..
            } => {
                self.questions.insert(
                    tool_id.clone(),
                    PartialAnswers::new(request.clone(), questions.clone()),
                );
            }
            _ => {
                self.permissions
                    .insert(request.request_id.clone(), request.clone());
            }
        }
        if self.deliver(&message)? {
            return Ok(());
        }
        self.questions.remove(&request.tool_use_id);
        self.permissions.remove(&request.request_id);
        let denial = PermissionDecision::Deny {
            message: UNDELIVERABLE.to_string(),
        };
        let response = permission_response(&request, &denial);
        if let Err(error) = self.write_claude(&response) {
            log::warn!("could not deny an undeliverable request: {error}");
        }
        Ok(())
    }

    fn handle_claude_exit(&mut self) -> io::Result<()> {
        let status = self.live.take().map(|mut live| {
            drop(live.stdin);
            live.child.wait()
        });
        for (request_id, error) in self.pending.close() {
            self.reply(request_id, failure(error))?;
        }
        self.questions.clear();
        self.permissions.clear();
        let content = match status {
            Some(Ok(status)) => format!("claude ended ({status})"),
            _ => "claude ended".to_string(),
        };
        self.send(&AdapterMessage::Error {
            content,
            turn_ended: true,
            kind: None,
            response_ids: Vec::new(),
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

    fn send(&mut self, message: &AdapterMessage) -> io::Result<()> {
        self.deliver(message).map(|_| ())
    }

    fn deliver(&mut self, message: &AdapterMessage) -> io::Result<bool> {
        match encode_adapter_line(message) {
            Ok(line) => {
                self.out.write_all(line.as_bytes())?;
                self.out.flush()?;
                Ok(true)
            }
            Err(error) => {
                log::warn!("dropped a message the protocol rejects: {error}");
                Ok(false)
            }
        }
    }
}
