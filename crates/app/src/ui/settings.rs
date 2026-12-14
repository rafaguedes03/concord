//! Configurações: perfil (foto, apelido, id), servidor e supressão de ruído.

use std::time::{Duration, Instant};

use egui::{RichText, Sense, Stroke, vec2};
use egui_phosphor::regular as icon;

use super::{
    theme::*,
    widgets::{self, AvatarSpec, Tone},
};
use crate::{app::Concord, config::NoiseMode};

/// Campos editados no modal (aplicados ao salvar)
pub struct SettingsForm {
    pub nickname: String,
    pub server: String,
    pub copied_until: Option<Instant>,
    /// Dispositivos listados ao abrir (enumerar é lento em alguns sistemas)
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
}

pub fn open(app: &mut Concord) {
    let nickname = app
        .model
        .me
        .as_ref()
        .map(|m| m.nickname.clone())
        .unwrap_or_else(|| app.settings.nickname.clone());
    app.ui.settings = Some(SettingsForm {
        nickname,
        server: app.server.clone(),
        copied_until: None,
        inputs: crate::media::audio::input_devices(),
        outputs: crate::media::audio::output_devices(),
    });
}

pub fn show(ctx: &egui::Context, app: &mut Concord) {
    if app.ui.settings.is_none() {
        return;
    }
    let mut close = false;
    let mut save = false;
    let resp = egui::Modal::new(egui::Id::unique("settings"))
        .backdrop_color(alpha(BACKGROUND, 0.8))
        .frame(
            egui::Frame::new()
                .fill(SURFACE)
                .stroke(Stroke::new(1.0, alpha(PRIMARY, 0.3)))
                .corner_radius(12),
        )
        .show(ctx, |ui| {
            ui.set_width(600.0);
            egui::Frame::new()
                .inner_margin(egui::Margin::same(16))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("Configurações do Concord")
                                .size(17.0)
                                .strong(),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if widgets::flat_icon(
                                ui,
                                icon::X,
                                18.0,
                                ON_SURFACE_VARIANT,
                                ON_SURFACE,
                                "Fechar",
                            )
                            .clicked()
                            {
                                close = true;
                            }
                        });
                    });
                });
            ui.separator();
            let max_h = ctx.content_rect().height() * 0.7;
            egui::ScrollArea::vertical()
                .max_height(max_h)
                .show(ui, |ui| {
                    egui::Frame::new()
                        .inner_margin(egui::Margin::same(20))
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 10.0;
                            profile(ui, app);
                            ui.add_space(8.0);
                            server(ui, app);
                            ui.add_space(8.0);
                            devices(ui, app);
                            ui.add_space(8.0);
                            noise(ui, app);
                        });
                });
            ui.separator();
            egui::Frame::new()
                .inner_margin(egui::Margin::same(14))
                .show(ui, |ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if widgets::text_button(ui, "Salvar Alterações", Tone::Primary, true)
                            .clicked()
                        {
                            save = true;
                        }
                        if widgets::text_button(ui, "Cancelar", Tone::Neutral, true).clicked() {
                            close = true;
                        }
                    });
                });
        });

    if save {
        apply(app);
        close = true;
    }
    if close || resp.should_close() {
        app.ui.settings = None;
    }
}

fn apply(app: &mut Concord) {
    let Some(form) = app.ui.settings.take() else {
        return;
    };
    let nickname = form.nickname.trim().to_string();
    let current_nick = app
        .model
        .me
        .as_ref()
        .map(|m| m.nickname.clone())
        .unwrap_or_default();
    if !nickname.is_empty() && nickname != current_nick {
        app.update_nickname(&nickname);
    }
    let server = form.server.trim().to_string();
    if !server.is_empty() && server != app.server {
        let nick = if nickname.is_empty() {
            app.settings.nickname.clone()
        } else {
            nickname
        };
        app.connect(&nick, &server);
    }
    app.settings.save();
}

