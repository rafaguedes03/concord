//! Áudio local: saída (mixer das vozes + efeitos), captura do microfone e o
//! processamento da voz (cadeia DSP + APM do WebRTC com cancelamento de eco).
//!
//! Tudo trabalha em mono a 48 kHz, em blocos de 10 ms. Cada stream do cpal
//! vive na sua própria thread (o `Stream` não é `Send` em todas as plataformas).

use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::JoinHandle,
    time::Duration,
};

use anyhow::{Context, anyhow};
use cpal::{
    FromSample, SampleFormat, SizedSample, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use livekit::webrtc::native::apm::AudioProcessingModule;

use super::{NoiseSettings, Volumes, voice::VoiceChain};

pub const RATE: u32 = 48_000;
/// 10 ms a 48 kHz
pub const FRAME: usize = 480;

/// Começa a tocar uma faixa com 30 ms no buffer (absorve a variação de chegada)
const START_BUFFER: usize = FRAME * 3;
/// Acima de 200 ms de atraso, descarta o mais antigo até voltar a 60 ms
const MAX_BUFFER: usize = FRAME * 20;
const TRIM_TO: usize = FRAME * 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TrackKind {
    Voice,
    /// Som da transmissão de tela
    Stream,
}

pub type TrackKey = (String, TrackKind);

#[derive(Default)]
struct TrackBuf {
    queue: VecDeque<f32>,
    primed: bool,
}

/// Mistura as faixas remotas (cada uma com seu ganho) e os efeitos sonoros
#[derive(Default)]
pub struct Mixer {
    tracks: HashMap<TrackKey, TrackBuf>,
    pub volumes: Volumes,
    sounds: Vec<(Arc<[f32]>, usize)>,
    /// Cópia da saída para o cancelamento de eco (só durante a call)
    reference: Option<mpsc::Sender<ProcMsg>>,
    reference_acc: Vec<f32>,
}

impl Mixer {
    pub fn push(&mut self, key: &TrackKey, samples: &[f32]) {
        let buf = self.tracks.entry(key.clone()).or_default();
        buf.queue.extend(samples);
        if buf.queue.len() > MAX_BUFFER {
            let excess = buf.queue.len() - TRIM_TO;
            buf.queue.drain(..excess);
        }
    }

    pub fn remove(&mut self, key: &TrackKey) {
        self.tracks.remove(key);
    }

    #[cfg(test)]
    pub fn has_track(&self, key: &TrackKey) -> bool {
        self.tracks.contains_key(key)
    }

    pub fn clear_tracks(&mut self) {
        self.tracks.clear();
    }

    pub fn play(&mut self, samples: Arc<[f32]>) {
        self.sounds.push((samples, 0));
    }

    pub fn set_reference(&mut self, tx: Option<mpsc::Sender<ProcMsg>>) {
        self.reference = tx;
        self.reference_acc.clear();
    }

    /// Preenche `out` (mono, 48 kHz)
    pub fn mix(&mut self, out: &mut [f32]) {
        out.fill(0.0);
        for (key, buf) in &mut self.tracks {
            if !buf.primed {
                if buf.queue.len() < START_BUFFER {
                    continue;
                }
                buf.primed = true;
            }
            let gain = self.volumes.gain(key);
            for sample in out.iter_mut() {
                match buf.queue.pop_front() {
                    Some(s) => *sample += s * gain,
                    None => {
                        // Faltou áudio: espera encher de novo antes de voltar a tocar
                        buf.primed = false;
                        break;
                    }
                }
            }
        }
        self.sounds.retain_mut(|(samples, pos)| {
            for sample in out.iter_mut() {
                let Some(s) = samples.get(*pos) else { break };
                *sample += s;
                *pos += 1;
            }
            *pos < samples.len()
        });
        for sample in out.iter_mut() {
            *sample = sample.clamp(-1.0, 1.0);
        }

        if let Some(tx) = &self.reference {
            self.reference_acc.extend_from_slice(out);
            while self.reference_acc.len() >= FRAME {
                let chunk: Vec<f32> = self.reference_acc.drain(..FRAME).collect();
                if tx.send(ProcMsg::Render(chunk)).is_err() {
                    self.reference = None;
                    self.reference_acc.clear();
                    break;
                }
            }
        }
    }
}

/// Reamostragem linear em fluxo (o suficiente para voz entre 44,1 e 48 kHz)
pub struct Resampler {
    /// Taxa de entrada / taxa de saída
    ratio: f64,
    t: f64,
    prev: Option<f32>,
}

impl Resampler {
    pub fn new(from: u32, to: u32) -> Self {
        Self {
            ratio: from as f64 / to as f64,
            t: 0.0,
            prev: None,
        }
    }

    pub fn push(&mut self, x: f32, out: &mut impl Extend<f32>) {
        let Some(prev) = self.prev.replace(x) else {
            return;
        };
        while self.t < 1.0 {
            out.extend(Some(prev + (x - prev) * self.t as f32));
            self.t += self.ratio;
        }
        self.t -= 1.0;
    }
}

// ==================== Dispositivos ====================

fn device_name(device: &cpal::Device) -> Option<String> {
    device.description().ok().map(|d| d.name().to_string())
}

pub fn input_devices() -> Vec<String> {
    cpal::default_host()
        .input_devices()
        .map(|it| it.filter_map(|d| device_name(&d)).collect())
        .unwrap_or_default()
}

pub fn output_devices() -> Vec<String> {
    cpal::default_host()
        .output_devices()
        .map(|it| it.filter_map(|d| device_name(&d)).collect())
        .unwrap_or_default()
}

fn find_device(input: bool, name: Option<&str>) -> anyhow::Result<cpal::Device> {
    let host = cpal::default_host();
    if let Some(name) = name {
        let devices = if input {
            host.input_devices()
        } else {
            host.output_devices()
        };
        if let Some(device) = devices
            .ok()
            .and_then(|mut it| it.find(|d| device_name(d).as_deref() == Some(name)))
        {
            return Ok(device);
        }
        tracing::warn!("[Áudio] Dispositivo \"{name}\" não encontrado, usando o padrão");
    }
    let device = if input {
        host.default_input_device()
    } else {
        host.default_output_device()
    };
    device.ok_or_else(|| {
        anyhow!(if input {
            "nenhum microfone encontrado"
        } else {
            "nenhuma saída de áudio encontrada"
        })
    })
}

/// Prefere 48 kHz (evita reamostrar); se não der, usa o padrão do dispositivo
fn pick_config(device: &cpal::Device, input: bool) -> anyhow::Result<(StreamConfig, SampleFormat)> {
    let default = if input {
        device.default_input_config()
    } else {
        device.default_output_config()
    }
    .context("configuração do dispositivo")?;
    let configs: Vec<_> = if input {
        device
            .supported_input_configs()
            .map(|c| c.collect())
            .unwrap_or_default()
    } else {
        device
            .supported_output_configs()
            .map(|c| c.collect())
            .unwrap_or_default()
    };
    let chosen = configs
        .into_iter()
        .filter(|c| {
            c.channels() == default.channels() && c.sample_format() == default.sample_format()
        })
        .find_map(|c| c.try_with_sample_rate(RATE))
        .unwrap_or(default);
    let format = chosen.sample_format();
    Ok((chosen.config(), format))
}

/// Uma thread que mantém um stream do cpal vivo até ser parada
pub struct StreamThread {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl StreamThread {
    fn spawn(
        name: &str,
        build: impl FnOnce() -> anyhow::Result<cpal::Stream> + Send + 'static,
    ) -> anyhow::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = mpsc::channel();
        let flag = stop.clone();
        let thread = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                let stream =
                    match build().and_then(|s| s.play().map(|_| s).context("iniciar o stream")) {
                        Ok(stream) => {
                            let _ = ready_tx.send(Ok(()));
                            stream
                        }
                        Err(err) => {
                            let _ = ready_tx.send(Err(err));
                            return;
                        }
                    };
                while !flag.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(50));
                }
                drop(stream);
            })?;
        match ready_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(())) => Ok(Self {
                stop,
                thread: Some(thread),
            }),
            Ok(Err(err)) => Err(err),
            Err(_) => {
                stop.store(true, Ordering::Relaxed);
                Err(anyhow!("o dispositivo de áudio não respondeu"))
            }
        }
    }
}

