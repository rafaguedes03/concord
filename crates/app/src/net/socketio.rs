//! Cliente socket.io v4 mínimo (engine.io v4 sobre WebSocket), com o comportamento
//! que o app Electron usava do `socket.io-client`:
//!
//! - reconexão automática (10 tentativas, 1 s entre elas, crescendo até 5 s);
//! - envios feitos enquanto está desconectado ficam na fila e saem ao reconectar;
//! - acks com tempo limite ([`SocketIo::emit_with_ack`]);
//! - responde aos pings do servidor e detecta queda pela falta deles.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use futures_util::{SinkExt, StreamExt};
use serde::Serialize;
use serde_json::Value;
use tokio::{
    sync::{mpsc, oneshot},
    time::Instant,
};
use tokio_tungstenite::tungstenite::Message;

const RECONNECTION_ATTEMPTS: u32 = 10;
const RECONNECTION_DELAY: Duration = Duration::from_secs(1);
const RECONNECTION_DELAY_MAX: Duration = Duration::from_secs(5);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// O que o cliente avisa para quem o usa
#[derive(Debug, Clone, PartialEq)]
pub enum SocketEvent {
    Connected {
        sid: String,
    },
    /// Queda ou desconexão. `reason` segue os nomes do socket.io-client
    /// ("io client disconnect", "transport close", "ping timeout"...)
    Disconnected {
        reason: String,
    },
    /// Desistiu de reconectar
    ReconnectFailed,
    Event {
        name: String,
        data: Value,
    },
}

#[derive(Debug)]
pub enum AckError {
    Timeout,
    Closed,
}

impl std::error::Error for AckError {}

impl std::fmt::Display for AckError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AckError::Timeout => write!(f, "o servidor não respondeu a tempo"),
            AckError::Closed => write!(f, "conexão encerrada"),
        }
    }
}

type ReplyFn = Box<dyn FnOnce(Result<Value, AckError>) + Send>;

/// Resposta de um ack: chamada uma única vez (resposta, tempo esgotado ou conexão fechada)
#[derive(Clone)]
struct Reply(Arc<Mutex<Option<ReplyFn>>>);

impl Reply {
    fn new(f: impl FnOnce(Result<Value, AckError>) + Send + 'static) -> Self {
        Self(Arc::new(Mutex::new(Some(Box::new(f)))))
    }

    fn call(&self, result: Result<Value, AckError>) {
        let f = self.0.lock().unwrap().take();
        if let Some(f) = f {
            f(result);
        }
    }
}

/// Ack aguardando resposta; se for descartado sem resposta, avisa `Closed`
struct AckSlot(Reply);

impl Drop for AckSlot {
    fn drop(&mut self) {
        self.0.call(Err(AckError::Closed));
    }
}

enum Command {
    Emit {
        event: String,
        data: Option<Value>,
        ack: Option<AckSlot>,
    },
    Disconnect,
}

/// Alça para o cliente. Clonável; o cliente termina quando [`SocketIo::disconnect`]
/// é chamado ou todas as alças são descartadas.
#[derive(Clone)]
pub struct SocketIo {
    tx: mpsc::UnboundedSender<Command>,
}

impl SocketIo {
    /// Começa a conectar em `server` (ex.: `192.168.0.10:3002`, `https://dominio`).
    /// Os eventos chegam por `on_event`, chamado na task do cliente.
    pub fn connect(
        server: &str,
        on_event: impl Fn(SocketEvent) + Send + Sync + 'static,
    ) -> Result<Self, url::ParseError> {
        let url = websocket_url(server)?;
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(run(url, rx, on_event));
        Ok(Self { tx })
    }

    pub fn emit(&self, event: &str, data: impl Serialize) {
        let data = serde_json::to_value(data).ok();
        let _ = self.tx.send(Command::Emit {
            event: event.to_string(),
            data,
            ack: None,
        });
    }

    /// Envia e espera a resposta (callback do lado do servidor)
    pub async fn emit_with_ack(
        &self,
        event: &str,
        data: Option<Value>,
        timeout: Duration,
    ) -> Result<Value, AckError> {
        let (tx, rx) = oneshot::channel();
        self.emit_with_ack_ordered(event, data, timeout, move |r| {
            let _ = tx.send(r);
        });
        rx.await.unwrap_or(Err(AckError::Closed))
    }

    /// Como [`Self::emit_with_ack`], mas `on_reply` roda na task do cliente, na
    /// ordem dos pacotes: uma resposta com um retrato do estado (lista de
    /// usuários, histórico) chega antes de qualquer evento posterior a ela.
    /// Precisa de um runtime tokio (o tempo limite é uma task).
    pub fn emit_with_ack_ordered(
        &self,
        event: &str,
        data: Option<Value>,
        timeout: Duration,
        on_reply: impl FnOnce(Result<Value, AckError>) + Send + 'static,
    ) {
        let reply = Reply::new(on_reply);
        let timer = reply.clone();
        tokio::spawn(async move {
            tokio::time::sleep(timeout).await;
            timer.call(Err(AckError::Timeout));
        });
        // Se o cliente já terminou, o `AckSlot` descartado responde `Closed`
        let _ = self.tx.send(Command::Emit {
            event: event.to_string(),
            data,
            ack: Some(AckSlot(reply)),
        });
    }

