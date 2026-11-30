# -*- coding: utf-8 -*-
from __future__ import print_function

"""GISdo ArcPy JSONL Worker core (Python 2.7/3.x compatible).

Stdout is protocol-only. Diagnostics go to stderr. The Rust supervisor serializes
requests per process and kills the process for hard cancellation.
"""

import gc
import glob
import io
import json
import os
import platform
import re
import struct
import sys
import time
import traceback


PROTOCOL_VERSION = 1
# 白名单须与规划侧暴露的工具清单一致；cartography 支持制图类任务
# （导出 PNG/PPP X 的前置制图步骤）。
ALLOWED_TOOLBOXES = ("management", "analysis", "conversion", "cartography")

# 与 Rust 端 safety 注册表同准则：Delete 族/TruncateTable 没有输出参数
# 但会销毁输入数据。write_started=True 让取消/失败时正确标记 uncertain。
DESTRUCTIVE_TOOL_NAMES = ("TruncateTable",)


def is_destructive_tool(tool):
    tool_name = to_text(tool or "").rsplit(".", 1)[-1]
    return tool_name.startswith("Delete") or tool_name in DESTRUCTIVE_TOOL_NAMES


CUSTOM_TOOLS = (
    "inspect_aprx", "inspect_mxd", "inspect_gdb", "package_project", "verify_png"
)

DISCOVERY_EXTENSIONS = (
    ".shp", ".geojson", ".json", ".gpkg", ".sqlite", ".dbf", ".csv",
    ".tif", ".tiff", ".img", ".jp2", ".crf", ".las", ".laz",
    ".dwg", ".dxf", ".dgn", ".aprx", ".mxd", ".lyr", ".lyrx",
    ".kml", ".kmz",
)


class ProtocolError(Exception):
    pass


class FakeParameter(object):
    def __init__(self, name, direction, required, datatype):
        self.name = name
        self.direction = direction
        self.parameterType = "Required" if required else "Optional"
        self.datatype = datatype


class FakeResult(object):
    def __init__(self, output):
        self.output = output

    def getOutput(self, _index):
        return self.output


class FakeToolbox(object):
    def __getattr__(self, _name):
        def run(**params):
            output = None
            for key in sorted(params):
                if key.startswith("out_") or key in ("output", "output_file"):
                    output = params[key]
            if output:
                parent = os.path.dirname(output)
                if parent and not os.path.isdir(parent):
                    os.makedirs(parent)
                with io.open(output, "w", encoding="utf-8") as handle:
                    handle.write(u"fake arcpy result")
            return FakeResult(output or "")
        return run


class FakeArcpy(object):
    class _Env(object):
        overwriteOutput = False
        workspace = None
        scratchWorkspace = None
    env = _Env()
    management = FakeToolbox()
    analysis = FakeToolbox()
    conversion = FakeToolbox()

    @staticmethod
    def GetParameterInfo(_full_name):
        return [
            FakeParameter("in_features", "Input", True, "DEFeatureClass"),
            FakeParameter("out_feature_class", "Output", True, "DEFeatureClass"),
        ]

    @staticmethod
    def GetInstallInfo():
        return {"Version": "fake"}

    @staticmethod
    def GetMessages():
        return "fake complete"

    @staticmethod
    def Exists(path):
        return os.path.exists(path)

    @staticmethod
    def Describe(path):
        class Description(object):
            catalogPath = path
            extent = None
            spatialReference = None
        return Description()

    @staticmethod
    def ClearWorkspaceCache_management():
        return None


def load_arcpy():
    if os.environ.get("GISDO_WORKER_FAKE_ARCPY") == "1":
        return FakeArcpy()
    import arcpy
    return arcpy


def stderr(message):
    data = (u"[gisdo-worker] " + to_text(message) + u"\n").encode("utf-8", "replace")
    stream = getattr(sys.stderr, "buffer", sys.stderr)
    stream.write(data)
    stream.flush()


def to_text(value):
    if isinstance(value, type(u"")):
        return value
    try:
        return value.decode("utf-8", "replace")
    except AttributeError:
        return type(u"")(value)


# 协议输出通道。main() 启动时由 isolate_native_stdout() 填充；
# 为空时回退到 sys.stdout（单元测试直接调函数的场景）。
_PROTOCOL = None


def isolate_native_stdout():
    """把协议通道与进程 stdout 分离。

    ArcPy/native 层（许可组件、投影引擎）可能直写 fd 1，一行脏数据就会让
    Rust 侧协议解析报废整个运行时。必须在 import arcpy 之前执行：dup 出
    真实 stdout 作为协议通道，再让 fd 1 指向 stderr（Rust 已把 stderr 泵进
    日志），此后一切 native 层输出只污染日志而不破坏协议。
    """
    global _PROTOCOL
    try:
        protocol_fd = os.dup(1)
        os.dup2(2, 1)
        _PROTOCOL = os.fdopen(protocol_fd, "wb", 0)
    except Exception as error:
        _PROTOCOL = None
        try:
            stderr("stdout isolation failed, protocol falls back to fd 1: %s" % error)
        except Exception:
            pass


