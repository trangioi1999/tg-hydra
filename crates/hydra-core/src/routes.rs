//! How requests leave this machine: straight to Kiro, through a proxy, or through a gateway.
//! Passwords and tokens stay in the keychain; only whether one is saved is kept here.
use crate::error::{HttpError, Result, err};
use crate::protocol::{get_str, to_json};
use crate::secrets::Secrets;
use regex::Regex;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::sync::LazyLock;
use std::time::Duration;

/// Id that stands for the proxy set in the operating system.
pub const SYSTEM: &str = "system";
/// Never sent through a proxy, whatever the user lists.
const LOCAL: [&str; 3] = ["localhost", "127.0.0.1", "::1"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    #[default]
    Local,
    Proxy,
    Gateway,
}
impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Mode::Local => "local",
            Mode::Proxy => "proxy",
            Mode::Gateway => "gateway",
        }
    }
}

/// The last connection check of an entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tested {
    pub ok: bool,
    pub ms: u64,
    pub message: String,
    pub at: i64,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ProxyEntry {
    pub id: String,
    pub name: String,
    pub url: String,
    pub username: String,
    pub no_proxy: String,
    pub has_password: bool,
    pub tested: Option<Tested>,
}

/// Model names a gateway wants instead of the ones Claude Code sends. Empty = unchanged.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ModelMap {
    pub default: String,
    pub opus: String,
    pub sonnet: String,
    pub haiku: String,
}
impl ModelMap {
    pub fn apply(&self, model: &str) -> Option<&str> {
        let tier = [("opus", &self.opus), ("sonnet", &self.sonnet), ("haiku", &self.haiku)]
            .into_iter()
            .find(|(name, to)| model.contains(name) && !to.is_empty())
            .map(|(_, to)| to.as_str());
        tier.or(Some(self.default.as_str()))
            .filter(|to| !to.is_empty() && *to != model && !is_alias(to))
    }
}
/// Claude Code's own short names. It turns them into a model itself; a gateway knows none.
fn is_alias(model: &str) -> bool {
    ["default", "best", "opusplan", "opus", "sonnet", "haiku", "fable"].contains(&model)
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GatewayEntry {
    pub id: String,
    pub name: String,
    pub url: String,
    /// Send the token as `x-api-key` instead of `Authorization: Bearer`.
    pub api_key_header: bool,
    pub has_token: bool,
    /// Pass on the claude.ai login that Claude Code sends, instead of a token kept here.
    pub claude_login: bool,
    /// Names of the headers sent along; their values are in the keychain.
    pub headers: Vec<String>,
    /// Proxy used to reach the gateway: "", "system" or a proxy id.
    pub proxy: String,
    pub map: ModelMap,
    pub models: Vec<String>,
    pub tested: Option<Tested>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Connections {
    pub mode: Mode,
    /// "system" or a proxy id.
    pub proxy: String,
    pub gateway: String,
    pub proxies: Vec<ProxyEntry>,
    pub gateways: Vec<GatewayEntry>,
}

/// Where one request goes, fixed when it starts.
#[derive(Debug, Clone, Default)]
pub struct Route {
    pub mode: Mode,
    pub name: String,
    pub proxy: Option<ProxyEntry>,
    pub gateway: Option<GatewayEntry>,
}

pub fn proxy_secret(id: &str) -> String {
    format!("proxy/{id}")
}
pub fn gateway_secret(id: &str) -> String {
    format!("gateway/{id}")
}
pub fn headers_secret(id: &str) -> String {
    format!("gateway-headers/{id}")
}

/// Headers as `ANTHROPIC_CUSTOM_HEADERS` has them: `Name: value`, one per line.
pub fn parse_headers(text: &str) -> Result<HeaderMap> {
    // These belong to the request itself.
    const OWN: [&str; 8] = [
        "host",
        "connection",
        "content-length",
        "content-type",
        "transfer-encoding",
        "accept-encoding",
        crate::chat::HOP,
        crate::claude::KEY_HEADER,
    ];
    let bad = |m: String| err(400, "invalid_gateway", m);
    let mut out = HeaderMap::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        // The line is not repeated: it may be a secret.
        let (name, value) = line
            .split_once(':')
            .ok_or_else(|| bad("Write each extra header as Name: value, one per line.".into()))?;
        let name = HeaderName::try_from(name.trim())
            .map_err(|_| bad("The name of an extra header has characters that are not allowed.".into()))?;
        if OWN.contains(&name.as_str()) {
            return Err(bad(format!("The header {name} is set by tg-hydra. Remove it.")));
        }
        let mut value = HeaderValue::try_from(value.trim()).map_err(|_| {
            bad(format!(
                "The value of the header {name} has characters that are not allowed."
            ))
        })?;
        value.set_sensitive(true);
        out.insert(name, value);
    }
    Ok(out)
}

impl Connections {
    fn proxy_entry(&self, id: &str) -> Result<ProxyEntry> {
        if id == SYSTEM {
            return system_proxy()
                .ok_or_else(|| err(502, "proxy_missing", "No system proxy is set. Add one in Connect."));
        }
        let found = self.proxies.iter().find(|p| p.id == id);
        found
            .cloned()
            .ok_or_else(|| err(502, "proxy_missing", "No proxy selected. Choose one in Connect."))
    }
    /// Whether Claude Code must keep its own login, because the gateway in use wants it.
    pub fn claude_login(&self) -> bool {
        self.mode == Mode::Gateway && self.gateways.iter().any(|g| g.id == self.gateway && g.claude_login)
    }
    pub fn route(&self) -> Result<Route> {
        self.route_for(self.mode)
    }
    pub fn route_for(&self, mode: Mode) -> Result<Route> {
        let mut route = Route {
            mode,
            name: "Direct".into(),
            ..Default::default()
        };
        match mode {
            Mode::Local => {}
            Mode::Proxy => {
                let p = self.proxy_entry(&self.proxy)?;
                route.name = p.name.clone();
                route.proxy = Some(p);
            }
            Mode::Gateway => {
                let g = self.gateways.iter().find(|g| g.id == self.gateway);
                let g = g.ok_or_else(|| err(502, "gateway_missing", "No gateway selected. Choose one in Connect."))?;
                route.name = g.name.clone();
                if !g.proxy.is_empty() {
                    route.proxy = Some(self.proxy_entry(&g.proxy)?);
                }
                route.gateway = Some(g.clone());
            }
        }
        Ok(route)
    }

    /// Adds or changes a proxy. `password`: `Some("")` removes the saved one, `None` keeps it.
    pub fn save_proxy(&mut self, mut e: ProxyEntry, password: Option<String>, secrets: &dyn Secrets) -> Result<String> {
        let (url, user, pass) = split_credentials(&e.url)?;
        e.url = url;
        if !user.is_empty() {
            e.username = user;
        }
        let password = password.or(pass);
        check_proxy_url(&e.url)?;
        e.username = e.username.trim().to_owned();
        if e.name.trim().is_empty() {
            e.name = host_of(&e.url);
        }
        let old = self.proxies.iter().position(|p| p.id == e.id);
        let previous = old.map(|i| self.proxies[i].clone());
        if previous.is_none() {
            e.id = new_id();
        }
        // A saved password never follows an address change to another machine.
        let moved = previous.as_ref().is_some_and(|p| !same_origin(&p.url, &e.url));
        e.has_password = store(
            &proxy_secret(&e.id),
            password.as_deref(),
            moved,
            previous.as_ref().is_some_and(|p| p.has_password),
            secrets,
        )?;
        e.tested = previous
            .filter(|p| p.url == e.url && p.username == e.username && password.is_none())
            .and_then(|p| p.tested);
        let id = e.id.clone();
        match old {
            Some(i) => self.proxies[i] = e,
            None => self.proxies.push(e),
        }
        Ok(id)
    }
    /// Adds or changes a gateway. `token` and `headers` (see [`parse_headers`]): `Some("")`
    /// removes the saved ones, `None` keeps them.
    pub fn save_gateway(
        &mut self,
        mut e: GatewayEntry,
        mut token: Option<String>,
        headers: Option<String>,
        own_port: u16,
        secrets: &dyn Secrets,
    ) -> Result<String> {
        e.url = e.url.trim().trim_end_matches('/').to_owned();
        // Gateways are given both as "https://host" and "https://host/v1".
        e.url = e.url.strip_suffix("/v1").unwrap_or(&e.url).to_owned();
        let bad = |m: &str| err(400, "invalid_gateway", m);
        let url =
            reqwest::Url::parse(&e.url).map_err(|_| bad("The gateway URL must start with https:// or http://."))?;
        if !["http", "https"].contains(&url.scheme()) || url.host_str().is_none() {
            return Err(bad("The gateway URL must start with https:// or http://."));
        }
        if !url.username().is_empty() || url.password().is_some() || url.query().is_some() {
            return Err(bad(
                "The gateway URL can't contain a login or parameters. Enter the token separately.",
            ));
        }
        if url.fragment().is_some() || e.url.contains('\\') {
            return Err(bad("The gateway URL can't contain # or \\."));
        }
        if is_loopback(url.host_str().unwrap_or_default()) && url.port_or_known_default() == Some(own_port) {
            return Err(bad("This is tg-hydra's own address. Choose another gateway."));
        }
        if e.claude_login {
            if url.scheme() != "https" && !is_loopback(url.host_str().unwrap_or_default()) {
                return Err(bad(
                    "Your Claude login is only sent over https://. Change the gateway URL.",
                ));
            }
            // One or the other: both would go in the same header.
            (token, e.api_key_header) = (Some(String::new()), false);
        }
        if !e.proxy.is_empty() && e.proxy != SYSTEM && !self.proxies.iter().any(|p| p.id == e.proxy) {
            return Err(bad("The proxy chosen for this gateway was not found."));
        }
        if e.name.trim().is_empty() {
            e.name = host_of(&e.url);
        }
        let names = |h: HeaderMap| h.keys().map(|k| k.as_str().to_owned()).collect::<Vec<_>>();
        let new_headers = headers.as_deref().map(parse_headers).transpose()?.map(names);
        let old = self.gateways.iter().position(|g| g.id == e.id);
        let previous = old.map(|i| self.gateways[i].clone());
        if previous.is_none() {
            e.id = new_id();
        }
        let moved = previous.as_ref().is_some_and(|p| !same_origin(&p.url, &e.url));
        e.has_token = store(
            &gateway_secret(&e.id),
            token.as_deref(),
            moved,
            previous.as_ref().is_some_and(|p| p.has_token),
            secrets,
        )?;
        let saved = previous.as_ref().map(|p| p.headers.clone()).unwrap_or_default();
        let kept = store(
            &headers_secret(&e.id),
            headers.as_deref(),
            moved,
            !saved.is_empty(),
            secrets,
        )?;
        e.headers = new_headers.unwrap_or(saved);
        if !kept {
            e.headers.clear();
        }
        let same = (token.is_none() || e.claude_login) && headers.is_none();
        let same = |p: &GatewayEntry| same && p.url == e.url && p.proxy == e.proxy && p.claude_login == e.claude_login;
        if let Some(p) = previous.filter(same) {
            (e.tested, e.models) = (p.tested, p.models);
        }
        let id = e.id.clone();
        match old {
            Some(i) => self.gateways[i] = e,
            None => self.gateways.push(e),
        }
        Ok(id)
    }
    /// The entry in use cannot be removed: requests would silently change their way out.
    pub fn delete_proxy(&mut self, id: &str, secrets: &dyn Secrets) -> Result<()> {
        let used = (self.mode == Mode::Proxy && self.proxy == id) || self.gateways.iter().any(|g| g.proxy == id);
        if used {
            return Err(err(
                409,
                "in_use",
                "This proxy is in use. Switch mode before deleting it.",
            ));
        }
        self.proxies.retain(|p| p.id != id);
        secrets.delete(&proxy_secret(id))
    }
    pub fn delete_gateway(&mut self, id: &str, secrets: &dyn Secrets) -> Result<()> {
        if self.mode == Mode::Gateway && self.gateway == id {
            return Err(err(
                409,
                "in_use",
                "This gateway is in use. Switch mode before deleting it.",
            ));
        }
        self.gateways.retain(|g| g.id != id);
        secrets.delete(&headers_secret(id))?;
        secrets.delete(&gateway_secret(id))
    }
}

fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}
/// Applies a password change; returns whether one is saved afterwards.
fn store(name: &str, value: Option<&str>, moved: bool, had: bool, secrets: &dyn Secrets) -> Result<bool> {
    match value.map(str::trim) {
        Some(v) if !v.is_empty() => secrets.set(name, v).map(|()| true),
        None if had && !moved => Ok(true),
        _ => {
            if had {
                secrets.delete(name)?;
            }
            Ok(false)
        }
    }
}

