//! 应用共享状态与编排器生命周期。
//!
//! 保存设置会整体重建编排器；仍在执行任务的旧实例转入 `retired`，
//! 命令按 [当前]+retired 的顺序路由，在飞任务的确认/取消不会失效。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gisdo_domain::Settings;
use gisdo_llm::{LlmClient, LlmConfig};
use gisdo_orchestrator::{LlmPlanner, Orchestrator};
use gisdo_safety::ToolRegistry;
use gisdo_storage::{CredentialStore, Database, WindowsCredentialStore};
use gisdo_worker_client::{WorkerConfig, WorkerSupervisor, configured_worker};
use std::time::Duration;
use tauri::AppHandle;
use tokio::sync::{Mutex, RwLock};

use crate::bridge::bridge_orchestrator_events;
use crate::commands::command_error;

pub type LiveOrchestrator = Orchestrator<LlmPlanner, WorkerSupervisor, LlmClient>;

pub struct AppState {
    pub database: Mutex<Database>,
    pub workers: Arc<WorkerSupervisor>,
    pub orchestrator: RwLock<Option<Arc<LiveOrchestrator>>>,
    /// 保存设置重建编排器时仍在运行任务的旧实例；命令按 [当前]+retired 查找，
    /// 避免在飞任务的确认/取消/提问在重建后变成 TaskNotFound。
    pub retired: Mutex<Vec<Arc<LiveOrchestrator>>>,
    pub registry: Arc<ToolRegistry>,
    pub app_root: PathBuf,
}

/// 当前编排器在前、retired 在后的候选列表；命令逐个尝试，
/// TaskNotFound 时继续找，其余错误立即返回。
pub async fn live_orchestrators(state: &AppState) -> Vec<Arc<LiveOrchestrator>> {
    let mut candidates: Vec<Arc<LiveOrchestrator>> = state
        .orchestrator
        .read()
        .await
        .clone()
        .into_iter()
        .collect();
    candidates.extend(state.retired.lock().await.iter().cloned());
    candidates
}

/// retired 中已无活跃任务的实例可以释放（其事件桥随 Arc 一起结束）。
pub async fn prune_retired(state: &AppState) {
    let mut retired = state.retired.lock().await;
    let mut keep = Vec::new();
    for orchestrator in retired.drain(..) {
        if orchestrator.has_active_tasks().await {
            keep.push(orchestrator);
        }
    }
    *retired = keep;
}

pub(crate) fn worker_configs(settings: &Settings, app_root: &Path) -> Vec<WorkerConfig> {
    let request_timeout = Duration::from_secs(settings.worker_timeout_seconds.clamp(60, 86_400));
    let mut configs = Vec::new();
    if !settings.modern_python.is_empty() {
        let mut config = configured_worker(
            gisdo_domain::RuntimeKind::Pro,
            Path::new(&settings.modern_python),
            app_root,
        );
        config.request_timeout = request_timeout;
        configs.push(config);
    }
    if !settings.arcmap_python.is_empty() {
        let mut config = configured_worker(
            gisdo_domain::RuntimeKind::Arcmap,
            Path::new(&settings.arcmap_python),
            app_root,
        );
        config.request_timeout = request_timeout;
        configs.push(config);
    }
    configs
}

pub(crate) async fn rebuild_orchestrator(
    app: &AppHandle,
    state: &AppState,
    settings: &Settings,
) -> Result<(), String> {
    if !settings.ai_enabled {
        let previous = state.orchestrator.write().await.take();
        if let Some(old) = previous
            && old.has_active_tasks().await
        {
            state.retired.lock().await.push(old);
        }
        return Ok(());
    }
    let reference = settings
        .ai_credential_ref
        .as_deref()
        .ok_or_else(|| "未配置 API Key 凭据引用".to_owned())?;
    let api_key = WindowsCredentialStore
        .get(reference)
        .map_err(command_error)?
        .ok_or_else(|| "Windows 凭据中没有 API Key".to_owned())?;
    let client = LlmClient::new(LlmConfig {
        base_url: settings.ai_base_url.clone(),
        api_key,
        model: settings.ai_model.clone(),
        timeout_seconds: settings.ai_timeout_seconds.clamp(30, 3600),
        thinking_level: settings.ai_thinking_level.clone(),
    })
    .map_err(command_error)?;
    let orchestrator = Orchestrator::new(
        Arc::new(LlmPlanner::new(client.clone())),
        state.workers.clone(),
        Arc::new(client),
        state.registry.clone(),
        settings.autonomy_mode,
    );
    bridge_orchestrator_events(app.clone(), orchestrator.clone());
    {
        // 旧实例若仍有在飞任务则转入 retired：其确认/取消/提问仍可被命令路由到，
        // 事件桥继续把它的结果转发给前端并落库。
        let previous = state.orchestrator.write().await.replace(orchestrator);
        let mut retired = state.retired.lock().await;
        if let Some(old) = previous
            && old.has_active_tasks().await
        {
            retired.push(old);
        }
        let mut keep = Vec::new();
        for orchestrator in retired.drain(..) {
            if orchestrator.has_active_tasks().await {
                keep.push(orchestrator);
            }
        }
        *retired = keep;
    }
    Ok(())
}