fn card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(SURFACE_LOW)
        .corner_radius(8)
        .stroke(Stroke::new(1.0, alpha(OUTLINE_VARIANT, 0.4)))
        .inner_margin(egui::Margin::same(14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

fn profile(ui: &mut egui::Ui, app: &mut Concord) {
    ui.label(widgets::section_label("Seu Perfil Permanente"));
    let color = app
        .model
        .me
        .as_ref()
        .map(|m| m.avatar_color.clone())
        .unwrap_or_else(|| "#b3004e".into());
    let avatar = app.settings.avatar.clone();
    let user_id = app.settings.user_id.clone();
    card(ui, |ui| {
        ui.horizontal(|ui| {
            let nick = app
                .ui
                .settings
                .as_ref()
                .map(|f| f.nickname.clone())
                .unwrap_or_default();
            let resp = widgets::avatar(
                ui,
                &mut app.images,
                &AvatarSpec {
                    nickname: &nick,
                    color: &color,
                    image: avatar.as_deref(),
                },
                72.0,
                true,
            );
            if resp.hovered() {
                ui.painter()
                    .circle_filled(resp.rect.center(), 36.0, alpha(BACKGROUND, 0.6));
                ui.painter().text(
                    resp.rect.center(),
                    egui::Align2::CENTER_CENTER,
                    format!("{}\nMudar", icon::CAMERA),
                    egui::FontId::proportional(12.0),
                    ON_SURFACE,
                );
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if resp.clicked() {
                app.pick_avatar();
            }
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.label(widgets::section_label("Apelido no Servidor"));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Label::new(
                                    RichText::new("Alterar Foto").size(11.0).color(SECONDARY),
                                )
                                .sense(Sense::click()),
                            )
                            .clicked()
                        {
                            app.pick_avatar();
                        }
                    });
                });
                if let Some(form) = &mut app.ui.settings {
                    widgets::text_field(ui, &mut form.nickname, "Seu apelido", 32);
                }
            });
        });
        ui.add_space(6.0);
        egui::Frame::new()
            .fill(SURFACE_LOWEST)
            .corner_radius(6)
            .inner_margin(egui::Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("ID do Usuário:")
                            .size(11.5)
                            .color(ON_SURFACE_VARIANT),
                    );
                    ui.label(RichText::new(&user_id).monospace().color(ON_SURFACE));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let copied = app
                            .ui
                            .settings
                            .as_ref()
                            .and_then(|f| f.copied_until)
                            .is_some_and(|t| Instant::now() < t);
                        let label = if copied {
                            format!("{}  Copiado!", icon::CHECKS)
                        } else {
                            format!("{}  Copiar ID", icon::COPY)
                        };
                        if widgets::text_button(ui, &label, Tone::Accent, true).clicked() {
                            ui.ctx().copy_text(user_id.clone());
                            if let Some(f) = &mut app.ui.settings {
                                f.copied_until = Some(Instant::now() + Duration::from_secs(2));
                            }
                            ui.ctx().request_repaint_after(Duration::from_secs(2));
                        }
                    });
                });
            });
    });
}

fn server(ui: &mut egui::Ui, app: &mut Concord) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(icon::HARD_DRIVES).size(13.0).color(SECONDARY));
        ui.label(widgets::section_label("Servidor"));
    });
    card(ui, |ui| {
        if let Some(form) = &mut app.ui.settings {
            widgets::text_field(ui, &mut form.server, "IP:Porta do servidor", 200);
        }
        ui.label(
            RichText::new("Ao salvar um endereço diferente, o app reconecta no novo servidor.")
                .size(11.0)
                .color(ON_SURFACE_VARIANT),
        );
    });
}

/// Combo de dispositivo; `None` = padrão do sistema. Devolve a escolha nova, se mudou.
fn device_combo(
    ui: &mut egui::Ui,
    id: &str,
    label: egui::Id,
    current: Option<&str>,
    options: &[String],
) -> Option<Option<String>> {
    let mut changed = None;
    let selected = current.unwrap_or("Padrão do sistema");
    egui::ComboBox::from_id_salt(id)
        .selected_text(RichText::new(selected).size(12.5))
        .width(ui.available_width())
        .show_ui(ui, |ui| {
            if ui
                .selectable_label(current.is_none(), "Padrão do sistema")
                .clicked()
            {
                changed = Some(None);
            }
            for name in options {
                if ui
                    .selectable_label(current == Some(name.as_str()), name)
                    .clicked()
                {
                    changed = Some(Some(name.clone()));
                }
            }
        })
        .response
        .labelled_by(label);
    changed.filter(|new| new.as_deref() != current)
}

fn devices(ui: &mut egui::Ui, app: &mut Concord) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(icon::HEADSET).size(13.0).color(SECONDARY));
        ui.label(widgets::section_label("Dispositivos de Áudio"));
    });
    let (inputs, outputs) = match &app.ui.settings {
        Some(f) => (f.inputs.clone(), f.outputs.clone()),
        None => return,
    };
    card(ui, |ui| {
        ui.columns(2, |cols| {
            let label = cols[0].label(
                RichText::new("Microfone")
                    .size(12.0)
                    .color(ON_SURFACE_VARIANT),
            );
            let mic = app.settings.mic_device.clone();
            if let Some(new) = device_combo(
                &mut cols[0],
                "mic_device",
                label.id,
                mic.as_deref(),
                &inputs,
            ) {
                app.set_mic_device(new);
            }
            let label = cols[1].label(
                RichText::new("Alto-falante / Fone")
                    .size(12.0)
                    .color(ON_SURFACE_VARIANT),
            );
            let speaker = app.settings.speaker_device.clone();
            if let Some(new) = device_combo(
                &mut cols[1],
                "speaker_device",
                label.id,
                speaker.as_deref(),
                &outputs,
            ) {
                app.set_speaker_device(new);
            }
        });
        ui.label(
            RichText::new("A troca vale na hora, inclusive no meio da call.")
                .size(11.0)
                .color(ON_SURFACE_VARIANT),
        );
    });
}

