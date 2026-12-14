//! Preferências salvas no disco (substitui o localStorage do app Electron).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Endereço padrão do servidor (de server/.env na hora da compilação)
pub const DEFAULT_SERVER: &str = env!("CONCORD_DEFAULT_SERVER");

/// Supressão de ruído: IA (DeepFilterNet3) ou noise gate manual
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NoiseMode {
    #[default]
    Auto,
    Manual,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub nickname: String,
    pub server: String,
    /// Id persistente do aparelho, enviado no join-server
    pub user_id: String,
    /// Foto de perfil em data URL (JPEG 256x256)
    pub avatar: Option<String>,
    pub mic_device: Option<String>,
    pub speaker_device: Option<String>,
    pub camera_device: Option<String>,
    pub noise_mode: NoiseMode,
    pub noise_gate_enabled: bool,
    /// Sensibilidade do noise gate, 1 a 60 (%)
    pub noise_threshold: u8,
    /// Na call, esconde quem está sem câmera nem tela
    pub hide_no_video: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            nickname: String::new(),
            server: DEFAULT_SERVER.to_string(),
            user_id: String::new(),
            avatar: None,
            mic_device: None,
            speaker_device: None,
            camera_device: None,
            noise_mode: NoiseMode::Auto,
            noise_gate_enabled: true,
            noise_threshold: 15,
            hide_no_video: false,
        }
    }
}

impl Settings {
    fn path() -> Option<PathBuf> {
        // Testes nunca tocam nas preferências reais
        if cfg!(test) {
            let dir = std::env::temp_dir().join(format!("concord-test-{}", std::process::id()));
            return Some(dir.join("settings.json"));
        }
        if let Some(dir) = std::env::var_os("CONCORD_CONFIG_DIR") {
            return Some(PathBuf::from(dir).join("settings.json"));
        }
        directories::ProjectDirs::from("com", "concord", "Concord")
            .map(|d| d.config_dir().join("settings.json"))
    }

    /// Carrega do disco; arquivo ausente ou inválido vira o padrão.
    /// Gera o id persistente na primeira vez.
    pub fn load() -> Self {
        let mut settings: Settings = Self::path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        if settings.normalize() {
            settings.save();
        }
        settings
    }

    /// Corrige valores antigos ou faltando. Devolve `true` se mudou algo.
    fn normalize(&mut self) -> bool {
        let before = self.clone();
        if self.user_id.is_empty() {
            self.user_id = new_user_id();
        }
        if self.server.trim().is_empty() {
            self.server = DEFAULT_SERVER.to_string();
        }
        // Porta antiga do servidor (igual ao app Electron)
        self.server = self.server.replace(":3001", ":3002");
        self.noise_threshold = self.noise_threshold.clamp(1, 60);
        *self != before
    }

    pub fn save(&self) {
        let Some(path) = Self::path() else { return };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        match serde_json::to_string_pretty(self) {
            Ok(text) => {
                // Grava num temporário e renomeia: um crash no meio não corrompe as preferências
                let tmp = path.with_extension("json.tmp");
                if std::fs::write(&tmp, text).is_ok() {
                    let _ = std::fs::rename(&tmp, &path);
                }
            }
            Err(err) => tracing::warn!("Falha ao salvar preferências: {err}"),
        }
    }
}

/// `usr_` + 10 letras base36, como o app Electron gerava
fn new_user_id() -> String {
    const BASE36: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let suffix: String = (0..10)
        .map(|_| BASE36[rand::random_range(0..BASE36.len())] as char)
        .collect();
    format!("usr_{suffix}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normaliza_valores_antigos() {
        let mut s = Settings {
            server: "meu.ip:3001".into(),
            noise_threshold: 200,
            ..Default::default()
        };
        assert!(s.normalize());
        assert_eq!(s.server, "meu.ip:3002");
        assert_eq!(s.noise_threshold, 60);
        assert!(s.user_id.starts_with("usr_") && s.user_id.len() == 14);
        assert!(!s.normalize());
    }

    #[test]
    fn json_parcial_usa_padroes() {
        let s: Settings = serde_json::from_str(r#"{ "nickname": "Ana" }"#).unwrap();
        assert_eq!(s.nickname, "Ana");
        assert!(s.noise_gate_enabled);
        assert_eq!(s.noise_threshold, 15);
        assert_eq!(s.noise_mode, NoiseMode::Auto);
    }
}
