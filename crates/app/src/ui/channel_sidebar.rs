//! Segunda coluna: canais de voz (com quem está em cada um), canais de texto,
//! call conectada e a barra do usuário.

use concord_protocol::{Channel, ChannelType, DEFAULT_TEXT_CHANNEL, DEFAULT_VOICE_CHANNEL};
use egui::{CornerRadius, RichText, Sense, Stroke, vec2};
use egui_phosphor::regular as icon;

use super::{
    theme::*,
    widgets::{self, AvatarSpec, Tone},
};
use crate::app::Concord;

enum Action {
    SelectVoice(Channel),
    SelectText(Channel),
    Create(ChannelType),
    Delete(Channel),
    OpenSettings,
    ToggleMic,
    ToggleDeafen,
    LeaveVoice,
}

pub fn show(ui: &mut egui::Ui, app: &mut Concord) {
    let mut actions = Vec::new();
    egui::Panel::left("channel_sidebar")
        .exact_size(256.0)
        .resizable(false)
        .show_separator_line(false)
        .frame(egui::Frame::new().fill(SURFACE_LOW))
        .show(ui, |ui| {
            let full = ui.max_rect();
            ui.painter().line_segment(
                [full.right_top(), full.right_bottom()],
                Stroke::new(1.0, alpha(OUTLINE_VARIANT, 0.4)),
            );
            ui.spacing_mut().item_spacing.y = 0.0;
            header(ui, app);
            user_bar(ui, app, &mut actions);
            if app.model.voice_channel.is_some() {
                voice_connected(ui, app, &mut actions);
            }
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    egui::Frame::new()
                        .inner_margin(egui::Margin::symmetric(8, 12))
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 4.0;
                            voice_channels(ui, app, &mut actions);
                            ui.add_space(14.0);
                            text_channels(ui, app, &mut actions);
                        });
                });
        });

    for action in actions {
        match action {
            Action::SelectVoice(c) => app.select_voice_channel(&c),
            Action::SelectText(c) => app.select_text_channel(&c),
            Action::Create(kind) => app.ui.open_create(kind),
            Action::Delete(c) => app.ui.confirm_delete = Some(c),
            Action::OpenSettings => super::settings::open(app),
            Action::ToggleMic => app.toggle_mute(),
            Action::ToggleDeafen => app.toggle_deafen(),
            Action::LeaveVoice => app.leave_voice(),
        }
    }
}

fn header(ui: &mut egui::Ui, app: &Concord) {
    egui::Frame::new()
        .fill(alpha(SURFACE_HIGH, 0.6))
        .inner_margin(egui::Margin::same(14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                widgets::dot(ui, PRIMARY, 6.0);
                ui.label(
                    RichText::new("CONCORD")
                        .size(10.0)
                        .strong()
                        .color(PRIMARY)
                        .extra_letter_spacing(1.5),
                );
            });
            ui.label(
                RichText::new("MEU SERVIDOR")
                    .size(13.0)
                    .strong()
                    .extra_letter_spacing(1.0),
            );
            ui.add_space(8.0);
            egui::Frame::new()
                .fill(alpha(SURFACE_LOWEST, 0.8))
                .corner_radius(4)
                .inner_margin(egui::Margin::symmetric(10, 4))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        widgets::dot(ui, SECONDARY, 4.0);
                        ui.label(
                            RichText::new(format!("{} ONLINE", app.model.users.len()))
                                .size(10.0)
                                .color(SECONDARY),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(
                                RichText::new(format!("{} CANAIS", app.model.channels.len()))
                                    .size(10.0)
                                    .color(alpha(ON_SURFACE_VARIANT, 0.7)),
                            );
                        });
                    });
                });
        });
}

fn section_header(ui: &mut egui::Ui, title: &str, tooltip: &str) -> bool {
    let mut clicked = false;
    ui.horizontal(|ui| {
        ui.add_space(6.0);
        ui.label(widgets::section_label(title));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(4.0);
            clicked =
                widgets::flat_icon(ui, icon::PLUS, 13.0, ON_SURFACE_VARIANT, SECONDARY, tooltip)
                    .clicked();
        });
    });
    clicked
}

