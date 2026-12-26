//! The few controls every screen shares, plus vector brand marks and charts.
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
    User,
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
    Minus,
    Search,
    Copy,
    Bolt,
    Shield,
    Globe,
    Power,
}

/// Line icons on a 24-unit grid.
pub fn paint_icon(painter: &egui::Painter, icon: Icon, center: Pos2, size: f32, color: Color32) {
    let at = |x: f32, y: f32| center + vec2(x - 12.0, y - 12.0) * size / 24.0;
    let stroke = Stroke::new((size / 24.0 * 1.65).max(1.1), color);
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
        Icon::User => {
            circle(12.0, 8.0, 3.8);
            line(&[
                (5.5, 20.0),
                (6.5, 16.8),
                (9.5, 15.2),
                (14.5, 15.2),
                (17.5, 16.8),
                (18.5, 20.0),
            ]);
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
        Icon::Minus => line(&[(5.0, 12.0), (19.0, 12.0)]),
        Icon::Search => {
            circle(10.8, 10.8, 6.2);
            line(&[(15.5, 15.5), (19.5, 19.5)]);
        }
        Icon::Copy => {
            square(9.0, 9.0, 11.0, 11.0, 2);
            line(&[(6.0, 15.0), (4.5, 15.0), (4.5, 4.5), (15.0, 4.5), (15.0, 6.0)]);
        }
        Icon::Bolt => {
            line(&[
                (13.0, 3.0),
                (5.5, 13.5),
                (12.0, 13.5),
                (11.0, 21.0),
                (18.5, 10.5),
                (12.0, 10.5),
                (13.0, 3.0),
            ]);
        }
        Icon::Shield => {
            line(&[
                (12.0, 3.0),
                (19.0, 6.5),
                (19.0, 12.0),
                (16.0, 17.5),
                (12.0, 21.0),
                (8.0, 17.5),
                (5.0, 12.0),
                (5.0, 6.5),
                (12.0, 3.0),
            ]);
        }
        Icon::Globe => {
            circle(12.0, 12.0, 8.5);
            line(&[(3.5, 12.0), (20.5, 12.0)]);
            line(&[(12.0, 3.5), (9.5, 8.0), (9.5, 16.0), (12.0, 20.5)]);
            line(&[(12.0, 3.5), (14.5, 8.0), (14.5, 16.0), (12.0, 20.5)]);
        }
        Icon::Power => {
            line(&[(12.0, 3.5), (12.0, 11.5)]);
            let arc: Vec<_> = (0..=22)
                .map(|i| (-0.95 + i as f32 * 0.22).sin_cos())
                .map(|(s, c)| (12.0 + 7.5 * c, 12.5 + 7.5 * s))
                .collect();
            line(&arc);
        }
    }
}

/// tg-hydra's mark inside the app: a ghost in a crab's colour, claws up.
pub fn paint_hydra_logo(painter: &egui::Painter, rect: Rect) {
    let ctx = painter.ctx();
    let id = egui::Id::unique("hydra-mark");
    let known: Option<egui::TextureHandle> = ctx.data(|d| d.get_temp(id));
    let texture = known.unwrap_or_else(|| {
        let image = eframe::icon_data::from_png_bytes(include_bytes!("../assets/mark.png")).unwrap_or_default();
        let size = [image.width as usize, image.height as usize];
        let image = egui::ColorImage::from_rgba_unmultiplied(size, &image.rgba);
        let smooth = egui::TextureOptions::LINEAR.with_mipmap_mode(Some(egui::TextureFilter::Linear));
        let texture = ctx.load_texture("hydra-mark", image, smooth);
        ctx.data_mut(|d| d.insert_temp(id, texture.clone()));
        texture
    });
    let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    painter.image(texture.id(), rect, whole, Color32::WHITE);
}

pub fn mark(ui: &mut Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    paint_hydra_logo(ui.painter(), rect);
}

