# API 相容端點（OpenAI、Anthropic）

透過 `jeikcode --host` 或 `jeikcode serve` 啟動時，JeikCode 會在與 WebUI 相同的連接埠上提供標準 LLM 相容 HTTP 端點。第三方用戶端、IDE 外掛程式、翻譯工具與自動化 Agent 都能使用現有 SDK 直接連線。

這些端點**並非無狀態轉發代理**。JeikCode 是有狀態的 Agent 後端：提示詞、歷史紀錄、工具、待辦清單、上下文壓縮與大綱全都由伺服器端維護。一次請求的行為就如同使用者在 WebUI 輸入欄輸入訊息並按下「傳送」一樣——僅會納入最新的使用者訊息，其餘一切流程皆由後端接手管理。

---

## 1. 支援的端點

| 方法 | 路徑 | 協定與說明 |
| :--- | :--- | :--- |
| `POST` | `/v1/chat/completions` | **OpenAI Chat Completions** 相容協定（支援 SSE 串流、思考區塊、工具呼叫） |
| `POST` | `/v1/responses` | **OpenAI Responses** 相容協定 |
| `POST` | `/v1/messages` | **Anthropic Claude Messages** 協定 |
| `GET` | `/v1/models` | 列出所有已掛載模型（ID 格式為 `account/model`） |
| `GET` | `/v1/anthropic/models` | Anthropic 格式的模型清單（同樣使用 `account/model` ID） |
| `GET` | `/v1/models/{id}` | 取得單一模型資訊（相容含斜線 ID） |
| `GET` | `/v1/sessions` | 列出 JeikCode 工作階段；可透過 `?user=<session-key>` 篩選 |
| `GET` | `/v1/sessions/{id}` | 依 UUID、前綴或精確 `user` 鍵讀取單一工作階段 |

三個對話端點皆接受各自原生的傳輸格式，並回傳各自原生的回應／SSE 結構。JeikCode 專屬中繼資料以附加欄位形式置於 `jeikcode` 物件下，標準 SDK 解析器可直接忽略。

---

## 2. 驗證

請帶入啟動時設定的 Bearer Token：

```http
Authorization: Bearer <your-token>
```

僅當常駐程式以 `--no-token` 啟動時，才可省略此標頭。

---

## 3. 對話語意

### 3.1 僅納入最新的使用者訊息

對話歷史完全由後端持有。對於每一次請求：

- 僅採用**最後一則 `role=user` 訊息**作為新回合；
- 更早的 `user` / `assistant` / `tool` 訊息，包含尾部的 assistant prefill，一律忽略；
- 建議盡可能將新的 user 訊息放在最後一則；尾部的 assistant/tool 項目會被忽略而不會重播；
- 用戶端的 `system` / `developer` 訊息與 OpenAI Responses 的 `instructions` 一律忽略。後端系統提示詞、專案規則（`AGENTS.md`）、記憶、Skills、MCP 工具與同義詞庫才是唯一的指令來源；
- 請將新的 user 訊息作為請求的最後一則訊息傳送，切勿重播整段歷史對話。

這是刻意設計的契約：與精簡前端向 WebUI 傳送單一訊息的規範完全一致。這也代表用戶端歷史無法補救缺少的伺服器端工作階段——若省略 `user`，每次請求都會成為一個全新的工作階段。

### 3.2 `user` 即為工作階段鍵（Session Key）

`user` 是持久化的工作階段鍵，而不僅僅是濫用追蹤識別碼：

```json
{
  "model": "account/model",
  "user": "alice_chat_1",
  "messages": [{ "role": "user", "content": "Analyze this repository" }]
}
```

- 相同的 `user` 值：恢復同一個 JeikCode 工作階段；
- 不同的 `user` 值：建立不同的工作階段；
- 省略或留空的 `user`：為該次請求產生暫時性的 `api-<uuid>` 鍵。匿名請求絕不會共用任何全域工作階段。

伺服器會將該鍵作為不可變的 `protocol_key` 與工作階段一併儲存，因此在 WebUI 中重新命名工作階段不會破壞 API 恢復機制。回應一律包含解析後的身份識別：

```json
{
  "jeikcode": {
    "session_id": "6fe6640f-d69d-49cc-b581-d3e559d03753",
    "user": "alice_chat_1"
  }
}
```

無法設定 `user` 的用戶端可讀取 `jeikcode.session_id` 進行診斷，但正式支援的恢復契約依然是 `user` 鍵。無需額外自訂標頭或欄位。

### 3.3 Auto 模式，不彈出核准視窗

每個 `/v1/*` 回合皆強制採用 **Auto** 核准模式：

- 不會產生 `permission_request`，也不會出現互動式核准對話框；
- 不會產生 `user_input_request` 對話框；
- WebUI 的全域模式切換（Plan / Build / Accept Edits）不會影響 API 回合；
- 當模型呼叫 `request_user_input` 時，提問內容會作為助理的最終文字回傳，且該工具呼叫會標記為 declined，使模型等待下一則使用者訊息。API 用戶端只需傳送下一則 user 訊息即可回答。

這就是「模型以純文字提問」的模式。請求絕不會因等待瀏覽器互動而阻塞。

### 3.4 回合執行中收到第二筆請求會觸發搶占

這些端點採用 latest-wins 語意：

