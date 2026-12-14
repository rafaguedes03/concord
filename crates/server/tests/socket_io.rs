//! Testes de ponta a ponta: sobe o servidor numa porta livre e conversa com ele pelo
//! protocolo socket.io v4 (engine.io sobre WebSocket), do mesmo jeito que o app 1.5.x.

use std::{collections::VecDeque, path::PathBuf, time::Duration};

use concord_server::{build, config::Config};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, tungstenite::Message};

const TIMEOUT: Duration = Duration::from_secs(3);

struct Server {
    port: u16,
    _dir: TempDir,
}

/// Pasta temporária apagada no fim do teste
struct TempDir(PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn start_server() -> Server {
    let dir = std::env::temp_dir().join(format!(
        "concord-test-{}-{}",
        std::process::id(),
        rand_suffix()
    ));
    std::fs::create_dir_all(dir.join("public")).unwrap();
    std::fs::write(
        dir.join("public/version.json"),
        r#"{ "version": "9.9.9", "releaseNotes": "nova", "asarUrl": "/download/app.asar" }"#,
    )
    .unwrap();
    std::fs::write(dir.join("public/hello.txt"), "oi").unwrap();

    let vars = [
        ("SERVER_URL", "concord.exemplo:3002"),
        (
            "LIVEKIT_API_SECRET",
            "segredo-de-teste-com-mais-de-32-caracteres",
        ),
    ];
    let config = Config::from_env(dir.clone(), |k| {
        vars.iter()
            .find(|(key, _)| *key == k)
            .map(|(_, v)| v.to_string())
    });
    let (router, _app) = build(config);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    Server {
        port,
        _dir: TempDir(dir),
    }
}

fn rand_suffix() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos()
}

/// Cliente socket.io mínimo
struct Client {
    ws: WebSocketStream<MaybeTlsStream<TcpStream>>,
    sid: String,
    next_ack: u64,
    inbox: VecDeque<(String, Value)>,
}

enum Packet {
    Event(String, Value),
    Ack(u64, Value),
    Other,
}

impl Client {
    async fn connect(server: &Server) -> Self {
        let url = format!(
            "ws://127.0.0.1:{}/socket.io/?EIO=4&transport=websocket",
            server.port
        );
        let (ws, _) = tokio_tungstenite::connect_async(url).await.unwrap();
        let mut client = Self {
            ws,
            sid: String::new(),
            next_ack: 0,
            inbox: VecDeque::new(),
        };
        let open = client.recv_text().await;
        assert!(open.starts_with('0'), "handshake engine.io: {open}");
        client.send_text("40".into()).await;
        loop {
            let text = client.recv_text().await;
            if let Some(rest) = text.strip_prefix("40") {
                let v: Value = serde_json::from_str(rest).unwrap();
                client.sid = v["sid"].as_str().unwrap().to_string();
                break;
            }
        }
        client
    }

    async fn send_text(&mut self, text: String) {
        self.ws.send(Message::text(text)).await.unwrap();
    }

    async fn recv_text(&mut self) -> String {
        loop {
            let msg = tokio::time::timeout(TIMEOUT, self.ws.next())
                .await
                .expect("tempo esgotado esperando mensagem")
                .expect("conexão fechada")
                .unwrap();
            if let Message::Text(t) = msg {
                let t = t.to_string();
                if t == "2" {
                    self.send_text("3".into()).await; // ping -> pong
                    continue;
                }
                return t;
            }
        }
    }

    async fn recv_packet(&mut self) -> Packet {
        let text = self.recv_text().await;
        if let Some(rest) = text.strip_prefix("42") {
            let v: Value = serde_json::from_str(rest).unwrap();
            let arr = v.as_array().unwrap();
            let data = arr.get(1).cloned().unwrap_or(Value::Null);
            return Packet::Event(arr[0].as_str().unwrap().to_string(), data);
        }
        if let Some(rest) = text.strip_prefix("43") {
            let split = rest.find('[').unwrap();
            let id = rest[..split].parse().unwrap();
            let v: Value = serde_json::from_str(&rest[split..]).unwrap();
            return Packet::Ack(
                id,
                v.as_array()
                    .unwrap()
                    .first()
                    .cloned()
                    .unwrap_or(Value::Null),
            );
        }
        Packet::Other
    }

    async fn emit(&mut self, event: &str, data: Value) {
        self.send_text(format!("42{}", json!([event, data]))).await;
    }

    async fn emit_ack(&mut self, event: &str, data: Option<Value>) -> Value {
        self.next_ack += 1;
        let id = self.next_ack;
        let payload = match data {
            Some(d) => json!([event, d]),
            None => json!([event]),
        };
        self.send_text(format!("42{id}{payload}")).await;
        loop {
            match self.recv_packet().await {
                Packet::Ack(ack_id, v) if ack_id == id => return v,
                Packet::Event(e, d) => self.inbox.push_back((e, d)),
                _ => {}
            }
        }
    }

