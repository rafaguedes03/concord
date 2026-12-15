//! Endereço do servidor (de server/.env, como o app) e, no modo offline, o
//! binário do app embutido (`CONCORD_INSTALLER_PAYLOAD=caminho/concord-windows.exe`).

use std::path::{Path, PathBuf};

const DESCRIPTION: &str = "Instalador do Concord";

fn main() {
    let env_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../server/.env");
    println!("cargo:rerun-if-changed={}", env_path.display());
    println!("cargo:rerun-if-env-changed=CONCORD_DEFAULT_SERVER");
    println!("cargo:rerun-if-env-changed=CONCORD_INSTALLER_PAYLOAD");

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

    // Sem payload, o arquivo fica vazio e o instalador baixa o app do servidor
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("payload.bin");
    match std::env::var_os("CONCORD_INSTALLER_PAYLOAD") {
        Some(src) => {
            println!("cargo:rerun-if-changed={}", Path::new(&src).display());
            std::fs::copy(&src, &out).expect("CONCORD_INSTALLER_PAYLOAD não encontrado");
        }
        None => std::fs::write(&out, []).unwrap(),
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
