# 対応プラットフォーム

JeikCode は同一の Rust コアから 2 つの製品ラインを提供しています。

- **Headless** — 自己完結型の単一 `jeikcode` バイナリです。WebUI、HTTP API、ホストサービスインストーラー（`systemd` / `procd` / `launchd` / Windows ログオンタスク）、自動アップデータを内蔵しています。Node.js、WebView、デスクトップランタイムは不要です。
- **Desktop** — 同じ組み込み WebUI を開き、同じ CLI を `PATH` にコピーする軽量な Tauri シェルです。

このページは、リリースパイプラインが実際に公開する成果物に関する唯一の信頼できる情報源（Single Source of Truth）です。以下の表は [`scripts/platforms.json`](https://github.com/jeikl/JeikCode/blob/main/scripts/platforms.json) から自動生成され、CI で検証されています。

---

## サポートポリシー

- **64 ビットユーザーランドのみ対応。** 公開バイナリは `x86_64` および `aarch64` をターゲットとしています。64 ビットハードウェア上の 32 ビットユーザーランド（`armv8l`）は現在の成果物ではサポートされていません。
- **ディスク：** バイナリ、組み込みシードキャッシュ、SQLite コードインデックス、セッションファイル用に**最低 256 MB の空き容量**が必要です。
- **メモリ：** バイナリ自体は軽量であり、小規模プロジェクトの TUI / デーモンには 512 MB RAM で十分です。CodeGraph はワークスペースのシンボルグラフをメモリ上に保持するため、中規模リポジトリでは 1 GB 以上を推奨します。また、エージェントが起動するビルドやテストにも別途余裕が必要です。
- **コンパイルだけでなく動作検証を実施。** すべてのリリース成果物はマシンタイプが正しいか検査されます。Linux 成果物は静的リンクかつページサイズ互換であることが求められ、公開前に実機または QEMU 上でスモークテスト（`--version` + `--host` + `GET /health`）が行われます。

---

## Headless CLI

<!-- >>> platforms:cli -->
| ヘッドレスバイナリ | OS | アーキテクチャ | 備考 |
| --- | --- | --- | --- |
| `darwin-arm64` | macOS | ARM64 | Mach-O バイナリ |
| `darwin-x64` | macOS | x64 | Mach-O バイナリ |
| `linux-arm64` | Linux | ARM64 | 静的 musl バイナリ |
| `linux-x64` | Linux | x64 | 静的 musl バイナリ |
| `windows-arm64` | Windows | ARM64 | `.exe` バイナリ |
| `windows-x64` | Windows | x64 | `.exe` バイナリ |
<!-- <<< platforms:cli -->

公式ワンライナーでインストールできます：

```bash
# Linux / macOS / OpenWrt
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh
```

```powershell
# Windows (PowerShell)
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

ヘッドレスサーバーを起動します（デスクトップシェルは不要です）：

```bash
jeikcode --host 0.0.0.0 --port 4096 --token sk-your-secret-token
# または同等のコマンド：
jeikcode serve --host 0.0.0.0 --port 4096 --token sk-your-secret-token
```

起動後、`http://<host>:4096/?token=sk-your-secret-token` を開いてください。

---

## Desktop

<!-- >>> platforms:desktop -->
| デスクトップパッケージ | OS | アーキテクチャ | 形式 |
| --- | --- | --- | --- |
| `windows-x64` | Windows | x64 | NSIS `.exe` |
| `macos-arm64` | macOS | ARM64 | `.dmg` / `.app` |
| `macos-x64` | macOS | x64 | `.dmg` / `.app` |
| `linux-x64` | Linux | x64 | `.deb` / `.AppImage` |
<!-- <<< platforms:desktop -->

デスクトップインストーラーは GUI マシン向けです。ヘッドレスデバイス（組み込みボックス、NAS、ルーター、CI ランナー）では代わりに CLI バイナリを使用してください。Tauri シェルはシステムの WebView 依存関係を追加するだけで、ヘッドレス機能は持ちません。

---

## 意図的に公開していないプラットフォーム

| プラットフォーム | ステータス | 理由 |
| --- | --- | --- |
| HarmonyOS / OpenHarmony | 非対応 | リリースパイプライン、インストーラー、アップデータ、npm ラッパーからサポートは削除されました。 |
| 32-bit ARM (`armv7l` / `armv8l`) | 未公開 | 将来的な **limited** ターゲットとして追跡中です。静的 musl `armv7` 自体はビルド可能ですが、現在のリリースマニフェストには含まれていません。インストーラーは誤ったバイナリをダウンロードする代わりに、明示的な 64 ビット要件エラーで終了します。 |
| 32-bit x86 (`i386` / `i686`) | 非対応 | このエージェントを必要とする現実的なユーザー層が存在しないため。 |
| MIPS / MIPSEL | 非対応 | ビルド済み `std` のない Rust tier-3 ターゲットであり、リリース予算に見合わないため。 |
| 32-bit Android / Termux | 非対応 | Android 向け成果物はビルドしていません。代わりに 64 ビット Linux ホストをご利用ください。 |

インストーラーおよび `jeikcode upgrade` はいずれもこれらのプラットフォーム上でフェイルクローズ（読み取り可能なエラーを表示して停止）し、別アーキテクチャのバイナリへフォールバックすることはありません。

---

## CI によるプラットフォーム別検証内容

| 成果物 | アーキテクチャ検査 | ランタイムスモークテスト |
| --- | --- | --- |
| `linux-x64` | ELF `x86_64`、`PT_INTERP` なし、静的リンク | `--version` + `--host` + `/health` |
| `linux-arm64` | ELF `aarch64`、静的リンク、`PT_LOAD` align ≥ 16 KiB | `qemu-aarch64` 下で `--version` + `--host` + `/health` |
| `windows-x64` / `windows-arm64` | PE マシンタイプ `0x8664` / `0xAA64` | `windows-latest` (x64) 上でネイティブ `--version` |
| `darwin-x64` / `darwin-arm64` | Mach-O CPU タイプ | macOS ランナー上でネイティブ `--version` |
| Headless arm64 (ソースビルド) | ネイティブ `ubuntu-24.04-arm` ビルド | `cargo test --workspace --lib` + `--version` + `--host` + `GET /health` |
| インストーラー (arm64) | ネイティブ `linux-arm64` マニフェストフィクスチャ | ネイティブ arm64 上で `scripts/test_installers.py` |

> ヘッドレススモークテストが受け入れ基準です。単にコンパイルが通るだけでは対応プラットフォームとはみなされません。
