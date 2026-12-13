# 模型設定

JeikCode 將**提供商帳號（`provider_accounts`）**與**模型設定檔（`models`）**完全解耦，支援各大 LLM 廠商官方 API、中轉代理閘道器，以及相容 OpenAI 協定的本地推論執行環境（例如 vLLM 與 LM Studio）。

---

## 1. 支援的 Provider 協定

JeikCode 原生支援以下上游 LLM 通訊協定：

- `chat-completions`：OpenAI Chat Completions 相容 API 與中轉代理閘道器
- `responses`：OpenAI Responses 原生串流協定
- `anthropic`：Anthropic Claude 原生 Messages 協定
- `gemini`：Google Gemini 原生協定

---

## 2. 核心 TOML 模型設定範本

在 `~/.jeikcode/config.toml` 中設定你的提供商帳號與模型：

```toml
# =============================================================================
# 1. 提供商帳號 [provider_accounts.<account_id>]
# =============================================================================
[provider_accounts.deepseek]
provider = "deepseek"                       # 內建預設：deepseek, openai, anthropic, zhipu 等
api_key = "sk-xxxxxxxxxxxxxxxxxxxxxxxx"
# base_url = "https://api.deepseek.com/v1" # 內建預設已含端點，需要時可於此覆寫

[provider_accounts.custom-proxy]
provider = "openai-compatible"              # OpenAI Chat Completions 協定
api_key = "sk-xxxxxxxxxxxxxxxxxxxxxxxx"
base_url = "https://api.your-proxy.com/v1"

# =============================================================================
# 2. 模型設定檔 [models."<account_id>/<model_alias>"]
# =============================================================================
[models."deepseek/flash"]
account = "deepseek"
model = "deepseek-flash"                   # 上游實際模型 ID
context_window = 1000000                   # 上下文視窗 Token 上限（DeepSeek V4 支援 1M）
max_tokens = 384000                        # 最大輸出 Token 數
reasoning_model = true                     # 宣告為推理/思考模型
reasoning_history = "include"              # 思考過程回傳策略："include" | "exclude"
reasoning_effort = "max"                   # 預設思考強度："low" | "high" | "max"
reasoning_levels = ["low", "high", "max"]   # 在終端機按 Ctrl+T 快速循環切換的層級
image_input = true                         # 啟用直接圖片多模態輸入
```

---

## 3. 互動式終端機指令管理

在互動式終端機中，你不必每次手動編輯檔案，可直接透過斜線指令管理模型與憑證：

### 切換使用中的模型（`/model`）

```text
/model
```

開啟互動式選單，顯示已設定的模型與目前啟用的主力模型。使用方向鍵即可在模型間快速切換。

### 設定提供商與 API 金鑰（`/provider`）

```text
/provider
```

互動式新增或編輯提供商帳號（DeepSeek、Anthropic Claude、OpenAI、Google Gemini、SiliconFlow、智譜 AI、Moonshot、OpenRouter 等），並輸入 API 金鑰寫入設定檔。

---

## 4. 環境變數

你也可以透過環境變數匯出 API 金鑰，JeikCode 會在啟動時自動讀取：

::: code-group

```bash [Linux / macOS]
# DeepSeek
export DEEPSEEK_API_KEY="sk-..."

# Anthropic Claude
export ANTHROPIC_API_KEY="sk-ant-..."

# OpenAI 或相容閘道器
export OPENAI_API_KEY="sk-..."

# Google Gemini
export GEMINI_API_KEY="AIza..."
```

```powershell [Windows (PowerShell)]
# 目前終端機工作階段
$env:DEEPSEEK_API_KEY="sk-..."
$env:ANTHROPIC_API_KEY="sk-ant-..."
$env:OPENAI_API_KEY="sk-..."

# 永久寫入使用者環境變數
[Environment]::SetEnvironmentVariable("DEEPSEEK_API_KEY", "sk-...", "User")
```

:::

---

## 5. 視覺前處理器後備方案（`vision_preprocessor_provider`）

如果你目前啟用的主力模型是純文字程式碼模型，但對話中需要附上截圖或設計圖檔：

```toml
# 用於前處理與解析圖片附件的模型設定檔
vision_preprocessor_provider = "custom/claude-sonnet"
```

Agent 會先自動將附帶的圖片路由給此具備視覺能力的模型，將 UI 版面配置與錯誤堆疊轉寫為結構化文字描述後，再傳遞給主力模型處理。
