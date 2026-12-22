//! Kiro sign-in (API key or the Kiro IDE's own login) and Kiro's HTTP calls.
//!
//! API key: as tg-monitor does it, `Authorization: Bearer <key>` with `tokentype: API_KEY`;
//! a key has no profile ARN and is never refreshed. IDE login: the IDE's token file is only
//! read; a token refreshed here is kept in the keychain.
use crate::context::sha256_hex;
use crate::db::now_ms;
use crate::error::{HttpError, Result, err};
use crate::protocol::{clip, get_str, head, list, to_json};
use crate::routes::{ProxyEntry, explain};
use crate::secrets::{KIRO_IDE_TOKEN, KIRO_KEY, Secrets};
use crate::settings::{Settings, valid_region};
use reqwest::{Client, RequestBuilder, Response};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// The variable Kiro CLI reads its API key from.
pub const KEY_VAR: &str = "KIRO_API_KEY";
/// Shared profile Kiro uses for AWS Builder ID accounts in us-east-1.
const BUILDER_ID_PROFILE_ARN: &str = "arn:aws:codewhisperer:us-east-1:699475941385:profile/EHGA3GRVQMUK";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SignIn {
    #[default]
    ApiKey,
    Ide,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub access: String,
    pub kind: SignIn,
    pub profile_arn: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct IdeToken {
    refresh_token: String,
    access_token: Option<String>,
    /// Epoch ms.
    expires: i64,
    profile_arn: Option<String>,
    region: Option<String>,
    client_id: Option<String>,
    client_secret: Option<String>,
    /// Digest of the IDE's refresh token this one came from: a new IDE login wins.
    source: String,
}

/// HTTP to Kiro over one route.
pub struct Link<'a> {
    pub client: &'a Client,
    pub proxy: Option<&'a ProxyEntry>,
    pub settings: &'a Settings,
}

pub struct Kiro {
    secrets: Arc<dyn Secrets>,
    token_file: PathBuf,
    /// Tests send every Kiro call here instead of to Kiro.
    base: Option<String>,
    /// One refresh at a time; holds a token found earlier and one Kiro refused.
    ide: tokio::sync::Mutex<IdeState>,
    instance: String,
}
#[derive(Default)]
struct IdeState {
    cached: Option<IdeToken>,
    rejected: Option<String>,
}

fn missing(message: &str) -> HttpError {
    err(503, "credentials_missing", message)
}
fn invalid(message: &str) -> HttpError {
    err(503, "credentials_invalid", message)
}

/// Kiro replacement for tests: this machine or a reserved `.test` name only, so the variable
/// cannot send a key to a real host.
fn test_base() -> Option<String> {
    let base = std::env::var("TG_HYDRA_TEST_KIRO").ok()?;
    let url = reqwest::Url::parse(&base).ok()?;
    let host = url.host_str()?;
    (crate::routes::is_loopback(host) || host.ends_with(".test")).then(|| base.trim_end_matches('/').to_owned())
}

pub fn ide_token_file() -> std::io::Result<PathBuf> {
    Ok(crate::config::home_dir()?.join(".aws/sso/cache/kiro-auth-token.json"))
}

fn parse_time(v: Option<&Value>) -> Option<i64> {
    match v? {
        Value::Number(n) => n
            .as_f64()
            .map(|n| if n < 1e11 { (n * 1000.0) as i64 } else { n as i64 }),
        Value::String(s) => chrono::DateTime::parse_from_rfc3339(s)
            .ok()
            .map(|t| t.timestamp_millis()),
        _ => None,
    }
}

