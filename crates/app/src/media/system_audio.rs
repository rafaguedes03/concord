//! Áudio do sistema na transmissão de tela. No Windows usa o loopback por
//! processo do WASAPI, excluindo o próprio Concord (quem assiste não ouve a
//! call de volta). Nos outros sistemas não há captura, como no app antigo.

/// Blocos de 10 ms, estéreo intercalado, 48 kHz
pub type Sink = tokio::sync::mpsc::UnboundedSender<Vec<i16>>;

pub const CHANNELS: u32 = 2;

pub fn supported() -> bool {
    cfg!(windows)
}

#[cfg(windows)]
pub use imp::start;

#[cfg(not(windows))]
pub fn start(_sink: Sink) -> anyhow::Result<super::video::CaptureThread> {
    anyhow::bail!("áudio do sistema só está disponível no Windows")
}

#[cfg(windows)]
mod imp {
    use std::{collections::VecDeque, sync::atomic::Ordering};

    use anyhow::{Context, anyhow};
    use wasapi::{AudioClient, Direction, SampleType, StreamMode, WaveFormat, initialize_mta};

    use super::{CHANNELS, Sink};
    use crate::media::{audio::FRAME, video::CaptureThread};

    pub fn start(sink: Sink) -> anyhow::Result<CaptureThread> {
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let thread = CaptureThread::spawn("concord-system-audio", move |stop| {
            let run = || -> anyhow::Result<()> {
                initialize_mta().ok().map_err(|e| anyhow!("COM: {e}"))?;
                let format =
                    WaveFormat::new(32, 32, SampleType::Float, 48_000, CHANNELS as usize, None);
                let block = format.get_blockalign() as usize;
                // Tudo que toca no sistema, menos a árvore de processos do Concord
                let mut client =
                    AudioClient::new_application_loopback_client(std::process::id(), false)
                        .map_err(|e| anyhow!("{e}"))
                        .context("loopback do Windows")?;
                client
                    .initialize_client(
                        &format,
                        Direction::Capture,
                        StreamMode::EventsShared {
                            autoconvert: true,
                            buffer_duration_hns: 0,
                        },
                        None,
                    )
                    .map_err(|e| anyhow!("{e}"))?;
                let event = client.set_get_eventhandle().map_err(|e| anyhow!("{e}"))?;
                let capture = client
                    .get_audiocaptureclient()
                    .map_err(|e| anyhow!("{e}"))?;
                client.start_stream().map_err(|e| anyhow!("{e}"))?;
                let _ = ready_tx.send(Ok(()));

                // 10 ms de quadros estéreo em f32
                let chunk_bytes = FRAME * block;
                let mut queue: VecDeque<u8> = VecDeque::new();
                while !stop.load(Ordering::Relaxed) {
                    // Sem nada tocando o Windows não manda eventos: o timeout só reavalia o `stop`
                    if event.wait_for_event(100).is_err() {
                        continue;
                    }
                    if capture.read_from_device_to_deque(&mut queue).is_err() {
                        break;
                    }
                    while queue.len() >= chunk_bytes {
                        let bytes: Vec<u8> = queue.drain(..chunk_bytes).collect();
                        let samples = bytes
                            .chunks_exact(4)
                            .map(|b| {
                                let s = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
                                (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16
                            })
                            .collect();
                        if sink.send(samples).is_err() {
                            return Ok(());
                        }
                    }
                }
                let _ = client.stop_stream();
                Ok(())
            };
            if let Err(err) = run() {
                tracing::warn!("[Áudio] Captura do sistema falhou: {err:#}");
                let _ = ready_tx.send(Err(err));
            }
        });
        match ready_rx.recv() {
            Ok(Ok(())) => Ok(thread),
            Ok(Err(err)) => Err(err),
            Err(_) => Err(anyhow!("a captura do sistema não iniciou")),
        }
    }
}
