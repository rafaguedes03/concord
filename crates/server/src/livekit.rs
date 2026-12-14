//! LiveKit SFU: gera o `livekit.yaml` a partir da configuração, inicia o `livekit-server`
//! e emite os tokens de acesso das salas de voz.

use std::{path::PathBuf, process::Stdio, time::Duration};

use livekit_api::access_token::{AccessToken, VideoGrants};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, BufReader},
    process::Command,
};

use crate::config::{Config, LivekitConfig};

/// Validade do token, igual ao servidor antigo
const TOKEN_TTL: Duration = Duration::from_secs(24 * 3600);

/// Token para entrar na sala `room` com a identidade do socket.
pub fn create_token(
    lk: &LivekitConfig,
    identity: &str,
    name: &str,
    room: &str,
) -> Result<String, livekit_api::access_token::AccessTokenError> {
    AccessToken::with_api_key(&lk.api_key, &lk.api_secret)
        .with_identity(identity)
        .with_name(name)
        .with_ttl(TOKEN_TTL)
        .with_grants(VideoGrants {
            room_join: true,
            room: room.to_string(),
            can_publish: Some(true),
            can_subscribe: Some(true),
            can_publish_data: Some(true),
            ..Default::default()
        })
        .to_jwt()
}

/// Conteúdo do `livekit.yaml` (strings entre aspas JSON, válidas em YAML)
pub fn config_yaml(lk: &LivekitConfig) -> String {
    let quote = |s: &str| serde_json::to_string(s).expect("string serializável");
    let mut lines = vec![
        "# Gerado automaticamente pelo concord-server a partir do server/.env - não edite"
            .to_string(),
        format!("port: {}", lk.port),
        "bind_addresses:".into(),
        "  - \"0.0.0.0\"".into(),
        "rtc:".into(),
        format!("  tcp_port: {}", lk.tcp_port),
        format!("  udp_port: {}", lk.udp_port),
        format!("  use_external_ip: {}", lk.use_external_ip),
    ];
    if let Some(ip) = &lk.node_ip {
        lines.push(format!("  node_ip: {ip}"));
    }
    // Opcional: limita os IPs locais usados para mídia. Ex.: 0.0.0.0/0 usa só IPv4,
    // o que evita falha de bind em IPv6 indisponível (ZimaOS/Docker)
    if !lk.ips_include.is_empty() {
        lines.push("  ips:".into());
        lines.push("    includes:".into());
        for cidr in &lk.ips_include {
            lines.push(format!("      - {}", quote(cidr)));
        }
    }
    lines.push("keys:".into());
    lines.push(format!(
        "  {}: {}",
        quote(&lk.api_key),
        quote(&lk.api_secret)
    ));
    lines.push("logging:".into());
    lines.push("  level: info".into());
    lines.push(String::new());
    lines.join("\n")
}

fn binary_name() -> &'static str {
    if cfg!(windows) {
        "livekit-server.exe"
    } else {
        "livekit-server"
    }
}

/// Binário em `<dados>/bin` ou, se não existir, o do PATH
fn binary_path(config: &Config) -> PathBuf {
    let local = config.data_dir.join("bin").join(binary_name());
    if local.is_file() {
        local
    } else {
        PathBuf::from(binary_name())
    }
}

