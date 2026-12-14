<div align="center">
  <img src="./assets/jeikcode-logo.svg" alt="JeikCode Logo" width="120" />
  <h1>JeikCode: 原生程式碼圖譜 · 極致快取 · 跨平台全功能 Agent（TUI / WebUI / 桌面）</h1>
  <p><strong>原生程式碼圖譜 · 98–99% 極致快取 · 跨平台全功能 Agent (TUI / WebUI / Desktop) · 開源極速自癒</strong></p>
  <p>
    <em>專為大型複雜工程打造的新一代自主程式設計智慧體，告別可設定性差、上下文臃腫、工具報錯與快取雪崩。</em>
  </p>
  <p>
    <a href="./README.md"><strong>English (Default)</strong></a> · <a href="./README.zh-CN.md"><strong>简体中文</strong></a> · <strong>繁體中文</strong> · <a href="./README.ja.md"><strong>日本語</strong></a> · <a href="./README.ko.md"><strong>한국어</strong></a> · <a href="./README.ru.md"><strong>Русский</strong></a> · <a href="./README.fr.md"><strong>Français</strong></a> · <a href="./README.es.md"><strong>Español</strong></a> · <a href="./README.de.md"><strong>Deutsch</strong></a> · <a href="./README.ar.md"><strong>العربية</strong></a> · <a href="./README.vi.md"><strong>Tiếng Việt</strong></a>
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
  <p>⭐ <a href="https://jeikcode.top"><strong>官方網站與使用教學</strong></a></p>
</div>

---

## ✨ 核心亮點

JeikCode 是一款基於 Rust 的 AI 程式設計智慧體，面向真實程式碼倉庫。它將自然語言程式碼圖譜、穩定提示詞快取和可訂製工具系統整合在終端、桌面與 WebUI 中。

- **CodeExplore**：用自然語言查找符號、呼叫鏈和模組依賴。
- **穩定快取**：保持提示詞前綴穩定，降低首字延遲與 Token 成本。
- **極簡工具**：減少重複勞動和可避免的工具報錯。
- **跨平台與自由**：同一 Agent 執行在 TUI、WebUI、桌面端和無頭伺服器上，提示詞、工具、MCP 與 Skills 均可自訂。

<p align="center">
  <img src="./assets/jeikcode-desktop.png" width="900" alt="JeikCode 桌面端工作區" />
</p>

## 🚀 安裝與起步 (Installation)

[👉 **中國大陸點擊此處下載（前往官網鏡像加速頁）**](https://jeikcode.top)

### 1. 一鍵安裝與 AI 幫我裝（首選推薦）

**AI 幫我裝（複製下方提示詞給你的 AI 助手）**

```text
幫使用者安裝 JeikCode，不確定的時候根據使用者的系統架構詢問安裝桌面端+TUI還是僅TUI，並給出你的建議：https://jeikcode.top/zh-TW/guide/installation.html
```

**一鍵安裝（自動安裝桌面端 + TUI）**

```bash
# Linux / macOS / OpenWrt
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh
```

```powershell
# Windows (PowerShell)
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

> 無頭裝置（盒子、NAS、軟路由）只需要 CLI 二進位；更多鏡像與安裝方式見 [完整安裝指南](https://jeikcode.top/zh-TW/guide/installation)。

### 2. 手動安裝桌面端安裝包

開箱即用的跨平台桌面應用（內嵌 WebUI，並自動將 `jeikcode` CLI 寫入系統路徑）：

| 作業系統 / 晶片架構 | 桌面端安裝包 | 說明 |
| :--- | :--- | :--- |
| **Windows** (64-bit) | [📥 **下載 Windows 安裝程式 (.exe)**](https://github.com/jeikl/JeikCode/releases/latest) | 圖形化安裝精靈 |
| **macOS** (Apple Silicon / Intel) | [🍏 **下載 macOS 安裝包 (.dmg)**](https://github.com/jeikl/JeikCode/releases/latest) | 支援 Apple 電腦 |
| **Linux** (x64：Debian / Ubuntu / 通用) | [🐧 **下載 Linux 安裝包 (.deb / .AppImage)**](https://github.com/jeikl/JeikCode/releases/latest) | 通用獨立執行包 |

> 🍎 **macOS 提示「已損壞，無法開啟」的解決方法**：
> 將應用拖入 `/Applications`（應用程式）資料夾後，開啟終端機執行：
> `xattr -cr "/Applications/JeikCode Desktop.app"` 即可正常使用。

---

## 🖼️ 產品預覽

### CodeExplore

在 WebUI 中直接輸入 `/init` 即可為目前工作區建構程式碼圖譜。

<p align="center">
  <img src="./assets/jeikcode-codegraph.png" width="900" alt="在 WebUI 中建構程式碼圖譜" />
</p>

### 快取效率

每次請求結束後，直接查看 Token 與快取用量。

<p align="center">
  <img src="./assets/jeikcode-cache.png" width="900" alt="JeikCode 快取命中統計" />
</p>

---

## 💡 快速上手 (Quick Start)

進入任意程式碼工程目錄直接啟動：

```bash
cd /path/to/your/project
jeikcode
```

常用 CLI 選項：
```bash
# 指定工程目錄啟動
jeikcode -C /path/to/project

# 啟動並在瀏覽器開啟現代 WebUI 介面
jeikcode webui

# 持續對話，恢復上一輪工作階段
jeikcode -c

# 無頭自動化批次執行任務（適合 CI/CD 與腳本排障）
jeikcode -p "Investigate and fix OAuth callback 404 issue"

# 一鍵平滑升級至最新版本
jeikcode update
```

---

## 📝 更新日誌 (Changelog)

> 完整歷史請參閱 [CHANGELOG.md](./CHANGELOG.md) 與 [GitHub Releases](https://github.com/jeikl/JeikCode/releases)。

---

## ☕ 贊助與支持 (Support & Sponsor)

如果您覺得 JeikCode 為您的工程研發帶來了切實的效率提升，歡迎請作者喝一杯咖啡，支持專案的持續演進與開源建設！

<div align="center">
  <img src="./assets/jeikpaypal.jpg" width="220" alt="PayPal Sponsor QR Code" style="border-radius: 8px; box-shadow: 0 4px 12px rgba(0,0,0,0.15);" />
</div>

---


## 📄 License / 開源授權條款

本專案採用 **JeikCode 商業授權協議**：非商業使用、修改和分發自由；任何商業使用都必須事先取得作者書面授權。詳情請參閱 [LICENSE](./LICENSE)。
