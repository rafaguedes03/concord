//! Instalador do Concord para Windows (substitui o installer/Program.cs).
//!
//! Baixa o app do servidor (ou usa o embutido na versão offline), instala em
//! `%LOCALAPPDATA%\Concord` por cima do app Electron antigo, cria os atalhos
//! e abre o Concord.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use anyhow::{Context, bail};
use egui::{Color32, RichText};

const DEFAULT_SERVER: &str = env!("CONCORD_DEFAULT_SERVER");
/// Binário do app embutido (vazio = baixar do servidor)
const PAYLOAD: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/payload.bin"));
const APP_EXE: &str = "Concord.exe";

const BACKGROUND: Color32 = Color32::from_rgb(0x0a, 0x0a, 0x12);
const SURFACE: Color32 = Color32::from_rgb(0x14, 0x14, 0x22);
const PRIMARY: Color32 = Color32::from_rgb(0xff, 0x2d, 0x78);
const SECONDARY: Color32 = Color32::from_rgb(0x00, 0xff, 0xcc);
const MUTED: Color32 = Color32::from_rgb(0xa0, 0x98, 0xb0);
const ERROR: Color32 = Color32::from_rgb(0xff, 0x44, 0x44);

#[derive(Clone, Default)]
struct Status {
    title: String,
    details: String,
    /// None = sem barra (etapa sem progresso conhecido)
    progress: Option<f32>,
    error: Option<String>,
    done: bool,
}

type Shared = Arc<Mutex<Status>>;

/// Argumentos: `--server endereço` e `--import arquivo.json` (repassado ao app)
struct Options {
    server: String,
    import: Option<PathBuf>,
}

fn options() -> Options {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let value = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    Options {
        server: value("--server").unwrap_or_else(|| DEFAULT_SERVER.to_string()),
        import: value("--import").map(PathBuf::from),
    }
}

fn base_url(server: &str) -> String {
    let s = server.trim().trim_end_matches('/');
    if s.starts_with("http://") || s.starts_with("https://") {
        s.to_string()
    } else {
        format!("http://{s}")
    }
}

fn set(status: &Shared, ctx: &egui::Context, f: impl FnOnce(&mut Status)) {
    f(&mut status.lock().unwrap());
    ctx.request_repaint();
}

fn download(url: &str, status: &Shared, ctx: &egui::Context) -> anyhow::Result<Vec<u8>> {
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(None)
        .build()?;
    let mut resp = client
        .get(url)
        .send()
        .with_context(|| format!("conectar em {url}"))?;
    if !resp.status().is_success() {
        bail!("o servidor respondeu {} para {url}", resp.status());
    }
    let total = resp.content_length().unwrap_or(0);
    let mut data = Vec::with_capacity(total as usize);
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = resp.read(&mut buf)?;
        if n == 0 {
            break;
        }
        data.extend_from_slice(&buf[..n]);
        let mb = |b: u64| b as f64 / 1024.0 / 1024.0;
        set(status, ctx, |s| {
            if total > 0 {
                let p = data.len() as f32 / total as f32;
                s.progress = Some(p);
                s.title = format!("Baixando o Concord: {:.0}%", p * 100.0);
                s.details = format!(
                    "{:.1} MB de {:.1} MB baixados...",
                    mb(data.len() as u64),
                    mb(total)
                );
            } else {
                s.details = format!("{:.1} MB baixados...", mb(data.len() as u64));
            }
        });
    }
    if data.is_empty() || (total > 0 && data.len() as u64 != total) {
        bail!("download incompleto");
    }
    Ok(data)
}

fn install_dir() -> anyhow::Result<PathBuf> {
    let dirs = directories::BaseDirs::new().context("pasta do usuário não encontrada")?;
    Ok(dirs.data_local_dir().join("Concord"))
}

/// Fecha o Concord aberto (o app novo ou o Electron antigo), menos este instalador
#[cfg(windows)]
fn close_running_apps() {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let me = std::process::id();
    for name in [APP_EXE, "Discord Clone.exe"] {
        let _ = std::process::Command::new("taskkill")
            .args(["/F", "/IM", name, "/FI", &format!("PID ne {me}")])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    }
    std::thread::sleep(Duration::from_millis(800));
}

#[cfg(not(windows))]
fn close_running_apps() {}

#[cfg(windows)]
fn create_shortcuts(exe: &Path, dir: &Path) -> anyhow::Result<()> {
    let mut places = Vec::new();
    if let Some(user) = directories::UserDirs::new()
        && let Some(desktop) = user.desktop_dir()
    {
        places.push(desktop.join("Concord.lnk"));
    }
    if let Some(base) = directories::BaseDirs::new() {
        let programs = base
            .data_dir()
            .join(r"Microsoft\Windows\Start Menu\Programs");
        let _ = std::fs::create_dir_all(&programs);
        places.push(programs.join("Concord.lnk"));
    }
    for place in places {
        let mut link = mslnk::ShellLink::new(exe)?;
        link.set_working_dir(Some(dir.to_string_lossy().into_owned()));
        link.set_name(Some("Concord - Voz IA & Transmissão".into()));
        link.create_lnk(&place)
            .with_context(|| format!("criar o atalho {}", place.display()))?;
    }
    Ok(())
}

#[cfg(not(windows))]
fn create_shortcuts(_exe: &Path, _dir: &Path) -> anyhow::Result<()> {
    Ok(())
}

