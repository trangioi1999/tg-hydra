use crate::error::{HttpError, Result, err};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::LazyLock;

/// Settings the dashboard edits. Defaults follow tg-gateway, except where one user on one
/// machine needs something else (rate limit, body size, idle shutdown).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Settings {
    pub enabled: bool,
    pub api_region: String,
    /// Kiro API host: "q" (q.<region>.amazonaws.com) or "runtime" (runtime.<region>.kiro.dev).
    pub kiro_endpoint: String,
    /// Kiro IDE version reported upstream; Kiro rejects versions it no longer supports.
    pub kiro_version: String,
    pub models: Vec<String>,
    pub input_credits_per_million: f64,
    pub output_credits_per_million: f64,
    pub monthly_credit_budget: f64,
    pub requests_per_minute: i64,
    pub retention_days: i64,
    /// Idle timeout: abort when the upstream sends nothing for this long.
    pub timeout_seconds: i64,
    pub clear_tool_results: bool,
    pub clear_trigger_tokens: i64,
    pub clear_keep_tool_uses: i64,
    pub clear_tool_inputs: bool,
    pub compact_enabled: bool,
    pub compact_trigger_tokens: i64,
    pub compact_keep_tokens: i64,
    pub compact_model: String,
    pub auto_mode_model: String,
    pub background_model: String,
    pub persistent_sessions: bool,
    pub tool_allowlist: Vec<String>,
    pub tool_denylist: Vec<String>,
    pub response_cache_seconds: i64,
    /// Store request/response text for debugging: "off", "errors" or "all".
    pub capture_payloads: String,
    pub payload_retention_days: i64,
    /// Largest request body accepted, in MiB.
    pub body_limit_mib: i64,
    /// The server stops after this many minutes without a request (0 = never).
    pub idle_shutdown_minutes: i64,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            enabled: true,
            api_region: "us-east-1".into(),
            kiro_endpoint: "q".into(),
            kiro_version: "1.4.178".into(),
            models: vec![
                "claude-opus-5.5".into(),
                "claude-sonnet-5.5".into(),
                "claude-haiku-5.5".into(),
            ],
            input_credits_per_million: 0.0,
            output_credits_per_million: 0.0,
            monthly_credit_budget: 0.0,
            requests_per_minute: 120,
            retention_days: 90,
            timeout_seconds: 180,
            clear_tool_results: true,
            clear_trigger_tokens: 60_000,
            clear_keep_tool_uses: 4,
            clear_tool_inputs: false,
            compact_enabled: false,
            compact_trigger_tokens: 120_000,
            compact_keep_tokens: 30_000,
            compact_model: "claude-haiku-5.5".into(),
            auto_mode_model: "claude-haiku-5.5".into(),
            background_model: "claude-haiku-5.5".into(),
            persistent_sessions: true,
            tool_allowlist: vec![],
            tool_denylist: vec![],
            response_cache_seconds: 300,
            capture_payloads: "off".into(),
            payload_retention_days: 3,
            body_limit_mib: 32,
            idle_shutdown_minutes: 30,
        }
    }
}

fn re(cell: &'static LazyLock<Regex>, text: &str) -> bool {
    cell.is_match(text)
}

static REGION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z]{2}(?:-[a-z]+)+-\d$").unwrap());
static VERSION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d{1,4}\.\d{1,4}\.\d{1,6}$").unwrap());
static MODEL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-zA-Z0-9._:-]{1,160}$").unwrap());
static TOOL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9_.:*/-]{1,256}$").unwrap());

pub fn valid_region(region: &str) -> bool {
    re(&REGION, region)
}

fn unique(list: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for item in list.iter().map(|m| m.trim()).filter(|m| !m.is_empty()) {
        if !out.iter().any(|o| o == item) {
            out.push(item.to_owned());
        }
    }
    out
}

impl Settings {
    /// Settings read back from the database; a row this version cannot read means defaults.
    pub fn stored(json: &str) -> Settings {
        let Ok(Value::Object(mut map)) = serde_json::from_str::<Value>(json) else {
            return Settings::default();
        };
        let known = serde_json::to_value(Settings::default()).unwrap_or_default();
        map.retain(|k, _| known.get(k).is_some());
        serde_json::from_value(Value::Object(map)).unwrap_or_default()
    }

