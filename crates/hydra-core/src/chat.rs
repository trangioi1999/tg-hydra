//! One request from Claude Code (or another client) to an answer, over the chosen route.
use crate::app::{App, Running, lock};
use crate::cache::Held;
use crate::clients::{detect_agent, detect_client, detect_session};
use crate::context::{
    ClearOptions, apply_summary, can_start_tail, choose_cut, clear_tool_results, context_breakdown,
    conversation_tokens, history_tokens, prefix_hashes, render_transcript, response_key, summary_request, thread_key,
};
use crate::db::{Payload, now_ms};
use crate::error::{HttpError, Result, err};
use crate::format::Formatter;
use crate::kiro::Link;
use crate::live::{Capture, LiveOutput, SseReader, Trace};
use crate::protocol::{
    ApiMode, Conversation, Prepared, build_payload, estimate_tokens, estimate_value, get, get_str, list, model_id,
    prepare, to_json,
};
use crate::routes::{
    GatewayEntry, Mode, Route, explain, gateway_secret, headers_secret, parse_headers, proxy_auth, scrub,
};
use crate::settings::Settings;
use crate::upstream_stream::{Completion, Delta, EventDecoder, StopReason};
use axum::body::{Body, Bytes};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::Response;
use serde_json::{Value, json};
use std::borrow::Cow;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

/// Hard cap per request; `timeoutSeconds` only limits silence from the other side.
const MAX_REQUEST: Duration = Duration::from_secs(30 * 60);
/// Requests at once above this get 429 (each one holds memory).
const MAX_RUNNING: usize = 64;
const QUEUE_MAX: Duration = Duration::from_secs(300);
const MAX_OUTPUT: usize = 16 * 1024 * 1024;
/// Marks requests this server forwards, so a gateway that leads back here is noticed.
pub const HOP: &str = "x-tg-hydra";

