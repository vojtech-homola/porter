//! Porter's visual style: palette, spacing, text sizes, and the platform UI font.
use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Shadow,
    Stroke, TextStyle, Theme, vec2,
};
use porter::config::ThemeMode;
use std::{path::PathBuf, sync::Arc};

/// Colors that egui's visuals don't name.
pub struct Palette {
    pub accent: Color32,
    /// Accent-colored text on a tinted background.
    pub accent_text: Color32,
    pub on_accent: Color32,
    pub card: Color32,
    pub card_stroke: Color32,
    pub success: Color32,
    pub warning: Color32,
    pub error: Color32,
}
pub fn palette(ui: &egui::Ui) -> Palette {
    palette_for(ui.visuals().dark_mode)
}
fn palette_for(dark: bool) -> Palette {
    if dark {
        Palette {
            accent: Color32::from_rgb(64, 128, 240),
            accent_text: Color32::from_rgb(132, 178, 255),
            on_accent: Color32::WHITE,
            card: Color32::from_rgb(32, 34, 39),
            card_stroke: Color32::from_rgb(44, 47, 54),
            success: Color32::from_rgb(78, 205, 128),
            warning: Color32::from_rgb(236, 178, 70),
            error: Color32::from_rgb(250, 118, 118),
        }
    } else {
        Palette {
            accent: Color32::from_rgb(37, 99, 235),
            accent_text: Color32::from_rgb(29, 84, 210),
            on_accent: Color32::WHITE,
            card: Color32::WHITE,
            card_stroke: Color32::from_rgb(222, 225, 231),
            success: Color32::from_rgb(22, 128, 62),
            warning: Color32::from_rgb(176, 100, 0),
            error: Color32::from_rgb(190, 32, 32),
        }
    }
}

/// Applies the saved theme choice; cheap enough to call every frame.
pub fn set_mode(ctx: &egui::Context, mode: ThemeMode) {
    let preference = match mode {
        ThemeMode::System => egui::ThemePreference::System,
        ThemeMode::Light => egui::ThemePreference::Light,
        ThemeMode::Dark => egui::ThemePreference::Dark,
    };
    if ctx.options(|o| o.theme_preference) != preference {
        ctx.set_theme(preference);
    }
}

pub fn apply(ctx: &egui::Context) {
    load_system_font(ctx);
    for theme in [Theme::Dark, Theme::Light] {
        ctx.style_mut_of(theme, |style| {
            let dark = theme == Theme::Dark;
            let p = palette_for(dark);
            let rgb = |(r, g, b): (u8, u8, u8)| Color32::from_rgb(r, g, b);
            let [
                panel,
                text,
                strong,
                line,
                widget,
                hover,
                press,
                field,
                stripe,
            ] = if dark {
                [
                    (22, 23, 27),
                    (214, 217, 223),
                    (246, 247, 250),
                    (48, 51, 58),
                    (46, 49, 56),
                    (57, 61, 70),
                    (68, 73, 83),
                    (21, 22, 26),
                    (37, 39, 45),
                ]
            } else {
                [
                    (244, 245, 248),
                    (40, 43, 50),
                    (10, 12, 16),
                    (222, 225, 231),
                    (235, 237, 241),
                    (224, 227, 233),
                    (210, 214, 222),
                    (244, 245, 248),
                    (248, 249, 251),
                ]
            }
            .map(rgb);

            style.text_styles = [
                (TextStyle::Small, FontId::proportional(11.0)),
                (TextStyle::Body, FontId::proportional(13.5)),
                (TextStyle::Button, FontId::proportional(13.5)),
                (TextStyle::Heading, FontId::proportional(19.0)),
                (TextStyle::Monospace, FontId::monospace(12.5)),
            ]
            .into();

            let s = &mut style.spacing;
            s.item_spacing = vec2(8.0, 6.0);
            s.button_padding = vec2(10.0, 4.0);
            s.interact_size.y = 24.0;
            s.window_margin = Margin::same(16);
            s.menu_margin = Margin::same(6);

            let v = &mut style.visuals;
            v.panel_fill = panel;
            v.window_fill = p.card;
            v.window_stroke = Stroke::new(1.0, p.card_stroke);
            v.window_corner_radius = CornerRadius::same(12);
            v.menu_corner_radius = CornerRadius::same(8);
            v.window_shadow = Shadow {
                offset: [0, 8],
                blur: 28,
                spread: 0,
                color: Color32::from_black_alpha(if dark { 130 } else { 40 }),
            };
            v.popup_shadow = Shadow {
                offset: [0, 4],
                blur: 12,
                spread: 0,
                color: Color32::from_black_alpha(if dark { 110 } else { 30 }),
            };
            v.extreme_bg_color = field;
            v.text_edit_bg_color = Some(field);
            v.code.bg_color = field;
            v.faint_bg_color = stripe;
            v.hyperlink_color = p.accent;
            v.warn_fg_color = p.warning;
            v.error_fg_color = p.error;
            v.selection.bg_fill = if dark {
                rgb((40, 72, 130))
            } else {
                rgb((214, 228, 253))
            };
            v.selection.stroke = Stroke::new(1.0, p.accent);

            let radius = CornerRadius::same(6);
            let w = &mut v.widgets;
            for (state, fill, fg) in [
                (&mut w.noninteractive, panel, text),
                (&mut w.inactive, widget, text),
                (&mut w.hovered, hover, strong),
                (&mut w.active, press, strong),
                // Also the title bar of the focused window.
                (&mut w.open, stripe, strong),
            ] {
                state.bg_fill = fill;
                state.weak_bg_fill = fill;
                state.fg_stroke = Stroke::new(1.0, fg);
                state.corner_radius = radius;
                state.expansion = 0.0;
            }
            w.noninteractive.bg_stroke = Stroke::new(1.0, line);
            w.inactive.bg_stroke = if dark {
                Stroke::NONE
            } else {
                Stroke::new(1.0, line)
            };
            w.hovered.bg_stroke = Stroke::new(1.0, if dark { press } else { rgb((190, 195, 205)) });
            w.active.bg_stroke = Stroke::new(1.0, p.accent);
            w.open.bg_stroke = Stroke::new(1.0, line);
        });
    }
}

