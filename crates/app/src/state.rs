//! Estado do cliente (o que eram os `useState` do App.jsx) e como cada evento do
//! servidor o altera. Sem rede nem interface: os efeitos colaterais (sons, sair da
//! call) voltam como [`Effect`] para quem chamou.

use std::collections::HashSet;

use concord_protocol::{events, *};
use serde::de::DeserializeOwned;
use serde_json::Value;

/// Versão deste app, comparada com o version.json do servidor
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Chat,
    Call,
}

/// Estado da mídia (LiveKit) da call atual
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaState {
    Connecting,
    Connected,
    Reconnecting,
}

/// Sons de aviso (tocados pelo motor de áudio)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Sound {
    JoinCall,
    LeaveCall,
    Mute,
    Unmute,
    Deafen,
    Undeafen,
    StreamStarted,
    JoinStream,
    LeaveStream,
}

/// O que o app precisa fazer além de atualizar o estado
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    Play(Sound),
    /// A call atual deixou de existir (canal excluído): encerra a mídia local
    LeaveVoiceLocally,
    /// O canal de texto aberto foi excluído: abre este no lugar
    OpenTextChannel(Channel),
}

#[derive(Debug, Clone, PartialEq)]
pub struct UpdateInfo {
    pub version: String,
    pub notes: String,
}

#[derive(Debug, Clone)]
pub struct Model {
    pub connected: bool,
    pub me: Option<User>,
    pub channels: Vec<Channel>,
    pub users: Vec<User>,
    pub voice_channel: Option<Channel>,
    pub text_channel: Option<Channel>,
    /// Mensagens do canal de texto aberto
    pub messages: Vec<ChatMessage>,
    pub speaking: HashSet<String>,
    /// Transmissões que estou assistindo
    pub watching: HashSet<String>,
    /// Quem está assistindo a minha transmissão
    pub stream_viewers: HashSet<String>,
    pub view: View,
    pub media: Option<MediaState>,
    pub update: Option<UpdateInfo>,
}

impl Default for Model {
    fn default() -> Self {
        Self {
            connected: false,
            me: None,
            channels: Vec::new(),
            users: Vec::new(),
            voice_channel: None,
            text_channel: None,
            messages: Vec::new(),
            speaking: HashSet::new(),
            watching: HashSet::new(),
            stream_viewers: HashSet::new(),
            view: View::Chat,
            media: None,
            update: None,
        }
    }
}

/// `true` só se `version` for mais nova que a instalada (evita oferecer downgrade)
pub fn is_newer_version(version: &str, current: &str) -> bool {
    let parse = |v: &str| -> Vec<u64> {
        v.trim()
            .split('.')
            .map(|p| p.parse().unwrap_or(0))
            .collect()
    };
    let (a, b) = (parse(version), parse(current));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (
            a.get(i).copied().unwrap_or(0),
            b.get(i).copied().unwrap_or(0),
        );
        if x != y {
            return x > y;
        }
    }
    false
}

fn parse<T: DeserializeOwned>(data: Value) -> Option<T> {
    match serde_json::from_value(data) {
        Ok(v) => Some(v),
        Err(err) => {
            tracing::warn!("payload inesperado do servidor: {err}");
            None
        }
    }
}

impl Model {
    pub fn my_id(&self) -> Option<&str> {
        self.me.as_ref().map(|u| u.id.as_str())
    }

    pub fn voice_channels(&self) -> impl Iterator<Item = &Channel> {
        self.channels
            .iter()
            .filter(|c| c.kind == ChannelType::Voice)
    }

    pub fn text_channels(&self) -> impl Iterator<Item = &Channel> {
        self.channels.iter().filter(|c| c.kind == ChannelType::Text)
    }

    pub fn users_in(&self, channel_id: &str) -> impl Iterator<Item = &User> {
        self.users
            .iter()
            .filter(move |u| u.current_voice_channel.as_deref() == Some(channel_id))
    }

