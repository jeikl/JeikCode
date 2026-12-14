<div align="center">
  <img src="./assets/jeikcode-logo.svg" alt="JeikCode Logo" width="120" />
  <h1>JeikCode: Native Code Graph · Extreme KV-Cache · Cross-Platform All-in-One Agent (TUI / WebUI / Desktop)</h1>
  <p><strong>Native Code Graph · 98–99% KV-Cache · Cross-Platform All-in-One Agent (TUI, WebUI, Desktop) · Self-Healing</strong></p>
  <p>
    <em>Next-generation autonomous AI coding agent purpose-built for complex production engineering — eliminating context bloat, broken tool loops, and cache thrashing.</em>
  </p>
  <p>
    <a href="./README.md"><strong>English (Default)</strong></a> · <a href="./README.zh-CN.md"><strong>简体中文</strong></a> · <a href="./README.zh-TW.md"><strong>繁體中文</strong></a> · <a href="./README.ja.md"><strong>日本語</strong></a> · <a href="./README.ko.md"><strong>한국어</strong></a> · <a href="./README.ru.md"><strong>Русский</strong></a> · <a href="./README.fr.md"><strong>Français</strong></a> · <a href="./README.es.md"><strong>Español</strong></a> · <a href="./README.de.md"><strong>Deutsch</strong></a> · <a href="./README.ar.md"><strong>العربية</strong></a> · <a href="./README.vi.md"><strong>Tiếng Việt</strong></a>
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
  <p>⭐ <a href="https://jeikcode.top"><strong>Official Website & Documentation</strong></a></p>
</div>

---

## ✨ Core highlights

JeikCode is a Rust-powered AI coding agent for real repositories. It combines natural-language code graph retrieval, stable prompt caching, and a customizable tool system across terminal, desktop, and WebUI.

- **CodeExplore** — find symbols, call chains, and dependencies in plain language.
- **Stable cache** — keep prompt prefixes stable to reduce latency and token costs.
- **Lean tools** — remove repeated work and avoidable tool errors.
- **Cross-platform control** — use the same agent in TUI, WebUI, desktop, and headless servers, with prompts, tools, MCP, and Skills fully customizable.

<p align="center">
  <img src="./assets/jeikcode-desktop.png" width="900" alt="JeikCode desktop workspace" />
</p>

## 🚀 Installation & Quickstart

[👉 **Mainland China Users: Click here to download (Official Site & Mirrors)**](https://jeikcode.top)

### 1. One-Line Installation & AI-Assisted Setup (Recommended)

**Let AI install it (copy prompt to your AI assistant)**

```text
Help the user install JeikCode. If unsure, check their OS/architecture, ask whether they want Desktop + TUI or TUI only, and give your recommendation: https://jeikcode.top/guide/installation.html
```

**One-Line Installation (Auto-installs Desktop + TUI)**

```bash
# Linux / macOS / OpenWrt
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh
```

```powershell
# Windows (PowerShell)
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

> Headless devices (boxes, NAS, soft routers) only need the CLI binary. See [All Install Options](https://jeikcode.top/guide/installation).

### 2. Manual Desktop Application Installation

Out-of-the-box cross-platform desktop application with embedded WebUI and automatic CLI PATH integration:

| OS / Architecture | Installer | Description |
| :--- | :--- | :--- |
| **Windows** (64-bit) | [📥 **Download Windows Installer (.exe)**](https://github.com/jeikl/JeikCode/releases/latest) | Graphical setup wizard |
| **macOS** (Apple Silicon / Intel) | [🍏 **Download macOS Installer (.dmg)**](https://github.com/jeikl/JeikCode/releases/latest) | Supports Apple Mac |
| **Linux** (x64: Debian / Ubuntu / Universal) | [🐧 **Download Linux Package (.deb / .AppImage)**](https://github.com/jeikl/JeikCode/releases/latest) | Standalone portable executable |

> 🍎 **macOS: Fix for "JeikCode Desktop.app is damaged and cannot be opened"**:  
> Drag the app into `/Applications`, then open Terminal and run:  
> `xattr -cr "/Applications/JeikCode Desktop.app"`

---

## 🖼️ Product preview

### CodeExplore

Build the code graph directly from WebUI with `/init`.

<p align="center">
  <img src="./assets/jeikcode-codegraph.png" width="900" alt="Build a code graph from WebUI" />
</p>

### Cache efficiency

Inspect token and cache usage after each request.

<p align="center">
  <img src="./assets/jeikcode-cache.png" width="900" alt="JeikCode cache hit statistics" />
</p>

---

## 💡 Quick Start

Navigate to any codebase directory and start:

```bash
cd /path/to/your/project
jeikcode
```

Common CLI commands:
```bash
# Start in a specific project directory
jeikcode -C /path/to/project

# Launch and open the browser WebUI
jeikcode webui

# Continue / resume previous conversation session
jeikcode -c

# Headless autonomous task execution (ideal for CI/CD and scripts)
jeikcode -p "Investigate and fix OAuth callback 404 issue"

# One-click seamless upgrade to latest version
jeikcode update
```

---

## 📝 Changelog

> For the full release history, see [CHANGELOG.md](./CHANGELOG.md) and [GitHub Releases](https://github.com/jeikl/JeikCode/releases).

---

## ☕ Support & Sponsor

If you find JeikCode valuable for your software engineering workflow, feel free to support the ongoing development and open-source maintenance!

<div align="center">
  <img src="./assets/jeikpaypal.jpg" width="220" alt="PayPal Sponsor QR Code" style="border-radius: 8px; box-shadow: 0 4px 12px rgba(0,0,0,0.15);" />
</div>

---


## 📄 License

This project uses the **JeikCode Commercial Authorization License**. Non-commercial use, modification, and distribution are free. Any commercial use requires prior written authorization from the author. See [LICENSE](./LICENSE).