    pub fn validate(raw: Value) -> Result<Settings> {
        let bad = |m: String| -> HttpError { err(400, "invalid_settings", m) };
        let mut s: Settings = serde_json::from_value(raw).map_err(|e| bad(format!("Invalid settings: {e}")))?;
        if !valid_region(&s.api_region) {
            return Err(bad("Invalid region.".into()));
        }
        if !["q", "runtime"].contains(&s.kiro_endpoint.as_str()) {
            return Err(bad("kiroEndpoint must be q or runtime.".into()));
        }
        if !re(&VERSION, &s.kiro_version) {
            return Err(bad("The Kiro version must look like 1.4.178.".into()));
        }
        s.models = unique(&s.models);
        if s.models.is_empty() || s.models.len() > 40 || s.models.iter().any(|m| !re(&MODEL, m)) {
            return Err(bad("Enter 1 to 40 valid model IDs.".into()));
        }
        for (name, v) in [
            ("inputCreditsPerMillion", s.input_credits_per_million),
            ("outputCreditsPerMillion", s.output_credits_per_million),
            ("monthlyCreditBudget", s.monthly_credit_budget),
        ] {
            if !(v.is_finite() && (0.0..=1e9).contains(&v)) {
                return Err(bad(format!("{name} is invalid.")));
            }
        }
        for (name, v, min, max) in [
            ("requestsPerMinute", s.requests_per_minute, 1, 1000),
            ("retentionDays", s.retention_days, 1, 365),
            ("timeoutSeconds", s.timeout_seconds, 10, 600),
            ("clearTriggerTokens", s.clear_trigger_tokens, 1000, 2_000_000),
            ("clearKeepToolUses", s.clear_keep_tool_uses, 0, 100),
            ("compactTriggerTokens", s.compact_trigger_tokens, 10_000, 2_000_000),
            ("compactKeepTokens", s.compact_keep_tokens, 1000, 1_000_000),
            ("responseCacheSeconds", s.response_cache_seconds, 0, 3600),
            ("payloadRetentionDays", s.payload_retention_days, 1, 30),
            ("bodyLimitMib", s.body_limit_mib, 1, 256),
            ("idleShutdownMinutes", s.idle_shutdown_minutes, 0, 1440),
        ] {
            if v < min || v > max {
                return Err(bad(format!("{name} must be from {min} to {max}.")));
            }
        }
        if !["off", "errors", "all"].contains(&s.capture_payloads.as_str()) {
            return Err(bad("capturePayloads must be off, errors or all.".into()));
        }
        if s.compact_keep_tokens >= s.compact_trigger_tokens {
            return Err(bad("compactKeepTokens must be less than compactTriggerTokens.".into()));
        }
        if !re(&MODEL, &s.compact_model)
            || !(s.auto_mode_model.is_empty() || re(&MODEL, &s.auto_mode_model))
            || !(s.background_model.is_empty() || re(&MODEL, &s.background_model))
        {
            return Err(bad(
                "compactModel, autoModeModel and backgroundModel must be Kiro model IDs.".into(),
            ));
        }
        for list in [&mut s.tool_allowlist, &mut s.tool_denylist] {
            *list = unique(list);
            if list.len() > 200 || list.iter().any(|t| !re(&TOOL, t)) {
                return Err(bad("Tool list: up to 200 names, * as wildcard.".into()));
            }
        }
        Ok(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn defaults_are_valid_and_unknown_keys_are_rejected() {
        let v = serde_json::to_value(Settings::default()).unwrap();
        assert_eq!(Settings::validate(v.clone()).unwrap(), Settings::default());
        let mut extra = v;
        extra["nope"] = json!(1);
        assert_eq!(Settings::validate(extra).unwrap_err().code, "invalid_settings");
    }

    #[test]
    fn stored_settings_pick_up_new_fields_and_drop_old_ones() {
        let s = Settings::stored(r#"{"timeoutSeconds":60,"stableConversationId":true}"#);
        assert_eq!(s.timeout_seconds, 60);
        assert_eq!(s.body_limit_mib, 32);
    }

    #[test]
    fn limits() {
        let with = |k: &str, v: Value| {
            let mut s = serde_json::to_value(Settings::default()).unwrap();
            s[k] = v;
            Settings::validate(s)
        };
        assert!(with("timeoutSeconds", json!(5)).is_err());
        assert!(with("apiRegion", json!("evil.com/")).is_err());
        assert!(with("models", json!([])).is_err());
        assert!(with("compactKeepTokens", json!(500_000)).is_err());
        assert_eq!(
            with("toolDenylist", json!([" a ", "", "a", "mcp__*"]))
                .unwrap()
                .tool_denylist,
            ["a", "mcp__*"]
        );
    }
}
