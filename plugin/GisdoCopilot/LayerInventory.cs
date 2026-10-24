using System.Text.Json;
using ArcGIS.Desktop.Framework.Threading.Tasks;
using ArcGIS.Desktop.Mapping;

namespace GisdoCopilot;

/// <summary>
/// 把当前活动地图的图层/选择集清单注入 gisdo-service（set_pro_context），
/// 之后的规划任务把它并入 pro_inventory——规划器直接看到现场数据源，
/// 不再需要用户手写路径。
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
                .Select(layer => new
                {
                    name = layer.Name,
                    uri = layer.URI,
                    type = layer.GetType().Name,
                    visible = layer.IsVisible,
                    selection = layer is BasicFeatureLayer feature ? feature.SelectionCount : 0,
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
}
