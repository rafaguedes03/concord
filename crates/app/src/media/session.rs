//! Sessão de mídia de uma call: sala do LiveKit, microfone publicado e as faixas
//! remotas tocando no mixer (porte do `livekitEngine.js`).

use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
    time::Duration,
};

use anyhow::Context;
use futures_util::StreamExt;
use livekit::{
    options::{TrackPublishOptions, audio as presets},
    prelude::*,
    webrtc::{
        audio_source::{AudioSourceOptions, RtcAudioSource, native::NativeAudioSource},
        audio_stream::native::NativeAudioStream,
        prelude::AudioFrame,
    },
};
use tokio::task::JoinHandle;

use super::{
    MediaEvent, NoiseSettings,
    audio::{self, FRAME, Mixer, ProcMsg, Processor, RATE, StreamThread, TrackKey, TrackKind},
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

pub type Notify = Arc<dyn Fn(MediaEvent) + Send + Sync>;

pub struct ConnectParams {
    pub url: String,
    pub token: String,
    pub muted: bool,
    pub noise: NoiseSettings,
    pub mic_device: Option<String>,
    /// Abre o microfone de verdade (os testes injetam áudio no lugar)
    pub open_mic: bool,
}

/// Uma call conectada. Soltar sem `close` também encerra (a sala fecha sozinha
/// quando o último `Arc<Room>` some), mas `close` avisa o servidor na hora.
pub struct MediaSession {
    room: Arc<Room>,
    mic: Option<LocalTrackPublication>,
    processor: Processor,
    capture: Arc<Mutex<Option<StreamThread>>>,
    mixer: Arc<Mutex<Mixer>>,
    tasks: Vec<JoinHandle<()>>,
    /// Transmissões que a pessoa escolheu assistir (só elas são assinadas)
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "assistir transmissões entra na fase de vídeo")
    )]
    watched: Arc<Mutex<HashSet<String>>>,
}

fn is_stream_source(source: TrackSource) -> bool {
    matches!(
        source,
        TrackSource::Screenshare | TrackSource::ScreenshareAudio
    )
}

/// Voz e câmera sempre; transmissão só de quem a pessoa está assistindo
fn apply_subscription(
    publication: &RemoteTrackPublication,
    identity: &str,
    watched: &HashSet<String>,
) {
    let wanted = !is_stream_source(publication.source()) || watched.contains(identity);
    if publication.is_desired() != wanted || publication.is_subscribed() != wanted {
        publication.set_subscribed(wanted);
    }
}

fn track_key(identity: &str, source: TrackSource) -> TrackKey {
    let kind = if source == TrackSource::ScreenshareAudio {
        TrackKind::Stream
    } else {
        TrackKind::Voice
    };
    (identity.to_string(), kind)
}

/// Lê uma faixa remota e empurra para o mixer até ela acabar
fn play_remote(track: RemoteAudioTrack, key: TrackKey, mixer: Arc<Mutex<Mixer>>) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut stream = NativeAudioStream::new(track.rtc_track(), RATE as i32, 1);
        let mut samples = Vec::with_capacity(FRAME);
        while let Some(frame) = stream.next().await {
            samples.clear();
            samples.extend(frame.data.iter().map(|&s| s as f32 / i16::MAX as f32));
            if let Ok(mut m) = mixer.lock() {
                m.push(&key, &samples);
            }
        }
        if let Ok(mut m) = mixer.lock() {
            m.remove(&key);
        }
    })
}