type Head = (u16, HeaderMap);
/// Response headers of an answer.
type Headers = Vec<(Cow<'static, str>, String)>;

fn header_map(headers: Headers) -> HeaderMap {
    headers
        .into_iter()
        .filter_map(|(k, v)| Some((HeaderName::try_from(k.as_ref()).ok()?, HeaderValue::from_str(&v).ok()?)))
        .collect()
}

/// The client's side of a running request.
struct Out {
    head: Option<oneshot::Sender<Head>>,
    body: mpsc::Sender<Bytes>,
}
impl Out {
    fn start(&mut self, status: u16, headers: Headers) {
        if let Some(head) = self.head.take() {
            let _ = head.send((status, header_map(headers)));
        }
    }
    async fn write(&self, bytes: impl Into<Bytes>) {
        let _ = self.body.send(bytes.into()).await;
    }
}

/// How a request ended; `last` is sent to the client after the row is stored.
struct Done {
    status: u16,
    code: Option<String>,
    message: Option<String>,
    last: Last,
}
enum Last {
    /// The whole answer.
    Reply(Headers, String),
    /// The end of a stream already started.
    Tail(String),
}

/// What the history keeps about one request, filled in while it runs.
struct Record {
    id: String,
    started: i64,
    run: Running,
    capture: Option<Capture>,
    result: Option<Completion>,
    /// The other side accepted the request, so its tokens count.
    sent: bool,
    /// Answered without calling Kiro.
    free: bool,
    optimizations: Vec<String>,
    saved: i64,
    host: Option<String>,
    /// The Kiro account that answered.
    account: Option<String>,
    ttfb: Option<i64>,
    /// Session thread and identical-request queues, held until the answer is stored.
    held: Vec<Held>,
    cache: Option<(String, Duration)>,
    turn: Option<String>,
}

impl Record {
    fn new(id: String) -> Record {
        Record {
            id,
            started: now_ms(),
            run: Running {
                trace: Arc::new(Mutex::new(Trace::default())),
                live: Arc::new(Mutex::new(LiveOutput::default())),
                cancel: CancellationToken::new(),
            },
            capture: None,
            result: None,
            sent: false,
            free: false,
            optimizations: vec![],
            saved: 0,
            host: None,
            account: None,
            ttfb: None,
            held: vec![],
            cache: None,
            turn: None,
        }
    }
    fn trace(&self, f: impl FnOnce(&mut Trace)) {
        f(&mut lock(&self.run.trace));
    }
    /// Text on its way to the client, copied for the live view and the capture.
    fn note(&mut self, text: &str) {
        lock(&self.run.live).append(text);
        if let Some(c) = &mut self.capture {
            c.append(text);
        }
    }
    fn calling(&mut self, host: String) {
        self.trace(|t| t.begin("upstream", &host));
        self.host = Some(host);
    }
    fn answered(&mut self, ok: bool) {
        let ms = lock(&self.run.trace).elapsed_ms();
        self.ttfb.get_or_insert(ms);
        self.trace(|t| t.end("upstream", if ok { "done" } else { "error" }, None));
    }
    /// Kiro's region, and so its address, depends on the account.
    fn answered_by(&mut self, response: &reqwest::Response, account: String) {
        self.host = Some(crate::routes::host_of(response.url().as_str()));
        self.account = Some(account);
        self.answered(true);
    }
    fn result(&mut self) -> &mut Completion {
        self.result.get_or_insert_default()
    }

    /// Stores the outcome and counts it. Queues held by this request open afterwards, so
    /// the next one finds the answer in the cache.
    fn finish(mut self, app: &App, settings: &Settings, status: u16, code: Option<&str>, message: Option<&str>) {
        self.trace(|t| {
            t.end_all(if status >= 400 { "error" } else { "done" });
            let last = if status >= 400 { "error" } else { "done" };
            t.mark(last, last, code.unwrap_or_default());
        });
        let mut result = self.result.take().unwrap_or_default();
        result.finalize();
        if let Some((key, ttl)) = self.cache.take().filter(|_| status == 200) {
            app.cache.put(key, result.clone(), ttl);
        }
        if let Some(turn) = self.turn.take() {
            app.turn(turn, status == 200 && !result.tools.is_empty());
        }
        let u = &result.usage;
        let source = |reported| {
            match (self.sent, reported) {
                (false, _) => "unknown",
                (true, true) => "reported",
                (true, false) => "estimated",
            }
            .to_owned()
        };
        let (input, output) = if self.sent {
            (u.input_tokens, u.output_tokens)
        } else {
            (0, 0)
        };
        let estimated = if self.free {
            0.0
        } else {
            (input as f64 * settings.input_credits_per_million + output as f64 * settings.output_credits_per_million)
                / 1e6
        };
        let (elapsed, steps) = {
            let t = lock(&self.run.trace);
            (t.elapsed_ms(), to_json(&t.steps()))
        };
        let text = |s: Option<&str>| s.map(scrub);
        let values = vec![
            ("finished", now_ms().into()),
            ("status", i64::from(status).into()),
            ("latency", elapsed.into()),
            ("input_tokens", input.into()),
            ("output_tokens", output.into()),
            ("input_source", source(u.input_reported).into()),
            ("output_source", source(u.output_reported).into()),
            ("reported_credits", u.reported_credits.into()),
            ("estimated_credits", estimated.into()),
            ("context_percent", u.context_percent.into()),
            ("cost_usd", u.cost_usd.into()),
            ("error_code", text(code).into()),
            ("error_message", text(message).into()),
            ("optimizations", self.optimizations.join(",").into()),
            ("saved_tokens", self.saved.into()),
            ("upstream_host", self.host.clone().into()),
            ("account", self.account.clone().into()),
            ("ttfb", self.ttfb.into()),
            ("steps", steps.into()),
        ];
        // The setting now, not at the start: capture may have been turned off meanwhile.
        let keep = match app.settings().capture_payloads.as_str() {
            "all" => true,
            "errors" => status >= 400,
            _ => false,
        };
        let payload = self.capture.take().filter(|_| keep).map(|c| Payload {
            request: c.request,
            response: c.response,
            truncated: c.truncated,
        });
        if let Err(e) = app.db.finish_request(&self.id, values, payload, now_ms()) {
            tracing::error!("history: {e}");
        }
        lock(&app.running).remove(&self.id);
        app.touch();
        app.publish(&self.id);
    }
}

/// Error body in the client's dialect.
pub fn error_body(mode: ApiMode, e: &HttpError, id: Option<&str>) -> String {
    let error = json!({ "type": e.code, "code": e.code, "message": scrub(&e.message) });
    let mut body = match mode {
        ApiMode::Anthropic => json!({ "type": "error", "error": error }),
        ApiMode::OpenAi => json!({ "error": error }),
    };
    if let Some(id) = id {
        body["request_id"] = json!(id);
    }
    to_json(&body)
}

/// Failures an automatic retry cannot fix, or that were already paid for.
fn no_retry(e: &HttpError, sent: bool) -> bool {
    sent || [
        "session_busy",
        "cancelled",
        "proxy_auth",
        "proxy_missing",
        "gateway_missing",
        "gateway_loop",
        "kiro_key_rejected",
        "credentials_missing",
        "credentials_invalid",
    ]
    .contains(&e.code.as_str())
}

pub struct Incoming {
    pub mode: ApiMode,
    pub path: &'static str,
    pub query: Option<String>,
    pub headers: HeaderMap,
    pub body: Body,
}

/// Runs the request in its own task: it ends with a stored result even when the client goes
/// away, which cancels it.
pub async fn chat(app: Arc<App>, incoming: Incoming) -> Response {
    let mode = incoming.mode;
    let (head_tx, head_rx) = oneshot::channel();
    let (body_tx, body_rx) = mpsc::channel(64);
    app.touch();
    tokio::spawn(serve(app, incoming, head_tx, body_tx));
    let (status, headers) = head_rx.await.unwrap_or((500, HeaderMap::new()));
    if status == 500 && headers.is_empty() {
        let body = error_body(mode, &err(500, "internal_error", "tg-hydra internal error."), None);
        return Response::builder().status(500).body(body.into()).unwrap_or_default();
    }
    let stream = futures_util::StreamExt::map(tokio_stream::wrappers::ReceiverStream::new(body_rx), |b| {
        Ok::<_, std::convert::Infallible>(b)
    });
    let mut response = Response::new(Body::from_stream(stream));
    *response.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY);
    *response.headers_mut() = headers;
    response
}

