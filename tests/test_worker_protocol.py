from __future__ import print_function

import json
import os
import re
import subprocess
import sys

import pytest


ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def send(process, value):
    process.stdin.write((json.dumps(value) + "\n").encode("utf-8"))
    process.stdin.flush()
    return json.loads(process.stdout.readline().decode("utf-8"))


def test_fake_worker_handshake_and_shutdown():
    environment = dict(os.environ)
    environment["GISDO_WORKER_FAKE_ARCPY"] = "1"
    process = subprocess.Popen(
        [sys.executable, "-u", os.path.join(ROOT, "workers", "pro", "worker_server.py")],
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=environment,
    )
    ready = send(process, {"type": "hello", "protocol": 1})
    assert ready["type"] == "ready"
    assert ready["runtime"] == "pro"
    stopped = send(process, {"type": "shutdown"})
    assert stopped["type"] == "stopped"
    assert process.wait(timeout=5) == 0


def test_worker_discovers_datasets_inside_a_folder(tmp_path):
    source = tmp_path / "广州建筑.shp"
    source.write_bytes(b"fixture")
    environment = dict(os.environ)
    environment["GISDO_WORKER_FAKE_ARCPY"] = "1"
    process = subprocess.Popen(
        [sys.executable, "-u", os.path.join(ROOT, "workers", "pro", "worker_server.py")],
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=environment,
    )
    send(process, {"type": "hello", "protocol": 1})
    inspected = send(process, {
        "type": "inspect_paths", "request_id": "inspect-1",
        "roots": [str(tmp_path)], "max_items": 20,
    })
    assert inspected["type"] == "inspection_completed"
    assert inspected["inventory"]["dataset_count"] == 1
    assert inspected["inventory"]["datasets"][0]["path"].endswith("广州建筑.shp")
    send(process, {"type": "shutdown"})
    assert process.wait(timeout=5) == 0


def test_arcmap_sources_are_python27_syntax_safe():
    # Compile with the current interpreter as a basic floor; the source also
    # deliberately avoids annotations, f-strings, async and pathlib.
    for relative in ("workers/common/worker_core.py", "workers/arcmap/worker_server.py"):
        source = open(os.path.join(ROOT, relative), "rb").read()
        assert re.search(rb"(?<![A-Za-z0-9_.])f[\"']", source) is None
        assert b"async def" not in source
        compile(source, relative, "exec")


def find_python27():
    import glob
    for pattern in (r"C:\Python27\ArcGIS*\python.exe", r"C:\Python27\python.exe"):
        for candidate in sorted(glob.glob(pattern), reverse=True):
            if os.path.isfile(candidate):
                return candidate
    return None


PY2_SNIPPET = r"""
# -*- coding: utf-8 -*-
import json
import os
import sys

sys.path.insert(0, os.path.join({root!r}, "workers", "common"))
os.environ["GISDO_WORKER_FAKE_ARCPY"] = "1"
import worker_core

schema = [
    {{"name": "in_features", "datatype": "GPFeatureLayer", "direction": "Input", "required": True}},
    {{"name": "out_feature_class", "datatype": "DEFeatureClass", "direction": "Output", "required": True}},
    {{"name": "buffer_distance_or_field", "datatype": "Linear Unit", "direction": "Input", "required": True}},
]
worker_core.parameter_schema = lambda arcpy, toolbox, tool: schema
worker_core.validate_input_compatibility = lambda arcpy, path, datatype: None
step = {{
    "id": "buffer", "runtime": "arcmap", "tool": "analysis.Buffer",
    "params": {{"in_features": r"{source}", "out_feature_class": r"{output}", "buffer_distance_or_field": "100 Meters"}},
}}
arcpy = worker_core.load_arcpy()
toolbox, tool_name, params, outputs, has_output = worker_core.validate_official_step(arcpy, step)
assert toolbox == "analysis" and tool_name == "Buffer", (toolbox, tool_name)
assert outputs == [r"{output}"], outputs
assert has_output is True
print("PY2_OK")
"""


