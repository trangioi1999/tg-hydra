//! The local HTTP server: `/v1/*` for Claude Code, `/api/*` for the desktop app and the CLI.
//! It listens on 127.0.0.1 only.
use crate::accounts::{Account, save_key};
use crate::app::{App, lock, log_row};
use crate::chat::{Incoming, chat, claude_login, count_tokens, error_body, gateway_token};
use crate::context::sha256_hex;
use crate::db::{Filter, now_ms};
use crate::error::{HttpError, Result, err, internal};
use crate::kiro::{AccountStatus, Link, SignIn};
use crate::period::range;
use crate::protocol::{ApiMode, get_str, list};
use crate::routes::{self, GatewayEntry, Mode, ProxyEntry, Tested, explain, proxy_auth};
use crate::settings::Settings;
use axum::Router;
use axum::extract::{Path, Query, Request, State};
use axum::http::{HeaderMap, header};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use tokio::net::TcpListener;

pub const SERVICE: &str = "tg-hydra";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const API_BODY: usize = 1024 * 1024;

type Shared = State<Arc<App>>;
type Params = Query<HashMap<String, String>>;

impl IntoResponse for HttpError {
    fn into_response(self) -> Response {
        reply(self.status, error_body(ApiMode::OpenAi, &self, None))
    }
}
fn reply(status: u16, body: String) -> Response {
    let headers = [
        (header::CONTENT_TYPE, "application/json"),
        (header::CACHE_CONTROL, "no-store"),
    ];
    let status = axum::http::StatusCode::from_u16(status).unwrap_or_default();
    (status, headers, body).into_response()
}
fn ok(v: impl serde::Serialize) -> Result<Response> {
    Ok(reply(200, crate::protocol::to_json(&v)))
}
async fn body(request: Request) -> Result<Value> {
    let bytes = axum::body::to_bytes(request.into_body(), API_BODY).await;
    let bytes = bytes.map_err(|_| err(413, "body_too_large", "Content too large."))?;
    if bytes.is_empty() {
        return Ok(json!({}));
    }
    let v: Value = serde_json::from_slice(&bytes).map_err(|_| err(400, "invalid_json", "Content is not JSON."))?;
    if v.is_object() {
        Ok(v)
    } else {
        Err(err(400, "invalid_json", "Content must be a JSON object."))
    }
}

/// Runs work that blocks (keychain, files) off the async threads.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f).await.map_err(internal)?
}

fn text<'a>(h: &'a HeaderMap, name: &str) -> &'a str {
    h.get(name).and_then(|v| v.to_str().ok()).unwrap_or_default()
}
fn has_key(h: &HeaderMap, key: &str) -> bool {
    let auth = text(h, "authorization");
    let bearer = auth
        .get(..7)
        .filter(|p| p.eq_ignore_ascii_case("bearer "))
        .map(|_| auth[7..].trim());
    // Digests are compared, so timing says nothing about the key.
    let same = |given: &str| !given.is_empty() && sha256_hex(given) == sha256_hex(key);
    bearer.is_some_and(same) || same(text(h, "x-api-key")) || same(text(h, crate::claude::KEY_HEADER))
}
fn own_host(host: &str, port: u16) -> bool {
    ["127.0.0.1", "localhost", "[::1]"]
        .iter()
        .any(|h| host == format!("{h}:{port}"))
}

/// Who may talk to this server: programs that know the local key, calling this machine by
/// its own name. No web page is ever one of them, so a request with an Origin is refused, and
/// so is one whose Host is a domain pointed at 127.0.0.1 (DNS rebinding).
async fn guard(State(app): Shared, request: Request, next: Next) -> Response {
    let h = request.headers();
    let path = request.uri().path();
    let mode = if path.starts_with("/v1/") {
        ApiMode::Anthropic
    } else {
        ApiMode::OpenAi
    };
    let refusal =
        |status, code: &str, message: &str| reply(status, error_body(mode, &err(status, code, message), None));
    if !own_host(text(h, "host"), app.config.port) {
        return refusal(403, "bad_host", "This address is not allowed.");
    }
    if h.contains_key("origin") {
        return refusal(403, "bad_origin", "tg-hydra doesn't accept requests from web pages.");
    }
    if path != "/health" && !has_key(h, &app.config.key) {
        return refusal(401, "unauthorized", "Wrong tg-hydra key. Run again: tg-hydra setup");
    }
    if path.starts_with("/api/") {
        app.touch();
    }
    next.run(request).await
}