pub fn is_loopback(host: &str) -> bool {
    let host = host.trim_matches(['[', ']']);
    host == "localhost" || host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// Whether both addresses lead to the same port of the same machine in the same way, as the
/// HTTP client reads them. A secret for one must not go to the other when they do not.
fn same_origin(a: &str, b: &str) -> bool {
    let origin = |url: &str| {
        let u = reqwest::Url::parse(url).ok()?;
        let host = u.host_str()?.to_ascii_lowercase();
        Some((u.scheme().to_owned(), host, u.port_or_known_default()))
    };
    origin(a).is_some_and(|a| origin(b) == Some(a))
}

/// For display only: "proxy.corp.local:3128" from "http://user@proxy.corp.local:3128/x".
pub fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let rest = rest.split(['/', '?']).next().unwrap_or(rest);
    rest.rsplit_once('@').map_or(rest, |(_, r)| r).to_ascii_lowercase()
}

fn check_proxy_url(url: &str) -> Result<()> {
    let bad = || {
        err(
            400,
            "invalid_proxy",
            "The proxy URL must start with http://, https://, socks5:// or socks5h://, e.g. http://127.0.0.1:7890.",
        )
    };
    let (scheme, rest) = url.split_once("://").ok_or_else(bad)?;
    let known = ["http", "https", "socks5", "socks5h"].contains(&scheme);
    if !known
        || rest.is_empty()
        || rest.contains(|c: char| c.is_whitespace() || c == '#' || c == '\\')
        || reqwest::Url::parse(url).is_err()
    {
        return Err(bad());
    }
    Ok(())
}

