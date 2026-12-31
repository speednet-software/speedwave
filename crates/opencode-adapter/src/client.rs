use std::io::{BufReader, Read};
use std::time::Duration;

use base64::Engine;
use serde_json::{json, Value};
use speedwave_harness_protocol::MAX_ID_LEN;

use crate::messages::{next_cursor, parse_page, Message};
use crate::session_id::check_session_id;

const USERNAME: &str = "opencode";
const MAX_BODY_BYTES: u64 = 32 * 1024 * 1024;
const MAX_PAGES: usize = 200;
const PAGE_SIZE: &str = "500";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const CALL_TIMEOUT: Duration = Duration::from_secs(30);
const STREAM_IDLE_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClientError {
    Unauthorized,
    NotFound,
    Status(u16),
    Transport,
    TooLarge,
    Malformed,
    Refused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Outcome {
    Succeeded,
    Failed,
    Interrupted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SessionState {
    pub busy: bool,
    pub outcome: Option<Outcome>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CommandEntry {
    pub name: String,
    pub description: Option<String>,
}

#[derive(Clone)]
pub(crate) struct Client {
    base: String,
    authorization: String,
    calls: ureq::Agent,
    stream: ureq::Agent,
}

impl Client {
    pub(crate) fn new(port: u16, password: &str) -> Self {
        let credentials = format!("{USERNAME}:{password}");
        let encoded = base64::engine::general_purpose::STANDARD.encode(credentials);
        Self {
            base: format!("http://127.0.0.1:{port}/api"),
            authorization: format!("Basic {encoded}"),
            calls: ureq::AgentBuilder::new()
                .timeout_connect(CONNECT_TIMEOUT)
                .timeout(CALL_TIMEOUT)
                .build(),
            stream: ureq::AgentBuilder::new()
                .timeout_connect(CONNECT_TIMEOUT)
                .timeout_read(STREAM_IDLE_TIMEOUT)
                .build(),
        }
    }

    pub(crate) fn provider_ids(&self) -> Result<Vec<String>, ClientError> {
        let body = self.get("/provider", &[])?;
        Ok(strings(&body["data"], "id"))
    }

    pub(crate) fn create_session(
        &self,
        directory: &str,
        model: Option<(&str, &str)>,
    ) -> Result<String, ClientError> {
        let mut body = json!({ "location": { "directory": directory } });
        if let Some((provider, id)) = model {
            body["model"] = json!({ "id": id, "providerID": provider });
        }
        let reply = self.post("/session", &[], Some(&body))?;
        session_id_of(&reply["data"]["id"])
    }

    pub(crate) fn session_state(&self, session: &str) -> Result<SessionState, ClientError> {
        let reply = self.get(&session_path(session, "")?, &[])?;
        let time = &reply["data"]["time"];
        let (busy, idle) = (time["busy"].as_u64(), time["idle"].as_u64());
        let running = match (busy, idle) {
            (Some(busy), Some(idle)) => busy > idle,
            (Some(_), None) | (None, None) => true,
            (None, Some(_)) => false,
        };
        let outcome = match reply["data"]["outcome"].as_str() {
            Some("succeeded") => Some(Outcome::Succeeded),
            Some("failed") => Some(Outcome::Failed),
            Some("interrupted") => Some(Outcome::Interrupted),
            _ => None,
        };
        Ok(SessionState {
            busy: running,
            outcome,
        })
    }

    pub(crate) fn prompt(&self, session: &str, text: &str) -> Result<(), ClientError> {
        let path = session_path(session, "/prompt")?;
        self.post(&path, &[], Some(&json!({ "text": text })))
            .map(|_| ())
    }

    pub(crate) fn run_command(
        &self,
        session: &str,
        name: &str,
        arguments: &str,
    ) -> Result<(), ClientError> {
        let path = session_path(session, "/command")?;
        let body = json!({ "name": name, "text": arguments });
        self.post(&path, &[], Some(&body)).map(|_| ())
    }

    pub(crate) fn interrupt(&self, session: &str) -> Result<(), ClientError> {
        let path = session_path(session, "/interrupt")?;
        self.post(&path, &[("resume", "false")], None).map(|_| ())
    }

    pub(crate) fn set_model(
        &self,
        session: &str,
        provider: &str,
        model: &str,
    ) -> Result<(), ClientError> {
        let path = session_path(session, "/model")?;
        let body = json!({ "model": { "id": model, "providerID": provider } });
        self.post(&path, &[], Some(&body)).map(|_| ())
    }

    pub(crate) fn reply_permission(
        &self,
        session: &str,
        request: &str,
        decision: &str,
    ) -> Result<(), ClientError> {
        let safe = !request.is_empty()
            && request.len() <= MAX_ID_LEN
            && request
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'));
        if !safe {
            return Err(ClientError::Refused);
        }
        let path = session_path(session, &format!("/permission/{request}/reply"))?;
        self.post(&path, &[], Some(&json!({ "decision": decision })))
            .map(|_| ())
    }

    pub(crate) fn commands(&self) -> Result<Vec<CommandEntry>, ClientError> {
        let body = self.get("/command", &[])?;
        let entries = body["data"].as_array().into_iter().flatten();
        Ok(entries
            .filter_map(|entry| {
                Some(CommandEntry {
                    name: entry["name"].as_str()?.to_string(),
                    description: entry["description"].as_str().map(str::to_string),
                })
            })
            .collect())
    }

    pub(crate) fn messages(&self, session: &str) -> Result<Vec<Message>, ClientError> {
        let path = session_path(session, "/message")?;
        let mut messages = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let query = match &cursor {
                Some(cursor) => vec![("limit", PAGE_SIZE), ("cursor", cursor.as_str())],
                None => vec![("limit", PAGE_SIZE), ("order", "asc")],
            };
            let page = self.get(&path, &query)?;
            let parsed = parse_page(&page);
            let empty = parsed.is_empty();
            messages.extend(parsed);
            cursor = next_cursor(&page);
            if empty || cursor.is_none() {
                break;
            }
        }
        Ok(messages)
    }

    pub(crate) fn event_stream(
        &self,
    ) -> Result<BufReader<Box<dyn Read + Send + Sync>>, ClientError> {
        let response = self
            .stream
            .get(&format!("{}/event", self.base))
            .set("Authorization", &self.authorization)
            .set("Accept", "text/event-stream")
            .call()
            .map_err(classify)?;
        Ok(BufReader::new(response.into_reader()))
    }

    fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Value, ClientError> {
        self.send("GET", path, query, None)
    }

    fn post(
        &self,
        path: &str,
        query: &[(&str, &str)],
        body: Option<&Value>,
    ) -> Result<Value, ClientError> {
        self.send("POST", path, query, body)
    }

    fn send(
        &self,
        method: &str,
        path: &str,
        query: &[(&str, &str)],
        body: Option<&Value>,
    ) -> Result<Value, ClientError> {
        let mut request = self
            .calls
            .request(method, &format!("{}{path}", self.base))
            .set("Authorization", &self.authorization);
        for (key, value) in query {
            request = request.query(key, value);
        }
        let response = match body {
            Some(body) => request
                .set("Content-Type", "application/json")
                .send_string(&body.to_string()),
            None if method == "POST" => request.send_string(""),
            None => request.call(),
        }
        .map_err(classify)?;
        read_json(response)
    }
}

fn read_json(response: ureq::Response) -> Result<Value, ClientError> {
    let mut text = String::new();
    response
        .into_reader()
        .take(MAX_BODY_BYTES + 1)
        .read_to_string(&mut text)
        .map_err(|_| ClientError::Malformed)?;
    if text.len() as u64 > MAX_BODY_BYTES {
        Err(ClientError::TooLarge)
    } else if text.trim().is_empty() {
        Ok(Value::Null)
    } else {
        serde_json::from_str(&text).map_err(|_| ClientError::Malformed)
    }
}

fn classify(error: ureq::Error) -> ClientError {
    match error {
        ureq::Error::Status(401, _) => ClientError::Unauthorized,
        ureq::Error::Status(404, _) => ClientError::NotFound,
        ureq::Error::Status(code, _) => ClientError::Status(code),
        ureq::Error::Transport(_) => ClientError::Transport,
    }
}

fn session_path(session: &str, tail: &str) -> Result<String, ClientError> {
    check_session_id(session).map_err(|_| ClientError::Refused)?;
    Ok(format!("/session/{session}{tail}"))
}

fn session_id_of(value: &Value) -> Result<String, ClientError> {
    let id = value.as_str().ok_or(ClientError::Malformed)?;
    check_session_id(id).map_err(|_| ClientError::Malformed)?;
    Ok(id.to_string())
}

fn strings(array: &Value, key: &str) -> Vec<String> {
    array
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item[key].as_str().map(str::to_string))
        .collect()
}
