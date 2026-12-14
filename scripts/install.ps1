# JeikCode installer for Windows -- PowerShell
#
#   irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
#   & ([scriptblock]::Create((irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1))) -y   # non-interactive (Desktop)
#   & ([scriptblock]::Create((irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1))) -n   # non-interactive (TUI only)
#
# Env overrides:
#   $env:JEIKCODE_VERSION              release tag (default: latest release asset latest.json)
#   $env:JEIKCODE_PREFIX               CLI/TUI install dir (default: $HOME\.local\bin)
#   $env:JEIKCODE_MIRROR               unified mirror for manifests, CLI/TUI binaries, and desktop installers
#                                      (GitHub proxy prefix, {url} template, or Releases root mirror)
#   $env:JEIKCODE_INSTALL_MODE         auto (default) | tui | cli | desktop | both
#   $env:JEIKCODE_INSTALL_DESKTOP      1/0 boolean override when JEIKCODE_INSTALL_MODE is unset
#   $env:JEIKCODE_NONINTERACTIVE       1 = never prompt (accept non-interactive default)
#   $env:JEIKCODE_NO_PATH_UPDATE=1     do not persist PATH changes (CI/portable installs)

param(
    [Alias("Yes")][switch]$y,
    [Alias("No")][switch]$n,
    [switch]$Tui,
    [switch]$Cli,
    [switch]$Desktop,
    [switch]$Both,
    [string]$Mirror = "",
    [Alias("h")][switch]$Help
)

$ErrorActionPreference = "Stop"

if ($Help) {
    Write-Host "Usage: install.ps1 [-y|-Yes] [-n|-No|-Tui|-Cli] [-Desktop] [-Both] [-Mirror <url>] [-Help]"
    exit 0
}

if (-not [string]::IsNullOrWhiteSpace($Mirror)) {
    $env:JEIKCODE_MIRROR = $Mirror.Trim()
}

try {
    [Console]::OutputEncoding = [System.Text.Encoding]::UTF8
    $OutputEncoding = [System.Text.Encoding]::UTF8
} catch {}

try {
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
} catch {}

function Invoke-DownloadFile([string]$Uri, [string]$OutFile) {
    # Suppress PS 5.1 progress bar rendering, which throttles large binary downloads.
    $ProgressPreference = "SilentlyContinue"
    Invoke-WebRequest -Uri $Uri -OutFile $OutFile -UseBasicParsing
}

$OfficialReleasesBase = "https://github.com/jeikl/JeikCode/releases"

function Resolve-MirrorUrl([string]$RawUrl) {
    if ($env:JEIKCODE_MIRROR) {
        $mirror = $env:JEIKCODE_MIRROR.Trim().TrimEnd('/')
        if ($mirror.Contains("{url}")) {
            return $mirror.Replace("{url}", $RawUrl)
        }
        if ($mirror.EndsWith("/releases") -or $mirror.Contains("/releases/")) {
            if ($RawUrl.StartsWith($OfficialReleasesBase)) {
                return "$mirror$($RawUrl.Substring($OfficialReleasesBase.Length))"
            }
        }
        return "$mirror/$RawUrl"
    }
    return $RawUrl
}

$RepoBase = if ($env:JEIKCODE_DOWNLOAD_BASE) {
    $env:JEIKCODE_DOWNLOAD_BASE.TrimEnd('/')
} else {
    Resolve-MirrorUrl "$OfficialReleasesBase/download"
}

function Normalize-ReleaseTag([string]$Value) {
    if ([string]::IsNullOrWhiteSpace($Value)) { return $null }
    $Value = $Value.Trim()
    if ($Value.StartsWith("v")) { return $Value }
    return "v$Value"
}

$RequestedTag = Normalize-ReleaseTag $env:JEIKCODE_VERSION
$ManifestUrl = if ($env:JEIKCODE_MANIFEST_URL) {
    $custom = $env:JEIKCODE_MANIFEST_URL.TrimEnd('/')
    if ($custom.EndsWith('.json')) { $custom } else { "$custom/latest.json" }
} elseif ($RequestedTag) {
    "$RepoBase/$RequestedTag/latest.json"
} else {
    Resolve-MirrorUrl "$OfficialReleasesBase/latest/download/latest.json"
}

