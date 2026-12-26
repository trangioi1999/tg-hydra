//! Colours, typography and egui widget styling.
//! Supports 3 selectable palettes (Hydra Royal, Claude Warm, Emerald Cyber) in both Light and Dark modes.
use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Shadow, Stroke, TextStyle,
    Theme, Vec2,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Scheme {
    #[default]
    Royal,
    Warm,
    Cyber,
}

impl Scheme {
    pub fn as_str(self) -> &'static str {
        match self {
            Scheme::Royal => "royal",
            Scheme::Warm => "warm",
            Scheme::Cyber => "cyber",
        }
    }
    pub fn from_str(s: &str) -> Self {
        match s {
            "warm" => Scheme::Warm,
            "cyber" => Scheme::Cyber,
            _ => Scheme::Royal,
        }
    }
    fn to_u8(self) -> u8 {
        match self {
            Scheme::Royal => 0,
            Scheme::Warm => 1,
            Scheme::Cyber => 2,
        }
    }
    fn from_u8(v: u8) -> Self {
        match v {
            1 => Scheme::Warm,
            2 => Scheme::Cyber,
            _ => Scheme::Royal,
        }
    }
}

static ACTIVE_SCHEME: AtomicU8 = AtomicU8::new(0);

pub fn scheme() -> Scheme {
    Scheme::from_u8(ACTIVE_SCHEME.load(Ordering::Relaxed))
}

pub fn set_scheme(ctx: &egui::Context, next: Scheme) {
    ACTIVE_SCHEME.store(next.to_u8(), Ordering::Relaxed);
    apply_styles(ctx, next);
}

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
    pub primary_bg: Color32,
    pub primary_ink: Color32,
    pub gold: Color32,
    pub gold_soft: Color32,
    pub good: Color32,
    pub good_soft: Color32,
    pub cyan: Color32,
    pub cyan_soft: Color32,
    pub violet: Color32,
    pub violet_soft: Color32,
    pub bad: Color32,
    pub bad_soft: Color32,
    pub warn: Color32,
}

