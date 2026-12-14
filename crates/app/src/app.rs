//! Núcleo do app: liga o modelo ([`Model`]), o socket e as preferências.
//! Cada método corresponde a um handler do App.jsx do app Electron.

use std::{
    sync::{Arc, OnceLock, mpsc},
    time::{Duration, Instant},
};

use concord_protocol::{events, *};
use serde_json::json;

use crate::{
    config::Settings,
    images::ImageCache,
    net::socketio::{SocketEvent, SocketIo},
    state::{Effect, MediaState, Model, Sound, View},
    ui::UiState,
};

/// Tempo que a call fica "segurando" a vaga enquanto o socket tenta voltar
const SOCKET_DROP_GRACE: Duration = Duration::from_secs(15);
/// Intervalo entre verificações de versão nova
const UPDATE_CHECK_INTERVAL: Duration = Duration::from_secs(15);
/// Tempo máximo esperando a resposta do servidor
const ACK_TIMEOUT: Duration = Duration::from_secs(6);

/// Mensagens das tasks de fundo para a thread da interface
#[derive(Debug)]
pub enum AppEvent {
    Socket(SocketEvent),
    JoinedServer(JoinServerAck),
    Messages {
        channel_id: String,
        messages: Vec<ChatMessage>,
    },
    ChannelCreated(Channel),
    VoiceJoined {
        channel: Channel,
        users: Vec<User>,
        rejoin: bool,
    },
    VoiceJoinFailed(String),
    Alert(String),
    VersionChecked(VersionInfo),
    ChatImage(String),
    Avatar(String),
    ShowWindow,
    Quit,
}

/// Envia eventos para a interface e pede um novo quadro
#[derive(Clone)]
pub struct Notifier {
    tx: mpsc::Sender<AppEvent>,
    ctx: Arc<OnceLock<egui::Context>>,
}

impl Notifier {
    pub fn new() -> (Self, mpsc::Receiver<AppEvent>) {
        let (tx, rx) = mpsc::channel();
        (
            Self {
                tx,
                ctx: Arc::new(OnceLock::new()),
            },
            rx,
        )
    }

    pub fn set_context(&self, ctx: &egui::Context) {
        let _ = self.ctx.set(ctx.clone());
    }

    pub fn send(&self, event: AppEvent) {
        let _ = self.tx.send(event);
        if let Some(ctx) = self.ctx.get() {
            ctx.request_repaint();
        }
    }
}

pub struct Concord {
    pub rt: tokio::runtime::Handle,
    pub settings: Settings,
    pub model: Model,
    pub ui: UiState,
    pub images: ImageCache,
    pub notifier: Notifier,
    events: mpsc::Receiver<AppEvent>,
    socket: Option<SocketIo>,
    /// Endereço do servidor da conexão atual
    pub server: String,
    joining_voice: bool,
    socket_drop_deadline: Option<Instant>,
    next_update_check: Instant,
    /// Saída pela bandeja: fecha a janela de verdade
    pub quitting: bool,
    pub window_hidden: bool,
}

impl Concord {
    pub fn new(
        rt: tokio::runtime::Handle,
        settings: Settings,
        notifier: Notifier,
        events: mpsc::Receiver<AppEvent>,
    ) -> Self {
        let server = settings.server.clone();
        let mut app = Self {
            rt,
            ui: UiState::new(&settings),
            settings,
            model: Model::default(),
            images: ImageCache::default(),
            notifier,
            events,
            socket: None,
            server,
            joining_voice: false,
            socket_drop_deadline: None,
            next_update_check: Instant::now() + UPDATE_CHECK_INTERVAL,
            quitting: false,
            window_hidden: false,
        };
        // Com apelido salvo, entra direto (como o app antigo)
        if !app.settings.nickname.is_empty() {
            let (nick, server) = (app.settings.nickname.clone(), app.settings.server.clone());
            app.connect(&nick, &server);
        } else {
            app.check_for_updates();
        }
        app
    }

    // ==================== Ciclo ====================

