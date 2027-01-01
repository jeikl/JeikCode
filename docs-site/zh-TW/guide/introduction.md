# JeikCode 是什麼？

這款 Agent，屬於你。

JeikCode 是以 Rust 打造的極簡、高快取、高自由度 AI 程式開發智慧體。每一句提示詞都專為精簡上下文、極致快取與明確意圖而設計；每一個工具都經過作者反覆打磨；每一個互動與設計細節，都源自作者對市面上幾乎所有 Agent 的深入觀察。

它相容從輕量到前沿的工具流模型，包含 Claude、Grok、DeepSeek、Step，同時也相容 GPT、Mimo 等終端流模型。

## 跨平台、極致記憶體最佳化

JeikCode 支援 Windows、Linux、macOS、OpenWrt、iStoreOS 等幾乎所有常見平台，在未掛載任何 MCP 伺服器的情況下，後端冷啟動最低僅需 20MB 記憶體，可執行於桌面端、TUI 與網頁端，甚至能在一般的 256MB 記憶體路由器、Amlogic 電視盒、Raspberry Pi、NAS 裝置與低階伺服器上運行，並支援透過 HTTP 與 HTTPS 進行遠端存取。

<ProductFigure
  src="/images/product/desktop-workspace.png?v=2"
  alt="JeikCode 桌面端工作區，包含工作階段、程式碼圖譜與 Git 控制"
  title="桌面端工作區"
  description="工作階段、程式碼圖譜、Git 操作與編輯器整合於同一個工作區中。"
/>

原生 SSH 存取與強大的 Bot Team 模式已在開發藍圖中。

## 極簡

一個 AI 智慧體，並不是越精簡就越好。

如果你認真開發過 Agent，就會知道真正的工作在於減少重複造輪子、無效的推理軌跡，以及程式碼就能解決的工具錯誤、格式錯誤與語法相容性問題。應該讓模型專注於問題本身，因為那才是最耗時與昂貴的部分。

## 高快取效率

JeikCode 的每一次請求都嚴格遵循四大 AI 協定的特性，快取命中率可達 99% 以上，在確保首字回應速度的同時有效控制成本。

<ProductFigure
  src="/images/product/cache-hit-rate.png?v=2"
  alt="JeikCode Token 與快取用量面板"
  title="快取命中與 Token 用量"
  description="每次請求後可直接檢視上下文、輸入、快取與輸出用量。"
/>

## 極速

我們借鏡了廣受歡迎的開源程式碼圖譜 MCP——CodeGraph。但在實際生產環境中，它的表現並不理想：它偏向程式碼符號檢索，而非自然語言查詢。

因此作者以此為靈感，獨創了本地向量化的 CodeExplore 程式碼圖譜工具。它支援直接以自然語言定位核心業務程式碼，並具備極度克制的工具上下文設計。

## 高自由度

我們擁有 Pi 的自由度，但比 Pi 的極簡設計更加克制。

你可以自訂 JeikCode 的每一個提示詞、工具、MCP 伺服器、Skill、全域規則與專案作用域。Pi 是很優秀的 Agent 產品，但它的推理體驗對 Agent 卻不太友善：過於極簡的工具設計與上下文設定，會讓原本一步就能完成的指令變成五步重複造輪子，還會因為無關緊要的引號錯誤浪費時間。

<ProductFigureGrid
  :items="[
    {
      src: '/images/product/prompt-customization.png?v=2',
      alt: 'JeikCode 提示詞與規則設定介面',
      title: '提示詞與規則',
      description: '以全域或工作區為單位，設定系統規則、執行策略與提示詞包裝。',
    },
    {
      src: '/images/product/mcp-configuration.png?v=2',
      alt: 'JeikCode MCP 伺服器管理介面',
      title: 'MCP 伺服器',
      description: '集中管理外部工具、連線健康狀態與作用域。',
    },
    {
      src: '/images/product/context-compact.png?v=2',
      alt: 'JeikCode Skills 技能管理介面',
      title: 'Skills',
      description: '將領域知識封裝為可重複使用的工作流，依需求自動啟用。',
    },
  ]"
/>

## 互動體驗

每一個快捷鍵與設計細節都源自作者自身的痛點回饋。

你可以用數字鍵回答 Agent 的提問、按 Esc 返回、按 Enter 送出，並享有類似終端機的上下指令歷史紀錄；編輯器還支援 VS Code 風格的 Ctrl+Shift+V 預覽編輯。

一旦習慣了 JeikCode，你一定會開始抱怨其他 Agent 的快捷鍵設計。

<ProductFigure
  src="/images/product/tui-session.png?v=2"
  alt="JeikCode 終端機 TUI 工作階段介面"
  title="終端機 TUI"
  description="指令、工具執行與對話歷史都在單一鍵盤優先的流程中連貫進行。"
/>

## 模型與協定

JeikCode 原生支援 OpenAI Chat Completions、OpenAI Responses、Anthropic Messages 與 Google Gemini 協定，並透過這些協定連接 Claude、GPT、DeepSeek、Grok、Step 與 Mimo 等模型。

## 開發藍圖

- 原生 SSH 存取
- 強大的 Bot Team 模式

## 下一步

- [安裝 JeikCode](./installation)
- [快速開始](./getting-started)
- [設定模型](./configuration)
