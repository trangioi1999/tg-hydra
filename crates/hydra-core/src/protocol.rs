//! Client request → Kiro payload. Port of tg-gateway `src/protocol.ts`.
//! Protocol reference: jwadow/kiro-gateway (AGPL-3.0-or-later). See NOTICE.
use crate::error::{HttpError, Result, err};
use crate::settings::Settings;
use regex::Regex;
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

const MAX_TOOLS: usize = 256;
const MAX_TOOL_DESCRIPTION: usize = 10_000;
const MAX_STOP_SEQUENCES: usize = 16;
const FLATTENED_CHARS: usize = 4000;
pub const EMPTY: &str = "(empty)";
/// What one image costs in the estimates, whatever its file size (Claude: about 1600).
pub const IMAGE_TOKENS: i64 = 1600;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApiMode {
    OpenAi,
    Anthropic,
}

fn invalid<T>(message: impl Into<String>) -> Result<T> {
    Err(bad(message))
}
fn bad(message: impl Into<String>) -> HttpError {
    err(400, "invalid_request", message)
}

/// `v[key]`, with JSON null read as absent.
pub fn get<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.get(key).filter(|x| !x.is_null())
}
pub fn get_str<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}
pub fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key).and_then(Value::as_array).map_or(&[], Vec::as_slice)
}
pub fn to_json(v: &impl Serialize) -> String {
    serde_json::to_string(v).unwrap_or_default()
}
/// Estimated tokens: UTF-8 bytes / 4, rounded up. A heuristic, not Claude's tokenizer.
pub fn estimate_tokens(text: &str) -> i64 {
    text.len().div_ceil(4) as i64
}
/// Estimated tokens of a JSON value; images count as images, not as base64 text.
pub fn estimate_value(v: &Value) -> i64 {
    fn images(v: &Value, bytes: &mut usize, count: &mut i64) {
        match v {
            Value::Array(a) => a.iter().for_each(|v| images(v, bytes, count)),
            Value::Object(o) => {
                let source = o.get("source").unwrap_or(&Value::Null);
                // Kiro's form, Claude's form, OpenAI's form.
                let found = get_str(source, "bytes")
                    .or(get_str(source, "data").filter(|_| get_str(source, "type") == Some("base64")))
                    .or(v
                        .pointer("/image_url/url")
                        .and_then(Value::as_str)
                        .filter(|u| u.starts_with("data:")));
                match found {
                    Some(s) => {
                        *bytes += s.len();
                        *count += 1;
                    }
                    None => o.values().for_each(|v| images(v, bytes, count)),
                }
            }
            _ => {}
        }
    }
    let (mut bytes, mut count) = (0, 0);
    images(v, &mut bytes, &mut count);
    to_json(v).len().saturating_sub(bytes).div_ceil(4) as i64 + count * IMAGE_TOKENS
}
pub fn chars(text: &str) -> usize {
    text.chars().count()
}
/// First `max` characters of `text`.
pub fn head(text: &str, max: usize) -> &str {
    text.char_indices().nth(max).map_or(text, |(i, _)| &text[..i])
}
/// Last `max` characters of `text`.
pub fn tail(text: &str, max: usize) -> &str {
    let skip = chars(text).saturating_sub(max);
    text.char_indices().nth(skip).map_or("", |(i, _)| &text[i..])
}
pub fn clip(text: &str, max: usize, ellipsis: &str) -> String {
    let n = chars(text);
    if n > max {
        format!("{}{ellipsis} [{} more chars]", head(text, max), n - max)
    } else {
        text.to_owned()
    }
}

/// Deterministic 8-hex-digit FNV-1a hash (keeps shortened tool names stable across turns).
fn short_hash(text: &str) -> String {
    let h = text
        .encode_utf16()
        .fold(0x811c_9dc5u32, |h, u| (h ^ u32::from(u)).wrapping_mul(0x0100_0193));
    format!("{h:08x}")
}
/// Name sent to Kiro for a client tool name: unchanged when Kiro accepts it, otherwise
/// illegal characters become "_" and long names are cut, with a hash at the end.
pub fn kiro_tool_name(name: &str) -> String {
    let legal = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    if !name.is_empty() && name.len() <= 64 && name.chars().all(legal) {
        return name.to_owned();
    }
    let mut clean = String::new();
    for c in name.chars() {
        if legal(c) {
            clean.push(c);
        } else {
            (0..c.len_utf16()).for_each(|_| clean.push('_'));
        }
    }
    let hash = short_hash(name);
    if clean.len() < 64 && clean != name {
        format!("{clean}_{}", &hash[..(63 - clean.len()).min(8)])
    } else {
        clean.truncate(55);
        format!("{clean}_{hash}")
    }
}