/// Inicia o `livekit-server` em segundo plano. O processo é encerrado junto com o
/// servidor (`kill_on_drop` quando o runtime termina).
pub fn spawn(config: &Config) {
    let lk = &config.livekit;
    let config_path = config.data_dir.join("livekit.yaml");
    if let Err(err) = std::fs::write(&config_path, config_yaml(lk)) {
        tracing::error!(
            "[LiveKit] Não foi possível gravar {}: {err}",
            config_path.display()
        );
        return;
    }

    let bin = binary_path(config);
    tracing::info!(
        "[LiveKit] Iniciando LiveKit SFU ({}) - TCP {}/{}, UDP {}...",
        bin.display(),
        lk.port,
        lk.tcp_port,
        lk.udp_port
    );

    let child = Command::new(&bin)
        .arg("--config")
        .arg(&config_path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn();
    let mut child = match child {
        Ok(child) => child,
        Err(err) => {
            if err.kind() == std::io::ErrorKind::NotFound {
                tracing::error!(
                    "[LiveKit] Executável não encontrado. Baixe o livekit-server para {} em https://github.com/livekit/livekit/releases e coloque em server/bin/{}",
                    std::env::consts::OS,
                    binary_name()
                );
            } else {
                tracing::error!("[LiveKit] Erro ao iniciar processo livekit-server: {err}");
            }
            tracing::error!(
                "[LiveKit] Sem o LiveKit não há voz nem transmissão de tela (o chat continua funcionando)."
            );
            return;
        }
    };

    let (ready_tx, ready_rx) = tokio::sync::watch::channel(false);
    if let Some(out) = child.stdout.take() {
        tokio::spawn(watch_output(out, ready_tx.clone(), ready_rx.clone()));
    }
    if let Some(err) = child.stderr.take() {
        tokio::spawn(watch_output(err, ready_tx, ready_rx));
    }
    tokio::spawn(async move {
        match child.wait().await {
            Ok(status) => {
                tracing::info!("[LiveKit] Processo encerrou com código {:?}", status.code())
            }
            Err(err) => tracing::error!("[LiveKit] Erro no processo livekit-server: {err}"),
        }
    });
}

/// Repassa só as linhas importantes do log do LiveKit
async fn watch_output(
    stream: impl AsyncRead + Unpin,
    ready_tx: tokio::sync::watch::Sender<bool>,
    ready_rx: tokio::sync::watch::Receiver<bool>,
) {
    let mut lines = BufReader::new(stream).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        if !*ready_rx.borrow()
            && (line.contains("starting LiveKit server") || line.contains("using single-node"))
        {
            let _ = ready_tx.send(true);
            tracing::info!("[LiveKit] SFU WebRTC ativo e pronto para chamadas!");
        }
        if is_error_line(&line) {
            tracing::error!("[LiveKit] {}", line.trim());
        }
    }
}

/// Só o nível do log importa (WARN com campo "error" não é erro)
fn is_error_line(line: &str) -> bool {
    ["ERROR", "FATAL", "PANIC"].iter().any(|level| {
        line.match_indices(level).any(|(i, _)| {
            let before = line[..i].chars().last();
            let after = line[i + level.len()..].chars().next();
            before.is_some_and(char::is_whitespace) && after.is_some_and(char::is_whitespace)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn lk(vars: &[(&str, &str)]) -> LivekitConfig {
        let map: std::collections::HashMap<_, _> = vars.iter().cloned().collect();
        Config::from_env(PathBuf::new(), |k| map.get(k).map(|v| v.to_string())).livekit
    }

    #[test]
    fn yaml_igual_ao_server_js() {
        let lk = lk(&[
            ("LIVEKIT_API_SECRET", "s3cr3t"),
            ("LIVEKIT_NODE_IP", "192.168.15.8"),
            ("LIVEKIT_IPS_INCLUDE", "0.0.0.0/0"),
        ]);
        assert_eq!(
            config_yaml(&lk),
            "# Gerado automaticamente pelo concord-server a partir do server/.env - não edite
port: 7880
bind_addresses:
  - \"0.0.0.0\"
rtc:
  tcp_port: 7881
  udp_port: 7882
  use_external_ip: false
  node_ip: 192.168.15.8
  ips:
    includes:
      - \"0.0.0.0/0\"
keys:
  \"concord\": \"s3cr3t\"
logging:
  level: info
"
        );
    }

    #[test]
    fn token_tem_identidade_e_sala() {
        let lk = lk(&[(
            "LIVEKIT_API_SECRET",
            "segredo-de-teste-com-mais-de-32-caracteres",
        )]);
        let jwt = create_token(&lk, "sock1", "Ana", "geral").unwrap();
        let claims =
            livekit_api::access_token::TokenVerifier::with_api_key(&lk.api_key, &lk.api_secret)
                .verify(&jwt)
                .unwrap();
        assert_eq!(claims.sub, "sock1");
        assert_eq!(claims.name, "Ana");
        assert_eq!(claims.video.room, "geral");
        assert!(claims.video.room_join);
        assert_eq!(claims.video.can_publish, Some(true));
    }

    #[test]
    fn so_niveis_de_erro_contam() {
        assert!(is_error_line("2026-12-14T10:00:00 ERROR livekit failed"));
        assert!(is_error_line("x\tPANIC\tboom"));
        assert!(!is_error_line(
            "2026-12-14T10:00:00 WARN livekit {\"error\": \"x\"}"
        ));
        assert!(!is_error_line("ERRORS everywhere"));
    }
}