fn voice_channels(ui: &mut egui::Ui, app: &mut Concord, actions: &mut Vec<Action>) {
    if section_header(ui, "Canais de Voz", "Criar Canal de Voz") {
        actions.push(Action::Create(ChannelType::Voice));
    }
    let my_id = app.model.my_id().map(str::to_string);
    let channels: Vec<Channel> = app.model.voice_channels().cloned().collect();
    for ch in channels {
        let is_current = app
            .model
            .voice_channel
            .as_ref()
            .is_some_and(|c| c.id == ch.id);
        let users: Vec<_> = app.model.users_in(&ch.id).cloned().collect();

        let frame = egui::Frame::new()
            .corner_radius(8)
            .inner_margin(egui::Margin::same(8))
            .fill(if is_current {
                alpha(SURFACE_HIGH, 0.4)
            } else {
                egui::Color32::TRANSPARENT
            });
        let resp = frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            let row = ui.horizontal(|ui| {
                let color = if is_current {
                    SECONDARY
                } else {
                    alpha(ON_SURFACE_VARIANT, 0.8)
                };
                ui.label(RichText::new(icon::SPEAKER_HIGH).size(15.0).color(color));
                let name_color = if is_current {
                    SECONDARY
                } else {
                    ON_SURFACE_VARIANT
                };
                let mut name = RichText::new(&ch.name).size(12.5).color(name_color);
                if is_current {
                    name = name.strong();
                }
                ui.add(egui::Label::new(name).truncate().selectable(false));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let deletable =
                        ch.id != DEFAULT_VOICE_CHANNEL && !ch.name.eq_ignore_ascii_case("geral");
                    if deletable
                        && ui.rect_contains_pointer(ui.max_rect().expand2(vec2(200.0, 0.0)))
                        && widgets::flat_icon(
                            ui,
                            icon::TRASH,
                            12.0,
                            ON_SURFACE_VARIANT,
                            ERROR,
                            "Excluir canal de voz",
                        )
                        .clicked()
                    {
                        actions.push(Action::Delete(ch.clone()));
                    }
                    if !users.is_empty() {
                        let (fg, bg) = if is_current {
                            (SECONDARY_DIM, alpha(SECONDARY_CONTAINER, 0.6))
                        } else {
                            (alpha(ON_SURFACE_VARIANT, 0.7), egui::Color32::TRANSPARENT)
                        };
                        egui::Frame::new()
                            .fill(bg)
                            .corner_radius(4)
                            .inner_margin(egui::Margin::symmetric(5, 1))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(users.len().to_string()).size(10.0).color(fg),
                                );
                            });
                    }
                });
            });
            let row_resp = ui.interact(
                row.response.rect,
                ui.scope_id().with(("voice", &ch.id)),
                Sense::click(),
            );
            if row_resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if row_resp.clicked() {
                actions.push(Action::SelectVoice(ch.clone()));
            }

            // Quem está nesta call
            if !users.is_empty() {
                ui.add_space(6.0);
                for u in &users {
                    ui.horizontal(|ui| {
                        ui.add_space(22.0);
                        let speaking = app.model.speaking.contains(&u.id);
                        let resp = widgets::avatar(
                            ui,
                            &mut app.images,
                            &AvatarSpec {
                                nickname: &u.nickname,
                                color: &u.avatar_color,
                                image: u.avatar_url.as_deref(),
                            },
                            20.0,
                            true,
                        );
                        if speaking {
                            widgets::speaking_ring(ui, resp.rect, true);
                        }
                        let me = my_id.as_deref() == Some(u.id.as_str());
                        let name = if me {
                            format!("{} (você)", u.nickname)
                        } else {
                            u.nickname.clone()
                        };
                        let mut text = RichText::new(name).size(12.0);
                        text = if speaking {
                            text.color(SECONDARY).strong()
                        } else {
                            text.color(ON_SURFACE_VARIANT)
                        };
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            if u.is_deafened {
                                ui.label(RichText::new(icon::HEADPHONES).size(12.0).color(ERROR));
                            }
                            if u.is_muted {
                                ui.label(
                                    RichText::new(icon::MICROPHONE_SLASH)
                                        .size(12.0)
                                        .color(ERROR),
                                );
                            }
                            if u.is_camera_on {
                                ui.label(
                                    RichText::new(icon::VIDEO_CAMERA)
                                        .size(12.0)
                                        .color(SECONDARY),
                                );
                            }
                            if u.is_screen_sharing {
                                egui::Frame::new()
                                    .fill(PRIMARY)
                                    .corner_radius(3)
                                    .inner_margin(egui::Margin::symmetric(4, 0))
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new("AO VIVO")
                                                .size(9.0)
                                                .strong()
                                                .color(ON_PRIMARY),
                                        );
                                    });
                            }
                            ui.with_layout(
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.add(egui::Label::new(text).truncate().selectable(false));
                                },
                            );
                        });
                    });
                }
            }
        });
        if !is_current && resp.response.hovered() {
            ui.painter().rect_filled(
                resp.response.rect,
                CornerRadius::same(8),
                alpha(SURFACE, 0.6),
            );
        }
    }
}