/// The IDE's token file with, for Builder ID / Identity Center logins, the registration file
/// next to it that holds the client id and secret.
fn read_ide_token(path: &Path) -> Result<IdeToken> {
    let read = |p: &Path| -> Option<Value> { serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok() };
    if !path.is_file() {
        return Err(missing(
            "Chưa thấy đăng nhập Kiro IDE trên máy này. Mở Kiro và đăng nhập, hoặc dùng API key.",
        ));
    }
    // Kiro may be rewriting the file right now: look twice.
    let v = read(path)
        .or_else(|| {
            std::thread::sleep(Duration::from_millis(100));
            read(path)
        })
        .ok_or_else(|| invalid("Không đọc được tệp đăng nhập của Kiro IDE."))?;
    let text = |v: &Value, k: &str| get_str(v, k).filter(|s| !s.is_empty()).map(str::to_owned);
    let refresh = text(&v, "refreshToken")
        .ok_or_else(|| invalid("Đăng nhập Kiro IDE thiếu refreshToken. Đăng nhập lại trong Kiro."))?;
    let mut token = IdeToken {
        source: sha256_hex(&refresh),
        refresh_token: refresh,
        access_token: text(&v, "accessToken"),
        expires: parse_time(v.get("expiresAt")).unwrap_or(0),
        profile_arn: text(&v, "profileArn"),
        region: text(&v, "region"),
        client_id: text(&v, "clientId"),
        client_secret: text(&v, "clientSecret"),
    };
    if token.region.as_deref().is_some_and(|r| !valid_region(r)) {
        return Err(invalid("Region trong đăng nhập Kiro IDE không hợp lệ."));
    }
    if let Some(hash) = text(&v, "clientIdHash").filter(|_| token.client_id.is_none()) {
        let safe = hash.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        let registration = safe
            .then(|| read(&path.with_file_name(format!("{hash}.json"))))
            .flatten();
        let registration =
            registration.ok_or_else(|| invalid("Thiếu tệp đăng ký SSO của Kiro IDE. Đăng nhập lại trong Kiro."))?;
        token.client_id = text(&registration, "clientId");
        token.client_secret = text(&registration, "clientSecret");
    }
    if token.client_id.is_some() != token.client_secret.is_some() {
        return Err(invalid("Đăng nhập SSO của Kiro IDE thiếu clientId hoặc clientSecret."));
    }
    Ok(token)
}

impl IdeToken {
    fn usable(&self, rejected: Option<&str>) -> bool {
        let access = self.access_token.as_deref();
        access.is_some() && access != rejected && self.expires > now_ms() + 120_000
    }
    fn token(&self) -> Token {
        Token {
            access: self.access_token.clone().unwrap_or_default(),
            kind: SignIn::Ide,
            profile_arn: self.profile_arn.clone(),
        }
    }
}

/// How the current sign-in looks, without contacting Kiro or showing a secret.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SignInStatus {
    pub sign_in: SignIn,
    /// "keychain", "env" or null.
    pub key_source: Option<&'static str>,
    pub key_hint: Option<String>,
    pub ide_found: bool,
    pub ide_expires: Option<i64>,
    pub problem: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Credits {
    pub label: &'static str,
    pub used: f64,
    pub limit: f64,
    pub reset_at: Option<i64>,
}
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Usage {
    pub plan: Option<String>,
    pub credits: Vec<Credits>,
}

impl Kiro {
    pub fn new(secrets: Arc<dyn Secrets>, token_file: PathBuf) -> Self {
        Self::with_base(secrets, token_file, test_base())
    }
    pub fn with_base(secrets: Arc<dyn Secrets>, token_file: PathBuf, base: Option<String>) -> Self {
        Kiro {
            secrets,
            token_file,
            base,
            ide: Default::default(),
            instance: uuid::Uuid::new_v4().simple().to_string(),
        }
    }

    fn api_key(&self) -> Result<Option<(String, &'static str)>> {
        let clean = |v: String| Some(v.trim().to_owned()).filter(|v| !v.is_empty());
        if let Some(key) = self.secrets.get(KIRO_KEY)?.and_then(clean) {
            return Ok(Some((key, "keychain")));
        }
        Ok(std::env::var(KEY_VAR).ok().and_then(clean).map(|k| (k, "env")))
    }
    pub fn set_api_key(&self, key: &str) -> Result<()> {
        let key = key.trim();
        if key.is_empty() {
            return self.secrets.delete(KIRO_KEY);
        }
        if key.len() > 4096 || !key.chars().all(|c| c.is_ascii_graphic()) {
            return Err(err(
                400,
                "invalid_key",
                "API key không được có khoảng trắng hay ký tự lạ.",
            ));
        }
        self.secrets.set(KIRO_KEY, key)
    }