/// `claude-sonnet-4-5-20250929` → `claude-sonnet-4.5`; Claude Code's `[1m]` is left out.
pub fn model_id(model: &str) -> String {
    static DATE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"-\d{8}$").unwrap());
    static MINOR: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(claude-(?:sonnet|haiku|opus|fable)-\d+)-(\d+)$").unwrap());
    let model = model.strip_suffix("[1m]").unwrap_or(model);
    MINOR.replace(&DATE.replace(model, ""), "$1.$2").into_owned()
}

/// Kiro conversation before it is serialized: optimizations rewrite `turns`.
#[derive(Debug, Clone, Default)]
pub struct Conversation {
    pub id: String,
    /// System prompt; sent prepended to the first user turn.
    pub system: String,
    /// Alternating userInputMessage / assistantResponseMessage; the last is the current user turn.
    pub turns: Vec<Value>,
    pub tools: Vec<Value>,
}

pub fn user_of(turn: &Value) -> Option<&Value> {
    turn.get("userInputMessage")
}
pub fn assistant_of(turn: &Value) -> Option<&Value> {
    turn.get("assistantResponseMessage")
}
pub fn tool_results(turn: &Value) -> &[Value] {
    user_of(turn)
        .and_then(|u| u.get("userInputMessageContext"))
        .map_or(&[], |c| list(c, "toolResults"))
}
pub fn tool_uses(turn: &Value) -> &[Value] {
    assistant_of(turn).map_or(&[], |a| list(a, "toolUses"))
}

pub fn build_payload(c: &Conversation) -> Value {
    let mut turns = c.turns.clone();
    if !c.system.is_empty()
        && let Some(first) = turns.first_mut().and_then(|t| t.get_mut("userInputMessage"))
    {
        let content = get_str(first, "content").unwrap_or_default();
        first["content"] = json!(format!("{}\n\n{content}", c.system));
    }
    let mut current = turns.pop().unwrap_or_default();
    if !c.tools.is_empty() && current.get("userInputMessage").is_some() {
        let message = &mut current["userInputMessage"];
        if !message.get("userInputMessageContext").is_some_and(Value::is_object) {
            message["userInputMessageContext"] = json!({});
        }
        message["userInputMessageContext"]["tools"] = json!(c.tools);
    }
    let mut state = json!({
        "conversationId": c.id,
        "chatTriggerType": "MANUAL",
        "currentMessage": current,
    });
    if !turns.is_empty() {
        state["history"] = Value::Array(turns);
    }
    json!({ "conversationState": state })
}

/// `pattern` with `*` wildcards, matched against a whole tool name.
fn matches_pattern(pattern: &str, name: &str) -> bool {
    let body: Vec<String> = pattern.split('*').map(regex::escape).collect();
    Regex::new(&format!("^{}$", body.join(".*"))).is_ok_and(|r| r.is_match(name))
}
/// Whether the tool allow/deny lists let this tool's definition be sent to Kiro.
pub fn tool_allowed(name: &str, allow: &[String], deny: &[String]) -> bool {
    !deny.iter().any(|p| matches_pattern(p, name))
        && (allow.is_empty() || allow.iter().any(|p| matches_pattern(p, name)))
}

/// Estimated tokens of one client tool definition; `dropped` = not sent (Settings lists).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ToolSize {
    pub name: String,
    pub tokens: i64,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub dropped: bool,
}

#[derive(Debug, Clone)]
pub struct Prepared {
    pub model: String,
    pub conversation: Conversation,
    pub stream: bool,
    pub include_usage: bool,
    /// Request fields accepted but not forwarded upstream.
    pub ignored: Vec<&'static str>,
    pub max_tokens: Option<i64>,
    /// Kiro has no stop sequences; the server applies them.
    pub stop_sequences: Vec<String>,
    /// Kiro tool name → client tool name, for tools renamed to fit Kiro's naming rules.
    pub tool_names: HashMap<String, String>,
    pub tool_sizes: Vec<ToolSize>,
    pub payload: Value,
    pub estimated_input: i64,
}

impl Prepared {
    /// Rebuild payload and size estimate after `conversation` changed.
    pub fn rebuild(&mut self) {
        self.payload = build_payload(&self.conversation);
        self.estimated_input = estimate_value(&self.payload);
    }
}

