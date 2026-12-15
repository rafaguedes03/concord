//! Tela da chamada (VoiceCallView.jsx): grade de câmeras e transmissões,
//! destaque, tela cheia e controles da call.

use concord_protocol::User;
use egui::{Color32, CornerRadius, Rect, RichText, Sense, Stroke, ViewportCommand, vec2};
use egui_phosphor::regular as icon;

use super::{
    Focus,
    theme::*,
    video::{self as tiles},
    widgets::{self, AvatarSpec, Tone},
};
use crate::{
    app::Concord,
    media::video::{STREAM_PRESETS, VideoKind, preset},
    state::{MediaState, View},
};

const GAP: f32 = 16.0;

pub fn show(ui: &mut egui::Ui, app: &mut Concord) {
    let Some(channel) = app.model.voice_channel.clone() else {
        return;
    };
    validate_focus(ui.ctx(), app);
    handle_keys(ui.ctx(), app);
    ui.painter().rect_filled(ui.max_rect(), 0, BACKGROUND);

    header(ui, app, &channel.name);
    controls(ui, app);
    egui::CentralPanel::no_frame().show(ui, |ui| match app.ui.focus.clone() {
        Some(focus) => {
            egui::Frame::new()
                .inner_margin(egui::Margin::same(16))
                .show(ui, |ui| focus_view(ui, app, &focus));
        }
        None => grid_view(ui, app),
    });
}

/// Só o vídeo em destaque, ocupando a janela inteira
pub fn show_fullscreen(ui: &mut egui::Ui, app: &mut Concord) {
    validate_focus(ui.ctx(), app);
    handle_keys(ui.ctx(), app);
    ui.painter().rect_filled(ui.max_rect(), 0, Color32::BLACK);
    if let Some(focus) = app.ui.focus.clone() {
        focus_view(ui, app, &focus);
    }
}

// ==================== Destaque ====================

fn set_focus(ctx: &egui::Context, app: &mut Concord, focus: Option<Focus>) {
    if focus.is_none() && app.ui.fullscreen {
        set_fullscreen(ctx, app, false);
    }
    app.ui.focus = focus;
    app.focus_changed();
}

fn set_fullscreen(ctx: &egui::Context, app: &mut Concord, on: bool) {
    app.ui.fullscreen = on;
    ctx.send_viewport_cmd(ViewportCommand::Fullscreen(on));
}

/// O destaque some quando a transmissão acaba ou a câmera desliga
fn validate_focus(ctx: &egui::Context, app: &mut Concord) {
    let valid = match &app.ui.focus {
        None => return,
        Some(Focus::Stream(id)) => {
            app.is_watching(id)
                && app
                    .model
                    .users_in_call()
                    .iter()
                    .any(|u| &u.id == id && u.is_screen_sharing)
        }
        Some(Focus::User(id)) => app.frames.has(&(id.clone(), VideoKind::Camera)),
    };
    if !valid {
        set_focus(ctx, app, None);
    }
}

fn handle_keys(ctx: &egui::Context, app: &mut Concord) {
    if app.ui.any_modal_open() || !ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        return;
    }
    if app.ui.fullscreen {
        set_fullscreen(ctx, app, false);
    } else if app.ui.focus.is_some() {
        set_focus(ctx, app, None);
    }
}

// ==================== Cabeçalho e controles ====================

fn header(ui: &mut egui::Ui, app: &mut Concord, channel_name: &str) {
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
                ui.label(RichText::new(channel_name).size(14.0).strong());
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
                if app.screen_sharing() {
                    ui.add_space(8.0);
                    live_badge(ui);
                    let n = app.model.stream_viewers.len();
                    let who = if n == 1 {
                        "pessoa assistindo"
                    } else {
                        "pessoas assistindo"
                    };
                    ui.label(
                        RichText::new(format!("{} {n} {who}", icon::EYE))
                            .size(12.0)
                            .color(ON_SURFACE_VARIANT),
                    );
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let label = format!("{}  Voltar ao Chat", icon::CHAT_CIRCLE_TEXT);
                    if widgets::text_button(ui, &label, Tone::Neutral, true).clicked() {
                        app.model.view = View::Chat;
                    }
                    let hide = app.settings.hide_no_video;
                    let (label, tip) = if hide {
                        (
                            format!("{}  Mostrar todos", icon::EYE),
                            "Mostrar todos os participantes",
                        )
                    } else {
                        (
                            format!("{}  Ocultar sem vídeo", icon::EYE_SLASH),
                            "Ocultar participantes sem vídeo",
                        )
                    };
                    let tone = if hide { Tone::Accent } else { Tone::Neutral };
                    if widgets::text_button(ui, &label, tone, true)
                        .on_hover_text(tip)
                        .clicked()
                    {
                        app.settings.hide_no_video = !hide;
                        app.settings.save();
                    }
                });
            });
        });
}

