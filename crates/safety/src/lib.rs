use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fs;
use std::path::{Component, Path, PathBuf};

use chrono::Local;
use gisdo_domain::{PlanStep, TaskPlan, ValidationPolicy};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum SafetyError {
    #[error("计划步骤 id 重复：{0}")]
    DuplicateStep(String),
    #[error("步骤 {step} 依赖不存在的步骤 {dependency}")]
    MissingDependency { step: String, dependency: String },
    #[error("计划包含循环依赖")]
    DependencyCycle,
    #[error("未知或未开放的工具：{0}")]
    UnknownTool(String),
    #[error("工具 {tool} 必须使用 {expected:?} 之一，实际为 {actual:?}")]
    WrongRuntime {
        tool: String,
        expected: Vec<gisdo_domain::RuntimeKind>,
        actual: gisdo_domain::RuntimeKind,
    },
    #[error("工具 {tool} 缺少必填参数：{parameter}")]
    MissingParameter { tool: String, parameter: String },
    #[error("输入不存在：{0}")]
    MissingInput(PathBuf),
    #[error("输出路径已存在，拒绝覆盖：{0}")]
    ExistingOutput(PathBuf),
    #[error("输出路径不是绝对路径：{0}")]
    RelativeOutput(PathBuf),
    #[error("输出路径包含父目录跳转：{0}")]
    ParentTraversal(PathBuf),
    #[error("计划 expected_outputs 与工具推导结果不一致")]
    OutputMismatch,
    #[error("计划包含重复校验工具 {0}；执行器会自动校验 count/CRS/extent")]
    RedundantValidation(String),
    #[error("计划不包含任何步骤")]
    EmptyPlan,
    #[error("无法读取工具清单：{0}")]
    Inventory(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    /// 该工具可执行的运行时。官方工具在 Pro 与 ArcMap 上同名同参的占绝大多数，
    /// 从工具清单导入时同时注册两处（Pro 专属工具除外）。
    #[serde(default)]
    pub runtimes: Vec<gisdo_domain::RuntimeKind>,
    #[serde(default)]
    pub required_params: Vec<String>,
    #[serde(default)]
    pub input_params: Vec<String>,
    #[serde(default)]
    pub output_params: Vec<String>,
    /// 派生输出参数名（parameterType=Derived）：图层/视图等内存对象，
    /// 不是磁盘路径。不做存在性校验，但其值可作为下游步骤的链式输入。
    #[serde(default)]
    pub derived_outputs: Vec<String>,
    #[serde(default)]
    pub write: bool,
    /// 破坏性工具标记（Delete 族/TruncateTable）。不阻止规划，
    /// 但确认策略会按写入对待：ConfirmWrites 模式必须二次确认。
    #[serde(default)]
    pub destructive: bool,
    #[serde(default)]
    pub default_validation: ValidationPolicy,
}

/// 仅存在于 ArcGIS Pro、10.x ArcMap 没有的常用工具；
/// 注册 ArcMap 别名时排除。名单之外的老版本差异由 Worker 执行期
/// 活元数据校验兜底（工具不存在会报 ProtocolError 并触发重规划）。
/// 逐工具对照 ArcMap 10.8.1 文档核实的 Pro 专属名单（2026-10 审查）。
/// 名单之外的老版本差异仍由 Worker 执行期活元数据校验兜底。
/// 组合输出：工具的真实产物路径由两个输入参数拼出（目录 + 名称），
/// 可选的派生参数模型通常不回填。校验时按 (部件A, 部件B) 合成产物路径，
/// 供下游"工作空间/要素数据集"类输入做链式豁免。键为工具短名。
const COMPOSED_OUTPUTS: &[(&str, &str, &str, &str)] = &[
    (
        "CreateFileGDB",
        "out_file_gdb",
        "out_folder_path",
        "out_name",
    ),
    (
        "CreateMobileGDB",
        "out_mobile_gdb",
        "out_folder_path",
        "out_name",
    ),
    ("CreateFolder", "out_folder", "out_folder_path", "out_name"),
    (
        "CreateFeatureDataset",
        "out_dataset",
        "out_dataset_path",
        "out_name",
    ),
    (
        "CreateFeatureclass",
        "out_feature_class",
        "out_path",
        "out_name",
    ),
    ("CreateTable", "out_table", "out_path", "out_name"),
    (
        "CreateMosaicDataset",
        "out_mosaic_dataset",
        "in_workspace",
        "in_mosaicdataset_name",
    ),
    (
        "CreateRandomPoints",
        "out_feature_class",
        "out_path",
        "out_name",
    ),
    ("CreateRandomRaster", "out_raster", "out_path", "out_name"),
];

/// 纯内存图层/表视图类型：作为 Output 参数出现时（例如 MakeFeatureLayer.out_layer），
/// 接收的是内存图层名而非磁盘文件路径，不应要求绝对路径，并应纳入 derived_outputs 供下游链式引用。
const MEMORY_LAYER_OUTPUT_DATATYPES: &[&str] = &[
    "Feature Layer",
    "Table View",
    "Raster Layer",
    "Mosaic Layer",
    "Layer",
    "GPFeatureLayer",
    "GPRasterLayer",
    "GPTableView",
    "GPLayer",
    "要素图层",
    "表视图",
    "栅格图层",
    "镶嵌图层",
    "图层",
];

/// 路径比较键：小写 + 统一反斜杠 + 去除末尾多余分隔符。
/// 计划里模型常混用 / 与 \，精确字符串比较会把同一位置当成两个路径。
fn path_key(value: &str) -> String {
    let normalized = value.trim().to_lowercase().replace('/', "\\");
    if normalized.len() > 3 {
        normalized.trim_end_matches('\\').to_owned()
    } else {
        normalized
    }
}

/// 若路径指向 File/Personal/Enterprise Geodatabase（.gdb/.mdb/.sde）内部元素，
/// 返回该地理数据库容器路径。ArcGIS 库内要素类不是独立的 OS 文件，
/// Rust 侧只能校验其宿主工作空间存在，具体要素类存在性交给 Worker 的 arcpy.Exists。
fn workspace_container(path: &Path) -> Option<PathBuf> {
    let mut current = path.parent();
    while let Some(ancestor) = current {
        if let Some(name) = ancestor.file_name().and_then(|value| value.to_str()) {
            let lower = name.to_ascii_lowercase();
            if lower.ends_with(".gdb") || lower.ends_with(".mdb") || lower.ends_with(".sde") {
                return Some(ancestor.to_path_buf());
            }
        }
        current = ancestor.parent();
    }
    None
}

fn input_exists_or_workspace(path: &Path, created_keys: &BTreeSet<String>) -> bool {
    if path.exists() {
        return true;
    }
    let key = path_key(&path.to_string_lossy());
    if created_keys.contains(&key) {
        return true;
    }
    if let Some(workspace) = workspace_container(path) {
        let ws_key = path_key(&workspace.to_string_lossy());
        if workspace.exists() || created_keys.contains(&ws_key) {
            return true;
        }
    }
    false
}

/// 混合类型参数（既可填范围/数值字符串，又可填数据集路径，如 management.Clip.rectangle）
/// 仅在取值明显长得像文件系统路径时做存在性校验，避免把 "0 0 100 100" 误杀成 MissingInput。
fn looks_like_filesystem_path(value: &str) -> bool {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return false;
    }
    let bytes = trimmed.as_bytes();
    let has_drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/');
    if has_drive || trimmed.starts_with("\\\\") {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    [
        ".shp", ".gdb", ".mdb", ".sde", ".tif", ".tiff", ".img", ".dbf", ".csv", ".gpkg",
        ".geojson", ".lyr", ".lyrx",
    ]
    .iter()
    .any(|ext| lower.ends_with(ext))
}

fn is_in_place_write_tool(short_name: &str, has_derived_outputs: bool) -> bool {
    if COMPOSED_OUTPUTS
        .iter()
        .any(|(tool, _, _, _)| *tool == short_name)
    {
        return true;
    }
    if !has_derived_outputs {
        return false;
    }
    if short_name.starts_with("Make")
        || short_name.starts_with("SelectLayerBy")
        || short_name.starts_with("Get")
    {
        return false;
    }
    [
        "Add",
        "Alter",
        "Append",
        "Assign",
        "Calculate",
        "Change",
        "Create",
        "Delete",
        "Disable",
        "Enable",
        "Import",
        "Join",
        "Migrate",
        "Recalculate",
        "Remove",
        "Rename",
        "Repair",
        "Set",
        "Split",
        "Truncate",
        "Update",
        "Upgrade",
    ]
    .iter()
    .any(|prefix| short_name.starts_with(prefix))
        || matches!(
            short_name,
            "Near"
                | "PairwiseIntegrate"
                | "FeatureClassToGeodatabase"
                | "TableToGeodatabase"
                | "RasterToGeodatabase"
                | "CADToGeodatabase"
        )
}

const PRO_ONLY_TOOLS: &[&str] = &[
    "PairwiseBuffer",
    "PairwiseClip",
    "PairwiseDissolve",
    "PairwiseErase",
    "PairwiseIntegrate",
    "PairwiseIntersect",
    "ExportFeatures",
    "ExportTable",
    "CalculateGeometryAttributes",
    "CalculateFields",
    "XYTableToPoint",
    "SubsetFeatures",
    "EncodeField",
    "StandardizeField",
    "TransformField",
    "CountOverlappingFeatures",
    "CreateMobileMapPackage",
    "ApportionPolygon",
    "RemoveOverlapMultiple",
    "GenerateOriginDestinationLinks",
    "AssignWeightsByPairwiseComparison",
    "SubdividePolygon",
    "GenerateRectanglesAlongLines",
    "GenerateTransectsAlongLines",
    "DeleteMultiple",
    "SetFeatureClassSplitModel",
    "EnableFeatureBinning",
    "DisableFeatureBinning",
    "ManageFeatureBinCache",
    "MigrateObjectIDTo64Bit",
    "MigrateDateFieldToHighPrecision",
    "AddGPSMetadataFields",
    "AddAttributeRule",
    "AlterAttributeRule",
    "DeleteAttributeRule",
    "EnableAttributeRules",
    "DisableAttributeRules",
    "EvaluateRules",
    "AddDatabaseSequence",
    "DeleteDatabaseSequence",
    "CreateCatalogDataset",
    "AddItemsToCatalogDataset",
    "AddPortalItemsToCatalogDataset",
    "ClearPixelCache",
    "ComputeDepthMap",
    "RemoveDepthMap",
    "CreateMobileScenePackage",
    "CreateVoxelSceneLayerContent",
    "UpgradeSceneLayer",
    "ValidateSceneLayerPackage",
    "CreateTrajectoryDataset",
    "AddDataToTrajectoryDataset",
    "RepairTrajectoryDatasetPaths",
    "CreateDataLoadingWorkspace",
    "UpdateDataLoadingWorkspace",
    "LoadDataToPreview",
    "LoadDataUsingWorkspace",
    "CreateAIServiceConnectionFile",
    "BIMFileToGeodatabase",
    "ExtractBIMFileFloorplan",
    "MeshToLAS",
    "PointCloudToRaster",
    "ExtractLocationsDocument",
    "ExtractLocationsText",
    "FeatureClassToWKT",
    "FeaturesToGPX",
    "TableToSAS",
    "SASToTable",
    "FeaturesToGraphics",
    "ExportAttachments",
    "ExportReportToExcel",
    "ExportReportToPDF",
    "AnalyzeToolboxForVersion",
];

#[derive(Debug, Clone, Default)]
pub struct ToolRegistry {
    tools: HashMap<String, ToolSpec>,
    /// 混合输入参数（datatype 同时允许值类型与数据集路径，如 management.Clip.rectangle）：
    /// 仅当参数取值明显为文件路径时才要求磁盘存在。
    hybrid_inputs: HashMap<String, BTreeSet<String>>,
}

impl ToolRegistry {
    pub fn new(specs: impl IntoIterator<Item = ToolSpec>) -> Self {
        Self {
            tools: specs
                .into_iter()
                .map(|spec| (spec.name.clone(), spec))
                .collect(),
            hybrid_inputs: HashMap::new(),
        }
    }

    pub fn builtin() -> Self {
        use gisdo_domain::RuntimeKind::{Arcmap, Native, Pro};
        let specs = [
            (
                "inspect_aprx",
                &[Pro][..],
                vec!["project"],
                vec!["project"],
                vec![],
                false,
                ValidationPolicy::None,
            ),
            (
                "inspect_gdb",
                &[Pro][..],
                vec!["workspace"],
                vec!["workspace"],
                vec![],
                false,
                ValidationPolicy::None,
            ),
            (
                "inspect_mxd",
                &[Arcmap][..],
                vec!["project"],
                vec!["project"],
                vec![],
                false,
                ValidationPolicy::None,
            ),
            (
                "extract_data",
                &[Pro][..],
                vec!["project", "output"],
                vec!["project"],
                vec!["output"],
                true,
                ValidationPolicy::Dataset,
            ),
            (
                "package_project",
                &[Pro][..],
                vec!["project", "output"],
                vec!["project"],
                vec!["output"],
                true,
                ValidationPolicy::Package,
            ),
            (
                "export_legacy_lines",
                &[Arcmap][..],
                vec!["input", "output"],
                vec!["input"],
                vec!["output"],
                true,
                ValidationPolicy::Dataset,
            ),
            (
                "verify_png",
                &[Native][..],
                vec!["input"],
                vec!["input"],
                vec![],
                false,
                ValidationPolicy::Png,
            ),
        ]
        .into_iter()
        .map(
            |(name, runtimes, required, inputs, outputs, write, validation)| ToolSpec {
                name: name.into(),
                runtimes: runtimes.to_vec(),
                required_params: required.into_iter().map(str::to_owned).collect(),
                input_params: inputs.into_iter().map(str::to_owned).collect(),
                output_params: outputs.into_iter().map(str::to_owned).collect(),
                derived_outputs: Vec::new(),
                write,
                destructive: false,
                default_validation: validation,
            },
        );
        Self::new(specs)
    }

    pub fn with_arcgis_inventory(mut self, inventory_json: &str) -> Result<Self, SafetyError> {
        let root: Value = serde_json::from_str(inventory_json)
            .map_err(|e| SafetyError::Inventory(e.to_string()))?;
        let data = root.get("data").unwrap_or(&root);
        let boxes = data
            .get("toolboxes")
            .and_then(Value::as_object)
            .ok_or_else(|| SafetyError::Inventory("缺少 toolboxes".into()))?;
        for (toolbox, entries) in boxes {
            let Some(entries) = entries.as_array() else {
                continue;
            };
            for entry in entries {
                let Some(short_name) = entry.get("name").and_then(Value::as_str) else {
                    continue;
                };
                let name = format!("{toolbox}.{short_name}");
                let params = entry
                    .get("params")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let mut required = Vec::new();
                let mut inputs = Vec::new();
                let mut hybrid = BTreeSet::new();
                let mut outputs = Vec::new();
                let mut derived = Vec::new();
                for param in params {
                    let Some(param_name) = param.get("name").and_then(Value::as_str) else {
                        continue;
                    };
                    let datatype = param.get("datatype");
                    match param.get("direction").and_then(Value::as_str) {
                        Some("Input") => {
                            if is_path_like_datatype(datatype) {
                                inputs.push(param_name.to_owned());
                                if is_hybrid_datatype(datatype) {
                                    hybrid.insert(param_name.to_owned());
                                }
                            }
                            if param
                                .get("required")
                                .and_then(Value::as_bool)
                                .unwrap_or(false)
                            {
                                required.push(param_name.to_owned());
                            }
                        }
                        Some("Output") => {
                            let is_derived = param
                                .get("derived")
                                .and_then(Value::as_bool)
                                .unwrap_or(false)
                                || is_memory_layer_output_datatype(datatype);
                            if is_derived {
                                derived.push(param_name.to_owned());
                            } else {
                                outputs.push(param_name.to_owned());
                            }
                            if param
                                .get("required")
                                .and_then(Value::as_bool)
                                .unwrap_or(false)
                            {
                                required.push(param_name.to_owned());
                            }
                        }
                        _ => {}
                    }
                }
                let write =
                    !outputs.is_empty() || is_in_place_write_tool(short_name, !derived.is_empty());
                let destructive = short_name.starts_with("Delete") || short_name == "TruncateTable";
                let default_validation = if !outputs.is_empty() {
                    ValidationPolicy::Dataset
                } else {
                    ValidationPolicy::None
                };
                // 同一工具同时注册 Pro 与 ArcMap 运行时（排除 Pro 专属工具），
                // 让只有 ArcMap 的机器也能规划 management/analysis/conversion；
                // 10.x 缺失的 Pro-only 工具由执行期活元数据校验兜底并触发重规划。
                let mut runtimes = vec![gisdo_domain::RuntimeKind::Pro];
                if !PRO_ONLY_TOOLS.contains(&short_name) {
                    runtimes.push(gisdo_domain::RuntimeKind::Arcmap);
                }
                if !hybrid.is_empty() {
                    self.hybrid_inputs.insert(name.clone(), hybrid);
                }
                self.tools.insert(
                    name.clone(),
                    ToolSpec {
                        name,
                        runtimes,
                        required_params: required,
                        input_params: inputs,
                        output_params: outputs,
                        derived_outputs: derived,
                        write,
                        destructive,
                        default_validation,
                    },
                );
            }
        }
        Ok(self)
    }

    pub fn get(&self, name: &str) -> Option<&ToolSpec> {
        self.tools.get(name)
    }
    pub fn len(&self) -> usize {
        self.tools.len()
    }
    pub fn is_empty(&self) -> bool {
        self.tools.is_empty()
    }
    pub fn is_write(&self, name: &str) -> Option<bool> {
        self.get(name).map(|s| s.write)
    }
    /// 破坏性工具（Delete 族/TruncateTable）不再硬拒绝，而是交给
    /// 提示词软约束限定范围 + 确认策略升级：含此类步骤的计划在
    /// ConfirmWrites 模式下必须二次确认。
    pub fn is_destructive(&self, name: &str) -> Option<bool> {
        self.get(name).map(|s| s.destructive)
    }

    pub fn validate_step(&self, step: &PlanStep, check_files: bool) -> Result<(), SafetyError> {
        if step.tool.eq_ignore_ascii_case("management.GetCount")
            || step.tool.eq_ignore_ascii_case("GetCount")
        {
            return Err(SafetyError::RedundantValidation(step.tool.clone()));
        }
        let spec = self
            .get(&step.tool)
            .ok_or_else(|| SafetyError::UnknownTool(step.tool.clone()))?;
        if !spec.runtimes.contains(&step.runtime) {
            return Err(SafetyError::WrongRuntime {
                tool: step.tool.clone(),
                expected: spec.runtimes.clone(),
                actual: step.runtime,
            });
        }
        let params = step.params.as_object();
        for required in &spec.required_params {
            if params
                .and_then(|p| p.get(required))
                .is_none_or(Value::is_null)
            {
                return Err(SafetyError::MissingParameter {
                    tool: step.tool.clone(),
                    parameter: required.clone(),
                });
            }
        }
        if check_files {
            let empty_created = BTreeSet::new();
            let hybrids = self.hybrid_inputs.get(&step.tool);
            for key in &spec.input_params {
                let is_hybrid = hybrids.is_some_and(|set| set.contains(key));
                for path in parameter_paths(params.and_then(|p| p.get(key))) {
                    if is_hybrid && !looks_like_filesystem_path(&path.to_string_lossy()) {
                        continue;
                    }
                    if !input_exists_or_workspace(&path, &empty_created) {
                        return Err(SafetyError::MissingInput(path));
                    }
                }
            }
            for key in &spec.output_params {
                for path in parameter_paths(params.and_then(|p| p.get(key))) {
                    validate_new_output(&path)?;
                }
            }
        }
        Ok(())
    }

    pub fn inferred_outputs(&self, plan: &TaskPlan) -> Result<Vec<PathBuf>, SafetyError> {
        let mut outputs = BTreeSet::new();
        for step in &plan.steps {
            let spec = self
                .get(&step.tool)
                .ok_or_else(|| SafetyError::UnknownTool(step.tool.clone()))?;
            let params = step.params.as_object();
            for key in &spec.output_params {
                outputs.extend(parameter_paths(params.and_then(|p| p.get(key))));
            }
        }
        Ok(outputs.into_iter().collect())
    }

    /// 计划中所有派生输出参数的取值（图层名/视图名等内存对象引用），
    /// 加上组合输出合成的产物路径（如 CreateFileGDB 的 folder+name）。
    /// 返回值统一用 [`path_key`] 归一（小写 + 反斜杠），与输入侧同样归一后比较。
    pub fn derived_output_values(&self, plan: &TaskPlan) -> Result<Vec<String>, SafetyError> {
        let mut values = BTreeSet::new();
        for step in &plan.steps {
            let Some(spec) = self.get(&step.tool) else {
                return Err(SafetyError::UnknownTool(step.tool.clone()));
            };
            let params = step.params.as_object();
            for key in &spec.derived_outputs {
                if let Some(value) = params.and_then(|p| p.get(key)).and_then(Value::as_str) {
                    values.insert(path_key(value));
                }
            }
            // 组合输出：产物路径 = join(部件A, 部件B)。派生参数是可选的、
            // 模型通常不回填，但下游"工作空间"输入仍要能豁免存在性校验。
            let short_name = step.tool.rsplit('.').next().unwrap_or(&step.tool);
            for (tool, _, part_a, part_b) in COMPOSED_OUTPUTS {
                if *tool != short_name {
                    continue;
                }
                let folder = params.and_then(|p| p.get(*part_a)).and_then(Value::as_str);
                let name = params.and_then(|p| p.get(*part_b)).and_then(Value::as_str);
                if let (Some(folder), Some(name)) = (folder, name) {
                    let joined = Path::new(folder).join(name);
                    values.insert(path_key(&joined.to_string_lossy()));
                }
            }
        }
        Ok(values.into_iter().collect())
    }

    pub fn inferred_inputs(&self, plan: &TaskPlan) -> Result<Vec<PathBuf>, SafetyError> {
        let mut inputs = BTreeSet::new();
        for step in &plan.steps {
            let spec = self
                .get(&step.tool)
                .ok_or_else(|| SafetyError::UnknownTool(step.tool.clone()))?;
            let params = step.params.as_object();
            let hybrids = self.hybrid_inputs.get(&step.tool);
            for key in &spec.input_params {
                let is_hybrid = hybrids.is_some_and(|set| set.contains(key));
                for path in parameter_paths(params.and_then(|values| values.get(key))) {
                    if is_hybrid && !looks_like_filesystem_path(&path.to_string_lossy()) {
                        continue;
                    }
                    inputs.insert(path);
                }
            }
        }
        Ok(inputs.into_iter().collect())
    }
}

fn parameter_paths(value: Option<&Value>) -> Vec<PathBuf> {
    match value {
        Some(Value::String(path)) => vec![PathBuf::from(path)],
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_str)
            .map(PathBuf::from)
            .collect(),
        _ => Vec::new(),
    }
}