pub fn router(app: Arc<App>) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/v1/models", get(models))
        .route("/v1/messages", post(messages))
        .route("/v1/messages/count_tokens", post(count))
        .route("/v1/chat/completions", post(completions))
        .route(
            "/v1/{*rest}",
            any(|| async { missing("Only /v1/models, /v1/messages and /v1/chat/completions are supported.") }),
        )
        .route("/api/overview", get(overview))
        .route("/api/sessions", get(sessions))
        .route("/api/requests", get(requests).delete(clear))
        .route("/api/requests/{id}", get(detail))
        .route("/api/requests/{id}/cancel", post(cancel))
        .route("/api/export", get(export))
        .route("/api/logs", get(logs))
        .route("/api/settings", get(settings).put(save_settings))
        .route("/api/kiro", get(kiro).put(save_kiro))
        .route("/api/kiro/accounts", post(save_account))
        .route("/api/kiro/accounts/{id}", axum::routing::delete(delete_account))
        .route("/api/kiro/order", post(order_accounts))
        .route("/api/usage", get(usage))
        .route("/api/connections", get(connections).put(use_connection))
        .route("/api/connections/proxies", post(save_proxy))
        .route("/api/connections/proxies/{id}", axum::routing::delete(delete_proxy))
        .route("/api/connections/gateways", post(save_gateway))
        .route("/api/connections/gateways/{id}", axum::routing::delete(delete_gateway))
        .route("/api/connections/test", post(test_connection))
        .route("/api/desktop", get(desktop).put(use_desktop))
        .route("/api/port", axum::routing::put(change_port))
        .route("/api/shutdown", post(shutdown))
        .fallback(any(|| async { missing("Address not found.") }))
        .layer(middleware::from_fn_with_state(app.clone(), guard))
        .with_state(app)
}
fn missing(message: &str) -> HttpError {
    err(404, "not_found", message)
}