    /// Processa os eventos pendentes e os temporizadores. Chamar a cada quadro.
    pub fn tick(&mut self, ctx: &egui::Context) {
        while let Ok(event) = self.events.try_recv() {
            self.handle(ctx, event);
        }

        let now = Instant::now();
        if let Some(deadline) = self.socket_drop_deadline {
            if now >= deadline {
                self.socket_drop_deadline = None;
                if !self.model.connected && self.model.voice_channel.is_some() {
                    tracing::warn!("[App] Servidor não voltou a tempo, encerrando a call");
                    self.leave_voice_locally();
                    self.play(Sound::LeaveCall);
                }
            } else {
                ctx.request_repaint_after(deadline - now);
            }
        }
        if now >= self.next_update_check {
            self.next_update_check = now + UPDATE_CHECK_INTERVAL;
            self.check_for_updates();
        }
        ctx.request_repaint_after(self.next_update_check.saturating_duration_since(now));
    }

    fn handle(&mut self, ctx: &egui::Context, event: AppEvent) {
        match event {
            AppEvent::Socket(ev) => self.on_socket(ev),
            AppEvent::JoinedServer(ack) => self.on_joined_server(ack),
            AppEvent::Messages {
                channel_id,
                messages,
            } => {
                self.model.on_messages(&channel_id, messages);
                self.ui.scroll_chat_to_bottom = true;
            }
            AppEvent::ChannelCreated(channel) => {
                if channel.kind == ChannelType::Voice {
                    self.select_voice_channel(&channel);
                }
            }
            AppEvent::VoiceJoined {
                channel,
                users,
                rejoin,
            } => self.on_voice_joined(channel, users, rejoin),
            AppEvent::VoiceJoinFailed(err) => {
                self.joining_voice = false;
                self.leave_voice();
                self.alert(format!(
                    "Não foi possível conectar a voz: {err}\n\nVerifique se o servidor está com o LiveKit \
                     ativo e com as portas TCP 7880/7881 e UDP 7882 liberadas (se o domínio passa pelo \
                     proxy do Cloudflare, configure LIVEKIT_URL no server/.env)."
                ));
            }
            AppEvent::Alert(msg) => self.alert(msg),
            AppEvent::VersionChecked(info) => {
                if let Some(version) = info.version {
                    self.model.offer_update(&version, info.release_notes);
                }
            }
            AppEvent::ChatImage(data_url) => self.ui.attached_image = Some(data_url),
            AppEvent::Avatar(data_url) => self.update_avatar(data_url),
            AppEvent::ShowWindow => self.show_window(ctx),
            AppEvent::Quit => {
                self.quitting = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    pub fn alert(&mut self, msg: impl Into<String>) {
        self.ui.alert = Some(msg.into());
    }

    /// Efeitos sonoros (o motor de áudio entra na fase de voz)
    pub fn play(&self, sound: Sound) {
        tracing::debug!("[Som] {sound:?}");
    }

    fn apply_effects(&mut self, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                Effect::Play(sound) => self.play(sound),
                Effect::LeaveVoiceLocally => self.disconnect_media(),
                Effect::OpenTextChannel(channel) => self.load_messages(&channel.id),
            }
        }
    }

    // ==================== Janela ====================

    pub fn show_window(&mut self, ctx: &egui::Context) {
        self.window_hidden = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    /// Fechar a janela só esconde na bandeja; a call continua
    pub fn hide_window(&mut self, ctx: &egui::Context) {
        self.window_hidden = true;
        if crate::platform::can_hide_window() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        } else {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        }
    }

    // ==================== Conexão ====================

    fn spawn<F>(&self, fut: F)
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        self.rt.spawn(fut);
    }

    fn socket(&self) -> Option<&SocketIo> {
        self.socket.as_ref()
    }

    /// Conecta ao servidor com o apelido (sem login)
    pub fn connect(&mut self, nickname: &str, server: &str) {
        self.settings.nickname = nickname.to_string();
        self.settings.server = server.to_string();
        self.settings.save();
        self.server = server.to_string();
        self.check_for_updates();

        // Trocar de servidor encerra a call atual (o canal pertence ao servidor antigo)
        if self.model.voice_channel.is_some() {
            self.leave_voice_locally();
        }
        if let Some(old) = self.socket.take() {
            old.disconnect();
        }
        self.model.connected = false;

        let notifier = self.notifier.clone();
        let _guard = self.rt.enter();
        match SocketIo::connect(server, move |ev| notifier.send(AppEvent::Socket(ev))) {
            Ok(socket) => self.socket = Some(socket),
            Err(err) => {
                self.ui.connect_open = true;
                self.alert(format!("Endereço do servidor inválido: {err}"));
            }
        }
    }

