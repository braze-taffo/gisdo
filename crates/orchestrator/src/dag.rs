//! 计划的 DAG 执行：波次推导、并行分组执行、原生（Rust）工具与结果收集。

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::future::join_all;
use gisdo_domain::{AutonomyMode, PlanStep, RuntimeKind, StepResult, TaskPlan};
use gisdo_safety::{SafetyError, ToolRegistry};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::OrchestratorError;

/// 写入类计划是否需要用户确认。ConfirmWrites 模式下读写属性以
/// 工具注册表为准，未知工具按写入处理（宁可多问一次）；
/// 破坏性工具（Delete 族）虽无输出参数，也必须确认。
pub fn needs_plan_confirmation(
    plan: &TaskPlan,
    registry: &ToolRegistry,
    autonomy: AutonomyMode,
) -> bool {
    match autonomy {
        AutonomyMode::Autonomous => false,
        AutonomyMode::ConfirmEveryStep => !plan.steps.is_empty(),
        AutonomyMode::ConfirmWrites => plan.steps.iter().any(|step| {
            registry.is_write(&step.tool).unwrap_or(true)
                || registry.is_destructive(&step.tool).unwrap_or(false)
        }),
    }
}

/// 按依赖关系推导可并行波次；引用不存在的依赖或循环依赖直接报错。
pub fn execution_waves(plan: &TaskPlan) -> Result<Vec<Vec<PlanStep>>, SafetyError> {
    let ids: BTreeSet<_> = plan.steps.iter().map(|s| s.id.as_str()).collect();
    for step in &plan.steps {
        for dependency in &step.depends_on {
            if !ids.contains(dependency.as_str()) {
                return Err(SafetyError::MissingDependency {
                    step: step.id.clone(),
                    dependency: dependency.clone(),
                });
            }
        }
    }
    let mut remaining: BTreeMap<_, _> = plan
        .steps
        .iter()
        .map(|s| (s.id.clone(), s.clone()))
        .collect();
    let mut completed = BTreeSet::new();
    let mut waves = Vec::new();
    while !remaining.is_empty() {
        let ready: Vec<_> = remaining
            .values()
            .filter(|s| s.depends_on.iter().all(|d| completed.contains(d)))
            .cloned()
            .collect();
        if ready.is_empty() {
            return Err(SafetyError::DependencyCycle);
        }
        for step in &ready {
            remaining.remove(&step.id);
            completed.insert(step.id.clone());
        }
        waves.push(ready);
    }
    Ok(waves)
}

#[async_trait::async_trait]
pub trait ExecutionBackend: Send + Sync {
    async fn inspect_paths(
        &self,
        runtime: RuntimeKind,
        task_id: uuid::Uuid,
        roots: Vec<std::path::PathBuf>,
    ) -> Result<Value, OrchestratorError>;
    async fn execute_group(
        &self,
        runtime: RuntimeKind,
        task_id: uuid::Uuid,
        hash: &str,
        steps: Vec<PlanStep>,
    ) -> Result<Vec<Value>, OrchestratorError>;
    async fn cancel(&self, runtime: RuntimeKind);
}

pub struct DagExecutor<B: ExecutionBackend> {
    backend: Arc<B>,
}

impl<B: ExecutionBackend> DagExecutor<B> {
    pub fn new(backend: Arc<B>) -> Self {
        Self { backend }
    }

    pub async fn execute(
        &self,
        task_id: uuid::Uuid,
        plan: &TaskPlan,
        hash: &str,
        cancel: &CancellationToken,
        emit: &(dyn Fn(crate::OrchestratorEvent) + Send + Sync),
    ) -> Result<Vec<StepResult>, OrchestratorError> {
        let mut all_results = Vec::new();
        for wave in execution_waves(plan)? {
            if cancel.is_cancelled() {
                return Err(OrchestratorError::Cancelled);
            }
            let mut by_runtime: HashMap<RuntimeKind, Vec<PlanStep>> = HashMap::new();
            for step in wave {
                emit(crate::OrchestratorEvent::StepStarted {
                    task_id,
                    step_id: step.id.clone(),
                });
                by_runtime.entry(step.runtime).or_default().push(step);
            }
            let active_runtimes: Vec<_> = by_runtime.keys().copied().collect();
            let futures = by_runtime.into_iter().map(|(runtime, steps)| {
                let backend = self.backend.clone();
                let hash = hash.to_owned();
                async move {
                    let started = Instant::now();
                    let values = backend
                        .execute_group(runtime, task_id, &hash, steps.clone())
                        .await?;
                    let results = steps
                        .into_iter()
                        .enumerate()
                        .map(|(index, step)| StepResult {
                            step_id: step.id,
                            ok: true,
                            summary: values
                                .get(index)
                                .cloned()
                                .unwrap_or_else(|| json!({"ok":true})),
                            artifacts: values.get(index).map(result_artifacts).unwrap_or_default(),
                            duration_ms: started.elapsed().as_millis() as u64,
                        })
                        .collect::<Vec<_>>();
                    Ok::<_, OrchestratorError>(results)
                }
            });
            let mut futures = join_all(futures);
            let grouped = tokio::select! {
                groups = &mut futures => groups,
                _ = cancel.cancelled() => {
                    join_all(active_runtimes.into_iter().map(|runtime| self.backend.cancel(runtime))).await;
                    // 等待在飞请求观察到进程被杀后走完回收清理；
                    // 直接丢弃 future 会把死进程留在 slot 里，让下一个任务撞上坏管道。
                    let _ = tokio::time::timeout(Duration::from_secs(10), futures).await;
                    return Err(OrchestratorError::Cancelled);
                }
            };
            // 波次内部分失败：先排空所有组、保住成功组的结果与事件，
            // 再返回首个错误。提前 return 会把已成功步骤的产物凭空抹掉，
            // 让重规划重跑它们并撞上"输出已存在"。
            let mut first_error: Option<OrchestratorError> = None;
            for group in grouped {
                match group {
                    Ok(results) => {
                        for result in results {
                            emit(crate::OrchestratorEvent::StepCompleted {
                                task_id,
                                result: result.clone(),
                            });
                            all_results.push(result);
                        }
                    }
                    Err(error) => {
                        first_error.get_or_insert(error);
                    }
                }
            }
            if let Some(error) = first_error {
                return Err(error);
            }
        }
        Ok(all_results)
    }
}

