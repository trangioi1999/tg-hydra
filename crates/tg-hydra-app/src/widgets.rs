//! The few controls every screen shares.
use crate::theme::{Palette, medium, mono, palette, regular, semibold};
use eframe::egui::{
    self, Align, Color32, CornerRadius, CursorIcon, FontId, Frame, Layout, Margin, Pos2, Rect, Response, RichText,
    Role, Sense, Stroke, StrokeKind, Ui, Vec2, WidgetInfo, pos2, vec2,
};

#[derive(Clone, Copy, PartialEq)]
pub enum Icon {
    Grid,
    Terminal,
    Clock,
    Plug,
    Sliders,
    Refresh,
    Left,
    Right,
    X,
    Stop,
    Pause,
    Play,
    Download,
    Plus,
}
/// Line icons on a 24-unit grid.
pub fn paint_icon(painter: &egui::Painter, icon: Icon, center: Pos2, size: f32, color: Color32) {
    let at = |x: f32, y: f32| center + vec2(x - 12.0, y - 12.0) * size / 24.0;
    let stroke = Stroke::new((size / 24.0 * 1.6).max(1.1), color);
    let line = |points: &[(f32, f32)]| {
        painter.line(points.iter().map(|(x, y)| at(*x, *y)).collect(), stroke);
    };
    let square = |x: f32, y: f32, w: f32, h: f32, r: u8| {
        painter.rect_stroke(
            Rect::from_min_max(at(x, y), at(x + w, y + h)),
            CornerRadius::same(r),
            stroke,
            StrokeKind::Middle,
        );
    };
    let circle = |x: f32, y: f32, r: f32| {
        painter.circle_stroke(at(x, y), r * size / 24.0, stroke);
    };
    let solid = |x: f32, y: f32, w: f32, h: f32| {
        painter.rect_filled(
            Rect::from_min_max(at(x, y), at(x + w, y + h)),
            CornerRadius::same(1),
            color,
        );
    };
    match icon {
        Icon::Grid => {
            for (x, y) in [(4.0, 4.0), (13.5, 4.0), (4.0, 13.5), (13.5, 13.5)] {
                square(x, y, 6.5, 6.5, 1);
            }
        }
        Icon::Terminal => {
            square(3.0, 4.5, 18.0, 15.0, 2);
            line(&[(7.0, 9.0), (10.0, 12.0), (7.0, 15.0)]);
            line(&[(12.5, 15.0), (17.0, 15.0)]);
        }
        Icon::Clock => {
            circle(12.0, 12.0, 8.5);
            line(&[(12.0, 7.5), (12.0, 12.0), (15.0, 14.0)]);
        }
        Icon::Plug => {
            line(&[(9.0, 3.0), (9.0, 8.0)]);
            line(&[(15.0, 3.0), (15.0, 8.0)]);
            line(&[
                (6.0, 8.0),
                (18.0, 8.0),
                (18.0, 11.0),
                (16.5, 15.0),
                (12.0, 17.0),
                (7.5, 15.0),
                (6.0, 11.0),
                (6.0, 8.0),
            ]);
            line(&[(12.0, 17.0), (12.0, 21.0)]);
        }
        Icon::Sliders => {
            line(&[(4.0, 7.0), (14.0, 7.0)]);
            line(&[(18.0, 7.0), (20.0, 7.0)]);
            line(&[(4.0, 17.0), (8.0, 17.0)]);
            line(&[(12.0, 17.0), (20.0, 17.0)]);
            circle(16.0, 7.0, 2.0);
            circle(10.0, 17.0, 2.0);
        }
        Icon::Refresh => {
            let arc: Vec<_> = (0..=20)
                .map(|i| (-0.75 - i as f32 * 0.26).sin_cos())
                .map(|(s, c)| (12.0 + 8.0 * c, 12.0 + 8.0 * s))
                .collect();
            line(&arc);
            line(&[(18.5, 2.8), (18.0, 6.8), (13.8, 6.4)]);
        }
        Icon::Left => line(&[(15.0, 6.0), (9.0, 12.0), (15.0, 18.0)]),
        Icon::Right => line(&[(9.0, 6.0), (15.0, 12.0), (9.0, 18.0)]),
        Icon::X => {
            line(&[(6.0, 6.0), (18.0, 18.0)]);
            line(&[(18.0, 6.0), (6.0, 18.0)]);
        }
        Icon::Stop => solid(7.0, 7.0, 10.0, 10.0),
        Icon::Pause => {
            solid(7.0, 6.0, 3.0, 12.0);
            solid(14.0, 6.0, 3.0, 12.0);
        }
        Icon::Play => {
            let points = vec![at(8.0, 5.5), at(18.0, 12.0), at(8.0, 18.5)];
            painter.add(egui::Shape::convex_polygon(points, color, Stroke::NONE));
        }
        Icon::Download => {
            line(&[(12.0, 4.0), (12.0, 15.0)]);
            line(&[(7.0, 10.0), (12.0, 15.0), (17.0, 10.0)]);
            line(&[(5.0, 20.0), (19.0, 20.0)]);
        }
        Icon::Plus => {
            line(&[(12.0, 5.0), (12.0, 19.0)]);
            line(&[(5.0, 12.0), (19.0, 12.0)]);
        }
    }
}

