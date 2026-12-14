//! Modais: conectar, criar canal, confirmar exclusão, aviso e visualizador de imagem.

use concord_protocol::ChannelType;
use egui::{RichText, Sense, Stroke, vec2};
use egui_phosphor::regular as icon;

use super::{
    theme::*,
    widgets::{self, Tone},
};
use crate::{
    app::Concord,
    config::DEFAULT_SERVER,
    media::{system_audio, video},
};

const LOGO_PNG: &[u8] = include_bytes!("../../assets/logo-mark.png");

pub fn show(ctx: &egui::Context, app: &mut Concord) {
    if app.ui.connect_open {
        connect(ctx, app);
    }
    if app.ui.create_open {
        create_channel(ctx, app);
    }
    if app.ui.confirm_delete.is_some() {
        confirm_delete(ctx, app);
    }
    if app.ui.viewing_image.is_some() {
        image_viewer(ctx, app);
    }
    if app.ui.screen_picker.is_some() {
        screen_picker(ctx, app);
    }
    // Aviso por último: fica por cima dos outros
    if app.ui.alert.is_some() {
        alert(ctx, app);
    }
}

fn modal_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(SURFACE)
        .stroke(Stroke::new(1.0, alpha(PRIMARY, 0.3)))
        .corner_radius(12)
        .shadow(egui::Shadow {
            offset: [0, 20],
            blur: 50,
            spread: 0,
            color: alpha(egui::Color32::BLACK, 0.6),
        })
}

fn modal(id: &str) -> egui::Modal {
    egui::Modal::new(egui::Id::unique(id))
        .backdrop_color(alpha(BACKGROUND, 0.8))
        .frame(modal_frame())
}

fn error_box(ui: &mut egui::Ui, msg: &str) {
    egui::Frame::new()
        .fill(ERROR_CONTAINER)
        .stroke(Stroke::new(1.0, alpha(ERROR, 0.5)))
        .corner_radius(4)
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(msg).size(12.0).color(ON_ERROR_CONTAINER));
        });
}

fn field_label(ui: &mut egui::Ui, glyph: &str, glyph_color: egui::Color32, text: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.label(RichText::new(glyph).size(13.0).color(glyph_color));
        ui.label(widgets::section_label(text));
        ui.label(RichText::new("*").size(11.0).color(ERROR));
    });
}