fn text_content(content: Option<&Value>) -> Result<String> {
    match content {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(s)) => Ok(s.clone()),
        Some(Value::Array(blocks)) => blocks
            .iter()
            .map(|b| match (get_str(b, "type"), get_str(b, "text")) {
                (Some("text"), Some(t)) => Ok(t.to_owned()),
                _ => invalid("Only text content blocks are supported in this version."),
            })
            .collect::<Result<Vec<_>>>()
            .map(|v| v.join("\n")),
        _ => invalid("Content must be text or text blocks."),
    }
}
/// An image or file in a message, as Kiro can take it.
enum Attachment {
    Image(Value),
    /// The text of a file, or a note about what was left out. Never an error: the client
    /// sends the same history again on every turn, so one bad block would end the session.
    Text(String),
}
/// None when the block is neither, or malformed.
fn attachment(block: &Value) -> Option<Attachment> {
    let left_out = |what: &str| Some(Attachment::Text(format!("[image omitted: {what}]")));
    let image = |media: &str, data: &str| {
        let format = media.strip_prefix("image/").unwrap_or(media).to_ascii_lowercase();
        let format = if format == "jpg" { "jpeg" } else { &format };
        if data.is_empty() || !["png", "jpeg", "gif", "webp"].contains(&format) {
            return left_out("Kiro takes PNG, JPEG, GIF and WebP only");
        }
        Some(Attachment::Image(
            json!({ "format": format, "source": { "bytes": data } }),
        ))
    };
    let data_link = |url: &str| -> Option<Attachment> {
        match url.strip_prefix("data:").and_then(|u| u.split_once(";base64,")) {
            Some((media, data)) => image(media, data),
            None => left_out("Kiro cannot open links to images"),
        }
    };
    if get_str(block, "type") == Some("image_url") {
        return data_link(block.pointer("/image_url/url")?.as_str()?);
    }
    let source = block.get("source")?;
    let kind = get_str(source, "type")?;
    match get_str(block, "type")? {
        "image" => match kind {
            "base64" => {
                let data = get_str(source, "data")?;
                if data.starts_with("data:") {
                    return data_link(data);
                }
                image(get_str(source, "media_type")?, data)
            }
            _ => left_out("Kiro cannot open links to images"),
        },
        "document" => {
            let title = get_str(block, "title").map(|t| format!(" {t}")).unwrap_or_default();
            Some(Attachment::Text(match (kind, get_str(source, "data")) {
                ("text", Some(text)) => format!("[document{title}]\n{text}"),
                _ => format!("[document omitted{title}: Kiro takes text and images only]"),
            }))
        }
        _ => None,
    }
}
fn add_line(content: &mut String, text: &str) {
    if !content.is_empty() {
        content.push('\n');
    }
    content.push_str(text);
}

/// Tool result text. Its images (a screenshot, Read on a PNG) go to `images`: Kiro takes
/// them next to the results, not inside. Anything else becomes a note.
fn result_content(content: Option<&Value>, images: &mut Vec<Value>) -> Result<String> {
    let Some(Value::Array(blocks)) = content else {
        return text_content(content);
    };
    blocks
        .iter()
        .map(|b| match (get_str(b, "type"), get_str(b, "text")) {
            (Some("text"), Some(t)) => Ok(t.to_owned()),
            (Some(kind), _) => Ok(match attachment(b) {
                Some(Attachment::Image(i)) => {
                    images.push(i);
                    "[image attached to this message]".into()
                }
                Some(Attachment::Text(t)) => t,
                None => format!("[{kind} omitted: the Kiro route accepts text only]"),
            }),
            _ => invalid("Invalid tool result content."),
        })
        .collect::<Result<Vec<_>>>()
        .map(|v| v.join("\n"))
}

fn stop_list(value: Option<&Value>) -> Result<Vec<String>> {
    let wrong = || {
        bad(format!(
            "Stop sequences must be up to {MAX_STOP_SEQUENCES} non-empty strings."
        ))
    };
    let items = match value {
        None => return Ok(vec![]),
        Some(Value::String(s)) => vec![s.clone()],
        Some(Value::Array(a)) => a
            .iter()
            .map(|v| v.as_str().map(str::to_owned).ok_or_else(wrong))
            .collect::<Result<Vec<_>>>()?,
        _ => return Err(wrong()),
    };
    if items.len() > MAX_STOP_SEQUENCES || items.iter().any(|s| s.is_empty() || chars(s) > 1000) {
        return Err(wrong());
    }
    let mut seen = HashSet::new();
    Ok(items.into_iter().filter(|s| seen.insert(s.clone())).collect())
}

fn or(text: String, fallback: &str) -> String {
    if text.is_empty() { fallback.to_owned() } else { text }
}

