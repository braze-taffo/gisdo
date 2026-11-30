//! GISdo 任务编排器：一次规划、批量执行、一次汇报的状态机。
//!
//! 模块划分：
//! - [`dag`]：计划波次推导与并行执行（含 Rust 原生工具）。
//! - [`context`]：规划上下文组装（数据勘察、文档语料、路径提取、澄清）。
//! - [`gates`]：业务参数门禁（缓冲距离等必须由用户决定的参数）。
//! - [`report`]：LLM 汇报失败时的确定性回退。
//! - [`skills`]：编译期内嵌的 Skill 资源。

use std::collections::HashSet;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use async_trait::async_trait;
use chrono::Utc;
use gisdo_domain::{
    AutonomyMode, PlanOutcome, PlanStep, RuntimeKind, StepResult, TaskPlan, TaskRecord, TaskStatus,
};
use gisdo_llm::{LlmClient, LlmError, LlmMetrics};
use gisdo_safety::{SafetyError, ToolRegistry, plan_hash, validate_plan};
use gisdo_worker_client::{WorkerError, WorkerSupervisor};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;
use tokio::sync::{Mutex, broadcast, oneshot};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub const MAX_REPLANS: u8 = 2;

mod context;
mod dag;
mod gates;
mod report;
mod skills;

pub use dag::{DagExecutor, ExecutionBackend, execution_waves, needs_plan_confirmation};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum OrchestratorEvent {
    TaskStatus {
        task_id: Uuid,
        status: TaskStatus,
    },
    PlanReady {
        task_id: Uuid,
        plan: TaskPlan,
        plan_hash: String,
    },
    TaskQuestion {
        task_id: Uuid,
        question: String,
        options: Vec<String>,
    },
    StepStarted {
        task_id: Uuid,
        step_id: String,
    },
    StepProgress {
        task_id: Uuid,
        step_id: String,
        message: String,
    },
    StepCompleted {
        task_id: Uuid,
        result: StepResult,
    },
    AssistantToken {
        task_id: Uuid,
        token: String,
    },
    LogLine {
        task_id: Uuid,
        line: String,
    },
    TaskCompleted {
        task_id: Uuid,
        report: String,
        results: Vec<StepResult>,
    },
    TaskFailed {
        task_id: Uuid,
        message: String,
        uncertain_outputs: Vec<String>,
    },
    LlmMetric {
        task_id: Uuid,
        phase: String,
        metrics: LlmMetrics,
    },
}

