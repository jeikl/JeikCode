use super::messages::{CompactFoldReason, Msg};
use std::borrow::Cow;

pub(super) fn zh_tw(msg: Msg<'_>) -> Cow<'static, str> {
    match msg {
        Msg::SessionShared => "已共用目前工作階段（與瀏覽器即時互通）".into(),
        Msg::SessionModelRequired => "未設定模型：請先使用 /model 或 /provider 新增提供商和模型後再開始對話。".into(),
        Msg::ConfigSyncIntroduction => "\n🔍 偵測到預設設定（已自動保護使用者模型、預設模型與檔位等自訂項目）發生變更：\n   MCP / skills 相關項目預設不勾選（多為自訂連線），可用空格勾選後覆蓋。\n   覆蓋檔案或目錄項目如下（使用 ↑/↓ 導覽，[空格] 選擇/取消，[d] 檢視差異，[a] 全選，[Enter] 確認更新，[ESC] 跳過）：\n".into(),
        Msg::ConfigSyncSourceTarget { change, source, target } => match change {
            super::ConfigSyncChange::New => format!("來源：{source} → 目標（新增）：{target}").into(),
            super::ConfigSyncChange::Modified => format!("來源：{source} → 目標（覆蓋）：{target}").into(),
            super::ConfigSyncChange::Obsolete => format!("目標（清理/遷移）：{target}").into(),
        },
        Msg::ServerNoServices => "沒有已安裝的 JeikCode 服務。".into(),
        Msg::WelcomeBannerLine1 => "歡迎使用 JeikCode — 你的終端 AI 程式助手".into(),
        Msg::WelcomeBannerLine2 => "直接輸入問題或任務即可開始對話；輸入 / 可開啟指令清單。".into(),
        Msg::WelcomeOptionConfigureManually => "手動設定".into(),
        Msg::WelcomeOptionConfigureManuallyHint => "手動輸入 API 金鑰與 Base URL".into(),
        Msg::WelcomeOptionSkip => "暫時跳過".into(),
        Msg::WelcomeOptionSkipHint => "直接進入對話介面，稍後設定".into(),
        Msg::WelcomeTipsHeading => "上手提示：".into(),
        Msg::WelcomeTipModel => "切換目前使用的模型".into(),
        Msg::WelcomeTipProvider => "管理供應商".into(),
        Msg::WelcomeTipModels => "管理模型".into(),
        Msg::WelcomeTipResume => "檢視歷史工作階段".into(),
        Msg::WelcomeTipSkills => "瀏覽可用技能".into(),
        Msg::WelcomeTipPlugin => "管理外掛程式與市場".into(),
        Msg::WelcomeTipWebui => "開啟網頁端".into(),
        Msg::WelcomeTipMcp => "檢視 MCP 伺服器狀態".into(),
        Msg::WelcomeTipPlan => "檢視或切換 Plan 模式".into(),
        Msg::WelcomeTipSession => "開始全新工作階段".into(),
        Msg::WelcomeTipGoal => "設定目標驅動模式".into(),
        Msg::WelcomeTipInit => "初始化專案配置".into(),
        Msg::WelcomeTipLanguage => "切換語言".into(),
        Msg::ProviderPanelTabAccounts => "提供商".into(),
        Msg::ProviderPanelTabModels => "模型".into(),
        Msg::ProviderPanelEmptyAccounts => "（尚無 Provider — 按 Ctrl+A 新增）".into(),
        Msg::ProviderPanelTabEndpoints => "端點".into(),
        Msg::ProviderPanelAddEndpointRow => "+ 新增端點".into(),
        Msg::ProviderPanelEndpointsHint => "Enter 預設 · Ctrl+A 新增 · Ctrl+E 編輯 · Ctrl+Dx2 刪除 · Tab · Esc".into(),
        Msg::ProviderPanelFilteredEndpointsHint { account } =>
            format!("〔{account}〕· Enter 預設 · Ctrl+A 新增 · Ctrl+E 編輯 · Ctrl+Dx2 刪除 · Tab 全部 · Esc").into(),
        Msg::ProviderPanelAddEndpointTitle => "【新增端點】".into(),
        Msg::ProviderPanelEditEndpointTitle { id } =>
            format!("【編輯端點 {id}】").into(),
        Msg::ProviderPanelEndpointFormHint => "Space 勾選 · Ctrl+S 儲存 · Esc 返回".into(),
        Msg::ProviderPanelEndpointSaved => "端點已儲存。".into(),
        Msg::ProviderPanelNoMatchingAccounts => "（無相符的 Provider）".into(),
        Msg::ProviderPanelEmptyModels => "（尚無模型 — 按 Ctrl+A 新增，將取得上游 /models）".into(),
        Msg::ProviderPanelNoMatchingModels => "（無相符的模型）".into(),
        Msg::ProviderPanelLegacyBadge => "舊版".into(),
        Msg::ProviderPanelDefaultBadge => "預設".into(),
        Msg::ProviderPanelModelCount { count } => format!("{count} 個模型").into(),
        Msg::ProviderPanelAddModelRow => "＋ 新增模型".into(),
        Msg::ProviderPanelAddProviderRow => "＋ 新增自訂 provider".into(),
        Msg::ProviderPanelCustomProvider => "自訂提供商".into(),
        Msg::ProviderPanelAccountsHint =>
            "Ctrl+A 新增 · Enter/Ctrl+E 編輯 · Ctrl+Dx2 刪除 · Tab · Esc".into(),
        Msg::ProviderPanelModelsHint =>
            "Enter 預設 · Ctrl+A 新增 · Ctrl+E 編輯 · Ctrl+Dx2 刪除 · Tab · Esc".into(),
        Msg::ProviderPanelFilteredModelsHint { account } =>
            format!("〔{account}〕· Enter 預設 · Ctrl+A 新增 · Ctrl+E 編輯 · Ctrl+Dx2 刪除 · Tab 全部 · Esc").into(),
        Msg::ProviderPanelModelSaved { model } => format!("已儲存模型「{model}」。").into(),
        Msg::ProviderPanelImageDirectWhileVlSet => {
            "圖片將直發本模型；要用 VL 請關閉「支援圖片輸入」。".into()
        }
        Msg::ProviderPanelAddTitle => "【新增 Provider】".into(),
        Msg::ProviderPanelEditAccountTitle { account } =>
            format!("【編輯提供商 {account}】").into(),
        Msg::ProviderPanelAddModelTitle => "【新增模型】".into(),
        Msg::ProviderPanelEditModelTitle => "【編輯模型】".into(),
        Msg::ProviderPanelFieldVendor => "廠商".into(),
        Msg::ProviderPanelFieldProvider => "提供商".into(),
        Msg::ProviderPanelFieldAccount => "提供商".into(),
        Msg::ProviderPanelFieldEndpoint => "端點".into(),
        Msg::ProviderPanelFieldEndpoints { count } => format!("端點 ({count})").into(),
        Msg::ProviderPanelEndpointCount { count } => format!("{count} 個端點").into(),
        Msg::ProviderPanelEndpointFullUrl => "自訂".into(),
        Msg::ProviderPanelSaveButton => "儲存".into(),
        Msg::ProviderPanelFieldName => "名稱".into(),
        Msg::ProviderPanelFieldProtocol => "協定".into(),
        Msg::ProviderPanelRequired => "(必填)".into(),
        Msg::ProviderPanelLocked => "(鎖定)".into(),
        Msg::ProviderPanelFieldBaseUrl => "Base URL".into(),
        Msg::ProviderPanelFieldApiKey => "API 金鑰".into(),
        Msg::ProviderPanelFieldModel => "模型".into(),
        Msg::ProviderPanelFieldWindow => "上下文視窗".into(),
        Msg::ProviderPanelFieldMaxTokens => "最大輸出".into(),
        Msg::ProviderPanelRecommended => "推薦".into(),
        Msg::ProviderPanelCapabilitySourceVendorList => "廠商宣告".into(),
        Msg::ProviderPanelCapabilitySourceModelsDev => "目錄共識".into(),
        Msg::ProviderPanelCapabilitySourceNameInference => "名稱推論".into(),
        Msg::ProviderPanelCapabilitySourceUnknown => "未偵測到".into(),
        Msg::ProviderPanelFieldSupportsVision => "圖片輸入".into(),
        Msg::ProviderPanelVisionYes => "是 [✓]".into(),
        Msg::ProviderPanelVisionNo => "否 [ ]".into(),
        Msg::ProviderPanelFieldSupportsVideo => "支援影片輸入？".into(),
        Msg::ProviderPanelFieldSupportsAudio => "支援音訊輸入？".into(),
        Msg::ProviderPanelFieldSupportsRichMedia => "支援文件與多媒體輸入？".into(),
        Msg::ProviderPanelFieldReasoningModel => "思考模型".into(),
        Msg::ProviderPanelFieldReasoningHistory => "思考歷史".into(),
        Msg::ProviderPanelReasoningYes => "是 [✓]".into(),
        Msg::ProviderPanelReasoningNo => "否 [ ]".into(),
        Msg::ProviderPanelFieldMakeDefault => "設為預設".into(),
        Msg::ProviderPanelSwitchHint => "".into(),
        Msg::ProviderPanelSearchHint => "Enter".into(),
        Msg::ProviderPanelPickProviderTitle => "選擇供應商".into(),
        Msg::ProviderPanelPickAccountTitle => "選擇提供商".into(),
        Msg::ProviderPanelPickEndpointTitle => "選擇端點".into(),
        Msg::ProviderPanelSelectHint => "Enter 確認 · Esc 返回".into(),
        Msg::ProviderPanelEnterSearch => "Enter 搜尋".into(),
        Msg::ProviderPanelNoMatches => "無相符項目".into(),
        Msg::ProviderPanelEnvHint { env } => format!("留空使用 ${env}").into(),
        Msg::ProviderPanelDefaultValue => "自動推薦".into(),
        Msg::ProviderPanelKeepOriginal => "留空保留原值".into(),
        Msg::ProviderPanelProviderFormHint => "Space 勾選 · Esc 返回".into(),
        Msg::ProviderPanelAccountFormHint => "Esc 返回".into(),
        Msg::ProviderPanelAddAccountHint => "Space 切換 · Ctrl+N 加端點 · Ctrl+D 刪端點 · Ctrl+S 儲存 · Esc 返回".into(),
        Msg::ProviderPanelEditAccountLockedHint => "Space 勾選 · Ctrl+S 儲存 · Esc 返回".into(),
        Msg::ProviderPanelEditAccountHint => "Space 切換 · Ctrl+N 加端點 · Ctrl+D 刪端點 · Ctrl+S 儲存 · Esc 返回".into(),
        Msg::ProviderPanelAccountNeedsKeyHint => "(該 provider 尚未設定)".into(),
        Msg::ProviderPanelModelFormHint => "Space 勾選 · Ctrl+S 儲存 · Esc 返回".into(),
        Msg::ProviderPanelModelPlaceholder => "—".into(),
        Msg::ProviderPanelUpstreamListLabel => "上游模型清單".into(),
        Msg::ProviderPanelUpstreamPickHint => "Tab/Enter".into(),
        Msg::ProviderPanelUpstreamLoading => "載入中…".into(),
        Msg::ProviderPanelUpstreamLoaded { n } =>
            format!("{n} 個模型").into(),
        Msg::ProviderPanelUpstreamEmpty => "上游無模型清單，可直接輸入模型 id".into(),
        Msg::ProviderPanelUpstreamFailed { error } =>
            format!("上游清單請求失敗（{error}），可直接輸入模型 id").into(),
        Msg::ProviderPanelUpstreamNoUrl => "無可用上游位址，可直接輸入模型 id".into(),
        Msg::ModelPickerTitle => "選擇模型".into(),
        Msg::ModelPickerSearchPlaceholder => "搜尋模型、供應商或類型…".into(),
        Msg::ModelsManagerTitle => "管理模型".into(),
        Msg::ModelsManagerHint => "Enter 編輯 · Ctrl+A 新增 · Ctrl+D 刪除 · Esc 返回".into(),
        Msg::ModelsAddNewRow => "+ 新增模型".into(),
        Msg::ModelsDeleteConfirmTitle => "刪除模型".into(),
        Msg::ModelsDeleteConfirmBody { provider, model } =>
            format!("確定刪除 {provider} · {model}？").into(),
        Msg::ModelsDeleteConfirmYes => "刪除".into(),
        Msg::ModelsDeleteConfirmNo => "取消".into(),
        Msg::ModelPickerNoModelsConfigured => "(未設定模型 — 請使用 /provider 新增)".into(),
        Msg::ModelPickerNoModelsMatch => "(無相符模型)".into(),
        Msg::ModelPickerNoModelsMatchQuery { query } =>
            format!("(無相符 “{query}” 的模型 — 按 Backspace 清除)").into(),
        Msg::ModelSwitched { provider, model } =>
            format!("  目前工作階段已切換至 {provider} · {model}\n").into(),
        Msg::ModelSwitchedAndDefault { provider, model } =>
            format!("  已切換至 {provider} · {model}，並設為新工作階段的預設值\n").into(),
        Msg::LanguageSwitched { label, locale } =>
            format!("✓ 語言已切換至 {label} ({locale})\n").into(),
        Msg::CmdDescHelp => "顯示幫助資訊與所有可用指令".into(),
        Msg::CmdDescModel => "切換模型".into(),
        Msg::CmdDescProvider => "新增提供商".into(),
        Msg::CmdDescQuit => "結束 JeikCode 對話".into(),
        Msg::StreamStalled => "按 esc 可取消".into(),
        Msg::CompactNothingShort => "（無需壓縮 — 對話較短）\n".into(),
        Msg::CompactStarting => "（正在使用 LLM 摘要進行壓縮...）\n".into(),
        Msg::CompactInterrupted => "（壓縮已中斷 — coding runtime 已變更或停止）\n".into(),
        Msg::CompactWindowTooSmall { window, overhead } =>
            format!("目標模型上下文視窗（{window}）不足以容納系統提示詞、工具定義與摘要開銷（約 {overhead}），已暫停自動壓縮；請調大視窗、切換更大模型或新開工作階段。").into(),
        Msg::CompactModelDownshiftNote { from_window, to_window } =>
            format!("已由原模型完成降窗壓縮（{from_window} → {to_window}）").into(),
        Msg::CompactUnavailableDuringSync => "同步模式下 /compact 暫不可用；請先執行 /sync off".into(),
        Msg::CompactUnavailableDuringResync => "本地 runtime 尚未恢復最新同步會話，暫不能執行 /compact".into(),
        Msg::LocalRuntimeRestorePending => "本地 runtime 正在恢復同步會話，請稍候".into(),
        Msg::LocalRuntimeRestoreTimedOut => "本地 runtime 恢復逾時，已重新接回 Live 同步".into(),
        Msg::CompactNothingNoSavings { before, after } =>
            format!("（無需壓縮 — 壓縮後不會節省 token：{} → {}）\n", before, after).into(),
        Msg::CompactDropped { messages, before, after } =>
            format!("（已壓縮 — 捨棄 {} 條訊息，{} → {} tokens）\n", messages, before, after).into(),
        Msg::Compacting => "正在壓縮…".into(),
        Msg::CompactingSlow => "正在壓縮…（較慢）".into(),
        Msg::CompactMarkDrain { messages, before, after } =>
            format!("已壓縮 · 摘要 {} 條 · ~{}→~{} tok", messages, before, after).into(),
        Msg::CompactMarkStub { saved, reason } if reason.is_empty() =>
            format!("已摺疊工具輸出 · 節省 ~{} tok", saved).into(),
        Msg::CompactMarkStub { saved, reason } =>
            format!("已摺疊工具輸出（{}） · 節省 ~{} tok", reason, saved).into(),
        Msg::CompactFoldReason(reason) => match reason {
            CompactFoldReason::ColdCache => "冷快取閒置，免費預摺疊",
            CompactFoldReason::PrecomputeUnavailable => "預壓縮失敗，觸發工程摺疊",
            CompactFoldReason::MaxWatermark => "達到最大水位，觸發緊急工程摺疊",
            CompactFoldReason::ColdWatermark => "冷快取達到水位，觸發工程摺疊",
            CompactFoldReason::Threshold => "達到壓縮線，觸發工程摺疊",
            CompactFoldReason::Suppressed => "摘要介面遭抑制，改用工程摺疊",
            CompactFoldReason::SummaryFailed => "摘要失敗，回退工具輸出摺疊",
            CompactFoldReason::SummaryTimedOut => "摘要逾時，回退工具輸出摺疊",
            CompactFoldReason::ManualFallback => "手動壓縮無可摘要輪次，回退工具輸出摺疊",
            CompactFoldReason::OverflowFold => "上下文溢位，緊急摺疊工具輸出",
            CompactFoldReason::OverflowTruncate => "上下文溢位，截斷超長訊息",
        }.into(),
        Msg::CompactThresholdStatus { summary, effective, path } =>
            format!(
                "  自動壓縮閾值：{summary}\n  \
                 目前模型生效：{effective}\n  \
                 設定檔：{path}\n  \
                 用法：/compact threshold <350k | 35% | 0.35 | off | default>\n"
            )
            .into(),
        Msg::CompactThresholdUpdated { summary, effective, path } =>
            format!(
                "  已更新自動壓縮閾值 → {summary}\n  \
                 目前模型生效：{effective}\n  \
                 已儲存至：{path}\n"
            )
            .into(),
        Msg::CompactThresholdInvalid { input } =>
            format!(
                "無效的自動壓縮閾值「{input}」。請使用百分比（10%-100% 或 0.1-1.0）、Token 數（>= 8000，例如 350k）、'off' 或 'default'。"
            )
            .into(),
        Msg::AgentRetryEmpty { attempt, max, wait } => if wait > 0 {
            format!("模型回傳空回應，{wait} 秒後重試（{attempt}/{max}）…")
        } else {
            format!("模型回傳空回應，正在重試（{attempt}/{max}）…")
        }.into(),
        Msg::AgentRetryThinking { attempt, max, wait } => if wait > 0 {
            format!("模型只回傳了思考，{wait} 秒後重試（{attempt}/{max}）…")
        } else {
            format!("模型只回傳了思考，正在重試（{attempt}/{max}）…")
        }.into(),
        Msg::AgentRetryMalformed { attempt, max, wait } => if wait > 0 {
            format!("回應格式異常，{wait} 秒後重試（{attempt}/{max}）…")
        } else {
            format!("回應格式異常，正在重試（{attempt}/{max}）…")
        }.into(),
        Msg::AgentRetryFirstToken { secs, attempt, max } =>
            format!("模型延遲過高：{secs} 秒內無回應，正在重試（{attempt}/{max}）…").into(),
        Msg::AgentRetryApi { reason, wait, attempt, max } =>
            format!("API 錯誤 {reason}，{wait} 秒後重試（{attempt}/{max}）…").into(),
        Msg::AgentOverWindow { estimate_k, window_k, buffer_k } =>
            format!(
                "請求約 {estimate_k}K tokens 已達內容視窗水位（視窗約 {window_k}K − 緩衝 {buffer_k}K）：請精簡輸入或改用更大視窗的模型。"
            ).into(),
        Msg::AgentContextOverflow { round, attempt } =>
            format!("第 {round} 輪內容視窗溢位（第 {attempt} 次嘗試）；正在壓縮並重試").into(),
        Msg::AgentReasoningCompatFallback =>
            "目前模型不相容先前其他模型的思考紀錄，正在略過不相容思考區塊並自動重試".into(),
        Msg::AgentReasoningCompatRecovered =>
            "已為目前模型隔離不相容的歷史思考並恢復請求（原始思考紀錄仍完整保留）".into(),
        Msg::AgentStreamReconnecting { attempt, max } =>
            format!("串流閒置逾時 — 正在重新連線（{attempt}/{max}）").into(),
        Msg::AgentResponseTruncated => "回應已截斷：finish_reason=length".into(),
        Msg::AgentUnsupportedSnapshot { version, supported } =>
            format!("不支援的快照版本 {version}（核心支援 {supported}）；將以空白工作階段啟動").into(),
        Msg::AgentModelHighLatencyTerminal { retries, secs } =>
            format!("模型延遲過高，請稍後再試（連續 {retries} 次在 {secs} 秒內未收到首個回應）").into(),
        Msg::AgentExhaustedMalformed { max } =>
            format!("模型連續 {max} 次回傳無法解析的回應（上游偶發異常）。可直接重試，或稍後再試。").into(),
        Msg::AgentExhaustedThinkingOverWindowIntro { max } =>
            format!("模型連續 {max} 次只回傳思考、未給出正文或工具呼叫。如前所述，本次請求已超過模型內容視窗——請精簡輸入或執行 /compact 後重試。").into(),
        Msg::AgentExhaustedThinkingOverWindowSize { max, prompt_k, window_k } =>
            format!("模型連續 {max} 次只回傳思考、未給出正文或工具呼叫。目前請求約 {prompt_k}K tokens，已接近或超過模型視窗（約 {window_k}K），建議執行 /compact 或精簡輸入後重試。").into(),
        Msg::AgentExhaustedThinkingGeneric { max } =>
            format!("模型連續 {max} 次只回傳思考、未給出正文或工具呼叫。可直接重試，或稍後再試。").into(),
        Msg::AgentExhaustedEmptyOverWindowIntro { max } =>
            format!("模型連續 {max} 次回傳空回應。如前所述，本次請求已超過模型內容視窗——請精簡輸入或執行 /compact 後重試。").into(),
        Msg::AgentExhaustedEmptyOverWindowSize { max, prompt_k, window_k } =>
            format!("模型連續 {max} 次回傳空回應。目前請求約 {prompt_k}K tokens，已接近或超過模型視窗（約 {window_k}K），建議執行 /compact 或精簡輸入後重試。").into(),
        Msg::AgentExhaustedEmptyGeneric { max } =>
            format!("模型連續 {max} 次回傳空回應（上游偶發異常，與內容長度無關）。可直接重試，或稍後再試。").into(),
        Msg::AgentStatusRateLimited => "請求過於頻繁或額度已用盡".into(),
        Msg::AgentStatusUpstreamUnavailable => "上游服務暫時無法使用".into(),
        Msg::AgentStatusResponseTimeout => "模型回應逾時".into(),
        Msg::AgentStatusConnectionFailed => "網路連線失敗".into(),
        Msg::AgentStatusInsufficientBalance => "帳戶餘額不足".into(),
        Msg::AgentStatusUnauthorized => "API 金鑰未授權或已失效".into(),
        Msg::StreamReadRetryExhausted { attempts } =>
            format!("網路連線中斷：遠端關閉或重設了連線，自動重新連線 {attempts} 次後仍失敗，可重試。").into(),
        Msg::StreamReadPartialResponse =>
            "回應中斷：已保留可安全儲存的部分回覆，可繼續。".into(),
        Msg::StreamReadInterrupted =>
            "網路連線中斷：遠端關閉或重設了連線，可重試。".into(),
        Msg::AgentAutoRetry { max } =>
            format!("連線中斷，正在自動重新連線（最多 {max} 次），已保留目前輸出…").into(),
        Msg::AgentRetryProgress { attempt, max } =>
            format!("連線中斷，已保留目前輸出，重試 {attempt}/{max} 次").into(),
        Msg::AgentRetryStallProgress { attempt, max, has_output } => if has_output {
            format!("串流閒置逾時，已保留目前輸出，重試 {attempt}/{max} 次")
        } else {
            format!("串流閒置逾時，正在重試 {attempt}/{max} 次")
        }.into(),
        Msg::AgentRetryDropProgress { attempt, max, has_output } => if has_output {
            format!("網路連線中斷，已保留目前輸出，重試 {attempt}/{max} 次")
        } else {
            format!("網路連線中斷，正在重試 {attempt}/{max} 次")
        }.into(),
        Msg::AgentRetryRecovered { attempts } =>
            format!("連線已恢復（重試 {attempts} 次後繼續）").into(),
        Msg::AgentStreamTimeoutTerminal =>
            "自動重新連線後串流回應仍逾時，已終止本輪".into(),
        Msg::AgentRateLimitedWaiting { secs } =>
            format!("觸發速率限制，{secs} 秒後自動重試…").into(),
        Msg::AgentRateLimitedPaused { detail } => if detail.trim().is_empty() {
            "達到速率限制額度，已暫停，請等待重設或切換模型後繼續".into()
        } else {
            format!("達到速率限制已暫停：{detail}").into()
        },
        Msg::AgentStreamTimeoutPartialResponse =>
            "串流在已產生部分回覆後逾時；已保留部分回覆，可繼續。".into(),
        Msg::StreamReadResetHint =>
            "此錯誤常見於公司網路或代理環境，請檢查代理、VPN 或防火牆設定後重試。".into(),
        Msg::StreamReadDetailsPrefix => "詳細資訊：".into(),
        Msg::AgentEchoLoopNotice { final_warning } => if final_warning {
            "疑似複讀死迴圈：偵測到連續重複相同的輸出與工具呼叫，已提示模型最後一次調整方向，否則將終止本輪。".into()
        } else {
            "疑似複讀死迴圈：偵測到連續重複相同的輸出與工具呼叫，已提示模型調整方向。".into()
        },
        Msg::AgentEchoLoopTerminal { rounds } =>
            format!("已停止：模型連續 {rounds} 輪複讀相同的推理、文字與工具呼叫模式").into(),
        Msg::AgentToolLoopWarning { threshold } =>
            format!("疑似工具呼叫迴圈：相同呼叫或唯讀批次處理連續 {threshold} 次回傳相同結果，已提示模型調整策略").into(),
        Msg::AgentToolLoopTerminal { threshold } =>
            format!("偵測到工具呼叫死迴圈：相同呼叫或唯讀批次處理連續 {threshold} 次回傳相同結果，已在下次請求前停止").into(),
        Msg::AgentRepeatLoopTerminal { rounds } =>
            format!("已停止：模型連續 {rounds} 輪重複相同的工具呼叫模式").into(),
        Msg::AgentMaxRoundsReached { cap } =>
            format!("已達到最大輪次上限（{cap} 輪）；已停止呼叫工具並產生進度總結與後續建議。").into(),
        Msg::ProviderStepType => {
            "類型？（chat-completions / responses / anthropic / gemini）".into()
        }
        Msg::ProviderStepTypeWithHint { current } => format!(
            "類型？[{current}]（chat-completions / responses / anthropic / gemini，留空保持不變）"
        )
        .into(),
        Msg::ProviderUnknownType => {
            "未知類型。請選擇 chat-completions / responses / anthropic / gemini。".into()
        }
        Msg::ProviderUnknownTypeEdit => {
            "未知類型。請選擇 chat-completions / responses / anthropic / gemini 或留空。".into()
        }
        Msg::RemoteTlsEmptyDomain => "(未填寫網域)".into(),
        Msg::RemoteTlsEmptyPath => "(未填寫路徑)".into(),
        Msg::RemoteTlsLogSelfSignedInit => "[01/04] 正在初始化區域網路自簽憑證申請任務...".into(),
        Msg::RemoteTlsLogSelfSignedCa { ips } => format!("[02/04] 正在準備本地根 CA 與區域網路 SAN 位址 ({ips})...").into(),
        Msg::RemoteTlsLogSelfSignedSaved => "[03/04] 已簽發 ECDSA P-256 伺服器憑證並安全儲存至 ~/.jeikcode/certs/self-signed/。".into(),
        Msg::RemoteTlsLogSelfSignedApply => "[04/04] 憑證與私鑰驗證通過，正在熱載入 HTTPS 監聽...".into(),
        Msg::RemoteTlsLogAcmeInit => "[01/05] 正在初始化 Let's Encrypt 網域憑證申請任務...".into(),
        Msg::RemoteTlsLogAcmeAccount { domain } => format!("[02/05] 正在取得 Let's Encrypt ACME 目錄並註冊免信箱帳戶 ({domain})...").into(),
        Msg::RemoteTlsLogAcmePort80 => "[03/05] 已在 80 連接埠啟動臨時 HTTP-01 驗證回應，等待 CA 回源驗證...".into(),
        Msg::RemoteTlsLogAcmePort80Fallback { port, err } => format!("[03/05] 提示：未能獨佔綁定 80 連接埠（{err}）；若已由反向代理轉發至本機 {port} 連接埠仍可完成驗證...").into(),
        Msg::RemoteTlsLogAcmeTrigger => "[03/05] 已註冊 HTTP-01 驗證權杖並通知 Let's Encrypt 開始驗證...".into(),
        Msg::RemoteTlsLogAcmeCsr { domain } => format!("[04/05] 網域驗證通過，正在向 Let's Encrypt 提交 CSR 並下載受信任憑證 ({domain})...").into(),
        Msg::RemoteTlsLogAcmeApply => "[05/05] 憑證驗證通過並已儲存至 ~/.jeikcode/certs/acme/，正在自動套用 HTTPS 監聽...".into(),
        Msg::RemoteTlsLogCustomInit => "[01/03] 正在初始化本地自訂憑證解析任務...".into(),
        Msg::RemoteTlsLogCustomRead { cert, key } => format!("[02/03] 正在讀取並驗證 PEM 憑證 ({cert}) 與私鑰 ({key})...").into(),
        Msg::RemoteTlsLogCustomApply { hosts } => format!("[03/03] 憑證驗證通過（包含主機：{hosts}），正在熱載入 HTTPS 監聽...").into(),
        Msg::RemoteTlsLogSucceeded => "[OK] 憑證申請並驗證成功，已持久化生效。".into(),
        Msg::RemoteTlsLogStopped => "[STOP] 使用者已手動停止目前憑證申請任務。".into(),
        Msg::RemoteTlsLogRestartInterrupted => "[STOP] 偵測到服務重啟，上次憑證申請未完成，請點擊重試。".into(),
        Msg::RemoteTlsLogErrorLine { detail } => format!("[ERR] {detail}").into(),
        Msg::RemoteTlsErrRestartInterrupted => "偵測到服務重啟，上次憑證申請已中斷，請點擊重試。".into(),
        Msg::RemoteTlsErrStopped => "憑證申請已停止，可修改設定或點擊重試。".into(),
        Msg::RemoteTlsErrNoIps => "未偵測到可用監聽 IP 位址，無法簽發區域網路自簽憑證。".into(),
        Msg::RemoteTlsErrCancelled => "已取消".into(),
        Msg::RemoteTlsErrCustomPathsMissing => "請填寫完整的憑證檔案與私鑰檔案路徑，解析本地憑證後將顯示存取連結。".into(),
        Msg::RemoteTlsErrCustomNoHosts => "憑證未包含任何 SAN 網域/IP 或 CN 主機名稱，無法確定可存取連結。".into(),
        Msg::RemoteTlsErrInvalidDomain => "請輸入有效的公網網域（例如 ai.example.com），不可填寫 IP 位址或空值。".into(),
        Msg::RemoteTlsErrAcmeTimeout { domain } => format!("等待網域 {domain} HTTP-01 驗證逾時，請確認網域已解析至本機公網 IP 且 80 連接埠公網可達。").into(),
        Msg::RemoteTlsErrAcmeFailed { domain } => format!("網域 {domain} ACME 驗證失敗，請檢查 DNS 解析與 80 連接埠連線性後重試。").into(),
        Msg::RemoteTlsErrSavedVerify { detail } => format!("已儲存的憑證驗證失敗：{detail}").into(),
        Msg::RemoteTlsErrReadFile { path, detail } => format!("讀取檔案 {path} 失敗：{detail}").into(),
        Msg::RemoteTlsErrPemInvalid { detail } => format!("憑證或私鑰 PEM 無效：{detail}").into(),
        Msg::RemoteTlsErrAcmeRequest { detail } => format!("ACME 請求例外：{detail}").into(),
        Msg::RemoteTlsErrNeedSelfSigned => "尚未產生區域網路自簽憑證，請點擊「套用」產生。".into(),
        Msg::RemoteTlsErrMissingSelfSignedKey => "找不到區域網路自簽私鑰檔案。".into(),
        Msg::RemoteTlsErrNoDomainConfigured => "尚未設定自有網域。".into(),
        Msg::RemoteTlsErrNoAcmeCert { domain } => format!("網域 {domain} 尚未簽發 Let's Encrypt 憑證，請點擊「套用」申請。").into(),
        Msg::RemoteTlsErrMissingAcmeKey { domain } => format!("找不到網域 {domain} 的私鑰檔案。").into(),
        Msg::OnboardingStepHeaderInstallCli => "第 3/4 步 · 安裝系統命令".into(),
        Msg::OnboardingInstallCliPrompt =>
            "偵測到你的電腦尚未將 JeikCode CLI 安裝至系統，是否需要將 jeikcode 安裝為系統命令？".into(),
        Msg::OnboardingInstallCliYes => "是".into(),
        Msg::OnboardingInstallCliYesHint =>
            "將 jeikcode 安裝到系統 PATH，方便在任意終端直接輸入呼叫".into(),
        Msg::OnboardingInstallCliNo => "否".into(),
        Msg::OnboardingInstallCliNoHint => "暫不安裝，繼續完成設定".into(),
        Msg::OnboardingInstallCliInstalling => "正在將 JeikCode CLI 安裝為系統命令，請稍候...".into(),
        Msg::OnboardingInstallCliSuccess { path } =>
            format!("✓ 已將 JeikCode CLI 安裝為系統命令：{path}").into(),
        Msg::OnboardingInstallCliFailed { error } =>
            format!("未能將 JeikCode CLI 安裝為系統命令：{error}").into(),
        Msg::AttachMaxImagesLimit { limit } =>
            format!("單次請求最多可新增 {limit} 張圖片，可在系統設定調高上限。").into(),
        Msg::StatusBgTasksBadge { count } => format!("{count} 個背景任務").into(),
        Msg::BgTaskPromotedBadge { id } => format!("[已轉背景託管 {id}]").into(),
        Msg::BgTaskDetachedBadge { id } => format!("[常駐背景 {id}]").into(),
        Msg::BgTaskHandoffBadge { id } => format!("[已交給使用者 {id}]").into(),
        Msg::SysEventTaskCompleted => "背景任務已完成".into(),
        Msg::SysEventTaskFailed => "背景任務執行失敗".into(),
        Msg::SysEventUserTerminated => "任務已被手動終止".into(),
        Msg::SysEventExternalKilled => "背景程序被外部終止".into(),
        Msg::SysEventHardTimeout => "任務逾時並強制終止".into(),
        Msg::SysEventHardTimeoutWarning => "任務即將達到逾時上限".into(),
        Msg::SysEventDaemonRestarted => "服務重啟前未完成任務說明".into(),
        Msg::SysEventProgressPulse => "背景定時進度巡檢".into(),
        Msg::SysEventTaskUpdate => "背景任務更新".into(),
        Msg::TasksPanelHeader { foreground, background } => format!("進程 · 前景 {foreground} · 背景 {background}").into(),
        Msg::TasksPanelMore { count } => format!("… 還有 {count} 項 · /tasks 查看進程列表").into(),
        Msg::CmdDescTasks => "背景任務".into(),
        Msg::CmdDescProcess => "開啟關鍵細節過程檢視器".into(),
        Msg::TasksModalTitle => "進程列表".into(),
        Msg::TasksModalEmpty => "暫無執行中的背景任務".into(),
        Msg::TasksModalHint => "↑/↓ 選擇 · Enter 日誌 · t 接管終端 · k 終止 · Esc 關閉".into(),
        Msg::TasksLogTitle { id } => format!("任務日誌 · {id}").into(),
        Msg::TasksLogHint => "↑/↓ 捲動 · PgUp/PgDn 翻頁 · Esc 返回".into(),
        Msg::TasksLogMissing => "日誌檔案不可用".into(),
        Msg::TasksAttachTitle { id } => format!("任務接管 · {id}").into(),
        Msg::TasksAttachHint => "Enter 傳送 · Esc 返回（程序繼續執行）".into(),
        Msg::TasksAttachUnavailable => "僅執行中的 PTY 任務支援終端輸入".into(),
        Msg::TasksPtyAgentControlled => "Agent 正在接管此終端，需等待 Agent 交接輸入".into(),
        Msg::TasksAttachInputLabel => "輸入".into(),
        Msg::Sleeping => "休眠中".into(),
        Msg::TasksPtyWaitingBadge => "等待輸入".into(),
        Msg::TasksPtyWaitingHint { count } => {
            format!("{count} 個終端機等待輸入 · Ctrl+G").into()
        }
        Msg::TasksPtyTabHint => {
            "Tab/Shift+Tab 切換終端機 · Enter 傳送 · Shift+Enter 換行 · Ctrl+Enter/F2 交還 Agent · Ctrl+C 傳送中斷 · Ctrl+H 顯隱 · Esc 返回".into()
        }
        Msg::TasksPtyLockedHint => "Tab/Shift+Tab 切換終端機 · Esc/Ctrl+G 返回".into(),
        Msg::TasksPtyOwnerChanged => "輸入控制權已交回 AI，未傳送；按 Esc 返回。".into(),
        Msg::TasksPtyExited => "終端機程序已結束。".into(),
        Msg::TasksPtyMaskOn => "遮罩".into(),
        Msg::TasksPtyMaskOff => "明文".into(),
        Msg::TasksKillHint { id } => format!("再按一次 k 終止 {id}").into(),
        Msg::TasksKilled { id } => format!("已終止 {id}").into(),
        Msg::TasksKilling { id } => format!("已向 {id} 傳送終止訊號").into(),
        Msg::TasksKillFailed { id } => format!("終止 {id} 失敗").into(),
        Msg::ProcessModalTitle => "過程檢視器".into(),
        Msg::ProcessModalEmpty => "暫無過程詳情".into(),
        Msg::ProcessModalHint => "↑/↓ 選擇 · Enter/空白鍵 摺疊展開 · PgUp/PgDn 捲動內容 · Esc 關閉".into(),
        Msg::ProcessKindThinking => "思考".into(),
        Msg::ProcessKindTool => "工具".into(),
        Msg::ProcessKindEvent => "任務事件".into(),
        Msg::TaskKindPromoted => "前景".into(),
        Msg::TaskKindDetached => "背景".into(),
        Msg::TaskKindHandoff => "使用者接管".into(),
        Msg::SystemEventOwnerUser => "使用者".into(),
        Msg::SystemEventOwnerAgent => "Agent".into(),
        Msg::SystemEventReason { detail } => format!("原因：{detail}").into(),
        Msg::CacheEstimateMarker => "預估".into(),
        Msg::CmdDescTokens => "上下文用量".into(),
        Msg::TokensModalTitle => "Token 與上下文用量".into(),
        Msg::TokensModalHint => "↑/↓ 捲動 · PgUp/PgDn 翻頁 · Esc 關閉".into(),
        Msg::WelcomeTipTokens => "檢視上下文佔用".into(),
        Msg::WelcomeTipCtrlT => "切換思考強度".into(),
        Msg::WelcomeTipPageKeys => "Todo 列表翻頁".into(),
        Msg::WelcomeTipTaskPageKeys => "任務列表翻頁".into(),
        Msg::ProviderPanelFieldReasoningEffort => "思考強度".into(),
        Msg::InitCodeGraphTitle => "構建程式碼圖譜".into(),
        Msg::InitCodeGraphBody => "請確認目前目錄不是一個很大的根目錄（例如 /root、C 槽根目錄或超級大型混合多個不屬於同一專案的根目錄），否則會引起極大的噪音和效能消耗。".into(),
        Msg::InitCodeGraphConfirm => "已確認".into(),
        Msg::InitCodeGraphCancel => "取消".into(),
        Msg::InitCodeGraphBusy => "程式碼圖譜正在初始化，請稍候…".into(),
        Msg::InitCodeGraphSuccessTitle => "圖譜初始化成功".into(),
        Msg::InitCodeGraphSuccessBody => "已在目前專案產生 .jeikcode/codegraph 索引。".into(),
        Msg::InitCodeGraphFailed => "程式碼圖譜初始化失敗".into(),
        Msg::InitCodeGraphNoticeHint => "Enter / Esc 關閉".into(),
        Msg::CmdDescWebui => "開啟webui".into(),
        Msg::CmdDescModelAdd => "管理模型".into(),
        Msg::CmdDescNew => "開始新對話（清除對話）".into(),
        Msg::CmdDescSessions => "檢視並切換歷史會話".into(),
        Msg::CmdDescInit => "初始化程式碼圖譜".into(),
        Msg::CmdDescSetup => "重新初始化JeikCode".into(),
        Msg::SetupConfirmTitle => "/setup 重新初始化".into(),
        Msg::SetupConfirmBody =>
            "將把預設設定資產、提示詞與設定項重新同步為預設值，並重新載入技能與命令；\n聊天記錄、會話記錄、專案會話記錄、模型設定都會保留，不會刪除。\n確認後將清除畫面並回到歡迎頁。是否繼續？".into(),
        Msg::SetupConfirmAccept => "確認重設".into(),
        Msg::SetupConfirmCancel => "取消".into(),
        Msg::HintMultiLineInput =>
            "  ⓘ 換行輸入：Ctrl+J、Shift/Ctrl+Enter、Alt+Enter全螢幕\n    貼上圖片：Alt+V\n\n"
                .into(),
        Msg::CtxLabelSkillsPrompt => "技能提示詞".into(),
        Msg::CtxLabelMcpPrompt => "MCP 提示詞".into(),
        Msg::CliHelpResume => "依 ID 恢復指定會話（或使用 \"latest\"）".into(),
        Msg::CliHelpInitialPrompt => "啟動互動式終端介面並立即提交初始提示詞".into(),
        _ => super::zh_cn::zh_cn(msg),

    }
}