    pub fn status(&self, sign_in: SignIn) -> SignInStatus {
        let key = self.api_key();
        let ide = read_ide_token(&self.token_file);
        let problem = match sign_in {
            SignIn::ApiKey => match &key {
                Ok(Some(_)) => None,
                Ok(None) => Some("Chưa có API key của Kiro.".to_owned()),
                Err(e) => Some(e.message.clone()),
            },
            SignIn::Ide => ide.as_ref().err().map(|e| e.message.clone()),
        };
        let key = key.ok().flatten();
        SignInStatus {
            sign_in,
            key_source: key.as_ref().map(|(_, source)| *source),
            key_hint: key.map(|(k, _)| {
                if k.len() >= 16 {
                    format!("…{}", crate::protocol::tail(&k, 4))
                } else {
                    "đã lưu".into()
                }
            }),
            ide_found: self.token_file.is_file(),
            ide_expires: ide.ok().map(|t| t.expires).filter(|t| *t > 0),
            problem,
        }
    }

    /// The token to use now. `rejected` is one Kiro just refused: the IDE's file is read
    /// again (Kiro may have renewed it) and only then is it refreshed here.
    pub async fn token(&self, sign_in: SignIn, rejected: Option<&str>, link: &Link<'_>) -> Result<Token> {
        if sign_in == SignIn::ApiKey {
            let key = self.api_key()?;
            let (access, _) = key.ok_or_else(|| {
                missing("Chưa có API key của Kiro. Mở tg-hydra, vào Cài đặt để dán key, hoặc chạy: tg-hydra key set")
            })?;
            return Ok(Token {
                access,
                kind: sign_in,
                profile_arn: None,
            });
        }
        let mut state = self.ide.lock().await;
        if let Some(r) = rejected {
            state.rejected = Some(r.to_owned());
        }
        let refused = state.rejected.clone();
        let file = read_ide_token(&self.token_file)?;
        if state.cached.is_none() {
            let saved = self.secrets.get(KIRO_IDE_TOKEN)?;
            state.cached = saved.and_then(|s| serde_json::from_str(&s).ok());
        }
        let cached = state.cached.clone().filter(|t| t.source == file.source);
        if let Some(t) = [cached.as_ref(), Some(&file)]
            .into_iter()
            .flatten()
            .find(|t| t.usable(refused.as_deref()))
        {
            let token = t.token();
            state.cached = Some(t.clone());
            return Ok(token);
        }
        let fresh = self.refresh(cached.unwrap_or(file), link).await?;
        // Saved before use: refresh tokens can be single-use.
        self.secrets.set(KIRO_IDE_TOKEN, &to_json(&fresh))?;
        let token = fresh.token();
        state.cached = Some(fresh);
        Ok(token)
    }

    async fn refresh(&self, old: IdeToken, link: &Link<'_>) -> Result<IdeToken> {
        let region = old.region.as_deref().unwrap_or("us-east-1");
        let (url, body) = match (&old.client_id, &old.client_secret) {
            (Some(id), Some(secret)) => (
                self.url(&format!("oidc.{region}.amazonaws.com"), "/token"),
                json!({ "grantType": "refresh_token", "clientId": id, "clientSecret": secret, "refreshToken": old.refresh_token }),
            ),
            _ => (
                self.url(&format!("prod.{region}.auth.desktop.kiro.dev"), "/refreshToken"),
                json!({ "refreshToken": old.refresh_token }),
            ),
        };
        let agent = format!("KiroIDE-{}-{}", link.settings.kiro_version, self.instance);
        let request = link.client.post(url).header("User-Agent", agent).json(&body);
        let response = send(request.timeout(Duration::from_secs(30)), link).await?;
        let status = response.status();
        let data: Value = response.json().await.unwrap_or_default();
        let (true, Some(access)) = (status.is_success(), get_str(&data, "accessToken")) else {
            return Err(err(
                502,
                "kiro_login_expired",
                format!(
                    "Không làm mới được đăng nhập Kiro IDE (HTTP {}). Mở Kiro và đăng nhập lại.",
                    status.as_u16()
                ),
            ));
        };
        let seconds = data
            .get("expiresIn")
            .and_then(Value::as_i64)
            .filter(|s| *s > 0)
            .unwrap_or(3600);
        let text = |k: &str| get_str(&data, k).map(str::to_owned);
        Ok(IdeToken {
            access_token: Some(access.to_owned()),
            refresh_token: text("refreshToken").unwrap_or(old.refresh_token),
            profile_arn: text("profileArn").or(old.profile_arn),
            expires: now_ms() + seconds * 1000,
            ..old
        })
    }

