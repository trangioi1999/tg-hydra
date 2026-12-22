//! Kiro's answer in the client's dialect (Anthropic or OpenAI), as SSE or one JSON body.
use crate::protocol::{ApiMode, to_json};
use crate::upstream_stream::{Completion, StopReason, ToolCall};
use serde_json::{Value, json};

pub struct Formatter {
    mode: ApiMode,
    id: String,
    model: String,
    pub created: i64,
    index: usize,
    text_open: bool,
    tool_index: usize,
}

fn anthropic_stop(r: &Completion) -> &'static str {
    match r.stop_reason {
        Some(StopReason::MaxTokens) => "max_tokens",
        Some(StopReason::StopSequence) => "stop_sequence",
        None if r.tools.is_empty() => "end_turn",
        None => "tool_use",
    }
}
fn openai_finish(r: &Completion) -> &'static str {
    match r.stop_reason {
        Some(StopReason::MaxTokens) => "length",
        Some(StopReason::StopSequence) => "stop",
        None if r.tools.is_empty() => "stop",
        None => "tool_calls",
    }
}
fn openai_usage(r: &Completion) -> Value {
    let (i, o) = (r.usage.input_tokens, r.usage.output_tokens);
    json!({ "prompt_tokens": i, "completion_tokens": o, "total_tokens": i + o })
}
fn event(kind: &str, data: Value) -> String {
    format!("event: {kind}\ndata: {}\n\n", to_json(&data))
}

impl Formatter {
    pub fn new(mode: ApiMode, id: &str, model: &str) -> Self {
        Formatter {
            mode,
            id: id.into(),
            model: model.into(),
            created: chrono::Utc::now().timestamp(),
            index: 0,
            text_open: false,
            tool_index: 0,
        }
    }
    fn chunk(&self, delta: Value, finish: Option<&str>) -> String {
        let data = json!({
            "id": self.id, "object": "chat.completion.chunk", "created": self.created, "model": self.model,
            "choices": [{ "index": 0, "delta": delta, "finish_reason": finish }],
        });
        format!("data: {}\n\n", to_json(&data))
    }
    /// Claude Code reads the prompt size from message_start, so the estimate goes out up front.
    pub fn start(&self, input_tokens: i64) -> String {
        if self.mode == ApiMode::OpenAi {
            return self.chunk(json!({ "role": "assistant", "content": "" }), None);
        }
        event(
            "message_start",
            json!({ "type": "message_start", "message": {
                "id": self.id, "type": "message", "role": "assistant", "content": [], "model": self.model,
                "stop_reason": null, "stop_sequence": null,
                "usage": { "input_tokens": input_tokens, "output_tokens": 0 },
            }}),
        )
    }
    fn block_start(&self, block: Value) -> String {
        let data = json!({ "type": "content_block_start", "index": self.index, "content_block": block });
        event("content_block_start", data)
    }
    fn block_delta(&self, delta: Value) -> String {
        let data = json!({ "type": "content_block_delta", "index": self.index, "delta": delta });
        event("content_block_delta", data)
    }
    fn block_stop(&mut self) -> String {
        let data = json!({ "type": "content_block_stop", "index": self.index });
        self.index += 1;
        event("content_block_stop", data)
    }
    pub fn text(&mut self, text: &str) -> String {
        if self.mode == ApiMode::OpenAi {
            return self.chunk(json!({ "content": text }), None);
        }
        let mut out = String::new();
        if !self.text_open {
            out += &self.block_start(json!({ "type": "text", "text": "" }));
            self.text_open = true;
        }
        out + &self.block_delta(json!({ "type": "text_delta", "text": text }))
    }
    fn close_text(&mut self) -> String {
        if std::mem::take(&mut self.text_open) {
            self.block_stop()
        } else {
            String::new()
        }
    }
    pub fn tool(&mut self, tool: &ToolCall) -> String {
        if self.mode == ApiMode::OpenAi {
            let index = self.tool_index;
            self.tool_index += 1;
            let call = json!({ "index": index, "id": tool.id, "type": "function",
                "function": { "name": tool.name, "arguments": tool.arguments } });
            return self.chunk(json!({ "tool_calls": [call] }), None);
        }
        let mut out = self.close_text();
        out += &self.block_start(json!({ "type": "tool_use", "id": tool.id, "name": tool.name, "input": {} }));
        out += &self.block_delta(json!({ "type": "input_json_delta", "partial_json": tool.arguments }));
        out + &self.block_stop()
    }
    pub fn finish(&mut self, r: &Completion, include_usage: bool) -> String {
        if self.mode == ApiMode::OpenAi {
            let mut out = self.chunk(json!({}), Some(openai_finish(r)));
            if include_usage {
                let data = json!({ "id": self.id, "object": "chat.completion.chunk", "created": self.created,
                    "model": self.model, "choices": [], "usage": openai_usage(r) });
                out += &format!("data: {}\n\n", to_json(&data));
            }
            return out + "data: [DONE]\n\n";
        }
        let mut out = self.close_text();
        out += &event(
            "message_delta",
            json!({ "type": "message_delta",
                "delta": { "stop_reason": anthropic_stop(r), "stop_sequence": r.stop_sequence },
                "usage": { "input_tokens": r.usage.input_tokens, "output_tokens": r.usage.output_tokens } }),
        );
        out + &event("message_stop", json!({ "type": "message_stop" }))
    }
    pub fn error(&self, code: &str, message: &str) -> String {
        match self.mode {
            ApiMode::OpenAi => format!(
                "data: {}\n\n",
                to_json(&json!({ "error": { "type": "upstream_error", "code": code, "message": message } }))
            ),
            ApiMode::Anthropic => event(
                "error",
                json!({ "type": "error", "error": { "type": "api_error", "message": format!("{code}: {message}") } }),
            ),
        }
    }
    pub fn json(&self, r: &Completion) -> Value {
        if self.mode == ApiMode::OpenAi {
            let mut message = json!({ "role": "assistant", "content": (!r.text.is_empty()).then_some(&r.text) });
            if !r.tools.is_empty() {
                message["tool_calls"] = r
                    .tools
                    .iter()
                    .map(|t| json!({ "id": t.id, "type": "function", "function": { "name": t.name, "arguments": t.arguments } }))
                    .collect();
            }
            return json!({
                "id": self.id, "object": "chat.completion", "created": self.created, "model": self.model,
                "choices": [{ "index": 0, "message": message, "finish_reason": openai_finish(r) }],
                "usage": openai_usage(r),
            });
        }
        let mut content = Vec::new();
        if !r.text.is_empty() {
            content.push(json!({ "type": "text", "text": r.text }));
        }
        for t in &r.tools {
            let input: Value = serde_json::from_str(&t.arguments).unwrap_or(json!({}));
            content.push(json!({ "type": "tool_use", "id": t.id, "name": t.name, "input": input }));
        }
        json!({
            "id": self.id, "type": "message", "role": "assistant", "model": self.model, "content": content,
            "stop_reason": anthropic_stop(r), "stop_sequence": r.stop_sequence,
            "usage": { "input_tokens": r.usage.input_tokens, "output_tokens": r.usage.output_tokens },
        })
    }
}
