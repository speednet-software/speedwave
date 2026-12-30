use crate::answers::{interrupt_request, permission_response, user_message, Fill, PartialAnswers};
use crate::argv::{claude_args, Launch};
use crate::commands::{CommandCatalog, CommandRoots};
use crate::control::{failure, is_control_response, PendingControls, Request, Routed, Timeouts};
use crate::control_request::{control_request_message, try_parse_control_request, ControlRequest};
use crate::discovery::{spawn_discovery, CommandCache, Discovered, Discovery, Lookup};
use crate::export::history_chunks;
use crate::flags::{CLAUDE_BINARY, CONTAINER_PROJECT_DIR};
use crate::history::read_conversation;
use crate::http_debug_collator::Collator;
use crate::model_command::TypedModelCommand;
use crate::parser::StreamParser;
use crate::stderr::spawn_forwarder;
use serde_json::Value;
use speedwave_harness_protocol::{
    decode_core_line, encode_adapter_line, read_line, AdapterMessage, ControlError, ControlResult,
    CoreMessage, HistoryMessage, Line, LineError, Operation, OperationError, OperationErrorCode,
    PermissionDecision, ResumeSnapshot, MAX_LINE_BYTES, PROTOCOL_VERSION,
};
use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

/// The log filter of the adapter binary when `RUST_LOG` is not set.
pub const DEFAULT_LOG_FILTER: &str = "info";
const CLAUDE_LINE_LIMIT: usize = 64 * 1024 * 1024;
const IDLE_WAIT: Duration = Duration::from_secs(3600);
const DEFAULT_HOME: &str = "/home/speedwave";
const CONTAINER_RESOURCES_DIR: &str = "/speedwave/resources";
const CONTAINER_PLUGINS_DIR: &str = "/speedwave/plugins";
const PLUGINS_ENV: &str = "SPEEDWAVE_PLUGINS";
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(60);
const NO_SESSION: &str = "no session is running";
const UNDELIVERABLE: &str = "Speedwave could not pass this request to the core";
const UNSENDABLE: &str = "Speedwave could not pass a message of Claude Code to the core";

/// What the adapter needs to know about its surroundings.
#[derive(Debug, Clone)]
pub struct Config {
    /// The `claude` executable.
    pub claude_binary: PathBuf,
    /// Home directory of the user that runs `claude`.
    pub home: PathBuf,
    /// Time limits of the control operations.
    pub timeouts: Timeouts,
    /// The project directory, where commands and skills of the project live.
    pub project_dir: PathBuf,
    /// The directory of the bundled commands and skills.
    pub resources_dir: PathBuf,
    /// The directories of the enabled plugins' commands and skills, the one that wins first.
    pub plugin_dirs: Vec<PathBuf>,
    /// How long command discovery waits for the `init` line of `claude`.
    pub discovery_timeout: Duration,
}

enum Answered {
    Complete,
    Pending,
}

enum Event {
    Core(Line),
    CoreClosed,
    Claude { generation: u64, line: Line },
    ClaudeClosed { generation: u64 },
    Discovered(Discovered),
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
    parser: StreamParser,
    collator: Collator,
    typed_model: TypedModelCommand,
    pending: PendingControls,
    questions: HashMap<String, PartialAnswers>,
    permissions: HashMap<String, ControlRequest>,
    commands: CommandCache,
    session_id: Option<String>,
    interrupts: u64,
    turn_open: bool,
}

impl Config {
    /// The configuration inside the harness container.
    pub fn in_container() -> Self {
        let home = std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .map_or_else(|| PathBuf::from(DEFAULT_HOME), PathBuf::from);
        let plugins = std::env::var(PLUGINS_ENV).unwrap_or_default();
        Self::for_container(home, &plugins)
    }