    /// Profile ARN chat needs with an IDE login. Social logins carry it; for the others Kiro
    /// is asked once and the answer kept.
    async fn profile_arn(&self, token: &Token, link: &Link<'_>) -> Result<Option<String>> {
        if token.kind == SignIn::ApiKey || token.profile_arn.is_some() {
            return Ok(token.profile_arn.clone());
        }
        let region = &link.settings.api_region;
        let mut arn = None;
        for host in [
            format!("q.{region}.amazonaws.com"),
            format!("codewhisperer.{region}.amazonaws.com"),
        ] {
            let request = self
                .authorized(
                    link.client.post(self.url(&host, "/ListAvailableProfiles")),
                    token,
                    link.settings,
                )
                .timeout(Duration::from_secs(15))
                .json(&json!({}));
            let Ok(response) = send(request, link).await else {
                continue;
            };
            let data: Value = response.json().await.unwrap_or_default();
            arn = list(&data, "profiles")
                .iter()
                .find_map(|p| get_str(p, "arn"))
                .map(str::to_owned);
            if arn.is_some() {
                break;
            }
        }
        let mut state = self.ide.lock().await;
        if let Some(cached) = state
            .cached
            .as_mut()
            .filter(|c| c.access_token.as_deref() == Some(&token.access))
        {
            if arn.is_none() && cached.client_id.is_some() && region == "us-east-1" {
                arn = Some(BUILDER_ID_PROFILE_ARN.into());
            }
            cached.profile_arn = arn.clone();
        }
        Ok(arn)
    }

    fn url(&self, host: &str, path: &str) -> String {
        match &self.base {
            Some(base) => format!("{base}{path}"),
            None => format!("https://{host}{path}"),
        }
    }
    pub fn host(&self, s: &Settings) -> String {
        match (&self.base, s.kiro_endpoint.as_str()) {
            (Some(base), _) => crate::routes::host_of(base),
            (None, "runtime") => format!("runtime.{}.kiro.dev", s.api_region),
            (None, _) => format!("q.{}.amazonaws.com", s.api_region),
        }
    }
    /// An address on Kiro's host, to see whether it can be reached.
    pub fn probe_url(&self, s: &Settings) -> String {
        self.url(&self.host(s), "/")
    }
    fn authorized(&self, request: RequestBuilder, token: &Token, s: &Settings) -> RequestBuilder {
        let ide = format!("KiroIDE-{}-{}", s.kiro_version, self.instance);
        let request = request
            .header("Authorization", format!("Bearer {}", token.access))
            .header(
                "User-Agent",
                format!("aws-sdk-js/1.0.27 ua/2.1 os/win32#10.0.26100 lang/js md/nodejs#22.21.1 api/codewhispererstreaming#1.0.27 m/E {ide}"),
            )
            .header("x-amz-user-agent", format!("aws-sdk-js/1.0.27 {ide}"));
        // Kiro tells keys from sign-in tokens by this header.
        if token.kind == SignIn::ApiKey {
            request.header("tokentype", "API_KEY")
        } else {
            request
        }
    }

