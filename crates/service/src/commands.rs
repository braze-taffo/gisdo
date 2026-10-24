//! 命令层：参数校验、数据库读写与编排器路由，不含业务策略。
//!
//! 每个命令一个 `Backend` 方法（桌面壳逐个包装成 Tauri 命令）；
//! [`Backend::dispatch`] 以「命令名 + JSON 参数」路由到同一批方法，
//! 供 HTTP RPC 使用，参数命名与前端发送的 camelCase 完全一致。
//! `save_settings`/`dispatch` 是关联函数（接 `&Arc<Backend>`），因为
//! 重建编排器的事件桥需要克隆 Arc 供后台任务长期持有。

use std::path::PathBuf;
use std::sync::Arc;

use chrono::Utc;
use gisdo_domain::{
    Conversation, ExecutionEngine, Message, Project, RuntimeConfig, RuntimeKind, Settings,
    TaskRecord,
};
use gisdo_llm::LlmClient;
use gisdo_orchestrator::OrchestratorError;
use gisdo_storage::CredentialStore;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::bridge::command_error;
use crate::runtimes;
use crate::{Backend, worker_configs};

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
    pub settings: Settings,
    #[serde(default)]
    pub api_key: Option<String>,
}

impl Backend {
    pub async fn bootstrap(&self) -> Result<BootstrapPayload, String> {
        let database = self.database.lock().await;
        Ok(BootstrapPayload {
            settings: database.load_settings().map_err(command_error)?,
            projects: database.list_projects().map_err(command_error)?,
            tool_count: self.registry.len(),
            stable_prefix_hash: LlmClient::stable_prefix_hash(),
            data_model: "sqlite_independent_from_legacy_json",
        })
    }

    pub async fn get_settings(&self) -> Result<Settings, String> {
        self.database
            .lock()
            .await
            .load_settings()
            .map_err(command_error)
    }

    pub async fn save_settings(
        backend: &Arc<Backend>,
        input: SaveSettingsInput,
    ) -> Result<Settings, String> {
        let credentials = gisdo_storage::WindowsCredentialStore;
        let mut settings = input.settings;
        if let Some(api_key) = input.api_key.filter(|key| !key.trim().is_empty()) {
            let reference = "llm-api-key";
            credentials
                .set(reference, &api_key)
                .map_err(command_error)?;
            settings.ai_credential_ref = Some(reference.into());
        }
        backend
            .database
            .lock()
            .await
            .save_settings(&settings)
            .map_err(command_error)?;
        // 有在飞任务时不重配 Worker：reconfigure 会强杀执行中的进程树，
        // retired 机制保得住编排器却保不住 Worker（审查 H7）。
        // 新的 Python 路径推迟到下次保存（无任务时）或重启生效。
        let mut tasks_active = false;
        for orchestrator in backend.live_orchestrators().await {
            if orchestrator.has_active_tasks().await {
                tasks_active = true;
                break;
            }
        }
        backend.workers.set_engine(settings.execution_engine);
        if tasks_active {
            tracing::warn!("有在飞任务，跳过 Worker 重配置；新路径将在下次保存或重启时生效");
        } else {
            backend
                .workers
                .reconfigure(worker_configs(&settings, &backend.app_root))
                .await;
            let workers = backend.workers.clone();
            tokio::spawn(async move {
                workers.prewarm().await;
            });
        }
        Backend::rebuild_orchestrator(backend, &settings).await?;
        Ok(settings)
    }

    pub async fn list_projects(&self) -> Result<Vec<Project>, String> {
        self.database
            .lock()
            .await
            .list_projects()
            .map_err(command_error)
    }

    pub async fn create_project(
        &self,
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
        self.database
            .lock()
            .await
            .upsert_project(&project)
            .map_err(command_error)?;
        Ok(project)
    }

    pub async fn update_project(&self, project: Project) -> Result<Project, String> {
        self.database
            .lock()
            .await
            .upsert_project(&project)
            .map_err(command_error)?;
        Ok(project)
    }

    pub async fn list_conversations(&self, project_id: Uuid) -> Result<Vec<Conversation>, String> {
        self.database
            .lock()
            .await
            .list_conversations(project_id)
            .map_err(command_error)
    }

    pub async fn list_messages(&self, conversation_id: Uuid) -> Result<Vec<Message>, String> {
        self.database
            .lock()
            .await
            .list_messages(conversation_id)
            .map_err(command_error)
    }

    pub async fn create_conversation(
        &self,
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
        self.database
            .lock()
            .await
            .upsert_conversation(&conversation)
            .map_err(command_error)?;
        Ok(conversation)
    }