fn live_badge(ui: &mut egui::Ui) {
    // Desenhado com tamanho fixo: um Frame dentro de horizontal_centered estica até a
    // altura da barra inteira
    let galley = ui.painter().layout_no_wrap(
        "AO VIVO".into(),
        egui::FontId::proportional(10.0),
        ON_PRIMARY,
    );
    let size = galley.size() + egui::vec2(12.0, 4.0);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(4), PRIMARY);
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, ON_PRIMARY);
}

fn controls(ui: &mut egui::Ui, app: &mut Concord) {
    egui::Panel::bottom("call_controls")
        .exact_size(72.0)
        .show_separator_line(false)
        .frame(egui::Frame::new().fill(alpha(SURFACE_LOW, 0.9)))
        .show(ui, |ui| {
            let muted = app.model.me.as_ref().is_some_and(|m| m.is_muted);
            let deafened = app.model.me.as_ref().is_some_and(|m| m.is_deafened);
            ui.horizontal_centered(|ui| {
                let total = 5.0 * 44.0 + 4.0 * 12.0;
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

                let (glyph, tone, tip) = if app.camera_busy() {
                    (icon::VIDEO_CAMERA, Tone::Neutral, "Ligando a câmera...")
                } else if app.camera_on() {
                    (icon::VIDEO_CAMERA, Tone::Accent, "Desligar Câmera")
                } else {
                    (
                        icon::VIDEO_CAMERA_SLASH,
                        Tone::Neutral,
                        "Ligar Câmera (720p 30 FPS)",
                    )
                };
                let camera = widgets::icon_button(ui, glyph, 44.0, tone, tip);
                if camera.clicked() {
                    app.toggle_camera();
                }
                camera.context_menu(|ui| camera_menu(ui, app));

                let (tone, tip) = if app.screen_sharing() {
                    (Tone::Primary, "Parar Tela")
                } else {
                    (
                        Tone::Neutral,
                        "Compartilhar Tela (720p 30/60 FPS ou 1080p 60 FPS)",
                    )
                };
                if widgets::icon_button(ui, icon::SCREENCAST, 44.0, tone, tip).clicked() {
                    app.toggle_screen_share();
                }

                if widgets::icon_button(
                    ui,
                    icon::PHONE_DISCONNECT,
                    44.0,
                    Tone::Danger,
                    "Desconectar da Chamada",
                )
                .clicked()
                {
                    app.leave_voice();
                }
            });
        });
}

/// Clique direito na câmera: escolher o dispositivo
fn camera_menu(ui: &mut egui::Ui, app: &mut Concord) {
    ui.set_min_width(220.0);
    ui.label(widgets::section_label("Câmera"));
    let cameras = app
        .ui
        .cameras
        .get_or_insert_with(crate::media::video::list_cameras)
        .clone();
    let current = app.settings.camera_device.clone();
    if ui
        .selectable_label(current.is_none(), "Padrão do sistema")
        .clicked()
    {
        app.set_camera_device(None);
        ui.close();
    }
    for name in cameras {
        if ui
            .selectable_label(current.as_deref() == Some(name.as_str()), &name)
            .clicked()
        {
            app.set_camera_device(Some(name));
            ui.close();
        }
    }
}

// ==================== Grade ====================

enum Tile {
    Stream(User),
    Person(User),
}

