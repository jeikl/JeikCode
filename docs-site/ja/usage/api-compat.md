# API 互換エンドポイント（OpenAI / Anthropic）

`jeikcode --host` または `jeikcode serve` で起動すると、JeikCode は WebUI と同じポート上で標準的な LLM 互換 HTTP エンドポイントを公開します。サードパーティクライアント、IDE プラグイン、翻訳ツール、自動化エージェントから既存の SDK を使って接続できます。

これらのエンドポイントは**ステートレスなプロキシではありません**。JeikCode はステートフルなエージェントバックエンドであり、プロンプト、履歴、ツール、チェックリスト、コンパクション、アウトラインはすべてサーバー側で管理されます。リクエストはユーザーが WebUI の入力欄にメッセージを入力して送信ボタンを押すのと同じように扱われます。最新のユーザーメッセージのみが受理され、それ以降の処理はすべてバックエンドが管理します。

---

## 1. 対応エンドポイント

| メソッド | パス | プロトコルと説明 |
| :--- | :--- | :--- |
| `POST` | `/v1/chat/completions` | **OpenAI Chat Completions** 互換プロトコル（SSE ストリーミング、思考ブロック、ツール呼び出し） |
| `POST` | `/v1/responses` | **OpenAI Responses** 互換プロトコル |
| `POST` | `/v1/messages` | **Anthropic Claude Messages** プロトコル |
| `GET` | `/v1/models` | マウントされた全モデルの一覧（ID 形式は `account/model`） |
| `GET` | `/v1/anthropic/models` | Anthropic 形式のモデル一覧（同じ `account/model` ID） |
| `GET` | `/v1/models/{id}` | 単一モデルの取得（スラッシュ対応） |
| `GET` | `/v1/sessions` | JeikCode セッション一覧（`?user=<session-key>` で絞り込み可能） |
| `GET` | `/v1/sessions/{id}` | UUID、プレフィックス、または完全一致の `user` キーで 1 セッションを取得 |

3 つのチャットエンドポイントはそれぞれのネイティブな通信フォーマットを受け付け、ネイティブなレスポンス／SSE 形式で返却します。JeikCode 固有のメタデータは `jeikcode` オブジェクト配下に追記されるため、標準の SDK パーサーは安全に無視できます。

---

## 2. 認証

起動時に設定した Bearer トークンを渡します：

```http
Authorization: Bearer <your-token>
```

デーモンを `--no-token` で起動した場合のみ、このヘッダーを省略できます。

---

## 3. 会話のセマンティクス

### 3.1 最新のユーザーメッセージのみが受理される

会話履歴はバックエンドが所有します。すべてのリクエストにおいて：

- **最後の `role=user` メッセージ**のみが新しいターンとして使用されます。
- それ以前の `user` / `assistant` / `tool` メッセージ（末尾のアシスタントプリフィルを含む）は無視されます。
- 可能な限り新しいユーザーメッセージを最後のメッセージとして送信してください。末尾の assistant/tool 行は再生されず無視されます。
- クライアント側の `system` / `developer` メッセージや OpenAI Responses の `instructions` は無視されます。バックエンドのシステムプロンプト、プロジェクトルール（`AGENTS.md`）、メモリ、Skills、MCP ツール、用語集のみが指示ソースとなります。
- リクエストの最後のメッセージとして新しいユーザーメッセージだけを送信してください。会話全体を再送（リプレイ）する必要はありません。

これは意図された仕様であり、薄いフロントエンドが WebUI に 1 件のメッセージを送信するのと同じ契約です。また、クライアント側の履歴ではサーバー側のセッション欠落を補えないことも意味します。`user` を省略すると、リクエストごとに新しいセッションが作成されます。

### 3.2 `user` がセッションキーになる

`user` は単なる不正利用追跡用の識別子ではなく、永続的なセッションキーです：

```json
{
  "model": "account/model",
  "user": "alice_chat_1",
  "messages": [{ "role": "user", "content": "このリポジトリを分析して" }]
}
```

- 同じ `user` 値：同じ JeikCode セッションを再開します。
- 異なる `user` 値：別の新しいセッションを作成します。
- 省略または空の `user`：そのリクエスト専用の一時的な `api-<uuid>` キーが生成されます。匿名リクエストがグローバルセッションを共有することはありません。