    /// Pessoas na call atual
    pub fn users_in_call(&self) -> Vec<&User> {
        match &self.voice_channel {
            Some(c) => self.users_in(&c.id).collect(),
            None => vec![],
        }
    }

    fn in_voice_channel(&self, channel_id: &str) -> bool {
        self.voice_channel
            .as_ref()
            .is_some_and(|c| c.id == channel_id)
    }

    fn upsert_user(&mut self, user: User) {
        match self.users.iter_mut().find(|u| u.id == user.id) {
            Some(existing) => *existing = user,
            None => self.users.push(user),
        }
    }

    /// Resposta do `join-server`. Devolve o canal de texto que deve ser carregado.
    pub fn on_joined_server(&mut self, ack: JoinServerAck) -> Channel {
        // Numa reconexão, o mute/deafen local continua valendo
        let mut me = ack.me;
        if let Some(prev) = &self.me {
            me.is_muted = prev.is_muted;
            me.is_deafened = prev.is_deafened;
        }
        self.me = Some(me);
        self.channels = ack.channels;
        self.users = ack.users;
        let text = self
            .text_channels()
            .next()
            .cloned()
            .unwrap_or_else(|| Channel {
                id: DEFAULT_TEXT_CHANNEL.into(),
                name: DEFAULT_TEXT_CHANNEL.into(),
                kind: ChannelType::Text,
            });
        self.text_channel = Some(text.clone());
        self.messages.clear();
        text
    }

    /// Histórico carregado com `get-messages` (ignora se a pessoa já trocou de canal)
    pub fn on_messages(&mut self, channel_id: &str, messages: Vec<ChatMessage>) {
        if self
            .text_channel
            .as_ref()
            .is_some_and(|c| c.id == channel_id)
        {
            self.messages = messages;
        }
    }

    /// Entrou na call: presença confirmada pelo servidor
    pub fn on_joined_voice(&mut self, channel: Channel, users_in_room: Vec<User>) {
        if let Some(me) = &mut self.me {
            me.current_voice_channel = Some(channel.id.clone());
            me.is_screen_sharing = false;
            me.is_camera_on = false;
        }
        for user in users_in_room {
            self.upsert_user(user);
        }
        self.voice_channel = Some(channel);
    }

    /// Atualiza minha câmera/transmissão (em `me` e na lista de usuários)
    pub fn set_my_video(&mut self, camera: Option<bool>, screen: Option<(bool, Option<String>)>) {
        let Some(id) = self.my_id().map(str::to_string) else {
            return;
        };
        if screen.as_ref().is_some_and(|(on, _)| !on) {
            self.stream_viewers.clear();
        }
        let me = self.me.iter_mut();
        let listed = self.users.iter_mut().filter(|u| u.id == id);
        for u in me.chain(listed) {
            if let Some(on) = camera {
                u.is_camera_on = on;
            }
            if let Some((on, preset)) = &screen {
                u.is_screen_sharing = *on;
                if preset.is_some() {
                    u.screen_preset = preset.clone();
                }
            }
        }
    }

    /// Limpa a call no cliente (sem depender do servidor responder)
    pub fn leave_voice_locally(&mut self) {
        self.voice_channel = None;
        self.watching.clear();
        self.stream_viewers.clear();
        if let Some(me) = &mut self.me {
            me.current_voice_channel = None;
            me.is_screen_sharing = false;
            me.is_camera_on = false;
        }
        self.speaking.clear();
        self.media = None;
        self.view = View::Chat;
    }

    /// Alterna o microfone. Devolve o novo valor de `is_muted`.
    pub fn toggle_mute(&mut self) -> Option<(bool, Effect)> {
        let me = self.me.as_mut()?;
        me.is_muted = !me.is_muted;
        let muted = me.is_muted;
        if muted {
            let id = me.id.clone();
            self.speaking.remove(&id);
        }
        let sound = if muted { Sound::Mute } else { Sound::Unmute };
        Some((muted, Effect::Play(sound)))
    }

