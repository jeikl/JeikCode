# 互動式提問與執行確認

為了避免模型在存在多種架構路線時擅自猜測或進行破壞性變更，JeikCode 整合了**互動式使用者釐清**與**動作核准關卡**。

---

## 互動式釐清（`request_user_input`）

當任務需求不明確、存在多種可行方案，或缺少特定密鑰／憑證時，JeikCode 會主動提示輸入：

```text
? Please select the migration strategy:
  ❯ 1. Strategy A: Smooth migration with backward-compatible deprecation
    2. Strategy B: Breaking refactor directly to the new architecture
    3. Strategy C: Custom user approach
```

### 支援的提問格式
1. **單選（Single Choice）**：在互斥的架構或設定選項中選出單一項目；
2. **多選（Multiple Choice）**：勾選多個要納入的元件、旗標或測試套件；
3. **文字輸入（Text Input）**：安全提示輸入尚未設定的 API Token、自訂連接埠號或檔案路徑。

在終端機中可使用方向鍵、空白鍵與 Enter 操作，或在 WebUI 中直接點擊互動卡片按鈕。

---

## 動作核准關卡

JeikCode 依風險等級將操作分類，以提供嚴格的安全邊界：

### 1. 自動核准的唯讀動作
- 檢視檔案與目錄結構（`read`）、搜尋模式（`grep`）、比對路徑（`glob`）；
- 透過 AST 程式碼圖譜追蹤符號（`code_explore`）；
- 安全的唯讀 Shell 指令（例如 `git status`、`cargo check`）。

### 2. 受保護的破壞性動作
- 大規模目錄刪除或批次檔案重寫；
- 危險的 Shell 呼叫（`rm -rf`、終止處理程序、權限提升）；
- 將未驗證的酬載傳送至不受信任端點的對外網路請求。

觸發受保護動作時，終端機與 WebUI 都會醒目提示變更差異或指令內容，並暫停執行直到你明確授予核准。
