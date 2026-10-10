# GISdo architecture

```mermaid
flowchart LR
    UI["React 工作台"] -->|Tauri Commands| CORE["Rust Orchestrator"]
    CORE --> DOCS["Document Intake\nPDF / Office / Text"]
    DOCS --> SKILL["document-intake Skill\n需求与交付物追踪"]
    SKILL --> PLAN
    CORE --> PLAN["LLM Planner\n固定 510 工具前缀"]
    PLAN --> GATE["计划校验\nDAG / Schema / 路径 / SHA-256"]
    GATE -->|一次确认| DAG["DAG Executor"]
    DAG --> PRO["常驻 Pro Worker\nPython 3.11 + ArcPy"]
    DAG --> MAP["常驻 ArcMap Worker\nPython 2.7 + ArcPy"]
    DAG --> NATIVE["Rust 原生校验"]
    PRO --> RESULT["结构化结果"]
    MAP --> RESULT
    NATIVE --> RESULT
    RESULT --> DB["SQLite / 本地指标"]
    RESULT --> REPORT["LLM 汇报\n失败时确定性回退"]
    REPORT -->|Tauri Events| UI
```

## Task state

```mermaid
stateDiagram-v2
    [*] --> Planning
    Planning --> NeedsInput
    NeedsInput --> Planning
    Planning --> AwaitingApproval
    Planning --> Running: autonomous / read-only
    AwaitingApproval --> Running: hash matches
    Running --> Completed
    Running --> Planning: unknown pre-write failure / once only
    Running --> Uncertain: worker killed during write
    Running --> Failed
    Running --> Cancelling
    Cancelling --> Cancelled
```

## Security boundaries

The frontend never opens SQLite, reads credentials, builds Worker parameters, or accesses the filesystem. Every write is derived and checked twice: first by Rust against the repository tool registry, then by the Python Worker against live ArcPy parameter metadata. `arcpy.env.overwriteOutput` is always false.

删除/重命名/移动不再硬拒绝，而是"软约束 + 确认升级"：LLM 系统提示词限定删除只允许作用于用户明确指名的数据；破坏性工具（Delete 族/TruncateTable）在 ConfirmWrites 模式按写入对待，必须二次确认；其取消/失败按 `uncertain` 处理（Worker 与 Rust 两端的 write_started 语义都覆盖破坏性工具）。输出路径依然硬性要求"事先不存在"，覆盖被无条件拒绝。

Windows Credential Manager holds the LLM API key. SQLite stores only `llm-api-key`. Worker stdout is protocol-only UTF-8 JSON Lines; any non-JSON stdout is a protocol failure.

## ArcGIS adaptation

- 官方工具清单（`fixtures/arcgis_tool_inventory_510.json`）由 `scripts/export_tool_inventory.py` 从本机 ArcGIS 导出；datatype 随界面语言本地化，Rust 与 Worker 两端的分类规则均为中英文双语精确匹配（值表/Value Table 是值容器，不算数据集）。
- 清单里的官方工具同时注册 Pro 与 ArcMap 运行时（Pairwise*/Export* 等 Pro 专属除外）；单 ArcMap 机器也能规划 management/analysis/conversion/cartography。
- 运行时发现（`src-tauri/src/runtimes.rs`）：设置路径 → Windows 注册表（ArcGISPro、WOW6432Node 下的 Desktop10.*）→ 安装惯例扫描（`C:\Python27\ArcGIS*` 全系列、Pro/GeoScene 自带与克隆 conda env）。
- 数据勘察记住上次成功的运行时；未配置的运行时静默跳过。

## Worker lifetime

Workers preheat 200 ms after Tauri setup. A runtime has one in-flight operation and a Rust queue. The supervisor recycles after 20 tasks, 1.5 GB resident memory, protocol damage, or a severe ArcPy exception. A Windows Job Object terminates descendants when the desktop app exits.

## Orchestrator modules

`crates/orchestrator/src`：`lib.rs` 只保留任务状态机与 Planner/Reporter trait；`dag.rs` 负责波次推导与并行执行；`context.rs` 组装规划上下文（数据勘察、文档语料、路径提取、澄清）；`gates.rs` 是业务参数门禁；`report.rs` 是汇报失败时的确定性回退；`skills.rs` 内嵌 Skill 文本。
