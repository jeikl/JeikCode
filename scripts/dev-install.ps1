# JeikCode Self — 源码开发模式系统命令安装(Windows / PowerShell)
#
# 作用: 把本仓库的 cargo 构建结果注册为系统 `jeikcode` 命令,
#       免去每次敲全量 target\release\jeikcode.exe 路径。
#       同时写入 dev 模式环境,避免官方更新把本地构建覆盖掉。
#
# 用法(在仓库根目录的 PowerShell 里):
#   powershell -ExecutionPolicy Bypass -File scripts\dev-install.ps1
#   powershell -ExecutionPolicy Bypass -File scripts\dev-install.ps1 -SkipBuild
#   powershell -ExecutionPolicy Bypass -File scripts\dev-install.ps1 -Uninstall

param(
    [switch]$SkipBuild,
    [switch]$Uninstall
)
$ErrorActionPreference = "Stop"

# --- resolve repo root (脚本在 <repo>/scripts 下) ---
$RepoRoot = Split-Path -Parent $PSScriptRoot
$Exe = Join-Path $RepoRoot "target\release\jeikcode.exe"

# --- install dir ---
$Prefix = if ($env:JEIKCODE_PREFIX) { $env:JEIKCODE_PREFIX } else { Join-Path $HOME ".local\bin" }
New-Item -ItemType Directory -Force -Path $Prefix | Out-Null
$Wrapper = Join-Path $Prefix "jeikcode.cmd"
$AliasWrapper = Join-Path $Prefix "jeikcode.cmd"

if ($Uninstall) {
    Remove-Item -Force $Wrapper -ErrorAction SilentlyContinue
    Remove-Item -Force $AliasWrapper -ErrorAction SilentlyContinue
    Write-Host "==> removed dev wrapper: $Wrapper"
    exit 0
}

# --- build ---
if (-not $SkipBuild) {
    Write-Host "==> cargo build --release (首次较慢, 之后增量)"
    Push-Location $RepoRoot
    try { cargo build --release --bin jeikcode } finally { Pop-Location }
}
if (-not (Test-Path $Exe)) {
    Write-Error "Build output missing: $Exe (run without -SkipBuild first)"
    exit 1
}

# --- write .cmd wrapper ---
@"
@echo off
rem JeikCode Self dev wrapper - points at %~dp0..\..\target\release\jeikcode.exe
rem JEIKCODE_DEV=1 keeps the official updater from replacing the local build.
set JEIKCODE_DEV=1
set JEIKCODE_NO_UPDATE=1
"$Exe" %*
"@ | Set-Content -Path $Wrapper -Encoding Ascii
Copy-Item -Force $Wrapper $AliasWrapper
Write-Host "==> installed dev wrapper: $Wrapper"
Write-Host "    alias: $AliasWrapper"
Write-Host "    -> $Exe"

function Normalize-PathSegment([string]$Value) {
    return [Environment]::ExpandEnvironmentVariables($Value.Trim().Trim('"')).TrimEnd('\', '/')
}

function Add-UserPathEntry([string]$Dir) {
    $targetNorm = Normalize-PathSegment $Dir
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey("Environment", $true)
    if (-not $key) { throw "Cannot open HKCU:\Environment." }
    try {
        $valName = ($key.GetValueNames() | Where-Object { $_ -ieq "Path" } | Select-Object -First 1)
        $hasVal = ($null -ne $valName)
        if (-not $hasVal) { $valName = "Path" }
        $raw = if ($hasVal) { $key.GetValue($valName, "", [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames) } else { "" }
        if ($null -eq $raw) { $raw = "" }
        if ($raw -isnot [string]) { throw "HKCU:\Environment\$valName has unexpected non-string type." }
        $kind = if ($hasVal) { $key.GetValueKind($valName) } else { [Microsoft.Win32.RegistryValueKind]::ExpandString }
        if ($kind -notin @([Microsoft.Win32.RegistryValueKind]::String, [Microsoft.Win32.RegistryValueKind]::ExpandString)) {
            throw "HKCU:\Environment\$valName has unexpected registry kind $kind."
        }
        $parts = @($raw -split ';' | Where-Object { -not [string]::IsNullOrWhiteSpace($_) })
        foreach ($p in $parts) {
            if ((Normalize-PathSegment $p) -ieq $targetNorm) { return $false }
        }
        $key.SetValue($valName, ((@($Dir) + $parts) -join ';'), $kind)
        return $true
    } finally {
        $key.Dispose()
    }
}

# --- PATH ---
if (Add-UserPathEntry $Prefix) {
    try {
        if (-not ("JeikCode.NativeMethods" -as [type])) {
            Add-Type -Namespace JeikCode -Name NativeMethods -MemberDefinition @'
[System.Runtime.InteropServices.DllImport("user32.dll", SetLastError = true, CharSet = System.Runtime.InteropServices.CharSet.Unicode)]
public static extern System.IntPtr SendMessageTimeout(
    System.IntPtr hWnd, uint Msg, System.UIntPtr wParam, string lParam,
    uint fuFlags, uint uTimeout, out System.UIntPtr lpdwResult);
'@
        }
        $res = [UIntPtr]::Zero
        [void][JeikCode.NativeMethods]::SendMessageTimeout([IntPtr]0xFFFF, 0x001A, [UIntPtr]::Zero, "Environment", 2, 1000, [ref]$res)
    } catch {}
    Write-Host "Added $Prefix to user PATH (new shells will pick it up)."
} else {
    Write-Host "$Prefix already on user PATH."
}

Write-Host ""
Write-Host "==> 完成! 新开一个终端直接运行: jeikcode  或  jeikcode"
Write-Host "    提示: 源码更新后重新执行 scripts\dev-install.ps1 即可(增量构建很快)"
