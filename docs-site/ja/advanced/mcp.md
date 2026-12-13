# Model Context Protocol

JeikCode は **Model Context Protocol (MCP)** をネイティブサポートしており、外部データベース、サードパーティ API、ブラウザ自動化、ファイルシステムなどのツールをエージェントに接続できます。

## 1. 設定ファイルの配置場所とスコープ

MCP 設定には 2 つのレイヤーがあります：

- **グローバル**：`$JEIKCODE_HOME/mcp.json`（デフォルトは `~/.jeikcode/mcp.json`）
- **ワークスペース**：`<workspace>/.jeikcode/mcp.json` が存在する場合はそれを使用し、なければ `<workspace>/.mcp.json`

ワークスペース設定は Git での共有に適しており、グローバル設定は個人用のツールやサービス向けです。同名の定義がある場合はワークスペース側の定義がグローバル側を上書きし、無効化状態は両レイヤー間でマージされます。

**システム設定 → MCP & Skills（System Settings → MCP & Skills）** を開き、**Global / Workspace** を切り替えて各レイヤーを管理できます。グローバルビューにワークスペースの上書きが混ざることはありません。

## 2. WebUI での管理とステータス確認

**システム設定 → MCP & Skills（System Settings → MCP & Skills）** では以下を行えます：

- グローバル / ワークスペースのスコープ切り替え
- フォーム編集および JSON 編集
- 有効化、無効化、信頼（trust）、再接続の制御
- 接続ステータスおよびツールカタログの検査
- JeikCode を再起動せずに保存後即座にホットリロード

サイドバーの **MCP** パネルは、Running / Failed / Blocked の状態を素早く確認するのに便利です。信頼されていないリポジトリのプロジェクト設定はブロックされます。Settings で信頼するか、ターミナルで `/mcp trust` を実行してください。

## 3. CLI クイックセットアップ

```bash
# 現在のワークスペースに追加（.jeikcode/mcp.json 優先、なければ .mcp.json）
jeikcode mcp add playwright npx @playwright/mcp@latest

# グローバル ~/.jeikcode/mcp.json に追加
jeikcode mcp add playwright npx -y @playwright/mcp@latest --global

# 特定のワークスペースを対象に指定
jeikcode mcp add playwright npx @playwright/mcp@latest -C /path/to/repo

# GitHub 公式リモート MCP
jeikcode mcp add-github-oauth github --global
jeikcode mcp login github
```

よく使うコマンド：

```bash
jeikcode mcp list
jeikcode mcp reload
jeikcode mcp trust
```

## 4. `scope` ライフサイクルモード

`scope` は接続およびプロセスの境界を制御します：

```json
{
  "mcpServers": {
    "playwright": {
      "command": "npx",
      "args": ["-y", "@playwright/mcp@latest"],
      "scope": "session"
    },
    "filesystem": {
      "command": "npx",
      "args": ["-y", "@modelcontextprotocol/server-filesystem", "/workspace"],
      "scope": "project"
    },
    "shared-search": {
      "url": "https://mcp.example.com/mcp",
      "scope": "global"
    }
  }
}
```

- **`project`（デフォルト）**：1 つのワークスペース内のフォアグラウンドセッション、バックグラウンドセッション、ターミナルがプロジェクトプール経由で接続を共有します。
- **`session`**：各セッションに独立したトランスポートとプロセスが割り当てられます。ブラウザのログイン状態やデザイナーなど、ステートフルなサービスに適しています。
- **`global`**：グローバル設定で宣言され、ワークスペースを跨いで共有されます。ステートレスな共通ツールに適しています。

## 5. プロセスライフサイクルと同時実行制御

セッションが `[mcp.session] idle_ttl_secs`（デフォルトは 600 秒）を超えてアイドル状態のままになると、JeikCode はセッションスコープの MCP プロセスを終了し、次回の呼び出し時に再起動します。セッションを削除するか JeikCode を終了すると、すべての MCP プロセスがクリーンアップされます。

各サーバーは `maxConcurrentCalls` で同時呼び出し数を制限できます（デフォルトは `8`、`1–64` を指定可能）。ステートフルなサービスには `1` を指定し、ステートレスなクエリにはデフォルト値のままにしてください。