    /// Desconexão intencional (sem reconectar)
    pub fn disconnect(&self) {
        let _ = self.tx.send(Command::Disconnect);
    }
}

/// `host:porta` ou URL http(s) -> `ws(s)://host:porta/socket.io/?EIO=4&transport=websocket`
pub fn websocket_url(server: &str) -> Result<url::Url, url::ParseError> {
    let mut url = http_url(server)?;
    let scheme = if url.scheme() == "https" { "wss" } else { "ws" };
    url.set_scheme(scheme).expect("http(s) -> ws(s)");
    url.set_path("/socket.io/");
    url.set_query(Some("EIO=4&transport=websocket"));
    Ok(url)
}

/// Endereço digitado pela pessoa -> URL http(s) base do servidor
pub fn http_url(server: &str) -> Result<url::Url, url::ParseError> {
    let raw = server.trim();
    let with_scheme = if raw.starts_with("http://") || raw.starts_with("https://") {
        raw.to_string()
    } else {
        format!("http://{raw}")
    };
    url::Url::parse(&with_scheme)
}

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// Pacote pendente na fila enquanto desconectado
struct Pending {
    event: String,
    data: Option<Value>,
    ack: Option<AckSlot>,
}

enum SessionEnd {
    /// Pedida pelo app ou todas as alças descartadas
    Closed,
    Lost(String),
}

async fn run(
    url: url::Url,
    mut rx: mpsc::UnboundedReceiver<Command>,
    on_event: impl Fn(SocketEvent),
) {
    let mut queue: Vec<Pending> = Vec::new();
    let mut attempt = 0u32;
    loop {
        match open(&url).await {
            Ok((ws, sid, ping_window)) => {
                attempt = 0;
                on_event(SocketEvent::Connected { sid });
                match session(ws, ping_window, &mut rx, &mut queue, &on_event).await {
                    SessionEnd::Closed => {
                        on_event(SocketEvent::Disconnected {
                            reason: "io client disconnect".into(),
                        });
                        return;
                    }
                    SessionEnd::Lost(reason) => {
                        on_event(SocketEvent::Disconnected { reason });
                    }
                }
            }
            Err(err) => tracing::debug!("[Socket] falha ao conectar em {url}: {err}"),
        }

        attempt += 1;
        if attempt > RECONNECTION_ATTEMPTS {
            on_event(SocketEvent::ReconnectFailed);
            return;
        }
        let delay = (RECONNECTION_DELAY * attempt).min(RECONNECTION_DELAY_MAX);
        // Enquanto espera, guarda os envios (ou encerra se o app pedir)
        let deadline = Instant::now() + delay;
        loop {
            tokio::select! {
                _ = tokio::time::sleep_until(deadline) => break,
                cmd = rx.recv() => match cmd {
                    Some(Command::Emit { event, data, ack }) => queue.push(Pending { event, data, ack }),
                    Some(Command::Disconnect) | None => return,
                },
            }
        }
    }
}

/// Handshake engine.io + entrada no namespace "/"
async fn open(url: &url::Url) -> anyhow::Result<(Ws, String, Duration)> {
    let (mut ws, _) = tokio::time::timeout(
        CONNECT_TIMEOUT,
        tokio_tungstenite::connect_async(url.as_str()),
    )
    .await??;
    let ping_window = loop {
        let text = next_text(&mut ws).await?;
        if let Some(open) = text.strip_prefix('0') {
            let v: Value = serde_json::from_str(open)?;
            let interval = v["pingInterval"].as_u64().unwrap_or(25_000);
            let timeout = v["pingTimeout"].as_u64().unwrap_or(20_000);
            break Duration::from_millis(interval + timeout);
        }
    };
    ws.send(Message::text("40")).await?;
    loop {
        let text = next_text(&mut ws).await?;
        if let Some(rest) = text.strip_prefix("40") {
            let v: Value = serde_json::from_str(rest)?;
            let sid = v["sid"].as_str().unwrap_or_default().to_string();
            return Ok((ws, sid, ping_window));
        }
        if text.starts_with("44") {
            anyhow::bail!("servidor recusou a conexão: {text}");
        }
    }
}

async fn next_text(ws: &mut Ws) -> anyhow::Result<String> {
    loop {
        let msg = tokio::time::timeout(CONNECT_TIMEOUT, ws.next())
            .await?
            .ok_or_else(|| anyhow::anyhow!("conexão fechada"))??;
        if let Message::Text(t) = msg {
            return Ok(t.to_string());
        }
    }
}

