//! Stand-in for `codex app-server` in the adapter tests.

#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test support: panics on setup failure are acceptable"
)]

use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, Write};

const CONFIG_FILE: &str = "fake-codex.json";
const ARGS_FILE: &str = "args.json";
const STDIN_FILE: &str = "stdin.ndjson";
const PARSED_CONFIG_FILE: &str = "config-parsed.json";

struct Fake {
    config: Value,
    record: File,
    lines: io::Lines<io::StdinLock<'static>>,
    out: io::Stdout,
    calls: HashMap<String, usize>,
    awaited: Value,
}

fn main() {
    let config: Value =
        serde_json::from_str(&fs::read_to_string(CONFIG_FILE).expect("config file")).unwrap();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cwd = std::env::current_dir().unwrap();
    fs::write(
        ARGS_FILE,
        json!({ "args": args, "cwd": cwd.to_str().unwrap() }).to_string(),
    )
    .unwrap();
    record_user_config();
    let record = OpenOptions::new()
        .create(true)
        .append(true)
        .open(STDIN_FILE)
        .unwrap();
    let mut fake = Fake {
        config,
        record,
        lines: io::stdin().lock().lines(),
        out: io::stdout(),
        calls: HashMap::new(),
        awaited: Value::Null,
    };
    while let Some(parsed) = fake.next_message() {
        if let (Some(method), Some(id)) = (parsed["method"].as_str(), parsed.get("id")) {
            fake.serve(method, id);
        }
    }
}

impl Fake {
    fn next_message(&mut self) -> Option<Value> {
        let line = self.lines.next()?.unwrap();
        writeln!(self.record, "{line}").unwrap();
        Some(serde_json::from_str(&line).unwrap_or(Value::Null))
    }

    fn serve(&mut self, method: &str, id: &Value) {
        if method == "initialize" && self.config["silent_initialize"].as_bool() == Some(true) {
            return;
        }
        let call = *self
            .calls
            .entry(method.to_string())
            .and_modify(|n| *n += 1)
            .or_insert(0);
        let result = self.config["results"][method].clone();
        let result = match result["$pages"].as_array() {
            Some(pages) => pages[call.min(pages.len() - 1)].clone(),
            None if result.is_null() => default_result(method),
            None => result,
        };
        let reply = match result["$error"].as_str() {
            Some(message) => json!({ "id": id, "error": { "code": -32000, "message": message } }),
            None => json!({ "id": id, "result": result }),
        };
        self.print(&reply);
        let after = self.config["after"][method].clone();
        let items = match after.as_array() {
            Some(list) if list.first().is_some_and(Value::is_array) => list
                [call.min(list.len() - 1)]
            .as_array()
            .cloned()
            .unwrap_or_default(),
            Some(list) => list.clone(),
            None => Vec::new(),
        };
        for item in items {
            self.emit(&item, id);
        }
    }

    fn emit(&mut self, item: &Value, id: &Value) {
        let Some((directive, argument)) = item
            .as_object()
            .and_then(|o| o.iter().next())
            .filter(|(key, _)| key.starts_with('$') && key.as_str() != "$id")
        else {
            let substituted = self.substitute(item, id);
            self.print(&substituted);
            return;
        };
        match directive.as_str() {
            "$raw" => self.print_raw(argument.as_str().unwrap()),
            "$raw_repeat" => {
                let count = usize::try_from(argument.as_u64().unwrap()).unwrap();
                let mut out = self.out.lock();
                out.write_all(&vec![b'x'; count]).unwrap();
                out.write_all(b"\n").unwrap();
                out.flush().unwrap();
            }
            "$sleep_ms" => {
                std::thread::sleep(std::time::Duration::from_millis(argument.as_u64().unwrap()))
            }
            "$exit" => std::process::exit(i32::try_from(argument.as_i64().unwrap()).unwrap()),
            "$await_request" => self.await_message(|m| m["method"] == *argument),
            "$await_response" => {
                self.await_message(|m| m["id"] == *argument && m.get("method").is_none())
            }
            other => panic!("unknown directive {other}"),
        }
    }

    fn await_message(&mut self, found: impl Fn(&Value) -> bool) {
        while let Some(message) = self.next_message() {
            if found(&message) {
                self.awaited = message["id"].clone();
                return;
            }
        }
        std::process::exit(0);
    }

    fn substitute(&self, value: &Value, id: &Value) -> Value {
        match value {
            Value::String(s) if s == "$id" => id.clone(),
            Value::String(s) if s == "$awaited" => self.awaited.clone(),
            Value::Array(items) => {
                Value::Array(items.iter().map(|v| self.substitute(v, id)).collect())
            }
            Value::Object(map) => Value::Object(
                map.iter()
                    .map(|(k, v)| (k.clone(), self.substitute(v, id)))
                    .collect(),
            ),
            other => other.clone(),
        }
    }

    fn print(&mut self, value: &Value) {
        self.print_raw(&value.to_string());
    }

    fn print_raw(&mut self, text: &str) {
        let mut out = self.out.lock();
        writeln!(out, "{text}").unwrap();
        out.flush().unwrap();
    }
}

fn record_user_config() {
    let Ok(home) = std::env::var("CODEX_HOME") else {
        return;
    };
    let Ok(text) = fs::read_to_string(std::path::Path::new(&home).join("config.toml")) else {
        return;
    };
    let parsed: Value = serde_json::to_value(text.parse::<toml::Table>().unwrap()).unwrap();
    let resolved = json!({
        "provider": resolve_headers(&parsed["model_providers"]["speedwave"]),
        "hub": resolve_headers(&parsed["mcp_servers"]["speedwave-hub"]),
    });
    fs::write(
        PARSED_CONFIG_FILE,
        json!({
            "config": parsed,
            "resolved_headers": resolved,
            "codex_home": home,
            "provider_key": std::env::var("OPENAI_API_KEY").ok(),
        })
        .to_string(),
    )
    .unwrap();
}

fn resolve_headers(entry: &Value) -> Value {
    let mut headers = serde_json::Map::new();
    for (header, variable) in entry["env_http_headers"].as_object().into_iter().flatten() {
        if let Ok(value) = std::env::var(variable.as_str().unwrap()) {
            headers.insert(header.clone(), json!(value));
        }
    }
    Value::Object(headers)
}

fn default_result(method: &str) -> Value {
    match method {
        "initialize" => json!({ "userAgent": "fake-codex" }),
        "thread/start" | "thread/resume" | "thread/fork" => {
            json!({ "thread": { "id": "thread-1" }, "model": "fake-model" })
        }
        "turn/start" => json!({ "turn": { "id": "turn-1", "status": "inProgress" } }),
        _ => json!({}),
    }
}