/// Serves until asked to stop or nobody has used it for the time in Settings.
pub async fn run(app: Arc<App>, listener: TcpListener) -> std::io::Result<()> {
    app.db.close_interrupted(now_ms()).map_err(std::io::Error::other)?;
    let keeper = app.clone();
    tokio::spawn(async move {
        let test = std::env::var("TG_HYDRA_IDLE_MS")
            .ok()
            .and_then(|v| v.parse::<i64>().ok());
        let mut tick = tokio::time::interval(Duration::from_millis(test.map_or(5000, |_| 50)));
        let mut pruned = 0;
        loop {
            tick.tick().await;
            if now_ms() - pruned > 3_600_000 {
                pruned = now_ms();
                if let Err(e) = keeper.db.prune(pruned) {
                    tracing::warn!("prune: {e}");
                }
            }
            let limit = test.unwrap_or(keeper.settings().idle_shutdown_minutes * 60_000);
            // Claude Desktop starts the server only when it asks for the key again.
            let limit = if test.is_none() && limit > 0 && crate::desktop::wanted(&keeper.dir) {
                limit.max(crate::desktop::MIN_IDLE_MS)
            } else {
                limit
            };
            if limit > 0 && keeper.idle_for(limit) {
                tracing::info!("idle, stopping");
                keeper.shutdown.cancel();
                return;
            }
        }
    });
    let stop = app.shutdown.clone();
    let stopping = async move { stop.cancelled().await };
    let serving = axum::serve(listener, router(app.clone()))
        .with_graceful_shutdown(stopping)
        .into_future();
    let limit = async {
        app.shutdown.cancelled().await;
        // Log viewers end at once; a running answer gets a moment to be stored.
        for r in lock(&app.running).values() {
            r.cancel.cancel();
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
    };
    tokio::select! { r = serving => r, () = limit => Ok(()) }
}

/// Unauthenticated: says only that tg-hydra is here and whose configuration it runs. With a
/// `nonce` it also proves that it knows the key.
async fn health(State(app): Shared, Query(q): Params) -> Response {
    if q.contains_key("touch") {
        app.touch();
    }
    let mut body =
        json!({ "service": SERVICE, "version": VERSION, "pid": std::process::id(), "keyId": app.config.key_id() });
    if let Some(nonce) = q.get("nonce").filter(|n| n.len() <= 64) {
        body["proof"] = json!(app.config.proof(nonce));
    }
    reply(200, body.to_string())
}

async fn models(State(app): Shared, headers: HeaderMap) -> Result<Response> {
    let route = app.connections().route()?;
    if let Some(g) = &route.gateway {
        let client = app.client(route.proxy.as_ref())?;
        let request = client
            .get(format!("{}/v1/models", g.url))
            .timeout(Duration::from_secs(20));
        let request = match g.claude_login {
            true => claude_login(&app, &headers, request)?,
            false => request,
        };
        let request = gateway_token(&app, g, request)?;
        let r = request
            .send()
            .await
            .map_err(|e| explain(&e, "gateway", route.proxy.as_ref()))?;
        let status = r.status().as_u16();
        return Ok(reply(status, r.text().await.unwrap_or_default()));
    }
    let entry = |id: &String| json!({ "id": id, "type": "model", "object": "model", "display_name": id, "created": 0, "owned_by": "kiro" });
    let data: Vec<Value> = app.settings().models.iter().map(entry).collect();
    ok(json!({ "object": "list", "data": data, "has_more": false }))
}
fn incoming(request: Request, mode: ApiMode, path: &'static str) -> Incoming {
    let (parts, body) = request.into_parts();
    Incoming {
        mode,
        path,
        query: parts.uri.query().map(str::to_owned),
        headers: parts.headers,
        body,
    }
}
async fn messages(State(app): Shared, request: Request) -> Response {
    chat(app, incoming(request, ApiMode::Anthropic, "/v1/messages")).await
}
async fn completions(State(app): Shared, request: Request) -> Response {
    chat(app, incoming(request, ApiMode::OpenAi, "/v1/chat/completions")).await
}
async fn count(State(app): Shared, request: Request) -> Response {
    match count_tokens(&app, incoming(request, ApiMode::Anthropic, "/v1/messages/count_tokens")).await {
        Ok(v) => reply(200, v.to_string()),
        Err(e) => reply(e.status, error_body(ApiMode::Anthropic, &e, None)),
    }
}

fn period(q: &HashMap<String, String>) -> Result<(crate::period::Range, i64)> {
    let tz = q.get("tz").map_or(Ok(0), |t| t.parse::<i64>());
    let tz = tz.map_err(|_| err(400, "invalid_range", "Invalid time zone."))?;
    let period = q.get("period").map_or("week", String::as_str);
    Ok((range(period, q.get("anchor").map(String::as_str), tz, now_ms())?, tz))
}
async fn overview(State(app): Shared, Query(q): Params) -> Result<Response> {
    let (r, tz) = period(&q)?;
    let anchor =
        chrono::DateTime::from_timestamp_millis(r.from + tz * 60_000).map(|t| t.format("%Y-%m-%d").to_string());
    let month = range("month", anchor.as_deref(), tz, now_ms())?;
    let today = range("day", None, tz, now_ms())?;
    let db = &app.db;
    ok(json!({
        "totals": db.totals(r.from, r.to)?,
        "previous": db.totals(r.previous_from, r.previous_to)?,
        "month": db.totals(month.from, month.to)?,
        "byProvider": db.grouped(r.from, r.to, "provider")?,
        "models": db.grouped(r.from, r.to, "model")?,
        "accounts": db.accounts(r.from, r.to)?,
        "hourly": db.hourly(r.from, r.to)?,
        // The last 53 weeks, whatever the period.
        "days": db.daily(today.to - 53 * 7 * 86_400_000, today.to, tz)?,
        "clients": db.grouped(r.from, r.to, "client")?,
        "active": lock(&app.running).len(),
        "settings": app.settings(),
        "generatedAt": now_ms(),
        "firstPromptToday": db.first_prompt(today.from, today.to)?,
        "range": r,
    }))
}
async fn sessions(State(app): Shared, Query(q): Params) -> Result<Response> {
    let (r, _) = period(&q)?;
    ok(app.db.session_stats(r.from, r.to)?)
}
fn filter(q: &HashMap<String, String>) -> Result<Filter> {
    let (r, _) = period(q)?;
    let get = |k: &str| q.get(k).cloned();
    Ok(Filter {
        from: r.from,
        to: r.to,
        mode: get("mode"),
        model: get("model"),
        status: get("status"),
        search: get("q"),
    })
}
async fn requests(State(app): Shared, Query(q): Params) -> Result<Response> {
    let number = |k: &str, or: i64, ok: std::ops::RangeInclusive<i64>| {
        let n = q.get(k).map_or(Ok(or), |v| v.parse::<i64>());
        n.ok()
            .filter(|n| ok.contains(n))
            .ok_or_else(|| err(400, "invalid_page", "Invalid page."))
    };
    let (page, size) = (number("page", 1, 1..=10_000)?, number("pageSize", 10, 1..=100)?);
    let f = filter(&q)?;
    let mut items = app.db.requests(&f, size, (page - 1) * size)?;
    for item in items.iter_mut().filter_map(Value::as_object_mut) {
        item.shift_remove("steps");
    }
    ok(
        json!({ "page": page, "pageSize": size, "total": app.db.count(&f)?, "summary": app.db.totals(f.from, f.to)?,
        "range": period(&q)?.0, "items": items }),
    )
}
async fn detail(State(app): Shared, Path(id): Path<String>, Query(q): Params) -> Result<Response> {
    let mut row = app.db.request(&id)?.ok_or_else(|| missing("Request not found."))?;
    let saved = row.as_object_mut().and_then(|r| r.shift_remove("steps"));
    let running = lock(&app.running).get(&id).cloned();
    let since = q.get("since").and_then(|s| s.parse().ok()).unwrap_or(0);
    let steps = match &running {
        Some(r) => lock(&r.trace).steps(),
        None => saved
            .and_then(|s| serde_json::from_str(s.as_str()?).ok())
            .unwrap_or(json!([])),
    };
    let live = running.map(|r| lock(&r.live).since(since));
    ok(json!({ "request": row, "steps": steps, "payload": app.db.payload(&id)?, "live": live }))
}
async fn cancel(State(app): Shared, Path(id): Path<String>) -> Result<Response> {
    let running = lock(&app.running).get(&id).cloned();
    running
        .ok_or_else(|| err(409, "not_running", "This request has already finished."))?
        .cancel
        .cancel();
    ok(json!({ "ok": true }))
}
async fn clear(State(app): Shared, Query(q): Params) -> Result<Response> {
    let before = q.get("before").map(|b| b.parse::<i64>()).transpose();
    let before = before.map_err(|_| err(400, "invalid_filter", "Invalid time."))?;
    ok(json!({ "deleted": app.db.clear_history(before)? }))
}
async fn export(State(app): Shared, Query(q): Params) -> Result<Response> {
    const MAX: i64 = 5000;
    let f = filter(&q)?;
    if app.db.count(&f)? > MAX {
        return Err(err(
            400,
            "export_too_large",
            "Over 5000 rows. Choose a shorter range or add a filter.",
        ));
    }
    let columns = [
        "id",
        "started",
        "mode",
        "route",
        "account",
        "client",
        "agent",
        "claude_session",
        "kiro_conversation",
        "session_action",
        "queue_ms",
        "model",
        "status",
        "latency",
        "ttfb",
        "input_tokens",
        "output_tokens",
        "input_source",
        "output_source",
        "estimated_credits",
        "reported_credits",
        "cost_usd",
        "error_code",
        "error_message",
    ];
    let cell = |v: &Value| {
        let mut text = match v {
            Value::Null => String::new(),
            Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        // Spreadsheets run text that starts like a formula.
        if v.is_string() && text.starts_with(['=', '+', '-', '@', '\t', '\r']) {
            text.insert(0, '\'');
        }
        format!("\"{}\"", text.replace('"', "\"\""))
    };
    let mut lines = vec![columns.join(",")];
    for row in app.db.requests(&f, MAX, 0)? {
        lines.push(columns.map(|c| cell(&row[c])).join(","));
    }
    let headers = [
        (header::CONTENT_TYPE, "text/csv; charset=utf-8"),
        (
            header::CONTENT_DISPOSITION,
            "attachment; filename=\"tg-hydra-requests.csv\"",
        ),
        (header::CACHE_CONTROL, "no-store"),
    ];
    Ok((headers, format!("\u{feff}{}", lines.join("\r\n"))).into_response())
}

/// Counts one open log view; the server does not stop while there is one.
struct Viewer(Arc<App>);
impl Drop for Viewer {
    fn drop(&mut self) {
        self.0.viewers.fetch_sub(1, Ordering::Relaxed);
        self.0.touch();
    }
}
/// `/api/logs`: the latest rows, then every change as it happens (server-sent events).
async fn logs(State(app): Shared, Query(q): Params) -> Result<impl IntoResponse> {
    let tail = q
        .get("tail")
        .and_then(|t| t.parse::<i64>().ok())
        .unwrap_or(100)
        .clamp(0, 500);
    // The app follows the log even while its window is closed, which is not use: it says so
    // with `passive`, and reports use itself while the window is open.
    let viewer = (!q.contains_key("passive")).then(|| {
        app.viewers.fetch_add(1, Ordering::Relaxed);
        Viewer(app.clone())
    });
    let shutdown = app.shutdown.clone();
    // Subscribed before reading, so nothing falls between the two.
    let mut events = app.events.subscribe();
    let all = Filter {
        to: i64::MAX,
        ..Default::default()
    };
    let recent = app.db.requests(&all, tail, 0)?;
    let (tx, rx) = tokio::sync::mpsc::channel::<Value>(64);
    tokio::spawn(async move {
        for row in recent.into_iter().rev() {
            if tx.send(log_row(row)).await.is_err() {
                return;
            }
        }
        let _ = tx.send(json!({ "type": "ready" })).await;
        let _viewer = viewer;
        loop {
            let event = tokio::select! {
                e = events.recv() => e,
                () = tx.closed() => break,
                () = shutdown.cancelled() => break,
            };
            match event {
                Ok(v) => {
                    if tx.send(v).await.is_err() {
                        break;
                    }
                }
                // A slow reader missed some: it keeps going with the next ones.
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(_) => break,
            }
        }
    });
    let stream = futures_util::StreamExt::map(tokio_stream::wrappers::ReceiverStream::new(rx), |v| {
        Ok::<_, std::convert::Infallible>(Event::default().data(v.to_string()))
    });
    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

async fn settings(State(app): Shared) -> Result<Response> {
    ok(json!({ "settings": app.settings(), "version": VERSION, "dataDir": app.dir, "baseUrl": app.config.base_url() }))
}
async fn save_settings(State(app): Shared, request: Request) -> Result<Response> {
    let s = Settings::validate(body(request).await?)?;
    app.db.save_settings(&s)?;
    let old = std::mem::replace(&mut *lock(&app.settings), s.clone());
    // The model names of Claude Desktop and Claude Code follow the model list.
    if old.models != s.models && crate::desktop::wanted(&app.dir) {
        let app = app.clone();
        blocking(move || {
            crate::lifecycle::connect_desktop(&app.dir, &app.config, &app.settings().models).map_err(desktop_error)
        })
        .await?;
    }
    if old.models != s.models && crate::claude::connected(&app.dir, &app.config) {
        let app = app.clone();
        blocking(move || connect_claude(&app)).await?;
    }
    ok(json!({ "settings": s }))
}
/// Points Claude Code at this server, the way the connection in use needs it.
fn connect_claude(app: &App) -> Result<bool> {
    let login = app.connections().claude_login();
    crate::lifecycle::connect_claude(&app.dir, &app.config, &app.settings().models, login).map_err(claude_error)
}
fn claude_error(e: std::io::Error) -> HttpError {
    err(
        500,
        "claude_settings",
        format!("Couldn't update Claude Code's settings: {e}"),
    )
}

fn desktop_error(e: std::io::Error) -> HttpError {
    err(500, "claude_desktop", e.to_string())
}

async fn desktop(State(app): Shared) -> Result<Response> {
    let status = blocking(move || {
        let places = crate::desktop::Places::on_this_machine().map_err(desktop_error)?;
        Ok(crate::desktop::status(&places, &app.dir))
    });
    ok(status.await?)
}
/// `{"on": true | false}`. The app reads its configuration when it starts.
async fn use_desktop(State(app): Shared, request: Request) -> Result<Response> {
    let v = body(request).await?;
    let on = v.get("on").and_then(Value::as_bool);
    let on = on.ok_or_else(|| err(400, "invalid_request", "on must be true or false."))?;
    let app2 = app.clone();
    blocking(move || {
        if on {
            crate::lifecycle::connect_desktop(&app2.dir, &app2.config, &app2.settings().models)
        } else {
            crate::desktop::disconnect(&app2.dir).map(drop)
        }
        .map_err(desktop_error)
    })
    .await?;
    app.connections_changed();
    desktop(State(app)).await
}

/// `{"port": 8000}`: saves the new port, refreshes Claude Code & Claude Desktop configs if
/// connected, and stops this server so the watcher starts it on the new port. All or nothing:
/// when a program cannot be pointed at the new port, everything goes back to the old one.
/// Refused while requests are running, unless `"force": true`.
async fn change_port(State(app): Shared, request: Request) -> Result<Response> {
    let v = body(request).await?;
    let port = v
        .get("port")
        .and_then(Value::as_u64)
        .and_then(|p| u16::try_from(p).ok())
        .filter(|&p| p >= 1024)
        .ok_or_else(|| err(400, "invalid_port", "The port must be from 1024 to 65535."))?;
    if port == app.config.port {
        return ok(json!({ "port": port, "restarting": false }));
    }
    let running = lock(&app.running).len();
    if running > 0 && v.get("force") != Some(&json!(true)) {
        return Err(err(409, "busy", format!("Requests in progress: {running}.")));
    }
    let app2 = app.clone();
    blocking(move || {
        // Verify the target port is available before saving.
        std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port))
            .map_err(|_| err(409, "port_busy", format!("Port {port} is used by another program.")))?;
        let mut next = app2.config.clone();
        next.port = port;
        let models = app2.settings().models;
        let claude = crate::claude::connected(&app2.dir, &app2.config);
        let login = app2.connections().claude_login();
        let desktop = crate::desktop::wanted(&app2.dir);
        let point_at = |config: &crate::config::Config| -> Result<()> {
            config
                .save(&app2.dir)
                .map_err(|e| err(500, "config_save", format!("Couldn't save config.json: {e}")))?;
            if claude {
                crate::lifecycle::connect_claude(&app2.dir, config, &models, login).map_err(claude_error)?;
            }
            if desktop {
                crate::lifecycle::connect_desktop(&app2.dir, config, &models).map_err(desktop_error)?;
            }
            Ok(())
        };
        point_at(&next).inspect_err(|_| {
            if let Err(e) = point_at(&app2.config) {
                tracing::warn!("port change undone in part: {}", e.message);
            }
        })
    })
    .await?;
    let shutdown = app.shutdown.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(150)).await;
        shutdown.cancel();
    });
    ok(json!({ "port": port, "restarting": true }))
}

