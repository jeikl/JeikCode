<div align="center">
  <img src="./assets/jeikcode-logo.svg" alt="JeikCode Logo" width="120" />
  <h1>JeikCode: 原生代码图谱 · 极致缓存 · 跨平台全能型 Agent（TUI / WebUI / 桌面）</h1>
  <p><strong>原生代码图谱 · 98–99% 极致缓存 · 跨平台全能型 Agent (TUI / WebUI / Desktop) · 自主开源 · 极速自愈</strong></p>
  <p>
    <em>专为大型复杂工程打造的新一代自主编程智能体，告别可配置性差、上下文臃肿、工具报错与缓存雪崩。</em>
  </p>
  <p>
    <a href="./README.md"><strong>English (Default)</strong></a> · <strong>简体中文</strong> · <a href="./README.zh-TW.md"><strong>繁體中文</strong></a> · <a href="./README.ja.md"><strong>日本語</strong></a> · <a href="./README.ko.md"><strong>한국어</strong></a> · <a href="./README.ru.md"><strong>Русский</strong></a> · <a href="./README.fr.md"><strong>Français</strong></a> · <a href="./README.es.md"><strong>Español</strong></a> · <a href="./README.de.md"><strong>Deutsch</strong></a> · <a href="./README.ar.md"><strong>العربية</strong></a> · <a href="./README.vi.md"><strong>Tiếng Việt</strong></a>
  </p>
  <p>
    <a href="https://github.com/jeikl/JeikCode/releases" target="_blank">
      <img src="https://img.shields.io/github/v/release/jeikl/JeikCode?color=blue&label=version" alt="version">
    </a>
    <img src="https://img.shields.io/badge/rust-1.93%2B-orange.svg" alt="rust">
    <img src="https://img.shields.io/badge/license-Commercial%20Use%20Requires%20Authorization-blue.svg" alt="license">
    <img src="https://img.shields.io/badge/platform-macOS%20%7C%20Linux%20%7C%20Windows-lightgrey.svg" alt="platform">
    <a href="https://github.com/jeikl/JeikCode" target="_blank">
      <img src="https://img.shields.io/github/stars/jeikl/JeikCode?style=social" alt="GitHub Stars"/>
    </a>
  </p>
  <p>⭐ <a href="https://jeikcode.top"><strong>官方网站与使用教程</strong></a></p>
</div>

---

## ✨ 核心亮点

JeikCode 是一款基于 Rust 的 AI 编程智能体，面向真实代码仓库。它将自然语言代码图谱、稳定提示词缓存和可定制工具系统整合在终端、桌面与 WebUI 中。

- **CodeExplore**：用自然语言查找符号、调用链和模块依赖。
- **稳定缓存**：保持提示词前缀稳定，降低首字延迟与 Token 成本。
- **极简工具**：减少重复劳动和可避免的工具报错。
- **跨平台与自由**：同一 Agent 运行在 TUI、WebUI、桌面端和无头服务器上，提示词、工具、MCP 与 Skills 均可自定义。

<p align="center">
  <img src="./assets/jeikcode-desktop.png" width="900" alt="JeikCode 桌面端工作区" />
</p>

## 🚀 安装与起步 (Installation)

[👉 **中国大陆点击此处下载（前往官网镜像加速页）**](https://jeikcode.top)

### 1. 一键安装与 AI 帮我装（首选推荐）

**AI 帮我装（复制下方提示词发给你的 AI 助手）**

```text
帮用户安装 JeikCode，不确定的时候根据用户的系统架构询问用户安装桌面端+TUI还是仅TUI，并给出你的建议：https://jeikcode.top/zh/guide/installation.html
```

**一键安装（自动安装桌面端 + TUI）**

```bash
# Linux / macOS / OpenWrt
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh
```

```powershell
# Windows (PowerShell)
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

> 无头设备（盒子、NAS、软路由）只需要 CLI 二进制；更多镜像与安装方式见 [完整安装指南](https://jeikcode.top/zh/guide/installation)。

### 2. 手动安装桌面端安装包

开箱即用的跨平台桌面应用（内嵌 WebUI，并自动将 `jeikcode` CLI 写入系统路径）：

| 操作系统 / 芯片架构 | 桌面端安装包 | 说明 |
| :--- | :--- | :--- |
| **Windows** (64-bit) | [📥 **下载 Windows 安装程序 (.exe)**](https://github.com/jeikl/JeikCode/releases/latest) | 带有图形向导安装包 |
| **macOS** (Apple Silicon / Intel) | [🍏 **下载 macOS 安装包 (.dmg)**](https://github.com/jeikl/JeikCode/releases/latest) | 支持 Apple 电脑 |
| **Linux** (x64：Debian / Ubuntu / 通用) | [🐧 **下载 Linux 安装包 (.deb / .AppImage)**](https://github.com/jeikl/JeikCode/releases/latest) | 通用独立运行包 |

> 🍎 **macOS 提示“已损坏，无法打开”的解决方法**：  
> 将应用拖入 `/Applications`（应用程序）文件夹后，打开终端运行：  
> `xattr -cr "/Applications/JeikCode Desktop.app"` 即可正常使用。

---

## 🖼️ 产品预览

### CodeExplore

在 WebUI 中直接输入 `/init` 即可为当前工作区构建代码图谱。

<p align="center">
  <img src="./assets/jeikcode-codegraph.png" width="900" alt="在 WebUI 中构建代码图谱" />
</p>

### 缓存效率

每次请求结束后，直接查看 Token 与缓存用量。

<p align="center">
  <img src="./assets/jeikcode-cache.png" width="900" alt="JeikCode 缓存命中统计" />
</p>

---

## 💡 快速上手 (Quick Start)

进入任意代码工程目录直接启动：

```bash
cd /path/to/your/project
jeikcode
```

常用 CLI 选项：
```bash
# 指定工程目录启动
jeikcode -C /path/to/project

# 启动并在浏览器打开现代 WebUI 界面
jeikcode webui

# 持续对话，恢复上一轮会话
jeikcode -c

# 无头自动化批量执行任务（适合 CI/CD 与脚本排障）
jeikcode -p "排查并修复 OAuth 回调 404 错误"

# 一键平滑升级至最新版本
jeikcode update
```

---

## 📝 更新日志 (Changelog)

> 完整历史请参阅 [CHANGELOG.md](./CHANGELOG.md) 与 [GitHub Releases](https://github.com/jeikl/JeikCode/releases)。

---

## ☕ 赞助与支持 (Support & Sponsor)

如果您觉得 JeikCode 为您的工程研发带来了切实的效率提升，欢迎请作者喝一杯咖啡，支持项目的持续演进与开源建设！

<div align="center">
  <img src="./assets/jeikpaypal.jpg" width="220" alt="PayPal Sponsor QR Code" style="border-radius: 8px; box-shadow: 0 4px 12px rgba(0,0,0,0.15);" />
</div>

---


## 📄 License / 开源许可证

本项目采用 **JeikCode 商业授权协议**：非商业使用、修改和分发自由；任何商业使用必须事先获得作者书面授权。详见 [LICENSE](./LICENSE)。
