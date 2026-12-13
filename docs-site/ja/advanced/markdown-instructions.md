# プロジェクト指示とプロンプトテンプレート

JeikCode はシステムプロンプト、プロジェクトルール、ユーザー設定、永続メモリを個別のレイヤーで管理します。グローバル設定は `~/.jeikcode/` 配下に、プロジェクト設定はワークスペースルートまたは `.jeikcode/` に配置されます。変更は自動的にホットリロードされます。

## 1. プロンプトブロックとスコープ

システムプロンプトは 2 つのスコープから読み込まれる純粋な Markdown モジュールです：

- **グローバル**：`~/.jeikcode/prompts/*.md`
- **ワークスペース**：`<workspace>/.jeikcode/prompts/*.md`
- **順序と有効化切り替え**：各ディレクトリの `order.json` がモジュールの並び順、有効状態、ロール、初回ユーザークエリ時の挙動を記録します。

デフォルトモジュールには `System Rules.md`、`Command Execution.md`、`Explore Strategy.md` が含まれ、さらに最初の実際のユーザーメッセージの前に組み込みのユーザー領域アセット `Toolcall Batch.md` が注入されます。`Environment` は組み込みの読み取り専用ランタイム情報であり、ディスク上にファイルは存在しません。

**システム設定 → プロンプト（System Settings → Prompts）** では、グローバルとワークスペースの切り替え、モジュールの編集、ドラッグによる並び替え、ブロックの有効／無効化、`user-wrap` および初回ユーザー入力のプレビューを行えます。

## 2. プロジェクト指示とグローバル設定

### プロジェクト指示

JeikCode はワークスペースルートから以下の順序（大文字・小文字を区別しない）で最初に見つかった空でないファイルを選択します：

1. `AGENTS.md`
2. `.jeikcode.md`
3. `JEIKCODE.md`
4. `CLAUDE.md`

プロジェクト指示は `<project_instructions>` として注入され、コーディングスタイル、ブランチルール、アーキテクチャ制約、テスト要件を定義します。プロジェクトルールはグローバルの個人設定やデフォルトのシステムルールよりも優先されます。

### グローバル個人設定

プロジェクトを横断する個人設定は以下の場所に保存されます：

- `~/.jeikcode/preferences/AGENTS.md`
- `~/.jeikcode/preferences/JEIKCODE.md`

従来のルート直下ファイルは自動的に `preferences/` へ移行されます。グローバル設定は `<user_preferences>` として注入され、プロジェクトルールと競合しない場合にのみ適用されます。

### キャッシュの安定性

プロジェクト指示、グローバル設定、ナレッジパックはセッション全体を通して安定して維持されます。コンパクションによって破棄されることはなく、Prompt Caching のプレフィックスが保護されます。

## 3. ユーザープロンプトラッパー（`user-wrap.md`）

`user-wrap.md` は送信されるすべてのユーザー入力を自動的にラップします。解決順序は以下の通りです：

1. `<workspace>/.jeikcode/preferences/user-wrap.md`
2. `<workspace>/user-wrap.md`
3. `~/.jeikcode/preferences/user-wrap.md`

テンプレートには <span v-pre><code>{{input}}</code></span> プレースホルダーを含める必要があります：

::: v-pre
```markdown
以下のリクエストに対する実装案を提案してください：

{{input}}

要件：
1. 後方互換性を維持すること
2. 変更後に関連テストを実行すること
3. 結果を日本語で説明すること
```
:::

保存した変更は、再起動することなく次のユーザー入力から適用されます。

## 4. 永続メモリ（`memory.md`）

メモリにはセッションを跨いで保持したい技術的事実、プライベートレジストリ、個人設定を保存します：

- **グローバル**：`~/.jeikcode/preferences/memory.md`
- **プロジェクト**：`<workspace>/.jeikcode/preferences/memory.md`

ターミナルからのクイック記録：

```text
/remember このサービスのすべての API レスポンスは ApiResponse<T> でラップすること
/remember -g すべてのコミットで Conventional Commits を使用すること
```

メモリは `sacred_floor` 保護下の `synthetic User` メッセージとして注入され、複数ターンや `/compact` を経ても利用可能な状態を維持します。

## 5. WebUI でのビジュアル管理

**システム設定 → プロンプト（System Settings → Prompts）** では以下を利用できます：

- グローバル / ワークスペースのスコープ切り替え
- Markdown モジュールの編集、並び替え、有効／無効切り替え
- `user-wrap` および初回ユーザー入力のプレビュー
- 未保存変更の警告および `Ctrl+S` / `Cmd+S` 保存
- GitHub 共同作成者（co-authorship）指定トグル

従来通り、ターミナルで `/init` を実行してプロジェクトの `AGENTS.md` を生成したり、Markdown ファイルを直接編集したりすることも可能です。