/// Splits `scheme://user:pass@host` so the password never reaches the database.
fn split_credentials(url: &str) -> Result<(String, String, Option<String>)> {
    let url = url.trim();
    let Some((scheme, rest)) = url.split_once("://") else {
        return Ok((url.to_owned(), String::new(), None));
    };
    let scheme = scheme.to_ascii_lowercase();
    let Some((auth, host)) = rest.rsplit_once('@') else {
        return Ok((format!("{scheme}://{rest}"), String::new(), None));
    };
    let decode = |s: &str| {
        percent_encoding::percent_decode_str(s)
            .decode_utf8()
            .map(|c| c.into_owned())
            .map_err(|_| err(400, "invalid_proxy", "Invalid login in the proxy URL."))
    };
    let (user, pass) = auth.split_once(':').map_or((auth, None), |(u, p)| (u, Some(p)));
    Ok((
        format!("{scheme}://{host}"),
        decode(user)?,
        pass.map(decode).transpose()?,
    ))
}

fn with_credentials(url: &str, username: &str, password: Option<&str>) -> String {
    let encode = |s: &str| percent_encoding::utf8_percent_encode(s, percent_encoding::NON_ALPHANUMERIC).to_string();
    let Some((scheme, rest)) = url.split_once("://").filter(|_| !username.is_empty()) else {
        return url.to_owned();
    };
    let password = password.map(|p| format!(":{}", encode(p))).unwrap_or_default();
    format!("{scheme}://{}{password}@{rest}", encode(username))
}

