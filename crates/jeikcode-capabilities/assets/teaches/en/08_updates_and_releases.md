# 08 - Installation, Updates, and Release Sources Guide (Updates & Releases)

---

## 1. One-Line Install & Default Update Sources

JeikCode pulls installation and update artifacts directly from official GitHub Releases by default and supports unified mirror overrides for artifacts and update metadata (version lists, release notes, and announcements):

### Quick Install (Auto-detects OS/Arch and Desktop/TUI Prompt)

```bash
# Linux / macOS / OpenWrt
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh

# Windows (PowerShell)
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

- Install mode override: `JEIKCODE_INSTALL_MODE=auto|desktop|tui|cli|both` (default `auto`).

### Update Endpoints & Environment Overrides

| Item | Default Official Source | Environment Variable Override | Description |
| :--- | :--- | :--- | :--- |
| **Unified Mirror** | - | `JEIKCODE_MIRROR` | Overrides manifests, downloads, version lists, release notes, announcements, and CLI/TUI update requests uniformly (proxy prefix, `{url}` template, or `/releases` root mirror). |
| **Version Manifest** | `https://github.com/jeikl/JeikCode/releases/latest/download/latest.json` | `JEIKCODE_UPDATE_MANIFEST_URL` | Contains platform versions, SHA256 checksums, and asset sizes. |
| **Download Base** | `https://github.com/jeikl/JeikCode/releases/download` | `JEIKCODE_UPDATE_DOWNLOAD_BASE` | Concatenates `/{version}/{asset_name}` to download binary packages. |
| **Official Repository** | `https://github.com/jeikl/JeikCode` | - | Official source repository and GitHub Releases endpoint. |

---

## 2. Persisting Update Sources in `config.toml`

Configure at the top level of `~/.jeikcode/config.toml`:

```toml
# ==============================================================================
# Updates & Release Source Configurations
# ==============================================================================

# Download source region: "global" (direct GitHub) or "china" (Mainland China mirror)
update_region = "global"

# Active Mainland China mirror base URL (used when update_region = "china")
update_mirror = "https://g.blfrp.cn"

# Custom mirror base URLs (auto-populated during mirrored installs or in settings)
update_custom_mirrors = []

# Custom version manifest URL
update_manifest_url = "https://github.com/jeikl/JeikCode/releases/latest/download/latest.json"

# Custom binary download base URL
update_download_base = "https://github.com/jeikl/JeikCode/releases/download"

# Automatically check and download updates in background (default false)
auto_update = false

# Auto-check interval in minutes (default 30, range 5..=1440)
auto_update_interval_mins = 30
```

- **Behavioral Distinction**: When `auto_update = false`, startup checks only compare versions and display notices in terminal/UI without downloading; when set to `true`, background intervals automatically download and stage new releases.
- **Unified Mirror Routing**: When `update_region = "china"` or `JEIKCODE_MIRROR` is set, the WebUI top-right updater, release notes, announcements, `jeikcode list/up/down`, and TUI `/update` all prioritize that mirror and fall back to GitHub on failure.

---

## 3. Upgrade & Version Maintenance Commands (`/update` / `/upgrade`)

Entering `/update` or `/upgrade` in the TUI matches the terminal CLI (WebUI uses the topbar update dialog and config-sync wizard):

```bash
# Interactive in-place upgrade (`update`, `upgrade`, and `up` are aliases; supports channel selection)
jeikcode update
jeikcode up main
jeikcode up beta

# Unattended silent upgrade: Applies default updates while preserving existing prompts/order.json, mcp.json, skills, and user-wrap.md
jeikcode update -y
jeikcode upgrade --yes

# List release history (stable / beta) and install a specific version (including downgrades)
jeikcode list main
jeikcode list beta
jeikcode down main <version>
jeikcode down beta <version>

# Manage update sources and roll back (swap with .bak on disk)
jeikcode update set <mirror-or-repo-URL>
jeikcode update get
jeikcode update reset
jeikcode update rollback
```

---

## 4. Service Listening & Auto-Start Configuration

```bash
# Start the web service; an interactive terminal is asked whether to register it as a system service
jeikcode --host 0.0.0.0 --port 13457
```

- **Linux**: Generates and registers as a systemd service.
- **OpenWrt / iStoreOS etc.**: Generates a procd service (`/etc/init.d/jeikcode-*`).
- **macOS**: Registers as a launchd service.
- **Windows**: Writes to registry under current user Run keys.
- Non-interactive environments skip the service wizard. Port and token configurations persist in `~/.jeikcode/runtime/webui-listen.json`.

Only platform architectures published in the release manifest (x64/arm64 for Windows, macOS, and Linux) are supported.

---

> Environment variables apply immediately with highest precedence; `jeikcode update set <URL>` persists to `config.toml` immediately, and manual `config.toml` edits take effect via `jeikcode_config(action="reload")` or `/reload` (see `00`).
