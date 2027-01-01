use super::messages::{CompactFoldReason, Msg};
use std::borrow::Cow;

pub(super) fn ja(msg: Msg<'_>) -> Cow<'static, str> {
    match msg {
        Msg::SessionShared => "現在のセッションを共有しました（ブラウザとリアルタイム同期）".into(),
        Msg::SessionModelRequired => "モデルが設定されていません: 対話を開始する前に /model または /provider でモデルを設定してください。".into(),
        Msg::ConfigSyncIntroduction => "\n🔍 既定設定の変更が検出されました（カスタムモデル、既定モデル選択、ティアは保護されます）:\n   MCP / skills 項目は既定で未選択です（通常はカスタム接続）。Space で選択すると上書きします。\n   対象ファイル/ディレクトリ（↑/↓ 移動、[Space] 選択/解除、[d] 差分表示、[a] 全選択、[Enter] 更新、[ESC] スキップ）:\n".into(),
        Msg::ConfigSyncSourceTarget { change, source, target } => match change {
            super::ConfigSyncChange::New => format!("元: {source} → 先（新規作成）: {target}").into(),
            super::ConfigSyncChange::Modified => format!("元: {source} → 先（上書き）: {target}").into(),
            super::ConfigSyncChange::Obsolete => format!("対象（削除/移行）: {target}").into(),
        },
        Msg::ServerNoServices => "インストールされている JeikCode サービスはありません。".into(),
        Msg::WelcomeBannerLine1 => "JeikCode へようこそ — ターミナル AI コーディングアシスタント".into(),
        Msg::WelcomeBannerLine2 => "質問やタスクを入力して対話を開始できます。/ でコマンド一覧を表示します。".into(),
        Msg::WelcomeOptionConfigureManually => "手動で設定する".into(),
        Msg::WelcomeOptionConfigureManuallyHint => "APIキーとエンドポイントを手動入力".into(),
        Msg::WelcomeOptionSkip => "今はスキップ".into(),
        Msg::WelcomeOptionSkipHint => "直接チャットに入り、後で設定する".into(),
        Msg::WelcomeTipsHeading => "おすすめのコマンド:".into(),
        Msg::WelcomeTipModel => "モデルを切り替える".into(),
        Msg::WelcomeTipProvider => "プロバイダー管理".into(),
        Msg::WelcomeTipModels => "モデル管理".into(),
        Msg::WelcomeTipResume => "セッション履歴を表示".into(),
        Msg::WelcomeTipSkills => "利用可能なスキル一覧".into(),
        Msg::WelcomeTipPlugin => "プラグインとマーケットプレイスの管理".into(),
        Msg::WelcomeTipWebui => "Web UI を開く".into(),
        Msg::WelcomeTipMcp => "MCP サーバー状態を表示".into(),
        Msg::WelcomeTipPlan => "Plan モードの表示・切替".into(),
        Msg::WelcomeTipSession => "新しいセッションを開始".into(),
        Msg::WelcomeTipGoal => "目標駆動モードの設定".into(),
        Msg::WelcomeTipInit => "プロジェクト設定を初期化".into(),
        Msg::WelcomeTipLanguage => "言語を切り替え".into(),
        Msg::ProviderPanelTabAccounts => "プロバイダー".into(),
        Msg::ProviderPanelTabModels => "モデル".into(),
        Msg::ProviderPanelEmptyAccounts => "（プロバイダーがありません — Ctrl+A で追加）".into(),
        Msg::ProviderPanelTabEndpoints => "エンドポイント".into(),
        Msg::ProviderPanelAddEndpointRow => "+ エンドポイントを追加".into(),
        Msg::ProviderPanelEndpointsHint => "Enter 既定値 · Ctrl+A 追加 · Ctrl+E 編集 · Ctrl+Dx2 削除 · Tab · Esc".into(),
        Msg::ProviderPanelFilteredEndpointsHint { account } =>
            format!("[{account}] · Enter 既定値 · Ctrl+A 追加 · Ctrl+E 編集 · Ctrl+Dx2 削除 · Tab すべて · Esc").into(),
        Msg::ProviderPanelAddEndpointTitle => "【エンドポイントを追加】".into(),
        Msg::ProviderPanelEditEndpointTitle { id } =>
            format!("【エンドポイント {id} を編集】").into(),
        Msg::ProviderPanelEndpointFormHint => "Space 切替 · Ctrl+S 保存 · Esc 戻る".into(),
        Msg::ProviderPanelEndpointSaved => "エンドポイントを保存しました。".into(),
        Msg::ProviderPanelNoMatchingAccounts => "（一致するプロバイダーがありません）".into(),
        Msg::ProviderPanelEmptyModels => "（モデルがありません — Ctrl+A で追加、上流 /models を取得）".into(),
        Msg::ProviderPanelNoMatchingModels => "（一致するモデルがありません）".into(),
        Msg::ProviderPanelLegacyBadge => "レガシー".into(),
        Msg::ProviderPanelDefaultBadge => "デフォルト".into(),
        Msg::ProviderPanelModelCount { count } => format!("{count} 個のモデル").into(),
        Msg::ProviderPanelAddModelRow => "+ モデルを追加".into(),
        Msg::ProviderPanelAddProviderRow => "+ カスタムプロバイダーを追加".into(),
        Msg::ProviderPanelCustomProvider => "カスタムプロバイダー".into(),
        Msg::ProviderPanelAccountsHint =>
            "Ctrl+A 追加 · Enter/Ctrl+E 編集 · Ctrl+Dx2 削除 · Tab · Esc".into(),
        Msg::ProviderPanelModelsHint =>
            "Enter 既定値 · Ctrl+A 追加 · Ctrl+E 編集 · Ctrl+Dx2 削除 · Tab · Esc".into(),
        Msg::ProviderPanelFilteredModelsHint { account } =>
            format!("[{account}] · Enter 既定値 · Ctrl+A 追加 · Ctrl+E 編集 · Ctrl+Dx2 削除 · Tab 全て · Esc").into(),
        Msg::ProviderPanelModelSaved { model } => format!("モデル「{model}」を保存しました。").into(),
        Msg::ProviderPanelImageDirectWhileVlSet => {
            "画像はこのモデルに直接送信されます。VLを使用する場合は画像入力を無効にしてください。".into()
        }
        Msg::ProviderPanelAddTitle => "[プロバイダーを追加]".into(),
        Msg::ProviderPanelEditAccountTitle { account } =>
            format!("[プロバイダー {account} を編集]").into(),
        Msg::ProviderPanelAddModelTitle => "[モデルを追加]".into(),
        Msg::ProviderPanelEditModelTitle => "[モデルを編集]".into(),
        Msg::ProviderPanelFieldVendor => "プロバイダー".into(),
        Msg::ProviderPanelFieldProvider => "プロバイダー".into(),
        Msg::ProviderPanelFieldAccount => "プロバイダー".into(),
        Msg::ProviderPanelFieldEndpoint => "エンドポイント".into(),
        Msg::ProviderPanelFieldEndpoints { count } => format!("エンドポイント ({count})").into(),
        Msg::ProviderPanelEndpointCount { count } => format!("{count} 個のエンドポイント").into(),
        Msg::ProviderPanelEndpointFullUrl => "カスタム".into(),
        Msg::ProviderPanelSaveButton => "保存".into(),
        Msg::ProviderPanelFieldName => "名前".into(),
        Msg::ProviderPanelFieldProtocol => "プロトコル".into(),
        Msg::ProviderPanelRequired => "(必須)".into(),
        Msg::ProviderPanelLocked => "(ロック)".into(),
        Msg::ProviderPanelFieldBaseUrl => "Base URL".into(),
        Msg::ProviderPanelFieldApiKey => "APIキー".into(),
        Msg::ProviderPanelFieldModel => "モデル".into(),
        Msg::ProviderPanelFieldWindow => "コンテキストウィンドウ".into(),
        Msg::ProviderPanelFieldMaxTokens => "最大出力".into(),
        Msg::ProviderPanelRecommended => "推奨".into(),
        Msg::ProviderPanelCapabilitySourceVendorList => "ベンダー宣言".into(),
        Msg::ProviderPanelCapabilitySourceModelsDev => "カタログ合意".into(),
        Msg::ProviderPanelCapabilitySourceNameInference => "名前からの推論".into(),
        Msg::ProviderPanelCapabilitySourceUnknown => "未検出".into(),
        Msg::ProviderPanelFieldSupportsVision => "画像入力".into(),
        Msg::ProviderPanelVisionYes => "はい [✓]".into(),
        Msg::ProviderPanelVisionNo => "いいえ [ ]".into(),
        Msg::ProviderPanelFieldSupportsVideo => "動画入力をサポート？".into(),
        Msg::ProviderPanelFieldSupportsAudio => "音声入力をサポート？".into(),
        Msg::ProviderPanelFieldSupportsRichMedia => "ドキュメントとリッチメディア入力をサポート？".into(),
        Msg::ProviderPanelFieldReasoningModel => "推論モデル".into(),
        Msg::ProviderPanelFieldReasoningHistory => "思考履歴".into(),
        Msg::ProviderPanelReasoningYes => "はい [✓]".into(),
        Msg::ProviderPanelReasoningNo => "いいえ [ ]".into(),
        Msg::ProviderPanelFieldMakeDefault => "デフォルトに設定".into(),
        Msg::ProviderPanelSwitchHint => "".into(),
        Msg::ProviderPanelSearchHint => "Enter".into(),
        Msg::ProviderPanelPickProviderTitle => "プロバイダーを選択".into(),
        Msg::ProviderPanelPickAccountTitle => "プロバイダーを選択".into(),
        Msg::ProviderPanelPickEndpointTitle => "エンドポイントを選択".into(),
        Msg::ProviderPanelSelectHint => "Enter 決定 · Esc 戻る".into(),
        Msg::ProviderPanelEnterSearch => "Enter 検索".into(),
        Msg::ProviderPanelNoMatches => "一致する項目がありません".into(),
        Msg::ProviderPanelEnvHint { env } => format!("空欄の場合は ${env} を使用").into(),
        Msg::ProviderPanelDefaultValue => "自動おすすめ".into(),
        Msg::ProviderPanelKeepOriginal => "空欄の場合は現在の値を維持".into(),
        Msg::ProviderPanelProviderFormHint => "Space 切替 · Esc 戻る".into(),
        Msg::ProviderPanelAccountFormHint => "Esc 戻る".into(),
        Msg::ProviderPanelAddAccountHint => "Space 切替 · Ctrl+N 追加 · Ctrl+D 削除 · Ctrl+S 保存 · Esc 戻る".into(),
        Msg::ProviderPanelEditAccountLockedHint => "Space 切替 · Ctrl+S 保存 · Esc 戻る".into(),
        Msg::ProviderPanelEditAccountHint => "Space 切替 · Ctrl+N 追加 · Ctrl+D 削除 · Ctrl+S 保存 · Esc 戻る".into(),
        Msg::ProviderPanelAccountNeedsKeyHint => "(このプロバイダーは未設定です)".into(),
        Msg::ProviderPanelModelFormHint => "Space 切替 · Ctrl+S 保存 · Esc 戻る".into(),
        Msg::ProviderPanelModelPlaceholder => "—".into(),
        Msg::ProviderPanelUpstreamListLabel => "上流モデルリスト".into(),
        Msg::ProviderPanelUpstreamPickHint => "Tab/Enter".into(),
        Msg::ProviderPanelUpstreamLoading => "読み込み中…".into(),
        Msg::ProviderPanelUpstreamLoaded { n } =>
            format!("{n} 個のモデル").into(),
        Msg::ProviderPanelUpstreamEmpty => "上流モデルがありません。モデルIDを直接入力してください".into(),
        Msg::ProviderPanelUpstreamFailed { error } =>
            format!("上流リストの取得に失敗しました ({error})。モデルIDを直接入力してください").into(),
        Msg::ProviderPanelUpstreamNoUrl => "上流URLがありません。モデルIDを直接入力してください".into(),
        Msg::ModelPickerTitle => "モデルを選択".into(),
        Msg::ModelPickerSearchPlaceholder => "モデル・プロバイダー・種別で検索…".into(),
        Msg::ModelsManagerTitle => "モデルを管理".into(),
        Msg::ModelsManagerHint => "Enter 編集 · Ctrl+A 追加 · Ctrl+D 削除 · Esc 戻る".into(),
        Msg::ModelsAddNewRow => "+ 新しいモデルを追加".into(),
        Msg::ModelsDeleteConfirmTitle => "モデルを削除".into(),
        Msg::ModelsDeleteConfirmBody { provider, model } =>
            format!("{provider} · {model} を削除しますか？").into(),
        Msg::ModelsDeleteConfirmYes => "削除".into(),
        Msg::ModelsDeleteConfirmNo => "キャンセル".into(),
        Msg::ModelPickerNoModelsConfigured => "(モデルが設定されていません — /provider で追加してください)".into(),
        Msg::ModelPickerNoModelsMatch => "(一致するモデルがありません)".into(),
        Msg::ModelPickerNoModelsMatchQuery { query } =>
            format!("(「{query}」に一致するモデルがありません — Backspace で消去)").into(),
        Msg::ModelSwitched { provider, model } =>
            format!("  現在のセッションを {provider} · {model} に切り替えました\n").into(),
        Msg::ModelSwitchedAndDefault { provider, model } =>
            format!("  {provider} · {model} に切り替え、今後のデフォルトに設定しました\n").into(),
        Msg::LanguageSwitched { label, locale } =>
            format!("✓ 言語を {label} ({locale}) に切り替えました\n").into(),
        Msg::CmdDescHelp => "ヘルプと利用可能なコマンドを表示".into(),
        Msg::CmdDescModel => "モデルを切り替え".into(),
        Msg::CmdDescProvider => "プロバイダーを追加".into(),
        Msg::CmdDescQuit => "JeikCode を終了する".into(),
        Msg::StreamStalled => "esc でキャンセル".into(),
        Msg::CompactNothingShort => "（圧縮不要 — 会話が短い）\n".into(),
        Msg::CompactStarting => "（LLM 要約で圧縮中...）\n".into(),
        Msg::CompactInterrupted => "（圧縮は中断されました — coding runtime が変更または停止）\n".into(),
        Msg::CompactWindowTooSmall { window, overhead } =>
            format!("対象モデルのコンテキストウィンドウ（{window}）は、システム指示・ツール定義・要約のオーバーヘッド（約 {overhead}）を収めるには小さすぎます。自動圧縮を一時停止しました。ウィンドウを拡大するか、より大きなモデルに切り替えるか、新しいセッションを開始してください。").into(),
        Msg::CompactModelDownshiftNote { from_window, to_window } =>
            format!("前のモデルで圧縮を完了しました（{from_window} → {to_window}）").into(),
        Msg::CompactUnavailableDuringSync => "ライブ同期中は圧縮できません。/sync off を先に実行してください".into(),
        Msg::CompactUnavailableDuringResync => "ローカル runtime が最新の同期会話を復元するまで圧縮できません".into(),
        Msg::LocalRuntimeRestorePending => "ローカル runtime が同期会話を復元中です。しばらくお待ちください".into(),
        Msg::LocalRuntimeRestoreTimedOut => "ローカル runtime の復元がタイムアウトしました。Live 同期に再接続しました".into(),
        Msg::CompactNothingNoSavings { before, after } =>
            format!("（圧縮不要 — トークンを節約できません：{} → {}）\n", before, after).into(),
        Msg::CompactDropped { messages, before, after } =>
            format!("（圧縮しました — {} 件のメッセージを破棄、{} → {} tokens）\n", messages, before, after).into(),
        Msg::Compacting => "圧縮中…".into(),
        Msg::CompactingSlow => "圧縮中…（遅い）".into(),
        Msg::CompactMarkDrain { messages, before, after } =>
            format!("圧縮済み · {} 件を要約 · ~{}→~{} tok", messages, before, after).into(),
        Msg::CompactMarkStub { saved, reason } if reason.is_empty() =>
            format!("ツール出力を折りたたみました · ~{} tok 節約", saved).into(),
        Msg::CompactMarkStub { saved, reason } =>
            format!("ツール出力を折りたたみました（{}） · ~{} tok 節約", reason, saved).into(),
        Msg::CompactFoldReason(reason) => match reason {
            CompactFoldReason::ColdCache => "コールドキャッシュのアイドルによる無料折りたたみ",
            CompactFoldReason::PrecomputeUnavailable =>
                "事前圧縮に失敗したため強制折りたたみを実行",
            CompactFoldReason::MaxWatermark => "最大水位に達したため緊急回避の折りたたみを実行",
            CompactFoldReason::ColdWatermark =>
                "コールドキャッシュが水位に達したため折りたたみを実行",
            CompactFoldReason::Threshold => "圧縮ラインに達したため折りたたみを実行",
            CompactFoldReason::Suppressed => "要約が抑制されたため強制折りたたみに切り替え",
            CompactFoldReason::SummaryFailed =>
                "要約に失敗したためツール出力の折りたたみへフォールバック",
            CompactFoldReason::SummaryTimedOut =>
                "要約がタイムアウトしたためツール出力の折りたたみへフォールバック",
            CompactFoldReason::ManualFallback =>
                "手動圧縮で要約対象がなくツール出力の折りたたみへフォールバック",
            CompactFoldReason::OverflowFold => "コンテキスト溢れのためツール出力を緊急折りたたみ",
            CompactFoldReason::OverflowTruncate => "コンテキスト溢れのため超長メッセージを切り詰め",
        }
        .into(),
        Msg::AgentRetryEmpty { attempt, max, wait } => if wait > 0 {
            format!("モデルが空の応答を返しました。{wait}秒後に再試行します（{attempt}/{max}）…")
        } else {
            format!("モデルが空の応答を返しました。再試行しています（{attempt}/{max}）…")
        }.into(),
        Msg::AgentRetryThinking { attempt, max, wait } => if wait > 0 {
            format!("モデルが思考のみを返しました。{wait}秒後に再試行します（{attempt}/{max}）…")
        } else {
            format!("モデルが思考のみを返しました。再試行しています（{attempt}/{max}）…")
        }.into(),
        Msg::AgentRetryMalformed { attempt, max, wait } => if wait > 0 {
            format!("応答形式が不正です。{wait}秒後に再試行します（{attempt}/{max}）…")
        } else {
            format!("応答形式が不正です。再試行しています（{attempt}/{max}）…")
        }.into(),
        Msg::AgentRetryFirstToken { secs, attempt, max } =>
            format!("モデルの応答が遅延しています：{secs}秒以内に応答がないため再試行します（{attempt}/{max}）…").into(),
        Msg::AgentRetryApi { reason, wait, attempt, max } =>
            format!("API エラー {reason}、{wait}秒後に再試行します（{attempt}/{max}）…").into(),
        Msg::AgentOverWindow { estimate_k, window_k, buffer_k } =>
            format!(
                "リクエストは約 {estimate_k}K tokens でコンテキスト上限に近づいています（上限 ~{window_k}K − 余裕 {buffer_k}K）。入力を削るか、より大きなコンテキストのモデルへ切り替えてください。"
            ).into(),
        Msg::AgentContextOverflow { round, attempt } =>
            format!("第 {round} ラウンドでコンテキストが溢れました（試行 {attempt} 回目）。圧縮して再試行しています").into(),
        Msg::AgentReasoningCompatFallback =>
            "現在のモデルが他モデルの思考履歴を拒否したため、非互換ブロックを除外して再試行しています".into(),
        Msg::AgentReasoningCompatRecovered =>
            "このモデル向けに非互換な思考履歴を分離して再試行に成功しました（元の履歴は保持されています）".into(),
        Msg::AgentStreamReconnecting { attempt, max } =>
            format!("ストリームがアイドルタイムアウトしました — 再接続中（{attempt}/{max}）").into(),
        Msg::AgentResponseTruncated => "応答が上限で打ち切られました：finish_reason=length".into(),
        Msg::AgentUnsupportedSnapshot { version, supported } =>
            format!("未対応のスナップショット形式 {version}（対応形式 {supported}）のため、空のセッションで開始します").into(),
        Msg::AgentModelHighLatencyTerminal { retries, secs } =>
            format!("モデルの遅延が高すぎます。しばらくしてから再試行してください（{retries} 回連続で {secs} 秒以内に応答なし）").into(),
        Msg::AgentExhaustedMalformed { max } =>
            format!("モデルが解析不能な応答を {max} 回連続で返しました（上流の一時的な障害）。そのまま再試行するか、少し待ってからやり直してください。").into(),
        Msg::AgentExhaustedThinkingOverWindowIntro { max } =>
            format!("モデルが本文やツール呼び出しを返さず思考のみを {max} 回連続で返しました。リクエストがコンテキスト上限を超えているため、入力を減らすか /compact を実行して再試行してください。").into(),
        Msg::AgentExhaustedThinkingOverWindowSize { max, prompt_k, window_k } =>
            format!("モデルが本文やツール呼び出しを返さず思考のみを {max} 回連続で返しました。現在のリクエストは約 {prompt_k}K tokens で上限（約 {window_k}K）付近のため、/compact または入力削減をお試しください。").into(),
        Msg::AgentExhaustedThinkingGeneric { max } =>
            format!("モデルが本文やツール呼び出しを返さず思考のみを {max} 回連続で返しました。そのまま再試行するか、時間をおいてやり直してください。").into(),
        Msg::AgentExhaustedEmptyOverWindowIntro { max } =>
            format!("モデルが空の応答を {max} 回連続で返しました。リクエストがコンテキスト上限を超えているため、入力を減らすか /compact を実行して再試行してください。").into(),
        Msg::AgentExhaustedEmptyOverWindowSize { max, prompt_k, window_k } =>
            format!("モデルが空の応答を {max} 回連続で返しました。現在のリクエストは約 {prompt_k}K tokens で上限（約 {window_k}K）付近のため、/compact または入力削減をお試しください。").into(),
        Msg::AgentExhaustedEmptyGeneric { max } =>
            format!("モデルが空の応答を {max} 回連続で返しました（コンテキスト長とは無関係な上流の一時障害）。そのまま再試行するか、時間をおいてやり直してください。").into(),
        Msg::AgentStatusRateLimited => "レート制限または利用上限に達しました".into(),
        Msg::AgentStatusUpstreamUnavailable => "上流サービスが一時的に利用できません".into(),
        Msg::AgentStatusResponseTimeout => "モデルの応答がタイムアウトしました".into(),
        Msg::AgentStatusConnectionFailed => "ネットワーク接続に失敗しました".into(),
        Msg::AgentStatusInsufficientBalance => "アカウント残高が不足しています".into(),
        Msg::AgentStatusUnauthorized => "API キーが無効または期限切れです".into(),
        Msg::StreamReadRetryExhausted { attempts } =>
            format!("ネットワーク接続が切断されました：リモート側で接続が閉じられ、{attempts} 回の自動再接続に失敗しました。再試行できます。").into(),
        Msg::StreamReadPartialResponse =>
            "応答が途中で中断されました：安全に保存できる途中出力は保持されています。このまま続行できます。".into(),
        Msg::StreamReadInterrupted =>
            "ネットワーク接続が切断されました：リモート側で接続が閉じられるかリセットされました。再試行できます。".into(),
        Msg::AgentAutoRetry { max } =>
            format!("接続が切断されました。現在の出力を保持したまま自動再接続しています（最大 {max} 回）…").into(),
        Msg::AgentRetryProgress { attempt, max } =>
            format!("接続が切断されました。現在の出力を保持したまま再試行しています（{attempt}/{max}）").into(),
        Msg::AgentRetryStallProgress { attempt, max, has_output } => if has_output {
            format!("ストリームがタイムアウトしました。現在の出力を保持して再試行しています（{attempt}/{max}）")
        } else {
            format!("ストリームがタイムアウトしました。再試行しています（{attempt}/{max}）")
        }.into(),
        Msg::AgentRetryDropProgress { attempt, max, has_output } => if has_output {
            format!("ネットワーク接続が切断されました。現在の出力を保持して再試行しています（{attempt}/{max}）")
        } else {
            format!("ネットワーク接続が切断されました。再試行しています（{attempt}/{max}）")
        }.into(),
        Msg::AgentRetryRecovered { attempts } =>
            format!("接続が回復しました（{attempts} 回の再試行後に続行）").into(),
        Msg::AgentStreamTimeoutTerminal =>
            "自動再接続後もストリーム応答がタイムアウトしたため、このターンを終了しました".into(),
        Msg::AgentRateLimitedWaiting { secs } =>
            format!("レート制限に達しました。{secs} 秒後に自動再試行します…").into(),
        Msg::AgentRateLimitedPaused { detail } => if detail.trim().is_empty() {
            "レート制限の上限に達したため一時停止しました。リセットを待つかモデルを切り替えて続行してください".into()
        } else {
            format!("レート制限により一時停止しました：{detail}").into()
        },
        Msg::AgentStreamTimeoutPartialResponse =>
            "一部応答の出力後にストリームがタイムアウトしました。途中までの内容は保持されているため続行できます。".into(),
        Msg::StreamReadResetHint =>
            "このエラーは社内ネットワークやプロキシ環境でよく発生します。プロキシ、VPN、ファイアウォール設定をご確認ください。".into(),
        Msg::StreamReadDetailsPrefix => "詳細：".into(),
        Msg::AgentEchoLoopNotice { final_warning } => if final_warning {
            "反復ループの可能性：同じ出力とツール呼び出しが繰り返されています。このターンを停止する前に方針変更を促しています。".into()
        } else {
            "反復ループの可能性：同じ出力とツール呼び出しが繰り返されています。方針変更を促しています。".into()
        },
        Msg::AgentEchoLoopTerminal { rounds } =>
            format!("停止しました：モデルが {rounds} ラウンド連続で同じ推論・テキストとツール呼び出しパターンを繰り返しました").into(),
        Msg::AgentToolLoopWarning { threshold } =>
            format!("ツールループの可能性：同じ呼び出しまたは読み取り専用バッチが {threshold} 回連続で同じ結果を返しました。方針変更を促しています").into(),
        Msg::AgentToolLoopTerminal { threshold } =>
            format!("ツールループを検出：同じ呼び出しまたは読み取り専用バッチが {threshold} 回連続で同じ結果を返したため、次のリクエスト前に停止しました").into(),
        Msg::AgentRepeatLoopTerminal { rounds } =>
            format!("停止しました：モデルが {rounds} ラウンド連続で同じツール呼び出しパターンを繰り返しました").into(),
        Msg::AgentMaxRoundsReached { cap } =>
            format!("最大ラウンド上限（{cap} ラウンド）に達したため、ツール呼び出しを停止して進捗と次のステップを要約します。").into(),
        Msg::ProviderStepType => {
            "種類？（chat-completions / responses / anthropic / gemini）".into()
        }
        Msg::ProviderStepTypeWithHint { current } => format!(
            "種類？[{current}]（chat-completions / responses / anthropic / gemini、空欄で維持）"
        )
        .into(),
        Msg::ProviderUnknownType => {
            "不明な種類です。chat-completions / responses / anthropic / gemini を選択してください。"
                .into()
        }
        Msg::ProviderUnknownTypeEdit => {
            "不明な種類です。chat-completions / responses / anthropic / gemini を選択するか空欄にしてください。"
                .into()
        }
        Msg::RemoteTlsEmptyDomain => "(ドメイン未入力)".into(),
        Msg::RemoteTlsEmptyPath => "(パス未入力)".into(),
        Msg::RemoteTlsLogSelfSignedInit => "[01/04] LAN 自己署名証明書の発行タスクを初期化しています...".into(),
        Msg::RemoteTlsLogSelfSignedCa { ips } => format!("[02/04] ローカルルート CA と LAN SAN アドレス ({ips}) を準備しています...").into(),
        Msg::RemoteTlsLogSelfSignedSaved => "[03/04] ECDSA P-256 サーバー証明書を発行し、~/.jeikcode/certs/self-signed/ に保存しました。".into(),
        Msg::RemoteTlsLogSelfSignedApply => "[04/04] 証明書と秘密鍵を検証しました。HTTPS リスナーをホットリロードしています...".into(),
        Msg::RemoteTlsLogAcmeInit => "[01/05] Let's Encrypt ドメイン証明書の発行タスクを初期化しています...".into(),
        Msg::RemoteTlsLogAcmeAccount { domain } => format!("[02/05] Let's Encrypt ACME ディレクトリを取得し、メール不要アカウントを登録しています ({domain})...").into(),
        Msg::RemoteTlsLogAcmePort80 => "[03/05] ポート 80 で一時 HTTP-01 検証リスナーを開始しました。CA からの検証を待機しています...".into(),
        Msg::RemoteTlsLogAcmePort80Fallback { port, err } => format!("[03/05] 注: ポート 80 を直接バインドできませんでした ({err})。リバースプロキシ経由でポート {port} へ転送されていれば検証可能です...").into(),
        Msg::RemoteTlsLogAcmeTrigger => "[03/05] HTTP-01 検証トークンを登録し、Let's Encrypt に検証開始を通知しました...".into(),
        Msg::RemoteTlsLogAcmeCsr { domain } => format!("[04/05] ドメイン検証が完了しました。CSR を送信して証明書をダウンロードしています ({domain})...").into(),
        Msg::RemoteTlsLogAcmeApply => "[05/05] 証明書を検証して ~/.jeikcode/certs/acme/ に保存しました。HTTPS リスナーを適用しています...".into(),
        Msg::RemoteTlsLogCustomInit => "[01/03] カスタムローカル証明書パーサーを初期化しています...".into(),
        Msg::RemoteTlsLogCustomRead { cert, key } => format!("[02/03] PEM 証明書 ({cert}) と秘密鍵 ({key}) を読み込んで検証しています...").into(),
        Msg::RemoteTlsLogCustomApply { hosts } => format!("[03/03] 証明書を検証しました（ホスト: {hosts}）。HTTPS リスナーをホットリロードしています...").into(),
        Msg::RemoteTlsLogSucceeded => "[OK] 証明書の発行と検証が完了し、永続化されて有効になりました。".into(),
        Msg::RemoteTlsLogStopped => "[STOP] ユーザーにより証明書の発行が停止されました。".into(),
        Msg::RemoteTlsLogRestartInterrupted => "[STOP] サービス再起動により前回の証明書発行が中断されました。「再試行」を押してください。".into(),
        Msg::RemoteTlsLogErrorLine { detail } => format!("[ERR] {detail}").into(),
        Msg::RemoteTlsErrRestartInterrupted => "サービス再起動により前回の証明書発行が中断されました。「再試行」を押して続行してください。".into(),
        Msg::RemoteTlsErrStopped => "証明書の発行が停止されました。設定を修正するか「再試行」を押してください。".into(),
        Msg::RemoteTlsErrNoIps => "利用可能なリッスン IP アドレスが見つからないため、LAN 自己署名証明書を発行できません。".into(),
        Msg::RemoteTlsErrCancelled => "キャンセル済み".into(),
        Msg::RemoteTlsErrCustomPathsMissing => "アクセスリンクを表示する前に、証明書ファイルと秘密鍵ファイルのパスを両方入力してください。".into(),
        Msg::RemoteTlsErrCustomNoHosts => "証明書に SAN ドメイン/IP または CN ホスト名が含まれていないため、リンクを特定できません。".into(),
        Msg::RemoteTlsErrInvalidDomain => "有効なパブリックドメイン（例: ai.example.com）を入力してください。IP アドレスや空欄は指定できません。".into(),
        Msg::RemoteTlsErrAcmeTimeout { domain } => format!("{domain} の HTTP-01 検証がタイムアウトしました。DNS がこのマシンを向き、ポート 80 に外部から接続できることを確認してください。").into(),
        Msg::RemoteTlsErrAcmeFailed { domain } => format!("{domain} の ACME 検証に失敗しました。DNS 設定とポート 80 の疎通を確認して再試行してください。").into(),
        Msg::RemoteTlsErrSavedVerify { detail } => format!("保存済み証明書の検証に失敗しました: {detail}").into(),
        Msg::RemoteTlsErrReadFile { path, detail } => format!("ファイル {path} の読み込みに失敗しました: {detail}").into(),
        Msg::RemoteTlsErrPemInvalid { detail } => format!("証明書または秘密鍵 PEM が無効です: {detail}").into(),
        Msg::RemoteTlsErrAcmeRequest { detail } => format!("ACME リクエストエラー: {detail}").into(),
        Msg::RemoteTlsErrNeedSelfSigned => "LAN 自己署名証明書がまだ生成されていません。「適用」を押して生成してください。".into(),
        Msg::RemoteTlsErrMissingSelfSignedKey => "LAN 自己署名証明書の秘密鍵ファイルが見つかりません。".into(),
        Msg::RemoteTlsErrNoDomainConfigured => "独自ドメインがまだ設定されていません。".into(),
        Msg::RemoteTlsErrNoAcmeCert { domain } => format!("ドメイン {domain} の Let's Encrypt 証明書がまだ発行されていません。「適用」を押して発行してください。").into(),
        Msg::RemoteTlsErrMissingAcmeKey { domain } => format!("ドメイン {domain} の秘密鍵ファイルが見つかりません。").into(),
        Msg::OnboardingStepHeaderInstallCli => "ステップ 3/4 · CLI インストール".into(),
        Msg::OnboardingInstallCliPrompt =>
            "お使いの PC のシステム PATH に JeikCode CLI がまだ登録されていません。jeikcode をシステムコマンドとしてインストールしますか？".into(),
        Msg::OnboardingInstallCliYes => "はい".into(),
        Msg::OnboardingInstallCliYesHint =>
            "どのターミナルからでも実行できるよう jeikcode を PATH に追加します".into(),
        Msg::OnboardingInstallCliNo => "いいえ".into(),
        Msg::OnboardingInstallCliNoHint => "今回はスキップして設定を続行します".into(),
        Msg::OnboardingInstallCliInstalling => "JeikCode CLI を PATH にインストールしています...".into(),
        Msg::OnboardingInstallCliSuccess { path } =>
            format!("✓ JeikCode CLI を PATH にインストールしました: {path}").into(),
        Msg::OnboardingInstallCliFailed { error } =>
            format!("JeikCode CLI を PATH にインストールできませんでした: {error}").into(),
        Msg::AttachMaxImagesLimit { limit } =>
            format!("1回のリクエストで添付できる画像は最大 {limit} 枚です。システム設定から上限を引き上げられます。").into(),
        Msg::StatusBgTasksBadge { count } => format!("バックグラウンド {count} 件").into(),
        Msg::BgTaskPromotedBadge { id } => format!("[バックグラウンド移行 {id}]").into(),
        Msg::BgTaskDetachedBadge { id } => format!("[常駐サービス {id}]").into(),
        Msg::BgTaskHandoffBadge { id } => format!("[ユーザーへ引継ぎ {id}]").into(),
        Msg::SysEventTaskCompleted => "バックグラウンドタスクが完了しました".into(),
        Msg::SysEventTaskFailed => "バックグラウンドタスクが失敗しました".into(),
        Msg::SysEventUserTerminated => "ユーザーがタスクを停止しました".into(),
        Msg::SysEventExternalKilled => "外部シグナルによりタスクが停止されました".into(),
        Msg::SysEventHardTimeout => "最大実行時間の上限に達したため停止しました".into(),
        Msg::SysEventHardTimeoutWarning => "最大実行時間の上限に近づいています".into(),
        Msg::SysEventDaemonRestarted => "サービス再起動前の未完了タスク通知".into(),
        Msg::SysEventProgressPulse => "定期進捗チェック".into(),
        Msg::SysEventTaskUpdate => "バックグラウンドタスク更新".into(),
        Msg::TasksPanelHeader { foreground, background } => format!("プロセス · フォアグラウンド {foreground} · バックグラウンド {background}").into(),
        Msg::TasksPanelMore { count } => format!("… 他 {count} 件 · /tasks で一覧表示").into(),
        Msg::CmdDescTasks => "バックグラウンドタスク".into(),
        Msg::CmdDescProcess => "主要プロセスの詳細を開く".into(),
        Msg::TasksModalTitle => "プロセス一覧".into(),
        Msg::TasksModalEmpty => "実行中のバックグラウンドタスクはありません".into(),
        Msg::TasksModalHint => "↑/↓ 選択 · Enter ログ · t 端末を引継ぐ · k 停止 · Esc 閉じる".into(),
        Msg::TasksLogTitle { id } => format!("タスクログ · {id}").into(),
        Msg::TasksLogHint => "↑/↓ スクロール · PgUp/PgDn ページ · Esc 戻る".into(),
        Msg::TasksLogMissing => "ログファイルを開けません".into(),
        Msg::TasksAttachTitle { id } => format!("タスク引継ぎ · {id}").into(),
        Msg::TasksAttachHint => "Enter 送信 · Esc 戻る（プロセスは継続実行）".into(),
        Msg::TasksAttachUnavailable => "端末入力は実行中の PTY タスクでのみ利用可能です".into(),
        Msg::TasksPtyAgentControlled => "Agent がこの端末を引き受けています。Agent が入力を引き渡すまでお待ちください".into(),
        Msg::TasksAttachInputLabel => "入力".into(),
        Msg::Sleeping => "スリープ中".into(),
        Msg::TasksPtyWaitingBadge => "入力待ち".into(),
        Msg::TasksPtyWaitingHint { count } => {
            format!("{count} 件の端末が入力待ち · Ctrl+G").into()
        }
        Msg::TasksPtyTabHint => {
            "Tab/Shift+Tab 切替 · Enter 送信 · Shift+Enter 改行 · Ctrl+Enter/F2 Agentへ返却 · Ctrl+C ^C · Ctrl+H 表示切替 · Esc 戻る".into()
        }
        Msg::TasksPtyLockedHint => "Tab/Shift+Tab 切替 · Esc/Ctrl+G 戻る".into(),
        Msg::TasksPtyOwnerChanged => {
            "送信前に入力制御が AI に戻りました。Esc で戻ってください。".into()
        }
        Msg::TasksPtyExited => "端末プロセスは終了しました。".into(),
        Msg::TasksPtyMaskOn => "マスク".into(),
        Msg::TasksPtyMaskOff => "平文".into(),
        Msg::TasksKillHint { id } => format!("もう一度 k を押して {id} を停止").into(),
        Msg::TasksKilled { id } => format!("{id} を停止しました").into(),
        Msg::TasksKilling { id } => format!("{id} に停止シグナルを送信しました").into(),
        Msg::TasksKillFailed { id } => format!("{id} の停止に失敗しました").into(),
        Msg::ProcessModalTitle => "プロセス詳細".into(),
        Msg::ProcessModalEmpty => "プロセス詳細はまだありません".into(),
        Msg::ProcessModalHint => "↑/↓ 選択 · Enter/Space 折りたたみ · PgUp/PgDn 内容をスクロール · Esc 閉じる".into(),
        Msg::ProcessKindThinking => "思考".into(),
        Msg::ProcessKindTool => "ツール".into(),
        Msg::ProcessKindEvent => "タスクイベント".into(),
        Msg::TaskKindPromoted => "フォアグラウンド".into(),
        Msg::TaskKindDetached => "バックグラウンド".into(),
        Msg::TaskKindHandoff => "ユーザー引継ぎ".into(),
        Msg::SystemEventOwnerUser => "ユーザー".into(),
        Msg::SystemEventOwnerAgent => "Agent".into(),
        Msg::SystemEventReason { detail } => format!("理由：{detail}").into(),
        Msg::CacheEstimateMarker => "推定".into(),
        Msg::CmdDescTokens => "コンテキスト使用量".into(),
        Msg::TokensModalTitle => "トークンとコンテキスト使用量".into(),
        Msg::TokensModalHint => "↑/↓ スクロール · PgUp/PgDn ページ · Esc 閉じる".into(),
        Msg::WelcomeTipTokens => "コンテキスト使用量を表示".into(),
        Msg::WelcomeTipCtrlT => "思考強度を切り替え".into(),
        Msg::WelcomeTipPageKeys => "Todo リストをページ送り".into(),
        Msg::WelcomeTipTaskPageKeys => "タスクリストをページ送り".into(),
        Msg::ProviderPanelFieldReasoningEffort => "思考の強さ".into(),
        Msg::InitCodeGraphTitle => "コードグラフを構築".into(),
        Msg::InitCodeGraphBody => "現在のディレクトリが巨大なルート（/root、C ドライブ直下、無関係な複数プロジェクトを混在させた大規模ディレクトリなど）でないことを確認してください。ノイズや性能低下の原因になります。".into(),
        Msg::InitCodeGraphConfirm => "確認済み".into(),
        Msg::InitCodeGraphCancel => "キャンセル".into(),
        Msg::InitCodeGraphBusy => "コードグラフを初期化しています…".into(),
        Msg::InitCodeGraphSuccessTitle => "コードグラフの初期化に成功しました".into(),
        Msg::InitCodeGraphSuccessBody => "現在のプロジェクトに .jeikcode/codegraph インデックスを生成しました。".into(),
        Msg::InitCodeGraphFailed => "コードグラフの初期化に失敗しました".into(),
        Msg::InitCodeGraphNoticeHint => "Enter / Esc で閉じる".into(),
        Msg::CmdDescWebui => "WebUI を開く".into(),
        Msg::CmdDescModelAdd => "モデルを管理".into(),
        Msg::CmdDescNew => "新しい会話を開始（会話をクリア）".into(),
        Msg::CmdDescSessions => "履歴セッションを表示・切替".into(),
        Msg::CmdDescInit => "コードグラフを初期化".into(),
        Msg::CmdDescSetup => "JeikCode を再初期化".into(),
        Msg::SetupConfirmTitle => "/setup 再初期化".into(),
        Msg::SetupConfirmBody =>
            "デフォルトの設定アセット・プロンプト・設定項目をデフォルト値に再同期し、スキルとコマンドを再読み込みします。\nチャット履歴、セッション記録、プロジェクトのセッション記録、モデル設定は保持され、削除されません。\n確認後、画面をクリアしてウェルカムページに戻ります。続行しますか？".into(),
        Msg::SetupConfirmAccept => "リセットを確認".into(),
        Msg::SetupConfirmCancel => "キャンセル".into(),
        Msg::HintMultiLineInput =>
            "  ⓘ 改行入力：Ctrl+J、Shift/Ctrl+Enter、Alt+Enter フルスクリーン\n    画像を貼り付け：Alt+V\n\n"
                .into(),
        Msg::CtxLabelSkillsPrompt => "スキルプロンプト".into(),
        Msg::CtxLabelMcpPrompt => "MCP プロンプト".into(),
        Msg::CliHelpResume => "ID を指定してセッションを再開（または \"latest\"）".into(),
        Msg::CliHelpInitialPrompt => "対話型画面を起動して初期プロンプトを送信".into(),
        _ => super::en::en(msg),
    }
}