/// tg-hydra's mark: one line in, three ways out.
pub fn logo(ui: &mut Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(
        rect,
        CornerRadius::same((size * 0.24) as u8),
        Color32::from_rgb(0x1b, 0x4f, 0xa0),
    );
    let at = |x: f32, y: f32| rect.min + vec2(x, y) * size / 64.0;
    let stroke = Stroke::new(size / 64.0 * 5.0, Color32::WHITE);
    let bar = |points: &[(f32, f32)]| {
        painter.line(points.iter().map(|(x, y)| at(*x, *y)).collect(), stroke);
    };
    bar(&[(32.0, 53.0), (32.0, 17.0)]);
    bar(&[(32.0, 44.0), (15.0, 36.0), (15.0, 23.0)]);
    bar(&[(32.0, 44.0), (49.0, 36.0), (49.0, 23.0)]);
    let head = size / 64.0 * 6.0;
    painter.circle_filled(at(15.0, 20.0), head, Color32::WHITE);
    painter.circle_filled(at(32.0, 13.0), head, Color32::from_rgb(0xf0, 0xa2, 0x02));
    painter.circle_filled(at(49.0, 20.0), head, Color32::WHITE);
}

#[derive(Clone, Copy, PartialEq)]
pub enum Look {
    Normal,
    Primary,
    Danger,
    Quiet,
}
pub fn button(ui: &mut Ui, label: &str, look: Look) -> Response {
    icon_button(ui, None, label, look)
}
/// A button with an icon, a text or both. An icon alone needs a tooltip from the caller.
pub fn icon_button(ui: &mut Ui, icon: Option<Icon>, label: &str, look: Look) -> Response {
    let p = palette(ui);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), medium(13.0), Color32::PLACEHOLDER);
    let icon_width = if icon.is_some() { 16.0 } else { 0.0 };
    let gap = if icon.is_some() && !label.is_empty() { 6.0 } else { 0.0 };
    let pad = if label.is_empty() { 7.0 } else { 12.0 };
    let size = vec2(icon_width + gap + galley.size().x + pad * 2.0, 30.0);
    let (rect, r) = ui.allocate_exact_size(size, Sense::click());
    r.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), label));
    let hot = r.hovered() || r.has_focus();
    let (fill, stroke, ink) = match look {
        Look::Primary => (
            if hot { p.accent.gamma_multiply(0.88) } else { p.accent },
            Color32::TRANSPARENT,
            p.on_accent,
        ),
        Look::Danger => (if hot { p.bad_soft } else { p.surface }, p.line, p.bad),
        Look::Normal => (if hot { p.fill_strong } else { p.surface }, p.line, p.ink),
        Look::Quiet => (
            if hot { p.fill_strong } else { Color32::TRANSPARENT },
            Color32::TRANSPARENT,
            p.muted,
        ),
    };
    let (fill, stroke, ink) = if ui.is_enabled() {
        (fill, stroke, ink)
    } else {
        (p.fill, p.line, p.faint)
    };
    let painter = ui.painter();
    let stroke = if r.has_focus() {
        Stroke::new(1.5, p.accent)
    } else {
        Stroke::new(1.0, stroke)
    };
    painter.rect(rect, CornerRadius::same(8), fill, stroke, StrokeKind::Inside);
    if let Some(icon) = icon {
        paint_icon(painter, icon, pos2(rect.left() + pad + 8.0, rect.center().y), 16.0, ink);
    }
    let text = pos2(
        rect.left() + pad + icon_width + gap,
        rect.center().y - galley.size().y / 2.0,
    );
    painter.galley(text, galley, ink);
    r.on_hover_cursor(CursorIcon::PointingHand)
}

