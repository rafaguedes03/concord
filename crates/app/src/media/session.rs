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
    options::{
        DegradationPreference, TrackPublishOptions, VideoCodec, VideoEncoding, audio as presets,
        video as video_presets,
    },
    prelude::*,
    track::VideoQuality,
    webrtc::{
        audio_source::{AudioSourceOptions, RtcAudioSource, native::NativeAudioSource},
        audio_stream::native::NativeAudioStream,
        prelude::{AudioFrame, RtcVideoSource, VideoResolution},
        video_source::native::NativeVideoSource,
    },
};
use tokio::task::JoinHandle;

use super::{
    MediaEvent, NoiseSettings,
    audio::{self, FRAME, Mixer, ProcMsg, Processor, RATE, StreamThread, TrackKey, TrackKind},
    system_audio,
    video::{self, CaptureThread, Repaint, ScreenSource, StreamPreset, VideoFrames, VideoKind},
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
    /// Onde os quadros de vídeo (remotos e prévias locais) ficam para a interface
    pub frames: VideoFrames,
    pub repaint: Repaint,
}

/// Câmera ou transmissão publicada por mim
#[derive(Default)]
struct LocalVideo {
    publications: Vec<TrackSid>,
    captures: Vec<CaptureThread>,
    tasks: Vec<JoinHandle<()>>,
}

type Slot = Arc<tokio::sync::Mutex<Option<LocalVideo>>>;

/// Despublica as faixas e para as capturas (em thread própria: parar uma
/// captura espera o quadro atual terminar)
async fn stop_local(room: &Room, slot: &Slot, frames: &VideoFrames, key: &video::VideoKey) {
    let Some(local) = slot.lock().await.take() else {
        return;
    };
    for task in &local.tasks {
        task.abort();
    }
    for sid in &local.publications {
        if let Err(err) = room.local_participant().unpublish_track(sid).await {
            tracing::warn!("[LiveKit] Erro ao despublicar {sid}: {err}");
        }
    }
    let captures = local.captures;
    let _ = tokio::task::spawn_blocking(move || drop(captures)).await;
    frames.remove(key);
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
    watched: Arc<Mutex<HashSet<String>>>,
    identity: String,
    frames: VideoFrames,
    repaint: Repaint,
    camera: Slot,
    screen: Slot,
    /// Câmera em destaque (camada alta); as outras recebem a média
    focused: Arc<Mutex<Option<String>>>,
    /// Runtime da sessão: o SDK do LiveKit faz `tokio::spawn` dentro de chamadas síncronas
    /// (mute, assinatura, qualidade), que vêm da thread da UI
    rt: tokio::runtime::Handle,
}

