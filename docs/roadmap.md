# GISdo 技术路线图（2026-10-10，基于 main @ 0749026）

> 本文回答三个问题：项目现在是什么状况、架构是什么、任务是怎么执行的；
> 最后给出分阶段的演进路线。与 docs/architecture.md 互补：那份讲"设计是什么"，
> 这份讲"实际做到哪、接下来往哪走"。

---

## 一、现状总览

**GISdo 是什么**：面向 Windows 的桌面 GIS 智能工作台。用户用自然语言下达任务
（可附带数据路径、项目路线图、任务书），系统先勘察本机数据、再让 LLM 规划一次
完整的地理处理 DAG，经用户确认后由常驻 ArcPy Worker 批量执行，最后自动校验
并生成汇报。核心设计约束：**正常任务最多两次模型调用**（一次规划、一次汇报），
模型永不直接碰文件——所有读写都经过 Rust 门禁和 Worker 活元数据双重校验。

**成熟度判断**：核心闭环（规划→确认→执行→校验→汇报）已经完整可用，
有真机基准背书（473,761 个建筑 Project→Clip，Worker 批量 48.9 秒）；
但产品面（任务历史、指标展示、清单管理）和规划器上限（长任务、许可类工具箱）
还是空白。

**当前资产**（main @ 0749026）：

| 维度 | 状态 |
|---|---|
| 后端 | 9 个 Rust crate（7 纯库 + service 共享后端）+ Tauri/无头双壳，全部模块化（无 500 行以上混合职责文件） |
| 前端 | React 19 + Zustand + react-query + Radix/Tailwind，亮暗双主题 |
| Worker | Python 2.7/3 双兼容单核，Pro 与 ArcMap 双入口 |
| 数据 | SQLite（WAL）+ Windows 凭据管理器，兼容 0.1 JSON 与 Next 预览库导入 |
| 测试 | cargo workspace 19 套件、vitest 5、pytest 8（含真机 Py2.7 编译执行） |
| 已验证 | 广州建筑裁剪基准；本机（GeoScene Pro + ArcMap 10.4）运行时自动发现 |

**刚完成的两个大项**（2026-10-10，f4e5d96..0749026 共 8 个提交）：

1. **ArcGIS 适配**：datatype 中英双语精确匹配（英文版 ArcGIS 可用）；
   官方工具同时注册 Pro/ArcMap 运行时；运行时发现走注册表 + 全版本扫描；
   cartography 工具箱开放；新增清单导出脚本 `scripts/export_tool_inventory.py`。
2. **架构整理**：orchestrator 1414 行巨石拆为 dag/context/gates/report/skills 五模块；
   src-tauri 761 行拆为 state/commands/bridge/runtimes；勘察运行时偏好记忆。
3. **删除政策反转**（用户决策）：删除类工具从门禁硬拒绝改为
   提示词软约束（只删用户明确指名的数据）+ ConfirmWrites 强制二次确认
   + 删除步骤 Uncertain 语义 + 确认卡醒目标识。

---

## 二、架构：五层结构