/// Matches `claude-<family>-...` to an enabled model of the same family (e.g. `claude-sonnet-5`
/// or `claude-haiku-4.5` -> `claude-sonnet-5.5` / `claude-haiku-5.5`) when the exact version is
/// not enabled.
fn resolve_model(requested: &str, enabled: &[String]) -> Option<String> {
    if enabled.iter().any(|m| model_id(m) == requested) {
        return Some(requested.to_owned());
    }
    let family = ["claude-opus-", "claude-sonnet-", "claude-haiku-"]
        .into_iter()
        .find(|prefix| requested.starts_with(prefix))?;
    enabled.iter().map(|m| model_id(m)).find(|m| m.starts_with(family))
}

pub fn prepare(body: &Value, mode: ApiMode, settings: &Settings) -> Result<Prepared> {
    let openai = mode == ApiMode::OpenAi;
    let messages = list(body, "messages");
    let (Some(raw_model), true) = (get_str(body, "model"), !messages.is_empty()) else {
        return invalid("A model and at least one message are required.");
    };
    let requested = model_id(raw_model);
    let Some(model) = resolve_model(&requested, &settings.models) else {
        return invalid(format!(
            "Model {requested} is not enabled. Add it in Settings, under Models."
        ));
    };
    if body.get("stream").is_some_and(|s| !s.is_boolean()) {
        return invalid("stream must be boolean.");
    }
    // Sampling/thinking hints change style, not the shape of the answer. Clients such as
    // Claude Code always send them, so they are dropped and reported via a response header.
    let ignored = ["thinking", "temperature", "top_p", "top_k"]
        .into_iter()
        .filter(|f| get(body, f).is_some())
        .collect();
    for field in [
        "response_format",
        "reasoning_effort",
        "seed",
        "logprobs",
        "frequency_penalty",
        "presence_penalty",
    ] {
        if get(body, field).is_some() {
            return invalid(format!("{field} is not supported by this adapter."));
        }
    }
    if get(body, "n").is_some_and(|n| n.as_f64() != Some(1.0)) {
        return invalid("Only n=1 is supported.");
    }
    let stop_sequences = stop_list(get(body, if openai { "stop" } else { "stop_sequences" }))?;
    if get(body, "tool_choice").is_some_and(|c| c.as_str() != Some("auto") && get_str(c, "type") != Some("auto")) {
        return invalid("Only automatic tool choice is supported.");
    }
    let mut max_tokens = None;
    for field in ["max_tokens", "max_completion_tokens"] {
        if let Some(v) = get(body, field) {
            match v.as_i64().filter(|n| *n >= 1) {
                Some(n) => max_tokens = max_tokens.or(Some(n)),
                None => return invalid(format!("{field} must be a positive integer.")),
            }
        }
    }
    let no_tools = vec![];
    let tools = match get(body, "tools") {
        None => &no_tools,
        Some(Value::Array(t)) if t.len() <= MAX_TOOLS => t,
        _ => return invalid(format!("At most {MAX_TOOLS} tools are supported.")),
    };
    // Client name → Kiro name. Names Kiro rejects (over 64 chars, dots, colons…, common with
    // MCP servers) are renamed and mapped back when Kiro calls the tool.
    let mut names: HashMap<String, String> = HashMap::new();
    let mut tool_names: HashMap<String, String> = HashMap::new();
    let mut long_docs = Vec::new();
    let mut kiro_tools = Vec::new();
    let mut tool_sizes: Vec<ToolSize> = Vec::new();
    for t in tools {
        if !t.is_object() {
            return invalid("Invalid tool.");
        }
        let f = if openai {
            t.get("function").unwrap_or(&Value::Null)
        } else {
            t
        };
        let name = match get_str(f, "name") {
            Some(n) if !n.is_empty() && chars(n) <= 256 => n,
            _ => return invalid("Every tool needs a name of 1–256 characters."),
        };
        if openai && get_str(t, "type") != Some("function") {
            return invalid("Only function tools are supported.");
        }
        let schema = get(f, if openai { "parameters" } else { "input_schema" });
        if schema.is_some_and(|s| !s.is_object()) {
            return invalid(format!("Tool schema must be an object (tool {}).", head(name, 80)));
        }
        // The same tool listed twice (e.g. by two MCP configs): keep the first definition.
        if tool_sizes.iter().any(|t| t.name == name) {
            continue;
        }
        let tokens = estimate_tokens(&to_json(&json!({
            "name": name,
            "description": get(f, "description").cloned().unwrap_or(json!("")),
            "schema": schema.cloned().unwrap_or(json!({})),
        })));
        // Left out by Settings: Kiro never sees it; earlier calls to it become text.
        let dropped = !tool_allowed(name, &settings.tool_allowlist, &settings.tool_denylist);
        tool_sizes.push(ToolSize {
            name: name.into(),
            tokens,
            dropped,
        });
        if dropped {
            continue;
        }
        let mut kiro_name = kiro_tool_name(name);
        for n in 2.. {
            if !tool_names.contains_key(&kiro_name) {
                break;
            }
            kiro_name = format!("{}_{n}", head(&kiro_tool_name(name), 60));
        }
        names.insert(name.into(), kiro_name.clone());
        tool_names.insert(kiro_name.clone(), name.into());
        let mut description = or(
            get_str(f, "description").unwrap_or_default().to_owned(),
            &format!("Tool {name}"),
        );
        // Kiro rejects very long tool descriptions; move them into the system prompt instead.
        if chars(&description) > MAX_TOOL_DESCRIPTION {
            long_docs.push(format!("## Tool: {name}\n\n{description}"));
            description = format!("[Full documentation in the system prompt under \"## Tool: {name}\"]");
        }
        kiro_tools.push(json!({ "toolSpecification": {
            "name": kiro_name,
            "description": description,
            "inputSchema": { "json": schema.cloned().unwrap_or(json!({ "type": "object", "properties": {} })) },
        }}));
    }

    let mut system = if openai {
        String::new()
    } else {
        text_content(body.get("system"))?
    };
    if !long_docs.is_empty() {
        let mut parts = vec![system, "# Tool documentation".into()];
        parts.extend(long_docs);
        parts.retain(|p| !p.is_empty());
        system = parts.join("\n\n");
    }
    let mut history: Vec<Value> = Vec::new();
    for message in messages {
        let Some(mut role) = get_str(message, "role") else {
            return invalid("Invalid message.");
        };
        let raw = message.get("content");
        if role == "system" || role == "developer" {
            system = format!("{system}\n{}", text_content(raw)?);
            continue;
        }
        let mut content = String::new();
        let mut uses: Vec<Value> = Vec::new();
        let mut results: Vec<Value> = Vec::new();
        let mut images: Vec<Value> = Vec::new();
        if role == "tool" {
            let (true, Some(id)) = (openai, get_str(message, "tool_call_id")) else {
                return invalid("Invalid tool result.");
            };
            role = "user";
            results.push(json!({
                "toolUseId": id,
                "content": [{ "text": or(text_content(raw)?, "(empty result)") }],
                "status": "success",
            }));
        } else if let (false, Some(Value::Array(blocks))) = (openai, raw) {
            for block in blocks {
                match get_str(block, "type") {
                    Some("text") => add_line(&mut content, &text_content(block.get("text"))?),
                    // Reasoning from an earlier model: Kiro has no field for it and the
                    // answer text already carries the outcome.
                    Some("thinking" | "redacted_thinking") => {}
                    Some("tool_use") if role == "assistant" => {
                        let (Some(id), Some(name), Some(input)) = (
                            get_str(block, "id"),
                            get_str(block, "name"),
                            block.get("input").filter(|i| i.is_object()),
                        ) else {
                            return invalid("Invalid tool use.");
                        };
                        uses.push(json!({ "toolUseId": id, "name": name, "input": input }));
                    }
                    Some("tool_result") if role == "user" => {
                        let Some(id) = get_str(block, "tool_use_id") else {
                            return invalid("Invalid tool result ID.");
                        };
                        let failed = block.get("is_error").and_then(Value::as_bool) == Some(true);
                        results.push(json!({
                            "toolUseId": id,
                            "content": [{ "text": or(result_content(block.get("content"), &mut images)?, "(empty result)") }],
                            "status": if failed { "error" } else { "success" },
                        }));
                    }
                    _ => match attachment(block).filter(|_| role == "user") {
                        Some(Attachment::Image(i)) => images.push(i),
                        Some(Attachment::Text(t)) => add_line(&mut content, &t),
                        None => {
                            return invalid(
                                "Unsupported content block. This version supports text, images and tool calls.",
                            );
                        }
                    },
                }
            }
        } else if let (true, "user", Some(Value::Array(parts))) = (openai, role, raw) {
            for part in parts {
                match attachment(part) {
                    Some(Attachment::Image(i)) => images.push(i),
                    Some(Attachment::Text(t)) => add_line(&mut content, &t),
                    None => add_line(&mut content, &text_content(Some(&json!([part])))?),
                }
            }
        } else {
            content = text_content(raw)?;
        }
        if role != "user" && role != "assistant" {
            return invalid("Unsupported message role.");
        }
        if let Some(calls) = get(message, "tool_calls") {
            let (true, Some(calls)) = (role == "assistant", calls.as_array()) else {
                return invalid("Invalid tool_calls.");
            };
            uses = calls
                .iter()
                .map(|t| {
                    let f = t.get("function").unwrap_or(&Value::Null);
                    let (Some(id), Some(name), Some(args)) =
                        (get_str(t, "id"), get_str(f, "name"), get_str(f, "arguments"))
                    else {
                        return invalid("Invalid tool call.");
                    };
                    let input: Value =
                        serde_json::from_str(args).map_err(|_| bad("Tool arguments must be valid JSON."))?;
                    if !input.is_object() {
                        return invalid("Tool arguments must be an object.");
                    }
                    Ok(json!({ "toolUseId": id, "name": name, "input": input }))
                })
                .collect::<Result<_>>()?;
        }
        push_turn(&mut history, role == "user", or(content, EMPTY), uses, results, &model);
        if !images.is_empty()
            && let Some(user) = history.last_mut().and_then(|t| t.get_mut("userInputMessage"))
        {
            match user.get_mut("images").and_then(Value::as_array_mut) {
                Some(list) => list.extend(images),
                None => user["images"] = Value::Array(images),
            }
        }
    }
    if history.is_empty() {
        return invalid("At least one user message is required.");
    }
    let filler =
        |text: &str| json!({ "userInputMessage": { "content": text, "modelId": model, "origin": "AI_EDITOR" } });
    if user_of(&history[0]).is_none() {
        history.insert(0, filler("Continue the conversation."));
    }
    if history.last().is_some_and(|t| user_of(t).is_none()) {
        history.push(filler("Continue."));
    }
    pair_tools(&mut history, &names);
    tool_names.retain(|kiro, client| kiro != client);
    tool_sizes.sort_by_key(|t| std::cmp::Reverse(t.tokens));
    let mut prepared = Prepared {
        model,
        conversation: Conversation {
            id: uuid::Uuid::new_v4().to_string(),
            system: system.trim().to_owned(),
            turns: history,
            tools: kiro_tools,
        },
        stream: body.get("stream") == Some(&json!(true)),
        include_usage: body.pointer("/stream_options/include_usage") == Some(&json!(true)),
        ignored,
        max_tokens,
        stop_sequences,
        tool_names,
        tool_sizes,
        payload: Value::Null,
        estimated_input: 0,
    };
    prepared.rebuild();
    Ok(prepared)
}