    pub async fn rename_conversation(
        &self,
        project_id: Uuid,
        conversation_id: Uuid,
        title: String,
    ) -> Result<Conversation, String> {
        let database = self.database.lock().await;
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

    pub async fn start_task(
        &self,
        conversation_id: Option<Uuid>,
        goal: String,
        context: Option<Value>,
    ) -> Result<Uuid, String> {
        let orchestrator = self
            .orchestrator
            .read()
            .await
            .clone()
            .ok_or_else(|| "LLM 尚未配置，无法规划任务".to_owned())?;
        let mut context = context.unwrap_or_else(|| serde_json::json!({"goal":goal}));
        let database = self.database.lock().await;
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
        // Pro 插件同步过的现场数据（图层/选择集清单）并入规划上下文：
        // planner 把整个 context 序列化进 user message，注入即生效。
        if let Some(inventory) = self.pro_context.read().await.clone() {
            context["pro_inventory"] = inventory;
        }
        let task_id = orchestrator
            .start_task(conversation_id, goal, context)
            .await;
        if let Some(task) = orchestrator.get_task(task_id).await {
            self.database
                .lock()
                .await
                .save_task(&task)
                .map_err(command_error)?;
        }
        Ok(task_id)
    }

    pub async fn approve_plan(&self, task_id: Uuid, plan_hash: String) -> Result<(), String> {
        for orchestrator in self.live_orchestrators().await {
            match orchestrator.approve_plan(task_id, plan_hash.clone()).await {
                Ok(()) => return Ok(()),
                Err(OrchestratorError::TaskNotFound(_)) => continue,
                Err(error) => return Err(command_error(error)),
            }
        }
        Err(format!("任务不存在：{task_id}"))
    }

    pub async fn answer_task_question(&self, task_id: Uuid, answer: String) -> Result<(), String> {
        for orchestrator in self.live_orchestrators().await {
            match orchestrator.answer_question(task_id, answer.clone()).await {
                Ok(()) => return Ok(()),
                Err(OrchestratorError::TaskNotFound(_)) => continue,
                Err(error) => return Err(command_error(error)),
            }
        }
        Err(format!("任务不存在：{task_id}"))
    }

    pub async fn cancel_task(&self, task_id: Uuid) -> Result<(), String> {
        for orchestrator in self.live_orchestrators().await {
            match orchestrator.cancel_task(task_id).await {
                Ok(()) => return Ok(()),
                Err(OrchestratorError::TaskNotFound(_)) => continue,
                Err(error) => return Err(command_error(error)),
            }
        }
        Err(format!("任务不存在：{task_id}"))
    }

    pub async fn get_task(&self, task_id: Uuid) -> Result<Option<TaskRecord>, String> {
        for orchestrator in self.live_orchestrators().await {
            if let Some(record) = orchestrator.get_task(task_id).await {
                return Ok(Some(record));
            }
        }
        Ok(None)
    }

    pub async fn list_tasks(&self) -> Result<Vec<TaskRecord>, String> {
        // 含 retired 实例：保存设置重建编排器后，在飞任务不能从列表消失。
        let mut seen = std::collections::BTreeSet::new();
        let mut tasks = Vec::new();
        for orchestrator in self.live_orchestrators().await {
            for task in orchestrator.list_tasks().await {
                if seen.insert(task.id) {
                    tasks.push(task);
                }
            }
        }
        Ok(tasks)
    }

    pub async fn discover_runtimes(&self) -> Result<Vec<RuntimeConfig>, String> {
        let settings = self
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

    pub async fn probe_runtime(
        &self,
        kind: RuntimeKind,
        python_path: PathBuf,
    ) -> Result<RuntimeConfig, String> {
        Ok(probe_python(kind, python_path).await)
    }

    pub async fn set_execution_engine(&self, engine: ExecutionEngine) -> Result<Settings, String> {
        {
            let database = self.database.lock().await;
            let mut settings = database.load_settings().map_err(command_error)?;
            settings.execution_engine = engine;
            database.save_settings(&settings).map_err(command_error)?;
        }
        self.workers.set_engine(engine);
        Ok(self
            .database
            .lock()
            .await
            .load_settings()
            .map_err(command_error)?)
    }

    /// Pro 插件同步现场数据：覆盖式存储最近一次的图层/选择集清单。
    pub async fn set_pro_context(&self, inventory: Value) {
        *self.pro_context.write().await = Some(inventory);
    }

    pub async fn pro_context(&self) -> Option<Value> {
        self.pro_context.read().await.clone()
    }

    /// 按名 + JSON 参数路由到上面的命令方法；HTTP RPC 与桌面命令共用实现。
    /// 参数命名与前端发送的 camelCase 一致（等价于 Tauri 的参数名转换）。
    pub async fn dispatch(backend: &Arc<Backend>, cmd: &str, args: Value) -> Result<Value, String> {
        match cmd {
            "bootstrap" => to_value(backend.bootstrap().await?),
            "get_settings" => to_value(backend.get_settings().await?),
            "save_settings" => {
                // 前端（与 Tauri 命令）把参数包在 input 里：{ input: { settings, api_key } }。
                let args: SaveSettingsArgs = parse_args(cmd, args)?;
                to_value(Backend::save_settings(backend, args.input).await?)
            }
            "list_projects" => to_value(backend.list_projects().await?),
            "create_project" => {
                let args: CreateProjectArgs = parse_args(cmd, args)?;
                to_value(
                    backend
                        .create_project(args.name, args.project_dir, args.map_output_dir)
                        .await?,
                )
            }
            "update_project" => {
                let args: UpdateProjectArgs = parse_args(cmd, args)?;
                to_value(backend.update_project(args.project).await?)
            }
            "list_conversations" => {
                let args: ProjectIdArgs = parse_args(cmd, args)?;
                to_value(backend.list_conversations(args.project_id).await?)
            }
            "list_messages" => {
                let args: ConversationIdArgs = parse_args(cmd, args)?;
                to_value(backend.list_messages(args.conversation_id).await?)
            }
            "create_conversation" => {
                let args: CreateConversationArgs = parse_args(cmd, args)?;
                to_value(
                    backend
                        .create_conversation(args.project_id, args.title)
                        .await?,
                )
            }
            "rename_conversation" => {
                let args: RenameConversationArgs = parse_args(cmd, args)?;
                to_value(
                    backend
                        .rename_conversation(args.project_id, args.conversation_id, args.title)
                        .await?,
                )
            }
            "start_task" => {
                let args: StartTaskArgs = parse_args(cmd, args)?;
                to_value(
                    backend
                        .start_task(args.conversation_id, args.goal, args.context)
                        .await?,
                )
            }
            "approve_plan" => {
                let args: TaskIdPlanHashArgs = parse_args(cmd, args)?;
                to_value(backend.approve_plan(args.task_id, args.plan_hash).await?)
            }
            "answer_task_question" => {
                let args: AnswerArgs = parse_args(cmd, args)?;
                to_value(
                    backend
                        .answer_task_question(args.task_id, args.answer)
                        .await?,
                )
            }
            "cancel_task" => {
                let args: TaskIdArgs = parse_args(cmd, args)?;
                to_value(backend.cancel_task(args.task_id).await?)
            }
            "get_task" => {
                let args: TaskIdArgs = parse_args(cmd, args)?;
                to_value(backend.get_task(args.task_id).await?)
            }
            "list_tasks" => to_value(backend.list_tasks().await?),
            "discover_runtimes" => to_value(backend.discover_runtimes().await?),
            "probe_runtime" => {
                let args: ProbeRuntimeArgs = parse_args(cmd, args)?;
                to_value(backend.probe_runtime(args.kind, args.python_path).await?)
            }
            "set_execution_engine" => {
                let args: SetEngineArgs = parse_args(cmd, args)?;
                to_value(backend.set_execution_engine(args.engine).await?)
            }
            "set_pro_context" => {
                let args: ProContextArgs = parse_args(cmd, args)?;
                backend.set_pro_context(args.inventory).await;
                to_value(json!({"stored": true}))
            }
            "get_pro_context" => to_value(backend.pro_context().await),
            _ => Err(format!("未知命令：{cmd}")),
        }
    }
}

fn to_value<T: Serialize>(value: T) -> Result<Value, String> {
    serde_json::to_value(value).map_err(command_error)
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

fn parse_args<T: DeserializeOwned>(cmd: &str, args: Value) -> Result<T, String> {
    serde_json::from_value(args).map_err(|error| format!("命令 {cmd} 参数无效：{error}"))
}

#[derive(Debug, Deserialize)]
struct SaveSettingsArgs {
    input: SaveSettingsInput,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateProjectArgs {
    name: String,
    project_dir: PathBuf,
    map_output_dir: PathBuf,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateProjectArgs {
    project: Project,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectIdArgs {
    project_id: Uuid,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConversationIdArgs {
    conversation_id: Uuid,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateConversationArgs {
    project_id: Uuid,
    #[serde(default)]
    title: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RenameConversationArgs {
    project_id: Uuid,
    conversation_id: Uuid,
    title: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StartTaskArgs {
    #[serde(default)]
    conversation_id: Option<Uuid>,
    goal: String,
    #[serde(default)]
    context: Option<Value>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TaskIdArgs {
    task_id: Uuid,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TaskIdPlanHashArgs {
    task_id: Uuid,
    plan_hash: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AnswerArgs {
    task_id: Uuid,
    answer: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProbeRuntimeArgs {
    kind: RuntimeKind,
    python_path: PathBuf,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetEngineArgs {
    engine: ExecutionEngine,
}

#[derive(Debug, Deserialize)]
struct ProContextArgs {
    inventory: Value,
}