def emit(record):
    payload = json.dumps(record, ensure_ascii=False, separators=(",", ":"))
    if not isinstance(payload, bytes):
        payload = payload.encode("utf-8")
    stream = _PROTOCOL if _PROTOCOL is not None else getattr(sys.stdout, "buffer", sys.stdout)
    stream.write(payload + b"\n")
    stream.flush()


def read_request():
    stream = getattr(sys.stdin, "buffer", sys.stdin)
    line = stream.readline()
    if not line:
        return None
    if isinstance(line, bytes):
        line = line.decode("utf-8")
    value = json.loads(line)
    if not isinstance(value, dict) or not value.get("type"):
        raise ProtocolError("request must be an object with type")
    return value


def parameter_schema(arcpy, toolbox, tool_name):
    full_name = "%s_%s" % (tool_name, toolbox)
    schema = []
    for parameter in arcpy.GetParameterInfo(full_name) or []:
        name = getattr(parameter, "name", None)
        if not name:
            continue
        schema.append({
            "name": name,
            "direction": getattr(parameter, "direction", None),
            "required": getattr(parameter, "parameterType", None) == "Required",
            "datatype": getattr(parameter, "datatype", None),
            # 派生输出是图层/视图等内存对象，不做绝对路径/存在性校验。
            "derived": getattr(parameter, "parameterType", None) == "Derived",
        })
    return schema


# 与 Rust 端 crates/safety 的 PATH_LIKE_DATATYPES 保持一致：ArcGIS 的
# datatype 随界面语言本地化（英文版返回 "Feature Layer"，中文版返回
# "要素图层"），两套官方名必须同时收录。只做组件精确匹配，避免
# "值表" 这类值容器被子串规则误判成数据集。
PATH_LIKE_DATATYPES = frozenset([
    u"3d object feature layer", u"address locator", u"annotation layer",
    u"bim file workspace",
    u"building layer", u"building scene layer", u"cad drawing dataset",
    u"catalog layer", u"compressed file", u"data element", u"dataset",
    u"dimension layer", u"feature class", u"feature dataset",
    u"feature layer", u"file", u"folder", u"geodata server",
    u"geographic dataset", u"geometric network", u"group layer",
    u"kml layer", u"las dataset", u"las dataset layer", u"layer",
    u"layer file", u"map", u"mosaic dataset", u"mosaic layer",
    u"network dataset", u"network dataset layer", u"parcel fabric",
    u"parcel fabric layer", u"parcel layer", u"report", u"raster band",
    u"raster catalog", u"raster dataset", u"raster layer",
    u"relationship class", u"scene layer", u"table", u"table view", u"tin",
    u"tin layer", u"toolbox", u"topology", u"topology layer",
    u"trace network", u"trace network layer", u"trajectory layer",
    u"terrain layer", u"utility network", u"utility network layer",
    u"voxel layer", u"workspace",
    u"3d 对象要素图层", u"bim 文件工作空间", u"cad 工程图数据集",
    u"kml 图层", u"报表", u"编组图层", u"地理数据集", u"图层文件",
    u"地形图层", u"注记图层", u"尺寸注记图层", u"宗地图层",
    u"适用于 arcmap 的宗地结构图层", u"追踪网络", u"追踪网络图层",
    u"要素图层", u"要素类", u"表视图", u"表", u"栅格数据集", u"栅格图层",
    u"栅格波段", u"栅格目录", u"镶嵌图层", u"镶嵌数据集", u"工作空间",
    u"文件", u"文件夹", u"压缩文件", u"文本文件", u"las 数据集",
    u"las 数据集图层", u"tin", u"tin 图层", u"拓扑", u"拓扑图层",
    u"几何网络", u"网络数据集", u"网络数据集图层", u"宗地结构",
    u"宗地结构图层", u"关系类", u"地址定位器", u"数据元素", u"图层", u"编组图层", u"地形图层",
    u"地图", u"工具箱", u"场景图层", u"建筑场景图层", u"建筑图层",
    u"轨迹图层", u"目录图层", u"公共设施网络", u"公共设施网络图层",
    u"geodataserver", u"数据集", u"复合地理数据集", u"要素集",
    u"要素数据集", u"体素图层", u"cad 绘图数据集",
])

# 脚本环境导出的 GP 数据类型标识符（DEFeatureClass / GPFeatureLayer 等）。
PY_DATASET_PREFIXES = (
    "defile", "defolder", "deworkspace", "defeature", "deraster", "detable",
    "gplayer", "gpfeature", "gpraster", "gptable",
)

