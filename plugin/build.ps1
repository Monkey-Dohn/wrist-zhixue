param([switch]$Offline)

# 腕上智学网助手 · AstroBox 插件打包脚本
#
# 重要（踩过的坑）：
#   1. AstroBox 2.2.6（api_level 3）只接受 wasi:cli/exit@0.2.0 / 0.2.6 这一档 WASI 导入。
#      用 Rust 1.100（stable）编出来的组件会导入 wasi:cli/exit@0.2.12，加载时报：
#        component imports instance wasi:cli/exit@0.2.12,
#        but a matching implementation was not found in the linker
#      所以本插件固定用 Rust 1.94.0 构建：
#        rustup toolchain install 1.94.0-x86_64-pc-windows-gnu
#        rustup target add wasm32-wasip2 --toolchain 1.94.0-x86_64-pc-windows-gnu
#      可用环境变量 WRIST_ZHIXUE_TOOLCHAIN 改工具链名。
#   2. Windows 上没有 MSVC linker 时，宿主工具链要选 gnu（依赖里的 build script 才能链接）；
#      GNU ld 不认中文路径，所以 CARGO_TARGET_DIR 默认放到纯英文的 %TEMP%\wrist-zhixue-plugin-target。
#
# 用法：powershell -ExecutionPolicy Bypass -File plugin\build.ps1
# 产物：plugin\dist\wrist_zhixue_plugin.wasm、manifest.json、icon.png、WristZhixue-<版本>.abp

$ErrorActionPreference = 'Stop'

# 本机若残留失效的本地代理环境变量（如 127.0.0.1:7897），cargo 拉取依赖会直接失败。
foreach ($proxyName in @('HTTP_PROXY', 'HTTPS_PROXY', 'ALL_PROXY', 'http_proxy', 'https_proxy', 'all_proxy')) {
    Remove-Item "Env:$proxyName" -ErrorAction SilentlyContinue
}

$pluginRoot = [System.IO.Path]::GetFullPath((Split-Path -Parent $MyInvocation.MyCommand.Path))
$dist = [System.IO.Path]::GetFullPath((Join-Path $pluginRoot 'dist'))
$icon = Join-Path $pluginRoot 'icon.png'

if (-not (Test-Path -LiteralPath $icon -PathType Leaf)) {
    throw "Plugin icon is missing: $icon"
}

$toolchain = if ($env:WRIST_ZHIXUE_TOOLCHAIN) { $env:WRIST_ZHIXUE_TOOLCHAIN } else { '1.94.0-x86_64-pc-windows-gnu' }
$cargoExe = Join-Path $env:USERPROFILE ".rustup\toolchains\$toolchain\bin\cargo.exe"
if (-not (Test-Path -LiteralPath $cargoExe -PathType Leaf)) {
    $cargoCommand = Get-Command cargo -ErrorAction SilentlyContinue
    if ($cargoCommand) {
        $cargoExe = $cargoCommand.Source
        Write-Warning "Toolchain $toolchain not found; falling back to $cargoExe (make sure it emits wasi:cli/exit@0.2.0~0.2.6)."
    } else {
        throw "cargo for toolchain '$toolchain' is missing; run: rustup toolchain install $toolchain && rustup target add wasm32-wasip2 --toolchain $toolchain"
    }
}

$targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $env:TEMP 'wrist-zhixue-plugin-target' }
$env:CARGO_TARGET_DIR = $targetDir
$env:PATH = (Split-Path -Parent $cargoExe) + ';' + $env:PATH
$target = Join-Path $targetDir 'wasm32-wasip2\release\wrist_zhixue_plugin.wasm'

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

$wasmInfo = Get-Item -LiteralPath (Join-Path $dist 'wrist_zhixue_plugin.wasm')
Write-Output "Built wasm: $($wasmInfo.FullName) ($($wasmInfo.Length) bytes)"
Write-Output "Built .abp: $archive"