fn text_channels(ui: &mut egui::Ui, app: &mut Concord, actions: &mut Vec<Action>) {
    if section_header(ui, "Canais de Texto", "Criar Canal de Texto") {
        actions.push(Action::Create(ChannelType::Text));
    }
    let channels: Vec<Channel> = app.model.text_channels().cloned().collect();
    for ch in channels {
        let is_current = app
            .model
            .text_channel
            .as_ref()
            .is_some_and(|c| c.id == ch.id);
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::click());
        let hovered = resp.hovered();
        if is_current {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(8), SURFACE_HIGHEST);
            ui.painter().rect_filled(
                egui::Rect::from_min_size(
                    rect.left_top() + vec2(0.0, 6.0),
                    vec2(2.0, rect.height() - 12.0),
                ),
                CornerRadius {
                    nw: 0,
                    sw: 0,
                    ne: 2,
                    se: 2,
                },
                PRIMARY,
            );
        } else if hovered {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(8), SURFACE);
        }
        let hash_color = if is_current {
            PRIMARY
        } else if hovered {
            SECONDARY
        } else {
            alpha(ON_SURFACE_VARIANT, 0.6)
        };
        ui.painter().text(
            rect.left_center() + vec2(12.0, 0.0),
            egui::Align2::LEFT_CENTER,
            "#",
            egui::FontId::proportional(14.0),
            hash_color,
        );
        let name_color = if is_current || hovered {
            ON_SURFACE
        } else {
            ON_SURFACE_VARIANT
        };
        ui.painter().text(
            rect.left_center() + vec2(28.0, 0.0),
            egui::Align2::LEFT_CENTER,
            &ch.name,
            egui::FontId::proportional(12.5),
            name_color,
        );
        let deletable =
            ch.id != DEFAULT_TEXT_CHANNEL && !ch.name.eq_ignore_ascii_case("chat-geral");
        let mut delete_clicked = false;
        if deletable && hovered {
            let trash = egui::Rect::from_center_size(
                rect.right_center() - vec2(16.0, 0.0),
                vec2(20.0, 20.0),
            );
            let t = ui.interact(trash, ui.scope_id().with(("del", &ch.id)), Sense::click());
            ui.painter().text(
                trash.center(),
                egui::Align2::CENTER_CENTER,
                icon::TRASH,
                egui::FontId::proportional(13.0),
                if t.hovered() {
                    ERROR
                } else {
                    ON_SURFACE_VARIANT
                },
            );
            if t.clicked() {
                delete_clicked = true;
                actions.push(Action::Delete(ch.clone()));
            }
        }
        if hovered {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if resp.clicked() && !delete_clicked {
            actions.push(Action::SelectText(ch.clone()));
        }
    }
}

fn voice_connected(ui: &mut egui::Ui, app: &Concord, actions: &mut Vec<Action>) {
    let Some(channel) = &app.model.voice_channel else {
        return;
    };
    egui::Panel::bottom("voice_connected")
        .show_separator_line(false)
        .frame(
            egui::Frame::new()
                .fill(SURFACE_LOWEST)
                .inner_margin(egui::Margin::symmetric(12, 10)),
        )
        .show(ui, |ui| {
            let r = ui.max_rect();
            ui.painter().line_segment(
                [
                    r.left_top() - vec2(12.0, 10.0),
                    r.right_top() + vec2(12.0, -10.0),
                ],
                Stroke::new(1.0, alpha(OUTLINE_VARIANT, 0.4)),
            );
            ui.horizontal(|ui| {
                widgets::dot(ui, SECONDARY, 8.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    let status = match app.model.media {
                        Some(crate::state::MediaState::Connecting) => "Conectando...",
                        Some(crate::state::MediaState::Reconnecting) => "Reconectando...",
                        _ => "Voz Conectada",
                    };
                    ui.label(
                        RichText::new(status.to_uppercase())
                            .size(10.0)
                            .strong()
                            .color(SECONDARY)
                            .extra_letter_spacing(1.2),
                    );
                    widgets::truncated(
                        ui,
                        RichText::new(format!("{} / RTC", channel.name)).size(11.0),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::icon_button(
                        ui,
                        icon::PHONE_DISCONNECT,
                        28.0,
                        Tone::Danger,
                        "Desconectar da chamada",
                    )
                    .clicked()
                    {
                        actions.push(Action::LeaveVoice);
                    }
                });
            });
        });
}