async fn event_loop(
    room: Arc<Room>,
    mut events: tokio::sync::mpsc::UnboundedReceiver<RoomEvent>,
    mixer: Arc<Mutex<Mixer>>,
    watched: Arc<Mutex<HashSet<String>>>,
    notify: Notify,
) {
    // Quem já estava na sala antes de entrarmos
    {
        let watched = watched.lock().unwrap().clone();
        for participant in room.remote_participants().values() {
            for publication in participant.track_publications().values() {
                apply_subscription(publication, participant.identity().as_str(), &watched);
            }
        }
    }

    let mut players: HashMap<TrackSid, JoinHandle<()>> = HashMap::new();
    while let Some(event) = events.recv().await {
        match event {
            RoomEvent::TrackPublished {
                publication,
                participant,
            } => {
                let watched = watched.lock().unwrap().clone();
                apply_subscription(&publication, participant.identity().as_str(), &watched);
            }
            RoomEvent::TrackUnpublished {
                publication,
                participant,
            } => {
                // Fim da transmissão: na próxima, começa sem assistir
                if publication.source() == TrackSource::Screenshare {
                    watched
                        .lock()
                        .unwrap()
                        .remove(participant.identity().as_str());
                }
            }
            RoomEvent::TrackSubscribed {
                track,
                publication,
                participant,
            } => {
                let identity = participant.identity();
                tracing::info!(
                    "[LiveKit] Faixa assinada de {} ({:?})",
                    participant.name(),
                    publication.source()
                );
                if let RemoteTrack::Audio(audio_track) = track {
                    let key = track_key(identity.as_str(), publication.source());
                    if let Some(old) = players.insert(
                        publication.sid(),
                        play_remote(audio_track, key, mixer.clone()),
                    ) {
                        old.abort();
                    }
                }
            }
            RoomEvent::TrackUnsubscribed {
                publication,
                participant,
                ..
            } => {
                if let Some(player) = players.remove(&publication.sid()) {
                    player.abort();
                    if let Ok(mut m) = mixer.lock() {
                        m.remove(&track_key(
                            participant.identity().as_str(),
                            publication.source(),
                        ));
                    }
                }
            }
            RoomEvent::ActiveSpeakersChanged { speakers } => {
                notify(MediaEvent::Speakers(
                    speakers.iter().map(|p| p.identity().to_string()).collect(),
                ));
            }
            RoomEvent::Reconnecting => {
                tracing::warn!("[LiveKit] Conexão instável, reconectando...");
                notify(MediaEvent::Reconnecting);
            }
            RoomEvent::Reconnected => {
                tracing::info!("[LiveKit] Reconectado");
                notify(MediaEvent::Reconnected);
            }
            RoomEvent::Disconnected { reason } => {
                tracing::info!("[LiveKit] Desconectado da sala: {reason:?}");
                notify(MediaEvent::Disconnected(format!("{reason:?}")));
                break;
            }
            _ => {}
        }
    }
    for (_, player) in players {
        player.abort();
    }
}

/// Publica a voz processada: recebe blocos de 10 ms e entrega à fonte do LiveKit
fn feed_source(
    source: NativeAudioSource,
    mut voice: tokio::sync::mpsc::UnboundedReceiver<Vec<i16>>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        while let Some(data) = voice.recv().await {
            let frame = AudioFrame {
                data: Cow::Owned(data),
                sample_rate: RATE,
                num_channels: 1,
                samples_per_channel: FRAME as u32,
            };
            if let Err(err) = source.capture_frame(&frame).await {
                tracing::warn!("[LiveKit] Falha ao enviar áudio: {err}");
            }
        }
    })
}

async fn open_mic(
    device: Option<String>,
    tx: std::sync::mpsc::Sender<ProcMsg>,
) -> anyhow::Result<StreamThread> {
    tokio::task::spawn_blocking(move || audio::start_capture(device, tx)).await?
}

pub async fn connect(
    params: ConnectParams,
    mixer: Arc<Mutex<Mixer>>,
    notify: Notify,
) -> anyhow::Result<MediaSession> {
    let mut options = RoomOptions::default();
    // Assinatura manual: voz e câmera sempre, transmissões só quando a pessoa escolhe assistir
    options.auto_subscribe = false;
    options.adaptive_stream = true;
    options.dynacast = true;
    tracing::info!("[LiveKit] Conectando a {}...", params.url);
    let (room, events) = tokio::time::timeout(
        CONNECT_TIMEOUT,
        Room::connect(&params.url, &params.token, options),
    )
    .await
    .context("o LiveKit não respondeu a tempo")?
    .context("falha ao conectar no LiveKit")?;
    let room = Arc::new(room);
    tracing::info!("[LiveKit] Conectado à sala {}", room.name());

    let watched = Arc::new(Mutex::new(HashSet::new()));
    let mut tasks = vec![tokio::spawn(event_loop(
        room.clone(),
        events,
        mixer.clone(),
        watched.clone(),
        notify.clone(),
    ))];

    // Microfone: cpal → APM + cadeia de voz → fonte do LiveKit
    let source = NativeAudioSource::new(AudioSourceOptions::default(), RATE, 1, 100);
    let track =
        LocalAudioTrack::create_audio_track("microphone", RtcAudioSource::Native(source.clone()));
    let publish = TrackPublishOptions {
        source: TrackSource::Microphone,
        audio_encoding: Some(presets::MUSIC.encoding),
        dtx: true,
        red: true,
        ..Default::default()
    };
    let mic = match room
        .local_participant()
        .publish_track(LocalTrack::Audio(track), publish)
        .await
    {
        Ok(publication) => {
            if params.muted {
                publication.mute();
            }
            Some(publication)
        }
        Err(err) => {
            tracing::error!("[LiveKit] Falha ao publicar o microfone: {err}");
            notify(MediaEvent::MicFailed(err.to_string()));
            None
        }
    };

    let (voice_tx, voice_rx) = tokio::sync::mpsc::unbounded_channel();
    let processor = Processor::start(params.noise, voice_tx);
    tasks.push(feed_source(source, voice_rx));
    if let Ok(mut m) = mixer.lock() {
        m.set_reference(Some(processor.tx.clone()));
    }
    let capture = if mic.is_some() && params.open_mic {
        match open_mic(params.mic_device, processor.tx.clone()).await {
            Ok(capture) => Some(capture),
            Err(err) => {
                tracing::error!("[Áudio] Erro ao abrir o microfone: {err:#}");
                notify(MediaEvent::MicFailed(format!("{err:#}")));
                None
            }
        }
    } else {
        None
    };

    Ok(MediaSession {
        room,
        mic,
        processor,
        capture: Arc::new(Mutex::new(capture)),
        mixer,
        tasks,
        watched,
    })
}

