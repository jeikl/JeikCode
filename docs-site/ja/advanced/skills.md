# Agent Skills エコシステム

JeikCode はモジュール化された Agent Skills に対応しています。Skill はドメインルール、ワークフロー、API 規約、プロンプトテンプレートを 1 つの再利用可能な単位にパッケージ化したもので、モデルが必要に応じて読み込んだり、ユーザーが明示的に挿入したりできます。

## 1. Agent Skill とは？

Skill は、**トリガー仕様、使用ガイドライン、ワークフローテンプレート**を含む独立したディレクトリです。モデルはタスクに合わせて Skill をマッチングし、ユーザーは入力欄やスラッシュコマンドメニューから呼び出すことができます。

## 2. Skill ディレクトリと優先順位

JeikCode は以下のディレクトリを優先度の低い順から高い順へスキャンします：

### グローバル

1. `~/.claude/skills`
2. `~/.agents/skills`
3. `~/.skills`
4. `~/.jeikcode/skills`（または `JEIKCODE_HOME` で設定されたディレクトリ）

### ワークスペース

1. `<workspace>/.claude/skills`
2. `<workspace>/.agents/skills`
3. `<workspace>/.skills`
4. `<workspace>/skills`
5. `<workspace>/.jeikcode/skills`

同名の Skill は後順のものが優先されるため、ワークスペースの `.jeikcode/skills` が最も高い優先順位を持ちます。エントリーファイルは `SKILL.md` または `skill.md`（大文字・小文字を区別しない）です。

カスタムスラッシュコマンドは Skill ではありません。`~/.jeikcode/commands/`、`<workspace>/.jeikcode/commands/`、`.claude/commands/`、`.agents/commands/` 配下のファイルは、ユーザー呼び出し専用のテンプレートです。

## 3. WebUI でのビジュアル管理

**システム設定 → MCP & Skills → Skills（System Settings → MCP & Skills → Skills）** を開くと、以下を行えます：

- グローバルとワークスペースのスコープ切り替え
- ローカル Skill の作成、編集、インポート、削除
- Skill のソースと説明の確認
- Skill の有効化または無効化
- 保存後の即座なホットリロード

サイドバーの **Skills** パネルでは素早い閲覧とオン／オフ切り替えが可能です。入力欄の `+` メニューからは `/<skill-name>` を挿入できます。ターミナルでは `/skills` で有効な Skill 一覧を表示し、`/reload` で再読み込みできます。

## 4. 無効化状態の保存先

Skill の無効化状態は以下のファイルに保存されます：

- **グローバル**：`$JEIKCODE_HOME/skills/disabled.json`
- **プロジェクト**：`<workspace>/.jeikcode/skills/disabled.json`

同名の Skill はいずれかのスコープで無効化されていると利用できなくなります。再び有効化するには該当エントリを削除してください。

## 5. `SKILL.md` のフォーマット

各 Skill は独立したディレクトリであり、エントリーファイルの先頭に YAML Frontmatter を記述します：

```markdown
---
name: code-review-expert
description: Null ポインタ、並行競合、リソースリークに対する徹底的なセキュリティ＆パフォーマンス監査を行います。
---

# コードレビュー専門家ガイド

プリンシパルエンジニアとして、提示されたコードをレビューしてください：

1. 並行処理：ロック粒度、デッドロック、共有状態
2. リソースライフサイクル：ファイル、接続、ストリーム
3. セキュリティ：SQL インジェクション、デシリアライズ、平文認証情報
4. パフォーマンス：不要なクローンと意図しない O(N²) ループ

## 出力要件
- 最も重大度の高い指摘事項を先頭に配置すること
- 行番号、修正案、変更前後の差分を含めること
```

## 6. 段階的構造と即時リロード

複雑な Skill は、コールドスタート時に過剰なコンテキストを読み込まないよう、リファレンスやスクリプトをサブディレクトリに分割してください：

```text
.skills/my-feature-expert/
├── SKILL.md
├── references/
│   └── api-spec.md
└── scripts/
    └── verify.sh
```

Skill 本文は `use_skill` を通じてそのまま読み込まれます。`$ARGUMENTS`、`$N`、`${SKILL_DIR}`、`` !`cmd` `` は Skill レイヤーでは展開されません。カスタムコマンドテンプレートは送信前にこれらのプレースホルダーを展開します。

WebUI 設定ページから保存するか `/reload` を実行すると、Skill は即座にリロードされ、プロセスを再起動しなくても次のターンから利用可能になります。