    /// Próximo evento com esse nome (os outros ficam guardados)
    async fn expect(&mut self, event: &str) -> Value {
        if let Some(i) = self.inbox.iter().position(|(e, _)| e == event) {
            return self.inbox.remove(i).unwrap().1;
        }
        loop {
            if let Packet::Event(e, d) = self.recv_packet().await {
                if e == event {
                    return d;
                }
                self.inbox.push_back((e, d));
            }
        }
    }

    /// Garante que o evento não chega em pouco tempo
    async fn expect_none(&mut self, event: &str) {
        assert!(
            !self.inbox.iter().any(|(e, _)| e == event),
            "{event} não deveria ter chegado"
        );
        let deadline = tokio::time::Instant::now() + Duration::from_millis(200);
        while let Ok(Some(Ok(msg))) = tokio::time::timeout_at(deadline, self.ws.next()).await {
            if let Message::Text(t) = msg
                && let Some(rest) = t.strip_prefix("42")
            {
                let v: Value = serde_json::from_str(rest).unwrap();
                assert_ne!(v[0], event, "{event} não deveria ter chegado");
                self.inbox
                    .push_back((v[0].as_str().unwrap().into(), v[1].clone()));
            }
        }
    }

    async fn join(&mut self, nickname: &str) -> Value {
        self.emit_ack(
            "join-server",
            Some(json!({ "nickname": nickname, "userId": format!("dev-{nickname}"), "avatarUrl": null })),
        )
        .await
    }
}

async fn http_get(server: &Server, path: &str) -> (String, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", server.port))
        .await
        .unwrap();
    let req = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await.unwrap();
    let text = String::from_utf8_lossy(&buf).to_string();
    let (head, body) = text.split_once("\r\n\r\n").unwrap();
    (head.to_lowercase(), body.to_string())
}

#[tokio::test]
async fn entrar_no_servidor() {
    let server = start_server().await;
    let mut ana = Client::connect(&server).await;
    let ack = ana.join("Ana").await;
    assert_eq!(ack["self"]["id"], ana.sid.as_str());
    assert_eq!(ack["self"]["userId"], "dev-Ana");
    assert_eq!(ack["self"]["currentTextChannel"], "chat-geral");
    assert_eq!(ack["channels"].as_array().unwrap().len(), 4);
    assert_eq!(
        ack["channels"][0],
        json!({ "id": "geral", "name": "Geral", "type": "voice" })
    );
    let update = ana.expect("update-available").await;
    assert_eq!(
        update,
        json!({ "version": "9.9.9", "releaseNotes": "nova" })
    );

    let mut bia = Client::connect(&server).await;
    let ack = bia.join("Bia").await;
    assert_eq!(ack["users"].as_array().unwrap().len(), 2);
    let joined = ana.expect("user-joined-server").await;
    assert_eq!(joined["nickname"], "Bia");
    bia.expect_none("user-joined-server").await;
}

#[tokio::test]
async fn chamada_de_voz_e_transmissao() {
    let server = start_server().await;
    let mut ana = Client::connect(&server).await;
    ana.join("Ana").await;
    let mut bia = Client::connect(&server).await;
    bia.join("Bia").await;

    let ack = ana
        .emit_ack("join-voice-channel", Some(json!({ "channelId": "geral" })))
        .await;
    assert_eq!(ack["success"], true);
    assert_eq!(ack["usersInRoom"].as_array().unwrap().len(), 1);

    let ack = bia
        .emit_ack("join-voice-channel", Some(json!({ "channelId": "geral" })))
        .await;
    assert_eq!(ack["usersInRoom"].as_array().unwrap().len(), 2);
    let joined = ana.expect("user-joined-voice-channel").await;
    assert_eq!(joined["user"]["id"], bia.sid.as_str());
    assert_eq!(joined["channelId"], "geral");

    // Token do LiveKit
    let ack = bia
        .emit_ack("get-livekit-token", Some(json!({ "channelId": "geral" })))
        .await;
    assert_eq!(ack["success"], true);
    assert_eq!(ack["livekitUrl"], Value::Null);
    assert_eq!(ack["livekitPort"], 7880);
    assert_eq!(ack["token"].as_str().unwrap().split('.').count(), 3);

    // Estado vai para a sala inteira, inclusive quem mudou
    bia.emit("update-user-state", json!({ "isMuted": true }))
        .await;
    let changed = ana.expect("user-state-changed").await;
    assert_eq!(changed["isMuted"], true);
    assert_eq!(
        bia.expect("user-state-changed").await["userId"],
        bia.sid.as_str()
    );

    // Transmissão + espectador
    ana.emit(
        "start-screen-share",
        json!({ "channelId": "geral", "preset": "720p60", "width": 1280, "height": 720, "fps": 60 }),
    )
    .await;
    let started = bia.expect("screen-share-started").await;
    assert_eq!(
        started,
        json!({ "userId": ana.sid, "preset": "720p60", "width": 1280.0, "height": 720.0, "fps": 60.0 })
    );
    bia.emit(
        "stream-watch",
        json!({ "sharerId": ana.sid, "watching": true }),
    )
    .await;
    let viewer = ana.expect("stream-viewer-changed").await;
    assert_eq!(viewer, json!({ "viewerId": bia.sid, "watching": true }));

    // Saída só com callback (sem payload)
    let ack = bia.emit_ack("leave-voice-channel", None).await;
    assert_eq!(ack, json!({ "success": true }));
    let viewer = ana.expect("stream-viewer-changed").await;
    assert_eq!(viewer["watching"], false);
    let left = ana.expect("user-left-voice-channel").await;
    assert_eq!(left, json!({ "userId": bia.sid, "channelId": "geral" }));
}

