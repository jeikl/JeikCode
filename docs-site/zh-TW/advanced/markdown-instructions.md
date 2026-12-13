# 專案規範與提示詞範本

JeikCode 將系統提示詞、專案規則、使用者偏好與永久記憶分層管理。全域設定位於 `~/.jeikcode/`；專案設定位於工作區根目錄或 `.jeikcode/`。所有變更皆會自動熱重載。

## 1. 提示詞區塊與作用域

系統提示詞為純 Markdown 模組，從兩個作用域載入：

- **全域**：`~/.jeikcode/prompts/*.md`
- **工作區**：`<workspace>/.jeikcode/prompts/*.md`
- **順序與開關**：各目錄中的 `order.json` 記錄模組順序、啟用狀態、角色與首次使用者查詢行為。

預設模組包含 `System Rules.md`、`Command Execution.md` 與 `Explore Strategy.md`，以及會在首則真實使用者訊息之前注入的內建使用者區資產 `Toolcall Batch.md`。`Environment` 屬於內建唯讀執行時期資訊，磁碟上沒有對應檔案。

在**系統設定 → 提示詞**中，你可以切換 Global 與 Workspace、編輯模組、拖曳排序、啟用或停用區塊，並預覽 `user-wrap` 與首次使用者輸入。

## 2. 專案規範與全域偏好

### 專案規範

JeikCode 會依以下順序從工作區根目錄選取第一個非空檔案（不區分大小寫）：

1. `AGENTS.md`
2. `.jeikcode.md`
3. `JEIKCODE.md`
4. `CLAUDE.md`

專案規範會以 `<project_instructions>` 形式注入，用於定義程式碼風格、分支規範、架構約束與測試要求。專案規則的優先權高於全域個人偏好與預設系統規則。

### 全域個人偏好

跨專案的個人偏好設定位於：

- `~/.jeikcode/preferences/AGENTS.md`
- `~/.jeikcode/preferences/JEIKCODE.md`

舊版根目錄檔案會自動遷移至 `preferences/`。全域偏好會以 `<user_preferences>` 形式注入，且僅在未與專案規則衝突時生效。

### 快取穩定性

專案規範、全域偏好與知識套件在單一工作階段期間會保持穩定。上下文壓縮不會捨棄這些內容，藉此保護 Prompt Caching 前綴。

## 3. 使用者提示詞包裝（`user-wrap.md`）

`user-wrap.md` 會自動包裝每一次送出的使用者輸入。解析優先順序為：

1. `<workspace>/.jeikcode/preferences/user-wrap.md`
2. `<workspace>/user-wrap.md`
3. `~/.jeikcode/preferences/user-wrap.md`

範本中必須包含 <span v-pre><code>{{input}}</code></span> 預留位置：

::: v-pre
```markdown
請針對以下請求提出實作方案：

{{input}}

要求：
1. 保持向後相容；
2. 變更後執行相關測試；
3. 以繁體中文說明結果。
```
:::

儲存變更後無需重啟，下一則使用者輸入立即生效。

## 4. 永久記憶（`memory.md`）

記憶功能用於跨工作階段保存技術事實、私有套件庫位址與個人偏好：

- **全域**：`~/.jeikcode/preferences/memory.md`
- **專案**：`<workspace>/.jeikcode/preferences/memory.md`

在終端機中快速記錄：

```text
/remember All API responses in this service must wrap in ApiResponse<T>
/remember -g Use Conventional Commits for every commit
```

記憶會以 `synthetic User` 訊息的形式在 `sacred_floor` 保護下注入，並在經歷多輪對話與 `/compact` 後依然保持可用。

## 5. WebUI 視覺化管理

**系統設定 → 提示詞**提供以下功能：

- Global / Workspace 作用域切換；
- Markdown 模組編輯、排序與開關切換；
- `user-wrap` 與首次使用者輸入預覽；
- 未儲存變更警告與 `Ctrl+S` / `Cmd+S` 儲存；
- GitHub 共同作者署名規範開關。

你依然可以在終端機中使用 `/init` 產生專案的 `AGENTS.md`，或直接編輯對應的 Markdown 檔案。