fn no_proxy_list(list: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    for host in list
        .split([',', ';'])
        .map(str::trim)
        .filter(|h| !h.is_empty())
        .chain(LOCAL)
    {
        if !out.contains(&host) {
            out.push(host);
        }
    }
    out.join(",")
}

/// Loads optional corporate root CA certificates from `TG_HYDRA_CA_CERT` (or `SSL_CERT_FILE` /
/// `NODE_EXTRA_CA_CERTS`) on top of the operating system's native root store.
fn extra_ca_certs() -> Vec<reqwest::Certificate> {
    let path = ["TG_HYDRA_CA_CERT", "SSL_CERT_FILE", "NODE_EXTRA_CA_CERTS"]
        .into_iter()
        .find_map(|k| std::env::var_os(k).filter(|v| !v.is_empty()));
    let Some(path) = path else { return Vec::new() };
    let Ok(bytes) = std::fs::read(&path) else {
        tracing::warn!("extra CA file could not be read: {:?}", path);
        return Vec::new();
    };
    match reqwest::Certificate::from_pem_bundle(&bytes) {
        Ok(certs) => certs,
        Err(e) => {
            tracing::warn!("extra CA PEM bundle invalid ({:?}): {e}", path);
            Vec::new()
        }
    }
}

/// An HTTP client for this route. Without a proxy the system one is switched off too, so
/// "Local" is really direct.
pub fn client(proxy: Option<&ProxyEntry>, secrets: &dyn Secrets) -> Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none());
    for cert in extra_ca_certs() {
        builder = builder.add_root_certificate(cert);
    }
    if let Some(p) = proxy {
        let password = if p.has_password {
            secrets.get(&proxy_secret(&p.id))?
        } else {
            None
        };
        let url = with_credentials(&p.url, &p.username, password.as_deref());
        // The error is not shown: it can contain the address with its password.
        let proxy = reqwest::Proxy::all(url).map_err(|_| err(400, "invalid_proxy", "Invalid proxy URL."))?;
        let skip = reqwest::NoProxy::from_string(&no_proxy_list(&p.no_proxy));
        builder = builder.proxy(proxy.no_proxy(skip));
    }
    builder.build().map_err(crate::error::internal)
}

/// Removes `user:password@` from any address in a message.
pub fn scrub(text: &str) -> String {
    static AUTH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"://[^/@\s]+@").unwrap());
    AUTH.replace_all(text, "://").into_owned()
}

fn chain(e: &reqwest::Error) -> String {
    let mut text = e.to_string();
    let mut source = std::error::Error::source(e);
    while let Some(s) = source {
        text += &format!(": {s}");
        source = s.source();
    }
    scrub(&text)
}

/// A network failure in words the user can act on: which hop failed, and why.
/// `target` is "kiro" or "gateway".
pub fn explain(e: &reqwest::Error, target: &str, proxy: Option<&ProxyEntry>) -> HttpError {
    let detail = chain(e);
    tracing::warn!("{target}: {detail}");
    let low = detail.to_lowercase();
    let there = if target == "gateway" { "Gateway" } else { "Kiro" };
    let fail = |status, code: String, message: String| err(status, &code, message);
    if let Some(p) = proxy.filter(|_| e.is_connect() || low.contains("tunnel") || low.contains("socks")) {
        let name = &p.name;
        if low.contains("authorization required") || low.contains("auth") && low.contains("socks") {
            return proxy_auth(name);
        }
        if low.contains("unsuccessful") || low.contains("socks error: command") || low.contains("unexpected end") {
            return fail(
                502,
                "proxy_refused".into(),
                format!("Proxy “{name}” couldn't reach {there}."),
            );
        }
        if low.contains("certificate") {
            return certificate(target, there);
        }
        let why = if e.is_timeout() {
            "is not responding"
        } else {
            "is unreachable"
        };
        return fail(
            502,
            "proxy_unreachable".into(),
            format!("Proxy “{name}” {why}. Check its address, port and that it's running."),
        );
    }
    if low.contains("certificate") {
        return certificate(target, there);
    }
    if e.is_connect() {
        let why = if low.contains("dns") {
            "DNS lookup failed"
        } else {
            "Connection failed"
        };
        return fail(
            502,
            format!("{target}_unreachable"),
            format!("{why}: {there}. Check your network, or switch mode."),
        );
    }
    if e.is_timeout() {
        return fail(504, "timeout".into(), format!("{there} took too long to respond."));
    }
    fail(
        502,
        format!("{target}_connection_lost"),
        format!("Lost the connection to {there}."),
    )
}
fn certificate(target: &str, there: &str) -> HttpError {
    err(
        502,
        &format!("{target}_certificate"),
        format!(
            "The certificate for {there} is not trusted. If your company uses its own, install it in the operating system."
        ),
    )
}
pub fn proxy_auth(name: &str) -> HttpError {
    err(
        502,
        "proxy_auth",
        format!("Proxy “{name}” requires a login (407). Check its username and password."),
    )
}

