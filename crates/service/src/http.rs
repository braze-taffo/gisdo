//! HTTP/WS 传输：`/api/invoke` RPC、`/api/health`、`/ws` 事件流、可选静态托管。
//!
//! RPC 与桌面 Tauri 命令共用 [`Backend::dispatch`]，事件帧
//! `{"event":..,"payload":..}` 与桌面 emit 的名称和 JSON 一致；
//! 浏览器侧（src/transport.ts）因此无需感知自己连的是哪种壳。
//!
//! 可选 token 鉴权（`--token`，Pro 插件场景）：`/api/invoke` 要求
//! `Authorization: Bearer <t>`，`/ws` 要求 `?token=<t>`（或同一请求头）；
//! `/api/health` 与静态页面保持开放——页面加载后由 JS 从自身 URL 的
//! `?token=` 取凭据再调 API，与桌面/无 token 开发模式共用同一前端产物。

use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::Request;
use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::{StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::broadcast::error::RecvError;
use tower_http::cors::CorsLayer;
use tower_http::services::{ServeDir, ServeFile};

use crate::Backend;

#[derive(Clone)]
struct HttpState {
    backend: Arc<Backend>,
    token: Option<Arc<String>>,
}

/// 构建完整服务路由。`static_dir` 给定时托管 Web 前端（SPA 回退到 index.html）；
/// `token` 给定时启用 API/WS 鉴权。
pub fn router(backend: Arc<Backend>, static_dir: Option<PathBuf>, token: Option<String>) -> Router {
    let state = HttpState {
        backend,
        token: token.map(Arc::new),
    };
    let mut router = Router::new()
        .route("/api/health", get(health))
        .route("/api/invoke", post(invoke))
        .route("/ws", get(ws_upgrade))
        .layer(middleware::from_fn_with_state(state.clone(), auth))
        .layer(CorsLayer::permissive())
        .with_state(state);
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

/// 仅 `/api/invoke` 与 `/ws` 要求 token；health 与静态页面开放。
async fn auth(State(state): State<HttpState>, request: Request, next: Next) -> Response {
    let required = match state.token.as_deref() {
        Some(token) if matches!(request.uri().path(), "/api/invoke" | "/ws") => token,
        _ => return next.run(request).await,
    };
    let bearer = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .map(str::trim);
    let query = request.uri().query().and_then(|query| {
        query
            .split('&')
            .find_map(|pair| pair.strip_prefix("token="))
            .map(str::trim)
    });
    let allowed = bearer == Some(required) || query == Some(required);
    if allowed {
        next.run(request).await
    } else {
        (
            StatusCode::UNAUTHORIZED,
            Json(json!({"ok": false, "error": "缺少或错误的 token"})),
        )
            .into_response()
    }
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

async fn invoke(State(state): State<HttpState>, Json(body): Json<InvokeBody>) -> impl IntoResponse {
    match Backend::dispatch(&state.backend, &body.cmd, body.args).await {
        Ok(data) => Json(json!({"ok": true, "data": data})),
        Err(error) => Json(json!({"ok": false, "error": error})),
    }
}

async fn ws_upgrade(State(state): State<HttpState>, ws: WebSocketUpgrade) -> impl IntoResponse {
    ws.on_upgrade(move |socket| socket_loop(socket, state.backend))
}

/// 双向循环：广播通道 → 客户端；客户端 → 丢弃（仅用于感知断开）。
/// Lagged 时跳过继续，断开时两个方向任一结束即退出。
async fn socket_loop(socket: WebSocket, backend: Arc<Backend>) {
    let (mut sender, mut receiver) = socket.split();
    let mut events = backend.subscribe();
    // 建连后立即推送一次当前各 Worker 真实状态，避免页面/插件错失启动期状态。
    let initial_frames: Vec<String> = backend
        .workers
        .current_statuses()
        .into_iter()
        .map(|(runtime, status)| {
            let detail = serde_json::to_value(&status).unwrap_or_default();
            let name = detail.get("status").cloned().unwrap_or_default();
            json!({
                "event": "worker_status",
                "payload": {"runtime": runtime, "status": name, "detail": detail}
            })
            .to_string()
        })
        .collect();
    let send = async {
        for frame in initial_frames {
            if sender.send(Message::Text(frame.into())).await.is_err() {
                return;
            }
        }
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
