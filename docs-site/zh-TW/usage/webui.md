# WebUI 與遠端存取

除了互動式終端機環境（TUI），JeikCode 還內建了基於網頁的圖形使用者介面。它不僅在瀏覽器中提供多輪對話與工作區管理的視覺化畫布，還能與終端機即時共用完全同步的活躍工作階段上下文，並支援橫跨區域網路與網際網路的彈性遠端存取。

---

## 啟動 WebUI 的方式

### 方式一：桌面應用程式（推薦）

安裝官方桌面應用程式（Windows / macOS / Linux）並直接啟動：

- **即時原生 GUI**：雙擊圖示即可開啟原生視窗，享用完整的對話與工作區功能；
- **自動全網域綁定與 Token**：桌面端背景伺服器預設綁定至 `0.0.0.0`，並自動產生高強度密碼學隨機存取 Token；
- **無縫本機與多裝置協作**：本機視窗會自動注入 Token 開啟。同一區域網路內的其他裝置（手機、平板、筆電）只需在瀏覽器開啟 `http://<your-ip>:13457/?token=<random-token>` 即可無縫協作。

---

### 方式二：從互動式終端機一鍵啟動

在任何活躍的 JeikCode 終端機工作階段中，直接輸入斜線指令：

```text
/webui
```

這會自動完成以下動作：
1. 在本機啟動輕量級 HTTP / WebSocket 伺服器（預設：`127.0.0.1:13457`）；
2. 開啟預設網頁瀏覽器前往 `http://127.0.0.1:13457/?token=<security-token>`；
3. 將你目前的終端機工作階段與瀏覽器介面即時雙向同步。

若要停止 WebUI 服務，請在終端機輸入：

```text
/webui stop
```

---

### 方式三：透過 CLI 指令直接啟動

在無頭伺服器環境中，或當你想跳過終端機 TUI 時，可直接透過命令列參數啟動：

```bash
# 在所有網路介面上監聽並設定驗證 Token（安全性：公開開放時必須設定 Token）
jeikcode --host 0.0.0.0 --port 13457 --token your-secret-token

# 或使用等價的 serve / daemon 子指令
jeikcode serve --host 0.0.0.0 --port 13457 --token your-secret-token

# 無 Token 模式（僅允許用於完全受信任且隔離的私人網路）
jeikcode --host 0.0.0.0 --port 13457 --no-token
```

> 🔒 **安全性要求**：當綁定至任何非迴圈位址（非 `127.0.0.1` 或 `localhost`）時，**伺服器會嚴格強制要求透過 `--token` 或 `JEIKCODE_SERVER_TOKEN` 環境變數提供存取 Token**。在對外介面上未設定 Token 啟動將會直接失敗並拒絕執行，以防未經授權的指令執行或檔案系統竄改。

---

## 安全的遠端與行動裝置存取指南

::: danger 安全第一：公開開放必須強制驗證
JeikCode 具備執行任意 Shell 指令與編輯本機程式碼檔案的權限。**對外公開時必須設定存取 Token，嚴格禁止開放未經驗證的公開連接埠。**
:::

### 方案一：私有覆蓋網路（EasyTier / Tailscale / WireGuard / P2P VPN）
1. 在開發機器與手機／筆電上安裝 EasyTier、Tailscale 或 WireGuard；
2. 將伺服器綁定至你的 VPN 位址：
   ```bash
   jeikcode --host <VPN-IP> --port 13457 --token your-token
   ```
3. 從行動裝置瀏覽器透過加密的 VPN IP 連線，零公開暴露風險。

### 方案二：SSH 連接埠轉發通道（SSH Tunnel）
在遠端雲端伺服器上開發時：

```bash
# 在本機工作站執行連接埠轉發
ssh -N -L 13457:127.0.0.1:13457 user@your-remote-server
```

接著在本機瀏覽器開啟 `http://127.0.0.1:13457/?token=...`，即可安全存取遠端工作階段。

### 方案三：Nginx 反向代理 + HTTPS + HTTP Basic Auth
當需要透過自訂網域提供共用存取時，請務必強制加上 SSL 加密與密碼驗證：

```nginx
location / {
    # 強制啟用基本 HTTP 驗證
    auth_basic "JeikCode Workspace";
    auth_basic_user_file /etc/nginx/.htpasswd;

    # 代理轉發至本機常駐服務
    proxy_pass http://127.0.0.1:13457;
    proxy_http_version 1.1;

    # 即時同步（Live Sync）必備的 WebSocket 標頭
    proxy_set_header Upgrade $http_upgrade;
    proxy_set_header Connection "upgrade";
    proxy_set_header Host $host;
    proxy_set_header X-Real-IP $remote_addr;
}
```

### 方案四：公網 IPv6 + DDNS + Token 存取（極速且推薦）
使用標準 `--host 0.0.0.0` 啟動時，JeikCode 預設會自動嘗試同時監聽 IPv4 與 IPv6（`[::]`）雙堆疊，無需繁瑣設定。目前多數家用寬頻與行動網路皆已配備原生公網 IPv6 位址：
1. **伺服器啟動（預設雙堆疊）**：
   ```bash
   # --host 0.0.0.0 會自動嘗試雙堆疊（IPv4 + IPv6）監聽並搭配安全 Token
   jeikcode --host 0.0.0.0 --port 13457 --token your-secret-token
   ```
2. **搭配動態 DNS（DDNS）**：如果你擁有網域名稱，可使用 DDNS 工具（如 DDNS-Go、Cloudflare DDNS 或雲端廠商 DNS）將主機的動態 IPv6 自動對應至子網域（例如 `jeik.yourdomain.com`）；
3. **極速直連存取**：從手機或遠端筆電直接造訪 `http://jeik.yourdomain.com:13457/?token=your-secret-token`（或 `http://[your-ipv6-address]:13457/?token=...`），免去第三方 VPN 額外開銷，並由你的密鑰 Token 確保安全。