async fn kiro(State(app): Shared) -> Result<Response> {
    let accounts = app.accounts().0;
    let list: Vec<AccountStatus> = blocking(move || Ok(accounts.iter().map(|a| app.kiro.status(a)).collect())).await?;
    let mut on = list.iter().filter(|a| !a.account.off).peekable();
    // One account that can be used is enough.
    let problem = match on.peek() {
        None => Some("No Kiro account is on.".to_owned()),
        Some(first) => {
            let first = first.problem.clone();
            first.filter(|_| on.all(|a| a.problem.is_some()))
        }
    };
    ok(json!({ "accounts": list, "problem": problem }))
}
/// `{"apiKey": "..."}`: the key of the first API key account, made when there is none. An
/// empty key removes the saved one.
async fn save_kiro(State(app): Shared, request: Request) -> Result<Response> {
    let v = body(request).await?;
    let key = get_str(&v, "apiKey")
        .ok_or_else(|| err(400, "invalid_request", "apiKey is missing."))?
        .to_owned();
    let app2 = app.clone();
    blocking(move || {
        let secrets = app2.secrets.as_ref();
        app2.change_accounts(|c| match c.0.iter().find(|a| a.kind == SignIn::ApiKey) {
            Some(a) => save_key(a, &key, secrets),
            None if key.trim().is_empty() => Ok(()),
            None => c.save(Account::default(), Some(&key), secrets).map(drop),
        })
    })
    .await?;
    kiro(State(app)).await
}
/// `{"entry": Account, "apiKey": null | "" | "…"}`; no id adds one at the end.
async fn save_account(State(app): Shared, request: Request) -> Result<Response> {
    let v = body(request).await?;
    let a: Account = entry(&v)?;
    let key = get_str(&v, "apiKey").map(str::to_owned);
    let id = blocking(move || app.change_accounts(|c| c.save(a, key.as_deref(), app.secrets.as_ref()))).await?;
    ok(json!({ "id": id }))
}
async fn delete_account(State(app): Shared, Path(id): Path<String>) -> Result<Response> {
    blocking(move || app.change_accounts(|c| c.delete(&id, app.secrets.as_ref()))).await?;
    ok(json!({ "ok": true }))
}
/// `{"ids": [...]}`: every account, first choice first.
async fn order_accounts(State(app): Shared, request: Request) -> Result<Response> {
    let v = body(request).await?;
    let ids: Vec<String> = list(&v, "ids")
        .iter()
        .filter_map(|i| i.as_str().map(str::to_owned))
        .collect();
    app.change_accounts(|c| c.reorder(&ids))?;
    ok(json!({ "ok": true }))
}
/// Plan and credits of an account (`?account=<id>`, else the one the next request uses);
/// also the sign-in test, because it costs nothing.
async fn usage(State(app): Shared, Query(q): Params) -> Result<Response> {
    let route = app.connections().route()?;
    // A gateway has its own account; Kiro itself is then asked directly.
    let proxy = route.proxy.filter(|_| route.mode == Mode::Proxy);
    let (usage, account) = usage_over(&app, proxy.as_ref(), q.get("account").map(String::as_str)).await?;
    let mut v = serde_json::to_value(usage).map_err(internal)?;
    v["account"] = json!(account);
    ok(v)
}
async fn usage_over(
    app: &App,
    proxy: Option<&ProxyEntry>,
    account: Option<&str>,
) -> Result<(crate::kiro::Usage, String)> {
    let s = app.settings();
    let client = app.client(proxy)?;
    let accounts = app.accounts();
    let account = match account {
        Some(id) => accounts.get(id)?,
        None => app.kiro.order(&accounts.0)?[0],
    };
    let link = Link {
        client: &client,
        proxy,
        settings: &s,
    };
    Ok((app.kiro.usage(account, &link).await?, account.name.clone()))
}

