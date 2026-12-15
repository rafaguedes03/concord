//! Atualização automática: baixa o binário novo publicado no servidor
//! (`binaryUrlWindows` / `binaryUrlLinux` do version.json) e troca o executável
//! em uso com `self_replace` (substitui o app.asar + .bat do app Electron).

use std::{
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, anyhow, bail};
use concord_protocol::VersionInfo;
use url::Url;

/// Campo do version.json com o binário deste sistema
pub fn binary_key() -> &'static str {
    if cfg!(windows) {
        "binaryUrlWindows"
    } else {
        "binaryUrlLinux"
    }
}

/// URL absoluta do binário novo (o version.json usa caminhos como `/download/...`)
pub fn binary_url(base: &Url, info: &VersionInfo) -> Option<Url> {
    let path = info.extra.get(binary_key())?.as_str()?.trim();
    if path.is_empty() {
        return None;
    }
    base.join(path).ok()
}

/// Dá para trocar o executável sozinho? Instalado pelo .deb (em /usr) não dá:
/// nesse caso a pessoa baixa o pacote novo pela página.
pub fn can_self_update() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    if cfg!(target_os = "linux") && (exe.starts_with("/usr") || exe.starts_with("/opt")) {
        return false;
    }
    // A pasta do executável precisa aceitar escrita (o binário novo é baixado ao lado)
    let Some(dir) = exe.parent() else {
        return false;
    };
    let probe = dir.join(".concord-update-probe");
    let ok = std::fs::write(&probe, b"").is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}

/// Baixa `url` para `dest`, avisando o progresso (0.0 a 1.0)
pub async fn download(url: Url, dest: &Path, mut progress: impl FnMut(f32)) -> anyhow::Result<()> {
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .build()?;
    let mut resp = client
        .get(url.clone())
        .send()
        .await
        .with_context(|| format!("baixar {url}"))?;
    if !resp.status().is_success() {
        bail!("o servidor respondeu {} para {url}", resp.status());
    }
    let total = resp.content_length().unwrap_or(0);
    let mut file =
        std::fs::File::create(dest).with_context(|| format!("criar {}", dest.display()))?;
    let mut done = 0u64;
    while let Some(chunk) = tokio::time::timeout(Duration::from_secs(30), resp.chunk())
        .await
        .map_err(|_| anyhow!("o download parou de responder"))??
    {
        file.write_all(&chunk)?;
        done += chunk.len() as u64;
        if total > 0 {
            progress(done as f32 / total as f32);
        }
    }
    file.flush()?;
    if done == 0 || (total > 0 && done != total) {
        bail!("download incompleto ({done} de {total} bytes)");
    }
    Ok(())
}

/// Onde o binário novo é baixado (ao lado do atual, para a troca ser um rename)
pub fn staging_path() -> anyhow::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    Ok(exe.with_file_name(if cfg!(windows) {
        "Concord.update.exe"
    } else {
        "concord.update"
    }))
}

/// Troca o executável em uso pelo baixado. Devolve o caminho para reabrir.
pub fn install(staged: &Path) -> anyhow::Result<PathBuf> {
    // Depois da troca, no Linux o current_exe passa a apontar para "(deleted)"
    let exe = std::env::current_exe()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(staged, std::fs::Permissions::from_mode(0o755))?;
    }
    self_replace::self_replace(staged).context("trocar o executável")?;
    let _ = std::fs::remove_file(staged);
    Ok(exe)
}

/// Abre a versão nova; ela espera esta instância fechar antes de assumir
pub fn relaunch(exe: &Path) -> anyhow::Result<()> {
    std::process::Command::new(exe)
        .arg(UPDATED_ARG)
        .spawn()
        .context("abrir a versão nova")?;
    Ok(())
}

/// Passado para a versão nova depois de uma atualização
pub const UPDATED_ARG: &str = "--updated";

#[cfg(test)]
mod tests {
    use super::*;

    fn info(json: serde_json::Value) -> VersionInfo {
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn resolve_o_binario_do_sistema() {
        let base = Url::parse("http://meu.ip:3002").unwrap();
        let v = info(serde_json::json!({
            "version": "2.0.1",
            "binaryUrlWindows": "/download/concord-windows.exe",
            "binaryUrlLinux": "https://cdn.exemplo.com/concord-linux"
        }));
        let url = binary_url(&base, &v).unwrap();
        if cfg!(windows) {
            assert_eq!(
                url.as_str(),
                "http://meu.ip:3002/download/concord-windows.exe"
            );
        } else {
            assert_eq!(url.as_str(), "https://cdn.exemplo.com/concord-linux");
        }
        // version.json antigo (só asar) não tem binário
        assert!(
            binary_url(
                &base,
                &info(serde_json::json!({ "asarUrl": "/download/app.asar" }))
            )
            .is_none()
        );
    }

    #[tokio::test]
    async fn baixa_com_progresso() {
        use axum::{Router, routing::get};
        let payload = vec![7u8; 300_000];
        let body = payload.clone();
        let router = Router::new().route("/download/bin", get(move || async move { body }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

        let dir = std::env::temp_dir().join(format!("concord-update-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("bin");
        let mut last = 0.0;
        let url = Url::parse(&format!("http://127.0.0.1:{port}/download/bin")).unwrap();
        download(url, &dest, |p| last = p).await.unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), payload);
        assert!((last - 1.0).abs() < f32::EPSILON);

        let missing = Url::parse(&format!("http://127.0.0.1:{port}/download/nada")).unwrap();
        assert!(download(missing, &dest, |_| {}).await.is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
