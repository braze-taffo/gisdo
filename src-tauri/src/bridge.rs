//! 事件转发（薄壳）：Backend 广播 → Tauri emit。
//! 事件名与 payload 和无头服务的 WS 帧完全一致，前端不需要感知壳的种类。

use std::sync::Arc;

use gisdo_service::Backend;
use tauri::{AppHandle, Emitter};
use tokio::sync::broadcast::error::RecvError;

pub fn forward_backend_events(app: AppHandle, backend: Arc<Backend>) {
    tauri::async_runtime::spawn(async move {
        let mut events = backend.subscribe();
        loop {
            match events.recv().await {
                Ok(event) => {
                    let _ = app.emit(event.name, event.payload);
                }
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => break,
            }
        }
    });
}