/// One choice out of a few, always visible.
pub fn segments<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str)]) -> bool {
    let p = palette(ui);
    let before = *value;
    let font = medium(12.5);
    let galleys: Vec<_> = options
        .iter()
        .map(|(_, l)| {
            ui.painter()
                .layout_no_wrap((*l).to_owned(), font.clone(), Color32::PLACEHOLDER)
        })
        .collect();
    let width: f32 = galleys.iter().map(|g| g.size().x + 22.0).sum::<f32>() + 6.0;
    let (rect, _) = ui.allocate_exact_size(vec2(width, 30.0), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(8), p.fill_strong);
    let mut x = rect.left() + 3.0;
    for ((option, label), galley) in options.iter().zip(galleys) {
        let cell = Rect::from_min_size(pos2(x, rect.top() + 3.0), vec2(galley.size().x + 22.0, 24.0));
        x = cell.right();
        let r = ui
            .interact(cell, ui.scope_id().with(("segment", *label)), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        r.widget_info(|| WidgetInfo::selected(Role::RadioButton, ui.is_enabled(), *value == *option, *label));
        if r.clicked() {
            *value = *option;
        }
        let on = *value == *option;
        let border = if r.has_focus() {
            Stroke::new(1.5, p.accent)
        } else {
            Stroke::NONE
        };
        let fill = if on { p.surface } else { Color32::TRANSPARENT };
        ui.painter()
            .rect(cell, CornerRadius::same(6), fill, border, StrokeKind::Inside);
        let ink = if on || r.hovered() { p.ink } else { p.muted };
        ui.painter().galley(cell.center() - galley.size() / 2.0, galley, ink);
    }
    *value != before
}

pub fn switch(ui: &mut Ui, on: &mut bool, label: &str) -> Response {
    let p = palette(ui);
    let (rect, mut r) = ui.allocate_exact_size(vec2(36.0, 20.0), Sense::click());
    if r.clicked() {
        *on = !*on;
        r.mark_changed();
    }
    r.widget_info(|| WidgetInfo::selected(Role::Switch, ui.is_enabled(), *on, label));
    let t = ui.ctx().animate_bool_responsive(r.id, *on);
    let fill = if *on { p.accent } else { p.faint.gamma_multiply(0.6) };
    ui.painter().rect_filled(rect, CornerRadius::same(10), fill);
    if r.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(2.0),
            CornerRadius::same(12),
            Stroke::new(1.5, p.accent),
            StrokeKind::Outside,
        );
    }
    let x = egui::lerp(rect.left() + 10.0..=rect.right() - 10.0, t);
    ui.painter()
        .circle_filled(pos2(x, rect.center().y), 7.5, Color32::WHITE);
    r.on_hover_cursor(CursorIcon::PointingHand)
}

pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let p = palette(ui);
    let frame = Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1.0, p.line))
        .corner_radius(12)
        .inner_margin(Margin::same(16));
    frame
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            // Columns justify their text otherwise.
            ui.vertical(add).inner
        })
        .inner
}

pub fn title(ui: &mut Ui, text: &str, lead: &str, tools: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(text).font(semibold(22.0)));
        ui.with_layout(Layout::right_to_left(Align::Center), tools);
    });
    if !lead.is_empty() {
        ui.label(RichText::new(lead).color(palette(ui).muted));
    }
    ui.add_space(8.0);
}
pub fn heading(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(semibold(14.5)));
}
pub fn muted(ui: &mut Ui, text: impl Into<String>) -> Response {
    let color = palette(ui).muted;
    ui.label(RichText::new(text).color(color).font(regular(12.5)))
}

/// A line of a settings form: what it is on the left, the control on the right.
pub fn row(ui: &mut Ui, label: &str, note: &str, control: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        let width = (ui.available_width() * 0.56).min(460.0);
        ui.allocate_ui_with_layout(vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.label(RichText::new(label).font(medium(13.5)));
            if !note.is_empty() {
                muted(ui, note);
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Center), control);
    });
    ui.add_space(8.0);
}

/// Text input. `secret` hides what is typed.
pub fn input(ui: &mut Ui, text: &mut String, hint: &str, width: f32, secret: bool) -> Response {
    let edit = egui::TextEdit::singleline(text)
        .hint_text(RichText::new(hint).color(palette(ui).faint))
        .password(secret)
        .margin(Margin::symmetric(10, 6))
        .desired_width(width - 20.0);
    ui.add(edit)
}

/// A coloured dot and a word.
pub fn status(ui: &mut Ui, color: Color32, text: &str) -> Response {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let (rect, _) = ui.allocate_exact_size(vec2(8.0, 16.0), Sense::hover());
        ui.painter().circle_filled(rect.center(), 4.0, color);
        ui.label(RichText::new(text).font(medium(12.5)).color(color));
    })
    .response
}

pub fn notice(ui: &mut Ui, text: &str, bad: bool) {
    let p = palette(ui);
    let (fill, ink) = if bad {
        (p.bad_soft, p.bad)
    } else {
        (p.accent_soft, p.ink)
    };
    Frame::new()
        .fill(fill)
        .corner_radius(10)
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(text).color(ink));
        });
}

