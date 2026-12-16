# AI クイック設定

JeikCode は、モデルエンドポイント、MCP サービス、Agent Skills ライブラリ、ツールタイムアウト、セキュリティポリシーなど、豊富なカスタマイズ設定に対応しています。設定方法は柔軟に選べる 2 通りが用意されています。

- **方法 1：AI 自動設定（強く推奨）**：初期セットアップ後は複雑な TOML 構文を覚える必要はありません。設定したい内容を平易な言葉で JeikCode に伝えるだけです（例：「DeepSeek の API キーを sk-xxx に設定してデフォルトモデルにして」「Chrome DevTools MCP サーバーをマウントして」）。組み込み AI が設定ファイルを自動更新し、即座にホットリロードを実行するため、再起動なしで変更が反映されます。
- **方法 2：手動設定**：細かな手動制御を行いたい場合、JeikCode のコア設定ファイルと永続データはデフォルトで `~/.jeikcode` 配下に保存されています。

---

## 1. コア設定と保存パス（`~/.jeikcode`）

JeikCode の設定ファイルと永続アセットはユーザーのホームディレクトリ配下に配置されます：
- **Linux / macOS**: `~/.jeikcode/config.toml`（または `$JEIKCODE_HOME/config.toml`）
- **Windows**: `C:\Users\<username>\.jeikcode\config.toml`

`~/.jeikcode` 内の主要アセット：
- `config.toml`: コア設定ファイル（モデル認証情報、グローバルパラメータ、タイムアウト）
- `mcp.json`: グローバル MCP（Model Context Protocol）サーバーレジストリ
- `skills/`: カスタム Agent Skills カタログディレクトリ
- `teaches/`: 組み込みモジュラーシステムナレッジベース（AI の参照および自己修復用）

---

## 2. グローバルデフォルト設定

```toml
# =============================================================================
# グローバル最上位デフォルト設定（必ずファイルの先頭に記述してください）
# =============================================================================
default_model = "deepseek/flash"                 # 起動時に読み込まれるデフォルトモデル
language = "zh-CN"                             # インターフェースおよび対話言語
auto_update = false                            # 自動アップデート（デフォルトは無効）
keep_interrupted_context = true                # Ctrl-C / 中断時に途中のターンコンテキストを保持
```

---

## 3. コマンドとツールのタイムアウト（`[tools.bash]` & `[tools.timeouts]`）

起動される子プロセスの実行上限と組み込みツールのタイムアウト予算を制御します：

```toml
[tools.bash]
default_timeout_secs = 120                     # !cmd で省略された場合のデフォルトタイムアウト（秒）
max_timeout_secs = 3600                        # 子プロセスのハード寿命上限（秒）

[tools.timeouts]
search_secs = 20                               # grep / glob 検索のタイムアウト（秒）
web_request_secs = 72                          # web_fetch / web_search リクエストのタイムアウト（秒）
mcp_secs = 180                                 # MCP ツール単一呼び出しのタイムアウト（秒）
```

---

## 4. ネットワークセキュリティポリシー（`[security.network]`）

ユーザーおよび管理者が送信 SSRF やイントラネットアクセスを制御するには、`config.toml` または **システム設定（System Settings）** で `[security.network]` を構成します：

```toml
[security.network.web_fetch]
mode = "strict"           # "strict" (デフォルト) | "local" | "custom"
allow_loopback = false
allow_private = false
allow_link_local = false
allow_cgnat = false

[security.network.upstream_models]
mode = "local"            # "local" (デフォルト、Ollama/vLLM をサポート) | "strict" | "custom"
allow_loopback = true
allow_private = true
allow_link_local = false
allow_cgnat = true
```

| モード | ループバック | プライベート (RFC1918 / ULA) | リンクローカル | 非メタデータ CGNAT | クラウドメタデータ |
| --- | --- | --- | --- | --- | --- |
| `strict` | ブロック | ブロック | ブロック | ブロック | 常にブロック |
| `local` | 許可 | 許可 | ブロック | 許可 | 常にブロック |
| `custom` | フラグに従う | フラグに従う | フラグに従う | フラグに従う | 常にブロック |

> クラウドメタデータエンドポイント（`169.254.169.254`、`169.254.170.2`、`100.100.100.200`、`fd00:ec2::254`、`metadata.google.internal`、`metadata.goog`、`instance-data`）、認証情報の分離、DNS ピニング、リダイレクト制御は、どのモードであっても常に強制されます。

---

## 5. 個別設定ガイド

JeikCode では特定機能の設定を専用のドキュメントページに分割しています：

- **[モデル設定](/ja/guide/login)**：プロバイダーアカウント（`provider_accounts`）、モデルプロファイル（`models`）、推論バジェット、ビジョン前処理の設定
- **[MCP (Model Context Protocol)](/ja/advanced/mcp)**：外部データベース、ブラウザ自動化、ローカルツールサーバーとの接続
- **[Skills エコシステム](/ja/advanced/skills)**：カスタムドメインワークフローとプロンプトテンプレートの作成・管理