```
┌─────────────────────────────────────────────────────┐
│ 前端 src/（React 19）                                │
│  App.tsx 四区工作台 · store(Zustand) · api(invoke封装)│
│  hooks(Tauri事件→store) · theme(亮暗)                │
└──────────────┬──────────────────────────────────────┘
               │ 命令(19个) / 事件(11种)，传输无关
┌──────────────▼──────────────────────────────────────┐
│ 共享后端 crates/service（gisdo-service）              │
│  Backend：装配/编排器生命周期(retired路由)/命令层      │
│  dispatch 按名路由 · bridge 事件→落库+广播通道         │
│  http：/api/invoke RPC + /ws 事件流 + 静态托管        │
│  runtimes ArcGIS 运行时发现                           │
├──────────────────────────────────────────────────────┤
│ 壳（二选一，薄）                                       │
│  src-tauri：Tauri 命令包装 + emit 转发                │
│  gisdo-service bin：axum HTTP/WS + dist-web 托管     │
└──────┬───────────────┬───────────────┬──────────────┘
       │               │               │
┌──────▼─────┐  ┌──────▼──────┐  ┌─────▼──────────┐
│ storage    │  │ orchestrator│  │ safety         │
│ SQLite WAL │  │ 状态机+DAG   │  │ 工具注册表+门禁 │
│ 凭据管理器  │  │ (6模块)     │  │ (567工具双语)   │
└────────────┘  └──┬───────┬──┘  └────────────────┘
                   │       │
            ┌──────▼─┐  ┌──▼────────────┐
            │ llm    │  │ worker-client │
            │ SSE流式 │  │ JSONL协议+监督 │
            │ 稳定前缀│  │ 进程槽/回收/Job │
            └────────┘  └──┬────────────┘
                           │ stdin/stdout UTF-8 JSONL
            ┌──────────────▼──────────────┐
            │ Python Worker（常驻进程）     │
            │ worker_core.py（Py2.7/3兼容） │
            │ pro/(Py3+ArcPy) arcmap/(Py2.7)│
            │ 活元数据校验·磁盘/空间预检     │
            └─────────────────────────────┘
```

**crate 依赖方向**（无环）：domain ← safety ← orchestrator ← service ← 桌面/无头壳；
worker-client ← service；llm ← service；storage ← service。前端与壳之间经
`src/transport.ts` 三态传输（Tauri IPC / HTTP+WS / 演示）连接。

各层职责一句话：

- **domain**：纯类型（PlanStep/TaskPlan/TaskStatus/Settings/Project…），零逻辑。
- **safety**：工具注册表（内置 + 清单 567，每工具带 runtimes/write/destructive/
  参数分类）；计划校验（DAG 无环、未知工具、运行时匹配、必填参数、输入存在、
  输出不存在）；plan 哈希（规范化 JSON 的 SHA-256，审批防篡改）。
- **llm**：OpenAI 兼容 SSE 流式客户端；系统前缀 = 17 条规则 + 567 工具清单
  （固定顺序，做供应商缓存前缀）；重试一次、网关兼容（非流式响应、thinking 参数
  分厂商适配）。
- **orchestrator**：任务状态机与执行调度。`dag.rs` 波次推导与并行分组；
  `context.rs` 勘察/文档/路径提取；`gates.rs` 业务参数门禁（缓冲距离问询）；
  `report.rs` 汇报兜底；`skills.rs` 内嵌 document-intake Skill。
- **worker-client**：协议 v1（hello/execute_plan/inspect_paths/shutdown）；
  每运行时一个持久进程槽；20 任务/1.5GB/严重错误回收；Windows Job Object
  保底清树；写前握手失败才允许 legacy 一次性回退。
- **storage**：库在 `%LOCALAPPDATA%\GISdo\gisdo.db`；表：settings/projects/
  conversations/messages/tasks/steps/artifacts/performance_metrics；
  损坏库自动隔离改名、中断任务启动时标记 uncertain。
- **bridge**：编排器/Worker 事件 → 前端 emit（11 种事件名）+ 按事件类型落库
  （步骤结果、任务状态、助手消息、LLM 指标）。消费端落后只跳过不退出。

---

## 三、任务是怎么执行的（完整生命周期）

