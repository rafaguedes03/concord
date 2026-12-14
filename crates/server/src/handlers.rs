//! Eventos socket.io: extraem o payload, aplicam no [`State`](crate::state::State) e
//! entregam os envios resultantes.
//!
//! O socketioxide cria uma task por mensagem. Para manter a ordem dos eventos de um
//! mesmo socket (como no Node, que é single-thread), o servidor roda num runtime
//! `current_thread` e nenhum handler faz `.await`: cada um roda inteiro, na ordem em
//! que as mensagens chegaram.

use std::sync::Arc;

use concord_protocol::{events, *};
use serde::de::DeserializeOwned;
use socketioxide::{
    SocketIo,
    extract::{AckSender, Data, SocketRef, State},
    socket::Sid,
};

use crate::{
    App, livekit,
    state::{Emit, Target},
};

pub async fn on_connect(socket: SocketRef) {
    tracing::debug!("[+] Nova conexão: {}", socket.id);

    on(
        &socket,
        events::JOIN_SERVER,
        |app, s, p: JoinServer, ack| {
            let sid = s.id.to_string();
            let (reply, out) = app.lock().join_server(&sid, p);
            let _ = ack.send(&reply);
            app.deliver(out);
            // Avisa na hora se houver versão nova publicada
            if let Some(info) = app.read_version_info()
                && let Some(version) = info.version
            {
                let update = UpdateAvailable {
                    version,
                    release_notes: info.release_notes,
                };
                let _ = s.emit(events::UPDATE_AVAILABLE, &update);
            }
        },
    );

    on(
        &socket,
        events::UPDATE_USER_AVATAR,
        |app, s, p: UpdateUserAvatar, _| {
            let out = app.lock().update_user_avatar(&s.id.to_string(), p);
            app.deliver(out);
        },
    );

    on(
        &socket,
        events::CREATE_CHANNEL,
        |app, s, p: CreateChannel, ack| {
            let (reply, out) = app.lock().create_channel(&s.id.to_string(), p);
            app.deliver(out);
            let _ = ack.send(&reply);
        },
    );

    on(
        &socket,
        events::DELETE_CHANNEL,
        |app, _, p: ChannelRef, ack| {
            let (reply, out) = app.lock().delete_channel(p);
            app.deliver(out);
            let _ = ack.send(&reply);
        },
    );

    on(
        &socket,
        events::JOIN_VOICE_CHANNEL,
        |app, s, p: ChannelRef, ack| {
            let result = app.lock().join_voice_channel(&s.id.to_string(), p);
            if let Some((reply, out)) = result {
                // A ordem é a do Node: avisa a sala, responde, e então avisa todo o servidor
                let (room, rest): (Vec<_>, Vec<_>) = out
                    .into_iter()
                    .partition(|e| e.event != events::USER_UPDATED);
                app.deliver(room);
                let _ = ack.send(&reply);
                app.deliver(rest);
            }
        },
    );

    on(
        &socket,
        events::GET_LIVEKIT_TOKEN,
        |app, s, p: ChannelRef, ack| {
            let identity = s.id.to_string();
            let nickname = app
                .lock()
                .user(&identity)
                .map(|u| u.nickname.clone())
                .unwrap_or_else(|| "Anonimo".into());
            let room = p
                .channel_id
                .filter(|c| !c.is_empty())
                .unwrap_or_else(|| DEFAULT_VOICE_CHANNEL.into());
            let lk = &app.config.livekit;
            let reply = match livekit::create_token(lk, &identity, &nickname, &room) {
                Ok(token) => {
                    tracing::info!(
                        "[LiveKit] Token gerado para {nickname} ({identity}) na sala {room}"
                    );
                    LivekitTokenAck {
                        success: true,
                        token: Some(token),
                        livekit_url: lk.url.clone(),
                        livekit_port: Some(lk.port),
                        error: None,
                    }
                }
                Err(err) => {
                    tracing::error!("[LiveKit] Erro ao gerar token: {err}");
                    LivekitTokenAck {
                        success: false,
                        error: Some(err.to_string()),
                        ..Default::default()
                    }
                }
            };
            let _ = ack.send(&reply);
        },
    );

    // Sem payload: o app manda só o callback
    socket.on(
        events::LEAVE_VOICE_CHANNEL,
        async |s: SocketRef, ack: AckSender, State(app): State<Arc<App>>| {
            let out = app.lock().leave_voice_channel(&s.id.to_string());
            app.deliver(out);
            let _ = ack.send(&SuccessAck { success: true });
        },
    );

    on(
        &socket,
        events::UPDATE_USER_STATE,
        |app, s, p: UpdateUserState, _| {
            let out = app.lock().update_user_state(&s.id.to_string(), p);
            app.deliver(out);
        },
    );

    on(
        &socket,
        events::START_SCREEN_SHARE,
        |app, s, p: StartScreenShare, _| {
            let out = app.lock().start_screen_share(&s.id.to_string(), p);
            app.deliver(out);
        },
    );

    on(
        &socket,
        events::STOP_SCREEN_SHARE,
        |app, s, p: ChannelRef, _| {
            let out = app.lock().stop_screen_share(&s.id.to_string(), p);
            app.deliver(out);
        },
    );

    on(
        &socket,
        events::STREAM_WATCH,
        |app, s, p: StreamWatch, _| {
            let out = app.lock().stream_watch(&s.id.to_string(), p);
            app.deliver(out);
        },
    );

    on(
        &socket,
        events::SEND_MESSAGE,
        |app, s, p: SendMessage, _| {
            let out = app.lock().send_message(&s.id.to_string(), p);
            app.deliver(out);
        },
    );

    on(
        &socket,
        events::GET_MESSAGES,
        |app, _, p: ChannelRef, ack| {
            let msgs = app.lock().get_messages(p);
            let _ = ack.send(&msgs);
        },
    );

    socket.on_disconnect(async |s: SocketRef, State(app): State<Arc<App>>| {
        let out = app.lock().disconnect(&s.id.to_string());
        app.deliver(out);
    });
}

/// Registra um handler síncrono com payload `T`
fn on<T, F>(socket: &SocketRef, event: &'static str, handler: F)
where
    T: DeserializeOwned + Send + Sync + 'static,
    F: Fn(&App, &SocketRef, T, AckSender) + Clone + Send + Sync + 'static,
{
    socket.on(
        event,
        async move |s: SocketRef, Data(p): Data<T>, ack: AckSender, State(app): State<Arc<App>>| {
            handler(&app, &s, p, ack)
        },
    );
}

impl App {
    /// Entrega os envios sem `.await` (todo socket.emit é síncrono)
    pub fn deliver(&self, emits: Vec<Emit>) {
        let io = self.io.get().expect("SocketIo inicializado");
        for emit in emits {
            deliver_one(io, &emit);
        }
    }
}

fn deliver_one(io: &SocketIo, emit: &Emit) {
    let send = |s: &SocketRef| {
        if let Err(err) = s.emit(emit.event, &emit.data) {
            tracing::debug!("falha ao enviar {} para {}: {err}", emit.event, s.id);
        }
    };
    match &emit.target {
        Target::All => io.sockets().iter().for_each(send),
        Target::AllExcept(sid) => io
            .sockets()
            .iter()
            .filter(|s| s.id.to_string() != *sid)
            .for_each(send),
        Target::Sids(sids) => {
            for sid in sids {
                if let Some(s) = sid.parse::<Sid>().ok().and_then(|sid| io.get_socket(sid)) {
                    send(&s);
                }
            }
        }
    }
}