fn run(opts: &Options, status: &Shared, ctx: &egui::Context) -> anyhow::Result<()> {
    if !cfg!(windows) {
        bail!("Este instalador é para Windows. No Linux, instale o pacote concord.deb.");
    }
    let base = base_url(&opts.server);
    let app = if PAYLOAD.is_empty() {
        set(status, ctx, |s| {
            s.title = "Conectando ao servidor...".into();
            s.details = format!("Baixando o Concord de {base}...");
        });
        download(&format!("{base}/download/concord-windows.exe"), status, ctx)?
    } else {
        PAYLOAD.to_vec()
    };

    set(status, ctx, |s| {
        s.title = "Instalando o Concord...".into();
        s.details = "Fechando a versão aberta e copiando os arquivos...".into();
        s.progress = None;
    });
    close_running_apps();
    let dir = install_dir()?;
    // Remove o app Electron antigo (ou a versão anterior) por inteiro
    if dir.exists() {
        let _ = std::fs::remove_dir_all(&dir);
    }
    std::fs::create_dir_all(&dir).with_context(|| format!("criar {}", dir.display()))?;
    let exe = dir.join(APP_EXE);
    let mut file =
        std::fs::File::create(&exe).with_context(|| format!("gravar {}", exe.display()))?;
    file.write_all(&app)?;
    drop(file);
    create_shortcuts(&exe, &dir)?;

    set(status, ctx, |s| {
        s.title = "Instalação concluída com sucesso!".into();
        s.details = "Abrindo o Concord agora...".into();
        s.progress = Some(1.0);
    });
    let mut cmd = std::process::Command::new(&exe);
    cmd.current_dir(&dir);
    if let Some(import) = &opts.import {
        cmd.arg("--import").arg(import);
    }
    cmd.spawn().context("abrir o Concord")?;
    std::thread::sleep(Duration::from_millis(1200));
    Ok(())
}

fn start(opts: Arc<Options>, status: Shared, ctx: egui::Context) {
    *status.lock().unwrap() = Status {
        title: "Preparando...".into(),
        ..Default::default()
    };
    std::thread::spawn(move || {
        let result = run(&opts, &status, &ctx);
        set(&status, &ctx, |s| match result {
            Ok(()) => s.done = true,
            Err(err) => s.error = Some(format!("{err:#}")),
        });
    });
}

struct Installer {
    opts: Arc<Options>,
    status: Shared,
}

impl eframe::App for Installer {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let status = self.status.lock().unwrap().clone();
        if status.done {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(BACKGROUND)
                    .inner_margin(egui::Margin::same(24)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(48.0, 48.0), egui::Sense::hover());
                    ui.painter().rect_filled(rect, 12, PRIMARY);
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "C",
                        egui::FontId::proportional(26.0),
                        Color32::WHITE,
                    );
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new("Concord")
                                .size(20.0)
                                .strong()
                                .color(Color32::WHITE),
                        );
                        ui.label(
                            RichText::new(format!(
                                "Voz IA & Transmissão · v{}",
                                env!("CARGO_PKG_VERSION")
                            ))
                            .size(12.0)
                            .color(MUTED),
                        );
                    });
                });
                ui.add_space(20.0);
                egui::Frame::new()
                    .fill(SURFACE)
                    .corner_radius(10)
                    .inner_margin(egui::Margin::same(16))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        match &status.error {
                            Some(err) => {
                                ui.label(
                                    RichText::new("Não foi possível instalar")
                                        .size(14.0)
                                        .strong()
                                        .color(ERROR),
                                );
                                ui.add_space(4.0);
                                ui.label(RichText::new(err).size(12.0).color(MUTED));
                                ui.add_space(10.0);
                                ui.horizontal(|ui| {
                                    if ui.button("Tentar de novo").clicked() {
                                        start(
                                            self.opts.clone(),
                                            self.status.clone(),
                                            ui.ctx().clone(),
                                        );
                                    }
                                    if ui.button("Fechar").clicked() {
                                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                                    }
                                });
                            }
                            None => {
                                ui.label(
                                    RichText::new(&status.title)
                                        .size(14.0)
                                        .strong()
                                        .color(Color32::WHITE),
                                );
                                ui.add_space(8.0);
                                match status.progress {
                                    Some(p) => {
                                        ui.add(
                                            egui::ProgressBar::new(p)
                                                .fill(SECONDARY)
                                                .desired_height(8.0),
                                        );
                                    }
                                    None => {
                                        ui.add(egui::Spinner::new().color(SECONDARY));
                                    }
                                }
                                ui.add_space(6.0);
                                ui.label(RichText::new(&status.details).size(12.0).color(MUTED));
                            }
                        }
                    });
            });
    }
}

fn main() -> eframe::Result<()> {
    let opts = Arc::new(options());
    let status: Shared = Arc::default();
    let viewport = egui::ViewportBuilder::default()
        .with_title("Instalador - Concord")
        .with_inner_size([480.0, 270.0])
        .with_resizable(false)
        .with_maximize_button(false);
    eframe::run_native(
        "Instalador - Concord",
        eframe::NativeOptions {
            viewport,
            ..Default::default()
        },
        Box::new(move |cc| {
            cc.egui_ctx.set_visuals(egui::Visuals::dark());
            start(opts.clone(), status.clone(), cc.egui_ctx.clone());
            Ok(Box::new(Installer { opts, status }))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endereco_vira_url() {
        assert_eq!(base_url("meu.ip:3002"), "http://meu.ip:3002");
        assert_eq!(
            base_url("https://concord.exemplo.com/"),
            "https://concord.exemplo.com"
        );
    }
}
