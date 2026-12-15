//! Texturas dos vídeos da call: só reenvia para a GPU quando chega quadro novo.

use std::collections::HashMap;

use egui::{Color32, ColorImage, CornerRadius, Rect, TextureHandle, TextureOptions, pos2, vec2};

use crate::media::video::{VideoFrames, VideoKey};

#[derive(Default)]
pub struct VideoTextures(HashMap<VideoKey, (TextureHandle, u64)>);

impl VideoTextures {
    /// Textura com o último quadro do vídeo (None se ele não existe mais)
    pub fn get(
        &mut self,
        ctx: &egui::Context,
        frames: &VideoFrames,
        key: &VideoKey,
    ) -> Option<TextureHandle> {
        let seq = self.0.get(key).map_or(0, |(_, s)| *s);
        let fresh = frames.with_newer(key, seq, |f| {
            let image =
                ColorImage::from_rgba_unmultiplied([f.width as usize, f.height as usize], &f.data);
            (image, f.seq)
        });
        match fresh {
            Some((image, seq)) => match self.0.get_mut(key) {
                Some((texture, s)) => {
                    texture.set(image, TextureOptions::LINEAR);
                    *s = seq;
                }
                None => {
                    let name = format!("video-{}-{:?}", key.0, key.1);
                    let texture = ctx.load_texture(name, image, TextureOptions::LINEAR);
                    self.0.insert(key.clone(), (texture, seq));
                }
            },
            None if !frames.has(key) => {
                self.0.remove(key);
                return None;
            }
            None => {}
        }
        self.0.get(key).map(|(t, _)| t.clone())
    }
}

/// Retângulo do vídeo inteiro dentro de `area` (com tarjas), mantendo a proporção
pub fn contain(area: Rect, size: egui::Vec2) -> Rect {
    let scale = (area.width() / size.x).min(area.height() / size.y);
    Rect::from_center_size(area.center(), size * scale)
}

/// Inverte a textura na horizontal (a própria câmera aparece como num espelho)
fn mirrored(uv: Rect, mirror: bool) -> Rect {
    if mirror {
        Rect::from_min_max(pos2(uv.max.x, uv.min.y), pos2(uv.min.x, uv.max.y))
    } else {
        uv
    }
}

/// Desenha o vídeo inteiro, com tarjas pretas (transmissões, destaque)
pub fn paint_contain(ui: &egui::Ui, area: Rect, texture: &TextureHandle, radius: u8, mirror: bool) {
    ui.painter()
        .rect_filled(area, CornerRadius::same(radius), Color32::BLACK);
    let rect = contain(area, texture.resolution_vec2());
    ui.painter().image(
        texture.id(),
        rect,
        mirrored(Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), mirror),
        Color32::WHITE,
    );
}

/// Desenha o vídeo preenchendo `area`, cortando as sobras (câmeras na grade)
pub fn paint_cover(ui: &egui::Ui, area: Rect, texture: &TextureHandle, radius: u8, mirror: bool) {
    let size = texture.resolution_vec2();
    let scale = (area.width() / size.x).max(area.height() / size.y);
    let visible = vec2(
        area.width() / (size.x * scale),
        area.height() / (size.y * scale),
    );
    let min = pos2((1.0 - visible.x) / 2.0, (1.0 - visible.y) / 2.0);
    let uv = mirrored(Rect::from_min_size(min, visible), mirror);
    let shape = egui::epaint::RectShape::filled(area, CornerRadius::same(radius), Color32::WHITE)
        .with_texture(texture.id(), uv);
    ui.painter().add(shape);
}

/// Melhor grade para `n` blocos 16:9 em `area`: devolve (colunas, tamanho do bloco)
pub fn grid(n: usize, area: egui::Vec2, gap: f32, min_width: f32) -> (usize, egui::Vec2) {
    if n == 0 {
        return (1, egui::Vec2::ZERO);
    }
    let mut best = (1, 0.0f32);
    for cols in 1..=n {
        let rows = n.div_ceil(cols);
        let by_width = (area.x - gap * (cols - 1) as f32) / cols as f32;
        let by_height = ((area.y - gap * (rows - 1) as f32) / rows as f32) * 16.0 / 9.0;
        let w = by_width.min(by_height);
        if w > best.1 {
            best = (cols, w);
        }
    }
    // Pouco espaço: blocos de largura mínima e rolagem
    let (mut cols, mut w) = best;
    if w < min_width {
        w = min_width.min(area.x);
        cols = ((area.x + gap) / (w + gap)).floor().max(1.0) as usize;
    }
    (cols, vec2(w, w * 9.0 / 16.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn espelho_inverte_so_na_horizontal() {
        let uv = Rect::from_min_max(pos2(0.1, 0.2), pos2(0.9, 0.8));
        assert_eq!(mirrored(uv, false), uv);
        let m = mirrored(uv, true);
        assert_eq!((m.min.x, m.max.x), (0.9, 0.1));
        assert_eq!((m.min.y, m.max.y), (0.2, 0.8));
    }

    #[test]
    fn grade_escolhe_o_maior_bloco() {
        // 1 bloco ocupa a largura (limitado pela altura)
        let (cols, size) = grid(1, vec2(1600.0, 900.0), 16.0, 200.0);
        assert_eq!(cols, 1);
        assert!((size.x - 1600.0).abs() < 0.5);
        // 4 blocos numa área 16:9 viram 2x2
        assert_eq!(grid(4, vec2(1600.0, 900.0), 16.0, 200.0).0, 2);
        // Área estreita e alta: uma coluna
        assert_eq!(grid(3, vec2(400.0, 1200.0), 16.0, 200.0).0, 1);
        // Muitos blocos em pouco espaço: largura mínima
        let (cols, size) = grid(30, vec2(900.0, 300.0), 16.0, 200.0);
        assert_eq!(size.x, 200.0);
        assert_eq!(cols, 4);
    }

    #[test]
    fn contain_mantem_proporcao() {
        let area = Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 1000.0));
        let r = contain(area, vec2(1920.0, 1080.0));
        assert!((r.width() - 1000.0).abs() < 0.01);
        assert!((r.height() - 562.5).abs() < 0.01);
        assert!((r.center().y - 500.0).abs() < 0.01);
    }
}
