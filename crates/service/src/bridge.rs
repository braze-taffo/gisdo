//! 事件桥：编排器/Worker 的内部事件 → SQLite 落库 + 广播通道。
//!
//! 消费端落后时跳过丢失的通知继续接收，绝不能退出：
//! 退出会让该编排器的全部事件（含任务完成）从此到不了任何壳。

use std::sync::Arc;

use gisdo_domain::Message;
use gisdo_orchestrator::OrchestratorEvent;
use gisdo_storage::PerformanceMetric;
use tokio::sync::broadcast::error::RecvError;
use uuid::Uuid;

use crate::Backend;

pub fn command_error(error: impl std::fmt::Display) -> String {
    error.to_string()
}

pub(crate) fn bridge_orchestrator_events(
    backend: Arc<Backend>,
    orchestrator: Arc<crate::LiveOrchestrator>,
) {
    let mut events = orchestrator.subscribe();
    // 任务行落库去抖：同一任务同一状态（+计划哈希）只写一次，
    // 事件风暴下不再每事件整行重写 plan_json。
    type SavedMarkerMap = std::collections::HashMap<uuid::Uuid, (String, Option<String>)>;
    let saved_markers: Arc<tokio::sync::Mutex<SavedMarkerMap>> =
        Arc::new(tokio::sync::Mutex::new(SavedMarkerMap::new()));
    tokio::spawn(async move {
        loop {
            let event = match events.recv().await {
                Ok(event) => event,
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => break,
            };
            match &event {
                OrchestratorEvent::StepCompleted { task_id, result } => {
                    if let Err(error) = backend
                        .database
                        .lock()
                        .await
                        .save_step_result(*task_id, result)
                    {
                        tracing::warn!(%error, "step persistence failed");
                    }
                }
                OrchestratorEvent::TaskCompleted {
                    task_id,
                    report,
                    results,
                } => {
                    if let Some(task) = orchestrator.get_task(*task_id).await {
                        let database = backend.database.lock().await;
                        if let Err(error) = database.save_task(&task) {
                            tracing::warn!(%error, "task persistence failed");
                        }
                        // 批量补写步骤结果：Lagged 丢掉的 StepCompleted 在终态补齐，
                        // steps 表不会永久缺行（审查 H4/M7）。
                        if let Err(error) = database.save_step_results(*task_id, results) {
                            tracing::warn!(%error, "step results persistence failed");
                        }
                        if let Some(conversation_id) = task.conversation_id {
                            let message = Message {
                                id: Uuid::new_v4(),
                                conversation_id,
                                role: "assistant".into(),
                                content: report.clone(),
                                created_at: chrono::Utc::now(),
                            };
                            if let Err(error) = database.append_message(&message) {
                                tracing::warn!(%error, "assistant message persistence failed");
                            }
                        }
                    }
                }
                OrchestratorEvent::TaskStatus { task_id, .. }
                | OrchestratorEvent::PlanReady { task_id, .. } => {
                    if let Some(task) = orchestrator.get_task(*task_id).await {
                        let marker = (format!("{:?}", task.status), task.plan_hash.clone());
                        let skip = {
                            let mut saved = saved_markers.lock().await;
                            let unchanged = saved.get(task_id) == Some(&marker);
                            saved.insert(*task_id, marker);
                            unchanged
                        };
                        if !skip {
                            if let Err(error) = backend.database.lock().await.save_task(&task) {
                                tracing::warn!(%error, "task persistence failed");
                            }
                            backend.prune_retired().await;
                        }
                    }
                }
                OrchestratorEvent::TaskFailed {
                    task_id,
                    message,
                    uncertain_outputs,
                } => {
                    if let Some(task) = orchestrator.get_task(*task_id).await {
                        let database = backend.database.lock().await;
                        if let Err(error) = database.save_task(&task) {
                            tracing::warn!(%error, "task persistence failed");
                        }
                        // 失败与 Uncertain 摘要落库，避免刷新或切会话后错误记录消失。
                        if let Some(conversation_id) = task.conversation_id {
                            let mut content = format!("> 任务失败：{message}");
                            if !uncertain_outputs.is_empty() {
                                content.push_str("\n\n**状态不确定的输出路径（请人工检查）：**\n");
                                for output in uncertain_outputs {
                                    content.push_str(&format!("- `{output}`\n"));
                                }
                            }
                            let record = Message {
                                id: Uuid::new_v4(),
                                conversation_id,
                                role: "assistant".into(),
                                content,
                                created_at: chrono::Utc::now(),
                            };
                            if let Err(error) = database.append_message(&record) {
                                tracing::warn!(%error, "failure message persistence failed");
                            }
                        }
                        drop(database);
                        backend.prune_retired().await;
                    }
                }
                OrchestratorEvent::LlmMetric {
                    task_id,
                    phase,
                    metrics,
                } => {
                    let metric = PerformanceMetric {
                        task_id: Some(*task_id),
                        phase: phase.clone(),
                        duration_ms: metrics.elapsed_ms,
                        first_token_ms: metrics.first_token_ms,
                        input_tokens: metrics.usage.input_tokens,
                        output_tokens: metrics.usage.output_tokens,
                        cached_tokens: metrics.usage.cached_tokens,
                    };
                    if let Err(error) = backend.database.lock().await.record_metric(&metric) {
                        tracing::warn!(%error, "LLM metric persistence failed");
                    }
                }
                _ => {}
            }
            let name = event_name(&event);
            let payload = serde_json::to_value(&event).unwrap_or_default();
            backend.publish(name, payload);
        }
    });
}