# 纯内存图层/视图输出类型：Output 方向遇到这些类型（如 MakeFeatureLayer.out_layer）
# 是内存图层名而非磁盘文件路径，不要求绝对路径也不做磁盘产物校验。
MEMORY_LAYER_OUTPUT_DATATYPES = frozenset([
    u"feature layer", u"table view", u"raster layer", u"mosaic layer", u"layer",
    u"gpfeaturelayer", u"gprasterlayer", u"gptableview", u"gplayer",
    u"要素图层", u"表视图", u"栅格图层", u"镶嵌图层", u"图层",
])

# 常见值类型：用于识别混合参数（例如 management.Clip.rectangle 同时接受包络矩形和要素类）。
VALUE_LIKE_DATATYPES = frozenset([
    u"string", u"boolean", u"double", u"long", u"field", u"value table",
    u"sql expression", u"linear unit", u"extent", u"envelope",
    u"spatial reference", u"coordinate system", u"point", u"date",
    u"area unit", u"time unit", u"analysis cell size", u"cell size xy",
    u"字符串", u"布尔型", u"双精度型", u"长整型", u"字段", u"值表",
    u"sql 表达式", u"线性单位", u"范围", u"包络矩形",
    u"空间参考", u"坐标系", u"点", u"日期",
    u"面积单位", u"时间单位", u"分析像元大小", u"像元大小 xy",
])


def datatype_components(datatype):
    if isinstance(datatype, (list, tuple)):
        parts = []
        for item in datatype:
            parts.extend(datatype_components(item))
        return parts
    text = to_text(datatype or "").strip()
    if not text:
        return []
    parts = re.split(r"[|;,]", text)
    return [part.strip().lower() for part in parts if part.strip()]


def looks_like_dataset_type(datatype):
    for component in datatype_components(datatype):
        if component in PATH_LIKE_DATATYPES:
            return True
        if component.startswith(PY_DATASET_PREFIXES):
            return True
    return False


def is_memory_layer_output_type(datatype):
    components = datatype_components(datatype)
    return bool(components) and all(c in MEMORY_LAYER_OUTPUT_DATATYPES for c in components)


def is_hybrid_dataset_type(datatype):
    components = datatype_components(datatype)
    if not components:
        return False
    has_path = any(
        c in PATH_LIKE_DATATYPES or c.startswith(PY_DATASET_PREFIXES)
        for c in components
    )
    has_value = any(c in VALUE_LIKE_DATATYPES for c in components)
    return has_path and has_value


def looks_like_path_value(value):
    text = to_text(value or "").strip()
    if not text:
        return False
    if os.path.isabs(text) or text.startswith("\\\\"):
        return True
    lower = text.lower()
    for ext in (".shp", ".gdb", ".mdb", ".sde", ".tif", ".tiff", ".img", ".dbf", ".csv", ".gpkg", ".geojson", ".lyr", ".lyrx"):
        if lower.endswith(ext):
            return True
    return False


def values(value):
    if isinstance(value, list):
        return value
    return [value]


def _requires_table(joined):
    # “值表”/Value Table 只是值容器，不含 表/表视图 这类真实数据表类型。
    text = joined.lower()
    has_table = "table" in text or u"表" in text
    is_value_table = "value table" in text or u"值表" in text
    return has_table and not is_value_table


GENERIC_DATASET_DATATYPES = frozenset([
    u"dataset", u"data element", u"geographic dataset", u"composite geodataset",
    u"layer", u"group layer",
    u"数据集", u"数据元素", u"地理数据集", u"复合地理数据集", u"图层", u"编组图层",
])

CONTAINER_DATATYPES = frozenset([
    u"workspace", u"folder", u"bim file workspace", u"deworkspace", u"defolder",
    u"工作空间", u"文件夹", u"bim 文件工作空间",
])


