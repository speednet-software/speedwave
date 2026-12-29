//! Stand-in for the `claude` executable in the adapter tests.

#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test support: panics on setup failure are acceptable"
)]

use serde_json::{json, Value};
use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, Write};

const CONFIG_FILE: &str = "fake-claude.json";
const ARGS_FILE: &str = "args.json";
const STDIN_FILE: &str = "stdin.ndjson";

fn main() {
    let config: Value =
        serde_json::from_str(&fs::read_to_string(CONFIG_FILE).expect("config file")).unwrap();
    let args: Vec<String> = std::env::args().skip(1).collect();
    fs::write(ARGS_FILE, serde_json::to_string(&args).unwrap()).unwrap();
    let mut record = OpenOptions::new()
        .create(true)
        .append(true)
        .open(STDIN_FILE)
        .unwrap();
    let mut out = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let line = line.unwrap();
        writeln!(record, "{line}").unwrap();
        let parsed: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
        match parsed["type"].as_str() {
            Some("user") => play_turn(&config, &mut out),
            Some("control_request") => answer_control(&config, &parsed, &mut out),
            _ => {}
        }
    }
}

fn play_turn(config: &Value, out: &mut impl Write) {
    let Some(path) = config["turn"].as_str() else {
        return;
    };
    out.write_all(fs::read_to_string(path).unwrap().as_bytes())
        .unwrap();
    out.flush().unwrap();
}

fn answer_control(config: &Value, request: &Value, out: &mut impl Write) {
    let subtype = request["request"]["subtype"].as_str().unwrap_or_default();
    let silent = config["silent"]
        .as_array()
        .is_some_and(|list| list.iter().any(|s| s.as_str() == Some(subtype)));
    if silent || subtype == "interrupt" {
        return;
    }
    let reply = json!({
        "type": "control_response",
        "response": {
            "subtype": "success",
            "request_id": request["request_id"],
            "response": { "echo": subtype },
        },
    });
    writeln!(out, "{reply}").unwrap();
    out.flush().unwrap();
}
