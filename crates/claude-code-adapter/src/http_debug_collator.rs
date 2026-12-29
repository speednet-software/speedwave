use regex::Regex;
use std::collections::{HashMap, VecDeque};
use std::sync::LazyLock;

const MAX_BUFFERED_LINES: usize = 10_000;

const MAX_PENDING_RESPONSES: usize = 256;

static RE_LOG_ID: LazyLock<Regex> = LazyLock::new(|| re(r"\[log_([0-9a-f]+)\]"));
static RE_URL: LazyLock<Regex> = LazyLock::new(|| re(r#"url:\s*"([^"]+)""#));
static RE_METHOD: LazyLock<Regex> = LazyLock::new(|| re(r#"method:\s*"([^"]+)""#));
static RE_STATUS: LazyLock<Regex> = LazyLock::new(|| re(r"status:\s*(\d+)"));
static RE_DURATION: LazyLock<Regex> = LazyLock::new(|| re(r"durationMs:\s*(\d+)"));
static RE_MODEL: LazyLock<Regex> = LazyLock::new(|| re(r#"model:\s*"([^"]+)""#));
static RE_MAX_TOKENS: LazyLock<Regex> = LazyLock::new(|| re(r"max_tokens:\s*(\d+)"));
static RE_STREAM: LazyLock<Regex> = LazyLock::new(|| re(r"stream:\s*(true|false)"));
static RE_CONTENT_TYPE: LazyLock<Regex> = LazyLock::new(|| re(r#""content-type":\s*"([^"]+)""#));
static RE_SERVER: LazyLock<Regex> = LazyLock::new(|| re(r#""server":\s*"([^"]+)""#));
static RE_OBJECT_COUNT: LazyLock<Regex> = LazyLock::new(|| re(r"\[Object \.\.\.\]"));
static RE_POST_SUCCEEDED: LazyLock<Regex> = LazyLock::new(|| {
    re(r"\[log_([0-9a-f]+)\]\s+(\w+)\s+(\S+)\s+succeeded with status (\d+) in (\d+)ms")
});

#[derive(Default)]
pub(crate) struct Collator {
    buffer: Vec<String>,
    depth: i32,
    pending_responses: HashMap<String, ResponseAccumulator>,
    pending_order: VecDeque<String>,
}

impl Collator {
    pub(crate) fn push(&mut self, line: String) -> Vec<String> {
        let delta = brace_delta(&line);
        if self.buffer.is_empty() && delta <= 0 {
            self.handle_complete_line(line)
        } else {
            self.depth = if self.buffer.is_empty() {
                delta
            } else {
                self.depth + delta
            };
            self.buffer.push(line);
            self.continue_block()
        }
    }

    pub(crate) fn in_block(&self) -> bool {
        !self.buffer.is_empty()
    }

    pub(crate) fn flush(&mut self) -> Vec<String> {
        let mut tail = if self.buffer.is_empty() {
            Vec::new()
        } else {
            let block = self.drain_buffer();
            self.handle_complete_line(block)
        };
        tail.extend(self.flush_all_pending_responses());
        tail
    }

    pub(crate) fn flush_all_pending_responses(&mut self) -> Vec<String> {
        let order: Vec<String> = self.pending_order.drain(..).collect();
        order
            .into_iter()
            .filter_map(|id| {
                self.pending_responses
                    .remove(&id)
                    .map(|acc| acc.render(&id))
            })
            .collect()
    }

    fn continue_block(&mut self) -> Vec<String> {
        if self.depth > 0 && self.buffer.len() < MAX_BUFFERED_LINES {
            Vec::new()
        } else if self.depth > 0 {
            vec![format_block(&self.drain_buffer())]
        } else {
            let block = self.drain_buffer();
            self.handle_complete_line(block)
        }
    }

    fn handle_complete_line(&mut self, line: String) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(fields) = parse_response_fragment(&line) {
            let log_id = fields.log_id.clone();
            self.merge_response_fragment(log_id, fields);
        } else {
            if line.contains("sending request") {
                let merged = extract_log_id(&line).and_then(|id| self.flush_pending_response(&id));
                out.extend(merged);
            }
            out.push(format_block(&line));
        }
        out
    }

    fn merge_response_fragment(&mut self, log_id: String, fields: ResponseFields) {
        if !self.pending_responses.contains_key(&log_id) {
            if self.pending_responses.len() >= MAX_PENDING_RESPONSES {
                if let Some(oldest) = self.pending_order.pop_front() {
                    self.pending_responses.remove(&oldest);
                }
            }
            self.pending_order.push_back(log_id.clone());
        }
        self.pending_responses
            .entry(log_id)
            .or_default()
            .merge(fields);
    }

    fn flush_pending_response(&mut self, log_id: &str) -> Option<String> {
        let rendered = self
            .pending_responses
            .remove(log_id)
            .map(|acc| acc.render(log_id));
        self.pending_order.retain(|id| id != log_id);
        rendered
    }

    fn drain_buffer(&mut self) -> String {
        let joined = self.buffer.join(" ");
        self.buffer.clear();
        self.depth = 0;
        joined
    }
}

pub(crate) fn opens_debug_block(line: &str) -> bool {
    RE_LOG_ID.is_match(line) || (line.starts_with("response ") && line.contains("Headers {"))
}

#[derive(Default, Debug, Clone)]
struct ResponseAccumulator {
    status: Option<String>,
    url: Option<String>,
    content_type: Option<String>,
    server: Option<String>,
    duration_ms: Option<String>,
}

impl ResponseAccumulator {
    fn merge(&mut self, fields: ResponseFields) {
        self.status = self.status.take().or(fields.status);
        self.url = self.url.take().or(fields.url);
        self.content_type = self.content_type.take().or(fields.content_type);
        self.server = self.server.take().or(fields.server);
        self.duration_ms = self.duration_ms.take().or(fields.duration_ms);
    }

    fn render(&self, log_id: &str) -> String {
        let status = self.status.as_deref().unwrap_or("?");
        let url = self.url.as_deref().unwrap_or("?");
        let mut parts = Vec::new();
        if let Some(ct) = &self.content_type {
            parts.push(ct.clone());
        }
        if let Some(srv) = &self.server {
            parts.push(format!("from {srv}"));
        }
        if let Some(d) = &self.duration_ms {
            parts.push(format!("in {d}ms"));
        }
        if parts.is_empty() {
            format!("← {status} {url}  [log_{log_id}]")
        } else {
            format!("← {status} {url} ({})  [log_{log_id}]", parts.join(", "))
        }
    }
}

struct ResponseFields {
    log_id: String,
    status: Option<String>,
    url: Option<String>,
    content_type: Option<String>,
    server: Option<String>,
    duration_ms: Option<String>,
}

fn brace_delta(line: &str) -> i32 {
    let mut depth: i32 = 0;
    let mut in_string = false;
    let mut escape = false;
    for b in line.bytes() {
        if escape {
            escape = false;
        } else {
            match b {
                b'\\' if in_string => escape = true,
                b'"' => in_string = !in_string,
                b'{' if !in_string => depth += 1,
                b'}' if !in_string => depth -= 1,
                _ => {}
            }
        }
    }
    depth
}

fn parse_response_fragment(line: &str) -> Option<ResponseFields> {
    let is_response_start = line.contains("response start") || line.contains("response parsed");
    let log_id = if is_response_start {
        extract_log_id(line)
    } else {
        None
    };
    log_id.map(|log_id| ResponseFields {
        log_id,
        status: RE_STATUS.captures(line).map(|c| c[1].to_string()),
        url: captured_url(&RE_URL, line),
        content_type: RE_CONTENT_TYPE.captures(line).map(|c| c[1].to_string()),
        server: RE_SERVER.captures(line).map(|c| c[1].to_string()),
        duration_ms: RE_DURATION.captures(line).map(|c| c[1].to_string()),
    })
}

fn format_block(block: &str) -> String {
    let log_id = extract_log_id(block);
    if block.contains("sending request") {
        format_request(block, log_id.as_deref())
    } else if let Some(c) = RE_POST_SUCCEEDED.captures(block) {
        format!(
            "{} {} → {} in {}ms  [log_{}]",
            &c[2],
            without_query(&c[3]),
            &c[4],
            &c[5],
            &c[1]
        )
    } else if block.starts_with("response ") && block.contains("Headers {") {
        format_response_full(block)
    } else if block.contains("response start") || block.contains("response parsed") {
        format_response_start(block, log_id.as_deref())
    } else if block.contains(['{', '}']) {
        let tag = log_id.map(|id| format!("  [log_{id}]")).unwrap_or_default();
        format!("unrecognised debug block ({} bytes){tag}", block.len())
    } else {
        block.to_string()
    }
}

fn format_request(block: &str, log_id: Option<&str>) -> String {
    let method = RE_METHOD
        .captures(block)
        .map(|c| c[1].to_uppercase())
        .unwrap_or_else(|| "?".into());
    let url = captured_url(&RE_URL, block).unwrap_or_else(|| "?".into());
    let mut parts = Vec::new();
    if let Some(c) = RE_MODEL.captures(block) {
        parts.push(format!("model={}", &c[1]));
    }
    if let Some(c) = RE_MAX_TOKENS.captures(block) {
        parts.push(format!("max_tokens={}", &c[1]));
    }
    if let Some(c) = RE_STREAM.captures(block) {
        parts.push(format!("stream={}", &c[1]));
    }
    for (label, key) in [
        ("messages", "messages:"),
        ("system", "system:"),
        ("tools", "tools:"),
    ] {
        let count = count_object_placeholders(block, key);
        if count > 0 {
            parts.push(format!("{label}={count}"));
        }
    }
    let tag = log_id.map(|id| format!("  [log_{id}]")).unwrap_or_default();
    format!("→ {method} {url} ({}){tag}", parts.join(", "))
}

fn format_response_start(block: &str, log_id: Option<&str>) -> String {
    let url = captured_url(&RE_URL, block).unwrap_or_else(|| "?".into());
    let status = RE_STATUS
        .captures(block)
        .map(|c| c[1].to_string())
        .unwrap_or_else(|| "?".into());
    let mut parts = Vec::new();
    if let Some(c) = RE_CONTENT_TYPE.captures(block) {
        parts.push(c[1].to_string());
    }
    if let Some(c) = RE_SERVER.captures(block) {
        parts.push(format!("from {}", &c[1]));
    }
    if let Some(c) = RE_DURATION.captures(block) {
        parts.push(format!("in {}ms", &c[1]));
    }
    let tag = log_id.map(|id| format!("  [log_{id}]")).unwrap_or_default();
    if parts.is_empty() {
        format!("← {status} {url}{tag}")
    } else {
        format!("← {status} {url} ({}){tag}", parts.join(", "))
    }
}

fn format_response_full(block: &str) -> String {
    let status = block
        .split_whitespace()
        .nth(1)
        .filter(|s| s.chars().all(|c| c.is_ascii_digit()))
        .unwrap_or("?");
    let url = without_query(block.split_whitespace().nth(2).unwrap_or("?"));
    let content_type = RE_CONTENT_TYPE
        .captures(block)
        .map(|c| c[1].to_string())
        .unwrap_or_else(|| "?".into());
    let server = RE_SERVER
        .captures(block)
        .map(|c| c[1].to_string())
        .unwrap_or_else(|| "?".into());
    format!("← {status} {url} ({content_type}, from {server})")
}

fn count_object_placeholders(block: &str, section_key: &str) -> usize {
    block.find(section_key).map_or(0, |idx| {
        let tail = &block[idx + section_key.len()..];
        let mut depth: i32 = 0;
        let mut started = false;
        let end = tail
            .bytes()
            .enumerate()
            .find_map(|(i, b)| match b {
                b'[' => {
                    depth += 1;
                    started = true;
                    None
                }
                b']' => {
                    depth -= 1;
                    (started && depth == 0).then_some(i)
                }
                _ => None,
            })
            .unwrap_or(tail.len());
        RE_OBJECT_COUNT.find_iter(&tail[..end]).count()
    })
}

fn captured_url(re: &Regex, text: &str) -> Option<String> {
    re.captures(text).map(|c| without_query(&c[1]).to_string())
}

fn without_query(url: &str) -> &str {
    url.split(['?', '#']).next().unwrap_or_default()
}

fn extract_log_id(line: &str) -> Option<String> {
    RE_LOG_ID.captures(line).map(|c| c[1].to_string())
}

fn re(pat: &str) -> Regex {
    Regex::new(pat).unwrap_or_else(|e| panic!("static regex must compile: {e}"))
}

#[cfg(test)]
mod tests;
