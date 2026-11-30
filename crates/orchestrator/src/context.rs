//! 规划上下文组装：数据勘察、文档语料、路径提取与澄清记录。
//!
//! 这一层只负责把“用户目标 + 本机实况”填充进传给 Planner 的 context JSON，
//! 不做任何业务判断；何时提问见 `gates`，执行见 `dag`。

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use chrono::Utc;
use gisdo_document_intake::{
    DEFAULT_MAX_CORPUS_CHARACTERS, DEFAULT_MAX_DOCUMENT_CHARACTERS, DEFAULT_MAX_DOCUMENTS,
    extract_corpus,
};
use gisdo_domain::RuntimeKind;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::skills::{DOCUMENT_INTAKE_CONTRACT, DOCUMENT_INTAKE_SKILL};
use crate::{OrchestratorError, OrchestratorEvent};

/// 把只读勘察结果写进 context。返回成功勘察所用的运行时（供偏好记忆）。
pub(crate) async fn enrich_with_inventory<B: crate::dag::ExecutionBackend>(
    backend: &B,
    emit: &(dyn Fn(OrchestratorEvent) + Send + Sync),
    task_id: Uuid,
    context: &mut Value,
    preferred: RuntimeKind,
) -> Option<RuntimeKind> {
    let roots = discovery_roots(context);
    context["discovery_policy"] = json!({
        "instruction": "Use inspected datasets rather than container folders. Infer dataset roles and CRS transformations from metadata. Ask only when a material ambiguity remains after inspection.",
        "question_budget": "zero_for_discoverable_facts",
        "output_suffix": Utc::now().format("%Y%m%d_%H%M%S").to_string(),
    });
    if roots.is_empty() {
        context["data_inventory"] = json!({
            "roots": [],
            "datasets": [],
            "note": "No existing local path could be extracted from the task or project context."
        });
        return None;
    }
    emit(OrchestratorEvent::LogLine {
        task_id,
        line: format!("正在检查 {} 个数据位置…", roots.len()),
    });
    let fallback = match preferred {
        RuntimeKind::Pro => RuntimeKind::Arcmap,
        _ => RuntimeKind::Pro,
    };
    let mut failures: Vec<String> = Vec::new();
    for runtime in [preferred, fallback] {
        match backend.inspect_paths(runtime, task_id, roots.clone()).await {
            Ok(inventory) => {
                let count = inventory
                    .get("dataset_count")
                    .and_then(Value::as_u64)
                    .unwrap_or_default();
                context["data_inventory"] = inventory;
                context["inspection_runtime"] =
                    Value::String(format!("{runtime:?}").to_lowercase());
                emit(OrchestratorEvent::LogLine {
                    task_id,
                    line: format!("已识别 {count} 个可用数据集，正在决定处理方案…"),
                });
                return Some(runtime);
            }
            Err(OrchestratorError::Worker(gisdo_worker_client::WorkerError::NotConfigured(_))) => {
                // 未配置的运行时不必记录为失败——单 ArcMap 机器上不该
                // 在错误信息里出现 Pro。
            }
            Err(error) => {
                failures.push(format!("{runtime:?}: {error}"));
            }
        }
    }
    context["data_inventory"] = json!({
        "roots": roots,
        "datasets": [],
        "inspection_error": failures.join("; "),
    });
    None
}

/// 按触发条件把本机文档语料写进 context（document-intake Skill）。
pub(crate) async fn enrich_with_documents(
    emit: &(dyn Fn(OrchestratorEvent) + Send + Sync),
    task_id: Uuid,
    context: &mut Value,
) {
    if !document_intake_triggered(context) {
        return;
    }
    let roots = discovery_roots(context);
    emit(OrchestratorEvent::LogLine {
        task_id,
        line: "正在读取项目路线图与相关资料…".into(),
    });
    let extracted = tokio::task::spawn_blocking(move || {
        extract_corpus(
            &roots,
            DEFAULT_MAX_DOCUMENTS,
            DEFAULT_MAX_DOCUMENT_CHARACTERS,
            DEFAULT_MAX_CORPUS_CHARACTERS,
        )
    })
    .await;
    match extracted {
        Ok(corpus) => {
            let count = corpus.documents.len();
            let characters = corpus.total_characters;
            context["active_skills"] = json!([{
                "name": "document-intake",
                "instructions": DOCUMENT_INTAKE_SKILL,
                "reference": DOCUMENT_INTAKE_CONTRACT,
            }]);
            context["document_corpus"] = serde_json::to_value(corpus).unwrap_or_else(
                |error| json!({"documents":[], "extraction_error":error.to_string()}),
            );
            emit(OrchestratorEvent::LogLine {
                task_id,
                line: format!("已读取 {count} 份项目资料（{characters} 字符），正在整理交付要求…"),
            });
        }
        Err(error) => {
            context["document_corpus"] =
                json!({"documents":[], "extraction_error":error.to_string()});
        }
    }
}

/// 澄清问答写回 context，供 Planner 与参数门禁读取。
pub fn append_clarification(context: &mut Value, question: &str, answer: &str) {
    if !context.get("clarifications").is_some_and(Value::is_array) {
        context["clarifications"] = Value::Array(Vec::new());
    }
    if let Some(clarifications) = context
        .get_mut("clarifications")
        .and_then(Value::as_array_mut)
    {
        clarifications.push(json!({"question": question, "answer": answer}));
    }
    context["user_answer"] = Value::String(answer.to_owned());
}