- 當第一回合仍在執行時，若收到相同 `user` 的第二筆請求，系統會停止第一回合；
- 伺服器會等待第一回合的快照／顯示重新整理落盤完成，接著啟動新回合；
- 這等同於 WebUI 的**停止 + 傳送**路徑（已排隊轉向卡片上「立即傳送」的 `promote` 分支），而非 `/chat/steer`；
- 等待上限為 60 秒。若舊回合無法及時釋放，請求會回傳 HTTP 409 `session_busy`。

真正的回合中轉向（mid-turn steering）屬於有狀態互動功能，無法在單次請求／單次回應的 OpenAI/Anthropic 呼叫中自然表達。需要在同一回合內傳送兩則訊息的用戶端，應使用 WebUI 或未來的專屬 steer 通道。

### 3.5 模型與工具

- 每次請求都會重新解析 `model`。系統接受 `/v1/models` 回傳的 `account/model` ID，也接受裸線模型名稱與舊版目錄鍵值。回應會回傳標準的 `account/model` ID；
- JeikCode 的後端工具會在伺服器端執行；工具呼叫會以協定的原生格式串流回傳；
- 不會使用用戶端提供的工具定義與 `role=tool` 歷史紀錄。如果你的 Agent 預期使用用戶端工具迴圈，此端點並非無狀態模型提供商——請改用 WebUI 或專屬 Agent 整合方案；
- 最新 user 訊息中的圖片會轉發給所選模型（若模型僅支援純文字，則交由設定的視覺前處理器處理）。

### 3.6 串流與非串流

- `stream: true` 會回傳原生 SSE 區塊（`/v1/chat/completions`、`/v1/responses`）或 Anthropic SSE 事件。
- `stream: false` 會回傳單一 JSON 回應。非串流收集器會交付最終面向使用者的回答，並搭配 Todo 保護回退機制：若回合在輸出實質回答後以 todo 工具收尾，系統會選取工具呼叫前的實質回答，而非簡短的結尾客套話。
- 關閉 HTTP 連線會取消對應回合，因此用戶端逾時不會繼續消耗 Token。

---

## 4. 範例

### 4.1 OpenAI Chat Completions

```bash
curl -X POST http://127.0.0.1:13457/v1/chat/completions \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer your-token" \
  -d '{
    "model": "deepseek/flash",
    "user": "alice_chat_1",
    "messages": [
      {"role": "user", "content": "Analyze the architecture of this codebase"}
    ],
    "stream": true
  }'
```

使用相同的 `user` 並僅傳送新的 user 訊息，即可接續同一場對話：

```bash
curl -X POST http://127.0.0.1:13457/v1/chat/completions \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer your-token" \
  -d '{
    "model": "deepseek/flash",
    "user": "alice_chat_1",
    "messages": [
      {"role": "user", "content": "Now focus on the daemon session admission path"}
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
    "input": "Summarize the likely failure modes of this change",
    "stream": true
  }'
```

`input` 可為字串，或由 `message` / `input_text` 項目組成的陣列；最新使用者回合亦支援 `input_image`。傳輸層接受 `instructions` 欄位但會予以忽略，因為後端提示詞才具權威性。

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
      {"role": "user", "content": "Explain the session outline pipeline"}
    ],
    "stream": true
  }'
```

基於相同原因，Anthropic 的 `system` 欄位雖可傳入但會被忽略。

### 4.4 列出模型與工作階段

```bash
curl http://127.0.0.1:13457/v1/models \
  -H "Authorization: Bearer your-token"

curl "http://127.0.0.1:13457/v1/sessions?user=alice_chat_1" \
  -H "Authorization: Bearer your-token"
```

---

## 5. 相容性說明

| 行為 | 契約規範 |
| :--- | :--- |
| 傳輸格式 | 原生 OpenAI Chat Completions、OpenAI Responses 與 Anthropic Messages 格式 |
| 對話歷史 | 由伺服器維護；忽略用戶端歷史 |
| 用戶端系統提示詞 | 忽略 |
| 用戶端工具 / 工具結果 | 不使用；改為執行 JeikCode 後端工具 |
| 工作階段識別 | `user` 鍵；同鍵恢復工作階段，異鍵建立新工作階段 |
| 缺少 `user` | 暫時性 `api-<uuid>`；無共用全域工作階段 |
| 核准模式 | 強制 Auto；不彈出權限或使用者輸入視窗 |
| 執行中收到第二筆請求 | 搶占（停止 + 新回合），而非 steer |
| 非串流最終回答 | 最後一段實質回答，搭配 Todo 保護回退機制 |
| 連線中斷 | 取消所屬回合 |

若用戶端看起來像「忘記」了先前的對話，請確認它在每次請求中皆傳送相同的 `user` 鍵，且不要預期系統會重播其自身的 `messages` 歷史。省略 `user` 時，每次請求都會刻意建立全新的工作階段。

---

## 6. 疑難排解

- **回答忽略了用戶端的系統提示詞。** 這是預期行為：後端提示詞是唯一的權威來源。
- **模型看不到先前的用戶端訊息。** 這是預期行為：系統僅納入最新的使用者訊息。請重複使用相同的 `user` 鍵以恢復工作階段。
- **WebUI 顯示的工作階段與預期不符。** 請檢查回應中的 `jeikcode.session_id` 與 `user`；若省略了 `user`，工作階段可能建立於 `api-<uuid>` 鍵下。
- **請求回傳 409 `session_busy`。** 上一回合未能在 60 秒內釋放。請從 WebUI 停止該回合，或待目前回合結束後重試。
- **用戶端工具迴圈卡住。** 此端點不接受用戶端工具結果。請使用伺服器端工具或專屬的 Agent 用戶端。
