//! Colours, fonts and spacing for both light and dark mode.
use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, TextStyle, Theme, Visuals,
};

pub struct Palette {
    pub page: Color32,
    pub card: Color32,
    pub line: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub on_accent: Color32,
    pub good: Color32,
    pub bad: Color32,
}

const LIGHT: Palette = Palette {
    page: Color32::from_rgb(0xF3, 0xF5, 0xF6),
    card: Color32::from_rgb(0xFF, 0xFF, 0xFF),
    line: Color32::from_rgb(0xDD, 0xE2, 0xE5),
    text: Color32::from_rgb(0x1A, 0x21, 0x26),
    muted: Color32::from_rgb(0x5D, 0x69, 0x71),
    accent: Color32::from_rgb(0x0B, 0x6E, 0x78),
    on_accent: Color32::WHITE,
    good: Color32::from_rgb(0x2C, 0x7A, 0x43),
    bad: Color32::from_rgb(0xB4, 0x35, 0x2B),
};

const DARK: Palette = Palette {
    page: Color32::from_rgb(0x15, 0x19, 0x1C),
    card: Color32::from_rgb(0x1E, 0x24, 0x28),
    line: Color32::from_rgb(0x32, 0x3B, 0x41),
    text: Color32::from_rgb(0xE8, 0xEC, 0xEE),
    muted: Color32::from_rgb(0x9C, 0xA9, 0xB0),
    accent: Color32::from_rgb(0x4F, 0xC1, 0xCB),
    on_accent: Color32::from_rgb(0x08, 0x20, 0x24),
    good: Color32::from_rgb(0x74, 0xC9, 0x8B),
    bad: Color32::from_rgb(0xF0, 0x8A, 0x7E),
};

pub fn palette(ui: &egui::Ui) -> &'static Palette {
    if ui.visuals().dark_mode { &DARK } else { &LIGHT }
}

pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}

pub fn apply(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let fallback = fonts.families[&FontFamily::Proportional].clone();
    let windows = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".to_owned());
    let mut load = |name: &str, file: &str| {
        let mut family = fallback.clone();
        if let Ok(bytes) = std::fs::read(format!(r"{windows}\Fonts\{file}")) {
            fonts.font_data.insert(name.to_owned(), Arc::new(FontData::from_owned(bytes)));
            family.insert(0, name.to_owned());
        }
        family
    };
    let (regular, bold) = (load("segoe", "segoeui.ttf"), load("segoe-semibold", "seguisb.ttf"));
    fonts.families.insert(FontFamily::Proportional, regular);
    fonts.families.insert(FontFamily::Name("semibold".into()), bold);
    ctx.set_fonts(fonts);

    for (theme, p, base) in [(Theme::Light, &LIGHT, Visuals::light()), (Theme::Dark, &DARK, Visuals::dark())] {
        ctx.set_visuals_of(theme, visuals(p, base));
    }
    ctx.all_styles_mut(|style| {
        style.text_styles.insert(TextStyle::Body, FontId::proportional(14.0));
        style.text_styles.insert(TextStyle::Button, FontId::proportional(14.0));
        style.text_styles.insert(TextStyle::Small, FontId::proportional(12.5));
        style.text_styles.insert(TextStyle::Heading, semibold(22.0));
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(12.0, 6.0);
        style.spacing.interact_size.y = 30.0;
        style.spacing.icon_width = 18.0;
        style.interaction.selectable_labels = false;
    });
}

fn visuals(p: &Palette, mut v: Visuals) -> Visuals {
    v.panel_fill = p.page;
    v.window_fill = p.card;
    v.window_stroke = Stroke::new(1.0, p.line);
    v.extreme_bg_color = p.line;
    v.hyperlink_color = p.accent;
    v.selection.bg_fill = p.accent;
    v.selection.stroke = Stroke::new(1.0, p.on_accent);
    let w = &mut v.widgets;
    for state in [&mut w.noninteractive, &mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
        state.corner_radius = CornerRadius::same(6);
        state.fg_stroke = Stroke::new(1.0, p.text);
        state.bg_stroke = Stroke::new(1.0, p.line);
        state.bg_fill = p.card;
        state.weak_bg_fill = p.card;
        state.expansion = 0.0;
    }
    for state in [&mut w.hovered, &mut w.active, &mut w.open] {
        state.bg_stroke = Stroke::new(1.0, p.accent);
    }
    // The tick of a ticked checkbox
    for state in [&mut w.inactive, &mut w.hovered, &mut w.active] {
        state.fg_stroke = Stroke::new(1.6, p.text);
    }
    v
}

/// A disc, drawn here so the program needs no image files.
pub fn icon() -> egui::IconData {
    const SIZE: usize = 64;
    let mut rgba = Vec::with_capacity(SIZE * SIZE * 4);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let r = (x as f32 - 31.5).hypot(y as f32 - 31.5);
            let cover = |edge: f32| (edge - r + 0.5).clamp(0.0, 1.0);
            let ring = if (10.0..14.0).contains(&r) { [0xD9, 0xF1, 0xF3] } else { [0x0B, 0x8A, 0x96] };
            rgba.extend(ring);
            rgba.push(((cover(30.0) - cover(6.0)) * 255.0) as u8);
        }
    }
    egui::IconData { rgba, width: SIZE as u32, height: SIZE as u32 }
}