async fn session(
    mut ws: Ws,
    ping_window: Duration,
    rx: &mut mpsc::UnboundedReceiver<Command>,
    queue: &mut Vec<Pending>,
    on_event: &impl Fn(SocketEvent),
) -> SessionEnd {
    let mut acks: HashMap<u64, AckSlot> = HashMap::new();
    let mut next_ack = 0u64;

    for p in queue.drain(..) {
        let packet = encode(&p.event, p.data, p.ack, &mut acks, &mut next_ack);
        if ws.send(Message::text(packet)).await.is_err() {
            return SessionEnd::Lost("transport close".into());
        }
    }

    let mut ping_deadline = Instant::now() + ping_window;
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(ping_deadline) => {
                return SessionEnd::Lost("ping timeout".into());
            }
            cmd = rx.recv() => match cmd {
                Some(Command::Emit { event, data, ack }) => {
                    let packet = encode(&event, data, ack, &mut acks, &mut next_ack);
                    if ws.send(Message::text(packet)).await.is_err() {
                        return SessionEnd::Lost("transport close".into());
                    }
                }
                Some(Command::Disconnect) | None => {
                    let _ = ws.send(Message::text("41")).await;
                    let _ = ws.close(None).await;
                    return SessionEnd::Closed;
                }
            },
            msg = ws.next() => {
                let text = match msg {
                    Some(Ok(Message::Text(t))) => t.to_string(),
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => {
                        return SessionEnd::Lost("transport close".into());
                    }
                    Some(Ok(_)) => continue,
                };
                match decode(&text) {
                    Incoming::Ping => {
                        ping_deadline = Instant::now() + ping_window;
                        if ws.send(Message::text("3")).await.is_err() {
                            return SessionEnd::Lost("transport close".into());
                        }
                    }
                    Incoming::Event(name, data) => on_event(SocketEvent::Event { name, data }),
                    Incoming::Ack(id, data) => {
                        if let Some(slot) = acks.remove(&id) {
                            slot.0.call(Ok(data));
                        }
                    }
                    Incoming::ServerDisconnect => {
                        return SessionEnd::Lost("io server disconnect".into());
                    }
                    Incoming::Close => return SessionEnd::Lost("transport close".into()),
                    Incoming::Other => {}
                }
            }
        }
    }
}

fn encode(
    event: &str,
    data: Option<Value>,
    ack: Option<AckSlot>,
    acks: &mut HashMap<u64, AckSlot>,
    next_ack: &mut u64,
) -> String {
    let payload = match data {
        Some(d) => Value::Array(vec![Value::String(event.into()), d]),
        None => Value::Array(vec![Value::String(event.into())]),
    };
    match ack {
        Some(tx) => {
            *next_ack += 1;
            acks.insert(*next_ack, tx);
            format!("42{}{payload}", *next_ack)
        }
        None => format!("42{payload}"),
    }
}

#[derive(Debug, PartialEq)]
enum Incoming {
    Ping,
    Event(String, Value),
    Ack(u64, Value),
    ServerDisconnect,
    Close,
    Other,
}

