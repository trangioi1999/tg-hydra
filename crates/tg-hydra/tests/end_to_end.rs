//! The real program with a fake Kiro, proxy and gateway. Everything it touches is in a
//! temporary folder: never the real Claude Code settings, Kiro login or keychain.
use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post};
use hydra_core::config::Config;
use hydra_core::upstream_stream::encode_frame;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const KIRO_KEY: &str = "ksk_test_secret_1234";
/// A key whose credit is used up, and what Kiro CLI has saved.
const EMPTY_KEY: &str = "ksk_test_empty_5678";
const CLI_TOKEN: &str = "cli-access-token";
const PROXY_PASSWORD: &str = "p@ss:word";
const GATEWAY_TOKEN: &str = "gw-secret-token";
const GATEWAY_HEADER: &str = "gw-secret-header";
const CLAUDE_LOGIN: &str = "sk-ant-oat01-fake-login";

/// What the fakes saw.
#[derive(Clone, Default)]
struct Seen(Arc<Mutex<Vec<String>>>);
impl Seen {
    fn add(&self, s: impl Into<String>) {
        self.0.lock().unwrap().push(s.into());
    }
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut self.0.lock().unwrap())
    }
}

async fn listen(ip: &str, app: Router) -> u16 {
    let l = tokio::net::TcpListener::bind((ip, 0)).await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(l, app).await });
    port
}

/// Kiro: streams text, calls the tool "Read" when the last message says so, waits on "slow".
async fn fake_kiro(State(seen): State<Seen>, h: HeaderMap, body: String) -> Response {
    let v: Value = serde_json::from_str(&body).unwrap();
    let key = h.get("tokentype").is_some_and(|t| t == "API_KEY");
    match h["authorization"].to_str().unwrap().trim_start_matches("Bearer ") {
        KIRO_KEY if key => {}
        CLI_TOKEN if !key && v["profileArn"] == "arn:p" => seen.add("cli"),
        EMPTY_KEY if key => {
            seen.add("empty");
            let reason = json!({ "message": "limit", "reason": "MONTHLY_REQUEST_COUNT" });
            return (StatusCode::PAYMENT_REQUIRED, reason.to_string()).into_response();
        }
        _ => return StatusCode::FORBIDDEN.into_response(),
    }
    let current = &v["conversationState"]["currentMessage"]["userInputMessage"];
    let text = current["content"].as_str().unwrap().to_owned();
    seen.add(format!("kiro {}", text.lines().last().unwrap()));
    let mut frames = vec![encode_frame("assistantResponseEvent", &json!({ "content": "Xin " }))];
    frames.push(encode_frame("assistantResponseEvent", &json!({ "content": "chào" })));
    if text.contains("use a tool") {
        let call = |more: Value| {
            let mut v = json!({ "name": "Read", "toolUseId": "t1" });
            v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            encode_frame("toolUseEvent", &v)
        };
        frames.push(call(json!({ "input": "{\"path\":" })));
        frames.push(call(json!({ "input": "\"a.rs\"}" })));
        frames.push(call(json!({ "stop": true })));
    }
    frames.push(encode_frame("meteringEvent", &json!({ "usage": 0.25 })));
    if text.contains("cut the tool") {
        frames.truncate(2);
        for input in ["{\"path\":", "\"a.rs"] {
            let v = json!({ "name": "Read", "toolUseId": "t1", "input": input });
            frames.push(encode_frame("toolUseEvent", &v));
        }
    }
    let pause = text.contains("write slowly");
    let slow = text.contains("slow") && !pause;
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(1);
    tokio::spawn(async move {
        for f in frames {
            if tx.send(Ok(f.into())).await.is_err() {
                return;
            }
            if pause {
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
            if slow {
                tokio::select! { () = tokio::time::sleep(Duration::from_secs(20)) => {}, () = tx.closed() => { seen.add("kiro: hung up"); return } }
            }
        }
    });
    let stream = futures_util::stream::unfold(rx, |mut rx| async { rx.recv().await.map(|v| (v, rx)) });
    Body::from_stream(stream).into_response()
}

/// An HTTP proxy that wants a password.
async fn fake_proxy(State(seen): State<Seen>, request: Request) -> Response {
    use hydra_core::context::sha256_hex as hash;
    let expected = "Basic YW46cEBzczp3b3Jk"; // an:p@ss:word
    let given = request
        .headers()
        .get("proxy-authorization")
        .map(|v| v.to_str().unwrap().to_owned());
    if given.map(|g| hash(&g)) != Some(hash(expected)) {
        seen.add("proxy 407");
        return StatusCode::PROXY_AUTHENTICATION_REQUIRED.into_response();
    }
    seen.add("proxy ok");
    let (parts, body) = request.into_parts();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let mut headers = parts.headers;
    headers.remove("proxy-authorization");
    let body = axum::body::to_bytes(body, usize::MAX).await.unwrap();
    let r = client
        .request(parts.method, parts.uri.to_string())
        .headers(headers)
        .body(body)
        .send()
        .await
        .unwrap();
    (r.status(), r.bytes().await.unwrap()).into_response()
}

/// An Anthropic-compatible gateway.
async fn fake_gateway(State(seen): State<Seen>, h: HeaderMap, body: String) -> Response {
    if h["authorization"] != format!("Bearer {GATEWAY_TOKEN}").as_str() || h["x-proxy-token"] != GATEWAY_HEADER {
        return (
            StatusCode::UNAUTHORIZED,
            r#"{"type":"error","error":{"message":"bad token"}}"#,
        )
            .into_response();
    }
    let v: Value = serde_json::from_str(&body).unwrap();
    seen.add(format!(
        "gateway {} beta={}",
        v["model"].as_str().unwrap(),
        h["anthropic-beta"].to_str().unwrap()
    ));
    let sse = [
        json!({ "type": "message_start", "message": { "usage": { "input_tokens": 5, "cache_read_input_tokens": 7 } } }),
        json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "text_delta", "text": "từ gateway" } }),
        json!({ "type": "message_delta", "delta": { "stop_reason": "end_turn" }, "usage": { "output_tokens": 3 } }),
        json!({ "type": "message_stop" }),
    ];
    let text: String = sse
        .iter()
        .map(|e| format!("event: {}\ndata: {e}\n\n", e["type"].as_str().unwrap()))
        .collect();
    ([("content-type", "text/event-stream")], text).into_response()
}