/// Claude terracotta starburst mark (with optional dark terminal badge for Claude Code).
pub fn paint_claude_logo(painter: &egui::Painter, rect: Rect, terminal_badge: bool) {
    let size = rect.width().min(rect.height());
    let at = |x: f32, y: f32| rect.min + vec2(x, y) * size / 36.0;
    painter.rect_filled(
        rect,
        CornerRadius::same((size * 0.26) as u8),
        Color32::from_rgb(0xd9, 0x77, 0x57),
    );
    let ray = Stroke::new((size / 36.0 * 2.2).max(1.2), Color32::from_rgb(0xff, 0xf8, 0xf3));
    for (a, b) in [
        ((18.0, 8.0), (18.0, 28.0)),
        ((8.0, 18.0), (28.0, 18.0)),
        ((11.0, 11.0), (25.0, 25.0)),
        ((25.0, 11.0), (11.0, 25.0)),
    ] {
        painter.line_segment([at(a.0, a.1), at(b.0, b.1)], ray);
    }
    painter.circle_filled(
        at(18.0, 18.0),
        (size / 36.0 * 3.0).max(1.5),
        Color32::from_rgb(0xff, 0xf8, 0xf3),
    );
    if terminal_badge {
        let badge = Rect::from_min_max(at(20.5, 20.5), at(34.5, 34.5));
        painter.rect(
            badge,
            CornerRadius::same((size * 0.12).max(2.0) as u8),
            Color32::from_rgb(0x1c, 0x19, 0x17),
            Stroke::new(1.0, Color32::from_rgb(0xff, 0xf8, 0xf3)),
            StrokeKind::Inside,
        );
        let gold = Stroke::new((size / 36.0 * 1.5).max(1.0), Color32::from_rgb(0xf5, 0xa6, 0x23));
        painter.line(vec![at(24.0, 25.2), at(26.8, 27.5), at(24.0, 29.8)], gold);
        painter.line_segment([at(28.2, 29.8), at(31.2, 29.8)], gold);
    }
}

pub fn claude_logo(ui: &mut Ui, size: f32, terminal_badge: bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    paint_claude_logo(ui.painter(), rect, terminal_badge);
}

/// Kiro AI purple ghost mark.
pub fn paint_kiro_logo(painter: &egui::Painter, rect: Rect) {
    let size = rect.width().min(rect.height());
    let at = |x: f32, y: f32| rect.min + vec2(x, y) * size / 36.0;
    painter.rect_filled(
        rect,
        CornerRadius::same((size * 0.26) as u8),
        Color32::from_rgb(0x7c, 0x3a, 0xed),
    );
    // Ghost head + body
    painter.circle_filled(at(18.0, 15.5), size * 0.23, Color32::WHITE);
    let body = Rect::from_min_max(at(9.7, 15.5), at(26.3, 25.2));
    painter.rect_filled(body, CornerRadius::same(2), Color32::WHITE);
    // Wavy bottom scallops
    for cx in [12.3, 18.0, 23.7] {
        painter.circle_filled(at(cx, 25.2), size * 0.078, Color32::WHITE);
    }
    // Eyes
    let eye = Color32::from_rgb(0x5b, 0x21, 0xb6);
    painter.circle_filled(at(15.0, 16.0), (size * 0.055).max(1.3), eye);
    painter.circle_filled(at(21.0, 16.0), (size * 0.055).max(1.3), eye);
}

pub fn kiro_logo(ui: &mut Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    paint_kiro_logo(ui.painter(), rect);
}

/// Small coloured tag pill.
pub fn pill(ui: &mut Ui, label: &str, bg: Color32, fg: Color32) {
    Frame::new()
        .fill(bg)
        .corner_radius(6)
        .inner_margin(Margin::symmetric(7, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(label).font(medium(11.5)).color(fg));
        });
}

/// Colour pair for a model pill (Sonnet = accent, Opus = violet, Haiku = good).
pub fn model_colors(p: &Palette, model: &str) -> (Color32, Color32) {
    let m = model.to_ascii_lowercase();
    if m.contains("opus") {
        (p.violet_soft, p.violet)
    } else if m.contains("haiku") {
        (p.good_soft, p.good)
    } else {
        (p.accent_soft, p.accent)
    }
}