サーバーはこのキーを不変の `protocol_key` としてセッションと共に保存するため、WebUI 側でセッション名を変更しても API からの再開が壊れることはありません。レスポンスには解決された識別情報が常に含まれます：

```json
{
  "jeikcode": {
    "session_id": "6fe6640f-d69d-49cc-b581-d3e559d03753",
    "user": "alice_chat_1"
  }
}
```

`user` を設定できないクライアントは診断用に `jeikcode.session_id` を参照できますが、正式にサポートされる再開契約は `user` キーです。カスタムヘッダーや追加フィールドは不要です。

### 3.3 Auto モード（承認モーダルなし）

すべての `/v1/*` ターンは強制的に **Auto** 承認になります：

- `permission_request` や対話型承認モーダルは発生しません。
- `user_input_request` モーダルは発生しません。
- WebUI のグローバルモード切替（Plan / Build / Accept Edits）は API ターンに影響しません。
- モデルが `request_user_input` を呼び出した場合、その質問はアシスタントの最終テキストとして返され、ツール呼び出し自体は拒否扱いとなるため、モデルは次回のユーザーメッセージを待機します。API クライアントは次のユーザーメッセージを送信することで回答できます。

これは「モデルがプレーンテキストで質問する」モードです。リクエストがブラウザ操作待ちでブロックされることはありません。

### 3.4 ターン実行中の 2 回目のリクエストはプリエンプト（割り込み置換）する

これらのエンドポイントは「最新優先（latest-wins）」セマンティクスを採用しています：

- 最初のターンが実行中に同じ `user` で 2 回目のリクエストが送られると、最初のターンを停止します。
- サーバーは最初のターンのスナップショット／表示フラッシュの完了を待ってから、新しいターンを開始します。
- これは `/chat/steer` ではなく、WebUI の **Stop + Send** 経路（すでにキューされた steer カード上の「Send now」の `promote` 分岐）と同等です。
- 待機時間の上限は 60 秒です。古いターンが時間内に解放されない場合、リクエストは HTTP 409 `session_busy` を返します。

実行中のターンへの真の割り込みステアリング（mid-turn steering）はステートフルな対話機能であり、1 リクエスト／1 レスポンスの OpenAI/Anthropic 呼び出しでは表現できません。同一ターン内に 2 つのメッセージを送りたいクライアントは、WebUI または今後の明示的な steer チャネルを使用してください。

### 3.5 モデルとツール

- `model` はリクエストごとに解決されます。`/v1/models` の `account/model` ID に加え、生のワイヤモデル名や従来のカタログキーも受け付けます。レスポンスでは正規の `account/model` ID が返されます。
- JeikCode のバックエンドツールはサーバー上で実行され、ツール呼び出しはプロトコルのネイティブ形式でストリーミング返却されます。
- クライアントが渡したツール定義や `role=tool` 履歴は使用されません。クライアント側でのツールループを前提とするエージェントの場合、このエンドポイントはステートレスなモデルプロバイダーではないため、WebUI または専用のエージェント連携をご利用ください。
- 最新のユーザーメッセージに含まれる画像は選択されたモデル（テキスト専用モデルの場合は設定されたビジョン前処理モデル）へ転送されます。

### 3.6 ストリーミングと非ストリーミング

- `stream: true` はネイティブ SSE チャンク（`/v1/chat/completions`、`/v1/responses`）または Anthropic SSE イベントを返します。
- `stream: false` は 1 つの JSON レスポンスを返します。非ストリームコレクターはユーザー向けの最終回答を返却し、Todo-guard フォールバックを備えています。つまり、十分な回答のあとに todo ツールでターンが終了した場合は、短い締めくくりの文ではなくツール実行前の回答が選択されます。
- HTTP 接続を閉じると所有ターンがキャンセルされるため、クライアント側のタイムアウト後もトークンを消費し続けることはありません。

---

## 4. リクエスト例

### 4.1 OpenAI Chat Completions

