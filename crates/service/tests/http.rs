//! HTTP 层测试：/api/health、/api/invoke 的 ok/data/error 包络。
//! WS 帧格式与事件名契约由 dispatch 测试 + 前端 transport 测试共同覆盖。

use std::path::PathBuf;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use gisdo_service::Backend;
use gisdo_service::http::router;
use gisdo_storage::Database;
use gisdo_worker_client::WorkerSupervisor;
use http_body_util::BodyExt;
use serde_json::Value;
use tower::ServiceExt;

async fn backend() -> Arc<Backend> {
    let database = Database::open_memory().expect("database");
    let workers = Arc::new(WorkerSupervisor::new(Vec::new()));
    let registry = Arc::new(Backend::load_registry().expect("registry"));
    Backend::new(database, workers, registry, PathBuf::from("."))
}

async fn json_body(response: axum::response::Response) -> Value {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn health_reports_version() {
    let app = router(backend().await, None);
    let response = app
        .oneshot(
            Request::builder()
                .uri("/api/health")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let value = json_body(response).await;
    assert_eq!(value["ok"], serde_json::json!(true));
    assert!(value["version"].as_str().is_some());
}

#[tokio::test]
async fn invoke_wraps_dispatch_results() {
    let app = router(backend().await, None);
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/invoke")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"cmd":"get_settings","args":{}}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let value = json_body(response).await;
    assert_eq!(value["ok"], serde_json::json!(true));
    assert_eq!(value["data"]["language"], serde_json::json!("zh"));

    // 命令失败时包络 ok=false，HTTP 仍 200：与 Tauri invoke 的行为对齐，
    // 由前端统一把 error 抛成异常。
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/invoke")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"cmd":"no_such_command","args":{}}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let value = json_body(response).await;
    assert_eq!(value["ok"], serde_json::json!(false));
    assert!(value["error"].as_str().unwrap().contains("未知命令"));
}

#[tokio::test]
async fn static_dir_missing_falls_back_to_hint() {
    let app = router(backend().await, None);
    let response = app
        .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}
