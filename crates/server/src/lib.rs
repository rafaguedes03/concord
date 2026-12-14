//! Servidor do Concord: socket.io (chat, canais, presença), página de download e o
//! LiveKit SFU para voz e transmissão de tela.

pub mod config;
mod handlers;
pub mod livekit;
pub mod state;
mod web;

use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use concord_protocol::VersionInfo;
use socketioxide::SocketIo;

use crate::{config::Config, state::State};

/// Tamanho máximo de uma mensagem (imagens do chat; a mídia vai pelo LiveKit)
const MAX_PAYLOAD: usize = 10_000_000;

pub struct App {
    pub config: Config,
    pub state: Mutex<State>,
    /// Preenchido logo após criar a camada do socket.io
    pub io: OnceLock<SocketIo>,
}

impl App {
    pub fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("estado não envenenado")
    }

    /// `public/version.json` (atualizado ao publicar uma versão nova)
    pub fn read_version_info(&self) -> Option<VersionInfo> {
        let text = std::fs::read_to_string(self.config.version_json_path()).ok()?;
        serde_json::from_str(&text).ok()
    }
}

/// Monta o servidor HTTP + socket.io
pub fn build(config: Config) -> (axum::Router, Arc<App>) {
    let app = Arc::new(App {
        config,
        state: Mutex::new(State::new(Box::new(state::SystemEnv))),
        io: OnceLock::new(),
    });
    let (layer, io) = SocketIo::builder()
        .max_payload(MAX_PAYLOAD as u64)
        .ws_max_message_size(MAX_PAYLOAD)
        .max_buffer_size(1024)
        .with_state(app.clone())
        .build_layer();
    io.ns("/", handlers::on_connect);
    if app.io.set(io).is_err() {
        unreachable!("io definido uma vez");
    }
    (web::router(app.clone()).layer(layer), app)
}