    fn on_socket(&mut self, ev: SocketEvent) {
        match ev {
            SocketEvent::Connected { sid } => {
                tracing::info!("[Socket] Conectado ao servidor {} ({sid})", self.server);
                self.model.connected = true;
                self.join_server();
            }
            SocketEvent::Disconnected { reason } => {
                tracing::info!("[Socket] Desconectado: {reason}");
                self.model.connected = false;
                // Saída intencional (troca de servidor/fechar app) não segura a call
                if reason == "io client disconnect" {
                    return;
                }
                if self.model.voice_channel.is_some() {
                    // A mídia segue funcionando; dá um tempo para o socket voltar
                    self.model.media = Some(MediaState::Reconnecting);
                    self.socket_drop_deadline = Some(Instant::now() + SOCKET_DROP_GRACE);
                }
            }
            SocketEvent::ReconnectFailed => {
                self.model.connected = false;
                self.ui.open_connect(&self.settings);
                self.alert(format!(
                    "Não foi possível conectar ao servidor {}. Confira o endereço e se ele está online.",
                    self.server
                ));
            }
            SocketEvent::Event { name, data } => {
                if name == events::NEW_MESSAGE {
                    self.ui.scroll_chat_to_bottom = true;
                }
                let effects = self.model.apply(&name, data);
                self.apply_effects(effects);
            }
        }
    }

    fn join_server(&mut self) {
        let Some(socket) = self.socket().cloned() else {
            return;
        };
        let payload = json!({
            "nickname": self.settings.nickname,
            "userId": self.settings.user_id,
            "avatarUrl": self.settings.avatar,
        });
        let notifier = self.notifier.clone();
        self.spawn(async move {
            match socket
                .emit_with_ack(events::JOIN_SERVER, Some(payload), ACK_TIMEOUT)
                .await
                .map(serde_json::from_value::<JoinServerAck>)
            {
                Ok(Ok(ack)) => notifier.send(AppEvent::JoinedServer(ack)),
                Ok(Err(err)) => tracing::error!("[Socket] resposta inválida do join-server: {err}"),
                Err(err) => tracing::warn!("[Socket] join-server sem resposta: {err}"),
            }
        });
    }

    fn on_joined_server(&mut self, ack: JoinServerAck) {
        let was_muted = self.model.me.as_ref().map(|m| (m.is_muted, m.is_deafened));
        let text = self.model.on_joined_server(ack);
        self.load_messages(&text.id);
        self.ui.connect_open = false;

        // Socket voltou depois de uma queda: entra de novo na mesma call automaticamente
        if let Some(channel) = self.model.voice_channel.clone() {
            self.socket_drop_deadline = None;
            if let Some((muted, deafened)) = was_muted
                && (muted || deafened)
                && let Some(s) = self.socket()
            {
                s.emit(
                    events::UPDATE_USER_STATE,
                    json!({ "isMuted": muted, "isDeafened": deafened }),
                );
            }
            tracing::info!(
                "[App] Reconectado ao servidor, voltando para a call {}...",
                channel.id
            );
            self.join_voice(channel, true);
        }
    }

    /// Verifica o version.json do servidor (com cache-busting)
    pub fn check_for_updates(&self) {
        let Ok(base) = crate::net::socketio::http_url(&self.server) else {
            return;
        };
        let notifier = self.notifier.clone();
        self.spawn(async move {
            let Ok(mut url) = base.join("/download/version.json") else {
                return;
            };
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or_default();
            url.set_query(Some(&format!("t={ts}")));
            let client = reqwest::Client::builder()
                .timeout(Duration::from_secs(8))
                .build();
            let Ok(client) = client else { return };
            if let Ok(resp) = client.get(url).send().await
                && resp.status().is_success()
                && let Ok(info) = resp.json::<VersionInfo>().await
            {
                notifier.send(AppEvent::VersionChecked(info));
            }
        });
    }

