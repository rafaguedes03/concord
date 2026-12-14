//! Canal de texto: cabeçalho, mensagens (com imagens) e caixa de envio.

use egui::{CornerRadius, Key, RichText, Sense, Stroke, vec2};
use egui_phosphor::regular as icon;

use super::{
    theme::*,
    widgets::{self, AvatarSpec, Tone},
};
use crate::app::Concord;

/// Altura máxima de uma imagem na lista de mensagens
const IMAGE_MAX_HEIGHT: f32 = 288.0;
const IMAGE_MAX_WIDTH: f32 = 448.0;

pub fn show(ui: &mut egui::Ui, app: &mut Concord) {
    let channel_name = app
        .model
        .text_channel
        .as_ref()
        .map(|c| c.name.clone())
        .unwrap_or_else(|| "chat-geral".into());

    ui.painter().rect_filled(ui.max_rect(), 0, SURFACE_LOWEST);
    header(ui, app, &channel_name);
    composer(ui, app, &channel_name);
    messages(ui, app, &channel_name);
}

fn header(ui: &mut egui::Ui, app: &mut Concord, channel_name: &str) {
    egui::Panel::top("chat_header")
        .exact_size(56.0)
        .show_separator_line(false)
        .frame(
            egui::Frame::new()
                .fill(alpha(SURFACE_LOW, 0.8))
                .inner_margin(egui::Margin::symmetric(16, 0)),
        )
        .show(ui, |ui| {
            let r = ui.max_rect();
            ui.painter().line_segment(
                [
                    r.left_bottom() - vec2(16.0, 0.0),
                    r.right_bottom() + vec2(16.0, 0.0),
                ],
                Stroke::new(1.0, alpha(OUTLINE_VARIANT, 0.4)),
            );
            ui.horizontal_centered(|ui| {
                ui.label(RichText::new("#").size(20.0).strong().color(PRIMARY));
                ui.label(RichText::new(channel_name).size(13.5).strong());
                ui.add_space(6.0);
                ui.label(
                    RichText::new("Canal de texto oficial do Concord")
                        .size(12.0)
                        .color(ON_SURFACE_VARIANT),
                );
                if app.model.voice_channel.is_none() {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let label = format!("{}  Entrar na Call Geral", icon::SPEAKER_HIGH);
                        let general = app.model.voice_channels().next().cloned();
                        if widgets::text_button(ui, &label, Tone::Accent, app.model.connected)
                            .clicked()
                            && let Some(general) = general
                        {
                            app.select_voice_channel(&general);
                        }
                    });
                }
            });
        });
}

fn messages(ui: &mut egui::Ui, app: &mut Concord, channel_name: &str) {
    let scroll_to_bottom = std::mem::take(&mut app.ui.scroll_chat_to_bottom);
    egui::CentralPanel::no_frame().show(ui, |ui| {
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .show(ui, |ui| {
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(20, 16))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 6.0;
                        welcome(ui, channel_name);
                        if !app.model.messages.is_empty() {
                            ui.add_space(14.0);
                            divider(ui);
                            ui.add_space(8.0);
                        }
                        let my_id = app.model.my_id().map(str::to_string);
                        let messages = app.model.messages.clone();
                        for msg in &messages {
                            message(
                                ui,
                                app,
                                msg,
                                my_id.as_deref() == Some(msg.sender.id.as_str()),
                            );
                        }
                    });
                if scroll_to_bottom {
                    ui.scroll_to_cursor(Some(egui::Align::BOTTOM));
                }
            });
    });
}

