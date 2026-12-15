//! Vídeo da call: câmera, transmissão de tela e os quadros recebidos, prontos
//! (RGBA) para virar textura na interface.

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use anyhow::{Context, anyhow};
use futures_util::StreamExt;
use livekit::{
    prelude::RemoteVideoTrack,
    webrtc::{
        desktop_capturer::{
            CaptureError, DesktopCaptureSourceType, DesktopCapturer, DesktopCapturerOptions,
        },
        native::yuv_helper,
        prelude::{I420Buffer, VideoBuffer, VideoFrame, VideoRotation},
        video_source::native::NativeVideoSource,
        video_stream::native::NativeVideoStream,
    },
};

/// Presets de transmissão (os mesmos do app antigo)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamPreset {
    pub key: &'static str,
    pub name: &'static str,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub max_bitrate: u64,
}

pub const STREAM_PRESETS: [StreamPreset; 3] = [
    StreamPreset {
        key: "720p30",
        name: "720p 30 FPS",
        width: 1280,
        height: 720,
        fps: 30,
        max_bitrate: 3_000_000,
    },
    StreamPreset {
        key: "720p60",
        name: "720p 60 FPS",
        width: 1280,
        height: 720,
        fps: 60,
        max_bitrate: 5_000_000,
    },
    StreamPreset {
        key: "1080p60",
        name: "1080p 60 FPS",
        width: 1920,
        height: 1080,
        fps: 60,
        max_bitrate: 8_000_000,
    },
];

pub fn preset(key: &str) -> StreamPreset {
    STREAM_PRESETS
        .iter()
        .copied()
        .find(|p| p.key == key)
        .unwrap_or(STREAM_PRESETS[1])
}

/// Câmera: 720p 30 FPS com simulcast (180p/360p para tiles pequenos)
pub const CAMERA_WIDTH: u32 = 1280;
pub const CAMERA_HEIGHT: u32 = 720;
pub const CAMERA_FPS: u32 = 30;
pub const CAMERA_BITRATE: u64 = 1_700_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VideoKind {
    Camera,
    Screen,
}

pub type VideoKey = (String, VideoKind);

pub struct RgbaFrame {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
    /// Muda a cada quadro novo (a interface só reenvia a textura quando muda)
    pub seq: u64,
}

pub type Repaint = Arc<dyn Fn() + Send + Sync>;

/// Último quadro de cada vídeo (remoto ou prévia local)
#[derive(Clone, Default)]
pub struct VideoFrames(Arc<Mutex<HashMap<VideoKey, RgbaFrame>>>);

impl VideoFrames {
    pub fn put(&self, key: &VideoKey, width: u32, height: u32, data: Vec<u8>) {
        let mut map = self.0.lock().unwrap();
        let seq = map.get(key).map_or(1, |f| f.seq + 1);
        map.insert(
            key.clone(),
            RgbaFrame {
                width,
                height,
                data,
                seq,
            },
        );
    }

    pub fn remove(&self, key: &VideoKey) {
        self.0.lock().unwrap().remove(key);
    }

    pub fn clear(&self) {
        self.0.lock().unwrap().clear();
    }

    pub fn has(&self, key: &VideoKey) -> bool {
        self.0.lock().unwrap().contains_key(key)
    }

    /// Chama `f` com o quadro se ele for mais novo que `seq`
    pub fn with_newer<R>(
        &self,
        key: &VideoKey,
        seq: u64,
        f: impl FnOnce(&RgbaFrame) -> R,
    ) -> Option<R> {
        let map = self.0.lock().unwrap();
        map.get(key).filter(|frame| frame.seq != seq).map(f)
    }
}

fn i420_to_rgba(buffer: &I420Buffer) -> (u32, u32, Vec<u8>) {
    let (w, h) = (buffer.width(), buffer.height());
    let (sy, su, sv) = buffer.strides();
    let (y, u, v) = buffer.data();
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    // No libyuv, "ABGR" é R, G, B, A na memória
    yuv_helper::i420_to_abgr(y, sy, u, su, v, sv, &mut rgba, w * 4, w as i32, h as i32);
    (w, h, rgba)
}

/// Recebe um vídeo remoto e guarda o último quadro até a faixa acabar
pub fn play_remote(
    track: RemoteVideoTrack,
    key: VideoKey,
    frames: VideoFrames,
    repaint: Repaint,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut stream = NativeVideoStream::new(track.rtc_track());
        while let Some(frame) = stream.next().await {
            let i420 = frame.buffer.to_i420();
            let (w, h, rgba) = i420_to_rgba(&i420);
            frames.put(&key, w, h, rgba);
            repaint();
        }
        frames.remove(&key);
        repaint();
    })
}

