//! Peças reutilizadas: botões de ícone, avatares, rótulos.

use egui::{
    Color32, CornerRadius, FontId, Rect, Response, RichText, Sense, Stroke, Ui, Vec2, pos2, vec2,
};

use super::theme::*;
use crate::images::ImageCache;

/// Estilo de um botão de ícone quadrado
#[derive(Clone, Copy)]
pub enum Tone {
    /// Cinza que acende no hover
    Neutral,
    /// Vermelho (mutado, sair)
    Danger,
    /// Ciano (ação positiva)
    Accent,
    /// Rosa (primário)
    Primary,
}

/// Botão quadrado com um ícone Phosphor
pub fn icon_button(ui: &mut Ui, icon: &str, size: f32, tone: Tone, tooltip: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    let hovered = resp.hovered();
    let (bg, fg) = match (tone, hovered) {
        (Tone::Neutral, false) => (SURFACE_HIGH, ON_SURFACE_VARIANT),
        (Tone::Neutral, true) => (SURFACE_HIGHEST, ON_SURFACE),
        (Tone::Danger, false) => (alpha(ERROR_CONTAINER, 0.6), ERROR),
        (Tone::Danger, true) => (ERROR_CONTAINER, ERROR),
        (Tone::Accent, false) => (alpha(SECONDARY_CONTAINER, 0.4), SECONDARY),
        (Tone::Accent, true) => (SECONDARY_CONTAINER, SECONDARY),
        (Tone::Primary, false) => (PRIMARY, ON_PRIMARY),
        (Tone::Primary, true) => (PRIMARY_CONTAINER, ON_PRIMARY_CONTAINER),
    };
    ui.painter().rect_filled(rect, CornerRadius::same(8), bg);
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        icon,
        FontId::proportional(size * 0.55),
        fg,
    );
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.on_hover_text(tooltip)
}

/// Ícone sem fundo (só muda de cor no hover)
pub fn flat_icon(
    ui: &mut Ui,
    icon: &str,
    size: f32,
    color: Color32,
    hover: Color32,
    tooltip: &str,
) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size + 4.0), Sense::click());
    let c = if resp.hovered() { hover } else { color };
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        icon,
        FontId::proportional(size),
        c,
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.on_hover_text(tooltip)
}

/// Botão retangular com texto (e ícone opcional)
pub fn text_button(ui: &mut Ui, label: &str, tone: Tone, enabled: bool) -> Response {
    let font = FontId::proportional(13.0);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), font.clone(), Color32::WHITE);
    let size = vec2(galley.size().x + 28.0, 32.0);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    let hovered = enabled && resp.hovered();
    let (bg, fg) = if !enabled {
        (SURFACE_HIGH, alpha(ON_SURFACE_VARIANT, 0.5))
    } else {
        match (tone, hovered) {
            (Tone::Primary, false) => (PRIMARY, ON_PRIMARY),
            (Tone::Primary, true) => (PRIMARY_CONTAINER, ON_PRIMARY_CONTAINER),
            (Tone::Accent, false) => (alpha(SECONDARY_CONTAINER, 0.4), SECONDARY),
            (Tone::Accent, true) => (SECONDARY_CONTAINER, SECONDARY),
            (Tone::Danger, false) => (alpha(ERROR_CONTAINER, 0.6), ERROR),
            (Tone::Danger, true) => (ERROR_CONTAINER, ERROR),
            (Tone::Neutral, false) => (Color32::TRANSPARENT, ON_SURFACE_VARIANT),
            (Tone::Neutral, true) => (SURFACE_HIGH, ON_SURFACE),
        }
    };
    ui.painter().rect_filled(rect, CornerRadius::same(8), bg);
    if hovered && matches!(tone, Tone::Primary) {
        glow(ui, rect, PRIMARY, 8);
    }
    ui.painter()
        .text(rect.center(), egui::Align2::CENTER_CENTER, label, font, fg);
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// Brilho neon em volta de um retângulo
pub fn glow(ui: &Ui, rect: Rect, color: Color32, radius: u8) {
    for i in 1..=4 {
        let grow = i as f32 * 2.0;
        ui.painter().rect_stroke(
            rect.expand(grow),
            CornerRadius::same(radius.saturating_add(grow as u8)),
            Stroke::new(2.0, alpha(color, 0.12 / i as f32 * 2.0)),
            egui::StrokeKind::Outside,
        );
    }
}