fn found(url: String, no_proxy: String) -> Option<ProxyEntry> {
    let url = if url.contains("://") {
        url
    } else {
        format!("http://{url}")
    };
    let (url, username, password) = split_credentials(&url).ok()?;
    check_proxy_url(&url).ok()?;
    // Credentials in a system variable are used as written, so they stay in the address.
    let url = with_credentials(&url, &username, password.as_deref());
    Some(ProxyEntry {
        id: SYSTEM.into(),
        name: "System proxy".into(),
        url,
        no_proxy,
        ..Default::default()
    })
}

/// The proxy the usual variables name, HTTPS first.
fn env_proxy(get: impl Fn(&str) -> Option<String>) -> Option<ProxyEntry> {
    let first = |keys: &[&str]| keys.iter().filter_map(|k| get(k)).find(|v| !v.trim().is_empty());
    let url = first(&[
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
        "HTTP_PROXY",
        "http_proxy",
    ])?;
    found(
        url.trim().to_owned(),
        first(&["NO_PROXY", "no_proxy"]).unwrap_or_default(),
    )
}

/// macOS `scutil --proxy`.
fn parse_scutil(text: &str) -> Option<ProxyEntry> {
    let mut fields = std::collections::HashMap::new();
    let mut skip = Vec::new();
    let mut in_list = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with("ExceptionsList") {
            in_list = true;
        } else if in_list && line.starts_with('}') {
            in_list = false;
        } else if let Some((k, v)) = line.split_once(" : ") {
            if in_list {
                skip.push(v.trim().trim_start_matches('*'));
            } else {
                fields.insert(k.trim(), v.trim());
            }
        }
    }
    let pick = |name: &str, scheme: &str| {
        (fields.get(format!("{name}Enable").as_str()) == Some(&"1")).then_some(())?;
        let host = fields.get(format!("{name}Proxy").as_str())?;
        let port = fields.get(format!("{name}Port").as_str()).map(|p| format!(":{p}"));
        Some(format!("{scheme}://{host}{}", port.unwrap_or_default()))
    };
    let url = pick("HTTPS", "http")
        .or_else(|| pick("SOCKS", "socks5h"))
        .or_else(|| pick("HTTP", "http"))?;
    found(url, skip.join(","))
}

/// Windows `reg query "HKCU\...\Internet Settings"`: "host:port", or one entry per scheme.
fn parse_registry(text: &str) -> Option<ProxyEntry> {
    let field = |name: &str| {
        text.lines().find_map(|l| {
            let mut parts = l.split_whitespace();
            (parts.next()? == name).then_some(())?;
            parts.next()?;
            Some(parts.collect::<Vec<_>>().join(" "))
        })
    };
    if field("ProxyEnable")? != "0x1" {
        return None;
    }
    let server = field("ProxyServer")?;
    let by_scheme = |scheme: &str| {
        server
            .split(';')
            .find_map(|s| s.trim().strip_prefix(scheme)?.strip_prefix('=').map(str::to_owned))
    };
    let url = if server.contains('=') {
        by_scheme("https")
            .or_else(|| by_scheme("socks").map(|s| format!("socks5h://{s}")))
            .or_else(|| by_scheme("http"))?
    } else {
        server
    };
    let skip = field("ProxyOverride").unwrap_or_default();
    found(url, skip.replace("<local>", "").replace('*', ""))
}

/// The proxy set in the operating system: its own settings on macOS and Windows, then the
/// usual variables. Automatic configuration scripts (PAC) are not read.
pub fn system_proxy() -> Option<ProxyEntry> {
    let run = |program: &str, args: &[&str]| {
        let mut command = std::process::Command::new(program);
        command.args(args).stdin(std::process::Stdio::null());
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000);
        let out = command.output().ok()?;
        Some(String::from_utf8_lossy(&out.stdout).into_owned())
    };
    let os = if cfg!(target_os = "macos") {
        run("scutil", &["--proxy"]).and_then(|t| parse_scutil(&t))
    } else if cfg!(windows) {
        let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings";
        run("reg", &["query", key]).and_then(|t| parse_registry(&t))
    } else {
        None
    };
    os.or_else(|| env_proxy(|k| std::env::var(k).ok()))
}

