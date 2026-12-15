//! `cargo xtask <tarefa>`: substitui o scripts/bump-version.js e os
//! GERAR-ATUALIZACAO.bat / COMPILAR-INSTALADOR*.bat / COMPILAR-INSTALADOR-LINUX.sh.
//!
//! - `bump [versão] [notas]`: versão nova no Cargo.toml e no version.json
//! - `dist [--offline]`: compila e copia para server/public/ o que este sistema gera
//!   (Windows: app + instalador; Linux: app + .deb)
//! - `bridge`: a última versão Electron (1.6.0), que leva quem usa o 1.5.x para o 2.0

mod asar;

use std::{
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, bail};
use serde_json::{Value, json};

/// Versão da ponte: maior que qualquer 1.5.x, para o auto-update antigo baixá-la
const BRIDGE_VERSION: &str = "1.6.0";

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn public() -> PathBuf {
    root().join("server/public")
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("bump") => bump(args.get(1).cloned(), args.get(2).cloned()),
        Some("dist") => dist(args.iter().any(|a| a == "--offline")),
        Some("bridge") => bridge(),
        _ => {
            eprintln!("uso: cargo xtask <bump [versão] [notas] | dist [--offline] | bridge>");
            std::process::exit(2);
        }
    }
}

// ==================== Versão ====================

fn workspace_version(manifest: &str) -> anyhow::Result<String> {
    let section = manifest
        .split("[workspace.package]")
        .nth(1)
        .context("[workspace.package] não encontrado")?;
    let line = section
        .lines()
        .find(|l| l.trim_start().starts_with("version"))
        .context("versão do workspace não encontrada")?;
    Ok(line
        .split('"')
        .nth(1)
        .context("versão malformada")?
        .to_string())
}

fn next_patch(version: &str) -> anyhow::Result<String> {
    let parts: Vec<u32> = version
        .split('.')
        .map(str::parse)
        .collect::<Result<_, _>>()?;
    let [major, minor, patch] = parts[..] else {
        bail!("versão inválida: {version}")
    };
    Ok(format!("{major}.{minor}.{}", patch + 1))
}

fn valid_version(v: &str) -> bool {
    let parts: Vec<_> = v.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}

/// version.json com a versão nova e os binários de cada sistema. Os campos do
/// app Electron continuam lá: os apps 1.5.x baixam a ponte por eles.
fn version_json(current: Value, version: &str, notes: &str) -> Value {
    let mut v = match current {
        Value::Object(map) => map,
        _ => Default::default(),
    };
    v.insert("version".into(), json!(version));
    v.insert("releaseNotes".into(), json!(notes));
    v.insert(
        "binaryUrlWindows".into(),
        json!("/download/concord-windows.exe"),
    );
    v.insert("binaryUrlLinux".into(), json!("/download/concord-linux"));
    v.entry("asarUrl").or_insert(json!("/download/app.asar"));
    v.entry("zipUrl").or_insert(json!("/download/app.zip"));
    Value::Object(v)
}

fn bump(version: Option<String>, notes: Option<String>) -> anyhow::Result<()> {
    let manifest_path = root().join("Cargo.toml");
    let manifest = std::fs::read_to_string(&manifest_path)?;
    let current = workspace_version(&manifest)?;
    let next = match version.or_else(|| std::env::var("UPDATE_VERSION").ok()) {
        Some(v) if !v.trim().is_empty() => v.trim().to_string(),
        _ => next_patch(&current)?,
    };
    if !valid_version(&next) {
        bail!("Versão inválida: \"{next}\" (use o formato 1.2.3)");
    }
    let notes = notes
        .or_else(|| std::env::var("UPDATE_NOTES").ok())
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| format!("Concord v{next}"));

    let updated = manifest.replacen(
        &format!("[workspace.package]\nversion = \"{current}\""),
        &format!("[workspace.package]\nversion = \"{next}\""),
        1,
    );
    if updated == manifest {
        bail!("não consegui trocar a versão no Cargo.toml");
    }
    std::fs::write(&manifest_path, updated)?;

    let json_path = public().join("version.json");
    let current_json = std::fs::read_to_string(&json_path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    let text = serde_json::to_string_pretty(&version_json(current_json, &next, &notes))? + "\n";
    std::fs::write(&json_path, text)?;

    println!("Versão: {current} -> {next}");
    println!("Notas: {notes}");
    Ok(())
}