async fn serve(app: Arc<App>, incoming: Incoming, head: oneshot::Sender<Head>, body: mpsc::Sender<Bytes>) {
    let mode = incoming.mode;
    let prefix = if mode == ApiMode::OpenAi { "chatcmpl-" } else { "msg_" };
    let mut rec = Record::new(format!("{prefix}{}", uuid::Uuid::new_v4()));
    let settings = app.settings();
    let mut out = Out { head: Some(head), body };
    let client = detect_client(&incoming.headers);
    let agent: String = header(&incoming.headers, "user-agent").chars().take(300).collect();
    let begun = app
        .db
        .insert_request(&rec.id, rec.started, incoming.path, client)
        .and_then(|()| app.db.update_request(&rec.id, vec![("user_agent", agent.into())]));
    if let Err(e) = begun {
        let headers = vec![("content-type".into(), "application/json".into())];
        out.start(500, headers);
        return out.write(error_body(mode, &e, None)).await;
    }
    rec.trace(|t| t.mark("received", "done", client));
    let full = {
        let mut running = lock(&app.running);
        let full = running.len() >= MAX_RUNNING;
        running.insert(rec.id.clone(), rec.run.clone());
        full
    };
    let cancel = rec.run.cancel.clone();
    let gone = out.body.clone();
    let outcome = {
        let flow = async {
            if full {
                return Err(err(
                    429,
                    "too_many_running",
                    "Too many requests at once. Try again shortly.",
                ));
            }
            run(&app, &settings, &mut rec, &mut out, incoming).await
        };
        tokio::select! {
            r = flow => r,
            () = cancel.cancelled() => Err(err(499, "cancelled", "Request stopped from tg-hydra.")),
            () = gone.closed() => Err(err(499, "client_disconnect", "The client disconnected.")),
            () = tokio::time::sleep(MAX_REQUEST) => Err(err(504, "timeout", "Request ran longer than 30 minutes.")),
        }
    };
    let id = rec.id.clone();
    let done = outcome.unwrap_or_else(|e| {
        let started = out.head.is_none();
        let last = if started {
            Last::Tail(Formatter::new(mode, &id, "").error(&e.code, &scrub(&e.message)))
        } else {
            let mut headers = vec![
                ("content-type".into(), "application/json".into()),
                ("x-request-id".into(), id.clone()),
            ];
            if no_retry(&e, rec.sent) {
                headers.push(("x-should-retry".into(), "false".into()));
            }
            Last::Reply(headers, error_body(mode, &e, Some(&id)))
        };
        Done {
            status: e.status,
            code: Some(e.code),
            message: Some(e.message),
            last,
        }
    });
    let (headers, text) = match done.last {
        Last::Reply(headers, text) => (headers, text),
        Last::Tail(text) => (vec![], text),
    };
    rec.note(&text);
    rec.finish(
        &app,
        &settings,
        done.status,
        done.code.as_deref(),
        done.message.as_deref(),
    );
    out.start(done.status, headers);
    if !text.is_empty() {
        out.write(text).await;
    }
}

fn header<'a>(h: &'a HeaderMap, name: &str) -> &'a str {
    h.get(name).and_then(|v| v.to_str().ok()).unwrap_or_default()
}

async fn run(app: &Arc<App>, s: &Settings, rec: &mut Record, out: &mut Out, incoming: Incoming) -> Result<Done> {
    let route = app.connections().route();
    let (mode, name) = match &route {
        Ok(r) => (r.mode, r.name.clone()),
        Err(_) => (app.connections().mode, String::new()),
    };
    let provider = if mode == Mode::Gateway { "gateway" } else { "kiro" };
    app.db.update_request(
        &rec.id,
        vec![
            ("mode", mode.name().to_owned().into()),
            ("route", name.into()),
            ("provider", provider.to_owned().into()),
        ],
    )?;
    if s.capture_payloads != "off" {
        rec.capture = Some(Capture::default());
    }
    let limit = s.body_limit_mib as usize * 1024 * 1024;
    let body = axum::body::to_bytes(incoming.body, limit).await.map_err(|_| {
        err(
            413,
            "body_too_large",
            format!(
                "Request is larger than {} MiB. Raise the limit in Settings.",
                s.body_limit_mib
            ),
        )
    })?;
    if let Some(c) = &mut rec.capture {
        c.set_request(&String::from_utf8_lossy(&body));
    }
    let mut raw: Value =
        serde_json::from_slice(&body).map_err(|_| err(400, "invalid_json", "The request is not valid JSON."))?;
    let session = detect_session(&incoming.headers, &raw);
    let agent = detect_agent(&incoming.headers, &raw);
    let model = get_str(&raw, "model")
        .unwrap_or_default()
        .chars()
        .take(160)
        .collect::<String>();
    app.db.update_request(
        &rec.id,
        vec![
            ("model", model.clone().into()),
            ("agent", agent.clone().into()),
            ("claude_session", session.clone().into()),
        ],
    )?;
    app.publish(&rec.id);
    if !s.enabled {
        return Err(err(503, "paused", "tg-hydra is paused. Resume it in Settings."));
    }
    let route = route?;
    app.rate_limit(s.requests_per_minute)?;
    if let Some(session) = &session {
        rec.turn = Some(format!("{session} {}", agent.as_deref().unwrap_or_default()));
    }
    if let Some(gateway) = &route.gateway {
        let request = Forward {
            path: incoming.path,
            query: incoming.query.as_deref(),
            headers: &incoming.headers,
            body,
        };
        return forward(app, s, rec, out, &route, gateway, request, raw).await;
    }
    if let Some((target, opt)) = routed_model(&model, agent.as_deref(), s) {
        raw["model"] = json!(target);
        rec.optimizations.push(opt.into());
    }
    let prepared = prepare(&raw, incoming.mode, s)?;
    kiro(app, s, rec, out, &route, incoming.mode, prepared, session, agent).await
}

/// Claude Code's auto-mode classifier and background side calls can use a cheaper enabled model.
fn routed_model<'a>(model: &str, agent: Option<&str>, s: &'a Settings) -> Option<(&'a str, &'static str)> {
    let (chosen, tag) = match agent {
        Some("auto-mode") if !s.auto_mode_model.is_empty() => (s.auto_mode_model.as_str(), "auto_mode_model"),
        Some("background") if !s.background_model.is_empty() => (s.background_model.as_str(), "background_model"),
        _ => return None,
    };
    let id = model_id(chosen);
    (s.models.iter().any(|m| model_id(m) == id) && model_id(model) != id).then_some((chosen, tag))
}

