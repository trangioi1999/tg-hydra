//! Day, week or month around a date, in the viewer's time zone.
use crate::error::{Result, err};
use chrono::{Datelike, Days, Months, NaiveDate, NaiveTime, TimeDelta};
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Range {
    pub period: String,
    pub from: i64,
    pub to: i64,
    pub previous_from: i64,
    pub previous_to: i64,
}

/// `anchor`: YYYY-MM-DD, today when absent. `tz`: minutes east of UTC.
pub fn range(period: &str, anchor: Option<&str>, tz: i64, now: i64) -> Result<Range> {
    let bad = || err(400, "invalid_range", "Khoảng thời gian không hợp lệ.");
    if !(-840..=840).contains(&tz) {
        return Err(bad());
    }
    let day = match anchor {
        Some(a) => NaiveDate::parse_from_str(a, "%Y-%m-%d").map_err(|_| bad())?,
        None => {
            let local = chrono::DateTime::from_timestamp_millis(now).ok_or_else(bad)? + TimeDelta::minutes(tz);
            local.date_naive()
        }
    };
    let (previous, start, end) = match period {
        "day" => (day.pred_opt(), Some(day), day.succ_opt()),
        "week" => {
            let monday = day.checked_sub_days(Days::new(day.weekday().num_days_from_monday().into()));
            let shift = |d: Option<NaiveDate>, n| {
                d.and_then(|d| {
                    if n < 0 {
                        d.checked_sub_days(Days::new(7))
                    } else {
                        d.checked_add_days(Days::new(7))
                    }
                })
            };
            (shift(monday, -1), monday, shift(monday, 1))
        }
        "month" => {
            let first = day.with_day(1);
            (
                first.and_then(|d| d.checked_sub_months(Months::new(1))),
                first,
                first.and_then(|d| d.checked_add_months(Months::new(1))),
            )
        }
        _ => return Err(bad()),
    };
    let ms = |d: Option<NaiveDate>| {
        let midnight = d.ok_or_else(bad)?.and_time(NaiveTime::MIN).and_utc();
        Ok::<_, crate::HttpError>(midnight.timestamp_millis() - tz * 60_000)
    };
    Ok(Range {
        period: period.into(),
        from: ms(start)?,
        to: ms(end)?,
        previous_from: ms(previous)?,
        previous_to: ms(start)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn periods_in_vietnam() {
        const HOUR: i64 = 3_600_000;
        let at = |s: &str| chrono::DateTime::parse_from_rfc3339(s).unwrap().timestamp_millis();
        // 18:00 UTC on the 21st is already the 22nd in Vietnam.
        let r = range("day", None, 420, at("2026-12-21T18:00:00Z")).unwrap();
        assert_eq!(r.from, at("2026-12-22T00:00:00+07:00"));
        assert_eq!(r.to - r.from, 24 * HOUR);
        let r = range("week", Some("2026-12-27"), 420, 0).unwrap();
        assert_eq!(
            (r.from, r.to),
            (at("2026-12-21T00:00:00+07:00"), at("2026-12-28T00:00:00+07:00"))
        );
        let r = range("month", Some("2026-01-31"), 0, 0).unwrap();
        assert_eq!(
            (r.previous_from, r.to),
            (at("2025-12-01T00:00:00Z"), at("2026-02-01T00:00:00Z"))
        );
        assert!(range("month", Some("2026-02-30"), 0, 0).is_err());
        assert!(range("year", None, 0, 0).is_err());
    }
}
