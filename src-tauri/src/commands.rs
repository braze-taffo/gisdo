//! Tauri 命令层（薄壳）：把前端 invoke 转给共享后端 Backend。
//! 签名与前端契约保持不变；实现全部在 crates/service 的命令层。

use std::path::PathBuf;
use std::sync::Arc;

use gisdo_domain::{
    Conversation, ExecutionEngine, Message, Project, RuntimeConfig, RuntimeKind, Settings,
    TaskRecord,
};
use gisdo_service::{Backend, BootstrapPayload, SaveSettingsInput};
use serde_json::Value;
use tauri::State;
use uuid::Uuid;

#[tauri::command]
pub async fn bootstrap(state: State<'_, Arc<Backend>>) -> Result<BootstrapPayload, String> {
    state.bootstrap().await
}

#[tauri::command]
pub async fn get_settings(state: State<'_, Arc<Backend>>) -> Result<Settings, String> {
    state.get_settings().await
}

#[tauri::command]
pub async fn save_settings(
    state: State<'_, Arc<Backend>>,
    input: SaveSettingsInput,
) -> Result<Settings, String> {
    Backend::save_settings(state.inner(), input).await
}

#[tauri::command]
pub async fn list_projects(state: State<'_, Arc<Backend>>) -> Result<Vec<Project>, String> {
    state.list_projects().await
}

#[tauri::command]
pub async fn create_project(
    state: State<'_, Arc<Backend>>,
    name: String,
    project_dir: PathBuf,
    map_output_dir: PathBuf,
) -> Result<Project, String> {
    state
        .create_project(name, project_dir, map_output_dir)
        .await
}

#[tauri::command]
pub async fn update_project(
    state: State<'_, Arc<Backend>>,
    project: Project,
) -> Result<Project, String> {
    state.update_project(project).await
}

#[tauri::command]
pub async fn archive_project(
    state: State<'_, Arc<Backend>>,
    project_id: Uuid,
    archived: bool,
) -> Result<Project, String> {
    state.archive_project(project_id, archived).await
}

#[tauri::command]
pub async fn delete_project(
    state: State<'_, Arc<Backend>>,
    project_id: Uuid,
) -> Result<(), String> {
    state.delete_project(project_id).await
}

#[tauri::command]
pub async fn list_conversations(
    state: State<'_, Arc<Backend>>,
    project_id: Uuid,
) -> Result<Vec<Conversation>, String> {
    state.list_conversations(project_id).await
}

#[tauri::command]
pub async fn list_messages(
    state: State<'_, Arc<Backend>>,
    conversation_id: Uuid,
) -> Result<Vec<Message>, String> {
    state.list_messages(conversation_id).await
}

#[tauri::command]
pub async fn create_conversation(
    state: State<'_, Arc<Backend>>,
    project_id: Uuid,
    title: Option<String>,
) -> Result<Conversation, String> {
    state.create_conversation(project_id, title).await
}

#[tauri::command]
pub async fn rename_conversation(
    state: State<'_, Arc<Backend>>,
    project_id: Uuid,
    conversation_id: Uuid,
    title: String,
) -> Result<Conversation, String> {
    state
        .rename_conversation(project_id, conversation_id, title)
        .await
}

#[tauri::command]
pub async fn archive_conversation(
    state: State<'_, Arc<Backend>>,
    project_id: Uuid,
    conversation_id: Uuid,
    archived: bool,
) -> Result<Conversation, String> {
    state
        .archive_conversation(project_id, conversation_id, archived)
        .await
}

#[tauri::command]
pub async fn delete_conversation(
    state: State<'_, Arc<Backend>>,
    conversation_id: Uuid,
) -> Result<(), String> {
    state.delete_conversation(conversation_id).await
}

#[tauri::command]
pub async fn start_task(
    state: State<'_, Arc<Backend>>,
    conversation_id: Option<Uuid>,
    goal: String,
    context: Option<Value>,
) -> Result<Uuid, String> {
    state.start_task(conversation_id, goal, context).await
}

#[tauri::command]
pub async fn approve_plan(
    state: State<'_, Arc<Backend>>,
    task_id: Uuid,
    plan_hash: String,
) -> Result<(), String> {
    state.approve_plan(task_id, plan_hash).await
}

#[tauri::command]
pub async fn answer_task_question(
    state: State<'_, Arc<Backend>>,
    task_id: Uuid,
    answer: String,
) -> Result<(), String> {
    state.answer_task_question(task_id, answer).await
}

#[tauri::command]
pub async fn cancel_task(state: State<'_, Arc<Backend>>, task_id: Uuid) -> Result<(), String> {
    state.cancel_task(task_id).await
}

#[tauri::command]
pub async fn get_task(
    state: State<'_, Arc<Backend>>,
    task_id: Uuid,
) -> Result<Option<TaskRecord>, String> {
    state.get_task(task_id).await
}

#[tauri::command]
pub async fn list_tasks(state: State<'_, Arc<Backend>>) -> Result<Vec<TaskRecord>, String> {
    state.list_tasks().await
}

#[tauri::command]
pub async fn discover_runtimes(
    state: State<'_, Arc<Backend>>,
) -> Result<Vec<RuntimeConfig>, String> {
    state.discover_runtimes().await
}

#[tauri::command]
pub async fn probe_runtime(
    state: State<'_, Arc<Backend>>,
    kind: RuntimeKind,
    python_path: PathBuf,
) -> Result<RuntimeConfig, String> {
    state.probe_runtime(kind, python_path).await
}

#[tauri::command]
pub async fn set_execution_engine(
    state: State<'_, Arc<Backend>>,
    engine: ExecutionEngine,
) -> Result<Settings, String> {
    state.set_execution_engine(engine).await
}

#[tauri::command]
pub async fn test_llm_connection(
    state: State<'_, Arc<Backend>>,
    settings: Option<Settings>,
    api_key: Option<String>,
) -> Result<Value, String> {
    state.test_llm_connection(settings, api_key).await
}