fn stream_headers(mut headers: Headers) -> Headers {
    headers.push(("content-type".into(), "text/event-stream; charset=utf-8".into()));
    headers.push(("x-accel-buffering".into(), "no".into()));
    headers
}
fn json_headers(mut headers: Headers) -> Headers {
    headers.push(("content-type".into(), "application/json".into()));
    headers
}
fn base_headers(rec: &Record) -> Headers {
    vec![
        ("x-request-id".into(), rec.id.clone()),
        ("cache-control".into(), "no-store".into()),
    ]
}

/// Answers without calling Kiro (a 1-token probe or a cached answer); costs no credit.
fn replay(rec: &mut Record, mode: ApiMode, p: &Prepared, mut answer: Completion, tag: &str) -> Done {
    rec.sent = true;
    rec.free = true;
    rec.cache = None;
    rec.optimizations.push(tag.into());
    rec.saved += p.estimated_input;
    answer.finalize();
    let mut f = Formatter::new(mode, &rec.id, &p.model);
    let mut headers = base_headers(rec);
    headers.push(("x-tg-hydra-answer".into(), tag.into()));
    let last = if p.stream {
        let mut text = f.start(answer.usage.input_tokens);
        if !answer.text.is_empty() {
            text += &f.text(&answer.text);
        }
        for t in &answer.tools {
            text += &f.tool(t);
        }
        text += &f.finish(&answer, p.include_usage);
        Last::Reply(stream_headers(headers), text)
    } else {
        Last::Reply(json_headers(headers), to_json(&f.json(&answer)))
    };
    rec.result = Some(answer);
    Done {
        status: 200,
        code: None,
        message: None,
        last,
    }
}

#[allow(clippy::too_many_arguments)]
async fn kiro(
    app: &Arc<App>,
    s: &Settings,
    rec: &mut Record,
    out: &mut Out,
    route: &Route,
    mode: ApiMode,
    mut p: Prepared,
    session: Option<String>,
    agent: Option<String>,
) -> Result<Done> {
    let client = app.client(route.proxy.as_ref())?;
    let link = Link {
        client: &client,
        proxy: route.proxy.as_ref(),
        settings: s,
    };
    app.db.update_request(
        &rec.id,
        vec![("model", p.model.clone().into()), ("streamed", p.stream.into())],
    )?;
    if p.max_tokens == Some(1) {
        // Kiro has no output limit, so Claude Code's 1-token quota probe would be a full,
        // paid answer. Answer it here: empty text, stopped by max_tokens.
        let mut local = Completion::new(p.estimated_input);
        local.stop_reason = Some(StopReason::MaxTokens);
        rec.trace(|t| t.mark("local", "done", "max_tokens_1"));
        return Ok(replay(rec, mode, &p, local, "local_reply"));
    }
    // Turns as the client sent them: session hashes and compaction both use these.
    let original = p.conversation.turns.clone();
    let thread = session
        .as_ref()
        .filter(|_| s.persistent_sessions)
        .and_then(|_| thread_key(agent.as_deref(), &p.conversation));
    let mut action = "none";
    let mut waited = None;
    if let (Some(session), Some(thread)) = (&session, &thread) {
        // One Claude Code session thread is one Kiro conversation, used one request at a time.
        rec.trace(|t| t.begin("queue", ""));
        let clock = std::time::Instant::now();
        let held = timeout(QUEUE_MAX, app.locks.acquire(&format!("session\n{session}\n{thread}")))
            .await
            .map_err(|_| {
                err(
                    409,
                    "session_busy",
                    "Another request in this Claude session is still running.",
                )
            })?;
        rec.held.push(held);
        let ms = clock.elapsed().as_millis() as i64;
        rec.trace(|t| t.end("queue", "done", Some(&format!("{ms} ms"))));
        waited = Some(ms);
        let (id, how) = app
            .db
            .resolve_session(session, thread, &prefix_hashes(&original), now_ms())?;
        p.conversation.id = id;
        p.rebuild();
        action = how;
    }
    let dropped: Vec<i64> = p.tool_sizes.iter().filter(|t| t.dropped).map(|t| t.tokens).collect();
    if !dropped.is_empty() {
        rec.optimizations.push(format!("tools_dropped:{}", dropped.len()));
        rec.saved += dropped.iter().sum::<i64>();
    }
    if s.clear_tool_results {
        let options = ClearOptions {
            trigger_tokens: s.clear_trigger_tokens,
            keep_tool_uses: s.clear_keep_tool_uses as usize,
            clear_inputs: s.clear_tool_inputs,
        };
        let (cleared, saved) = clear_tool_results(&mut p.conversation, options);
        if cleared > 0 || saved > 0 {
            p.rebuild();
            rec.optimizations.push(format!("cleared:{cleared}"));
            rec.saved += saved;
        }
    }
    if s.compact_enabled {
        compact(app, &link, rec, &mut p, &original).await?;
    }
    let applied = rec.optimizations.join(" · ");
    rec.trace(|t| match applied.as_str() {
        "" => t.mark("optimize", "skip", "below_threshold"),
        _ => t.mark("optimize", "done", &applied),
    });
    let mut context = serde_json::to_value(context_breakdown(&p.conversation)).unwrap_or_default();
    context["total"] = json!(p.estimated_input);
    context["saved"] = json!(rec.saved);
    context["toolList"] = json!(p.tool_sizes.iter().take(60).collect::<Vec<_>>());
    app.db.update_request(
        &rec.id,
        vec![
            ("kiro_conversation", p.conversation.id.clone().into()),
            ("context", to_json(&context).into()),
            ("session_action", action.to_owned().into()),
            ("queue_ms", waited.into()),
        ],
    )?;
    // Session threads keep answers at least 120 s: a client retry waits for the first
    // attempt in the queue above, then is answered without calling Kiro again.
    let window = if thread.is_some() {
        s.response_cache_seconds.max(120)
    } else {
        s.response_cache_seconds
    };
    if window > 0 {
        let key = response_key(&p.payload, &p.stop_sequences);
        // An identical request still running finishes first.
        rec.held.push(app.locks.acquire(&format!("answer\n{key}")).await);
        let hit = app.cache.get(&key);
        let (state, detail) = if hit.is_some() {
            ("done", "hit")
        } else {
            ("skip", "miss")
        };
        rec.trace(|t| t.mark("cache", state, detail));
        if let Some(answer) = hit {
            return Ok(replay(rec, mode, &p, answer, "cache_hit"));
        }
        rec.cache = Some((key, Duration::from_secs(window as u64)));
    }
    let mut completion = Completion::new(p.estimated_input);
    completion.tool_names = std::mem::take(&mut p.tool_names);
    completion.stop_sequences = p.stop_sequences.clone();
    rec.result = Some(completion);
    rec.calling(app.kiro.host(s));
    let idle = Duration::from_secs(s.timeout_seconds as u64);
    let accounts = app.accounts().0;
    let response = timeout(idle, app.kiro.chat(&mut p.payload, &accounts, &link)).await;
    let (response, account) = response.map_err(|_| silent("Kiro", s))??;
    rec.answered_by(&response, account);
    rec.sent = true;
    let mut f = Formatter::new(mode, &rec.id, &p.model);
    let mut headers = base_headers(rec);
    if !p.ignored.is_empty() {
        headers.push(("x-tg-hydra-ignored".into(), p.ignored.join(",")));
    }
    if p.stream {
        out.start(200, stream_headers(headers.clone()));
        rec.trace(|t| t.begin("stream", ""));
        let text = f.start(p.estimated_input);
        rec.note(&text);
        out.write(text).await;
    }
    let mut reader = KiroReader::new(response, &link, idle);
    while let Some(delta) = reader.next(rec.result()).await? {
        if p.stream {
            let mut text = delta.text.map(|t| f.text(&t)).unwrap_or_default();
            if let Some(t) = &delta.tool {
                text += &f.tool_part(t);
            }
            rec.note(&text);
            out.write(text).await;
        }
    }
    let result = rec.result();
    // Kiro ended cleanly but sent no usage: the answer is kept and flagged in the history.
    let code = (!result.terminal).then(|| "no_completion_signal".to_owned());
    let last = if p.stream {
        Last::Tail(f.finish(result, p.include_usage))
    } else {
        Last::Reply(json_headers(headers), to_json(&f.json(result)))
    };
    Ok(Done {
        status: 200,
        code,
        message: None,
        last,
    })
}