    /// Alterna o fone; ensurdecer também muta. Devolve `(muted, deafened)`.
    pub fn toggle_deafen(&mut self) -> Option<((bool, bool), Effect)> {
        let me = self.me.as_mut()?;
        me.is_deafened = !me.is_deafened;
        if me.is_deafened {
            me.is_muted = true;
        }
        let sound = if me.is_deafened {
            Sound::Deafen
        } else {
            Sound::Undeafen
        };
        Some(((me.is_muted, me.is_deafened), Effect::Play(sound)))
    }

    /// Aplica um evento do servidor
    pub fn apply(&mut self, name: &str, data: Value) -> Vec<Effect> {
        let my_id = self.my_id().map(str::to_string);
        let is_me = |id: &str| my_id.as_deref() == Some(id);
        let mut effects = Vec::new();

        match name {
            events::USER_JOINED_SERVER => {
                if let Some(user) = parse::<User>(data) {
                    self.users.retain(|u| u.id != user.id);
                    self.users.push(user);
                }
            }
            events::USER_UPDATED => {
                if let Some(user) = parse::<User>(data) {
                    if let Some(u) = self.users.iter_mut().find(|u| u.id == user.id) {
                        *u = user.clone();
                    }
                    if is_me(&user.id) {
                        // A câmera local é a fonte da verdade
                        // (o servidor pode mandar um estado antigo)
                        let prev = self.me.take();
                        let mut me = user;
                        if let Some(prev) = prev {
                            me.is_camera_on = prev.is_camera_on;
                        }
                        self.me = Some(me);
                    }
                }
            }
            events::USER_LEFT_SERVER => {
                if let Some(id) = parse::<String>(data) {
                    self.users.retain(|u| u.id != id);
                    self.speaking.remove(&id);
                    self.watching.remove(&id);
                    self.stream_viewers.remove(&id);
                }
            }
            events::CHANNEL_CREATED => {
                if let Some(channel) = parse::<Channel>(data)
                    && !self.channels.iter().any(|c| c.id == channel.id)
                {
                    self.channels.push(channel);
                }
            }
            events::CHANNEL_DELETED => {
                if let Some(ChannelDeleted { channel_id }) = parse(data) {
                    self.channels.retain(|c| c.id != channel_id);
                    if self.in_voice_channel(&channel_id) {
                        self.leave_voice_locally();
                        effects.push(Effect::LeaveVoiceLocally);
                    }
                    if self
                        .text_channel
                        .as_ref()
                        .is_some_and(|c| c.id == channel_id)
                    {
                        self.messages.clear();
                        let next = self.text_channels().next().cloned();
                        self.text_channel = next;
                        if let Some(next) = &self.text_channel {
                            effects.push(Effect::OpenTextChannel(next.clone()));
                        }
                    }
                }
            }
            events::USER_JOINED_VOICE_CHANNEL => {
                if let Some(UserJoinedVoiceChannel { user, channel_id }) = parse(data) {
                    // Avisa quem já está na call (quem entrou ouve o próprio som ao entrar)
                    if self.in_voice_channel(&channel_id) && !is_me(&user.id) {
                        effects.push(Effect::Play(Sound::JoinCall));
                    }
                    self.users.retain(|u| u.id != user.id);
                    self.users.push(user);
                }
            }
            events::USER_LEFT_VOICE_CHANNEL => {
                // O estado chega pelo user-updated; aqui só o som para quem ficou
                if let Some(UserLeftVoiceChannel {
                    user_id,
                    channel_id,
                }) = parse(data)
                {
                    self.watching.remove(&user_id);
                    self.stream_viewers.remove(&user_id);
                    if self.in_voice_channel(&channel_id) && !is_me(&user_id) {
                        effects.push(Effect::Play(Sound::LeaveCall));
                    }
                }
            }
            events::USER_STATE_CHANGED => {
                if let Some(s) = parse::<UserStateChanged>(data)
                    && let Some(u) = self.users.iter_mut().find(|u| u.id == s.user_id)
                {
                    u.is_muted = s.is_muted;
                    u.is_deafened = s.is_deafened;
                    u.is_screen_sharing = s.is_screen_sharing;
                    u.is_camera_on = s.is_camera_on;
                }
            }
            events::SCREEN_SHARE_STARTED => {
                if let Some(s) = parse::<ScreenShareStarted>(data) {
                    if let Some(u) = self.users.iter_mut().find(|u| u.id == s.user_id) {
                        u.is_screen_sharing = true;
                        u.screen_preset = s.preset;
                    }
                    if self.voice_channel.is_some() && !is_me(&s.user_id) {
                        effects.push(Effect::Play(Sound::StreamStarted));
                    }
                }
            }
            events::SCREEN_SHARE_STOPPED => {
                if let Some(s) = parse::<ScreenShareStopped>(data) {
                    self.watching.remove(&s.user_id);
                    if let Some(u) = self.users.iter_mut().find(|u| u.id == s.user_id) {
                        u.is_screen_sharing = false;
                    }
                }
            }
            events::STREAM_VIEWER_CHANGED => {
                // Alguém entrou/saiu da minha transmissão
                if let Some(v) = parse::<StreamViewerChanged>(data)
                    && self.me.as_ref().is_some_and(|m| m.is_screen_sharing)
                {
                    if v.watching {
                        self.stream_viewers.insert(v.viewer_id);
                    } else {
                        self.stream_viewers.remove(&v.viewer_id);
                    }
                    let sound = if v.watching {
                        Sound::JoinStream
                    } else {
                        Sound::LeaveStream
                    };
                    effects.push(Effect::Play(sound));
                }
            }
            events::NEW_MESSAGE => {
                if let Some(msg) = parse::<ChatMessage>(data)
                    && self
                        .text_channel
                        .as_ref()
                        .is_some_and(|c| c.id == msg.channel_id)
                {
                    self.messages.push(msg);
                }
            }
            events::UPDATE_AVAILABLE => {
                if let Some(u) = parse::<UpdateAvailable>(data) {
                    self.offer_update(&u.version, u.release_notes);
                }
            }
            _ => tracing::debug!("evento ignorado: {name}"),
        }
        effects
    }

