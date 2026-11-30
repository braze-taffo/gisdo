//! 编排器全循环集成测试：fake Planner/Backend/Reporter 驱动完整状态机。
//!
//! 覆盖：规划→确认→执行→汇报、needs_input、replan、取消、哈希不匹配、
//! 写中失败 Uncertain 分类。这些是修改协议/门禁/执行语义时的回归网。

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use gisdo_domain::{
    AutonomyMode, PlanOutcome, PlanStep, RuntimeKind, TaskPlan, TaskStatus, ValidationPolicy,
};
use gisdo_orchestrator::{
    ExecutionBackend, Orchestrator, OrchestratorError, OrchestratorEvent, PlannedOutcome, Planner,
    ReportedOutput, Reporter,
};
use gisdo_safety::ToolRegistry;
use gisdo_worker_client::WorkerError;
use serde_json::{Value, json};
use tokio::sync::{Mutex, broadcast};
use uuid::Uuid;

// ---------- fakes ----------

type PlannerOutcome = Result<PlannedOutcome, OrchestratorError>;

struct FakePlanner {
    outcomes: Mutex<VecDeque<PlannerOutcome>>,
    calls: Mutex<usize>,
    last_context: Mutex<Value>,
}

impl FakePlanner {
    fn new(outcomes: Vec<PlannerOutcome>) -> Self {
        Self {
            outcomes: Mutex::new(outcomes.into()),
            calls: Mutex::new(0),
            last_context: Mutex::new(Value::Null),
        }
    }

    async fn call_count(&self) -> usize {
        *self.calls.lock().await
    }

    async fn last_context(&self) -> Value {
        self.last_context.lock().await.clone()
    }
}

#[async_trait::async_trait]
impl Planner for FakePlanner {
    async fn create_plan(&self, context: &Value) -> PlannerOutcome {
        *self.calls.lock().await += 1;
        *self.last_context.lock().await = context.clone();
        let mut outcomes = self.outcomes.lock().await;
        if outcomes.is_empty() {
            return Err(OrchestratorError::Backend(
                "planner outcomes exhausted".into(),
            ));
        }
        outcomes.pop_front().expect("non-empty")
    }
}

#[derive(Default)]
struct FakeBackend {
    executed: Mutex<Vec<String>>,
    /// step_id -> (message, write_started, severe)
    fail_on: Mutex<HashMap<String, (String, bool, bool)>>,
}

impl FakeBackend {
    fn fail_on(step_id: &str, message: &str, write_started: bool, severe: bool) -> Self {
        Self {
            executed: Mutex::new(Vec::new()),
            fail_on: Mutex::new(
                [(
                    step_id.to_string(),
                    (message.to_string(), write_started, severe),
                )]
                .into(),
            ),
        }
    }

    async fn executed_ids(&self) -> Vec<String> {
        self.executed.lock().await.clone()
    }
}

#[async_trait::async_trait]
impl ExecutionBackend for FakeBackend {
    async fn inspect_paths(
        &self,
        _runtime: RuntimeKind,
        _task_id: Uuid,
        _roots: Vec<std::path::PathBuf>,
    ) -> Result<Value, OrchestratorError> {
        Ok(json!({"dataset_count": 0, "datasets": []}))
    }

    async fn execute_group(
        &self,
        _runtime: RuntimeKind,
        _task_id: Uuid,
        _hash: &str,
        steps: Vec<PlanStep>,
    ) -> Result<Vec<Value>, OrchestratorError> {
        let mut results = Vec::new();
        for step in &steps {
            // 失败注入是一次性的：只让首次执行失败，replan 后放行。
            if let Some((message, write_started, severe)) =
                self.fail_on.lock().await.remove(&step.id)
            {
                return Err(OrchestratorError::Worker(WorkerError::Execution {
                    message,
                    write_started,
                    severe,
                }));
            }
            self.executed.lock().await.push(step.id.clone());
            results.push(json!({"ok": true, "outputs": []}));
        }
        Ok(results)
    }

    async fn cancel(&self, _runtime: RuntimeKind) {}
}

struct FakeReporter;

#[async_trait::async_trait]
impl Reporter for FakeReporter {
    async fn report(
        &self,
        _summary: &Value,
        _emit: &(dyn Fn(String) + Send + Sync),
    ) -> Result<ReportedOutput, OrchestratorError> {
        Ok(ReportedOutput {
            text: "fake-report".into(),
            metrics: None,
        })
    }
}