    // ==================== Canais e chat ====================

    pub fn load_messages(&self, channel_id: &str) {
        let Some(socket) = self.socket().cloned() else {
            return;
        };
        let channel_id = channel_id.to_string();
        let notifier = self.notifier.clone();
        self.spawn(async move {
            let reply = socket
                .emit_with_ack(
                    events::GET_MESSAGES,
                    Some(json!({ "channelId": channel_id })),
                    ACK_TIMEOUT,
                )
                .await;
            if let Ok(value) = reply {
                let messages = serde_json::from_value(value).unwrap_or_default();
                notifier.send(AppEvent::Messages {
                    channel_id,
                    messages,
                });
            }
        });
    }

    pub fn select_text_channel(&mut self, channel: &Channel) {
        self.model.text_channel = Some(channel.clone());
        self.model.messages.clear();
        self.load_messages(&channel.id);
        // Volta para o chat mantendo a voz conectada
        self.model.view = View::Chat;
    }

    pub fn create_channel(&self, name: &str, kind: ChannelType) {
        let Some(socket) = self.socket().cloned() else {
            return;
        };
        let kind_str = if kind == ChannelType::Text {
            "text"
        } else {
            "voice"
        };
        let payload = json!({ "name": name, "type": kind_str });
        let notifier = self.notifier.clone();
        self.spawn(async move {
            if let Ok(reply) = socket
                .emit_with_ack(events::CREATE_CHANNEL, Some(payload), ACK_TIMEOUT)
                .await
                && let Ok(ack) = serde_json::from_value::<ChannelAck>(reply)
                && ack.success
                && let Some(channel) = ack.channel
            {
                notifier.send(AppEvent::ChannelCreated(channel));
            }
        });
    }

    pub fn delete_channel(&self, channel_id: &str) {
        let Some(socket) = self.socket().cloned() else {
            return;
        };
        let channel_id = channel_id.to_string();
        let notifier = self.notifier.clone();
        self.spawn(async move {
            let reply = socket
                .emit_with_ack(
                    events::DELETE_CHANNEL,
                    Some(json!({ "channelId": channel_id })),
                    ACK_TIMEOUT,
                )
                .await;
            match reply.map(serde_json::from_value::<ChannelAck>) {
                Ok(Ok(ack)) if ack.success => {}
                Ok(Ok(ack)) => {
                    if let Some(msg) = ack.message {
                        notifier.send(AppEvent::Alert(msg));
                    }
                }
                _ => notifier.send(AppEvent::Alert("O servidor não respondeu.".into())),
            }
        });
    }

    /// Envia texto e/ou imagem para o canal de texto aberto
    pub fn send_message(&mut self, text: &str, image: Option<String>) {
        let text = text.trim();
        if text.is_empty() && image.is_none() {
            return;
        }
        let Some(socket) = self.socket() else { return };
        let channel_id = self
            .model
            .text_channel
            .as_ref()
            .map(|c| c.id.clone())
            .or_else(|| self.model.text_channels().next().map(|c| c.id.clone()))
            .unwrap_or_else(|| DEFAULT_TEXT_CHANNEL.to_string());
        let me = self.model.me.as_ref();
        socket.emit(
            events::SEND_MESSAGE,
            json!({
                "channelId": channel_id,
                "text": text,
                "image": image,
                "senderName": me.map(|m| m.nickname.clone()).unwrap_or_else(|| self.settings.nickname.clone()),
                "avatarUrl": me.and_then(|m| m.avatar_url.clone()).or_else(|| self.settings.avatar.clone()),
            }),
        );
    }

    // ==================== Perfil ====================

    pub fn update_avatar(&mut self, data_url: String) {
        self.settings.avatar = Some(data_url.clone());
        self.settings.save();
        if let Some(me) = &mut self.model.me {
            me.avatar_url = Some(data_url.clone());
        }
        if let Some(s) = self.socket() {
            s.emit(events::UPDATE_USER_AVATAR, json!({ "avatarUrl": data_url }));
        }
    }

