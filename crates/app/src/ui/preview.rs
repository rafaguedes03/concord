//! Prévias das telas renderizadas fora da janela (wgpu), salvas como PNG.
//!
//! `cargo test -p concord preview -- --ignored` grava em `target/preview/`
//! (ou em `CONCORD_PREVIEW_DIR`). Ficam ignoradas por padrão porque precisam de GPU
//! (serve o llvmpipe).

use std::{path::PathBuf, time::Duration};

use concord_protocol::{Channel, ChannelType, ChatMessage, MessageSender, User};
use egui_kittest::Harness;

use crate::{
    app::{Concord, Notifier},
    config::Settings,
    state::View,
};

const SIZE: egui::Vec2 = egui::vec2(1280.0, 800.0);

fn user(id: &str, nickname: &str, color: &str, voice: Option<&str>) -> User {
    serde_json::from_value(serde_json::json!({
        "id": id,
        "userId": format!("usr_{id}"),
        "nickname": nickname,
        "avatarColor": color,
        "currentVoiceChannel": voice,
        "currentTextChannel": "chat-geral",
    }))
    .unwrap()
}

fn channel(id: &str, kind: ChannelType) -> Channel {
    Channel {
        id: id.into(),
        name: id.into(),
        kind,
    }
}

fn message(id: &str, from: &User, text: &str, time: &str, image: Option<String>) -> ChatMessage {
    ChatMessage {
        id: id.into(),
        channel_id: "chat-geral".into(),
        sender: MessageSender {
            id: from.id.clone(),
            nickname: from.nickname.clone(),
            avatar_color: from.avatar_color.clone(),
            avatar_url: from.avatar_url.clone(),
        },
        text: text.into(),
        image,
        timestamp: time.into(),
    }
}

/// Imagem de exemplo (degradê) em data URL
fn sample_image() -> String {
    let img = ::image::RgbaImage::from_fn(640, 360, |x, y| {
        ::image::Rgba([(x * 255 / 640) as u8, 40, (y * 255 / 360) as u8, 255])
    });
    let mut png = Vec::new();
    img.write_to(
        &mut std::io::Cursor::new(&mut png),
        ::image::ImageFormat::Png,
    )
    .unwrap();
    use base64::Engine;
    format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(png)
    )
}

fn new_app(rt: &tokio::runtime::Runtime) -> Concord {
    let (notifier, events) = Notifier::new();
    let settings = Settings {
        nickname: String::new(),
        server: "localhost:3002".into(),
        user_id: "usr_k3j9x0a2bq".into(),
        ..Settings::default()
    };
    Concord::new(rt.handle().clone(), settings, notifier, events)
}

/// Servidor cheio: canais, gente na call (falando, mutada, transmitindo) e mensagens
fn populated(rt: &tokio::runtime::Runtime) -> Concord {
    let mut app = new_app(rt);
    let me = user("me", "Gustavo", "#b3004e", Some("geral"));
    let ana = user("ana", "Ana", "#00b3a1", Some("geral"));
    let mut rafa = user("rafa", "Rafa", "#7c3aed", Some("geral"));
    rafa.is_muted = true;
    let mut bia = user("bia", "Bia", "#f59e0b", Some("geral"));
    bia.is_screen_sharing = true;
    let leo = user("leo", "Leo", "#2563eb", Some("jogos"));
    let m = &mut app.model;
    m.connected = true;
    m.channels = vec![
        channel("geral", ChannelType::Voice),
        channel("jogos", ChannelType::Voice),
        channel("chat-geral", ChannelType::Text),
        channel("memes", ChannelType::Text),
    ];
    m.voice_channel = Some(m.channels[0].clone());
    m.text_channel = Some(m.channels[2].clone());
    m.speaking.insert("ana".into());
    m.messages = vec![
        message("1", &ana, "Bora jogar hoje à noite?", "20:41", None),
        message("2", &me, "Bora! Entro na call às 21h.", "20:42", None),
        message(
            "3",
            &bia,
            "Olha o print da partida de ontem",
            "20:44",
            Some(sample_image()),
        ),
    ];
    m.users = vec![me.clone(), ana, rafa, bia, leo];
    m.me = Some(me);
    app.ui.connect_open = false;
    app
}

