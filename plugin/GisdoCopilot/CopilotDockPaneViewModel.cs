using ArcGIS.Desktop.Framework.Contracts;

namespace GisdoCopilot;

/// <summary>DockPane ViewModel；视图按命名约定 CopilotDockPaneView 解析。</summary>
internal class CopilotDockPaneViewModel : DockPane
{
    public const string DockPaneId = "GisdoCopilot_CopilotPane";

    public static void ActivatePane()
    {
        ArcGIS.Desktop.Framework.FrameworkApplication.DockPaneManager
            .Find(DockPaneId)
            ?.Activate();
    }
}
