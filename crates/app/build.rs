//! Endereço padrão do servidor embutido no app, lido de server/.env (SERVER_URL + PORT),
//! como o vite.config.js fazia com __SERVER_ADDRESS__.

use std::path::Path;

const DESCRIPTION: &str = "Concord";

fn main() {
    let env_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../server/.env");
    println!("cargo:rerun-if-changed={}", env_path.display());
    println!("cargo:rerun-if-env-changed=CONCORD_DEFAULT_SERVER");

    let address = std::env::var("CONCORD_DEFAULT_SERVER")
        .ok()
        .unwrap_or_else(|| {
            let text = std::fs::read_to_string(&env_path).unwrap_or_default();
            let get = |key: &str| {
                text.lines()
                    .map(str::trim)
                    .filter(|l| !l.starts_with('#'))
                    .filter_map(|l| l.split_once('='))
                    .find(|(k, _)| k.trim() == key)
                    .map(|(_, v)| v.trim().trim_matches('"').to_string())
                    .filter(|v| !v.is_empty())
            };
            let host = get("SERVER_URL").unwrap_or_else(|| "localhost".into());
            let port = get("PORT").unwrap_or_else(|| "3002".into());
            format!("{host}:{port}")
        });
    println!("cargo:rustc-env=CONCORD_DEFAULT_SERVER={address}");

    // O capturador de tela do libwebrtc (portal do Wayland/PipeWire) usa a glib,
    // mas o webrtc-sys só inclui os headers dela
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        for lib in ["gio-2.0", "gobject-2.0", "glib-2.0"] {
            println!("cargo:rustc-link-lib=dylib={lib}");
        }
    }

    // Ícone do executável no Windows (Explorer, barra de tarefas, atalhos)
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let icon = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../build/icon.ico");
        println!("cargo:rerun-if-changed={}", icon.display());
        let mut res = winresource::WindowsResource::new();
        res.set_icon(&icon.to_string_lossy());
        res.set("ProductName", "Concord");
        res.set("FileDescription", DESCRIPTION);
        res.compile().expect("recursos do Windows (ícone)");
    }
}