impl std::fmt::Debug for StreamThread {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("StreamThread")
    }
}

impl Drop for StreamThread {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

// ==================== Saída ====================

/// Abre a saída de áudio tocando o mixer
pub fn start_output(
    device: Option<String>,
    mixer: Arc<Mutex<Mixer>>,
) -> anyhow::Result<StreamThread> {
    StreamThread::spawn("concord-audio-out", move || {
        let device = find_device(false, device.as_deref())?;
        let (config, format) = pick_config(&device, false)?;
        tracing::info!(
            "[Áudio] Saída: {} ({} Hz, {} canais, {format:?})",
            device_name(&device).unwrap_or_default(),
            config.sample_rate,
            config.channels
        );
        match format {
            SampleFormat::F32 => build_output::<f32>(&device, &config, mixer),
            SampleFormat::I16 => build_output::<i16>(&device, &config, mixer),
            SampleFormat::U16 => build_output::<u16>(&device, &config, mixer),
            SampleFormat::I32 => build_output::<i32>(&device, &config, mixer),
            other => Err(anyhow!("formato de saída não suportado: {other:?}")),
        }
    })
}

fn build_output<T>(
    device: &cpal::Device,
    config: &StreamConfig,
    mixer: Arc<Mutex<Mixer>>,
) -> anyhow::Result<cpal::Stream>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = config.channels as usize;
    let mut resampler = Resampler::new(RATE, config.sample_rate);
    let mut pending: VecDeque<f32> = VecDeque::new();
    let mut block = vec![0.0f32; FRAME];
    let stream = device.build_output_stream(
        *config,
        move |data: &mut [T], _| {
            let frames = data.len() / channels;
            while pending.len() < frames {
                if let Ok(mut m) = mixer.lock() {
                    m.mix(&mut block);
                } else {
                    block.fill(0.0);
                }
                for &s in &block {
                    resampler.push(s, &mut pending);
                }
            }
            for frame in data.chunks_mut(channels) {
                let s = T::from_sample(pending.pop_front().unwrap_or(0.0));
                frame.fill(s);
            }
        },
        |err| tracing::error!("[Áudio] Erro na saída: {err}"),
        None,
    )?;
    Ok(stream)
}

