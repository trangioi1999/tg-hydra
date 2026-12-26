//! Kiro's answer: AWS binary event stream frames → text, tool calls and metering.
use crate::error::{Result, err};
use crate::protocol::{estimate_tokens, get, get_str, to_json};
use serde_json::{Value, json};
use std::collections::HashMap;

#[derive(Debug, Clone, Default)]
pub struct WireEvent {
    pub headers: HashMap<String, String>,
    pub data: Value,
}

#[derive(Default)]
pub struct EventDecoder {
    buffer: Vec<u8>,
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}
fn frame_error(message: &str) -> crate::HttpError {
    err(502, "invalid_upstream_stream", message)
}

impl EventDecoder {
    pub fn feed(&mut self, chunk: &[u8]) -> Result<Vec<WireEvent>> {
        self.buffer.extend_from_slice(chunk);
        let mut events = Vec::new();
        let mut at = 0;
        while self.buffer.len() - at >= 12 {
            let b = &self.buffer[at..];
            let (total, headers) = (u32_at(b, 0) as usize, u32_at(b, 4) as usize);
            if crc32fast::hash(&b[..8]) != u32_at(b, 8)
                || total < 16
                || headers > total - 16
                || total > 32 * 1024 * 1024
            {
                return Err(frame_error("Invalid upstream frame."));
            }
            if b.len() < total {
                break;
            }
            if crc32fast::hash(&b[..total - 4]) != u32_at(b, total - 4) {
                return Err(frame_error("Upstream checksum failed."));
            }
            events.push(Self::frame(&b[12..12 + headers], &b[12 + headers..total - 4])?);
            at += total;
        }
        self.buffer.drain(..at);
        Ok(events)
    }

    fn frame(mut h: &[u8], payload: &[u8]) -> Result<WireEvent> {
        let bad = || frame_error("Invalid event header.");
        let text = |b: &[u8]| String::from_utf8(b.to_vec()).map_err(|_| frame_error("Upstream text is not UTF-8."));
        let mut take = |n: usize| -> Result<&[u8]> {
            if n > h.len() {
                return Err(bad());
            }
            let (a, b) = h.split_at(n);
            h = b;
            Ok(a)
        };
        let mut headers = HashMap::new();
        while let Ok(size) = take(1) {
            let size = size[0] as usize;
            if size == 0 {
                return Err(bad());
            }
            let name = text(take(size)?)?;
            match take(1)?[0] {
                kind @ (6 | 7) => {
                    let len = take(2)?;
                    let value = take(u16::from_be_bytes([len[0], len[1]]) as usize)?;
                    if kind == 7 {
                        headers.insert(name, text(value)?);
                    }
                }
                0 | 1 => {}
                2 => drop(take(1)?),
                3 => drop(take(2)?),
                4 => drop(take(4)?),
                5 | 8 => drop(take(8)?),
                9 => drop(take(16)?),
                _ => return Err(bad()),
            }
        }
        let data = if payload.is_empty() {
            json!({})
        } else {
            serde_json::from_str(&text(payload)?).map_err(|_| frame_error("Invalid event payload."))?
        };
        if !data.is_object() {
            return Err(frame_error("Invalid event payload."));
        }
        Ok(WireEvent { headers, data })
    }