    /// Sends a conversation. Retries once, and only when Kiro refused an IDE token.
    pub async fn chat(&self, payload: &mut Value, sign_in: SignIn, link: &Link<'_>) -> Result<Response> {
        let mut rejected: Option<String> = None;
        loop {
            let token = self.token(sign_in, rejected.as_deref(), link).await?;
            if let Some(arn) = self.profile_arn(&token, link).await? {
                payload["profileArn"] = json!(arn);
            }
            let url = self.url(&self.host(link.settings), "/generateAssistantResponse");
            let request = self
                .authorized(link.client.post(url), &token, link.settings)
                .header("Content-Type", "application/x-amz-json-1.0")
                .header(
                    "x-amz-target",
                    "AmazonCodeWhispererStreamingService.GenerateAssistantResponse",
                )
                .header("Accept", "application/vnd.amazon.eventstream")
                .header("x-amzn-codewhisperer-optout", "true")
                .header("x-amzn-kiro-agent-mode", "vibe")
                .header("amz-sdk-invocation-id", uuid::Uuid::new_v4().to_string())
                .header("amz-sdk-request", "attempt=1; max=1")
                .body(to_json(payload));
            let response = send(request, link).await?;
            let status = response.status().as_u16();
            if response.status().is_success() {
                return Ok(response);
            }
            if matches!(status, 401 | 403) && sign_in == SignIn::Ide && rejected.is_none() {
                rejected = Some(token.access);
                continue;
            }
            return Err(refusal(response, sign_in, link.settings).await);
        }
    }

    /// Plan and credits of the account. Costs nothing, so it is also the sign-in test.
    pub async fn usage(&self, sign_in: SignIn, link: &Link<'_>) -> Result<Usage> {
        let mut token = self.token(sign_in, None, link).await?;
        for attempt in 0.. {
            let arn = self.profile_arn(&token, link).await?;
            let region = arn
                .as_deref()
                .and_then(|a| a.split(':').nth(3))
                .filter(|r| valid_region(r));
            let region = region.unwrap_or(&link.settings.api_region);
            let url = self.url(&format!("q.{region}.amazonaws.com"), "/getUsageLimits");
            let mut query = vec![("origin", "AI_EDITOR"), ("resourceType", "AGENTIC_REQUEST")];
            query.extend(arn.as_deref().map(|a| ("profileArn", a)));
            let url = reqwest::Url::parse_with_params(&url, query).map_err(crate::error::internal)?;
            let request = self
                .authorized(link.client.get(url), &token, link.settings)
                .header("Accept", "application/json")
                .timeout(Duration::from_secs(15));
            let response = send(request, link).await?;
            if response.status().is_success() {
                let data: Value = response.json().await.unwrap_or_default();
                return parse_usage(&data).ok_or_else(|| {
                    err(
                        502,
                        "kiro_usage_unknown",
                        "Kiro trả về thông tin credit ở dạng chưa biết.",
                    )
                });
            }
            if matches!(response.status().as_u16(), 401 | 403) && sign_in == SignIn::Ide && attempt == 0 {
                token = self.token(sign_in, Some(&token.access), link).await?;
                continue;
            }
            return Err(refusal(response, sign_in, link.settings).await);
        }
        unreachable!("the loop returns on its second pass")
    }
}

/// Sends a request, naming the hop that failed.
pub async fn send(request: RequestBuilder, link: &Link<'_>) -> Result<Response> {
    let response = request.send().await.map_err(|e| explain(&e, "kiro", link.proxy))?;
    match link.proxy {
        Some(p) if response.status().as_u16() == 407 => Err(crate::routes::proxy_auth(&p.name)),
        _ => Ok(response),
    }
}

