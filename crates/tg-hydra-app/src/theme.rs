//! Colours, type and egui's own widget styling. The palette is tg-gateway's: graphite
//! neutrals with the logo's navy as the only accent.
use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Shadow, Stroke, TextStyle,
    Theme, Vec2,
};
use std::sync::Arc;

pub struct Palette {
    pub bg: Color32,
    pub panel: Color32,
    pub surface: Color32,
    pub fill: Color32,
    pub fill_strong: Color32,
    pub line: Color32,
    pub ink: Color32,
    pub muted: Color32,
    pub faint: Color32,
    pub accent: Color32,
    pub on_accent: Color32,
    pub accent_soft: Color32,
    pub good: Color32,
    pub bad: Color32,
    pub bad_soft: Color32,
    pub warn: Color32,
}
const fn c(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}
static LIGHT: Palette = Palette {
    bg: c(0xf3f4f6),
    panel: c(0xeceef1),
    surface: c(0xffffff),
    fill: c(0xf1f2f4),
    fill_strong: c(0xe3e5e9),
    line: c(0xdfe1e5),
    ink: c(0x16181c),
    muted: c(0x5b616b),
    faint: c(0x737984),
    accent: c(0x1b4fa0),
    on_accent: c(0xffffff),
    accent_soft: c(0xe6ecf6),
    good: c(0x2b7a47),
    bad: c(0xbe3129),
    bad_soft: c(0xf9eae9),
    warn: c(0xa35a00),
};
static DARK: Palette = Palette {
    bg: c(0x0e0f11),
    panel: c(0x121316),
    surface: c(0x16171a),
    fill: c(0x202124),
    fill_strong: c(0x2b2c30),
    line: c(0x292a2d),
    ink: c(0xecedef),
    muted: c(0xa3a7ae),
    faint: c(0x80858d),
    accent: c(0x8aaef0),
    on_accent: c(0x0e1524),
    accent_soft: c(0x1e2736),
    good: c(0x5cc486),
    bad: c(0xf0756c),
    bad_soft: c(0x2c1c1d),
    warn: c(0xe3a14a),
};
pub fn palette(ui: &egui::Ui) -> &'static Palette {
    if ui.visuals().dark_mode { &DARK } else { &LIGHT }
}

pub fn medium(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("medium".into()))
}
pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}
pub fn regular(size: f32) -> FontId {
    FontId::proportional(size)
}
pub fn mono(size: f32) -> FontId {
    FontId::monospace(size)
}

fn fonts() -> FontDefinitions {
    let mut f = FontDefinitions::default();
    // egui's own fonts stay behind ours, for symbols and emoji.
    let fallback = f.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let ours: [(&str, FontFamily, &'static [u8]); 4] = [
        (
            "regular",
            FontFamily::Proportional,
            include_bytes!("../assets/fonts/BeVietnamPro_400Regular.ttf"),
        ),
        (
            "medium",
            FontFamily::Name("medium".into()),
            include_bytes!("../assets/fonts/BeVietnamPro_500Medium.ttf"),
        ),
        (
            "semibold",
            FontFamily::Name("semibold".into()),
            include_bytes!("../assets/fonts/BeVietnamPro_600SemiBold.ttf"),
        ),
        (
            "mono",
            FontFamily::Monospace,
            include_bytes!("../assets/fonts/JetBrainsMono_400Regular.ttf"),
        ),
    ];
    for (name, family, bytes) in ours {
        f.font_data.insert(name.into(), Arc::new(FontData::from_static(bytes)));
        let mut list = vec![name.to_owned()];
        list.extend(fallback.iter().cloned());
        f.families.insert(family, list);
    }
    f
}

pub fn install(ctx: &egui::Context) {
    ctx.set_fonts(fonts());
    for (theme, p) in [(Theme::Light, &LIGHT), (Theme::Dark, &DARK)] {
        let mut style = (*ctx.style_of(theme)).clone();
        style.text_styles = [
            (TextStyle::Small, regular(12.0)),
            (TextStyle::Body, regular(13.5)),
            (TextStyle::Button, medium(13.0)),
            (TextStyle::Heading, semibold(22.0)),
            (TextStyle::Monospace, mono(12.5)),
        ]
        .into();
        style.spacing.item_spacing = Vec2::new(8.0, 6.0);
        style.spacing.button_padding = Vec2::new(12.0, 6.0);
        style.spacing.interact_size = Vec2::new(32.0, 30.0);
        style.spacing.menu_margin = Margin::same(6);
        style.spacing.window_margin = Margin::same(20);
        style.interaction.selectable_labels = false;
        let v = &mut style.visuals;
        v.override_text_color = Some(p.ink);
        v.weak_text_color = Some(p.muted);
        v.panel_fill = p.bg;
        v.window_fill = p.surface;
        v.window_stroke = Stroke::new(1.0, p.line);
        v.window_corner_radius = CornerRadius::same(14);
        v.menu_corner_radius = CornerRadius::same(10);
        v.window_shadow = Shadow {
            offset: [0, 12],
            blur: 40,
            spread: 0,
            color: Color32::from_black_alpha(60),
        };
        v.popup_shadow = Shadow {
            offset: [0, 6],
            blur: 20,
            spread: 0,
            color: Color32::from_black_alpha(40),
        };
        v.extreme_bg_color = p.fill;
        v.text_edit_bg_color = Some(p.fill);
        v.faint_bg_color = p.fill;
        v.hyperlink_color = p.accent;
        v.selection.bg_fill = if v.dark_mode { c(0x2c4266) } else { c(0xc9d8f0) };
        v.selection.stroke = Stroke::new(1.5, p.accent);
        v.warn_fg_color = p.warn;
        v.error_fg_color = p.bad;
        let w = &mut v.widgets;
        for (state, fill, stroke, ink) in [
            (&mut w.noninteractive, p.surface, p.line, p.ink),
            (&mut w.inactive, p.fill, p.line, p.ink),
            (&mut w.hovered, p.fill_strong, p.line, p.ink),
            (&mut w.active, p.fill_strong, p.faint, p.ink),
            (&mut w.open, p.fill_strong, p.line, p.ink),
        ] {
            state.bg_fill = fill;
            state.weak_bg_fill = fill;
            state.bg_stroke = Stroke::new(1.0, stroke);
            state.fg_stroke = Stroke::new(1.0, ink);
            state.corner_radius = CornerRadius::same(8);
            state.expansion = 0.0;
        }
        ctx.set_style_of(theme, style);
    }
}