/// Rótulo pequeno em caixa alta (títulos de seção)
pub fn section_label(text: &str) -> RichText {
    RichText::new(text.to_uppercase())
        .size(10.0)
        .strong()
        .color(alpha(ON_SURFACE_VARIANT, 0.85))
        .extra_letter_spacing(1.2)
}

pub struct AvatarSpec<'a> {
    pub nickname: &'a str,
    pub color: &'a str,
    pub image: Option<&'a str>,
}

/// Avatar com foto ou inicial sobre a cor do usuário. `round` = círculo.
pub fn avatar(
    ui: &mut Ui,
    images: &mut ImageCache,
    spec: &AvatarSpec,
    size: f32,
    round: bool,
) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    paint_avatar(ui, images, spec, rect, round);
    resp
}

pub fn paint_avatar(ui: &Ui, images: &mut ImageCache, spec: &AvatarSpec, rect: Rect, round: bool) {
    let radius = if round {
        CornerRadius::same((rect.width() / 2.0).min(255.0) as u8)
    } else {
        CornerRadius::same((rect.width() * 0.22) as u8)
    };
    let texture = spec
        .image
        .filter(|s| !s.is_empty())
        .and_then(|url| images.get(ui.ctx(), url));
    match texture {
        Some(tex) => {
            egui::Image::new((tex.id(), rect.size()))
                .corner_radius(radius)
                .paint_at(ui, rect);
        }
        None => {
            ui.painter()
                .rect_filled(rect, radius, parse_hex(spec.color));
            let initial = spec
                .nickname
                .chars()
                .next()
                .map(|c| c.to_uppercase().to_string())
                .unwrap_or_else(|| "U".into());
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                initial,
                FontId::proportional(rect.height() * 0.45),
                ON_SURFACE,
            );
        }
    }
}

/// Anel de quem está falando
pub fn speaking_ring(ui: &Ui, rect: Rect, round: bool) {
    let radius = if round {
        CornerRadius::same((rect.width() / 2.0 + 2.0).min(255.0) as u8)
    } else {
        CornerRadius::same((rect.width() * 0.22 + 2.0) as u8)
    };
    ui.painter().rect_stroke(
        rect.expand(2.0),
        radius,
        Stroke::new(2.0, SECONDARY),
        egui::StrokeKind::Outside,
    );
    ui.painter().rect_stroke(
        rect.expand(4.0),
        radius,
        Stroke::new(3.0, alpha(SECONDARY, 0.25)),
        egui::StrokeKind::Outside,
    );
}

/// Pontinho de status
pub fn dot(ui: &mut Ui, color: Color32, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    ui.painter().circle_filled(rect.center(), size / 2.0, color);
}

/// Texto que corta com "…" se não couber
pub fn truncated(ui: &mut Ui, text: RichText) -> Response {
    ui.add(egui::Label::new(text).truncate())
}

/// Separador horizontal fino com largura fixa
pub fn short_rule(ui: &mut Ui, width: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(width, 1.0), Sense::hover());
    ui.painter().line_segment(
        [
            pos2(rect.left(), rect.center().y),
            pos2(rect.right(), rect.center().y),
        ],
        Stroke::new(1.0, alpha(OUTLINE_VARIANT, 0.5)),
    );
}

/// Campo de texto no estilo do app (fundo escuro, linha embaixo)
pub fn text_field(ui: &mut Ui, value: &mut String, hint: &str, max_chars: usize) -> Response {
    let resp = egui::Frame::new()
        .fill(SURFACE_LOWEST)
        .corner_radius(CornerRadius {
            nw: 6,
            ne: 6,
            sw: 0,
            se: 0,
        })
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.add(
                egui::TextEdit::singleline(value)
                    .hint_text(RichText::new(hint).color(alpha(ON_SURFACE_VARIANT, 0.5)))
                    .char_limit(max_chars)
                    .frame(egui::Frame::NONE)
                    .desired_width(f32::INFINITY),
            )
        });
    let inner = resp.inner;
    let rect = resp.response.rect;
    let color = if inner.has_focus() {
        PRIMARY
    } else {
        OUTLINE_VARIANT
    };
    ui.painter().line_segment(
        [rect.left_bottom(), rect.right_bottom()],
        Stroke::new(2.0, color),
    );
    inner
}