async fn connections(State(app): Shared) -> Result<Response> {
    let app2 = app.clone();
    let (system, connected, desktop) = blocking(move || {
        Ok((
            routes::system_proxy().map(|p| routes::host_of(&p.url)),
            crate::claude::connected(&app2.dir, &app2.config),
            crate::desktop::Places::on_this_machine()
                .is_ok_and(|places| crate::desktop::status(&places, &app2.dir).connected),
        ))
    })
    .await?;
    let mut v = serde_json::to_value(app.connections()).map_err(internal)?;
    v["claudeLogin"] = json!(app.connections().claude_login());
    v["systemProxy"] = json!(system);
    v["connected"] = json!(connected);
    v["desktop"] = json!(desktop);
    v["claudeSettings"] = json!(crate::claude::settings_path().ok());
    v["port"] = json!(app.config.port);
    ok(v)
}
/// `{"mode": "local" | "proxy" | "gateway" | "off", "id": …}`. The first three also connect
/// Claude Code when it is not; "off" disconnects it for new sessions.
async fn use_connection(State(app): Shared, request: Request) -> Result<Response> {
    let v = body(request).await?;
    let id = get_str(&v, "id").unwrap_or_default().to_owned();
    let mode = match get_str(&v, "mode") {
        Some("off") => {
            let dir = app.dir.clone();
            blocking(move || crate::claude::disconnect(&dir).map_err(claude_error)).await?;
            app.connections_changed();
            return connections(State(app)).await;
        }
        Some("local") => Mode::Local,
        Some("proxy") => Mode::Proxy,
        Some("gateway") => Mode::Gateway,
        _ => {
            return Err(err(
                400,
                "invalid_mode",
                "The mode must be local, proxy, gateway or off.",
            ));
        }
    };
    app.change_connections(|c| {
        match mode {
            Mode::Proxy if !id.is_empty() => c.proxy = id,
            Mode::Gateway if !id.is_empty() => c.gateway = id,
            _ => {}
        }
        c.route_for(mode)?;
        c.mode = mode;
        Ok(())
    })?;
    if v.get("connect") != Some(&json!(false)) {
        let app = app.clone();
        blocking(move || connect_claude(&app)).await?;
    }
    app.connections_changed();
    connections(State(app)).await
}