    /// Mostra o aviso de versão nova (só se for mais nova que esta)
    pub fn offer_update(&mut self, version: &str, notes: Option<String>) {
        if is_newer_version(version, APP_VERSION) {
            self.update = Some(UpdateInfo {
                version: version.to_string(),
                notes: notes
                    .filter(|n| !n.trim().is_empty())
                    .unwrap_or_else(|| "Nova versão com correções e melhorias.".into()),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn user(id: &str, voice: Option<&str>) -> User {
        User {
            id: id.into(),
            user_id: format!("dev-{id}"),
            nickname: id.to_uppercase(),
            current_voice_channel: voice.map(String::from),
            current_text_channel: None,
            is_muted: false,
            is_deafened: false,
            is_screen_sharing: false,
            is_camera_on: false,
            avatar_color: "#5865F2".into(),
            avatar_url: None,
            screen_preset: None,
        }
    }

    fn channel(id: &str, kind: ChannelType) -> Channel {
        Channel {
            id: id.into(),
            name: id.into(),
            kind,
        }
    }

    fn joined_model() -> Model {
        let mut m = Model::default();
        m.on_joined_server(JoinServerAck {
            me: user("a", None),
            channels: vec![
                channel("geral", ChannelType::Voice),
                channel("chat-geral", ChannelType::Text),
                channel("memes", ChannelType::Text),
            ],
            users: vec![user("a", None), user("b", None)],
        });
        m
    }

    #[test]
    fn compara_versoes() {
        assert!(is_newer_version("2.0.1", "2.0.0"));
        assert!(is_newer_version("2.1", "2.0.9"));
        assert!(!is_newer_version("1.5.8", "2.0.0"));
        assert!(!is_newer_version("2.0.0", "2.0.0"));
        assert!(!is_newer_version("lixo", "2.0.0"));
    }

    #[test]
    fn excluir_canal_de_texto_aberto_abre_o_proximo() {
        let mut m = joined_model();
        m.text_channel = Some(channel("memes", ChannelType::Text));
        m.view = View::Call;
        let effects = m.apply(events::CHANNEL_DELETED, json!({ "channelId": "memes" }));
        assert_eq!(
            effects,
            vec![Effect::OpenTextChannel(channel(
                "chat-geral",
                ChannelType::Text
            ))]
        );
        assert_eq!(m.text_channel.unwrap().id, "chat-geral");
        assert_eq!(m.view, View::Call, "quem está vendo a call continua nela");
    }

    #[test]
    fn join_server_escolhe_primeiro_canal_de_texto() {
        let m = joined_model();
        assert_eq!(m.text_channel.unwrap().id, "chat-geral");
        assert_eq!(m.users.len(), 2);
    }

    #[test]
    fn reconexao_mantem_mute_e_deafen() {
        let mut m = joined_model();
        m.toggle_deafen();
        m.on_joined_server(JoinServerAck {
            me: user("a2", None),
            channels: vec![],
            users: vec![],
        });
        let me = m.me.unwrap();
        assert!(me.is_muted && me.is_deafened);
        assert_eq!(m.text_channel.unwrap().id, "chat-geral");
    }

    #[test]
    fn mensagens_so_do_canal_aberto() {
        let mut m = joined_model();
        let msg = |channel: &str| {
            json!({ "id": "1", "channelId": channel, "text": "oi", "image": null, "timestamp": "10:00",
                    "sender": { "id": "b", "nickname": "B", "avatarColor": "#fff", "avatarUrl": null } })
        };
        m.apply(events::NEW_MESSAGE, msg("chat-geral"));
        m.apply(events::NEW_MESSAGE, msg("memes"));
        assert_eq!(m.messages.len(), 1);
        // Resposta atrasada de outro canal é ignorada
        m.on_messages("memes", vec![]);
        assert_eq!(m.messages.len(), 1);
    }

    #[test]
    fn sons_de_entrada_e_saida_so_para_quem_esta_na_call() {
        let mut m = joined_model();
        let joined = json!({ "user": user("b", Some("geral")), "channelId": "geral" });
        assert!(
            m.apply(events::USER_JOINED_VOICE_CHANNEL, joined.clone())
                .is_empty()
        );

        m.on_joined_voice(
            channel("geral", ChannelType::Voice),
            vec![user("a", Some("geral"))],
        );
        assert_eq!(
            m.apply(events::USER_JOINED_VOICE_CHANNEL, joined),
            vec![Effect::Play(Sound::JoinCall)]
        );
        assert_eq!(m.users_in_call().len(), 2);
        assert_eq!(
            m.apply(
                events::USER_LEFT_VOICE_CHANNEL,
                json!({ "userId": "b", "channelId": "geral" })
            ),
            vec![Effect::Play(Sound::LeaveCall)]
        );
        // O próprio usuário não ouve o som de si mesmo
        assert!(
            m.apply(
                events::USER_LEFT_VOICE_CHANNEL,
                json!({ "userId": "a", "channelId": "geral" })
            )
            .is_empty()
        );
    }

    #[test]
    fn canal_excluido_encerra_a_call() {
        let mut m = joined_model();
        m.channels.push(channel("sala", ChannelType::Voice));
        m.on_joined_voice(channel("sala", ChannelType::Voice), vec![]);
        m.view = View::Call;
        let effects = m.apply(events::CHANNEL_DELETED, json!({ "channelId": "sala" }));
        assert_eq!(effects, vec![Effect::LeaveVoiceLocally]);
        assert!(m.voice_channel.is_none());
        assert_eq!(m.view, View::Chat);
        assert!(!m.channels.iter().any(|c| c.id == "sala"));
    }

    #[test]
    fn deafen_muta_e_desmutar_nao_ensurdece() {
        let mut m = joined_model();
        let ((muted, deafened), _) = m.toggle_deafen().unwrap();
        assert!(muted && deafened);
        let ((muted, deafened), _) = m.toggle_deafen().unwrap();
        assert!(muted && !deafened, "continua mutado depois de ativar o som");
        let (muted, effect) = m.toggle_mute().unwrap();
        assert!(!muted);
        assert_eq!(effect, Effect::Play(Sound::Unmute));
    }

    #[test]
    fn user_updated_do_proprio_mantem_camera_local() {
        let mut m = joined_model();
        m.me.as_mut().unwrap().is_camera_on = true;
        let mut updated = user("a", Some("geral"));
        updated.nickname = "Novo".into();
        m.apply(
            events::USER_UPDATED,
            serde_json::to_value(&updated).unwrap(),
        );
        let me = m.me.as_ref().unwrap();
        assert_eq!(me.nickname, "Novo");
        assert!(me.is_camera_on);
    }

    #[test]
    fn aviso_de_transmissao_so_se_estiver_transmitindo() {
        let mut m = joined_model();
        let ev = json!({ "viewerId": "b", "watching": true });
        assert!(
            m.apply(events::STREAM_VIEWER_CHANGED, ev.clone())
                .is_empty()
        );
        m.me.as_mut().unwrap().is_screen_sharing = true;
        assert_eq!(
            m.apply(events::STREAM_VIEWER_CHANGED, ev),
            vec![Effect::Play(Sound::JoinStream)]
        );
        assert!(m.stream_viewers.contains("b"));
        m.apply(
            events::STREAM_VIEWER_CHANGED,
            json!({ "viewerId": "b", "watching": false }),
        );
        assert!(m.stream_viewers.is_empty());
        m.apply(
            events::STREAM_VIEWER_CHANGED,
            json!({ "viewerId": "b", "watching": true }),
        );
        // Parar a transmissão zera o contador
        m.set_my_video(None, Some((false, None)));
        assert!(m.stream_viewers.is_empty());
        assert!(!m.users.iter().any(|u| u.is_screen_sharing));
    }

    #[test]
    fn deixa_de_assistir_quando_a_transmissao_acaba() {
        let mut m = joined_model();
        m.watching.insert("b".into());
        m.apply(events::SCREEN_SHARE_STOPPED, json!({ "userId": "b" }));
        assert!(m.watching.is_empty());
        m.watching.insert("b".into());
        m.apply(events::USER_LEFT_SERVER, json!("b"));
        assert!(m.watching.is_empty());
    }

    #[test]
    fn minha_camera_vale_em_me_e_na_lista() {
        let mut m = joined_model();
        let id = m.my_id().unwrap().to_string();
        m.set_my_video(Some(true), Some((true, Some("1080p60".into()))));
        let listed = m.users.iter().find(|u| u.id == id).unwrap();
        assert!(listed.is_camera_on && listed.is_screen_sharing);
        assert_eq!(listed.screen_preset.as_deref(), Some("1080p60"));
        assert!(m.me.as_ref().unwrap().is_camera_on);
    }

    #[test]
    fn update_so_se_for_mais_nova() {
        let mut m = Model::default();
        m.apply(
            events::UPDATE_AVAILABLE,
            json!({ "version": "1.5.8", "releaseNotes": "x" }),
        );
        assert!(m.update.is_none());
        m.apply(events::UPDATE_AVAILABLE, json!({ "version": "99.0.0" }));
        assert_eq!(m.update.unwrap().version, "99.0.0");
    }
}
