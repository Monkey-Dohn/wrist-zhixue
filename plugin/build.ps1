param([switch]$Offline)

# 腕上智学网助手 · AstroBox 插件打包脚本
# 需要：Rust 稳定版工具链 + wasm32-wasip2 target
#   rustup target add wasm32-wasip2
# 用法：powershell -ExecutionPolicy Bypass -File plugin\build.ps1

$ErrorActionPreference = 'Stop'

$pluginRoot = [System.IO.Path]::GetFullPath((Split-Path -Parent $MyInvocation.MyCommand.Path))
$dist = [System.IO.Path]::GetFullPath((Join-Path $pluginRoot 'dist'))
$target = Join-Path $pluginRoot 'target\wasm32-wasip2\release\wrist_zhixue_plugin.wasm'
$icon = Join-Path $pluginRoot 'icon.png'

if (-not (Test-Path -LiteralPath $icon -PathType Leaf)) {
    throw "Plugin icon is missing: $icon"
}

$cargoCommand = Get-Command cargo -ErrorAction SilentlyContinue
if ($cargoCommand) {
    $cargoExe = $cargoCommand.Source
} else {
    $cargoExe = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe'
}
if (-not (Test-Path -LiteralPath $cargoExe -PathType Leaf)) {
    throw "cargo is missing; install the Rust stable toolchain first (rustup target add wasm32-wasip2)"
}

$cargoArguments = @('build', '--manifest-path', (Join-Path $pluginRoot 'Cargo.toml'), '--target', 'wasm32-wasip2', '--release')
if ($Offline) { $cargoArguments += '--offline' }
& $cargoExe @cargoArguments
if ($LASTEXITCODE -ne 0) {
    throw "cargo build failed with exit code $LASTEXITCODE"
}

if (Test-Path -LiteralPath $dist) {
    Remove-Item -LiteralPath $dist -Recurse -Force
}
New-Item -ItemType Directory -Path $dist | Out-Null
Copy-Item -Force $target (Join-Path $dist 'wrist_zhixue_plugin.wasm')
Copy-Item -Force (Join-Path $pluginRoot 'manifest.json') (Join-Path $dist 'manifest.json')
Copy-Item -Force $icon (Join-Path $dist 'icon.png')

$manifest = Get-Content -LiteralPath (Join-Path $pluginRoot 'manifest.json') -Encoding UTF8 -Raw | ConvertFrom-Json
$archiveName = "WristZhixue-$($manifest.version)"
$archive = Join-Path $dist "$archiveName.abp"
$archiveZip = Join-Path $dist "$archiveName.zip"
$packageFiles = @(
    (Join-Path $dist 'manifest.json'),
    (Join-Path $dist 'icon.png'),
    (Join-Path $dist 'wrist_zhixue_plugin.wasm')
)
Compress-Archive -Path $packageFiles -DestinationPath $archiveZip -Force
Move-Item -Force $archiveZip $archive
Write-Output "Built .abp: $archive"