def validate_input_compatibility(arcpy, path, datatype):
    """Reject incompatible dataset types using UNION semantics for polymorphic parameters."""
    components = datatype_components(datatype)
    if not components:
        return
    # 若参数接受通用数据集/数据元素/容器，放行由 ArcPy 自行校验。
    if any(c in GENERIC_DATASET_DATATYPES or c in CONTAINER_DATATYPES for c in components):
        return
    allows_feature = any("feature" in c or u"要素" in c for c in components)
    allows_raster = any("raster" in c or u"栅格" in c for c in components)
    allows_table = any(_requires_table(c) for c in components)
    if not (allows_feature or allows_raster or allows_table):
        return
    # 拒绝普通文件夹作为数据集输入（但允许 ESRI Grid 目录或 .gdb 等可由 Describe 识别的栅格）。
    if os.path.isdir(path):
        try:
            description = arcpy.Describe(path)
        except Exception:
            raise ProtocolError(
                "input parameter requires a dataset, but a folder/workspace was provided: %s" % path
            )
        dir_kind = to_text(getattr(description, "dataType", "") or "").lower()
        if dir_kind in ("folder", "workspace", "file", "") or "folder" in dir_kind or "workspace" in dir_kind:
            raise ProtocolError(
                "input parameter requires a dataset, but a folder/workspace was provided: %s" % path
            )
    else:
        try:
            description = arcpy.Describe(path)
        except Exception as error:
            raise ProtocolError("cannot describe input dataset %s: %s" % (path, error))
    actual_is_feature = bool(getattr(description, "shapeType", None))
    actual_kind = (
        to_text(getattr(description, "dataType", "") or "")
        + " "
        + to_text(getattr(description, "datasetType", "") or "")
    ).lower()
    actual_is_raster = "raster" in actual_kind or u"栅格" in actual_kind
    # 在 ArcGIS 中，要素类/Shapefile 本身就是合法的表视图（CalculateField/AddField/Statistics 均支持）。
    actual_is_table = (
        actual_is_feature
        or "table" in actual_kind
        or "dbase" in actual_kind
        or "text" in actual_kind
        or u"表" in actual_kind
    )
    matched = (
        (allows_feature and actual_is_feature)
        or (allows_raster and actual_is_raster)
        or (allows_table and actual_is_table)
    )
    if not matched:
        expected = []
        if allows_feature:
            expected.append("feature")
        if allows_raster:
            expected.append("raster")
        if allows_table:
            expected.append("table")
        raise ProtocolError(
            "input parameter requires %s dataset, got %s: %s"
            % ("/".join(expected), actual_kind.strip() or "unknown", path)
        )


def validate_official_step(arcpy, step, runtime_kind=None):
    tool = step.get("tool") or ""
    if tool.lower() in ("getcount", "management.getcount"):
        raise ProtocolError("GetCount is redundant; validation is automatic")
    if "." not in tool:
        raise ProtocolError("official tool must be toolbox.tool")
    toolbox, tool_name = tool.split(".", 1)
    if toolbox not in ALLOWED_TOOLBOXES:
        raise ProtocolError("toolbox is not allowed: %s" % toolbox)
    raw_params = step.get("params") or {}
    if not isinstance(raw_params, dict):
        raise ProtocolError("params must be an object")
    schema = parameter_schema(arcpy, toolbox, tool_name)
    # 兼容 Pro 与 ArcMap 10.x 之间的参数名大小写差异（例如 Input_Features vs input_features）。
    by_lower = dict((item["name"].lower(), item["name"]) for item in schema)
    params = {}
    for key, val in raw_params.items():
        canonical = by_lower.get(to_text(key).lower(), key)
        params[canonical] = val
    # ArcMap 10.x 的 CalculateField 不支持 "PYTHON3"，自动兼容映射为 "PYTHON_9.3"。
    if runtime_kind == "arcmap" and tool_name.lower() == "calculatefield":
        expr_type = params.get("expression_type")
        if isinstance(expr_type, (bytes, type(u""))) and to_text(expr_type).strip().upper() == "PYTHON3":
            params["expression_type"] = "PYTHON_9.3"
    known = set(item["name"] for item in schema)
    unknown = sorted(set(params) - known)
    if unknown:
        raise ProtocolError("unknown parameters for %s: %s" % (tool, ", ".join(unknown)))
    missing = [item["name"] for item in schema if item["required"] and item["name"] not in params]
    if missing:
        raise ProtocolError("missing required parameters for %s: %s" % (tool, ", ".join(missing)))
    inputs = []
    outputs = []
    has_disk_output_param = any(
        item["direction"] == "Output" and not is_memory_layer_output_type(item["datatype"])
        for item in schema
    )
    for item in schema:
        if item["name"] not in params or not looks_like_dataset_type(item["datatype"]):
            continue
        targets = [to_text(raw) for raw in values(params[item["name"]]) if isinstance(raw, (bytes, type(u"")))]
        if item["direction"] == "Output":
            if item.get("derived") or is_memory_layer_output_type(item["datatype"]):
                continue
            outputs.extend(targets)
        elif item["direction"] == "Input":
            if is_hybrid_dataset_type(item["datatype"]):
                targets = [t for t in targets if looks_like_path_value(t)]
            inputs.extend(targets)
    input_types = {}
    for item in schema:
        if item["name"] not in params or item["direction"] != "Input":
            continue
        for target in values(params[item["name"]]):
            if isinstance(target, (bytes, type(u""))):
                input_types[to_text(target)] = item["datatype"]
    for path in inputs:
        if path and not arcpy.Exists(path) and not os.path.exists(path):
            raise ProtocolError("input does not exist: %s" % path)
        validate_input_compatibility(arcpy, path, input_types.get(path))
    for path in outputs:
        if not os.path.isabs(path):
            raise ProtocolError("output must be absolute: %s" % path)
        if arcpy.Exists(path) or os.path.exists(path):
            raise ProtocolError("output already exists: %s" % path)
    validate_free_space(inputs, outputs)
    return toolbox, tool_name, coerce_official_params(arcpy, schema, params), outputs, has_disk_output_param


