//! Binário do servidor do Concord.

use concord_server::{build, config::Config, livekit};
use tracing_subscriber::EnvFilter;

// current_thread: mantém a ordem dos eventos de cada socket (ver handlers.rs)
#[tokio::main(flavor = "current_thread")]
async fn main() -> std::io::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_target(false)
        .init();

    let config = Config::load();
    let port = config.port;
    let public_url = config.public_url();
    let (router, app) = build(config);

    let listener = tokio::net::TcpListener::bind(("0.0.0.0", port)).await?;
    println!("===============================================");
    println!("  CONCORD - SERVIDOR INICIADO");
    println!("  Porta: {port}");
    println!("  Local: http://localhost:{port}");
    println!("  Público: {public_url}");
    println!("  Rede Local: http://0.0.0.0:{port}");
    println!("  Hospedagem em casa pronta para conexões!");
    println!("===============================================");

    livekit::spawn(&app.config);

    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown_signal())
        .await
}

/// Ctrl-C ou SIGTERM (docker stop). Ao sair, o livekit-server é encerrado junto.
async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
    tracing::info!("Encerrando servidor...");
}
