//! Tauri 命令层：只做参数校验、数据库读写与编排器路由，不含业务策略。

use std::path::PathBuf;

use chrono::Utc;
use gisdo_domain::{
    Conversation, ExecutionEngine, Message, Project, RuntimeConfig, RuntimeKind, Settings,
    TaskRecord,
};
use gisdo_llm::LlmClient;
use gisdo_orchestrator::OrchestratorError;
use gisdo_storage::{CredentialStore, WindowsCredentialStore};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, State};
use uuid::Uuid;

use crate::runtimes;
use crate::state::{AppState, live_orchestrators, rebuild_orchestrator, worker_configs};

pub fn command_error(error: impl std::fmt::Display) -> String {
    error.to_string()
}

#[derive(Debug, Serialize)]
pub struct BootstrapPayload {
    settings: Settings,
    projects: Vec<Project>,
    tool_count: usize,
    stable_prefix_hash: String,
    data_model: &'static str,
}

#[derive(Debug, Deserialize)]
pub struct SaveSettingsInput {
    settings: Settings,
    #[serde(default)]
    api_key: Option<String>,
}

#[tauri::command]
pub async fn bootstrap(state: State<'_, AppState>) -> Result<BootstrapPayload, String> {
    let database = state.database.lock().await;
    Ok(BootstrapPayload {
        settings: database.load_settings().map_err(command_error)?,
        projects: database.list_projects().map_err(command_error)?,
        tool_count: state.registry.len(),
        stable_prefix_hash: LlmClient::stable_prefix_hash(),
        data_model: "sqlite_independent_from_legacy_json",
    })
}

#[tauri::command]
pub async fn get_settings(state: State<'_, AppState>) -> Result<Settings, String> {
    state
        .database
        .lock()
        .await
        .load_settings()
        .map_err(command_error)
}

#[tauri::command]
pub async fn save_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    input: SaveSettingsInput,
) -> Result<Settings, String> {
    let credentials = WindowsCredentialStore;
    let mut settings = input.settings;
    if let Some(api_key) = input.api_key.filter(|key| !key.trim().is_empty()) {
        let reference = "llm-api-key";
        credentials
            .set(reference, &api_key)
            .map_err(command_error)?;
        settings.ai_credential_ref = Some(reference.into());
    }
    state
        .database
        .lock()
        .await
        .save_settings(&settings)
        .map_err(command_error)?;
    state
        .workers
        .reconfigure(worker_configs(&settings, &state.app_root))
        .await;
    state.workers.set_engine(settings.execution_engine);
    let workers = state.workers.clone();
    tauri::async_runtime::spawn(async move {
        workers.prewarm().await;
    });
    rebuild_orchestrator(&app, &state, &settings).await?;
    Ok(settings)
}

#[tauri::command]
pub async fn list_projects(state: State<'_, AppState>) -> Result<Vec<Project>, String> {
    state
        .database
        .lock()
        .await
        .list_projects()
        .map_err(command_error)
}

#[tauri::command]
pub async fn create_project(
    state: State<'_, AppState>,
    name: String,
    project_dir: PathBuf,
    map_output_dir: PathBuf,
) -> Result<Project, String> {
    let project = Project {
        id: Uuid::new_v4(),
        name: clean_title(&name, 80),
        project_dir,
        map_output_dir,
        created_at: Utc::now(),
    };
    state
        .database
        .lock()
        .await
        .upsert_project(&project)
        .map_err(command_error)?;
    Ok(project)
}

#[tauri::command]
pub async fn update_project(
    state: State<'_, AppState>,
    project: Project,
) -> Result<Project, String> {
    state
        .database
        .lock()
        .await
        .upsert_project(&project)
        .map_err(command_error)?;
    Ok(project)
}

#[tauri::command]
pub async fn list_conversations(
    state: State<'_, AppState>,
    project_id: Uuid,
) -> Result<Vec<Conversation>, String> {
    state
        .database
        .lock()
        .await
        .list_conversations(project_id)
        .map_err(command_error)
}