fn silent(who: &str, s: &Settings) -> HttpError {
    err(
        504,
        "timeout",
        format!("{who} sent nothing for {} seconds.", s.timeout_seconds),
    )
}

/// Reads Kiro's event stream piece by piece.
struct KiroReader<'a> {
    response: reqwest::Response,
    link: &'a Link<'a>,
    idle: Duration,
    decoder: EventDecoder,
    waiting: std::collections::VecDeque<Delta>,
    bytes: usize,
    ended: bool,
}
impl<'a> KiroReader<'a> {
    fn new(response: reqwest::Response, link: &'a Link<'a>, idle: Duration) -> Self {
        KiroReader {
            response,
            link,
            idle,
            decoder: EventDecoder::default(),
            waiting: Default::default(),
            bytes: 0,
            ended: false,
        }
    }
    async fn next(&mut self, result: &mut Completion) -> Result<Option<Delta>> {
        loop {
            if let Some(delta) = self.waiting.pop_front() {
                return Ok(Some(delta));
            }
            if self.ended {
                return Ok(None);
            }
            let chunk = timeout(self.idle, self.response.chunk())
                .await
                .map_err(|_| silent("Kiro", self.link.settings))?
                .map_err(|e| explain(&e, "kiro", self.link.proxy))?;
            let Some(chunk) = chunk else {
                self.ended = true;
                self.decoder.finish()?;
                if let Some(text) = result.flush() {
                    self.waiting.push_back(Delta {
                        text: Some(text),
                        tool: None,
                    });
                }
                result.validate_end()?;
                continue;
            };
            self.bytes += chunk.len();
            if self.bytes > MAX_OUTPUT {
                return Err(err(502, "output_limit", "Kiro's reply is larger than 16 MiB."));
            }
            for event in self.decoder.feed(&chunk)? {
                let delta = result.accept(&event)?;
                if delta != Delta::default() {
                    self.waiting.push_back(delta);
                }
            }
        }
    }
}

