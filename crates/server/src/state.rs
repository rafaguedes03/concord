//! Estado do servidor e regras de cada evento, sem dependência do socket.io.
//!
//! Cada método aplica o evento ao estado e devolve a lista de envios ([`Emit`]) que
//! o servidor Node fazia, com os mesmos destinatários. Assim a lógica é testada sem
//! rede e a camada de socket (`handlers.rs`) só entrega as mensagens.

use std::collections::{HashMap, HashSet};

use concord_protocol::{events, *};
use serde::Serialize;
use serde_json::{Value, json};

/// Paleta de cores vibrantes para os avatares padrão.
pub const AVATAR_COLORS: [&str; 8] = [
    "#5865F2", // Blurple
    "#57F287", // Green
    "#FEE75C", // Yellow
    "#EB459E", // Fuchsia
    "#ED4245", // Red
    "#9B59B6", // Purple
    "#1ABC9C", // Turquoise
    "#E67E22", // Orange
];

/// Máximo de mensagens guardadas por canal de texto.
const MAX_MESSAGES_PER_CHANNEL: usize = 100;
const MAX_NICKNAME_CHARS: usize = 32;
const MAX_MESSAGE_CHARS: usize = 2000;

/// Para quem uma mensagem vai.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// Todos os sockets conectados (`io.emit`)
    All,
    /// Todos menos um (`socket.broadcast.emit`)
    AllExcept(String),
    /// Uma lista explícita de sockets (salas de voz e o próprio socket)
    Sids(Vec<String>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Emit {
    pub target: Target,
    pub event: &'static str,
    pub data: Value,
}

impl Emit {
    fn new(target: Target, event: &'static str, data: impl Serialize) -> Self {
        let data = serde_json::to_value(data).expect("payload sempre serializável");
        Self {
            target,
            event,
            data,
        }
    }
}

/// Fontes de aleatoriedade e tempo, trocáveis nos testes.
pub trait Env: Send {
    fn avatar_color(&mut self) -> String;
    /// Id curto no formato `<prefixo>_<ms>_<5 letras base36>`
    fn unique_id(&mut self, prefix: &str) -> String;
    /// Hora local "HH:MM"
    fn time_hhmm(&mut self) -> String;
}

/// Ambiente real: `rand` + relógio local.
pub struct SystemEnv;

impl Env for SystemEnv {
    fn avatar_color(&mut self) -> String {
        AVATAR_COLORS[rand::random_range(0..AVATAR_COLORS.len())].to_string()
    }

    fn unique_id(&mut self, prefix: &str) -> String {
        const BASE36: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
        let suffix: String = (0..5)
            .map(|_| BASE36[rand::random_range(0..BASE36.len())] as char)
            .collect();
        format!(
            "{prefix}_{}_{suffix}",
            chrono::Utc::now().timestamp_millis()
        )
    }

    fn time_hhmm(&mut self) -> String {
        chrono::Local::now().format("%H:%M").to_string()
    }
}

pub struct State {
    pub channels: Vec<Channel>,
    /// Usuários por id de socket, na ordem de entrada (o app mostra nessa ordem)
    users: Vec<User>,
    /// Quem assiste cada transmissão: id de quem transmite -> ids de quem assiste
    stream_viewers: HashMap<String, HashSet<String>>,
    /// Histórico por canal de texto
    messages: HashMap<String, Vec<ChatMessage>>,
    env: Box<dyn Env>,
}

impl State {
    pub fn new(env: Box<dyn Env>) -> Self {
        let channel = |id: &str, name: &str, kind| Channel {
            id: id.into(),
            name: name.into(),
            kind,
        };
        Self {
            channels: vec![
                channel(DEFAULT_VOICE_CHANNEL, "Geral", ChannelType::Voice),
                channel("jogos", "Jogos", ChannelType::Voice),
                channel("conversa", "Bate-papo", ChannelType::Voice),
                channel(DEFAULT_TEXT_CHANNEL, "chat-geral", ChannelType::Text),
            ],
            users: Vec::new(),
            stream_viewers: HashMap::new(),
            messages: HashMap::new(),
            env,
        }
    }

    pub fn user_count(&self) -> usize {
        self.users.len()
    }

    pub fn user(&self, sid: &str) -> Option<&User> {
        self.users.iter().find(|u| u.id == sid)
    }

    fn user_mut(&mut self, sid: &str) -> Option<&mut User> {
        self.users.iter_mut().find(|u| u.id == sid)
    }

    /// Sockets na sala de voz `channel_id`, opcionalmente sem um deles
    fn voice_room(&self, channel_id: &str, except: Option<&str>) -> Vec<String> {
        self.users
            .iter()
            .filter(|u| u.current_voice_channel.as_deref() == Some(channel_id))
            .filter(|u| Some(u.id.as_str()) != except)
            .map(|u| u.id.clone())
            .collect()
    }

    fn to_socket(sid: &str) -> Target {
        Target::Sids(vec![sid.to_string()])
    }

    // ==================== Transmissões ====================

    /// Encerra a transmissão de alguém (sem avisar ninguém)
    fn end_stream(&mut self, sharer_id: &str) {
        self.stream_viewers.remove(sharer_id);
    }

    /// Tira o espectador de todas as transmissões que ele assistia e avisa os streamers
    fn remove_viewer(&mut self, viewer_id: &str, out: &mut Vec<Emit>) {
        // Ordem estável para que os avisos saiam sempre na mesma sequência
        let mut sharers: Vec<&String> = self.stream_viewers.keys().collect();
        sharers.sort();
        let sharers: Vec<String> = sharers.into_iter().cloned().collect();
        for sharer_id in sharers {
            let removed = self
                .stream_viewers
                .get_mut(&sharer_id)
                .is_some_and(|viewers| viewers.remove(viewer_id));
            if removed {
                out.push(Emit::new(
                    Self::to_socket(&sharer_id),
                    events::STREAM_VIEWER_CHANGED,
                    StreamViewerChanged {
                        viewer_id: viewer_id.to_string(),
                        watching: false,
                    },
                ));
            }
        }
    }

    /// Usuário saiu da call: fecha a transmissão dele e para de assistir as dos outros
    fn leave_streams(&mut self, sid: &str, out: &mut Vec<Emit>) {
        self.end_stream(sid);
        self.remove_viewer(sid, out);
    }

    // ==================== Eventos ====================

    /// `join-server`: devolve a resposta (ack) e os avisos para os outros
    pub fn join_server(&mut self, sid: &str, p: JoinServer) -> (JoinServerAck, Vec<Emit>) {
        let nickname = clean_nickname(p.nickname.as_deref().unwrap_or("Anonimo"));
        let user = User {
            id: sid.to_string(),
            user_id: p
                .user_id
                .filter(|id| !id.is_empty())
                .unwrap_or_else(|| format!("user_{sid}")),
            nickname,
            current_voice_channel: None,
            current_text_channel: Some(DEFAULT_TEXT_CHANNEL.to_string()),
            is_muted: false,
            is_deafened: false,
            is_screen_sharing: false,
            is_camera_on: false,
            avatar_color: self.env.avatar_color(),
            avatar_url: p.avatar_url.filter(|u| !u.is_empty()),
            screen_preset: None,
        };
        tracing::info!(
            "[User] {} (#{}) entrou no servidor.",
            user.nickname,
            user.user_id
        );

        // Um mesmo socket que repete o join substitui o registro antigo (Map.set no Node)
        match self.users.iter_mut().find(|u| u.id == sid) {
            Some(existing) => *existing = user.clone(),
            None => self.users.push(user.clone()),
        }

        let ack = JoinServerAck {
            me: user.clone(),
            channels: self.channels.clone(),
            users: self.users.clone(),
        };
        let out = vec![Emit::new(
            Target::AllExcept(sid.to_string()),
            events::USER_JOINED_SERVER,
            &user,
        )];
        (ack, out)
    }

    pub fn update_user_avatar(&mut self, sid: &str, p: UpdateUserAvatar) -> Vec<Emit> {
        let Some(user) = self.user_mut(sid) else {
            return vec![];
        };
        user.avatar_url = p.avatar_url;
        vec![Emit::new(Target::All, events::USER_UPDATED, &*user)]
    }

    pub fn create_channel(&mut self, sid: &str, p: CreateChannel) -> (ChannelAck, Vec<Emit>) {
        let name = p.name.unwrap_or_default();
        let name = if name.is_empty() {
            "novo-canal".to_string()
        } else {
            name
        };
        let name = name
            .trim()
            .to_lowercase()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join("-");
        let channel = Channel {
            id: self.env.unique_id("ch"),
            name,
            kind: if p.kind.as_deref() == Some("text") {
                ChannelType::Text
            } else {
                ChannelType::Voice
            },
        };
        self.channels.push(channel.clone());
        tracing::info!(
            "[Canal Criado] {} ({:?}) por {sid}",
            channel.name,
            channel.kind
        );

        let out = vec![Emit::new(Target::All, events::CHANNEL_CREATED, &channel)];
        let ack = ChannelAck {
            success: true,
            channel: Some(channel),
            message: None,
        };
        (ack, out)
    }

    pub fn delete_channel(&mut self, p: ChannelRef) -> (ChannelAck, Vec<Emit>) {
        let channel_id = p.channel_id.unwrap_or_default();
        let fail = |message: &str| ChannelAck {
            success: false,
            channel: None,
            message: Some(message.to_string()),
        };
        if channel_id == DEFAULT_VOICE_CHANNEL || channel_id == DEFAULT_TEXT_CHANNEL {
            return (fail("Os canais padrão não podem ser excluídos."), vec![]);
        }
        let Some(index) = self.channels.iter().position(|c| c.id == channel_id) else {
            return (fail("Canal não encontrado"), vec![]);
        };

        let removed = self.channels.remove(index);
        tracing::info!("[Canal Excluído] {} ({})", removed.name, removed.id);

        let mut out = Vec::new();
        // Canal de voz: desconecta quem estiver nele. Como no Node, os sockets continuam
        // na sala, então todos os que estavam lá recebem cada aviso de saída.
        if removed.kind == ChannelType::Voice {
            let room = self.voice_room(&channel_id, None);
            for sid in &room {
                self.leave_streams(sid, &mut out);
                let user = self.user_mut(sid).expect("usuário da sala existe");
                user.current_voice_channel = None;
                user.is_screen_sharing = false;
                user.is_camera_on = false;
                let user = user.clone();
                out.push(Emit::new(
                    Target::Sids(room.clone()),
                    events::USER_LEFT_VOICE_CHANNEL,
                    UserLeftVoiceChannel {
                        user_id: sid.clone(),
                        channel_id: channel_id.clone(),
                    },
                ));
                out.push(Emit::new(Target::All, events::USER_UPDATED, &user));
            }
        }

        self.messages.remove(&channel_id);
        out.push(Emit::new(
            Target::All,
            events::CHANNEL_DELETED,
            ChannelDeleted { channel_id },
        ));
        (
            ChannelAck {
                success: true,
                ..Default::default()
            },
            out,
        )
    }

    /// `join-voice-channel`: `None` quando o socket ainda não fez `join-server` (sem resposta)
    pub fn join_voice_channel(
        &mut self,
        sid: &str,
        p: ChannelRef,
    ) -> Option<(JoinVoiceAck, Vec<Emit>)> {
        let channel_id = p.channel_id.unwrap_or_default();
        let old_channel = self.user(sid)?.current_voice_channel.clone();

        if old_channel.as_deref() == Some(channel_id.as_str()) {
            let ack = JoinVoiceAck {
                success: true,
                users_in_room: vec![],
            };
            return Some((ack, vec![]));
        }

        let mut out = Vec::new();
        // Se já estava em outro canal, sai dele primeiro
        if let Some(old) = old_channel {
            self.leave_streams(sid, &mut out);
            let user = self.user_mut(sid).expect("usuário existe");
            user.current_voice_channel = None;
            user.is_screen_sharing = false;
            user.is_camera_on = false;
            out.push(Emit::new(
                Target::Sids(self.voice_room(&old, None)),
                events::USER_LEFT_VOICE_CHANNEL,
                UserLeftVoiceChannel {
                    user_id: sid.to_string(),
                    channel_id: old,
                },
            ));
        }

        let user = self.user_mut(sid).expect("usuário existe");
        user.current_voice_channel = Some(channel_id.clone());
        let user = user.clone();

        let users_in_room: Vec<User> = self
            .users
            .iter()
            .filter(|u| u.current_voice_channel.as_deref() == Some(channel_id.as_str()))
            .cloned()
            .collect();
        tracing::info!(
            "[Voz] {} entrou em {channel_id}. Usuários na sala: {}",
            user.nickname,
            users_in_room.len()
        );

        out.push(Emit::new(
            Target::Sids(self.voice_room(&channel_id, Some(sid))),
            events::USER_JOINED_VOICE_CHANNEL,
            UserJoinedVoiceChannel {
                user: user.clone(),
                channel_id,
            },
        ));
        out.push(Emit::new(Target::All, events::USER_UPDATED, &user));

        let ack = JoinVoiceAck {
            success: true,
            users_in_room,
        };
        Some((ack, out))
    }

    pub fn leave_voice_channel(&mut self, sid: &str) -> Vec<Emit> {
        let Some(channel_id) = self.user(sid).and_then(|u| u.current_voice_channel.clone()) else {
            return vec![];
        };
        let mut out = Vec::new();
        self.leave_streams(sid, &mut out);
        let user = self.user_mut(sid).expect("usuário existe");
        user.current_voice_channel = None;
        user.is_screen_sharing = false;
        user.is_camera_on = false;
        let user = user.clone();
        tracing::info!("[Voz] {} saiu da sala {channel_id}", user.nickname);

        out.push(Emit::new(
            Target::Sids(self.voice_room(&channel_id, None)),
            events::USER_LEFT_VOICE_CHANNEL,
            UserLeftVoiceChannel {
                user_id: sid.to_string(),
                channel_id,
            },
        ));
        out.push(Emit::new(Target::All, events::USER_UPDATED, &user));
        out
    }

    pub fn update_user_state(&mut self, sid: &str, p: UpdateUserState) -> Vec<Emit> {
        let Some(user) = self.user_mut(sid) else {
            return vec![];
        };
        if let Some(v) = p.is_muted {
            user.is_muted = v;
        }
        if let Some(v) = p.is_deafened {
            user.is_deafened = v;
        }
        if let Some(v) = p.is_camera_on {
            user.is_camera_on = v;
        }
        let stopped_sharing = p.is_screen_sharing == Some(false);
        if let Some(v) = p.is_screen_sharing {
            user.is_screen_sharing = v;
        }
        let user = user.clone();
        if stopped_sharing {
            self.end_stream(sid);
        }

        let mut out = Vec::new();
        if let Some(channel) = &user.current_voice_channel {
            out.push(Emit::new(
                Target::Sids(self.voice_room(channel, None)),
                events::USER_STATE_CHANGED,
                UserStateChanged {
                    user_id: sid.to_string(),
                    is_muted: user.is_muted,
                    is_deafened: user.is_deafened,
                    is_screen_sharing: user.is_screen_sharing,
                    is_camera_on: user.is_camera_on,
                },
            ));
        }
        out.push(Emit::new(Target::All, events::USER_UPDATED, &user));
        out
    }

    pub fn start_screen_share(&mut self, sid: &str, p: StartScreenShare) -> Vec<Emit> {
        let mut out = Vec::new();
        let mut user_channel = None;
        if let Some(user) = self.user_mut(sid) {
            user.is_screen_sharing = true;
            user.screen_preset = p.preset.clone();
            user_channel = user.current_voice_channel.clone();
            out.push(Emit::new(Target::All, events::USER_UPDATED, &*user));
        }
        let Some(target) = p.channel_id.filter(|c| !c.is_empty()).or(user_channel) else {
            return out;
        };
        out.push(Emit::new(
            Target::Sids(self.voice_room(&target, Some(sid))),
            events::SCREEN_SHARE_STARTED,
            ScreenShareStarted {
                user_id: sid.to_string(),
                preset: p.preset,
                width: p.width,
                height: p.height,
                fps: p.fps,
            },
        ));
        out
    }

    pub fn stop_screen_share(&mut self, sid: &str, p: ChannelRef) -> Vec<Emit> {
        self.end_stream(sid);
        let mut out = Vec::new();
        let mut user_channel = None;
        if let Some(user) = self.user_mut(sid) {
            user.is_screen_sharing = false;
            user_channel = user.current_voice_channel.clone();
            out.push(Emit::new(Target::All, events::USER_UPDATED, &*user));
        }
        if let Some(target) = p.channel_id.filter(|c| !c.is_empty()).or(user_channel) {
            out.push(Emit::new(
                Target::Sids(self.voice_room(&target, Some(sid))),
                events::SCREEN_SHARE_STOPPED,
                ScreenShareStopped {
                    user_id: sid.to_string(),
                },
            ));
        }
        out
    }

    /// Espectador começou/parou de assistir uma transmissão: avisa quem transmite
    pub fn stream_watch(&mut self, sid: &str, p: StreamWatch) -> Vec<Emit> {
        let Some(sharer_id) = p.sharer_id else {
            return vec![];
        };
        let (Some(viewer), Some(sharer)) = (self.user(sid), self.user(&sharer_id)) else {
            return vec![];
        };
        if sharer_id == sid {
            return vec![];
        }

        if p.watching {
            // Só conta quem está na mesma call e se a transmissão está ativa
            if !sharer.is_screen_sharing || viewer.current_voice_channel.is_none() {
                return vec![];
            }
            if viewer.current_voice_channel != sharer.current_voice_channel {
                return vec![];
            }
            let viewers = self.stream_viewers.entry(sharer_id.clone()).or_default();
            if !viewers.insert(sid.to_string()) {
                return vec![];
            }
        } else {
            let removed = self
                .stream_viewers
                .get_mut(&sharer_id)
                .is_some_and(|viewers| viewers.remove(sid));
            if !removed {
                return vec![];
            }
        }

        vec![Emit::new(
            Self::to_socket(&sharer_id),
            events::STREAM_VIEWER_CHANGED,
            StreamViewerChanged {
                viewer_id: sid.to_string(),
                watching: p.watching,
            },
        )]
    }

    pub fn send_message(&mut self, sid: &str, p: SendMessage) -> Vec<Emit> {
        let text = p.text.unwrap_or_default();
        let image = p.image.filter(|i| !i.is_empty());
        if text.trim().is_empty() && image.is_none() {
            return vec![];
        }

        if self.user(sid).is_none() {
            // Mensagem de um socket que ainda não fez join-server (o app antigo mandava assim)
            let user = User {
                id: sid.to_string(),
                user_id: format!("user_{sid}"),
                nickname: clean_nickname(p.sender_name.as_deref().unwrap_or("Amigo")),
                current_voice_channel: None,
                current_text_channel: None,
                is_muted: false,
                is_deafened: false,
                is_screen_sharing: false,
                is_camera_on: false,
                avatar_color: self.env.avatar_color(),
                avatar_url: p.avatar_url.clone().filter(|u| !u.is_empty()),
                screen_preset: None,
            };
            self.users.push(user);
        } else if let Some(avatar) = p.avatar_url.filter(|u| !u.is_empty()) {
            let user = self.user_mut(sid).expect("usuário existe");
            if user.avatar_url.as_deref().is_none_or(str::is_empty) {
                user.avatar_url = Some(avatar);
            }
        }
        let user = self.user(sid).expect("usuário existe").clone();

        let channel_id = p
            .channel_id
            .filter(|c| !c.is_empty())
            .unwrap_or_else(|| DEFAULT_TEXT_CHANNEL.to_string());
        let message = ChatMessage {
            id: self.env.unique_id("msg"),
            channel_id: channel_id.clone(),
            sender: MessageSender {
                id: user.id,
                nickname: user.nickname,
                avatar_color: user.avatar_color,
                avatar_url: user.avatar_url,
            },
            text: text.trim().chars().take(MAX_MESSAGE_CHARS).collect(),
            image,
            timestamp: self.env.time_hhmm(),
        };

        let history = self.messages.entry(channel_id).or_default();
        history.push(message.clone());
        if history.len() > MAX_MESSAGES_PER_CHANNEL {
            history.remove(0);
        }

        vec![Emit::new(Target::All, events::NEW_MESSAGE, &message)]
    }

    pub fn get_messages(&self, p: ChannelRef) -> Vec<ChatMessage> {
        p.channel_id
            .and_then(|c| self.messages.get(&c).cloned())
            .unwrap_or_default()
    }

    pub fn disconnect(&mut self, sid: &str) -> Vec<Emit> {
        let Some(user) = self.user(sid).cloned() else {
            return vec![];
        };
        tracing::info!("[-] Usuário desconectou: {} ({sid})", user.nickname);
        let mut out = Vec::new();
        self.leave_streams(sid, &mut out);
        if let Some(channel) = &user.current_voice_channel {
            out.push(Emit::new(
                Target::Sids(self.voice_room(channel, Some(sid))),
                events::USER_LEFT_VOICE_CHANNEL,
                UserLeftVoiceChannel {
                    user_id: sid.to_string(),
                    channel_id: channel.clone(),
                },
            ));
        }
        self.users.retain(|u| u.id != sid);
        out.push(Emit::new(Target::All, events::USER_LEFT_SERVER, json!(sid)));
        out
    }
}

/// Apelido sem espaços nas pontas, com no máximo 32 caracteres (vazio vira "Anonimo")
fn clean_nickname(nickname: &str) -> String {
    let nick: String = nickname.trim().chars().take(MAX_NICKNAME_CHARS).collect();
    if nick.is_empty() {
        "Anonimo".to_string()
    } else {
        nick
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeEnv(u32);
    impl Env for FakeEnv {
        fn avatar_color(&mut self) -> String {
            AVATAR_COLORS[0].to_string()
        }
        fn unique_id(&mut self, prefix: &str) -> String {
            self.0 += 1;
            format!("{prefix}_{}", self.0)
        }
        fn time_hhmm(&mut self) -> String {
            "12:34".into()
        }
    }

    fn state() -> State {
        State::new(Box::new(FakeEnv(0)))
    }

    fn join(s: &mut State, sid: &str, nick: &str) {
        s.join_server(
            sid,
            JoinServer {
                nickname: Some(nick.into()),
                ..Default::default()
            },
        );
    }

    fn join_voice(s: &mut State, sid: &str, channel: &str) -> Vec<Emit> {
        s.join_voice_channel(
            sid,
            ChannelRef {
                channel_id: Some(channel.into()),
            },
        )
        .unwrap()
        .1
    }

    fn sids(v: &[&str]) -> Target {
        Target::Sids(v.iter().map(|s| s.to_string()).collect())
    }

    fn find<'a>(out: &'a [Emit], event: &str) -> Vec<&'a Emit> {
        out.iter().filter(|e| e.event == event).collect()
    }

    #[test]
    fn join_server_limpa_apelido_e_avisa_os_outros() {
        let mut s = state();
        let (ack, out) = s.join_server(
            "a",
            JoinServer {
                nickname: Some(format!("  {}  ", "x".repeat(40))),
                user_id: Some("dev1".into()),
                avatar_url: None,
            },
        );
        assert_eq!(ack.me.nickname, "x".repeat(32));
        assert_eq!(ack.me.user_id, "dev1");
        assert_eq!(ack.channels.len(), 4);
        assert_eq!(out[0].target, Target::AllExcept("a".into()));
        assert_eq!(out[0].event, events::USER_JOINED_SERVER);

        let (ack, _) = s.join_server("b", JoinServer::default());
        assert_eq!(ack.me.nickname, "Anonimo");
        assert_eq!(ack.me.user_id, "user_b");
        assert_eq!(ack.users.len(), 2);
    }

    #[test]
    fn canais_padrao_nao_podem_ser_excluidos() {
        let mut s = state();
        let (ack, out) = s.delete_channel(ChannelRef {
            channel_id: Some("geral".into()),
        });
        assert!(!ack.success);
        assert!(out.is_empty());
        let (ack, _) = s.delete_channel(ChannelRef {
            channel_id: Some("nao-existe".into()),
        });
        assert_eq!(ack.message.as_deref(), Some("Canal não encontrado"));
    }

    #[test]
    fn criar_canal_normaliza_nome() {
        let mut s = state();
        let (ack, out) = s.create_channel(
            "a",
            CreateChannel {
                name: Some("  Sala   Nova ".into()),
                kind: Some("text".into()),
            },
        );
        let channel = ack.channel.unwrap();
        assert_eq!(channel.name, "sala-nova");
        assert_eq!(channel.kind, ChannelType::Text);
        assert_eq!(channel.id, "ch_1");
        assert_eq!(out[0].event, events::CHANNEL_CREATED);
    }

    #[test]
    fn excluir_canal_de_voz_tira_todos_da_call() {
        let mut s = state();
        join(&mut s, "a", "Ana");
        join(&mut s, "b", "Bia");
        let (ack, _) = s.create_channel("a", CreateChannel::default());
        let id = ack.channel.unwrap().id;
        join_voice(&mut s, "a", &id);
        join_voice(&mut s, "b", &id);

        let (ack, out) = s.delete_channel(ChannelRef {
            channel_id: Some(id.clone()),
        });
        assert!(ack.success);
        let left = find(&out, events::USER_LEFT_VOICE_CHANNEL);
        assert_eq!(left.len(), 2);
        assert_eq!(left[0].target, sids(&["a", "b"]));
        assert!(s.user("a").unwrap().current_voice_channel.is_none());
        assert_eq!(out.last().unwrap().event, events::CHANNEL_DELETED);
    }

    #[test]
    fn entrar_em_voz_avisa_a_sala_sem_o_proprio() {
        let mut s = state();
        join(&mut s, "a", "Ana");
        join(&mut s, "b", "Bia");
        join_voice(&mut s, "a", "geral");
        let (ack, out) = s
            .join_voice_channel(
                "b",
                ChannelRef {
                    channel_id: Some("geral".into()),
                },
            )
            .unwrap();
        assert_eq!(ack.users_in_room.len(), 2);
        let joined = find(&out, events::USER_JOINED_VOICE_CHANNEL);
        assert_eq!(joined[0].target, sids(&["a"]));

        // Trocar de canal avisa quem ficou no antigo
        let out = join_voice(&mut s, "b", "jogos");
        let left = find(&out, events::USER_LEFT_VOICE_CHANNEL);
        assert_eq!(left[0].target, sids(&["a"]));

        // Entrar no mesmo canal de novo não muda nada
        let (ack, out) = s
            .join_voice_channel(
                "b",
                ChannelRef {
                    channel_id: Some("jogos".into()),
                },
            )
            .unwrap();
        assert!(ack.users_in_room.is_empty());
        assert!(out.is_empty());
    }

    #[test]
    fn join_voice_sem_join_server_nao_responde() {
        let mut s = state();
        assert!(s.join_voice_channel("x", ChannelRef::default()).is_none());
    }

    #[test]
    fn espectadores_de_transmissao() {
        let mut s = state();
        join(&mut s, "a", "Ana");
        join(&mut s, "b", "Bia");
        join_voice(&mut s, "a", "geral");
        join_voice(&mut s, "b", "geral");

        let watch = |watching| StreamWatch {
            sharer_id: Some("a".into()),
            watching,
        };
        // Sem transmissão ativa, não conta
        assert!(s.stream_watch("b", watch(true)).is_empty());

        let out = s.start_screen_share(
            "a",
            StartScreenShare {
                preset: Some("720p60".into()),
                ..Default::default()
            },
        );
        assert_eq!(
            find(&out, events::SCREEN_SHARE_STARTED)[0].target,
            sids(&["b"])
        );
        assert_eq!(
            s.user("a").unwrap().screen_preset.as_deref(),
            Some("720p60")
        );

        let out = s.stream_watch("b", watch(true));
        assert_eq!(out[0].target, sids(&["a"]));
        assert_eq!(out[0].data, json!({ "viewerId": "b", "watching": true }));
        // Repetido não avisa de novo
        assert!(s.stream_watch("b", watch(true)).is_empty());

        // Espectador sai da call: o streamer é avisado
        let out = s.leave_voice_channel("b");
        let changed = find(&out, events::STREAM_VIEWER_CHANGED);
        assert_eq!(
            changed[0].data,
            json!({ "viewerId": "b", "watching": false })
        );
        assert!(s.stream_watch("b", watch(false)).is_empty());
    }

    #[test]
    fn mensagens_guardam_so_as_ultimas_100() {
        let mut s = state();
        join(&mut s, "a", "Ana");
        assert!(
            s.send_message(
                "a",
                SendMessage {
                    text: Some("   ".into()),
                    ..Default::default()
                }
            )
            .is_empty()
        );
        for i in 0..105 {
            s.send_message(
                "a",
                SendMessage {
                    text: Some(format!(" msg {i} ")),
                    ..Default::default()
                },
            );
        }
        let msgs = s.get_messages(ChannelRef {
            channel_id: Some("chat-geral".into()),
        });
        assert_eq!(msgs.len(), 100);
        assert_eq!(msgs[0].text, "msg 5");
        assert_eq!(msgs[99].timestamp, "12:34");
    }

    #[test]
    fn mensagem_de_socket_sem_join_cria_usuario() {
        let mut s = state();
        let out = s.send_message(
            "z",
            SendMessage {
                text: Some("oi".into()),
                sender_name: Some("Zé".into()),
                ..Default::default()
            },
        );
        assert_eq!(out[0].data["sender"]["nickname"], "Zé");
        assert_eq!(s.user_count(), 1);
    }

    #[test]
    fn desconectar_avisa_sala_e_servidor() {
        let mut s = state();
        join(&mut s, "a", "Ana");
        join(&mut s, "b", "Bia");
        join_voice(&mut s, "a", "geral");
        join_voice(&mut s, "b", "geral");
        let out = s.disconnect("a");
        assert_eq!(
            find(&out, events::USER_LEFT_VOICE_CHANNEL)[0].target,
            sids(&["b"])
        );
        let last = out.last().unwrap();
        assert_eq!(last.event, events::USER_LEFT_SERVER);
        assert_eq!(last.data, json!("a"));
        assert_eq!(s.user_count(), 1);
        assert!(s.disconnect("a").is_empty());
    }
}