fn decode(text: &str) -> Incoming {
    match text {
        "2" => return Incoming::Ping,
        "1" => return Incoming::Close,
        "41" => return Incoming::ServerDisconnect,
        _ => {}
    }
    if let Some(rest) = text.strip_prefix("42") {
        let start = rest.find('[').unwrap_or(0);
        if let Ok(Value::Array(mut arr)) = serde_json::from_str::<Value>(&rest[start..])
            && !arr.is_empty()
            && let Value::String(name) = arr.remove(0)
        {
            let data = if arr.is_empty() {
                Value::Null
            } else {
                arr.remove(0)
            };
            return Incoming::Event(name, data);
        }
    }
    if let Some(rest) = text.strip_prefix("43")
        && let Some(start) = rest.find('[')
        && let Ok(id) = rest[..start].parse()
        && let Ok(Value::Array(mut arr)) = serde_json::from_str::<Value>(&rest[start..])
    {
        let data = if arr.is_empty() {
            Value::Null
        } else {
            arr.remove(0)
        };
        return Incoming::Ack(id, data);
    }
    Incoming::Other
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn urls() {
        assert_eq!(
            websocket_url("192.168.0.10:3002").unwrap().as_str(),
            "ws://192.168.0.10:3002/socket.io/?EIO=4&transport=websocket"
        );
        assert_eq!(
            websocket_url("https://concord.exemplo.com")
                .unwrap()
                .as_str(),
            "wss://concord.exemplo.com/socket.io/?EIO=4&transport=websocket"
        );
        assert_eq!(
            http_url(" localhost:3002 ").unwrap().as_str(),
            "http://localhost:3002/"
        );
    }

    #[test]
    fn decodifica_pacotes() {
        assert_eq!(decode("2"), Incoming::Ping);
        assert_eq!(
            decode(r#"42["new-message",{"a":1}]"#),
            Incoming::Event("new-message".into(), json!({ "a": 1 }))
        );
        assert_eq!(
            decode(r#"42["user-left-server","abc"]"#),
            Incoming::Event("user-left-server".into(), json!("abc"))
        );
        assert_eq!(
            decode(r#"437[{"ok":true}]"#),
            Incoming::Ack(7, json!({ "ok": true }))
        );
        assert_eq!(decode("41"), Incoming::ServerDisconnect);
    }

    #[test]
    fn codifica_com_e_sem_ack() {
        let mut acks = HashMap::new();
        let mut next = 0;
        assert_eq!(
            encode("a", Some(json!({ "x": 1 })), None, &mut acks, &mut next),
            r#"42["a",{"x":1}]"#
        );
        let tx = AckSlot(Reply::new(|_| {}));
        assert_eq!(
            encode("b", None, Some(tx), &mut acks, &mut next),
            r#"421["b"]"#
        );
        assert!(acks.contains_key(&1));
    }
}

/// Cliente contra o servidor Rust de verdade (numa porta livre)
#[cfg(test)]
mod integration {
    use super::*;
    use serde_json::json;
    use tokio::net::TcpListener;

    async fn next(rx: &mut mpsc::UnboundedReceiver<SocketEvent>) -> SocketEvent {
        tokio::time::timeout(Duration::from_secs(10), rx.recv())
            .await
            .expect("tempo esgotado")
            .expect("canal fechado")
    }

    /// Proxy TCP para simular queda de rede: abortar a task derruba todas as conexões
    fn proxy(listener: TcpListener, target: u16) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let mut conns = tokio::task::JoinSet::new();
            while let Ok((mut inbound, _)) = listener.accept().await {
                conns.spawn(async move {
                    if let Ok(mut outbound) =
                        tokio::net::TcpStream::connect(("127.0.0.1", target)).await
                    {
                        let _ = tokio::io::copy_bidirectional(&mut inbound, &mut outbound).await;
                    }
                });
            }
        })
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn conecta_responde_ack_e_reconecta() {
        let server_port = crate::test_server::spawn();
        let proxy_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = proxy_listener.local_addr().unwrap().port();
        let link = proxy(proxy_listener, server_port);

        let (tx, mut rx) = mpsc::unbounded_channel();
        let socket = SocketIo::connect(&format!("127.0.0.1:{port}"), move |ev| {
            let _ = tx.send(ev);
        })
        .unwrap();
        assert!(matches!(next(&mut rx).await, SocketEvent::Connected { .. }));

        let ack = socket
            .emit_with_ack(
                "join-server",
                Some(json!({ "nickname": "Ana", "userId": "dev-a" })),
                Duration::from_secs(5),
            )
            .await
            .unwrap();
        assert_eq!(ack["self"]["nickname"], "Ana");

        // Rede cai: o cliente avisa e reconecta quando ela volta
        link.abort();
        let _ = link.await;
        loop {
            if let SocketEvent::Disconnected { reason } = next(&mut rx).await {
                assert_eq!(reason, "transport close");
                break;
            }
        }
        // Enviados desconectado: ficam na fila e saem em ordem ao reconectar
        socket.emit("join-server", json!({ "nickname": "Ana de novo" }));
        socket.emit("send-message", json!({ "text": "voltei" }));
        let _link = proxy(
            TcpListener::bind(("127.0.0.1", port)).await.unwrap(),
            server_port,
        );
        loop {
            match next(&mut rx).await {
                SocketEvent::Connected { .. } => break,
                SocketEvent::ReconnectFailed => panic!("desistiu de reconectar"),
                _ => {}
            }
        }
        loop {
            if let SocketEvent::Event { name, data } = next(&mut rx).await
                && name == "new-message"
            {
                assert_eq!(data["text"], "voltei");
                assert_eq!(data["sender"]["nickname"], "Ana de novo");
                break;
            }
        }

        socket.disconnect();
        loop {
            if let SocketEvent::Disconnected { reason } = next(&mut rx).await {
                assert_eq!(reason, "io client disconnect");
                break;
            }
        }
    }

    #[tokio::test]
    async fn ack_sem_resposta_expira() {
        let port = crate::test_server::spawn();
        let socket = SocketIo::connect(&format!("127.0.0.1:{port}"), |_| {}).unwrap();
        // join-voice-channel sem join-server: o servidor não responde
        let err = socket
            .emit_with_ack(
                "join-voice-channel",
                Some(json!({ "channelId": "geral" })),
                Duration::from_millis(500),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, AckError::Timeout));
    }
}