/// Kiro's structured error (`__type`, `message`, `reason`), without the raw body.
fn reason(text: &str) -> String {
    let v: Value = serde_json::from_str(text).unwrap_or_default();
    let kind = get_str(&v, "__type").and_then(|t| t.rsplit('#').next());
    let message = ["message", "Message", "reason"].iter().find_map(|k| get_str(&v, k));
    let joined = [kind, message].into_iter().flatten().collect::<Vec<_>>().join(" – ");
    clip(&joined.split_whitespace().collect::<Vec<_>>().join(" "), 300, "…")
}
async fn refusal(response: Response, sign_in: SignIn, s: &Settings) -> HttpError {
    let status = response.status().as_u16();
    let reason = reason(&response.text().await.unwrap_or_default());
    let detail = if reason.is_empty() {
        String::new()
    } else {
        format!(": {}", head(&reason, 400))
    };
    let (out, code, text) = match (status, sign_in) {
        (401 | 403, SignIn::ApiKey) => (
            502,
            "kiro_key_rejected".to_owned(),
            format!("Kiro không nhận API key (HTTP {status}{detail}). Kiểm tra key và gói Kiro của bạn."),
        ),
        (401 | 403, SignIn::Ide) => (
            502,
            "kiro_login_expired".to_owned(),
            format!("Kiro không nhận đăng nhập IDE (HTTP {status}{detail}). Mở Kiro và đăng nhập lại."),
        ),
        (530, _) => (
            502,
            "kiro_http_530".into(),
            format!(
                "Không có Kiro API ở region “{}”. Đổi region trong Cài đặt.",
                s.api_region
            ),
        ),
        (400 | 402 | 429, _) => (
            status,
            format!("kiro_http_{status}"),
            format!("Kiro trả lỗi HTTP {status}{detail}"),
        ),
        _ => (
            502,
            format!("kiro_http_{status}"),
            format!("Kiro trả lỗi HTTP {status}{detail}"),
        ),
    };
    tracing::warn!("{code}{detail}");
    err(out, &code, text)
}