impl std::fmt::Debug for MediaSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MediaSession")
            .field("room", &self.room.name())
            .finish()
    }
}

impl MediaSession {
    pub fn set_muted(&self, muted: bool) {
        if let Some(mic) = &self.mic {
            if muted {
                mic.mute();
            } else {
                mic.unmute();
            }
        }
    }

    pub fn set_noise(&self, noise: NoiseSettings) {
        let _ = self.processor.tx.send(ProcMsg::Settings(noise));
    }

    /// Troca o microfone sem sair da call (abre o novo em segundo plano)
    pub fn switch_mic(&self, device: Option<String>, notify: Notify) {
        if self.mic.is_none() {
            return;
        }
        let capture = self.capture.clone();
        let tx = self.processor.tx.clone();
        tokio::spawn(async move {
            // Solta o atual antes: alguns drivers não abrem o mesmo dispositivo duas vezes
            let old = capture.lock().unwrap().take();
            drop(old);
            match open_mic(device, tx).await {
                Ok(new) => *capture.lock().unwrap() = Some(new),
                Err(err) => notify(MediaEvent::MicFailed(format!("{err:#}"))),
            }
        });
    }

    #[expect(dead_code, reason = "assistir transmissões entra na fase de vídeo")]
    pub fn is_watching(&self, identity: &str) -> bool {
        self.watched.lock().unwrap().contains(identity)
    }

    /// Assistir ou deixar de assistir a transmissão de alguém
    #[expect(dead_code, reason = "assistir transmissões entra na fase de vídeo")]
    pub fn set_watching(&self, identity: &str, watching: bool) {
        let watched = {
            let mut w = self.watched.lock().unwrap();
            if watching {
                w.insert(identity.to_string());
            } else {
                w.remove(identity);
            }
            w.clone()
        };
        if let Some(participant) = self
            .room
            .remote_participants()
            .get(&ParticipantIdentity(identity.to_string()))
        {
            for publication in participant.track_publications().values() {
                if is_stream_source(publication.source()) {
                    apply_subscription(publication, identity, &watched);
                }
            }
        }
    }

    /// Injeta áudio como se viesse do microfone (testes)
    #[cfg(test)]
    pub fn inject(&self, samples: Vec<f32>) {
        let _ = self.processor.tx.send(ProcMsg::Capture(samples));
    }

    /// Sai da sala avisando o servidor e solta microfone e faixas
    pub async fn close(mut self) {
        let capture = self.capture.lock().unwrap().take();
        drop(capture);
        if let Ok(mut m) = self.mixer.lock() {
            m.set_reference(None);
            m.clear_tracks();
        }
        if let Err(err) = self.room.close().await {
            tracing::warn!("[LiveKit] Erro ao sair da sala: {err}");
        }
        for task in self.tasks.drain(..) {
            task.abort();
        }
    }
}