/// A gateway from a pasted Claude Code `env` block (or a whole settings.json).
#[derive(Debug)]
pub struct Pasted {
    pub entry: GatewayEntry,
    pub token: Option<String>,
    pub headers: Option<String>,
    /// What was in the block and is of no use to a gateway, in words for the user.
    pub unused: Vec<String>,
}
pub fn gateway_from_env(text: &str) -> Result<Pasted> {
    const URL: &str = "ANTHROPIC_BASE_URL";
    const BEARER: &str = "ANTHROPIC_AUTH_TOKEN";
    const API_KEY: &str = "ANTHROPIC_API_KEY";
    const HEADERS: &str = "ANTHROPIC_CUSTOM_HEADERS";
    const MODELS: [&str; 4] = [
        "ANTHROPIC_MODEL",
        "ANTHROPIC_DEFAULT_OPUS_MODEL",
        "ANTHROPIC_DEFAULT_SONNET_MODEL",
        "ANTHROPIC_DEFAULT_HAIKU_MODEL",
    ];
    let bad = |m: &str| err(400, "invalid_gateway", m);
    // The block is often copied as it stands in the file: `"env": {…},` without the braces.
    let text = text.trim();
    let v: Value = serde_json::from_str(text)
        .or_else(|_| serde_json::from_str(&format!("{{{}}}", text.trim_end_matches(','))))
        .map_err(|_| bad("The pasted text is not JSON."))?;
    let env = v.get("env").unwrap_or(&v);
    let get = |k: &str| get_str(env, k).map(str::trim).unwrap_or_default().to_owned();
    let url = get(URL);
    if url.is_empty() {
        return Err(bad("ANTHROPIC_BASE_URL not found in the JSON."));
    }
    let known = |k: &str| [URL, BEARER, API_KEY, HEADERS].contains(&k) || MODELS.contains(&k);
    let keys = env.as_object().into_iter().flat_map(Map::keys);
    let mut unused: Vec<String> = keys.filter(|k| !known(k)).cloned().collect();
    let [default, opus, sonnet, haiku] = MODELS.map(|k| {
        let value = get(k);
        // Claude Code takes this mark off before it sends the name.
        let model = value.strip_suffix("[1m]").unwrap_or(&value);
        if is_alias(model) {
            unused.push(format!("{k} ({value})"));
            return String::new();
        }
        model.to_owned()
    });
    let (bearer, api_key) = (get(BEARER), get(API_KEY));
    let filled = |s: String| Some(s).filter(|s| !s.is_empty());
    let headers = filled(get(HEADERS));
    Ok(Pasted {
        entry: GatewayEntry {
            url,
            api_key_header: bearer.is_empty() && !api_key.is_empty(),
            // With no token in the block, Claude Code uses its own login.
            claude_login: bearer.is_empty() && api_key.is_empty() && headers.is_some(),
            map: ModelMap {
                default,
                opus,
                sonnet,
                haiku,
            },
            ..Default::default()
        },
        token: filled(if bearer.is_empty() { api_key } else { bearer }),
        headers,
        unused,
    })
}