// ==================== Empacotamento ====================

fn cargo(args: &[&str], envs: &[(&str, &Path)]) -> anyhow::Result<()> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let mut cmd = Command::new(cargo);
    cmd.args(args).current_dir(root());
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let status = cmd.status().context("rodar o cargo")?;
    if !status.success() {
        bail!("cargo {} falhou", args.join(" "));
    }
    Ok(())
}

fn copy(from: &Path, to: &Path) -> anyhow::Result<()> {
    std::fs::copy(from, to)
        .with_context(|| format!("copiar {} para {}", from.display(), to.display()))?;
    println!("  {}", to.strip_prefix(root()).unwrap_or(to).display());
    Ok(())
}

fn dist(offline: bool) -> anyhow::Result<()> {
    println!("[1/2] Compilando app e servidor (release)...");
    cargo(
        &[
            "build",
            "--release",
            "-p",
            "concord",
            "-p",
            "concord-server",
        ],
        &[],
    )?;
    let release = root().join("target/release");
    let out = public();
    std::fs::create_dir_all(&out)?;

    println!("[2/2] Gerando os arquivos de download...");
    if cfg!(windows) {
        let app = release.join("concord.exe");
        copy(&app, &out.join("concord-windows.exe"))?;
        let mut envs: Vec<(&str, &Path)> = Vec::new();
        if offline {
            envs.push(("CONCORD_INSTALLER_PAYLOAD", &app));
        }
        cargo(&["build", "--release", "-p", "concord-installer"], &envs)?;
        copy(
            &release.join("concord-installer.exe"),
            &out.join("concord.exe"),
        )?;
        copy(
            &release.join("concord-server.exe"),
            &root().join("server/concord-server.exe"),
        )?;
    } else if cfg!(target_os = "linux") {
        let app = release.join("concord");
        copy(&app, &out.join("concord-linux"))?;
        let deb = deb(&app)?;
        copy(&deb, &out.join("concord.deb"))?;
    } else {
        bail!("empacotamento só para Windows e Linux");
    }
    println!("\nPronto. Envie server/public/ (version.json + binários) para o servidor.");
    Ok(())
}