/// Rust 原生步骤（不经 Worker）。
pub fn execute_native_step(step: &PlanStep) -> Result<Value, OrchestratorError> {
    match step.tool.as_str() {
        "verify_png" => {
            let path = step
                .params
                .get("input")
                .and_then(Value::as_str)
                .ok_or_else(|| OrchestratorError::Backend("verify_png 缺少 input".into()))?;
            let bytes = std::fs::read(path)
                .map_err(|error| OrchestratorError::Backend(error.to_string()))?;
            if bytes.len() < 24 || &bytes[..8] != b"\x89PNG\r\n\x1a\n" {
                return Err(OrchestratorError::Backend(format!("无效 PNG：{path}")));
            }
            let width = u32::from_be_bytes(bytes[16..20].try_into().expect("four bytes"));
            let height = u32::from_be_bytes(bytes[20..24].try_into().expect("four bytes"));
            if width < 16 || height < 16 {
                return Err(OrchestratorError::Backend(format!(
                    "PNG 尺寸过小：{width}x{height}"
                )));
            }
            Ok(json!({"ok":true,"path":path,"width":width,"height":height,"bytes":bytes.len()}))
        }
        other => Err(OrchestratorError::Backend(format!(
            "Rust 原生工具尚未开放：{other}"
        ))),
    }
}

pub fn result_artifacts(value: &Value) -> Vec<std::path::PathBuf> {
    let mut paths: Vec<_> = value
        .get("outputs")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|output| output.get("path").and_then(Value::as_str))
        .map(std::path::PathBuf::from)
        .collect();
    if let Some(path) = value.pointer("/validation/path").and_then(Value::as_str) {
        paths.push(path.into());
    }
    paths
}

#[cfg(test)]
mod tests {
    use super::*;
    use gisdo_domain::ValidationPolicy;
    use serde_json::json;
    use uuid::Uuid;

    fn native_step(id: &str, depends_on: &[&str]) -> PlanStep {
        PlanStep {
            id: id.into(),
            stage: None,
            requirement_refs: vec![],
            runtime: RuntimeKind::Native,
            tool: "verify_png".into(),
            params: json!({"input": "x"}),
            depends_on: depends_on.iter().map(|s| (*s).into()).collect(),
            validation: ValidationPolicy::Png,
        }
    }

    fn plan(steps: Vec<PlanStep>) -> TaskPlan {
        TaskPlan {
            version: 1,
            id: Uuid::nil(),
            goal: "clip".into(),
            expected_outputs: vec![],
            steps,
        }
    }

    #[test]
    fn dag_builds_parallel_waves() {
        let waves = execution_waves(&plan(vec![
            native_step("project", &[]),
            native_step("clip", &["project"]),
            native_step("inspect", &[]),
        ]))
        .unwrap();
        assert_eq!(waves.len(), 2);
        assert_eq!(waves[0].len(), 2);
        assert_eq!(waves[1][0].id, "clip");
    }

    #[test]
    fn confirmation_policy_uses_registry_write_flag() {
        let registry = ToolRegistry::builtin();
        let read_plan = plan(vec![native_step("a", &[])]);
        assert!(!needs_plan_confirmation(
            &read_plan,
            &registry,
            AutonomyMode::ConfirmWrites
        ));
        assert!(needs_plan_confirmation(
            &read_plan,
            &registry,
            AutonomyMode::ConfirmEveryStep
        ));
    }

    #[test]
    fn destructive_steps_force_confirmation_in_confirm_writes() {
        use gisdo_safety::ToolSpec;
        let registry = ToolRegistry::new([ToolSpec {
            name: "management.Delete".into(),
            runtimes: vec![RuntimeKind::Pro],
            required_params: vec!["in_data".into()],
            input_params: vec!["in_data".into()],
            output_params: vec![],
            derived_outputs: Vec::new(),
            write: false,
            destructive: true,
            default_validation: ValidationPolicy::None,
        }]);
        let delete_plan = plan(vec![PlanStep {
            id: "del".into(),
            stage: None,
            requirement_refs: vec![],
            runtime: RuntimeKind::Pro,
            tool: "management.Delete".into(),
            params: json!({"in_data": "C:\\tmp\\scratch.gdb"}),
            depends_on: vec![],
            validation: ValidationPolicy::None,
        }]);
        // Delete 无输出参数（write=false），但破坏性标记必须让它
        // 在 ConfirmWrites 模式下同样要求确认。
        assert!(needs_plan_confirmation(
            &delete_plan,
            &registry,
            AutonomyMode::ConfirmWrites
        ));
        assert!(!needs_plan_confirmation(
            &delete_plan,
            &registry,
            AutonomyMode::Autonomous
        ));
    }
}
