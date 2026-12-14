//! Design system "Neon Tokyo" (mesmas cores do tailwind.config.js do app Electron).

use egui::{Color32, CornerRadius, FontFamily, FontId, Stroke, TextStyle, Visuals};

pub const BACKGROUND: Color32 = Color32::from_rgb(0x0a, 0x0a, 0x12);
pub const SURFACE_LOWEST: Color32 = Color32::from_rgb(0x0a, 0x0a, 0x12);
pub const SURFACE_LOW: Color32 = Color32::from_rgb(0x11, 0x11, 0x18);
pub const SURFACE: Color32 = Color32::from_rgb(0x14, 0x14, 0x22);
pub const SURFACE_HIGH: Color32 = Color32::from_rgb(0x1e, 0x1e, 0x30);
pub const SURFACE_HIGHEST: Color32 = Color32::from_rgb(0x28, 0x28, 0x3e);
pub const PRIMARY: Color32 = Color32::from_rgb(0xff, 0x2d, 0x78);
pub const PRIMARY_CONTAINER: Color32 = Color32::from_rgb(0xb3, 0x00, 0x4e);
pub const ON_PRIMARY: Color32 = Color32::from_rgb(0x1a, 0x00, 0x10);
pub const ON_PRIMARY_CONTAINER: Color32 = Color32::from_rgb(0xff, 0xe0, 0xec);
pub const SECONDARY: Color32 = Color32::from_rgb(0x00, 0xff, 0xcc);
pub const SECONDARY_CONTAINER: Color32 = Color32::from_rgb(0x00, 0x4d, 0x3d);
pub const SECONDARY_DIM: Color32 = Color32::from_rgb(0x00, 0xe6, 0xb8);
pub const TERTIARY: Color32 = Color32::from_rgb(0xff, 0xe0, 0x4a);
pub const ERROR: Color32 = Color32::from_rgb(0xff, 0x44, 0x44);
pub const ERROR_CONTAINER: Color32 = Color32::from_rgb(0x3d, 0x0f, 0x0f);
pub const ON_ERROR: Color32 = Color32::from_rgb(0x1a, 0x00, 0x00);
pub const ON_ERROR_CONTAINER: Color32 = Color32::from_rgb(0xff, 0xa0, 0xa0);
pub const ON_SURFACE: Color32 = Color32::from_rgb(0xe8, 0xe0, 0xf0);
pub const ON_SURFACE_VARIANT: Color32 = Color32::from_rgb(0xa0, 0x98, 0xb0);
pub const OUTLINE_VARIANT: Color32 = Color32::from_rgb(0x30, 0x28, 0x40);

/// Cor com transparência (como `bg-primary/30` no Tailwind)
pub fn alpha(c: Color32, a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (a.clamp(0.0, 1.0) * 255.0) as u8)
}

/// Cor de um avatar vinda do servidor ("#5865F2")
pub fn parse_hex(hex: &str) -> Color32 {
    let h = hex.trim_start_matches('#');
    if h.len() == 6
        && let Ok(v) = u32::from_str_radix(h, 16)
    {
        return Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8);
    }
    PRIMARY_CONTAINER
}

pub fn install(ctx: &egui::Context) {
    egui_extras::install_image_loaders(ctx);
    let mut fonts = egui::FontDefinitions::default();
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    ctx.set_fonts(fonts);

    ctx.all_styles_mut(|style| {
        style.text_styles = [
            (
                TextStyle::Small,
                FontId::new(10.5, FontFamily::Proportional),
            ),
            (TextStyle::Body, FontId::new(13.5, FontFamily::Proportional)),
            (
                TextStyle::Button,
                FontId::new(13.0, FontFamily::Proportional),
            ),
            (
                TextStyle::Heading,
                FontId::new(20.0, FontFamily::Proportional),
            ),
            (
                TextStyle::Monospace,
                FontId::new(12.5, FontFamily::Monospace),
            ),
        ]
        .into();
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(10.0, 5.0);
        style.spacing.scroll.bar_width = 6.0;
        style.interaction.selectable_labels = false;

        let mut v = Visuals::dark();
        v.panel_fill = BACKGROUND;
        v.window_fill = SURFACE;
        v.extreme_bg_color = SURFACE_LOWEST;
        v.faint_bg_color = SURFACE_LOW;
        v.override_text_color = Some(ON_SURFACE);
        v.hyperlink_color = SECONDARY;
        v.selection.bg_fill = alpha(PRIMARY, 0.45);
        v.selection.stroke = Stroke::new(1.0, PRIMARY);
        v.window_stroke = Stroke::new(1.0, alpha(PRIMARY, 0.3));
        v.window_corner_radius = CornerRadius::same(12);
        v.text_cursor.stroke = Stroke::new(2.0, PRIMARY);

        let w = &mut v.widgets;
        w.noninteractive.bg_fill = SURFACE;
        w.noninteractive.bg_stroke = Stroke::new(1.0, alpha(OUTLINE_VARIANT, 0.6));
        w.noninteractive.fg_stroke = Stroke::new(1.0, ON_SURFACE_VARIANT);
        w.inactive.bg_fill = SURFACE_HIGH;
        w.inactive.weak_bg_fill = SURFACE_HIGH;
        w.inactive.bg_stroke = Stroke::NONE;
        w.inactive.fg_stroke = Stroke::new(1.0, ON_SURFACE_VARIANT);
        w.inactive.corner_radius = CornerRadius::same(8);
        w.hovered.bg_fill = SURFACE_HIGHEST;
        w.hovered.weak_bg_fill = SURFACE_HIGHEST;
        w.hovered.bg_stroke = Stroke::new(1.0, alpha(PRIMARY, 0.4));
        w.hovered.fg_stroke = Stroke::new(1.0, ON_SURFACE);
        w.hovered.corner_radius = CornerRadius::same(8);
        w.active.bg_fill = PRIMARY_CONTAINER;
        w.active.weak_bg_fill = PRIMARY_CONTAINER;
        w.active.fg_stroke = Stroke::new(1.0, ON_PRIMARY_CONTAINER);
        w.active.corner_radius = CornerRadius::same(8);
        w.open = w.hovered;
        style.visuals = v;
    });
}