/// Appends a turn, merging it into the previous one when the role repeats.
fn push_turn(
    history: &mut Vec<Value>,
    user: bool,
    content: String,
    uses: Vec<Value>,
    results: Vec<Value>,
    model: &str,
) {
    let key = if user {
        "userInputMessage"
    } else {
        "assistantResponseMessage"
    };
    if let Some(previous) = history.last_mut().and_then(|t| t.get_mut(key)) {
        let old = get_str(previous, "content").unwrap_or_default();
        previous["content"] = json!(format!("{old}\n{content}"));
        if !results.is_empty() {
            if previous.pointer("/userInputMessageContext/toolResults").is_none() {
                previous["userInputMessageContext"] = json!({ "toolResults": [] });
            }
            if let Some(list) = previous["userInputMessageContext"]["toolResults"].as_array_mut() {
                list.extend(results);
            }
        }
        if !uses.is_empty() {
            if previous.get("toolUses").is_none() {
                previous["toolUses"] = json!([]);
            }
            if let Some(list) = previous["toolUses"].as_array_mut() {
                list.extend(uses);
            }
        }
        return;
    }
    let mut value = Map::new();
    value.insert("content".into(), json!(content));
    if user {
        value.insert("modelId".into(), json!(model));
        value.insert("origin".into(), json!("AI_EDITOR"));
        if !results.is_empty() {
            value.insert("userInputMessageContext".into(), json!({ "toolResults": results }));
        }
    }
    if !uses.is_empty() {
        value.insert("toolUses".into(), Value::Array(uses));
    }
    history.push(json!({ key: value }));
}