/// Pacote .deb com o binário, o atalho do menu e o ícone (via dpkg-deb)
fn deb(app: &Path) -> anyhow::Result<PathBuf> {
    let manifest = std::fs::read_to_string(root().join("Cargo.toml"))?;
    let version = workspace_version(&manifest)?;
    let stage = root().join("target/deb/concord");
    let _ = std::fs::remove_dir_all(&stage);
    for dir in [
        "DEBIAN",
        "usr/bin",
        "usr/share/applications",
        "usr/share/icons/hicolor/512x512/apps",
    ] {
        std::fs::create_dir_all(stage.join(dir))?;
    }
    std::fs::copy(app, stage.join("usr/bin/concord"))?;
    std::fs::copy(
        root().join("crates/app/assets/icon.png"),
        stage.join("usr/share/icons/hicolor/512x512/apps/concord.png"),
    )?;
    std::fs::write(
        stage.join("usr/share/applications/concord.desktop"),
        "[Desktop Entry]\nName=Concord\nComment=Chamadas de voz, compartilhamento de tela e chat\n\
         Exec=concord\nIcon=concord\nTerminal=false\nType=Application\nCategories=Network;\n\
         StartupWMClass=concord\n",
    )?;
    let size_kb = std::fs::metadata(app)?.len() / 1024;
    std::fs::write(
        stage.join("DEBIAN/control"),
        format!(
            "Package: concord\nVersion: {version}\nSection: net\nPriority: optional\nArchitecture: amd64\n\
             Maintainer: Gustavo Amaro\nInstalled-Size: {size_kb}\n\
             Depends: libc6, libgcc-s1, libasound2t64 | libasound2, libglib2.0-0t64 | libglib2.0-0, libxkbcommon0, libgbm1, libdrm2, libvulkan1 | libegl1\n\
             Recommends: xdg-desktop-portal, libpipewire-0.3-0t64 | libpipewire-0.3-0\n\
             Description: Chamadas de voz, compartilhamento de tela e chat\n \
             Concord nativo: voz com supressão de ruído por IA, transmissão de tela\n \
             e câmera, chat com imagens.\n"
        ),
    )?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(
            stage.join("usr/bin/concord"),
            std::fs::Permissions::from_mode(0o755),
        )?;
    }
    let deb = root().join(format!("target/deb/concord_{version}_amd64.deb"));
    let status = Command::new("dpkg-deb")
        .args(["--build", "--root-owner-group"])
        .arg(&stage)
        .arg(&deb)
        .status()
        .context("dpkg-deb não encontrado")?;
    if !status.success() {
        bail!("dpkg-deb falhou");
    }
    Ok(deb)
}

// ==================== Ponte 1.6.0 ====================

/// Empacota bridge/ como app.asar: o app Electron 1.5.x baixa pelo auto-update
/// dele, e a ponte instala o Concord 2.0 levando o apelido e as preferências.
fn bridge() -> anyhow::Result<()> {
    let dir = root().join("bridge");
    let server = default_server();
    let mut files = Vec::new();
    for name in ["package.json", "main.js", "preload.js", "dist/index.html"] {
        let mut data = std::fs::read_to_string(dir.join(name))
            .with_context(|| format!("ler bridge/{name}"))?;
        data = data
            .replace("__SERVER_ADDRESS__", &server)
            .replace("__BRIDGE_VERSION__", BRIDGE_VERSION);
        files.push((name.to_string(), data.into_bytes()));
    }
    let asar = asar::pack(&files);
    let out = public().join("app.asar");
    std::fs::write(&out, asar)?;
    println!(
        "Ponte {BRIDGE_VERSION} gerada em {} (servidor padrão {server})",
        out.display()
    );
    Ok(())
}

/// Mesmo endereço padrão embutido no app (server/.env)
fn default_server() -> String {
    if let Ok(s) = std::env::var("CONCORD_DEFAULT_SERVER") {
        return s;
    }
    let text = std::fs::read_to_string(root().join("server/.env")).unwrap_or_default();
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versoes() {
        let manifest = "[workspace]\nmembers = []\n\n[workspace.package]\nversion = \"2.0.3\"\nedition = \"2024\"\n";
        assert_eq!(workspace_version(manifest).unwrap(), "2.0.3");
        assert_eq!(next_patch("2.0.3").unwrap(), "2.0.4");
        assert!(valid_version("2.1.0"));
        assert!(!valid_version("2.1"));
        assert!(!valid_version("2.x.0"));
    }

    #[test]
    fn version_json_mantem_os_campos_do_electron() {
        let old = json!({
            "version": "1.5.8",
            "releaseNotes": "antiga",
            "asarUrl": "/download/app.asar",
            "zipUrl": "/download/app.zip"
        });
        let v = version_json(old, "2.0.0", "Concord nativo");
        assert_eq!(v["version"], "2.0.0");
        assert_eq!(v["releaseNotes"], "Concord nativo");
        assert_eq!(v["asarUrl"], "/download/app.asar");
        assert_eq!(v["binaryUrlWindows"], "/download/concord-windows.exe");
        assert_eq!(v["binaryUrlLinux"], "/download/concord-linux");
    }
}
