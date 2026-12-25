//! Kiro sign-in (API key, or the login of the Kiro IDE or Kiro CLI) and Kiro's HTTP calls.
//!
//! API key: as tg-monitor does it, `Authorization: Bearer <key>` with `tokentype: API_KEY`;
//! a key has no profile ARN and is never refreshed. Logins: the IDE's token file and the
//! CLI's database are only read; a token refreshed here is kept in the keychain.
use crate::accounts::{Account, MAIN};
use crate::context::sha256_hex;
use crate::db::now_ms;
use crate::error::{HttpError, Result, err};
use crate::protocol::{clip, get_str, head, list, to_json};
use crate::routes::{ProxyEntry, explain};
use crate::secrets::{KIRO_CLI_TOKEN, KIRO_IDE_TOKEN, Secrets};
use crate::settings::{Settings, valid_region};
use reqwest::{Client, RequestBuilder, Response};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The variable Kiro CLI reads its API key from.
pub const KEY_VAR: &str = "KIRO_API_KEY";
const OUT_OF_CREDIT: &str = "kiro_http_402";
/// How long other accounts go first after one ran out of credit, or failed to sign in.
const REST_NO_CREDIT: i64 = 10 * 60_000;
const REST_SIGN_IN: i64 = 60_000;
/// Shared profile Kiro uses for AWS Builder ID accounts in us-east-1.
const BUILDER_ID_PROFILE_ARN: &str = "arn:aws:codewhisperer:us-east-1:699475941385:profile/EHGA3GRVQMUK";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SignIn {
    #[default]
    ApiKey,
    /// The Kiro IDE's login on this machine.
    Ide,
    /// Kiro CLI's login on this machine.
    Cli,
}
impl SignIn {
    pub fn label(self) -> &'static str {
        match self {
            SignIn::ApiKey => "API key",
            SignIn::Ide => "Kiro IDE",
            SignIn::Cli => "Kiro CLI",
        }
    }
    fn again(self) -> &'static str {
        match self {
            SignIn::ApiKey => "Kiểm tra key và gói Kiro của bạn.",
            SignIn::Ide => "Mở Kiro và đăng nhập lại.",
            SignIn::Cli => "Đăng nhập lại bằng lệnh: kiro-cli login",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub access: String,
    pub kind: SignIn,
    pub profile_arn: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct LoginToken {
    refresh_token: String,
    access_token: Option<String>,
    /// Epoch ms.
    expires: i64,
    profile_arn: Option<String>,
    region: Option<String>,
    client_id: Option<String>,
    client_secret: Option<String>,
    /// Digest of the refresh token on disk this one came from: a new login there wins.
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
    places: Places,
    /// Tests send every Kiro call here instead of to Kiro.
    base: Option<String>,
    ide: tokio::sync::Mutex<LoginState>,
    cli: tokio::sync::Mutex<LoginState>,
    /// Accounts that failed a moment ago, by id: until when others go first, and why.
    resting: Mutex<HashMap<String, (i64, String)>>,
    instance: String,
}
/// Where the logins of Kiro's own programs are.
#[derive(Debug, Clone)]
pub struct Places {
    /// The IDE's token file.
    pub ide: PathBuf,
    /// The CLI's database.
    pub cli: PathBuf,
}
impl Places {
    pub fn on_this_machine() -> std::io::Result<Places> {
        let home = crate::config::home_dir()?;
        let set = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
        let data = if cfg!(target_os = "macos") {
            home.join("Library/Application Support")
        } else if cfg!(windows) {
            set("LOCALAPPDATA").unwrap_or_else(|| home.join("AppData/Local"))
        } else {
            set("XDG_DATA_HOME").unwrap_or_else(|| home.join(".local/share"))
        };
        Ok(Places {
            ide: home.join(".aws/sso/cache/kiro-auth-token.json"),
            cli: set("TG_HYDRA_KIRO_CLI_DB").unwrap_or_else(|| data.join("kiro-cli/data.sqlite3")),
        })
    }
}
/// One refresh at a time; holds a token found earlier and one Kiro refused.
#[derive(Default)]
struct LoginState {
    cached: Option<LoginToken>,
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
fn read_ide_token(path: &Path) -> Result<LoginToken> {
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
    let mut token = LoginToken {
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

/// Kiro CLI's login. Its database is opened read-only: the CLI may be using it.
fn read_cli_token(path: &Path) -> Result<LoginToken> {
    use rusqlite::{Connection, OpenFlags, OptionalExtension};
    if !path.is_file() {
        return Err(missing(
            "Chưa thấy đăng nhập Kiro CLI trên máy này. Chạy: kiro-cli login",
        ));
    }
    let unreadable = |e: rusqlite::Error| {
        tracing::warn!("kiro-cli: {e}");
        invalid("Không đọc được dữ liệu đăng nhập của Kiro CLI.")
    };
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(unreadable)?;
    db.busy_timeout(Duration::from_secs(2)).map_err(unreadable)?;
    // The first of these entries that holds something. "odic" is how the CLI spells it.
    let entry = |keys: &[&str]| -> Result<Option<Value>> {
        for key in keys {
            let sql = "SELECT CAST(value AS TEXT) FROM auth_kv WHERE key=?";
            let found: Option<Option<String>> =
                db.query_row(sql, [key], |r| r.get(0)).optional().map_err(unreadable)?;
            let found: Option<Value> = found.flatten().and_then(|v| serde_json::from_str(&v).ok());
            if let Some(v) = found.filter(Value::is_object) {
                return Ok(Some(v));
            }
        }
        Ok(None)
    };
    let text = |v: &Value, k: &str| get_str(v, k).filter(|s| !s.is_empty()).map(str::to_owned);
    let login = entry(&["kirocli:social:token", "kirocli:odic:token", "codewhisperer:odic:token"])?;
    let Some((login, refresh)) = login.and_then(|v| text(&v, "refresh_token").map(|r| (v, r))) else {
        return Err(missing("Kiro CLI chưa đăng nhập. Chạy: kiro-cli login"));
    };
    let mut token = LoginToken {
        source: sha256_hex(&refresh),
        refresh_token: refresh,
        access_token: text(&login, "access_token"),
        expires: parse_time(login.get("expires_at")).unwrap_or(0),
        profile_arn: text(&login, "profile_arn"),
        region: text(&login, "region"),
        ..Default::default()
    };
    // Logins with Google or GitHub carry their profile and have no registration.
    if token.profile_arn.is_none() {
        let registration = entry(&[
            "kirocli:odic:device-registration",
            "codewhisperer:odic:device-registration",
        ])?
        .unwrap_or_default();
        token.client_id = text(&registration, "client_id");
        token.client_secret = text(&registration, "client_secret");
        token.region = token.region.or(text(&registration, "region"));
        // The profile chosen at login; older versions have no such table.
        let sql = "SELECT CAST(value AS TEXT) FROM state WHERE key='api.codewhisperer.profile'";
        let profile: Option<String> = db.query_row(sql, [], |r| r.get(0)).ok();
        let profile: Value = profile.and_then(|p| serde_json::from_str(&p).ok()).unwrap_or_default();
        token.profile_arn = text(&profile, "arn");
    }
    if token.region.as_deref().is_some_and(|r| !valid_region(r)) {
        return Err(invalid("Region trong đăng nhập Kiro CLI không hợp lệ."));
    }
    if token.client_id.is_some() != token.client_secret.is_some() {
        return Err(invalid(
            "Đăng nhập SSO của Kiro CLI thiếu client_id hoặc client_secret.",
        ));
    }
    Ok(token)
}

/// Region of a profile, where its chat has to go: a company's sign-in region can differ.
fn arn_region(arn: Option<&str>) -> Option<&str> {
    arn?.split(':').nth(3).filter(|r| valid_region(r))
}

/// Failures of the account itself; another account can still answer.
fn account_failed(e: &HttpError) -> bool {
    [
        "credentials_missing",
        "credentials_invalid",
        "kiro_key_rejected",
        "kiro_login_expired",
        OUT_OF_CREDIT,
    ]
    .contains(&e.code.as_str())
}

impl LoginToken {
    fn usable(&self, rejected: Option<&str>) -> bool {
        let access = self.access_token.as_deref();
        access.is_some() && access != rejected && self.expires > now_ms() + 120_000
    }
    fn token(&self, kind: SignIn) -> Token {
        Token {
            access: self.access_token.clone().unwrap_or_default(),
            kind,
            profile_arn: self.profile_arn.clone(),
        }
    }
}

/// How an account looks, without contacting Kiro or showing a secret.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountStatus {
    #[serde(flatten)]
    pub account: Account,
    /// "keychain", "env" or null.
    pub key_source: Option<&'static str>,
    pub key_hint: Option<String>,
    pub problem: Option<String>,
    /// Other accounts go first until this time, because of `rest_reason`.
    pub resting_until: Option<i64>,
    pub rest_reason: Option<String>,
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
    pub fn new(secrets: Arc<dyn Secrets>, places: Places) -> Self {
        Self::with_base(secrets, places, test_base())
    }
    pub fn with_base(secrets: Arc<dyn Secrets>, places: Places, base: Option<String>) -> Self {
        Kiro {
            secrets,
            places,
            base,
            ide: Default::default(),
            cli: Default::default(),
            resting: Default::default(),
            instance: uuid::Uuid::new_v4().simple().to_string(),
        }
    }

    fn api_key(&self, account: &Account) -> Result<Option<(String, &'static str)>> {
        let clean = |v: String| Some(v.trim().to_owned()).filter(|v| !v.is_empty());
        if let Some(key) = self.secrets.get(&account.key_name())?.and_then(clean) {
            return Ok(Some((key, "keychain")));
        }
        // The variable is one key, so it stands for one account.
        let env = std::env::var(KEY_VAR).ok().filter(|_| account.id == MAIN);
        Ok(env.and_then(clean).map(|k| (k, "env")))
    }
    fn read_login(&self, kind: SignIn) -> Result<LoginToken> {
        if kind == SignIn::Cli {
            read_cli_token(&self.places.cli)
        } else {
            read_ide_token(&self.places.ide)
        }
    }
    fn login_state(&self, kind: SignIn) -> (&tokio::sync::Mutex<LoginState>, &'static str) {
        if kind == SignIn::Cli {
            (&self.cli, KIRO_CLI_TOKEN)
        } else {
            (&self.ide, KIRO_IDE_TOKEN)
        }
    }

    pub fn status(&self, account: &Account) -> AccountStatus {
        let mut key = None;
        let problem = match account.kind {
            SignIn::ApiKey => match self.api_key(account) {
                Ok(Some(k)) => {
                    key = Some(k);
                    None
                }
                Ok(None) => Some("Chưa có API key của Kiro.".to_owned()),
                Err(e) => Some(e.message),
            },
            kind => self.read_login(kind).err().map(|e| e.message),
        };
        let rest = crate::app::lock(&self.resting).get(&account.id).cloned();
        let rest = rest.filter(|(until, _)| *until > now_ms());
        AccountStatus {
            account: account.clone(),
            key_source: key.as_ref().map(|(_, source)| *source),
            key_hint: key.map(|(k, _)| {
                if k.len() >= 16 {
                    format!("…{}", crate::protocol::tail(&k, 4))
                } else {
                    "đã lưu".into()
                }
            }),
            problem,
            resting_until: rest.as_ref().map(|r| r.0),
            rest_reason: rest.map(|r| r.1),
        }
    }
    /// Forgets earlier failures, after the accounts or their keys changed.
    pub fn wake(&self) {
        crate::app::lock(&self.resting).clear();
    }
    /// Accounts in the order to try them: those that just failed come last.
    pub fn order<'a>(&self, accounts: &'a [Account]) -> Result<Vec<&'a Account>> {
        let now = now_ms();
        let resting = crate::app::lock(&self.resting);
        let mut list: Vec<&Account> = accounts.iter().filter(|a| !a.off).collect();
        list.sort_by_key(|a| resting.get(&a.id).is_some_and(|(until, _)| *until > now));
        if list.is_empty() {
            return Err(missing(
                "Chưa có tài khoản Kiro nào được bật. Mở tg-hydra, vào Cài đặt để thêm.",
            ));
        }
        Ok(list)
    }

    /// The token to use now. `rejected` is one Kiro just refused: the login on disk is read
    /// again (Kiro may have renewed it) and only then is it refreshed here.
    async fn token(&self, account: &Account, rejected: Option<&str>, link: &Link<'_>) -> Result<Token> {
        let kind = account.kind;
        if kind == SignIn::ApiKey {
            let key = self.api_key(account)?;
            let (access, _) = key.ok_or_else(|| {
                missing("Chưa có API key của Kiro. Mở tg-hydra, vào Cài đặt để dán key, hoặc chạy: tg-hydra key set")
            })?;
            return Ok(Token {
                access,
                kind,
                profile_arn: None,
            });
        }
        let (state, secret) = self.login_state(kind);
        let mut state = state.lock().await;
        if let Some(r) = rejected {
            state.rejected = Some(r.to_owned());
        }
        let refused = state.rejected.clone();
        let file = self.read_login(kind)?;
        if state.cached.is_none() {
            let saved = self.secrets.get(secret)?;
            state.cached = saved.and_then(|s| serde_json::from_str(&s).ok());
        }
        let cached = state.cached.clone().filter(|t| t.source == file.source);
        if let Some(t) = [cached.as_ref(), Some(&file)]
            .into_iter()
            .flatten()
            .find(|t| t.usable(refused.as_deref()))
        {
            let token = t.token(kind);
            state.cached = Some(t.clone());
            return Ok(token);
        }
        let fresh = self.refresh(kind, cached.unwrap_or(file), link).await?;
        // Saved before use: refresh tokens can be single-use.
        self.secrets.set(secret, &to_json(&fresh))?;
        let token = fresh.token(kind);
        state.cached = Some(fresh);
        Ok(token)
    }

    async fn refresh(&self, kind: SignIn, old: LoginToken, link: &Link<'_>) -> Result<LoginToken> {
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
                    "Không làm mới được đăng nhập {} (HTTP {}). {}",
                    kind.label(),
                    status.as_u16(),
                    kind.again()
                ),
            ));
        };
        let seconds = data
            .get("expiresIn")
            .and_then(Value::as_i64)
            .filter(|s| *s > 0)
            .unwrap_or(3600);
        let text = |k: &str| get_str(&data, k).map(str::to_owned);
        Ok(LoginToken {
            access_token: Some(access.to_owned()),
            refresh_token: text("refreshToken").unwrap_or(old.refresh_token),
            profile_arn: text("profileArn").or(old.profile_arn),
            expires: now_ms() + seconds * 1000,
            ..old
        })
    }

    /// Profile ARN chat needs with a login. Social logins carry it; for the others Kiro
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
        let mut state = self.login_state(token.kind).0.lock().await;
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
        self.host_in(s, &s.api_region)
    }
    fn host_in(&self, s: &Settings, region: &str) -> String {
        match (&self.base, s.kiro_endpoint.as_str()) {
            (Some(base), _) => crate::routes::host_of(base),
            (None, "runtime") => format!("runtime.{region}.kiro.dev"),
            (None, _) => format!("q.{region}.amazonaws.com"),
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

    /// Sends a conversation with the first account that works. Returns the name of that one.
    pub async fn chat(&self, payload: &mut Value, accounts: &[Account], link: &Link<'_>) -> Result<(Response, String)> {
        let mut failed: Vec<(&str, HttpError)> = Vec::new();
        for account in self.order(accounts)? {
            match self.chat_as(payload, account, link).await {
                Ok(response) => {
                    crate::app::lock(&self.resting).remove(&account.id);
                    return Ok((response, account.name.clone()));
                }
                Err(e) if account_failed(&e) => {
                    let rest = if e.code == OUT_OF_CREDIT {
                        REST_NO_CREDIT
                    } else {
                        REST_SIGN_IN
                    };
                    let rest = (now_ms() + rest, e.message.clone());
                    crate::app::lock(&self.resting).insert(account.id.clone(), rest);
                    failed.push((&account.name, e));
                }
                Err(e) => return Err(e),
            }
        }
        let all: Vec<String> = failed.iter().map(|(n, e)| format!("{n}: {}", e.message)).collect();
        let (_, first) = failed.swap_remove(0);
        if all.len() == 1 {
            return Err(first);
        }
        Err(HttpError {
            message: format!("Không tài khoản Kiro nào dùng được. {}", all.join(" ")),
            ..first
        })
    }
    /// Tries once more only when Kiro refused a login's token.
    async fn chat_as(&self, payload: &mut Value, account: &Account, link: &Link<'_>) -> Result<Response> {
        let mut rejected: Option<String> = None;
        loop {
            let token = self.token(account, rejected.as_deref(), link).await?;
            let arn = self.profile_arn(&token, link).await?;
            let region = arn_region(arn.as_deref()).unwrap_or(&link.settings.api_region);
            let url = self.url(&self.host_in(link.settings, region), "/generateAssistantResponse");
            if let Some(map) = payload.as_object_mut() {
                map.shift_remove("profileArn");
                map.extend(arn.map(|a| ("profileArn".to_owned(), json!(a))));
            }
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
            if matches!(status, 401 | 403) && account.kind != SignIn::ApiKey && rejected.is_none() {
                rejected = Some(token.access);
                continue;
            }
            return Err(refusal(response, account.kind, link.settings).await);
        }
    }

    /// Plan and credits of the account. Costs nothing, so it is also the sign-in test.
    pub async fn usage(&self, account: &Account, link: &Link<'_>) -> Result<Usage> {
        let mut token = self.token(account, None, link).await?;
        for attempt in 0.. {
            let arn = self.profile_arn(&token, link).await?;
            let region = arn_region(arn.as_deref()).unwrap_or(&link.settings.api_region);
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
            if matches!(response.status().as_u16(), 401 | 403) && account.kind != SignIn::ApiKey && attempt == 0 {
                token = self.token(account, Some(&token.access), link).await?;
                continue;
            }
            return Err(refusal(response, account.kind, link.settings).await);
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
    let mut status = response.status().as_u16();
    let body = response.text().await.unwrap_or_default();
    // The month's credits are used up, whatever status it comes with.
    if body.contains("MONTHLY_REQUEST_COUNT") {
        status = 402;
    }
    let reason = reason(&body);
    let detail = if reason.is_empty() {
        String::new()
    } else {
        format!(": {}", head(&reason, 400))
    };
    let (out, code, text) = match (status, sign_in) {
        (401 | 403, SignIn::ApiKey) => (
            502,
            "kiro_key_rejected".to_owned(),
            format!("Kiro không nhận API key (HTTP {status}{detail}). {}", sign_in.again()),
        ),
        (401 | 403, _) => (
            502,
            "kiro_login_expired".to_owned(),
            format!(
                "Kiro không nhận đăng nhập {} (HTTP {status}{detail}). {}",
                sign_in.label(),
                sign_in.again()
            ),
        ),
        (402, _) => (
            402,
            OUT_OF_CREDIT.to_owned(),
            format!("Tài khoản Kiro hết credit (HTTP {status}{detail})."),
        ),
        (530, _) => (
            502,
            "kiro_http_530".into(),
            format!(
                "Không có Kiro API ở region “{}”. Đổi region trong Cài đặt.",
                s.api_region
            ),
        ),
        (400 | 429, _) => (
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

    fn account(id: &str, kind: SignIn) -> Account {
        Account {
            id: id.into(),
            name: id.to_uppercase(),
            kind,
            off: false,
        }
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
            use axum::http::StatusCode as S;
            match get("authorization").as_str() {
                "Bearer old" => (S::FORBIDDEN, ""),
                "Bearer empty" => (S::PAYMENT_REQUIRED, r#"{"reason":"MONTHLY_REQUEST_COUNT"}"#),
                "Bearer busy" => (S::TOO_MANY_REQUESTS, ""),
                _ => (S::OK, ""),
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
        let places = Places {
            ide: file.clone(),
            cli: dir.path().join("none"),
        };
        let kiro = Kiro::with_base(secrets.clone(), places, Some(base));
        let (key, ide) = (account(MAIN, SignIn::ApiKey), account("ide", SignIn::Ide));
        let settings = Settings::default();
        let client = crate::routes::client(None, secrets.as_ref()).unwrap();
        let link = Link {
            client: &client,
            proxy: None,
            settings: &settings,
        };

        let chat = |a: &Account| {
            let (kiro, link, a) = (&kiro, &link, [a.clone()]);
            async move { kiro.chat(&mut json!({}), &a, link).await }
        };
        assert_eq!(chat(&key).await.unwrap_err().code, "credentials_missing");
        crate::accounts::save_key(&key, " ksk_1 ", secrets.as_ref()).unwrap();
        chat(&key).await.unwrap();
        assert_eq!(
            calls.lock().unwrap().drain(..).collect::<Vec<_>>(),
            ["chat Bearer ksk_1 API_KEY null"]
        );

        // Three requests whose token is refused at the same time share one refresh.
        let (a, b, c) = tokio::join!(chat(&ide), chat(&ide), chat(&ide));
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
        assert_eq!(kiro.token(&ide, None, &link).await.unwrap().access, "ide-new");
    }

    #[tokio::test]
    async fn the_next_account_answers_when_one_is_out_of_credit_but_not_on_a_rate_limit() {
        let dir = tempfile::tempdir().unwrap();
        let (base, calls) = fake().await;
        let secrets: Arc<dyn Secrets> = Arc::new(FileStore::new(dir.path()));
        let places = Places {
            ide: dir.path().join("none"),
            cli: dir.path().join("none"),
        };
        let kiro = Kiro::with_base(secrets.clone(), places, Some(base));
        let (settings, client) = (
            Settings::default(),
            crate::routes::client(None, secrets.as_ref()).unwrap(),
        );
        let link = Link {
            client: &client,
            proxy: None,
            settings: &settings,
        };
        let key = |id: &str| {
            let a = account(id, SignIn::ApiKey);
            crate::accounts::save_key(&a, id, secrets.as_ref()).unwrap();
            a
        };
        let mut list = vec![account("cli", SignIn::Cli), key("empty"), key("good")];
        let seen = || {
            let sent: Vec<String> = calls.lock().unwrap().drain(..).collect();
            sent.iter()
                .map(|c| c.split(' ').nth(2).unwrap().to_owned())
                .collect::<Vec<_>>()
        };

        let (_, name) = kiro.chat(&mut json!({}), &list, &link).await.unwrap();
        assert_eq!((name.as_str(), seen()), ("GOOD", vec!["empty".into(), "good".into()]));
        let status = kiro.status(&list[1]);
        assert!(status.resting_until > Some(now_ms()) && status.rest_reason.unwrap().contains("hết credit"));
        // For a while the empty one is not asked again.
        kiro.chat(&mut json!({}), &list, &link).await.unwrap();
        assert_eq!(seen(), ["good"]);
        // Unless nothing else is left.
        list[2].off = true;
        let e = kiro.chat(&mut json!({}), &list, &link).await.unwrap_err();
        assert!(e.message.contains("EMPTY: ") && e.message.contains("CLI: "), "{e}");
        assert_eq!(seen(), ["empty"]);
        list[1].off = true;
        list[0].off = true;
        assert_eq!(
            kiro.chat(&mut json!({}), &list, &link).await.unwrap_err().code,
            "credentials_missing"
        );

        // Too fast is not a reason to change accounts.
        let busy = [key("busy"), key("good")];
        assert_eq!(kiro.chat(&mut json!({}), &busy, &link).await.unwrap_err().status, 429);
        assert_eq!(seen(), ["busy"]);
    }

    /// A database as Kiro CLI writes it.
    fn cli_db(path: &Path, rows: &[(&str, &str, Value)]) {
        let db = rusqlite::Connection::open(path).unwrap();
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS auth_kv (key TEXT PRIMARY KEY, value TEXT); CREATE TABLE IF NOT EXISTS state (key TEXT PRIMARY KEY, value BLOB);",
        )
        .unwrap();
        for (table, key, value) in rows {
            db.execute(
                &format!("INSERT OR REPLACE INTO {table} VALUES(?,?)"),
                [*key, &value.to_string()],
            )
            .unwrap();
        }
    }

    #[test]
    fn a_company_login_of_kiro_cli_chats_in_the_region_of_its_profile() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data.sqlite3");
        let read = || read_cli_token(&path);
        assert_eq!(read().unwrap_err().code, "credentials_missing");
        cli_db(&path, &[]);
        assert_eq!(read().unwrap_err().code, "credentials_missing", "logged out");
        cli_db(
            &path,
            &[
                (
                    "auth_kv",
                    "kirocli:odic:token",
                    json!({ "access_token": "a", "refresh_token": "r", "expires_at": "2099-01-01T00:00:00.123456789Z", "region": "ap-southeast-1" }),
                ),
                (
                    "auth_kv",
                    "kirocli:odic:device-registration",
                    json!({ "client_id": "c", "client_secret": "s", "region": "ap-southeast-1" }),
                ),
                (
                    "state",
                    "api.codewhisperer.profile",
                    json!({ "arn": "arn:aws:codewhisperer:eu-central-1:1:profile/X", "profile_name": "x" }),
                ),
            ],
        );
        let t = read().unwrap();
        assert_eq!(
            (t.region.as_deref(), t.client_id.as_deref(), t.client_secret.as_deref()),
            (Some("ap-southeast-1"), Some("c"), Some("s"))
        );
        assert_eq!(arn_region(t.profile_arn.as_deref()), Some("eu-central-1"));
        assert!(t.usable(None));
        // A Google or GitHub login is found first and needs no registration.
        cli_db(
            &path,
            &[(
                "auth_kv",
                "kirocli:social:token",
                json!({ "access_token": "b", "refresh_token": "r2", "profile_arn": "arn:p" }),
            )],
        );
        let t = read().unwrap();
        assert_eq!((t.access_token.as_deref(), t.client_id), (Some("b"), None));
    }

    #[tokio::test]
    async fn an_expired_kiro_cli_login_is_renewed_without_writing_to_its_database() {
        let dir = tempfile::tempdir().unwrap();
        let (base, calls) = fake().await;
        let path = dir.path().join("data.sqlite3");
        cli_db(
            &path,
            &[(
                "auth_kv",
                "kirocli:social:token",
                json!({ "access_token": "old", "refresh_token": "r1", "expires_at": "2020-01-01T00:00:00Z", "profile_arn": "arn:p" }),
            )],
        );
        let before = std::fs::read(&path).unwrap();
        let secrets: Arc<dyn Secrets> = Arc::new(FileStore::new(dir.path()));
        let places = Places {
            ide: dir.path().join("none"),
            cli: path.clone(),
        };
        let kiro = Kiro::with_base(secrets.clone(), places, Some(base));
        let (settings, client) = (
            Settings::default(),
            crate::routes::client(None, secrets.as_ref()).unwrap(),
        );
        let link = Link {
            client: &client,
            proxy: None,
            settings: &settings,
        };
        let list = [account("cli", SignIn::Cli)];
        for _ in 0..2 {
            kiro.chat(&mut json!({}), &list, &link).await.unwrap();
        }
        let sent = calls.lock().unwrap().clone();
        assert_eq!(
            sent,
            ["refresh r1", "chat Bearer new  \"arn:p\"", "chat Bearer new  \"arn:p\""]
        );
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }
}
