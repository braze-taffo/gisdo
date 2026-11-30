# GISdo 0.2.1

GISdo 0.2.1 是面向实际生产可用性与稳定性的全面增强版本，重点完善 ArcMap / GeoScene Pro 运行时兼容、全链路规划自纠错、多轮上下文记忆与工作台交互体验。

主要变化：

- **运行时与 ArcMap 10.x 深度兼容**：自动跳过失效的 Python 路径并回退本机注册表发现（含 ArcMap 10.x 与 GeoScene Pro）；向规划器注入本机可用运行时清单；支持参数名大小写归一化与 `CalculateField` 的 `PYTHON3 -> PYTHON_9.3` 自动适配。
- **安全校验与 ArcPy 执行修复**：修复联合类型输入参数（如 `CalculateField.in_table`、`management.Clip.in_template_dataset`）被误判为交集的问题；完善 `.gdb` 库内要素类路径、内存图层链（`MakeFeatureLayer -> SelectLayerByLocation -> CopyFeatures`）与混合包络矩形参数校验。
- **规划性能与可靠性**：精简 567 项工具缓存前缀体积约 67%；新增只读直接问答（`answer`）、安全校验失败自动重规划（最多 2 轮）、以及基于 SQLite 的跨重启多轮历史任务记忆；文档采集自动过滤 `.shp.xml` / `.tif.aux.xml` 等 GIS 附属元数据；旧版 `~/.gisdo` 导入不再覆盖已存在的系统凭据。
- **工作台交互与无头服务**：新增项目与会话的归档、恢复与安全删除（仅删除本地记录，不触碰 GIS 数据文件）；新增 LLM 一键连通性测试、实时进度日志卡片、响应式与 Pro 侧边栏紧凑布局（`?embed=pro`）；修复首条消息死锁与 React 19 / Zustand 选择器稳定性问题。
- **架构演进**：后端核心下沉至 `crates/service`，新增 `gisdo-service` 无头 HTTP/WS 服务与 `GisdoCopilot` Pro 侧边栏插件壳。

运行 GIS 任务仍需本机安装 ArcGIS Pro、GeoScene Pro 或 ArcMap 10.x。当前发布包未包含商业代码签名，Windows SmartScreen 可能显示未知发布者提示。
