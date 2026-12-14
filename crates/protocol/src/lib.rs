//! Protocolo socket.io do Concord, compartilhado entre o servidor e o app.
//!
//! Os nomes dos campos seguem o JSON que o app Electron 1.5.x já usa (camelCase),
//! para que servidor e cliente Rust continuem compatíveis com as versões antigas.
//! Payloads recebidos são tolerantes: campos ausentes viram `None`/padrão, como
//! acontecia com o `undefined` do JavaScript.

use serde::{Deserialize, Serialize};

/// Nomes dos eventos trocados pelo socket.io.
pub mod events {
    // Cliente -> servidor
    pub const JOIN_SERVER: &str = "join-server";
    pub const UPDATE_USER_AVATAR: &str = "update-user-avatar";
    pub const CREATE_CHANNEL: &str = "create-channel";
    pub const DELETE_CHANNEL: &str = "delete-channel";
    pub const JOIN_VOICE_CHANNEL: &str = "join-voice-channel";
    pub const LEAVE_VOICE_CHANNEL: &str = "leave-voice-channel";
    pub const GET_LIVEKIT_TOKEN: &str = "get-livekit-token";
    pub const UPDATE_USER_STATE: &str = "update-user-state";
    pub const START_SCREEN_SHARE: &str = "start-screen-share";
    pub const STOP_SCREEN_SHARE: &str = "stop-screen-share";
    pub const STREAM_WATCH: &str = "stream-watch";
    pub const SEND_MESSAGE: &str = "send-message";
    pub const GET_MESSAGES: &str = "get-messages";

    // Servidor -> cliente
    pub const USER_JOINED_SERVER: &str = "user-joined-server";
    pub const USER_UPDATED: &str = "user-updated";
    pub const USER_LEFT_SERVER: &str = "user-left-server";
    pub const CHANNEL_CREATED: &str = "channel-created";
    pub const CHANNEL_DELETED: &str = "channel-deleted";
    pub const USER_JOINED_VOICE_CHANNEL: &str = "user-joined-voice-channel";
    pub const USER_LEFT_VOICE_CHANNEL: &str = "user-left-voice-channel";
    pub const USER_STATE_CHANGED: &str = "user-state-changed";
    pub const SCREEN_SHARE_STARTED: &str = "screen-share-started";
    pub const SCREEN_SHARE_STOPPED: &str = "screen-share-stopped";
    pub const STREAM_VIEWER_CHANGED: &str = "stream-viewer-changed";
    pub const NEW_MESSAGE: &str = "new-message";
    pub const UPDATE_AVAILABLE: &str = "update-available";
}