/// ArcPy 参数 datatype 中表示文件系统数据/文件位置的类型；组件精确匹配。
/// ArcGIS 的 datatype 随界面语言本地化（英文版返回 "Feature Layer"，
/// 中文版返回 "要素图层"），因此两套官方显示名必须同时收录；
/// DE*/GP* Python 标识符一并支持，覆盖以脚本形式导出的清单。
const PATH_LIKE_DATATYPES: &[&str] = &[
    // —— 英文（官方显示名，含空格按组件整体匹配）——
    "Address Locator",
    "Building Layer",
    "Building Scene Layer",
    "CAD Drawing Dataset",
    "Catalog Layer",
    "Compressed File",
    "Data Element",
    "Dataset",
    "3D Object Feature Layer",
    "Annotation Layer",
    "BIM File Workspace",
    "Dimension Layer",
    "Feature Class",
    "Feature Dataset",
    "Feature Layer",
    "File",
    "Geographic Dataset",
    "KML Layer",
    "Layer File",
    "Parcel Layer",
    "Report",
    "Trace Network",
    "Trace Network Layer",
    "Folder",
    "GeoData Server",
    "Geometric Network",
    "LAS Dataset",
    "LAS Dataset Layer",
    "Layer",
    "Group Layer",
    "Terrain Layer",
    "Map",
    "Mosaic Dataset",
    "Mosaic Layer",
    "Network Dataset",
    "Network Dataset Layer",
    "Parcel Fabric",
    "Parcel Fabric Layer",
    "Raster Band",
    "Raster Catalog",
    "Raster Dataset",
    "Raster Layer",
    "Relationship Class",
    "Scene Layer",
    "Table",
    "Table View",
    "TIN",
    "TIN Layer",
    "Toolbox",
    "Topology",
    "Topology Layer",
    "Trajectory Layer",
    "Utility Network",
    "Utility Network Layer",
    "Voxel Layer",
    "Workspace",
    "DEFeatureClass",
    "DEFeatureDataset",
    "DEFile",
    "DEFolder",
    "DERasterDataset",
    "DETable",
    "DEWorkspace",
    "GPFeatureLayer",
    "GPRasterLayer",
    "GPTableView",
    // —— 中文（中文版 ArcGIS / GeoScene Pro 显示名）——
    "3D 对象要素图层",
    "BIM 文件工作空间",
    "CAD 工程图数据集",
    "KML 图层",
    "报表",
    "编组图层",
    "地理数据集",
    "图层文件",
    "地形图层",
    "注记图层",
    "尺寸注记图层",
    "宗地图层",
    "适用于 ArcMap 的宗地结构图层",
    "追踪网络",
    "追踪网络图层",
    "要素图层",
    "要素类",
    "表视图",
    "表",
    "栅格数据集",
    "栅格图层",
    "栅格波段",
    "栅格目录",
    "镶嵌图层",
    "镶嵌数据集",
    "工作空间",
    "文件",
    "文件夹",
    "压缩文件",
    "文本文件",
    "LAS 数据集",
    "LAS 数据集图层",
    "TIN",
    "TIN 图层",
    "拓扑",
    "拓扑图层",
    "几何网络",
    "网络数据集",
    "网络数据集图层",
    "宗地结构",
    "宗地结构图层",
    "关系类",
    "地址定位器",
    "数据元素",
    "图层",
    "地图",
    "工具箱",
    "场景图层",
    "建筑场景图层",
    "建筑图层",
    "轨迹图层",
    "目录图层",
    "公共设施网络",
    "公共设施网络图层",
    "GeoDataServer",
    "数据集",
    "复合地理数据集",
    "要素集",
    "要素数据集",
    "体素图层",
    "CAD 绘图数据集",
];

