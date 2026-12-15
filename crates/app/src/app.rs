//! Núcleo do app: liga o modelo ([`Model`]), o socket e as preferências.
//! Cada método corresponde a um handler do App.jsx do app Electron.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock, mpsc},
    time::{Duration, Instant},
};

use concord_protocol::{events, *};
use serde_json::json;

use crate::{
    config::Settings,
    images::ImageCache,
    media::{
        self, MediaEvent, NoiseSettings,
        audio::{Mixer, StreamThread},
        session::{self, ConnectParams, MediaSession},
        video::{self, Repaint, ScreenSource, StreamPreset, VideoFrames},
    },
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
/// Tentativas de reconectar a mídia depois que o LiveKit desiste sozinho
const MEDIA_RETRY_ATTEMPTS: u32 = 3;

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
    /// Resultado de uma conexão de mídia (`attempt` 0 = entrada na call)
    MediaReady {
        generation: u64,
        rejoin: bool,
        attempt: u32,
        channel: Channel,
        result: Result<MediaSession, String>,
    },
    Media {
        generation: u64,
        event: MediaEvent,
    },
    RetryMedia {
        generation: u64,
        channel: Channel,
        attempt: u32,
    },
    OutputReady(Result<StreamThread, String>),
    CameraStarted {
        generation: u64,
        result: Result<(), String>,
    },
    ScreenStarted {
        generation: u64,
        preset: StreamPreset,
        with_audio: bool,
        result: Result<bool, String>,
    },
    ScreenSources(Vec<ScreenSource>),
    UpdateProgress(f32),
    UpdateFailed(String),
    /// Binário novo instalado: reabrir por ele e fechar este
    UpdateReady(std::path::PathBuf),
    Alert(String),
    VersionChecked(VersionInfo),
    ChatImage(String),
    Avatar(String),
    ShowWindow,
    Quit,
}

/// Atualização automática em andamento
#[derive(Debug, Clone, PartialEq)]
pub enum UpdatePhase {
    Downloading(f32),
    Failed(String),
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

