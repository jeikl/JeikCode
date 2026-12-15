# 快速安装（一键脚本、桌面端、单文件）

JeikCode 基于同一套 Rust 核心，提供两种交付形态：

- **无头 / TUI（Headless）**——单个自包含的 `jeikcode` 二进制，内置 WebUI、HTTP API、系统服务注册与自更新器，适合服务器、NAS、OpenWrt 软路由、盒子与 CI。
- **桌面端（Desktop）**——面向图形化机器的 Tauri 外壳，打开同一个 WebUI，并把 `jeikcode` CLI/TUI 写入 `PATH`。

## 一键安装（推荐：自动安装桌面端 + TUI）

一键安装脚本会自动检测操作系统与 CPU 架构，校验 SHA256 与文件大小，并按平台引导安装桌面端或 TUI。可根据网络环境选择原生 GitHub 脚本或自定义镜像：

### 1. 原生 GitHub 安装脚本

<ChinaMirrorBanner />

**Linux / macOS / OpenWrt（Terminal / Shell）**

```bash
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh
```

**Windows（PowerShell）**

```powershell
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

**非交互式安装（适合 Agent / CI）**

```bash
# Linux / macOS / OpenWrt：-y 按平台默认安装，-n 仅安装 TUI
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh -s -- -y
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh -s -- -n
```

```powershell
# Windows (PowerShell)：-y 安装桌面端，-n 仅安装 TUI
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1))) -y
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1))) -n
```

### 2. 自定义配置镜像

只需设置 `JEIKCODE_MIRROR`（自动兼容 GitHub 代理前缀、`{url}` 模板或自建 Releases 镜像）：

**Linux / macOS / OpenWrt（Terminal / Shell）**

```bash
# 使用 GitHub 代理前缀（例如 v4.gh-proxy.org）
curl -fsSL https://v4.gh-proxy.org/https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | JEIKCODE_MIRROR=https://v4.gh-proxy.org sh

# 或使用自定义 Releases 根镜像
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | JEIKCODE_MIRROR=https://your-mirror.example.com/releases sh
```

**Windows（PowerShell）**

```powershell
# 使用 GitHub 代理前缀（例如 v4.gh-proxy.org）
$env:JEIKCODE_MIRROR="https://v4.gh-proxy.org"; irm https://v4.gh-proxy.org/https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex

# 或使用自定义 Releases 根镜像
$env:JEIKCODE_MIRROR="https://your-mirror.example.com/releases"; irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

#### 中国大陆推荐镜像

<InstallMirrorPresets>

| 镜像地址 | 说明 |
|---|---|
| `https://v4.gh-proxy.org` | 首选 |
| `https://gh-proxy.org` | 备用镜像 |
| `https://v6.gh-proxy.org` | 备用镜像 |
| `https://g.blfrp.cn` | 备用镜像 |

</InstallMirrorPresets>

## 手动安装桌面端

如果你希望手动下载并安装 **Windows、macOS 或 Linux** 桌面端图形安装包，可前往 GitHub Releases 页面获取：

[手动下载 JeikCode 桌面端安装包](https://github.com/jeikl/JeikCode/releases/latest)

> macOS 浏览器手动下载提示：若打开时提示“已损坏，无法打开”，请将应用拖入 `/Applications` 后执行 `xattr -cr "/Applications/JeikCode Desktop.app"`。使用上方一键安装脚本会自动处理，无需手动执行此命令。

## 独立单文件与源码编译

Release 资产是**每个目标一个可执行文件**（Windows 为 `.exe`，不打包压缩）。从 [GitHub Releases](https://github.com/jeikl/JeikCode/releases) 下载后赋予执行权限并放入 `PATH` 即可。

源码编译（Rust 1.93+，由 `rust-toolchain.toml` 固定）：

```bash
git clone https://github.com/jeikl/JeikCode.git
cd JeikCode
cd webui && npm run build && cd ..
cargo install --path crates/jeikcode-cli --bin jeikcode --locked
```