#[derive(Debug, Error)]
pub enum OrchestratorError {
    #[error(transparent)]
    Safety(#[from] SafetyError),
    #[error(transparent)]
    Worker(#[from] WorkerError),
    #[error(transparent)]
    Llm(#[from] LlmError),
    #[error("Planner 返回的 JSON 无效：{0}")]
    PlannerJson(String),
    #[error("计划哈希不匹配")]
    PlanHashMismatch,
    #[error("任务未等待确认")]
    NotAwaitingApproval,
    #[error("任务被取消")]
    Cancelled,
    #[error("执行后端错误：{0}")]
    Backend(String),
    #[error("任务不存在：{0}")]
    TaskNotFound(Uuid),
}

#[async_trait]
pub trait Planner: Send + Sync {
    async fn create_plan(&self, context: &Value) -> Result<PlannedOutcome, OrchestratorError>;
}

pub struct PlannedOutcome {
    pub outcome: PlanOutcome,
    pub metrics: Option<LlmMetrics>,
}
pub struct ReportedOutput {
    pub text: String,
    pub metrics: Option<LlmMetrics>,
}

pub struct LlmPlanner {
    client: LlmClient,
}
impl LlmPlanner {
    pub fn new(client: LlmClient) -> Self {
        Self { client }
    }
}

#[async_trait]
impl Planner for LlmPlanner {
    async fn create_plan(&self, context: &Value) -> Result<PlannedOutcome, OrchestratorError> {
        let response = self.client.plan(context, |_| {}).await?;
        let outcome = serde_json::from_str(extract_json_object(&response.content))
            .map_err(|error| OrchestratorError::PlannerJson(error.to_string()))?;
        Ok(PlannedOutcome {
            outcome,
            metrics: Some(response.metrics),
        })
    }
}

/// 容忍模型在 JSON 前后附加的说明文字或 Markdown 围栏：
/// 先剥 ``` 围栏，否则截取首个 `{` 到末个 `}` 之间；都不命中则原样返回。
fn extract_json_object(text: &str) -> &str {
    let trimmed = text.trim();
    if trimmed.starts_with("```") {
        let without_fence = trimmed
            .strip_prefix("```json")
            .or_else(|| trimmed.strip_prefix("```"))
            .unwrap_or(trimmed)
            .trim_end_matches("```")
            .trim();
        if serde_json::from_str::<serde_json::Value>(without_fence).is_ok() {
            return without_fence;
        }
    }
    if let (Some(start), Some(end)) = (trimmed.find('{'), trimmed.rfind('}'))
        && start < end
        && serde_json::from_str::<serde_json::Value>(&trimmed[start..=end]).is_ok()
    {
        return &trimmed[start..=end];
    }
    trimmed
}

#[async_trait]
pub trait Reporter: Send + Sync {
    async fn report(
        &self,
        summary: &Value,
        emit: &(dyn Fn(String) + Send + Sync),
    ) -> Result<ReportedOutput, OrchestratorError>;
}

#[async_trait]
impl Reporter for LlmClient {
    async fn report(
        &self,
        summary: &Value,
        emit: &(dyn Fn(String) + Send + Sync),
    ) -> Result<ReportedOutput, OrchestratorError> {
        let response = LlmClient::report(self, summary, |token| emit(token.to_owned())).await?;
        Ok(ReportedOutput {
            text: response.content,
            metrics: Some(response.metrics),
        })
    }
}

#[async_trait]
impl ExecutionBackend for WorkerSupervisor {
    async fn inspect_paths(
        &self,
        runtime: RuntimeKind,
        task_id: Uuid,
        roots: Vec<std::path::PathBuf>,
    ) -> Result<Value, OrchestratorError> {
        Ok(self.inspect_paths(runtime, task_id, roots, 300).await?)
    }

    async fn execute_group(
        &self,
        runtime: RuntimeKind,
        task_id: Uuid,
        hash: &str,
        steps: Vec<PlanStep>,
    ) -> Result<Vec<Value>, OrchestratorError> {
        if runtime == RuntimeKind::Native {
            return steps.iter().map(dag::execute_native_step).collect();
        }
        Ok(self
            .execute(runtime, task_id, hash.to_owned(), steps)
            .await?)
    }
    async fn cancel(&self, runtime: RuntimeKind) {
        let _ = self.cancel_runtime(runtime).await;
    }
}

struct LiveTask {
    record: TaskRecord,
    approval: Option<oneshot::Sender<String>>,
    answer: Option<oneshot::Sender<String>>,
    cancel: CancellationToken,
    write_execution_started: Arc<AtomicBool>,
}

pub struct Orchestrator<P: Planner, B: ExecutionBackend, R: Reporter> {
    planner: Arc<P>,
    backend: Arc<B>,
    executor: Arc<DagExecutor<B>>,
    reporter: Arc<R>,
    registry: Arc<ToolRegistry>,
    autonomy: AutonomyMode,
    tasks: Arc<Mutex<HashMap<Uuid, LiveTask>>>,
    events: broadcast::Sender<OrchestratorEvent>,
    /// 上次勘察成功的运行时；只有 ArcMap 的机器不再每次先撞一遍 Pro。
    inspection_preference: Mutex<RuntimeKind>,
}

use std::collections::HashMap;

impl<P: Planner + 'static, B: ExecutionBackend + 'static, R: Reporter + 'static>
    Orchestrator<P, B, R>
{
    pub fn new(
        planner: Arc<P>,
        backend: Arc<B>,
        reporter: Arc<R>,
        registry: Arc<ToolRegistry>,
        autonomy: AutonomyMode,
    ) -> Arc<Self> {
        // 汇报流逐 token 发事件，512 在长汇报 + 慢消费下会 Lagged 丢终态事件。
        let (events, _) = broadcast::channel(4096);
        Arc::new(Self {
            planner,
            backend: backend.clone(),
            executor: Arc::new(DagExecutor::new(backend)),
            reporter,
            registry,
            autonomy,
            tasks: Arc::new(Mutex::new(HashMap::new())),
            events,
            inspection_preference: Mutex::new(RuntimeKind::Pro),
        })
    }

    pub fn subscribe(&self) -> broadcast::Receiver<OrchestratorEvent> {
        self.events.subscribe()
    }

    /// 写入或破坏性（删除族）步骤都会实质改变用户数据；
    /// 取消/失败时的 Uncertain 判定与确认策略都以它为准。
    fn touches_user_data(&self, step: &PlanStep) -> bool {
        self.registry.is_write(&step.tool).unwrap_or(true)
            || self.registry.is_destructive(&step.tool).unwrap_or(false)
    }

    pub async fn start_task(
        self: &Arc<Self>,
        conversation_id: Option<Uuid>,
        goal: String,
        context: Value,
    ) -> Uuid {
        let mut record = TaskRecord::new(conversation_id, goal);
        record.status = TaskStatus::Planning;
        let task_id = record.id;
        self.tasks.lock().await.insert(
            task_id,
            LiveTask {
                record,
                approval: None,
                answer: None,
                cancel: CancellationToken::new(),
                write_execution_started: Arc::new(AtomicBool::new(false)),
            },
        );
        let this = self.clone();
        tokio::spawn(async move {
            if let Err(error) = this.run_task(task_id, context).await {
                this.fail_task(task_id, error).await;
            }
        });
        task_id
    }

    async fn run_task(&self, task_id: Uuid, mut context: Value) -> Result<(), OrchestratorError> {
        let mut replans = 0;
        let mut inventory_ready = false;
        // 跨 replan 轮次累积的已成功步骤：喂回 planner 避免重跑/路径冲突。
        let completed_steps: Arc<Mutex<Vec<StepResult>>> = Arc::new(Mutex::new(Vec::new()));
        let (cancel, write_flag) = {
            let mut tasks = self.tasks.lock().await;
            let task = tasks
                .get_mut(&task_id)
                .ok_or(OrchestratorError::TaskNotFound(task_id))?;
            (task.cancel.clone(), task.write_execution_started.clone())
        };
        loop {
            if cancel.is_cancelled() {
                return Err(OrchestratorError::Cancelled);
            }
            if let Some((question, options)) = gates::required_user_input(&context) {
                let answer = self
                    .await_user_input(task_id, question.clone(), options)
                    .await?;
                context::append_clarification(&mut context, &question, &answer);
                continue;
            }
            if !inventory_ready {
                let send_event = |event: OrchestratorEvent| {
                    let _ = self.events.send(event);
                };
                let preferred = *self.inspection_preference.lock().await;
                let inspected = context::enrich_with_inventory(
                    self.backend.as_ref(),
                    &send_event,
                    task_id,
                    &mut context,
                    preferred,
                )
                .await;
                if let Some(runtime) = inspected {
                    *self.inspection_preference.lock().await = runtime;
                }
                context::enrich_with_documents(&send_event, task_id, &mut context).await;
                inventory_ready = true;
            }
            self.set_status(task_id, TaskStatus::Planning).await?;
            let _ = self.events.send(OrchestratorEvent::LogLine {
                task_id,
                line: if replans == 0 {
                    "正在制定处理方案…".into()
                } else {
                    format!("正在根据上一步校验反馈修正方案（第 {replans} 次重规划）…")
                },
            });
            // 规划期也要能被取消：LLM 请求最长跑满 ai_timeout，不能让
            // cancel 只对执行期生效。注意错误不用 ? 直接传播——规划期错误
            // 同样要进 replan 预算（MAX_REPLANS 兜底）。
            let planned = tokio::select! {
                result = self.planner.create_plan(&context) => result,
                _ = cancel.cancelled() => return Err(OrchestratorError::Cancelled),
            };
            let planned = match planned {
                Ok(planned) => planned,
                Err(error) if replans < MAX_REPLANS && is_replannable(&error) => {
                    replans += 1;
                    let _ = self.events.send(OrchestratorEvent::LogLine {
                        task_id,
                        line: format!("规划调用异常（{error}），正在自动重试…"),
                    });
                    inject_replan_feedback(
                        task_id,
                        &mut context,
                        error.to_string(),
                        &completed_steps,
                    )
                    .await;
                    continue;
                }
                Err(error) => return Err(error),
            };
            if let Some(metrics) = planned.metrics {
                let _ = self.events.send(OrchestratorEvent::LlmMetric {
                    task_id,
                    phase: "planner".into(),
                    metrics,
                });
            }
            let mut plan = match planned.outcome {
                PlanOutcome::Ready { plan } => plan,
                PlanOutcome::NeedsInput { question, options } => {
                    let answer = self
                        .await_user_input(task_id, question.clone(), options)
                        .await?;
                    context::append_clarification(&mut context, &question, &answer);
                    inventory_ready = false;
                    continue;
                }
                PlanOutcome::Answer { content } => {
                    self.set_status(task_id, TaskStatus::Completed).await?;
                    let _ = self.events.send(OrchestratorEvent::TaskCompleted {
                        task_id,
                        report: content,
                        results: Vec::new(),
                    });
                    return Ok(());
                }
            };
            let inferred_outputs = match self.registry.inferred_outputs(&plan) {
                Ok(outputs) => outputs,
                Err(safety_error) => {
                    let error = OrchestratorError::Safety(safety_error);
                    if replans < MAX_REPLANS && is_replannable(&error) {
                        replans += 1;
                        let _ = self.events.send(OrchestratorEvent::LogLine {
                            task_id,
                            line: format!("方案校验未通过（{error}），正在自动修正…"),
                        });
                        inject_replan_feedback(
                            task_id,
                            &mut context,
                            error.to_string(),
                            &completed_steps,
                        )
                        .await;
                        continue;
                    }
                    return Err(error);
                }
            };
            plan.expected_outputs = inferred_outputs;
            // 校验失败也要先落库：否则 MissingInput 这类被拒的计划无从诊断
            // （阶段0实测教训）。哈希随计划一起保存，审批绑定不受影响。
            let hash = plan_hash(&plan)
                .map_err(|error| OrchestratorError::PlannerJson(error.to_string()))?;
            {
                let mut tasks = self.tasks.lock().await;
                let task = tasks
                    .get_mut(&task_id)
                    .ok_or(OrchestratorError::TaskNotFound(task_id))?;
                task.record.plan = Some(plan.clone());
                task.record.plan_hash = Some(hash.clone());
                task.record.updated_at = Utc::now();
            }
            if let Err(safety_error) = validate_plan(&plan, &self.registry, true) {
                let error = OrchestratorError::Safety(safety_error);
                if replans < MAX_REPLANS && is_replannable(&error) {
                    replans += 1;
                    let _ = self.events.send(OrchestratorEvent::LogLine {
                        task_id,
                        line: format!("方案校验未通过（{error}），正在自动修正…"),
                    });
                    inject_replan_feedback(
                        task_id,
                        &mut context,
                        error.to_string(),
                        &completed_steps,
                    )
                    .await;
                    continue;
                }
                return Err(error);
            }
            if let Some(unavailable) = unavailable_step_runtime(&plan, &context) {
                let error = OrchestratorError::Worker(WorkerError::NotConfigured(unavailable));
                if replans < MAX_REPLANS {
                    replans += 1;
                    let available = context
                        .get("available_runtimes")
                        .cloned()
                        .unwrap_or(Value::Null);
                    let feedback = format!(
                        "步骤使用了本机未配置的运行时 {unavailable:?}；当前仅可用 available_runtimes={available}，请改用可用运行时及其兼容工具与参数。"
                    );
                    let _ = self.events.send(OrchestratorEvent::LogLine {
                        task_id,
                        line: format!("方案选用了未安装的运行时（{unavailable:?}），正在自动切换…"),
                    });
                    inject_replan_feedback(task_id, &mut context, feedback, &completed_steps).await;
                    continue;
                }
                return Err(error);
            }
            if self.autonomy != AutonomyMode::ConfirmEveryStep
                && needs_plan_confirmation(&plan, &self.registry, self.autonomy)
            {
                if cancel.is_cancelled() {
                    return Err(OrchestratorError::Cancelled);
                }
                self.await_approval(task_id, plan.clone(), &hash).await?;
            }
            self.set_status(task_id, TaskStatus::Running).await?;
            // 破坏性工具没有输出参数但同样改变数据：取消/失败时也要判 Uncertain。
            let write_step_ids: HashSet<String> = plan
                .steps
                .iter()
                .filter(|step| self.touches_user_data(step))
                .map(|step| step.id.clone())
                .collect();
            let completed_sink = &completed_steps;
            let emit = |event| {
                // 写步骤实际开始执行时才置位：整计划预置会把零写入的取消也标成 Uncertain。
                match &event {
                    OrchestratorEvent::StepStarted { step_id, .. }
                        if write_step_ids.contains(step_id) =>
                    {
                        write_flag.store(true, Ordering::SeqCst);
                    }
                    // 记录已成功步骤：replan 时喂回 planner，避免重跑/复用路径。
                    OrchestratorEvent::StepCompleted { result, .. } => {
                        if let Ok(mut sink) = completed_sink.try_lock() {
                            sink.push(result.clone());
                        }
                    }
                    _ => {}
                }
                let _ = self.events.send(event);
            };
            let execution = if self.autonomy == AutonomyMode::ConfirmEveryStep {
                self.execute_with_step_confirmation(task_id, &plan, &hash, &cancel, &emit)
                    .await
            } else {
                self.executor
                    .execute(task_id, &plan, &hash, &cancel, &emit)
                    .await
            };
            match execution {
                Ok(results) => {
                    if cancel.is_cancelled() {
                        return Err(OrchestratorError::Cancelled);
                    }
                    let summary = json!({"goal":plan.goal,"plan_hash":hash,"results":results,"expected_outputs":plan.expected_outputs});
                    let token_emit = |token: String| {
                        let _ = self
                            .events
                            .send(OrchestratorEvent::AssistantToken { task_id, token });
                    };
                    // 汇报期同样可取消；取消时放弃 LLM 汇报，走确定性兜底。
                    let reported = tokio::select! {
                        result = self.reporter.report(&summary, &token_emit) => result.ok(),
                        _ = cancel.cancelled() => None,
                    };
                    if let Some(metrics) =
                        reported.as_ref().and_then(|output| output.metrics.clone())
                    {
                        let _ = self.events.send(OrchestratorEvent::LlmMetric {
                            task_id,
                            phase: "report".into(),
                            metrics,
                        });
                    }
                    let report = reported
                        .map(|output| output.text)
                        .unwrap_or_else(|| report::deterministic_report(&plan, &results));
                    self.set_status(task_id, TaskStatus::Completed).await?;
                    let _ = self.events.send(OrchestratorEvent::TaskCompleted {
                        task_id,
                        report,
                        results,
                    });
                    return Ok(());
                }
                Err(error) if replans < MAX_REPLANS && is_replannable(&error) => {
                    replans += 1;
                    // 失败反馈进 context：模型据此换工具/参数/输出路径。
                    inject_replan_feedback(
                        task_id,
                        &mut context,
                        error.to_string(),
                        &completed_steps,
                    )
                    .await;
                }
                Err(error) => return Err(error),
            }
        }
    }

    async fn await_user_input(
        &self,
        task_id: Uuid,
        question: String,
        options: Vec<String>,
    ) -> Result<String, OrchestratorError> {
        let (sender, receiver) = oneshot::channel();
        {
            let mut tasks = self.tasks.lock().await;
            let task = tasks
                .get_mut(&task_id)
                .ok_or(OrchestratorError::TaskNotFound(task_id))?;
            // 取消可能发生在提问挂出之前（例如规划期间点停止）；
            // 此时不再登记 sender，避免任务翻回 NeedsInput 后永久悬挂。
            if task.cancel.is_cancelled() {
                return Err(OrchestratorError::Cancelled);
            }
            task.answer = Some(sender);
        }
        self.set_status(task_id, TaskStatus::NeedsInput).await?;
        let _ = self.events.send(OrchestratorEvent::TaskQuestion {
            task_id,
            question,
            options,
        });
        receiver.await.map_err(|_| OrchestratorError::Cancelled)
    }

    async fn set_status(&self, task_id: Uuid, status: TaskStatus) -> Result<(), OrchestratorError> {
        let mut tasks = self.tasks.lock().await;
        let task = tasks
            .get_mut(&task_id)
            .ok_or(OrchestratorError::TaskNotFound(task_id))?;
        task.record.status = status;
        task.record.updated_at = Utc::now();
        let _ = self
            .events
            .send(OrchestratorEvent::TaskStatus { task_id, status });
        Ok(())
    }

    async fn await_approval(
        &self,
        task_id: Uuid,
        plan: TaskPlan,
        hash: &str,
    ) -> Result<(), OrchestratorError> {
        let (sender, receiver) = oneshot::channel();
        {
            let mut tasks = self.tasks.lock().await;
            let task = tasks
                .get_mut(&task_id)
                .ok_or(OrchestratorError::TaskNotFound(task_id))?;
            // 与 await_user_input 同理：已取消的任务不再翻回 AwaitingApproval 悬挂。
            if task.cancel.is_cancelled() {
                return Err(OrchestratorError::Cancelled);
            }
            task.approval = Some(sender);
        }
        self.set_status(task_id, TaskStatus::AwaitingApproval)
            .await?;
        let _ = self.events.send(OrchestratorEvent::PlanReady {
            task_id,
            plan,
            plan_hash: hash.to_owned(),
        });
        let approved_hash = receiver.await.map_err(|_| OrchestratorError::Cancelled)?;
        if approved_hash != hash {
            return Err(OrchestratorError::PlanHashMismatch);
        }
        Ok(())
    }

    async fn execute_with_step_confirmation(
        &self,
        task_id: Uuid,
        plan: &TaskPlan,
        hash: &str,
        cancel: &CancellationToken,
        emit: &(dyn Fn(OrchestratorEvent) + Send + Sync),
    ) -> Result<Vec<StepResult>, OrchestratorError> {
        let mut results = Vec::new();
        for wave in execution_waves(plan)? {
            for mut step in wave {
                if cancel.is_cancelled() {
                    return Err(OrchestratorError::Cancelled);
                }
                let expected_outputs = self
                    .registry
                    .get(&step.tool)
                    .map(|spec| {
                        let params = step.params.as_object();
                        spec.output_params
                            .iter()
                            .filter_map(|key| {
                                params.and_then(|map| map.get(key)).and_then(Value::as_str)
                            })
                            .map(Into::into)
                            .collect()
                    })
                    .unwrap_or_default();
                step.depends_on.clear();
                let single = TaskPlan {
                    version: plan.version,
                    id: plan.id,
                    goal: format!("{} · {}", plan.goal, step.id),
                    steps: vec![step],
                    expected_outputs,
                };
                self.await_approval(task_id, single.clone(), hash).await?;
                self.set_status(task_id, TaskStatus::Running).await?;
                if self.touches_user_data(&single.steps[0]) {
                    self.tasks
                        .lock()
                        .await
                        .get_mut(&task_id)
                        .ok_or(OrchestratorError::TaskNotFound(task_id))?
                        .write_execution_started
                        .store(true, Ordering::SeqCst);
                }
                results.extend(
                    self.executor
                        .execute(task_id, &single, hash, cancel, emit)
                        .await?,
                );
            }
        }
        Ok(results)
    }

    async fn fail_task(&self, task_id: Uuid, error: OrchestratorError) {
        let tasks = self.tasks.lock().await;
        let plan = tasks
            .get(&task_id)
            .and_then(|task| task.record.plan.clone());
        let write_execution_started = tasks
            .get(&task_id)
            .is_some_and(|task| task.write_execution_started.load(Ordering::SeqCst));
        drop(tasks);
        let cancelled_during_write =
            matches!(error, OrchestratorError::Cancelled) && write_execution_started;
        let write_failed = matches!(
            error,
            OrchestratorError::Worker(WorkerError::Execution {
                write_started: true,
                ..
            })
        );
        let uncertain = cancelled_during_write || write_failed;
        let status = if uncertain {
            TaskStatus::Uncertain
        } else if matches!(error, OrchestratorError::Cancelled) {
            TaskStatus::Cancelled
        } else {
            TaskStatus::Failed
        };
        let uncertain_outputs = if uncertain {
            plan.into_iter()
                .flat_map(|plan| plan.expected_outputs)
                .map(|path| path.display().to_string())
                .collect()
        } else {
            Vec::new()
        };
        let _ = self.set_status(task_id, status).await;
        // 纯取消不再补发 TaskFailed——前端会把它当失败覆盖 cancelled 状态；
        // Uncertain 仍需 TaskFailed 携带 uncertain_outputs 清单。
        if !matches!(error, OrchestratorError::Cancelled) || uncertain {
            let _ = self.events.send(OrchestratorEvent::TaskFailed {
                task_id,
                message: error.to_string(),
                uncertain_outputs,
            });
        }
    }

    pub async fn approve_plan(&self, task_id: Uuid, hash: String) -> Result<(), OrchestratorError> {
        let sender = self
            .tasks
            .lock()
            .await
            .get_mut(&task_id)
            .ok_or(OrchestratorError::TaskNotFound(task_id))?
            .approval
            .take()
            .ok_or(OrchestratorError::NotAwaitingApproval)?;
        sender.send(hash).map_err(|_| OrchestratorError::Cancelled)
    }

    pub async fn answer_question(
        &self,
        task_id: Uuid,
        answer: String,
    ) -> Result<(), OrchestratorError> {
        let sender = self
            .tasks
            .lock()
            .await
            .get_mut(&task_id)
            .ok_or(OrchestratorError::TaskNotFound(task_id))?
            .answer
            .take()
            .ok_or(OrchestratorError::NotAwaitingApproval)?;
        sender
            .send(answer)
            .map_err(|_| OrchestratorError::Cancelled)
    }

    pub async fn cancel_task(&self, task_id: Uuid) -> Result<(), OrchestratorError> {
        let mut tasks = self.tasks.lock().await;
        let task = tasks
            .get_mut(&task_id)
            .ok_or(OrchestratorError::TaskNotFound(task_id))?;
        let cancel = task.cancel.clone();
        task.approval.take();
        task.answer.take();
        drop(tasks);
        cancel.cancel();
        self.set_status(task_id, TaskStatus::Cancelling).await
    }

    pub async fn get_task(&self, task_id: Uuid) -> Option<TaskRecord> {
        self.tasks
            .lock()
            .await
            .get(&task_id)
            .map(|task| task.record.clone())
    }
    pub async fn list_tasks(&self) -> Vec<TaskRecord> {
        self.tasks
            .lock()
            .await
            .values()
            .map(|task| task.record.clone())
            .collect()
    }
    /// 是否仍有未到终态的任务；设置重建时用于决定是否把旧实例转入 retired。
    pub async fn has_active_tasks(&self) -> bool {
        let tasks = self.tasks.lock().await;
        tasks.values().any(|task| {
            matches!(
                task.record.status,
                TaskStatus::Planning
                    | TaskStatus::NeedsInput
                    | TaskStatus::AwaitingApproval
                    | TaskStatus::Running
                    | TaskStatus::Cancelling
            )
        })
    }
}

/// replan 反馈：失败原因 + 已成功步骤清单（提示不要重做、不要复用其输出路径）
/// + 新的版本化输出后缀（避免再次生成与已存在产物冲突的路径）。
async fn inject_replan_feedback(
    _task_id: Uuid,
    context: &mut Value,
    failure: String,
    completed_steps: &Arc<Mutex<Vec<StepResult>>>,
) {
    context["previous_failure"] = Value::String(failure);
    let completed = completed_steps.lock().await.clone();
    context["completed_steps"] = json!({
        "note": "以下步骤已成功执行，产物已存在于磁盘：不要再为它们生成步骤，也不要把它们的输出路径用作任何新步骤的输出。",
        "steps": completed
            .iter()
            .map(|result| {
                json!({
                    "step_id": result.step_id,
                    "artifacts": result.artifacts.iter().map(|path| path.display().to_string()).collect::<Vec<_>>(),
                })
            })
            .collect::<Vec<_>>(),
    });
    if let Some(policy) = context
        .get_mut("discovery_policy")
        .and_then(Value::as_object_mut)
    {
        policy.insert(
            "output_suffix".into(),
            Value::String(Utc::now().format("%Y%m%d_%H%M%S").to_string()),
        );
    }
}

/// 若上下文明确声明了本机 `available_runtimes`，检查计划中是否有步骤
/// 选用了不可用的运行时（例如仅装 ArcMap 的机器被规划了 pro）。
fn unavailable_step_runtime(plan: &TaskPlan, context: &Value) -> Option<RuntimeKind> {
    let available = context.get("available_runtimes")?.as_array()?;
    if available.is_empty() {
        return None;
    }
    let allowed: HashSet<&str> = available.iter().filter_map(Value::as_str).collect();
    for step in &plan.steps {
        let name = match step.runtime {
            RuntimeKind::Pro => "pro",
            RuntimeKind::Arcmap => "arcmap",
            RuntimeKind::Native => "native",
            RuntimeKind::Legacy => "legacy",
        };
        if !allowed.contains(name) {
            return Some(step.runtime);
        }
    }
    None
}

/// 值得带着失败反馈重规划一次的错误。MAX_REPLANS 兜底，不会循环。
fn is_replannable(error: &OrchestratorError) -> bool {
    match error {
        // 写前执行失败或运行时未配置：经典 replan 场景。
        OrchestratorError::Worker(
            WorkerError::Execution {
                write_started: false,
                ..
            }
            | WorkerError::NotConfigured(_)
            | WorkerError::Spawn(_),
        ) => true,
        OrchestratorError::Backend(_) => true,
        // 模型输出损坏（截断/围栏/前后缀文本）：重试往往能修复。
        OrchestratorError::PlannerJson(_) => true,
        // LLM 供给端抖动：限流/网关错误/传输中断。配置类错误确定性失败，不重试。
        OrchestratorError::Llm(error) => match error {
            LlmError::Transport(_) | LlmError::Protocol(_) => true,
            LlmError::Http { status, .. } => {
                matches!(status.as_u16(), 429 | 500 | 502 | 503 | 504)
            }
            LlmError::Config(_) | LlmError::Cancelled => false,
        },
        // 模型幻觉类计划错误（编造工具/参数、引用不存在的输入、撞上已有输出）：
        // 带着 previous_failure 重规划一次让模型自我修正。
        OrchestratorError::Safety(safety) => matches!(
            safety,
            SafetyError::UnknownTool(_)
                | SafetyError::MissingParameter { .. }
                | SafetyError::WrongRuntime { .. }
                | SafetyError::MissingDependency { .. }
                | SafetyError::DependencyCycle
                | SafetyError::OutputMismatch
                | SafetyError::MissingInput(_)
                | SafetyError::ExistingOutput(_)
                | SafetyError::RedundantValidation(_)
        ),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gisdo_safety::SafetyError;

    #[test]
    fn planner_json_extraction_tolerates_fences_and_prose() {
        assert_eq!(
            extract_json_object("```json\n{\"outcome\":\"ready\"}\n```"),
            "{\"outcome\":\"ready\"}"
        );
        assert_eq!(
            extract_json_object("好的，这是计划：{\"a\":1} 请确认。"),
            "{\"a\":1}"
        );
        assert_eq!(extract_json_object("  {\"a\":1}  "), "{\"a\":1}");
        assert_eq!(extract_json_object("完全不是 JSON"), "完全不是 JSON");
    }

    #[test]
    fn replan_covers_planner_and_hallucination_failures() {
        // 模型输出损坏 / 限流 / 传输中断 → 重规划。
        assert!(is_replannable(&OrchestratorError::PlannerJson(
            "截断".into()
        )));
        assert!(is_replannable(&OrchestratorError::Llm(LlmError::Http {
            status: reqwest::StatusCode::TOO_MANY_REQUESTS,
            body: String::new(),
        })));
        assert!(is_replannable(&OrchestratorError::Llm(LlmError::Http {
            status: reqwest::StatusCode::BAD_GATEWAY,
            body: String::new(),
        })));
        // 配置错误是确定性的，重试无意义。
        assert!(!is_replannable(&OrchestratorError::Llm(LlmError::Config(
            "no key".into()
        ))));
        assert!(!is_replannable(&OrchestratorError::Llm(LlmError::Http {
            status: reqwest::StatusCode::UNAUTHORIZED,
            body: String::new(),
        })));
        // 模型幻觉类门禁错误 → 重规划自我修正。
        for safety in [
            SafetyError::UnknownTool("foo.Bar".into()),
            SafetyError::MissingParameter {
                tool: "foo.Bar".into(),
                parameter: "x".into(),
            },
            SafetyError::MissingInput("C:\\missing.shp".into()),
            SafetyError::ExistingOutput("C:\\out.shp".into()),
            SafetyError::OutputMismatch,
            SafetyError::DependencyCycle,
        ] {
            assert!(is_replannable(&OrchestratorError::Safety(safety)));
        }
        // 结构性错误不该烧 replan。
        assert!(!is_replannable(&OrchestratorError::Safety(
            SafetyError::EmptyPlan
        )));
        assert!(!is_replannable(&OrchestratorError::Cancelled));
        // 写中失败绝不能 replan。
        assert!(!is_replannable(&OrchestratorError::Worker(
            WorkerError::Execution {
                message: "mid-write".into(),
                write_started: true,
                severe: true,
            }
        )));
    }
}