fn grid_view(ui: &mut egui::Ui, app: &mut Concord) {
    let users: Vec<User> = app.model.users_in_call().into_iter().cloned().collect();
    let has_camera = |app: &Concord, u: &User| {
        u.is_camera_on || app.frames.has(&(u.id.clone(), VideoKind::Camera))
    };
    let mut list: Vec<Tile> = users
        .iter()
        .filter(|u| u.is_screen_sharing)
        .cloned()
        .map(Tile::Stream)
        .collect();
    list.extend(
        users
            .iter()
            .filter(|u| !app.settings.hide_no_video || has_camera(app, u))
            .cloned()
            .map(Tile::Person),
    );

    if list.is_empty() {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() / 2.0 - 40.0);
            ui.label(
                RichText::new(icon::VIDEO_CAMERA_SLASH)
                    .size(32.0)
                    .color(ON_SURFACE_VARIANT),
            );
            ui.label(
                RichText::new("Ninguém está com a câmera ligada")
                    .size(14.0)
                    .color(ON_SURFACE_VARIANT),
            );
            ui.add_space(8.0);
            if widgets::text_button(ui, "Mostrar todos", Tone::Accent, true).clicked() {
                app.settings.hide_no_video = false;
                app.settings.save();
            }
        });
        return;
    }

    let margin = 24.0;
    let area = ui.available_size() - vec2(margin * 2.0, margin * 2.0);
    let (cols, size) = tiles::grid(list.len(), area, GAP, 200.0);
    let rows = list.len().div_ceil(cols);
    let content_h = rows as f32 * size.y + (rows - 1) as f32 * GAP;
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(margin + ((area.y - content_h) / 2.0).max(0.0));
            for row in list.chunks(cols) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = GAP;
                    let row_w = row.len() as f32 * size.x + (row.len() - 1) as f32 * GAP;
                    ui.add_space(((ui.available_width() - row_w) / 2.0).max(margin));
                    for tile in row {
                        match tile {
                            Tile::Stream(u) => stream_tile(ui, app, u, size),
                            Tile::Person(u) => person_tile(ui, app, u, size),
                        }
                    }
                });
                ui.add_space(GAP);
            }
        });
}

/// Nome com o estado do microfone, num rótulo escuro sobre o vídeo
fn name_tag(ui: &egui::Ui, rect: Rect, text: &str, color: Color32) {
    let font = egui::FontId::proportional(12.5);
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, color);
    let pos = rect.left_bottom() + vec2(10.0, -10.0 - galley.size().y - 4.0);
    let bg = Rect::from_min_size(pos - vec2(6.0, 2.0), galley.size() + vec2(12.0, 6.0));
    ui.painter()
        .rect_filled(bg, CornerRadius::same(6), Color32::from_black_alpha(170));
    ui.painter().galley(pos, galley, color);
}

fn person_tile(ui: &mut egui::Ui, app: &mut Concord, u: &User, size: egui::Vec2) {
    let (rect, tile) = ui.allocate_exact_size(size, Sense::click());
    let me = app.model.my_id() == Some(u.id.as_str());
    let speaking = app.model.speaking.contains(&u.id);
    let key = (u.id.clone(), VideoKind::Camera);
    let texture = app.ui.videos.get(ui.ctx(), &app.frames, &key);

    ui.painter()
        .rect_filled(rect, CornerRadius::same(12), SURFACE);
    match &texture {
        Some(texture) => tiles::paint_cover(ui, rect, texture, 12, me),
        None => {
            let side = (rect.height() * 0.42).clamp(40.0, 96.0);
            let av = Rect::from_center_size(rect.center() - vec2(0.0, 10.0), vec2(side, side));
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
        }
    }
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

    let (volume, locally_muted) = app.user_volume(&u.id);
    let mut name = u.nickname.clone();
    if me {
        name.push_str(" (você)");
    }
    if locally_muted {
        name.push_str(&format!(" {}", icon::SPEAKER_SLASH));
    }
    if u.is_muted {
        name.push_str(&format!(" {}", icon::MICROPHONE_SLASH));
    }
    if u.is_deafened {
        name.push_str(&format!(" {}", icon::HEADPHONES));
    }
    let color = if u.is_muted || u.is_deafened {
        ON_SURFACE_VARIANT
    } else {
        ON_SURFACE
    };
    name_tag(ui, rect, &name, color);

    if texture.is_some() {
        if tile.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if tile.clicked() {
            set_focus(ui.ctx(), app, Some(Focus::User(u.id.clone())));
        }
    }
    // Volume e mute só para mim (clique direito, como no app antigo)
    if !me {
        tile.on_hover_text("Clique direito: volume")
            .context_menu(|ui| user_menu(ui, app, &u.id, &u.nickname, volume, locally_muted));
    }
}

