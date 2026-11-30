using System.IO;
using System.Text.Json;
using ArcGIS.Desktop.Framework.Threading.Tasks;
using ArcGIS.Desktop.Mapping;

namespace GisdoCopilot;

/// <summary>
/// 把当前活动地图的图层/选择集清单注入 gisdo-service（set_pro_context），
/// 之后的规划任务把它并入 pro_inventory——规划器直接看到现场真实数据源路径
/// （如 E:\proj\city.gdb\buildings 或 E:\data\roads.shp），不再需要用户手写路径。
/// </summary>
internal static class LayerInventory
{
    public static async Task<(int layerCount, string? error)> PushAsync()
    {
        var mapView = MapView.Active;
        if (mapView?.Map is null)
            return (0, "无活动地图。");

        var inventory = await QueuedTask.Run(() =>
        {
            var map = mapView.Map;
            var layers = map.GetLayersAsFlattenedList()
                .OfType<Layer>()
                .Select(layer =>
                {
                    var dataSource = TryExtractDataSource(layer);
                    var spatialRef = TryExtractSpatialReference(layer);
                    var defQuery = layer is FeatureLayer fl ? fl.DefinitionQuery : null;
                    return new
                    {
                        name = layer.Name,
                        data_source = dataSource,
                        uri = layer.URI,
                        type = layer.GetType().Name,
                        visible = layer.IsVisible,
                        selection = layer is BasicFeatureLayer feature ? feature.SelectionCount : 0,
                        definition_query = string.IsNullOrWhiteSpace(defQuery) ? null : defQuery,
                        spatial_reference = spatialRef,
                    };
                })
                .ToArray();
            return JsonSerializer.SerializeToElement(new
            {
                source = "pro_addin",
                map = map.Name,
                layers,
            });
        });

        await ServiceHost.InvokeAsync("set_pro_context", new { inventory });
        return (inventory.GetProperty("layers").GetArrayLength(), null);
    }

    /// <summary>
    /// 从 CIMDataConnection（WorkspaceConnectionString + Dataset）或 FeatureClass Datastore
    /// 解析出 ArcPy 可直接使用的本地磁盘 / FileGDB 路径，避免只给规划器 CIMPATH URI。
    /// </summary>
    private static string? TryExtractDataSource(Layer layer)
    {
        try
        {
            var conn = layer.GetDataConnection();
            if (conn is not null)
            {
                var connType = conn.GetType();
                var wsConn = connType.GetProperty("WorkspaceConnectionString")?.GetValue(conn) as string;
                var dataset = connType.GetProperty("Dataset")?.GetValue(conn) as string;
                var workspace = ParseWorkspacePath(wsConn);
                if (!string.IsNullOrWhiteSpace(workspace) && !string.IsNullOrWhiteSpace(dataset))
                {
                    // FileGDB / MobileGDB / 文件夹工作空间拼接：folder + name.shp 或 xxx.gdb + fcName
                    var combined = Path.Combine(workspace, dataset);
                    if (File.Exists(combined) || workspace.EndsWith(".gdb", StringComparison.OrdinalIgnoreCase)
                        || workspace.EndsWith(".mdb", StringComparison.OrdinalIgnoreCase)
                        || workspace.EndsWith(".sde", StringComparison.OrdinalIgnoreCase))
                    {
                        return combined;
                    }
                    var withShp = combined + ".shp";
                    if (File.Exists(withShp))
                        return withShp;
                    return combined;
                }
                if (!string.IsNullOrWhiteSpace(workspace))
                    return workspace;
            }
        }
        catch
        {
            // 个别服务图层/在线底图无本地数据连接，安全跳过。
        }
        return null;
    }

    private static string? ParseWorkspacePath(string? connectionString)
    {
        if (string.IsNullOrWhiteSpace(connectionString))
            return null;
        foreach (var part in connectionString.Split(';'))
        {
            var idx = part.IndexOf('=');
            if (idx <= 0) continue;
            var key = part[..idx].Trim();
            var value = part[(idx + 1)..].Trim();
            if (key.Equals("DATABASE", StringComparison.OrdinalIgnoreCase)
                || key.Equals("PATH", StringComparison.OrdinalIgnoreCase))
            {
                return value;
            }
        }
        return null;
    }

    private static object? TryExtractSpatialReference(Layer layer)
    {
        try
        {
            var sr = layer.GetSpatialReference();
            if (sr is null) return null;
            var srType = sr.GetType();
            var name = srType.GetProperty("Name")?.GetValue(sr) as string;
            var wkid = srType.GetProperty("Wkid")?.GetValue(sr);
            return new { name, factory_code = wkid };
        }
        catch
        {
            return null;
        }
    }
}
