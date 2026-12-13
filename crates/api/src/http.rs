//! HTTP API: the same commands as JSON, plus MCP over streamable HTTP at `/mcp`.
//!
//! - `GET  /api` lists the commands with their argument schemas.
//! - `POST /api/{command}` runs one command; the body is its argument object (may be empty).
//! - `POST /api` runs `{"command": ..., ...}` or an array of them, all or nothing.
//! - `GET  /api/render.png` is the full-size render; `/api/preview.jpg?max_width=&show_ids=` a
//!   preview.
//!
//! Add `?preview=true` to a POST to get the preview image back as base64 in the JSON.
//!
//! The server only listens on localhost and refuses requests from web pages (an `Origin` that
//! isn't localhost) or for other host names, so a website can't drive it from the browser.

use std::collections::HashMap;

use axum::body::Bytes;
use axum::extract::{Path, Query, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use base64::Engine;
use serde_json::{Value, json};

use crate::app::{ApiError, ErrorKind, Output};
use crate::{INSTRUCTIONS, Shared, catalog};

fn status(kind: ErrorKind) -> StatusCode {
    match kind {
        ErrorKind::UnknownCommand | ErrorKind::NotFound => StatusCode::NOT_FOUND,
        ErrorKind::BadArguments => StatusCode::BAD_REQUEST,
        ErrorKind::Conflict => StatusCode::CONFLICT,
        ErrorKind::Invalid => StatusCode::UNPROCESSABLE_ENTITY,
        ErrorKind::Failed => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

fn error(e: &ApiError) -> Response {
    (status(e.kind), Json(json!({"error": e.message}))).into_response()
}

async fn blocking<T: Send + 'static>(app: Shared, f: impl FnOnce(&mut crate::App) -> T + Send + 'static) -> Result<T, Response> {
    tokio::task::spawn_blocking(move || {
        let mut app = app.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut app)
    })
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))).into_response())
}

fn parse_body(body: &Bytes) -> Result<Value, Response> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(Value::Null);
    }
    serde_json::from_slice(body).map_err(|e| (StatusCode::BAD_REQUEST, Json(json!({"error": format!("body is not JSON: {e}")}))).into_response())
}

fn wants_preview(q: &HashMap<String, String>) -> bool {
    q.get("preview").is_some_and(|v| v == "true" || v == "1")
}

fn with_preview(out: Output, preview: bool) -> Value {
    let mut v = out.value;
    if preview && let Some(img) = out.image {
        let encoded = json!({"mime": img.mime, "base64": base64::engine::general_purpose::STANDARD.encode(&img.data)});
        match &mut v {
            Value::Object(m) => {
                m.insert("preview".into(), encoded);
            }
            other => *other = json!({"result": other.clone(), "preview": encoded}),
        }
    }
    v
}

async fn list() -> Json<Value> {
    Json(json!({"about": INSTRUCTIONS, "commands": catalog::tools()}))
}

async fn call_one(State(app): State<Shared>, Path(name): Path<String>, Query(q): Query<HashMap<String, String>>, body: Bytes) -> Response {
    let args = match parse_body(&body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let preview = wants_preview(&q);
    match blocking(app, move |a| a.call(&name, args, preview)).await {
        Ok(Ok(out)) => Json(with_preview(out, preview)).into_response(),
        Ok(Err(e)) => error(&e),
        Err(r) => r,
    }
}

async fn call_many(State(app): State<Shared>, Query(q): Query<HashMap<String, String>>, body: Bytes) -> Response {
    let body = match parse_body(&body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let preview = wants_preview(&q);
    match body {
        Value::Array(items) => match blocking(app, move |a| a.call_batch(items, false)).await {
            Ok(Ok(results)) => Json(json!({"results": results})).into_response(),
            Ok(Err((i, e))) => {
                let mut r = error(&e);
                if let Ok(v) = serde_json::to_vec(&json!({"error": e.message, "index": i, "note": "nothing was changed"})) {
                    *r.body_mut() = v.into();
                }
                r
            }
            Err(r) => r,
        },
        item => {
            let split = crate::app::split_command(item);
            match blocking(app, move |a| split.and_then(|(name, args)| a.call(&name, args, preview))).await {
                Ok(Ok(out)) => Json(with_preview(out, preview)).into_response(),
                Ok(Err(e)) => error(&e),
                Err(r) => r,
            }
        }
    }
}

async fn render_png(State(app): State<Shared>) -> Response {
    match blocking(app, |a| a.render_png()).await {
        Ok(Ok(png)) => ([(header::CONTENT_TYPE, "image/png")], png).into_response(),
        Ok(Err(e)) => error(&e),
        Err(r) => r,
    }
}

async fn preview_jpg(State(app): State<Shared>, Query(q): Query<HashMap<String, String>>) -> Response {
    let width = q.get("max_width").and_then(|v| v.parse().ok());
    let ids = q.get("show_ids").is_some_and(|v| v == "true" || v == "1");
    match blocking(app, move |a| a.preview(width, ids)).await {
        Ok(Ok(img)) => ([(header::CONTENT_TYPE, img.mime)], img.data).into_response(),
        Ok(Err(e)) => error(&e),
        Err(r) => r,
    }
}

fn is_local(host: &str) -> bool {
    let name = if let Some(rest) = host.strip_prefix('[') { rest.split(']').next().unwrap_or("") } else { host.split(':').next().unwrap_or("") };
    matches!(name, "localhost" | "127.0.0.1" | "::1")
}

/// Refuses other host names (DNS rebinding) and requests made by web pages on other sites.
async fn guard(headers: HeaderMap, request: Request, next: Next) -> Response {
    let host_ok = headers.get(header::HOST).and_then(|h| h.to_str().ok()).is_some_and(is_local);
    let origin_ok = match headers.get(header::ORIGIN).and_then(|h| h.to_str().ok()) {
        None => true,
        Some(o) => o.split_once("://").is_some_and(|(_, rest)| is_local(rest.split('/').next().unwrap_or(""))),
    };
    if !(host_ok && origin_ok) {
        return (StatusCode::FORBIDDEN, Json(json!({"error": "only local clients may use this server"}))).into_response();
    }
    next.run(request).await
}

/// The `/api` routes (without MCP).
pub fn api_router(app: Shared) -> Router {
    Router::new()
        .route("/api", get(list).post(call_many))
        .route("/api/render.png", get(render_png))
        .route("/api/preview.jpg", get(preview_jpg))
        .route("/api/{name}", axum::routing::post(call_one))
        .with_state(app)
        .layer(middleware::from_fn(guard))
}

/// `/api` plus MCP over streamable HTTP at `/mcp`, both on the same project.
pub fn router(app: Shared) -> Router {
    use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager};
    let server = crate::mcp::Server::new(app.clone());
    let mcp = StreamableHttpService::new(move || Ok(server.clone()), LocalSessionManager::default().into(), StreamableHttpServerConfig::default());
    api_router(app).nest_service("/mcp", mcp)
}

/// Serves until Ctrl+C.
pub async fn serve(app: Shared, port: u16) -> anyhow::Result<()> {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    eprintln!("listening on http://{}  (commands: GET /api, MCP: /mcp)", listener.local_addr()?);
    axum::serve(listener, router(app)).with_graceful_shutdown(async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await?;
    Ok(())
}