/// Voz de verdade entre duas sessões passando por um `livekit-server` local.
/// `cargo test -p concord voz_ -- --ignored` (usa `server/bin/livekit-server`
/// ou `CONCORD_LIVEKIT_BIN`).
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{config::NoiseMode, media::audio::FRAME};
    use std::{path::PathBuf, process::Stdio};

    const KEY: &str = "concord";
    const SECRET: &str = "segredo-de-teste-com-mais-de-32-caracteres";

    fn livekit_bin() -> PathBuf {
        std::env::var_os("CONCORD_LIVEKIT_BIN")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../server/bin/livekit-server")
            })
    }

    fn token(identity: &str) -> String {
        let lk = concord_server::config::LivekitConfig {
            api_key: KEY.into(),
            api_secret: SECRET.into(),
            ..concord_server::config::Config::from_env(std::env::temp_dir(), |_| None).livekit
        };
        concord_server::livekit::create_token(&lk, identity, identity, "geral").unwrap()
    }

    async fn start_livekit(port: u16) -> tokio::process::Child {
        let config = format!(
            "port: {port}\nbind_addresses: [127.0.0.1]\nrtc:\n  tcp_port: {}\n  udp_port: {}\n  use_external_ip: false\n  node_ip: 127.0.0.1\nkeys:\n  {KEY}: {SECRET}\nlogging:\n  level: warn\n",
            port + 1,
            port + 2
        );
        let child = tokio::process::Command::new(livekit_bin())
            .arg("--config-body")
            .arg(config)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .expect("livekit-server");
        // Espera a porta abrir
        for _ in 0..100 {
            if tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .is_ok()
            {
                return child;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("livekit-server não subiu");
    }

    fn params(port: u16, identity: &str) -> ConnectParams {
        ConnectParams {
            url: format!("ws://127.0.0.1:{port}"),
            token: token(identity),
            muted: false,
            noise: NoiseSettings {
                mode: NoiseMode::Manual,
                gate_enabled: false,
                threshold: 15,
            },
            mic_device: None,
            open_mic: false,
        }
    }

    fn tone(start: usize, freq: f32) -> Vec<f32> {
        (start..start + FRAME)
            .map(|i| 0.3 * (std::f32::consts::TAU * freq * i as f32 / RATE as f32).sin())
            .collect()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    #[ignore = "precisa do livekit-server"]
    async fn voz_chega_ao_outro_lado_com_volume_e_falante() {
        let port = 7980;
        let _lk = start_livekit(port).await;

        let (tx_a, _rx_a) = std::sync::mpsc::channel::<MediaEvent>();
        let (tx_b, rx_b) = std::sync::mpsc::channel::<MediaEvent>();
        let tx_a = Mutex::new(tx_a);
        let tx_b = Mutex::new(tx_b);
        let mixer_a = Arc::new(Mutex::new(Mixer::default()));
        let mixer_b = Arc::new(Mutex::new(Mixer::default()));
        let ana = connect(
            params(port, "ana"),
            mixer_a,
            Arc::new(move |e| {
                let _ = tx_a.lock().unwrap().send(e);
            }),
        )
        .await
        .expect("ana conecta");
        let bia = connect(
            params(port, "bia"),
            mixer_b.clone(),
            Arc::new(move |e| {
                let _ = tx_b.lock().unwrap().send(e);
            }),
        )
        .await
        .expect("bia conecta");

        // Ana "fala" um tom de 440 Hz em tempo real por 3 s
        let key = ("ana".to_string(), TrackKind::Voice);
        let mut energy = 0.0f32;
        let mut out = vec![0.0f32; FRAME];
        let mut ticker = tokio::time::interval(Duration::from_millis(10));
        for i in 0..300 {
            ticker.tick().await;
            ana.inject(tone(i * FRAME, 440.0));
            if i >= 150 {
                mixer_b.lock().unwrap().mix(&mut out);
                energy += out.iter().map(|s| s * s).sum::<f32>();
            }
        }
        let rms = (energy / (150 * FRAME) as f32).sqrt();
        eprintln!("rms recebido pela Bia: {rms:.3}");
        assert!(rms > 0.05, "a voz da Ana não chegou na Bia (rms {rms})");

        // Volume 0 e mute local valem na hora
        mixer_b
            .lock()
            .unwrap()
            .volumes
            .user_muted
            .insert("ana".into());
        for i in 0..20 {
            ticker.tick().await;
            ana.inject(tone(i * FRAME, 440.0));
        }
        mixer_b.lock().unwrap().mix(&mut out);
        assert!(out.iter().all(|&s| s == 0.0), "mute local");
        assert!(mixer_b.lock().unwrap().has_track(&key));

        // A Bia viu a Ana falando
        let speakers: Vec<_> = rx_b.try_iter().collect();
        assert!(
            speakers.iter().any(
                |e| matches!(e, MediaEvent::Speakers(ids) if ids.iter().any(|id| id == "ana"))
            ),
            "eventos: {speakers:?}"
        );

        // Ana sai: a faixa dela some do mixer da Bia
        ana.close().await;
        for _ in 0..50 {
            if !mixer_b.lock().unwrap().has_track(&key) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(
            !mixer_b.lock().unwrap().has_track(&key),
            "faixa da Ana continuou no mixer"
        );
        bia.close().await;
    }
}
