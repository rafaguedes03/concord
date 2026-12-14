//! Interface em egui. Cada arquivo corresponde a um componente React do app antigo.

mod call_view;
mod channel_sidebar;
mod chat;
mod dialogs;
#[cfg(test)]
mod preview;
mod server_sidebar;
mod settings;
pub mod theme;
mod title_bar;
mod video;
mod voice_dock;
pub mod widgets;

use concord_protocol::{Channel, ChannelType};
use egui::{CursorIcon, Pos2, ResizeDirection, ViewportCommand};

use crate::{
    app::Concord,
    config::Settings,
    media::video::{ScreenSource, StreamPreset, preset},
    state::View,
};

/// O que está em destaque na call
#[derive(Debug, Clone, PartialEq)]
pub enum Focus {
    Stream(String),
    User(String),
}

/// Seletor "Transmitir Sua Tela"
pub struct ScreenPicker {
    /// None enquanto a lista carrega
    pub sources: Option<Vec<ScreenSource>>,
    pub windows_tab: bool,
    pub selected: Option<u64>,
    pub preset: StreamPreset,
    pub with_audio: bool,
    /// Wayland: quem escolhe a tela é o portal do sistema
    pub system_picker: bool,
}

impl Default for ScreenPicker {
    fn default() -> Self {
        Self {
            sources: None,
            windows_tab: false,
            selected: None,
            preset: preset("720p60"),
            with_audio: false,
            system_picker: false,
        }
    }
}

impl ScreenPicker {
    pub fn set_sources(&mut self, sources: Vec<ScreenSource>) {
        self.selected = sources
            .iter()
            .find(|s| !s.is_window)
            .or(sources.first())
            .map(|s| s.id);
        self.sources = Some(sources);
    }

    pub fn selected_source(&self) -> Option<ScreenSource> {
        let tab: Vec<_> = self
            .sources
            .iter()
            .flatten()
            .filter(|s| s.is_window == self.windows_tab)
            .collect();
        tab.iter()
            .find(|s| Some(s.id) == self.selected)
            .or(tab.first())
            .map(|s| (*s).clone())
    }
}

/// Estado só da interface (campos de formulário, modais abertos...)
pub struct UiState {
    pub connect_open: bool,
    pub connect_nick: String,
    pub connect_server: String,
    pub connect_error: Option<String>,

    pub create_open: bool,
    pub create_kind: ChannelType,
    pub create_name: String,
    pub create_error: Option<String>,

    pub settings: Option<settings::SettingsForm>,
    pub confirm_delete: Option<Channel>,
    pub alert: Option<String>,
    /// Imagem aberta no visualizador (data URL)
    pub viewing_image: Option<String>,

    pub chat_input: String,
    pub attached_image: Option<String>,
    pub scroll_chat_to_bottom: bool,

    pub screen_picker: Option<ScreenPicker>,
    pub focus: Option<Focus>,
    pub fullscreen: bool,
    pub videos: video::VideoTextures,
    /// Câmeras disponíveis (lidas na primeira vez que o menu abre)
    pub cameras: Option<Vec<String>>,
}

impl UiState {
    pub fn new(settings: &Settings) -> Self {
        Self {
            connect_open: settings.nickname.is_empty(),
            connect_nick: settings.nickname.clone(),
            connect_server: settings.server.clone(),
            connect_error: None,
            create_open: false,
            create_kind: ChannelType::Voice,
            create_name: String::new(),
            create_error: None,
            settings: None,
            confirm_delete: None,
            alert: None,
            viewing_image: None,
            chat_input: String::new(),
            attached_image: None,
            scroll_chat_to_bottom: false,
            screen_picker: None,
            focus: None,
            fullscreen: false,
            videos: Default::default(),
            cameras: None,
        }
    }

    pub fn open_connect(&mut self, settings: &Settings) {
        self.connect_open = true;
        self.connect_nick = settings.nickname.clone();
        self.connect_server = settings.server.clone();
        self.connect_error = None;
    }

    pub fn open_create(&mut self, kind: ChannelType) {
        self.create_open = true;
        self.create_kind = kind;
        self.create_name.clear();
        self.create_error = None;
    }

    /// Câmera em destaque (recebe a melhor qualidade)
    pub fn focused_camera(&self) -> Option<&str> {
        match &self.focus {
            Some(Focus::User(id)) => Some(id),
            _ => None,
        }
    }

    pub(crate) fn any_modal_open(&self) -> bool {
        self.screen_picker.is_some()
            || self.connect_open
            || self.create_open
            || self.settings.is_some()
            || self.confirm_delete.is_some()
            || self.alert.is_some()
            || self.viewing_image.is_some()
    }
}