def dataset_bytes(path):
    if os.path.isfile(path):
        stem, extension = os.path.splitext(path)
        if extension.lower() == ".shp":
            return sum(os.path.getsize(item) for item in glob.glob(stem + ".*") if os.path.isfile(item))
        return os.path.getsize(path)
    if os.path.isdir(path):
        total = 0
        for root, _dirs, names in os.walk(path):
            for name in names:
                try:
                    total += os.path.getsize(os.path.join(root, name))
                except OSError:
                    pass
        return total
    return 0


def nearest_existing_parent(path):
    candidate = os.path.abspath(os.path.dirname(path) or path)
    while not os.path.exists(candidate):
        parent = os.path.dirname(candidate)
        if parent == candidate:
            break
        candidate = parent
    return candidate


def free_bytes(path):
    root = nearest_existing_parent(path)
    if sys.platform == "win32":
        import ctypes
        available = ctypes.c_ulonglong(0)
        total = ctypes.c_ulonglong(0)
        free = ctypes.c_ulonglong(0)
        ok = ctypes.windll.kernel32.GetDiskFreeSpaceExW(
            to_text(root), ctypes.byref(available), ctypes.byref(total), ctypes.byref(free)
        )
        if not ok:
            raise ctypes.WinError()
        return available.value
    stats = os.statvfs(root)
    return stats.f_bavail * stats.f_frsize


def validate_free_space(inputs, outputs):
    if not outputs:
        return
    input_bytes = sum(dataset_bytes(path) for path in inputs)
    required = max(64 * 1024 * 1024, int(input_bytes * 1.10) + 64 * 1024 * 1024)
    checked_roots = set()
    for output in outputs:
        root = os.path.splitdrive(os.path.abspath(output))[0].lower()
        if root in checked_roots:
            continue
        checked_roots.add(root)
        available = free_bytes(output)
        if available < required:
            raise ProtocolError(
                "insufficient free space for output: available=%s required=%s path=%s"
                % (available, required, output)
            )


def ensure_output_parents(outputs):
    for path in outputs:
        parent = os.path.dirname(path)
        if not parent or os.path.isdir(parent):
            continue
        # 输出落在既有 .gdb/.mdb/.sde 内部时绝不物理建目录：
        # 要素数据集应由工具自身创建，makedirs 会在库内制造垃圾目录。
        probe = parent
        inside_workspace = False
        while probe and os.path.exists(probe):
            if probe.lower().endswith((".gdb", ".mdb", ".sde")):
                inside_workspace = True
                break
            ancestor = os.path.dirname(probe)
            if ancestor == probe:
                break
            probe = ancestor
        if inside_workspace:
            continue
        lower = parent.lower()
        if lower.endswith((".gdb", ".mdb", ".sde")):
            raise ProtocolError("output workspace does not exist: %s" % parent)
        os.makedirs(parent)


def coerce_official_params(arcpy, schema, params):
    converted = dict(params)
    for item in schema:
        name = item["name"]
        if name not in converted:
            continue
        datatype = to_text(item.get("datatype") or "").lower()
        if u"坐标系" not in datatype and "coordinate system" not in datatype and "spatial reference" not in datatype:
            continue
        value = converted[name]
        if isinstance(value, (bytes, type(u""))):
            text = to_text(value).strip()
            if text.lower().startswith("epsg:"):
                text = text.split(":", 1)[1]
            if text.isdigit():
                value = int(text)
        if isinstance(value, int):
            converted[name] = arcpy.SpatialReference(value)
    return converted


def extent_json(extent):
    if extent is None:
        return None
    try:
        return {
            "xmin": extent.XMin, "ymin": extent.YMin,
            "xmax": extent.XMax, "ymax": extent.YMax,
        }
    except Exception:
        return None


def role_hints(path, shape_type, count):
    name = to_text(path).lower()
    hints = []
    if any(marker in name for marker in (u"边界", u"区界", u"行政区", u"范围", "boundary", "border", "mask", "clip")):
        hints.append("likely_clip_boundary")
    if any(marker in name for marker in (u"建筑", u"房屋", "building", "footprint")):
        hints.append("likely_primary_input")
    if to_text(shape_type or "").lower() == "polygon" and count is not None and count <= 100:
        hints.append("small_polygon_boundary_candidate")
    return hints


