# 快速安裝（一鍵腳本、桌面端、單檔）

JeikCode 基於同一套 Rust 核心，提供兩種交付形態：

- **無頭 / TUI（Headless）**——單個自包含的 `jeikcode` 二進位檔，內建 WebUI、HTTP API、系統服務註冊與自更新器，適合伺服器、NAS、OpenWrt 軟路由、盒子與 CI。
- **桌面端（Desktop）**——面向圖形化機器的 Tauri 外殼，開啟同一個 WebUI，並將 `jeikcode` CLI/TUI 寫入 `PATH`。

## 一鍵安裝（推薦：自動安裝桌面端 + TUI）

一鍵安裝腳本會自動偵測作業系統與 CPU 架構，校驗 SHA256 與檔案大小，並依平台引導安裝桌面端或 TUI。可依網路環境選擇原生 GitHub 腳本或自訂鏡像：

### 1. 原生 GitHub 安裝腳本

<ChinaMirrorBanner />

**Linux / macOS / OpenWrt（Terminal / Shell）**

```bash
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh
```

**Windows（PowerShell）**

```powershell
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

**非互動式安裝（適合 Agent / CI）**

```bash
# Linux / macOS / OpenWrt：-y 依平台預設安裝，-n 僅安裝 TUI
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh -s -- -y
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh -s -- -n
```

```powershell
# Windows (PowerShell)：-y 安裝桌面端，-n 僅安裝 TUI
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1))) -y
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1))) -n
```

### 2. 自訂鏡像設定

只需設定 `JEIKCODE_MIRROR`（自動相容 GitHub 代理前綴、`{url}` 範本或自建 Releases 鏡像）：

**Linux / macOS / OpenWrt（Terminal / Shell）**

```bash
# 使用 GitHub 代理前綴（例如 v4.gh-proxy.org）
curl -fsSL https://v4.gh-proxy.org/https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | JEIKCODE_MIRROR=https://v4.gh-proxy.org sh

# 或使用自訂 Releases 根鏡像
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | JEIKCODE_MIRROR=https://your-mirror.example.com/releases sh
```

**Windows（PowerShell）**

```powershell
# 使用 GitHub 代理前綴（例如 v4.gh-proxy.org）
$env:JEIKCODE_MIRROR="https://v4.gh-proxy.org"; irm https://v4.gh-proxy.org/https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex

# 或使用自訂 Releases 根鏡像
$env:JEIKCODE_MIRROR="https://your-mirror.example.com/releases"; irm https://raw.githubusercontent.com/jeikCode/JeikCode/main/scripts/install.ps1 | iex
```

#### 中國大陸推薦鏡像

<InstallMirrorPresets>

| 鏡像網址 | 說明 |
|---|---|
| `https://v4.gh-proxy.org` | 首選 |
| `https://gh-proxy.org` | 備用鏡像 |
| `https://v6.gh-proxy.org` | 備用鏡像 |
| `https://g.blfrp.cn` | 備用鏡像 |

</InstallMirrorPresets>

## 手動安裝桌面端

如果你希望手動下載並安裝 **Windows、macOS 或 Linux** 桌面端圖形安裝包，可前往 GitHub Releases 頁面取得：

[手動下載 JeikCode 桌面端安裝包](https://github.com/jeikl/JeikCode/releases/latest)

> macOS 瀏覽器手動下載提示：若開啟時提示「已損壞，無法開啟」，請將應用程式拖入 `/Applications` 後執行 `xattr -cr "/Applications/JeikCode Desktop.app"`。使用上方一鍵安裝腳本會自動處理，無需手動執行此指令。

## 獨立單檔與原始碼編譯

Release 資產是**每個目標一個可執行檔**（Windows 為 `.exe`，不打包壓縮）。從 [GitHub Releases](https://github.com/jeikl/JeikCode/releases) 下載後賦予執行權限並放入 `PATH` 即可。

原始碼編譯（Rust 1.93+，由 `rust-toolchain.toml` 固定）：

```bash
git clone https://github.com/jeikl/JeikCode.git
cd JeikCode
cd webui && npm run build && cd ..
cargo install --path crates/jeikcode-cli --bin jeikcode --locked
```