const fn c(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

// ---------- Graphite (neutral greys, the logo's blue as accent) ----------
static ROYAL_DARK: Palette = Palette {
    bg: c(0x0e0f12),
    panel: c(0x131417),
    surface: c(0x191b1f),
    fill: c(0x212328),
    fill_strong: c(0x2b2e34),
    line: c(0x2b2e34),
    ink: c(0xf1f2f4),
    muted: c(0xa0a6b0),
    faint: c(0x7a818d),
    accent: c(0x3b82f6),
    on_accent: c(0xffffff),
    accent_soft: c(0x172542),
    primary_bg: c(0x2563eb),
    primary_ink: c(0xffffff),
    gold: c(0xf5a623),
    gold_soft: c(0x2d2415),
    good: c(0x34d399),
    good_soft: c(0x132b24),
    cyan: c(0x22d3ee),
    cyan_soft: c(0x112a34),
    violet: c(0xa78bfa),
    violet_soft: c(0x221d38),
    bad: c(0xfb7185),
    bad_soft: c(0x311821),
    warn: c(0xf5a623),
};

static ROYAL_LIGHT: Palette = Palette {
    bg: c(0xf5f6f8),
    panel: c(0xeceef1),
    surface: c(0xffffff),
    fill: c(0xf1f3f5),
    fill_strong: c(0xe4e7eb),
    line: c(0xdadde3),
    ink: c(0x15181e),
    muted: c(0x4b5260),
    faint: c(0x656d7b),
    accent: c(0x1b4fa0),
    on_accent: c(0xffffff),
    accent_soft: c(0xe4edf9),
    primary_bg: c(0x1b4fa0),
    primary_ink: c(0xffffff),
    gold: c(0xc76d04),
    gold_soft: c(0xfcf0dc),
    good: c(0x059669),
    good_soft: c(0xdcf5ec),
    cyan: c(0x0891b2),
    cyan_soft: c(0xdcf3f8),
    violet: c(0x7c3aed),
    violet_soft: c(0xede6fc),
    bad: c(0xdc2647),
    bad_soft: c(0xfce6ea),
    warn: c(0xc76d04),
};

// ---------- Claude Warm Studio ----------
static WARM_DARK: Palette = Palette {
    bg: c(0x13110f),
    panel: c(0x181513),
    surface: c(0x201c19),
    fill: c(0x292420),
    fill_strong: c(0x332d28),
    line: c(0x332d28),
    ink: c(0xf7f3ee),
    muted: c(0xafa69c),
    faint: c(0x7d756c),
    accent: c(0xe07a5f),
    on_accent: c(0xffffff),
    accent_soft: c(0x33221c),
    primary_bg: c(0xf7f3ee),
    primary_ink: c(0x181513),
    gold: c(0xf2b84b),
    gold_soft: c(0x302617),
    good: c(0x68c78d),
    good_soft: c(0x1a2b20),
    cyan: c(0x56c2d6),
    cyan_soft: c(0x182a2e),
    violet: c(0xc09cf5),
    violet_soft: c(0x282036),
    bad: c(0xf27970),
    bad_soft: c(0x331c1b),
    warn: c(0xf2b84b),
};

static WARM_LIGHT: Palette = Palette {
    bg: c(0xf6f3ee),
    panel: c(0xede8df),
    surface: c(0xfdfcfa),
    fill: c(0xefeae2),
    fill_strong: c(0xe5dfd4),
    line: c(0xdfd8cc),
    ink: c(0x201c18),
    muted: c(0x645c53),
    faint: c(0x8a8177),
    accent: c(0xc85a3a),
    on_accent: c(0xffffff),
    accent_soft: c(0xf7e4dd),
    primary_bg: c(0x201c18),
    primary_ink: c(0xfdfcfa),
    gold: c(0xbd7807),
    gold_soft: c(0xfaf0d9),
    good: c(0x257d4d),
    good_soft: c(0xe1f2e8),
    cyan: c(0x0e7c90),
    cyan_soft: c(0xdef1f5),
    violet: c(0x7848c7),
    violet_soft: c(0xeee7fa),
    bad: c(0xc9332b),
    bad_soft: c(0xfae6e5),
    warn: c(0xbd7807),
};

// ---------- Emerald Cyber ----------
static CYBER_DARK: Palette = Palette {
    bg: c(0x0a0d0e),
    panel: c(0x0e1314),
    surface: c(0x141a1c),
    fill: c(0x1b2325),
    fill_strong: c(0x232d30),
    line: c(0x242f32),
    ink: c(0xeef5f4),
    muted: c(0x8ea3a0),
    faint: c(0x5e7370),
    accent: c(0x10b981),
    on_accent: c(0x052017),
    accent_soft: c(0x122a23),
    primary_bg: c(0xeef5f4),
    primary_ink: c(0x0e1314),
    gold: c(0xf59e0b),
    gold_soft: c(0x2d2313),
    good: c(0x34d399),
    good_soft: c(0x122b23),
    cyan: c(0x22d3ee),
    cyan_soft: c(0x112a30),
    violet: c(0xa78bfa),
    violet_soft: c(0x221d33),
    bad: c(0xfb7185),
    bad_soft: c(0x2f181f),
    warn: c(0xf59e0b),
};

static CYBER_LIGHT: Palette = Palette {
    bg: c(0xf2f6f5),
    panel: c(0xe8efed),
    surface: c(0xffffff),
    fill: c(0xecf2f0),
    fill_strong: c(0xe0e9e6),
    line: c(0xd3dfdb),
    ink: c(0x0f1e1b),
    muted: c(0x4c635e),
    faint: c(0x728782),
    accent: c(0x059669),
    on_accent: c(0xffffff),
    accent_soft: c(0xddf2ea),
    primary_bg: c(0x0f1e1b),
    primary_ink: c(0xffffff),
    gold: c(0xc77704),
    gold_soft: c(0xfcf1dc),
    good: c(0x059669),
    good_soft: c(0xddf2ea),
    cyan: c(0x0891b2),
    cyan_soft: c(0xdbf2f7),
    violet: c(0x7c3aed),
    violet_soft: c(0xede6fc),
    bad: c(0xdc2647),
    bad_soft: c(0xfce6ea),
    warn: c(0xc77704),
};

pub fn palette_for(s: Scheme, dark: bool) -> &'static Palette {
    match (s, dark) {
        (Scheme::Royal, true) => &ROYAL_DARK,
        (Scheme::Royal, false) => &ROYAL_LIGHT,
        (Scheme::Warm, true) => &WARM_DARK,
        (Scheme::Warm, false) => &WARM_LIGHT,
        (Scheme::Cyber, true) => &CYBER_DARK,
        (Scheme::Cyber, false) => &CYBER_LIGHT,
    }
}

pub fn palette(ui: &egui::Ui) -> &'static Palette {
    palette_for(scheme(), ui.visuals().dark_mode)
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
        // The monospaced one has arrows and key signs the other lacks.
        let mut list = vec![name.to_owned(), "mono".to_owned()];
        list.dedup();
        list.extend(fallback.iter().cloned());
        f.families.insert(family, list);
    }
    f
}

pub fn install(ctx: &egui::Context) {
    ctx.set_fonts(fonts());
    apply_styles(ctx, scheme());
}

fn apply_styles(ctx: &egui::Context, s: Scheme) {
    for (theme, dark) in [(Theme::Light, false), (Theme::Dark, true)] {
        let p = palette_for(s, dark);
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
        v.selection.bg_fill = p.accent_soft;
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