/// Colour pair for a route pill (Local = accent, Proxy = cyan, Gateway = violet).
pub fn route_colors(p: &Palette, mode: &str) -> (Color32, Color32) {
    match mode {
        "proxy" => (p.cyan_soft, p.cyan),
        "gateway" => (p.violet_soft, p.violet),
        "off" => (p.fill, p.faint),
        _ => (p.accent_soft, p.accent),
    }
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
            if hot {
                p.primary_bg.gamma_multiply(0.88)
            } else {
                p.primary_bg
            },
            Color32::TRANSPARENT,
            p.primary_ink,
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
    } else if look == Look::Quiet {
        (fill, stroke, p.faint.gamma_multiply(0.5))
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
        if note.is_empty() {
            let line = Layout::left_to_right(Align::Center);
            ui.allocate_ui_with_layout(vec2(width, 30.0), line, |ui| {
                ui.set_width(width);
                ui.label(RichText::new(label).font(medium(13.5)));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), control);
            return;
        }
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

/// Search box with exact 30px height (matching `segments`), magnifying glass on the left,
/// centered text input, and a pinned `/` shortcut badge flush on the right.
pub fn search_input(ui: &mut Ui, text: &mut String, hint: &str, width: f32, focus_now: bool) -> Response {
    let p = palette(ui);
    let w = width.max(220.0);
    let (rect, _) = ui.allocate_exact_size(vec2(w, 30.0), Sense::hover());
    ui.painter().rect(
        rect,
        CornerRadius::same(8),
        p.surface,
        Stroke::new(1.0, p.line),
        StrokeKind::Inside,
    );
    // Magnifying glass on the left
    paint_icon(
        ui.painter(),
        Icon::Search,
        pos2(rect.left() + 15.0, rect.center().y),
        14.0,
        p.faint,
    );
    // Pinned `/` badge flush on the right
    let badge = Rect::from_min_size(pos2(rect.right() - 25.0, rect.center().y - 9.0), vec2(19.0, 18.0));
    ui.painter().rect(
        badge,
        CornerRadius::same(5),
        p.fill,
        Stroke::new(1.0, p.line),
        StrokeKind::Inside,
    );
    let slash_g = ui.painter().layout_no_wrap("/".into(), mono(11.0), p.muted);
    ui.painter()
        .galley(badge.center() - slash_g.size() / 2.0, slash_g, p.muted);
    // As high as its text and in the middle of the box, level with the icon and the badge.
    let font = regular(12.5);
    let height = ui.painter().layout_no_wrap("Ag".into(), font.clone(), p.ink).size().y;
    let field = Rect::from_center_size(
        pos2((rect.left() + 28.0 + badge.left() - 6.0) / 2.0, rect.center().y),
        vec2(badge.left() - rect.left() - 34.0, height),
    );
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(field));
    child.spacing_mut().interact_size.y = height;
    let r = child.add(
        egui::TextEdit::singleline(text)
            .frame(Frame::NONE)
            .margin(Margin::ZERO)
            .font(font.clone())
            .hint_text(RichText::new(hint).font(font).color(p.faint))
            .desired_width(field.width()),
    );
    if focus_now {
        r.request_focus();
    }
    r
}