// ---------- helpers ----------

fn outcome(plan: TaskPlan) -> PlannerOutcome {
    Ok(PlannedOutcome {
        outcome: PlanOutcome::Ready { plan },
        metrics: None,
    })
}

fn needs_input(question: &str) -> PlannerOutcome {
    Ok(PlannedOutcome {
        outcome: PlanOutcome::NeedsInput {
            question: question.into(),
            options: vec![],
        },
        metrics: None,
    })
}

/// 单写步骤计划；ConfirmWrites 模式下会要求确认。
fn write_plan(dir: &std::path::Path, step_id: &str) -> TaskPlan {
    TaskPlan {
        version: 1,
        id: Uuid::new_v4(),
        goal: "integration".into(),
        expected_outputs: vec![],
        steps: vec![PlanStep {
            id: step_id.into(),
            stage: None,
            requirement_refs: vec![],
            runtime: RuntimeKind::Native,
            tool: "test.write".into(),
            params: json!({"output": dir.join("out.bin")}),
            depends_on: vec![],
            validation: ValidationPolicy::None,
        }],
    }
}

fn write_registry() -> Arc<ToolRegistry> {
    use gisdo_safety::ToolSpec;
    Arc::new(ToolRegistry::new([ToolSpec {
        name: "test.write".into(),
        runtimes: vec![RuntimeKind::Native],
        required_params: vec!["output".into()],
        input_params: vec![],
        output_params: vec!["output".into()],
        derived_outputs: Vec::new(),
        write: true,
        destructive: false,
        default_validation: ValidationPolicy::None,
    }]))
}

type TestOrchestrator = Orchestrator<FakePlanner, FakeBackend, FakeReporter>;

fn orchestrator(
    planner: FakePlanner,
    backend: FakeBackend,
    registry: Arc<ToolRegistry>,
) -> (
    Arc<TestOrchestrator>,
    broadcast::Receiver<OrchestratorEvent>,
    Arc<FakeBackend>,
) {
    let backend = Arc::new(backend);
    let orchestrator = Orchestrator::new(
        Arc::new(planner),
        backend.clone(),
        Arc::new(FakeReporter),
        registry,
        AutonomyMode::ConfirmWrites,
    );
    let events = orchestrator.subscribe();
    (orchestrator, events, backend)
}