def describe_dataset(arcpy, path):
    item = {"path": path, "name": os.path.basename(path), "exists": bool(arcpy.Exists(path) or os.path.exists(path))}
    try:
        description = arcpy.Describe(path)
        item["data_type"] = to_text(getattr(description, "dataType", "") or "")
        item["dataset_type"] = to_text(getattr(description, "datasetType", "") or "")
        item["shape_type"] = to_text(getattr(description, "shapeType", "") or "") or None
        item["extent"] = extent_json(getattr(description, "extent", None))
        spatial_reference = getattr(description, "spatialReference", None)
        if spatial_reference is not None:
            item["spatial_reference"] = {
                "name": to_text(getattr(spatial_reference, "name", "") or ""),
                "factory_code": getattr(spatial_reference, "factoryCode", None),
                "type": to_text(getattr(spatial_reference, "type", "") or ""),
            }
        count = None
        try:
            count = int(arcpy.management.GetCount(path).getOutput(0))
        except Exception:
            try:
                count = int(arcpy.GetCount_management(path).getOutput(0))
            except Exception:
                pass
        item["count"] = count
        try:
            item["fields"] = [to_text(field.name) for field in arcpy.ListFields(path)][:40]
        except Exception:
            item["fields"] = []
        item["role_hints"] = role_hints(path, item.get("shape_type"), count)
        shape_type = to_text(item.get("shape_type") or "").lower()
        kind = (to_text(item.get("data_type") or "") + " " + to_text(item.get("dataset_type") or "")).lower()
        is_spatial = item.get("extent") is not None and item.get("spatial_reference") is not None
        has_geometry = shape_type not in ("", "null")
        is_raster = "raster" in kind or u"栅格" in kind
        is_table = "table" in kind or "text" in kind or u"表" in kind
        item["usable"] = bool((is_spatial and (has_geometry or is_raster)) or (is_table and count is not None))
        if not item["usable"]:
            item["unusable_reason"] = "missing usable geometry, extent, or spatial reference"
    except Exception as error:
        item["usable"] = False
        item["inspection_error"] = "%s: %s" % (type(error).__name__, to_text(error))
    return item


def discover_paths(arcpy, roots, max_items):
    candidates = []
    seen = set()
    truncated = False

    def add(path):
        normalized = os.path.normcase(os.path.abspath(path))
        if normalized in seen:
            return True
        seen.add(normalized)
        candidates.append(os.path.abspath(path))
        return len(candidates) < max_items

    for original in roots:
        root = os.path.abspath(to_text(original))
        if not os.path.exists(root) and not arcpy.Exists(root):
            if add(root):
                continue
            truncated = True
            break
        if os.path.isfile(root) or not os.path.isdir(root):
            if not add(root):
                truncated = True
                break
            continue
        if root.lower().endswith((".gdb", ".mdb", ".sde")):
            try:
                for walk_root, _dirs, names in arcpy.da.Walk(root):
                    for name in names:
                        if not add(os.path.join(walk_root, name)):
                            truncated = True
                            break
                    if truncated:
                        break
            except Exception as error:
                candidates.append({"path": root, "inspection_error": to_text(error)})
            if truncated:
                break
            continue
        for walk_root, dirs, names in os.walk(root):
            workspace_dirs = [name for name in dirs if name.lower().endswith((".gdb", ".mdb"))]
            dirs[:] = [name for name in dirs if name not in workspace_dirs]
            for workspace in workspace_dirs:
                workspace_path = os.path.join(walk_root, workspace)
                try:
                    for data_root, _data_dirs, data_names in arcpy.da.Walk(workspace_path):
                        for name in data_names:
                            if not add(os.path.join(data_root, name)):
                                truncated = True
                                break
                        if truncated:
                            break
                except Exception:
                    add(workspace_path)
                if truncated:
                    break
            if truncated:
                break
            for name in names:
                extension = os.path.splitext(name)[1].lower()
                if extension == ".dbf" and os.path.isfile(os.path.join(walk_root, os.path.splitext(name)[0] + ".shp")):
                    continue
                if extension in DISCOVERY_EXTENSIONS:
                    if not add(os.path.join(walk_root, name)):
                        truncated = True
                        break
            if truncated:
                break
        if truncated:
            break

    datasets = []
    for candidate in candidates:
        if isinstance(candidate, dict):
            datasets.append(candidate)
        else:
            datasets.append(describe_dataset(arcpy, candidate))
    return {
        "roots": [to_text(path) for path in roots],
        "datasets": datasets,
        "dataset_count": len(datasets),
        "truncated": truncated,
    }


def validate_output(arcpy, path, policy):
    record = {"path": path, "exists": bool(arcpy.Exists(path) or os.path.exists(path))}
    if not record["exists"]:
        # 预期中的校验失败（工具跑完但产物缺失），进程状态由 cleanup_arcpy
        # 清理后可继续服务，不算 severe。
        raise ProtocolError("declared output was not created: %s" % path)
    if policy == "none":
        return record
    if policy == "png":
        record.update(validate_png(path))
        return record
    try:
        description = arcpy.Describe(path)
        spatial_reference = getattr(description, "spatialReference", None)
        if spatial_reference is not None:
            record["spatial_reference"] = {
                "name": getattr(spatial_reference, "name", None),
                "factory_code": getattr(spatial_reference, "factoryCode", None),
            }
        record["extent"] = extent_json(getattr(description, "extent", None))
        try:
            record["count"] = int(arcpy.management.GetCount(path).getOutput(0))
        except Exception:
            try:
                record["count"] = int(arcpy.GetCount_management(path).getOutput(0))
            except Exception:
                pass
    except Exception as error:
        record["describe_warning"] = "%s: %s" % (type(error).__name__, error)
    return record


