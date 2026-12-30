# JeikCode とは？

あなただけのエージェント。

JeikCode は、Rust で構築されたミニマルでキャッシュ効率を徹底追求し、高い自由度を備えた AI コーディングエージェントです。すべてのプロンプトはスリムなコンテキスト、積極的なキャッシュ活用、明確な意図のために設計されています。すべてのツールは作者によって繰り返し磨き上げられ、すべてのインタラクションと設計上の判断は、市場のほぼあらゆるエージェントを観察した経験から生まれています。

軽量モデルからフロンティアモデルまで幅広いツール志向モデル（Claude、Grok、DeepSeek、Step など）に加え、GPT や Mimo といったターミナル志向モデルにも対応しています。

## クロスプラットフォーム

JeikCode は Windows、Linux、macOS、OpenWrt、iStoreOS など、ほぼすべての一般的なプラットフォームに対応しています。デスクトップ、TUI、Web 上で動作し、わずか 512MB の一般的なルーター、Amlogic ボックス、Raspberry Pi、NAS デバイス、低スペックサーバー上でも稼働します。リモートアクセスは HTTP と HTTPS に対応しています。

<ProductFigure
  src="/images/product/desktop-workspace.png?v=2"
  alt="セッション、コードグラフ、Git 操作を備えた JeikCode デスクトップワークスペース"
  title="デスクトップワークスペース"
  description="セッション、コードグラフ、Git 操作、エディタを 1 つのワークスペースに統合。"
/>

ネイティブ SSH および強力な Bot Team モードもロードマップに含まれています。

## ミニマル

AI エージェントは、ただ小さければ優れているというわけではありません。

本格的にエージェントを構築した経験があれば、本当に重要なのは車輪の再発明、無駄な推論トレース、ツールエラー、フォーマットエラー、そしてコード側で解決できる構文互換性の問題を減らすことだとわかるはずです。モデルは問題そのものの解決に集中すべきです。なぜなら、そこが最もコストのかかる部分だからです。

## 高いキャッシュ効率

JeikCode のすべてのリクエストは、4 大 AI プロトコルの挙動に準拠しています。キャッシュヒット率は 97% 以上に達し、初回トークン生成速度を維持しながらコストを抑制します。

<ProductFigure
  src="/images/product/cache-hit-rate.png?v=2"
  alt="JeikCode のトークンおよびキャッシュ使用量パネル"
  title="キャッシュヒットとトークン使用量"
  description="各リクエスト後にコンテキスト、入力、キャッシュ、出力の使用状況を直接確認できます。"
/>

## スピード

私たちは、大きな人気を博したオープンソースのコードグラフ MCP である CodeGraph から着想を得ました。しかし本番環境では期待通りに機能しませんでした。自然言語よりもコードシンボルに偏重していたためです。

そこで作者は、そのアイデアを軸にローカルのベクトル化コードグラフツールである CodeExplore を開発しました。極めて抑制されたツールコンテキスト設計により、自然言語で直接コアビジネスコードを見つけ出すことができます。

## 完全なコントロール

Pi に匹敵する自由度を備えつつ、Pi のミニマリズムよりも抑制の効いた設計になっています。

JeikCode のすべてのプロンプト、ツール、MCP サーバー、Skill、グローバルルール、プロジェクトスコープをカスタマイズできます。Pi は優れたエージェント製品ですが、その推論体験はエージェントにとって扱いづらい面があります。極小のツール設計とコンテキスト構成によって、1 ステップで済むコマンドが 5 ステップの車輪の再発明になり、無関係なクォートエラーでさらに時間を浪費してしまいます。

<ProductFigureGrid
  :items="[
    {
      src: '/images/product/prompt-customization.png?v=2',
      alt: 'JeikCode のプロンプトとルール設定',
      title: 'プロンプトとルール',
      description: 'システムルール、実行戦略、プロンプトラッピングをグローバルまたはワークスペース単位で設定します。',
    },
    {
      src: '/images/product/mcp-configuration.png?v=2',
      alt: 'JeikCode の MCP サーバー管理',
      title: 'MCP サーバー',
      description: '外部ツール、接続状態、スコープを 1 か所で管理します。',
    },
    {
      src: '/images/product/context-compact.png?v=2',
      alt: 'JeikCode の Skills 管理',
      title: 'Skills',
      description: 'ドメイン知識を、必要に応じて有効化できる再利用可能なワークフローへ変換します。',
    },
  ]"
/>

## インタラクション

すべてのショートカットと細部の設計は、作者自身のペインポイントから生まれています。

エージェントからの質問には数字キーで回答し、Esc で戻り、Enter で送信でき、ターミナル同様の上下キーでコマンド履歴を辿れます。エディタは VS Code スタイルの Ctrl+Shift+V プレビュー編集にも対応しています。

一度 JeikCode に慣れてしまえば、他のあらゆるエージェントのショートカット設計に不満を感じるようになるはずです。

<ProductFigure
  src="/images/product/tui-session.png?v=2"
  alt="JeikCode ターミナル TUI セッション"
  title="ターミナル TUI"
  description="コマンド、ツール実行、会話履歴をキーボード中心の 1 つのフローで操作できます。"
/>

## モデルとプロトコル

JeikCode は OpenAI Chat Completions、OpenAI Responses、Anthropic Messages、Google Gemini プロトコルをネイティブサポートしており、これらのプロトコルを通じて Claude、GPT、DeepSeek、Grok、Step、Mimo などのモデルに接続できます。

## ロードマップ

- ネイティブ SSH アクセス
- 強力な Bot Team モード

## 次のステップ

- [JeikCode をインストールする](./installation)
- [クイックスタート](./getting-started)
- [モデルを設定する](./configuration)