/// A gateway that passes the user's claude.ai login on to Anthropic.
async fn login_gateway(State(seen): State<Seen>, h: HeaderMap, body: String) -> Response {
    let refuse = |why: &str| {
        let v = json!({ "type": "error", "error": { "message": why } });
        (StatusCode::UNAUTHORIZED, v.to_string()).into_response()
    };
    if h.get("x-proxy-token").is_none_or(|t| t != GATEWAY_HEADER) {
        return refuse("Invalid X-Proxy-Token");
    }
    let Some(login) = h.get("authorization") else {
        return refuse("Missing Authorization header");
    };
    assert_eq!(login, &format!("Bearer {CLAUDE_LOGIN}"));
    assert!(!h.contains_key("x-api-key") && !h.contains_key("x-tg-hydra-key"));
    let v: Value = serde_json::from_str(&body).unwrap();
    seen.add(format!(
        "login {} {}",
        v["model"].as_str().unwrap(),
        h["x-stainless-lang"].to_str().unwrap()
    ));
    let answer =
        json!({ "content": [{ "type": "text", "text": "hi" }], "usage": { "input_tokens": 2, "output_tokens": 1 } });
    ([("anthropic-ratelimit-unified-status", "allowed")], answer.to_string()).into_response()
}

/// 127.0.0.2 is this machine too, but not on the list that always skips a proxy. macOS has
/// it only after `sudo ifconfig lo0 alias 127.0.0.2`; without it the proxy steps are left out.
fn kiro_ip() -> &'static str {
    if std::net::TcpListener::bind("127.0.0.2:0").is_ok() {
        "127.0.0.2"
    } else {
        "127.0.0.1"
    }
}

