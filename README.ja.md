<div align="center">
  <img src="./assets/jeikcode-logo.svg" alt="JeikCode Logo" width="120" />
  <h1>JeikCode: ネイティブコードグラフ · 極限KVキャッシュ · クロスプラットフォーム統合エージェント（TUI / WebUI / デスクトップ）</h1>
  <p><strong>ネイティブコードグラフ · 98–99% KVキャッシュ保護 · クロスプラットフォーム統合エージェント (TUI, WebUI, Desktop) · 高速自己修復</strong></p>
  <p>
    <em>複雑な本番ソフトウェア開発のために設計された次世代の自律型AIコーディングエージェント — コンテキスト肥大化、ツールエラー、キャッシュ消失を一掃します。</em>
  </p>
  <p>
    <a href="./README.md"><strong>English (Default)</strong></a> · <a href="./README.zh-CN.md"><strong>简体中文</strong></a> · <a href="./README.zh-TW.md"><strong>繁體中文</strong></a> · <strong>日本語</strong> · <a href="./README.ko.md"><strong>한국어</strong></a> · <a href="./README.ru.md"><strong>Русский</strong></a> · <a href="./README.fr.md"><strong>Français</strong></a> · <a href="./README.es.md"><strong>Español</strong></a> · <a href="./README.de.md"><strong>Deutsch</strong></a> · <a href="./README.ar.md"><strong>العربية</strong></a> · <a href="./README.vi.md"><strong>Tiếng Việt</strong></a>
  </p>
  <p>
    <a href="https://github.com/jeikl/JeikCode/releases" target="_blank">
      <img src="https://img.shields.io/github/v/release/jeikl/JeikCode?color=blue&label=version" alt="version">
    </a>
    <img src="https://img.shields.io/badge/rust-1.93%2B-orange.svg" alt="rust">
    <img src="https://img.shields.io/badge/license-Commercial%20Use%20Requires%20Authorization-blue.svg" alt="license">
    <img src="https://img.shields.io/badge/platform-macOS%20%7C%20Linux%20%7C%20Windows-lightgrey.svg" alt="platform">
    <a href="https://github.com/jeikl/JeikCode" target="_blank">
      <img src="https://img.shields.io/github/stars/jeikl/JeikCode?style=social" alt="GitHub Stars"/>
    </a>
  </p>
  <p>⭐ <a href="https://jeikcode.top"><strong>公式ウェブサイトとドキュメント</strong></a></p>
</div>

---

## ✨ 主な特徴

JeikCode は実際のリポジトリ向けに作られた Rust ベースの AI コーディングエージェントです。自然言語によるコードグラフ検索、安定したプロンプトキャッシュ、カスタマイズ可能なツール体系をターミナル、デスクトップ、WebUI で提供します。

- **CodeExplore**: 自然言語でシンボル、呼び出しチェーン、依存関係を検索。
- **安定キャッシュ**: プロンプトのプレフィックスを安定させ、レイテンシとトークンコストを削減。
- **軽量ツール**: 繰り返し作業と回避可能なツールエラーを削減。
- **クロスプラットフォーム制御**: TUI、WebUI、デスクトップ、ヘッドレスサーバーで同じエージェントを使用でき、プロンプト、ツール、MCP、Skills をカスタマイズ可能。

<p align="center">
  <img src="./assets/jeikcode-desktop.png" width="900" alt="JeikCode Desktop ワークスペース" />
</p>

## 🚀 インストールとクイックスタート

[👉 **中国本土からダウンロードする場合はこちらをクリック（公式サイト＆ミラー）**](https://jeikcode.top)

### 1. ワンラインインストール＆AI おまかせ導入（推奨）

**AI に任せてインストール（下のプロンプトを AI アシスタントに送信）**

```text
ユーザーの JeikCode インストールを支援してください。不明な場合は OS とアーキテクチャを確認し、デスクトップ + TUI か TUI のみのどちらを希望するか質問して推奨案を提示してください: https://jeikcode.top/ja/guide/installation.html
```

**ワンラインインストール（デスクトップ + TUI を自動インストール）**

```bash
# Linux / macOS / OpenWrt
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh
```

```powershell
# Windows (PowerShell)
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

> ヘッドレス機器（ボックス、NAS、ソフトルーター）は CLI バイナリのみで動作します。詳細は [インストールガイド](https://jeikcode.top/ja/guide/installation) を参照。

### 2. デスクトップアプリケーションの手動インストール

WebUI を内蔵し、`jeikcode` CLI を自動で PATH に追加するクロスプラットフォーム・デスクトップアプリ：

| OS / アーキテクチャ | インストーラー | 説明 |
| :--- | :--- | :--- |
| **Windows** (64-bit) | [📥 **Windows インストーラー (.exe) をダウンロード**](https://github.com/jeikl/JeikCode/releases/latest) | グラフィカルセットアップ |
| **macOS** (Apple Silicon / Intel) | [🍏 **macOS インストーラー (.dmg) をダウンロード**](https://github.com/jeikl/JeikCode/releases/latest) | Apple Mac 対応 |
| **Linux** (x64: Debian / Ubuntu / 汎用) | [🐧 **Linux パッケージ (.deb / .AppImage) をダウンロード**](https://github.com/jeikl/JeikCode/releases/latest) | スタンドアロン実行ファイル |

> 🍎 **macOS で「壊れているため開けません」と表示された場合**：
> アプリを `/Applications` にドラッグした後、ターミナルで次を実行：
> `xattr -cr "/Applications/JeikCode Desktop.app"`

---

## 🖼️ 製品プレビュー

### CodeExplore

WebUI で `/init` と入力すると、現在のワークスペースのコードグラフを直接構築できます。

<p align="center">
  <img src="./assets/jeikcode-codegraph.png" width="900" alt="WebUI からコードグラフを構築" />
</p>

### キャッシュ効率

各リクエスト後にトークンとキャッシュの使用量を確認できます。

<p align="center">
  <img src="./assets/jeikcode-cache.png" width="900" alt="JeikCode キャッシュ命中統計" />
</p>

---

## 💡 クイックスタート

任意のコードベースに移動して起動：

```bash
cd /path/to/your/project
jeikcode
```

よく使う CLI オプション：
```bash
# 指定ディレクトリで起動
jeikcode -C /path/to/project

# ブラウザで WebUI を開く
jeikcode webui

# 前回のセッションを継続
jeikcode -c

# ヘッドレス自動実行（CI/CD やスクリプト向け）
jeikcode -p "Investigate and fix OAuth callback 404 issue"

# 最新版へワンクリック更新
jeikcode update
```

---

## 📝 変更履歴 (Changelog)

> 完全な履歴は [CHANGELOG.md](./CHANGELOG.md) と [GitHub Releases](https://github.com/jeikl/JeikCode/releases) を参照。

---

## ☕ サポートとスポンサー

JeikCode が開発効率の向上に役立つと感じたら、プロジェクトの継続的な開発とオープンソース維持へのご支援を歓迎します！

<div align="center">
  <img src="./assets/jeikpaypal.jpg" width="220" alt="PayPal Sponsor QR Code" style="border-radius: 8px; box-shadow: 0 4px 12px rgba(0,0,0,0.15);" />
</div>

---


## 📄 ライセンス

このプロジェクトは **JeikCode Commercial Authorization License** を採用しています。非商用の利用・改変・配布は自由です。商用利用には作者の事前の書面による許可が必要です。詳細は [LICENSE](./LICENSE) を参照してください。