async fn wait_status(
    orchestrator: &Orchestrator<FakePlanner, FakeBackend, FakeReporter>,
    task_id: Uuid,
    predicate: impl Fn(&TaskStatus) -> bool,
) -> TaskStatus {
    for _ in 0..200 {
        if let Some(record) = orchestrator.get_task(task_id).await
            && predicate(&record.status)
        {
            return record.status;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let status = orchestrator
        .get_task(task_id)
        .await
        .map(|record| record.status)
        .unwrap_or(TaskStatus::Failed);
    panic!("状态等待超时，最后状态 {status:?}")
}

async fn next_event_matching(
    events: &mut broadcast::Receiver<OrchestratorEvent>,
    timeout: Duration,
    predicate: impl Fn(&OrchestratorEvent) -> bool,
) -> OrchestratorEvent {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        let event = tokio::time::timeout(remaining, events.recv())
            .await
            .expect("事件等待超时")
            .expect("事件通道关闭");
        if predicate(&event) {
            return event;
        }
    }
}

#[tokio::test]
async fn happy_path_plan_approve_execute_report() {
    let dir = tempfile::tempdir().unwrap();
    let registry = write_registry();
    let (orchestrator, mut events, backend) = orchestrator(
        FakePlanner::new(vec![outcome(write_plan(dir.path(), "s1"))]),
        FakeBackend::default(),
        registry,
    );
    let task_id = orchestrator
        .start_task(None, "goal".into(), json!({"goal":"goal"}))
        .await;

    // ConfirmWrites：写入计划必须先到 AwaitingApproval，未经确认不得执行。
    let event = next_event_matching(&mut events, Duration::from_secs(5), |event| {
        matches!(event, OrchestratorEvent::PlanReady { .. })
    })
    .await;
    let (plan_hash, plan) = match &event {
        OrchestratorEvent::PlanReady {
            plan_hash, plan, ..
        } => (plan_hash.clone(), plan.clone()),
        other => panic!("期望 PlanReady，实际 {other:?}"),
    };
    assert_eq!(backend.executed_ids().await, Vec::<String>::new());

    orchestrator.approve_plan(task_id, plan_hash).await.unwrap();
    let status = wait_status(&orchestrator, task_id, |status| {
        matches!(status, TaskStatus::Completed | TaskStatus::Failed)
    })
    .await;
    assert_eq!(status, TaskStatus::Completed);
    assert_eq!(backend.executed_ids().await, vec!["s1".to_string()]);

    let event = next_event_matching(&mut events, Duration::from_secs(5), |event| {
        matches!(event, OrchestratorEvent::TaskCompleted { .. })
    })
    .await;
    match event {
        OrchestratorEvent::TaskCompleted {
            report, results, ..
        } => {
            assert_eq!(report, "fake-report");
            assert_eq!(results.len(), 1);
        }
        other => panic!("期望 TaskCompleted，实际 {other:?}"),
    }
    // 确认前泄露的计划字段应与确认时一致（前端展示即所执行）。
    assert_eq!(plan.steps.len(), 1);
}

#[tokio::test]
async fn needs_input_then_answer_completes() {
    let dir = tempfile::tempdir().unwrap();
    let (orchestrator, mut events, _backend) = orchestrator(
        FakePlanner::new(vec![
            needs_input("缓冲距离是多少？"),
            outcome(write_plan(dir.path(), "s1")),
        ]),
        FakeBackend::default(),
        write_registry(),
    );
    let task_id = orchestrator
        .start_task(None, "goal".into(), json!({"goal":"goal"}))
        .await;

    let event = next_event_matching(&mut events, Duration::from_secs(5), |event| {
        matches!(event, OrchestratorEvent::TaskQuestion { .. })
    })
    .await;
    assert!(matches!(event, OrchestratorEvent::TaskQuestion { .. }));

    orchestrator
        .answer_question(task_id, "500 米".into())
        .await
        .unwrap();
    let event = next_event_matching(&mut events, Duration::from_secs(5), |event| {
        matches!(event, OrchestratorEvent::PlanReady { .. })
    })
    .await;
    let plan_hash = match &event {
        OrchestratorEvent::PlanReady { plan_hash, .. } => plan_hash.clone(),
        other => panic!("期望 PlanReady，实际 {other:?}"),
    };
    orchestrator.approve_plan(task_id, plan_hash).await.unwrap();
    let status = wait_status(&orchestrator, task_id, |status| {
        matches!(status, TaskStatus::Completed | TaskStatus::Failed)
    })
    .await;
    assert_eq!(status, TaskStatus::Completed);
}

#[tokio::test]
async fn pre_write_failure_replans_once_then_completes() {
    let dir = tempfile::tempdir().unwrap();
    let plan = write_plan(dir.path(), "s1");
    // replan 后仍要过校验：两次计划内容一致即可（fake backend 不产文件）。
    let (orchestrator, mut events, backend) = orchestrator(
        FakePlanner::new(vec![outcome(plan.clone()), outcome(plan)]),
        FakeBackend::fail_on("s1", "transient", false, false),
        write_registry(),
    );
    let task_id = orchestrator
        .start_task(None, "goal".into(), json!({"goal":"goal"}))
        .await;

    // 第一次确认。
    let event = next_event_matching(&mut events, Duration::from_secs(5), |event| {
        matches!(event, OrchestratorEvent::PlanReady { .. })
    })
    .await;
    let hash = match &event {
        OrchestratorEvent::PlanReady { plan_hash, .. } => plan_hash.clone(),
        other => panic!("期望 PlanReady，实际 {other:?}"),
    };
    orchestrator.approve_plan(task_id, hash).await.unwrap();

    // 写前失败触发重规划：第二次确认后成功。
    let event = next_event_matching(&mut events, Duration::from_secs(5), |event| {
        matches!(event, OrchestratorEvent::PlanReady { .. })
    })
    .await;
    let hash = match &event {
        OrchestratorEvent::PlanReady { plan_hash, .. } => plan_hash.clone(),
        other => panic!("期望 replan 后再次 PlanReady，实际 {other:?}"),
    };
    orchestrator.approve_plan(task_id, hash).await.unwrap();

    let status = wait_status(&orchestrator, task_id, |status| {
        matches!(status, TaskStatus::Completed | TaskStatus::Failed)
    })
    .await;
    assert_eq!(status, TaskStatus::Completed);
    // 首次尝试被失败注入拦截（未计入 executed），replan 后成功执行一次。
    assert_eq!(backend.executed_ids().await, vec!["s1".to_string()]);
}

#[tokio::test]
async fn cancel_while_awaiting_approval_ends_cancelled_without_failure_event() {
    let dir = tempfile::tempdir().unwrap();
    let (orchestrator, mut events, _backend) = orchestrator(
        FakePlanner::new(vec![outcome(write_plan(dir.path(), "s1"))]),
        FakeBackend::default(),
        write_registry(),
    );
    let task_id = orchestrator
        .start_task(None, "goal".into(), json!({"goal":"goal"}))
        .await;
    let event = next_event_matching(&mut events, Duration::from_secs(5), |event| {
        matches!(event, OrchestratorEvent::PlanReady { .. })
    })
    .await;
    assert!(matches!(event, OrchestratorEvent::PlanReady { .. }));

    orchestrator.cancel_task(task_id).await.unwrap();
    let status = wait_status(&orchestrator, task_id, |status| {
        matches!(
            status,
            TaskStatus::Cancelled | TaskStatus::Failed | TaskStatus::Uncertain
        )
    })
    .await;
    assert_eq!(status, TaskStatus::Cancelled);

    // 纯取消不补发 TaskFailed（前端依赖此约定）。
    tokio::time::sleep(Duration::from_millis(100)).await;
    while let Ok(event) = events.try_recv() {
        assert!(
            !matches!(event, OrchestratorEvent::TaskFailed { .. }),
            "纯取消不应发 TaskFailed: {event:?}"
        );
    }
}

#[tokio::test]
async fn wrong_hash_is_rejected_and_fails_task() {
    let dir = tempfile::tempdir().unwrap();
    let (orchestrator, mut events, backend) = orchestrator(
        FakePlanner::new(vec![outcome(write_plan(dir.path(), "s1"))]),
        FakeBackend::default(),
        write_registry(),
    );
    let task_id = orchestrator
        .start_task(None, "goal".into(), json!({"goal":"goal"}))
        .await;
    let event = next_event_matching(&mut events, Duration::from_secs(5), |event| {
        matches!(event, OrchestratorEvent::PlanReady { .. })
    })
    .await;
    assert!(matches!(event, OrchestratorEvent::PlanReady { .. }));

    orchestrator
        .approve_plan(task_id, "deadbeef".into())
        .await
        .unwrap();
    let status = wait_status(&orchestrator, task_id, |status| {
        matches!(status, TaskStatus::Failed)
    })
    .await;
    assert_eq!(status, TaskStatus::Failed);
    assert_eq!(backend.executed_ids().await, Vec::<String>::new());
}

#[tokio::test]
async fn write_started_failure_marks_task_uncertain() {
    let dir = tempfile::tempdir().unwrap();
    let (orchestrator, mut events, _backend) = orchestrator(
        FakePlanner::new(vec![outcome(write_plan(dir.path(), "s1"))]),
        FakeBackend::fail_on("s1", "crashed mid-write", true, true),
        write_registry(),
    );
    let task_id = orchestrator
        .start_task(None, "goal".into(), json!({"goal":"goal"}))
        .await;
    let event = next_event_matching(&mut events, Duration::from_secs(5), |event| {
        matches!(event, OrchestratorEvent::PlanReady { .. })
    })
    .await;
    let hash = match &event {
        OrchestratorEvent::PlanReady { plan_hash, .. } => plan_hash.clone(),
        other => panic!("期望 PlanReady，实际 {other:?}"),
    };
    orchestrator.approve_plan(task_id, hash).await.unwrap();

    let status = wait_status(&orchestrator, task_id, |status| {
        matches!(status, TaskStatus::Uncertain | TaskStatus::Failed)
    })
    .await;
    assert_eq!(status, TaskStatus::Uncertain);

    // Uncertain 必须携带不确定产物清单。
    let event = next_event_matching(&mut events, Duration::from_secs(5), |event| {
        matches!(event, OrchestratorEvent::TaskFailed { .. })
    })
    .await;
    match event {
        OrchestratorEvent::TaskFailed {
            uncertain_outputs, ..
        } => {
            assert_eq!(uncertain_outputs.len(), 1);
        }
        other => panic!("期望 TaskFailed，实际 {other:?}"),
    }
}

#[tokio::test]
async fn planner_llm_failure_replans_and_completes() {
    let dir = tempfile::tempdir().unwrap();
    // 第一次规划返回 LLM 限流错误，第二次给出计划；Autonomous 模式免确认，
    // 便于把断言集中在“规划错误可重试”上。
    let planner = Arc::new(FakePlanner::new(vec![
        Err(OrchestratorError::Llm(gisdo_llm::LlmError::Http {
            status: reqwest::StatusCode::TOO_MANY_REQUESTS,
            body: String::new(),
        })),
        outcome(write_plan(dir.path(), "s1")),
    ]));
    let registry = write_registry();
    let backend = Arc::new(FakeBackend::default());
    let orchestrator = Orchestrator::new(
        planner.clone(),
        backend.clone(),
        Arc::new(FakeReporter),
        registry,
        AutonomyMode::Autonomous,
    );
    let task_id = orchestrator
        .start_task(None, "goal".into(), json!({"goal":"goal"}))
        .await;
    let status = wait_status(&orchestrator, task_id, |status| {
        matches!(status, TaskStatus::Completed | TaskStatus::Failed)
    })
    .await;
    assert_eq!(status, TaskStatus::Completed);
    assert_eq!(backend.executed_ids().await, vec!["s1".to_string()]);
    assert_eq!(planner.call_count().await, 2, "限流后应重试一次规划");
}

#[tokio::test]
async fn partial_wave_failure_preserves_successful_steps_and_feeds_back() {
    let dir = tempfile::tempdir().unwrap();
    // 同一波次两个运行时组：Native 成功、Pro 失败一次后 replan 放行。
    use gisdo_safety::ToolSpec;
    let registry = Arc::new(ToolRegistry::new([
        ToolSpec {
            name: "test.write".into(),
            runtimes: vec![RuntimeKind::Native],
            required_params: vec!["output".into()],
            input_params: vec![],
            output_params: vec!["output".into()],
            derived_outputs: Vec::new(),
            write: true,
            destructive: false,
            default_validation: ValidationPolicy::None,
        },
        ToolSpec {
            name: "test.write_pro".into(),
            runtimes: vec![RuntimeKind::Pro],
            required_params: vec!["output".into()],
            input_params: vec![],
            output_params: vec!["output".into()],
            derived_outputs: Vec::new(),
            write: true,
            destructive: false,
            default_validation: ValidationPolicy::None,
        },
    ]));
    let multi_step =
        |first_id: &str, second_id: &str, first_out: &str, second_out: &str| TaskPlan {
            version: 1,
            id: Uuid::new_v4(),
            goal: "wave".into(),
            expected_outputs: vec![],
            steps: vec![
                PlanStep {
                    id: first_id.into(),
                    stage: None,
                    requirement_refs: vec![],
                    runtime: RuntimeKind::Native,
                    tool: "test.write".into(),
                    params: json!({"output": dir.path().join(first_out)}),
                    depends_on: vec![],
                    validation: ValidationPolicy::None,
                },
                PlanStep {
                    id: second_id.into(),
                    stage: None,
                    requirement_refs: vec![],
                    runtime: RuntimeKind::Pro,
                    tool: "test.write_pro".into(),
                    params: json!({"output": dir.path().join(second_out)}),
                    depends_on: vec![],
                    validation: ValidationPolicy::None,
                },
            ],
        };
    let planner = Arc::new(FakePlanner::new(vec![
        outcome(multi_step("s_native", "s_pro", "a.bin", "b.bin")),
        outcome(multi_step("s_native2", "s_pro", "c.bin", "b.bin")),
    ]));
    let backend = Arc::new(FakeBackend::fail_on("s_pro", "transient", false, false));
    let orchestrator = Orchestrator::new(
        planner.clone(),
        backend.clone(),
        Arc::new(FakeReporter),
        registry,
        AutonomyMode::Autonomous,
    );
    let task_id = orchestrator
        .start_task(None, "goal".into(), json!({"goal":"goal"}))
        .await;
    let status = wait_status(&orchestrator, task_id, |status| {
        matches!(status, TaskStatus::Completed | TaskStatus::Failed)
    })
    .await;
    assert_eq!(status, TaskStatus::Completed);

    // replan 前的成功步骤（s_native）必须反馈给 planner。
    let context = planner.last_context().await;
    let completed = context
        .pointer("/completed_steps/steps")
        .expect("completed_steps 缺失");
    let ids: Vec<&str> = completed
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|step| step.get("step_id").and_then(Value::as_str))
        .collect();
    assert!(
        ids.contains(&"s_native"),
        "成功步骤应反馈给 planner: {ids:?}"
    );
    // 反馈须明确警告不要复用产物路径。
    let note = context
        .pointer("/completed_steps/note")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(note.contains("输出路径"));

    // 执行痕迹：s_native 首轮成功、s_pro replan 后成功、s_native2 二轮执行。
    let executed = backend.executed_ids().await;
    assert!(executed.contains(&"s_native".to_string()));
    assert!(executed.contains(&"s_pro".to_string()));
    assert!(executed.contains(&"s_native2".to_string()));
}

