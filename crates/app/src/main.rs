//! Concord: chamadas de voz, transmissão de tela e chat (app nativo).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod config;
mod images;
mod instance;
mod media;
mod net;
mod platform;
mod state;
#[cfg(test)]
mod test_server;
mod tray;
mod ui;
mod update;

use app::{Concord, Notifier};
use tracing_subscriber::EnvFilter;

const ICON_PNG: &[u8] = include_bytes!("../assets/icon.png");

fn main() -> eframe::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,wgpu=warn")),
        )
        .with_target(false)
        .init();

    let args: Vec<String> = std::env::args().skip(1).collect();
    let updated = args.iter().any(|a| a == update::UPDATED_ARG);
    // Preferências do app Electron, entregues pela ponte 1.6.0 via instalador
    let import = args
        .iter()
        .position(|a| a == "--import")
        .and_then(|i| args.get(i + 1))
        .map(std::path::PathBuf::from);

    let (notifier, events) = Notifier::new();
    if !instance::acquire(&notifier, updated) {
        tracing::info!("O Concord já está aberto; trazendo a janela para frente.");
        return Ok(());
    }

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .thread_name("concord-rt")
        .build()
        .expect("runtime tokio");

    let mut settings = config::Settings::load();
    if let Some(path) = import {
        if let Some(storage) = std::fs::read_to_string(&path).ok().and_then(|t| {
            serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&t).ok()
        }) && settings.import_legacy(&storage)
        {
            tracing::info!("Preferências do Concord 1.x importadas");
            settings.save();
        }
        let _ = std::fs::remove_file(path);
    }
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Concord")
        .with_app_id("concord")
        .with_inner_size([1280.0, 800.0])
        .with_min_inner_size([940.0, 600.0])
        .with_decorations(false)
        .with_transparent(false);
    if let Some((rgba, width, height)) = tray::icon_rgba(ICON_PNG) {
        viewport = viewport.with_icon(egui::IconData {
            rgba,
            width,
            height,
        });
    }
    let options = eframe::NativeOptions {
        viewport,
        // Mantém o app rodando com a janela escondida na bandeja
        run_and_return: false,
        ..Default::default()
    };

    let rt = runtime.handle().clone();
    eframe::run_native(
        "Concord",
        options,
        Box::new(move |cc| {
            ui::theme::install(&cc.egui_ctx);
            notifier.set_context(&cc.egui_ctx);
            let tray = tray::create(&notifier);
            Ok(Box::new(ui::ConcordUi::new(
                Concord::new(rt, settings, notifier, events),
                tray,
            )))
        }),
    )
}
