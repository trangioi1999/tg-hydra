//! SQLite: settings, request history, hourly totals, Kiro sessions, compaction summaries.
use crate::error::{Result, err};
use crate::settings::Settings;
use rusqlite::types::{Value as Sql, ValueRef};
use rusqlite::{Connection, OptionalExtension, Row, params, params_from_iter};
use serde_json::{Map, Value, json};
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

const HOUR: i64 = 3_600_000;
const DAY: i64 = 86_400_000;
const DELETE_ORPHAN_PAYLOADS: &str = "DELETE FROM payloads WHERE id NOT IN (SELECT id FROM requests)";

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS kv (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS requests (
  id TEXT PRIMARY KEY, started INTEGER NOT NULL, finished INTEGER, endpoint TEXT NOT NULL,
  model TEXT NOT NULL DEFAULT '', provider TEXT NOT NULL DEFAULT 'kiro', client TEXT NOT NULL DEFAULT 'other',
  mode TEXT NOT NULL DEFAULT '', route TEXT NOT NULL DEFAULT '',
  status INTEGER NOT NULL DEFAULT 0, latency INTEGER NOT NULL DEFAULT 0,
  input_tokens INTEGER NOT NULL DEFAULT 0, output_tokens INTEGER NOT NULL DEFAULT 0,
  input_source TEXT NOT NULL DEFAULT 'unknown', output_source TEXT NOT NULL DEFAULT 'unknown',
  reported_credits REAL, estimated_credits REAL NOT NULL DEFAULT 0, cost_usd REAL,
  error_code TEXT, error_message TEXT, context_percent REAL, streamed INTEGER NOT NULL DEFAULT 0,
  optimizations TEXT NOT NULL DEFAULT '', saved_tokens INTEGER NOT NULL DEFAULT 0,
  user_agent TEXT, upstream_host TEXT, ttfb INTEGER, steps TEXT, agent TEXT, claude_session TEXT,
  kiro_conversation TEXT, context TEXT, session_action TEXT, queue_ms INTEGER);
CREATE INDEX IF NOT EXISTS requests_time ON requests(started);
CREATE TABLE IF NOT EXISTS payloads (id TEXT PRIMARY KEY, created INTEGER NOT NULL, request TEXT, response TEXT,
  truncated INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS summaries (hash TEXT PRIMARY KEY, entries INTEGER NOT NULL, summary TEXT NOT NULL,
  created INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS kiro_sessions (
  claude_session TEXT NOT NULL, thread TEXT NOT NULL, conversation_id TEXT NOT NULL, last_hash TEXT NOT NULL,
  turns INTEGER NOT NULL, created INTEGER NOT NULL, updated INTEGER NOT NULL, PRIMARY KEY(claude_session, thread));
CREATE TABLE IF NOT EXISTS prompt_hours (hour INTEGER PRIMARY KEY, first INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS stats_hourly (
  hour INTEGER NOT NULL, provider TEXT NOT NULL, client TEXT NOT NULL, model TEXT NOT NULL,
  requests INTEGER NOT NULL DEFAULT 0, successful INTEGER NOT NULL DEFAULT 0, failed INTEGER NOT NULL DEFAULT 0,
  input_tokens INTEGER NOT NULL DEFAULT 0, output_tokens INTEGER NOT NULL DEFAULT 0,
  estimated_credits REAL NOT NULL DEFAULT 0, reported_credits REAL NOT NULL DEFAULT 0,
  reported_requests INTEGER NOT NULL DEFAULT 0, cost_usd REAL NOT NULL DEFAULT 0,
  saved_tokens INTEGER NOT NULL DEFAULT 0, cache_hits INTEGER NOT NULL DEFAULT 0,
  latency_sum INTEGER NOT NULL DEFAULT 0, latency_count INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY(hour, provider, client, model));
";

/// Adds one finished row to the hourly totals, which history deletion never touches.
const RECORD_STATS: &str = "
INSERT INTO stats_hourly
SELECT started/3600000, provider, client, model, 1, status BETWEEN 200 AND 299, status>=400, input_tokens, output_tokens,
  estimated_credits, COALESCE(reported_credits,0), reported_credits IS NOT NULL, COALESCE(cost_usd,0), saved_tokens,
  (','||optimizations||',') LIKE '%,cache_hit,%', latency, 1
FROM requests WHERE id=?1
ON CONFLICT(hour,provider,client,model) DO UPDATE SET
  requests=requests+1, successful=successful+excluded.successful, failed=failed+excluded.failed,
  input_tokens=input_tokens+excluded.input_tokens, output_tokens=output_tokens+excluded.output_tokens,
  estimated_credits=estimated_credits+excluded.estimated_credits,
  reported_credits=reported_credits+excluded.reported_credits,
  reported_requests=reported_requests+excluded.reported_requests, cost_usd=cost_usd+excluded.cost_usd,
  saved_tokens=saved_tokens+excluded.saved_tokens, cache_hits=cache_hits+excluded.cache_hits,
  latency_sum=latency_sum+excluded.latency_sum, latency_count=latency_count+1";

/// Totals per Kiro account, apart from `stats_hourly`, whose rows are per client and model.
const ACCOUNT_STATS: &str = "
CREATE TABLE stats_accounts (
  hour INTEGER NOT NULL, account TEXT NOT NULL, requests INTEGER NOT NULL, input_tokens INTEGER NOT NULL,
  output_tokens INTEGER NOT NULL, reported_credits REAL NOT NULL, PRIMARY KEY(hour, account));
INSERT INTO stats_accounts
SELECT started/3600000, account, COUNT(*), SUM(input_tokens), SUM(output_tokens), COALESCE(SUM(reported_credits),0.0)
FROM requests WHERE account IS NOT NULL AND status<>0 GROUP BY 1,2";
/// The same for one finished row. Without an account (a gateway, the reply cache) none paid.
const RECORD_ACCOUNT: &str = "
INSERT INTO stats_accounts
SELECT started/3600000, account, 1, input_tokens, output_tokens, COALESCE(reported_credits,0)
FROM requests WHERE id=?1 AND account IS NOT NULL
ON CONFLICT(hour,account) DO UPDATE SET requests=requests+1, input_tokens=input_tokens+excluded.input_tokens,
  output_tokens=output_tokens+excluded.output_tokens, reported_credits=reported_credits+excluded.reported_credits";

/// First prompt of each hour: the main session or another client, not Claude Code's side
/// calls, its 1-token probe, or tg-hydra's own summaries.
const RECORD_PROMPT: &str = "
INSERT INTO prompt_hours SELECT started/3600000, started FROM requests
WHERE id=?1 AND client<>'tg-hydra' AND (agent IS NULL OR agent='main')
  AND (','||optimizations||',') NOT LIKE '%,local_reply,%'
ON CONFLICT(hour) DO UPDATE SET first=MIN(first,excluded.first)";

const AGGREGATE: &str = "COALESCE(SUM(requests),0) requests, COALESCE(SUM(successful),0) successful,
  COALESCE(SUM(failed),0) failed, COALESCE(SUM(input_tokens),0) input_tokens,
  COALESCE(SUM(output_tokens),0) output_tokens, COALESCE(SUM(estimated_credits),0.0) estimated_credits,
  COALESCE(SUM(reported_credits),0.0) reported_credits, COALESCE(SUM(reported_requests),0) reported_requests,
  COALESCE(SUM(cost_usd),0.0) cost_usd, COALESCE(SUM(saved_tokens),0) saved_tokens,
  COALESCE(SUM(cache_hits),0) cache_hits,
  CASE WHEN SUM(latency_count)>0 THEN CAST(SUM(latency_sum) AS REAL)/SUM(latency_count) ELSE 0 END avg_latency";

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn row_json(row: &Row) -> rusqlite::Result<Value> {
    let mut map = Map::new();
    for i in 0..row.as_ref().column_count() {
        let value = match row.get_ref(i)? {
            ValueRef::Null | ValueRef::Blob(_) => Value::Null,
            ValueRef::Integer(n) => json!(n),
            ValueRef::Real(n) => json!(n),
            ValueRef::Text(t) => json!(String::from_utf8_lossy(t)),
        };
        map.insert(row.as_ref().column_name(i)?.to_owned(), value);
    }
    Ok(Value::Object(map))
}

/// Which requests the history and export show.
#[derive(Debug, Default, Clone)]
pub struct Filter {
    pub from: i64,
    pub to: i64,
    pub mode: Option<String>,
    pub model: Option<String>,
    pub status: Option<String>,
    pub search: Option<String>,
}
impl Filter {
    fn clause(&self) -> Result<(String, Vec<Sql>)> {
        let mut clause = String::from("started>=? AND started<?");
        let mut args = vec![Sql::from(self.from), Sql::from(self.to)];
        for (column, value) in [("mode", &self.mode), ("model", &self.model)] {
            if let Some(v) = value.as_ref().filter(|v| !v.is_empty() && *v != "all") {
                clause += &format!(" AND {column}=?");
                args.push(v.clone().into());
            }
        }
        clause += match self.status.as_deref().unwrap_or("all") {
            "all" | "" => "",
            "success" => " AND status BETWEEN 200 AND 299",
            "error" => " AND status>=400",
            "active" => " AND status=0",
            _ => return Err(err(400, "invalid_filter", "Invalid status filter.")),
        };
        if let Some(q) = self.search.as_deref().map(str::trim).filter(|q| !q.is_empty()) {
            if q.len() > 200 {
                return Err(err(400, "invalid_filter", "Search text is too long."));
            }
            let like = format!("%{}%", q.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
            let columns = [
                "client",
                "model",
                "route",
                "account",
                "error_code",
                "agent",
                "claude_session",
                "kiro_conversation",
            ];
            let parts: Vec<String> = columns.iter().map(|c| format!("{c} LIKE ? ESCAPE '\\'")).collect();
            clause += &format!(" AND ({})", parts.join(" OR "));
            args.extend(columns.iter().map(|_| Sql::from(like.clone())));
        }
        Ok((clause, args))
    }
}

pub struct Payload {
    pub request: Option<String>,
    pub response: String,
    pub truncated: bool,
}

pub struct Db(Mutex<Connection>);

impl Db {
    pub fn open(path: &Path) -> Result<Db> {
        let c = Connection::open(path)?;
        c.pragma_update(None, "journal_mode", "WAL")?;
        c.pragma_update(None, "synchronous", "NORMAL")?;
        Self::init(c)
    }
    pub fn memory() -> Result<Db> {
        Self::init(Connection::open_in_memory()?)
    }
    fn init(mut c: Connection) -> Result<Db> {
        c.execute_batch(SCHEMA)?;
        // Added after 0.1.0.
        let sql = "SELECT COUNT(*) FROM pragma_table_info('requests') WHERE name='account'";
        if c.query_row(sql, [], |r| r.get::<_, i64>(0))? == 0 {
            c.execute("ALTER TABLE requests ADD COLUMN account TEXT", [])?;
        }
        // Added after 1.0.0: made once, from the history there is.
        let tx = c.transaction()?;
        let sql = "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='stats_accounts'";
        if tx.query_row(sql, [], |r| r.get::<_, i64>(0))? == 0 {
            tx.execute_batch(ACCOUNT_STATS)?;
        }
        tx.commit()?;
        Ok(Db(Mutex::new(c)))
    }
    fn conn(&self) -> MutexGuard<'_, Connection> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn rows(&self, sql: &str, args: Vec<Sql>) -> Result<Vec<Value>> {
        let c = self.conn();
        let mut statement = c.prepare(sql)?;
        let rows = statement.query_map(params_from_iter(args), row_json)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn kv(&self, key: &str) -> Result<Option<String>> {
        let c = self.conn();
        Ok(c.query_row("SELECT value FROM kv WHERE key=?", [key], |r| r.get(0))
            .optional()?)
    }
    pub fn set_kv(&self, key: &str, value: &str) -> Result<()> {
        self.conn()
            .execute("INSERT OR REPLACE INTO kv VALUES(?,?)", [key, value])?;
        Ok(())
    }
    pub fn settings(&self) -> Result<Settings> {
        Ok(self
            .kv("settings")?
            .map_or_else(Settings::default, |v| Settings::stored(&v)))
    }
    /// Saves settings and deletes conversation text whose feature was turned off.
    pub fn save_settings(&self, s: &Settings) -> Result<()> {
        self.set_kv("settings", &crate::protocol::to_json(s))?;
        if !s.compact_enabled {
            self.conn().execute("DELETE FROM summaries", [])?;
        }
        if s.capture_payloads == "off" {
            self.conn().execute("DELETE FROM payloads", [])?;
        }
        Ok(())
    }

    pub fn insert_request(&self, id: &str, started: i64, endpoint: &str, client: &str) -> Result<()> {
        self.conn().execute(
            "INSERT INTO requests(id,started,endpoint,client) VALUES(?,?,?,?)",
            params![id, started, endpoint, client],
        )?;
        Ok(())
    }
    /// Column names come from the code, never from a request.
    pub fn update_request(&self, id: &str, values: Vec<(&'static str, Sql)>) -> Result<()> {
        Self::update(&self.conn(), id, values).map(drop)
    }
    fn update(c: &Connection, id: &str, values: Vec<(&'static str, Sql)>) -> Result<usize> {
        let set: Vec<String> = values.iter().map(|(k, _)| format!("{k}=?")).collect();
        let args = values.into_iter().map(|(_, v)| v).chain([Sql::from(id.to_owned())]);
        let sql = format!("UPDATE requests SET {} WHERE id=?", set.join(","));
        Ok(c.execute(&sql, params_from_iter(args))?)
    }
    /// Writes a request's result and counts it, once, in the totals.
    pub fn finish_request(
        &self,
        id: &str,
        values: Vec<(&'static str, Sql)>,
        payload: Option<Payload>,
        now: i64,
    ) -> Result<()> {
        let mut c = self.conn();
        let tx = c.transaction()?;
        let before: Option<i64> = tx
            .query_row("SELECT status FROM requests WHERE id=?", [id], |r| r.get(0))
            .optional()?;
        if before != Some(0) {
            return Ok(());
        }
        Self::update(&tx, id, values)?;
        tx.execute(RECORD_STATS, [id])?;
        tx.execute(RECORD_ACCOUNT, [id])?;
        tx.execute(RECORD_PROMPT, [id])?;
        if let Some(p) = payload {
            tx.execute(
                "INSERT OR REPLACE INTO payloads VALUES(?,?,?,?,?)",
                params![id, now, p.request, p.response, p.truncated],
            )?;
        }
        Ok(tx.commit()?)
    }
    /// Rows a previous server left running: nothing runs them any more.
    pub fn close_interrupted(&self, now: i64) -> Result<()> {
        let ids: Vec<String> = {
            let c = self.conn();
            let mut s = c.prepare("SELECT id FROM requests WHERE status=0")?;
            s.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
        };
        for id in ids {
            let message = "The server stopped while this request was running.";
            self.finish_request(
                &id,
                vec![
                    ("status", 598.into()),
                    ("error_code", "interrupted".to_owned().into()),
                    ("error_message", message.to_owned().into()),
                    ("finished", now.into()),
                ],
                None,
                now,
            )?;
        }
        Ok(())
    }
    pub fn prune(&self, now: i64) -> Result<()> {
        let s = self.settings()?;
        let c = self.conn();
        let old = now - s.retention_days * DAY;
        c.execute("DELETE FROM requests WHERE started<? AND status<>0", [old])?;
        c.execute(
            "DELETE FROM payloads WHERE created<?",
            [now - s.payload_retention_days * DAY],
        )?;
        c.execute(DELETE_ORPHAN_PAYLOADS, [])?;
        c.execute("DELETE FROM kiro_sessions WHERE updated<?", [old])?;
        c.execute(
            "DELETE FROM summaries WHERE created<?",
            [now - s.retention_days.min(7) * DAY],
        )?;
        Ok(())
    }
    /// Deletes finished history (all of it, or only before a time). Totals stay.
    pub fn clear_history(&self, before: Option<i64>) -> Result<usize> {
        let mut c = self.conn();
        let tx = c.transaction()?;
        let n = tx.execute(
            "DELETE FROM requests WHERE status<>0 AND started<?",
            [before.unwrap_or(i64::MAX)],
        )?;
        tx.execute(DELETE_ORPHAN_PAYLOADS, [])?;
        tx.commit()?;
        Ok(n)
    }

    pub fn request(&self, id: &str) -> Result<Option<Value>> {
        Ok(self
            .rows("SELECT * FROM requests WHERE id=?", vec![id.to_owned().into()])?
            .pop())
    }
    pub fn payload(&self, id: &str) -> Result<Option<Value>> {
        let rows = self.rows(
            "SELECT request,response,truncated FROM payloads WHERE id=?",
            vec![id.to_owned().into()],
        )?;
        Ok(rows.into_iter().next().map(|mut p| {
            p["truncated"] = json!(p["truncated"] == 1);
            p
        }))
    }
    pub fn count(&self, f: &Filter) -> Result<i64> {
        let (clause, args) = f.clause()?;
        let sql = format!("SELECT COUNT(*) FROM requests WHERE {clause}");
        Ok(self.conn().query_row(&sql, params_from_iter(args), |r| r.get(0))?)
    }
    pub fn requests(&self, f: &Filter, limit: i64, offset: i64) -> Result<Vec<Value>> {
        let (clause, mut args) = f.clause()?;
        args.extend([limit.into(), offset.into()]);
        self.rows(
            &format!("SELECT * FROM requests WHERE {clause} ORDER BY started DESC,id DESC LIMIT ? OFFSET ?"),
            args,
        )
    }

    pub fn totals(&self, from: i64, to: i64) -> Result<Value> {
        let sql = format!("SELECT {AGGREGATE} FROM stats_hourly WHERE hour>=? AND hour<?");
        Ok(self.rows(&sql, hours(from, to))?.pop().unwrap_or_default())
    }
    /// Totals per "provider", "model" or "client", busiest first.
    pub fn grouped(&self, from: i64, to: i64, by: &'static str) -> Result<Vec<Value>> {
        let keys = if by == "model" { "model,provider" } else { by };
        let extra = if by == "model" { " AND model<>''" } else { "" };
        let sql = format!(
            "SELECT {keys}, {AGGREGATE} FROM stats_hourly WHERE hour>=? AND hour<?{extra} GROUP BY {keys} ORDER BY requests DESC"
        );
        self.rows(&sql, hours(from, to))
    }
    /// What each Kiro account was used for, the one that spent most first.
    pub fn accounts(&self, from: i64, to: i64) -> Result<Vec<Value>> {
        let sql = "SELECT account, SUM(requests) AS requests, SUM(input_tokens) AS input_tokens, \
                   SUM(output_tokens) AS output_tokens, SUM(reported_credits) AS reported_credits \
                   FROM stats_accounts WHERE hour>=? AND hour<? GROUP BY account \
                   ORDER BY SUM(reported_credits) DESC, SUM(input_tokens) DESC";
        self.rows(sql, hours(from, to))
    }
    /// Totals per hour (epoch hour) for charts, oldest first.
    pub fn hourly(&self, from: i64, to: i64) -> Result<Vec<Value>> {
        let sql = "SELECT hour, COALESCE(SUM(requests),0) AS requests, COALESCE(SUM(reported_credits),0) AS reported_credits \
                   FROM stats_hourly WHERE hour>=? AND hour<? GROUP BY hour ORDER BY hour ASC";
        self.rows(sql, hours(from, to))
    }
    /// Totals per day of the viewer's calendar (days since 1970), oldest first. `tz`: minutes east of UTC.
    pub fn daily(&self, from: i64, to: i64, tz: i64) -> Result<Vec<Value>> {
        let sql = "SELECT (hour*60+?)/1440 AS day, COALESCE(SUM(requests),0) AS requests, \
                   COALESCE(SUM(reported_credits),0) AS reported_credits \
                   FROM stats_hourly WHERE hour>=? AND hour<? GROUP BY day ORDER BY day ASC";
        let mut values = vec![Sql::from(tz)];
        values.extend(hours(from, to));
        self.rows(sql, values)
    }
    pub fn first_prompt(&self, from: i64, to: i64) -> Result<Option<i64>> {
        let sql = "SELECT MIN(first) FROM prompt_hours WHERE first>=? AND first<?";
        Ok(self.conn().query_row(sql, [from, to], |r| r.get(0))?)
    }
    /// Kiro session reuse, creation and queueing in [from, to).
    pub fn session_stats(&self, from: i64, to: i64) -> Result<Value> {
        let range = || vec![Sql::from(from), Sql::from(to)];
        let mut requests = json!({ "new": 0, "reuse": 0, "branch": 0, "none": 0 });
        let sql = "SELECT session_action a, COUNT(*) n FROM requests WHERE provider='kiro' AND started>=? AND started<?
             AND session_action IN ('new','reuse','branch','none') GROUP BY 1";
        for row in self.rows(sql, range())? {
            if let Some(action) = row["a"].as_str() {
                requests[action] = row["n"].clone();
            }
        }
        let one = |sql: &str| Ok::<_, crate::HttpError>(self.rows(sql, range())?.pop().unwrap_or_default());
        let claude = one(
            "SELECT COUNT(DISTINCT claude_session) n FROM requests WHERE provider='kiro' AND started>=?
             AND started<? AND session_action IN ('new','reuse','branch')",
        )?;
        let kiro = one("SELECT COUNT(*) n FROM kiro_sessions WHERE created>=? AND created<?")?;
        let queue = one(
            "SELECT COALESCE(AVG(queue_ms),0) avg, COALESCE(MAX(queue_ms),0) max FROM requests
             WHERE provider='kiro' AND started>=? AND started<? AND queue_ms IS NOT NULL",
        )?;
        let top = self.rows(
            "SELECT claude_session claudeSession, COUNT(DISTINCT kiro_conversation) kiroSessions, COUNT(*) requests,
               COALESCE(SUM(COALESCE(reported_credits,estimated_credits)),0) credits,
               SUM(input_tokens) inputTokens, SUM(output_tokens) outputTokens
             FROM requests WHERE provider='kiro' AND started>=? AND started<? AND claude_session IS NOT NULL
             GROUP BY claude_session ORDER BY credits DESC, requests DESC LIMIT 10",
            range(),
        )?;
        let n = |k: &str| requests[k].as_f64().unwrap_or(0.0);
        let kept = n("reuse") + n("branch");
        let mapped = kept + n("new");
        let rate = if mapped > 0.0 { kept / mapped } else { 0.0 };
        Ok(
            json!({ "claudeSessions": claude["n"], "kiroSessions": kiro["n"], "requests": requests,
            "reuseRate": rate, "queueMs": queue, "top": top }),
        )
    }

    /// One Claude Code session thread keeps one Kiro conversationId. Returns the id and how
    /// this request relates to the stored history: "new", "reuse" (exact continuation) or
    /// "branch" (rewound or edited history).
    pub fn resolve_session(
        &self,
        session: &str,
        thread: &str,
        hashes: &[String],
        now: i64,
    ) -> Result<(String, &'static str)> {
        let last = hashes.last().map_or("", String::as_str);
        let turns = hashes.len() as i64;
        let c = self.conn();
        let sql = "SELECT conversation_id,last_hash,turns FROM kiro_sessions WHERE claude_session=? AND thread=?";
        let row: Option<(String, String, i64)> = c
            .query_row(sql, [session, thread], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .optional()?;
        let (id, action) = match row {
            Some((id, hash, n)) => {
                let seen = usize::try_from(n - 1).ok().and_then(|i| hashes.get(i));
                (id, if seen == Some(&hash) { "reuse" } else { "branch" })
            }
            None => (uuid::Uuid::new_v4().to_string(), "new"),
        };
        c.execute(
            "INSERT INTO kiro_sessions VALUES(?,?,?,?,?,?,?) ON CONFLICT(claude_session,thread)
             DO UPDATE SET last_hash=excluded.last_hash, turns=excluded.turns, updated=excluded.updated",
            params![session, thread, id, last, turns, now, now],
        )?;
        Ok((id, action))
    }

    /// The stored summary covering the most turns among `hashes`.
    pub fn best_summary(&self, hashes: &[String]) -> Result<Option<(usize, String)>> {
        let c = self.conn();
        let mut best: Option<(usize, String)> = None;
        for chunk in hashes.chunks(500) {
            let marks = vec!["?"; chunk.len()].join(",");
            let sql =
                format!("SELECT entries,summary FROM summaries WHERE hash IN ({marks}) ORDER BY entries DESC LIMIT 1");
            let row: Option<(i64, String)> = c
                .query_row(&sql, params_from_iter(chunk), |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?;
            if let Some((n, text)) = row
                && best.as_ref().is_none_or(|(b, _)| n as usize > *b)
            {
                best = Some((n as usize, text));
            }
        }
        Ok(best)
    }
    pub fn save_summary(&self, hash: &str, entries: usize, summary: &str, now: i64) -> Result<()> {
        self.conn().execute(
            "INSERT OR REPLACE INTO summaries VALUES(?,?,?,?)",
            params![hash, entries as i64, summary, now],
        )?;
        Ok(())
    }
}

fn hours(from: i64, to: i64) -> Vec<Sql> {
    vec![from.div_euclid(HOUR).into(), (to + HOUR - 1).div_euclid(HOUR).into()]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finished(db: &Db, id: &str, status: i64, extra: Vec<(&'static str, Sql)>) {
        db.insert_request(id, 5 * HOUR + 10, "/v1/messages", "claude-code")
            .unwrap();
        let mut values = vec![
            ("status", status.into()),
            ("model", "m".to_owned().into()),
            ("latency", 100.into()),
            ("input_tokens", 10.into()),
        ];
        values.extend(extra);
        db.finish_request(id, values, None, 0).unwrap();
    }

    #[test]
    fn totals_count_each_request_once_and_survive_clearing() {
        let db = Db::memory().unwrap();
        finished(&db, "a", 200, vec![("reported_credits", 0.5.into())]);
        finished(&db, "b", 502, vec![]);
        db.finish_request("a", vec![("status", 200.into())], None, 0).unwrap();
        assert_eq!(db.clear_history(None).unwrap(), 2);
        let t = db.totals(0, 10 * HOUR).unwrap();
        assert_eq!(
            (&t["requests"], &t["successful"], &t["failed"]),
            (&json!(2), &json!(1), &json!(1))
        );
        assert_eq!((&t["reported_credits"], &t["input_tokens"]), (&json!(0.5), &json!(20)));
        assert_eq!(db.grouped(0, 10 * HOUR, "model").unwrap()[0]["model"], "m");
        assert_eq!(db.first_prompt(0, 10 * HOUR).unwrap(), Some(5 * HOUR + 10));
        // 05:00 UTC on the first day is already the next one twenty hours further east.
        let day = |tz: i64| db.daily(0, 10 * HOUR, tz).unwrap();
        assert_eq!((&day(420)[0]["day"], &day(420)[0]["requests"]), (&json!(0), &json!(2)));
        assert_eq!(day(1200)[0]["day"], 1);
    }

    #[test]
    fn accounts_are_counted_apart_and_survive_clearing() {
        let db = Db::memory().unwrap();
        let by = |name: &str, credits: f64| {
            vec![
                ("account", name.to_owned().into()),
                ("reported_credits", credits.into()),
                ("output_tokens", 3.into()),
            ]
        };
        finished(&db, "a", 200, by("Home", 0.5));
        finished(&db, "b", 200, by("Work", 2.0));
        finished(&db, "c", 502, by("Home", 0.25));
        // A gateway or the reply cache answered: no account paid.
        finished(&db, "d", 200, vec![]);
        db.finish_request("a", by("Home", 9.0), None, 0).unwrap();
        db.clear_history(None).unwrap();
        let list = db.accounts(0, 10 * HOUR).unwrap();
        let home = json!({ "account": "Home", "requests": 2, "input_tokens": 20, "output_tokens": 6, "reported_credits": 0.75 });
        assert_eq!((list.len(), &list[0]["account"], &list[1]), (2, &json!("Work"), &home));
        assert!(db.accounts(6 * HOUR, 10 * HOUR).unwrap().is_empty());
    }

    #[test]
    fn accounts_of_an_older_history_are_counted_once() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("h.db");
        let db = Db::open(&path).unwrap();
        finished(&db, "a", 200, vec![("account", "Home".to_owned().into())]);
        db.insert_request("running", 5 * HOUR, "/v1/messages", "c").unwrap();
        db.update_request("running", vec![("account", "Home".to_owned().into())])
            .unwrap();
        // As a version without these totals left it.
        db.conn().execute("DROP TABLE stats_accounts", []).unwrap();
        drop(db);
        for _ in 0..2 {
            let list = Db::open(&path).unwrap().accounts(0, 10 * HOUR).unwrap();
            assert_eq!((list.len(), &list[0]["requests"]), (1, &json!(1)));
        }
    }

    #[test]
    fn sessions_keep_one_conversation() {
        let db = Db::memory().unwrap();
        let h = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let (id, action) = db.resolve_session("s", "main", &h(&["1"]), 1).unwrap();
        assert_eq!(action, "new");
        assert_eq!(
            db.resolve_session("s", "main", &h(&["1", "2", "3"]), 2).unwrap(),
            (id.clone(), "reuse")
        );
        assert_eq!(
            db.resolve_session("s", "main", &h(&["1", "9"]), 3).unwrap(),
            (id.clone(), "branch")
        );
        assert_ne!(db.resolve_session("s", "sub:1", &h(&["1"]), 3).unwrap().0, id);
    }

    #[test]
    fn a_restart_closes_running_rows() {
        let db = Db::memory().unwrap();
        db.insert_request("a", 1, "/", "c").unwrap();
        db.close_interrupted(5).unwrap();
        assert_eq!(db.request("a").unwrap().unwrap()["status"], 598);
        assert_eq!(db.totals(0, HOUR).unwrap()["failed"], 1);
    }

    #[test]
    fn filters_and_search_escape_wildcards() {
        let db = Db::memory().unwrap();
        finished(&db, "a", 200, vec![("route", "văn_phòng".to_owned().into())]);
        finished(&db, "b", 429, vec![("mode", "proxy".to_owned().into())]);
        let f = |status: &str, q: &str, mode: &str| Filter {
            from: 0,
            to: 10 * HOUR,
            status: Some(status.into()),
            search: Some(q.into()),
            mode: Some(mode.into()),
            ..Default::default()
        };
        assert_eq!(db.count(&f("error", "", "all")).unwrap(), 1);
        assert_eq!(db.count(&f("all", "n_p", "all")).unwrap(), 1);
        assert_eq!(db.count(&f("all", "%", "all")).unwrap(), 0);
        assert_eq!(db.requests(&f("all", "", "proxy"), 10, 0).unwrap()[0]["id"], "b");
        assert!(db.count(&f("x", "", "all")).is_err());
    }
}
