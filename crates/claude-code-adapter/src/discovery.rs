use crate::commands::CommandCatalog;
use speedwave_harness_protocol::{
    read_line, CommandInfo, Line, OperationError, OperationErrorCode, DISCOVERY_MARKER_ENV,
};
use std::io::BufReader;
use std::path::PathBuf;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const OUTPUT_LINE_LIMIT: usize = 8 * 1024 * 1024;
const FOUND_FRESH_FOR: Duration = Duration::from_secs(10 * 60);
const FAILED_FRESH_FOR: Duration = Duration::from_secs(30);
const EXIT_GRACE: Duration = Duration::from_millis(500);
const EXIT_POLL: Duration = Duration::from_millis(10);

const CLOSED_PORT: &str = "http://127.0.0.1:1";
const OFFLINE_ENV: &[(&str, &str)] = &[
    ("ANTHROPIC_BASE_URL", CLOSED_PORT),
    ("https_proxy", CLOSED_PORT),
    ("HTTPS_PROXY", CLOSED_PORT),
    ("no_proxy", ""),
    ("NO_PROXY", ""),
];

const DISCOVERY_ARGS: &[&str] = &[
    "-p",
    "--verbose",
    "--output-format",
    "stream-json",
    "--max-turns",
    "1",
    "--",
    "/",
];

pub(crate) type Discovered = Result<Vec<CommandInfo>, OperationError>;

#[derive(Debug, Clone)]
pub(crate) struct Discovery {
    pub(crate) binary: PathBuf,
    pub(crate) project_dir: PathBuf,
    pub(crate) timeout: Duration,
    pub(crate) catalog: CommandCatalog,
}

enum Reading {
    Found(Vec<CommandInfo>),
    Ended { saw_lines: bool },
    Failed(std::io::ErrorKind),
}

#[derive(Debug, Default)]
pub(crate) struct CommandCache {
    entry: Option<Entry>,
    waiting: Vec<String>,
    running: bool,
}

#[derive(Debug)]
struct Entry {
    at: Instant,
    result: Discovered,
}

pub(crate) enum Lookup {
    Answer(Discovered),
    Wait { start: bool },
}

impl CommandCache {
    pub(crate) fn request(&mut self, request_id: String, now: Instant, refresh: bool) -> Lookup {
        if let Some(entry) = self.entry.as_ref().filter(|e| !refresh && e.is_fresh(now)) {
            return Lookup::Answer(entry.result.clone());
        }
        self.waiting.push(request_id);
        let start = !self.running;
        self.running = true;
        Lookup::Wait { start }
    }

    pub(crate) fn finish(&mut self, result: Discovered, now: Instant) -> Vec<String> {
        self.running = false;
        self.entry = Some(Entry { at: now, result });
        std::mem::take(&mut self.waiting)
    }
}

impl Entry {
    fn is_fresh(&self, now: Instant) -> bool {
        let limit = if self.result.is_ok() {
            FOUND_FRESH_FOR
        } else {
            FAILED_FRESH_FOR
        };
        now.saturating_duration_since(self.at) < limit
    }
}

pub(crate) fn spawn_discovery(plan: Discovery, deliver: impl FnOnce(Discovered) + Send + 'static) {
    std::thread::spawn(move || deliver(discover(&plan)));
}

fn discover(plan: &Discovery) -> Discovered {
    open_claude(plan).and_then(|(child, stdout)| read_discovery(plan, child, stdout))
}

fn open_claude(plan: &Discovery) -> Result<(Child, ChildStdout), OperationError> {
    // SSOT-allow: the adapter is a standalone crate in the harness container and cannot use the runtime's spawn helpers.
    let mut child = Command::new(&plan.binary)
        .args(DISCOVERY_ARGS)
        .current_dir(&plan.project_dir)
        .env(DISCOVERY_MARKER_ENV, "1")
        .envs(OFFLINE_ENV.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| {
            log::warn!(
                "could not start claude for command discovery: {}",
                error.kind()
            );
            unavailable("could not start claude to list commands")
        })?;
    match child.stdout.take() {
        Some(stdout) => Ok((child, stdout)),
        None => {
            let _ = child.kill();
            let _ = child.wait();
            Err(unavailable("could not open the output of claude"))
        }
    }
}

fn read_discovery(plan: &Discovery, mut child: Child, stdout: ChildStdout) -> Discovered {
    let (sender, receiver) = mpsc::channel();
    let catalog = plan.catalog.clone();
    std::thread::spawn(move || {
        let _ = sender.send(read_until_init(stdout, &catalog));
    });
    let reading = receiver.recv_timeout(plan.timeout);
    let outcome = match reading {
        Ok(Reading::Found(commands)) => Ok(commands),
        Ok(Reading::Ended { saw_lines: true }) => {
            Err(unavailable("claude ended its output without an init event"))
        }
        Ok(Reading::Ended { saw_lines: false }) => Err(unavailable(&format!(
            "claude exited without output ({})",
            exit_text(exit_status(&mut child))
        ))),
        Ok(Reading::Failed(kind)) => {
            log::warn!("reading claude output for command discovery failed: {kind}");
            Err(unavailable("reading the output of claude failed"))
        }
        Err(_) => Err(OperationError {
            code: OperationErrorCode::Timeout,
            message: format!("no init event within {} s", plan.timeout.as_secs()),
        }),
    };
    let _ = child.kill();
    let _ = child.wait();
    outcome
}

fn exit_status(child: &mut Child) -> std::io::Result<std::process::ExitStatus> {
    let deadline = Instant::now() + EXIT_GRACE;
    while Instant::now() < deadline {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        std::thread::sleep(EXIT_POLL);
    }
    let _ = child.kill();
    child.wait()
}

fn read_until_init(stdout: ChildStdout, catalog: &CommandCatalog) -> Reading {
    let mut reader = BufReader::new(stdout);
    let mut saw_lines = false;
    let mut reading = None;
    while reading.is_none() {
        reading = read_step(&mut reader, catalog, &mut saw_lines);
    }
    reading.unwrap_or(Reading::Ended { saw_lines })
}

fn read_step(
    reader: &mut BufReader<ChildStdout>,
    catalog: &CommandCatalog,
    saw_lines: &mut bool,
) -> Option<Reading> {
    match read_line(reader, OUTPUT_LINE_LIMIT) {
        Ok(Some(Line::Text(text))) => {
            *saw_lines = true;
            let parsed = serde_json::from_str::<serde_json::Value>(text.trim()).ok();
            parsed
                .and_then(|value| catalog.for_discovery(&value))
                .map(Reading::Found)
        }
        Ok(Some(Line::TooLong(_))) => {
            *saw_lines = true;
            None
        }
        Ok(None) => Some(Reading::Ended {
            saw_lines: *saw_lines,
        }),
        Err(error) => Some(Reading::Failed(error.kind())),
    }
}

fn exit_text(status: std::io::Result<std::process::ExitStatus>) -> String {
    match status.ok().and_then(|s| s.code()) {
        Some(code) => format!("exit status {code}"),
        None => "exit status unknown".to_string(),
    }
}

fn unavailable(message: &str) -> OperationError {
    OperationError {
        code: OperationErrorCode::Unavailable,
        message: message.to_string(),
    }
}

#[cfg(test)]
mod tests;