def validate_png(path):
    with io.open(path, "rb") as handle:
        header = handle.read(24)
    if len(header) < 24 or header[:8] != b"\x89PNG\r\n\x1a\n":
        raise RuntimeError("not a valid PNG: %s" % path)
    width, height = struct.unpack(">II", header[16:24])
    if width < 16 or height < 16:
        raise RuntimeError("PNG dimensions too small: %sx%s" % (width, height))
    return {"width": width, "height": height, "bytes": os.path.getsize(path)}


def inspect_aprx(arcpy, path):
    if not os.path.isfile(path):
        raise ProtocolError("project does not exist: %s" % path)
    project = arcpy.mp.ArcGISProject(path)
    try:
        maps = project.listMaps()
        layouts = project.listLayouts()
        broken = []
        for map_item in maps:
            for layer in map_item.listLayers():
                if getattr(layer, "isBroken", False):
                    broken.append({"map": map_item.name, "layer": layer.name})
        return {"project": path, "maps_count": len(maps), "layouts_count": len(layouts), "broken_count": len(broken), "broken": broken}
    finally:
        del project


def inspect_mxd(arcpy, path):
    if not os.path.isfile(path):
        raise ProtocolError("project does not exist: %s" % path)
    project = arcpy.mapping.MapDocument(path)
    try:
        frames = arcpy.mapping.ListDataFrames(project)
        broken = arcpy.mapping.ListBrokenDataSources(project)
        return {"project": path, "data_frames_count": len(frames), "broken_count": len(broken)}
    finally:
        del project


def run_custom(arcpy, runtime_kind, step):
    tool = step.get("tool")
    params = step.get("params") or {}
    if tool == "inspect_aprx":
        if runtime_kind != "pro":
            raise ProtocolError("inspect_aprx requires pro runtime")
        return inspect_aprx(arcpy, params["project"]), []
    if tool == "inspect_mxd":
        if runtime_kind != "arcmap":
            raise ProtocolError("inspect_mxd requires arcmap runtime")
        return inspect_mxd(arcpy, params["project"]), []
    if tool == "inspect_gdb":
        workspace = params["workspace"]
        if not arcpy.Exists(workspace):
            raise ProtocolError("workspace does not exist: %s" % workspace)
        datasets = []
        for root, _dirs, names in arcpy.da.Walk(workspace):
            for name in names:
                datasets.append(os.path.join(root, name))
        return {"workspace": workspace, "dataset_count": len(datasets), "datasets": datasets}, []
    if tool == "package_project":
        output = params["output"]
        if os.path.exists(output):
            raise ProtocolError("output already exists: %s" % output)
        arcpy.management.PackageProject(params["project"], output)
        return {"validation": validate_output(arcpy, output, "package")}, [output]
    if tool == "verify_png":
        return validate_png(params["input"]), []
    raise ProtocolError("custom tool is not implemented by this worker: %s" % tool)


def cleanup_arcpy(arcpy):
    try:
        arcpy.env.workspace = None
        arcpy.env.scratchWorkspace = None
        try:
            arcpy.management.ClearWorkspaceCache()
        except Exception:
            arcpy.ClearWorkspaceCache_management()
    except Exception as error:
        stderr("workspace cleanup warning: %s" % error)
    gc.collect()


def severe_failure(arcpy, error):
    """例行 GP 失败不算 severe：回收 worker 意味着重付 10-20s ArcPy 冷启动。

    ProtocolError/ValueError 是预期校验失败；arcpy.ExecuteError 是工具运行期
    失败（数据锁、非法 SQL 等），进程经 cleanup_arcpy 清理后可继续服务。
    只有未知异常才按严重处理交给 Rust 回收。
    """
    if isinstance(error, (ProtocolError, ValueError)):
        return False
    execute_error = getattr(arcpy, "ExecuteError", None)
    if execute_error is not None and isinstance(error, execute_error):
        return False
    return True