```
用户输入 ──► start_task ──► Planning
                             │
                 ┌───────────┼─────────────┐
                 ▼           │             │
          业务参数门禁     数据勘察        文档语料
         (gates.rs:缓冲  (Worker巡检     (document-intake
          距离缺失→      data_inventory) 本地抽取PDF/Office)
          NeedsInput)        │             │
                 └───────────┼─────────────┘
                             ▼
                    LLM 规划（第 1 次调用）
                    ├─ needs_input ──► 问用户 ──► 回答并入context ─┐
                    │                                            │(重走勘察)
                    └─ ready: DAG 计划                           │
                             ▼                                   │
                    门禁校验 + 版本化输出推导 + plan_hash          │
                             ▼                                   │
                    含写入/删除？──是──► AwaitingApproval ──┐     │
                             │否（只读/自主模式）          │hash确认│
                             ▼◄──────────────────────────┘      │
                          Running ◄────────────────────────────┘
                             │
                  execution_waves 拓扑分层
                  同层按 runtime 分组并行（Pro ∥ ArcMap）
                             │
                    WorkerSupervisor（每运行时一个进程槽）
                    ExecutePlan{plan_hash, steps} JSONL
                             │
                    Worker 逐步骤：活元数据校验（未知参数/缺必填/
                    输入存在/输出不存在/磁盘空间）→ 执行 →
                    输出校验（CRS/count/extent/PNG）
                             │
              ┌──────────────┼──────────────┐
              ▼              ▼              ▼
          全部成功        写前失败         写中失败/取消
              │              │              │
              ▼              ▼              ▼
        LLM 汇报       replan(≤1次，    Uncertain
       (第2次调用；    带previous_failure)
        失败则确定性
        兜底汇报)
              │              │              │
              ▼              ▼              ▼
          Completed        Failed/Planning  Uncertain/Cancelled
```

关键机制：

1. **两次调用预算**：规划一次出完整 DAG，执行期不再问模型；失败且发生在写之前
   才允许一次 replan（把失败文本塞回 context）。写中失败绝不重试——状态转
   Uncertain，产物清单列给用户人工判断。
2. **哈希确认**：PlanReady 携带 plan_hash，用户批准时回传，不匹配即拒绝——
   确认的就是所执行的计划。
3. **双端校验**：Rust 按注册表静态校验（规划后、执行前），Worker 按
   `arcpy.GetParameterInfo` 活元数据再校验（执行时）。模型编造的任何工具/参数
   都过不了两关。
4. **Worker 纪律**：stdout 只许协议 JSONL；`overwriteOutput` 恒 False；
   每步后清理工作空间缓存；回收策略防止 ArcPy 内存泄漏拖垮长会话。
5. **取消路径**：cancel 触发 CancellationToken + 杀运行时进程树；DAG 执行器
   等待在飞请求观察到进程死亡后再返回，避免死进程占槽导致下个任务撞坏管道。

---

## 四、已知短板（按影响排序）

1. **工具清单是静态快照**：567 项烤在二进制里，来自某台中文版 Pro；
   版本/语言漂移只能靠重新导出脚本 + 重打包。Spatial Analyst、3D Analyst 等
   需要许可的工具箱完全未开放。
2. **规划器单次输出上限**：8192 max_tokens 对文档驱动的长程任务（几十步 DAG）
   可能不够，长计划会被截断成解析失败。
3. **任务历史无界面**：tasks/steps/artifacts/performance_metrics 都在库里，
   前端没有任何展示；用户看不到"上周跑了什么、产物在哪、指标如何"。
4. **删除族名单四处重复**：safety 注册表、worker-client、worker_core.py、
   前端 App.tsx 各有一份名称启发式，扩名单要四处同步（已记入项目记忆）。
5. **storage 单锁**：所有命令串行过一把 `Mutex<Database>`，读写不分离；
   当前规模无感，任务历史功能上线后会放大。
6. **无端到端集成测试**：orchestrator 循环只有单元级测试，全链路（mock backend
   跑 plan→approve→execute→report）缺失；真机 ArcGIS 场景靠 pytest fake 和
   人工基准。
7. **replan 反馈太薄**：只传 `previous_failure` 错误文本，不携带已成功步骤的
   部分结果，重规划可能重复劳动。
8. **Uncertain 无恢复流程**：中断任务标了 uncertain、列了产物清单，但没有
   "检查产物→决定保留/重做"的引导 UI。

---

## 五、路线图（四个阶段，可独立交付）

### 阶段一：把已有能力亮出来（体验闭环，1-2 周量级）

