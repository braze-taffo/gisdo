using ArcGIS.Desktop.Framework.Contracts;

namespace GisdoCopilot;

internal class ShowCopilotButton : Button
{
    protected override void OnClick()
    {
        CopilotDockPaneViewModel.ActivatePane();
    }
}
