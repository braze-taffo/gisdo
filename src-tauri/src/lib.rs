//! 桌面应用入口：装配数据库、工具注册表、Worker 监督器与编排器，
//! 再把命令与事件桥接到前端。业务实现分别在 state / commands / bridge / runtimes。

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use directories::UserDirs;
use gisdo_safety::ToolRegistry;
use gisdo_storage::{Database, WindowsCredentialStore};
use gisdo_worker_client::WorkerSupervisor;
use tauri::Manager;

mod bridge;
mod commands;
mod runtimes;
mod state;

use state::{AppState, rebuild_orchestrator, worker_configs};

pub fn run() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    tauri::Builder::default()
        .setup(|app| {
            let app_root = if cfg!(debug_assertions) {
                PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .parent()
                    .expect("repo root")
                    .to_owned()
            } else {
                app.path()
                    .resource_dir()
                    .map_err(|error| anyhow::anyhow!(error))?
            };
            let mut database = Database::open_default()?;
            if let Some(user_dirs) = UserDirs::new() {
                let legacy_root = user_dirs.home_dir().join(".gisdo");
                if legacy_root.is_dir()
                    && let Err(error) =
                        database.import_legacy(&legacy_root, &WindowsCredentialStore)
                {
                    tracing::warn!(%error, "legacy import skipped");
                }
            }
            let settings = database.load_settings()?;
            let inventory = include_str!("../../fixtures/arcgis_tool_inventory_510.json");
            let registry = Arc::new(ToolRegistry::builtin().with_arcgis_inventory(inventory)?);
            let workers = Arc::new(WorkerSupervisor::new(worker_configs(&settings, &app_root)));
            workers.set_engine(settings.execution_engine);
            let state = AppState {
                database: tokio::sync::Mutex::new(database),
                workers: workers.clone(),
                orchestrator: tokio::sync::RwLock::new(None),
                retired: tokio::sync::Mutex::new(Vec::new()),
                registry,
                app_root,
            };
            app.manage(state);
            bridge::bridge_worker_events(app.handle().clone(), workers.clone());
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_millis(200)).await;
                workers.prewarm().await;
                let state = handle.state::<AppState>();
                let settings = match state.database.lock().await.load_settings() {
                    Ok(value) => value,
                    Err(error) => {
                        tracing::error!(%error);
                        return;
                    }
                };
                if let Err(error) = rebuild_orchestrator(&handle, &state, &settings).await {
                    tracing::warn!(%error, "LLM orchestrator unavailable");
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::bootstrap,
            commands::get_settings,
            commands::save_settings,
            commands::list_projects,
            commands::create_project,
            commands::update_project,
            commands::list_conversations,
            commands::create_conversation,
            commands::rename_conversation,
            commands::list_messages,
            commands::start_task,
            commands::approve_plan,
            commands::answer_task_question,
            commands::cancel_task,
            commands::get_task,
            commands::list_tasks,
            commands::discover_runtimes,
            commands::probe_runtime,
            commands::set_execution_engine,
        ])
        .run(tauri::generate_context!())
        .expect("GISdo failed to start");
}