fn timestamp_us() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_micros() as i64)
        .unwrap_or_default()
}

/// Tamanho que cabe em `max_w`×`max_h` mantendo a proporção (sempre par)
pub fn fit(width: u32, height: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    let scale = (max_w as f64 / width as f64)
        .min(max_h as f64 / height as f64)
        .min(1.0);
    let even = |v: f64| ((v as u32) & !1).max(2);
    (even(width as f64 * scale), even(height as f64 * scale))
}

/// Uma thread de captura (tela ou câmera) que para ao ser descartada
pub struct CaptureThread {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl CaptureThread {
    pub(crate) fn spawn(name: &str, body: impl FnOnce(Arc<AtomicBool>) + Send + 'static) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let thread = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || body(flag))
            .expect("thread de captura");
        Self {
            stop,
            thread: Some(thread),
        }
    }
}

impl Drop for CaptureThread {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

// ==================== Tela ====================

/// Uma tela ou janela que dá para transmitir
#[derive(Debug, Clone, PartialEq)]
pub struct ScreenSource {
    pub id: u64,
    pub title: String,
    pub is_window: bool,
}

/// No Wayland não dá para listar telas: o portal do sistema mostra o seletor dele
pub fn uses_system_picker() -> bool {
    cfg!(target_os = "linux")
        && (std::env::var_os("WAYLAND_DISPLAY").is_some()
            || std::env::var("XDG_SESSION_TYPE").is_ok_and(|t| t == "wayland"))
}

fn list(kind: DesktopCaptureSourceType, is_window: bool) -> Vec<ScreenSource> {
    DesktopCapturer::new(DesktopCapturerOptions::new(kind))
        .map(|c| {
            c.get_source_list()
                .into_iter()
                .map(|s| ScreenSource {
                    id: s.id(),
                    title: s.title(),
                    is_window,
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Telas inteiras e janelas (vazio quando é o portal do sistema que escolhe)
pub fn list_sources() -> Vec<ScreenSource> {
    if uses_system_picker() {
        return Vec::new();
    }
    let mut screens = list(DesktopCaptureSourceType::Screen, false);
    for (i, s) in screens.iter_mut().enumerate() {
        if s.title.trim().is_empty() {
            s.title = format!("Tela {}", i + 1);
        }
    }
    let windows = list(DesktopCaptureSourceType::Window, true)
        .into_iter()
        .filter(|w| !w.title.trim().is_empty() && w.title != "Concord");
    screens.extend(windows);
    screens
}

/// Captura a tela no FPS do preset, reduz ao tamanho máximo e entrega à fonte
/// do LiveKit. `on_end` é chamado se a captura acabar sozinha (ex.: a pessoa
/// parou pelo sistema).
pub fn capture_screen(
    source: Option<ScreenSource>,
    preset: StreamPreset,
    video: NativeVideoSource,
    preview: (VideoFrames, VideoKey, Repaint),
    on_end: impl FnOnce(String) + Send + 'static,
) -> CaptureThread {
    CaptureThread::spawn("concord-screen", move |stop| {
        let kind = match &source {
            Some(s) if s.is_window => DesktopCaptureSourceType::Window,
            Some(_) => DesktopCaptureSourceType::Screen,
            #[cfg(target_os = "linux")]
            None => DesktopCaptureSourceType::Generic,
            #[cfg(not(target_os = "linux"))]
            None => DesktopCaptureSourceType::Screen,
        };
        let mut options = DesktopCapturerOptions::new(kind);
        options.set_include_cursor(true);
        let Some(mut capturer) = DesktopCapturer::new(options) else {
            on_end("o sistema não permitiu capturar a tela".into());
            return;
        };
        let chosen = source.and_then(|s| {
            capturer
                .get_source_list()
                .into_iter()
                .find(|c| c.id() == s.id)
        });

        let ended = Arc::new(Mutex::new(None::<String>));
        let ended_cb = ended.clone();
        let (frames, key, repaint) = preview;
        let mut preview_at = Instant::now();
        capturer.start_capture(chosen, move |result| match result {
            Ok(frame) => {
                let (w, h) = (frame.width() as u32, frame.height() as u32);
                if w < 2 || h < 2 {
                    return;
                }
                let mut full = I420Buffer::new(w, h);
                let (sy, su, sv) = full.strides();
                let (y, u, v) = full.data_mut();
                // DesktopFrame é BGRA na memória ("ARGB" no libyuv)
                yuv_helper::argb_to_i420(
                    frame.data(),
                    frame.stride(),
                    y,
                    sy,
                    u,
                    su,
                    v,
                    sv,
                    w as i32,
                    h as i32,
                );
                let (tw, th) = fit(w, h, preset.width, preset.height);
                let buffer = if (tw, th) == (w, h) {
                    full
                } else {
                    full.scale(tw as i32, th as i32)
                };
                // Prévia local a ~10 FPS (não precisa da taxa cheia)
                if preview_at.elapsed() >= Duration::from_millis(100) {
                    preview_at = Instant::now();
                    let (pw, ph, rgba) = i420_to_rgba(&buffer);
                    frames.put(&key, pw, ph, rgba);
                    repaint();
                }
                video.capture_frame(&VideoFrame {
                    rotation: VideoRotation::VideoRotation0,
                    timestamp_us: timestamp_us(),
                    frame_metadata: None,
                    buffer,
                });
            }
            Err(CaptureError::Permanent) => {
                *ended_cb.lock().unwrap() = Some("a captura da tela foi encerrada".into());
            }
            Err(CaptureError::Temporary) => {}
        });

        let interval = Duration::from_secs_f64(1.0 / preset.fps as f64);
        let mut next = Instant::now();
        while !stop.load(Ordering::Relaxed) {
            capturer.capture_frame();
            if let Some(reason) = ended.lock().unwrap().take() {
                on_end(reason);
                return;
            }
            next += interval;
            let now = Instant::now();
            if next > now {
                std::thread::sleep(next - now);
            } else {
                next = now;
            }
        }
    })
}

// ==================== Câmera ====================

pub fn list_cameras() -> Vec<String> {
    let mut names: Vec<String> = nokhwa::query(nokhwa::utils::ApiBackend::Auto)
        .map(|list| {
            sorted_cameras(list)
                .into_iter()
                .map(|c| c.human_name())
                .collect()
        })
        .unwrap_or_default();
    // No Linux cada câmera aparece duas vezes (/dev/videoN de imagem e de metadados)
    let mut seen = std::collections::HashSet::new();
    names.retain(|n| seen.insert(n.clone()));
    names
}

/// Câmeras em ordem de índice (no Linux o nokhwa as devolve na ordem do diretório)
fn sorted_cameras(mut list: Vec<nokhwa::utils::CameraInfo>) -> Vec<nokhwa::utils::CameraInfo> {
    list.sort_by_key(|c| match c.index() {
        nokhwa::utils::CameraIndex::Index(i) => (0, *i, String::new()),
        nokhwa::utils::CameraIndex::String(s) => (1, 0, s.clone()),
    });
    list
}

fn open_camera(device: Option<&str>) -> anyhow::Result<nokhwa::Camera> {
    use nokhwa::utils::ApiBackend;
    let cameras = sorted_cameras(nokhwa::query(ApiBackend::Auto).context("listar câmeras")?);
    if cameras.is_empty() {
        return Err(anyhow!("nenhuma câmera encontrada"));
    }
    // A escolhida primeiro; o nome se repete nos nós de metadados, que não abrem
    // (sem formato de imagem), então tenta cada nó e fica com o primeiro que funciona
    let (preferred, others): (Vec<_>, Vec<_>) = cameras
        .iter()
        .partition(|c| device.is_none_or(|name| c.human_name() == name));
    let mut last_err = None;
    for info in preferred.into_iter().chain(others) {
        match open_camera_index(info.index()) {
            Ok(camera) => return Ok(camera),
            Err(err) => {
                tracing::debug!("[Câmera] {} ({}): {err:#}", info.human_name(), info.index());
                last_err = Some(err);
            }
        }
    }
    Err(last_err.unwrap_or_else(|| anyhow!("câmera sem formato utilizável")))
        .context("abrir a câmera")
}

fn open_camera_index(index: &nokhwa::utils::CameraIndex) -> anyhow::Result<nokhwa::Camera> {
    use nokhwa::{
        pixel_format::RgbFormat,
        utils::{CameraFormat, FrameFormat, RequestedFormat, RequestedFormatType, Resolution},
    };
    // 720p30 no formato que a câmera tiver (MJPEG primeiro: YUYV em 720p costuma
    // cair para 10 FPS por limite do USB); sem nada parecido, o que ela oferecer
    let wanted = [FrameFormat::MJPEG, FrameFormat::YUYV, FrameFormat::NV12]
        .into_iter()
        .map(|f| {
            RequestedFormatType::Closest(CameraFormat::new(
                Resolution::new(CAMERA_WIDTH, CAMERA_HEIGHT),
                f,
                CAMERA_FPS,
            ))
        })
        .chain([
            RequestedFormatType::HighestResolution(Resolution::new(CAMERA_WIDTH, CAMERA_HEIGHT)),
            RequestedFormatType::None,
        ]);
    let mut last_err = None;
    for kind in wanted {
        let format = RequestedFormat::new::<RgbFormat>(kind);
        match nokhwa::Camera::new(index.clone(), format) {
            Ok(mut camera) => {
                camera.open_stream().context("iniciar a câmera")?;
                return Ok(camera);
            }
            Err(err) => last_err = Some(err),
        }
    }
    Err(last_err
        .map(anyhow::Error::from)
        .unwrap_or_else(|| anyhow!("câmera sem formato utilizável")))
}

/// Lê a câmera e entrega à fonte do LiveKit (e à prévia local)
pub fn capture_camera(
    device: Option<String>,
    video: NativeVideoSource,
    preview: (VideoFrames, VideoKey, Repaint),
    on_ready: impl FnOnce(anyhow::Result<()>) + Send + 'static,
    on_end: impl FnOnce(String) + Send + 'static,
) -> CaptureThread {
    CaptureThread::spawn("concord-camera", move |stop| {
        use nokhwa::pixel_format::RgbFormat;
        let mut camera = match open_camera(device.as_deref()) {
            Ok(c) => {
                on_ready(Ok(()));
                c
            }
            Err(err) => {
                on_ready(Err(err));
                return;
            }
        };
        let (frames, key, repaint) = preview;
        let mut failures = 0;
        while !stop.load(Ordering::Relaxed) {
            let rgb = match camera.frame().and_then(|f| f.decode_image::<RgbFormat>()) {
                Ok(img) => {
                    failures = 0;
                    img
                }
                Err(err) => {
                    failures += 1;
                    // Câmera desconectada ou tomada por outro app
                    if failures > 30 {
                        on_end(format!("a câmera parou de responder ({err})"));
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(30));
                    continue;
                }
            };
            let (w, h) = (rgb.width() & !1, rgb.height() & !1);
            if w < 2 || h < 2 {
                continue;
            }
            let mut rgba = Vec::with_capacity((w * h * 4) as usize);
            for row in 0..h {
                for col in 0..w {
                    let p = rgb.get_pixel(col, row);
                    rgba.extend_from_slice(&[p[0], p[1], p[2], 255]);
                }
            }
            let mut buffer = I420Buffer::new(w, h);
            let (sy, su, sv) = buffer.strides();
            let (y, u, v) = buffer.data_mut();
            yuv_helper::abgr_to_i420(&rgba, w * 4, y, sy, u, su, v, sv, w as i32, h as i32);
            video.capture_frame(&VideoFrame {
                rotation: VideoRotation::VideoRotation0,
                timestamp_us: timestamp_us(),
                frame_metadata: None,
                buffer,
            });
            frames.put(&key, w, h, rgba);
            repaint();
        }
        let _ = camera.stop_stream();
        frames.remove(&key);
        repaint();
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reduz_mantendo_proporcao() {
        assert_eq!(fit(2560, 1440, 1280, 720), (1280, 720));
        assert_eq!(fit(1920, 1080, 1920, 1080), (1920, 1080));
        // Monitor ultrawide: limita pela largura
        assert_eq!(fit(3440, 1440, 1920, 1080), (1920, 802));
        // Menor que o preset: não aumenta
        assert_eq!(fit(1024, 768, 1280, 720), (960, 720));
        assert_eq!(fit(800, 600, 1920, 1080), (800, 600));
    }

    #[test]
    fn presets() {
        assert_eq!(preset("1080p60").max_bitrate, 8_000_000);
        assert_eq!(preset("lixo").key, "720p60");
    }

    #[test]
    fn i420_para_rgba_preserva_cor() {
        // Vermelho puro em BGRA → I420 → RGBA
        let (w, h) = (16u32, 16u32);
        let bgra: Vec<u8> = (0..w * h).flat_map(|_| [0u8, 0, 255, 255]).collect();
        let mut buf = I420Buffer::new(w, h);
        let (sy, su, sv) = buf.strides();
        let (y, u, v) = buf.data_mut();
        yuv_helper::argb_to_i420(&bgra, w * 4, y, sy, u, su, v, sv, w as i32, h as i32);
        let (_, _, rgba) = i420_to_rgba(&buf);
        let px = &rgba[..4];
        assert!(
            px[0] > 230 && px[1] < 30 && px[2] < 30 && px[3] == 255,
            "{px:?}"
        );
    }
}
