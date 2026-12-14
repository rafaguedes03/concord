//! Coluna da esquerda: logo, servidor conectado e status da conexão.

use egui::{CornerRadius, FontId, RichText, Sense, Stroke, vec2};
use egui_phosphor::regular as icon;

use super::{theme::*, widgets};
use crate::app::Concord;

const LOGO_PNG: &[u8] = include_bytes!("../../assets/logo-mark.png");

pub fn show(ui: &mut egui::Ui, app: &mut Concord) {
    let connected = app.model.connected;
    egui::Panel::left("server_sidebar")
        .exact_size(80.0)
        .resizable(false)
        .show_separator_line(false)
        .frame(
            egui::Frame::new()
                .fill(SURFACE_LOWEST)
                .inner_margin(egui::Margin::symmetric(0, 16)),
        )
        .show(ui, |ui| {
            let full = ui.max_rect();
            ui.painter().line_segment(
                [full.right_top(), full.right_bottom()],
                Stroke::new(1.0, alpha(OUTLINE_VARIANT, 0.4)),
            );
            ui.vertical_centered(|ui| {
                ui.spacing_mut().item_spacing.y = 12.0;

                // Logo
                let (rect, _) = ui.allocate_exact_size(vec2(48.0, 48.0), Sense::hover());
                ui.painter()
                    .rect_filled(rect, CornerRadius::same(12), SURFACE_HIGH);
                widgets::glow(ui, rect, PRIMARY, 12);
                egui::Image::from_bytes("bytes://logo-mark.png", LOGO_PNG)
                    .paint_at(ui, rect.shrink(6.0));
                ui.painter().rect_filled(
                    egui::Rect::from_center_size(
                        egui::pos2(rect.left() - 13.0, rect.center().y),
                        vec2(6.0, 24.0),
                    ),
                    CornerRadius {
                        nw: 0,
                        sw: 0,
                        ne: 4,
                        se: 4,
                    },
                    PRIMARY,
                );

                widgets::short_rule(ui, 32.0);

                // Servidor conectado
                let tooltip = format!("Servidor: {} (clique para alterar)", app.server);
                let (rect, resp) = ui.allocate_exact_size(vec2(48.0, 48.0), Sense::click());
                let (bg, fg, radius) = if connected {
                    (SECONDARY_CONTAINER, ON_SURFACE, 12)
                } else if resp.hovered() {
                    (SURFACE_HIGHEST, ON_SURFACE, 24)
                } else {
                    (SURFACE, ON_SURFACE_VARIANT, 24)
                };
                ui.painter()
                    .rect_filled(rect, CornerRadius::same(radius), bg);
                if connected {
                    widgets::glow(ui, rect, SECONDARY, 12);
                }
                ui.painter().text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    icon::HARD_DRIVES,
                    FontId::proportional(20.0),
                    fg,
                );
                let status = if connected { SECONDARY } else { ERROR };
                ui.painter().circle_filled(
                    rect.right_bottom() - vec2(3.0, 3.0),
                    7.0,
                    SURFACE_LOWEST,
                );
                ui.painter()
                    .circle_filled(rect.right_bottom() - vec2(3.0, 3.0), 5.0, status);
                if resp.on_hover_text(tooltip).clicked() {
                    app.ui.open_connect(&app.settings);
                }

                widgets::short_rule(ui, 32.0);

                // Mudar servidor ou apelido
                let (rect, resp) = ui.allocate_exact_size(vec2(48.0, 48.0), Sense::click());
                let (bg, fg) = if resp.hovered() {
                    (PRIMARY_CONTAINER, ON_PRIMARY_CONTAINER)
                } else {
                    (SURFACE, PRIMARY)
                };
                ui.painter().circle_filled(rect.center(), 24.0, bg);
                ui.painter().text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    icon::PLUS,
                    FontId::proportional(22.0),
                    fg,
                );
                if resp.on_hover_text("Mudar Servidor ou Apelido").clicked() {
                    app.ui.open_connect(&app.settings);
                }
            });

            // Rodapé: ONLINE / OFFLINE
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                let (rect, resp) = ui.allocate_exact_size(vec2(48.0, 44.0), Sense::click());
                let bg = if resp.hovered() {
                    SURFACE_HIGH
                } else {
                    SURFACE
                };
                ui.painter().rect_filled(rect, CornerRadius::same(12), bg);
                let (glyph, color, text) = if connected {
                    (icon::WIFI_HIGH, SECONDARY, "ONLINE")
                } else {
                    (icon::WIFI_SLASH, ERROR, "OFFLINE")
                };
                ui.painter().text(
                    rect.center_top() + vec2(0.0, 14.0),
                    egui::Align2::CENTER_CENTER,
                    glyph,
                    FontId::proportional(16.0),
                    color,
                );
                ui.painter().text(
                    rect.center_bottom() - vec2(0.0, 11.0),
                    egui::Align2::CENTER_CENTER,
                    text,
                    FontId::proportional(9.0),
                    color,
                );
                let tip = if connected {
                    format!("Conectado a {}", app.server)
                } else {
                    "Desconectado".to_string()
                };
                if resp.on_hover_text(RichText::new(tip)).clicked() {
                    app.ui.open_connect(&app.settings);
                }
            });
        });
}
