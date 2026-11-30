using System.Windows;
using System.Windows.Controls;

namespace GisdoCopilot;

/// <summary>侧边栏视图：确保服务在跑后加载 Web 副驾驶（token 走页面 URL）。</summary>
public partial class CopilotDockPaneView : UserControl
{
    private bool _navigated;

    public CopilotDockPaneView()
    {
        InitializeComponent();
        Loaded += async (_, _) => await NavigateOnceAsync();
    }

    private async Task NavigateOnceAsync()
    {
        if (_navigated) return;
        _navigated = true;
        StatusText.Text = "正在启动 gisdo-service…";

        var error = await Task.Run(ServiceHost.EnsureStarted);
        if (error is not null)
        {
            ShowError(error);
            return;
        }

        await Browser.InitializeAsync();
        Browser.Source = new Uri($"{ServiceHost.BaseUrl}/?token={ServiceHost.Token}&embed=pro");
        StatusText.Text = ServiceHost.BaseUrl;
        _ = SyncLayersQuietlyAsync();
    }

    private async void OnSyncLayers(object sender, RoutedEventArgs e)
    {
        var (count, error) = await LayerInventory.PushAsync();
        StatusText.Text = error ?? $"已同步 {count} 个图层到规划上下文";
    }

    private async Task SyncLayersQuietlyAsync()
    {
        try
        {
            var (count, error) = await LayerInventory.PushAsync();
            if (error is null && count > 0)
                StatusText.Text = $"已同步 {count} 个图层到规划上下文";
        }
        catch
        {
            // 自动同步失败不打扰用户；手动按钮会显示原因。
        }
    }

    private void OnReload(object sender, RoutedEventArgs e)
    {
        if (ServiceHost.Port != 0)
            Browser.Source = new Uri($"{ServiceHost.BaseUrl}/?token={ServiceHost.Token}&embed=pro");
        else
            _ = NavigateOnceAsync();
    }

    private void ShowError(string message)
    {
        ErrorText.Text = message;
        ErrorPanel.Visibility = Visibility.Visible;
        StatusText.Text = "服务未就绪";
    }
}
