//! Dock flutuante de voz exibido no chat enquanto há uma chamada conectada.

use egui::{RichText, Stroke};
use egui_phosphor::regular as icon;

use super::{
    theme::*,
    widgets::{self, Tone},
};
use crate::{app::Concord, state::View};

pub fn show(ui: &mut egui::Ui, app: &mut Concord) {
    let Some(channel) = app.model.voice_channel.clone() else {
        return;
    };
    let count = app.model.users_in_call().len();
    let muted = app.model.me.as_ref().is_some_and(|m| m.is_muted);
    let deafened = app.model.me.as_ref().is_some_and(|m| m.is_deafened);

    egui::Area::new(ui.scope_id().with("voice_dock"))
        .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-24.0, -96.0))
        .order(egui::Order::Foreground)
        .show(ui.ctx(), |ui| {
            egui::Frame::new()
                .fill(alpha(SURFACE, 0.92))
                .stroke(Stroke::new(1.0, alpha(SECONDARY, 0.3)))
                .corner_radius(12)
                .inner_margin(egui::Margin::symmetric(16, 10))
                .shadow(egui::Shadow {
                    offset: [0, 4],
                    blur: 20,
                    spread: 0,
                    color: alpha(egui::Color32::BLACK, 0.5),
                })
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        widgets::dot(ui, SECONDARY, 10.0);
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            ui.label(
                                RichText::new("VOZ CONECTADA")
                                    .size(10.0)
                                    .strong()
                                    .color(SECONDARY)
                                    .extra_letter_spacing(1.2),
                            );
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                ui.label(RichText::new(&channel.name).size(12.0).strong());
                                ui.label(
                                    RichText::new(format!("({count} na call)"))
                                        .size(12.0)
                                        .color(ON_SURFACE_VARIANT),
                                );
                            });
                        });
                        ui.add_space(8.0);
                        ui.separator();
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let (glyph, tone, tip) = if muted {
                            (icon::MICROPHONE_SLASH, Tone::Danger, "Desmutar Microfone")
                        } else {
                            (icon::MICROPHONE, Tone::Neutral, "Mutar Microfone")
                        };
                        if widgets::icon_button(ui, glyph, 28.0, tone, tip).clicked() {
                            app.toggle_mute();
                        }
                        let (tone, tip) = if deafened {
                            (Tone::Danger, "Ativar Som")
                        } else {
                            (Tone::Neutral, "Desativar Som")
                        };
                        if widgets::icon_button(ui, icon::HEADPHONES, 28.0, tone, tip).clicked() {
                            app.toggle_deafen();
                        }
                        let label = format!("{}  Ver Chamada", icon::ARROWS_OUT);
                        if widgets::text_button(ui, &label, Tone::Accent, true)
                            .on_hover_text("Ver Chamada e Transmissões")
                            .clicked()
                        {
                            app.model.view = View::Call;
                        }
                        if widgets::icon_button(
                            ui,
                            icon::PHONE_DISCONNECT,
                            28.0,
                            Tone::Danger,
                            "Desconectar",
                        )
                        .clicked()
                        {
                            app.leave_voice();
                        }
                    });
                });
        });
}
