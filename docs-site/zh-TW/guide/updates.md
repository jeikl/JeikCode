# 更新與解除安裝

桌面應用程式、從其他機器開啟的瀏覽器，以及無頭 CLI 皆支援多版本更新與回退。Windows、macOS 與 Linux 使用相同的指令。提示訊息會跟隨 JeikCode 介面語言（簡體中文、英文與越南文）。

## 桌面端與 WebUI

開啟右上角的更新面板，選擇**正式版（Stable）**或**預覽版（Preview）**，檢視版本說明後安裝。桌面應用程式還提供兩種更新模式：

- **快速核心熱更新**：僅替換核心服務與 UI；
- **完整桌面端更新**：下載並安裝完整的桌面端套件，同時更新外殼與核心。

更新完成後頁面會自動重新載入。連接到同一服務的手機、另一台電腦或任何其他瀏覽器，都能以相同方式進行更新與回退。

### 下載來源、鏡像持久化與停止更新

- **下載來源切換與測速**：在更新視窗中可直接切換**全球**與**中國大陸**下載來源，對內建鏡像（`https://v4.gh-proxy.org` 首選、`https://gh-proxy.org`、`https://v6.gh-proxy.org`、`https://g.blfrp.cn`）與自訂鏡像自動測速並持久記憶。
- **公告與下載分流**：版本號與更新公告持續從官方介面 `https://jeikcode.top/api/releases` 取得；清單與安裝包下載則優先使用所選鏡像並在失敗時自動回退 GitHub。
- **停止更新**：下載過程中（包含停留在 0%）可隨時點擊**停止更新**，立即中止傳輸、清理不完整暫存檔案並恢復切換下載來源。
- **安裝後自動寫入設定**：使用 `-Mirror`、`--mirror` 或 `JEIKCODE_MIRROR` 透過鏡像安裝時，指令碼會自動在 `~/.jeikcode/config.toml` 頂層寫入 `update_region`、`update_mirror` 與 `update_custom_mirrors`，WebUI、桌面版、TUI（`/update`）與 CLI（`up`、`down`、`update`）統一共用。

## 命令列

在無頭伺服器上執行以下指令即可，無需桌面視窗。加上 `-y` 可略過確認提示直接套用設定變更。

### 列出已發布版本

```bash
jeikcode list
jeikcode list main
jeikcode list beta
```

`list` 與 `list main` 會顯示正式版發行。`list beta` 會顯示預覽版發行。最新版本會標示為 `latest`，目前正在執行的版本會標示為 `current`。

### 升級至較新版本

```bash
jeikcode up
jeikcode up main
jeikcode up main vX.Y.Z
jeikcode up beta
jeikcode up beta vX.Y.Z-beta.N
jeikcode upgrade --beta -y
```

`up`、`update` 與 `upgrade` 為相同指令。未指定通道時會安裝最新正式版。`up main` 會安裝最新正式版；後方接版本號則安裝該指定正式版。`up beta` 會安裝最新預覽版；後方接版本號則安裝該指定預覽版。`--main` 與 `--beta` 也可用於 `upgrade` 之後。

若目標版本並未比目前執行的版本更新，指令會提示改用 `down`。

### 安裝指定版本或較舊版本

```bash
jeikcode down main vX.Y.Z
jeikcode down beta vX.Y.Z-beta.N
```

`down` 與 `downgrade` 為相同指令。必須同時指定通道與版本號。

### 還原為磁碟上的上一版執行檔

```bash
jeikcode rollback
```

這會將正在執行的程式與磁碟上保留的前一版備份對調，無需重新下載。`jeikcode up rollback` 的作用相同。

## 解除安裝

```bash
jeikcode uninstall
jeikcode uninstall simple
jeikcode uninstall all
```

- `jeikcode uninstall` 會引導完成移除流程，並詢問是否保留使用者設定。程式本體與其 PATH 項目一律會被移除。
- `jeikcode uninstall simple` 僅移除程式與其 PATH 項目，保留使用者設定。過程中不會提出任何詢問，適合由指令碼與 Agent 執行。
- `jeikcode uninstall all` 會移除程式、PATH 項目以及所有使用者設定。過程中不會提出任何詢問，適合由指令碼與 Agent 執行。

使用者設定位於家目錄下的 `.jeikcode`（Unix 系統為 `~/.jeikcode`）。若設定了 `JEIKCODE_HOME`，則改用該目錄。`simple` 與 `all` 會在移除程式前先停止其他正在執行的 JeikCode 處理程序。
