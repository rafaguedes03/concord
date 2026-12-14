//! Cadeia de processamento da voz (porte do `voiceProcessor.js`):
//! [DeepFilterNet3, modo IA] → passa-alta 85 Hz → calor (lowshelf 220 Hz, +2,5 dB)
//! → presença (peaking 3200 Hz, +2 dB) → compressor → [noise gate, modo manual].
//!
//! Os filtros seguem as fórmulas do `BiquadFilterNode` e o compressor imita o
//! `DynamicsCompressorNode` do Chromium (inclusive o ganho de compensação), para
//! a voz soar igual à do app antigo.

use std::f32::consts::TAU;

use super::NoiseSettings;
use super::audio::RATE;

const SR: f32 = RATE as f32;

/// Biquad (forma direta I) com coeficientes normalizados
#[derive(Clone, Copy, Default)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    x1: f32,
    x2: f32,
    y1: f32,
    y2: f32,
}

impl Biquad {
    fn from(b0: f32, b1: f32, b2: f32, a0: f32, a1: f32, a2: f32) -> Self {
        Self {
            b0: b0 / a0,
            b1: b1 / a0,
            b2: b2 / a0,
            a1: a1 / a0,
            a2: a2 / a0,
            ..Default::default()
        }
    }

    /// `type = 'highpass'` com o Q padrão do Web Audio (1 dB)
    fn highpass(freq: f32) -> Self {
        let w0 = TAU * freq / SR;
        let q = 10f32.powf(1.0 / 20.0);
        let alpha = w0.sin() / (2.0 * q);
        let cos = w0.cos();
        Self::from(
            (1.0 + cos) / 2.0,
            -(1.0 + cos),
            (1.0 + cos) / 2.0,
            1.0 + alpha,
            -2.0 * cos,
            1.0 - alpha,
        )
    }

    /// `type = 'lowshelf'` (inclinação S = 1)
    fn lowshelf(freq: f32, gain_db: f32) -> Self {
        let a = 10f32.powf(gain_db / 40.0);
        let w0 = TAU * freq / SR;
        let alpha = w0.sin() / 2.0 * 2f32.sqrt();
        let cos = w0.cos();
        let k = 2.0 * a.sqrt() * alpha;
        Self::from(
            a * ((a + 1.0) - (a - 1.0) * cos + k),
            2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
            a * ((a + 1.0) - (a - 1.0) * cos - k),
            (a + 1.0) + (a - 1.0) * cos + k,
            -2.0 * ((a - 1.0) + (a + 1.0) * cos),
            (a + 1.0) + (a - 1.0) * cos - k,
        )
    }

    /// `type = 'peaking'`
    fn peaking(freq: f32, q: f32, gain_db: f32) -> Self {
        let a = 10f32.powf(gain_db / 40.0);
        let w0 = TAU * freq / SR;
        let alpha = w0.sin() / (2.0 * q);
        let cos = w0.cos();
        Self::from(
            1.0 + alpha * a,
            -2.0 * cos,
            1.0 - alpha * a,
            1.0 + alpha / a,
            -2.0 * cos,
            1.0 - alpha / a,
        )
    }

    fn process(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.b1 * self.x1 + self.b2 * self.x2
            - self.a1 * self.y1
            - self.a2 * self.y2;
        (self.x2, self.x1) = (self.x1, x);
        (self.y2, self.y1) = (self.y1, y);
        y
    }
}

/// Compressor no estilo do `DynamicsCompressorNode`: limiar -24 dB, joelho 8 dB,
/// razão 3,5, ataque 3 ms, soltura 220 ms
struct Compressor {
    threshold: f32,
    knee: f32,
    ratio: f32,
    attack: f32,
    release: f32,
    makeup: f32,
    /// Redução atual (dB, ≤ 0)
    reduction: f32,
}

