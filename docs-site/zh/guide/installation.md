# 快速安装（终端、桌面端、单文件）

JeikCode 基于同一套 Rust 核心，提供两种交付形态：

- **无头（Headless）**——单个自包含的 `jeikcode` 二进制，内置 WebUI、HTTP API、系统服务注册与自更新器。盒子、NAS、服务器与 CI 应选这一种。
- **桌面端（Desktop）**——面向图形化机器的 Tauri 外壳，打开同一个 WebUI，并把 CLI 写入 `PATH`。

## 桌面端下载

桌面端支持 **Windows、macOS、Linux**。

[下载 JeikCode 桌面端安装包](https://github.com/jeikl/JeikCode/releases/latest)

> macOS 提示“已损坏，无法打开”：将应用拖入 `/Applications`，然后执行 `xattr -cr "/Applications/JeikCode Desktop.app"`。

## 终端命令行模式（Terminal / TUI）

核心引擎采用 Rust 构建，支持 Linux、macOS、Windows 与 OpenWrt 的 x64 / ARM64 环境：

```bash [Linux / macOS / OpenWrt]
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh
```

```powershell [Windows (PowerShell)]
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

安装器会自动检测操作系统与 CPU 架构，读取发布清单并校验 SHA256 与文件大小，然后安装单个二进制。

## 独立单文件与源码编译

Release 资产是**每个目标一个可执行文件**（Windows 为 `.exe`，不打包压缩）。从 [GitHub Releases](https://github.com/jeikl/JeikCode/releases) 下载后赋予执行权限并放入 `PATH` 即可。

源码编译（Rust 1.93+，由 `rust-toolchain.toml` 固定）：

```bash
git clone https://github.com/jeikl/JeikCode.git
cd JeikCode
cd webui && npm run build && cd ..
cargo install --path crates/jeikcode-cli --bin jeikcode --locked
```