/// Uses the platform UI font when present; egui's bundled fonts stay as fallbacks for symbols.
fn load_system_font(ctx: &egui::Context) {
    let Some(bytes) = system_font_path().and_then(|path| std::fs::read(path).ok()) else {
        return;
    };
    let mut fonts = FontDefinitions::default();
    fonts
        .font_data
        .insert("system-ui".into(), Arc::new(FontData::from_owned(bytes)));
    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, "system-ui".into());
    ctx.set_fonts(fonts);
}
fn system_font_path() -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        Some("/System/Library/Fonts/SFNS.ttf".into())
    } else if cfg!(windows) {
        let windows = std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into());
        Some(PathBuf::from(windows).join("Fonts").join("segoeui.ttf"))
    } else {
        None
    }
}

/// The filled button for a dialog's or window's main action.
pub fn primary<'a>(ui: &egui::Ui, text: &str) -> egui::Button<'a> {
    let p = palette(ui);
    egui::Button::new(egui::RichText::new(text).color(p.on_accent)).fill(p.accent)
}

/// The filled button for an action that discards data.
pub fn danger<'a>(ui: &egui::Ui, text: &str) -> egui::Button<'a> {
    let fill = if ui.visuals().dark_mode {
        Color32::from_rgb(196, 58, 58)
    } else {
        Color32::from_rgb(190, 32, 32)
    };
    egui::Button::new(egui::RichText::new(text).color(Color32::WHITE)).fill(fill)
}

/// A checkbox with tighter corners; the button radius makes a small box look like a radio.
pub fn checkbox(ui: &mut egui::Ui, enabled: bool, value: &mut bool, text: &str) -> egui::Response {
    ui.scope(|ui| {
        let w = &mut ui.style_mut().visuals.widgets;
        for state in [&mut w.inactive, &mut w.hovered, &mut w.active] {
            state.corner_radius = CornerRadius::same(3);
        }
        ui.add_enabled(enabled, egui::Checkbox::new(value, text))
    })
    .inner
}

/// A rounded, tinted message box for errors and warnings.
pub fn banner(ui: &mut egui::Ui, color: Color32, contents: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(color.gamma_multiply(0.12))
        .stroke(Stroke::new(1.0, color.gamma_multiply(0.45)))
        .corner_radius(8)
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.style_mut().visuals.override_text_color = Some(color);
            contents(ui);
        });
}
