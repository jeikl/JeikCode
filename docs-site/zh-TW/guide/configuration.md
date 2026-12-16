# AI 快速設定

JeikCode 支援豐富的自訂設定項目，包含模型端點、MCP 服務、Agent Skills 技能庫、工具逾時控制與安全策略。系統提供兩種彈性設定方式：

- **方式一：AI 自動設定（強烈推薦）**：完成初始設定後，你不需要死記複雜的 TOML 語法。只要直接用自然語言告訴 JeikCode 你想設定什麼（例如：「幫我設定 DeepSeek API 金鑰為 sk-xxx 並設為預設模型」或「幫我掛載 Chrome DevTools MCP 伺服器」），內建 AI 就會自動更新設定檔並觸發即時熱重載，無需重啟即可套用變更！
- **方式二：手動設定**：如果你偏好精細的手動控制，JeikCode 的核心設定檔與持久化資料預設位於 `~/.jeikcode` 目錄下。

---

## 1. 核心設定與儲存路徑（`~/.jeikcode`）

JeikCode 的設定檔與持久化資產儲存在你的使用者家目錄中：
- **Linux / macOS**：`~/.jeikcode/config.toml`（或 `$JEIKCODE_HOME/config.toml`）
- **Windows**：`C:\Users\<username>\.jeikcode\config.toml`

`~/.jeikcode` 中的主要資產包括：
- `config.toml`：核心設定檔（模型憑證、全域參數、逾時控制）
- `mcp.json`：全域 MCP（Model Context Protocol）伺服器登錄檔
- `skills/`：自訂 Agent Skills 技能目錄
- `teaches/`：內建模組化系統知識庫（供 AI 查閱與自我修復）

---

## 2. 全域預設設定

```toml
# =============================================================================
# 全域頂層預設值（必須位於檔案最上方）
# =============================================================================
default_model = "deepseek/flash"                 # 啟動時預設載入的模型
language = "zh-CN"                             # 介面與互動語言
auto_update = false                            # 自動更新（預設停用）
keep_interrupted_context = true                # 按 Ctrl-C / 中斷時保留部分回合上下文
```

---

## 3. 指令與工具逾時設定（`[tools.bash]` & `[tools.timeouts]`）

用於規範衍生子程序的執行壽命與內建工具的細粒度逾時上限：

```toml
[tools.bash]
default_timeout_secs = 120                     # 終端 !cmd 省略逾時參數時的預設逾時（秒）
max_timeout_secs = 3600                        # 衍生子程序的硬性存活上限（秒）

[tools.timeouts]
search_secs = 20                               # grep / glob 搜尋走訪逾時（秒）
web_request_secs = 72                          # web_fetch / web_search 網路請求逾時（秒）
mcp_secs = 180                                 # 單次 MCP 工具呼叫逾時（秒）
```

---

## 4. 網路安全策略（`[security.network]`）

供使用者與管理員控制對外 SSRF 與內部網路存取，可在 `config.toml` 或透過**系統設定**進行設定：

```toml
[security.network.web_fetch]
mode = "strict"           # "strict"（預設）| "local" | "custom"
allow_loopback = false
allow_private = false
allow_link_local = false
allow_cgnat = false

[security.network.upstream_models]
mode = "local"            # "local"（預設，支援 Ollama/vLLM）| "strict" | "custom"
allow_loopback = true
allow_private = true
allow_link_local = false
allow_cgnat = true
```

| 模式 | 迴圈位址（Loopback） | 私有網路（RFC1918 / ULA） | 連結本地（Link-Local） | 非中繼資料 CGNAT | 雲端中繼資料 |
| --- | --- | --- | --- | --- | --- |
| `strict` | 阻擋 | 阻擋 | 阻擋 | 阻擋 | 一律阻擋 |
| `local` | 允許 | 允許 | 阻擋 | 允許 | 一律阻擋 |
| `custom` | 依旗標 | 依旗標 | 依旗標 | 依旗標 | 一律阻擋 |

> 不論選擇何種模式，雲端中繼資料端點（`169.254.169.254`、`169.254.170.2`、`100.100.100.200`、`fd00:ec2::254`、`metadata.google.internal`、`metadata.goog`、`instance-data`）、憑證隔離、DNS 固定（Pinning）與重新導向控制皆會持續強制執行。

---

## 5. 專屬設定指南

JeikCode 將各項能力拆分為模組化的專屬文件頁面：

- **[模型設定](/zh-TW/guide/login)**：設定提供商帳號（`provider_accounts`）、模型設定檔（`models`）、推理預算與視覺前處理器；
- **[MCP（Model Context Protocol）](/zh-TW/advanced/mcp)**：連接外部資料庫、瀏覽器自動化與本地工具伺服器；
- **[Skills 技能生態系](/zh-TW/advanced/skills)**：撰寫與管理自訂領域工作流與提示詞範本。
