//! Rotas HTTP: página de download, `/health` e os arquivos de `/download`.

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::State,
    http::{HeaderValue, StatusCode, header},
    response::{Html, IntoResponse, Response},
    routing::get,
};
use serde_json::json;
use tower_http::{cors::CorsLayer, services::ServeDir};

use crate::App;

const INDEX_HTML: &str = include_str!("../assets/index.html");

pub fn router(app: Arc<App>) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/health", get(health))
        .route("/download/version.json", get(version_json))
        .nest_service("/download", ServeDir::new(app.config.public_dir()))
        .layer(CorsLayer::permissive())
        .with_state(app)
}

/// Página estilizada para os amigos baixarem o instalador pelo navegador
async fn index(State(app): State<Arc<App>>) -> Html<String> {
    Html(INDEX_HTML.replace(
        "{{SERVER_ADDRESS}}",
        &escape_html(&app.config.server_address),
    ))
}

async fn health(State(app): State<Arc<App>>) -> Json<serde_json::Value> {
    let (users, channels) = {
        let state = app.state.lock().expect("estado não envenenado");
        (state.user_count(), state.channels.len())
    };
    Json(json!({
        "status": "online",
        "usersCount": users,
        "channels": channels,
        "timestamp": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
    }))
}

/// Verificação de atualização: sempre lido do disco, sem cache
async fn version_json(State(app): State<Arc<App>>) -> Response {
    match tokio::fs::read(app.config.version_json_path()).await {
        Ok(bytes) => (
            [
                (
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/json; charset=utf-8"),
                ),
                (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
            ],
            bytes,
        )
            .into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
