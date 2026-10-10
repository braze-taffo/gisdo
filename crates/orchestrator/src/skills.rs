//! 编译期内嵌的 Skill 资源。
//!
//! Skill 文本随二进制发布，改技能内容会改变 Planner 的稳定缓存前缀。

pub const DOCUMENT_INTAKE_SKILL: &str = include_str!("../../../skills/document-intake/SKILL.md");
pub const DOCUMENT_INTAKE_CONTRACT: &str =
    include_str!("../../../skills/document-intake/references/planning-contract.md");