fn entry<T: serde::de::DeserializeOwned>(v: &Value) -> Result<T> {
    serde_json::from_value(v.get("entry").cloned().unwrap_or(json!({})))
        .map_err(|e| err(400, "invalid_request", format!("Invalid data: {e}")))
}
/// `{"entry": ProxyEntry, "password": null | "" | "…"}`
async fn save_proxy(State(app): Shared, request: Request) -> Result<Response> {
    let v = body(request).await?;
    let e: ProxyEntry = entry(&v)?;
    let password = get_str(&v, "password").map(str::to_owned);
    let app2 = app.clone();
    let id = blocking(move || app2.change_connections(|c| c.save_proxy(e, password, app2.secrets.as_ref()))).await?;
    ok(json!({ "id": id }))
}
async fn delete_proxy(State(app): Shared, Path(id): Path<String>) -> Result<Response> {
    blocking(move || app.change_connections(|c| c.delete_proxy(&id, app.secrets.as_ref()))).await?;
    ok(json!({ "ok": true }))
}
/// `{"entry": GatewayEntry, "token": …, "headers": "Name: value\n…"}`, or `{"env": "<pasted JSON>"}` with an entry that
/// only carries the name and proxy.
async fn save_gateway(State(app): Shared, request: Request) -> Result<Response> {
    let v = body(request).await?;
    let mut e: GatewayEntry = entry(&v)?;
    let mut token = get_str(&v, "token").map(str::to_owned);
    let mut headers = get_str(&v, "headers").map(str::to_owned);
    let mut unused = Vec::new();
    if let Some(env) = get_str(&v, "env") {
        let pasted = routes::gateway_from_env(env)?;
        e = GatewayEntry {
            id: e.id,
            name: e.name,
            proxy: e.proxy,
            ..pasted.entry
        };
        token = pasted.token.or(token);
        headers = pasted.headers.or(headers);
        unused = pasted.unused;
    }
    let app2 = app.clone();
    let port = app.config.port;
    let id = blocking(move || {
        let before = app2.connections().claude_login();
        let id = app2.change_connections(|c| c.save_gateway(e, token, headers, port, app2.secrets.as_ref()))?;
        if app2.connections().claude_login() != before && crate::claude::connected(&app2.dir, &app2.config) {
            connect_claude(&app2)?;
        }
        Ok(id)
    })
    .await?;
    ok(json!({ "id": id, "unused": unused }))
}
async fn delete_gateway(State(app): Shared, Path(id): Path<String>) -> Result<Response> {
    blocking(move || app.change_connections(|c| c.delete_gateway(&id, app.secrets.as_ref()))).await?;
    ok(json!({ "ok": true }))
}

