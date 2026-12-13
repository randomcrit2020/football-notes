//! The HTTP API, called in-process (no network).

mod common;

use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use football_notes_api::{App, Config, Shared, http};
use football_notes_vision::runtime::Provider;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

fn app() -> (Shared, std::path::PathBuf) {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("http-{}", std::process::id()));
    let project = common::project(&dir);
    let config = Config { models: dir.join("no-models"), providers: &[Provider::Cpu], preview_width: 320 };
    (Arc::new(Mutex::new(App::new(config))), project)
}

async fn send(app: &Shared, method: &str, uri: &str, body: Option<Value>, host: &str, origin: Option<&str>) -> (StatusCode, Vec<u8>, String) {
    let mut req = Request::builder().method(method).uri(uri).header(header::HOST, host);
    if let Some(o) = origin {
        req = req.header(header::ORIGIN, o);
    }
    let body = match body {
        Some(v) => {
            req = req.header(header::CONTENT_TYPE, "application/json");
            Body::from(v.to_string())
        }
        None => Body::empty(),
    };
    let resp = http::api_router(app.clone()).oneshot(req.body(body).unwrap()).await.unwrap();
    let status = resp.status();
    let ctype = resp.headers().get(header::CONTENT_TYPE).map(|v| v.to_str().unwrap().to_string()).unwrap_or_default();
    (status, resp.into_body().collect().await.unwrap().to_bytes().to_vec(), ctype)
}

async fn post(app: &Shared, uri: &str, body: Value) -> (StatusCode, Value) {
    let (s, b, _) = send(app, "POST", uri, Some(body), "localhost:7878", None).await;
    (s, serde_json::from_slice(&b).unwrap())
}

#[tokio::test]
async fn commands_over_http() {
    let (app, project) = app();
    let (s, b, _) = send(&app, "GET", "/api", None, "127.0.0.1:7878", None).await;
    assert_eq!(s, StatusCode::OK);
    let list: Value = serde_json::from_slice(&b).unwrap();
    assert_eq!(list["commands"].as_array().unwrap().len(), football_notes_api::catalog::tools().len());

    let (s, v) = post(&app, "/api/open_project", json!({"path": project})).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["calibrated"], true);

    let ring = json!({"annotation": {"type": "ellipse", "center": [-30, -10]}});
    let (s, v) = post(&app, "/api/add_annotation?preview=true", ring).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["id"], "e1");
    assert_eq!(v["preview"]["mime"], "image/jpeg");
    assert!(v["preview"]["base64"].as_str().unwrap().len() > 1000);

    // Bad arguments, invalid drawings and unknown commands get distinct statuses.
    let (s, _) = post(&app, "/api/add_annotation", json!({"annotation": {"type": "zone", "points": [[0, 0]]}})).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let (s, v) = post(&app, "/api/add_annotation", json!({"annotation": {"type": "blob"}})).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");
    let (s, _) = post(&app, "/api/nope", json!({})).await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    // A batch is all or nothing.
    let batch = json!([
        {"command": "add_annotation", "annotation": {"type": "arrow", "start": [-30, -10], "end": [-20, -5]}},
        {"command": "delete_annotation", "id": "missing"}
    ]);
    let (s, v) = post(&app, "/api", batch).await;
    assert_eq!(s, StatusCode::NOT_FOUND, "{v}");
    assert_eq!(v["index"], 1);
    let (_, v) = post(&app, "/api/list_annotations", json!(null)).await;
    assert_eq!(v["annotations"].as_array().unwrap().len(), 1, "the batch's first command was rolled back");

    // One command posted to /api, with an empty-bodied undo after it.
    let (s, _) = post(&app, "/api", json!({"command": "set_theme", "theme": "night"})).await;
    assert_eq!(s, StatusCode::OK);
    let (s, b, _) = send(&app, "POST", "/api/undo", None, "localhost", None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(serde_json::from_slice::<Value>(&b).unwrap()["changed"], true);

    let (s, png, ctype) = send(&app, "GET", "/api/render.png", None, "localhost:7878", None).await;
    assert_eq!((s, ctype.as_str()), (StatusCode::OK, "image/png"));
    assert_eq!(&png[1..4], b"PNG");
    let (s, _, ctype) = send(&app, "GET", "/api/preview.jpg?max_width=200", None, "localhost:7878", None).await;
    assert_eq!((s, ctype.as_str()), (StatusCode::OK, "image/jpeg"));

    let (_, v) = post(&app, "/api/pitch_to_pixel", json!({"points": [[-30, -10]]})).await;
    let px = v["points"][0].as_array().unwrap();
    let (_, back) = post(&app, "/api/pixel_to_pitch", json!({"points": [px]})).await;
    assert!((back["points"][0][0].as_f64().unwrap() + 30.0).abs() < 0.05, "{back}");

    let (_, v) = post(&app, "/api/project_info", json!({})).await;
    assert_eq!(v["unsaved_changes"], true);
    let (s, _) = post(&app, "/api/open_project", json!({"path": project})).await;
    assert_eq!(s, StatusCode::CONFLICT, "unsaved changes are not dropped silently");
}

#[tokio::test]
async fn web_pages_and_other_hosts_are_refused() {
    let (app, _) = app();
    let (s, _, _) = send(&app, "GET", "/api", None, "evil.example:7878", None).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _, _) = send(&app, "POST", "/api/clear_annotations", None, "localhost:7878", Some("https://evil.example")).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _, _) = send(&app, "GET", "/api", None, "localhost:7878", Some("http://localhost:3000")).await;
    assert_eq!(s, StatusCode::OK);
}
