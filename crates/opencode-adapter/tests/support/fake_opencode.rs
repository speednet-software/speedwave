//! Stand-in for `opencode serve` in the adapter tests: the routes and event frames of the real server, driven by a script.

#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test support: panics on setup failure are acceptable"
)]

use base64::Engine;
use serde_json::{json, Value};
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const SESSION: &str = "ses_fake1";

enum Frame {
    Data(String),
    Close,
}

struct State {
    config: Value,
    started: Instant,
    password: String,
    subscribers: Mutex<Vec<Sender<Frame>>>,
    messages: Mutex<Vec<Value>>,
    busy: Mutex<(u64, u64, Option<String>)>,
    turns_started: AtomicUsize,
    replies: AtomicUsize,
    events: AtomicUsize,
}

fn main() {
    let config: Value =
        serde_json::from_str(&fs::read_to_string("fake-opencode.json").expect("script")).unwrap();
    let args: Vec<String> = std::env::args().skip(1).collect();
    fs::write("args.json", serde_json::to_string(&args).unwrap()).unwrap();
    let password = std::env::var("OPENCODE_PASSWORD").unwrap_or_default();
    fs::write("password.txt", &password).unwrap();
    fs::write(
        "env.json",
        json!({
            "config": std::env::var("OPENCODE_CONFIG_CONTENT").unwrap_or_default(),
            "anthropic_key_present": std::env::var("ANTHROPIC_API_KEY").is_ok(),
            "project_config_disabled": std::env::var("OPENCODE_DISABLE_PROJECT_CONFIG").unwrap_or_default(),
        })
        .to_string(),
    )
    .unwrap();
    if let Some(code) = config["exit_on_start"].as_i64() {
        std::process::exit(i32::try_from(code).unwrap());
    }
    let port: u16 = args[args.iter().position(|a| a == "--port").unwrap() + 1]
        .parse()
        .unwrap();
    let listener = TcpListener::bind(("127.0.0.1", port)).unwrap();
    let state = Arc::new(State {
        started: Instant::now(),
        password,
        subscribers: Mutex::new(Vec::new()),
        messages: Mutex::new(Vec::new()),
        busy: Mutex::new((0, 0, None)),
        turns_started: AtomicUsize::new(0),
        replies: AtomicUsize::new(0),
        events: AtomicUsize::new(0),
        config,
    });
    if let Some(ms) = state.config["exit_after_ms"].as_u64() {
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(ms));
            std::process::exit(3);
        });
    }
    for stream in listener.incoming().flatten() {
        let state = Arc::clone(&state);
        std::thread::spawn(move || serve(stream, &state));
    }
}

fn serve(stream: TcpStream, state: &Arc<State>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut line = String::new();
    if reader.read_line(&mut line).unwrap_or(0) == 0 {
        return;
    }
    let mut parts = line.split_whitespace();
    let (method, target) = (
        parts.next().unwrap_or("").to_string(),
        parts.next().unwrap_or("").to_string(),
    );
    let mut length = 0usize;
    let mut authorization = String::new();
    loop {
        let mut header = String::new();
        reader.read_line(&mut header).unwrap();
        let header = header.trim_end().to_string();
        if header.is_empty() {
            break;
        }
        let lower = header.to_ascii_lowercase();
        if let Some(value) = lower.strip_prefix("content-length:") {
            length = value.trim().parse().unwrap();
        }
        if lower.starts_with("authorization:") {
            authorization = header["authorization:".len()..].trim().to_string();
        }
    }
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body).unwrap();
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let (path, query) = target.split_once('?').unwrap_or((target.as_str(), ""));
    record(&method, path, query, &body);
    let expected = format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(format!("opencode:{}", state.password))
    );
    if authorization != expected || state.config["unauthorized"].as_bool() == Some(true) {
        respond(stream, 401, &json!({"error": "unauthorized"}));
    } else {
        route(stream, state, &method, path, query);
    }
}