#[derive(Deserialize)]
struct TestRequest {
    kind: Mode,
    #[serde(default)]
    id: String,
}
/// Checks one way out without sending a prompt, and keeps the result on its entry.
async fn test_connection(State(app): Shared, request: Request) -> Result<Response> {
    let t: TestRequest = serde_json::from_value(body(request).await?)
        .map_err(|_| err(400, "invalid_request", "kind must be local, proxy or gateway."))?;
    let mut c = app.connections();
    let mut models = None;
    let clock = Instant::now();
    let result = async {
        match t.kind {
            Mode::Local => usage_over(&app, None, None).await.map(|(u, _)| plan(&u)),
            Mode::Proxy => {
                c.proxy = t.id.clone();
                test_proxy(&app, &c.route_for(Mode::Proxy)?).await
            }
            Mode::Gateway => {
                c.gateway = t.id.clone();
                let (message, list) = test_gateway(&app, &c.route_for(Mode::Gateway)?).await?;
                models = list;
                Ok(message)
            }
        }
    }
    .await;
    let ms = clock.elapsed().as_millis() as u64;
    let (ok_, message) = match result {
        Ok(m) => (true, m),
        Err(e) => (false, e.message),
    };
    let tested = Tested {
        ok: ok_,
        ms,
        message,
        at: now_ms(),
    };
    app.change_connections(|c| {
        if let Some(p) = c.proxies.iter_mut().find(|p| t.kind == Mode::Proxy && p.id == t.id) {
            p.tested = Some(tested.clone());
        }
        if let Some(g) = c.gateways.iter_mut().find(|g| t.kind == Mode::Gateway && g.id == t.id) {
            g.tested = Some(tested.clone());
            if let Some(m) = models.take() {
                g.models = m;
            }
        }
        Ok(())
    })?;
    ok(tested)
}
fn plan(u: &crate::kiro::Usage) -> String {
    let c = &u.credits[0];
    format!(
        "{} · {:.1}/{:.0} credits used",
        u.plan.as_deref().unwrap_or("Kiro"),
        c.used,
        c.limit
    )
}
/// Any answer from Kiro's host means the proxy works; what it says needs no sign-in.
async fn test_proxy(app: &App, route: &routes::Route) -> Result<String> {
    let proxy = route.proxy.as_ref();
    let s = app.settings();
    let url = app.kiro.probe_url(&s);
    let https = url.starts_with("https");
    let request = app.client(proxy)?.get(url).timeout(Duration::from_secs(20));
    let status = request
        .send()
        .await
        .map_err(|e| explain(&e, "kiro", proxy))?
        .status()
        .as_u16();
    match (status, proxy) {
        (407, Some(p)) => Err(proxy_auth(&p.name)),
        // Without TLS an error can come from the proxy itself.
        (500.., Some(p)) if !https => Err(err(
            502,
            "proxy_refused",
            format!("Proxy “{}” returned HTTP {status}.", p.name),
        )),
        _ => Ok("Kiro is reachable through this proxy".into()),
    }
}
async fn test_gateway(app: &App, route: &routes::Route) -> Result<(String, Option<Vec<String>>)> {
    let g = route.gateway.as_ref().ok_or_else(|| missing("Gateway not found."))?;
    let request = app
        .client(route.proxy.as_ref())?
        .get(format!("{}/v1/models", g.url))
        .timeout(Duration::from_secs(20));
    let r = gateway_token(app, g, request)?
        .send()
        .await
        .map_err(|e| explain(&e, "gateway", route.proxy.as_ref()))?;
    let status = r.status().as_u16();
    match (status, &route.proxy) {
        (407, Some(p)) => return Err(proxy_auth(&p.name)),
        (401 | 403, _) => {
            // Its own words say which credential it misses.
            let v: Value = r.json().await.unwrap_or_default();
            let why = v.pointer("/error/message").and_then(Value::as_str).unwrap_or_default();
            let why: String = why.trim().chars().take(300).collect();
            // Only Claude Code has the login, so without it a refusal is as far as this gets.
            // One about our own headers still counts.
            let ours = |name: &String| why.to_lowercase().contains(name.as_str());
            if g.claude_login && !g.headers.iter().any(ours) {
                let reached = "The gateway responds. Your Claude login is checked with the first message";
                return Ok((reached.into(), None));
            }
            let refused = format!("Gateway refused access (HTTP {status}). {}", routes::scrub(&why));
            return Err(err(502, "gateway_token", refused.trim_end()));
        }
        (200, _) => {}
        (404 | 405, _) => return Ok(("The gateway responds but doesn't list its models".into(), None)),
        _ => return Err(err(502, "gateway_error", format!("Gateway error: HTTP {status}."))),
    }
    let v: Value = r.json().await.unwrap_or_default();
    if v.get("data").is_none_or(|d| !d.is_array()) {
        return Err(err(
            502,
            "gateway_bad_answer",
            "This address responds, but not like an Anthropic-compatible gateway.",
        ));
    }
    let models: Vec<String> = list(&v, "data")
        .iter()
        .filter_map(|m| get_str(m, "id"))
        .take(500)
        .map(str::to_owned)
        .collect();
    Ok((format!("{} model", models.len()), Some(models)))
}

/// `{"ifIdle": true}` refuses while requests are running.
async fn shutdown(State(app): Shared, request: Request) -> Result<Response> {
    let v = body(request).await?;
    let running = lock(&app.running).len();
    if v.get("ifIdle") == Some(&json!(true)) && running > 0 {
        return Err(err(409, "busy", format!("Requests in progress: {running}.")));
    }
    let stop = app.shutdown.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        stop.cancel();
    });
    ok(json!({ "ok": true }))
}