function Resolve-DesktopManifestUrl([string]$Tag) {
    if ($env:JEIKCODE_MANIFEST_URL) {
        $lastSlash = $ManifestUrl.LastIndexOf('/')
        if ($lastSlash -ge 0) {
            return "$($ManifestUrl.Substring(0, $lastSlash))/desktop-updater.json"
        }
    }
    return "$RepoBase/$Tag/desktop-updater.json"
}

# --- detect platform ---
$os = "windows"
# Test-only override; not a supported user knob.
$RealArch = if ($env:JEIKCODE_TEST_PROCESSOR_ARCHITECTURE) {
    $env:JEIKCODE_TEST_PROCESSOR_ARCHITECTURE
} elseif ($env:PROCESSOR_ARCHITEW6432) {
    $env:PROCESSOR_ARCHITEW6432
} else {
    $env:PROCESSOR_ARCHITECTURE
}
# >>> platforms:arch
switch ($RealArch) {
    "ARM64" { $arch = "arm64" }
    "AMD64" { $arch = "x64" }
    default {
        Write-Host "Unsupported architecture: $RealArch (supported: AMD64, ARM64)" -ForegroundColor Red
        exit 1
    }
}
# <<< platforms:arch
$ext = ".exe"

# >>> platforms:desktop
$HasDesktopPackage = $false
switch ("windows-$arch") {
    "windows-x64" { $HasDesktopPackage = $true }
}
# <<< platforms:desktop

# --- decide install mode (Desktop vs TUI) ---
$NonInteractiveFlag = $false
if ($y -or $n -or $Tui -or $Cli -or $Desktop -or $Both) {
    $NonInteractiveFlag = $true
} elseif ($env:JEIKCODE_NONINTERACTIVE -and ($env:JEIKCODE_NONINTERACTIVE.Trim().ToLowerInvariant() -in @("1", "true", "yes", "y"))) {
    $NonInteractiveFlag = $true
}

function Test-IsInteractive {
    if ($null -ne $env:JEIKCODE_TEST_PROMPT_ANSWER) { return $true }
    if ($NonInteractiveFlag) { return $false }
    if ($env:CI) { return $false }
    if (-not [Environment]::UserInteractive) { return $false }
    try {
        if ([Console]::IsInputRedirected -or [Console]::IsOutputRedirected) { return $false }
    } catch {
        return $false
    }
    return $true
}

$InstallTui = $true
$InstallDesktop = $false
$DesktopExplicit = $false

$RawMode = if ($n -or $Tui -or $Cli) {
    "tui"
} elseif ($Desktop) {
    "desktop"
} elseif ($Both) {
    "both"
} elseif ($env:JEIKCODE_INSTALL_MODE) {
    $env:JEIKCODE_INSTALL_MODE.Trim().ToLowerInvariant()
} else {
    ""
}
$RawDesktopFlag = if ($env:JEIKCODE_INSTALL_DESKTOP) { $env:JEIKCODE_INSTALL_DESKTOP.Trim().ToLowerInvariant() } else { "" }

