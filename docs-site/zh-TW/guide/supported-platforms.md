# 支援的平台

JeikCode 基於同一套 Rust 核心提供兩種交付形態：

- **無頭（Headless）** —— 單一自包含的 `jeikcode` 二進位執行檔。內建 WebUI、HTTP API、系統服務安裝程式（`systemd` / `procd` / `launchd` / Windows 登入工作）與自我更新程式，無需 Node.js、WebView 或桌面執行環境。
- **桌面端（Desktop）** —— 輕量 Tauri 外殼，開啟同一份內建 WebUI 並將同一份 CLI 複製到你的 `PATH`。

本頁為發布流水線實際發布範圍的唯一事實來源。下方表格由 [`scripts/platforms.json`](https://github.com/jeikl/JeikCode/blob/main/scripts/platforms.json) 自動產生，並在 CI 中進行檢查。

---

## 支援策略

- **僅支援 64 位元使用者空間。** 發布的二進位檔鎖定 `x86_64` 與 `aarch64`。目前產物不支援在 64 位元硬體上執行 32 位元使用者空間（`armv8l`）。
- **磁碟空間：** 至少保留 **256 MB 可用空間**，用於二進位執行檔、內建種子快取、SQLite 程式碼索引與工作階段檔案。
- **記憶體：** 二進位檔本身非常精巧；512 MB 記憶體已足夠在小型專案上運行 TUI/常駐程式。CodeGraph 會將工作區符號圖常駐於記憶體中，因此中型儲存庫建議配置 1 GB 以上記憶體，而 Agent 啟動的建置與測試流程也需要額外預留記憶體。
- **驗證優先於單純編譯。** 每個發布產物都會檢查機器類型是否正確；Linux 產物必須為靜態連結且相容於頁面大小；Linux 產物在發布前都會透過原生環境或 QEMU 執行冒煙測試（`--version` + `--host` + `GET /health`）。

---

## 無頭 CLI

<!-- >>> platforms:cli -->
| 無頭二進位檔 | 作業系統 | 架構 | 說明 |
| --- | --- | --- | --- |
| `darwin-arm64` | macOS | ARM64 | Mach-O 單檔 |
| `darwin-x64` | macOS | x64 | Mach-O 單檔 |
| `linux-arm64` | Linux | ARM64 | 靜態 musl 單檔 |
| `linux-x64` | Linux | x64 | 靜態 musl 單檔 |
| `windows-arm64` | Windows | ARM64 | `.exe` 單檔 |
| `windows-x64` | Windows | x64 | `.exe` 單檔 |
<!-- <<< platforms:cli -->

使用官方一鍵指令安裝：

```bash
# Linux / macOS / OpenWrt
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh
```

```powershell
# Windows (PowerShell)
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

啟動無頭伺服器（無需桌面端外殼）：

```bash
jeikcode --host 0.0.0.0 --port 4096 --token sk-your-secret-token
# 或等價寫法：
jeikcode serve --host 0.0.0.0 --port 4096 --token sk-your-secret-token
```

接著開啟 `http://<host>:4096/?token=sk-your-secret-token`。

---

## 桌面端

<!-- >>> platforms:desktop -->
| 桌面安裝包 | 作業系統 | 架構 | 格式 |
| --- | --- | --- | --- |
| `windows-x64` | Windows | x64 | NSIS `.exe` |
| `macos-arm64` | macOS | ARM64 | `.dmg` / `.app` |
| `macos-x64` | macOS | x64 | `.dmg` / `.app` |
| `linux-x64` | Linux | x64 | `.deb` / `.AppImage` |
<!-- <<< platforms:desktop -->

桌面端安裝程式專為圖形介面機器提供。無頭裝置（電視盒、NAS、路由器、CI 執行器）應改用 CLI 二進位檔——Tauri 外殼會額外引入系統 WebView 相依性，且不提供任何無頭能力。

---

## 明確不發布的平台

| 平台 | 狀態 | 原因 |
| --- | --- | --- |
| HarmonyOS / OpenHarmony | 不支援 | 相關支援已移除（不再包含於發布流水線、安裝程式、更新程式與 npm 包裝中）。 |
| 32 位元 ARM（`armv7l` / `armv8l`） | 尚未發布 | 列為未來的 **limited** 目標追蹤：靜態 musl `armv7` 可編譯建置，但不在目前發布清單內。安裝程式會回報明確的 64 位元提示訊息，而不會下載錯誤的二進位檔。 |
| 32 位元 x86（`i386` / `i686`） | 不支援 | 此智慧體沒有具意義的非低階裝置使用族群。 |
| MIPS / MIPSEL | 不支援 | 屬於 Rust tier-3 目標且缺乏預編譯 `std`，不符合發布預算。 |
| 32 位元 Android / Termux | 不支援 | 不建置 Android 產物；請改用 64 位元 Linux 主機。 |

安裝程式與 `jeikcode upgrade` 在這些平台上都會明確失敗（fail closed）並顯示可讀錯誤，絕不會回退下載其他架構的二進位檔。

---

## CI 對各平台的驗證項目

| 產物 | 架構檢查 | 執行時期冒煙測試 |
| --- | --- | --- |
| `linux-x64` | ELF `x86_64`、無 `PT_INTERP`、靜態連結 | `--version` + `--host` + `/health` |
| `linux-arm64` | ELF `aarch64`、靜態連結、`PT_LOAD` 對齊 ≥ 16 KiB | 於 `qemu-aarch64` 下執行 `--version` + `--host` + `/health` |
| `windows-x64` / `windows-arm64` | PE machine `0x8664` / `0xAA64` | 於 `windows-latest`（x64）原生執行 `--version` |
| `darwin-x64` / `darwin-arm64` | Mach-O CPU 類型 | 於 macOS Runner 原生執行 `--version` |
| 無頭 arm64（原始碼建置） | `ubuntu-24.04-arm` 原生建置 | `cargo test --workspace --lib` + `--version` + `--host` + `GET /health` |
| 安裝程式（arm64） | 原生 `linux-arm64` 清單測試夾具 | 於原生 arm64 執行 `scripts/test_installers.py` |

> 無頭冒煙測試是支援與否的驗收標準：僅能編譯通過的建置不被視為受支援平台。