/// 值类 datatype 白名单：确定不是文件系统位置的类型（组件精确匹配）。
/// 新 fixture 组件若两类都不命中，`fixture_datatypes_are_fully_classified`
/// 会失败——那时应判断它属于哪一类再补表，而不是静默按值处理。
const VALUE_LIKE_DATATYPES: &[&str] = &[
    // 中文（来自实际导出的清单）
    "字符串",
    "布尔型",
    "双精度型",
    "字段",
    "长整型",
    "值表",
    "SQL 表达式",
    "线性单位",
    "范围",
    "空间参考",
    "坐标系",
    "点",
    "日期",
    "加密字符串",
    "面积单位",
    "影像服务",
    "字段映射",
    "地图服务器",
    "包络矩形",
    "分析像元大小",
    "WMS 地图",
    "隐藏字符串",
    "计算器表达式",
    "WCS 覆盖",
    "Internet 切片图层",
    "地图服务器图层",
    "像元大小 XY",
    "图形图层",
    "栅格类型",
    "WMTS 图层",
    "变量",
    "记录集",
    "字段信息",
    "成对权重表",
    "插值",
    "ServerConnection",
    "金字塔",
    "分块大小",
    "压缩",
    "图表",
    "时间单位",
    "3D 切片图层",
    "图层组",
    // 英文常见对照
    "String",
    "Boolean",
    "Double",
    "Long",
    "Field",
    "Value Table",
    "SQL Expression",
    "Linear Unit",
    "Extent",
    "Spatial Reference",
    "Coordinate System",
    "Point",
    "Date",
    "Encrypted String",
    "Hidden String",
    "Area Unit",
    "Time Unit",
    "Image Service",
    "Field Map",
    "Map Server",
    "Envelope",
    "Analysis Cell Size",
    "Calculator Expression",
    "Cell Size XY",
    "Raster Type",
    "Record Set",
    "Field Info",
    "Weighted Pair Table",
];