pub fn parse_usage(v: &Value) -> Option<Usage> {
    let num = |v: &Value, keys: [&str; 2]| keys.iter().find_map(|k| v.get(k)?.as_f64()).filter(|n| n.is_finite());
    let entry = |label, v: &Value, reset: Option<&Value>| {
        Some(Credits {
            label,
            used: num(v, ["currentUsageWithPrecision", "currentUsage"])?,
            limit: num(v, ["usageLimitWithPrecision", "usageLimit"])?,
            reset_at: parse_time(reset),
        })
    };
    let mut credits = Vec::new();
    for b in list(v, "usageBreakdownList") {
        credits.extend(entry("Credit", b, b.get("nextDateReset").or(v.get("nextDateReset"))));
        if let Some(t) = b
            .get("freeTrialInfo")
            .filter(|t| get_str(t, "freeTrialStatus") == Some("ACTIVE"))
        {
            credits.extend(entry("Dùng thử", t, t.get("freeTrialExpiry")));
        }
        for bonus in list(b, "bonuses")
            .iter()
            .filter(|b| get_str(b, "status") != Some("EXHAUSTED"))
        {
            credits.extend(entry("Tặng thêm", bonus, bonus.get("expiresAt")));
        }
    }
    (!credits.is_empty()).then(|| Usage {
        plan: v
            .pointer("/subscriptionInfo/subscriptionTitle")
            .and_then(Value::as_str)
            .map(str::to_owned),
        credits,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::FileStore;
    use axum::{Json, Router, extract::State, http::HeaderMap, routing::post};
    use std::sync::Mutex;

    #[test]
    fn usage_like_tg_monitor_reads_it() {
        let v = json!({ "subscriptionInfo": { "subscriptionTitle": "KIRO PRO" }, "nextDateReset": 4102444800i64,
            "usageBreakdownList": [{ "currentUsageWithPrecision": 250.5, "usageLimitWithPrecision": 1000,
                "freeTrialInfo": { "freeTrialStatus": "EXPIRED", "currentUsage": 1, "usageLimit": 2 },
                "bonuses": [{ "currentUsage": 10, "usageLimit": 100, "status": "ACTIVE" }, { "currentUsage": 5, "usageLimit": 5, "status": "EXHAUSTED" }] }] });
        let u = parse_usage(&v).unwrap();
        assert_eq!(u.plan.as_deref(), Some("KIRO PRO"));
        assert_eq!(
            u.credits.iter().map(|c| c.label).collect::<Vec<_>>(),
            ["Credit", "Tặng thêm"]
        );
        assert_eq!(
            (u.credits[0].used, u.credits[0].reset_at),
            (250.5, Some(4_102_444_800_000))
        );
        assert!(parse_usage(&json!({ "usageBreakdownList": [{ "currentUsage": 3 }] })).is_none());
    }

    #[test]
    fn error_bodies_become_one_line() {
        assert_eq!(
            reason(r#"{"__type":"com.amazon#Throttling","message":"slow\n down"}"#),
            "Throttling – slow down"
        );
        assert_eq!(reason("<html>secret</html>"), "");
    }

    type Calls = Arc<Mutex<Vec<String>>>;
    /// Refuses the token "old", renews to "new", then answers.
    async fn fake() -> (String, Calls) {
        let calls = Calls::default();
        let refresh = |State(c): State<Calls>, Json(b): Json<Value>| async move {
            c.lock()
                .unwrap()
                .push(format!("refresh {}", b["refreshToken"].as_str().unwrap()));
            tokio::time::sleep(Duration::from_millis(30)).await;
            Json(json!({ "accessToken": "new", "refreshToken": "r2", "profileArn": "arn:p", "expiresIn": 3600 }))
        };
        let chat = |State(c): State<Calls>, h: HeaderMap, body: String| async move {
            let get = |k: &str| h.get(k).map_or("", |v| v.to_str().unwrap()).to_owned();
            let body: Value = serde_json::from_str(&body).unwrap();
            c.lock().unwrap().push(format!(
                "chat {} {} {}",
                get("authorization"),
                get("tokentype"),
                body["profileArn"]
            ));
            if get("authorization") == "Bearer old" {
                axum::http::StatusCode::FORBIDDEN
            } else {
                axum::http::StatusCode::OK
            }
        };
        let app = Router::new()
            .route("/refreshToken", post(refresh))
            .route("/generateAssistantResponse", post(chat))
            .with_state(calls.clone());
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await });
        (base, calls)
    }

    #[tokio::test]
    async fn an_api_key_is_sent_as_one_and_an_ide_login_is_renewed_once() {
        let dir = tempfile::tempdir().unwrap();
        let (base, calls) = fake().await;
        let file = dir.path().join("kiro-auth-token.json");
        let original =
            json!({ "accessToken": "old", "refreshToken": "r1", "expiresAt": "2099-01-01T00:00:00.000Z" }).to_string();
        std::fs::write(&file, &original).unwrap();
        let secrets: Arc<dyn Secrets> = Arc::new(FileStore::new(dir.path()));
        let kiro = Kiro::with_base(secrets.clone(), file.clone(), Some(base));
        let settings = Settings::default();
        let client = crate::routes::client(None, secrets.as_ref()).unwrap();
        let link = Link {
            client: &client,
            proxy: None,
            settings: &settings,
        };

        let chat = |s| {
            let (kiro, link) = (&kiro, &link);
            async move { kiro.chat(&mut json!({}), s, link).await }
        };
        assert_eq!(chat(SignIn::ApiKey).await.unwrap_err().code, "credentials_missing");
        kiro.set_api_key(" ksk_1 ").unwrap();
        chat(SignIn::ApiKey).await.unwrap();
        assert_eq!(
            calls.lock().unwrap().drain(..).collect::<Vec<_>>(),
            ["chat Bearer ksk_1 API_KEY null"]
        );

        // Three requests whose token is refused at the same time share one refresh.
        let (a, b, c) = tokio::join!(chat(SignIn::Ide), chat(SignIn::Ide), chat(SignIn::Ide));
        assert!(a.is_ok() && b.is_ok() && c.is_ok());
        let log = calls.lock().unwrap().clone();
        assert_eq!(log.iter().filter(|l| l.starts_with("refresh")).count(), 1, "{log:?}");
        assert!(log.contains(&"chat Bearer new  \"arn:p\"".to_owned()), "{log:?}");
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            original,
            "the IDE's file is never written"
        );

        // A new login in the IDE replaces the token kept here.
        std::fs::write(&file, original.replace("r1", "r9").replace("old", "ide-new")).unwrap();
        assert_eq!(kiro.token(SignIn::Ide, None, &link).await.unwrap().access, "ide-new");
    }
}