/// Replaces the start of a long conversation by a summary: a stored one that matches it, or
/// a new one. A failed summary leaves the request as it was.
async fn compact(
    app: &Arc<App>,
    link: &Link<'_>,
    rec: &mut Record,
    p: &mut Prepared,
    original: &[Value],
) -> Result<()> {
    let s = link.settings;
    let turns = p.conversation.turns.clone();
    let before = conversation_tokens(&p.conversation);
    let hashes = prefix_hashes(original);
    let with = |cut: usize, text: &str| Conversation {
        turns: apply_summary(&turns, cut, text),
        ..p.conversation.clone()
    };
    // A summary only fits where the kept part can begin.
    let usable: Vec<String> = (1..turns.len())
        .filter(|i| can_start_tail(&turns[*i]))
        .map(|i| hashes[i - 1].clone())
        .collect();
    let stored = app.db.best_summary(&usable)?.map(|(n, text)| (n, with(n, &text), text));
    let (base, mut next, summary) = match stored {
        Some((n, c, text)) if conversation_tokens(&c) < before => (n, Some(c), text),
        _ => (0, None, String::new()),
    };
    let mut fresh = false;
    if history_tokens(next.as_ref().map_or(&turns, |c| &c.turns)) > s.compact_trigger_tokens {
        let cut = choose_cut(&turns, s.compact_keep_tokens, base);
        if cut > base {
            let key = &hashes[cut - 1];
            // Identical requests at once share one summary.
            let _held = app.locks.acquire(&format!("summary\n{key}")).await;
            let text = match app.db.best_summary(std::slice::from_ref(key))? {
                Some((_, text)) => Some(text),
                None => summarize(app, link, render_transcript(&original[base..cut], &summary)).await,
            };
            if let Some(text) = text {
                let candidate = with(cut, &text);
                let best = next.as_ref().map_or(before, conversation_tokens);
                if conversation_tokens(&candidate) < best {
                    if app.settings().compact_enabled {
                        app.db.save_summary(key, cut, &text, now_ms())?;
                    }
                    (next, fresh) = (Some(candidate), true);
                }
            }
        }
    }
    if let Some(c) = next {
        rec.saved += (before - conversation_tokens(&c)).max(0);
        rec.optimizations
            .push(if fresh { "compact_new" } else { "compact" }.into());
        p.conversation = c;
        p.rebuild();
    }
    Ok(())
}

/// One Kiro call that returns a summary; a row of its own in the history.
async fn summarize(app: &Arc<App>, link: &Link<'_>, transcript: String) -> Option<String> {
    let s = link.settings;
    let model = model_id(&s.compact_model);
    let mut payload = build_payload(&Conversation {
        id: uuid::Uuid::new_v4().to_string(),
        turns: vec![json!({ "userInputMessage": {
            "content": summary_request(&transcript), "modelId": model, "origin": "AI_EDITOR" } })],
        ..Default::default()
    });
    let mut rec = Record::new(format!("msg_{}", uuid::Uuid::new_v4()));
    rec.result = Some(Completion::new(estimate_tokens(&to_json(&payload))));
    let connections = app.connections();
    let row = app
        .db
        .insert_request(&rec.id, rec.started, "internal:compact", "tg-hydra")
        .and_then(|()| {
            let mode = connections.mode.name().to_owned();
            let route = link.proxy.map_or("Direct", |p| &p.name).to_owned();
            app.db.update_request(
                &rec.id,
                vec![("model", model.into()), ("mode", mode.into()), ("route", route.into())],
            )
        });
    if row.is_err() {
        return None;
    }
    lock(&app.running).insert(rec.id.clone(), rec.run.clone());
    app.publish(&rec.id);
    // If the request this serves is dropped, the row is still closed.
    let mut guard = Unfinished {
        app: app.clone(),
        settings: s.clone(),
        rec: Some(rec),
    };
    let rec = guard.rec.as_mut()?;
    let cancel = rec.run.cancel.clone();
    let idle = Duration::from_secs(s.timeout_seconds as u64);
    let work = async {
        rec.calling(app.kiro.host(s));
        let accounts = app.accounts().0;
        let response = timeout(idle, app.kiro.chat(&mut payload, &accounts, link)).await;
        let (response, account) = response.map_err(|_| silent("Kiro", s))??;
        rec.answered_by(&response, account);
        rec.sent = true;
        let mut reader = KiroReader::new(response, link, idle);
        while reader.next(rec.result()).await?.is_some() {}
        let text = rec.result().text.trim().to_owned();
        if text.is_empty() {
            return Err(err(502, "empty_summary", "Kiro returned an empty summary."));
        }
        Ok(text)
    };
    let result = tokio::select! {
        r = work => r,
        () = cancel.cancelled() => Err(err(499, "cancelled", "Summary stopped from tg-hydra.")),
    };
    let rec = guard.rec.take()?;
    match result {
        Ok(text) => {
            rec.finish(app, s, 200, None, None);
            Some(text)
        }
        Err(e) => {
            rec.finish(app, s, e.status, Some(&e.code), Some(&e.message));
            None
        }
    }
}
struct Unfinished {
    app: Arc<App>,
    settings: Settings,
    rec: Option<Record>,
}
impl Drop for Unfinished {
    fn drop(&mut self) {
        if let Some(rec) = self.rec.take() {
            rec.finish(
                &self.app,
                &self.settings,
                499,
                Some("cancelled"),
                Some("The main request stopped."),
            );
        }
    }
}