fn welcome(ui: &mut egui::Ui, channel_name: &str) {
    let card = egui::Frame::new()
        .fill(SURFACE_LOW)
        .corner_radius(12)
        .inner_margin(egui::Margin::same(22))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());

            let (r, _) = ui.allocate_exact_size(vec2(40.0, 40.0), Sense::hover());
            ui.painter().rect_filled(r, CornerRadius::same(8), alpha(PRIMARY_CONTAINER, 0.8));
            ui.painter().text(
                r.center(),
                egui::Align2::CENTER_CENTER,
                icon::HASH,
                egui::FontId::proportional(22.0),
                ON_PRIMARY_CONTAINER,
            );
            ui.add_space(6.0);
            ui.label(RichText::new(format!("Bem-vindo ao #{channel_name}!")).size(20.0).strong());
            ui.label(
                RichText::new(format!(
                    "Este é o início do canal #{channel_name} no Concord. Converse por texto, envie imagens e entre na chamada de voz!"
                ))
                .size(12.0)
                .color(ON_SURFACE_VARIANT),
            );
        });
    // Círculos decorativos, recortados no card
    let rect = card.response.rect;
    let painter = ui.painter_at(rect);
    let c = rect.right_center() - vec2(rect.width() * 0.12, 0.0);
    painter.circle_stroke(c, 70.0, Stroke::new(1.5, alpha(SECONDARY, 0.2)));
    painter.circle_stroke(c, 44.0, Stroke::new(1.0, alpha(PRIMARY, 0.2)));
}

fn divider(ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        let w = (ui.available_width() - 110.0) / 2.0;
        let line = |ui: &mut egui::Ui| {
            let (r, _) = ui.allocate_exact_size(vec2(w.max(10.0), 12.0), Sense::hover());
            ui.painter().line_segment(
                [r.left_center(), r.right_center()],
                Stroke::new(1.0, SURFACE_HIGHEST),
            );
        };
        line(ui);
        ui.label(widgets::section_label("Mensagens"));
        line(ui);
    });
}

fn message(ui: &mut egui::Ui, app: &mut Concord, msg: &concord_protocol::ChatMessage, own: bool) {
    let fill = if own {
        alpha(SURFACE_LOW, 0.4)
    } else {
        egui::Color32::TRANSPARENT
    };
    let resp = egui::Frame::new()
        .fill(fill)
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                let a = widgets::avatar(
                    ui,
                    &mut app.images,
                    &AvatarSpec {
                        nickname: &msg.sender.nickname,
                        color: &msg.sender.avatar_color,
                        image: msg.sender.avatar_url.as_deref(),
                    },
                    36.0,
                    false,
                );
                if own {
                    ui.painter().rect_stroke(
                        a.rect,
                        CornerRadius::same(8),
                        Stroke::new(1.0, alpha(SECONDARY, 0.5)),
                        egui::StrokeKind::Outside,
                    );
                }
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.horizontal(|ui| {
                        let name_color = if own { SECONDARY } else { ON_SURFACE };
                        ui.label(
                            RichText::new(&msg.sender.nickname)
                                .size(12.5)
                                .strong()
                                .color(name_color),
                        );
                        ui.label(
                            RichText::new(&msg.timestamp)
                                .size(10.0)
                                .color(alpha(ON_SURFACE_VARIANT, 0.7)),
                        );
                    });
                    if !msg.text.is_empty() {
                        ui.add(
                            egui::Label::new(RichText::new(&msg.text).size(13.5))
                                .wrap()
                                .selectable(true),
                        );
                    }
                    if let Some(image) = &msg.image {
                        ui.add_space(6.0);
                        chat_image(ui, app, image);
                    }
                });
            });
        });
    if !own && resp.response.hovered() {
        ui.painter().rect_filled(
            resp.response.rect,
            CornerRadius::same(8),
            alpha(SURFACE_LOW, 0.4),
        );
    }
}