fn append_text(message: &mut Value, text: &str, before: bool) {
    let current = get_str(message, "content").filter(|c| *c != EMPTY).unwrap_or_default();
    let parts = if before { [text, current] } else { [current, text] };
    let joined: Vec<&str> = parts.into_iter().filter(|p| !p.is_empty()).collect();
    message["content"] = json!(joined.join("\n"));
}

/// Text of a Kiro tool result.
pub fn result_text(r: &Value) -> String {
    list(r, "content").iter().filter_map(|c| get_str(c, "text")).collect()
}

/// Kiro needs every tool call answered in the very next user turn and declared in this
/// request's tool list. Claude Code breaks both routinely: compaction/title requests resend
/// the history without `tools`, MCP servers come and go mid-session, interrupted calls have
/// no result. Calls and results that cannot be paired are kept as plain text.
pub fn pair_tools(history: &mut [Value], names: &HashMap<String, String>) {
    let mut seen: HashSet<String> = HashSet::new();
    for i in 0..history.len() {
        if tool_uses(&history[i]).is_empty() {
            continue;
        }
        let answered: HashSet<String> = history.get(i + 1).map_or_else(HashSet::new, |next| {
            tool_results(next)
                .iter()
                .filter_map(|r| get_str(r, "toolUseId").map(str::to_owned))
                .collect()
        });
        let uses = tool_uses(&history[i]).to_vec();
        let assistant = &mut history[i]["assistantResponseMessage"];
        let mut kept = Vec::new();
        for mut u in uses {
            let id = get_str(&u, "toolUseId").unwrap_or_default().to_owned();
            let name = get_str(&u, "name").unwrap_or_default().to_owned();
            match names.get(&name) {
                Some(kiro) if answered.contains(&id) && seen.insert(id.clone()) => {
                    u["name"] = json!(kiro);
                    kept.push(u);
                }
                _ => {
                    let input = clip(&to_json(&u["input"]), FLATTENED_CHARS, " …");
                    append_text(assistant, &format!("[Called tool {name} ({id}) with {input}]"), false);
                }
            }
        }
        if kept.is_empty() {
            assistant.as_object_mut().map(|a| a.shift_remove("toolUses"));
        } else {
            assistant["toolUses"] = Value::Array(kept);
        }
    }
    for i in 0..history.len() {
        let results = tool_results(&history[i]).to_vec();
        if results.is_empty() {
            continue;
        }
        let mut calls: HashSet<String> = match i.checked_sub(1) {
            Some(p) => tool_uses(&history[p])
                .iter()
                .filter_map(|u| get_str(u, "toolUseId").map(str::to_owned))
                .collect(),
            None => HashSet::new(),
        };
        let mut kept = Vec::new();
        let mut loose = Vec::new();
        for r in results {
            let id = get_str(&r, "toolUseId").unwrap_or_default();
            if calls.remove(id) {
                kept.push(r);
            } else {
                let error = if get_str(&r, "status") == Some("error") {
                    " (error)"
                } else {
                    ""
                };
                let text = clip(&result_text(&r), FLATTENED_CHARS, " …");
                loose.push(format!("[Result of tool call {id}{error}: {text}]"));
            }
        }
        let user = &mut history[i]["userInputMessage"];
        if !loose.is_empty() {
            append_text(user, &loose.join("\n"), true);
        }
        if kept.is_empty() {
            drop_results(user);
        } else {
            user["userInputMessageContext"]["toolResults"] = Value::Array(kept);
        }
    }
}