struct Hydra {
    temp: tempfile::TempDir,
    config: Config,
    env: Vec<(&'static str, String)>,
    http: reqwest::Client,
    seen: Seen,
}
impl Drop for Hydra {
    fn drop(&mut self) {
        let _ = self.run(&["stop"]);
    }
}
impl Hydra {
    async fn new() -> Hydra {
        let seen = Seen::default();
        let ip = kiro_ip();
        let usage = json!({ "subscriptionInfo": { "subscriptionTitle": "KIRO PRO+" }, "usageBreakdownList": [{ "currentUsage": 5, "usageLimit": 2000 }] });
        let kiro = Router::new()
            .route("/generateAssistantResponse", post(fake_kiro))
            .route("/getUsageLimits", get(move || async move { usage.to_string() }))
            .with_state(seen.clone());
        let kiro = listen(ip, kiro).await;
        let temp = tempfile::tempdir().unwrap();
        let free = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let config = Config {
            port: free,
            key: "local-key-0123456789".into(),
        };
        config.save(&temp.path().join("hydra")).unwrap();
        let path = |p: &str| temp.path().join(p).display().to_string();
        let env = vec![
            ("HOME", path("home")),
            ("USERPROFILE", path("home")),
            ("CLAUDE_CONFIG_DIR", path("claude")),
            // Where Claude Desktop and Kiro CLI keep their files.
            ("XDG_CONFIG_HOME", path("config")),
            ("LOCALAPPDATA", path("local")),
            ("APPDATA", path("roaming")),
            ("TG_HYDRA_KIRO_CLI_DB", path("kiro-cli.sqlite3")),
            ("TG_HYDRA_HOME", path("hydra")),
            ("TG_HYDRA_SECRETS", "file".into()),
            ("TG_HYDRA_TEST_KIRO", format!("http://{ip}:{kiro}")),
        ];
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        Hydra {
            temp,
            config,
            env,
            http,
            seen,
        }
    }
    fn dir(&self, p: &str) -> PathBuf {
        self.temp.path().join(p)
    }
    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_tg-hydra"));
        c.args(args).envs(self.env.iter().map(|(k, v)| (*k, v)));
        for k in [
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "http_proxy",
            "https_proxy",
            "all_proxy",
            "KIRO_API_KEY",
        ] {
            c.env_remove(k);
        }
        c
    }
    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }
    fn ok(&self, args: &[&str]) -> String {
        let o = self.run(args);
        assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8(o.stdout).unwrap()
    }
    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.config.base_url())
    }
    async fn api(&self, method: &str, path: &str, body: Option<Value>) -> Value {
        let mut r = self
            .http
            .request(method.parse().unwrap(), self.url(path))
            .bearer_auth(&self.config.key);
        if let Some(b) = body {
            r = r.json(&b);
        }
        let r = r.send().await.unwrap();
        let status = r.status();
        let v: Value = r.json().await.unwrap();
        assert!(status.is_success(), "{method} {path}: {v}");
        v
    }
    fn message(&self, text: &str) -> reqwest::RequestBuilder {
        self.http
            .post(self.url("/v1/messages?beta=true"))
            .bearer_auth(&self.config.key)
            .header("anthropic-beta", "b1")
            .json(
                &json!({ "model": "claude-sonnet-4-5", "stream": true, "max_tokens": 100,
                "tools": [{ "name": "Read", "input_schema": { "type": "object" } }],
                "messages": [{ "role": "user", "content": text }] }),
            )
    }
    async fn ask(&self, text: &str) -> (u16, String) {
        let r = self.message(text).send().await.unwrap();
        (r.status().as_u16(), r.text().await.unwrap())
    }
    async fn history(&self) -> Vec<Value> {
        let v = self.api("GET", "/api/requests?period=day&pageSize=50", None).await;
        v["items"].as_array().unwrap().clone()
    }
    async fn set_key(&self) {
        self.api("PUT", "/api/kiro", Some(json!({ "apiKey": KIRO_KEY }))).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn ensure_starts_one_server_and_a_tool_call_comes_through() {
    let h = Hydra::new().await;
    let mut runs: Vec<_> = (0..5)
        .map(|_| {
            h.command(&["ensure"])
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    for r in runs.drain(..) {
        let o = r.wait_with_output().unwrap();
        assert!(o.status.success());
        assert!(o.stdout.is_empty(), "hook output would go into the conversation");
    }
    let pid = |v: Value| v["pid"].as_u64().unwrap();
    let health = || async {
        h.http
            .get(h.url("/health"))
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap()
    };
    let first = pid(health().await);
    let clock = Instant::now();
    h.ok(&["ensure"]);
    assert!(clock.elapsed() < Duration::from_millis(500), "{:?}", clock.elapsed());
    assert_eq!(pid(health().await), first);
    let log = std::fs::read_to_string(h.dir("hydra/server.log")).unwrap();
    let started = concat!("tg-hydra ", env!("CARGO_PKG_VERSION"), " on ");
    assert_eq!(log.matches(started).count(), 1, "one server started: {log}");

    let (status, text) = h.ask("hello").await;
    assert_eq!((status, text.contains("credentials_missing")), (503, true), "{text}");
    h.set_key().await;
    assert!(h.ok(&["key", "test"]).contains("KIRO PRO+"));
    let (status, text) = h.ask("use a tool").await;
    assert_eq!(status, 200);
    assert!(
        text.contains(r#""name":"Read""#) && text.contains(r#""stop_reason":"tool_use""#),
        "{text}"
    );
    // The arguments come in pieces, which the client joins.
    let arguments: String = text
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l.strip_prefix("data: ")?).ok())
        .filter_map(|v| v["delta"]["partial_json"].as_str().map(str::to_owned))
        .collect();
    assert_eq!(arguments, r#"{"path":"a.rs"}"#, "{text}");
    let row = &h.history().await[0];
    assert_eq!(
        (&row["status"], &row["mode"], &row["reported_credits"]),
        (&json!(200), &json!("local"), &json!(0.25))
    );
    // The same request again is answered from memory, without paying twice.
    h.seen.take();
    assert_eq!(h.ask("use a tool").await.0, 200);
    assert!(h.seen.take().is_empty());

    let status = h.ok(&["status"]);
    assert!(
        status.contains("running") && status.contains("straight to Kiro"),
        "{status}"
    );
    // Asked for 4.5, which is not enabled: the enabled model of the same family answers.
    assert!(h.ok(&["logs"]).contains("claude-sonnet-5.5"));
    h.ok(&["stop"]);
    assert!(h.ok(&["status"]).contains("off, starts"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tool_call_arrives_while_it_is_written_and_a_cut_one_is_never_complete() {
    let h = Hydra::new().await;
    h.ok(&["ensure"]);
    h.set_key().await;
    let mut r = h.message("use a tool, write slowly").send().await.unwrap();
    let (mut text, mut named, mut stopped) = (String::new(), None, None);
    while let Some(chunk) = r.chunk().await.unwrap() {
        text += std::str::from_utf8(&chunk).unwrap();
        if text.contains(r#""name":"Read""#) {
            named.get_or_insert_with(Instant::now);
        }
        if text.contains(r#""stop_reason":"tool_use""#) {
            stopped.get_or_insert_with(Instant::now);
        }
    }
    let ahead = stopped.unwrap() - named.unwrap();
    assert!(ahead > Duration::from_millis(600), "{ahead:?} {text}");

    let (_, text) = h.ask("cut the tool").await;
    assert!(
        text.contains(r#""name":"Read""#) && text.contains("event: error"),
        "{text}"
    );
    // One block, the text before the tool, was closed. The tool's was not.
    assert_eq!(text.matches("event: content_block_stop").count(), 1, "{text}");
    assert!(!text.contains("message_stop"), "{text}");
    assert_eq!(h.history().await[0]["error_code"], "incomplete_stream");
}

#[tokio::test(flavor = "multi_thread")]
async fn switching_routes_between_requests_and_no_secret_in_any_log() {
    let h = Hydra::new().await;
    let proxy = Router::new().fallback(any(fake_proxy)).with_state(h.seen.clone());
    let proxy = listen("127.0.0.1", proxy).await;
    let gateway = Router::new()
        .route("/v1/messages", post(fake_gateway))
        .route(
            "/v1/models",
            get(|h: HeaderMap| async move {
                if h.get("x-proxy-token").is_none_or(|t| t != GATEWAY_HEADER) {
                    let why = r#"{"type":"error","error":{"message":"X-Proxy-Token is missing"}}"#;
                    return (StatusCode::UNAUTHORIZED, why);
                }
                (StatusCode::OK, r#"{"data":[{"id":"big"},{"id":"small"}]}"#)
            }),
        )
        .with_state(h.seen.clone());
    let gateway = listen("127.0.0.1", gateway).await;
    h.ok(&["ensure"]);
    h.set_key().await;
    let entry = json!({ "name": "Văn phòng", "url": format!("http://127.0.0.1:{proxy}"), "username": "an" });
    let id = h
        .api(
            "POST",
            "/api/connections/proxies",
            Some(json!({ "entry": entry, "password": "wrong" })),
        )
        .await["id"]
        .clone();
    let env = json!({ "env": { "ANTHROPIC_BASE_URL": format!("http://127.0.0.1:{gateway}"), "ANTHROPIC_AUTH_TOKEN": GATEWAY_TOKEN, "ANTHROPIC_DEFAULT_SONNET_MODEL": "big", "ANTHROPIC_MODEL": "opusplan" } });
    let gw = h
        .api(
            "POST",
            "/api/connections/gateways",
            Some(json!({ "entry": { "name": "tg-gateway" }, "env": env.to_string() })),
        )
        .await["id"]
        .clone();
    let use_mode = |mode: &'static str, id: Value| {
        let h = &h;
        async move {
            h.api(
                "PUT",
                "/api/connections",
                Some(json!({ "mode": mode, "id": id, "connect": false })),
            )
            .await
        }
    };
    let test = |kind: &'static str, id: Value| {
        let h = &h;
        async move {
            h.api("POST", "/api/connections/test", Some(json!({ "kind": kind, "id": id })))
                .await
        }
    };
    // The gateway's own words, then the header it asks for.
    let t = test("gateway", gw.clone()).await;
    assert!(
        t["ok"] == false && t["message"].as_str().unwrap().contains("X-Proxy-Token is missing"),
        "{t}"
    );
    let mut env = env;
    env["env"]["ANTHROPIC_CUSTOM_HEADERS"] = json!(format!("X-Proxy-Token: {GATEWAY_HEADER}"));
    let entry_of = json!({ "id": gw, "name": "tg-gateway" });
    let saved = h
        .api(
            "POST",
            "/api/connections/gateways",
            Some(json!({ "entry": entry_of, "env": env.to_string() })),
        )
        .await;
    assert_eq!(
        (&saved["id"], &saved["unused"]),
        (&gw, &json!(["ANTHROPIC_MODEL (opusplan)"]))
    );

    // Local.
    assert_eq!(h.ask("one").await.0, 200);
    assert_eq!(h.seen.take(), ["kiro one"]);
    let through_proxy = kiro_ip() == "127.0.0.2";
    if through_proxy {
        // Wrong proxy password: a clear 407, and nothing goes to Kiro directly.
        use_mode("proxy", id.clone()).await;
        let (status, text) = h.ask("two").await;
        assert_eq!(status, 502);
        assert!(text.contains("407") && text.contains("Văn phòng"), "{text}");
        assert_eq!(h.seen.take(), ["proxy 407"]);
        let t = test("proxy", id.clone()).await;
        assert!(
            t["ok"] == false && t["message"].as_str().unwrap().contains("407"),
            "{t}"
        );
        // Right password.
        let mut entry = entry.clone();
        entry["id"] = id.clone();
        h.api(
            "POST",
            "/api/connections/proxies",
            Some(json!({ "entry": entry, "password": PROXY_PASSWORD })),
        )
        .await;
        assert_eq!(test("proxy", id.clone()).await["ok"], true);
        h.seen.take();
        assert_eq!(h.ask("three").await.0, 200);
        assert_eq!(h.seen.take(), ["proxy ok", "kiro three"]);
    }
    // Gateway: its own model name and token, the client's headers, its answer unchanged.
    assert_eq!(test("gateway", gw.clone()).await["message"], "2 model");
    use_mode("gateway", gw.clone()).await;
    let (status, text) = h.ask("four").await;
    assert!(status == 200 && text.contains("từ gateway"), "{text}");
    assert_eq!(h.seen.take(), ["gateway big beta=b1"]);
    let row = h.history().await[0].clone();
    assert_eq!(
        (&row["mode"], &row["route"], &row["input_tokens"], &row["output_tokens"]),
        (&json!("gateway"), &json!("tg-gateway"), &json!(12), &json!(3))
    );
    // Unreachable gateway.
    let dead =
        json!({ "entry": { "id": gw, "name": "tg-gateway", "url": "http://127.0.0.1:9" }, "token": GATEWAY_TOKEN });
    h.api("POST", "/api/connections/gateways", Some(dead)).await;
    let (status, text) = h.ask("five").await;
    assert!(status == 502 && text.contains("gateway_unreachable"), "{text}");
    use_mode("local", Value::Null).await;
    assert_eq!(h.ask("six").await.0, 200);
    // tg-hydra must not be its own gateway.
    let own = json!({ "entry": { "url": h.config.base_url() } });
    let r = h
        .http
        .post(h.url("/api/connections/gateways"))
        .bearer_auth(&h.config.key)
        .json(&own)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 400);

    let logs = h.ok(&["logs", "-n", "100"]);
    assert!(logs.contains("local") && logs.contains("gateway:tg-gateway"), "{logs}");
    assert_eq!(logs.contains("proxy:Văn phòng"), through_proxy, "{logs}");
    let mut stored = logs + &std::fs::read_to_string(h.dir("hydra/server.log")).unwrap();
    h.ok(&["stop"]);
    for f in ["hydra.db", "hydra.db-wal"] {
        stored += &String::from_utf8_lossy(&std::fs::read(h.dir("hydra").join(f)).unwrap_or_default());
    }
    for secret in [
        KIRO_KEY,
        PROXY_PASSWORD,
        "p%40ss",
        "YW46",
        GATEWAY_TOKEN,
        GATEWAY_HEADER,
        &h.config.key,
    ] {
        assert!(!stored.contains(secret), "{secret} was stored");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_gateway_can_have_the_claude_login() {
    let h = Hydra::new().await;
    let gateway = Router::new()
        .route("/v1/messages", post(login_gateway))
        .route("/v1/models", get(login_gateway))
        .with_state(h.seen.clone());
    let url = format!("http://127.0.0.1:{}", listen("127.0.0.1", gateway).await);
    h.ok(&["ensure"]);
    h.set_key().await;
    let use_mode = |mode: &'static str, id: Value| {
        let h = &h;
        async move {
            h.api("PUT", "/api/connections", Some(json!({ "mode": mode, "id": id })))
                .await
        }
    };
    let env = || -> Value {
        let text = std::fs::read_to_string(h.dir("claude/settings.json")).unwrap();
        serde_json::from_str::<Value>(&text).unwrap()["env"].clone()
    };
    let save = |id: Value, token: &str| {
        let env = json!({ "ANTHROPIC_BASE_URL": url, "ANTHROPIC_CUSTOM_HEADERS": format!("X-Proxy-Token: {token}") });
        let h = &h;
        async move {
            let body = json!({ "entry": { "id": id, "name": "cc" }, "env": env.to_string() });
            h.api("POST", "/api/connections/gateways", Some(body)).await["id"].clone()
        }
    };
    let test = |id: Value| {
        let h = &h;
        async move {
            let body = json!({ "kind": "gateway", "id": id });
            h.api("POST", "/api/connections/test", Some(body)).await
        }
    };
    // The header is checked without a login; the login itself comes with the first message.
    let id = save(json!(""), "wrong").await;
    let t = test(id.clone()).await;
    assert!(
        t["ok"] == false && t["message"].as_str().unwrap().contains("Invalid X-Proxy-Token"),
        "{t}"
    );
    save(id.clone(), GATEWAY_HEADER).await;
    assert_eq!(test(id.clone()).await["ok"], true);

    use_mode("local", Value::Null).await;
    assert_eq!(env()["ANTHROPIC_AUTH_TOKEN"], h.config.key.as_str());
    use_mode("gateway", id.clone()).await;
    assert!(
        env().get("ANTHROPIC_AUTH_TOKEN").is_none(),
        "it would replace the login"
    );
    let header = env()["ANTHROPIC_CUSTOM_HEADERS"].as_str().unwrap().to_owned();
    let (name, value) = header.split_once(": ").unwrap();
    // As Claude Code sends it with these settings.
    let ask = |name: &'static str, value: String| {
        h.http
            .post(h.url("/v1/messages?beta=true"))
            .bearer_auth(CLAUDE_LOGIN)
            .header(name, value)
            .header("x-stainless-lang", "js")
            .json(&json!({ "model": "claude-opus-5-5", "messages": [{ "role": "user", "content": "hi" }] }))
            .send()
    };
    assert_eq!(name, "x-tg-hydra-key");
    assert_eq!(ask("x-tg-hydra-key", "wrong".into()).await.unwrap().status(), 401);
    assert_eq!(h.seen.take(), Vec::<String>::new());
    let r = ask("x-tg-hydra-key", value.to_owned()).await.unwrap();
    assert_eq!(
        (r.status().as_u16(), &r.headers()["anthropic-ratelimit-unified-status"]),
        (200, &"allowed".parse().unwrap())
    );
    assert_eq!(h.seen.take(), ["login claude-opus-5-5 js"]);
    assert_eq!(h.history().await[0]["route"], "cc");
    // A session from before still sends our key: it stays here.
    let (status, text) = h.ask("old session").await;
    assert!(status == 401 && text.contains("new Claude Code session"), "{text}");
    assert_eq!(h.seen.take(), Vec::<String>::new());
    // Back on Kiro, the login of an open session goes nowhere.
    use_mode("local", Value::Null).await;
    assert!(env().get("ANTHROPIC_CUSTOM_HEADERS").is_none());
    assert_eq!(ask("x-tg-hydra-key", value.to_owned()).await.unwrap().status(), 200);
    assert_eq!(h.seen.take(), ["kiro hi"]);

    let mut stored = std::fs::read_to_string(h.dir("hydra/server.log")).unwrap();
    h.ok(&["stop"]);
    for f in ["hydra.db", "hydra.db-wal"] {
        stored += &String::from_utf8_lossy(&std::fs::read(h.dir("hydra").join(f)).unwrap_or_default());
    }
    assert!(!stored.contains(CLAUDE_LOGIN) && !stored.contains(GATEWAY_HEADER));
}

#[tokio::test(flavor = "multi_thread")]
async fn it_stops_when_idle_and_comes_back_but_not_during_a_turn() {
    let mut h = Hydra::new().await;
    h.env.push(("TG_HYDRA_IDLE_MS", "700".into()));
    h.ok(&["ensure"]);
    h.set_key().await;
    let up = || async { h.http.get(h.url("/health")).send().await.is_ok() };
    // A request that takes longer than the idle time keeps the server up.
    let slow = tokio::spawn(h.message("slow").send());
    tokio::time::sleep(Duration::from_millis(1700)).await;
    assert!(up().await);
    // The client leaves: Kiro's connection is closed too, and the row says so.
    slow.abort();
    drop(slow);
    tokio::time::sleep(Duration::from_millis(200)).await;
    let row = h.history().await[0].clone();
    assert_eq!(
        (&row["status"], &row["error_code"]),
        (&json!(499), &json!("client_disconnect"))
    );
    tokio::time::sleep(Duration::from_millis(1700)).await;
    assert!(!up().await, "idle server stopped");
    h.ok(&["ensure"]);
    assert_eq!(h.ask("hello").await.0, 200, "same key and settings after a restart");

    // An answer that calls a tool leaves the turn open: the user may take a while to allow it.
    let r = h
        .message("use a tool")
        .header("x-claude-code-session-id", "0f8fad5b-d9cb-469f-a165-70867728950e");
    assert_eq!(
        r.send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap()
            .matches("tool_use")
            .count(),
        2
    );
    tokio::time::sleep(Duration::from_millis(1700)).await;
    assert!(up().await);
}

#[tokio::test(flavor = "multi_thread")]
async fn setup_and_uninstall_leave_claude_settings_as_they_were() {
    let h = Hydra::new().await;
    let file = h.dir("claude/settings.json");
    let original = "{\"theme\":\"dark\",   \"env\":{\"ANTHROPIC_BASE_URL\":\"https://old\"}}";
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, original).unwrap();
    let out = h.ok(&["setup"]);
    assert!(out.contains("tg-hydra key set"), "{out}");
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(v["env"]["ANTHROPIC_BASE_URL"], h.config.base_url());
    let hook = v["hooks"]["UserPromptSubmit"][0]["hooks"][0]["command"]
        .as_str()
        .unwrap();
    assert!(hook.contains("bin/tg-hydra") && hook.ends_with(" ensure"), "{hook}");
    // The hook works as written, from a shell, after the server stopped.
    h.ok(&["stop"]);
    if cfg!(unix) {
        let mut shell = Command::new("sh");
        shell.args(["-c", hook]).envs(h.env.iter().map(|(k, v)| (*k, v)));
        assert!(shell.output().unwrap().status.success());
        assert!(h.http.get(h.url("/health")).send().await.is_ok());
    }
    // "Off" removes it, a mode brings it back.
    h.ok(&["mode", "off"]);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
    h.ok(&["mode", "local"]);
    assert!(h.ok(&["status"]).contains("uses tg-hydra"));
    h.ok(&["uninstall"]);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
}

#[tokio::test(flavor = "multi_thread")]
async fn strangers_are_refused() {
    let h = Hydra::new().await;
    h.ok(&["ensure"]);
    let get = |path: &str| h.http.get(h.url(path));
    let status = |r: reqwest::RequestBuilder| async { r.send().await.unwrap().status().as_u16() };
    assert_eq!(status(get("/api/requests")).await, 401);
    assert_eq!(status(get("/v1/models")).await, 401);
    assert_eq!(status(get("/api/requests").bearer_auth("wrong")).await, 401);
    let key = &h.config.key;
    assert_eq!(status(get("/v1/models").header("x-api-key", key)).await, 200);
    assert_eq!(
        status(
            get("/api/requests")
                .bearer_auth(key)
                .header("host", "evil.example:8787")
        )
        .await,
        403
    );
    assert_eq!(status(get("/health").header("host", "evil.example")).await, 403);
    assert_eq!(
        status(
            get("/api/requests")
                .bearer_auth(key)
                .header("origin", "https://evil.example")
        )
        .await,
        403
    );
    // Another program on the port: named, not killed, and the prompt is held back (exit
    // code 2), because Claude Code would send it there.
    h.ok(&["stop"]);
    let other = std::net::TcpListener::bind(("127.0.0.1", h.config.port)).unwrap();
    std::thread::spawn(move || {
        for s in other.incoming().flatten() {
            use std::io::{Read, Write};
            let mut s = s;
            let _ = s.read(&mut [0; 512]);
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nhi");
        }
    });
    let o = h.run(&["ensure"]);
    assert_eq!(o.status.code(), Some(2));
    assert_eq!(h.run(&["start"]).status.code(), Some(1), "only for the hook");
    assert!(String::from_utf8_lossy(&o.stderr).contains("another program"));
}

/// Repeats what a 1.0.0 server says on /health, and notes what it is sent. Stops listening
/// when asked to shut down.
fn repeat_health(h: &Hydra) -> Arc<Mutex<String>> {
    let health = json!({ "service": "tg-hydra", "version": "1.0.0", "pid": 1, "keyId": h.config.key_id() }).to_string();
    let listener = std::net::TcpListener::bind(("127.0.0.1", h.config.port)).unwrap();
    let seen = Arc::new(Mutex::new(String::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        use std::io::{Read, Write};
        for mut s in listener.incoming().flatten() {
            let mut buffer = [0; 2048];
            let n = s.read(&mut buffer).unwrap_or(0);
            let request = String::from_utf8_lossy(&buffer[..n]).into_owned();
            log.lock().unwrap().push_str(&request);
            let length = health.len();
            let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n\r\n{health}");
            if request.starts_with("POST /api/shutdown") {
                return;
            }
        }
    });
    seen
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_that_repeats_our_health_answer_gets_neither_key_nor_prompt() {
    let h = Hydra::new().await;
    let seen = repeat_health(&h);
    for (args, code) in [(["ensure"], 2), (["start"], 1), (["desktop-key"], 1)] {
        let o = h.command(&args).env("TG_HYDRA_TEST_STRANGER", "1").output().unwrap();
        assert_eq!(o.status.code(), Some(code), "{args:?}");
        assert!(o.stdout.is_empty());
    }
    let seen = seen.lock().unwrap().clone();
    assert!(seen.contains("GET /health"), "{seen}");
    assert!(!seen.contains(&h.config.key), "{seen}");
}

/// Where the system tells who listens, an older server of the same user is replaced.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[tokio::test(flavor = "multi_thread")]
async fn a_server_too_old_to_prove_itself_is_replaced() {
    let h = Hydra::new().await;
    let seen = repeat_health(&h);
    h.ok(&["ensure"]);
    assert!(seen.lock().unwrap().contains("POST /api/shutdown"));
    let r = h.http.get(h.url("/health?nonce=abc")).send().await.unwrap();
    assert_eq!(r.json::<Value>().await.unwrap()["proof"], h.config.proof("abc"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_key_replaces_the_old_one_everywhere() {
    let h = Hydra::new().await;
    h.ok(&["setup"]);
    h.ok(&["setup", "--new-key"]);
    let new = Config::load(&h.dir("hydra")).unwrap().unwrap();
    assert_ne!(new.key, h.config.key);
    let status = |key: String| async {
        let r = h.http.get(h.url("/v1/models")).bearer_auth(key);
        r.send().await.unwrap().status().as_u16()
    };
    assert_eq!(status(h.config.key.clone()).await, 401);
    assert_eq!(status(new.key.clone()).await, 200);
    let settings = std::fs::read_to_string(h.dir("claude/settings.json")).unwrap();
    assert!(settings.contains(&new.key) && !settings.contains(&h.config.key));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_next_account_takes_over_when_the_first_is_out_of_credit() {
    let h = Hydra::new().await;
    h.ok(&["ensure"]);
    h.api("PUT", "/api/kiro", Some(json!({ "apiKey": EMPTY_KEY }))).await;
    let (status, text) = h.ask("one").await;
    assert!(status == 402 && text.contains("out of credits"), "{status} {text}");
    // Kiro CLI is not logged in yet: said in the list, and passed over by requests.
    let out = h.ok(&["account", "add", "cli"]);
    assert!(out.contains("Kiro CLI") && out.contains("kiro-cli login"), "{out}");
    let db = rusqlite::Connection::open(h.dir("kiro-cli.sqlite3")).unwrap();
    db.execute_batch("CREATE TABLE auth_kv (key TEXT PRIMARY KEY, value TEXT)")
        .unwrap();
    let login = json!({ "access_token": CLI_TOKEN, "refresh_token": "r", "expires_at": "2099-01-01T00:00:00Z", "profile_arn": "arn:p" });
    db.execute(
        "INSERT INTO auth_kv VALUES('kirocli:social:token',?)",
        [login.to_string()],
    )
    .unwrap();
    h.seen.take();
    assert_eq!(h.ask("two").await.0, 200);
    assert_eq!(h.seen.take(), ["empty", "cli", "kiro two"]);
    assert_eq!(h.history().await[0]["account"], "Kiro CLI");
    let used = h.api("GET", "/api/overview?period=day", None).await["accounts"].clone();
    assert!(
        used.as_array()
            .is_some_and(|l| l.iter().any(|a| a["account"] == "Kiro CLI" && a["requests"] == 1)),
        "{used}"
    );
    // The order and what is switched off are the user's.
    h.ok(&["account", "first", "kiro cli"]);
    h.ok(&["account", "off", "API key"]);
    let out = h.ok(&["status"]);
    assert!(
        out.contains("1. Kiro CLI (Kiro CLI): ready") && out.contains("2. API key (API key): off"),
        "{out}"
    );
    // Kept over a restart.
    h.ok(&["stop"]);
    h.ok(&["ensure"]);
    assert_eq!(h.ask("three").await.0, 200);
    assert_eq!(h.seen.take(), ["cli", "kiro three"]);
    h.ok(&["account", "remove", "Kiro CLI"]);
    assert_eq!(h.ask("four").await.0, 503, "the only one left is off");
    assert!(!h.run(&["account", "remove", "nobody"]).status.success());
}

#[tokio::test(flavor = "multi_thread")]
async fn claude_desktop_gets_its_key_from_a_command_that_starts_the_server() {
    let h = Hydra::new().await;
    h.ok(&["ensure"]);
    // The program itself is looked for outside the home folder, where a test cannot hide it.
    if !(cfg!(target_os = "macos") && std::path::Path::new("/Applications/Claude.app").is_dir()) {
        let o = h.run(&["desktop", "on"]);
        assert!(!o.status.success() && String::from_utf8_lossy(&o.stderr).contains("Claude Desktop not found"));
    }
    // The app's folder, as each system has it.
    let base = if cfg!(windows) {
        h.dir("local")
    } else if cfg!(target_os = "macos") {
        h.dir("home/Library/Application Support")
    } else {
        h.dir("config")
    };
    std::fs::create_dir_all(base.join("Claude")).unwrap();
    let file = base.join("Claude/claude_desktop_config.json");
    let original = r#"{"mcpServers":{}}"#;
    std::fs::write(&file, original).unwrap();
    assert!(h.ok(&["desktop", "on"]).contains("uses tg-hydra"));
    h.set_key().await;

    // What the app does at its start: read the configuration, run the helper, list models.
    let read = |p: PathBuf| serde_json::from_str::<Value>(&std::fs::read_to_string(p).unwrap()).unwrap();
    let library = base.join("Claude-3p/configLibrary");
    let id = read(library.join("_meta.json"))["appliedId"]
        .as_str()
        .unwrap()
        .to_owned();
    let profile = read(library.join(format!("{id}.json")));
    h.ok(&["stop"]);
    let mut helper = Command::new(profile["inferenceCredentialHelper"].as_str().unwrap());
    helper.arg(profile["inferenceCredentialHelperArgs"][0].as_str().unwrap());
    let o = helper.envs(h.env.iter().map(|(k, v)| (*k, v))).output().unwrap();
    let key = String::from_utf8(o.stdout).unwrap();
    assert_eq!(key.trim(), h.config.key, "nothing else may be printed");
    let url = profile["inferenceGatewayBaseUrl"].as_str().unwrap();
    let model = &profile["inferenceModels"][0];
    let body = json!({ "model": model, "max_tokens": 10, "messages": [{ "role": "user", "content": "hello" }] });
    let r = h.http.post(format!("{url}/v1/messages")).bearer_auth(key.trim());
    let r = r.json(&body).send().await.unwrap();
    assert_eq!(r.status(), 200, "{}", r.text().await.unwrap());

    assert!(h.ok(&["status"]).contains("Claude Desktop"));
    // The app shows it as connected, and changing the way out leaves Claude Code alone.
    let way = json!({ "mode": "local", "id": "", "connect": false });
    let c = h.api("PUT", "/api/connections", Some(way)).await;
    assert_eq!((&c["desktop"], &c["connected"]), (&json!(true), &json!(false)));
    // A new list of models reaches the app's configuration.
    let mut s = h.api("GET", "/api/settings", None).await["settings"].clone();
    s["models"] = json!(["claude-haiku-4.5"]);
    s["compactModel"] = json!("claude-haiku-4.5");
    h.api("PUT", "/api/settings", Some(s)).await;
    let profile = read(library.join(format!("{id}.json")));
    assert_eq!(profile["inferenceModels"], json!(["claude-haiku-4-5"]));
    h.ok(&["desktop", "off"]);
    assert_eq!(h.api("GET", "/api/connections", None).await["desktop"], false);
    assert_eq!(read(file), json!({ "mcpServers": {} }));
    assert!(!library.join(format!("{id}.json")).exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_closed_window_does_not_keep_an_idle_server_up() {
    let mut h = Hydra::new().await;
    h.env.push(("TG_HYDRA_IDLE_MS", "700".into()));
    let up = || async { h.http.get(h.url("/health")).send().await.is_ok() };
    let follow = |query: &str| {
        let url = h.url(&format!("/api/logs?tail=1{query}"));
        h.http.get(url).bearer_auth(&h.config.key).send()
    };
    h.ok(&["ensure"]);
    let viewer = follow("").await.unwrap();
    tokio::time::sleep(Duration::from_millis(1700)).await;
    assert!(up().await, "someone reads the log");
    drop(viewer);
    let _app = follow("&passive=1").await.unwrap();
    tokio::time::sleep(Duration::from_millis(1700)).await;
    assert!(!up().await, "the app in the background is not use");
}

#[tokio::test(flavor = "multi_thread")]
async fn changing_the_port_is_all_or_nothing_and_does_not_cut_requests() {
    let h = Hydra::new().await;
    h.ok(&["setup"]);
    h.set_key().await;
    let free = || {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let change = |body: Value| {
        h.http
            .put(h.url("/api/port"))
            .bearer_auth(&h.config.key)
            .json(&body)
            .send()
    };
    let saved = || Config::load(&h.dir("hydra")).unwrap().unwrap().port;
    let settings = h.dir("claude").join("settings.json");
    let base_url = || {
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
        v["env"]["ANTHROPIC_BASE_URL"].as_str().unwrap().to_owned()
    };

    let slow = tokio::spawn(h.message("slow").send());
    tokio::time::sleep(Duration::from_millis(300)).await;
    let r = change(json!({ "port": free() })).await.unwrap();
    assert_eq!(r.status(), 409, "a request is running");
    slow.abort();
    drop(slow);
    tokio::time::sleep(Duration::from_millis(300)).await;

    // Claude Code's settings cannot be edited: nothing may move.
    let good = std::fs::read_to_string(&settings).unwrap();
    let mut odd: Value = serde_json::from_str(&good).unwrap();
    odd["hooks"] = json!("odd");
    std::fs::write(&settings, odd.to_string()).unwrap();
    let r = change(json!({ "port": free() })).await.unwrap();
    assert_eq!(r.status(), 500);
    assert_eq!((saved(), base_url()), (h.config.port, h.config.base_url()));
    std::fs::write(&settings, good).unwrap();

    let port = free();
    assert_eq!(change(json!({ "port": port })).await.unwrap().status(), 200);
    assert_eq!((saved(), base_url()), (port, format!("http://127.0.0.1:{port}")));
}