#[tauri::command]
pub async fn list_messages(
    state: State<'_, AppState>,
    conversation_id: Uuid,
) -> Result<Vec<Message>, String> {
    state
        .database
        .lock()
        .await
        .list_messages(conversation_id)
        .map_err(command_error)
}

#[tauri::command]
pub async fn create_conversation(
    state: State<'_, AppState>,
    project_id: Uuid,
    title: Option<String>,
) -> Result<Conversation, String> {
    let now = Utc::now();
    let conversation = Conversation {
        id: Uuid::new_v4(),
        project_id,
        title: clean_title(title.as_deref().unwrap_or("新对话"), 40),
        created_at: now,
        updated_at: now,
    };
    state
        .database
        .lock()
        .await
        .upsert_conversation(&conversation)
        .map_err(command_error)?;
    Ok(conversation)
}

#[tauri::command]
pub async fn rename_conversation(
    state: State<'_, AppState>,
    project_id: Uuid,
    conversation_id: Uuid,
    title: String,
) -> Result<Conversation, String> {
    let database = state.database.lock().await;
    let mut conversation = database
        .list_conversations(project_id)
        .map_err(command_error)?
        .into_iter()
        .find(|item| item.id == conversation_id)
        .ok_or_else(|| "会话不存在".to_owned())?;
    conversation.title = clean_title(&title, 40);
    conversation.updated_at = Utc::now();
    database
        .upsert_conversation(&conversation)
        .map_err(command_error)?;
    Ok(conversation)
}

#[tauri::command]
pub async fn start_task(
    state: State<'_, AppState>,
    conversation_id: Option<Uuid>,
    goal: String,
    context: Option<Value>,
) -> Result<Uuid, String> {
    let orchestrator = state
        .orchestrator
        .read()
        .await
        .clone()
        .ok_or_else(|| "LLM 尚未配置，无法规划任务".to_owned())?;
    let mut context = context.unwrap_or_else(|| serde_json::json!({"goal":goal}));
    let database = state.database.lock().await;
    if let Some(conversation_id) = conversation_id {
        database
            .append_message(&Message {
                id: Uuid::new_v4(),
                conversation_id,
                role: "user".into(),
                content: goal.clone(),
                created_at: Utc::now(),
            })
            .map_err(command_error)?;
    }
    if let Some(project_id) = context
        .get("project_id")
        .and_then(Value::as_str)
        .and_then(|value| Uuid::parse_str(value).ok())
        && let Some(project) = database
            .list_projects()
            .map_err(command_error)?
            .into_iter()
            .find(|project| project.id == project_id)
    {
        context["project"] = serde_json::to_value(project).map_err(command_error)?;
    }
    context["settings"] = serde_json::json!({"output_root":database.load_settings().map_err(command_error)?.output_root});
    drop(database);
    let task_id = orchestrator
        .start_task(conversation_id, goal, context)
        .await;
    if let Some(task) = orchestrator.get_task(task_id).await {
        state
            .database
            .lock()
            .await
            .save_task(&task)
            .map_err(command_error)?;
    }
    Ok(task_id)
}

#[tauri::command]
pub async fn approve_plan(
    state: State<'_, AppState>,
    task_id: Uuid,
    plan_hash: String,
) -> Result<(), String> {
    for orchestrator in live_orchestrators(&state).await {
        match orchestrator.approve_plan(task_id, plan_hash.clone()).await {
            Ok(()) => return Ok(()),
            Err(OrchestratorError::TaskNotFound(_)) => continue,
            Err(error) => return Err(command_error(error)),
        }
    }
    Err(format!("任务不存在：{task_id}"))
}

