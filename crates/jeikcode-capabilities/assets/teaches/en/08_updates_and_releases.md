# 08 - Installation, Updates, and Release Sources Guide

## Install

```bash
# Linux / macOS / OpenWrt
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh

# Windows PowerShell
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

`JEIKCODE_INSTALL_MODE`: `auto` / `desktop` / `tui` / `cli` / `both`, default `auto`.

## Update Source Environment Variables

| Item | Default URL | Env Variable |
| :--- | :--- | :--- |
| Unified mirror | - | `JEIKCODE_MIRROR` |
| Version manifest | `https://github.com/jeikl/JeikCode/releases/latest/download/latest.json` | `JEIKCODE_UPDATE_MANIFEST_URL` |
| Download base | `https://github.com/jeikl/JeikCode/releases/download` | `JEIKCODE_UPDATE_DOWNLOAD_BASE` |

`JEIKCODE_MIRROR` accepts a proxy prefix, `{url}` template, or `/releases` root mirror. Env variables take precedence over `config.toml`.

## `config.toml` Update Settings

Place at the top level of `~/.jeikcode/config.toml`; call `jeikcode_config(action="reload")` or `/reload` after manual edits:

```toml
update_region = "global"           # "global" or "china"
update_mirror = "https://g.blfrp.cn"
update_custom_mirrors = []
update_manifest_url = "https://github.com/jeikl/JeikCode/releases/latest/download/latest.json"
update_download_base = "https://github.com/jeikl/JeikCode/releases/download"
auto_update = false                # false notifies only, true downloads and stages in background
auto_update_interval_mins = 30     # Check interval, range 5..=1440
```

## Upgrade & Maintenance Commands

`/update` and `/upgrade` in TUI match the CLI:

```bash
# In-place upgrade
jeikcode update
jeikcode up main
jeikcode up beta

# Silent upgrade
jeikcode update -y
jeikcode upgrade --yes

# List and install specific version
jeikcode list main
jeikcode list beta
jeikcode down main <version>
jeikcode down beta <version>

# Manage update sources and rollback
jeikcode update set <URL>
jeikcode update get
jeikcode update reset
jeikcode update rollback
```

## Service Listening & Auto-Start

```bash
jeikcode --host 0.0.0.0 --port 13457
```

Interactive terminals offer startup service registration: systemd on Linux, procd on OpenWrt / iStoreOS, launchd on macOS, and user Run registry on Windows. Port and token persist in `~/.jeikcode/runtime/webui-listen.json`.
