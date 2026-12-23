# 08 - 安装、自升级与更新源配置指南 (Updates & Releases)

---

## 1. 一键安装与默认更新源

JeikCode 默认直接从 GitHub 官方仓库拉取安装与更新产物，并支持通过统一镜像覆盖安装、更新产物与更新元数据（含版本列表、更新公告与通知公告）：

### 快速安装（自动检测架构与桌面端/TUI 引导）

```bash
# Linux / macOS / OpenWrt
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh

# Windows (PowerShell)
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

- 安装模式变量：`JEIKCODE_INSTALL_MODE=auto|desktop|tui|cli|both`（默认 `auto`）。

### 更新源与环境变量覆盖

| 配置项 | 默认官方源 | 环境变量覆盖 | 说明 |
| :--- | :--- | :--- | :--- |
| **统一镜像 (Mirror)** | - | `JEIKCODE_MIRROR` | 统一覆盖清单、下载、版本列表、更新公告、通知公告与 CLI/TUI 更新请求（支持代理前缀、`{url}` 模板或自建 `/releases` 根镜像）。 |
| **版本清单 (Manifest)** | `https://github.com/jeikl/JeikCode/releases/latest/download/latest.json` | `JEIKCODE_UPDATE_MANIFEST_URL` | 包含各平台版本号、SHA256 与文件大小。 |
| **下载基址 (Download Base)** | `https://github.com/jeikl/JeikCode/releases/download` | `JEIKCODE_UPDATE_DOWNLOAD_BASE` | 自动拼接 `/{version}/{asset_name}` 下载二进制。 |
| **官方代码仓** | `https://github.com/jeikl/JeikCode` | - | 官方源码与 GitHub Releases 源。 |

---

## 2. 在 `config.toml` 中持久化更新源

在 `~/.jeikcode/config.toml` 顶层配置：

```toml
# ==============================================================================
# 自升级与更新源配置
# ==============================================================================

# 下载源区域："global"（全球直连）或 "china"（中国大陆镜像）
update_region = "global"

# 中国大陆镜像基础地址（当 update_region = "china" 时生效）
update_mirror = "https://g.blfrp.cn"

# 自定义镜像地址列表（可选，通过镜像脚本安装或界面添加时自动写入）
update_custom_mirrors = []

# 自定义版本清单地址
update_manifest_url = "https://github.com/jeikl/JeikCode/releases/latest/download/latest.json"

# 自定义下载基址
update_download_base = "https://github.com/jeikl/JeikCode/releases/download"

# 是否在后台自动检测并下载更新（默认 false）
auto_update = false

# 自动检测间隔（分钟，默认 30，范围 5..=1440）
auto_update_interval_mins = 30
```

- **参数差异**：`auto_update = false` 时启动仅静默比对版本并在终端/界面提示，绝不自动下载覆盖；设为 `true` 时后台按间隔自动下载新版本并暂存。
- **镜像统一生效**：当 `update_region = "china"` 或设置 `JEIKCODE_MIRROR` 时，WebUI 右上角更新、更新公告、通知公告、`jeikcode list/up/down` 与 TUI `/update` 均优先使用该镜像，失败时自动回退 GitHub。

---

## 3. 升级与版本维护命令 (`/update` / `/upgrade`)

在 TUI 中输入 `/update` 或 `/upgrade` 与终端 CLI 等价（WebUI 通过顶部更新弹窗与配置同步向导完成）：

```bash
# 交互式就地升级（update / upgrade / up 等价；支持指定通道）
jeikcode update
jeikcode up main
jeikcode up beta

# 全自动静默升级：应用默认推荐更新，保留现有 prompts/order.json、mcp.json、skills 与 user-wrap.md
jeikcode update -y
jeikcode upgrade --yes

# 列出历史版本（正式版 / 预览版）与安装指定版本（含降级）
jeikcode list main
jeikcode list beta
jeikcode down main <版本号>
jeikcode down beta <版本号>

# 更新源管理与快速回退（与 .bak 交换）
jeikcode update set <镜像或仓库URL>
jeikcode update get
jeikcode update reset
jeikcode update rollback
```

---

## 4. 服务监听与自启配置

```bash
# 启动 Web 服务；在交互式终端中会询问是否登记为系统服务（开机自启）
jeikcode --host 0.0.0.0 --port 13457
```

- **Linux**：生成并注册为 systemd 服务。
- **OpenWrt / iStoreOS 等**：生成 procd 服务（`/etc/init.d/jeikcode-*`）。
- **macOS**：注册为 launchd 服务。
- **Windows**：写入注册表当前用户启动项。
- 非交互环境跳过服务注册向导；端口与 Token 配置持久化于 `~/.jeikcode/runtime/webui-listen.json`。

仅支持发布清单中提供的目标平台与架构（Windows / macOS / Linux 的 x64 与 arm64）。

---

> 环境变量优先级最高并即刻生效；`jeikcode update set <URL>` 立即写入 `config.toml`，手改 `config.toml` 后调用 `jeikcode_config(action="reload")` 或输入 `/reload` 生效（详情见 `00`）。