pub struct ConcordUi {
    pub app: Concord,
    _tray: Option<tray_icon::TrayIcon>,
}

impl ConcordUi {
    pub fn new(app: Concord, tray: Option<tray_icon::TrayIcon>) -> Self {
        Self { app, _tray: tray }
    }
}

impl eframe::App for ConcordUi {
    /// Roda também com a janela escondida na bandeja
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.app.tick(ctx);

        // Fechar a janela só esconde; a call continua (sair é pela bandeja)
        if ctx.input(|i| i.viewport().close_requested()) {
            if self.app.quitting {
                self.app.shutdown();
            } else {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.app.hide_window(ctx);
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        draw(ui, &mut self.app);
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        theme::BACKGROUND.to_normalized_gamma_f32()
    }
}

/// Desenha a janela inteira (separado do `eframe::App` para as prévias de teste)
pub fn draw(ui: &mut egui::Ui, app: &mut Concord) {
    let ctx = ui.ctx().clone();
    app.images.begin_frame(&ctx);

    let in_call = app.model.view == View::Call && app.model.voice_channel.is_some();
    // Tela cheia: só o vídeo em destaque
    if app.ui.fullscreen && !(in_call && app.ui.focus.is_some()) {
        app.ui.fullscreen = false;
        ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
    }
    if app.ui.fullscreen {
        egui::CentralPanel::no_frame().show(ui, |ui| call_view::show_fullscreen(ui, app));
        dialogs::show(&ctx, app);
        app.images.end_frame();
        return;
    }

    title_bar::show(ui, app);
    if app.model.update.is_some() {
        title_bar::update_banner(ui, app);
    }
    server_sidebar::show(ui, app);
    channel_sidebar::show(ui, app);
    egui::CentralPanel::no_frame().show(ui, |ui| {
        if in_call {
            call_view::show(ui, app);
        } else {
            chat::show(ui, app);
            voice_dock::show(ui, app);
        }
    });

    // Ctrl+V com imagem no chat
    if !in_call && !app.ui.any_modal_open() && paste_requested(&ctx) {
        app.paste_chat_image();
    }

    dialogs::show(&ctx, app);
    settings::show(&ctx, app);
    resize_edges(&ctx);
    app.images.end_frame();
}

fn paste_requested(ctx: &egui::Context) -> bool {
    ctx.input(|i| {
        i.events.iter().any(|e| match e {
            egui::Event::Paste(_) => true,
            egui::Event::Key {
                key: egui::Key::V,
                pressed: true,
                modifiers,
                ..
            } => modifiers.command,
            _ => false,
        })
    })
}

/// Bordas para redimensionar a janela sem moldura do sistema
fn resize_edges(ctx: &egui::Context) {
    const EDGE: f32 = 5.0;
    if ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
        return;
    }
    let screen = ctx.content_rect();
    let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) else {
        return;
    };
    let dir = edge_direction(screen, pos, EDGE);
    let Some(dir) = dir else { return };
    ctx.set_cursor_icon(match dir {
        ResizeDirection::North | ResizeDirection::South => CursorIcon::ResizeVertical,
        ResizeDirection::East | ResizeDirection::West => CursorIcon::ResizeHorizontal,
        ResizeDirection::NorthWest | ResizeDirection::SouthEast => CursorIcon::ResizeNwSe,
        ResizeDirection::NorthEast | ResizeDirection::SouthWest => CursorIcon::ResizeNeSw,
    });
    if ctx.input(|i| i.pointer.primary_pressed()) {
        ctx.send_viewport_cmd(ViewportCommand::BeginResize(dir));
    }
}

fn edge_direction(rect: egui::Rect, p: Pos2, edge: f32) -> Option<ResizeDirection> {
    let left = p.x - rect.left() < edge;
    let right = rect.right() - p.x < edge;
    let top = p.y - rect.top() < edge;
    let bottom = rect.bottom() - p.y < edge;
    Some(match (left, right, top, bottom) {
        (true, _, true, _) => ResizeDirection::NorthWest,
        (_, true, true, _) => ResizeDirection::NorthEast,
        (true, _, _, true) => ResizeDirection::SouthWest,
        (_, true, _, true) => ResizeDirection::SouthEast,
        (true, ..) => ResizeDirection::West,
        (_, true, ..) => ResizeDirection::East,
        (_, _, true, _) => ResizeDirection::North,
        (_, _, _, true) => ResizeDirection::South,
        _ => return None,
    })
}
