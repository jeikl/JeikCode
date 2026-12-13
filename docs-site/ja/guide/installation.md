# クイックインストール（ターミナル / デスクトップ / スタンドアロン）

JeikCode は同一の Rust コアから 2 つの製品ラインを提供しています。

- **Headless** — 組み込み WebUI、HTTP API、ホストサービス登録、自動アップデータを備えた自己完結型の単一 `jeikcode` バイナリです。組み込み機器、NAS、サーバー、CI 環境に最適です。
- **Desktop** — GUI マシン向けの Tauri シェルです。同じ WebUI を開き、CLI を `PATH` に追加します。

## デスクトップ版のダウンロード

デスクトップアプリは **Windows、macOS、Linux** に対応しています。

[JeikCode デスクトップインストーラーをダウンロード](https://github.com/jeikl/JeikCode/releases/latest)

> macOS で「破損しているため開けません」と表示される場合の対処法: アプリを `/Applications` にドラッグした後、`xattr -cr "/Applications/JeikCode Desktop.app"` を実行してください。

## ターミナルコマンドライン（Terminal / TUI）

コアエンジンは Rust で記述されており、x64 / ARM64 環境の Linux、macOS、Windows、OpenWrt に対応しています。

```bash [Linux / macOS / OpenWrt]
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh
```

```powershell [Windows (PowerShell)]
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

インストーラーは OS と CPU アーキテクチャを自動検出し、リリースマニフェストを読み取って SHA256 とファイルサイズを検証したうえで単一バイナリをインストールします。

## スタンドアロンバイナリ＆ソースからのビルド

リリースアセットは**ターゲットごとに 1 つの実行ファイル**（Windows では `.exe`、アーカイブなし）です。[GitHub Releases](https://github.com/jeikl/JeikCode/releases) からダウンロードし、実行権限を付与して `PATH` の通ったディレクトリに配置してください。

ソースからビルドする場合（`rust-toolchain.toml` で固定された Rust 1.93 以上が必要）：

```bash
git clone https://github.com/jeikl/JeikCode.git
cd JeikCode
cd webui && npm run build && cd ..
cargo install --path crates/jeikcode-cli --bin jeikcode --locked
```
