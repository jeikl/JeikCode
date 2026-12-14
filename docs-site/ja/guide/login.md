# モデル設定

JeikCode は**プロバイダーアカウント（`provider_accounts`）**と**モデルプロファイル（`models`）**を分離して管理しており、主要 LLM ベンダーの公式 API、プロキシゲートウェイ、および OpenAI 互換のローカル推論ランタイム（vLLM や LM Studio など）に対応しています。

---

## 1. 対応プロバイダープロトコル

JeikCode は以下のアップストリーム LLM 通信プロトコルをネイティブサポートしています：

- `chat-completions`: OpenAI Chat Completions 互換 API およびプロキシゲートウェイ
- `responses`: OpenAI Responses ネイティブストリーミングプロトコル
- `anthropic`: Anthropic Claude ネイティブ Messages プロトコル
- `gemini`: Google Gemini ネイティブプロトコル

---

## 2. コア TOML モデル設定テンプレート

`~/.jeikcode/config.toml` にプロバイダーアカウントとモデルを設定します：

```toml
# =============================================================================
# 1. プロバイダーアカウント [provider_accounts.<account_id>]
# =============================================================================
[provider_accounts.deepseek]
provider = "deepseek"                       # 組み込みプリセット: deepseek, openai, anthropic, zhipu など
api_key = "sk-xxxxxxxxxxxxxxxxxxxxxxxx"
# base_url = "https://api.deepseek.com/v1" # プリセットエンドポイントは組み込み済み。必要に応じて上書き可能

[provider_accounts.custom-proxy]
provider = "openai-compatible"              # OpenAI Chat Completions プロトコル
api_key = "sk-xxxxxxxxxxxxxxxxxxxxxxxx"
base_url = "https://api.your-proxy.com/v1"

# =============================================================================
# 2. モデルプロファイル [models."<account_id>/<model_alias>"]
# =============================================================================
[models."deepseek/flash"]
account = "deepseek"
model = "deepseek-flash"                   # アップストリームの実際のモデル ID
context_window = 1000000                   # コンテキストウィンドウのトークン上限（DeepSeek V4 は 1M に対応）
max_tokens = 384000                        # 最大完了トークン数
reasoning_model = true                     # 推論／思考モデルとして宣言
reasoning_history = "include"              # 思考履歴の再生戦略: "include" | "exclude"
reasoning_effort = "max"                   # デフォルトの思考バジェット: "low" | "high" | "max"
reasoning_levels = ["low", "high", "max"]   # ターミナル上で Ctrl+T で素早く切り替えられるレベル一覧
image_input = true                         # マルチモーダル画像の直接入力を有効化
```

---

## 3. 対話型ターミナルコマンドでの管理

対話型ターミナル内では、毎回手動でファイルを編集する必要はありません。スラッシュコマンドでモデルや認証情報を管理できます：

### アクティブモデルの切り替え（`/model`）

```text
/model
```

設定済みのモデルと現在有効なプライマリモデルを表示する対話型メニューが開きます。矢印キーで素早くモデルを切り替えられます。

### プロバイダーと API キーの設定（`/provider`）

```text
/provider
```

プロバイダーアカウント（DeepSeek、Anthropic Claude、OpenAI、Google Gemini、SiliconFlow、Zhipu AI、Moonshot、OpenRouter など）を対話的に追加・編集し、API キーを入力して設定に書き込めます。

---

## 4. 環境変数

環境変数経由で API キーをエクスポートすることもできます。JeikCode は起動時にこれらを読み込みます：

::: code-group

```bash [Linux / macOS]
# DeepSeek
export DEEPSEEK_API_KEY="sk-..."

# Anthropic Claude
export ANTHROPIC_API_KEY="sk-ant-..."

# OpenAI または互換ゲートウェイ
export OPENAI_API_KEY="sk-..."

# Google Gemini
export GEMINI_API_KEY="AIza..."
```

```powershell [Windows (PowerShell)]
# 現在のターミナルセッション
$env:DEEPSEEK_API_KEY="sk-..."
$env:ANTHROPIC_API_KEY="sk-ant-..."
$env:OPENAI_API_KEY="sk-..."

# 永続的なユーザー環境変数
[Environment]::SetEnvironmentVariable("DEEPSEEK_API_KEY", "sk-...", "User")
```

:::

---

## 5. ビジョン前処理フォールバック（`vision_preprocessor_provider`）

使用中のプライマリモデルがテキスト専用のコーディングモデルでありながら、スクリーンショットやデザインアセットを添付したい場合の設定です：

```toml
# 画像添付ファイルの前処理と解析に使用するモデルプロファイル
vision_preprocessor_provider = "custom/claude-sonnet"
```

エージェントは添付画像を自動的にこのビジョン対応モデルへ先にルーティングし、UI レイアウトやスタックトレースを構造化された説明文に文字起こししたうえでプライマリモデルへ渡します。
