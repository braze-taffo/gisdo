# 把 GISdo 做成 ArcGIS/GeoScene Pro 侧边栏副驾驶插件——可行性探究

> 2026-10-24。结论先行：**可行，且当前架构为此留好了接缝**；推荐
> "C# 插件壳 + WebView 承载现有 React UI + Rust 无头服务 + 沿用 Python Worker"
> 的组合，预计 2-3 周出可用版本。
>
> **更新（同日）②：阶段 1 插件壳已落地**——`plugin/GisdoCopilot/`（C# Add-in，
> 本机编译通过）：DockPane + 官方 WebViewBrowser（实测确认公开类型
> `ArcGIS.Desktop.Framework.Controls.WebViewBrowser` 直接继承
> `Microsoft.Web.WebView2.Wpf.WebView2`，完整 WebView2 API 可用）；
> ServiceHost 拉起带 token 的 gisdo-service（8688 起逐端口探测，外来
> 实例占用则跳过，Pro 退出杀进程）；「同步图层」把当前地图图层/选择集
> 注入 `set_pro_context` → 规划上下文 `pro_inventory`（planner 整体序列化
> context，注入即生效）。服务侧同步加了 `--token` 鉴权（invoke Bearer /
> ws ?token=，health 与静态页开放，页面 JS 从 URL 取 token）并已端到端
> 实测：401/200 语义、带 token 页面在浏览器完成 authed bootstrap + WS
> 事件推送全通。`scripts/package-addin.ps1` 打包出
> `target/gisdo-copilot/GisdoCopilot.esriAddinX`；在真实 GeoScene Pro 里
> 的安装运行待人工验证（DAML 声明已按 3.5 模板写就）。
> **更新（同日）①：阶段 0 已完成落地**——后端下沉为 `crates/service`
> （`gisdo-service`，Tauri 零依赖），新增 `gisdo-service` 无头二进制
> （`POST /api/invoke` RPC + `/ws` 事件流 + 静态托管），前端
> `src/transport.ts` 三态传输（Tauri IPC / HTTP+WS / 演示）。桌面壳
> src-tauri 缩为薄包装（命令/事件语义与桌面版逐字节一致，由共享
> `Backend::dispatch` 与同一 broadcast 通道保证）。浏览器实测：真实
> 数据加载、Worker 状态推送、任务提交与失败事件渲染全通；唯一未走通的
> "成功规划→执行→汇报"腿被本机 LLM 订阅过期（火山方舟 InvalidSubscription）
> 挡住，与传输层无关。用法见 README「无头服务 / 浏览器模式」。

---

## 一、结论与推荐架构

```
┌─ ArcGIS Pro / GeoScene Pro ─────────────────────────┐
│  ┌─ Add-in（C#，薄壳）──────────────────────────┐   │
│  │  DockPane(侧边栏) → WebViewBrowser(WebView2) │   │
│  │  + Pro 上下文桥：当前地图/图层/选择集 → 注入  │   │
│  │  + 完成回调：输出 addToMap 到当前工程         │   │
│  └──────────┬───────────────────────────────────┘   │
│             │ HTTP(命令) + WebSocket(事件) 127.0.0.1 │
│  ┌──────────▼───────────────────────────────────┐   │
│  │  gisdo-service（Rust 无头服务，新薄壳）        │   │
│  │  复用 7 个纯 crate：orchestrator/safety/llm/  │   │
│  │  worker-client/storage/document-intake/domain │   │
│  └──────────┬───────────────────────────────────┘   │
└─────────────┼────────────────────────────────────────┘
              │ stdin/stdout JSONL（现有协议 v1 原样）
       Python Worker（Pro 自带 arcgispro-py3 解释器）
```

四层中**两层半是现成的**：React 前端原样复用；7 个核心 crate 原样复用；
Python Worker 原样复用（唯一变化：由插件环境用 Pro 自带解释器拉起，仍是独立
进程，整套安全模型——活元数据校验、overwriteOutput=false、write_started
语义——1:1 平移）。**新写的只有两块薄壳**：C# DockPane 宿主和 Rust 无头服务。

## 二、为什么可行——代码接缝验证（本次实测）

1. **前端与 Tauri 的耦合面只有两个文件**：`src/api.ts`（唯一的 `invoke` 封装，
   且已内置浏览器演示模式的传输分支——证明传输层可插拔）和 `src/hooks.ts`
   （唯一的 `listen` 事件监听）。换成 HTTP + WebSocket 各只改一个文件。
2. **7 个核心 crate 对 Tauri 零依赖**（grep 验证）：domain/safety/llm/
   orchestrator/worker-client/storage/document-intake 全是纯库。Tauri 绑定
   只在 src-tauri 壳里（state/commands/bridge）。无头服务 = 把这层的
   19 个命令改暴露为 HTTP、11 种事件改广播为 WebSocket，业务逻辑零改动。
3. **执行层无需进程内改造**：JSONL Worker 与"谁拉起它"无关。在 Pro 环境里
   用 `arcgispro-py3\python.exe` 拉起同一 worker_server.py 即可。