fn stream_tile(ui: &mut egui::Ui, app: &mut Concord, u: &User, size: egui::Vec2) {
    let (rect, tile) = ui.allocate_exact_size(size, Sense::click());
    let me = app.model.my_id() == Some(u.id.as_str());
    let watching = app.is_watching(&u.id);
    ui.painter()
        .rect_filled(rect, CornerRadius::same(12), SURFACE_HIGH);

    if watching {
        let key = (u.id.clone(), VideoKind::Screen);
        match app.ui.videos.get(ui.ctx(), &app.frames, &key) {
            Some(texture) => tiles::paint_contain(ui, rect, &texture, 12, false),
            None => loading(ui, rect, "Carregando transmissão..."),
        }
        if tile.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if tile.clicked() {
            set_focus(ui.ctx(), app, Some(Focus::Stream(u.id.clone())));
        }
        if !me && tile.hovered() {
            let at = Rect::from_min_size(rect.right_top() + vec2(-170.0, 10.0), vec2(160.0, 32.0));
            let stop = overlay(ui, at, egui::Align::Max, |ui| {
                widgets::text_button(
                    ui,
                    &format!("{}  Parar de assistir", icon::EYE_SLASH),
                    Tone::Danger,
                    true,
                )
            });
            if stop.clicked() {
                app.set_watching(&u.id, false);
            }
        }
    } else {
        // Ainda não assiste: convite com o preset (o vídeo só baixa depois do clique)
        let center = rect.center();
        ui.painter().text(
            center - vec2(0.0, 34.0),
            egui::Align2::CENTER_CENTER,
            icon::MONITOR_PLAY,
            egui::FontId::proportional(34.0),
            alpha(PRIMARY, 0.9),
        );
        ui.painter().text(
            center,
            egui::Align2::CENTER_CENTER,
            format!("{} está transmitindo", u.nickname),
            egui::FontId::proportional(13.5),
            ON_SURFACE,
        );
        if let Some(p) = u.screen_preset.as_deref() {
            ui.painter().text(
                center + vec2(0.0, 18.0),
                egui::Align2::CENTER_CENTER,
                preset(p).name,
                egui::FontId::monospace(11.0),
                ON_SURFACE_VARIANT,
            );
        }
        let at = Rect::from_center_size(center + vec2(0.0, 50.0), vec2(170.0, 32.0));
        let watch = overlay(ui, at, egui::Align::Center, |ui| {
            widgets::text_button(ui, &format!("{}  Assistir", icon::EYE), Tone::Primary, true)
        });
        if watch.clicked() || tile.clicked() {
            app.set_watching(&u.id, true);
        }
    }

    let border = if watching {
        alpha(PRIMARY, 0.6)
    } else {
        alpha(OUTLINE_VARIANT, 0.6)
    };
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(12),
        Stroke::new(1.5, border),
        egui::StrokeKind::Inside,
    );
    let label = if me {
        format!("{} Sua transmissão", icon::SCREENCAST)
    } else {
        format!("{} {}", icon::SCREENCAST, u.nickname)
    };
    name_tag(ui, rect, &label, ON_SURFACE);
    overlay(
        ui,
        Rect::from_min_size(rect.left_top() + vec2(10.0, 10.0), vec2(80.0, 20.0)),
        egui::Align::Min,
        live_badge,
    );
}

/// Widgets por cima de um bloco, sem ocupar espaço no layout da grade
fn overlay<R>(
    ui: &mut egui::Ui,
    rect: Rect,
    align: egui::Align,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let layout = match align {
        egui::Align::Min => egui::Layout::left_to_right(egui::Align::Center),
        egui::Align::Center => egui::Layout::centered_and_justified(egui::Direction::LeftToRight),
        egui::Align::Max => egui::Layout::right_to_left(egui::Align::Center),
    };
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(layout));
    add(&mut child)
}

fn loading(ui: &egui::Ui, rect: Rect, text: &str) {
    ui.painter()
        .rect_filled(rect, CornerRadius::same(12), Color32::BLACK);
    let spinner = Rect::from_center_size(rect.center() - vec2(0.0, 14.0), vec2(20.0, 20.0));
    egui::Spinner::new().color(SECONDARY).paint_at(ui, spinner);
    ui.painter().text(
        rect.center() + vec2(0.0, 14.0),
        egui::Align2::CENTER_CENTER,
        text,
        egui::FontId::proportional(12.0),
        ON_SURFACE_VARIANT,
    );
}