/// Boas-vindas: apelido + endereço do servidor
fn connect(ctx: &egui::Context, app: &mut Concord) {
    // Sem apelido ainda não dá para fechar o modal
    let closable = app.model.me.is_some();
    let resp = modal("connect_modal").show(ctx, |ui| {
        ui.set_width(440.0);
        ui.spacing_mut().item_spacing.y = 8.0;

        // Banner com o logo
        let (banner, _) = ui.allocate_exact_size(vec2(440.0, 96.0), Sense::hover());
        ui.painter().rect_filled(
            banner,
            egui::CornerRadius { nw: 12, ne: 12, sw: 0, se: 0 },
            SURFACE_LOWEST,
        );
        grid(ui, banner);
        ui.painter().line_segment(
            [banner.left_bottom(), banner.right_bottom()],
            Stroke::new(1.0, alpha(PRIMARY, 0.3)),
        );
        let logo = egui::Rect::from_center_size(banner.center_bottom(), vec2(64.0, 64.0));
        ui.painter().rect_filled(logo.expand(4.0), 16, SURFACE);
        ui.painter().rect_filled(logo, 12, SURFACE_HIGH);
        widgets::glow(ui, logo, PRIMARY, 12);
        egui::Image::from_bytes("bytes://logo-mark.png", LOGO_PNG).paint_at(ui, logo.shrink(10.0));

        egui::Frame::new()
            .inner_margin(egui::Margin { left: 24, right: 24, top: 40, bottom: 20 })
            .show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("Bem-vindo ao Concord!").size(20.0).strong());
                    ui.label(
                        RichText::new(
                            "Zero burocracia: sem conta, sem e-mail e sem senha. Escolha seu apelido e entre direto na chamada.",
                        )
                        .size(12.0)
                        .color(ON_SURFACE_VARIANT),
                    );
                });
                if let Some(err) = &app.ui.connect_error {
                    ui.add_space(4.0);
                    error_box(ui, err);
                }
                ui.add_space(10.0);
                field_label(ui, icon::USER, PRIMARY, "Seu Apelido");
                let nick = widgets::text_field(ui, &mut app.ui.connect_nick, "Ex: Rafael, DevGamer, etc.", 32);
                if !nick.has_focus() && app.ui.connect_nick.is_empty() && !ui.memory(|m| m.focused().is_some()) {
                    nick.request_focus();
                }
                ui.add_space(6.0);
                field_label(ui, icon::HARD_DRIVES, SECONDARY, "Endereço do Servidor (IP:Porta)");
                let server = widgets::text_field(
                    ui,
                    &mut app.ui.connect_server,
                    &format!("Ex: {DEFAULT_SERVER} ou localhost:3002"),
                    200,
                );
                ui.label(
                    RichText::new(format!(
                        "Servidor configurado para {DEFAULT_SERVER} (ou localhost:3002 se estiver neste PC)."
                    ))
                    .size(11.0)
                    .color(ON_SURFACE_VARIANT),
                );
                ui.add_space(12.0);

                let enter = (nick.lost_focus() || server.lost_focus())
                    && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let label = format!("Entrar no Concord  {}", icon::ARROW_RIGHT);
                let clicked = ui
                    .vertical_centered_justified(|ui| widgets::text_button(ui, &label, Tone::Primary, true))
                    .inner
                    .clicked();
                if clicked || enter {
                    submit_connect(app);
                }
            });

        // Rodapé
        egui::Frame::new()
            .fill(SURFACE_LOWEST)
            .inner_margin(egui::Margin::symmetric(24, 10))
            .corner_radius(egui::CornerRadius { nw: 0, ne: 0, sw: 12, se: 12 })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new(icon::SHIELD_CHECK).size(14.0).color(SECONDARY));
                    ui.label(RichText::new("Transmissão 720p 60FPS ativada").size(11.0).color(ON_SURFACE_VARIANT));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new("Sem cadastro necessário").size(11.0).color(ON_SURFACE_VARIANT));
                    });
                });
            });
    });
    if closable && resp.should_close() {
        app.ui.connect_open = false;
    }
}

/// Grade sutil do banner (o `.bg-grid` do CSS antigo)
fn grid(ui: &egui::Ui, rect: egui::Rect) {
    let stroke = Stroke::new(1.0, alpha(OUTLINE_VARIANT, 0.25));
    let mut x = rect.left();
    while x < rect.right() {
        ui.painter().vline(x, rect.y_range(), stroke);
        x += 32.0;
    }
    let mut y = rect.top();
    while y < rect.bottom() {
        ui.painter().hline(rect.x_range(), y, stroke);
        y += 32.0;
    }
}

fn submit_connect(app: &mut Concord) {
    let nick = app.ui.connect_nick.trim().to_string();
    let server = app.ui.connect_server.trim().to_string();
    if nick.is_empty() {
        app.ui.connect_error = Some("Por favor, informe seu apelido.".into());
        return;
    }
    if server.is_empty() {
        app.ui.connect_error = Some("Por favor, informe o endereço do servidor.".into());
        return;
    }
    app.ui.connect_error = None;
    app.ui.connect_open = false;
    app.connect(&nick, &server);
}

