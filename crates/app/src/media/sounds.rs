//! Efeitos sonoros sintetizados (porte do `soundEffects.js`).
//!
//! O app antigo montava osciladores e envelopes no Web Audio; aqui a mesma
//! automação (`setValueAtTime`, `linearRampToValueAtTime`,
//! `exponentialRampToValueAtTime`) é renderizada direto em amostras a 48 kHz.

use std::f64::consts::TAU;

use crate::state::Sound;

pub const SAMPLE_RATE: u32 = 48_000;

/// Parâmetro automatizado com a semântica do `AudioParam`
#[derive(Clone, Default)]
struct Param {
    events: Vec<(f64, f64, Ramp)>,
}

#[derive(Clone, Copy, PartialEq)]
enum Ramp {
    Set,
    Linear,
    Exponential,
}

impl Param {
    fn set(mut self, t: f64, v: f64) -> Self {
        self.events.push((t, v, Ramp::Set));
        self
    }
    fn linear(mut self, t: f64, v: f64) -> Self {
        self.events.push((t, v, Ramp::Linear));
        self
    }
    fn exp(mut self, t: f64, v: f64) -> Self {
        self.events.push((t, v, Ramp::Exponential));
        self
    }

    fn at(&self, t: f64) -> f64 {
        let (mut t0, mut v0) = (0.0, self.events.first().map_or(0.0, |e| e.1));
        for &(te, ve, ramp) in &self.events {
            if te <= t {
                (t0, v0) = (te, ve);
                continue;
            }
            let k = ((t - t0) / (te - t0)).clamp(0.0, 1.0);
            return match ramp {
                Ramp::Set => v0,
                Ramp::Linear => v0 + (ve - v0) * k,
                Ramp::Exponential => v0 * (ve / v0).powf(k),
            };
        }
        v0
    }
}

#[derive(Clone, Copy)]
enum Wave {
    Sine,
    Triangle,
}

/// Oscilador com envelope, tocando de `start` a `stop` (segundos)
struct Osc {
    wave: Wave,
    freq: Param,
    gain: Param,
    start: f64,
    stop: f64,
}

fn render_osc(osc: &Osc, out: &mut [f32], master: f64) {
    let sr = SAMPLE_RATE as f64;
    let first = (osc.start * sr) as usize;
    let last = ((osc.stop * sr) as usize).min(out.len());
    let mut phase = 0.0f64;
    for (i, sample) in out.iter_mut().enumerate().take(last).skip(first) {
        let t = i as f64 / sr;
        let value = match osc.wave {
            Wave::Sine => (phase * TAU).sin(),
            // Triângulo a partir da fase [0, 1)
            Wave::Triangle => 1.0 - 4.0 * (phase - 0.5).abs(),
        };
        *sample += (value * osc.gain.at(t) * master) as f32;
        phase = (phase + osc.freq.at(t) / sr).fract();
    }
}

/// Dois tons de seno com troca de nota (entrar/sair da call)
fn two_tone(from: f64, to: f64, peak: f64) -> Vec<Osc> {
    vec![Osc {
        wave: Wave::Sine,
        freq: Param::default().set(0.0, from).set(0.12, to),
        gain: Param::default()
            .set(0.0, 0.001)
            .linear(0.03, peak)
            .set(0.12, peak)
            .exp(0.35, 0.001),
        start: 0.0,
        stop: 0.36,
    }]
}

/// Triângulo curto deslizando de frequência (mutar/desmutar)
fn blip(from: f64, to: f64) -> Vec<Osc> {
    vec![Osc {
        wave: Wave::Triangle,
        freq: Param::default().set(0.0, from).exp(0.1, to),
        gain: Param::default()
            .set(0.0, 0.001)
            .linear(0.02, 0.15)
            .exp(0.12, 0.001),
        start: 0.0,
        stop: 0.13,
    }]
}

/// Arpejo de "alguém começou a transmitir": Dó, Mi, Sol, Dó
fn stream_started() -> Vec<Osc> {
    let notes = [523.25, 659.25, 783.99, 1046.5];
    let mut out = Vec::new();
    for (i, freq) in notes.iter().enumerate() {
        let t = i as f64 * 0.075;
        let decay = if i == notes.len() - 1 { 0.55 } else { 0.22 };
        for (wave, mult, peak) in [(Wave::Triangle, 1.0, 0.12), (Wave::Sine, 2.0, 0.035)] {
            out.push(Osc {
                wave,
                freq: Param::default().set(t, freq * mult),
                gain: Param::default()
                    .set(t, 0.001)
                    .linear(t + 0.012, peak)
                    .exp(t + decay, 0.001),
                start: t,
                stop: t + decay + 0.01,
            });
        }
    }
    out
}

/// Biquad passa-banda (fórmulas do Web Audio / RBJ), frequência variando no tempo
struct Bandpass {
    x1: f64,
    x2: f64,
    y1: f64,
    y2: f64,
}