fn user_bar(ui: &mut egui::Ui, app: &mut Concord, actions: &mut Vec<Action>) {
    egui::Panel::bottom("user_bar")
        .exact_size(56.0)
        .show_separator_line(false)
        .frame(
            egui::Frame::new()
                .fill(SURFACE_LOWEST)
                .inner_margin(egui::Margin::symmetric(8, 0)),
        )
        .show(ui, |ui| {
            let r = ui.max_rect();
            ui.painter().line_segment(
                [
                    r.left_top() - vec2(8.0, 0.0),
                    r.right_top() + vec2(8.0, 0.0),
                ],
                Stroke::new(1.0, alpha(OUTLINE_VARIANT, 0.4)),
            );
            let me = app.model.me.clone();
            let nickname = me
                .as_ref()
                .map(|m| m.nickname.clone())
                .unwrap_or_else(|| "Você".into());
            let muted = me.as_ref().is_some_and(|m| m.is_muted);
            let deafened = me.as_ref().is_some_and(|m| m.is_deafened);
            let color = me
                .as_ref()
                .map(|m| m.avatar_color.clone())
                .unwrap_or_else(|| "#b3004e".into());
            let avatar_url = me
                .as_ref()
                .and_then(|m| m.avatar_url.clone())
                .or_else(|| app.settings.avatar.clone());

            ui.horizontal_centered(|ui| {
                // Avatar + nome (abre as configurações)
                let profile = ui.scope(|ui| {
                    ui.set_width(150.0);
                    ui.horizontal(|ui| {
                        let resp = widgets::avatar(
                            ui,
                            &mut app.images,
                            &AvatarSpec {
                                nickname: &nickname,
                                color: &color,
                                image: avatar_url.as_deref(),
                            },
                            28.0,
                            true,
                        );
                        ui.painter().circle_stroke(
                            resp.rect.center(),
                            16.0,
                            Stroke::new(2.0, alpha(SECONDARY, 0.8)),
                        );
                        ui.painter()
                            .circle_filled(resp.rect.right_bottom(), 5.0, SURFACE_LOWEST);
                        ui.painter()
                            .circle_filled(resp.rect.right_bottom(), 3.5, SECONDARY);
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            ui.add_space(9.0);
                            widgets::truncated(ui, RichText::new(&nickname).size(12.0).strong());
                            ui.label(RichText::new("ONLINE").size(10.0).color(SECONDARY));
                        });
                    });
                });
                let profile_resp = ui.interact(
                    profile.response.rect,
                    ui.scope_id().with("profile"),
                    Sense::click(),
                );
                if profile_resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if profile_resp.on_hover_text("Abrir Configurações").clicked() {
                    actions.push(Action::OpenSettings);
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    if widgets::icon_button(
                        ui,
                        icon::GEAR,
                        28.0,
                        Tone::Neutral,
                        "Configurações do Usuário",
                    )
                    .clicked()
                    {
                        actions.push(Action::OpenSettings);
                    }
                    let (tone, tip) = if deafened {
                        (Tone::Danger, "Ativar Som")
                    } else {
                        (Tone::Neutral, "Desativar Som")
                    };
                    if widgets::icon_button(ui, icon::HEADPHONES, 28.0, tone, tip).clicked() {
                        actions.push(Action::ToggleDeafen);
                    }
                    let (glyph, tone, tip) = if muted {
                        (icon::MICROPHONE_SLASH, Tone::Danger, "Desmutar Microfone")
                    } else {
                        (icon::MICROPHONE, Tone::Neutral, "Mutar Microfone")
                    };
                    if widgets::icon_button(ui, glyph, 28.0, tone, tip).clicked() {
                        actions.push(Action::ToggleMic);
                    }
                });
            });
        });
}