switch ($RawMode) {
    { $_ -in @("tui", "cli") } {
        $InstallTui = $true
        $InstallDesktop = $false
    }
    "desktop" {
        if (-not $HasDesktopPackage) {
            throw "Desktop installer is not available for windows-$arch."
        }
        $InstallTui = $false
        $InstallDesktop = $true
        $DesktopExplicit = $true
    }
    "both" {
        if (-not $HasDesktopPackage) {
            throw "Desktop installer is not available for windows-$arch."
        }
        $InstallTui = $true
        $InstallDesktop = $true
        $DesktopExplicit = $true
    }
    { $_ -in @("", "auto") } {
        if ($RawDesktopFlag) {
            if ($RawDesktopFlag -in @("1", "true", "yes", "y")) {
                if (-not $HasDesktopPackage) {
                    throw "Desktop installer is not available for windows-$arch."
                }
                $InstallTui = $false
                $InstallDesktop = $true
                $DesktopExplicit = $true
            } elseif ($RawDesktopFlag -in @("0", "false", "no", "n")) {
                $InstallTui = $true
                $InstallDesktop = $false
            } else {
                throw "Invalid JEIKCODE_INSTALL_DESKTOP='$($env:JEIKCODE_INSTALL_DESKTOP)' (use 1 or 0)."
            }
        } elseif (-not $HasDesktopPackage) {
            $InstallTui = $true
            $InstallDesktop = $false
        } elseif (Test-IsInteractive) {
            $promptText = "Detected Windows. Desktop app (includes TUI) is recommended. Install it? [Y/n] (default: y; choose n for TUI only)"
            if ($null -ne $env:JEIKCODE_TEST_PROMPT_ANSWER) {
                $ans = if ($env:JEIKCODE_TEST_PROMPT_ANSWER -eq "<enter>") { "" } else { $env:JEIKCODE_TEST_PROMPT_ANSWER }
                Write-Host "${promptText}: $ans"
            } else {
                $ans = Read-Host $promptText
            }
            if ($ans -match '^(?i)(n|no)$') {
                $InstallTui = $true
                $InstallDesktop = $false
            } else {
                $InstallTui = $false
                $InstallDesktop = $true
            }
        } else {
            if ($y -and $HasDesktopPackage) {
                $InstallTui = $false
                $InstallDesktop = $true
            } else {
                $InstallTui = $true
                $InstallDesktop = $false
            }
        }
    }
    default {
        throw "Invalid JEIKCODE_INSTALL_MODE='$($env:JEIKCODE_INSTALL_MODE)' (use auto, tui, desktop, or both)."
    }
}

# --- install dir ---
$Prefix = if ($env:JEIKCODE_PREFIX) { $env:JEIKCODE_PREFIX } else { Join-Path $HOME ".local\bin" }
if ($InstallTui) {
    New-Item -ItemType Directory -Force -Path $Prefix | Out-Null
}

