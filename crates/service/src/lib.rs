//! GISdo 后端核心（传输无关）：应用状态、命令与事件桥。
//!
//! Tauri 桌面壳（src-tauri）与无头服务（`gisdo-service` 二进制）共用本 crate：
//! - 命令以 [`Backend`] 方法提供，桌面壳逐个包装成 `#[tauri::command]`；
//!   [`Backend::dispatch`] 提供按名 + JSON 参数的路由，HTTP RPC 与桌面命令
//!   走同一实现，行为不会漂移。
//! - 编排器/Worker 事件先落库再进入 broadcast 通道（[`OutboundEvent`]），
//!   由壳各自转发：桌面 emit 到 WebView，无头服务经 WebSocket 广播。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gisdo_domain::Settings;
use gisdo_llm::{LlmClient, LlmConfig};
use gisdo_orchestrator::{LlmPlanner, Orchestrator};
use gisdo_safety::ToolRegistry;
use gisdo_storage::{CredentialStore, Database, WindowsCredentialStore};
use gisdo_worker_client::{WorkerConfig, WorkerSupervisor, configured_worker};
use tokio::sync::{Mutex, RwLock, broadcast};

pub mod http;
pub mod runtimes;

mod bridge;
mod commands;

use bridge::command_error;

pub use commands::{BootstrapPayload, SaveSettingsInput};

/// 桌面壳与无头服务共用的编排器实例类型。
pub type LiveOrchestrator = Orchestrator<LlmPlanner, WorkerSupervisor, LlmClient>;

/// 发往外部的后端事件：`name` 与 Tauri 事件名 / WS 帧 `event` 字段一致，
/// `payload` 与桌面版 `app.emit` 发出的 JSON 完全相同。
#[derive(Debug, Clone)]
pub struct OutboundEvent {
    pub name: &'static str,
    pub payload: serde_json::Value,
}

pub struct Backend {
    pub database: Mutex<Database>,
    pub workers: Arc<WorkerSupervisor>,
    pub orchestrator: RwLock<Option<Arc<LiveOrchestrator>>>,
    /// 保存设置重建编排器时仍在运行任务的旧实例；命令按 [当前]+retired 查找，
    /// 避免在飞任务的确认/取消/提问在重建后变成 TaskNotFound。
    pub retired: Mutex<Vec<Arc<LiveOrchestrator>>>,
    pub registry: Arc<ToolRegistry>,
    pub app_root: PathBuf,
    /// Pro 插件注入的现场数据（当前地图图层/选择集清单）。随后的
    /// start_task 会把它并入 context["pro_inventory"]，整体序列化进
    /// 规划 user message——规划器据此跳过"猜路径"直接用现场数据源。
    pub pro_context: RwLock<Option<serde_json::Value>>,
    events: broadcast::Sender<OutboundEvent>,
}

impl Backend {
    pub fn new(
        database: Database,
        workers: Arc<WorkerSupervisor>,
        registry: Arc<ToolRegistry>,
        app_root: PathBuf,
    ) -> Arc<Self> {
        let (events, _) = broadcast::channel(4096);
        Arc::new(Self {
            database: Mutex::new(database),
            workers,
            orchestrator: RwLock::new(None),
            retired: Mutex::new(Vec::new()),
            registry,
            app_root,
            pro_context: RwLock::new(None),
            events,
        })
    }

    /// 启动常驻转发（Worker 状态/日志 → 事件通道）。必须在异步上下文调用；
    /// 编排器的事件桥随 [`Backend::rebuild_orchestrator`] 建立。
    pub fn start(self: &Arc<Self>) {
        bridge::forward_worker_events(self.clone());
    }

    pub fn subscribe(&self) -> broadcast::Receiver<OutboundEvent> {
        self.events.subscribe()
    }

    pub(crate) fn publish(&self, name: &'static str, payload: serde_json::Value) {
        let _ = self.events.send(OutboundEvent { name, payload });
    }