#[tokio::test]
async fn desconexao_avisa_todos() {
    let server = start_server().await;
    let mut ana = Client::connect(&server).await;
    ana.join("Ana").await;
    ana.emit_ack("join-voice-channel", Some(json!({ "channelId": "jogos" })))
        .await;
    let mut bia = Client::connect(&server).await;
    bia.join("Bia").await;
    bia.emit_ack("join-voice-channel", Some(json!({ "channelId": "jogos" })))
        .await;

    let bia_sid = bia.sid.clone();
    drop(bia);
    let left = ana.expect("user-left-voice-channel").await;
    assert_eq!(left["userId"], bia_sid.as_str());
    let gone = ana.expect("user-left-server").await;
    assert_eq!(gone, json!(bia_sid));
}

#[tokio::test]
async fn chat_e_canais() {
    let server = start_server().await;
    let mut ana = Client::connect(&server).await;
    ana.join("Ana").await;
    let mut bia = Client::connect(&server).await;
    bia.join("Bia").await;

    ana.emit(
        "send-message",
        json!({ "channelId": "chat-geral", "text": "  olá  ", "image": null }),
    )
    .await;
    let msg = bia.expect("new-message").await;
    assert_eq!(msg["text"], "olá");
    assert_eq!(msg["sender"]["nickname"], "Ana");
    assert!(msg["id"].as_str().unwrap().starts_with("msg_"));
    assert_eq!(msg["timestamp"].as_str().unwrap().len(), 5);
    ana.expect("new-message").await;

    let msgs = bia
        .emit_ack("get-messages", Some(json!({ "channelId": "chat-geral" })))
        .await;
    assert_eq!(msgs.as_array().unwrap().len(), 1);
    let empty = bia
        .emit_ack("get-messages", Some(json!({ "channelId": "outro" })))
        .await;
    assert_eq!(empty, json!([]));

    let ack = ana
        .emit_ack(
            "create-channel",
            Some(json!({ "name": "Minha Sala", "type": "voice" })),
        )
        .await;
    assert_eq!(ack["success"], true);
    let channel = ack["channel"].clone();
    assert_eq!(channel["name"], "minha-sala");
    assert_eq!(bia.expect("channel-created").await, channel);

    let ack = bia
        .emit_ack("delete-channel", Some(json!({ "channelId": "chat-geral" })))
        .await;
    assert_eq!(
        ack,
        json!({ "success": false, "message": "Os canais padrão não podem ser excluídos." })
    );
    let ack = bia
        .emit_ack(
            "delete-channel",
            Some(json!({ "channelId": channel["id"] })),
        )
        .await;
    assert_eq!(ack, json!({ "success": true }));
    assert_eq!(
        ana.expect("channel-deleted").await["channelId"],
        channel["id"]
    );
}

/// Muitos eventos seguidos do mesmo socket são aplicados na ordem em que chegaram
#[tokio::test]
async fn eventos_mantem_a_ordem() {
    let server = start_server().await;
    let mut ana = Client::connect(&server).await;
    ana.join("Ana").await;
    for i in 0..200 {
        ana.emit("update-user-state", json!({ "isMuted": i % 2 == 0 }))
            .await;
    }
    for i in 0..200 {
        let user = ana.expect("user-updated").await;
        assert_eq!(user["isMuted"], i % 2 == 0, "evento {i} fora de ordem");
    }
}

#[tokio::test]
async fn rotas_http() {
    let server = start_server().await;
    let (head, body) = http_get(&server, "/health").await;
    assert!(head.starts_with("http/1.1 200"));
    let health: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(health["status"], "online");
    assert_eq!(health["usersCount"], 0);
    assert_eq!(health["channels"], 4);

    let (head, body) = http_get(&server, "/download/version.json").await;
    assert!(head.contains("cache-control: no-store"));
    assert!(head.contains("access-control-allow-origin: *"));
    assert!(body.contains("9.9.9"));

    let (head, body) = http_get(&server, "/download/hello.txt").await;
    assert!(head.starts_with("http/1.1 200"));
    assert_eq!(body, "oi");

    let (_, body) = http_get(&server, "/").await;
    assert!(body.contains("SERVIDOR ONLINE (concord.exemplo:3002)"));

    let (head, _) = http_get(&server, "/download/nao-existe.zip").await;
    assert!(head.starts_with("http/1.1 404"));
}