pub fn document_intake_triggered(context: &Value) -> bool {
    let goal = context
        .get("goal")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_lowercase();
    let document_extension = [
        ".pdf", ".docx", ".pptx", ".xlsx", ".xls", ".ods", ".md", ".txt", ".csv", ".json", ".xml",
        ".html",
    ]
    .iter()
    .any(|extension| goal.contains(extension));
    document_extension
        || [
            "路线图",
            "任务书",
            "项目资料",
            "相关资料",
            "技术方案",
            "工作方案",
            "需求文档",
            "项目文档",
            "roadmap",
            "specification",
            "project brief",
        ]
        .iter()
        .any(|marker| goal.contains(marker))
}

/// 从目标文本与项目设置里提取真实存在的本机路径作为勘察根。
pub fn discovery_roots(context: &Value) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    for pointer in ["/goal", "/user_answer"] {
        if let Some(text) = context.pointer(pointer).and_then(Value::as_str) {
            candidates.extend(extract_existing_paths(text));
        }
    }
    if let Some(path) = context
        .pointer("/project/project_dir")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .filter(|path| path.exists())
    {
        candidates.push(path);
    }
    if let Some(paths) = context.get("paths").and_then(Value::as_array) {
        candidates.extend(
            paths
                .iter()
                .filter_map(Value::as_str)
                .map(PathBuf::from)
                .filter(|path| path.exists()),
        );
    }
    // Pro 插件同步的现场图层若携带真实磁盘路径且未附带空间参考元数据，
    // 纳入勘察根以便自动读取字段/坐标系；已带完整元数据的不重复扫整个 .gdb。
    if let Some(layers) = context
        .pointer("/pro_inventory/layers")
        .and_then(Value::as_array)
    {
        for layer in layers {
            if layer.get("spatial_reference").is_some_and(|v| !v.is_null()) {
                continue;
            }
            if let Some(source) = layer.get("data_source").and_then(Value::as_str) {
                let path = PathBuf::from(source);
                if path.exists() {
                    candidates.push(path);
                }
            }
        }
    }
    let mut seen = BTreeSet::new();
    candidates
        .into_iter()
        .filter(|path| seen.insert(path.to_string_lossy().replace('/', "\\").to_lowercase()))
        .take(24)
        .collect()
}

/// 从自然语言里提取 `X:\…` 形式的绝对路径，容忍中英文标点、引号与
/// 路径后缀粘连（“用 E:\a 和 E:\b 做裁剪”）。只返回真实存在的路径。
pub fn extract_existing_paths(text: &str) -> Vec<PathBuf> {
    let trimmed = text.trim_matches(|character: char| {
        character.is_whitespace()
            || matches!(character, '`' | '\'' | '"' | '，' | '。' | '；' | ';')
    });
    if Path::new(trimmed).is_absolute() && Path::new(trimmed).exists() {
        return vec![PathBuf::from(trimmed)];
    }
    let bytes = text.as_bytes();
    let mut starts = Vec::new();
    for index in 0..bytes.len().saturating_sub(2) {
        if bytes[index].is_ascii_alphabetic()
            && bytes[index + 1] == b':'
            && matches!(bytes[index + 2], b'\\' | b'/')
        {
            starts.push(index);
        }
    }
    let mut found = Vec::new();
    for (position, start) in starts.iter().copied().enumerate() {
        let next_start = starts.get(position + 1).copied().unwrap_or(text.len());
        let mut hard_end = next_start;
        for (offset, character) in text[start..next_start].char_indices() {
            if matches!(
                character,
                '\r' | '\n' | '`' | '\'' | '"' | '<' | '>' | '|' | '，' | '。' | '；' | ';'
            ) {
                hard_end = start + offset;
                break;
            }
        }
        let segment = &text[start..hard_end];
        let mut ends: Vec<usize> = segment.char_indices().map(|(index, _)| index).collect();
        ends.push(segment.len());
        for end in ends.into_iter().rev() {
            let candidate = segment[..end].trim_end_matches(|character: char| {
                character.is_whitespace()
                    || matches!(character, ',' | ':' | ')' | ']' | '}' | '、' | '和')
            });
            if candidate.len() < 3 {
                break;
            }
            let path = PathBuf::from(candidate);
            if path.is_absolute() && path.exists() {
                found.push(path);
                break;
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_existing_windows_paths_from_a_natural_language_goal() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("广州建筑");
        let boundary = temp.path().join("从化区矢量边界");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::create_dir_all(&boundary).unwrap();
        let goal = format!("请用 {} 和 {} 做裁剪", source.display(), boundary.display());
        let paths = extract_existing_paths(&goal);
        assert_eq!(paths, [source, boundary]);
    }

    #[test]
    fn roadmap_or_document_path_activates_document_intake() {
        assert!(document_intake_triggered(&json!({
            "goal":"按照项目路线图和相关资料完成整套制图"
        })));
        assert!(document_intake_triggered(&json!({
            "goal":"读取 E:\\项目\\任务书.pdf 后制作地图"
        })));
        assert!(!document_intake_triggered(&json!({
            "goal":"用从化边界裁剪建筑"
        })));
    }

    #[test]
    fn a_buffer_clarification_satisfies_the_parameter_gate() {
        let mut context = json!({"goal":"给道路建立缓冲区"});
        append_clarification(&mut context, "缓冲距离是多少？", "道路两侧各 800 米");
        assert!(
            crate::gates::required_user_input(&context).is_none(),
            "澄清后的答案应参与门禁判断"
        );
    }
}
