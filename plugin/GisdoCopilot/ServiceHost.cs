using System.Diagnostics;
using System.IO;
using System.Net.Http;
using System.Net.Http.Json;
using System.Text.Json;

namespace GisdoCopilot;

/// <summary>
/// gisdo-service 进程宿主：首次打开侧边栏时拉起带 token 的独立实例，
/// 探测顺序 环境变量 &gt; LOCALAPPDATA 安装位 &gt; 本仓库开发构建。
/// 端口 8688 起逐个尝试；被外来实例占用（health 通但 token 不认）就换下一个。
/// </summary>
internal static class ServiceHost
{
    private static readonly HttpClient Http = new() { Timeout = TimeSpan.FromSeconds(5) };
    private static readonly object Gate = new();
    private static Process? _process;

    public static string Token { get; } = Guid.NewGuid().ToString("N");
    public static int Port { get; private set; }
    public static string BaseUrl => $"http://127.0.0.1:{Port}";

    private static string? ProbeServiceExe()
    {
        var candidates = new List<string>();
        var fromEnv = Environment.GetEnvironmentVariable("GISDO_SERVICE_EXE");
        if (!string.IsNullOrWhiteSpace(fromEnv)) candidates.Add(fromEnv);
        var local = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
        candidates.Add(Path.Combine(local, "GISdo", "service", "gisdo-service.exe"));
        // 开发机便利：仓库的 release/debug 构建。
        candidates.Add(Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.UserProfile),
            "Documents", "gisdo", "target", "release", "gisdo-service.exe"));
        candidates.Add(Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.UserProfile),
            "Documents", "gisdo", "target", "debug", "gisdo-service.exe"));
        return candidates.FirstOrDefault(File.Exists);
    }

    private static string? ProbeWebDir()
    {
        var candidates = new List<string>();
        var fromEnv = Environment.GetEnvironmentVariable("GISDO_WEB_DIR");
        if (!string.IsNullOrWhiteSpace(fromEnv)) candidates.Add(fromEnv);
        var local = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
        candidates.Add(Path.Combine(local, "GISdo", "service", "dist-web"));
        candidates.Add(Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.UserProfile),
            "Documents", "gisdo", "dist-web"));
        return candidates.FirstOrDefault(d => Directory.Exists(d) && File.Exists(Path.Combine(d, "index.html")));
    }

    /// <summary>确保服务在跑且认我们的 token。成功返回 null，失败返回人话原因。</summary>
    public static string? EnsureStarted()
    {
        lock (Gate)
        {
            if (Port != 0 && IsOurs(Port)) return null;

            var exe = ProbeServiceExe();
            if (exe is null)
                return "未找到 gisdo-service.exe（可用环境变量 GISDO_SERVICE_EXE 指定）。";

            foreach (var port in Enumerable.Range(8688, 6))
            {
                if (HealthUp(port))
                {
                    // 已有实例：只有认我们 token 的（本 Pro 会话早前拉起的）才复用。
                    if (IsOurs(port))
                    {
                        Port = port;
                        return null;
                    }
                    continue; // 外来实例占着，换端口。
                }

                var args = $"--port {port} --token {Token}";
                var webDir = ProbeWebDir();
                if (webDir is not null) args += $" --static \"{webDir}\"";

                var process = Process.Start(new ProcessStartInfo(exe, args)
                {
                    UseShellExecute = false,
                    CreateNoWindow = true,
                });
                if (process is null) continue;

                // 等健康检查就绪（首次含 Worker 预热，但 health 不依赖它）。
                for (var i = 0; i < 40 && !HealthUp(port); i++)
                    Thread.Sleep(500);
                if (!HealthUp(port)) continue;

                _process = process;
                Port = port;
                return null;
            }
            return "gisdo-service 启动失败：8688-8693 端口均不可用。";
        }
    }

    private static bool HealthUp(int port)
    {
        try
        {
            using var response = Http.GetAsync($"http://127.0.0.1:{port}/api/health").Result;
            return response.IsSuccessStatusCode;
        }
        catch (AggregateException)
        {
            return false;
        }
    }

    /// <summary>带我们的 token 调用 get_settings：200 才算"是我们的服务"。</summary>
    private static bool IsOurs(int port)
    {
        try
        {
            using var request = new HttpRequestMessage(HttpMethod.Post,
                $"http://127.0.0.1:{port}/api/invoke")
            {
                Content = JsonContent.Create(new { cmd = "get_settings", args = new { } }),
            };
            request.Headers.Authorization = new System.Net.Http.Headers.AuthenticationHeaderValue(
                "Bearer", Token);
            using var response = Http.SendAsync(request).Result;
            return response.IsSuccessStatusCode;
        }
        catch (AggregateException)
        {
            return false;
        }
    }

    /// <summary>调用服务命令；返回反序列化后的 JSON。异常向上抛由调用方展示。</summary>
    public static async Task<JsonElement?> InvokeAsync(string cmd, object? args = null)
    {
        using var request = new HttpRequestMessage(HttpMethod.Post, $"{BaseUrl}/api/invoke")
        {
            Content = JsonContent.Create(new { cmd, args = args ?? new { } }),
        };
        request.Headers.Authorization = new System.Net.Http.Headers.AuthenticationHeaderValue(
            "Bearer", Token);
        using var response = await Http.SendAsync(request);
        response.EnsureSuccessStatusCode();
        var payload = await response.Content.ReadFromJsonAsync<JsonElement>();
        return payload.GetProperty("data");
    }

    /// <summary>Pro 退出时结束自己拉起的服务进程（尽力而为）。</summary>
    public static void Shutdown()
    {
        try
        {
            _process?.Kill(entireProcessTree: true);
        }
        catch
        {
            // 服务可能已退出；残留孤儿进程由用户/安装器清理。
        }
        _process = null;
    }
}
