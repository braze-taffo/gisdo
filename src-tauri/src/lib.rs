//! 桌面应用入口（薄壳）：装配共享后端 Backend，注册命令，
//! 把后端广播事件转发进 WebView。业务实现全部在 crates/service
//! （gisdo-service），与本壳的 HTTP/WS 兄弟共用同一套命令与事件语义。

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use directories::UserDirs;
use gisdo_service::{Backend, worker_configs};
use gisdo_storage::{Database, WindowsCredentialStore};
use gisdo_worker_client::WorkerSupervisor;
use tauri::Manager;

mod bridge;
mod commands;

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
            let registry = Arc::new(Backend::load_registry()?);
            let workers = Arc::new(WorkerSupervisor::new(worker_configs(&settings, &app_root)));
            workers.set_engine(settings.execution_engine);
            let backend = Backend::new(database, workers.clone(), registry, app_root);
            app.manage(backend.clone());
            bridge::forward_backend_events(app.handle().clone(), backend.clone());
            let warm_workers = workers.clone();
            let init_backend = backend.clone();
            tauri::async_runtime::spawn(async move {
                init_backend.start();
                let settings = match init_backend.database.lock().await.load_settings() {
                    Ok(value) => value,
                    Err(error) => {
                        tracing::error!(%error);
                        return;
                    }
                };
                // 先初始化编排器（毫秒级），绝不让 15-45s 的 ArcPy 预热阻塞规划器就绪。
                if let Err(error) = Backend::rebuild_orchestrator(&init_backend, &settings).await {
                    tracing::warn!(%error, "LLM orchestrator unavailable");
                }
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    warm_workers.prewarm().await;
                });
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
            commands::archive_project,
            commands::delete_project,
            commands::list_conversations,
            commands::create_conversation,
            commands::rename_conversation,
            commands::archive_conversation,
            commands::delete_conversation,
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
            commands::test_llm_connection,
        ])
        .run(tauri::generate_context!())
        .expect("GISdo failed to start");
}