fn event_name(event: &OrchestratorEvent) -> &'static str {
    match event {
        OrchestratorEvent::TaskStatus { .. } => "task_status",
        OrchestratorEvent::PlanReady { .. } => "plan_ready",
        OrchestratorEvent::TaskQuestion { .. } => "task_question",
        OrchestratorEvent::StepStarted { .. } => "step_started",
        OrchestratorEvent::StepProgress { .. } => "step_progress",
        OrchestratorEvent::StepCompleted { .. } => "step_completed",
        OrchestratorEvent::AssistantToken { .. } => "assistant_token",
        OrchestratorEvent::LogLine { .. } => "log_line",
        OrchestratorEvent::TaskCompleted { .. } => "task_completed",
        OrchestratorEvent::TaskFailed { .. } => "task_failed",
        OrchestratorEvent::LlmMetric { .. } => "llm_metric",
    }
}

/// Worker 状态/日志常驻转发：摊平 status 嵌套，保持 UI 契约
/// `{"runtime":..,"status":"ready","detail":{...}}` 不变。
pub(crate) fn forward_worker_events(backend: Arc<Backend>) {
    let mut statuses = backend.workers.subscribe_status();
    let status_backend = backend.clone();
    tokio::spawn(async move {
        loop {
            let (runtime, status) = match statuses.recv().await {
                Ok(event) => event,
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => break,
            };
            // WorkerStatus 是内部标签枚举；直接塞进 "status" 会形成嵌套对象，
            // 前端拿到的是 {"status":{"pid":..,"status":"ready"}}。摊平成
            // {"status":"ready","detail":{...}} 保持 UI 契约简单。
            let detail = serde_json::to_value(&status).unwrap_or_default();
            let name = detail.get("status").cloned().unwrap_or_default();
            status_backend.publish(
                "worker_status",
                serde_json::json!({"runtime": runtime, "status": name, "detail": detail}),
            );
        }
    });
    let mut events = backend.workers.subscribe_events();
    tokio::spawn(async move {
        loop {
            let event = match events.recv().await {
                Ok(event) => event,
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => break,
            };
            backend.publish("log_line", serde_json::json!({"worker_event": event}));
        }
    });
}