/// Canal padrão de voz que não pode ser excluído.
pub const DEFAULT_VOICE_CHANNEL: &str = "geral";
/// Canal padrão de texto que não pode ser excluído.
pub const DEFAULT_TEXT_CHANNEL: &str = "chat-geral";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChannelType {
    Voice,
    Text,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Channel {
    pub id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub kind: ChannelType,
}

/// Usuário conectado. `id` é o id do socket (também a identidade no LiveKit).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct User {
    pub id: String,
    /// Id persistente do aparelho (gerado e salvo pelo app)
    #[serde(default)]
    pub user_id: String,
    pub nickname: String,
    #[serde(default)]
    pub current_voice_channel: Option<String>,
    #[serde(default)]
    pub current_text_channel: Option<String>,
    #[serde(default)]
    pub is_muted: bool,
    #[serde(default)]
    pub is_deafened: bool,
    #[serde(default)]
    pub is_screen_sharing: bool,
    #[serde(default)]
    pub is_camera_on: bool,
    pub avatar_color: String,
    #[serde(default)]
    pub avatar_url: Option<String>,
    /// Preset da transmissão (ex.: "720p60"), só aparece depois da primeira transmissão
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen_preset: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageSender {
    pub id: String,
    pub nickname: String,
    pub avatar_color: String,
    #[serde(default)]
    pub avatar_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatMessage {
    pub id: String,
    pub channel_id: String,
    pub sender: MessageSender,
    pub text: String,
    /// Imagem em data URL (base64)
    #[serde(default)]
    pub image: Option<String>,
    /// Hora local do servidor, "HH:MM"
    pub timestamp: String,
}

// ==================== Cliente -> servidor ====================

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct JoinServer {
    pub nickname: Option<String>,
    pub user_id: Option<String>,
    pub avatar_url: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UpdateUserAvatar {
    pub avatar_url: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CreateChannel {
    pub name: Option<String>,
    /// "text" ou "voice" (qualquer outro valor vira voz, como no servidor antigo)
    #[serde(rename = "type")]
    pub kind: Option<String>,
}

/// Payload com só o id do canal: `delete-channel`, `join-voice-channel`,
/// `get-livekit-token`, `stop-screen-share` e `get-messages`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ChannelRef {
    pub channel_id: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UpdateUserState {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_muted: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_deafened: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_screen_sharing: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_camera_on: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StartScreenShare {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fps: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StreamWatch {
    pub sharer_id: Option<String>,
    pub watching: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SendMessage {
    pub channel_id: Option<String>,
    pub text: Option<String>,
    pub image: Option<String>,
    pub sender_name: Option<String>,
    pub avatar_url: Option<String>,
}

// ==================== Respostas (acks) ====================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JoinServerAck {
    #[serde(rename = "self")]
    pub me: User,
    pub channels: Vec<Channel>,
    pub users: Vec<User>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelAck {
    pub success: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<Channel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JoinVoiceAck {
    pub success: bool,
    pub users_in_room: Vec<User>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LivekitTokenAck {
    pub success: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    /// URL do LiveKit definida no servidor; `None` (null) = o app usa o host do servidor
    #[serde(default)]
    pub livekit_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub livekit_port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SuccessAck {
    pub success: bool,
}

// ==================== Servidor -> cliente ====================

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelDeleted {
    pub channel_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserJoinedVoiceChannel {
    pub user: User,
    pub channel_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserLeftVoiceChannel {
    pub user_id: String,
    pub channel_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserStateChanged {
    pub user_id: String,
    pub is_muted: bool,
    pub is_deafened: bool,
    pub is_screen_sharing: bool,
    pub is_camera_on: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenShareStarted {
    pub user_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fps: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenShareStopped {
    pub user_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamViewerChanged {
    pub viewer_id: String,
    pub watching: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateAvailable {
    pub version: String,
    #[serde(default)]
    pub release_notes: Option<String>,
}

/// Conteúdo de `server/public/version.json` (servido em `/download/version.json`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionInfo {
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub release_notes: Option<String>,
    /// Campos extras (asarUrl, zipUrl, binários...) são preservados
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn user_serializa_igual_ao_servidor_node() {
        let user = User {
            id: "abc".into(),
            user_id: "user_1".into(),
            nickname: "Ana".into(),
            current_voice_channel: None,
            current_text_channel: Some("chat-geral".into()),
            is_muted: false,
            is_deafened: false,
            is_screen_sharing: false,
            is_camera_on: false,
            avatar_color: "#5865F2".into(),
            avatar_url: None,
            screen_preset: None,
        };
        assert_eq!(
            serde_json::to_value(&user).unwrap(),
            json!({
                "id": "abc",
                "userId": "user_1",
                "nickname": "Ana",
                "currentVoiceChannel": null,
                "currentTextChannel": "chat-geral",
                "isMuted": false,
                "isDeafened": false,
                "isScreenSharing": false,
                "isCameraOn": false,
                "avatarColor": "#5865F2",
                "avatarUrl": null
            })
        );
    }

    #[test]
    fn payloads_aceitam_campos_ausentes() {
        let p: SendMessage = serde_json::from_value(json!({ "text": "oi" })).unwrap();
        assert_eq!(p.text.as_deref(), Some("oi"));
        assert!(p.channel_id.is_none());
        let s: UpdateUserState = serde_json::from_value(json!({ "isMuted": true })).unwrap();
        assert_eq!(s.is_muted, Some(true));
        assert!(s.is_deafened.is_none());
    }

    #[test]
    fn token_ack_envia_livekit_url_null() {
        let ack = LivekitTokenAck {
            success: true,
            token: Some("t".into()),
            livekit_url: None,
            livekit_port: Some(7880),
            error: None,
        };
        assert_eq!(
            serde_json::to_value(&ack).unwrap(),
            json!({ "success": true, "token": "t", "livekitUrl": null, "livekitPort": 7880 })
        );
    }
}
