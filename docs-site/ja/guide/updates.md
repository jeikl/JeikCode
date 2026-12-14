# アップデートとアンインストール

デスクトップアプリ、別マシンから開いたブラウザ、ヘッドレス CLI のいずれもマルチバージョンのアップデートおよびロールバックに対応しています。Windows、macOS、Linux で共通のコマンドを使用します。プロンプト表示は JeikCode のインターフェース言語（簡体字中国語、英語、ベトナム語）に従います。

## デスクトップと WebUI

右上のアップデートパネルを開き、**Stable** または **Preview** を選択してリリースノートを確認し、インストールします。デスクトップアプリには 2 つのアップデートモードも用意されています：

- **Quick Core Hot-Update**：コアサービスと UI のみを置き換えます。
- **Full Desktop Update**：完全なデスクトップパッケージをダウンロードしてインストールし、シェルとコアの両方を更新します。

アップデートが完了するとページがリロードされます。同じサービスに接続しているスマートフォン、別のコンピュータ、その他のブラウザからも同じ手順でアップデートやロールバックを行えます。

### ダウンロード元・ミラー永続化・更新の停止

- **ダウンロード元の切り替えと計測**：更新ダイアログ内で**グローバル**と**中国本土**を切り替え、内蔵ミラー（`https://v4.gh-proxy.org` 優先、`https://gh-proxy.org`、`https://v6.gh-proxy.org`、`https://g.blfrp.cn`）およびカスタムミラーの遅延を計測して記憶できます。
- **リリース情報とダウンロードの分離**：バージョン確認とリリースノートは引き続き `https://jeikcode.top/api/releases` を参照し、マニフェストやバイナリのダウンロードのみ選択中のミラーを優先して失敗時は GitHub へフォールバックします。
- **更新の停止**：ダウンロード中に遅延や 0% での停止が起きた場合は、**更新を停止**をクリックすると転送を即時中断し、未完了の一時ファイルを削除してソース選択を再び有効化します。
- **ミラー導入時の自動設定**：`-Mirror`、`--mirror`、または `JEIKCODE_MIRROR` 経由でインストールすると、`~/.jeikcode/config.toml` の先頭に `update_region`・`update_mirror`・`update_custom_mirrors` が自動保存され、WebUI・デスクトップ・TUI（`/update`）・CLI（`up` / `down` / `update`）全体で共有されます。

## コマンドライン

ヘッドレスサーバー上では以下のコマンドを実行します。デスクトップウィンドウは不要です。確認プロンプトなしで設定変更を適用するには `-y` を追加してください。

### 公開バージョンの一覧表示

```bash
jeikcode list
jeikcode list main
jeikcode list beta
```

`list` および `list main` は安定版リリースを表示します。`list beta` はプレビュー版リリースを表示します。最新の行には `latest`、現在実行中のバージョンには `current` と表示されます。

### 新しいバージョンへのアップデート

```bash
jeikcode up
jeikcode up main
jeikcode up main vX.Y.Z
jeikcode up beta
jeikcode up beta vX.Y.Z-beta.N
jeikcode upgrade --beta -y
```

`up`、`update`、`upgrade` は同一のコマンドです。チャネルを指定しない場合は最新の安定版をインストールします。`up main` は最新の安定版を、後ろにバージョンを指定した場合はその安定版をインストールします。`up beta` は最新のプレビュー版を、後ろにバージョンを指定した場合はそのプレビュー版をインストールします。`upgrade` の後ろでは `--main` および `--beta` フラグも利用できます。

指定したターゲットが実行中のバージョンより新しくない場合は、`down` を使用するよう案内が表示されます。

### 特定または古いバージョンのインストール

```bash
jeikcode down main vX.Y.Z
jeikcode down beta vX.Y.Z-beta.N
```

`down` と `downgrade` は同一のコマンドです。チャネルとバージョンの両方を指定する必要があります。

### ディスク上の以前のイメージへ戻す

```bash
jeikcode rollback
```

実行中のプログラムをディスク上に保持されている直前のバックアップと入れ替えます。再ダウンロードは行いません。`jeikcode up rollback` も同じ動作をします。

## アンインストール

```bash
jeikcode uninstall
jeikcode uninstall simple
jeikcode uninstall all
```

- `jeikcode uninstall` は削除手順を対話的に進め、ユーザー設定を保持するかどうかを尋ねます。プログラム本体と PATH エントリは常に削除されます。
- `jeikcode uninstall simple` はプログラム本体と PATH エントリのみを削除し、ユーザー設定は保持します。確認プロンプトを出さないため、スクリプトやエージェントから実行できます。
- `jeikcode uninstall all` はプログラム本体、PATH エントリ、およびすべてのユーザー設定を削除します。確認プロンプトを出さないため、スクリプトやエージェントから実行できます。

ユーザー設定はホームディレクトリ配下の `.jeikcode`（Unix では `~/.jeikcode`）に保存されます。`JEIKCODE_HOME` が設定されている場合はそのディレクトリが使用されます。`simple` および `all` は、プログラムを削除する前に実行中の他の JeikCode プロセスを停止します。