/// Removes `toolResults`, and the context object with it when nothing else is in there.
pub fn drop_results(user: &mut Value) {
    let Some(map) = user.as_object_mut() else { return };
    if let Some(Value::Object(context)) = map.get_mut("userInputMessageContext") {
        context.shift_remove("toolResults");
        if context.is_empty() {
            map.shift_remove("userInputMessageContext");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &str = "iVBORw0KGgo=";
    fn image(data: &str) -> Value {
        json!({ "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": data } })
    }
    fn prepared(mode: ApiMode, messages: Value) -> Prepared {
        let body = json!({ "model": "claude-sonnet-5-5", "messages": messages,
            "tools": if mode == ApiMode::Anthropic { json!([{ "name": "Shot", "input_schema": { "type": "object" } }]) } else { json!([]) } });
        prepare(&body, mode, &Settings::default()).unwrap()
    }
    fn current(p: &Prepared) -> &Value {
        &p.payload["conversationState"]["currentMessage"]["userInputMessage"]
    }

    #[test]
    fn a_pasted_image_goes_to_kiro_and_stays_in_the_history() {
        let sent = json!([{ "format": "png", "source": { "bytes": PNG } }]);
        let first = json!({ "role": "user", "content": [image(PNG), { "type": "text", "text": "what is this?" }] });
        let p = prepared(ApiMode::Anthropic, json!([first]));
        assert_eq!(current(&p)["images"], sent);
        assert_eq!(current(&p)["content"], "what is this?");
        let p = prepared(
            ApiMode::Anthropic,
            json!([first, { "role": "assistant", "content": "a cat" }, { "role": "user", "content": "sure?" }]),
        );
        let state = &p.payload["conversationState"];
        assert_eq!(state["history"][0]["userInputMessage"]["images"], sent);
        assert!(current(&p).get("images").is_none());
    }

    #[test]
    fn images_of_messages_joined_into_one_turn_are_all_kept() {
        let p = prepared(
            ApiMode::Anthropic,
            json!([{ "role": "user", "content": [image("QQ==")] }, { "role": "user", "content": [image("Qg==")] }]),
        );
        let data: Vec<_> = list(current(&p), "images")
            .iter()
            .map(|i| &i["source"]["bytes"])
            .collect();
        assert_eq!(data, ["QQ==", "Qg=="]);
    }

    #[test]
    fn a_screenshot_from_a_tool_is_attached_next_to_its_result() {
        let p = prepared(
            ApiMode::Anthropic,
            json!([{ "role": "user", "content": "look" },
                { "role": "assistant", "content": [{ "type": "tool_use", "id": "t1", "name": "Shot", "input": {} }] },
                { "role": "user", "content": [{ "type": "tool_result", "tool_use_id": "t1", "content": [image(PNG)] }] }]),
        );
        assert_eq!(current(&p)["images"][0]["source"]["bytes"], PNG);
        assert_eq!(
            result_text(&current(&p)["userInputMessageContext"]["toolResults"][0]),
            "[image attached to this message]"
        );
    }

    #[test]
    fn what_kiro_cannot_take_becomes_a_note_instead_of_an_error() {
        let source = |v: Value| json!({ "type": "image", "source": v });
        for (block, note) in [
            (
                source(json!({ "type": "url", "url": "https://x.vn/a.png" })),
                "[image omitted",
            ),
            (
                source(json!({ "type": "base64", "media_type": "image/tiff", "data": PNG })),
                "[image omitted",
            ),
            (
                json!({ "type": "document", "source": { "type": "base64", "media_type": "application/pdf", "data": PNG } }),
                "[document omitted",
            ),
            (
                json!({ "type": "document", "title": "a.txt", "source": { "type": "text", "media_type": "text/plain", "data": "hello" } }),
                "[document a.txt]\nhello",
            ),
        ] {
            let p = prepared(ApiMode::Anthropic, json!([{ "role": "user", "content": [block] }]));
            let content = get_str(current(&p), "content").unwrap();
            assert!(content.starts_with(note), "{content}");
            assert!(current(&p).get("images").is_none());
        }
    }

    #[test]
    fn openai_clients_send_images_as_data_links() {
        let link = |url: &str| json!({ "type": "image_url", "image_url": { "url": url } });
        let p = prepared(
            ApiMode::OpenAi,
            json!([{ "role": "user", "content": [{ "type": "text", "text": "hi" }, link("data:image/jpeg;base64,QQ=="), link("https://x.vn/a.png")] }]),
        );
        assert_eq!(
            current(&p)["images"],
            json!([{ "format": "jpeg", "source": { "bytes": "QQ==" } }])
        );
        assert!(
            get_str(current(&p), "content")
                .unwrap()
                .starts_with("hi\n[image omitted")
        );
    }

    #[test]
    fn an_image_counts_as_an_image_not_as_a_megabyte_of_text() {
        let big = "A".repeat(4_000_000);
        let p = prepared(
            ApiMode::Anthropic,
            json!([{ "role": "user", "content": [image(&big)] }]),
        );
        assert!(
            (IMAGE_TOKENS..IMAGE_TOKENS + 200).contains(&p.estimated_input),
            "{}",
            p.estimated_input
        );
    }

    #[test]
    fn a_context_size_suffix_is_not_part_of_the_model() {
        assert_eq!(model_id("claude-opus-4-7[1m]"), "claude-opus-4.7");
    }

    #[test]
    fn older_or_short_claude_models_map_to_enabled_5_5_family() {
        let s = Settings::default();
        assert_eq!(
            resolve_model("claude-sonnet-5", &s.models).as_deref(),
            Some("claude-sonnet-5.5")
        );
        assert_eq!(
            resolve_model("claude-haiku-4.5", &s.models).as_deref(),
            Some("claude-haiku-5.5")
        );
        assert_eq!(
            resolve_model("claude-opus-4.6", &s.models).as_deref(),
            Some("claude-opus-5.5")
        );
        assert_eq!(resolve_model("unknown-model", &s.models), None);
    }
}
