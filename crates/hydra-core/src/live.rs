//! What the server sent to a client (Anthropic or OpenAI SSE, or a JSON body) as readable
//! text, for the live view of running requests, plus the per-request timeline and capture.
use crate::protocol::{get_str, list, to_json};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::time::Instant;

/// Incremental SSE line reader: calls back with each `data:` JSON object (or a JSON body).
#[derive(Default)]
pub struct SseReader {
    buffer: String,
}
impl SseReader {
    pub fn feed(&mut self, chunk: &str, mut on: impl FnMut(&Value)) {
        self.buffer += chunk;
        let mut at = 0;
        while let Some(n) = self.buffer[at..].find('\n') {
            let line = self.buffer[at..at + n].trim_end_matches('\r');
            let text = match line.strip_prefix("data:") {
                Some(rest) => rest.trim(),
                None if line.starts_with('{') => line,
                None => "",
            };
            if let Some(v) = parse(text) {
                on(&v);
            }
            at += n + 1;
        }
        self.buffer.drain(..at);
        // A JSON body arrives without a trailing newline; parse it once it is complete.
        if self.buffer.starts_with('{')
            && self.buffer.ends_with('}')
            && let Some(v) = parse(&self.buffer)
        {
            self.buffer.clear();
            on(&v);
        }
    }
}
fn parse(text: &str) -> Option<Value> {
    text.starts_with('{')
        .then(|| serde_json::from_str::<Value>(text).ok())
        .flatten()
}

/// Readable output of a running request, in memory only while it runs. Holds the last
/// `LIMIT` characters; `total` counts everything, so a viewer asks for what is new.
#[derive(Default)]
pub struct LiveOutput {
    total: usize,
    bytes: usize,
    tail: Vec<char>,
    reader: SseReader,
    /// Open Anthropic blocks that need a closing mark, and OpenAI tool calls already announced.
    tools: HashSet<i64>,
    thinking: HashSet<i64>,
}
const LIMIT: usize = 32_768;

#[derive(Debug, PartialEq, Serialize)]
pub struct LiveText {
    pub from: usize,
    pub text: String,
    pub total: usize,
    pub bytes: usize,
}

impl LiveOutput {
    pub fn append(&mut self, chunk: &str) {
        self.bytes += chunk.len();
        let mut reader = std::mem::take(&mut self.reader);
        reader.feed(chunk, |v| {
            let text = self.read(v);
            self.push(&text);
        });
        self.reader = reader;
    }
    fn push(&mut self, text: &str) {
        let before = self.tail.len();
        self.tail.extend(text.chars());
        self.total += self.tail.len() - before;
        if self.tail.len() > LIMIT * 2 {
            self.tail.drain(..self.tail.len() - LIMIT);
        }
    }
    pub fn since(&self, since: usize) -> LiveText {
        let kept = &self.tail[self.tail.len().saturating_sub(LIMIT)..];
        let start = self.total - kept.len();
        let from = since.clamp(start, self.total);
        LiveText {
            from,
            text: kept[from - start..].iter().collect(),
            total: self.total,
            bytes: self.bytes,
        }
    }
    fn read(&mut self, d: &Value) -> String {
        let kind = get_str(d, "type").unwrap_or_default();
        let index = d.get("index").and_then(Value::as_i64).unwrap_or(0);
        if kind == "error" || (d.get("error").is_some_and(Value::is_object) && d.get("choices").is_none()) {
            let e = d.get("error").unwrap_or(d);
            let name = get_str(e, "type").or(get_str(e, "code")).unwrap_or("error");
            return format!("\n✕ {name}: {}\n", get_str(e, "message").unwrap_or_default());
        }
        match kind {
            "content_block_start" => match d.pointer("/content_block/type").and_then(Value::as_str) {
                Some("tool_use") => {
                    self.tools.insert(index);
                    let name = d.pointer("/content_block/name").and_then(Value::as_str);
                    format!("\n▶ {}(", name.unwrap_or("tool"))
                }
                Some("thinking") => {
                    self.thinking.insert(index);
                    "\n💭 ".into()
                }
                _ => String::new(),
            },
            "content_block_delta" => ["text", "thinking", "partial_json"]
                .iter()
                .find_map(|k| d.get("delta").and_then(|x| get_str(x, k)))
                .unwrap_or_default()
                .to_owned(),
            "content_block_stop" if self.tools.remove(&index) => ")\n".into(),
            "content_block_stop" if self.thinking.remove(&index) => "\n".into(),
            "message" => list(d, "content")
                .iter()
                .map(|c| match get_str(c, "type") {
                    Some("tool_use") => {
                        let name = get_str(c, "name").unwrap_or("tool");
                        format!("\n▶ {name}({})\n", to_json(&c["input"]))
                    }
                    _ => get_str(c, "text").or(get_str(c, "thinking")).unwrap_or_default().into(),
                })
                .collect(),
            _ => self.openai(d),
        }
    }
    fn openai(&mut self, d: &Value) -> String {
        let Some(choice) = list(d, "choices").first() else {
            return String::new();
        };
        let Some(delta) = choice.get("delta").or(choice.get("message")) else {
            return String::new();
        };
        let mut out = get_str(delta, "content").unwrap_or_default().to_owned();
        for (i, call) in list(delta, "tool_calls").iter().enumerate() {
            let index = call.get("index").and_then(Value::as_i64).unwrap_or(i as i64);
            if self.tools.insert(index) {
                let name = call.pointer("/function/name").and_then(Value::as_str);
                out += &format!("\n▶ {}(", name.unwrap_or("tool"));
            }
            out += call
                .pointer("/function/arguments")
                .and_then(Value::as_str)
                .unwrap_or_default();
        }
        out
    }
}

