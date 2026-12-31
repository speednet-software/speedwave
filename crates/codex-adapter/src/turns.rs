use crate::rpc::{classify, initialize_params, initialized, request, turns_list_params, Incoming};
use crate::stderr::spawn_forwarder;
use crate::user_config::{codex_home, prepare_home, Environment};
use serde_json::Value;
use speedwave_harness_protocol::{read_line, Line, OperationError, OperationErrorCode};
use std::io::{self, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

const READ_TIMEOUT: Duration = Duration::from_secs(120);
const LINE_LIMIT: usize = 64 * 1024 * 1024;
const MAX_PAGES: usize = 2000;

pub(crate) fn read_turns(
    binary: &Path,
    environment: &Environment,
    thread_id: &str,
) -> Result<Vec<Value>, OperationError> {
    prepare_home(environment).map_err(|error| failure(OperationErrorCode::Unavailable, &error))?;
    let home = codex_home(environment)
        .map_err(|error| failure(OperationErrorCode::Unavailable, &error))?;
    // SSOT-allow: the adapter is a standalone crate in the harness container and cannot use the runtime's spawn helpers.
    let mut child = Command::new(binary)
        .arg("app-server")
        .current_dir(home)
        .env("CODEX_HOME", home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| {
            log::error!("could not start codex: {}", error.kind());
            failure(OperationErrorCode::Unavailable, "could not start codex")
        })?;
    let result = converse(&mut child, thread_id);
    let _ = child.kill();
    let _ = child.wait();
    result
}

struct Conversation {
    stdin: ChildStdin,
    lines: Receiver<Option<Line>>,
    deadline: Instant,
    next_id: u64,
}

fn converse(child: &mut Child, thread_id: &str) -> Result<Vec<Value>, OperationError> {
    let (Some(stdin), Some(stdout), Some(stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        return Err(failure(
            OperationErrorCode::Unavailable,
            "could not open the pipes of codex",
        ));
    };
    spawn_forwarder(stderr);
    let (sender, lines) = mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = io::BufReader::new(stdout);
        while let Ok(Some(line)) = read_line(&mut reader, LINE_LIMIT) {
            if sender.send(Some(line)).is_err() {
                return;
            }
        }
        let _ = sender.send(None);
    });
    let mut conversation = Conversation {
        stdin,
        lines,
        deadline: Instant::now() + READ_TIMEOUT,
        next_id: 0,
    };
    conversation.call("initialize", initialize_params())?;
    conversation.write(&initialized())?;
    let mut turns = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..MAX_PAGES {
        let page = conversation.call(
            "thread/turns/list",
            turns_list_params(thread_id, cursor.as_deref()),
        )?;
        turns.extend(page["data"].as_array().cloned().unwrap_or_default());
        let next = page["nextCursor"].as_str().map(str::to_string);
        if next.is_none() || next == cursor {
            return Ok(turns);
        }
        cursor = next;
    }
    Err(failure(
        OperationErrorCode::Unreadable,
        "the conversation has too many pages",
    ))
}

impl Conversation {
    fn write(&mut self, payload: &Value) -> Result<(), OperationError> {
        writeln!(self.stdin, "{payload}")
            .and_then(|()| self.stdin.flush())
            .map_err(|_| failure(OperationErrorCode::Unavailable, "could not write to codex"))
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value, OperationError> {
        self.next_id += 1;
        let id = self.next_id;
        self.write(&request(id, method, params))?;
        loop {
            let left = self.deadline.saturating_duration_since(Instant::now());
            match self.lines.recv_timeout(left) {
                Ok(Some(Line::Text(text))) => {
                    let parsed = serde_json::from_str::<Value>(&text).ok().and_then(classify);
                    if let Some(Incoming::Response {
                        id: answered,
                        outcome,
                    }) = parsed
                    {
                        if answered == id {
                            return outcome.map_err(|message| rejected(&message));
                        }
                    }
                }
                Ok(Some(Line::TooLong(_))) => {
                    return Err(failure(
                        OperationErrorCode::Unreadable,
                        "codex sent a line over the size limit",
                    ))
                }
                Ok(None) | Err(RecvTimeoutError::Disconnected) => {
                    return Err(failure(OperationErrorCode::Unavailable, "codex ended"))
                }
                Err(RecvTimeoutError::Timeout) => {
                    return Err(failure(OperationErrorCode::Timeout, "codex did not answer"))
                }
            }
        }
    }
}

fn rejected(message: &str) -> OperationError {
    let lowered = message.to_lowercase();
    if lowered.contains("not found") || lowered.contains("no rollout") {
        failure(OperationErrorCode::NotFound, "the thread does not exist")
    } else {
        failure(OperationErrorCode::Unreadable, "codex refused the request")
    }
}

fn failure(code: OperationErrorCode, message: impl ToString) -> OperationError {
    OperationError {
        code,
        message: message.to_string(),
    }
}
