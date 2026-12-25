//! Context trimming for Kiro. Every Kiro turn resends the whole conversation and Kiro has
//! no prompt caching, so old tool output is paid for again on every turn.
use crate::protocol::{
    Conversation, EMPTY, assistant_of, build_payload, chars, clip, drop_results, estimate_tokens, estimate_value,
    get_str, head, list, result_text, tail, to_json, tool_results, tool_uses, user_of,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

pub const CLEARED_RESULT: &str =
    "[Tool result cleared by gateway to save context. Re-run the tool if you need it again.]";
/// Results this short cost less than the placeholder is worth.
const MIN_RESULT_CHARS: usize = 200;
/// Strings in old tool arguments longer than this are shortened when clear_inputs is on.
const MAX_INPUT_STRING: usize = 300;
const TRANSCRIPT_RESULT_CHARS: usize = 1500;
const TRANSCRIPT_INPUT_CHARS: usize = 500;
const TRANSCRIPT_MAX_CHARS: usize = 500_000;
/// Not worth a summarizer call below this many tokens.
const MIN_COMPACT_TOKENS: i64 = 4000;

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClearOptions {
    pub trigger_tokens: i64,
    pub keep_tool_uses: usize,
    pub clear_inputs: bool,
}

pub fn conversation_tokens(c: &Conversation) -> i64 {
    estimate_value(&build_payload(c))
}

fn shrink(v: &Value) -> Value {
    match v {
        Value::String(s) if chars(s) > MAX_INPUT_STRING => json!(format!("[cleared by gateway: {} chars]", chars(s))),
        Value::Array(a) => a.iter().map(shrink).collect(),
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), shrink(v))).collect()),
        other => other.clone(),
    }
}

/// Replaces tool results older than the last `keep_tool_uses` calls by a placeholder. Pairs,
/// IDs and error status stay intact; the current turn is never touched. Deterministic.
/// Returns how many results were cleared and the tokens saved.
pub fn clear_tool_results(c: &mut Conversation, o: ClearOptions) -> (usize, i64) {
    let before = conversation_tokens(c);
    if before <= o.trigger_tokens {
        return (0, 0);
    }
    let order: Vec<String> = c
        .turns
        .iter()
        .flat_map(|t| {
            tool_uses(t)
                .iter()
                .filter_map(|u| get_str(u, "toolUseId").map(str::to_owned))
        })
        .collect();
    let keep: HashSet<&String> = order.iter().rev().take(o.keep_tool_uses).collect();
    let kept = |v: &Value| get_str(v, "toolUseId").is_some_and(|id| keep.contains(&id.to_owned()));
    let mut cleared = 0;
    let last = c.turns.len().saturating_sub(1);
    for turn in &mut c.turns[..last] {
        // A tool's images lie next to its results and go when none of those is kept.
        if !images(turn).is_empty() && !tool_results(turn).is_empty() && !tool_results(turn).iter().any(kept) {
            if let Some(user) = turn["userInputMessage"].as_object_mut() {
                user.shift_remove("images");
            }
            if let Some(Value::Array(results)) =
                turn.pointer_mut("/userInputMessage/userInputMessageContext/toolResults")
            {
                for r in results {
                    r["content"] = json!([{ "text": CLEARED_RESULT }]);
                    cleared += 1;
                }
            }
        }
        if let Some(Value::Array(results)) = turn.pointer_mut("/userInputMessage/userInputMessageContext/toolResults") {
            for r in results {
                if !kept(r) && result_text(r) != CLEARED_RESULT && chars(&result_text(r)) > MIN_RESULT_CHARS {
                    r["content"] = json!([{ "text": CLEARED_RESULT }]);
                    cleared += 1;
                }
            }
        } else if o.clear_inputs
            && let Some(Value::Array(uses)) = turn.pointer_mut("/assistantResponseMessage/toolUses")
        {
            for u in uses.iter_mut().filter(|u| !kept(u)) {
                u["input"] = shrink(&u["input"]);
            }
        }
    }
    (cleared, (before - conversation_tokens(c)).max(0))
}