fn datatype_components(datatype: Option<&Value>) -> Vec<&str> {
    let mut components = Vec::new();
    match datatype {
        Some(Value::String(text)) => {
            components.extend(text.split('|').map(str::trim));
        }
        Some(Value::Array(items)) => {
            for item in items {
                if let Some(text) = item.as_str() {
                    components.extend(text.split('|').map(str::trim));
                }
            }
        }
        _ => {}
    }
    components.retain(|component| !component.is_empty());
    components
}

/// 判断参数 datatype 是否指向文件系统位置。字符串可含 `|` 分隔多类型，
/// 数组同理；任一组件命中即按路径处理。缺失或为空按路径类处理（保守），
/// 未识别的非空类型按值处理——存在性由 Worker 执行期的活元数据校验兜底。
fn is_path_like_datatype(datatype: Option<&Value>) -> bool {
    let components = datatype_components(datatype);
    if components.is_empty() {
        return true;
    }
    components
        .iter()
        .any(|component| PATH_LIKE_DATATYPES.contains(component))
}

/// 输出参数是否仅表示内存图层/视图（非磁盘文件），例如 MakeFeatureLayer.out_layer。
fn is_memory_layer_output_datatype(datatype: Option<&Value>) -> bool {
    let components = datatype_components(datatype);
    !components.is_empty()
        && components
            .iter()
            .all(|component| MEMORY_LAYER_OUTPUT_DATATYPES.contains(component))
}