@pytest.mark.skipif(find_python27() is None, reason="本机没有 Python 2.7 (ArcGIS Desktop) 解释器")
def test_official_step_validation_runs_on_real_python27(tmp_path):
    # 列表推导式在 Py2 没有独立作用域：此前推导式变量遮蔽外层循环变量，
    # 使任何带数据集参数的官方工具步骤在 ArcMap Worker 上抛 TypeError。
    interpreter = find_python27()
    source = tmp_path / "roads.shp"
    source.write_bytes(b"x" * 1024)
    code = PY2_SNIPPET.format(
        root=ROOT,
        source=str(tmp_path / "roads.shp"),
        output=str(tmp_path / "buffer.shp"),
    )
    completed = subprocess.run(
        [interpreter, "-c", code],
        stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=60,
    )
    assert completed.returncode == 0, completed.stderr.decode("utf-8", "replace")
    assert b"PY2_OK" in completed.stdout


def test_worker_rejects_low_disk_before_write(tmp_path, monkeypatch):
    common = os.path.join(ROOT, "workers", "common")
    sys.path.insert(0, common)
    try:
        import worker_core
        source = tmp_path / "source.shp"
        source.write_bytes(b"x" * 1024)
        monkeypatch.setattr(worker_core, "free_bytes", lambda _path: 0)
        with pytest.raises(worker_core.ProtocolError, match="insufficient free space"):
            worker_core.validate_free_space([str(source)], [str(tmp_path / "output.shp")])
    finally:
        sys.path.remove(common)


def test_worker_rejects_folder_for_feature_parameter(tmp_path):
    common = os.path.join(ROOT, "workers", "common")
    sys.path.insert(0, common)
    try:
        import worker_core
        with pytest.raises(worker_core.ProtocolError, match="requires a dataset"):
            worker_core.validate_input_compatibility(
                worker_core.FakeArcpy(), str(tmp_path), "GPFeatureLayer"
            )
    finally:
        sys.path.remove(common)


def test_datatype_matching_is_bilingual_and_exact():
    # ArcGIS datatype 随界面语言本地化；值表/Value Table 是值容器，
    # 不能被子串规则（如“表”）误判成数据集。
    common = os.path.join(ROOT, "workers", "common")
    sys.path.insert(0, common)
    try:
        import worker_core
        path_like = [
            u"要素图层", "Feature Layer", "Feature Class", "Table View",
            "Raster Dataset", "Workspace", "DEFeatureClass", "GPFeatureLayer",
            "Feature Layer|Field", [u"表视图", u"栅格图层"],
        ]
        for datatype in path_like:
            assert worker_core.looks_like_dataset_type(datatype), datatype
        value_like = [
            u"值表", "Value Table", "SQL Expression", "Linear unit",
            "Coordinate System", "Field", "Boolean", u"字段", u"字符串",
        ]
        for datatype in value_like:
            assert not worker_core.looks_like_dataset_type(datatype), datatype
        # 表类检测不应把值表当成真实数据表。
        assert not worker_core._requires_table(u"值表")
        assert not worker_core._requires_table("Value Table")
        assert worker_core._requires_table("Table View")
        assert worker_core._requires_table(u"表")
    finally:
        sys.path.remove(common)


def test_destructive_tools_are_detected_for_uncertain_semantics():
    # 删除类工具没有输出参数，但取消/失败时必须按“写已开始”分类；
    # 与 Rust 端 safety 注册表同一套名单。
    common = os.path.join(ROOT, "workers", "common")
    sys.path.insert(0, common)
    try:
        import worker_core
        for tool in (
            "management.Delete", "management.DeleteFeatures", "management.DeleteRows",
            "TruncateTable", "management.TruncateTable",
        ):
            assert worker_core.is_destructive_tool(tool), tool
        for tool in ("analysis.Buffer", "management.Project", "conversion.FeaturesToJSON", ""):
            assert not worker_core.is_destructive_tool(tool), tool
    finally:
        sys.path.remove(common)