目标：用户能看到系统已经记录的一切，建立信任。

- 任务历史页：按项目列出任务（状态/时间/产物/计划回看）；
  uncertain 任务给出"产物清单 + 检查引导"（补短板 3、8）。
- 运行时页增强：显示发现来源（设置/注册表/扫描）、版本、健康度；
  一键"设为 Pro/ArcMap 使用路径"。
- 性能指标卡：规划/汇报耗时、token 用量、缓存命中率（数据已在库）。
- 错误呈现规范化：Worker/门禁错误统一中文化模板，Uncertain 明确说
  "哪些产物可能不完整"。

验收：不接 LLM 也能完整演示历史回看与运行时管理；uncertain 任务有明确下一步。

### 阶段二：ArcGIS 适配深化（对齐真实装机环境，2-3 周量级）

目标：从"能跑中文版 Pro 默认安装"到"任意主流装机环境可用"。

- 设置页内嵌清单管理：一键调用 `export_tool_inventory.py`（检测到的运行时）
  导出/预览/替换清单，显示当前清单版本与工具数，替代手工脚本+重打包。
- 许可感知工具箱：Spatial Analyst / 3D Analyst 建模为"先 CheckoutExtension
  后执行"的规划约束；许可不可用时 needs_input 而不是执行失败。
- 按运行时实际版本过滤工具：握手时带上 `arcpy.GetInstallInfo` 版本，
  Pro-only 工具在 ArcMap 10.4 上规划期就排除（现在靠执行期兜底+replan）。
- 删除族名单收敛：单一数据源生成四处（Rust const / Py tuple / TS 函数），
  编译期/测试期校验一致（补短板 4）。

验收：在英文版 Pro 与 ArcMap 10.4 真机上完成同一裁剪任务无需手改配置。

### 阶段三：规划器升级（打开上限，3-4 周量级）

目标：从"一次出完整 DAG"到"长任务稳定可规划"。

- 分阶段规划：对文档驱动的长程任务，按 document-intake 的 stage 分批出
  子 DAG（数据准备→空间分析→制图→导出），每批一次调用，突破 token 上限；
  requirement_refs 贯穿到产物（补短板 2）。
- 计划流式预览：planner 改为流式解析，前端边生成边渲染计划卡。
- replan 携带部分结果：context 注入已成功步骤的结构化结果，
  重规划从断点续（补短板 7）。

验收：10+ 步、跨 4 阶段的路线图任务可一次会话完成，中断后可续。

### 阶段四：工程质量与韧性（持续）

- storage 读写分离（读走连接池/`spawn_blocking`），为历史功能铺路（补短板 5）。
- orchestrator 全循环集成测试：mock ExecutionBackend + mock Planner 跑
  approve/replan/cancel/uncertain 分支矩阵（补短板 6）。
- 崩溃恢复演练：kill -9 桌面进程后重启，uncertain 标记与产物完整性校验自动化。
- 打包链路回归：package-windows 产出三件套（安装版/MSI/便携）+
  清单与 Worker 资源完整性校验。

---

## 六、技术风险登记

| 风险 | 现状缓解 | 需要关注 |
|---|---|---|
| LLM 供应商不稳定 | 重试一次+非流式兼容+确定性兜底汇报 | 长任务分阶段规划会放大调用次数 |
| ArcPy 内存泄漏 | 20 任务/1.5GB 回收 | 大栅格任务可能提前触顶 |
| Py2.7 老化 | 源码级双兼容+真机编译测试 | ArcMap 无新补丁，协议保持 v1 冻结 |
| 清单漂移 | 双语 datatype+导出脚本 | 阶段二做完前，英文装机需手工导出 |
| 删除软约束 | 确认升级+Uncertain+提示词限定 | Autonomous 模式下提示词是唯一防线 |
| 单机单用户假设 | 无多开保护 | 两实例同开 SQLite 会触发忙碌等待 |
```