    /// Pede um quadro novo (usado pelos vídeos a cada quadro recebido)
    pub fn repainter(&self) -> Repaint {
        let ctx = self.ctx.clone();
        Arc::new(move || {
            if let Some(ctx) = ctx.get() {
                ctx.request_repaint();
            }
        })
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
    /// Vozes da call + efeitos sonoros (tocados pela saída de áudio)
    pub mixer: Arc<Mutex<Mixer>>,
    output: Option<StreamThread>,
    output_starting: bool,
    sounds: HashMap<Sound, Arc<[f32]>>,
    media: Option<MediaSession>,
    /// Muda a cada conexão/desconexão de mídia: eventos de sessões antigas são ignorados
    media_generation: u64,
    /// Últimos quadros de cada vídeo da call (remotos e prévias locais)
    pub frames: VideoFrames,
    camera_busy: bool,
    screen_busy: bool,
    pub updating: Option<UpdatePhase>,
    /// O executável pode se trocar sozinho (falso no .deb, que fica em /usr)
    pub can_self_update: bool,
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
            mixer: Arc::default(),
            output: None,
            output_starting: false,
            sounds: HashMap::new(),
            media: None,
            media_generation: 0,
            frames: VideoFrames::default(),
            camera_busy: false,
            screen_busy: false,
            updating: None,
            can_self_update: !cfg!(test) && crate::update::can_self_update(),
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
            AppEvent::MediaReady {
                generation,
                rejoin,
                attempt,
                channel,
                result,
            } => self.on_media_ready(generation, rejoin, attempt, channel, result),
            AppEvent::Media { generation, event } => {
                if generation == self.media_generation {
                    self.on_media_event(event);
                }
            }
            AppEvent::RetryMedia {
                generation,
                channel,
                attempt,
            } => {
                let same_call = self
                    .model
                    .voice_channel
                    .as_ref()
                    .is_some_and(|c| c.id == channel.id);
                // Se o socket caiu junto, a volta à call acontece quando ele reconectar
                if generation == self.media_generation && same_call && self.model.connected {
                    self.connect_media(channel, true, attempt);
                }
            }
            AppEvent::OutputReady(result) => {
                self.output_starting = false;
                match result {
                    Ok(output) => self.output = Some(output),
                    Err(err) => tracing::error!("[Áudio] Saída de áudio indisponível: {err}"),
                }
            }
            AppEvent::CameraStarted { generation, result } => {
                self.on_camera_started(generation, result)
            }
            AppEvent::ScreenStarted {
                generation,
                preset,
                with_audio,
                result,
            } => self.on_screen_started(generation, preset, with_audio, result),
            AppEvent::ScreenSources(sources) => {
                if let Some(picker) = &mut self.ui.screen_picker {
                    picker.set_sources(sources);
                }
            }
            AppEvent::UpdateProgress(p) => self.updating = Some(UpdatePhase::Downloading(p)),
            AppEvent::UpdateFailed(err) => {
                tracing::error!("[AutoUpdate] Erro: {err}");
                self.updating = Some(UpdatePhase::Failed(err.clone()));
                self.alert(format!("Erro ao atualizar automaticamente: {err}"));
            }
            AppEvent::UpdateReady(exe) => match crate::update::relaunch(&exe) {
                Ok(()) => {
                    tracing::info!("[AutoUpdate] Versão nova instalada, reiniciando");
                    self.quitting = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                Err(err) => {
                    self.updating = None;
                    self.alert(format!(
                        "A versão nova foi instalada. Abra o Concord de novo para usá-la. ({err:#})"
                    ));
                }
            },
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

    /// Toca um efeito sonoro (sintetizado uma vez e guardado)
    pub fn play(&mut self, sound: Sound) {
        self.ensure_output();
        let samples = self
            .sounds
            .entry(sound)
            .or_insert_with(|| media::sounds::render(sound).into())
            .clone();
        if let Ok(mut m) = self.mixer.lock() {
            m.play(samples);
        }
    }

    /// Abre a saída de áudio na primeira vez que algo precisa tocar
    fn ensure_output(&mut self) {
        // Testes nunca abrem os dispositivos de áudio da máquina
        if cfg!(test) || self.output.is_some() || self.output_starting {
            return;
        }
        self.output_starting = true;
        let device = self.settings.speaker_device.clone();
        let mixer = self.mixer.clone();
        let notifier = self.notifier.clone();
        self.rt.spawn_blocking(move || {
            let result = media::audio::start_output(device, mixer).map_err(|e| format!("{e:#}"));
            notifier.send(AppEvent::OutputReady(result));
        });
    }

    /// Reabre a saída (troca de alto-falante)
    pub fn restart_output(&mut self) {
        self.output = None;
        self.output_starting = false;
        self.ensure_output();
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
        let _guard = self.rt.enter();
        // Retrato de usuários e canais: precisa chegar na ordem dos eventos do socket
        socket.emit_with_ack_ordered(
            events::JOIN_SERVER,
            Some(payload),
            ACK_TIMEOUT,
            move |reply| match reply.map(serde_json::from_value::<JoinServerAck>) {
                Ok(Ok(ack)) => notifier.send(AppEvent::JoinedServer(ack)),
                Ok(Err(err)) => tracing::error!("[Socket] resposta inválida do join-server: {err}"),
                Err(err) => tracing::warn!("[Socket] join-server sem resposta: {err}"),
            },
        );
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
    /// Baixa e instala a versão nova publicada no servidor
    pub fn start_update(&mut self) {
        if matches!(self.updating, Some(UpdatePhase::Downloading(_))) {
            return;
        }
        let Ok(base) = crate::net::socketio::http_url(&self.server) else {
            return;
        };
        self.updating = Some(UpdatePhase::Downloading(0.0));
        let notifier = self.notifier.clone();
        self.spawn(async move {
            let result = async {
                let mut url = base.join("/download/version.json")?;
                url.set_query(Some("t=update"));
                let info: VersionInfo = reqwest::get(url).await?.error_for_status()?.json().await?;
                let binary = crate::update::binary_url(&base, &info).ok_or_else(|| {
                    anyhow::anyhow!("o servidor ainda não publicou o app para este sistema")
                })?;
                tracing::info!("[AutoUpdate] Baixando {binary}");
                let staged = crate::update::staging_path()?;
                let mut last = 0.0f32;
                let progress = notifier.clone();
                crate::update::download(binary, &staged, |p| {
                    if p - last >= 0.01 || p >= 1.0 {
                        last = p;
                        progress.send(AppEvent::UpdateProgress(p));
                    }
                })
                .await?;
                tokio::task::spawn_blocking(move || crate::update::install(&staged)).await?
            }
            .await;
            notifier.send(match result {
                Ok(exe) => AppEvent::UpdateReady(exe),
                Err(err) => AppEvent::UpdateFailed(format!("{err:#}")),
            });
        });
    }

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
        let _guard = self.rt.enter();
        // Histórico na ordem certa: um `new-message` depois dele não se perde
        let payload = json!({ "channelId": channel_id });
        socket.emit_with_ack_ordered(
            events::GET_MESSAGES,
            Some(payload),
            ACK_TIMEOUT,
            move |reply| {
                if let Ok(value) = reply {
                    let messages = serde_json::from_value(value).unwrap_or_default();
                    notifier.send(AppEvent::Messages {
                        channel_id,
                        messages,
                    });
                }
            },
        );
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
        let _guard = self.rt.enter();
        let payload = json!({ "channelId": channel.id });
        socket.emit_with_ack_ordered(
            events::JOIN_VOICE_CHANNEL,
            Some(payload),
            ACK_TIMEOUT,
            move |reply| {
                let event = match reply.map(serde_json::from_value::<JoinVoiceAck>) {
                    Ok(Ok(ack)) if ack.success => AppEvent::VoiceJoined {
                        channel,
                        users: ack.users_in_room,
                        rejoin,
                    },
                    Ok(_) => {
                        AppEvent::VoiceJoinFailed("O servidor recusou a entrada no canal".into())
                    }
                    Err(err) => AppEvent::VoiceJoinFailed(format!(
                        "Servidor não respondeu a \"{}\" ({err})",
                        events::JOIN_VOICE_CHANNEL
                    )),
                };
                notifier.send(event);
            },
        );
    }

    fn on_voice_joined(&mut self, channel: Channel, users: Vec<User>, rejoin: bool) {
        self.joining_voice = false;
        self.model.on_joined_voice(channel.clone(), users);
        if !rejoin {
            self.model.view = View::Call;
        }
        self.connect_media(channel, rejoin, 0);
    }

    /// Conecta a mídia (LiveKit) do canal: token → sala → microfone com o processador de voz
    fn connect_media(&mut self, channel: Channel, rejoin: bool, attempt: u32) {
        self.disconnect_media();
        let Some(socket) = self.socket().cloned() else {
            return;
        };
        self.ensure_output();
        self.model.media = Some(if rejoin || attempt > 0 {
            MediaState::Reconnecting
        } else {
            MediaState::Connecting
        });

        let generation = self.media_generation;
        let server = self.server.clone();
        let muted = self.model.me.as_ref().is_some_and(|m| m.is_muted);
        let noise = NoiseSettings::from_settings(&self.settings);
        let mic_device = self.settings.mic_device.clone();
        let mixer = self.mixer.clone();
        let frames = self.frames.clone();
        let repaint = self.notifier.repainter();
        let notifier = self.notifier.clone();
        let events = notifier.clone();
        let notify: session::Notify =
            Arc::new(move |event| events.send(AppEvent::Media { generation, event }));
        self.spawn(async move {
            let result = async {
                let reply = socket
                    .emit_with_ack(
                        events::GET_LIVEKIT_TOKEN,
                        Some(json!({ "channelId": channel.id })),
                        ACK_TIMEOUT,
                    )
                    .await
                    .map_err(|e| {
                        format!(
                            "Servidor não respondeu a \"{}\" ({e})",
                            events::GET_LIVEKIT_TOKEN
                        )
                    })?;
                let ack: LivekitTokenAck =
                    serde_json::from_value(reply).map_err(|e| e.to_string())?;
                let token = match (ack.success, ack.token) {
                    (true, Some(token)) => token,
                    _ => {
                        return Err(ack
                            .error
                            .unwrap_or_else(|| "Servidor não gerou o token do LiveKit".into()));
                    }
                };
                let url = ack
                    .livekit_url
                    .filter(|u| !u.is_empty())
                    .unwrap_or_else(|| media::livekit_url(&server, ack.livekit_port));
                let params = ConnectParams {
                    url,
                    token,
                    muted,
                    noise,
                    mic_device,
                    open_mic: !cfg!(test),
                    frames,
                    repaint,
                };
                session::connect(params, mixer, notify)
                    .await
                    .map_err(|e| format!("{e:#}"))
            }
            .await;
            notifier.send(AppEvent::MediaReady {
                generation,
                rejoin,
                attempt,
                channel,
                result,
            });
        });
    }

    fn on_media_ready(
        &mut self,
        generation: u64,
        rejoin: bool,
        attempt: u32,
        channel: Channel,
        result: Result<MediaSession, String>,
    ) {
        let current = generation == self.media_generation
            && self
                .model
                .voice_channel
                .as_ref()
                .is_some_and(|c| c.id == channel.id);
        match result {
            Ok(session) if !current => {
                // A pessoa saiu ou trocou de call enquanto conectava
                self.spawn(session.close());
            }
            Ok(session) => {
                // O mute pode ter mudado enquanto conectava
                session.set_muted(self.model.me.as_ref().is_some_and(|m| m.is_muted));
                self.mixer.lock().unwrap().volumes.deafened =
                    self.model.me.as_ref().is_some_and(|m| m.is_deafened);
                // Numa reconexão, volta a assistir o que assistia
                for id in &self.model.watching {
                    session.set_watching(id, true);
                }
                session.set_focus(self.ui.focused_camera());
                self.media = Some(session);
                self.model.media = Some(MediaState::Connected);
                tracing::info!("[App] Mídia conectada via LiveKit SFU");
                if !rejoin && attempt == 0 {
                    self.play(Sound::JoinCall);
                }
            }
            Err(_) if !current => {}
            Err(err) if attempt == 0 => {
                tracing::error!("[App] Falha ao entrar na call: {err}");
                self.leave_voice();
                self.alert(format!(
                    "Não foi possível conectar a voz: {err}\n\nVerifique se o servidor está com o LiveKit \
                     ativo e com as portas TCP 7880/7881 e UDP 7882 liberadas (se o domínio passa pelo \
                     proxy do Cloudflare, configure LIVEKIT_URL no server/.env)."
                ));
            }
            Err(err) => {
                tracing::warn!("[App] Tentativa {attempt} de reconectar a mídia falhou: {err}");
                self.schedule_media_retry(channel, attempt + 1);
            }
        }
    }

    fn on_media_event(&mut self, event: MediaEvent) {
        match event {
            MediaEvent::Speakers(ids) => self.model.speaking = ids.into_iter().collect(),
            MediaEvent::Reconnecting => self.model.media = Some(MediaState::Reconnecting),
            MediaEvent::Reconnected => self.model.media = Some(MediaState::Connected),
            MediaEvent::MicFailed(err) => tracing::error!("[App] Erro ao acessar microfone: {err}"),
            MediaEvent::CameraEnded(reason) => {
                tracing::warn!("[App] Câmera encerrada: {reason}");
                if let Some(media) = &self.media {
                    self.spawn(media.stop_camera());
                }
                self.mark_camera_stopped();
            }
            MediaEvent::ScreenEnded(reason) => {
                tracing::warn!("[App] Transmissão encerrada: {reason}");
                if let Some(media) = &self.media {
                    self.spawn(media.stop_screen());
                }
                self.mark_screen_stopped();
            }
            MediaEvent::Disconnected(reason) => {
                // O SDK desistiu: busca um token novo e entra de novo na sala
                let Some(channel) = self.model.voice_channel.clone() else {
                    return;
                };
                tracing::warn!("[App] Mídia caiu ({reason}), tentando voltar");
                self.disconnect_media();
                self.model.media = Some(MediaState::Reconnecting);
                self.schedule_media_retry(channel, 1);
            }
        }
    }

    fn schedule_media_retry(&mut self, channel: Channel, attempt: u32) {
        if attempt > MEDIA_RETRY_ATTEMPTS {
            self.leave_voice();
            self.alert(
                "A conexão de voz caiu e não foi possível reconectar. Entre na call novamente.",
            );
            return;
        }
        let generation = self.media_generation;
        let notifier = self.notifier.clone();
        self.spawn(async move {
            tokio::time::sleep(Duration::from_millis(1500 * attempt as u64)).await;
            notifier.send(AppEvent::RetryMedia {
                generation,
                channel,
                attempt,
            });
        });
    }

    /// Encerra a mídia local (LiveKit, microfone e vozes)
    fn disconnect_media(&mut self) {
        self.media_generation += 1;
        if let Some(session) = self.media.take() {
            self.spawn(session.close());
        }
        self.model.speaking.clear();
        // Câmera e transmissão acabam junto com a sala
        self.camera_busy = false;
        self.screen_busy = false;
        self.mark_camera_stopped();
        self.mark_screen_stopped();
        self.frames.clear();
    }

    fn media_notify(&self) -> session::Notify {
        let generation = self.media_generation;
        let notifier = self.notifier.clone();
        Arc::new(move |event| notifier.send(AppEvent::Media { generation, event }))
    }

    // ==================== Vídeo ====================

    pub fn camera_on(&self) -> bool {
        self.model.me.as_ref().is_some_and(|m| m.is_camera_on)
    }

    pub fn screen_sharing(&self) -> bool {
        self.model.me.as_ref().is_some_and(|m| m.is_screen_sharing)
    }

    pub fn camera_busy(&self) -> bool {
        self.camera_busy
    }

    /// Liga/desliga a câmera (720p 30 FPS com simulcast)
    pub fn toggle_camera(&mut self) {
        if self.model.voice_channel.is_none() || self.camera_busy {
            return;
        }
        let Some(media) = &self.media else {
            self.alert("Erro ao ligar a câmera: a conexão de voz/vídeo (LiveKit) não está ativa");
            return;
        };
        if self.camera_on() {
            self.spawn(media.stop_camera());
            self.mark_camera_stopped();
            return;
        }
        let start = media.start_camera(self.settings.camera_device.clone(), self.media_notify());
        self.camera_busy = true;
        let generation = self.media_generation;
        let notifier = self.notifier.clone();
        self.spawn(async move {
            let result = start.await.map_err(|e| format!("{e:#}"));
            notifier.send(AppEvent::CameraStarted { generation, result });
        });
    }

    fn on_camera_started(&mut self, generation: u64, result: Result<(), String>) {
        if generation != self.media_generation {
            return;
        }
        self.camera_busy = false;
        match result {
            Ok(()) => {
                self.model.set_my_video(Some(true), None);
                if let Some(s) = self.socket() {
                    s.emit(events::UPDATE_USER_STATE, json!({ "isCameraOn": true }));
                }
            }
            Err(err) => {
                tracing::error!("[App] Falha ao ligar a câmera: {err}");
                self.alert(camera_error_message(&err));
            }
        }
    }

    fn mark_camera_stopped(&mut self) {
        if !self.camera_on() {
            return;
        }
        self.model.set_my_video(Some(false), None);
        if let Some(s) = self.socket()
            && self.model.connected
        {
            s.emit(events::UPDATE_USER_STATE, json!({ "isCameraOn": false }));
        }
    }

    /// Troca a câmera (ao vivo se estiver ligada)
    pub fn set_camera_device(&mut self, device: Option<String>) {
        self.settings.camera_device = device;
        self.settings.save();
        if self.camera_on()
            && !self.camera_busy
            && let Some(media) = &self.media
        {
            let start =
                media.start_camera(self.settings.camera_device.clone(), self.media_notify());
            self.camera_busy = true;
            let generation = self.media_generation;
            let notifier = self.notifier.clone();
            self.spawn(async move {
                let result = start.await.map_err(|e| format!("{e:#}"));
                notifier.send(AppEvent::CameraStarted { generation, result });
            });
        }
    }

    /// Botão de transmitir: abre o seletor (ou para a transmissão atual)
    pub fn toggle_screen_share(&mut self) {
        if self.model.voice_channel.is_none() {
            self.alert("Entre em um canal de voz antes de compartilhar a tela!");
            return;
        }
        if self.screen_sharing() {
            self.stop_screen_share();
            return;
        }
        if self.screen_busy {
            return;
        }
        let system_picker = video::uses_system_picker();
        self.ui.screen_picker = Some(crate::ui::ScreenPicker {
            system_picker,
            ..Default::default()
        });
        if !system_picker {
            let notifier = self.notifier.clone();
            self.rt.spawn_blocking(move || {
                notifier.send(AppEvent::ScreenSources(video::list_sources()));
            });
        }
    }

    pub fn start_screen_share(
        &mut self,
        source: Option<ScreenSource>,
        preset: StreamPreset,
        with_audio: bool,
    ) {
        let Some(media) = &self.media else {
            self.alert(
                "Erro ao compartilhar tela: a conexão de voz/vídeo (LiveKit) não está ativa",
            );
            return;
        };
        let start = media.start_screen(source, preset, with_audio, self.media_notify());
        self.screen_busy = true;
        let generation = self.media_generation;
        let notifier = self.notifier.clone();
        self.spawn(async move {
            let result = start.await.map_err(|e| format!("{e:#}"));
            notifier.send(AppEvent::ScreenStarted {
                generation,
                preset,
                with_audio,
                result,
            });
        });
    }

    fn on_screen_started(
        &mut self,
        generation: u64,
        preset: StreamPreset,
        with_audio: bool,
        result: Result<bool, String>,
    ) {
        if generation != self.media_generation {
            return;
        }
        self.screen_busy = false;
        match result {
            Ok(audio_ok) => {
                self.model
                    .set_my_video(None, Some((true, Some(preset.key.to_string()))));
                self.play(Sound::StreamStarted);
                self.model.view = View::Call;
                if let (Some(s), Some(channel)) = (self.socket(), &self.model.voice_channel) {
                    s.emit(
                        events::START_SCREEN_SHARE,
                        json!({
                            "channelId": channel.id,
                            "preset": preset.key,
                            "width": preset.width,
                            "height": preset.height,
                            "fps": preset.fps,
                        }),
                    );
                    s.emit(
                        events::UPDATE_USER_STATE,
                        json!({ "isScreenSharing": true }),
                    );
                }
                if with_audio && !audio_ok {
                    self.alert("A transmissão começou, mas sem o áudio do sistema.");
                }
            }
            Err(err) => {
                tracing::error!("[App] Falha ao iniciar compartilhamento de tela: {err}");
                self.alert(format!("Erro ao compartilhar tela: {err}"));
            }
        }
    }

    pub fn stop_screen_share(&mut self) {
        if let Some(media) = &self.media {
            self.spawn(media.stop_screen());
        }
        self.mark_screen_stopped();
    }

    fn mark_screen_stopped(&mut self) {
        if !self.screen_sharing() {
            return;
        }
        self.model.set_my_video(None, Some((false, None)));
        if let Some(s) = self.socket()
            && self.model.connected
        {
            let channel_id = self.model.voice_channel.as_ref().map(|c| c.id.clone());
            s.emit(
                events::STOP_SCREEN_SHARE,
                json!({ "channelId": channel_id }),
            );
            s.emit(
                events::UPDATE_USER_STATE,
                json!({ "isScreenSharing": false }),
            );
        }
    }

    /// A própria transmissão é sempre prévia local; as dos outros só baixam depois de "Assistir"
    pub fn is_watching(&self, user_id: &str) -> bool {
        self.model.my_id() == Some(user_id) || self.model.watching.contains(user_id)
    }

    pub fn set_watching(&mut self, user_id: &str, watching: bool) {
        if watching == self.is_watching(user_id) {
            return;
        }
        self.play(if watching {
            Sound::JoinStream
        } else {
            Sound::LeaveStream
        });
        if watching {
            self.model.watching.insert(user_id.to_string());
        } else {
            self.model.watching.remove(user_id);
        }
        if let Some(media) = &self.media {
            media.set_watching(user_id, watching);
        }
        // Avisa quem transmite (ele ouve o som de espectador entrando/saindo)
        if let Some(s) = self.socket() {
            s.emit(
                events::STREAM_WATCH,
                json!({ "sharerId": user_id, "watching": watching }),
            );
        }
    }

    /// Volume do áudio da transmissão de alguém (0 a 200 %) e se está mutado
    pub fn stream_volume(&self, user_id: &str) -> (u16, bool) {
        let m = self.mixer.lock().unwrap();
        (
            m.volumes.stream.get(user_id).copied().unwrap_or(100),
            m.volumes.stream_muted.contains(user_id),
        )
    }

    pub fn set_stream_volume(&self, user_id: &str, volume: u16) {
        self.mixer
            .lock()
            .unwrap()
            .volumes
            .stream
            .insert(user_id.to_string(), volume.min(200));
    }

    pub fn toggle_stream_mute(&self, user_id: &str) {
        let mut m = self.mixer.lock().unwrap();
        if !m.volumes.stream_muted.remove(user_id) {
            m.volumes.stream_muted.insert(user_id.to_string());
        }
    }

    /// Câmera em destaque (recebe a camada de maior qualidade)
    pub fn focus_changed(&self) {
        if let Some(media) = &self.media {
            media.set_focus(self.ui.focused_camera());
        }
    }

    // ==================== Áudio ====================

    /// Aplica modo de ruído / sensibilidade na call em andamento
    pub fn apply_noise_settings(&mut self) {
        self.settings.save();
        if let Some(media) = &self.media {
            media.set_noise(NoiseSettings::from_settings(&self.settings));
        }
    }

    pub fn set_mic_device(&mut self, device: Option<String>) {
        self.settings.mic_device = device.clone();
        self.settings.save();
        if let Some(media) = &self.media {
            let generation = self.media_generation;
            let notifier = self.notifier.clone();
            let _guard = self.rt.enter();
            media.switch_mic(
                device,
                Arc::new(move |event| notifier.send(AppEvent::Media { generation, event })),
            );
        }
    }

    pub fn set_speaker_device(&mut self, device: Option<String>) {
        self.settings.speaker_device = device;
        self.settings.save();
        self.restart_output();
    }

    pub fn user_volume(&self, user_id: &str) -> (u16, bool) {
        let m = self.mixer.lock().unwrap();
        (
            m.volumes.user.get(user_id).copied().unwrap_or(100),
            m.volumes.user_muted.contains(user_id),
        )
    }

    /// Volume da voz de outra pessoa (0 a 200 %)
    pub fn set_user_volume(&self, user_id: &str, volume: u16) {
        self.mixer
            .lock()
            .unwrap()
            .volumes
            .user
            .insert(user_id.to_string(), volume.min(200));
    }

    /// Silencia outra pessoa só para mim
    pub fn toggle_user_local_mute(&self, user_id: &str) {
        let mut m = self.mixer.lock().unwrap();
        if !m.volumes.user_muted.remove(user_id) {
            m.volumes.user_muted.insert(user_id.to_string());
        }
    }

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
        if let Some(media) = &self.media {
            media.set_muted(muted);
        }
        if let Some(s) = self.socket() {
            s.emit(events::UPDATE_USER_STATE, json!({ "isMuted": muted }));
        }
    }

    pub fn toggle_deafen(&mut self) {
        let Some(((muted, deafened), effect)) = self.model.toggle_deafen() else {
            return;
        };
        self.apply_effects(vec![effect]);
        self.mixer.lock().unwrap().volumes.deafened = deafened;
        if let Some(media) = &self.media {
            media.set_muted(muted);
        }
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
        // Sai da sala do LiveKit de verdade antes de fechar (os outros veem na hora)
        if let Some(session) = self.media.take() {
            let _ = self.rt.block_on(async {
                tokio::time::timeout(Duration::from_secs(2), session.close()).await
            });
        }
        if self.model.voice_channel.is_some() {
            self.leave_voice_locally();
        }
        if let Some(s) = self.socket.take() {
            s.disconnect();
        }
    }
}

fn camera_error_message(err: &str) -> String {
    let lower = err.to_lowercase();
    if lower.contains("nenhuma câmera") {
        "Nenhuma câmera encontrada. Conecte uma câmera ou escolha outra nas configurações.".into()
    } else if lower.contains("denied") || lower.contains("negado") || lower.contains("0x80070005") {
        "O acesso à câmera foi bloqueado. No Windows, verifique Configurações > Privacidade e segurança > \
         Câmera e permita o acesso para aplicativos da área de trabalho."
            .into()
    } else {
        format!("Erro ao ligar a câmera: {err}")
    }
}

/// O app inteiro (sem janela) contra o servidor Rust de verdade
#[cfg(test)]
mod tests {
    use super::*;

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
            let port = crate::test_server::spawn();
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
                    "tempo esgotado esperando: {what}; estado: {:?}",
                    apps.iter()
                        .map(|a| (
                            a.model.me.as_ref().map(|m| m.nickname.clone()),
                            a.model.users.len(),
                            a.model.connected,
                            a.ui.alert.clone()
                        ))
                        .collect::<Vec<_>>()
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
