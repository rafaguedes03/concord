//! Imagens do chat e avatares: data URLs decodificadas em segundo plano e guardadas
//! como texturas, e o preparo de imagens para envio (mesmo tamanho/qualidade do app antigo).

use std::{
    collections::{HashMap, HashSet},
    hash::{Hash, Hasher},
    io::Cursor,
    sync::mpsc,
};

use base64::Engine;
use image::{DynamicImage, GenericImageView, ImageFormat, imageops::FilterType};

/// Maior lado de uma imagem enviada no chat
const CHAT_MAX_DIM: u32 = 1600;
const CHAT_JPEG_QUALITY: u8 = 82;
/// Avatar: quadrado recortado no centro
const AVATAR_SIZE: u32 = 256;
const AVATAR_JPEG_QUALITY: u8 = 88;
/// Limite de textura (imagens maiores são reduzidas para exibir)
const MAX_TEXTURE_DIM: u32 = 4096;

/// Identifica uma data URL sem passar o texto inteiro pelo hash a cada quadro
pub fn fingerprint(data_url: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    data_url.len().hash(&mut h);
    let b = data_url.as_bytes();
    b[..b.len().min(96)].hash(&mut h);
    b[b.len().saturating_sub(512)..].hash(&mut h);
    h.finish()
}

/// Bytes de uma data URL `data:image/...;base64,...`
pub fn decode_data_url(data_url: &str) -> Option<Vec<u8>> {
    let (header, payload) = data_url.split_once(',')?;
    if !header.starts_with("data:") || !header.ends_with(";base64") {
        return None;
    }
    base64::engine::general_purpose::STANDARD
        .decode(payload.trim())
        .ok()
}

fn to_data_url(img: &DynamicImage, quality: u8) -> anyhow::Result<String> {
    let mut out = Vec::new();
    let rgb = img.to_rgb8();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality).encode_image(&rgb)?;
    Ok(format!(
        "data:image/jpeg;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(out)
    ))
}

/// Imagem do chat: no máximo 1600 px no maior lado, JPEG 82%
pub fn prepare_chat_image(bytes: &[u8]) -> anyhow::Result<String> {
    let img = image::load_from_memory(bytes)?;
    let (w, h) = img.dimensions();
    let img = if w > CHAT_MAX_DIM || h > CHAT_MAX_DIM {
        img.resize(CHAT_MAX_DIM, CHAT_MAX_DIM, FilterType::Triangle)
    } else {
        img
    };
    to_data_url(&img, CHAT_JPEG_QUALITY)
}

/// Imagem da área de transferência (RGBA cru) para o chat
pub fn prepare_chat_image_rgba(width: u32, height: u32, rgba: Vec<u8>) -> anyhow::Result<String> {
    let buf = image::RgbaImage::from_raw(width, height, rgba)
        .ok_or_else(|| anyhow::anyhow!("imagem da área de transferência inválida"))?;
    let mut png = Vec::new();
    DynamicImage::ImageRgba8(buf).write_to(&mut Cursor::new(&mut png), ImageFormat::Png)?;
    prepare_chat_image(&png)
}

/// Foto de perfil: quadrado do centro, 256x256, JPEG 88%
pub fn prepare_avatar(bytes: &[u8]) -> anyhow::Result<String> {
    let img = image::load_from_memory(bytes)?;
    let (w, h) = img.dimensions();
    let side = w.min(h);
    let square = img.crop_imm((w - side) / 2, (h - side) / 2, side, side);
    let avatar = square.resize_exact(AVATAR_SIZE, AVATAR_SIZE, FilterType::Lanczos3);
    to_data_url(&avatar, AVATAR_JPEG_QUALITY)
}

fn decode_for_display(data_url: &str) -> Option<egui::ColorImage> {
    let bytes = decode_data_url(data_url)?;
    let img = image::load_from_memory(&bytes).ok()?;
    let (w, h) = img.dimensions();
    let img = if w > MAX_TEXTURE_DIM || h > MAX_TEXTURE_DIM {
        img.resize(MAX_TEXTURE_DIM, MAX_TEXTURE_DIM, FilterType::Triangle)
    } else {
        img
    };
    let rgba = img.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Some(egui::ColorImage::from_rgba_unmultiplied(
        size,
        rgba.as_raw(),
    ))
}