impl Connections {
    pub fn stored(json: Option<String>) -> Connections {
        json.and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default()
    }
    pub fn to_json(&self) -> String {
        to_json(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::FileStore;

    fn proxy(url: &str) -> ProxyEntry {
        ProxyEntry {
            url: url.into(),
            ..Default::default()
        }
    }
    fn gateway(url: &str) -> GatewayEntry {
        GatewayEntry {
            url: url.into(),
            ..Default::default()
        }
    }

    #[test]
    fn a_password_in_the_address_goes_to_the_keychain() {
        let dir = tempfile::tempdir().unwrap();
        let s = FileStore::new(dir.path());
        let mut c = Connections::default();
        let id = c.save_proxy(proxy("HTTP://an:p%40ss@Proxy.vn:3128"), None, &s).unwrap();
        assert!(!c.to_json().contains("p@") && !c.to_json().contains("%40"));
        assert_eq!(
            (c.proxies[0].url.as_str(), c.proxies[0].username.as_str()),
            ("http://Proxy.vn:3128", "an")
        );
        assert_eq!(s.get(&proxy_secret(&id)).unwrap().as_deref(), Some("p@ss"));
        // Editing the name keeps the password; another host does not get it.
        let mut e = c.proxies[0].clone();
        e.name = "Công ty".into();
        c.save_proxy(e.clone(), None, &s).unwrap();
        assert!(c.proxies[0].has_password);
        e.url = "http://evil.example:3128".into();
        c.save_proxy(e, None, &s).unwrap();
        assert!(!c.proxies[0].has_password);
        assert_eq!(s.get(&proxy_secret(&id)).unwrap(), None);
    }

    #[test]
    fn gateway_addresses_are_checked() {
        let dir = tempfile::tempdir().unwrap();
        let s = FileStore::new(dir.path());
        let mut c = Connections::default();
        for bad in [
            "gw.example",
            "ftp://x",
            "https://u:p@x",
            "http://127.0.0.1:8787",
            "http://localhost:8787/v1",
            "https://evil.example#@gw.example",
            r"https://evil.example\@gw.example",
        ] {
            assert!(c.save_gateway(gateway(bad), None, None, 8787, &s).is_err(), "{bad}");
        }
        c.save_gateway(gateway("https://gw.example/v1/"), Some("tok".into()), None, 8787, &s)
            .unwrap();
        assert_eq!(c.gateways[0].url, "https://gw.example");
        assert!(c.gateways[0].has_token);
        c.mode = Mode::Gateway;
        c.gateway = c.gateways[0].id.clone();
        let id = c.gateway.clone();
        assert_eq!(c.delete_gateway(&id, &s).unwrap_err().code, "in_use");
    }

    #[test]
    fn a_saved_token_stays_with_its_address() {
        let same = [
            ("https://gw.example", "https://GW.example:443/api"),
            ("socks5://P.vn:1080", "socks5://p.vn:1080"),
        ];
        let other = [
            ("https://gw.example", "http://gw.example"),
            ("https://gw.example", "https://gw.example:8443"),
            ("https://gw.example", "https://evil.example#@gw.example"),
            ("https://gw.example", r"https://evil.example\@gw.example"),
            ("nonsense", "nonsense"),
        ];
        assert!(same.iter().all(|(a, b)| same_origin(a, b)));
        assert!(!other.iter().any(|(a, b)| same_origin(a, b)));

        let dir = tempfile::tempdir().unwrap();
        let s = FileStore::new(dir.path());
        let mut c = Connections::default();
        let id = c
            .save_gateway(gateway("https://gw.example"), Some("tok".into()), None, 8787, &s)
            .unwrap();
        let mut e = c.gateways[0].clone();
        e.url = "https://gw.example/api".into();
        c.save_gateway(e.clone(), None, None, 8787, &s).unwrap();
        assert!(c.gateways[0].has_token);
        e.url = "http://gw.example/api".into();
        c.save_gateway(e, None, None, 8787, &s).unwrap();
        assert!(!c.gateways[0].has_token, "not sent without encryption");
        assert_eq!(s.get(&gateway_secret(&id)).unwrap(), None);
    }

    #[test]
    fn pasted_env() {
        let p = gateway_from_env(
            r#"{"env":{"ANTHROPIC_BASE_URL":"https://gw","ANTHROPIC_API_KEY":" k ","ANTHROPIC_DEFAULT_HAIKU_MODEL":"small"}}"#,
        )
        .unwrap();
        assert_eq!((p.entry.api_key_header, p.token.as_deref()), (true, Some("k")));
        assert_eq!(p.entry.map.apply("claude-haiku-4.5"), Some("small"));
        assert_eq!(p.entry.map.apply("claude-opus-4.5"), None);
        assert!(p.headers.is_none() && p.unused.is_empty());
        assert!(gateway_from_env("{}").is_err());
    }

    #[test]
    fn a_pasted_short_name_is_no_model_and_the_rest_is_named() {
        // As copied out of settings.json, with the comma behind it.
        let p = gateway_from_env(
            r#""env": {"ANTHROPIC_BASE_URL":"https://gw","ANTHROPIC_MODEL":"opusplan","ANTHROPIC_DEFAULT_OPUS_MODEL":"claude-opus-5-5[1m]",
            "ANTHROPIC_CUSTOM_HEADERS":"X-Proxy-Token: s3cret","CLAUDE_AUTOCOMPACT_PCT_OVERRIDE":"60"},"#,
        )
        .unwrap();
        assert_eq!(
            (p.entry.map.default.as_str(), p.entry.map.opus.as_str()),
            ("", "claude-opus-5-5")
        );
        assert_eq!(p.headers.as_deref(), Some("X-Proxy-Token: s3cret"));
        assert_eq!(
            p.unused,
            ["CLAUDE_AUTOCOMPACT_PCT_OVERRIDE", "ANTHROPIC_MODEL (opusplan)"]
        );
        // One that an earlier version saved.
        let map = ModelMap {
            default: "opusplan".into(),
            ..Default::default()
        };
        assert_eq!(map.apply("claude-fable-5"), None);
    }

    #[test]
    fn a_block_without_a_token_means_the_claude_login() {
        let paste = |more: &str| {
            let text = format!(r#"{{"ANTHROPIC_BASE_URL":"https://gw",{more}"ANTHROPIC_CUSTOM_HEADERS":"X-A: b"}}"#);
            gateway_from_env(&text).unwrap()
        };
        assert!(!paste(r#""ANTHROPIC_AUTH_TOKEN":"t","#).entry.claude_login);
        let p = paste("");
        assert!(p.entry.claude_login);
        let dir = tempfile::tempdir().unwrap();
        let s = FileStore::new(dir.path());
        let mut c = Connections::default();
        let id = c
            .save_gateway(gateway("https://gw"), Some("tok".into()), None, 8787, &s)
            .unwrap();
        c.gateway = id.clone();
        c.mode = Mode::Gateway;
        assert!(!c.claude_login());
        let mut e = GatewayEntry {
            id: id.clone(),
            ..p.entry
        };
        c.save_gateway(e.clone(), None, p.headers, 8787, &s).unwrap();
        // It takes the place of the token.
        assert!(c.claude_login() && !c.gateways[0].has_token);
        assert_eq!(s.get(&gateway_secret(&id)).unwrap(), None);
        c.mode = Mode::Local;
        assert!(!c.claude_login());
        e.url = "http://gw".into();
        assert!(
            c.save_gateway(e.clone(), None, None, 8787, &s).is_err(),
            "not without encryption"
        );
        e.url = "http://127.0.0.1:9".into();
        assert!(c.save_gateway(e, None, None, 8787, &s).is_ok());
    }

    #[test]
    fn extra_headers_are_kept_like_a_token() {
        let h = parse_headers("X-Proxy-Token: a:b\n\n CF-Access-Client-Id : c ").unwrap();
        assert!(h.len() == 2 && h["x-proxy-token"] == "a:b" && h["cf-access-client-id"] == "c");
        for bad in ["no colon", "Host: x", "X-Tg-Hydra: 1", "bad name: x", "X-A: \u{1}"] {
            let e = parse_headers(bad).unwrap_err();
            assert!(!e.message.contains("no colon"), "{}", e.message);
        }

        let dir = tempfile::tempdir().unwrap();
        let s = FileStore::new(dir.path());
        let mut c = Connections::default();
        let text = || Some("X-Proxy-Token: s3cret".to_owned());
        let id = c.save_gateway(gateway("https://gw"), None, text(), 8787, &s).unwrap();
        let mut e = c.gateways[0].clone();
        assert_eq!(e.headers, ["x-proxy-token"]);
        assert!(!c.to_json().contains("s3cret"));
        // Kept with a new name, gone with a new address or an empty text.
        (e.name, e.headers) = ("new".into(), vec![]);
        c.save_gateway(e.clone(), None, None, 8787, &s).unwrap();
        assert_eq!(c.gateways[0].headers, ["x-proxy-token"]);
        e.url = "https://other".into();
        c.save_gateway(e.clone(), None, None, 8787, &s).unwrap();
        assert!(c.gateways[0].headers.is_empty() && s.get(&headers_secret(&id)).unwrap().is_none());
        c.save_gateway(e.clone(), None, text(), 8787, &s).unwrap();
        c.save_gateway(e, None, Some(String::new()), 8787, &s).unwrap();
        assert!(c.gateways[0].headers.is_empty() && s.get(&headers_secret(&id)).unwrap().is_none());
    }

    #[test]
    fn system_settings_of_each_platform() {
        let mac = "<dictionary> {\n  ExceptionsList : <array> {\n    0 : *.local\n  }\n  HTTPSEnable : 1\n  HTTPSPort : 3128\n  HTTPSProxy : p.vn\n}";
        let p = parse_scutil(mac).unwrap();
        assert_eq!((p.url.as_str(), p.no_proxy.as_str()), ("http://p.vn:3128", ".local"));
        assert!(parse_scutil("<dictionary> {\n  HTTPSEnable : 0\n}").is_none());
        let win = "\n    ProxyEnable    REG_DWORD    0x1\n    ProxyServer    REG_SZ    http=a:1;https=b:2\n    ProxyOverride    REG_SZ    <local>;*.vn\n";
        assert_eq!(parse_registry(win).unwrap().url, "http://b:2");
        assert!(parse_registry(&win.replace("0x1", "0x0")).is_none());
        let env = |k: &str| (k == "https_proxy").then(|| "socks5://u:p@h:1".to_owned());
        assert_eq!(env_proxy(env).unwrap().url, "socks5://u:p@h:1");
        assert!(env_proxy(|_| None).is_none());
    }

    #[test]
    fn local_addresses_always_skip_the_proxy() {
        assert_eq!(no_proxy_list("a.vn, localhost"), "a.vn,localhost,127.0.0.1,::1");
        assert_eq!(scrub("lỗi http://u:p@h:1/x"), "lỗi http://h:1/x");
    }

    #[tokio::test]
    async fn a_proxy_failure_names_the_proxy_and_never_goes_direct() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            for status in ["407 Proxy Authentication Required", "502 Bad Gateway"] {
                let (mut s, _) = listener.accept().await.unwrap();
                let mut buffer = [0; 1024];
                let n = s.read(&mut buffer).await.unwrap();
                assert!(buffer[..n].starts_with(b"CONNECT q.us-east-1.amazonaws.com:443"));
                let answer = format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\n\r\n");
                s.write_all(answer.as_bytes()).await.unwrap();
            }
        });
        let dir = tempfile::tempdir().unwrap();
        let s = FileStore::new(dir.path());
        let mut p = proxy(&format!("http://127.0.0.1:{port}"));
        p.name = "P".into();
        for code in ["proxy_auth", "proxy_refused", "proxy_unreachable"] {
            let client = client(Some(&p), &s).unwrap();
            let e = client
                .get("https://q.us-east-1.amazonaws.com/")
                .send()
                .await
                .unwrap_err();
            assert_eq!(explain(&e, "kiro", Some(&p)).code, code, "{}", chain(&e));
        }
    }
}