    pub fn update_nickname(&mut self, nickname: &str) {
        self.settings.nickname = nickname.to_string();
        self.settings.save();
        if let Some(me) = &mut self.model.me {
            me.nickname = nickname.to_string();
        }
        // O servidor atualiza o registro do socket com um novo join-server
        if let Some(s) = self.socket() {
            s.emit(
                events::JOIN_SERVER,
                json!({
                    "nickname": nickname,
                    "userId": self.settings.user_id,
                    "avatarUrl": self.settings.avatar,
                }),
            );
        }
    }

    // ==================== Voz ====================

    pub fn select_voice_channel(&mut self, channel: &Channel) {
        if !self.model.connected {
            return;
        }
        // Já está nesta call: só mostra a chamada
        if self
            .model
            .voice_channel
            .as_ref()
            .is_some_and(|c| c.id == channel.id)
        {
            self.model.view = View::Call;
            return;
        }
        self.join_voice(channel.clone(), false);
    }

    /// Entra no canal de voz: presença no servidor (+ mídia no LiveKit)
    fn join_voice(&mut self, channel: Channel, rejoin: bool) {
        if !self.model.connected || self.joining_voice {
            return;
        }
        let Some(socket) = self.socket().cloned() else {
            return;
        };
        self.joining_voice = true;
        self.disconnect_media();
        self.model.media = Some(if rejoin {
            MediaState::Reconnecting
        } else {
            MediaState::Connecting
        });

        let notifier = self.notifier.clone();
        self.spawn(async move {
            let reply = socket
                .emit_with_ack(
                    events::JOIN_VOICE_CHANNEL,
                    Some(json!({ "channelId": channel.id })),
                    ACK_TIMEOUT,
                )
                .await;
            let event = match reply.map(serde_json::from_value::<JoinVoiceAck>) {
                Ok(Ok(ack)) if ack.success => AppEvent::VoiceJoined {
                    channel,
                    users: ack.users_in_room,
                    rejoin,
                },
                Ok(_) => AppEvent::VoiceJoinFailed("O servidor recusou a entrada no canal".into()),
                Err(err) => AppEvent::VoiceJoinFailed(format!(
                    "Servidor não respondeu a \"{}\" ({err})",
                    events::JOIN_VOICE_CHANNEL
                )),
            };
            notifier.send(event);
        });
    }

    fn on_voice_joined(&mut self, channel: Channel, users: Vec<User>, rejoin: bool) {
        self.joining_voice = false;
        self.model.on_joined_voice(channel, users);
        if !rejoin {
            self.model.view = View::Call;
        }
        self.model.media = None;
        if !rejoin {
            self.play(Sound::JoinCall);
        }
    }

    /// Encerra a mídia local (LiveKit)
    fn disconnect_media(&mut self) {}

    fn leave_voice_locally(&mut self) {
        self.socket_drop_deadline = None;
        self.disconnect_media();
        self.model.leave_voice_locally();
    }

    /// Sai do canal de voz
    pub fn leave_voice(&mut self) {
        let was_in_call = self.model.voice_channel.is_some();
        self.leave_voice_locally();
        if self.model.connected
            && let Some(s) = self.socket().cloned()
        {
            self.spawn(async move {
                let _ = s
                    .emit_with_ack(events::LEAVE_VOICE_CHANNEL, None, ACK_TIMEOUT)
                    .await;
            });
        }
        if was_in_call {
            self.play(Sound::LeaveCall);
        }
    }

    pub fn toggle_mute(&mut self) {
        let Some((muted, effect)) = self.model.toggle_mute() else {
            return;
        };
        self.apply_effects(vec![effect]);
        if let Some(s) = self.socket() {
            s.emit(events::UPDATE_USER_STATE, json!({ "isMuted": muted }));
        }
    }

    pub fn toggle_deafen(&mut self) {
        let Some(((muted, deafened), effect)) = self.model.toggle_deafen() else {
            return;
        };
        self.apply_effects(vec![effect]);
        if let Some(s) = self.socket() {
            s.emit(
                events::UPDATE_USER_STATE,
                json!({ "isDeafened": deafened, "isMuted": muted }),
            );
        }
    }

    // ==================== Arquivos ====================