4. **宿主能力已确认**：Pro SDK 3.4+ 自带
   [WebViewBrowser 控件](https://pro.arcgis.com/en/pro-app/3.4/sdk/api-reference/topic74182.html)
   （[WebView2 封装，专为 DockPane 嵌 Web 内容设计](https://github.com/Esri/arcgis-pro-sdk)；
   直接嵌裸 WebView2 有 airspace 渲染问题，[社区已踩坑](https://community.esri.com/t5/arcgis-pro-sdk-questions/webview2-control-in-a-dockpane/td-p/1293499)，应用官方控件）。

## 三、插件形态的独特价值（不只是换个皮）

独立版做不到、插件里天然的三个能力：

1. **data_inventory 从猜路径变成读现场**：当前地图的图层、选择集、数据源
   路径直接注入规划上下文——省掉"从目标文本提取路径→文件系统勘察"的间接层，
   规划质量显著提升（尤其用户不带路径直接说"把选中建筑裁剪到区界"的场景）。
2. **输出 addToMap**：任务完成后产物直接加进当前工程地图，闭环留在 Pro 内。
3. **工作流内嵌**：不用切应用；计划确认卡就在手边。

## 四、成本、风险与不覆盖项

| 项 | 评估 |
|---|---|
| C# 插件壳 | 需 Visual Studio + [Pro SDK](https://pro.arcgis.com/en/pro-app/3.6/sdk/api-reference/conceptdocs/docs/ProConcepts-Framework.html)（免费，VS 插件向导齐全）；DAML 配置与 Pro API 有学习曲线。DockPane+WebViewBrowser 加载页面+双向消息 ≈ 3-5 天 |
| 双平台编译 | GeoScene Pro SDK 与 ArcGIS Pro SDK 架构一致（DAML/`.esriAddinX` 同构）但**程序集强名不同，需分别编译**；本机是 GeoScene Pro（GetInstallInfo 11.5），以其为第一目标实测 |
| Rust 无头服务 | 新薄壳 300-500 行；生命周期管理（插件启动/停止、单实例、127.0.0.1 token 握手、崩溃拉起）≈ 2-3 天 |
| 前端传输抽象 | api.ts→fetch、hooks.ts→WebSocket，各一个文件 ≈ 1 天 |
| 版本耦合 | WebViewBrowser 需 Pro 3.4+（WebView2 Runtime v132+，Win10/11 常绿）；老 Pro 2.x 无此控件 |
| **ArcMap 10.x 无路径** | python add-in 没有 DockPane 能力；ArcObjects .NET 加载项技术古老且 ArcMap 已 EOL——插件形态不覆盖 ArcMap（独立版继续覆盖） |
| 安全模型平移 | Worker 独立进程 + 双端校验原样保留；localhost 服务加 token 即可，风险不高于现状 |

## 五、分阶段落地计划

- **阶段 0（传输解耦 spike，2-3 天）✅ 已完成**：gisdo-service 薄壳
  （`/api/invoke` 与桌面命令共用 `Backend::dispatch`；`/ws` 帧与桌面 emit
  同名同构；可托管 dist-web）+ api.ts/hooks.ts 换 HTTP/WS transport，
  已在普通浏览器验证数据/事件/任务提交闭环（成功规划腿待 LLM 订阅恢复后复验）。
  这一步独立有价值（也解锁未来 Web 部署/远程 Worker 的可能），且是插件的地基。
- **阶段 1（插件壳，3-5 天）✅ 已落地（代码完成，真机安装待人工验证）**：
  C# DockPane + 官方 WebViewBrowser（实测公开类型存在且继承原生 WebView2）
  加载同一前端；最小上下文注入已实现（`set_pro_context` → `pro_inventory`，
  含图层名/URI/类型/可见性/选择计数）。服务侧 token 鉴权同批落地。
  产物 `target/gisdo-copilot/GisdoCopilot.esriAddinX`。
- **阶段 2（深度集成）**：输出 addToMap、选择集上下文、needs_input 交互流、
  GeoScene/ArcGIS 双程序集编译与版本适配。
- **阶段 3（打包分发）**：`.esriAddinX` + 服务安装器（NSIS 合一安装），
  沿用现有 package-windows 链路扩展。

## 六、被否决的替代方案

- **进程内 ExecuteToolAsync 执行**（Pro SDK 的 GP 框架）：绕过我们的 Python 端
  活元数据校验与 write_started 语义，安全模型要全部在 C# 重写；且失去与独立版
  的执行一致性。否决——Worker 子进程模型保留。
- **Managed Configuration**（整界面定制）：过重，且用户要的是侧边栏不是发行版。
- **QGIS 插件**（PyQt dockwidget，纯 Python 更容易）：不在本项目 GIS 生态
  （GeoScene/ArcGIS）内；但若未来要，worker_core.py 逻辑可直接复用，成本很低。

## 七、建议

先做**阶段 0**：它不动现有产品（Tauri 版照常）、量小、独立可验证，同时是
插件与未来 Web 形态的共同地基。完成后阶段 1 的 C# 壳是纯增量。
