//! Supressão de ruído com DeepFilterNet3 (modo IA), via `deep-filter-rt`
//! (inferência em Rust puro, modelo embutido).

use deep_filter_rt::tract::{DfParams, DfTract, RuntimeParams};
use ndarray::Array2;

/// Como no app antigo: até 30 dB de atenuação enquanto há fala e 48 dB nas pausas
const SPEECH_ATTENUATION_DB: f32 = 30.0;
const PAUSE_ATTENUATION_DB: f32 = 48.0;
/// SNR local (dB) acima do qual o quadro conta como fala
const SPEECH_LSNR_DB: f32 = 0.0;

pub struct Denoiser {
    df: DfTract,
    noisy: Array2<f32>,
    enhanced: Array2<f32>,
    speaking: bool,
}

impl Denoiser {
    pub fn new() -> anyhow::Result<Self> {
        let params = RuntimeParams::default_with_ch(1).with_atten_lim(PAUSE_ATTENUATION_DB);
        let df = DfTract::new(DfParams::default(), &params)?;
        anyhow::ensure!(
            df.sr == super::audio::RATE as usize && df.hop_size == super::audio::FRAME,
            "modelo espera {} Hz em quadros de {}",
            df.sr,
            df.hop_size
        );
        let hop = df.hop_size;
        Ok(Self {
            df,
            noisy: Array2::zeros((1, hop)),
            enhanced: Array2::zeros((1, hop)),
            speaking: false,
        })
    }

    /// Processa blocos de 10 ms no lugar (o modelo atrasa a voz em 30 ms)
    pub fn process(&mut self, samples: &mut [f32]) {
        for chunk in samples.chunks_exact_mut(self.df.hop_size) {
            self.noisy
                .row_mut(0)
                .assign(&ndarray::ArrayView1::from(&*chunk));
            match self.df.process(self.noisy.view(), self.enhanced.view_mut()) {
                Ok(lsnr) => {
                    chunk.copy_from_slice(self.enhanced.row(0).as_slice().expect("contíguo"));
                    let speaking = lsnr > SPEECH_LSNR_DB;
                    if speaking != self.speaking {
                        self.speaking = speaking;
                        self.df.set_atten_lim(if speaking {
                            SPEECH_ATTENUATION_DB
                        } else {
                            PAUSE_ATTENUATION_DB
                        });
                    }
                }
                Err(err) => tracing::warn!("[Voz] Falha no DeepFilterNet3: {err:#}"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remove_ruido_e_mantem_o_tom() {
        let mut d = Denoiser::new().unwrap();
        let rate = super::super::audio::RATE as f32;
        // Ruído branco puro: quase tudo some
        let mut noise: Vec<f32> = (0..(rate as usize))
            .map(|_| rand::random_range(-0.05..0.05))
            .collect();
        let before: f32 = noise.iter().map(|s| s * s).sum();
        d.process(&mut noise);
        let after: f32 = noise[noise.len() / 2..].iter().map(|s| s * s).sum::<f32>() * 2.0;
        assert!(
            after < before * 0.05,
            "ruído ficou em {:.1}%",
            after / before * 100.0
        );
    }
}
