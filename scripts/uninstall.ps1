# JeikCode uninstaller — PowerShell
#
#   irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/uninstall.ps1 | iex
#
# Flags (pass via param):
#   -Yes              skip prompts; use defaults (G1=yes, G2=no, G3=yes)
#   -Purge            delete everything including %USERPROFILE%\.jeikcode
#   -KeepData         only delete binary + PATH entry
#   -DryRun           print plan, do nothing
#   -PrintManifest    emit manifest used for parity tests, exit
param(
    [switch]$Yes,
    [switch]$Purge,
    [switch]$KeepData,
    [switch]$DryRun,
    [switch]$PrintManifest
)

$ErrorActionPreference = "Stop"

$Group2Files = @("auth.toml","mcp_auth.toml","mcp.json","config.toml","JEIKCODE.md")
$Group3Files = @("history","input_history.txt","recent_dirs.txt","codingplan_sync.json","device_id","config_teachs.md","cli-install.json","mcp_trust.json",".last_seen_version")
$Group3Dirs  = @("staged","telemetry","plugins","commands","skills","prompts","thesaurus","teaches")
$Group3Prefixes = @("notice.")

if ($PrintManifest) {
    Write-Output ("group2_files=" + ($Group2Files -join " "))
    Write-Output ("group3_files=" + ($Group3Files -join " "))
    Write-Output ("group3_dirs="  + ($Group3Dirs  -join " "))
    Write-Output ("group3_prefixes=" + ($Group3Prefixes -join " "))
    exit 0
}

if ($Purge -and $KeepData) { Write-Error "-Purge conflicts with -KeepData"; exit 2 }

$JeikcodeBinArtifacts = @("jeikcode.exe.bak",".jeikcode.rolling",".jeikcode.download",".jeikcode.writable-probe")
$DefaultDedicatedDir = Join-Path $env:LOCALAPPDATA "JeikCode"
$DefaultLocalBinDir  = Join-Path $HOME ".local\bin"

# locate install dir
$InstallDir = if ($env:JEIKCODE_PREFIX) {
    $env:JEIKCODE_PREFIX
} elseif (Test-Path (Join-Path $DefaultDedicatedDir "jeikcode.exe")) {
    $DefaultDedicatedDir
} elseif (Test-Path (Join-Path $DefaultLocalBinDir "jeikcode.exe")) {
    $DefaultLocalBinDir
} else {
    $DefaultDedicatedDir
}
$Binary = Join-Path $InstallDir "jeikcode.exe"

$DataDir = if ($env:JEIKCODE_HOME) { $env:JEIKCODE_HOME } else { Join-Path $env:USERPROFILE ".jeikcode" }

# plan
Write-Host "Will remove (Group 1):"
if (Test-Path $Binary) { Write-Host "  $Binary" }
foreach ($f in $JeikcodeBinArtifacts) {
    $p = Join-Path $InstallDir $f
    if (Test-Path $p) { Write-Host "  $p" }
}

if (-not $KeepData) {
    Write-Host ""
    Write-Host "Will consider (Group 2 — credentials):"
    foreach ($f in $Group2Files) { $p = Join-Path $DataDir $f; if (Test-Path $p) { Write-Host "  $p" } }
    Write-Host ""
    Write-Host "Will remove (Group 3 — state):"
    foreach ($f in $Group3Files) { $p = Join-Path $DataDir $f; if (Test-Path $p) { Write-Host "  $p" } }
    foreach ($d in $Group3Dirs)  { $p = Join-Path $DataDir $d; if (Test-Path $p) { Write-Host "  $p" } }
    foreach ($pre in $Group3Prefixes) {
        Get-ChildItem -Path $DataDir -Filter "$pre*" -ErrorAction SilentlyContinue |
            ForEach-Object { Write-Host "  $($_.FullName)" }
    }
}

if ($DryRun) { exit 0 }

# resolve decisions
$DoG2 = $false; $DoG3 = $true
if ($Purge)        { $DoG2 = $true;  $DoG3 = $true }
elseif ($KeepData) { $DoG2 = $false; $DoG3 = $false }
elseif (-not $Yes) {
    if (-not [Environment]::UserInteractive) {
        Write-Error "refusing to run interactively without an interactive session; pass -Yes / -Purge / -KeepData / -DryRun"
        exit 2
    }
    $a = Read-Host "[Group 1] Remove binary and PATH edit? [Y/n]"
    if ($a -match '^(n|no)$') { Write-Host "aborted"; exit 1 }
    $a = Read-Host "[Group 2] Remove credentials and global config? [y/N]"
    if ($a -match '^(y|yes)$') { $DoG2 = $true }
    $a = Read-Host "[Group 3] Remove local state and extensions? [Y/n]"
    if ($a -match '^(n|no)$') { $DoG3 = $false }
    $a = Read-Host "Continue? [y/N]"
    if (-not ($a -match '^(y|yes)$')) { Write-Host "aborted"; exit 1 }
}

