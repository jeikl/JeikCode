# 08 - 安装、升级与更新源配置指南

## 安装

```bash
# Linux / macOS / OpenWrt
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh

# Windows PowerShell
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

`JEIKCODE_INSTALL_MODE` 可选 `auto` / `desktop` / `tui` / `cli` / `both`，默认 `auto`。

## 更新源环境变量

| 配置项 | 默认地址 | 环境变量 |
| :--- | :--- | :--- |
| 统一镜像 | - | `JEIKCODE_MIRROR` |
| 版本清单 | `https://github.com/jeikl/JeikCode/releases/latest/download/latest.json` | `JEIKCODE_UPDATE_MANIFEST_URL` |
| 下载基址 | `https://github.com/jeikl/JeikCode/releases/download` | `JEIKCODE_UPDATE_DOWNLOAD_BASE` |

`JEIKCODE_MIRROR` 支持代理前缀、`{url}` 模板或自建 `/releases` 根镜像。环境变量优先于 `config.toml`。

## `config.toml` 更新配置

写在 `~/.jeikcode/config.toml` 顶层；手改后调用 `jeikcode_config(action="reload")` 或 `/reload`：

```toml
update_region = "global"           # "global" 或 "china"
update_mirror = "https://g.blfrp.cn"
update_custom_mirrors = []
update_manifest_url = "https://github.com/jeikl/JeikCode/releases/latest/download/latest.json"
update_download_base = "https://github.com/jeikl/JeikCode/releases/download"
auto_update = false                # false 仅提示，true 后台下载并暂存
auto_update_interval_mins = 30     # 检测间隔，范围 5..=1440
```

## 升级与维护命令

TUI 中 `/update`、`/upgrade` 与 CLI 等价：

```bash
# 就地升级
jeikcode update
jeikcode up main
jeikcode up beta

# 静默升级
jeikcode update -y
jeikcode upgrade --yes

# 列出与指定版本
jeikcode list main
jeikcode list beta
jeikcode down main <版本号>
jeikcode down beta <版本号>

# 更新源管理与回退
jeikcode update set <URL>
jeikcode update get
jeikcode update reset
jeikcode update rollback
```

## 服务监听与自启

```bash
jeikcode --host 0.0.0.0 --port 13457
```

交互终端中可按平台注册为开机自启服务：Linux 用 systemd，OpenWrt / iStoreOS 用 procd，macOS 用 launchd，Windows 写入用户启动项。端口与 Token 保存在 `~/.jeikcode/runtime/webui-listen.json`。
