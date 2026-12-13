# 快速安裝（終端機、桌面端、單檔）

JeikCode 基於同一套 Rust 核心提供兩種交付形態：

- **無頭（Headless）** —— 單一自包含的 `jeikcode` 二進位檔，內建 WebUI、HTTP API、系統服務註冊與自我更新程式。這也是電視盒、NAS、伺服器與 CI 環境的最佳選擇。
- **桌面端（Desktop）** —— 面向圖形介面機器的 Tauri 外殼，開啟同一份 WebUI 並將 CLI 加入 `PATH`。

## 桌面端下載

桌面應用程式支援 **Windows、macOS 與 Linux**。

[下載 JeikCode 桌面端安裝程式](https://github.com/jeikl/JeikCode/releases/latest)

> macOS 顯示「檔案已損毀」修復方式：將應用程式拖曳至 `/Applications`，接著執行 `xattr -cr "/Applications/JeikCode Desktop.app"`。

## 終端機命令列模式（Terminal / TUI）

核心引擎以 Rust 編寫，支援 x64 / ARM64 架構下的 Linux、macOS、Windows 與 OpenWrt：

```bash [Linux / macOS / OpenWrt]
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh
```

```powershell [Windows (PowerShell)]
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

安裝程式會自動偵測作業系統與 CPU 架構、讀取發布清單、校驗 SHA256 與檔案大小，並安裝單一二進位執行檔。

## 獨立二進位檔與原始碼建置

Release 資產為**每個目標一個可執行檔**（Windows 為 `.exe`，不另行壓縮打包）。請從 [GitHub Releases](https://github.com/jeikl/JeikCode/releases) 下載、賦予執行權限並放入 `PATH`。

從原始碼建置（Rust 1.93+，由 `rust-toolchain.toml` 鎖定版本）：

```bash
git clone https://github.com/jeikl/JeikCode.git
cd JeikCode
cd webui && npm run build && cd ..
cargo install --path crates/jeikcode-cli --bin jeikcode --locked
```