    /// Escolhe uma imagem do disco e prepara para o chat
    pub fn pick_chat_image(&self) {
        let notifier = self.notifier.clone();
        self.spawn(async move {
            let Some(file) = rfd::AsyncFileDialog::new()
                .add_filter("Imagens", &["png", "jpg", "jpeg", "gif", "webp", "bmp"])
                .pick_file()
                .await
            else {
                return;
            };
            let bytes = file.read().await;
            match tokio::task::spawn_blocking(move || crate::images::prepare_chat_image(&bytes))
                .await
            {
                Ok(Ok(url)) => notifier.send(AppEvent::ChatImage(url)),
                _ => notifier.send(AppEvent::Alert(
                    "Não foi possível abrir essa imagem.".into(),
                )),
            }
        });
    }

    /// Cola uma imagem da área de transferência (Ctrl+V). Devolve `true` se havia imagem.
    pub fn paste_chat_image(&self) -> bool {
        let Ok(mut clipboard) = arboard::Clipboard::new() else {
            return false;
        };
        let Ok(img) = clipboard.get_image() else {
            return false;
        };
        let (w, h, bytes) = (img.width as u32, img.height as u32, img.bytes.into_owned());
        let notifier = self.notifier.clone();
        self.rt.spawn_blocking(
            move || match crate::images::prepare_chat_image_rgba(w, h, bytes) {
                Ok(url) => notifier.send(AppEvent::ChatImage(url)),
                Err(err) => tracing::warn!("Imagem colada inválida: {err}"),
            },
        );
        true
    }

    pub fn pick_avatar(&self) {
        let notifier = self.notifier.clone();
        self.spawn(async move {
            let Some(file) = rfd::AsyncFileDialog::new()
                .add_filter("Imagens", &["png", "jpg", "jpeg", "gif", "webp", "bmp"])
                .pick_file()
                .await
            else {
                return;
            };
            let bytes = file.read().await;
            match tokio::task::spawn_blocking(move || crate::images::prepare_avatar(&bytes)).await {
                Ok(Ok(url)) => notifier.send(AppEvent::Avatar(url)),
                _ => notifier.send(AppEvent::Alert("Não foi possível usar essa imagem.".into())),
            }
        });
    }

    /// "Baixar Original": salva a imagem aberta no visualizador
    pub fn save_image(&self, data_url: String) {
        let notifier = self.notifier.clone();
        self.spawn(async move {
            let Some(bytes) = crate::images::decode_data_url(&data_url) else {
                return;
            };
            let ext = if data_url.starts_with("data:image/png") {
                "png"
            } else {
                "jpg"
            };
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or_default();
            let Some(file) = rfd::AsyncFileDialog::new()
                .set_file_name(format!("concord_image_{ts}.{ext}"))
                .save_file()
                .await
            else {
                return;
            };
            if let Err(err) = file.write(&bytes).await {
                notifier.send(AppEvent::Alert(format!("Não foi possível salvar: {err}")));
            }
        });
    }

    /// Desconecta ao sair do app
    pub fn shutdown(&mut self) {
        if self.model.voice_channel.is_some() {
            self.leave_voice_locally();
        }
        if let Some(s) = self.socket.take() {
            s.disconnect();
        }
    }
}

/// O app inteiro (sem janela) contra o servidor Rust de verdade
#[cfg(test)]
mod tests {
    use super::*;
    use concord_server::{build, config::Config};

    struct Harness {
        rt: tokio::runtime::Runtime,
        ctx: egui::Context,
        server: String,
    }

    impl Harness {
        fn new() -> Self {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .unwrap();
            let dir = std::env::temp_dir().join(format!("concord-app-flow-{}", std::process::id()));
            let config = Config::from_env(dir, |k| {
                (k == "LIVEKIT_API_SECRET")
                    .then(|| "segredo-de-teste-com-mais-de-32-caracteres".into())
            });
            let listener = rt
                .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
                .unwrap();
            let port = listener.local_addr().unwrap().port();
            let (router, _app) = build(config);
            rt.spawn(async move { axum::serve(listener, router).await.unwrap() });
            Self {
                rt,
                ctx: egui::Context::default(),
                server: format!("127.0.0.1:{port}"),
            }
        }

