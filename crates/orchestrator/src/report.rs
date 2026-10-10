//! LLM 汇报失败时的确定性回退报告。
//!
//! 保持单一 Markdown 文档结构：`## 汇报` 只出现一次，
//! 不引入 GetCount 等被门禁禁止的说法。

use gisdo_domain::{StepResult, TaskPlan};

pub fn deterministic_report(plan: &TaskPlan, results: &[StepResult]) -> String {
    let mut text = format!(
        "## 汇报\n\n**任务**：{}\n\n**执行结果**：{}/{} 个步骤完成。\n",
        plan.goal,
        results.iter().filter(|r| r.ok).count(),
        plan.steps.len()
    );
    if !plan.expected_outputs.is_empty() {
        text.push_str("\n**输出**：\n");
        for output in &plan.expected_outputs {
            text.push_str(&format!("- `{}`\n", output.display()));
        }
    }
    text.push_str("\n校验由执行器随步骤自动完成；未额外运行 GetCount。");
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn fallback_report_is_single_markdown_document() {
        let plan = TaskPlan {
            version: 1,
            id: Uuid::nil(),
            goal: "clip".into(),
            steps: vec![],
            expected_outputs: vec![],
        };
        let report = deterministic_report(&plan, &[]);
        assert_eq!(report.matches("## 汇报").count(), 1);
        assert!(!report.contains("GetCount 工具会"));
    }
}