// ==================== Microfone ====================

/// Captura o microfone em blocos de 10 ms (mono, 48 kHz) e manda para o processador
pub fn start_capture(
    device: Option<String>,
    tx: mpsc::Sender<ProcMsg>,
) -> anyhow::Result<StreamThread> {
    StreamThread::spawn("concord-audio-in", move || {
        let device = find_device(true, device.as_deref())?;
        let (config, format) = pick_config(&device, true)?;
        tracing::info!(
            "[Áudio] Microfone: {} ({} Hz, {} canais, {format:?})",
            device_name(&device).unwrap_or_default(),
            config.sample_rate,
            config.channels
        );
        match format {
            SampleFormat::F32 => build_input::<f32>(&device, &config, tx),
            SampleFormat::I16 => build_input::<i16>(&device, &config, tx),
            SampleFormat::U16 => build_input::<u16>(&device, &config, tx),
            SampleFormat::I32 => build_input::<i32>(&device, &config, tx),
            other => Err(anyhow!("formato de microfone não suportado: {other:?}")),
        }
    })
}

fn build_input<T>(
    device: &cpal::Device,
    config: &StreamConfig,
    tx: mpsc::Sender<ProcMsg>,
) -> anyhow::Result<cpal::Stream>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = config.channels as usize;
    let mut resampler = Resampler::new(config.sample_rate, RATE);
    let mut acc: Vec<f32> = Vec::with_capacity(FRAME * 2);
    let stream = device.build_input_stream(
        *config,
        move |data: &[T], _| {
            for frame in data.chunks(channels) {
                let mono =
                    frame.iter().map(|s| s.to_sample::<f32>()).sum::<f32>() / channels as f32;
                resampler.push(mono, &mut acc);
            }
            while acc.len() >= FRAME {
                let chunk: Vec<f32> = acc.drain(..FRAME).collect();
                let _ = tx.send(ProcMsg::Capture(chunk));
            }
        },
        |err| tracing::error!("[Áudio] Erro no microfone: {err}"),
        None,
    )?;
    Ok(stream)
}

// ==================== Processamento da voz ====================

pub enum ProcMsg {
    /// O que está tocando (referência do cancelamento de eco)
    Render(Vec<f32>),
    /// Bloco do microfone
    Capture(Vec<f32>),
    Settings(NoiseSettings),
}

