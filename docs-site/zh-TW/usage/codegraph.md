# CodeExplore

CodeExplore 是讓 JeikCode 脫穎而出、不同於傳統 AI 程式開發助手的核心創新。JeikCode 內建了一套極低資源開銷、能自動感知變更的加權程式碼圖譜引擎，並原生支援中英文自然語言的語意檢索。

無論是追蹤跨檔案函式呼叫與型別定義，還是探索混合自然語言與業務術語的模糊需求，CodeExplore 都能精準引導 Agent 直達核心實作位置。

---

## 語言與生態系支援

JeikCode 原生支援多種主流程式語言的 AST 語法解析與拓撲擷取：

| 語言 / 框架 | 解析器 | 支援特性 |
| :--- | :--- | :--- |
| **Rust** | Tree-Sitter Rust | 結構體、列舉、Trait 實作、巨集展開上下文、模組階層 |
| **TypeScript / JavaScript** | Tree-Sitter TS/JS | 類別、函式、箭頭函式、介面、JSX/TSX 匯出與匯入 |
| **Python** | Tree-Sitter Python | 類別、函式、裝飾器、模組、動態參照 |
| **Go** | Tree-Sitter Go | 結構體、介面、函式、套件方法、接收器 |
| **Java** | Tree-Sitter Java | 類別、方法、註解、繼承鏈、介面實作 |
| **C / C++** | Tree-Sitter C/CPP | 函式原型、標頭檔參照、類別、命名空間 |
| **C#** | Tree-Sitter C# | 類別、命名空間、屬性、非同步方法、模式比對 |
| **Vue** | Tree-Sitter Vue | `<script setup>` 組合式 API、範本繫結、元件相依性 |
| **PHP / Ruby** | Tree-Sitter PHP/Ruby | 物件導向結構、函式、類別繼承網路 |

---

## 索引建置與設定指南

### 1. 自動建置索引與即時變更監控
在一般專案工作區中進行開發時，**無需手動建置索引**。Agent 會按需求自動初始化索引；在日常開發過程中，引擎會監控檔案儲存事件並套用單檔增量差異修補（1~3ms 更新），無需手動重建。

### 2. 多儲存庫（Multi-Repo）最佳實務
如果是從包含多個獨立儲存庫的上層目錄啟動 JeikCode：
- **強烈建議在每個獨立的專案目錄中分別啟動或建置索引**；
- 這樣可避免跨專案符號碰撞與不必要的索引雜訊；
- *例外情況*：共用統一全端架構的 Monorepo（例如同一儲存庫內的 `web/` 與 `server/`）。

### 3. 手動建置

直接在 WebUI 的訊息輸入框中輸入 `/init`，即可為目前工作區建置程式碼圖譜，無需切換至終端機。

<ProductFigure
  src="/images/product/webui-init-code-graph.png"
  alt="在 WebUI 輸入 /init 建置程式碼圖譜"
  title="從 WebUI 建置"
  description="在訊息輸入框中選擇 /init，即可為目前專案產生程式碼圖譜。"
/>

你也可以在專案根目錄執行 CLI 指令：

```bash
# 初次或增量建置索引
jeikcode init

# 強制完整重新掃描並重建（清除先前快取）
jeikcode init --force
```

### 4. 與 `code_explore` 工具整合
在任務執行期間，模型會透過內建的 `code_explore` 工具查詢程式碼圖譜：

```text
User: "Explain how user login JWT authentication and middleware interceptors work."
↓
Agent invokes: code_explore(path="src", query="user login JWT auth middleware")
↓
Code Graph:
1. Expands query via thesaurus to TokenValidator, verify_token, AuthMiddleware
2. Resolves call topology and extracts context code chunks
3. Aggregates upstream interceptor pipelines and downstream route handlers
↓
Agent returns exact execution timeline and file line references
```

你可以直接提出高階業務或架構問題，無需預先知道確切的檔案名稱或符號簽章。

---

## 程式碼圖譜忽略機制：.gitignore 與 .codegraphignore

為確保程式碼圖譜索引維持最佳信噪比與亞毫秒級檢索速度，索引引擎具備嚴格的忽略與過濾機制，支援**自動對齊 .gitignore**、**獨立自訂解耦**與**寫死的預設防護規則**。

### 1. 預設繫結 `.gitignore`
在標準 Git 儲存庫中，程式碼圖譜爬蟲（透過高吞吐 `git ls-files` 管線驅動）**預設會嚴格遵守儲存庫的 `.gitignore` 規則**。外部相依套件（`node_modules/`、`target/`）、建置輸出、暫存快取與本機設定檔都會自動跳過，絕不會污染圖譜。