# execute (state → credentials → rc → binary)
if ($DoG3) {
    foreach ($f in $Group3Files) { Remove-Item -Force -ErrorAction SilentlyContinue (Join-Path $DataDir $f) }
    foreach ($d in $Group3Dirs)  { Remove-Item -Recurse -Force -ErrorAction SilentlyContinue (Join-Path $DataDir $d) }
    foreach ($pre in $Group3Prefixes) {
        Get-ChildItem -Path $DataDir -Filter "$pre*" -ErrorAction SilentlyContinue |
            ForEach-Object { Remove-Item -Force -ErrorAction SilentlyContinue $_.FullName }
    }
}
if ($DoG2) { foreach ($f in $Group2Files) { Remove-Item -Force -ErrorAction SilentlyContinue (Join-Path $DataDir $f) } }
Remove-Item -Force -ErrorAction SilentlyContinue $DataDir   # only succeeds if empty

function Normalize-PathSegment([string]$Value) {
    return [Environment]::ExpandEnvironmentVariables($Value.Trim().Trim('"')).TrimEnd('\', '/')
}

function Remove-UserPathEntries([string[]]$Dirs) {
    if (-not $Dirs -or $Dirs.Count -eq 0) { return $false }
    $targets = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)
    foreach ($d in $Dirs) {
        if (-not [string]::IsNullOrWhiteSpace($d)) {
            [void]$targets.Add((Normalize-PathSegment $d))
        }
    }
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey("Environment", $true)
    if (-not $key) { return $false }
    try {
        $valName = ($key.GetValueNames() | Where-Object { $_ -ieq "Path" } | Select-Object -First 1)
        if (-not $valName) { return $false }
        $raw = $key.GetValue($valName, "", [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
        if ($null -eq $raw -or $raw -isnot [string]) { return $false }
        $kind = $key.GetValueKind($valName)
        if ($kind -notin @([Microsoft.Win32.RegistryValueKind]::String, [Microsoft.Win32.RegistryValueKind]::ExpandString)) {
            return $false
        }
        $parts = @($raw -split ';' | Where-Object { -not [string]::IsNullOrWhiteSpace($_) })
        $kept = @($parts | Where-Object { -not $targets.Contains((Normalize-PathSegment $_)) })
        if ($kept.Count -eq $parts.Count) { return $false }
        $key.SetValue($valName, ($kept -join ';'), $kind)
        return $true
    } finally {
        $key.Dispose()
    }
}

# binary + jeikcode-owned artifacts only (never recursively delete shared bin dirs)
foreach ($bin in @($Binary)) {
    if (Test-Path $bin) {
        try {
            Remove-Item -Force $bin
        } catch {
            Write-Error "could not remove $bin — close any running jeikcode and re-run."
            exit 4
        }
    }
}
foreach ($f in $JeikcodeBinArtifacts) {
    $p = Join-Path $InstallDir $f
    if (Test-Path $p) { Remove-Item -Force -ErrorAction SilentlyContinue $p }
}
$installDirRemaining = @(Get-ChildItem -LiteralPath $InstallDir -Force -ErrorAction SilentlyContinue)
if ((Test-Path $InstallDir) -and $installDirRemaining.Count -eq 0) {
    Remove-Item -LiteralPath $InstallDir -Force -ErrorAction SilentlyContinue
    $installDirRemaining = @()
}

# Windows User PATH cleanup (only drop shared dir from PATH if now empty)
$pathCandidates = @()
if ($installDirRemaining.Count -eq 0 -or ((Normalize-PathSegment $InstallDir) -ieq (Normalize-PathSegment $DefaultDedicatedDir))) {
    $pathCandidates += $InstallDir
} else {
    Write-Host "kept $InstallDir on User PATH (other tools remain in directory)"
}
$dedicatedRemaining = @(Get-ChildItem -LiteralPath $DefaultDedicatedDir -Force -ErrorAction SilentlyContinue)
if ($dedicatedRemaining.Count -eq 0) {
    $pathCandidates += $DefaultDedicatedDir
}
if (Remove-UserPathEntries $pathCandidates) {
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
    Write-Host "removed JeikCode directory from User PATH"
}

Write-Host "uninstall complete."