/// 输入参数是否同时接受值类型（如包络矩形/字符串）和路径类型（如要素类）。
fn is_hybrid_datatype(datatype: Option<&Value>) -> bool {
    let components = datatype_components(datatype);
    if components.is_empty() {
        return false;
    }
    let has_path = components
        .iter()
        .any(|component| PATH_LIKE_DATATYPES.contains(component));
    let has_value = components.iter().any(|component| {
        VALUE_LIKE_DATATYPES.contains(component)
            || VALUE_LIKE_DATATYPES
                .iter()
                .any(|known| known.eq_ignore_ascii_case(component))
    });
    has_path && has_value
}

pub fn validate_new_output(path: &Path) -> Result<(), SafetyError> {
    if !path.is_absolute() {
        return Err(SafetyError::RelativeOutput(path.to_owned()));
    }
    if path
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(SafetyError::ParentTraversal(path.to_owned()));
    }
    if path.exists() {
        return Err(SafetyError::ExistingOutput(path.to_owned()));
    }
    Ok(())
}

pub fn versioned_output(parent: &Path, stem: &str, extension: Option<&str>) -> PathBuf {
    let date = Local::now().format("%Y%m%d");
    for version in 1_u32.. {
        let mut name = format!("{stem}_v{version}_{date}");
        if let Some(ext) = extension.filter(|e| !e.is_empty()) {
            name.push('.');
            name.push_str(ext.trim_start_matches('.'));
        }
        let candidate = parent.join(name);
        if !candidate.exists() {
            return candidate;
        }
    }
    unreachable!("u32 output versions exhausted")
}