/// Used of a limit, in segments, as on tg-gateway's dashboard.
pub fn meter(ui: &mut Ui, share: f32) {
    let p = palette(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 10.0), Sense::hover());
    let n = ((rect.width() / 9.0) as usize).max(10);
    let step = rect.width() / n as f32;
    let used = if share > 0.0 {
        (share.min(1.0) * n as f32).round().max(1.0) as usize
    } else {
        0
    };
    let ink = if share >= 0.9 {
        p.bad
    } else if share >= 0.75 {
        p.warn
    } else {
        p.accent
    };
    for i in 0..n {
        let cell = Rect::from_min_size(rect.min + vec2(i as f32 * step, 0.0), vec2(step - 2.5, 10.0));
        ui.painter()
            .rect_filled(cell, CornerRadius::same(2), if i < used { ink } else { p.fill_strong });
    }
}

#[allow(clippy::too_many_arguments)]
/// Text cut to `width` with an ellipsis, vertically centred on `y`.
pub fn cell(
    painter: &egui::Painter,
    x: f32,
    y: f32,
    width: f32,
    text: &str,
    font: FontId,
    color: Color32,
    right: bool,
) {
    if width < 8.0 || text.is_empty() {
        return;
    }
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    let galley = painter.layout_job(job);
    let x = if right { x + width - galley.size().x } else { x };
    painter.galley(pos2(x, y - galley.size().y / 2.0), galley, color);
}

/// The path a request takes, from Claude Code to Kiro. While requests run, a dot travels it.
pub fn path(ui: &mut Ui, stops: &[(String, String)], off: bool, running: bool) {
    let p = palette(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 58.0), Sense::hover());
    let painter = ui.painter_at(rect);
    let n = stops.len() as f32;
    let gap = 34.0_f32;
    let width = ((rect.width() - gap * (n - 1.0)) / n).clamp(70.0, 220.0);
    let mut links = Vec::new();
    for (i, (name, detail)) in stops.iter().enumerate() {
        let left = rect.left() + i as f32 * (width + gap);
        let node = Rect::from_min_size(pos2(left, rect.top() + 4.0), vec2(width, 50.0));
        // The middle stops are the ones the user chooses.
        let chosen = i > 0 && i + 1 < stops.len();
        let (fill, line) = if chosen && !off {
            (p.accent_soft, p.accent)
        } else {
            (p.fill, p.line)
        };
        painter.rect(
            node,
            CornerRadius::same(10),
            fill,
            Stroke::new(1.0, line),
            StrokeKind::Inside,
        );
        cell(
            &painter,
            left + 12.0,
            node.top() + 17.0,
            width - 20.0,
            name,
            medium(13.0),
            p.ink,
            false,
        );
        cell(
            &painter,
            left + 12.0,
            node.top() + 34.0,
            width - 20.0,
            detail,
            mono(11.0),
            p.muted,
            false,
        );
        if i > 0 {
            links.push((
                pos2(left - gap + 5.0, node.center().y),
                pos2(left - 5.0, node.center().y),
            ));
        }
    }
    let ink = if off { p.faint } else { p.accent };
    for (a, b) in &links {
        painter.line_segment([*a, *b], Stroke::new(1.5, ink));
        painter.line(
            [*b + vec2(-5.0, -4.0), *b, *b + vec2(-5.0, 4.0)].to_vec(),
            Stroke::new(1.5, ink),
        );
    }
    if running && !off && !links.is_empty() {
        let t = (ui.input(|i| i.time) * 1.6) % links.len() as f64;
        let (a, b) = links[t as usize];
        painter.circle_filled(a.lerp(b, t.fract() as f32), 4.0, p.accent);
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
    }
}

/// An empty list says what would fill it.
pub fn empty(ui: &mut Ui, text: &str) {
    let color = palette(ui).muted;
    ui.add_space(28.0);
    ui.vertical_centered(|ui| ui.label(RichText::new(text).color(color)));
    ui.add_space(28.0);
}

pub fn status_color(p: &Palette, status: i64) -> Color32 {
    match status {
        0 => p.accent,
        s if s >= 400 => p.bad,
        _ => p.good,
    }
}

/// A page that scrolls, with room for the bar beside the content.
pub fn scroll() -> egui::ScrollArea {
    let margin = Margin {
        right: 14,
        ..Margin::ZERO
    };
    egui::ScrollArea::vertical().auto_shrink(false).content_margin(margin)
}

/// A question or form over the window.
pub fn dialog<R>(
    ctx: &egui::Context,
    id: &'static str,
    width: f32,
    add: impl FnOnce(&mut Ui) -> R,
) -> egui::ModalResponse<R> {
    let frame = Frame::popup(&ctx.global_style())
        .corner_radius(14)
        .inner_margin(Margin::same(20));
    egui::Modal::new(egui::Id::unique(id)).frame(frame).show(ctx, |ui| {
        ui.set_width(width);
        add(ui)
    })
}
