# Model Context Protocol

JeikCode 原生支援 **Model Context Protocol (MCP)**，可將外部資料庫、第三方 API、瀏覽器自動化、檔案系統與其他工具接入 Agent。

## 1. 設定位置與作用域

MCP 設定分為兩層：

- **全域**：`$JEIKCODE_HOME/mcp.json`，預設為 `~/.jeikcode/mcp.json`；
- **工作區**：若存在 `<workspace>/.jeikcode/mcp.json` 則優先使用，否則使用 `<workspace>/.mcp.json`。

工作區設定適合透過 Git 共享；全域設定則用於個人工具與服務。同名伺服器在工作區層級的定義會覆寫全域定義，而停用狀態則會在兩層之間合併計算。

請透過**系統設定 → MCP & Skills** 並切換 **Global / Workspace** 分別管理各層級。全域檢視畫面不會混入工作區覆寫項目。

## 2. WebUI 管理與狀態

**系統設定 → MCP & Skills** 提供完整的管理功能：

- Global / Workspace 作用域切換；
- 表單與 JSON 編輯模式；
- 啟用、停用、信任與重新連線控制；
- 連線狀態與工具目錄檢視；
- 儲存後自動熱重載，無需重啟 JeikCode。

側邊欄的 **MCP** 面板適合快速檢查 Running / Failed / Blocked 狀態。來自未受信任儲存庫的專案設定會受到阻擋；請在設定中予以信任，或在終端機執行 `/mcp trust`。

## 3. CLI 快速設定

```bash
# 新增至目前工作區：優先寫入 .jeikcode/mcp.json，否則為 .mcp.json
jeikcode mcp add playwright npx @playwright/mcp@latest

# 新增至全域 ~/.jeikcode/mcp.json
jeikcode mcp add playwright npx -y @playwright/mcp@latest --global

# 指定目標工作區
jeikcode mcp add playwright npx @playwright/mcp@latest -C /path/to/repo

# GitHub 官方遠端 MCP
jeikcode mcp add-github-oauth github --global
jeikcode mcp login github
```

常用指令：

```bash
jeikcode mcp list
jeikcode mcp reload
jeikcode mcp trust
```

## 4. `scope` 生命週期模式

`scope` 控制連線與處理程序的邊界：

```json
{
  "mcpServers": {
    "playwright": {
      "command": "npx",
      "args": ["-y", "@playwright/mcp@latest"],
      "scope": "session"
    },
    "filesystem": {
      "command": "npx",
      "args": ["-y", "@modelcontextprotocol/server-filesystem", "/workspace"],
      "scope": "project"
    },
    "shared-search": {
      "url": "https://mcp.example.com/mcp",
      "scope": "global"
    }
  }
}
```

- **`project`（預設）**：同一工作區內的前景工作階段、背景工作階段與終端機透過專案連線池共享連線。
- **`session`**：每個工作階段擁有獨立的 transport 與處理程序，適合瀏覽器登入狀態、設計器與其他有狀態服務。
- **`global`**：宣告於全域設定中並跨工作區共享，適合無狀態的公共工具。

## 5. 處理程序生命週期與併發數

當工作階段閒置超過 `[mcp.session] idle_ttl_secs`（預設 600 秒）後，JeikCode 會關閉工作階段層級的 MCP 處理程序，並於下次呼叫時自動重啟。刪除工作階段或結束 JeikCode 時會清理所有 MCP 處理程序。

每個伺服器皆可透過 `maxConcurrentCalls` 限制併發呼叫數，預設為 `8`，可設定範圍為 `1–64`。有狀態服務建議設為 `1`，無狀態查詢則可維持預設值。
