//! 业务参数门禁：在进入 Planner 前拦截必须由用户决定的业务数值。
//!
//! 原则与技术规则一致：可勘察的事实（坐标系、几何类型）不问用户；
//! 缓冲距离这类“无法从数据推断、直接改变结果”的业务参数必须明确。
//! 模型侧的同构规则见 llm crate SYSTEM_RULES 第 13 条，此处是兜底。

use serde_json::Value;

/// 目标与已记录的澄清里若仍缺缓冲距离/单位，返回要向用户提出的问题。
pub fn required_user_input(context: &Value) -> Option<(String, Vec<String>)> {
    let mut text = context
        .get("goal")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if let Some(clarifications) = context.get("clarifications").and_then(Value::as_array) {
        for answer in clarifications
            .iter()
            .filter_map(|item| item.get("answer"))
            .filter_map(Value::as_str)
        {
            text.push('\n');
            text.push_str(answer);
        }
    }
    let lower = text.to_lowercase();
    let buffer_intent = lower.contains("缓冲")
        || [
            "create buffer",
            "make buffer",
            "buffer around",
            "buffer the",
        ]
        .iter()
        .any(|phrase| lower.contains(phrase));
    let explicit_field = (text.contains("字段") && (text.contains('按') || text.contains("使用")))
        || lower.contains("buffer field");
    if buffer_intent
        && !super::context::document_intake_triggered(context)
        && !contains_explicit_linear_distance(&text)
        && !explicit_field
    {
        return Some((
            "缓冲距离是多少？请同时注明单位，例如“500 米”或“2 公里”。".into(),
            Vec::new(),
        ));
    }
    None
}

/// 文本里是否已出现带单位的线性距离（阿拉伯数字或中文数字均可）。
pub fn contains_explicit_linear_distance(text: &str) -> bool {
    let compact: String = text
        .to_lowercase()
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect();
    let units = [
        "kilometers",
        "kilometres",
        "kilometer",
        "kilometre",
        "meters",
        "metres",
        "meter",
        "metre",
        "公里",
        "千米",
        "英尺",
        "公尺",
        "厘米",
        "毫米",
        "km",
        "feet",
        "foot",
        "ft",
        "cm",
        "mm",
        "米",
        "m",
    ];
    for unit in units {
        for (index, _) in compact.match_indices(unit) {
            // “30m 分辨率 / 像元 / 精度”类限定词紧跟单位时，这个数字描述的
            // 不是缓冲距离，不能用它满足门禁。
            let suffix: String = compact[index + unit.len()..].chars().take(12).collect();
            let resolution_qualified = ["分辨率", "像元", "精度", "resolution", "pixel", "grid"]
                .iter()
                .any(|qualifier| suffix.starts_with(qualifier) || suffix.contains(qualifier));
            if resolution_qualified {
                continue;
            }
            let prefix = &compact[..index];
            let token: String = prefix
                .chars()
                .rev()
                .take_while(|character| {
                    character.is_ascii_digit()
                        || matches!(
                            character,
                            '.' | '点'
                                | '半'
                                | '零'
                                | '一'
                                | '二'
                                | '两'
                                | '三'
                                | '四'
                                | '五'
                                | '六'
                                | '七'
                                | '八'
                                | '九'
                                | '十'
                                | '百'
                                | '千'
                                | '万'
                        )
                })
                .collect();
            if token.chars().any(|character| {
                character.is_ascii_digit()
                    || matches!(
                        character,
                        '半' | '零'
                            | '一'
                            | '二'
                            | '两'
                            | '三'
                            | '四'
                            | '五'
                            | '六'
                            | '七'
                            | '八'
                            | '九'
                            | '十'
                            | '百'
                            | '千'
                            | '万'
                    )
            }) {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn buffer_requires_an_explicit_distance_and_unit() {
        let missing = json!({"goal":"给道路建立缓冲区"});
        assert!(required_user_input(&missing).is_some());

        let explicit = json!({"goal":"给道路建立 500 米缓冲区"});
        assert!(required_user_input(&explicit).is_none());

        let chinese_number = json!({"goal":"给河流生成两公里缓冲区"});
        assert!(required_user_input(&chinese_number).is_none());

        let documented = json!({"goal":"按照项目任务书给道路建立缓冲区"});
        assert!(required_user_input(&documented).is_none());
    }

    #[test]
    fn resolution_qualifiers_do_not_satisfy_buffer_gate() {
        // 审查 M5："30m 分辨率 DEM 建缓冲区"里的 30m 不是缓冲距离。
        let context = json!({"goal":"用 30m 分辨率 DEM 给河流建缓冲区"});
        assert!(required_user_input(&context).is_some());
        let english = json!({"goal":"buffer the roads using 30m resolution DEM"});
        assert!(required_user_input(&english).is_some());
        // 正常带距离的目标不受影响。
        let normal = json!({"goal":"给道路建立 500 米缓冲区"});
        assert!(required_user_input(&normal).is_none());
    }

    #[test]
    fn clipping_does_not_require_an_extra_business_parameter() {
        let context = json!({"goal":"用从化区边界裁剪广州建筑"});
        assert!(required_user_input(&context).is_none());
    }
}