/// Per-request timeline shown in the dashboard; `at`/`dur` are ms since the start.
pub struct Trace {
    start: Instant,
    steps: Vec<(Value, Option<u128>)>,
}
impl Default for Trace {
    fn default() -> Self {
        Trace {
            start: Instant::now(),
            steps: vec![],
        }
    }
}
impl Trace {
    fn now(&self) -> u128 {
        self.start.elapsed().as_millis()
    }
    pub fn elapsed_ms(&self) -> i64 {
        self.now() as i64
    }
    pub fn mark(&mut self, key: &str, state: &str, detail: &str) {
        let at = self.now() as u64;
        self.steps.push((
            json!({ "key": key, "state": state, "at": at, "dur": null, "detail": detail }),
            None,
        ));
    }
    /// Starts an active step, closed by `end`.
    pub fn begin(&mut self, key: &str, detail: &str) {
        self.mark(key, "active", detail);
        let at = self.now();
        if let Some(last) = self.steps.last_mut() {
            last.1 = Some(at);
        }
    }
    pub fn end(&mut self, key: &str, state: &str, detail: Option<&str>) {
        let now = self.now();
        for (step, open) in &mut self.steps {
            if step["key"] == key
                && let Some(at) = open.take()
            {
                step["state"] = json!(state);
                step["dur"] = json!((now - at) as u64);
                if let Some(d) = detail {
                    step["detail"] = json!(d);
                }
            }
        }
    }
    pub fn end_all(&mut self, state: &str) {
        for key in ["queue", "upstream", "stream"] {
            self.end(key, state, None);
        }
    }
    pub fn steps(&self) -> Value {
        let now = self.now();
        self.steps
            .iter()
            .map(|(step, open)| {
                let mut step = step.clone();
                if let Some(at) = open {
                    step["dur"] = json!((now - at) as u64);
                }
                step
            })
            .collect()
    }
}

/// Keeps the first `LIMIT` UTF-8 bytes of each side, never splitting a character.
#[derive(Default)]
pub struct Capture {
    pub request: Option<String>,
    pub response: String,
    pub truncated: bool,
}
impl Capture {
    const LIMIT: usize = 65_536;
    fn take<'a>(&mut self, text: &'a str, room: usize) -> &'a str {
        if text.len() <= room {
            return text;
        }
        self.truncated = true;
        &text[..text.floor_char_boundary(room)]
    }
    pub fn set_request(&mut self, text: &str) {
        self.request = Some(self.take(text, Self::LIMIT).to_owned());
    }
    pub fn append(&mut self, text: &str) {
        let part = self.take(text, Self::LIMIT - self.response.len()).to_owned();
        self.response += &part;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_output_reads_errors_and_json_bodies() {
        let mut l = LiveOutput::default();
        l.append(r#"{"type":"message","content":[{"type":"text","text":"Chào"},{"type":"tool_use","name":"Bash","input":{"a":1}}]}"#);
        l.append("event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"x\",\"message\":\"y\"}}\n\n");
        assert_eq!(l.since(0).text, "Chào\n▶ Bash({\"a\":1})\n\n✕ x: y\n");
        assert_eq!(l.since(2).text, "ào\n▶ Bash({\"a\":1})\n\n✕ x: y\n");
    }

    #[test]
    fn capture_never_splits_a_character() {
        let mut c = Capture::default();
        c.append(&"x".repeat(65_535));
        c.append("ế");
        assert!(c.truncated);
        assert_eq!(c.response.len(), 65_535);
    }

    #[test]
    fn trace_closes_steps() {
        let mut t = Trace::default();
        t.begin("upstream", "host");
        assert_eq!(t.steps()[0]["state"], "active");
        t.end("upstream", "done", None);
        t.end_all("error");
        assert_eq!(t.steps()[0]["state"], "done");
    }
}
