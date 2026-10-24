//! HTTP/WS 传输：`/api/invoke` RPC、`/api/health`、`/ws` 事件流、可选静态托管。
//!
//! RPC 与桌面 Tauri 命令共用 [`Backend::dispatch`]，事件帧
//! `{"event":..,"payload":..}` 与桌面 emit 的名称和 JSON 一致；
//! 浏览器侧（src/transport.ts）因此无需感知自己连的是哪种壳。

use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::broadcast::error::RecvError;
use tower_http::cors::CorsLayer;
use tower_http::services::{ServeDir, ServeFile};

use crate::Backend;

/// 构建完整服务路由。`static_dir` 给定时托管 Web 前端（SPA 回退到 index.html）。
pub fn router(backend: Arc<Backend>, static_dir: Option<PathBuf>) -> Router {
    let mut router = Router::new()
        .route("/api/health", get(health))
        .route("/api/invoke", post(invoke))
        .route("/ws", get(ws_upgrade))
        .layer(CorsLayer::permissive())
        .with_state(backend);
    if let Some(dir) = static_dir {
        let serve = ServeDir::new(dir.clone()).fallback(ServeFile::new(dir.join("index.html")));
        router = router.fallback_service(serve);
    } else {
        router = router.fallback(get(|| async {
            (
                StatusCode::NOT_FOUND,
                "未配置静态目录（--static <dir>）；API 在 /api/invoke，事件流在 /ws。",
            )
        }));
    }
    router
}

async fn health() -> impl IntoResponse {
    Json(json!({"ok": true, "version": env!("CARGO_PKG_VERSION")}))
}

#[derive(Debug, Deserialize)]
struct InvokeBody {
    cmd: String,
    #[serde(default)]
    args: Value,
}

async fn invoke(
    State(backend): State<Arc<Backend>>,
    Json(body): Json<InvokeBody>,
) -> impl IntoResponse {
    match Backend::dispatch(&backend, &body.cmd, body.args).await {
        Ok(data) => Json(json!({"ok": true, "data": data})),
        Err(error) => Json(json!({"ok": false, "error": error})),
    }
}

async fn ws_upgrade(
    State(backend): State<Arc<Backend>>,
    ws: WebSocketUpgrade,
) -> impl IntoResponse {
    ws.on_upgrade(move |socket| socket_loop(socket, backend))
}

/// 双向循环：广播通道 → 客户端；客户端 → 丢弃（仅用于感知断开）。
/// Lagged 时跳过继续，断开时两个方向任一结束即退出。
async fn socket_loop(socket: WebSocket, backend: Arc<Backend>) {
    let (mut sender, mut receiver) = socket.split();
    let mut events = backend.subscribe();
    let send = async {
        loop {
            match events.recv().await {
                Ok(event) => {
                    let frame = json!({"event": event.name, "payload": event.payload});
                    if sender
                        .send(Message::Text(frame.to_string().into()))
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => break,
            }
        }
    };
    let recv = async { while receiver.next().await.is_some() {} };
    tokio::select! {
        _ = send => {},
        _ = recv => {},
    }
}
