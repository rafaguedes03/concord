//! Servidor Concord real para os testes do app, rodando como em produção:
//! runtime `current_thread` (a ordem dos eventos depende disso).

use concord_server::{build, config::Config};

/// Sobe um servidor numa porta livre e devolve a porta. Vive até o fim do processo.
pub fn spawn() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async move {
            let dir = std::env::temp_dir()
                .join(format!("concord-app-test-{}-{port}", std::process::id()));
            let config = Config::from_env(dir, |k| {
                (k == "LIVEKIT_API_SECRET")
                    .then(|| "segredo-de-teste-com-mais-de-32-caracteres".to_string())
            });
            let (router, _app) = build(config);
            let listener = tokio::net::TcpListener::from_std(listener).unwrap();
            axum::serve(listener, router).await.unwrap();
        });
    });
    port
}