#[tokio::test]
async fn safety_validation_error_triggers_replan_and_completes() {
    let dir = tempfile::tempdir().unwrap();
    let bad_plan = TaskPlan {
        version: 1,
        id: Uuid::new_v4(),
        goal: "bad-first".into(),
        expected_outputs: vec![],
        steps: vec![PlanStep {
            id: "bad_step".into(),
            stage: None,
            requirement_refs: vec![],
            runtime: RuntimeKind::Native,
            tool: "hallucinated.Tool".into(),
            params: json!({}),
            depends_on: vec![],
            validation: ValidationPolicy::None,
        }],
    };
    let good_plan = write_plan(dir.path(), "good_step");
    let planner = Arc::new(FakePlanner::new(vec![
        outcome(bad_plan),
        outcome(good_plan),
    ]));
    let backend = Arc::new(FakeBackend::default());
    let orchestrator = Orchestrator::new(
        planner.clone(),
        backend.clone(),
        Arc::new(FakeReporter),
        write_registry(),
        AutonomyMode::Autonomous,
    );
    let task_id = orchestrator
        .start_task(None, "goal".into(), json!({"goal":"goal"}))
        .await;
    let status = wait_status(&orchestrator, task_id, |status| {
        matches!(status, TaskStatus::Completed | TaskStatus::Failed)
    })
    .await;
    assert_eq!(status, TaskStatus::Completed);
    assert_eq!(
        planner.call_count().await,
        2,
        "安全校验失败应触发重规划自纠"
    );
    assert_eq!(backend.executed_ids().await, vec!["good_step".to_string()]);
    let ctx = planner.last_context().await;
    assert!(
        ctx["previous_failure"]
            .as_str()
            .unwrap_or_default()
            .contains("hallucinated.Tool")
    );
}