fn create_channel(ctx: &egui::Context, app: &mut Concord) {
    let mut close = false;
    let resp = modal("create_channel").show(ctx, |ui| {
        ui.set_width(420.0);
        egui::Frame::new()
            .inner_margin(egui::Margin::same(16))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Criar Canal").size(17.0).strong());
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
        egui::Frame::new()
            .inner_margin(egui::Margin::same(20))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                if let Some(err) = &app.ui.create_error {
                    error_box(ui, err);
                }
                ui.label(widgets::section_label("Tipo de Canal"));
                for (kind, glyph, title, desc) in [
                    (
                        ChannelType::Voice,
                        icon::SPEAKER_HIGH,
                        "Voz (Call)",
                        "Converse por voz, compartilhe tela a 720p 60FPS.",
                    ),
                    (
                        ChannelType::Text,
                        icon::HASH,
                        "Texto",
                        "Envie mensagens, links e avisos no chat.",
                    ),
                ] {
                    let selected = app.ui.create_kind == kind;
                    let frame = egui::Frame::new()
                        .fill(if selected {
                            alpha(SECONDARY_CONTAINER, 0.2)
                        } else {
                            alpha(SURFACE_LOW, 0.5)
                        })
                        .stroke(Stroke::new(
                            2.0,
                            if selected {
                                SECONDARY
                            } else {
                                alpha(OUTLINE_VARIANT, 0.4)
                            },
                        ))
                        .corner_radius(8)
                        .inner_margin(egui::Margin::same(12));
                    let r = frame.show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let c = if selected {
                                SECONDARY
                            } else {
                                ON_SURFACE_VARIANT
                            };
                            ui.label(RichText::new(glyph).size(24.0).color(c));
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                ui.label(RichText::new(title).size(13.5).strong());
                                ui.label(RichText::new(desc).size(12.0).color(ON_SURFACE_VARIANT));
                            });
                        });
                    });
                    if ui
                        .interact(r.response.rect, ui.scope_id().with(title), Sense::click())
                        .clicked()
                    {
                        app.ui.create_kind = kind;
                    }
                }
                ui.add_space(6.0);
                ui.label(widgets::section_label("Nome do Canal"));
                let hint = if app.ui.create_kind == ChannelType::Voice {
                    "Ex: Jogos, Call 2, Squad"
                } else {
                    "Ex: bate-papo, memes"
                };
                let name = widgets::text_field(ui, &mut app.ui.create_name, hint, 40);
                name.request_focus();
                let enter = name.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.add_space(10.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let create =
                        widgets::text_button(ui, "Criar Canal", Tone::Primary, true).clicked();
                    if widgets::text_button(ui, "Cancelar", Tone::Neutral, true).clicked() {
                        close = true;
                    }
                    if create || enter {
                        let name = app.ui.create_name.trim().to_string();
                        if name.is_empty() {
                            app.ui.create_error = Some("Informe um nome para o canal.".into());
                        } else {
                            app.create_channel(&name, app.ui.create_kind);
                            close = true;
                        }
                    }
                });
            });
    });
    if close || resp.should_close() {
        app.ui.create_open = false;
    }
}

fn confirm_delete(ctx: &egui::Context, app: &mut Concord) {
    let Some(channel) = app.ui.confirm_delete.clone() else {
        return;
    };
    let kind = if channel.kind == ChannelType::Voice {
        "voz"
    } else {
        "texto"
    };
    let mut close = false;
    let resp = modal("confirm_delete").show(ctx, |ui| {
        ui.set_width(380.0);
        egui::Frame::new()
            .inner_margin(egui::Margin::same(20))
            .show(ui, |ui| {
                ui.label(RichText::new("Excluir canal").size(17.0).strong());
                ui.add_space(6.0);
                ui.label(
                    RichText::new(format!(
                        "Tem certeza que deseja excluir o canal de {kind} \"{}\"?",
                        channel.name
                    ))
                    .color(ON_SURFACE_VARIANT),
                );
                ui.add_space(14.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::text_button(ui, "Excluir", Tone::Danger, true).clicked() {
                        app.delete_channel(&channel.id);
                        close = true;
                    }
                    if widgets::text_button(ui, "Cancelar", Tone::Neutral, true).clicked() {
                        close = true;
                    }
                });
            });
    });
    if close || resp.should_close() {
        app.ui.confirm_delete = None;
    }
}

fn alert(ctx: &egui::Context, app: &mut Concord) {
    let Some(msg) = app.ui.alert.clone() else {
        return;
    };
    let mut close = false;
    let resp = modal("alert").show(ctx, |ui| {
        ui.set_width(420.0);
        egui::Frame::new()
            .inner_margin(egui::Margin::same(20))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(icon::WARNING).size(20.0).color(TERTIARY));
                    ui.label(RichText::new("Concord").size(16.0).strong());
                });
                ui.add_space(8.0);
                ui.add(egui::Label::new(RichText::new(&msg).color(ON_SURFACE)).wrap());
                ui.add_space(14.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::text_button(ui, "OK", Tone::Primary, true).clicked() {
                        close = true;
                    }
                });
            });
    });
    if close || resp.should_close() {
        app.ui.alert = None;
    }
}

