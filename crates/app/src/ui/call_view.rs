//! Tela da chamada: participantes em grade e controles da call.
//! (Vídeo, câmera e transmissão entram na fase de vídeo.)

use egui::{CornerRadius, RichText, Sense, Stroke, vec2};
use egui_phosphor::regular as icon;

use super::{
    theme::*,
    widgets::{self, AvatarSpec, Tone},
};
use crate::{
    app::Concord,
    state::{MediaState, View},
};

const TILE: egui::Vec2 = egui::vec2(220.0, 160.0);

pub fn show(ui: &mut egui::Ui, app: &mut Concord) {
    let Some(channel) = app.model.voice_channel.clone() else {
        return;
    };
    ui.painter().rect_filled(ui.max_rect(), 0, BACKGROUND);

    // Cabeçalho
    egui::Panel::top("call_header")
        .exact_size(56.0)
        .show_separator_line(false)
        .frame(
            egui::Frame::new()
                .fill(alpha(SURFACE_LOW, 0.8))
                .inner_margin(egui::Margin::symmetric(16, 0)),
        )
        .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.label(
                    RichText::new(icon::SPEAKER_HIGH)
                        .size(18.0)
                        .color(SECONDARY),
                );
                ui.label(RichText::new(&channel.name).size(14.0).strong());
                ui.label(
                    RichText::new(format!("{} na call", app.model.users_in_call().len()))
                        .size(12.0)
                        .color(ON_SURFACE_VARIANT),
                );
                let status = match app.model.media {
                    Some(MediaState::Connecting) => Some("Conectando a voz..."),
                    Some(MediaState::Reconnecting) => Some("Reconectando a voz..."),
                    _ => None,
                };
                if let Some(status) = status {
                    ui.add(egui::Spinner::new().size(12.0).color(TERTIARY));
                    ui.label(RichText::new(status).size(12.0).color(TERTIARY));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let label = format!("{}  Voltar ao Chat", icon::CHAT_CIRCLE_TEXT);
                    if widgets::text_button(ui, &label, Tone::Neutral, true).clicked() {
                        app.model.view = View::Chat;
                    }
                });
            });
        });

    // Controles
    egui::Panel::bottom("call_controls")
        .exact_size(72.0)
        .show_separator_line(false)
        .frame(egui::Frame::new().fill(alpha(SURFACE_LOW, 0.9)))
        .show(ui, |ui| {
            let muted = app.model.me.as_ref().is_some_and(|m| m.is_muted);
            let deafened = app.model.me.as_ref().is_some_and(|m| m.is_deafened);
            ui.horizontal_centered(|ui| {
                let total = 3.0 * 44.0 + 2.0 * 12.0;
                ui.add_space((ui.available_width() - total) / 2.0);
                ui.spacing_mut().item_spacing.x = 12.0;
                let (glyph, tone, tip) = if muted {
                    (icon::MICROPHONE_SLASH, Tone::Danger, "Desmutar Microfone")
                } else {
                    (icon::MICROPHONE, Tone::Neutral, "Mutar Microfone")
                };
                if widgets::icon_button(ui, glyph, 44.0, tone, tip).clicked() {
                    app.toggle_mute();
                }
                let (tone, tip) = if deafened {
                    (Tone::Danger, "Ativar Som")
                } else {
                    (Tone::Neutral, "Desativar Som")
                };
                if widgets::icon_button(ui, icon::HEADPHONES, 44.0, tone, tip).clicked() {
                    app.toggle_deafen();
                }
                if widgets::icon_button(
                    ui,
                    icon::PHONE_DISCONNECT,
                    44.0,
                    Tone::Danger,
                    "Sair da Chamada",
                )
                .clicked()
                {
                    app.leave_voice();
                }
            });
        });

    // Participantes
    egui::CentralPanel::no_frame().show(ui, |ui| {
        let users: Vec<_> = app.model.users_in_call().into_iter().cloned().collect();
        let my_id = app.model.my_id().map(str::to_string);
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Frame::new()
                    .inner_margin(egui::Margin::same(24))
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = vec2(16.0, 16.0);
                            for u in &users {
                                let (rect, tile) = ui.allocate_exact_size(TILE, Sense::click());
                                let speaking = app.model.speaking.contains(&u.id);
                                ui.painter()
                                    .rect_filled(rect, CornerRadius::same(12), SURFACE);
                                let stroke = if speaking {
                                    Stroke::new(2.0, SECONDARY)
                                } else {
                                    Stroke::new(1.0, alpha(OUTLINE_VARIANT, 0.5))
                                };
                                ui.painter().rect_stroke(
                                    rect,
                                    CornerRadius::same(12),
                                    stroke,
                                    egui::StrokeKind::Inside,
                                );
                                let av = egui::Rect::from_center_size(
                                    rect.center() - vec2(0.0, 12.0),
                                    vec2(72.0, 72.0),
                                );
                                widgets::paint_avatar(
                                    ui,
                                    &mut app.images,
                                    &AvatarSpec {
                                        nickname: &u.nickname,
                                        color: &u.avatar_color,
                                        image: u.avatar_url.as_deref(),
                                    },
                                    av,
                                    true,
                                );
                                if speaking {
                                    widgets::speaking_ring(ui, av, true);
                                }
                                let me = my_id.as_deref() == Some(u.id.as_str());
                                let mut name = u.nickname.clone();
                                if me {
                                    name.push_str(" (você)");
                                }
                                let (volume, locally_muted) = app.user_volume(&u.id);
                                let mut status = String::new();
                                if locally_muted {
                                    status.push_str(icon::SPEAKER_SLASH);
                                    status.push(' ');
                                }
                                if u.is_muted {
                                    status.push_str(icon::MICROPHONE_SLASH);
                                }
                                if u.is_deafened {
                                    status.push(' ');
                                    status.push_str(icon::HEADPHONES);
                                }
                                ui.painter().text(
                                    rect.center_bottom() - vec2(0.0, 22.0),
                                    egui::Align2::CENTER_CENTER,
                                    format!("{name} {status}"),
                                    egui::FontId::proportional(12.5),
                                    if u.is_muted || u.is_deafened {
                                        ON_SURFACE_VARIANT
                                    } else {
                                        ON_SURFACE
                                    },
                                );

                                // Volume e mute só para mim (clique direito, como no app antigo)
                                if !me {
                                    tile.on_hover_text("Clique direito: volume").context_menu(
                                        |ui| {
                                            user_menu(
                                                ui,
                                                app,
                                                &u.id,
                                                &u.nickname,
                                                volume,
                                                locally_muted,
                                            );
                                        },
                                    );
                                }
                            }
                        });
                    });
            });
    });
}

/// Menu de volume de outro participante (0 a 200 %) e mute local
fn user_menu(
    ui: &mut egui::Ui,
    app: &mut Concord,
    user_id: &str,
    nickname: &str,
    volume: u16,
    muted: bool,
) {
    ui.set_min_width(220.0);
    ui.label(RichText::new(nickname).strong());
    ui.separator();
    ui.label(widgets::section_label("Volume do usuário"));
    let mut v = volume;
    ui.horizontal(|ui| {
        ui.spacing_mut().slider_width = 150.0;
        if ui
            .add(egui::Slider::new(&mut v, 0..=200).suffix("%").step_by(5.0))
            .changed()
        {
            app.set_user_volume(user_id, v);
        }
    });
    if v != 100 && ui.button("Voltar para 100%").clicked() {
        app.set_user_volume(user_id, 100);
    }
    ui.separator();
    let mut m = muted;
    if ui.checkbox(&mut m, "Silenciar para mim").changed() {
        app.toggle_user_local_mute(user_id);
    }
}