    pub fn finish(&self) -> Result<()> {
        if self.buffer.is_empty() {
            Ok(())
        } else {
            Err(err(502, "truncated_stream", "Upstream stream ended inside a frame."))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopReason {
    MaxTokens,
    StopSequence,
}
#[derive(Debug, Default, PartialEq)]
pub struct Delta {
    pub text: Option<String>,
    pub tool: Option<ToolPart>,
}
/// A piece of a tool call, passed on as it arrives: a long script takes Kiro a while to
/// write, and a client that hears nothing meanwhile looks frozen.
#[derive(Debug, Default, PartialEq)]
pub struct ToolPart {
    /// Id and name, with the first piece.
    pub start: Option<(String, String)>,
    pub arguments: String,
    /// The call is complete and its arguments are valid. Never set otherwise: this is what
    /// lets the client run it.
    pub done: bool,
}

/// Token counts and credits of one answer, whatever produced it.
#[derive(Debug, Clone, Default)]
pub struct Usage {
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub input_reported: bool,
    pub output_reported: bool,
    pub reported_credits: Option<f64>,
    pub context_percent: Option<f64>,
    pub cost_usd: Option<f64>,
}

#[derive(Debug, Clone, Default)]
pub struct Completion {
    pub text: String,
    pub tools: Vec<ToolCall>,
    pub usage: Usage,
    pub terminal: bool,
    pub stop_reason: Option<StopReason>,
    /// The stop sequence that ended the answer (it is not part of `text`).
    pub stop_sequence: Option<String>,
    /// Kiro cannot stop on a sequence, so the text is cut at the first match and whatever
    /// Kiro sends after it is dropped. Text that could be the start of a sequence is held
    /// back until the next chunk shows it is not.
    pub stop_sequences: Vec<String>,
    /// Bytes of `text` already handed out by accept().
    released: usize,
    pub tool_names: HashMap<String, String>,
    active: Option<ToolCall>,
}

impl Completion {
    pub fn new(estimated_input: i64) -> Self {
        let mut c = Completion::default();
        c.usage.input_tokens = estimated_input;
        c
    }

    pub fn accept(&mut self, event: &WireEvent) -> Result<Delta> {
        if matches!(
            event.headers.get(":message-type").map(String::as_str),
            Some("exception" | "error")
        ) {
            let detail = get_str(&event.data, "message").map(|m| format!(" {}", crate::protocol::head(m, 300)));
            return Err(err(
                502,
                "upstream_stream_error",
                format!("Kiro returned a stream error.{}", detail.unwrap_or_default()),
            ));
        }
        let kind = event.headers.get(":event-type").map_or("", String::as_str);
        let d = event.data.get(kind).filter(|v| v.is_object()).unwrap_or(&event.data);
        let stopped = self.stop_reason == Some(StopReason::StopSequence);
        if kind == "assistantResponseEvent"
            && let Some(content) = get_str(d, "content")
        {
            return Ok(if stopped {
                Delta::default()
            } else {
                self.push_text(content)
            });
        }
        if kind == "toolUseEvent" {
            if stopped {
                return Ok(Delta::default());
            }
            if let Some(tool) = self.push_tool(d)? {
                // Text held back for stop sequences goes out before the tool call.
                let text = tool.start.is_some().then(|| self.release(self.text.len())).flatten();
                return Ok(Delta { text, tool: Some(tool) });
            }
        }
        if kind == "meteringEvent"
            && let Some(credits) = d.get("usage").and_then(Value::as_f64).filter(|u| *u >= 0.0)
        {
            self.usage.reported_credits = Some(credits);
            self.terminal = true;
        }
        if let Some(p) = d.get("contextUsagePercentage").and_then(Value::as_f64) {
            self.usage.context_percent = Some(p);
            self.terminal = true;
        }
        let usage = d.get("usage").filter(|u| u.is_object()).unwrap_or(d);
        if let Some(n) = usage.get("inputTokens").and_then(Value::as_u64) {
            self.usage.input_tokens = n as i64;
            self.usage.input_reported = true;
        }
        if let Some(n) = usage.get("outputTokens").and_then(Value::as_u64) {
            self.usage.output_tokens = n as i64;
            self.usage.output_reported = true;
        }
        Ok(Delta::default())
    }

    fn push_text(&mut self, content: &str) -> Delta {
        self.text += content;
        if self.stop_sequences.is_empty() {
            self.released = self.text.len();
            return Delta {
                text: (!content.is_empty()).then(|| content.to_owned()),
                tool: None,
            };
        }
        // Everything before `released` was already searched and cannot start a sequence.
        let hit = self
            .stop_sequences
            .iter()
            .filter_map(|s| {
                self.text[self.released..]
                    .find(s.as_str())
                    .map(|i| (i + self.released, s.clone()))
            })
            .min_by_key(|(i, _)| *i);
        if let Some((cut, sequence)) = hit {
            self.text.truncate(cut);
            self.stop_reason = Some(StopReason::StopSequence);
            self.stop_sequence = Some(sequence);
            return Delta {
                text: self.release(cut),
                tool: None,
            };
        }
        let longest = self.stop_sequences.iter().map(String::len).max().unwrap_or(1);
        let mut upto = (self.text.len() + 1).saturating_sub(longest);
        while !self.text.is_char_boundary(upto) {
            upto -= 1;
        }
        Delta {
            text: self.release(upto),
            tool: None,
        }
    }

    fn push_tool(&mut self, d: &Value) -> Result<Option<ToolPart>> {
        let mut part = ToolPart::default();
        let id = get_str(d, "toolUseId").filter(|i| !i.is_empty());
        if let Some(name) = get_str(d, "name") {
            match &self.active {
                Some(a) if Some(a.id.as_str()) != id => {
                    return Err(err(502, "incomplete_tool", "Kiro did not finish a tool call."));
                }
                Some(_) => {}
                None => {
                    let id = id.map_or_else(|| uuid::Uuid::new_v4().to_string(), str::to_owned);
                    let name = self.tool_names.get(name).map_or(name, String::as_str).to_owned();
                    part.start = Some((id.clone(), name.clone()));
                    self.active = Some(ToolCall {
                        id,
                        name,
                        arguments: String::new(),
                    });
                }
            }
        }
        if let (Some(active), Some(input)) = (&mut self.active, get(d, "input")) {
            match input {
                Value::String(s) => part.arguments += s,
                Value::Object(o) if o.is_empty() => {}
                other => part.arguments += &to_json(other),
            }
            active.arguments += &part.arguments;
        }
        if d.get("stop") != Some(&json!(true)) {
            return Ok((part != ToolPart::default()).then_some(part));
        }
        let Some(mut tool) = self.active.take() else {
            return Ok(None);
        };
        if tool.arguments.is_empty() {
            tool.arguments = "{}".into();
            part.arguments = "{}".into();
        }
        let wrong = |m| err(502, "invalid_tool_arguments", m);
        let parsed: Value =
            serde_json::from_str(&tool.arguments).map_err(|_| wrong("Kiro returned incomplete tool arguments."))?;
        if !parsed.is_object() {
            return Err(wrong("Tool arguments must be an object."));
        }
        self.tools.push(tool);
        part.done = true;
        Ok(Some(part))
    }

    fn release(&mut self, upto: usize) -> Option<String> {
        if upto <= self.released {
            return None;
        }
        let text = self.text[self.released..upto].to_owned();
        self.released = upto;
        Some(text)
    }
    /// Text still held back when the stream ends.
    pub fn flush(&mut self) -> Option<String> {
        self.release(self.text.len())
    }
    pub fn finalize(&mut self) {
        if !self.usage.output_reported {
            let mut all = self.text.clone();
            for t in self.tools.iter().chain(&self.active) {
                all += &t.name;
                all += &t.arguments;
            }
            self.usage.output_tokens = estimate_tokens(&all);
        }
    }
    /// A half-received tool call is unusable, so it fails the request. A clean end without
    /// metering events is accepted; callers flag it via `terminal`.
    pub fn validate_end(&mut self) -> Result<()> {
        self.finalize();
        match self.active {
            Some(_) => Err(err(
                502,
                "incomplete_stream",
                "Kiro closed the stream in the middle of a tool call.",
            )),
            None => Ok(()),
        }
    }
}

/// Encodes one frame the way Kiro does (tests and the fake Kiro).
pub fn encode_frame(kind: &str, data: &Value) -> Vec<u8> {
    let mut headers = Vec::new();
    for (name, value) in [(":event-type", kind), (":message-type", "event")] {
        headers.push(name.len() as u8);
        headers.extend(name.bytes());
        headers.push(7);
        headers.extend((value.len() as u16).to_be_bytes());
        headers.extend(value.bytes());
    }
    let payload = to_json(data);
    let mut out = Vec::new();
    out.extend(((16 + headers.len() + payload.len()) as u32).to_be_bytes());
    out.extend((headers.len() as u32).to_be_bytes());
    out.extend(crc32fast::hash(&out).to_be_bytes());
    out.extend(headers);
    out.extend(payload.bytes());
    out.extend(crc32fast::hash(&out).to_be_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_split_anywhere_decode_the_same() {
        let mut bytes = encode_frame("assistantResponseEvent", &json!({ "content": "Xin chào 👋" }));
        bytes.extend(encode_frame("meteringEvent", &json!({ "usage": 0.5 })));
        for size in [1, 3, 7, 1000] {
            let mut d = EventDecoder::default();
            let mut c = Completion::new(1);
            for chunk in bytes.chunks(size) {
                for e in d.feed(chunk).unwrap() {
                    c.accept(&e).unwrap();
                }
            }
            d.finish().unwrap();
            assert_eq!(c.text, "Xin chào 👋");
            assert_eq!(c.usage.reported_credits, Some(0.5));
        }
    }

    #[test]
    fn damaged_or_cut_frames_are_errors() {
        let mut bytes = encode_frame("assistantResponseEvent", &json!({ "content": "abc" }));
        let mut d = EventDecoder::default();
        d.feed(&bytes[..bytes.len() - 1]).unwrap();
        assert_eq!(d.finish().unwrap_err().code, "truncated_stream");
        let last = bytes.len() - 6;
        bytes[last] ^= 1;
        assert_eq!(
            EventDecoder::default().feed(&bytes).unwrap_err().code,
            "invalid_upstream_stream"
        );
    }

    fn text(c: &str) -> WireEvent {
        event("assistantResponseEvent", json!({ "content": c }))
    }
    fn event(kind: &str, data: Value) -> WireEvent {
        WireEvent {
            headers: HashMap::from([(":event-type".into(), kind.into())]),
            data,
        }
    }

    #[test]
    fn a_stop_sequence_split_over_chunks_with_multibyte_text() {
        let mut c = Completion::new(0);
        c.stop_sequences = vec!["ĐỦ".into()];
        let mut out = String::new();
        for part in ["Một ", "hai Đ", "Ủ ba"] {
            out += &c.accept(&text(part)).unwrap().text.unwrap_or_default();
        }
        out += &c.flush().unwrap_or_default();
        assert_eq!(out, "Một hai ");
        assert_eq!(c.stop_sequence.as_deref(), Some("ĐỦ"));
    }

    #[test]
    fn a_tool_call_cut_in_the_middle_fails() {
        let mut c = Completion::new(0);
        c.accept(&event(
            "toolUseEvent",
            json!({ "name": "a", "toolUseId": "1", "input": "{" }),
        ))
        .unwrap();
        assert_eq!(c.validate_end().unwrap_err().code, "incomplete_stream");
    }

    #[test]
    fn a_tool_call_is_passed_on_in_pieces_and_done_only_when_valid() {
        let tool = |more: Value| {
            let mut d = json!({ "name": "my_tool", "toolUseId": "1" });
            d.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            event("toolUseEvent", d)
        };
        let mut c = Completion::new(0);
        c.tool_names.insert("my_tool".into(), "my.tool".into());
        c.stop_sequences = vec!["</b>".into()];
        assert_eq!(c.accept(&text("a </")).unwrap().text.as_deref(), Some("a"));
        let d = c.accept(&tool(json!({ "input": "{\"a\":" }))).unwrap();
        assert_eq!(d.text.as_deref(), Some(" </"), "held text goes first");
        let first = d.tool.unwrap();
        assert_eq!(first.start, Some(("1".into(), "my.tool".into())));
        assert_eq!((first.arguments.as_str(), first.done), ("{\"a\":", false));
        let last = c
            .accept(&tool(json!({ "input": "1}", "stop": true })))
            .unwrap()
            .tool
            .unwrap();
        assert_eq!((last.start, last.arguments.as_str(), last.done), (None, "1}", true));
        assert_eq!(
            (c.tools[0].name.as_str(), c.tools[0].arguments.as_str()),
            ("my.tool", "{\"a\":1}")
        );
        // No arguments at all are an empty object.
        let d = c.accept(&tool(json!({ "stop": true }))).unwrap().tool.unwrap();
        assert_eq!((d.arguments.as_str(), d.done), ("{}", true));
        // Broken arguments never count as done.
        c.accept(&tool(json!({ "input": "{\"a\":" }))).unwrap();
        let e = c.accept(&tool(json!({ "stop": true }))).unwrap_err();
        assert_eq!((e.code.as_str(), c.tools.len()), ("invalid_tool_arguments", 2));
    }
}
