# Quick Installation (One-Line Script, Desktop, Standalone)

JeikCode ships two product lines from the same Rust core:

- **Headless / TUI** — one self-contained `jeikcode` binary with the embedded WebUI, HTTP API, host-service registration, and self-updater. Best for servers, NAS, OpenWrt routers, boxes, and CI.
- **Desktop** — a Tauri shell for GUI machines that opens the same WebUI and adds `jeikcode` to `PATH`.

## One-Line Installation (Recommended: Auto Desktop + TUI)

The one-line installer automatically detects your OS and CPU architecture, verifies SHA256 and file size, and guides you through installing Desktop or TUI. Choose either the official GitHub script or a custom mirror:

### 1. Official GitHub Script

<ChinaMirrorBanner />

**Linux / macOS / OpenWrt (Terminal / Shell)**

```bash
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh
```

**Windows (PowerShell)**

```powershell
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

**Non-interactive Installation (For Agents / CI)**

```bash
# Linux / macOS / OpenWrt: -y accepts platform default, -n installs TUI only
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh -s -- -y
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh -s -- -n
```

```powershell
# Windows (PowerShell): -y installs Desktop, -n installs TUI only
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1))) -y
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1))) -n
```

### 2. Custom Mirror or GitHub Proxy

Set `JEIKCODE_MIRROR` (supports a GitHub proxy prefix, a `{url}` template, or a Releases mirror root):

**Linux / macOS / OpenWrt (Terminal / Shell)**

```bash
# Using a GitHub proxy prefix (e.g. v4.gh-proxy.org)
curl -fsSL https://v4.gh-proxy.org/https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | JEIKCODE_MIRROR=https://v4.gh-proxy.org sh

# Or using a custom Releases mirror root
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | JEIKCODE_MIRROR=https://your-mirror.example.com/releases sh
```

**Windows (PowerShell)**

```powershell
# Using a GitHub proxy prefix (e.g. v4.gh-proxy.org)
$env:JEIKCODE_MIRROR="https://v4.gh-proxy.org"; irm https://v4.gh-proxy.org/https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex

# Or using a custom Releases mirror root
$env:JEIKCODE_MIRROR="https://your-mirror.example.com/releases"; irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

#### Recommended Mirrors for Mainland China

<InstallMirrorPresets>

| Mirror | Role |
|---|---|
| `https://v4.gh-proxy.org` | Preferred |
| `https://gh-proxy.org` | Mirror |
| `https://v6.gh-proxy.org` | Mirror |
| `https://g.blfrp.cn` | Mirror |

</InstallMirrorPresets>

## Manual Desktop Download

If you prefer to download and install the graphical package manually for **Windows, macOS, or Linux**, grab the installer from GitHub Releases:

[Manual Desktop Installer Download](https://github.com/jeikl/JeikCode/releases/latest)

> macOS browser-download tip: if macOS warns *"JeikCode Desktop.app is damaged and cannot be opened"*, drag the app into `/Applications`, then run `xattr -cr "/Applications/JeikCode Desktop.app"`. Using the one-line installer above avoids this automatically.

## Standalone Binary & Source Build

Release assets are **one executable per target** (`.exe` on Windows, no archive). Download from [GitHub Releases](https://github.com/jeikl/JeikCode/releases), make it executable, and place it on `PATH`.

To build from source (Rust 1.93+, pinned by `rust-toolchain.toml`):

```bash
git clone https://github.com/jeikl/JeikCode.git
cd JeikCode
cd webui && npm run build && cd ..
cargo install --path crates/jeikcode-cli --bin jeikcode --locked
```