fn image_viewer(ctx: &egui::Context, app: &mut Concord) {
    let Some(data_url) = app.ui.viewing_image.clone() else {
        return;
    };
    let mut close = false;
    let screen = ctx.content_rect();
    let resp = egui::Modal::new(egui::Id::unique("image_viewer"))
        .backdrop_color(alpha(BACKGROUND, 0.9))
        .frame(egui::Frame::NONE)
        .show(ctx, |ui| {
            ui.vertical_centered(|ui| {
                match app.images.get(ctx, &data_url) {
                    Some(tex) => {
                        let s = tex.resolution_vec2();
                        let max = vec2(screen.width() * 0.9, screen.height() * 0.8);
                        let scale = (max.x / s.x).min(max.y / s.y).min(1.0);
                        let r = ui.add(egui::Image::new((tex.id(), s * scale)).corner_radius(12));
                        ui.painter().rect_stroke(
                            r.rect,
                            12,
                            Stroke::new(1.0, alpha(PRIMARY, 0.3)),
                            egui::StrokeKind::Outside,
                        );
                    }
                    None => {
                        ui.add(egui::Spinner::new().size(40.0).color(SECONDARY));
                    }
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let download = format!("{}  Baixar Original", icon::DOWNLOAD_SIMPLE);
                    if widgets::text_button(ui, &download, Tone::Accent, true).clicked() {
                        app.save_image(data_url.clone());
                    }
                    let label = format!("{}  Fechar", icon::X);
                    if widgets::text_button(ui, &label, Tone::Danger, true).clicked() {
                        close = true;
                    }
                });
            });
        });
    if close || resp.should_close() {
        app.ui.viewing_image = None;
    }
}

/// "Transmitir Sua Tela": preset, tela ou janela e áudio do sistema
fn screen_picker(ctx: &egui::Context, app: &mut Concord) {
    let Some(mut picker) = app.ui.screen_picker.take() else {
        return;
    };
    let mut close = false;
    let mut start = false;
    let system_picker = picker.system_picker;
    let resp = modal("screen_picker").show(ctx, |ui| {
        ui.set_width(560.0);
        egui::Frame::new()
            .inner_margin(egui::Margin::same(16))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(icon::MONITOR).size(20.0).color(PRIMARY));
                    ui.label(RichText::new("Transmitir Sua Tela").size(17.0).strong());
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
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(16, 12))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                ui.horizontal(|ui| {
                    ui.label(RichText::new(icon::LIGHTNING).size(13.0).color(SECONDARY));
                    ui.label(widgets::section_label("Resolução e Taxa de Quadros (FPS)"));
                });
                ui.columns(3, |cols| {
                    for (col, (p, note)) in cols.iter_mut().zip(video::STREAM_PRESETS.iter().zip([
                        "Economia",
                        "Fluidez (Recomendado)",
                        "Full HD Máxima Nitidez",
                    ])) {
                        let selected = picker.preset == *p;
                        let r = egui::Frame::new()
                            .fill(if selected {
                                alpha(SECONDARY_CONTAINER, 0.3)
                            } else {
                                SURFACE_LOWEST
                            })
                            .stroke(Stroke::new(
                                1.5,
                                if selected {
                                    SECONDARY
                                } else {
                                    alpha(OUTLINE_VARIANT, 0.8)
                                },
                            ))
                            .corner_radius(8)
                            .inner_margin(egui::Margin::same(8))
                            .show(col, |ui| {
                                ui.set_width(ui.available_width());
                                ui.vertical_centered(|ui| {
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    let res = if p.height == 1080 { "1080p" } else { "720p" };
                                    ui.label(RichText::new(res).size(13.0).strong());
                                    ui.label(
                                        RichText::new(format!("{} FPS", p.fps))
                                            .monospace()
                                            .size(11.0)
                                            .color(if p.fps == 60 {
                                                SECONDARY
                                            } else {
                                                ON_SURFACE_VARIANT
                                            }),
                                    );
                                    ui.label(
                                        RichText::new(note).size(10.0).color(ON_SURFACE_VARIANT),
                                    );
                                });
                            });
                        let click = r.response.interact(Sense::click());
                        if click.hovered() {
                            col.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        if click.clicked() {
                            picker.preset = *p;
                        }
                    }
                });

                ui.add_space(4.0);
                if system_picker {
                    ui.label(
                        RichText::new(
                            "O sistema vai perguntar qual tela ou janela você quer compartilhar.",
                        )
                        .size(12.5)
                        .color(ON_SURFACE_VARIANT),
                    );
                } else {
                    source_list(ui, &mut picker);
                }

                ui.add_space(4.0);
                let audio = system_audio::supported();
                ui.add_enabled_ui(audio, |ui| {
                    ui.horizontal(|ui| {
                        ui.checkbox(
                            &mut picker.with_audio,
                            "Compartilhar áudio do sistema/jogos",
                        );
                        let note = if audio {
                            "Sem o som do próprio Concord"
                        } else {
                            "Disponível só no Windows"
                        };
                        ui.label(RichText::new(note).size(11.0).color(ON_SURFACE_VARIANT));
                    });
                });
            });
        ui.separator();
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(16, 12))
            .show(ui, |ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let ready = system_picker || picker.selected_source().is_some();
                    if widgets::text_button(
                        ui,
                        &format!("{}  Transmitir", icon::SCREENCAST),
                        Tone::Primary,
                        ready,
                    )
                    .clicked()
                    {
                        start = true;
                    }
                    if widgets::text_button(ui, "Cancelar", Tone::Neutral, true).clicked() {
                        close = true;
                    }
                });
            });
    });
    if start {
        let source = picker.selected_source();
        let with_audio = picker.with_audio && system_audio::supported();
        app.start_screen_share(source, picker.preset, with_audio);
    } else if !close && !resp.should_close() {
        app.ui.screen_picker = Some(picker);
    }
}