def test_protocol_survives_native_stdout_pollution():
    # 审查 H8：native 层直写 fd 1 的内容必须只进 stderr，协议通道不受污染。
    environment = dict(os.environ)
    environment["GISDO_WORKER_FAKE_ARCPY"] = "1"
    environment["GISDO_WORKER_TEST_WRITE_STDOUT"] = "1"
    process = subprocess.Popen(
        [sys.executable, "-u", os.path.join(ROOT, "workers", "pro", "worker_server.py")],
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=environment,
    )
    try:
        ready = send(process, {"type": "hello", "protocol": 1})
        assert ready["type"] == "ready", ready
        inspected = send(process, {
            "type": "inspect_paths", "request_id": "x",
            "roots": [], "max_items": 5,
        })
        assert inspected["type"] == "inspection_completed"
        send(process, {"type": "shutdown"})
        assert process.wait(timeout=5) == 0
        assert b"native noise" in process.stderr.read(), "脏数据应被重定向到 stderr"
    finally:
        if process.poll() is None:
            process.kill()


def test_severe_classification_spares_routine_gp_failures():
    # 审查 M2：arcpy.ExecuteError 与预期校验失败不回收 worker；
    # 未知异常仍按 severe 处理。
    common = os.path.join(ROOT, "workers", "common")
    sys.path.insert(0, common)
    try:
        import worker_core

        class WithExecuteError(object):
            class ExecuteError(Exception):
                pass

        arcpy_like = WithExecuteError()
        assert not worker_core.severe_failure(arcpy_like, arcpy_like.ExecuteError("locked"))
        assert not worker_core.severe_failure(arcpy_like, worker_core.ProtocolError("bad"))
        assert not worker_core.severe_failure(arcpy_like, ValueError("bad value"))
        assert worker_core.severe_failure(arcpy_like, KeyError("unknown"))
        # FakeArcpy 没有 ExecuteError 属性：未知异常仍 severe。
        assert worker_core.severe_failure(
            worker_core.FakeArcpy(), RuntimeError("unexpected")
        )
        # 输出未创建现在是 ProtocolError（可恢复）。
        try:
            worker_core.validate_output(worker_core.FakeArcpy(), "no-such-path", "dataset")
            raised = None
        except worker_core.ProtocolError:
            raised = "protocol"
        except RuntimeError:
            raised = "runtime"
        assert raised == "protocol", raised
    finally:
        sys.path.remove(common)


def test_memory_layer_output_and_hybrid_extent_input_pass_validation(tmp_path, monkeypatch):
    common = os.path.join(ROOT, "workers", "common")
    sys.path.insert(0, common)
    try:
        import worker_core

        source = tmp_path / "roads.shp"
        source.write_bytes(b"x" * 1024)
        monkeypatch.setattr(worker_core, "validate_input_compatibility", lambda arcpy, path, dt: None)

        # 1. MakeFeatureLayer 的 out_layer 是纯内存图层，不应要求绝对路径。
        make_schema = [
            {"name": "in_features", "datatype": u"要素图层", "direction": "Input", "required": True, "derived": False},
            {"name": "out_layer", "datatype": u"要素图层", "direction": "Output", "required": True, "derived": False},
        ]
        monkeypatch.setattr(worker_core, "parameter_schema", lambda arcpy, tb, tool: make_schema)
        _, _, _, outputs, _ = worker_core.validate_official_step(
            worker_core.FakeArcpy(),
            {
                "id": "make_lyr",
                "tool": "management.MakeFeatureLayer",
                "params": {"in_features": str(source), "out_layer": "roads_lyr"},
            },
        )
        assert outputs == []

        # 2. management.Clip 的 rectangle 同时接受包络矩形与要素类：传坐标范围字符串不应报缺失文件。
        clip_schema = [
            {"name": "in_raster", "datatype": u"栅格数据集", "direction": "Input", "required": True, "derived": False},
            {"name": "rectangle", "datatype": [u"包络矩形", u"要素类"], "direction": "Input", "required": True, "derived": False},
            {"name": "out_raster", "datatype": u"栅格数据集", "direction": "Output", "required": True, "derived": False},
        ]
        monkeypatch.setattr(worker_core, "parameter_schema", lambda arcpy, tb, tool: clip_schema)
        out_tif = tmp_path / "clip.tif"
        _, _, _, outputs, _ = worker_core.validate_official_step(
            worker_core.FakeArcpy(),
            {
                "id": "clip_raster",
                "tool": "management.Clip",
                "params": {
                    "in_raster": str(source),
                    "rectangle": "113.0 23.0 114.0 24.0",
                    "out_raster": str(out_tif),
                },
            },
        )
        assert outputs == [str(out_tif)]
    finally:
        sys.path.remove(common)


