//! Configuração lida de `server/.env` e das variáveis de ambiente (as mesmas do antigo server.js).

use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Config {
    /// Pasta com `.env`, `public/`, `bin/` e o `livekit.yaml` gerado
    pub data_dir: PathBuf,
    pub port: u16,
    /// IP público ou domínio do servidor, mostrado na página inicial
    pub server_address: String,
    pub livekit: LivekitConfig,
}

#[derive(Debug, Clone)]
pub struct LivekitConfig {
    pub api_key: String,
    pub api_secret: String,
    pub port: u16,
    pub tcp_port: u16,
    pub udp_port: u16,
    /// URL que os apps usam para chegar no LiveKit; `None` = host do servidor + porta
    pub url: Option<String>,
    pub use_external_ip: bool,
    pub node_ip: Option<String>,
    pub ips_include: Vec<String>,
}

impl Config {
    /// Carrega o `.env` da pasta de dados e monta a configuração.
    ///
    /// A pasta de dados é `CONCORD_DATA_DIR`, ou `./server` se existir (rodando da raiz
    /// do projeto, como o `npm run start:server`), ou a pasta atual.
    pub fn load() -> Self {
        let data_dir = std::env::var_os("CONCORD_DATA_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                let server = Path::new("server");
                if server.is_dir() {
                    server.to_path_buf()
                } else {
                    PathBuf::from(".")
                }
            });
        // Variáveis já definidas no ambiente (ex.: docker-compose) têm prioridade sobre o .env
        let _ = dotenvy::from_path(data_dir.join(".env"));
        Self::from_env(data_dir, |key| std::env::var(key).ok())
    }

    pub fn from_env(data_dir: PathBuf, get: impl Fn(&str) -> Option<String>) -> Self {
        let get = |key: &str| get(key).filter(|v| !v.trim().is_empty());
        let port_or = |key: &str, default: u16| {
            get(key)
                .and_then(|v| v.trim().parse().ok())
                .unwrap_or(default)
        };
        let port = port_or("PORT", 3002);
        let server_address = get("SERVER_URL").unwrap_or_else(|| format!("localhost:{port}"));

        // Sem secret no .env, gera um aleatório a cada início (o LiveKit exige no mínimo 32 caracteres)
        let api_secret =
            get("LIVEKIT_API_SECRET").unwrap_or_else(|| hex::encode(rand::random::<[u8; 32]>()));

        Self {
            data_dir,
            port,
            server_address,
            livekit: LivekitConfig {
                api_key: get("LIVEKIT_API_KEY").unwrap_or_else(|| "concord".into()),
                api_secret,
                port: port_or("LIVEKIT_PORT", 7880),
                tcp_port: port_or("LIVEKIT_TCP_PORT", 7881),
                udp_port: port_or("LIVEKIT_UDP_PORT", 7882),
                url: get("LIVEKIT_URL"),
                use_external_ip: get("LIVEKIT_USE_EXTERNAL_IP").as_deref() == Some("true"),
                node_ip: get("LIVEKIT_NODE_IP"),
                ips_include: get("LIVEKIT_IPS_INCLUDE")
                    .map(|v| {
                        v.split(',')
                            .map(str::trim)
                            .filter(|c| !c.is_empty())
                            .map(String::from)
                            .collect()
                    })
                    .unwrap_or_default(),
            },
        }
    }

    pub fn public_dir(&self) -> PathBuf {
        self.data_dir.join("public")
    }

    pub fn version_json_path(&self) -> PathBuf {
        self.public_dir().join("version.json")
    }

    /// Endereço público com esquema, para o log de início
    pub fn public_url(&self) -> String {
        if self.server_address.starts_with("http://") || self.server_address.starts_with("https://")
        {
            self.server_address.clone()
        } else {
            format!("http://{}", self.server_address)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn cfg(vars: &[(&str, &str)]) -> Config {
        let map: HashMap<String, String> = vars
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        Config::from_env(PathBuf::from("x"), |k| map.get(k).cloned())
    }

    #[test]
    fn padroes_iguais_ao_server_js() {
        let c = cfg(&[]);
        assert_eq!(c.port, 3002);
        assert_eq!(c.server_address, "localhost:3002");
        assert_eq!(c.livekit.api_key, "concord");
        assert_eq!(c.livekit.api_secret.len(), 64);
        assert_eq!(
            (c.livekit.port, c.livekit.tcp_port, c.livekit.udp_port),
            (7880, 7881, 7882)
        );
        assert!(c.livekit.url.is_none());
        assert!(!c.livekit.use_external_ip);
        assert_eq!(c.public_url(), "http://localhost:3002");
    }

    #[test]
    fn le_variaveis() {
        let c = cfg(&[
            ("PORT", "3456"),
            ("SERVER_URL", "https://exemplo.com"),
            ("LIVEKIT_URL", "wss://lk.exemplo.com"),
            ("LIVEKIT_USE_EXTERNAL_IP", "true"),
            ("LIVEKIT_IPS_INCLUDE", "0.0.0.0/0, 10.0.0.0/8,"),
        ]);
        assert_eq!(c.port, 3456);
        assert_eq!(c.public_url(), "https://exemplo.com");
        assert_eq!(c.livekit.url.as_deref(), Some("wss://lk.exemplo.com"));
        assert!(c.livekit.use_external_ip);
        assert_eq!(c.livekit.ips_include, vec!["0.0.0.0/0", "10.0.0.0/8"]);
    }
}