    fn for_container(home: PathBuf, plugin_slugs: &str) -> Self {
        Self {
            claude_binary: PathBuf::from(CLAUDE_BINARY),
            home,
            timeouts: Timeouts::default(),
            project_dir: PathBuf::from(CONTAINER_PROJECT_DIR),
            resources_dir: PathBuf::from(CONTAINER_RESOURCES_DIR),
            plugin_dirs: plugin_dirs(plugin_slugs),
            discovery_timeout: DISCOVERY_TIMEOUT,
        }
    }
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
            collator: Collator::default(),
            typed_model: TypedModelCommand::default(),
            pending,
            questions: HashMap::new(),
            permissions: HashMap::new(),
            commands: CommandCache::default(),
            session_id: None,
            interrupts: 0,
            turn_open: false,
        }
    }

    fn handle(&mut self, event: Event) -> io::Result<bool> {
        let mut open = true;
        match event {
            Event::Core(line) => self.handle_core_line(line)?,
            Event::CoreClosed => open = false,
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
            Event::Discovered(result) => self.discovered(result)?,
        }
        Ok(open)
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
                resume_snapshot,
            } => self.start(
                &Launch {
                    model: model.as_deref(),
                    effort: effort.as_deref(),
                    resume_session_id: resume_session_id.as_deref(),
                    resume_at_message: resume_at_message.as_deref(),
                    extra_flags: &launch_args,
                    settings: launch_settings.as_deref(),
                },
                &working_dir,
                resume_snapshot.map(|snapshot| *snapshot),
            ),
            CoreMessage::UserMessage { blocks } => {
                self.typed_model.written(&blocks);
                self.start_turn(&user_message(&blocks))
            }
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

    fn list_commands(&mut self, request_id: String, refresh: bool) -> io::Result<()> {
        match self
            .commands
            .request(request_id.clone(), Instant::now(), refresh)
        {
            Lookup::Answer(result) => self.answer_commands(request_id, result),
            Lookup::Wait { start: true } => {
                self.start_discovery();
                Ok(())
            }
            Lookup::Wait { start: false } => Ok(()),
        }
    }

    fn start_discovery(&self) {
        let events = self.events.clone();
        spawn_discovery(self.discovery_plan(), move |result| {
            let _ = events.send(Event::Discovered(result));
        });
    }

    fn discovery_plan(&self) -> Discovery {
        Discovery {
            binary: self.config.claude_binary.clone(),
            project_dir: self.config.project_dir.clone(),
            timeout: self.config.discovery_timeout,
            catalog: self.catalog(),
        }
    }

    fn catalog(&self) -> CommandCatalog {
        CommandCatalog::new(CommandRoots {
            project_dir: self.config.project_dir.clone(),
            personal_dir: self.config.home.join(".claude"),
            resources_dir: self.config.resources_dir.clone(),
            plugin_dirs: self.config.plugin_dirs.clone(),
        })
    }

    fn discovered(&mut self, result: Discovered) -> io::Result<()> {
        let waiting = self.commands.finish(result.clone(), Instant::now());
        for request_id in waiting {
            self.answer_commands(request_id, result.clone())?;
        }
        Ok(())
    }

    fn answer_commands(&mut self, request_id: String, result: Discovered) -> io::Result<()> {
        match result {
            Ok(commands) => self.send(&AdapterMessage::CommandList {
                request_id,
                commands,
            }),
            Err(error) => self.operation_failed(request_id, Operation::ListCommands, error),
        }
    }

    fn current_session(&mut self, request_id: String) -> io::Result<()> {
        if self.generation == 0 {
            let error = OperationError {
                code: OperationErrorCode::NoSession,
                message: NO_SESSION.to_string(),
            };
            self.operation_failed(request_id, Operation::CurrentSessionId, error)
        } else {
            let session_id = self.session_id.clone();
            self.send(&AdapterMessage::CurrentSession {
                request_id,
                session_id,
            })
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

    fn start(
        &mut self,
        launch: &Launch<'_>,
        working_dir: &str,
        snapshot: Option<ResumeSnapshot>,
    ) -> io::Result<()> {
        match self.spawn_claude(launch, working_dir) {
            Ok(spawned) => {
                self.attach(spawned, snapshot);
                Ok(())
            }
            Err(message) => {
                let still_running = self.live.is_some();
                self.fail(message)?;
                if still_running {
                    return Ok(());
                }
                self.send(&AdapterMessage::SessionEnded {
                    exit_code: None,
                    signal: None,
                })
            }
        }
    }

    fn spawn_claude(&self, launch: &Launch<'_>, working_dir: &str) -> Result<Spawned, String> {
        if self.live.is_some() {
            return Err("a session is already running".to_string());
        }
        let args = claude_args(launch)
            .map_err(|error| format!("refused to start the session: {error}"))?;
        // SSOT-allow: the adapter is a standalone crate in the harness container and cannot use the runtime's spawn helpers.
        let mut child = Command::new(&self.config.claude_binary)
            .args(args)
            .current_dir(working_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| {
                log::error!("could not start claude: {}", error.kind());
                format!("could not start claude: {}", error.kind())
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
                Err("could not open the pipes of claude".to_string())
            }
        }
    }

    fn attach(&mut self, spawned: Spawned, snapshot: Option<ResumeSnapshot>) {
        self.generation += 1;
        spawn_claude_reader(spawned.stdout, self.generation, self.events.clone());
        spawn_forwarder(spawned.stderr);
        self.parser = self.new_parser();
        self.collator = Collator::default();
        self.typed_model = TypedModelCommand::default();
        if let Some(snapshot) = snapshot {
            self.parser.restore_session_snapshot(
                snapshot.usage,
                snapshot.total_cost,
                snapshot.model,
                snapshot.context_usage,
            );
        }
        self.pending.reopen();
        self.session_id = None;
        self.live = Some(Live {
            generation: self.generation,
            child: spawned.child,
            stdin: spawned.stdin,
        });
    }

    fn new_parser(&self) -> StreamParser {
        let mut parser = StreamParser::new();
        let catalog = self.catalog();
        parser.set_command_source(move |init| catalog.for_init(init));
        parser
    }

    fn forward(&mut self, payload: &Value) -> io::Result<()> {
        match self.write_claude(payload) {
            Ok(()) => Ok(()),
            Err(error) => self.fail(format!("could not write to claude: {error}")),
        }
    }

    fn start_turn(&mut self, payload: &Value) -> io::Result<()> {
        match self.write_claude(payload) {
            Ok(()) => {
                self.turn_open = true;
                Ok(())
            }
            Err(error) => self.fail_turn(format!("could not write to claude: {error}")),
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
        match self.start_control(&request_id, request) {
            Ok(()) => Ok(()),
            Err(error) => self.reply(request_id, failure(error)),
        }
    }

    fn start_control(
        &mut self,
        request_id: &str,
        request: &Request<'_>,
    ) -> Result<(), ControlError> {
        self.pending
            .register(request_id, request, &self.config.timeouts, Instant::now())?;
        self.write_claude(&request.payload(request_id))
            .map_err(|error| {
                self.pending.forget(request_id);
                ControlError::Write {
                    message: error.to_string(),
                }
            })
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
        match self.fill_answer(tool_id, question_index, answer) {
            Ok(()) => Ok(()),
            Err(message) => self.fail(message),
        }
    }

    fn fill_answer(
        &mut self,
        tool_id: &str,
        question_index: usize,
        answer: &str,
    ) -> Result<(), String> {
        let mut partial = self
            .questions
            .remove(tool_id)
            .ok_or_else(|| format!("no pending question for tool call {tool_id}"))?;
        let outcome = self.apply_answer(&mut partial, question_index, answer);
        if !matches!(outcome, Ok(Answered::Complete)) {
            self.questions.insert(tool_id.to_string(), partial);
        }
        outcome.map(|_| ())
    }

    fn apply_answer(
        &mut self,
        partial: &mut PartialAnswers,
        question_index: usize,
        answer: &str,
    ) -> Result<Answered, String> {
        let filled = partial
            .fill(question_index, answer)
            .map_err(|error| error.to_string())?;
        let mut answered = Answered::Pending;
        if !matches!(filled, Fill::Pending) {
            let written = partial
                .response()
                .map_err(|error| error.to_string())
                .and_then(|response| {
                    self.write_claude(&response)
                        .map_err(|error| format!("could not write the answer to claude: {error}"))
                });
            if written.is_err() {
                partial.clear(question_index);
            }
            written?;
            answered = Answered::Complete;
        }
        Ok(answered)
    }

    fn answer_permission(
        &mut self,
        request_id: &str,
        decision: &PermissionDecision,
    ) -> io::Result<()> {
        match self.write_decision(request_id, decision) {
            Ok(()) => Ok(()),
            Err(message) => self.fail(message),
        }
    }

    fn write_decision(
        &mut self,
        request_id: &str,
        decision: &PermissionDecision,
    ) -> Result<(), String> {
        let request = self
            .permissions
            .remove(request_id)
            .ok_or_else(|| format!("no pending permission request {request_id}"))?;
        let response = permission_response(&request, decision);
        let written = self
            .write_claude(&response)
            .map_err(|error| format!("could not write the decision to claude: {error}"));
        if written.is_err() {
            self.permissions.insert(request_id.to_string(), request);
        }
        written
    }

    fn export_history(&mut self, request_id: String, session_id: &str) -> io::Result<()> {
        let config_dir = self.config.home.join(".claude");
        match read_conversation(&config_dir, session_id) {
            Ok(messages) => self.send_history(request_id, messages),
            Err(error) => {
                self.operation_failed(request_id, Operation::ExportHistory, error.failure())
            }
        }
    }

    fn send_history(
        &mut self,
        request_id: String,
        messages: Vec<HistoryMessage>,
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

    fn handle_claude_line(&mut self, line: Line) -> io::Result<()> {
        let Line::Text(text) = line else {
            log::warn!("skipped a stream-json line over the size limit");
            if self.turn_open {
                return self.fail_turn("claude sent a line over the size limit".to_string());
            }
            return Ok(());
        };
        let Ok(parsed) = serde_json::from_str::<Value>(&text) else {
            let summaries = self.collator.push(text);
            log_http_debug(&summaries);
            return Ok(());
        };
        if is_control_response(&parsed) {
            self.route_control_response(&parsed)
        } else if let Some(request) = try_parse_control_request(&parsed) {
            self.handle_control_request(request)
        } else {
            self.handle_stream_line(&parsed)
        }
    }

    fn handle_stream_line(&mut self, parsed: &Value) -> io::Result<()> {
        if let Some(reason) = self.typed_model.refusal(parsed) {
            log::warn!("Claude Code did not switch the model for a typed /model command");
            self.send(&AdapterMessage::ModelCommandRefused { reason })?;
        }
        let (messages, entry) = self.parser.parse_line(parsed);
        if let Some(entry) = entry {
            log::info!("{} event, {}", entry.prefix, entry.message);
            if matches!(entry.prefix, "RESULT" | "SYSTEM" | "RATE_LIMIT") {
                log_http_debug(&self.collator.flush_all_pending_responses());
            }
        }
        for message in &messages {
            self.remember(message);
            self.send(message)?;
        }
        Ok(())
    }

    fn remember(&mut self, message: &AdapterMessage) {
        match message {
            AdapterMessage::SessionInit { session_id, .. } => {
                if session_id.is_some() {
                    self.session_id.clone_from(session_id);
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
        log::info!("{}", request.log_line());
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
        if !self.deliver(&message)? {
            self.deny_undeliverable(&request);
        }
        Ok(())
    }

    fn deny_undeliverable(&mut self, request: &ControlRequest) {
        self.questions.remove(&request.tool_use_id);
        self.permissions.remove(&request.request_id);
        let denial = PermissionDecision::Deny {
            message: UNDELIVERABLE.to_string(),
        };
        let response = permission_response(request, &denial);
        if let Err(error) = self.write_claude(&response) {
            log::warn!("could not deny an undeliverable request: {error}");
        }
    }

    fn handle_claude_exit(&mut self) -> io::Result<()> {
        log_http_debug(&self.collator.flush());
        let status = self.live.take().map(|mut live| {
            drop(live.stdin);
            live.child.wait()
        });
        for (request_id, error) in self.pending.close() {
            self.reply(request_id, failure(error))?;
        }
        self.questions.clear();
        self.permissions.clear();
        let (exit_code, signal) = exit_parts(status);
        self.send(&AdapterMessage::SessionEnded { exit_code, signal })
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
            self.report_unsendable()?;
        }
        Ok(())
    }

    fn report_unsendable(&mut self) -> io::Result<()> {
        let turn_ended = std::mem::take(&mut self.turn_open);
        self.deliver(&AdapterMessage::Error {
            content: UNSENDABLE.to_string(),
            turn_ended,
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
                self.track_turn(message);
                Ok(true)
            }
            Err(error) => {
                log::warn!("the protocol rejects a message of the adapter: {error}");
                Ok(false)
            }
        }
    }

    fn track_turn(&mut self, message: &AdapterMessage) {
        match message {
            AdapterMessage::TurnStarted { .. } => self.turn_open = true,
            AdapterMessage::TurnEnd { .. }
            | AdapterMessage::Error {
                turn_ended: true, ..
            }
            | AdapterMessage::SessionEnded { .. } => self.turn_open = false,
            _ => {}
        }
    }
}

fn plugin_dirs(slugs: &str) -> Vec<PathBuf> {
    let mut valid: Vec<&str> = slugs
        .split(',')
        .map(str::trim)
        .filter(|slug| is_plugin_slug(slug))
        .collect();
    valid.sort_unstable();
    valid.dedup();
    valid
        .into_iter()
        .rev()
        .map(|slug| Path::new(CONTAINER_PLUGINS_DIR).join(slug))
        .collect()
}

fn is_plugin_slug(slug: &str) -> bool {
    let mut chars = slug.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && slug.len() <= 64
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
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

fn spawn_claude_reader(stdout: ChildStdout, generation: u64, events: Sender<Event>) {
    std::thread::spawn(move || {
        let mut reader = io::BufReader::new(stdout);
        let mut reading = true;
        while reading {
            reading = match read_line(&mut reader, CLAUDE_LINE_LIMIT) {
                Ok(Some(line)) => events.send(Event::Claude { generation, line }).is_ok(),
                Ok(None) => false,
                Err(error) => {
                    log::warn!("reading claude output failed: {}", error.kind());
                    false
                }
            };
        }
        let _ = events.send(Event::ClaudeClosed { generation });
    });
}

fn log_http_debug(summaries: &[String]) {
    for summary in summaries {
        log::info!("http debug, {summary}");
    }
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

#[cfg(test)]
mod tests;
