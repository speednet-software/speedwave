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
const DISCOVERY_RUNS_FILE: &str = "discovery-runs.ndjson";

fn main() {
    let config: Value =
        serde_json::from_str(&fs::read_to_string(CONFIG_FILE).expect("config file")).unwrap();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--max-turns") {
        discover(&config, &args);
    } else {
        serve(&config, &args);
    }
}

fn serve(config: &Value, args: &[String]) {
    fs::write(ARGS_FILE, serde_json::to_string(args).unwrap()).unwrap();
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
            Some("user") => {
                play_turn(config, &mut out);
                if let Some(code) = config["exit_after_turn"].as_i64() {
                    std::process::exit(i32::try_from(code).unwrap());
                }
            }
            Some("control_request") => answer_control(config, &parsed, &mut out),
            _ => {}
        }
    }
}

fn discover(config: &Value, args: &[String]) {
    let mut runs = OpenOptions::new()
        .create(true)
        .append(true)
        .open(DISCOVERY_RUNS_FILE)
        .unwrap();
    let run = json!({
        "args": args,
        "marker": std::env::var("SPW_SESSION_DISCOVERY").ok(),
        "base_url": std::env::var("ANTHROPIC_BASE_URL").ok(),
        "https_proxy": std::env::var("https_proxy").ok(),
        "HTTPS_PROXY": std::env::var("HTTPS_PROXY").ok(),
        "no_proxy": std::env::var("no_proxy").ok(),
        "NO_PROXY": std::env::var("NO_PROXY").ok(),
    });
    writeln!(runs, "{run}").unwrap();
    let plan = &config["discovery"];
    if plan["block"].as_bool() == Some(true) {
        std::thread::sleep(std::time::Duration::from_secs(60));
    } else {
        answer_discovery(plan);
    }
}

fn answer_discovery(plan: &Value) {
    if let Some(init) = plan.get("init") {
        let mut out = io::stdout().lock();
        writeln!(out, "{init}").unwrap();
        out.flush().unwrap();
        if plan["linger"].as_bool() == Some(true) {
            std::thread::sleep(std::time::Duration::from_secs(60));
        }
    }
    #[cfg(unix)]
    if let Some(code) = plan["exit_after_closing_stdout"].as_i64() {
        use std::os::unix::process::CommandExt;
        let error = std::process::Command::new("sh")
            .args(["-c", &format!("exec >&-; sleep 0.05; exit {code}")])
            .exec();
        panic!("could not become sh: {error}");
    }
    if let Some(code) = plan["exit_code"].as_i64() {
        std::process::exit(i32::try_from(code).unwrap());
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
    if !silent && subtype != "interrupt" {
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
}