def execute_step(arcpy, runtime_kind, request_id, step):
    step_id = step.get("id") or "unknown"
    emit({"type": "step_started", "request_id": request_id, "step_id": step_id})
    started = time.time()
    write_started = False
    outputs = []
    in_place_or_destructive = False
    artifacts = []
    try:
        if step.get("tool") in CUSTOM_TOOLS:
            write_started = step.get("tool") in ("package_project",)
            in_place_or_destructive = write_started
            result, artifacts = run_custom(arcpy, runtime_kind, step)
        else:
            toolbox, tool_name, params, outputs, has_disk_output_param = validate_official_step(
                arcpy, step, runtime_kind=runtime_kind
            )
            tb_module = getattr(arcpy, toolbox, None)
            function = getattr(tb_module, tool_name, None) if tb_module is not None else None
            if function is None:
                raise ProtocolError(
                    "tool %s.%s is not available in %s runtime" % (toolbox, tool_name, runtime_kind)
                )
            emit({"type": "progress", "request_id": request_id, "step_id": step_id, "percent": 5.0, "message": "validation complete"})
            arcpy.env.overwriteOutput = False
            in_place_or_destructive = (
                (not outputs and has_disk_output_param) or is_destructive_tool(step.get("tool"))
            )
            write_started = bool(outputs) or in_place_or_destructive
            ensure_output_parents(outputs)
            tool_result = function(**params)
            emit({"type": "progress", "request_id": request_id, "step_id": step_id, "percent": 85.0, "message": to_text(arcpy.GetMessages())})
            validations = [validate_output(arcpy, path, step.get("validation") or "dataset") for path in outputs]
            artifacts = outputs
            result = {"tool": step.get("tool"), "messages": to_text(arcpy.GetMessages()), "outputs": validations}
            del tool_result
        result["duration_ms"] = int((time.time() - started) * 1000)
        emit({"type": "step_completed", "request_id": request_id, "step_id": step_id, "result": result, "artifacts": artifacts})
        return result
    except Exception as error:
        # 仅创建新产物（非原地修改/删除）的工具若在参数检查阶段就报错且磁盘上
        # 未产生任何声明输出，则数据未受损，允许编排器自动重规划修正参数。
        effective_write_started = write_started
        if write_started and outputs and not in_place_or_destructive:
            any_created = False
            for out_path in outputs:
                try:
                    if arcpy.Exists(out_path) or os.path.exists(out_path):
                        any_created = True
                        break
                except Exception:
                    any_created = True
                    break
            if not any_created:
                effective_write_started = False
        emit({
            "type": "error", "request_id": request_id, "step_id": step_id,
            "code": type(error).__name__, "message": to_text(error),
            "write_started": effective_write_started,
            "severe": severe_failure(arcpy, error),
        })
        raise
    finally:
        cleanup_arcpy(arcpy)


def serve(runtime_kind):
    arcpy = load_arcpy()
    hello = read_request()
    if hello is None or hello.get("type") != "hello" or hello.get("protocol") != PROTOCOL_VERSION:
        raise ProtocolError("first request must be hello protocol 1")
    try:
        install = arcpy.GetInstallInfo() or {}
        arcpy_version = install.get("Version")
    except Exception:
        arcpy_version = None
    emit({
        "type": "ready", "protocol": PROTOCOL_VERSION, "runtime": runtime_kind,
        "python_version": platform.python_version(), "arcpy_version": arcpy_version,
        "pid": os.getpid(),
    })
    while True:
        request = read_request()
        if request is None:
            return 0
        if request.get("type") == "shutdown":
            emit({"type": "stopped"})
            return 0
        if request.get("type") == "inspect_paths":
            request_id = request.get("request_id")
            roots = request.get("roots") or []
            try:
                if not request_id or not isinstance(roots, list):
                    raise ProtocolError("inspect_paths requires request_id and roots")
                max_items = max(1, min(int(request.get("max_items") or 200), 1000))
                inventory = discover_paths(arcpy, roots, max_items)
                emit({"type": "inspection_completed", "request_id": request_id, "inventory": inventory})
            except Exception as error:
                emit({
                    "type": "error", "request_id": request_id, "step_id": None,
                    "code": type(error).__name__, "message": to_text(error),
                    "write_started": False, "severe": False,
                })
            finally:
                cleanup_arcpy(arcpy)
            continue
        if request.get("type") != "execute_plan":
            emit({"type": "error", "request_id": request.get("request_id"), "step_id": None, "code": "protocol", "message": "unsupported request", "write_started": False, "severe": False})
            continue
        request_id = request.get("request_id")
        results = []
        try:
            if not request.get("plan_hash"):
                raise ProtocolError("plan_hash is required")
            for step in request.get("steps") or []:
                results.append(execute_step(arcpy, runtime_kind, request_id, step))
            emit({"type": "plan_completed", "request_id": request_id, "results": results})
        except Exception:
            # execute_step already emitted a structured error; keep process alive for
            # expected validation failures. Rust recycles it after severe errors.
            stderr(traceback.format_exc())


def main(runtime_kind):
    isolate_native_stdout()
    if os.environ.get("GISDO_WORKER_TEST_WRITE_STDOUT") == "1":
        # 测试钩子：隔离后向 fd 1 写脏数据，验证协议通道不受污染。
        os.write(1, b"native noise\n")
    try:
        return serve(runtime_kind)
    except Exception as error:
        stderr(traceback.format_exc())
        try:
            emit({"type": "error", "request_id": None, "step_id": None, "code": type(error).__name__, "message": to_text(error), "write_started": False, "severe": True})
        except Exception:
            pass
        return 1