fn camera_quality(identity: &str, focused: &Option<String>) -> VideoQuality {
    if focused.as_deref() == Some(identity) {
        VideoQuality::High
    } else {
        VideoQuality::Medium
    }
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

fn video_kind(source: TrackSource) -> VideoKind {
    if source == TrackSource::Screenshare {
        VideoKind::Screen
    } else {
        VideoKind::Camera
    }
}

fn is_video_source(source: TrackSource) -> bool {
    matches!(source, TrackSource::Camera | TrackSource::Screenshare)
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

/// Para onde vão as mídias recebidas e o que decide as assinaturas
struct Outputs {
    mixer: Arc<Mutex<Mixer>>,
    watched: Arc<Mutex<HashSet<String>>>,
    frames: VideoFrames,
    repaint: Repaint,
    focused: Arc<Mutex<Option<String>>>,
    notify: Notify,
}

async fn event_loop(
    room: Arc<Room>,
    mut events: tokio::sync::mpsc::UnboundedReceiver<RoomEvent>,
    out: Outputs,
) {
    let Outputs {
        mixer,
        watched,
        frames,
        repaint,
        focused,
        notify,
    } = out;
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
                let player = match track {
                    RemoteTrack::Audio(audio_track) => {
                        let key = track_key(identity.as_str(), publication.source());
                        play_remote(audio_track, key, mixer.clone())
                    }
                    RemoteTrack::Video(video_track) => {
                        if publication.source() == TrackSource::Camera {
                            publication.set_video_quality(camera_quality(
                                identity.as_str(),
                                &focused.lock().unwrap(),
                            ));
                        }
                        let key = (identity.to_string(), video_kind(publication.source()));
                        video::play_remote(video_track, key, frames.clone(), repaint.clone())
                    }
                };
                if let Some(old) = players.insert(publication.sid(), player) {
                    old.abort();
                }
            }
            RoomEvent::TrackUnsubscribed {
                publication,
                participant,
                ..
            } => {
                if let Some(player) = players.remove(&publication.sid()) {
                    player.abort();
                    let identity = participant.identity();
                    if is_video_source(publication.source()) {
                        frames.remove(&(identity.to_string(), video_kind(publication.source())));
                        repaint();
                    } else if let Ok(mut m) = mixer.lock() {
                        m.remove(&track_key(identity.as_str(), publication.source()));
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

/// Áudio do sistema (estéreo, sem DTX nem RED, como o app antigo)
async fn publish_system_audio(
    room: &Room,
) -> anyhow::Result<(TrackSid, CaptureThread, JoinHandle<()>)> {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Vec<i16>>();
    let capture = tokio::task::spawn_blocking(move || system_audio::start(tx)).await??;
    let source = NativeAudioSource::new(
        AudioSourceOptions::default(),
        RATE,
        system_audio::CHANNELS,
        100,
    );
    let track =
        LocalAudioTrack::create_audio_track("screen_audio", RtcAudioSource::Native(source.clone()));
    let options = TrackPublishOptions {
        source: TrackSource::ScreenshareAudio,
        audio_encoding: Some(presets::MUSIC_HIGH_QUALITY_STEREO.encoding),
        dtx: false,
        red: false,
        ..Default::default()
    };
    let publication = match room
        .local_participant()
        .publish_track(LocalTrack::Audio(track), options)
        .await
    {
        Ok(p) => p,
        Err(err) => {
            let _ = tokio::task::spawn_blocking(move || drop(capture)).await;
            return Err(err.into());
        }
    };
    let feed = tokio::spawn(async move {
        while let Some(data) = rx.recv().await {
            let frame = AudioFrame {
                data: Cow::Owned(data),
                sample_rate: RATE,
                num_channels: system_audio::CHANNELS,
                samples_per_channel: FRAME as u32,
            };
            let _ = source.capture_frame(&frame).await;
        }
    });
    Ok((publication.sid(), capture, feed))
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
    // Sem adaptive stream: o SDK nativo não informa o tamanho dos tiles, e o
    // servidor pausaria os vídeos. A camada da câmera é escolhida em `set_focus`.
    options.adaptive_stream = false;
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
    let focused = Arc::new(Mutex::new(None));
    let mut tasks = vec![tokio::spawn(event_loop(
        room.clone(),
        events,
        Outputs {
            mixer: mixer.clone(),
            watched: watched.clone(),
            frames: params.frames.clone(),
            repaint: params.repaint.clone(),
            focused: focused.clone(),
            notify: notify.clone(),
        },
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
        rt: tokio::runtime::Handle::current(),
        identity: room.local_participant().identity().to_string(),
        room,
        mic,
        processor,
        capture: Arc::new(Mutex::new(capture)),
        mixer,
        tasks,
        watched,
        frames: params.frames,
        repaint: params.repaint,
        camera: Slot::default(),
        screen: Slot::default(),
        focused,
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
        let _rt = self.rt.enter();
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
        self.rt.spawn(async move {
            // Solta o atual antes: alguns drivers não abrem o mesmo dispositivo duas vezes
            let old = capture.lock().unwrap().take();
            drop(old);
            match open_mic(device, tx).await {
                Ok(new) => *capture.lock().unwrap() = Some(new),
                Err(err) => notify(MediaEvent::MicFailed(format!("{err:#}"))),
            }
        });
    }

    /// Assistir ou deixar de assistir a transmissão de alguém
    pub fn set_watching(&self, identity: &str, watching: bool) {
        let _rt = self.rt.enter();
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

    /// Câmera em destaque recebe a camada de 720p; as da grade, a de 360p
    pub fn set_focus(&self, focused: Option<&str>) {
        let _rt = self.rt.enter();
        let focused = focused.map(str::to_string);
        for (identity, participant) in self.room.remote_participants() {
            for publication in participant.track_publications().values() {
                if publication.source() == TrackSource::Camera && publication.is_subscribed() {
                    publication.set_video_quality(camera_quality(identity.as_str(), &focused));
                }
            }
        }
        *self.focused.lock().unwrap() = focused;
    }

    /// Liga a câmera em 720p 30 FPS com simulcast H.264 (180p/360p)
    pub fn start_camera(
        &self,
        device: Option<String>,
        notify: Notify,
    ) -> impl Future<Output = anyhow::Result<()>> + Send + 'static {
        let room = self.room.clone();
        let slot = self.camera.clone();
        let preview = (
            self.frames.clone(),
            (self.identity.clone(), VideoKind::Camera),
            self.repaint.clone(),
        );
        async move {
            stop_local(&room, &slot, &preview.0, &preview.1).await;
            let source = NativeVideoSource::new(
                VideoResolution {
                    width: video::CAMERA_WIDTH,
                    height: video::CAMERA_HEIGHT,
                },
                false,
            );
            let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
            let capture = video::capture_camera(
                device,
                source.clone(),
                preview,
                move |r| {
                    let _ = ready_tx.send(r);
                },
                move |reason| notify(MediaEvent::CameraEnded(reason)),
            );
            if let Err(err) = ready_rx
                .await
                .unwrap_or_else(|_| Err(anyhow::anyhow!("a câmera não abriu")))
            {
                let _ = tokio::task::spawn_blocking(move || drop(capture)).await;
                return Err(err);
            }
            let track =
                LocalVideoTrack::create_video_track("camera", RtcVideoSource::Native(source));
            let options = TrackPublishOptions {
                source: TrackSource::Camera,
                video_codec: VideoCodec::H264,
                simulcast: true,
                video_encoding: Some(VideoEncoding {
                    max_bitrate: video::CAMERA_BITRATE,
                    max_framerate: video::CAMERA_FPS as f64,
                }),
                simulcast_layers: Some(vec![video_presets::H180, video_presets::H360]),
                ..Default::default()
            };
            let publication = match room
                .local_participant()
                .publish_track(LocalTrack::Video(track), options)
                .await
            {
                Ok(p) => p,
                Err(err) => {
                    let _ = tokio::task::spawn_blocking(move || drop(capture)).await;
                    return Err(err.into());
                }
            };
            tracing::info!("[LiveKit] Câmera publicada (720p 30 FPS, simulcast)");
            *slot.lock().await = Some(LocalVideo {
                publications: vec![publication.sid()],
                captures: vec![capture],
                tasks: Vec::new(),
            });
            Ok(())
        }
    }

    pub fn stop_camera(&self) -> impl Future<Output = ()> + Send + 'static {
        let room = self.room.clone();
        let slot = self.camera.clone();
        let frames = self.frames.clone();
        let key = (self.identity.clone(), VideoKind::Camera);
        async move { stop_local(&room, &slot, &frames, &key).await }
    }

    /// Transmite a tela em H.264 sem simulcast, no preset escolhido. Devolve
    /// se o áudio do sistema entrou junto.
    pub fn start_screen(
        &self,
        source: Option<ScreenSource>,
        preset: StreamPreset,
        with_audio: bool,
        notify: Notify,
    ) -> impl Future<Output = anyhow::Result<bool>> + Send + 'static {
        let room = self.room.clone();
        let slot = self.screen.clone();
        let preview = (
            self.frames.clone(),
            (self.identity.clone(), VideoKind::Screen),
            self.repaint.clone(),
        );
        async move {
            stop_local(&room, &slot, &preview.0, &preview.1).await;
            tracing::info!(
                "[LiveKit] Iniciando captura de tela ({}, {} Mbps)...",
                preset.name,
                preset.max_bitrate / 1_000_000
            );
            let source_video = NativeVideoSource::new(
                VideoResolution {
                    width: preset.width,
                    height: preset.height,
                },
                true,
            );
            let ended = notify.clone();
            let capture = video::capture_screen(
                source,
                preset,
                source_video.clone(),
                preview,
                move |reason| ended(MediaEvent::ScreenEnded(reason)),
            );
            let mut local = LocalVideo {
                captures: vec![capture],
                ..Default::default()
            };
            let track = LocalVideoTrack::create_video_track(
                "screen_share",
                RtcVideoSource::Native(source_video),
            );
            let options = TrackPublishOptions {
                source: TrackSource::Screenshare,
                video_codec: VideoCodec::H264,
                simulcast: false,
                video_encoding: Some(VideoEncoding {
                    max_bitrate: preset.max_bitrate,
                    max_framerate: preset.fps as f64,
                }),
                // Fluidez (jogos e vídeos) em vez de nitidez de texto parado
                degradation_preference: Some(DegradationPreference::MaintainFramerate),
                ..Default::default()
            };
            match room
                .local_participant()
                .publish_track(LocalTrack::Video(track), options)
                .await
            {
                Ok(p) => local.publications.push(p.sid()),
                Err(err) => {
                    let captures = local.captures;
                    let _ = tokio::task::spawn_blocking(move || drop(captures)).await;
                    return Err(err.into());
                }
            }

            let mut audio_ok = false;
            if with_audio {
                match publish_system_audio(&room).await {
                    Ok((sid, capture, task)) => {
                        local.publications.push(sid);
                        local.captures.push(capture);
                        local.tasks.push(task);
                        audio_ok = true;
                    }
                    Err(err) => tracing::warn!("[LiveKit] Transmissão sem áudio: {err:#}"),
                }
            }
            tracing::info!("[LiveKit] Transmissão de tela publicada via WebRTC H.264!");
            *slot.lock().await = Some(local);
            Ok(audio_ok)
        }
    }

    pub fn stop_screen(&self) -> impl Future<Output = ()> + Send + 'static {
        let room = self.room.clone();
        let slot = self.screen.clone();
        let frames = self.frames.clone();
        let key = (self.identity.clone(), VideoKind::Screen);
        async move { stop_local(&room, &slot, &frames, &key).await }
    }

    /// Injeta áudio como se viesse do microfone (testes)
    #[cfg(test)]
    pub fn inject(&self, samples: Vec<f32>) {
        let _ = self.processor.tx.send(ProcMsg::Capture(samples));
    }

    /// Sai da sala avisando o servidor e solta microfone e faixas
    pub async fn close(mut self) {
        self.stop_camera().await;
        self.stop_screen().await;
        self.frames.clear();
        (self.repaint)();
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
            frames: VideoFrames::default(),
            repaint: Arc::new(|| {}),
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

        // Mute, assinatura e destaque vêm da thread da UI, fora do runtime do tokio
        // (o unmute do SDK faz tokio::spawn e derrubava o app ao entrar na call)
        std::thread::scope(|s| {
            s.spawn(|| {
                ana.set_muted(true);
                ana.set_muted(false);
                bia.set_watching("ana", true);
                bia.set_focus(Some("ana"));
                bia.set_focus(None);
            });
        });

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

    /// Vídeo sintético de uma cor só, publicado como câmera ou tela
    async fn fake_video(session: &MediaSession, source: TrackSource, bgra: [u8; 4]) -> LocalVideo {
        use livekit::webrtc::{
            native::yuv_helper,
            prelude::{I420Buffer, VideoFrame, VideoRotation},
        };
        let (w, h) = (320u32, 180u32);
        let video = NativeVideoSource::new(
            VideoResolution {
                width: w,
                height: h,
            },
            source == TrackSource::Screenshare,
        );
        let track =
            LocalVideoTrack::create_video_track("fake", RtcVideoSource::Native(video.clone()));
        let options = TrackPublishOptions {
            source,
            video_codec: VideoCodec::H264,
            simulcast: false,
            ..Default::default()
        };
        let publication = session
            .room
            .local_participant()
            .publish_track(LocalTrack::Video(track), options)
            .await
            .expect("publica vídeo");
        let feed = tokio::spawn(async move {
            let pixels: Vec<u8> = (0..w * h).flat_map(|_| bgra).collect();
            loop {
                let mut buffer = I420Buffer::new(w, h);
                let (sy, su, sv) = buffer.strides();
                let (y, u, v) = buffer.data_mut();
                yuv_helper::argb_to_i420(&pixels, w * 4, y, sy, u, su, v, sv, w as i32, h as i32);
                video.capture_frame(&VideoFrame {
                    rotation: VideoRotation::VideoRotation0,
                    timestamp_us: 0,
                    frame_metadata: None,
                    buffer,
                });
                tokio::time::sleep(Duration::from_millis(33)).await;
            }
        });
        LocalVideo {
            publications: vec![publication.sid()],
            captures: Vec::new(),
            tasks: vec![feed],
        }
    }

    async fn wait_for(what: &str, mut ok: impl FnMut() -> bool) {
        for _ in 0..150 {
            if ok() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("esperando: {what}");
    }

    /// Cor do pixel do meio (RGBA)
    fn center(frames: &VideoFrames, key: &video::VideoKey) -> [u8; 3] {
        frames
            .with_newer(key, u64::MAX, |f| {
                let i = ((f.height / 2 * f.width + f.width / 2) * 4) as usize;
                [f.data[i], f.data[i + 1], f.data[i + 2]]
            })
            .unwrap()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    #[ignore = "precisa do livekit-server"]
    async fn video_camera_sempre_e_transmissao_so_assistindo() {
        let port = 7990;
        let _lk = start_livekit(port).await;
        let noop: Notify = Arc::new(|_| {});
        let ana = connect(params(port, "ana"), Arc::default(), noop.clone())
            .await
            .expect("ana conecta");
        let p = params(port, "bia");
        let frames = p.frames.clone();
        let bia = connect(p, Arc::default(), noop).await.expect("bia conecta");

        // Câmera vermelha e tela azul (BGRA)
        *ana.camera.lock().await =
            Some(fake_video(&ana, TrackSource::Camera, [0, 0, 255, 255]).await);
        *ana.screen.lock().await =
            Some(fake_video(&ana, TrackSource::Screenshare, [255, 0, 0, 255]).await);

        let camera = ("ana".to_string(), VideoKind::Camera);
        let screen = ("ana".to_string(), VideoKind::Screen);
        wait_for("câmera da Ana na Bia", || frames.has(&camera)).await;
        let [r, g, b] = center(&frames, &camera);
        assert!(
            r > 200 && g < 60 && b < 60,
            "câmera deveria ser vermelha: {r} {g} {b}"
        );
        // A transmissão só baixa depois de "Assistir"
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(!frames.has(&screen), "transmissão chegou sem assistir");

        bia.set_watching("ana", true);
        wait_for("transmissão da Ana na Bia", || frames.has(&screen)).await;
        let [r, g, b] = center(&frames, &screen);
        assert!(
            b > 200 && r < 60 && g < 60,
            "tela deveria ser azul: {r} {g} {b}"
        );

        bia.set_watching("ana", false);
        wait_for("transmissão sair da Bia", || !frames.has(&screen)).await;

        // Desligar a câmera tira o vídeo do outro lado
        ana.stop_camera().await;
        wait_for("câmera sair da Bia", || !frames.has(&camera)).await;

        ana.close().await;
        bia.close().await;
    }
}
