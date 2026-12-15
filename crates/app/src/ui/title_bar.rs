//! Barra de título própria (a janela não tem moldura do sistema) e o banner de versão nova.

use egui::{FontId, RichText, Sense, ViewportCommand, vec2};
use egui_phosphor::regular as icon;

use super::{theme::*, widgets};
use crate::app::Concord;

const LOGO_PNG: &[u8] = include_bytes!("../../assets/app-icon.png");

pub fn show(ui: &mut egui::Ui, app: &mut Concord) {
    egui::Panel::top("title_bar")
        .exact_size(28.0)
        .frame(
            egui::Frame::new()
                .fill(SURFACE_LOWEST)
                .inner_margin(egui::Margin::symmetric(10, 0)),
        )
        .show_separator_line(false)
        .show(ui, |ui| {
            let rect = ui.max_rect();
            // Área de arrastar a janela (atrás dos botões)
            let drag = ui.interact(rect, ui.scope_id().with("drag"), Sense::click_and_drag());
            if drag.drag_started() {
                ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
            }
            if drag.double_clicked() {
                toggle_maximized(ui.ctx());
            }
            ui.painter().line_segment(
                [
                    rect.left_bottom() - vec2(10.0, 0.0),
                    rect.right_bottom() + vec2(10.0, 0.0),
                ],
                egui::Stroke::new(1.0, alpha(OUTLINE_VARIANT, 0.4)),
            );

            ui.horizontal_centered(|ui| {
                ui.add(
                    egui::Image::from_bytes("bytes://app-icon.png", LOGO_PNG)
                        .fit_to_exact_size(vec2(16.0, 16.0)),
                );
                ui.label(
                    RichText::new("CONCORD")
                        .color(PRIMARY)
                        .strong()
                        .size(13.0)
                        .extra_letter_spacing(2.0),
                );
                ui.label(
                    RichText::new("// VOZ IA & TRANSMISSÃO")
                        .color(alpha(ON_SURFACE_VARIANT, 0.6))
                        .size(10.0)
                        .extra_letter_spacing(1.0),
                );

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    if window_button(
                        ui,
                        icon::X,
                        ERROR,
                        "Fechar (continua na área de notificação)",
                    )
                    .clicked()
                    {
                        ui.ctx().send_viewport_cmd(ViewportCommand::Close);
                    }
                    if window_button(ui, icon::SQUARE, SURFACE_HIGH, "Maximizar").clicked() {
                        toggle_maximized(ui.ctx());
                    }
                    if window_button(ui, icon::MINUS, SURFACE_HIGH, "Minimizar").clicked() {
                        ui.ctx().send_viewport_cmd(ViewportCommand::Minimized(true));
                    }
                });
            });
        });
    let _ = app;
}

fn toggle_maximized(ctx: &egui::Context) {
    let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
    ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
}

fn window_button(
    ui: &mut egui::Ui,
    glyph: &str,
    hover_bg: egui::Color32,
    tooltip: &str,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(32.0, 28.0), Sense::click());
    let hovered = resp.hovered();
    if hovered {
        ui.painter().rect_filled(rect, 0, hover_bg);
    }
    let fg = if hovered && hover_bg == ERROR {
        ON_ERROR
    } else if hovered {
        ON_SURFACE
    } else {
        ON_SURFACE_VARIANT
    };
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        glyph,
        FontId::proportional(13.0),
        fg,
    );
    resp.on_hover_text(tooltip)
}

/// Aviso de versão nova publicada no servidor
pub fn update_banner(ui: &mut egui::Ui, app: &mut Concord) {
    let Some(update) = app.model.update.clone() else {
        return;
    };
    egui::Panel::top("update_banner")
        .frame(
            egui::Frame::new()
                .fill(SURFACE)
                .stroke(egui::Stroke::new(1.0, alpha(PRIMARY, 0.5)))
                .inner_margin(egui::Margin::symmetric(14, 6)),
        )
        .show_separator_line(false)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                egui::Frame::new()
                    .fill(PRIMARY_CONTAINER)
                    .corner_radius(4)
                    .inner_margin(egui::Margin::symmetric(8, 2))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(format!("NOVA VERSÃO v{}", update.version))
                                .color(ON_PRIMARY_CONTAINER)
                                .size(10.0)
                                .strong(),
                        );
                    });
                widgets::truncated(ui, RichText::new(&update.notes).size(12.0));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    use crate::app::UpdatePhase;
                    match app.updating.clone() {
                        Some(UpdatePhase::Downloading(p)) => {
                            ui.add(
                                egui::ProgressBar::new(p)
                                    .desired_width(160.0)
                                    .text(format!("Baixando {:.0}%", p * 100.0)),
                            );
                        }
                        // Sem como se trocar sozinho (ou se a troca falhou): página de download
                        phase if !app.can_self_update || phase.is_some() => {
                            if widgets::text_button(
                                ui,
                                "Baixar a nova versão",
                                widgets::Tone::Accent,
                                true,
                            )
                            .clicked()
                                && let Ok(url) = crate::net::socketio::http_url(&app.server)
                            {
                                ui.ctx().open_url(egui::OpenUrl::new_tab(url.as_str()));
                            }
                        }
                        _ => {
                            if widgets::text_button(
                                ui,
                                "Atualizar agora",
                                widgets::Tone::Accent,
                                true,
                            )
                            .clicked()
                            {
                                app.start_update();
                            }
                        }
                    }
                });
            });
        });
}