#[tauri::command]
pub async fn answer_task_question(
    state: State<'_, AppState>,
    task_id: Uuid,
    answer: String,
) -> Result<(), String> {
    for orchestrator in live_orchestrators(&state).await {
        match orchestrator.answer_question(task_id, answer.clone()).await {
            Ok(()) => return Ok(()),
            Err(OrchestratorError::TaskNotFound(_)) => continue,
            Err(error) => return Err(command_error(error)),
        }
    }
    Err(format!("任务不存在：{task_id}"))
}

#[tauri::command]
pub async fn cancel_task(state: State<'_, AppState>, task_id: Uuid) -> Result<(), String> {
    for orchestrator in live_orchestrators(&state).await {
        match orchestrator.cancel_task(task_id).await {
            Ok(()) => return Ok(()),
            Err(OrchestratorError::TaskNotFound(_)) => continue,
            Err(error) => return Err(command_error(error)),
        }
    }
    Err(format!("任务不存在：{task_id}"))
}

#[tauri::command]
pub async fn get_task(
    state: State<'_, AppState>,
    task_id: Uuid,
) -> Result<Option<TaskRecord>, String> {
    for orchestrator in live_orchestrators(&state).await {
        if let Some(record) = orchestrator.get_task(task_id).await {
            return Ok(Some(record));
        }
    }
    Ok(None)
}

#[tauri::command]
pub async fn list_tasks(state: State<'_, AppState>) -> Result<Vec<TaskRecord>, String> {
    Ok(match state.orchestrator.read().await.as_ref() {
        Some(orchestrator) => orchestrator.list_tasks().await,
        None => Vec::new(),
    })
}

#[tauri::command]
pub async fn discover_runtimes(state: State<'_, AppState>) -> Result<Vec<RuntimeConfig>, String> {
    let settings = state
        .database
        .lock()
        .await
        .load_settings()
        .map_err(command_error)?;
    // 发现顺序：设置路径 > 注册表（ArcGISPro / Desktop10.x）> 安装惯例扫描
    //（详见 runtimes 模块）；每个候选都实际拉起一次 --version 验证。
    let candidates: Vec<_> = tokio::task::spawn_blocking(move || {
        runtimes::candidate_paths(&settings.modern_python, &settings.arcmap_python)
    })
    .await
    .map_err(command_error)?;
    let mut runtimes = Vec::new();
    for (kind, path) in candidates {
        runtimes.push(probe_python(kind, path).await);
    }
    Ok(runtimes)
}

#[tauri::command]
pub async fn probe_runtime(
    kind: RuntimeKind,
    python_path: PathBuf,
) -> Result<RuntimeConfig, String> {
    Ok(probe_python(kind, python_path).await)
}

#[tauri::command]
pub async fn set_execution_engine(
    state: State<'_, AppState>,
    engine: ExecutionEngine,
) -> Result<Settings, String> {
    let database = state.database.lock().await;
    let mut settings = database.load_settings().map_err(command_error)?;
    settings.execution_engine = engine;
    database.save_settings(&settings).map_err(command_error)?;
    state.workers.set_engine(engine);
    Ok(settings)
}

async fn probe_python(kind: RuntimeKind, python_path: PathBuf) -> RuntimeConfig {
    let result = tokio::process::Command::new(&python_path)
        .arg("--version")
        .output()
        .await;
    match result {
        Ok(output) => {
            let bytes = if output.stdout.is_empty() {
                &output.stderr
            } else {
                &output.stdout
            };
            RuntimeConfig {
                kind,
                python_path,
                version: Some(String::from_utf8_lossy(bytes).trim().to_owned()),
                healthy: output.status.success(),
            }
        }
        Err(error) => RuntimeConfig {
            kind,
            python_path,
            version: Some(error.to_string()),
            healthy: false,
        },
    }
}

fn clean_title(value: &str, max_chars: usize) -> String {
    let compact = value.split_whitespace().collect::<Vec<_>>().join(" ");
    let cleaned: String = compact.chars().take(max_chars).collect();
    if cleaned.is_empty() {
        "未命名".into()
    } else {
        cleaned
    }
}