/// A coloured dot and a word.
pub fn status(ui: &mut Ui, color: Color32, text: &str) -> Response {
    let galley = ui.painter().layout_no_wrap(text.to_owned(), medium(12.5), color);
    let size = vec2(14.0 + galley.size().x, galley.size().y.max(16.0));
    let (rect, r) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter()
        .circle_filled(rect.left_center() + vec2(4.0, 0.0), 4.0, color);
    let at = pos2(rect.left() + 14.0, rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(at, galley, color);
    r.widget_info(|| WidgetInfo::labeled(Role::Label, true, text));
    r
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

/// Used of a limit, in segments, transitioning accent -> gold -> bad as usage climbs.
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
    for i in 0..n {
        let cell = Rect::from_min_size(rect.min + vec2(i as f32 * step, 0.0), vec2(step - 2.5, 10.0));
        let fill = if i < used {
            let ratio = i as f32 / n as f32;
            if ratio >= 0.82 {
                p.bad
            } else if ratio >= 0.60 {
                p.gold
            } else {
                p.accent
            }
        } else {
            p.fill_strong
        };
        ui.painter().rect_filled(cell, CornerRadius::same(2), fill);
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

/// The path a request takes, from Claude Code to Kiro, evenly stretched across the card.
pub fn path(ui: &mut Ui, stops: &[(String, String)], off: bool, running: bool) {
    let p = palette(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 64.0), Sense::hover());
    let painter = ui.painter_at(rect);
    let n = stops.len() as f32;
    let gap = 36.0_f32;
    let width = ((rect.width() - gap * (n - 1.0)) / n).max(90.0);
    let mut links = Vec::new();
    for (i, (name, detail)) in stops.iter().enumerate() {
        let left = rect.left() + i as f32 * (width + gap);
        let node = Rect::from_min_size(pos2(left, rect.top() + 4.0), vec2(width, 56.0));
        let chosen = i > 0 && i + 1 < stops.len();
        let (fill, line) = if off {
            (p.fill, p.line)
        } else if name == "tg-hydra" {
            (p.accent_soft, p.accent)
        } else if chosen && stops.len() >= 4 {
            (p.cyan_soft, p.cyan)
        } else if chosen {
            (p.violet_soft, p.violet)
        } else {
            (p.fill, p.line)
        };
        painter.rect(
            node,
            CornerRadius::same(11),
            fill,
            Stroke::new(1.0, line),
            StrokeKind::Inside,
        );
        // Brand icon on the left of each node
        let icon_rect = Rect::from_min_size(pos2(left + 10.0, node.center().y - 14.0), Vec2::splat(28.0));
        if name.starts_with("Claude") {
            paint_claude_logo(&painter, icon_rect, name != "Claude Desktop");
        } else if name == "Anthropic" {
            paint_claude_logo(&painter, icon_rect, false);
        } else if name == "tg-hydra" {
            // Wider than it is tall, so it needs more room to look as big as the others.
            paint_hydra_logo(&painter, icon_rect.expand(4.0));
        } else if name == "Kiro" {
            paint_kiro_logo(&painter, icon_rect);
        } else {
            let (bg, fg, icon) = if i + 1 == stops.len() {
                (p.violet_soft, p.violet, Icon::Globe)
            } else {
                (p.cyan_soft, p.cyan, Icon::Shield)
            };
            painter.rect_filled(icon_rect, CornerRadius::same(7), bg);
            paint_icon(&painter, icon, icon_rect.center(), 16.0, fg);
        }
        let text_left = left + 46.0;
        let text_w = (width - 54.0).max(20.0);
        cell(
            &painter,
            text_left,
            node.top() + 20.0,
            text_w,
            name,
            medium(13.0),
            p.ink,
            false,
        );
        cell(
            &painter,
            text_left,
            node.top() + 38.0,
            text_w,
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
        // The state of the line, as in the side bar and the tray menu.
        let middle = a.lerp(*b, 0.42);
        if off {
            painter.circle(middle, 3.5, p.surface, Stroke::new(1.5, ink));
        } else if !running {
            painter.circle_filled(middle, 3.5, p.good);
        }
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

/// Centers content inside a `max_width` column on widescreen monitors (24"-27").
pub fn centered(ui: &mut Ui, max_width: f32, add: impl FnOnce(&mut Ui)) {
    let avail = ui.available_width();
    let pad = ((avail - max_width) * 0.5).max(0.0);
    let w = avail.min(max_width);
    let orig_spacing = ui.spacing().item_spacing;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        if pad > 0.0 {
            ui.add_space(pad);
        }
        ui.allocate_ui_with_layout(vec2(w, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.spacing_mut().item_spacing = orig_spacing;
            ui.set_width(w);
            add(ui);
        });
    });
}

/// Small keyboard shortcut keycap (`1`, `/`, `⌘S`).
pub fn keycap(ui: &mut Ui, label: &str) {
    let p = palette(ui);
    Frame::new()
        .fill(p.fill)
        .stroke(Stroke::new(1.0, p.line))
        .corner_radius(5)
        .inner_margin(Margin::symmetric(5, 1))
        .show(ui, |ui| {
            ui.label(RichText::new(label).font(mono(10.5)).color(p.faint));
        });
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