pub fn validate_plan(
    plan: &TaskPlan,
    registry: &ToolRegistry,
    check_files: bool,
) -> Result<Vec<String>, SafetyError> {
    if plan.steps.is_empty() {
        return Err(SafetyError::EmptyPlan);
    }
    let mut indegree: BTreeMap<String, usize> = BTreeMap::new();
    let mut dependents: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for step in &plan.steps {
        if indegree
            .insert(step.id.clone(), step.depends_on.len())
            .is_some()
        {
            return Err(SafetyError::DuplicateStep(step.id.clone()));
        }
        registry.validate_step(step, false)?;
    }
    for step in &plan.steps {
        for dependency in &step.depends_on {
            if !indegree.contains_key(dependency) {
                return Err(SafetyError::MissingDependency {
                    step: step.id.clone(),
                    dependency: dependency.clone(),
                });
            }
            dependents
                .entry(dependency.clone())
                .or_default()
                .push(step.id.clone());
        }
    }
    let mut queue: VecDeque<String> = indegree
        .iter()
        .filter(|(_, d)| **d == 0)
        .map(|(id, _)| id.clone())
        .collect();
    let mut ordered = Vec::with_capacity(plan.steps.len());
    while let Some(id) = queue.pop_front() {
        ordered.push(id.clone());
        for dependent in dependents.get(&id).into_iter().flatten() {
            let degree = indegree.get_mut(dependent).expect("known dependent");
            *degree -= 1;
            if *degree == 0 {
                queue.push_back(dependent.clone());
            }
        }
    }
    if ordered.len() != plan.steps.len() {
        return Err(SafetyError::DependencyCycle);
    }
    let inferred: BTreeSet<_> = registry.inferred_outputs(plan)?.into_iter().collect();
    let declared: BTreeSet<_> = plan.expected_outputs.iter().cloned().collect();
    if inferred != declared {
        return Err(SafetyError::OutputMismatch);
    }
    if check_files {
        for output in &inferred {
            validate_new_output(output)?;
        }
        // 统一归一化所有“本计划内上游将生成的路径/内存图层”，避免斜杠或大小写差异导致误判，
        // 同时支持 .gdb/.mdb/.sde 内部要素类引用（宿主持有容器存在或上游创建即可放行）。
        let mut created_keys: BTreeSet<String> =
            registry.derived_output_values(plan)?.into_iter().collect();
        for output in &inferred {
            created_keys.insert(path_key(&output.to_string_lossy()));
        }
        for input in registry.inferred_inputs(plan)? {
            if !input_exists_or_workspace(&input, &created_keys) {
                return Err(SafetyError::MissingInput(input));
            }
        }
    }
    Ok(ordered)
}

pub fn canonical_plan_json(plan: &TaskPlan) -> Result<Vec<u8>, serde_json::Error> {
    let value = serde_json::to_value(plan)?;
    serde_json::to_vec(&canonicalize(value))
}

fn canonicalize(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let ordered: BTreeMap<_, _> =
                map.into_iter().map(|(k, v)| (k, canonicalize(v))).collect();
            Value::Object(ordered.into_iter().collect())
        }
        Value::Array(values) => Value::Array(values.into_iter().map(canonicalize).collect()),
        other => other,
    }
}

pub fn plan_hash(plan: &TaskPlan) -> Result<String, serde_json::Error> {
    Ok(hex::encode(Sha256::digest(canonical_plan_json(plan)?)))
}

pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    Ok(hex::encode(Sha256::digest(fs::read(path)?)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gisdo_domain::{RuntimeKind, TaskPlan};
    use serde_json::json;
    use uuid::Uuid;

    fn step(id: &str, depends_on: &[&str]) -> PlanStep {
        PlanStep {
            id: id.into(),
            stage: None,
            requirement_refs: vec![],
            runtime: RuntimeKind::Native,
            tool: "verify_png".into(),
            params: json!({"input": "C:\\missing.png"}),
            depends_on: depends_on.iter().map(|s| (*s).into()).collect(),
            validation: ValidationPolicy::Png,
        }
    }

    fn plan(steps: Vec<PlanStep>) -> TaskPlan {
        TaskPlan {
            version: 1,
            id: Uuid::nil(),
            goal: "test".into(),
            steps,
            expected_outputs: vec![],
        }
    }

    #[test]
    fn stable_hash_ignores_object_key_order() {
        let mut a = plan(vec![step("a", &[])]);
        let mut b = a.clone();
        a.steps[0].params = json!({"input": "x", "b": 2, "a": 1});
        b.steps[0].params = json!({"a": 1, "input": "x", "b": 2});
        assert_eq!(plan_hash(&a).unwrap(), plan_hash(&b).unwrap());
    }

    #[test]
    fn rejects_cycles() {
        let err = validate_plan(
            &plan(vec![step("a", &["b"]), step("b", &["a"])]),
            &ToolRegistry::builtin(),
            false,
        )
        .unwrap_err();
        assert!(matches!(err, SafetyError::DependencyCycle));
    }

    #[test]
    fn sorts_dag() {
        let order = validate_plan(
            &plan(vec![step("b", &["a"]), step("a", &[])]),
            &ToolRegistry::builtin(),
            false,
        )
        .unwrap();
        assert_eq!(order, ["a", "b"]);
    }

    #[test]
    fn allows_a_dependency_output_as_a_later_input() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source.png");
        fs::write(&source, b"source").unwrap();
        let output = temp.path().join("output.png");
        let mut registry = ToolRegistry::builtin();
        registry.tools.insert(
            "native.copy".into(),
            ToolSpec {
                name: "native.copy".into(),
                runtimes: vec![RuntimeKind::Native],
                required_params: vec!["input".into(), "output".into()],
                input_params: vec!["input".into()],
                output_params: vec!["output".into()],
                derived_outputs: Vec::new(),
                write: true,
                destructive: false,
                default_validation: ValidationPolicy::None,
            },
        );
        let task = TaskPlan {
            version: 1,
            id: Uuid::nil(),
            goal: "pipeline".into(),
            expected_outputs: vec![output.clone()],
            steps: vec![
                PlanStep {
                    id: "write".into(),
                    stage: None,
                    requirement_refs: vec![],
                    runtime: RuntimeKind::Native,
                    tool: "native.copy".into(),
                    params: json!({"input":source,"output":output}),
                    depends_on: vec![],
                    validation: ValidationPolicy::None,
                },
                PlanStep {
                    id: "read".into(),
                    stage: None,
                    requirement_refs: vec![],
                    runtime: RuntimeKind::Native,
                    tool: "verify_png".into(),
                    params: json!({"input":output}),
                    depends_on: vec!["write".into()],
                    validation: ValidationPolicy::Png,
                },
            ],
        };
        assert!(validate_plan(&task, &registry, true).is_ok());
    }

    const INVENTORY_JSON: &str = include_str!("../../../fixtures/arcgis_tool_inventory.json");

    fn inventory_registry() -> ToolRegistry {
        ToolRegistry::builtin()
            .with_arcgis_inventory(INVENTORY_JSON)
            .unwrap()
    }

    fn pro_step(id: &str, tool: &str, params: Value) -> PlanStep {
        PlanStep {
            id: id.into(),
            stage: None,
            requirement_refs: vec![],
            runtime: RuntimeKind::Pro,
            tool: tool.into(),
            params,
            depends_on: vec![],
            validation: ValidationPolicy::Dataset,
        }
    }

    #[test]
    fn value_like_input_params_are_not_path_checked() {
        let registry = inventory_registry();
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("roads.shp");
        fs::write(&source, b"source").unwrap();
        let output = temp.path().join("roads_buffer.shp");
        let buffer = pro_step(
            "buffer",
            "analysis.Buffer",
            json!({
                "in_features": source,
                "out_feature_class": output,
                "buffer_distance_or_field": "100 Meters"
            }),
        );
        assert!(registry.validate_step(&buffer, true).is_ok());

        let table = temp.path().join("buildings.dbf");
        fs::write(&table, b"table").unwrap();
        let calc = pro_step(
            "calc",
            "management.CalculateField",
            json!({
                "in_table": table,
                "field": "POP",
                "expression": "!POP! * 2"
            }),
        );
        assert!(registry.validate_step(&calc, true).is_ok());
    }

    #[test]
    fn composed_output_chains_into_downstream_workspace_input() {
        // CreateFileGDB(folder, name) → FeatureClassToGeodatabase 的
        // Output_Geodatabase（Input 方向的工作空间）。派生参数不回填、
        // 下游引用的路径分隔符与 folder 参数不一致（/ vs \），都必须放行。
        let registry = inventory_registry();
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("bldgs.shp");
        fs::write(&source, b"shapefile").unwrap();
        let folder = temp.path().join("outputs");
        fs::create_dir(&folder).unwrap();
        let folder_posix = folder.to_string_lossy().replace('\\', "/");
        let _gdb = folder.join("test_20261024.gdb");
        let create = pro_step(
            "create_gdb",
            "management.CreateFileGDB",
            json!({
                "out_folder_path": folder_posix,
                "out_name": "test_20261024.gdb",
            }),
        );
        let mut import = pro_step(
            "import",
            "conversion.FeatureClassToGeodatabase",
            json!({
                "Input_Features": source,
                // 故意用正斜杠：与 join 合成的反斜杠路径在归一化后应相等。
                "Output_Geodatabase": format!("{}/test_20261024.gdb", folder_posix),
            }),
        );
        import.depends_on = vec!["create_gdb".into()];
        let task = TaskPlan {
            version: 1,
            id: Uuid::nil(),
            goal: "import".into(),
            expected_outputs: vec![],
            steps: vec![create, import],
        };
        assert!(
            validate_plan(&task, &registry, true).is_ok(),
            "组合输出应豁免下游工作空间输入的存在性校验"
        );
    }

    #[test]
    fn gdb_interior_feature_classes_and_memory_layer_chains_pass_validation() {
        let registry = inventory_registry();
        let temp = tempfile::tempdir().unwrap();
        let gdb = temp.path().join("city.gdb");
        fs::create_dir(&gdb).unwrap();
        // .gdb 内部要素类在 OS 上不是物理文件，但宿主 .gdb 存在应放行。
        let fc_in = gdb.join("buildings");
        let fc_out = gdb.join("buildings_sel");
        let make_lyr = pro_step(
            "make_lyr",
            "management.MakeFeatureLayer",
            json!({
                "in_features": fc_in,
                "out_layer": "bldg_lyr",
            }),
        );
        let mut select = pro_step(
            "select",
            "management.SelectLayerByAttribute",
            json!({
                "in_layer_or_view": "bldg_lyr",
                "selection_type": "NEW_SELECTION",
                "where_clause": "HEIGHT > 30",
            }),
        );
        select.depends_on = vec!["make_lyr".into()];
        let mut copy = pro_step(
            "copy",
            "management.CopyFeatures",
            json!({
                "in_features": "bldg_lyr",
                "out_feature_class": fc_out,
            }),
        );
        copy.depends_on = vec!["select".into()];
        let task = TaskPlan {
            version: 1,
            id: Uuid::nil(),
            goal: "filter buildings".into(),
            expected_outputs: vec![fc_out],
            steps: vec![make_lyr, select, copy],
        };
        assert!(
            validate_plan(&task, &registry, true).is_ok(),
            "GDB 内要素类 + MakeFeatureLayer 内存图层链应通过安全校验"
        );
    }

    #[test]
    fn hybrid_extent_param_does_not_fail_as_missing_input() {
        let registry = inventory_registry();
        let temp = tempfile::tempdir().unwrap();
        let raster = temp.path().join("dem.tif");
        fs::write(&raster, b"tif").unwrap();
        let out_raster = temp.path().join("dem_clip.tif");
        let clip = pro_step(
            "clip_raster",
            "management.Clip",
            json!({
                "in_raster": raster,
                "rectangle": "113.0 23.0 114.0 24.0",
                "out_raster": out_raster,
            }),
        );
        assert!(
            registry.validate_step(&clip, true).is_ok(),
            "包络矩形字符串不应被误判为缺失文件路径"
        );
    }

    #[test]
    fn in_place_and_creation_tools_are_marked_as_writes() {
        let registry = inventory_registry();
        for tool in [
            "management.CreateFileGDB",
            "management.CreateFeatureclass",
            "management.AddField",
            "management.CalculateField",
            "management.Append",
            "conversion.FeatureClassToGeodatabase",
        ] {
            assert_eq!(registry.is_write(tool), Some(true), "{tool} 应标为写操作");
        }
        assert_eq!(
            registry.is_write("management.MakeFeatureLayer"),
            Some(false)
        );
        assert_eq!(
            registry.is_write("management.SelectLayerByAttribute"),
            Some(false)
        );
    }

    #[test]
    fn path_like_inputs_still_require_existence() {
        let registry = inventory_registry();
        let temp = tempfile::tempdir().unwrap();
        let step = pro_step(
            "buffer",
            "analysis.Buffer",
            json!({
                "in_features": temp.path().join("missing.shp"),
                "out_feature_class": temp.path().join("out.shp"),
                "buffer_distance_or_field": "100 Meters"
            }),
        );
        let err = registry.validate_step(&step, true).unwrap_err();
        assert!(matches!(err, SafetyError::MissingInput(_)));
    }

    #[test]
    fn destructive_tools_are_flagged_not_blocked() {
        let registry = inventory_registry();
        let temp = tempfile::tempdir().unwrap();
        let victim = temp.path().join("victim.shp");
        fs::write(&victim, b"victim").unwrap();
        for tool in [
            "management.Delete",
            "management.DeleteFeatures",
            "management.TruncateTable",
        ] {
            assert_eq!(registry.is_destructive(tool), Some(true), "{tool}");
            let step = pro_step(
                "delete",
                tool,
                json!({"in_data": victim, "in_features": victim, "in_table": victim}),
            );
            // 硬拒绝已移除：参数齐全（目标存在）即可通过校验。
            assert!(registry.validate_step(&step, true).is_ok(), "{tool}");
        }
        assert_eq!(registry.is_destructive("analysis.Buffer"), Some(false));
        assert_eq!(registry.is_destructive("analysis.NoSuchTool"), None);
    }

    #[test]
    fn empty_plan_is_rejected() {
        let err = validate_plan(&plan(vec![]), &ToolRegistry::builtin(), false).unwrap_err();
        assert!(matches!(err, SafetyError::EmptyPlan));
    }

    #[test]
    fn datatype_classification_matches_path_components_exactly() {
        assert!(is_path_like_datatype(Some(&json!("要素图层"))));
        assert!(is_path_like_datatype(Some(&json!(
            "要素图层|场景图层|文件"
        ))));
        assert!(is_path_like_datatype(Some(&json!(["表视图", "栅格图层"]))));
        assert!(!is_path_like_datatype(Some(&json!("SQL 表达式"))));
        assert!(!is_path_like_datatype(Some(&json!("字段"))));
        assert!(!is_path_like_datatype(Some(&json!(["线性单位", "字段"]))));
        assert!(is_path_like_datatype(None));
        assert!(is_path_like_datatype(Some(&json!(""))));
    }

    #[test]
    fn english_datatypes_from_english_installs_are_path_like() {
        assert!(is_path_like_datatype(Some(&json!("Feature Layer"))));
        assert!(is_path_like_datatype(Some(&json!("Feature Class"))));
        assert!(is_path_like_datatype(Some(&json!("Table View"))));
        assert!(is_path_like_datatype(Some(&json!("Raster Dataset"))));
        assert!(is_path_like_datatype(Some(&json!("Workspace"))));
        assert!(is_path_like_datatype(Some(&json!("DEFeatureClass"))));
        assert!(is_path_like_datatype(Some(&json!(["GPFeatureLayer"]))));
        assert!(!is_path_like_datatype(Some(&json!("SQL Expression"))));
        assert!(!is_path_like_datatype(Some(&json!("Value Table"))));
        assert!(!is_path_like_datatype(Some(&json!("Linear unit"))));
        assert!(!is_path_like_datatype(Some(&json!("Coordinate System"))));
        assert!(!is_path_like_datatype(Some(&json!("Field"))));
    }

    #[test]
    fn fixture_datatypes_are_fully_classified() {
        // 清单里实际出现的每个 datatype 组件必须落在 路径类 ∪ 值类 两个
        // 精确集合里。新组件进来时此测试失败，提醒显式归类而不是静默按值处理。
        let root: Value =
            serde_json::from_str(include_str!("../../../fixtures/arcgis_tool_inventory.json"))
                .unwrap();
        let mut unclassified: Vec<String> = Vec::new();
        for tools in root["toolboxes"].as_object().unwrap().values() {
            for tool in tools.as_array().unwrap() {
                for param in tool["params"].as_array().unwrap() {
                    let datatype = param.get("datatype");
                    let components = match datatype {
                        Some(Value::String(text)) => vec![text.clone()],
                        Some(Value::Array(items)) => items
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect(),
                        _ => Vec::new(),
                    };
                    for component in components {
                        let component = component.trim();
                        if component.is_empty() {
                            continue;
                        }
                        let path_like = is_path_like_datatype(Some(&json!(component)));
                        let value_like = VALUE_LIKE_DATATYPES.contains(&component)
                            || VALUE_LIKE_DATATYPES.contains(&component.to_lowercase().as_str());
                        if !path_like && !value_like {
                            unclassified.push(component.to_owned());
                        }
                    }
                }
            }
        }
        assert!(
            unclassified.is_empty(),
            "清单存在未归类 datatype（应补 PATH_LIKE 或 VALUE_LIKE）：{unclassified:?}"
        );
    }

    #[test]
    fn python_worker_datatype_set_covers_rust_set() {
        // 双语集合两处维护（Rust 精确枚举 / Python 前缀+集合），漂移在此暴露。
        let python = include_str!("../../../workers/common/worker_core.py");
        let start = python
            .find("PATH_LIKE_DATATYPES = frozenset([")
            .expect("python set");
        let end = python[start..].find("])").expect("python set end") + start;
        let block = &python[start..end];
        let python_entries: Vec<String> = block
            .lines()
            .flat_map(|line| {
                let line = line.split('#').next().unwrap_or("");
                line.matches('"').map(|_| ()).count();
                // 提取 "..." / u"..." 字面量
                let mut found = Vec::new();
                let mut rest = line;
                while let Some(pos) = rest.find('"') {
                    let tail = &rest[pos + 1..];
                    if let Some(close) = tail.find('"') {
                        found.push(tail[..close].to_owned());
                        rest = &tail[close + 1..];
                    } else {
                        break;
                    }
                }
                found
            })
            .map(|entry| entry.to_lowercase())
            .collect();
        let python_set: std::collections::BTreeSet<_> = python_entries.into_iter().collect();
        let prefixes = [
            "defile",
            "defolder",
            "deworkspace",
            "defeature",
            "deraster",
            "detable",
            "gplayer",
            "gpfeature",
            "gpraster",
            "gptable",
        ];
        let mut missing = Vec::new();
        for entry in PATH_LIKE_DATATYPES {
            let lowered = entry.to_lowercase();
            let covered = python_set.contains(&lowered)
                || prefixes.iter().any(|prefix| lowered.starts_with(prefix));
            if !covered {
                missing.push(entry.to_string());
            }
        }
        assert!(missing.is_empty(), "Python PATH_LIKE 缺少: {missing:?}");
    }

    #[test]
    fn inventory_tools_accept_pro_and_arcmap_runtimes() {
        let registry = inventory_registry();
        for tool in [
            "analysis.Buffer",
            "management.Project",
            "conversion.FeaturesToJSON",
        ] {
            let spec = registry.get(tool).expect(tool);
            assert!(spec.runtimes.contains(&RuntimeKind::Pro), "{tool}");
            assert!(spec.runtimes.contains(&RuntimeKind::Arcmap), "{tool}");
        }
        let pairwise = registry
            .get("analysis.PairwiseClip")
            .expect("pairwise clip");
        assert!(pairwise.runtimes.contains(&RuntimeKind::Pro));
        assert!(!pairwise.runtimes.contains(&RuntimeKind::Arcmap));

        // ArcMap 运行时执行 analysis.Buffer 应通过校验（文件检查关闭）。
        let arcmap_step = PlanStep {
            runtime: RuntimeKind::Arcmap,
            ..pro_step(
                "buffer",
                "analysis.Buffer",
                json!({
                    "in_features": "C:\\roads.shp",
                    "out_feature_class": "C:\\out\\roads_buffer.shp",
                    "buffer_distance_or_field": "100 Meters"
                }),
            )
        };
        assert!(registry.validate_step(&arcmap_step, false).is_ok());
    }
}
