# -*- coding: utf-8 -*-
"""从本机 ArcGIS 导出官方工具清单，替换 fixtures/arcgis_tool_inventory.json。

生成的清单是 GISdo 规划与门禁的数据源：LLM 只能看到清单里的工具与参数，
Rust 端按清单推导读写属性。不同版本/语言的 ArcGIS 工具集不同，建议在
目标机器的 ArcGIS Python 环境里重新导出。

用法（ArcGIS Pro Python 3）：
    python scripts\\export_tool_inventory.py --output fixtures\\arcgis_tool_inventory.json

用法（ArcMap Python 2.7，导出 10.x 名册）：
    C:\\Python27\\ArcGIS10.8\\python.exe scripts\\export_tool_inventory.py --runtime arcmap

脚本只读 arcpy 元数据，不执行任何地理处理工具。
"""

from __future__ import print_function

import argparse
import io
import json
import os
import sys

# 与 workers/common/worker_core.py 的 ALLOWED_TOOLBOXES 保持一致。
DEFAULT_TOOLBOXES = ("management", "analysis", "conversion", "cartography")


def to_display_name(value):
    """Py2/3 通用地把 datatype 等属性转成显示名字符串，不丢失中文。"""
    if value is None:
        return ""
    if isinstance(value, type(u"")):
        return value
    try:
        return value.decode("utf-8", "replace") if isinstance(value, bytes) else type(u"")(value)
    except Exception:
        return str(value)


def export_toolbox(arcpy, toolbox):
    tools = []
    tool_names = arcpy.ListTools("*_{0}".format(toolbox)) or []
    for tool_name in sorted(tool_names):
        # ListTools 返回 "Buffer_analysis"；GetParameterInfo 需要 "Buffer_analysis"。
        try:
            parameters = arcpy.GetParameterInfo(tool_name) or []
        except Exception as error:
            print("skip %s: %s" % (tool_name, error), file=sys.stderr)
            continue
        short_name = tool_name.rsplit("_", 1)[0]
        params = []
        for parameter in parameters:
            parameter_type = str(getattr(parameter, "parameterType", "") or "")
            datatype = getattr(parameter, "datatype", None)
            # Pro 的 datatype 可能是列表或 GPValue 对象；统一转成显示名。
            # 注意 Py2 下 str(unicode) 会抛 UnicodeEncodeError（中文版 ArcGIS
            # 恰是目标环境），非字符串一律经 unicode 中转。
            if isinstance(datatype, (list, tuple)):
                datatype = [to_display_name(item) for item in datatype]
            else:
                datatype = to_display_name(datatype)
            params.append({
                "name": to_display_name(getattr(parameter, "name", "") or ""),
                "direction": to_display_name(getattr(parameter, "direction", "") or ""),
                "required": parameter_type == "Required",
                "datatype": datatype,
                # 派生输出（图层/视图等内存对象）不是磁盘路径：
                # 规划侧跳过路径校验，允许作为下游步骤的链式输入。
                "derived": parameter_type == "Derived",
            })
        tools.append({"name": short_name, "params": params})
    return tools


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--output", default="fixtures/arcgis_tool_inventory.json")
    parser.add_argument(
        "--runtime", choices=("pro", "arcmap"), default="pro",
        help="arcmap 模式下若 ListTools 不可用则跳过 cartography",
    )
    parser.add_argument(
        "--toolboxes", default=",".join(DEFAULT_TOOLBOXES),
        help="逗号分隔的工具箱名单",
    )
    args = parser.parse_args()

    try:
        import arcpy
    except ImportError:
        print("必须在 ArcGIS 的 Python 环境中运行（import arcpy 失败）", file=sys.stderr)
        return 1

    toolboxes = {}
    for toolbox in [name.strip() for name in args.toolboxes.split(",") if name.strip()]:
        tools = export_toolbox(arcpy, toolbox)
        if tools:
            toolboxes[toolbox] = tools
        else:
            print("toolbox %s 为空或不可用（许可/版本差异）" % toolbox, file=sys.stderr)

    payload = {
        "ok": True,
        "source": {
            "install": arcpy.GetInstallInfo().get("Version", ""),
            "product": str(arcpy.ProductInfo()),
            "runtime": args.runtime,
        },
        "toolboxes": toolboxes,
    }
    output = os.path.abspath(args.output)
    parent = os.path.dirname(output)
    if parent and not os.path.isdir(parent):
        os.makedirs(parent)
    with io.open(output, "w", encoding="utf-8") as handle:
        text = json.dumps(payload, ensure_ascii=False, indent=2, sort_keys=True)
        handle.write(text if isinstance(text, type(u"")) else text.decode("utf-8"))
    total = sum(len(tools) for tools in toolboxes.values())
    print("已导出 %d 个工具（%s）" % (total, ", ".join(sorted(toolboxes))))
    print("替换 fixtures/arcgis_tool_inventory.json 并重新打包后生效。")
    return 0


if __name__ == "__main__":
    sys.exit(main())
