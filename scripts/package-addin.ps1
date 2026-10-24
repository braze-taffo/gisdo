param(
    [string]$Configuration = "Release",
    # ArcGIS Pro 机器上：-ProBin "C:\Program Files\ArcGIS\Pro\bin"（默认 GeoScene Pro）
    [string]$ProBin = "C:\Program Files\GeoScene\Pro\bin"
)
$ErrorActionPreference = "Stop"
$repo = Split-Path $PSScriptRoot -Parent
$project = Join-Path $repo "plugin\GisdoCopilot\GisdoCopilot.csproj"
$outDir = Join-Path $repo "plugin\GisdoCopilot\bin\$Configuration"
$targetDir = Join-Path $repo "target\gisdo-copilot"

# dotnet SDK：优先用户级安装（~\.dotnet，必有 SDK），PATH 里的 dotnet
# 可能只是无 SDK 的运行时分发（Program Files\dotnet），仅作回退。
$userDotnet = Join-Path $env:USERPROFILE ".dotnet\dotnet.exe"
$dotnet = if (Test-Path $userDotnet) { $userDotnet } else {
    $cmd = Get-Command dotnet -ErrorAction SilentlyContinue
    if ($cmd) { $cmd.Source } else { throw "dotnet SDK not found" }
}

& $dotnet build $project -c $Configuration "-p:ProBin=$ProBin"
if ($LASTEXITCODE -ne 0) { throw "build failed" }

New-Item -ItemType Directory -Force -Path $targetDir | Out-Null
$zip = Join-Path $targetDir "GisdoCopilot.zip"
$addin = Join-Path $targetDir "GisdoCopilot.esriAddinX"
if (Test-Path $zip) { Remove-Item $zip }
if (Test-Path $addin) { Remove-Item $addin }

# .esriAddinX = 根层 Config.daml + 插件程序集的 zip
$payload = @(
    (Join-Path $repo "plugin\GisdoCopilot\Config.daml"),
    (Join-Path $outDir "GisdoCopilot.dll")
)
foreach ($file in $payload) {
    if (-not (Test-Path $file)) { throw "missing payload: $file" }
}
Compress-Archive -Path $payload -DestinationPath $zip
Move-Item $zip $addin
Write-Host "打包完成：$addin"
Write-Host "安装：在 GeoScene/ArcGIS Pro 中双击该文件，或经 Add-In Manager 安装后从 GISdo 选项卡打开。"