fn route(mut stream: TcpStream, state: &Arc<State>, method: &str, path: &str, query: &str) {
    let segments: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    match (method, segments.as_slice()) {
        ("GET", ["api", "info"]) => respond(stream, 200, &json!({"data": {"version": "2.7.0"}})),
        ("GET", ["api", "provider"]) => {
            let ready = state.config["ready_never"].as_bool() != Some(true)
                && state.started.elapsed()
                    >= Duration::from_millis(state.config["ready_after_ms"].as_u64().unwrap_or(0));
            let configured: Value =
                serde_json::from_str(&std::env::var("OPENCODE_CONFIG_CONTENT").unwrap_or_default())
                    .unwrap_or(Value::Null);
            let ids: Vec<Value> = if ready {
                configured["providers"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(id, _)| json!({"id": id}))
                    .collect()
            } else {
                Vec::new()
            };
            respond(stream, 200, &json!({"location": {}, "data": ids}));
        }
        ("GET", ["api", "command"]) => respond(
            stream,
            200,
            &json!({"location": {}, "data": state.config["commands"]}),
        ),
        ("POST", ["api", "session"]) => respond(stream, 200, &json!({"data": {"id": SESSION}})),
        ("GET", ["api", "session", _]) => {
            let (busy, idle, outcome) = state.busy.lock().unwrap().clone();
            respond(
                stream,
                200,
                &json!({"data": {"id": SESSION, "time": {"busy": busy, "idle": idle}, "outcome": outcome}}),
            );
        }
        ("POST", ["api", "session", _, "prompt"] | ["api", "session", _, "command"]) => {
            respond(stream, 200, &json!({"data": {"id": "msg_user1"}}));
            start_turn(state);
        }
        ("POST", ["api", "session", _, "interrupt"]) => {
            respond(stream, 200, &json!({"data": {"interrupted": true}}));
            let steps = state.config["on_interrupt"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            run_steps(state, &steps);
        }
        ("POST", ["api", "session", _, "model"]) => respond(stream, 204, &Value::Null),
        ("POST", ["api", "session", _, "permission", _, "reply"]) => {
            state.replies.fetch_add(1, Ordering::SeqCst);
            respond(stream, 204, &Value::Null);
        }
        ("GET", ["api", "session", _, "message"]) => respond(stream, 200, &page(state, query)),
        ("GET", ["api", "event"]) => stream_events(&mut stream, state),
        _ => respond(stream, 404, &json!({"error": "not found"})),
    }
}

fn page(state: &State, query: &str) -> Value {
    let all = state.messages.lock().unwrap().clone();
    let size = state.config["page_size"]
        .as_u64()
        .map_or(usize::MAX, |n| usize::try_from(n).unwrap());
    let offset = query
        .split('&')
        .find_map(|pair| pair.strip_prefix("cursor=c"))
        .and_then(|n| n.parse::<usize>().ok())
        .unwrap_or(0);
    let end = offset.saturating_add(size).min(all.len());
    let next = (end < all.len()).then(|| format!("c{end}"));
    json!({"data": &all[offset..end], "cursor": {"previous": null, "next": next}})
}

fn start_turn(state: &Arc<State>) {
    let index = state.turns_started.fetch_add(1, Ordering::SeqCst);
    let steps = state.config["turns"][index]["steps"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    *state.busy.lock().unwrap() = (2, 1, None);
    let state = Arc::clone(state);
    std::thread::spawn(move || run_steps(&state, &steps));
}

fn run_steps(state: &Arc<State>, steps: &[Value]) {
    for step in steps {
        if let Some(ms) = step["sleep_ms"].as_u64() {
            std::thread::sleep(Duration::from_millis(ms));
        } else if let Some(event) = step.get("emit") {
            broadcast(state, event["type"].as_str().unwrap(), &event["data"]);
        } else if let Some(raw) = step["emit_raw"].as_str() {
            broadcast_frame(state, format!("data: {raw}\n\n"));
        } else if let Some(size) = step["emit_oversize"].as_u64() {
            broadcast_frame(
                state,
                format!("data: {}\n\n", "x".repeat(usize::try_from(size).unwrap())),
            );
        } else if step["cut"].as_bool() == Some(true) {
            for subscriber in state.subscribers.lock().unwrap().drain(..) {
                let _ = subscriber.send(Frame::Close);
            }
        } else if let Some(messages) = step["store"].as_array() {
            store(state, messages);
        } else if let Some(busy) = step["idle"].as_bool() {
            *state.busy.lock().unwrap() = if busy {
                (1, 2, step["outcome"].as_str().map(str::to_string))
            } else {
                (2, 1, None)
            };
        } else if let Some(count) = step["await_replies"].as_u64() {
            let deadline = Instant::now() + Duration::from_secs(10);
            while state.replies.load(Ordering::SeqCst) < usize::try_from(count).unwrap()
                && Instant::now() < deadline
            {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
}

fn store(state: &State, messages: &[Value]) {
    let mut stored = state.messages.lock().unwrap();
    for message in messages {
        match stored.iter().position(|m| m["id"] == message["id"]) {
            Some(at) => stored[at] = message.clone(),
            None => stored.push(message.clone()),
        }
    }
}

fn broadcast(state: &State, kind: &str, data: &Value) {
    let id = state.events.fetch_add(1, Ordering::SeqCst);
    let envelope = json!({"id": format!("evt_{id}"), "created": 1, "type": kind, "location": {"directory": "/w"}, "data": data});
    broadcast_frame(state, format!("event: {kind}\ndata: {envelope}\n\n"));
}

fn broadcast_frame(state: &State, frame: String) {
    let mut subscribers = state.subscribers.lock().unwrap();
    subscribers.retain(|s| s.send(Frame::Data(frame.clone())).is_ok());
}

fn stream_events(stream: &mut TcpStream, state: &State) {
    let (sender, receiver): (Sender<Frame>, Receiver<Frame>) = mpsc::channel();
    stream
        .write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
        )
        .unwrap();
    stream.flush().unwrap();
    state.subscribers.lock().unwrap().push(sender);
    while let Ok(Frame::Data(frame)) = receiver.recv() {
        if stream.write_all(frame.as_bytes()).is_err() || stream.flush().is_err() {
            break;
        }
    }
    let _ = stream.shutdown(std::net::Shutdown::Both);
}

fn respond(mut stream: TcpStream, status: u16, body: &Value) {
    let text = if body.is_null() {
        String::new()
    } else {
        body.to_string()
    };
    let head = format!(
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        text.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(text.as_bytes());
    let _ = stream.flush();
}

fn record(method: &str, path: &str, query: &str, body: &Value) {
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open("requests.ndjson")
        .unwrap();
    writeln!(
        file,
        "{}",
        json!({"method": method, "path": path, "query": query, "body": body})
    )
    .unwrap();
}