        fn app(&self, nickname: &str, user_id: &str) -> Concord {
            let (notifier, events) = Notifier::new();
            let settings = Settings {
                user_id: user_id.into(),
                ..Settings::default()
            };
            let mut app = Concord::new(self.rt.handle().clone(), settings, notifier, events);
            app.connect(nickname, &self.server);
            app
        }

        /// Roda os `tick` dos apps até a condição valer
        fn until(
            &self,
            apps: &mut [&mut Concord],
            what: &str,
            cond: impl Fn(&[&mut Concord]) -> bool,
        ) {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                for app in apps.iter_mut() {
                    app.tick(&self.ctx);
                }
                if cond(apps) {
                    return;
                }
                assert!(
                    Instant::now() < deadline,
                    "tempo esgotado esperando: {what}"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }

    #[test]
    fn fluxo_completo_entre_dois_apps() {
        let h = Harness::new();
        let mut ana = h.app("Ana", "usr_ana");
        let mut bia = h.app("Bia", "usr_bia");

        h.until(&mut [&mut ana, &mut bia], "os dois entrarem", |a| {
            a.iter()
                .all(|app| app.model.me.is_some() && app.model.users.len() == 2)
        });
        assert!(!ana.ui.connect_open, "modal de conexão fecha ao entrar");
        assert_eq!(ana.model.text_channel.as_ref().unwrap().id, "chat-geral");

        // Chat
        bia.send_message("oi, Ana!", None);
        h.until(&mut [&mut ana, &mut bia], "mensagem chegar", |a| {
            a.iter()
                .all(|app| app.model.messages.iter().any(|m| m.text == "oi, Ana!"))
        });

        // Canais: criar, abrir e excluir
        ana.create_channel("Bate Papo", ChannelType::Text);
        h.until(&mut [&mut ana, &mut bia], "canal criado", |a| {
            a.iter()
                .all(|app| app.model.channels.iter().any(|c| c.name == "bate-papo"))
        });
        let canal = bia
            .model
            .channels
            .iter()
            .find(|c| c.name == "bate-papo")
            .cloned()
            .unwrap();
        bia.select_text_channel(&canal);
        h.until(&mut [&mut ana, &mut bia], "canal aberto", |a| {
            a[1].model
                .text_channel
                .as_ref()
                .is_some_and(|c| c.id == canal.id)
                && a[1].model.messages.is_empty()
        });
        ana.delete_channel(&canal.id);
        h.until(&mut [&mut ana, &mut bia], "canal excluído", |a| {
            a.iter()
                .all(|app| app.model.channels.iter().all(|c| c.id != canal.id))
        });
        assert_eq!(
            bia.model.text_channel.as_ref().unwrap().id,
            "chat-geral",
            "quem estava no canal excluído volta ao chat-geral"
        );

        // Presença na call
        let geral = ana.model.voice_channels().next().cloned().unwrap();
        ana.select_voice_channel(&geral);
        h.until(&mut [&mut ana, &mut bia], "Ana na call", |a| {
            a[0].model.voice_channel.is_some()
                && a[1].model.users.iter().any(|u| {
                    u.nickname == "Ana" && u.current_voice_channel.as_deref() == Some("geral")
                })
        });
        ana.toggle_mute();
        h.until(&mut [&mut ana, &mut bia], "mute propagado", |a| {
            a[1].model
                .users
                .iter()
                .any(|u| u.nickname == "Ana" && u.is_muted)
        });
        ana.leave_voice();
        h.until(&mut [&mut ana, &mut bia], "Ana saiu da call", |a| {
            a[0].model.voice_channel.is_none()
                && a[1]
                    .model
                    .users
                    .iter()
                    .all(|u| u.current_voice_channel.is_none())
        });

        // Apelido novo
        bia.update_nickname("Bia Souza");
        h.until(&mut [&mut ana, &mut bia], "apelido novo", |a| {
            a[0].model.users.iter().any(|u| u.nickname == "Bia Souza")
        });

        // Bia fecha o app: some da lista da Ana
        bia.shutdown();
        h.until(&mut [&mut ana], "Bia saiu", |a| a[0].model.users.len() == 1);
    }
}