/// Reads usage, text and the end of the answer from what a gateway sends.
#[derive(Default)]
struct Meter {
    reader: SseReader,
    pending: Vec<u8>,
    ended: bool,
}
impl Meter {
    /// Returns the readable part of the bytes seen so far (a character can be cut in two).
    fn feed(&mut self, bytes: &[u8], result: &mut Completion) -> String {
        self.pending.extend_from_slice(bytes);
        let valid = match std::str::from_utf8(&self.pending) {
            Ok(_) => self.pending.len(),
            Err(e) if e.error_len().is_none() => e.valid_up_to(),
            Err(_) => self.pending.len(),
        };
        let text = String::from_utf8_lossy(&self.pending[..valid]).into_owned();
        self.pending.drain(..valid);
        self.ended |= text.contains("data: [DONE]");
        let ended = &mut self.ended;
        self.reader.feed(&text, |v| *ended |= read_usage(v, result));
        text
    }
}
/// Takes what one Anthropic or OpenAI message says; returns whether it ends the answer.
fn read_usage(v: &Value, r: &mut Completion) -> bool {
    let usage = get(v, "usage").or(v.pointer("/message/usage"));
    let n = |k: &str| usage.and_then(|u| u.get(k)).and_then(Value::as_i64);
    if let Some(i) = n("input_tokens").or(n("prompt_tokens")) {
        let cached = n("cache_read_input_tokens").unwrap_or(0) + n("cache_creation_input_tokens").unwrap_or(0);
        r.usage.input_tokens = i + cached;
        r.usage.input_reported = true;
    }
    if let Some(o) = n("output_tokens").or(n("completion_tokens")) {
        r.usage.output_tokens = o;
        r.usage.output_reported = true;
    }
    if let Some(cost) = usage.and_then(|u| u.get("cost")).and_then(Value::as_f64) {
        r.usage.cost_usd = Some(cost);
    }
    let blocks = list(v, "content").iter().chain(v.get("content_block"));
    for b in blocks.filter(|b| get_str(b, "type") == Some("tool_use")) {
        tool(r, b);
    }
    for c in list(v, "choices") {
        let m = get(c, "delta").or(get(c, "message")).unwrap_or(&Value::Null);
        r.text += get_str(m, "content").unwrap_or_default();
        list(m, "tool_calls")
            .iter()
            .filter(|t| t.get("id").is_some())
            .for_each(|t| tool(r, t));
    }
    r.text += v.pointer("/delta/text").and_then(Value::as_str).unwrap_or_default();
    matches!(get_str(v, "type"), Some("message_stop" | "message")) || get_str(v, "object") == Some("chat.completion")
}
fn tool(r: &mut Completion, v: &Value) {
    let name = get_str(v, "name").or(v.pointer("/function/name").and_then(Value::as_str));
    r.tools.push(crate::upstream_stream::ToolCall {
        name: name.unwrap_or_default().into(),
        ..Default::default()
    });
}

pub struct Forward<'a> {
    pub path: &'static str,
    pub query: Option<&'a str>,
    pub headers: &'a HeaderMap,
    pub body: Bytes,
}

/// A request to a gateway: the client's own, with the gateway's token.
pub fn gateway_request(
    app: &App,
    client: &reqwest::Client,
    gateway: &GatewayEntry,
    f: Forward,
) -> Result<reqwest::RequestBuilder> {
    if f.headers.contains_key(HOP) {
        return Err(err(
            508,
            "gateway_loop",
            "This gateway points back to tg-hydra. Choose another.",
        ));
    }
    let query = f.query.map(|q| format!("?{q}")).unwrap_or_default();
    let mut request = client
        .post(format!("{}{}{query}", gateway.url, f.path))
        .header("content-type", "application/json")
        .header(HOP, "1")
        .body(f.body);
    for name in [
        "accept",
        "user-agent",
        "anthropic-version",
        "anthropic-beta",
        "x-app",
        "x-claude-code-session-id",
    ] {
        if let Some(v) = f.headers.get(name) {
            request = request.header(name, v);
        }
    }
    if gateway.claude_login {
        // What Claude Code says about itself goes along with its login.
        for (name, v) in f.headers {
            let more = ["anthropic-", "x-claude-code-", "x-stainless-"];
            let sent = ["anthropic-version", "anthropic-beta", "x-claude-code-session-id"];
            if more.iter().any(|p| name.as_str().starts_with(p)) && !sent.contains(&name.as_str()) {
                request = request.header(name, v);
            }
        }
        request = claude_login(app, f.headers, request)?;
    }
    gateway_token(app, gateway, request)
}
/// Passes on the claude.ai login of the client. It is neither kept nor logged, and goes only
/// to a gateway the user chose it for.
pub fn claude_login(app: &App, from: &HeaderMap, request: reqwest::RequestBuilder) -> Result<reqwest::RequestBuilder> {
    let login = from
        .get("authorization")
        .filter(|v| !v.is_empty() && v.to_str().is_ok_and(|v| !v.contains(&app.config.key)));
    // A session opened before still has our key there, and so has Claude Desktop.
    let mut login = login.cloned().ok_or_else(|| {
        err(
            401,
            "claude_login",
            "This gateway uses your Claude login. Open a new Claude Code session, and sign in with /login if asked. Claude Desktop can't use this gateway.",
        )
    })?;
    login.set_sensitive(true);
    Ok(request.header("authorization", login))
}
pub fn gateway_token(app: &App, g: &GatewayEntry, request: reqwest::RequestBuilder) -> Result<reqwest::RequestBuilder> {
    let token = if g.has_token {
        app.secrets.get(&gateway_secret(&g.id))?
    } else {
        None
    };
    let request = match token {
        Some(t) if g.api_key_header => request.header("x-api-key", t),
        Some(t) => request.header("authorization", format!("Bearer {t}")),
        None => request,
    };
    if g.headers.is_empty() {
        return Ok(request);
    }
    let text = app.secrets.get(&headers_secret(&g.id))?.unwrap_or_default();
    // They replace what is there, as Claude Code's own custom headers do.
    Ok(request.headers(parse_headers(&text)?))
}