impl Compressor {
    fn new() -> Self {
        let mut c = Self {
            threshold: -24.0,
            knee: 8.0,
            ratio: 3.5,
            attack: 1.0 - (-1.0 / (SR * 0.003)).exp(),
            release: 1.0 - (-1.0 / (SR * 0.22)).exp(),
            makeup: 1.0,
            reduction: 0.0,
        };
        // Como o Chromium: compensa (1 / ganho em 0 dBFS) ^ 0,6
        let full_range_db = c.curve(0.0);
        c.makeup = 10f32.powf(-full_range_db * 0.6 / 20.0);
        c
    }

    /// Redução de ganho (dB) para um nível de entrada (dB), com joelho suave
    fn curve(&self, level_db: f32) -> f32 {
        let over = level_db - self.threshold;
        let slope = 1.0 / self.ratio - 1.0;
        if 2.0 * over < -self.knee {
            0.0
        } else if 2.0 * over > self.knee {
            over * slope
        } else {
            slope * (over + self.knee / 2.0).powi(2) / (2.0 * self.knee)
        }
    }

    fn process(&mut self, x: f32) -> f32 {
        let level_db = 20.0 * x.abs().max(1e-6).log10();
        let target = self.curve(level_db);
        let coef = if target < self.reduction {
            self.attack
        } else {
            self.release
        };
        self.reduction += (target - self.reduction) * coef;
        x * 10f32.powf(self.reduction / 20.0) * self.makeup
    }
}

/// Noise gate (porte linha a linha do `GATE_WORKLET_CODE`)
struct Gate {
    envelope: f32,
    gain: f32,
    hold: u32,
    hold_length: u32,
    attack: f32,
    release: f32,
    env_coef: f32,
}

impl Gate {
    fn new() -> Self {
        Self {
            envelope: 0.0,
            gain: 1.0,
            hold: 0,
            hold_length: (SR * 0.3).round() as u32,
            attack: 1.0 - (-1.0 / (SR * 0.005)).exp(),
            release: 1.0 - (-1.0 / (SR * 0.08)).exp(),
            env_coef: 1.0 - (-1.0 / (SR * 0.01)).exp(),
        }
    }

    fn process(&mut self, x: f32, enabled: bool, threshold: f32) -> f32 {
        self.envelope += (x * x - self.envelope) * self.env_coef;
        let mut target = 1.0;
        if enabled {
            if self.envelope.sqrt() >= threshold {
                self.hold = self.hold_length;
            } else if self.hold > 0 {
                self.hold -= 1;
            } else {
                target = 0.0;
            }
        }
        let coef = if target > self.gain {
            self.attack
        } else {
            self.release
        };
        self.gain += (target - self.gain) * coef;
        x * self.gain
    }
}

/// Slider 1–60 % → limiar RMS (1 % = -49 dB, 15 % = -40 dB, 60 % = -30 dB)
pub fn threshold_to_linear(percent: u8) -> f32 {
    0.003 + (percent as f32 / 100.0) * 0.05
}

pub struct VoiceChain {
    settings: NoiseSettings,
    highpass: Biquad,
    warmth: Biquad,
    presence: Biquad,
    compressor: Compressor,
    gate: Gate,
    denoiser: Option<super::denoise::Denoiser>,
}

impl VoiceChain {
    pub fn new(settings: NoiseSettings) -> Self {
        let mut chain = Self {
            settings,
            highpass: Biquad::highpass(85.0),
            warmth: Biquad::lowshelf(220.0, 2.5),
            presence: Biquad::peaking(3200.0, 1.2, 2.0),
            compressor: Compressor::new(),
            gate: Gate::new(),
            denoiser: None,
        };
        chain.update_denoiser();
        chain
    }

    pub fn settings(&self) -> &NoiseSettings {
        &self.settings
    }

    pub fn set_settings(&mut self, settings: NoiseSettings) {
        self.settings = settings;
        self.update_denoiser();
    }