fn render(name: &str, mut app: Concord) {
    let mut harness = Harness::builder()
        .with_size(SIZE)
        .with_context_setup(super::theme::install)
        .wgpu()
        .build_ui_state(|ui, app: &mut Concord| super::draw(ui, app), {
            app.ui.scroll_chat_to_bottom = true;
            app
        });
    // Alguns quadros para as imagens decodificarem e o layout assentar
    for _ in 0..40 {
        harness.step();
        std::thread::sleep(Duration::from_millis(15));
    }
    let image = harness.render().expect("renderizar");
    let dir = std::env::var_os("CONCORD_PREVIEW_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/preview"));
    std::fs::create_dir_all(&dir).unwrap();
    image.save(dir.join(format!("{name}.png"))).unwrap();
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap()
}

#[test]
#[ignore = "precisa de GPU; gera PNGs"]
fn preview_conectar() {
    let rt = runtime();
    render("conectar", new_app(&rt));
}

#[test]
#[ignore = "precisa de GPU; gera PNGs"]
fn preview_chat() {
    let rt = runtime();
    render("chat", populated(&rt));
}

#[test]
#[ignore = "precisa de GPU; gera PNGs"]
fn preview_chamada() {
    let rt = runtime();
    let mut app = populated(&rt);
    app.model.view = View::Call;
    render("chamada", app);
}

#[test]
#[ignore = "precisa de GPU; gera PNGs"]
fn preview_configuracoes() {
    let rt = runtime();
    let mut app = populated(&rt);
    super::settings::open(&mut app);
    render("configuracoes", app);
}

#[test]
#[ignore = "precisa de GPU; gera PNGs"]
fn preview_criar_canal() {
    let rt = runtime();
    let mut app = populated(&rt);
    app.ui.open_create(ChannelType::Voice);
    render("criar-canal", app);
}

/// Quadro de vídeo de exemplo (degradê com uma faixa clara)
fn fake_frame(
    app: &Concord,
    id: &str,
    kind: crate::media::video::VideoKind,
    w: u32,
    h: u32,
    tint: [u8; 3],
) {
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let band = if (y * 8 / h).is_multiple_of(3) { 50 } else { 0 };
            rgba.extend_from_slice(&[
                (tint[0] as u32 * x / w + band) as u8,
                (tint[1] as u32 * y / h + band) as u8,
                (tint[2] as u32 + band).min(255) as u8,
                255,
            ]);
        }
    }
    app.frames.put(&(id.to_string(), kind), w, h, rgba);
}

fn call_with_video(rt: &tokio::runtime::Runtime) -> Concord {
    use crate::media::video::VideoKind;
    let mut app = populated(rt);
    app.model.view = View::Call;
    app.model.set_my_video(Some(true), None);
    for u in app.model.users.iter_mut() {
        match u.id.as_str() {
            "ana" => u.is_camera_on = true,
            "bia" => u.screen_preset = Some("1080p60".into()),
            _ => {}
        }
    }
    fake_frame(&app, "me", VideoKind::Camera, 640, 360, [200, 60, 120]);
    fake_frame(&app, "ana", VideoKind::Camera, 640, 480, [40, 200, 180]);
    fake_frame(&app, "bia", VideoKind::Screen, 1920, 1080, [230, 160, 40]);
    app
}

#[test]
#[ignore = "precisa de GPU; gera PNGs"]
fn preview_chamada_video() {
    let rt = runtime();
    render("chamada-video", call_with_video(&rt));
}

#[test]
#[ignore = "precisa de GPU; gera PNGs"]
fn preview_chamada_destaque() {
    let rt = runtime();
    let mut app = call_with_video(&rt);
    app.model.watching.insert("bia".into());
    app.ui.focus = Some(super::Focus::Stream("bia".into()));
    render("chamada-destaque", app);
}

#[test]
#[ignore = "precisa de GPU; gera PNGs"]
fn preview_transmitir() {
    use crate::media::video::ScreenSource;
    let rt = runtime();
    let mut app = populated(&rt);
    app.model.view = View::Call;
    let mut picker = super::ScreenPicker::default();
    picker.set_sources(vec![
        ScreenSource {
            id: 1,
            title: "Tela 1".into(),
            is_window: false,
        },
        ScreenSource {
            id: 2,
            title: "Tela 2".into(),
            is_window: false,
        },
        ScreenSource {
            id: 10,
            title: "Firefox".into(),
            is_window: true,
        },
    ]);
    app.ui.screen_picker = Some(picker);
    render("transmitir", app);
}