#[tokio::test]
async fn direct_answer_outcome_completes_without_execution() {
    let planner = FakePlanner::new(vec![Ok(PlannedOutcome {
        outcome: PlanOutcome::Answer {
            content: "当前目录共有 2 个 WGS84 要素类。".into(),
        },
        metrics: None,
    })]);
    let (orchestrator, mut events, backend) =
        orchestrator(planner, FakeBackend::default(), write_registry());
    let task_id = orchestrator
        .start_task(
            None,
            "这里有什么数据？".into(),
            json!({"goal":"这里有什么数据？"}),
        )
        .await;
    let status = wait_status(&orchestrator, task_id, |status| {
        matches!(status, TaskStatus::Completed | TaskStatus::Failed)
    })
    .await;
    assert_eq!(status, TaskStatus::Completed);
    assert!(backend.executed_ids().await.is_empty());
    let event = next_event_matching(&mut events, Duration::from_secs(5), |event| {
        matches!(event, OrchestratorEvent::TaskCompleted { .. })
    })
    .await;
    match event {
        OrchestratorEvent::TaskCompleted {
            report, results, ..
        } => {
            assert!(report.contains("WGS84"));
            assert!(results.is_empty());
        }
        other => panic!("期望 TaskCompleted，实际 {other:?}"),
    }
}