fn images(turn: &Value) -> &[Value] {
    user_of(turn).map_or(&[], |u| list(u, "images"))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
pub fn sha256_hex(text: &str) -> String {
    hex(&Sha256::digest(text.as_bytes()))
}

/// Turn identity without per-request fields (the model can change between turns).
fn identity(turn: &Value) -> String {
    let mut turn = turn.clone();
    if let Some(Value::Object(user)) = turn.get_mut("userInputMessage") {
        user.shift_remove("modelId");
    }
    to_json(&turn)
}

/// hashes[i] identifies turns[0..=i]: h_i = sha256(h_{i-1} + turn_i).
pub fn prefix_hashes(turns: &[Value]) -> Vec<String> {
    let mut previous = String::new();
    turns
        .iter()
        .map(|t| {
            previous = sha256_hex(&format!("{previous}\n{}", identity(t)));
            previous.clone()
        })
        .collect()
}

/// Thread inside a Claude Code session: "main" for the main agent, "sub:<16 hex>" for a
/// subagent (system prompt + first user message), None for calls that get no mapping.
pub fn thread_key(agent: Option<&str>, c: &Conversation) -> Option<String> {
    match agent {
        Some("main") => Some("main".into()),
        Some("auto-mode" | "background") => None,
        _ => {
            let first = c.turns.first().and_then(user_of).and_then(|u| get_str(u, "content"));
            let seed = to_json(&json!([c.system, first.unwrap_or_default()]));
            Some(format!("sub:{}", &sha256_hex(&seed)[..16]))
        }
    }
}

fn turn_tokens(turn: &Value) -> i64 {
    estimate_value(turn)
}
pub fn history_tokens(turns: &[Value]) -> i64 {
    turns[..turns.len().saturating_sub(1)].iter().map(turn_tokens).sum()
}

/// A user message that answers no tool call.
fn starts_exchange(turn: &Value) -> bool {
    user_of(turn).is_some() && tool_results(turn).is_empty()
}
/// Turns the kept tail may begin with, so that no tool call is separated from its result:
/// a user message that answers no tool call, or an assistant turn (the summary then becomes
/// the user turn in front of it).
pub fn can_start_tail(turn: &Value) -> bool {
    starts_exchange(turn) || assistant_of(turn).is_some()
}

/// Index of the first turn to keep verbatim: the earliest user message after `from` whose
/// tail fits in `keep_tokens`. A session that works through one long prompt has no such
/// message (tg-gateway never compacted those), so there it falls back to an assistant turn.
/// Returns `from` when nothing new is worth summarizing.
pub fn choose_cut(turns: &[Value], keep_tokens: i64, from: usize) -> usize {
    let pick = |ok: fn(&Value) -> bool| {
        let (mut cut, mut tail) = (from, 0);
        for i in (from + 1..turns.len()).rev() {
            tail += turn_tokens(&turns[i]);
            if ok(&turns[i]) && (cut == from || tail <= keep_tokens) {
                cut = i;
            }
            if tail > keep_tokens && cut != from {
                break;
            }
        }
        let summarized: i64 = turns[from..cut].iter().map(turn_tokens).sum();
        if summarized >= MIN_COMPACT_TOKENS { cut } else { from }
    };
    let cut = pick(starts_exchange);
    if cut > from { cut } else { pick(can_start_tail) }
}

fn result_excerpt(text: &str) -> String {
    let n = chars(text);
    if n <= TRANSCRIPT_RESULT_CHARS {
        return text.to_owned();
    }
    let front = TRANSCRIPT_RESULT_CHARS / 3;
    let back = TRANSCRIPT_RESULT_CHARS - front;
    format!(
        "{} … [{} chars omitted] … {}",
        head(text, front),
        n - front - back,
        tail(text, back)
    )
}
fn tool_arguments(input: &Value) -> String {
    let mut other = input.as_object().cloned().unwrap_or_default();
    let mut parts = Vec::new();
    for key in ["file_path", "path", "command"] {
        if let Some(Value::String(v)) = other.shift_remove(key) {
            parts.push(format!("{key}={}", clip(&to_json(&v), TRANSCRIPT_INPUT_CHARS, "…")));
        }
    }
    parts.push(clip(&to_json(&other), TRANSCRIPT_INPUT_CHARS, "…"));
    parts.join(" ")
}

/// Plain-text transcript of `turns` for the summarizer, continuing `previous` if given.
pub fn render_transcript(turns: &[Value], previous: &str) -> String {
    let mut lines = Vec::new();
    if !previous.is_empty() {
        lines.push("## Summary of the conversation before this point".to_owned());
        lines.push(previous.to_owned());
        lines.push(String::new());
    }
    lines.push("## Conversation".into());
    for turn in turns {
        let content = user_of(turn)
            .or(assistant_of(turn))
            .and_then(|m| get_str(m, "content"))
            .filter(|c| !c.is_empty() && *c != EMPTY);
        for r in tool_results(turn) {
            let status = get_str(r, "status").map(|s| format!(", {s}")).unwrap_or_default();
            let id = get_str(r, "toolUseId").unwrap_or_default();
            lines.push(format!(
                "Tool result ({id}{status}): {}",
                result_excerpt(&result_text(r))
            ));
        }
        if let Some(c) = content {
            let who = if user_of(turn).is_some() { "User" } else { "Assistant" };
            lines.push(format!("{who}: {c}"));
        }
        match images(turn).len() {
            0 => {}
            1 => lines.push("User attached 1 image".into()),
            n => lines.push(format!("User attached {n} images")),
        }
        for u in tool_uses(turn) {
            let (name, id) = (
                get_str(u, "name").unwrap_or_default(),
                get_str(u, "toolUseId").unwrap_or_default(),
            );
            lines.push(format!(
                "Assistant called {name} ({id}): {}",
                tool_arguments(&u["input"])
            ));
        }
    }
    let text = lines.join("\n");
    if chars(&text) <= TRANSCRIPT_MAX_CHARS {
        return text;
    }
    let front = TRANSCRIPT_MAX_CHARS / 5;
    format!(
        "{}\n[… middle omitted …]\n{}",
        head(&text, front),
        tail(&text, TRANSCRIPT_MAX_CHARS - front)
    )
}

pub fn summary_request(transcript: &str) -> String {
    [
        "You are compacting the history of a conversation between a user and an AI coding agent so the agent can continue without the full history.",
        "Write a dense, factual summary that preserves:",
        "- the user's goals, requirements and preferences (quote exact wording when it matters);",
        "- decisions made and why;",
        "- files, functions and identifiers touched, and their current state;",
        "- commands run and the results that still matter (errors, test outcomes);",
        "- what is finished, what is in progress and the next steps.",
        "Do not continue the conversation, do not call tools, output only the summary.",
        "",
        transcript,
    ]
    .join("\n")
}

/// Replaces turns[..cut] with `summary`. Before an assistant turn the summary becomes a user
/// turn of its own; otherwise it goes into the first kept user turn, whose tool results (if
/// their calls were summarized away) become plain text.
pub fn apply_summary(turns: &[Value], cut: usize, summary: &str) -> Vec<Value> {
    let mut kept = turns[cut..].to_vec();
    let intro = format!("[Summary of the earlier conversation, written by the gateway]\n{summary}\n[End of summary]");
    if assistant_of(&kept[0]).is_some() {
        // Same model and origin as the turns around it.
        let mut user = turns.iter().find_map(user_of).cloned().unwrap_or(json!({}));
        user["content"] = json!(intro);
        drop_results(&mut user);
        user.as_object_mut().map(|u| u.shift_remove("images"));
        kept.insert(0, json!({ "userInputMessage": user }));
        return kept;
    }
    let mut parts = vec![intro];
    let results: Vec<String> = tool_results(&kept[0])
        .iter()
        .map(|r| {
            let error = if get_str(r, "status") == Some("error") {
                " (error)"
            } else {
                ""
            };
            format!(
                "- {}{error}: {}",
                get_str(r, "toolUseId").unwrap_or_default(),
                result_text(r)
            )
        })
        .collect();
    if !results.is_empty() {
        parts.push(format!("Results of the last tool calls:\n{}", results.join("\n")));
    }
    let first = &mut kept[0]["userInputMessage"];
    if let Some(c) = get_str(first, "content").filter(|c| !c.is_empty() && *c != EMPTY) {
        parts.push(c.to_owned());
    }
    first["content"] = json!(parts.join("\n\n"));
    drop_results(first);
    kept
}

/// What a Kiro request is made of, for the dashboard (token estimates only, no content).
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextBreakdown {
    pub system: i64,
    pub tools: i64,
    /// User and assistant text of earlier turns.
    pub messages: i64,
    pub tool_results: i64,
    pub tool_inputs: i64,
    /// The current user turn: new message and the results of the tools it answers.
    pub current: i64,
}

pub fn context_breakdown(c: &Conversation) -> ContextBreakdown {
    let text = |m: Option<&Value>| estimate_tokens(m.and_then(|m| get_str(m, "content")).unwrap_or_default());
    let pictures = |t: &Value| images(t).len() as i64 * crate::protocol::IMAGE_TOKENS;
    let size = |list: &[Value]| {
        if list.is_empty() {
            0
        } else {
            estimate_tokens(&to_json(&list))
        }
    };
    let mut b = ContextBreakdown {
        system: estimate_tokens(&c.system),
        tools: size(&c.tools),
        ..Default::default()
    };
    if let Some((current, earlier)) = c.turns.split_last() {
        b.current = text(user_of(current)) + size(tool_results(current)) + pictures(current);
        for turn in earlier {
            b.messages += text(user_of(turn).or(assistant_of(turn))) + pictures(turn);
            b.tool_results += size(tool_results(turn));
            b.tool_inputs += size(tool_uses(turn));
        }
    }
    b
}

/// Cache key: the Kiro payload without per-request IDs, plus the stop sequences.
pub fn response_key(payload: &Value, stop_sequences: &[String]) -> String {
    let mut p = payload.as_object().cloned().unwrap_or_default();
    p.shift_remove("profileArn");
    let mut state = match p.shift_remove("conversationState") {
        Some(Value::Object(s)) => s,
        _ => Map::new(),
    };
    state.shift_remove("conversationId");
    p.insert("conversationState".into(), Value::Object(state));
    if !stop_sequences.is_empty() {
        p.insert("stopSequences".into(), json!(stop_sequences));
    }
    sha256_hex(&to_json(&p))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One prompt, then `rounds` tool calls: how Claude Code works through a long task.
    fn one_prompt(rounds: usize) -> Vec<Value> {
        let mut turns =
            vec![json!({ "userInputMessage": { "content": "fix it", "modelId": "m", "origin": "AI_EDITOR" } })];
        for i in 0..rounds {
            turns.push(json!({ "assistantResponseMessage": { "content": "ok", "toolUses": [{ "toolUseId": format!("t{i}"), "name": "Read", "input": {} }] } }));
            turns.push(json!({ "userInputMessage": { "content": EMPTY, "modelId": "m", "origin": "AI_EDITOR",
                "userInputMessageContext": { "toolResults": [{ "toolUseId": format!("t{i}"), "content": [{ "text": "x".repeat(4000) }], "status": "success" }] } } }));
        }
        turns
    }

    #[test]
    fn a_session_with_one_prompt_can_be_compacted_without_splitting_a_tool_pair() {
        let turns = one_prompt(10);
        let cut = choose_cut(&turns, 3000, 0);
        assert!(cut > 0 && cut < turns.len());
        assert!(turns[cut..].iter().map(turn_tokens).sum::<i64>() <= 3000);
        assert_eq!(choose_cut(&turns, 3000, cut), cut, "nothing new to summarize");
        let out = apply_summary(&turns, cut, "SUMMARY");
        let first = user_of(&out[0]).unwrap();
        assert!(get_str(first, "content").unwrap().contains("SUMMARY"));
        assert_eq!(get_str(first, "modelId"), Some("m"));
        assert!(first.get("userInputMessageContext").is_none());
        // Roles alternate and every result still follows its call.
        for pair in out.windows(2) {
            assert_ne!(user_of(&pair[0]).is_some(), user_of(&pair[1]).is_some());
            let calls: Vec<_> = tool_uses(&pair[0]).iter().map(|u| &u["toolUseId"]).collect();
            let results: Vec<_> = tool_results(&pair[1]).iter().map(|r| &r["toolUseId"]).collect();
            assert_eq!(calls, results);
        }
    }

    #[test]
    fn short_conversations_are_not_worth_a_summary() {
        assert_eq!(choose_cut(&one_prompt(2), 100, 0), 0);
    }

    fn with_image(turn: &mut Value) {
        turn["userInputMessage"]["images"] = json!([{ "format": "png", "source": { "bytes": "A".repeat(100_000) } }]);
    }

    #[test]
    fn old_screenshots_are_cleared_with_their_results() {
        let mut turns = one_prompt(6);
        for turn in turns.iter_mut().skip(2).step_by(2) {
            with_image(turn);
        }
        let mut c = Conversation {
            turns,
            ..Default::default()
        };
        let options = ClearOptions {
            trigger_tokens: 1000,
            keep_tool_uses: 2,
            clear_inputs: false,
        };
        clear_tool_results(&mut c, options);
        let left: Vec<bool> = c
            .turns
            .iter()
            .skip(2)
            .step_by(2)
            .map(|t| user_of(t).unwrap().get("images").is_some())
            .collect();
        assert_eq!(left, [false, false, false, false, true, true]);
    }

    #[test]
    fn a_summary_does_not_carry_the_first_prompts_image_but_says_there_was_one() {
        let mut turns = one_prompt(10);
        with_image(&mut turns[0]);
        let cut = choose_cut(&turns, 3000, 0);
        let out = apply_summary(&turns, cut, "SUMMARY");
        assert!(user_of(&out[0]).unwrap().get("images").is_none());
        assert!(render_transcript(&turns[..1], "").contains("User attached 1 image"));
    }
}