fn to_i16(samples: &[f32]) -> Vec<i16> {
    samples
        .iter()
        .map(|s| (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16)
        .collect()
}

fn create_apm(settings: &NoiseSettings) -> AudioProcessingModule {
    // Como no app antigo: eco sempre; supressão e ganho automático só no modo IA
    let auto = settings.is_auto();
    AudioProcessingModule::new(true, auto, true, auto)
}

/// Thread do processamento: recebe microfone e referência em ordem e entrega a
/// voz pronta (i16, 10 ms) para quem publica no LiveKit. Termina sozinha quando
/// o microfone e o mixer soltam os `Sender`.
pub struct Processor {
    pub tx: mpsc::Sender<ProcMsg>,
}

impl Processor {
    pub fn start(
        settings: NoiseSettings,
        out: tokio::sync::mpsc::UnboundedSender<Vec<i16>>,
    ) -> Self {
        let (tx, rx) = mpsc::channel::<ProcMsg>();
        std::thread::Builder::new()
            .name("concord-voice".into())
            .spawn(move || {
                let mut apm = create_apm(&settings);
                let mut chain = VoiceChain::new(settings);
                let mut voice = vec![0.0f32; FRAME];
                for msg in rx {
                    match msg {
                        ProcMsg::Render(samples) => {
                            let mut data = to_i16(&samples);
                            let _ = apm.process_reverse_stream(&mut data, RATE as i32, 1);
                        }
                        ProcMsg::Capture(samples) => {
                            // O cancelamento de eco precisa do microfone cru: APM primeiro
                            let mut data = to_i16(&samples);
                            let _ = apm.process_stream(&mut data, RATE as i32, 1);
                            voice.clear();
                            voice.extend(data.iter().map(|&s| s as f32 / i16::MAX as f32));
                            chain.process(&mut voice);
                            if out.send(to_i16(&voice)).is_err() {
                                break;
                            }
                        }
                        ProcMsg::Settings(new) => {
                            if new.is_auto() != chain.settings().is_auto() {
                                apm = create_apm(&new);
                            }
                            chain.set_settings(new);
                        }
                    }
                }
            })
            .expect("thread do processador de voz");
        Self { tx }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reamostragem_mantem_a_proporcao() {
        let mut r = Resampler::new(44_100, 48_000);
        let mut out = Vec::new();
        for i in 0..44_100 {
            r.push((i as f32 / 100.0).sin(), &mut out);
        }
        assert!((out.len() as i64 - 48_000).abs() <= 2, "{}", out.len());

        let mut same = Resampler::new(48_000, 48_000);
        let mut out = Vec::new();
        for i in 0..1000 {
            same.push(i as f32, &mut out);
        }
        assert_eq!(out.len(), 999);
        assert_eq!(
            out[..3],
            [0.0, 1.0, 2.0],
            "mesma taxa só atrasa uma amostra"
        );
    }

    #[test]
    fn mixer_espera_encher_aplica_ganho_e_limita_atraso() {
        let mut m = Mixer::default();
        let key = ("ana".to_string(), TrackKind::Voice);
        let mut out = vec![0.0; FRAME];

        m.push(&key, &[0.5; FRAME]);
        m.mix(&mut out);
        assert!(out.iter().all(|&s| s == 0.0), "com 10 ms ainda não toca");

        m.push(&key, &[0.5; FRAME * 2]);
        m.volumes.user.insert("ana".into(), 50);
        m.mix(&mut out);
        assert!(out.iter().all(|&s| (s - 0.25).abs() < 1e-6));

        // Atraso acumulado demais: descarta o mais antigo
        m.push(&key, &vec![0.1; MAX_BUFFER + FRAME]);
        assert_eq!(m.tracks[&key].queue.len(), TRIM_TO);
    }

    #[test]
    fn mixer_toca_efeitos_e_limita_o_pico() {
        let mut m = Mixer::default();
        m.play(vec![0.8; FRAME + 10].into());
        m.play(vec![0.8; 10].into());
        let mut out = vec![0.0; FRAME];
        m.mix(&mut out);
        assert_eq!(out[0], 1.0, "soma limitada em 1.0");
        assert!((out[20] - 0.8).abs() < 1e-6);
        m.mix(&mut out);
        assert!((out[5] - 0.8).abs() < 1e-6 && out[20] == 0.0);
        assert!(m.sounds.is_empty());
    }

    #[test]
    fn referencia_do_eco_sai_em_blocos_de_10ms() {
        let (tx, rx) = mpsc::channel();
        let mut m = Mixer::default();
        m.set_reference(Some(tx));
        let mut out = vec![0.0; 256];
        for _ in 0..4 {
            m.mix(&mut out);
        }
        let blocks: Vec<_> = rx.try_iter().collect();
        assert_eq!(blocks.len(), 2);
        assert!(
            blocks
                .iter()
                .all(|b| matches!(b, ProcMsg::Render(v) if v.len() == FRAME))
        );
    }
}