function Assert-VerifiedDownload {
    param(
        [Parameter(Mandatory = $true)][string]$Path,
        [Parameter(Mandatory = $true)][long]$ExpectedSize,
        [Parameter(Mandatory = $true)][string]$ExpectedSha,
        [Parameter(Mandatory = $true)][string]$Label,
        [Parameter(Mandatory = $true)][string]$Url
    )

    $item = Get-Item -LiteralPath $Path
    $actualSize = $item.Length
    $headLen = [Math]::Min(64, [int]$actualSize)
    if ($headLen -gt 0) {
        $fs = [System.IO.File]::OpenRead($Path)
        try {
            $buf = New-Object byte[] $headLen
            [void]$fs.Read($buf, 0, $headLen)
        } finally {
            $fs.Dispose()
        }
        $prefixText = [System.Text.Encoding]::UTF8.GetString($buf)
        if ($prefixText -match '(?is)^\s*(<!doctype\s+html|<html|<head|<body)') {
            Remove-Item -LiteralPath $Path -Force -ErrorAction SilentlyContinue
            Write-Error "Download looks like an HTML page, not a release artifact. URL: $Url"
            exit 1
        }
    }

    if ($actualSize -ne $ExpectedSize) {
        Remove-Item -LiteralPath $Path -Force -ErrorAction SilentlyContinue
        throw "Downloaded artifact size mismatch for $Label (expected $ExpectedSize, got $actualSize)."
    }
    $actualSha = (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash
    if ($actualSha -ine $ExpectedSha) {
        Remove-Item -LiteralPath $Path -Force -ErrorAction SilentlyContinue
        throw "Downloaded artifact SHA256 mismatch for $Label; refusing installation."
    }
    Write-Host "==> Verified SHA256 and size for $Label"
}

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

function Broadcast-EnvironmentChange {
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
}

function Sync-SessionPathFromRegistry {
    try {
        $userPath = [Environment]::GetEnvironmentVariable("Path", "User")
        $machinePath = [Environment]::GetEnvironmentVariable("Path", "Machine")
        $combined = @($userPath, $machinePath) | Where-Object { -not [string]::IsNullOrWhiteSpace($_) }
        if ($combined.Count -gt 0) {
            $env:Path = ($combined -join ';')
        }
    } catch {}
}

# --- resolve and validate release manifest ---
Write-Host "==> Reading release manifest ($ManifestUrl)"
try {
    $manifest = Invoke-RestMethod -Uri $ManifestUrl -TimeoutSec 10
} catch {
    throw "Could not download release manifest; refusing an unverified install. $($_.Exception.Message)"
}
$ManifestTag = Normalize-ReleaseTag ([string]$manifest.version)
if (-not $ManifestTag) {
    throw "Release manifest is missing a version."
}
if ($RequestedTag -and $ManifestTag -ne $RequestedTag) {
    throw "Requested $RequestedTag but manifest reports $ManifestTag."
}
$Version = $ManifestTag
$TagWithV = if ($Version.StartsWith("v")) { $Version } else { "v$Version" }
$TagWithoutV = $Version.TrimStart("v")
$PrimaryTag = $TagWithV
$SecondaryTag = $TagWithoutV

function Install-CliBinary {
    $TargetKey = "windows-$arch"
    $EntryProperty = $manifest.binaries.PSObject.Properties[$TargetKey]
    if (-not $EntryProperty) {
        throw "Release manifest has no binary entry for $TargetKey."
    }
    $Entry = $EntryProperty.Value
    $ExpectedSha = [string]$Entry.sha256
    if ($ExpectedSha -notmatch '^[0-9A-Fa-f]{64}$') {
        throw "Release manifest has an invalid SHA256 for $TargetKey."
    }
    [long]$ExpectedSize = 0
    if (-not [long]::TryParse([string]$Entry.size, [ref]$ExpectedSize) -or $ExpectedSize -le 0) {
        throw "Release manifest has an invalid size for $TargetKey."
    }

    New-Item -ItemType Directory -Force -Path $Prefix | Out-Null

    $BinName = "jeikcode-${PrimaryTag}-${os}-${arch}${ext}"
    $Url = "$RepoBase/$PrimaryTag/$BinName"
    $Dest = Join-Path $env:TEMP $BinName

    Write-Host "==> Downloading $BinName"
    Write-Host "    from $Url"
    try {
        Invoke-DownloadFile -Uri $Url -OutFile $Dest
    } catch {
        $AltName = "jeikcode-${SecondaryTag}-${os}-${arch}${ext}"
        $AltUrl = "$RepoBase/$SecondaryTag/$AltName"
        Write-Host "==> Retrying with $AltName"
        Write-Host "    from $AltUrl"
        Invoke-DownloadFile -Uri $AltUrl -OutFile $Dest
    }

    Assert-VerifiedDownload -Path $Dest -ExpectedSize $ExpectedSize -ExpectedSha $ExpectedSha -Label $TargetKey -Url $Url

    $Target = Join-Path $Prefix "jeikcode$ext"
    Write-Host "==> Installing to $Target"
    try {
        Move-Item -Force $Dest $Target -ErrorAction Stop
    } catch {
        Write-Host "Error: could not write $Target." -ForegroundColor Red
        Write-Host "       If jeikcode is already running, close it and re-run this installer." -ForegroundColor Red
        exit 1
    }

    Write-Host ""
    Write-Host "Installed: $Target"
    try { & $Target --version 2>$null } catch {}

    # --- check & sync config if ~/.jeikcode exists ---
    $JeikcodeHome = if ($env:JEIKCODE_HOME) { $env:JEIKCODE_HOME } else { Join-Path $HOME ".jeikcode" }
    if (Test-Path $JeikcodeHome) {
        Write-Host ""
        Write-Host "==> Existing config directory detected ($JeikcodeHome); checking built-in config updates..."
        try {
            & $Target __sync_config
        } catch {
            Write-Host "    (Skipped interactive config sync: $_)"
        }
    }

    # --- PATH ---
    if ($env:JEIKCODE_NO_PATH_UPDATE -ne "1") {
        if (Add-UserPathEntry $Prefix) {
            Broadcast-EnvironmentChange
            Write-Host "Added $Prefix to user PATH (new shells will pick it up)."
        } else {
            Write-Host "$Prefix already on user PATH."
        }

        # Update current session PATH so jeikcode can be used immediately
        $normPrefix = Normalize-PathSegment $Prefix
        $sessionHas = @($env:Path -split ';' | Where-Object { (Normalize-PathSegment $_) -ieq $normPrefix }).Count -gt 0
        if (-not $sessionHas) {
            $env:Path = "$Prefix;$env:Path"
        }
    }
}

function Install-DesktopPackage {
    $DesktopManifestUrl = Resolve-DesktopManifestUrl $PrimaryTag
    Write-Host "==> Reading desktop release manifest ($DesktopManifestUrl)"
    try {
        $desktopManifest = Invoke-RestMethod -Uri $DesktopManifestUrl -TimeoutSec 15
    } catch {
        if ($DesktopExplicit -or $InstallTui) {
            throw "Could not download desktop manifest ($DesktopManifestUrl); refusing an unverified desktop install. $($_.Exception.Message)"
        }
        Write-Host "Warning: Desktop release manifest is temporarily unavailable; falling back to TUI install." -ForegroundColor Yellow
        Install-CliBinary
        return
    }

    $DesktopTag = Normalize-ReleaseTag ([string]$desktopManifest.version)
    if (-not $DesktopTag -or $DesktopTag -ne $ManifestTag) {
        throw "Desktop manifest reports '$DesktopTag', expected '$ManifestTag'."
    }

    $DesktopKey = "windows-$arch"
    $DesktopEntryProp = if ($desktopManifest.installers) {
        $desktopManifest.installers.PSObject.Properties[$DesktopKey]
    } else {
        $null
    }
    if (-not $DesktopEntryProp) {
        if (-not $DesktopExplicit -and -not $InstallTui) {
            Write-Host "Warning: No desktop installer for $DesktopKey in this release; falling back to TUI install." -ForegroundColor Yellow
            Install-CliBinary
            return
        }
        throw "Desktop manifest has no installer entry for $DesktopKey."
    }

    $DesktopEntry = $DesktopEntryProp.Value
    $DesktopFilename = [string]$DesktopEntry.filename
    if ($DesktopFilename -notmatch '^[A-Za-z0-9._-]+$' -or $DesktopFilename.Contains("..")) {
        throw "Desktop manifest has an invalid filename for $DesktopKey."
    }
    $DesktopSha = [string]$DesktopEntry.sha256
    if ($DesktopSha -notmatch '^[0-9A-Fa-f]{64}$') {
        throw "Desktop manifest has an invalid SHA256 for $DesktopKey."
    }
    [long]$DesktopSize = 0
    if (-not [long]::TryParse([string]$DesktopEntry.size, [ref]$DesktopSize) -or $DesktopSize -le 0) {
        throw "Desktop manifest has an invalid size for $DesktopKey."
    }

    $DesktopUrl = "$RepoBase/$PrimaryTag/$DesktopFilename"
    $DesktopDest = Join-Path $env:TEMP $DesktopFilename

    Write-Host "==> Downloading desktop installer $DesktopFilename"
    Write-Host "    from $DesktopUrl"
    try {
        Invoke-DownloadFile -Uri $DesktopUrl -OutFile $DesktopDest
    } catch {
        $AltDesktopUrl = "$RepoBase/$SecondaryTag/$DesktopFilename"
        Write-Host "==> Retrying with $AltDesktopUrl"
        Invoke-DownloadFile -Uri $AltDesktopUrl -OutFile $DesktopDest
    }

    Assert-VerifiedDownload -Path $DesktopDest -ExpectedSize $DesktopSize -ExpectedSha $DesktopSha -Label $DesktopKey -Url $DesktopUrl

    if ($env:JEIKCODE_TEST_SKIP_DESKTOP_EXEC -eq "1") {
        Write-Host "==> [test] Verified desktop installer: $DesktopFilename"
        Remove-Item -LiteralPath $DesktopDest -Force -ErrorAction SilentlyContinue
        return
    }

    Write-Host "==> Running desktop installer $DesktopFilename (includes jeikcode CLI/TUI)..."
    try {
        # Use Process.WaitForExit() instead of Start-Process -Wait: PowerShell's -Wait
        # can block until detached child apps launched on the NSIS Finish page exit.
        $psi = New-Object System.Diagnostics.ProcessStartInfo
        $psi.FileName = $DesktopDest
        $psi.UseShellExecute = $true
        $proc = [System.Diagnostics.Process]::Start($psi)
        if (-not $proc) {
            throw "Failed to launch desktop installer $DesktopFilename."
        }
        $proc.WaitForExit()
        if ($proc.ExitCode -ne 0) {
            throw "Desktop installer exited with code $($proc.ExitCode)."
        }
    } finally {
        Remove-Item -LiteralPath $DesktopDest -Force -ErrorAction SilentlyContinue
    }

    Sync-SessionPathFromRegistry
    Write-Host ""
    Write-Host "Installed: JeikCode Desktop (includes jeikcode CLI/TUI in PATH)."
}

function Normalize-DetectedMirror([string]$RawMirror) {
    if ([string]::IsNullOrWhiteSpace($RawMirror)) { return $null }
    $val = $RawMirror.Trim()
    $tplIdx = $val.IndexOf("{url}")
    if ($tplIdx -ge 0) {
        $val = $val.Substring(0, $tplIdx)
    }
    $val = $val.Trim().TrimEnd('/')
    if ($val -notmatch '^https?://[^/\s]+') { return $null }
    $builtins = @(
        "https://v4.gh-proxy.org",
        "https://gh-proxy.org",
        "https://v6.gh-proxy.org",
        "https://g.blfrp.cn"
    )
    foreach ($b in $builtins) {
        if ($val.Equals($b, [System.StringComparison]::OrdinalIgnoreCase)) {
            return $b
        }
    }
    return $val
}

function Resolve-DetectedUpdateMirror {
    if ($env:JEIKCODE_MIRROR) {
        $norm = Normalize-DetectedMirror $env:JEIKCODE_MIRROR
        if ($norm) { return $norm }
    }
    foreach ($candidate in @($RepoBase, $ManifestUrl)) {
        if (-not $candidate) { continue }
        $ghMarker = "/https://github.com/jeikl/JeikCode/releases"
        $idx = $candidate.IndexOf($ghMarker, [System.StringComparison]::OrdinalIgnoreCase)
        if ($idx -gt 0) {
            $norm = Normalize-DetectedMirror $candidate.Substring(0, $idx)
            if ($norm) { return $norm }
        }
    }
    return $null
}

function Save-DetectedMirrorConfig([string]$MirrorUrl) {
    $normMirror = Normalize-DetectedMirror $MirrorUrl
    if (-not $normMirror) { return }

    $builtins = @(
        "https://v4.gh-proxy.org",
        "https://gh-proxy.org",
        "https://v6.gh-proxy.org",
        "https://g.blfrp.cn"
    )
    $isBuiltin = $false
    foreach ($b in $builtins) {
        if ($normMirror.Equals($b, [System.StringComparison]::OrdinalIgnoreCase)) {
            $isBuiltin = $true
            break
        }
    }

    $homeRoot = if ($env:JEIKCODE_HOME -and -not [string]::IsNullOrWhiteSpace($env:JEIKCODE_HOME)) {
        $env:JEIKCODE_HOME.Trim()
    } else {
        $userHome = if ($HOME) { $HOME } else { [Environment]::GetFolderPath("UserProfile") }
        Join-Path $userHome ".jeikcode"
    }
    if (-not (Test-Path -LiteralPath $homeRoot)) {
        New-Item -ItemType Directory -Path $homeRoot -Force | Out-Null
    }
    $configPath = Join-Path $homeRoot "config.toml"

    $existingLines = @()
    if (Test-Path -LiteralPath $configPath) {
        $rawText = [System.IO.File]::ReadAllText($configPath)
        $existingLines = $rawText -split "\r?\n"
    }

    $rootLines = New-Object System.Collections.Generic.List[string]
    $tailLines = New-Object System.Collections.Generic.List[string]
    $customList = New-Object System.Collections.Generic.List[string]
    $seenCustom = New-Object 'System.Collections.Generic.HashSet[string]' ([System.StringComparer]::OrdinalIgnoreCase)
    foreach ($b in $builtins) { [void]$seenCustom.Add($b) }

    $inTail = $false
    $inCustomArray = $false
    foreach ($line in $existingLines) {
        if (-not $inTail -and $line -match '^\s*\[') {
            $inTail = $true
            $inCustomArray = $false
        }
        if ($inTail) {
            $tailLines.Add($line)
            continue
        }
        if ($inCustomArray) {
            foreach ($m in [regex]::Matches($line, '"((?:[^"\\]|\\.)*)"')) {
                $item = Normalize-DetectedMirror ($m.Groups[1].Value -replace '\\"', '"' -replace '\\\\', '\')
                if ($item -and $seenCustom.Add($item)) {
                    $customList.Add($item)
                }
            }
            if ($line -match '\]') {
                $inCustomArray = $false
            }
            continue
        }
        if ($line -match '^\s*update_region\s*=') { continue }
        if ($line -match '^\s*update_mirror\s*=') { continue }
        if ($line -match '^\s*update_custom_mirrors\s*=\s*(.*)$') {
            $rhs = $Matches[1]
            foreach ($m in [regex]::Matches($rhs, '"((?:[^"\\]|\\.)*)"')) {
                $item = Normalize-DetectedMirror ($m.Groups[1].Value -replace '\\"', '"' -replace '\\\\', '\')
                if ($item -and $seenCustom.Add($item)) {
                    $customList.Add($item)
                }
            }
            if ($rhs -match '\[' -and $rhs -notmatch '\]') {
                $inCustomArray = $true
            }
            continue
        }
        $rootLines.Add($line)
    }

    if (-not $isBuiltin -and $seenCustom.Add($normMirror)) {
        $customList.Add($normMirror)
    }

    $escapeToml = {
        param([string]$s)
        return ($s -replace '\\', '\\' -replace '"', '\"')
    }

    $outLines = New-Object System.Collections.Generic.List[string]
    $outLines.Add('update_region = "china"')
    $outLines.Add(('update_mirror = "{0}"' -f (& $escapeToml $normMirror)))
    if ($customList.Count -gt 0) {
        $formatted = @()
        foreach ($item in $customList) {
            $formatted += ('"{0}"' -f (& $escapeToml $item))
        }
        $outLines.Add(('update_custom_mirrors = [{0}]' -f ($formatted -join ', ')))
    }

    while ($rootLines.Count -gt 0 -and [string]::IsNullOrWhiteSpace($rootLines[0])) {
        $rootLines.RemoveAt(0)
    }
    while ($rootLines.Count -gt 0 -and [string]::IsNullOrWhiteSpace($rootLines[$rootLines.Count - 1])) {
        $rootLines.RemoveAt($rootLines.Count - 1)
    }

    foreach ($rl in $rootLines) {
        $outLines.Add($rl)
    }
    if ($tailLines.Count -gt 0) {
        if ($outLines.Count -gt 0 -and -not [string]::IsNullOrWhiteSpace($outLines[$outLines.Count - 1])) {
            $outLines.Add("")
        }
        foreach ($tl in $tailLines) {
            $outLines.Add($tl)
        }
    }

    $finalText = ($outLines -join "`n").TrimEnd("`r", "`n") + "`n"
    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($configPath, $finalText, $utf8NoBom)
    Write-Host "==> Saved China mirror source ($normMirror) to $configPath"
}

if ($InstallTui) {
    Install-CliBinary
}

if ($InstallDesktop) {
    Install-DesktopPackage
}

$DetectedMirror = Resolve-DetectedUpdateMirror
if ($DetectedMirror) {
    Save-DetectedMirrorConfig -MirrorUrl $DetectedMirror
}

Write-Host ""
if ($DetectedMirror) {
    Write-Host "==> JeikCode configured China mirror updates ($DetectedMirror). To enable auto-update, add to ~/.jeikcode/config.toml:"
} else {
    Write-Host "==> JeikCode uses the official release update channel. To enable auto-update, add to ~/.jeikcode/config.toml:"
}
Write-Host "    auto_update = true"
exit 0