fn noise(ui: &mut egui::Ui, app: &mut Concord) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(icon::MICROPHONE).size(13.0).color(PRIMARY));
        ui.label(widgets::section_label("Microfone & Supressão de Ruído"));
    });
    ui.columns(2, |cols| {
        let options = [
            (
                NoiseMode::Auto,
                icon::SPARKLE,
                "IA DeepFilterNet3",
                "Deep Learning",
                "Motor neural de alta definição a 48 kHz. Silencia teclados mecânicos, ventiladores e ruídos externos, mantendo a voz encorpada e cristalina.",
                "Selecionado (Recomendado)",
                "Ativar IA DeepFilterNet",
            ),
            (
                NoiseMode::Manual,
                icon::SLIDERS,
                "Noise Gate Manual",
                "Estúdio",
                "Controle manual com barra de sensibilidade ajustável. Mantém o tom puro e encorpado para microfones de estúdio/mesa.",
                "Selecionado",
                "Ativar Modo Manual",
            ),
        ];
        for (col, (mode, glyph, title, badge, desc, on, off)) in cols.iter_mut().zip(options) {
            let selected = app.settings.noise_mode == mode;
            let r = egui::Frame::new()
                .fill(if selected { alpha(SECONDARY_CONTAINER, 0.2) } else { SURFACE_LOW })
                .stroke(Stroke::new(
                    1.0,
                    if selected { SECONDARY } else { alpha(OUTLINE_VARIANT, 0.4) },
                ))
                .corner_radius(8)
                .inner_margin(egui::Margin::same(12))
                .show(col, |ui| {
                    ui.set_width(ui.available_width());
                    ui.set_min_height(150.0);
                    ui.horizontal(|ui| {
                        let c = if selected { SECONDARY } else { ON_SURFACE_VARIANT };
                        ui.label(RichText::new(glyph).size(16.0).color(c));
                        ui.label(RichText::new(title).size(13.0).strong());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(RichText::new(badge.to_uppercase()).size(9.0).color(TERTIARY));
                        });
                    });
                    ui.add(egui::Label::new(RichText::new(desc).size(11.5).color(ON_SURFACE_VARIANT)).wrap());
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        let (rect, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                        if selected {
                            ui.painter().circle_filled(rect.center(), 7.0, SECONDARY);
                            ui.painter().circle_filled(rect.center(), 2.5, ON_SURFACE);
                        } else {
                            ui.painter().circle_stroke(rect.center(), 6.5, Stroke::new(1.0, ON_SURFACE_VARIANT));
                        }
                        ui.label(
                            RichText::new(if selected { on } else { off })
                                .size(11.5)
                                .color(if selected { SECONDARY } else { ON_SURFACE_VARIANT }),
                        );
                    });
                });
            if col
                .interact(r.response.rect, col.scope_id().with(title), Sense::click())
                .clicked()
            {
                app.settings.noise_mode = mode;
                app.apply_noise_settings();
            }
        }
    });

    if app.settings.noise_mode == NoiseMode::Manual {
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("Ativar Noise Gate").size(13.0).strong());
                    ui.label(
                        RichText::new(
                            "Corta o sinal de áudio quando o volume estiver abaixo do limiar.",
                        )
                        .size(11.5)
                        .color(ON_SURFACE_VARIANT),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .checkbox(&mut app.settings.noise_gate_enabled, "")
                        .changed()
                    {
                        app.apply_noise_settings();
                    }
                });
            });
            if app.settings.noise_gate_enabled {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Sensibilidade do Gate:").size(12.0));
                    ui.label(
                        RichText::new(format!("{}%", app.settings.noise_threshold))
                            .size(12.0)
                            .strong()
                            .color(SECONDARY),
                    );
                });
                ui.spacing_mut().slider_width = ui.available_width() - 10.0;
                let slider =
                    egui::Slider::new(&mut app.settings.noise_threshold, 1..=60).show_value(false);
                if ui.add(slider).drag_stopped() {
                    app.apply_noise_settings();
                }
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Mais sensível (capta sussurros)")
                            .size(10.5)
                            .color(ON_SURFACE_VARIANT),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new("Corte forte (bloqueia ruídos)")
                                .size(10.5)
                                .color(ON_SURFACE_VARIANT),
                        );
                    });
                });
            }
        });
    }
}
