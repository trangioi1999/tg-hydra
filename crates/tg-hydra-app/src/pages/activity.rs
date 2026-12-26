//! A square per day, week by week, darker the more it was used.
use crate::format::{Period, num, number};
use crate::theme::{Palette, medium, mono, palette, regular};
use chrono::{Datelike, Days, Local, NaiveDate};
use eframe::egui::{
    Align2, Color32, CornerRadius, CursorIcon, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2,
};
use serde_json::Value;
use std::collections::HashMap;

const GAP: f32 = 4.0;
/// Room for the names of the weekdays, and of the months.
const LEFT: f32 = 34.0;
const TOP: f32 = 20.0;
const LEGEND: f32 = 28.0;
const FIGURES: f32 = 58.0;
/// What the server sends.
const WEEKS: usize = 53;

fn monday(day: NaiveDate) -> NaiveDate {
    day - Days::new(day.weekday().num_days_from_monday().into())
}

/// 0 for a day without use, then 1 to 4. The root keeps one busy day from paling all others.
fn level(value: f64, most: f64) -> usize {
    if value <= 0.0 || most <= 0.0 {
        return 0;
    }
    ((value / most).sqrt() * 4.0).ceil().clamp(1.0, 4.0) as usize
}

/// Days in a row up to today. Today counts once it is used, and does not break the row before.
fn streak(used: impl Fn(NaiveDate) -> bool, today: NaiveDate) -> usize {
    let last = if used(today) { Some(today) } else { today.pred_opt() };
    std::iter::successors(last, NaiveDate::pred_opt)
        .take_while(|d| used(*d))
        .count()
}

fn shade(p: &Palette, level: usize) -> Color32 {
    match level {
        0 => p.fill_strong,
        1 => p.accent.gamma_multiply(0.3),
        2 => p.accent.gamma_multiply(0.52),
        3 => p.accent.gamma_multiply(0.76),
        _ => p.accent,
    }
}