def test_polymorphic_union_input_validation_and_arcmap_compat(tmp_path, monkeypatch):
    common = os.path.join(ROOT, "workers", "common")
    sys.path.insert(0, common)
    try:
        import worker_core

        shp = tmp_path / "parcels.shp"
        shp.write_bytes(b"x" * 64)
        tif = tmp_path / "dem.tif"
        tif.write_bytes(b"y" * 64)

        class PolyArcpy(worker_core.FakeArcpy):
            @staticmethod
            def Describe(path):
                class Desc(object):
                    pass
                d = Desc()
                if str(path).lower().endswith(".shp"):
                    d.dataType = "ShapeFile"
                    d.datasetType = "FeatureClass"
                    d.shapeType = "Polygon"
                else:
                    d.dataType = "RasterDataset"
                    d.datasetType = "RasterDataset"
                    d.shapeType = None
                return d

        arcpy_like = PolyArcpy()
        # 联合类型（表视图 | 栅格目录 | 栅格数据集）：Shapefile 必须通过校验。
        worker_core.validate_input_compatibility(arcpy_like, str(shp), [u"表视图", u"栅格目录", u"栅格数据集"])
        # 联合类型（要素类 | 栅格数据集）：Shapefile 与 Raster 均应通过。
        worker_core.validate_input_compatibility(arcpy_like, str(shp), [u"要素类", u"栅格数据集"])
        worker_core.validate_input_compatibility(arcpy_like, str(tif), [u"要素类", u"栅格数据集"])
        # 纯栅格参数：Shapefile 必须被拒绝。
        try:
            worker_core.validate_input_compatibility(arcpy_like, str(shp), [u"栅格数据集"])
            assert False, "expected ProtocolError for shapefile passed to raster-only parameter"
        except worker_core.ProtocolError:
            pass

        # ArcMap 10.x 兼容：参数名大小写归一化 + PYTHON3 自动降级为 PYTHON_9.3。
        calc_schema = [
            {"name": "In_Table", "datatype": [u"表视图", u"栅格数据集"], "direction": "Input", "required": True, "derived": False},
            {"name": "field", "datatype": u"字段", "direction": "Input", "required": True, "derived": False},
            {"name": "expression", "datatype": u"字符串", "direction": "Input", "required": True, "derived": False},
            {"name": "expression_type", "datatype": u"字符串", "direction": "Input", "required": False, "derived": False},
        ]
        monkeypatch.setattr(worker_core, "parameter_schema", lambda arcpy, tb, tool: calc_schema)
        _, _, params, _, _ = worker_core.validate_official_step(
            arcpy_like,
            {
                "id": "calc",
                "tool": "management.CalculateField",
                "params": {
                    "in_table": str(shp),
                    "field": "AREA_M2",
                    "expression": "!shape.area@squaremeters!",
                    "expression_type": "PYTHON3",
                },
            },
            runtime_kind="arcmap",
        )
        assert params["In_Table"] == str(shp)
        assert params["expression_type"] == "PYTHON_9.3"
    finally:
        sys.path.remove(common)
