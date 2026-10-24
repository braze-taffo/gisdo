using ArcGIS.Desktop.Framework;
using ArcGIS.Desktop.Framework.Contracts;

namespace GisdoCopilot;

/// <summary>插件入口。autoLoad，Pro 退出时停掉自己拉起的 gisdo-service。</summary>
internal class Module1 : Module
{
    private static Module1? _this;

    public static Module1 Current =>
        _this ??= (Module1)FrameworkApplication.FindModule("GisdoCopilot_Module");

    protected override bool Initialize()
    {
        return base.Initialize();
    }

    protected override void Uninitialize()
    {
        ServiceHost.Shutdown();
        base.Uninitialize();
    }
}