/// Draws the calendar in `height` and returns how many days ago the clicked day was.
pub fn calendar(ui: &mut Ui, days: &[Value], credits: bool, shown: (Period, u32), height: f32) -> Option<u32> {
    let p = palette(ui);
    let today = Local::now().date_naive();
    let days: HashMap<i32, &Value> = days
        .iter()
        .filter_map(|d| Some((i32::try_from(d["day"].as_i64()?).ok()?, d)))
        .collect();
    let of = |day: NaiveDate, key: &str| days.get(&day.to_epoch_days()).map_or(0.0, |d| num(d, key));
    let key = if credits { "reported_credits" } else { "requests" };

    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    let painter = ui.painter();
    let figures = if height >= 250.0 { FIGURES } else { 0.0 };
    let pitch = ((height - figures - TOP - LEGEND) / 7.0).floor().clamp(13.0, 30.0);
    let weeks = (((rect.width() - LEFT + GAP) / pitch) as usize).clamp(1, WEEKS);
    let first = monday(today) - Days::new(7 * (weeks as u64 - 1));
    let shown_days = || first.iter_days().take_while(|d| *d <= today);
    let most = shown_days().map(|d| of(d, key)).fold(0.0, f64::max);

    // The figures over the squares.
    if figures > 0.0 {
        let used = |d: NaiveDate| of(d, "requests") > 0.0;
        let plural = |n: usize| format!("{n} {}", if n == 1 { "day" } else { "days" });
        let busiest = shown_days()
            .filter(|_| most > 0.0)
            .max_by(|a, b| of(*a, key).total_cmp(&of(*b, key)));
        let cells = [
            ("Active", plural(shown_days().filter(|d| used(*d)).count())),
            ("Current streak", plural(streak(used, today))),
            (
                "Busiest day",
                busiest.map_or("—".into(), |d| d.format("%b %-d").to_string()),
            ),
        ];
        for (n, (label, value)) in cells.into_iter().enumerate() {
            let at = pos2(rect.left() + n as f32 * (rect.width() / 3.0).min(170.0), rect.top());
            painter.text(at, Align2::LEFT_TOP, label, regular(12.0), p.muted);
            painter.text(at + vec2(0.0, 17.0), Align2::LEFT_TOP, value, medium(16.0), p.ink);
        }
    }

    let grid = pos2(rect.left() + LEFT, rect.top() + figures + TOP);
    let side = pitch - GAP;
    let square = |corner: Pos2| Rect::from_min_size(corner, Vec2::splat(side));
    let round = CornerRadius::same(if side < 14.0 { 2 } else { 4 });
    for (row, name) in [(0, "Mon"), (2, "Wed"), (4, "Fri")] {
        let at = pos2(rect.left(), grid.y + row as f32 * pitch + side / 2.0);
        painter.text(at, Align2::LEFT_CENTER, name, mono(10.5), p.faint);
    }
    // A month's name stands over its first full week, and needs room for itself.
    let mut free = 0;
    for week in 0..weeks {
        let day = first + Days::new(7 * week as u64);
        let starts = day.day() <= 7 || (week == 0 && day.day() <= 14);
        if starts && week >= free {
            let at = pos2(grid.x + week as f32 * pitch, grid.y - 6.0);
            painter.text(
                at,
                Align2::LEFT_BOTTOM,
                day.format("%b").to_string(),
                mono(10.5),
                p.faint,
            );
            free = week + (30.0 / pitch).ceil() as usize;
        }
    }

    let chosen = |day: NaiveDate| match shown {
        (Period::Day, back) => day == today - Days::new(back.into()),
        (Period::Week, back) => monday(day) == monday(today) - Days::new(7 * u64::from(back)),
        (Period::Month, _) => false,
    };
    let mut hovered = None;
    for (n, day) in shown_days().enumerate() {
        let cell = square(grid + vec2((n / 7) as f32, (n % 7) as f32) * pitch);
        painter.rect_filled(cell, round, shade(p, level(of(day, key), most)));
        let over = response
            .hover_pos()
            .is_some_and(|at| cell.expand(GAP / 2.0).contains(at));
        if over || chosen(day) {
            painter.rect_stroke(cell, round, Stroke::new(1.5, p.ink), StrokeKind::Outside);
        }
        if over {
            hovered = Some(day);
        }
    }

    // Less to more, at the end of the squares.
    let small = 11.0;
    let y = grid.y + 7.0 * pitch + 12.0;
    let right = (grid.x + weeks as f32 * pitch - GAP).min(rect.right());
    let more = painter.text(pos2(right, y), Align2::RIGHT_CENTER, "More", regular(11.5), p.muted);
    let mut x = more.left() - 6.0;
    for n in (0..5).rev() {
        let cell = Rect::from_min_size(pos2(x - small, y - small / 2.0), Vec2::splat(small));
        painter.rect_filled(cell, CornerRadius::same(2), shade(p, n));
        x -= small + 3.0;
    }
    painter.text(pos2(x - 3.0, y), Align2::RIGHT_CENTER, "Less", regular(11.5), p.muted);

    let day = hovered?;
    let clicked = response.clicked();
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text_at_pointer(format!(
            "{}: {} requests · {} credits",
            day.format("%a, %b %-d"),
            number(of(day, "requests"), 0),
            number(of(day, "reported_credits"), 2)
        ));
    clicked.then(|| u32::try_from((today - day).num_days()).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_use_shows_and_the_busiest_day_is_darkest() {
        assert_eq!([0.0, 0.1, 30.0, 100.0].map(|v| level(v, 100.0)), [0, 1, 3, 4]);
        assert_eq!(level(0.0, 0.0), 0);
    }

    #[test]
    fn a_streak_waits_for_today() {
        let day = |d| NaiveDate::from_ymd_opt(2026, 12, d).unwrap();
        let used = |days: &'static [u32]| move |d: NaiveDate| days.contains(&d.day());
        assert_eq!(streak(used(&[20, 23, 24, 25]), day(25)), 3);
        assert_eq!(streak(used(&[23, 24]), day(25)), 2);
        assert_eq!(streak(used(&[23]), day(25)), 0);
    }
}
