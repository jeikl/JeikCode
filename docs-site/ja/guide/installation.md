# クイックインストール（ワンライン、デスクトップ、単一バイナリ）

JeikCode は共通の Rust コアから 2 つのエディションを提供します：

- **Headless / TUI** — WebUI、HTTP API、システムサービス登録、自己アップデータを内蔵した単一の自己完結型 `jeikcode` バイナリ。サーバー、NAS、OpenWrt ルーター、小型ボックス、CI に最適です。
- **Desktop** — GUI 環境向けの Tauri シェル。同じ WebUI を開き、`jeikcode` CLI/TUI を `PATH` に追加します。

## ワンラインインストール（推奨：デスクトップ + TUI を自動インストール）

ワンラインインストーラーは OS と CPU アーキテクチャを自動検出し、SHA256 とファイルサイズを検証したうえで、環境に合わせてデスクトップまたは TUI のインストールを案内します。通信環境に応じて GitHub 公式スクリプトまたはカスタムミラーを選択できます：

### 1. GitHub 公式スクリプト

<ChinaMirrorBanner />

**Linux / macOS / OpenWrt（Terminal / Shell）**

```bash
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh
```

**Windows（PowerShell）**

```powershell
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

**非対話インストール（Agent / CI 向け）**

```bash
# Linux / macOS / OpenWrt: -y でプラットフォーム既定、-n で TUI のみインストール
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh -s -- -y
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh -s -- -n
```

```powershell
# Windows (PowerShell): -y でデスクトップ版、-n で TUI のみインストール
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1))) -y
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1))) -n
```

### 2. カスタムミラー / GitHub プロキシ

`JEIKCODE_MIRROR` 1つで GitHub プロキシ接頭辞、`{url}` テンプレート、Releases ミラーすべてに対応します：

**Linux / macOS / OpenWrt（Terminal / Shell）**

```bash
# GitHub プロキシ接頭辞を使用（例: v4.gh-proxy.org）
curl -fsSL https://v4.gh-proxy.org/https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | JEIKCODE_MIRROR=https://v4.gh-proxy.org sh

# または独自の Releases ルートミラーを使用
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | JEIKCODE_MIRROR=https://your-mirror.example.com/releases sh
```

**Windows（PowerShell）**

```powershell
# GitHub プロキシ接頭辞を使用（例: v4.gh-proxy.org）
$env:JEIKCODE_MIRROR="https://v4.gh-proxy.org"; irm https://v4.gh-proxy.org/https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex

# または独自の Releases ルートミラーを使用
$env:JEIKCODE_MIRROR="https://your-mirror.example.com/releases"; irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

#### 中国本土向け推奨ミラー

<InstallMirrorPresets>

| ミラー URL | 備考 |
|---|---|
| `https://v4.gh-proxy.org` | 推奨 |
| `https://gh-proxy.org` | 予備ミラー |
| `https://v6.gh-proxy.org` | 予備ミラー |
| `https://g.blfrp.cn` | 予備ミラー |

</InstallMirrorPresets>

## デスクトップを手動インストール

**Windows、macOS、Linux** 向けのインストーラーを手動でダウンロードしてインストールする場合は、GitHub Releases から取得してください：

[JeikCode デスクトップインストーラーを手動ダウンロード](https://github.com/jeikl/JeikCode/releases/latest)

> macOS ブラウザダウンロード時の補足：「破損しているため開けません」と表示された場合は、アプリを `/Applications` にドラッグしたあと `xattr -cr "/Applications/JeikCode Desktop.app"` を実行してください。上記のワンラインインストーラーでは自動的に処理されます。

## 単体バイナリ・ソースからのビルド

リリース資産は**ターゲットごとに 1 つの実行ファイル**（Windows は `.exe`、アーカイブなし）です。[GitHub Releases](https://github.com/jeikl/JeikCode/releases) からダウンロードして実行権限を付与し、`PATH` に配置してください。

ソースからビルドする場合（Rust 1.93+、`rust-toolchain.toml` で固定）：

```bash
git clone https://github.com/jeikl/JeikCode.git
cd JeikCode
cd webui && npm run build && cd ..
cargo install --path crates/jeikcode-cli --bin jeikcode --locked
```