fn chat_image(ui: &mut egui::Ui, app: &mut Concord, data_url: &str) {
    match app.images.get(ui.ctx(), data_url) {
        Some(tex) => {
            let size = tex.resolution_vec2();
            let scale = (IMAGE_MAX_HEIGHT / size.y)
                .min(IMAGE_MAX_WIDTH.min(ui.available_width()) / size.x)
                .min(1.0);
            let resp = ui.add(
                egui::Image::new((tex.id(), size * scale))
                    .corner_radius(8)
                    .sense(Sense::click()),
            );
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ZoomIn);
                let corner = egui::Rect::from_min_size(
                    resp.rect.right_top() + vec2(-30.0, 6.0),
                    vec2(24.0, 24.0),
                );
                ui.painter()
                    .rect_filled(corner, CornerRadius::same(4), alpha(SURFACE_LOWEST, 0.8));
                ui.painter().text(
                    corner.center(),
                    egui::Align2::CENTER_CENTER,
                    icon::ARROWS_OUT,
                    egui::FontId::proportional(14.0),
                    SECONDARY,
                );
            }
            if resp.on_hover_text("Ampliar Imagem").clicked() {
                app.ui.viewing_image = Some(data_url.to_string());
            }
        }
        None => {
            let (r, _) = ui.allocate_exact_size(vec2(240.0, 140.0), Sense::hover());
            ui.painter().rect_filled(r, CornerRadius::same(8), SURFACE);
            ui.put(r, egui::Spinner::new().color(SECONDARY));
        }
    }
}

fn composer(ui: &mut egui::Ui, app: &mut Concord, channel_name: &str) {
    egui::Panel::bottom("chat_composer")
        .show_separator_line(false)
        .frame(
            egui::Frame::new()
                .fill(alpha(SURFACE_LOW, 0.9))
                .inner_margin(egui::Margin::same(14)),
        )
        .show(ui, |ui| {
            // Prévia da imagem anexada
            if let Some(image) = app.ui.attached_image.clone() {
                egui::Frame::new()
                    .fill(SURFACE)
                    .corner_radius(8)
                    .stroke(Stroke::new(1.0, alpha(SECONDARY, 0.3)))
                    .inner_margin(egui::Margin::same(8))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            match app.images.get(ui.ctx(), &image) {
                                Some(tex) => {
                                    let s = tex.resolution_vec2();
                                    ui.add(egui::Image::new((tex.id(), s * (80.0 / s.y))).corner_radius(4));
                                }
                                None => {
                                    ui.add(egui::Spinner::new());
                                }
                            }
                            ui.label(RichText::new("Imagem pronta para envio").size(11.5).color(SECONDARY));
                            if widgets::icon_button(ui, icon::X, 22.0, Tone::Danger, "Remover Imagem").clicked() {
                                app.ui.attached_image = None;
                            }
                        });
                    });
                ui.add_space(8.0);
            }

            let can_send = !app.ui.chat_input.trim().is_empty() || app.ui.attached_image.is_some();
            let mut submit = false;
            egui::Frame::new()
                .fill(SURFACE)
                .corner_radius(12)
                .inner_margin(egui::Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        if widgets::icon_button(ui, icon::PLUS, 28.0, Tone::Neutral, "Enviar Imagem (+)").clicked() {
                            app.pick_chat_image();
                        }
                        let send_width = 84.0;
                        let edit = ui.add(
                            egui::TextEdit::singleline(&mut app.ui.chat_input)
                                .hint_text(
                                    RichText::new(format!(
                                        "Conversar em #{channel_name} (Cole uma imagem com Ctrl+V ou clique no +)"
                                    ))
                                    .color(alpha(ON_SURFACE_VARIANT, 0.5)),
                                )
                                .frame(egui::Frame::NONE)
                                .char_limit(2000)
                                .desired_width(ui.available_width() - send_width),
                        );
                        if edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                            submit = true;
                            edit.request_focus();
                        }
                        let label = format!("Enviar  {}", icon::PAPER_PLANE_RIGHT);
                        if widgets::text_button(ui, &label, Tone::Primary, can_send).clicked() {
                            submit = true;
                        }
                    });
                });
            if submit && can_send {
                let text = std::mem::take(&mut app.ui.chat_input);
                let image = app.ui.attached_image.take();
                app.send_message(&text, image);
            }
        });
}