fn source_list(ui: &mut egui::Ui, picker: &mut crate::ui::ScreenPicker) {
    let Some(sources) = picker.sources.clone() else {
        ui.horizontal(|ui| {
            ui.add(egui::Spinner::new().color(SECONDARY));
            ui.label(
                RichText::new("Procurando telas e janelas...")
                    .size(12.5)
                    .color(ON_SURFACE_VARIANT),
            );
        });
        return;
    };
    let screens = sources.iter().filter(|s| !s.is_window).count();
    let windows = sources.len() - screens;
    ui.horizontal(|ui| {
        for (is_window, glyph, label, n) in [
            (false, icon::MONITOR, "Telas Inteiras", screens),
            (true, icon::APP_WINDOW, "Janelas", windows),
        ] {
            let active = picker.windows_tab == is_window;
            let text = RichText::new(format!("{glyph} {label} ({n})"))
                .size(13.0)
                .strong()
                .color(if active {
                    SECONDARY
                } else {
                    ON_SURFACE_VARIANT
                });
            if ui.selectable_label(active, text).clicked() && !active {
                picker.windows_tab = is_window;
                picker.selected = sources
                    .iter()
                    .find(|s| s.is_window == is_window)
                    .map(|s| s.id);
            }
        }
    });
    let current = picker.selected_source().map(|s| s.id);
    egui::ScrollArea::vertical()
        .max_height(220.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let tab: Vec<_> = sources
                .iter()
                .filter(|s| s.is_window == picker.windows_tab)
                .collect();
            if tab.is_empty() {
                ui.label(
                    RichText::new("Nada para mostrar aqui.")
                        .size(12.5)
                        .color(ON_SURFACE_VARIANT),
                );
            }
            for s in tab {
                let selected = current == Some(s.id);
                let r = egui::Frame::new()
                    .fill(if selected {
                        alpha(SECONDARY_CONTAINER, 0.25)
                    } else {
                        SURFACE_LOW
                    })
                    .stroke(Stroke::new(
                        1.0,
                        if selected {
                            SECONDARY
                        } else {
                            alpha(OUTLINE_VARIANT, 0.5)
                        },
                    ))
                    .corner_radius(6)
                    .inner_margin(egui::Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let glyph = if s.is_window {
                                icon::APP_WINDOW
                            } else {
                                icon::MONITOR
                            };
                            ui.label(RichText::new(glyph).size(16.0).color(if selected {
                                SECONDARY
                            } else {
                                ON_SURFACE_VARIANT
                            }));
                            widgets::truncated(ui, RichText::new(&s.title).size(12.5));
                            if selected {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.label(
                                            RichText::new(icon::CHECK_CIRCLE)
                                                .size(16.0)
                                                .color(SECONDARY),
                                        );
                                    },
                                );
                            }
                        });
                    });
                let click = r.response.interact(Sense::click());
                if click.clicked() {
                    picker.selected = Some(s.id);
                }
                ui.add_space(2.0);
            }
        });
}