impl Bandpass {
    fn process(&mut self, x: f64, freq: f64, q: f64) -> f64 {
        let w0 = TAU * freq / SAMPLE_RATE as f64;
        let alpha = w0.sin() / (2.0 * q);
        let cos = w0.cos();
        let a0 = 1.0 + alpha;
        let (b0, b2) = (alpha / a0, -alpha / a0);
        let (a1, a2) = (-2.0 * cos / a0, (1.0 - alpha) / a0);
        let y = b0 * x + b2 * self.x2 - a1 * self.y1 - a2 * self.y2;
        (self.x2, self.x1) = (self.x1, x);
        (self.y2, self.y1) = (self.y1, y);
        y
    }
}

/// Whoosh de ruído filtrado + notas curtas (entrar/sair de uma transmissão)
fn stream_cue(sweep_from: f64, sweep_to: f64, volume: f64, notes: &[(f64, f64, f64)]) -> Vec<f32> {
    let sr = SAMPLE_RATE as f64;
    let len = notes
        .iter()
        .map(|(_, start, _)| start + 0.46)
        .fold(0.22f64, f64::max);
    let mut out = vec![0.0f32; (len * sr).ceil() as usize];

    let noise_len = 0.22;
    let freq = Param::default()
        .set(0.0, sweep_from)
        .exp(noise_len, sweep_to);
    let gain = Param::default()
        .set(0.0, 0.001)
        .linear(0.12, 0.07)
        .exp(noise_len, 0.001);
    let mut filter = Bandpass {
        x1: 0.0,
        x2: 0.0,
        y1: 0.0,
        y2: 0.0,
    };
    for (i, sample) in out.iter_mut().enumerate().take((noise_len * sr) as usize) {
        let t = i as f64 / sr;
        let noise = rand::random_range(-1.0..1.0);
        *sample += (filter.process(noise, freq.at(t), 1.2) * gain.at(t) * volume) as f32;
    }

    for &(freq, start, peak) in notes {
        let osc = Osc {
            wave: Wave::Sine,
            freq: Param::default().set(start, freq),
            gain: Param::default()
                .set(start, 0.001)
                .linear(start + 0.015, peak)
                .exp(start + 0.45, 0.001),
            start,
            stop: start + 0.46,
        };
        render_osc(&osc, &mut out, volume);
    }
    out
}

fn render_oscs(oscs: &[Osc]) -> Vec<f32> {
    let len = oscs.iter().map(|o| o.stop).fold(0.0, f64::max);
    let mut out = vec![0.0f32; (len * SAMPLE_RATE as f64).ceil() as usize];
    for osc in oscs {
        render_osc(osc, &mut out, 1.0);
    }
    out
}

/// Amostras mono a 48 kHz do efeito
pub fn render(sound: Sound) -> Vec<f32> {
    match sound {
        Sound::JoinCall => render_oscs(&two_tone(392.0, 523.25, 0.18)),
        Sound::LeaveCall => render_oscs(&two_tone(523.25, 392.0, 0.16)),
        Sound::Mute | Sound::Deafen => render_oscs(&blip(440.0, 220.0)),
        Sound::Unmute | Sound::Undeafen => render_oscs(&blip(280.0, 560.0)),
        Sound::StreamStarted => render_oscs(&stream_started()),
        Sound::JoinStream => stream_cue(
            400.0,
            3200.0,
            0.9,
            &[
                (659.25, 0.1, 0.13),
                (987.77, 0.19, 0.12),
                (1975.53, 0.19, 0.03),
            ],
        ),
        Sound::LeaveStream => stream_cue(
            3200.0,
            400.0,
            0.75,
            &[(987.77, 0.06, 0.12), (659.25, 0.15, 0.13)],
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automacao_igual_ao_web_audio() {
        let p = Param::default()
            .set(0.0, 0.001)
            .linear(0.03, 0.18)
            .set(0.12, 0.18)
            .exp(0.35, 0.001);
        assert!((p.at(0.0) - 0.001).abs() < 1e-9);
        assert!((p.at(0.015) - 0.0905).abs() < 1e-9, "meio da rampa linear");
        assert!((p.at(0.1) - 0.18).abs() < 1e-9);
        assert!((p.at(0.35) - 0.001).abs() < 1e-9);
        assert!(
            (p.at(1.0) - 0.001).abs() < 1e-9,
            "depois do fim mantém o último valor"
        );
        // Exponencial: no meio é a média geométrica
        let mid = p.at(0.235);
        assert!((mid - (0.18f64 * 0.001).sqrt()).abs() < 1e-6);
    }

    #[test]
    fn todos_os_sons_tem_duracao_e_volume_razoaveis() {
        for sound in [
            Sound::JoinCall,
            Sound::LeaveCall,
            Sound::Mute,
            Sound::Unmute,
            Sound::Deafen,
            Sound::Undeafen,
            Sound::StreamStarted,
            Sound::JoinStream,
            Sound::LeaveStream,
        ] {
            let samples = render(sound);
            let secs = samples.len() as f64 / SAMPLE_RATE as f64;
            assert!((0.1..1.0).contains(&secs), "{sound:?}: {secs}s");
            let peak = samples.iter().fold(0.0f32, |m, s| m.max(s.abs()));
            assert!(peak > 0.05 && peak < 0.5, "{sound:?}: pico {peak}");
            // Termina em silêncio (sem estalo)
            assert!(samples.last().unwrap().abs() < 0.01, "{sound:?}");
        }
    }
}