    /// Liga a IA no modo auto (carregar o modelo leva alguns ms) e solta no manual
    fn update_denoiser(&mut self) {
        if self.settings.is_auto() {
            if self.denoiser.is_none() {
                self.denoiser = super::denoise::Denoiser::new()
                    .inspect_err(|err| {
                        tracing::warn!(
                            "[Voz] DeepFilterNet3 indisponível, seguindo só com os filtros: {err:#}"
                        )
                    })
                    .ok();
                if self.denoiser.is_some() {
                    tracing::info!("[Voz] DeepFilterNet3 IA ativado");
                }
            }
        } else if self.denoiser.take().is_some() {
            tracing::info!("[Voz] DeepFilterNet3 desativado (modo Noise Gate manual)");
        }
    }

    /// Processa um bloco (mono, 48 kHz) no lugar
    pub fn process(&mut self, samples: &mut [f32]) {
        if let Some(denoiser) = &mut self.denoiser {
            denoiser.process(samples);
        }
        let gate_on = !self.settings.is_auto() && self.settings.gate_enabled;
        let threshold = threshold_to_linear(self.settings.threshold);
        for s in samples.iter_mut() {
            let mut x = self.highpass.process(*s);
            x = self.warmth.process(x);
            x = self.presence.process(x);
            x = self.compressor.process(x);
            *s = self.gate.process(x, gate_on, threshold);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ganho (dB) de um filtro para um seno de `freq`, em regime permanente
    fn response_db(mut f: Biquad, freq: f32) -> f32 {
        let n = RATE as usize;
        let mut peak = 0.0f32;
        for i in 0..n {
            let y = f.process((TAU * freq * i as f32 / SR).sin());
            if i > n / 2 {
                peak = peak.max(y.abs());
            }
        }
        20.0 * peak.log10()
    }

    #[test]
    fn filtros_tem_a_resposta_esperada() {
        let hp = Biquad::highpass(85.0);
        assert!(response_db(hp, 20.0) < -20.0, "corta subgrave");
        assert!(response_db(hp, 1000.0).abs() < 0.2, "passa a voz");

        let shelf = Biquad::lowshelf(220.0, 2.5);
        assert!((response_db(shelf, 40.0) - 2.5).abs() < 0.3);
        assert!(response_db(shelf, 4000.0).abs() < 0.2);

        let peak = Biquad::peaking(3200.0, 1.2, 2.0);
        assert!((response_db(peak, 3200.0) - 2.0).abs() < 0.1);
        assert!(response_db(peak, 200.0).abs() < 0.2);
    }

    #[test]
    fn compressor_igual_ao_do_chromium() {
        let c = Compressor::new();
        assert_eq!(c.curve(-40.0), 0.0, "abaixo do joelho não mexe");
        // Bem acima: (nível - limiar) * (1/razão - 1)
        assert!((c.curve(-4.0) - (20.0 * (1.0 / 3.5 - 1.0))).abs() < 1e-4);
        // Compensação: ~ +10,3 dB
        let makeup_db = 20.0 * c.makeup.log10();
        assert!((makeup_db - 10.29).abs() < 0.05, "{makeup_db}");
    }

    #[test]
    fn gate_fecha_no_silencio_e_segura_300ms() {
        let mut g = Gate::new();
        let threshold = threshold_to_linear(15);
        // Fala (bem acima do limiar) e depois silêncio quase total
        for i in 0..4800 {
            g.process(0.3 * (i as f32 * 0.1).sin(), true, threshold);
        }
        assert!(g.gain > 0.99);
        for _ in 0..(SR * 0.25) as usize {
            g.process(0.0001, true, threshold);
        }
        assert!(g.gain > 0.99, "ainda no hold");
        for _ in 0..(SR * 0.6) as usize {
            g.process(0.0001, true, threshold);
        }
        assert!(g.gain < 0.01, "fechou: {}", g.gain);

        // Desligado: nunca fecha
        let mut off = Gate::new();
        for _ in 0..RATE {
            off.process(0.0001, false, threshold);
        }
        assert!(off.gain > 0.999);
    }

    #[test]
    fn limiar_do_slider() {
        assert!((threshold_to_linear(1) - 0.0035).abs() < 1e-6);
        assert!((threshold_to_linear(15) - 0.0105).abs() < 1e-6);
        assert!((threshold_to_linear(60) - 0.033).abs() < 1e-6);
    }
}
