# 開機自啟與遠端存取

JeikCode 可作為全天候執行的背景服務，部署在實體機器、雲端伺服器、NAS 或路由器上。你可以透過桌面應用程式或 WebUI 的遠端存取面板進行管理。

## 桌面端開機自啟

開啟桌面應用程式的**系統設定**並啟用**登入時啟動**。Windows 會在登入後於系統匣以靜默方式啟動 JeikCode；macOS 則會使用 `launchd` Launch Agent。

## CLI 背景服務

從互動式終端機啟動伺服器時，JeikCode 會詢問是否要註冊為原生系統服務：

```bash
jeikcode --host 0.0.0.0 --port 13457 --token your-secure-token
# 等價寫法：
jeikcode serve --host 0.0.0.0 --port 13457 --token your-secure-token

# 列出已安裝的 JeikCode 背景服務
jeikcode server list

# 停止並移除服務
jeikcode server uninstall <SERVICE_ID>
```

確認後，JeikCode 會自動設定該平台的系統服務：

- **Linux**：建立 `systemd` unit；
- **OpenWrt / iStoreOS**：建立 `procd` 服務；
- **macOS**：建立使用者層級的 `launchd` Agent；
- **Windows**：建立登入工作，以靜默方式啟動 JeikCode。

非互動式環境會略過設定精靈，讓伺服器保持於前景執行。

## WebUI 遠端存取

桌面應用程式與 WebUI 皆包含**遠端存取**面板，可設定以下項目：

- 監聽位址：`127.0.0.1` 或 `0.0.0.0`；
- 連接埠，預設為 `13457`；
- 存取 Token；
- HTTP 或 HTTPS；
- HTTPS 憑證模式：區域網路自簽憑證、網域 ACME 或自訂 PEM。

啟用遠端存取後，面板會顯示可複製的區域網路或公網網址。非迴圈監聽預設需要存取 Token；僅當你明確停用驗證時，才允許無 Token 存取。
