# Agent Skills 生態系

JeikCode 支援模組化的 Agent Skills。Skill 將領域規則、工作流程、API 約定與提示詞範本封裝為可重複使用的單元，可供模型依需求載入，或由使用者明確插入呼叫。

## 1. 什麼是 Agent Skill？

Skill 是一個包含**觸發規範、使用指南與工作流範本**的獨立目錄。模型會依據任務自動匹配技能，使用者亦可透過訊息輸入欄或斜線指令選單主動呼叫。

## 2. Skill 目錄與優先順序

JeikCode 會依照優先順序由低至高掃描以下目錄：

### 全域

1. `~/.claude/skills`
2. `~/.agents/skills`
3. `~/.skills`
4. `~/.jeikcode/skills`（或由 `JEIKCODE_HOME` 指定的目錄）

### 工作區

1. `<workspace>/.claude/skills`
2. `<workspace>/.agents/skills`
3. `<workspace>/.skills`
4. `<workspace>/skills`
5. `<workspace>/.jeikcode/skills`

較後掃描的同名技能會覆寫較早掃描的技能，因此工作區的 `.jeikcode/skills` 具備最高優先權。入口檔案可命名為 `SKILL.md` 或 `skill.md`，不區分大小寫。

自訂斜線指令並非 Skill：`~/.jeikcode/commands/`、`<workspace>/.jeikcode/commands/`、`.claude/commands/` 與 `.agents/commands/` 底下的檔案僅作為使用者主動呼叫的指令範本。

## 3. WebUI 視覺化管理

開啟**系統設定 → MCP & Skills → Skills** 可以進行以下操作：

- 在 Global 與 Workspace 作用域之間切換；
- 建立、編輯、匯入與刪除本機技能；
- 檢視技能來源與說明描述；
- 啟用或停用技能；
- 儲存後立即進行熱重載。

側邊欄的 **Skills** 面板提供快速瀏覽與開關切換。訊息輸入欄的 `+` 選單可插入 `/<skill-name>`。在終端機中可使用 `/skills` 列出目前啟用的技能，或使用 `/reload` 重新載入。

## 4. 停用狀態

技能的停用狀態儲存於：

- **全域**：`$JEIKCODE_HOME/skills/disabled.json`
- **專案**：`<workspace>/.jeikcode/skills/disabled.json`

只要任一作用域將同名技能停用，該技能即無法使用。移除對應紀錄即可重新啟用。

## 5. `SKILL.md` 格式

每個技能都是自包含目錄，其入口檔案頂部需包含 YAML Frontmatter：

```markdown
---
name: code-review-expert
description: 針對空指標、併發競爭條件與資源洩漏進行深度安全與效能稽核。
---

# 程式碼審查專家指南

請擔任首席工程師並審查提供的程式碼：

1. 併發性：鎖粒度、死鎖與共用狀態；
2. 資源生命週期：檔案、連線與串流；
3. 安全性：SQL 注入、反序列化與明文憑證；
4. 效能：重複複製與意外的 O(N²) 迴圈。

## 輸出要求
- 優先列出嚴重等級最高的發現；
- 附上行號、修復方案與修改前後的 Diff。
```

## 6. 漸進式目錄結構與即時重載

複雜技能應將參考資料與指令碼拆分至子目錄，避免冷啟動時載入過多上下文：

```text
.skills/my-feature-expert/
├── SKILL.md
├── references/
│   └── api-spec.md
└── scripts/
    └── verify.sh
```

技能主體會透過 `use_skill` 原樣載入；`$ARGUMENTS`、`$N`、`${SKILL_DIR}` 與 `` !`cmd` `` 不會在技能層展開。僅有自訂指令範本會在傳送前展開這些預留位置。

透過 WebUI 設定頁或 `/reload` 儲存技能後會立即重新載入，該技能無需重啟處理程序即可於下一回合使用。