```bash
curl -X POST http://127.0.0.1:13457/v1/chat/completions \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer your-token" \
  -d '{
    "model": "deepseek/flash",
    "user": "alice_chat_1",
    "messages": [
      {"role": "user", "content": "このコードベースのアーキテクチャを分析して"}
    ],
    "stream": true
  }'
```

同じ会話を続けるには、同じ `user` を指定し、新しいユーザーメッセージのみを送信します：

```bash
curl -X POST http://127.0.0.1:13457/v1/chat/completions \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer your-token" \
  -d '{
    "model": "deepseek/flash",
    "user": "alice_chat_1",
    "messages": [
      {"role": "user", "content": "次はデーモンのセッション受理経路に焦点を当てて"}
    ],
    "stream": true
  }'
```

### 4.2 OpenAI Responses

```bash
curl -X POST http://127.0.0.1:13457/v1/responses \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer your-token" \
  -d '{
    "model": "deepseek/flash",
    "user": "alice_responses_1",
    "input": "この変更で想定される失敗モードを要約して",
    "stream": true
  }'
```

`input` には文字列、または `message` / `input_text` アイテムの配列を指定できます。最新のユーザーターンでは `input_image` も受け付けます。`instructions` はワイヤレベルでは受理されますが無視されます（バックエンドのプロンプトが正となるため）。

### 4.3 Anthropic Messages

```bash
curl -X POST http://127.0.0.1:13457/v1/messages \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer your-token" \
  -d '{
    "model": "deepseek/flash",
    "user": "alice_anthropic_1",
    "max_tokens": 4096,
    "messages": [
      {"role": "user", "content": "セッションアウトラインパイプラインの仕組みを説明して"}
    ],
    "stream": true
  }'
```

同じ理由により、Anthropic の `system` フィールドも受理されますが無視されます。

### 4.4 モデル一覧とセッション一覧の取得

```bash
curl http://127.0.0.1:13457/v1/models \
  -H "Authorization: Bearer your-token"

curl "http://127.0.0.1:13457/v1/sessions?user=alice_chat_1" \
  -H "Authorization: Bearer your-token"
```

---

## 5. 互換性に関する注意事項

| 挙動 | 契約内容 |
| :--- | :--- |
| 通信フォーマット | ネイティブの OpenAI Chat Completions、OpenAI Responses、Anthropic Messages 形式 |
| 会話履歴 | サーバー側で管理；クライアント履歴は無視 |
| クライアントのシステムプロンプト | 無視 |
| クライアントツール／ツール結果 | 未使用；代わりに JeikCode バックエンドツールが実行される |
| セッション識別子 | `user` キー；同じキーで再開、異なるキーで新規セッション |
| `user` 未指定時 | 一時キー `api-<uuid>`；共有グローバルセッションはなし |
| 承認モード | 強制 Auto；権限確認モーダルやユーザー入力モーダルなし |
| 実行中の 2 回目のリクエスト | steer ではなくプリエンプト（停止＋新規ターン） |
| 非ストリーム最終回答 | 最後の実質的な回答（Todo-guard フォールバック付き） |
| 接続切断 | 所有ターンをキャンセル |

クライアントが会話を「忘れている」ように見える場合は、毎回同じ `user` キーを送信しているか、そしてクライアント自身の `messages` 履歴が再生されることを期待していないかを確認してください。`user` が省略された場合、各リクエストは意図的に新しいセッションになります。

---

## 6. トラブルシューティング

- **回答がクライアントのシステムプロンプトを無視する。** 仕様通りの動作です：バックエンドのプロンプトのみが唯一の権限を持ちます。
- **モデルが過去のクライアントメッセージを参照しない。** 仕様通りの動作です：最新のユーザーメッセージのみが受理されます。再開するには同じ `user` を再利用してください。
- **WebUI に想定と異なるセッションが表示される。** レスポンス内の `jeikcode.session_id` と `user` を確認してください。`user` を省略したため `api-<uuid>` キーでセッションが作成された可能性があります。
- **リクエストが 409 `session_busy` を返す。** 前のターンが 60 秒以内に解放されませんでした。WebUI から停止するか、現在のターンが落ち着いてから再試行してください。
- **クライアント側のツールループがハングする。** このエンドポイントはクライアントからのツール結果を受け付けません。サーバー側のツールまたは専用のエージェントクライアントを使用してください。