// ==================== Destaque ====================

fn focus_view(ui: &mut egui::Ui, app: &mut Concord, focus: &Focus) {
    let (id, kind) = match focus {
        Focus::Stream(id) => (id.clone(), VideoKind::Screen),
        Focus::User(id) => (id.clone(), VideoKind::Camera),
    };
    let user = app
        .model
        .users_in_call()
        .into_iter()
        .find(|u| u.id == id)
        .cloned();
    let Some(user) = user else { return };
    let me = app.model.my_id() == Some(id.as_str());
    let own_camera = me && kind == VideoKind::Camera;

    // Barra do destaque
    ui.horizontal(|ui| {
        if kind == VideoKind::Screen {
            live_badge(ui);
        }
        let title = match (kind, me) {
            (VideoKind::Screen, true) => "Sua transmissão".to_string(),
            (VideoKind::Screen, false) => format!("Transmissão de {}", user.nickname),
            (VideoKind::Camera, _) => user.nickname.clone(),
        };
        ui.label(RichText::new(title).size(14.0).strong());
        if kind == VideoKind::Screen
            && let Some(p) = user.screen_preset.as_deref()
            && STREAM_PRESETS.iter().any(|x| x.key == p)
        {
            ui.label(
                RichText::new(preset(p).name)
                    .monospace()
                    .size(11.0)
                    .color(ON_SURFACE_VARIANT),
            );
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let ctx = ui.ctx().clone();
            if widgets::text_button(
                ui,
                &format!("{}  Voltar à grade", icon::SQUARES_FOUR),
                Tone::Neutral,
                true,
            )
            .on_hover_text("Voltar à grade (Esc)")
            .clicked()
            {
                set_focus(&ctx, app, None);
                return;
            }
            let (glyph, tip) = if app.ui.fullscreen {
                (icon::CORNERS_IN, "Sair da Tela Cheia")
            } else {
                (icon::CORNERS_OUT, "Tela Cheia")
            };
            if widgets::icon_button(ui, glyph, 32.0, Tone::Neutral, tip).clicked() {
                let on = !app.ui.fullscreen;
                set_fullscreen(&ctx, app, on);
            }
            if kind == VideoKind::Screen && !me {
                if widgets::text_button(
                    ui,
                    &format!("{}  Parar de assistir", icon::EYE_SLASH),
                    Tone::Danger,
                    true,
                )
                .clicked()
                {
                    app.set_watching(&id, false);
                }
                stream_audio(ui, app, &id);
            }
        });
    });
    ui.add_space(8.0);

    let (rect, resp) = ui.allocate_exact_size(ui.available_size(), Sense::click());
    match app
        .ui
        .videos
        .get(ui.ctx(), &app.frames, &(id.clone(), kind))
    {
        Some(texture) => tiles::paint_contain(ui, rect, &texture, 12, own_camera),
        None => loading(ui, rect, "Carregando vídeo..."),
    }
    if resp.double_clicked() {
        let on = !app.ui.fullscreen;
        set_fullscreen(ui.ctx(), app, on);
    }
}

/// Volume e mute do áudio da transmissão (só para mim)
fn stream_audio(ui: &mut egui::Ui, app: &mut Concord, id: &str) {
    let (volume, muted) = app.stream_volume(id);
    let mut v = volume;
    ui.spacing_mut().slider_width = 110.0;
    if ui
        .add_enabled(
            !muted,
            egui::Slider::new(&mut v, 0..=200).suffix("%").step_by(5.0),
        )
        .on_hover_text("Volume da transmissão")
        .changed()
    {
        app.set_stream_volume(id, v);
    }
    let (glyph, tone, tip) = if muted {
        (icon::SPEAKER_SLASH, Tone::Danger, "Desmutar Transmissão")
    } else {
        (icon::SPEAKER_HIGH, Tone::Neutral, "Mutar Transmissão")
    };
    if widgets::icon_button(ui, glyph, 32.0, tone, tip).clicked() {
        app.toggle_stream_mute(id);
    }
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