### 2. 深度解耦：專屬 `.codegraphignore`
在企業級程式碼庫與團隊工作流中，開發者常會遇到一種情境：**某些檔案必須提交並納入 Git 追蹤，但絕對不應該由程式碼圖譜解析或建置索引**：
- 龐大的測試資料集（Mock JSON、資料庫 Fixture、大量 SQL 初始化指令碼）；
- 專案內嵌的第三方相依程式庫與壓縮後的 UMD 套件（例如內嵌 UI 程式庫）；
- 自動產生的協定存根程式碼（Protobuf 輸出、大型 ORM 實體對應檔）；
- 隨附的靜態二進位資產或範本檔案。

若將這些加入 `.gitignore`，會導致 Git 無法追蹤必要程式碼。**JeikCode 透過 `.codegraphignore` 將程式碼圖譜索引與 Git 忽略規則徹底解耦**：
- **核心機制**：**任何在 `.codegraphignore` 中宣告的檔案或模式，即使已納入 Git 追蹤並提交，程式碼圖譜索引器仍會予以跳過！**
- **語法標準**：完全相容標準 Glob 與 GitIgnore 語法（支援萬用字元 `*`、目錄錨點 `/` 與否定模式 `!`）。

#### 設定檔位置
你可以將 `.codegraphignore` 放置於以下任一位置（從局部專案到全域範圍自動層疊套用）：
1. **工作區根目錄（推薦）**：`<workspace>/.codegraphignore`（套用至目前專案）
2. **專案隱藏目錄**：`<workspace>/.jeikcode/.codegraphignore`
3. **全域使用者設定**：`~/.jeikcode/.codegraphignore`（全域套用至所有本機專案）

#### 範例範本
建立或編輯 `.codegraphignore`，並指定要排除於程式碼圖譜解析之外的模式：

```sh
# ==============================================================================
# .codegraphignore — 程式碼圖譜與符號索引忽略規則
# ==============================================================================
# 無論檔案是否受 Git 追蹤，符合條件的項目都會被 CodeGraph 排除。

# 1. 自動產生與壓縮最小化資產
*.generated.*
*.g.cs
*.designer.cs
*.min.js
*.min.css
*.bundle.js
*.map
element-ui/
element-plus/

# 2. 前端相依套件與建置快取
node_modules/
dist/
.output/
.next/
.nuxt/
.turbo/
.cache/
coverage/
*.tsbuildinfo

# 3. Python 虛擬環境與位元組碼
__pycache__/
*.py[cod]
.venv/
venv/
.pytest_cache/

# 4. Java / JVM 建置產物
.gradle/
*.class
*.jar
*.war

# 5. Rust 建置目標
target/
*.rlib

# 6. C / C++ / 原生二進位檔與符號傾印
cmake-build-*/
*.o
*.obj
*.so
*.dll
*.exe
*.pdb

# 7. C# / .NET 輸出（僅限 MSBuild 設定目錄；名為 bin 的目錄仍可能是原始碼）
**/bin/[Dd]ebug/
**/bin/[Rr]elease/
obj/
TestResults/

# 8. Go / PHP 專案內嵌相依套件
vendor/

# 9. IDE 與作業系統中繼資料
.git/
.idea/
.vscode/
.DS_Store
Thumbs.db
*.log
```

> **熱重載**：對 `.codegraphignore` 的變更會在下次索引重建時立即生效（或於檔案儲存觸發增量監控時，或透過 `jeikcode init --force` 生效）。

### 3. 內建寫死的安全防護
即使專案中缺少 `.gitignore` 或 `.codegraphignore`，JeikCode 引擎仍會套用內建的防禦性過濾器：
- **目錄跳過清單（`SKIP_DIR_NAMES`）**：自動裁剪 `node_modules`、`target`、`obj`、`dist`、`build`、`.venv`、`vendor`、`coverage` 等建置／相依目錄。名為 `bin` 的目錄會保留（Rust 的 `src/bin`、Ruby 與 npm 的 `bin/` 屬於原始碼）；`bin/Debug` 與 `bin/Release` 仍會跳過；
- **自動產生檔案偵測（`is_generated_source`）**：跳過 `*.designer.cs`、`*.g.cs`、`*.AssemblyAttributes.cs`、`*.min.js`、`*.bundle.js`、`*.map` 等自動產生或壓縮檔案。手寫的 `Properties/AssemblyInfo.cs` 仍會保留於索引中；
- **壓縮 Web 套件攔截器（`is_minified_web_bundle`）**：偵測高密度 JS/CSS 檔案（超過 32KB 且前 4KB 換行少於 4 次），防止 Tree-Sitter AST 解析爆炸；
- **單檔大小上限（`max_index_file_bytes`）**：Web 指令碼與樣式表單檔上限為 256KB，一般原始碼上限為 768KB。