    /// 从内置清单构建工具注册表；桌面壳与无头服务共用同一份 fixture，
    /// 保证 stable planner prefix 与安全校验的语义一致。
    pub fn load_registry() -> Result<ToolRegistry, String> {
        let inventory = include_str!("../../../fixtures/arcgis_tool_inventory.json");
        ToolRegistry::builtin()
            .with_arcgis_inventory(inventory)
            .map_err(|error| error.to_string())
    }

    /// 当前编排器在前、retired 在后的候选列表；命令逐个尝试，
    /// TaskNotFound 时继续找，其余错误立即返回。
    pub async fn live_orchestrators(&self) -> Vec<Arc<LiveOrchestrator>> {
        let mut candidates: Vec<Arc<LiveOrchestrator>> =
            self.orchestrator.read().await.clone().into_iter().collect();
        candidates.extend(self.retired.lock().await.iter().cloned());
        candidates
    }

    /// retired 中已无活跃任务的实例可以释放（其事件桥随 Arc 一起结束）。
    pub async fn prune_retired(&self) {
        let mut retired = self.retired.lock().await;
        let mut keep = Vec::new();
        for orchestrator in retired.drain(..) {
            if orchestrator.has_active_tasks().await {
                keep.push(orchestrator);
            }
        }
        *retired = keep;
    }

    /// 保存设置后（或启动时）按配置重建编排器；旧实例若有在飞任务转入
    /// retired，事件桥继续把它的结果转发并落库。
    pub async fn rebuild_orchestrator(
        backend: &Arc<Backend>,
        settings: &Settings,
    ) -> Result<(), String> {
        if !settings.ai_enabled {
            let previous = backend.orchestrator.write().await.take();
            if let Some(old) = previous
                && old.has_active_tasks().await
            {
                backend.retired.lock().await.push(old);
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
            backend.workers.clone(),
            Arc::new(client),
            backend.registry.clone(),
            settings.autonomy_mode,
        );
        bridge::bridge_orchestrator_events(backend.clone(), orchestrator.clone());
        {
            let previous = backend.orchestrator.write().await.replace(orchestrator);
            let mut retired = backend.retired.lock().await;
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
}

/// 由设置推导 Worker 配置（Pro/ArcMap 解释器 + 超时）。
///
/// 若设置中的路径不存在（例如软件已卸载或路径失效），跳过该无效路径并回退到
/// 本机发现候选，避免注册必然触发 `os error 2` 的幽灵 Worker。
pub fn worker_configs(settings: &Settings, app_root: &Path) -> Vec<WorkerConfig> {
    let request_timeout = Duration::from_secs(settings.worker_timeout_seconds.clamp(60, 86_400));
    let discovered = runtimes::candidate_paths(&settings.modern_python, &settings.arcmap_python);
    let mut configs = Vec::new();
    for (kind, configured) in [
        (
            gisdo_domain::RuntimeKind::Pro,
            settings.modern_python.as_str(),
        ),
        (
            gisdo_domain::RuntimeKind::Arcmap,
            settings.arcmap_python.as_str(),
        ),
    ] {
        let configured_path = Path::new(configured.trim());
        let resolved = if !configured.trim().is_empty() && configured_path.is_file() {
            Some(configured_path.to_path_buf())
        } else {
            if !configured.trim().is_empty() {
                tracing::warn!(
                    ?kind,
                    path = configured,
                    "已配置的 Python 路径不存在，尝试使用本机自动发现结果"
                );
            }
            discovered
                .iter()
                .find(|(candidate_kind, _)| *candidate_kind == kind)
                .map(|(_, path)| path.clone())
        };
        if let Some(python_path) = resolved {
            let mut config = configured_worker(kind, &python_path, app_root);
            config.request_timeout = request_timeout;
            configs.push(config);
        }
    }
    configs
}