enum Slot {
    Loading,
    Ready(egui::TextureHandle),
    Failed,
}

/// Texturas das data URLs, decodificadas numa thread à parte
pub struct ImageCache {
    slots: HashMap<u64, Slot>,
    /// Chaves usadas neste quadro (as outras são liberadas aos poucos)
    used: HashSet<u64>,
    tx: mpsc::Sender<(u64, Option<egui::ColorImage>)>,
    rx: mpsc::Receiver<(u64, Option<egui::ColorImage>)>,
}

impl Default for ImageCache {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            slots: HashMap::new(),
            used: HashSet::new(),
            tx,
            rx,
        }
    }
}

impl ImageCache {
    /// Textura da imagem, ou `None` enquanto carrega (ou se for inválida)
    pub fn get(&mut self, ctx: &egui::Context, data_url: &str) -> Option<egui::TextureHandle> {
        let key = fingerprint(data_url);
        self.used.insert(key);
        match self.slots.get(&key) {
            Some(Slot::Ready(tex)) => Some(tex.clone()),
            Some(Slot::Loading | Slot::Failed) => None,
            None => {
                self.slots.insert(key, Slot::Loading);
                let tx = self.tx.clone();
                let ctx = ctx.clone();
                let data = data_url.to_string();
                std::thread::spawn(move || {
                    let _ = tx.send((key, decode_for_display(&data)));
                    ctx.request_repaint();
                });
                None
            }
        }
    }

    /// Recebe as imagens prontas. Chamar uma vez por quadro, antes de desenhar.
    pub fn begin_frame(&mut self, ctx: &egui::Context) {
        while let Ok((key, image)) = self.rx.try_recv() {
            let slot = match image {
                Some(img) => Slot::Ready(ctx.load_texture(
                    format!("img-{key:x}"),
                    img,
                    egui::TextureOptions::LINEAR,
                )),
                None => Slot::Failed,
            };
            self.slots.insert(key, slot);
        }
    }

    /// Libera texturas que não foram usadas no último quadro (ex.: troca de canal)
    pub fn end_frame(&mut self) {
        if self.slots.len() > 256 {
            let used = std::mem::take(&mut self.used);
            self.slots
                .retain(|k, s| used.contains(k) || matches!(s, Slot::Loading));
        } else {
            self.used.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let img = DynamicImage::new_rgb8(w, h);
        let mut out = Vec::new();
        img.write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
            .unwrap();
        out
    }

    fn dims(data_url: &str) -> (u32, u32) {
        image::load_from_memory(&decode_data_url(data_url).unwrap())
            .unwrap()
            .dimensions()
    }

    #[test]
    fn imagem_do_chat_cabe_em_1600() {
        let url = prepare_chat_image(&png(3200, 1000)).unwrap();
        assert!(url.starts_with("data:image/jpeg;base64,"));
        assert_eq!(dims(&url), (1600, 500));
        // Pequena não aumenta
        assert_eq!(
            dims(&prepare_chat_image(&png(300, 200)).unwrap()),
            (300, 200)
        );
    }

    #[test]
    fn avatar_quadrado_256() {
        assert_eq!(dims(&prepare_avatar(&png(800, 600)).unwrap()), (256, 256));
    }

    #[test]
    fn data_url_invalida() {
        assert!(decode_data_url("nada").is_none());
        assert!(decode_data_url("data:text/plain,oi").is_none());
        assert!(prepare_chat_image(b"nao e imagem").is_err());
    }

    #[test]
    fn fingerprint_diferencia() {
        let a = "data:image/png;base64,AAAA".to_string() + &"B".repeat(2000) + "C";
        let b = "data:image/png;base64,AAAA".to_string() + &"B".repeat(2000) + "D";
        assert_ne!(fingerprint(&a), fingerprint(&b));
        assert_eq!(fingerprint(&a), fingerprint(&a.clone()));
    }
}