#[allow(clippy::too_many_arguments)]
async fn forward(
    app: &Arc<App>,
    s: &Settings,
    rec: &mut Record,
    out: &mut Out,
    route: &Route,
    gateway: &GatewayEntry,
    mut request: Forward<'_>,
    mut raw: Value,
) -> Result<Done> {
    let stream = raw.get("stream") == Some(&json!(true));
    let estimate = estimate_value(raw.get("messages").unwrap_or(&Value::Null));
    let model = get_str(&raw, "model").unwrap_or_default().to_owned();
    if let Some(to) = gateway.map.apply(&model) {
        raw["model"] = json!(to);
        request.body = to_json(&raw).into();
        app.db.update_request(&rec.id, vec![("model", to.to_owned().into())])?;
    }
    app.db.update_request(&rec.id, vec![("streamed", stream.into())])?;
    rec.trace(|t| t.mark("optimize", "skip", "not_kiro"));
    rec.result = Some(Completion::new(estimate));
    let client = app.client(route.proxy.as_ref())?;
    let request = gateway_request(app, &client, gateway, request)?;
    rec.calling(crate::routes::host_of(&gateway.url));
    let idle = Duration::from_secs(s.timeout_seconds as u64);
    let lost = |e: reqwest::Error| explain(&e, "gateway", route.proxy.as_ref());
    let mut response = timeout(idle, request.send())
        .await
        .map_err(|_| silent("Gateway", s))?
        .map_err(lost)?;
    let status = response.status().as_u16();
    if let (407, Some(p)) = (status, &route.proxy) {
        return Err(proxy_auth(&p.name));
    }
    let ok = response.status().is_success();
    rec.answered(ok);
    rec.sent = ok;
    let mut headers = base_headers(rec);
    for (name, v) in response.headers() {
        // `anthropic-…` tells Claude Code how much of the plan is used.
        let name = name.as_str();
        let wanted = ["content-type", "retry-after", "x-should-retry", "request-id"].contains(&name);
        if let (true, Ok(v)) = (wanted || name.starts_with("anthropic-"), v.to_str()) {
            headers.push((name.to_owned().into(), v.to_owned()));
        }
    }
    let streaming = ok && header(response.headers(), "content-type").starts_with("text/event-stream");
    if streaming {
        out.start(200, headers.clone());
        rec.trace(|t| t.begin("stream", ""));
    }
    let mut meter = Meter::default();
    let mut whole = Vec::new();
    loop {
        let chunk = timeout(idle, response.chunk())
            .await
            .map_err(|_| silent("Gateway", s))?;
        let Some(chunk) = chunk.map_err(lost)? else { break };
        if !streaming {
            whole.extend_from_slice(&chunk);
            if whole.len() > MAX_OUTPUT {
                return Err(err(502, "output_limit", "The gateway's reply is larger than 16 MiB."));
            }
            continue;
        }
        let text = meter.feed(&chunk, rec.result());
        rec.note(&text);
        out.write(chunk).await;
    }
    if streaming {
        if !meter.ended {
            return Err(err(
                502,
                "incomplete_stream",
                "The gateway closed the connection before finishing.",
            ));
        }
        return Ok(Done {
            status: 200,
            code: None,
            message: None,
            last: Last::Tail(String::new()),
        });
    }
    let text = String::from_utf8_lossy(&whole).into_owned();
    if ok {
        let v: Value = serde_json::from_str(&text).map_err(|_| {
            err(
                502,
                "gateway_bad_answer",
                "The gateway's reply is not JSON. Check its URL.",
            )
        })?;
        read_usage(&v, rec.result());
    }
    // The gateway's own error goes to the client unchanged, so its retry rules apply.
    let (code, message) = if ok {
        (None, None)
    } else {
        let v: Value = serde_json::from_str(&text).unwrap_or_default();
        let detail = v.pointer("/error/message").or(v.get("message")).and_then(Value::as_str);
        let detail = detail
            .map(|d| format!(": {}", crate::protocol::head(d, 300)))
            .unwrap_or_default();
        let what = match status {
            401 | 403 => "Gateway rejected the token".to_owned(),
            404 => "Gateway URL not found".to_owned(),
            _ => "Gateway error".to_owned(),
        };
        (
            Some(format!("gateway_http_{status}")),
            Some(format!("{what} (HTTP {status}){detail}")),
        )
    };
    Ok(Done {
        status,
        code,
        message,
        last: Last::Reply(headers, text),
    })
}

/// `/v1/messages/count_tokens`: the gateway's count, or an estimate.
pub async fn count_tokens(app: &Arc<App>, incoming: Incoming) -> Result<Value> {
    let s = app.settings();
    let limit = s.body_limit_mib as usize * 1024 * 1024;
    let body = axum::body::to_bytes(incoming.body, limit).await;
    let body = body.map_err(|_| err(413, "body_too_large", "Request too large."))?;
    let raw: Value =
        serde_json::from_slice(&body).map_err(|_| err(400, "invalid_json", "The request is not valid JSON."))?;
    let route = app.connections().route()?;
    if let Some(g) = &route.gateway {
        let client = app.client(route.proxy.as_ref())?;
        let f = Forward {
            path: incoming.path,
            query: incoming.query.as_deref(),
            headers: &incoming.headers,
            body,
        };
        let request = gateway_request(app, &client, g, f)?.timeout(Duration::from_secs(20));
        if let Ok(r) = request.send().await
            && r.status().is_success()
            && let Ok(v) = r.json::<Value>().await
        {
            return Ok(v);
        }
    }
    let parts = ["system", "messages", "tools"].map(|k| get(&raw, k).map_or(0, estimate_value));
    Ok(json!({ "input_tokens": parts.iter().sum::<i64>() }))
}
