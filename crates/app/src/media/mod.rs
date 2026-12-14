//! Mídia da call: LiveKit (voz), áudio local, processamento da voz e efeitos.

pub mod audio;
mod denoise;
pub mod session;
pub mod sounds;
pub mod system_audio;
pub mod video;
mod voice;

use std::collections::{HashMap, HashSet};

use crate::config::{NoiseMode, Settings};

/// Configuração do processamento do microfone
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NoiseSettings {
    pub mode: NoiseMode,
    pub gate_enabled: bool,
    /// Sensibilidade do gate, 1 a 60 (%)
    pub threshold: u8,
}

impl NoiseSettings {
    pub fn from_settings(s: &Settings) -> Self {
        Self {
            mode: s.noise_mode,
            gate_enabled: s.noise_gate_enabled,
            threshold: s.noise_threshold,
        }
    }

    pub fn is_auto(&self) -> bool {
        self.mode == NoiseMode::Auto
    }
}

/// Curva de ganho estilo Discord: 100% = 1,0x, 200% = 5,0x (+14 dB)
pub fn calc_gain(volume: u16) -> f32 {
    if volume == 0 {
        return 0.0;
    }
    if volume <= 100 {
        return volume as f32 / 100.0;
    }
    let extra = (volume as f32 - 100.0) / 100.0;
    1.0 + extra.powf(1.25) * 4.0
}

/// Volumes que a pessoa escolheu para a call (valem para as faixas que chegarem depois)
#[derive(Debug, Clone, Default)]
pub struct Volumes {
    pub deafened: bool,
    /// Volume da voz por participante (0 a 200 %)
    pub user: HashMap<String, u16>,
    pub user_muted: HashSet<String>,
    /// Volume do som da transmissão por participante (0 a 200 %)
    pub stream: HashMap<String, u16>,
    pub stream_muted: HashSet<String>,
}

impl Volumes {
    pub fn gain(&self, key: &audio::TrackKey) -> f32 {
        let (id, kind) = key;
        if self.deafened {
            return 0.0;
        }
        match kind {
            audio::TrackKind::Voice if self.user_muted.contains(id) => 0.0,
            audio::TrackKind::Voice => calc_gain(self.user.get(id).copied().unwrap_or(100)),
            audio::TrackKind::Stream if self.stream_muted.contains(id) => 0.0,
            audio::TrackKind::Stream => calc_gain(self.stream.get(id).copied().unwrap_or(100)),
        }
    }
}

/// O LiveKit roda no mesmo host do servidor Concord, na porta informada por ele
pub fn livekit_url(server: &str, port: Option<u16>) -> String {
    let raw = server.trim();
    let with_scheme = if raw.starts_with("http://") || raw.starts_with("https://") {
        raw.to_string()
    } else {
        format!("http://{raw}")
    };
    let (scheme, host) = match url::Url::parse(&with_scheme) {
        Ok(u) => (
            if u.scheme() == "https" { "wss" } else { "ws" },
            u.host_str().unwrap_or("localhost").to_string(),
        ),
        Err(_) => ("ws", "localhost".to_string()),
    };
    format!("{scheme}://{host}:{}", port.unwrap_or(7880))
}

/// O que a sessão de mídia avisa para o app
#[derive(Debug)]
pub enum MediaEvent {
    Reconnecting,
    Reconnected,
    /// O SDK desistiu de reconectar (ou a sala foi fechada pelo servidor)
    Disconnected(String),
    /// Quem está falando agora (ids de socket, inclui a própria pessoa)
    Speakers(Vec<String>),
    /// O microfone não abriu: a pessoa ainda ouve a call
    MicFailed(String),
    /// A câmera parou sozinha (desconectada ou tomada por outro app)
    CameraEnded(String),
    /// A captura da tela acabou sozinha (ex.: a janela fechou)
    ScreenEnded(String),
}

#[cfg(test)]
mod tests {
    use super::*;
    use audio::TrackKind;

    #[test]
    fn curva_de_ganho() {
        assert_eq!(calc_gain(0), 0.0);
        assert_eq!(calc_gain(50), 0.5);
        assert_eq!(calc_gain(100), 1.0);
        assert!((calc_gain(200) - 5.0).abs() < 1e-6);
        assert!((calc_gain(150) - (1.0 + 0.5f32.powf(1.25) * 4.0)).abs() < 1e-6);
    }

    #[test]
    fn volumes_por_pessoa_mute_local_e_deafen() {
        let mut v = Volumes::default();
        let ana = ("ana".to_string(), TrackKind::Voice);
        let ana_stream = ("ana".to_string(), TrackKind::Stream);
        assert_eq!(v.gain(&ana), 1.0);
        v.user.insert("ana".into(), 200);
        assert!((v.gain(&ana) - 5.0).abs() < 1e-6);
        assert_eq!(
            v.gain(&ana_stream),
            1.0,
            "volume da voz não mexe na transmissão"
        );
        v.stream_muted.insert("ana".into());
        assert_eq!(v.gain(&ana_stream), 0.0);
        v.user_muted.insert("ana".into());
        assert_eq!(v.gain(&ana), 0.0);
        v.user_muted.clear();
        v.deafened = true;
        assert_eq!(v.gain(&ana), 0.0);
    }

    #[test]
    fn url_do_livekit() {
        assert_eq!(
            livekit_url("meu.servidor:3002", Some(7880)),
            "ws://meu.servidor:7880"
        );
        assert_eq!(
            livekit_url("https://concord.exemplo.com", None),
            "wss://concord.exemplo.com:7880"
        );
        assert_eq!(
            livekit_url(" 192.168.0.5:3002 ", Some(7999)),
            "ws://192.168.0.5:7999"
        );
    }
}
