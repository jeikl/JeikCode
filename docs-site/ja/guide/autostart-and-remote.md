# 自動起動とリモートアクセス

JeikCode は物理マシン、クラウドサーバー、NAS、ルーター上で常時稼働するバックグラウンドサービスとして実行できます。デスクトップアプリまたは WebUI のリモートアクセスパネルから管理できます。

## デスクトップの自動起動

デスクトップアプリで **システム設定（System Settings）** を開き、**ログイン時に起動（Launch at login）** を有効にします。Windows ではサインイン後にトレイでサイレント起動し、macOS では `launchd` Launch Agent を使用します。

## CLI バックグラウンドサービス

対話型ターミナルからサーバーを起動すると、JeikCode はネイティブサービスとして登録するかどうかを確認します：

```bash
jeikcode --host 0.0.0.0 --port 13457 --token your-secure-token
# 同等のコマンド：
jeikcode serve --host 0.0.0.0 --port 13457 --token your-secure-token

# インストール済みの JeikCode バックグラウンドサービス一覧を表示
jeikcode server list

# サービスを停止して削除
jeikcode server uninstall <SERVICE_ID>
```

確認後、JeikCode はプラットフォームに応じたサービスを自動設定します：

- **Linux**: `systemd` ユニット
- **OpenWrt / iStoreOS**: `procd` サービス
- **macOS**: ユーザーレベルの `launchd` Agent
- **Windows**: JeikCode をサイレント起動するログオンタスク

非対話環境ではセットアップウィザードがスキップされ、サーバーはフォアグラウンドで実行されたままになります。

## WebUI リモートアクセス

デスクトップアプリと WebUI の両方に **リモートアクセス（Remote Access）** パネルがあり、以下を設定できます：

- リッスンアドレス：`127.0.0.1` または `0.0.0.0`
- ポート：デフォルトは `13457`
- アクセストークン
- HTTP または HTTPS
- HTTPS 証明書モード：LAN 自己署名、ドメイン ACME、またはカスタム PEM

リモートアクセスを有効にすると、パネルにコピー可能な LAN 用またはパブリック用の URL が表示されます。非ループバックアドレスでのリッスンにはデフォルトでトークンが必要であり、認証を明示的に無効化した場合のみトークンなしアクセスが許可されます。
