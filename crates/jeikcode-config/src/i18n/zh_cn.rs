use super::messages::{CompactFoldReason, Msg};
use std::borrow::Cow;

pub(super) fn zh_cn(msg: Msg<'_>) -> Cow<'static, str> {
    match msg {
        Msg::SessionShared => "已共享当前会话（与浏览器实时互通）".into(),
        Msg::SessionModelRequired => "未配置模型：请先使用 /model 或 /provider 添加提供商和模型后再开始对话。".into(),
        Msg::ConfigSyncIntroduction => "\n🔍 检测到默认配置（已自动保护用户模型、默认选择模型与档位等自定义项）发生更改：\n   MCP / skills 相关项默认不勾选（多为用户自定义接线），可用空格勾选后覆盖。\n   覆盖文件或目录项如下（使用 ↑/↓ 导航，[空格] 选择/取消，[d] 查看差异，[a] 全选，[Enter] 确认更新，[ESC] 跳过）：\n".into(),
        Msg::ConfigSyncStatus { change, description } => {
            let status = match change {
                super::ConfigSyncChange::New => " (新增文件)",
                super::ConfigSyncChange::Modified => " (有更新/修改)",
                super::ConfigSyncChange::Obsolete => " (已废弃/建议清理)",
            };
            format!("{description}{status}").into()
        },
        Msg::ConfigSyncSourceTarget { change, source, target } => match change {
            super::ConfigSyncChange::New => format!("源：{source} → 目标（新建）：{target}").into(),
            super::ConfigSyncChange::Modified => format!("源：{source} → 目标（覆盖）：{target}").into(),
            super::ConfigSyncChange::Obsolete => format!("目标（清理/迁移）：{target}").into(),
        },
        Msg::ConfigSyncUnchanged { skipped } => if skipped {
            "⏩ 已按 [ESC] 跳过默认配置文件更新，保持当前本地配置不变。".into()
        } else {
            "ℹ️ 未选择任何更新项，配置保持不变。".into()
        },
        Msg::ServerNoServices => "没有已安装的 JeikCode 服务。".into(),
        Msg::ServerServiceTableHeader => "ID   服务名                         端口   状态       平台       路径".into(),
        Msg::WelcomeBannerLine1 =>
            "欢迎使用 JeikCode，请选择一项开始：".into(),
        Msg::WelcomeBannerLine2 =>
            "（↑↓ 切换，Enter 确认，Esc 跳过）".into(),
        Msg::WelcomeOptionConfigureManually => "手动配置".into(),
        Msg::WelcomeOptionConfigureManuallyHint => "使用 API key".into(),
        Msg::WelcomeOptionSkip => "暂时跳过".into(),
        Msg::WelcomeOptionSkipHint => "稍后再说".into(),

        Msg::ErrUnsupportedLocale { input } =>
            format!("不支持的语言：{input}").into(),

        // ── 状态栏 ──
        Msg::StatusNoProvider =>
            "未配置 Provider · 使用 /provider 配置".into(),
        Msg::StatusRuntimeUnavailable =>
            "Runtime 不可用 · 请重启或查看上方错误".into(),
        Msg::StatusOfficialBuildRequired =>
            "当前构建不支持 JeikCode 网关签名 — 请用 /provider 配置".into(),
        Msg::StatusUpgradeHint { version } =>
            format!("↑ {version} 可用 · 使用 /upgrade 升级").into(),
        Msg::StatusUpgradeHintPm { version } =>
            format!("↑ {version} 可用 · 运行 brew upgrade jeikcode 升级").into(),
        Msg::StatusModelNotConfigured =>
            "（未配置）".into(),
        Msg::StatusClipboardImageHint =>
            "剪贴板有图片 · alt+v / ctrl+alt+v 粘贴".into(),
        Msg::StatusClipboardImageHintSlash =>
            "剪贴板有图片 · alt+v / ctrl+alt+v / /paste".into(),
        Msg::StatusWebuiHint =>
            "提示：使用 /webui 在浏览器中打开 JeikCode".into(),

        // ── /status 命令主体 ──
        Msg::StatusBody { model, dir, config } =>
            format!(
                "  模型：    {}\n  目录：    {}\n  配置文件：{}\n",
                model, dir, config,
            ).into(),
        Msg::StatusInstructionFilesHeader =>
            "  指令文件：\n".into(),
        Msg::StatusInstructionScopeGlobal => "用户全局".into(),
        Msg::StatusInstructionScopeProject => "项目共享".into(),
        Msg::StatusInstructionPresent { path, label, scope } =>
            format!("    ✓ {scope}（{label}）：{path}\n").into(),
        Msg::StatusInstructionMissing { path, label, scope } =>
            format!("    × {scope}（{label}）：{path} — 未找到\n").into(),
        Msg::StatusMemoryFilesHeader => "  记忆文件：\n".into(),
        Msg::StatusMemoryScopeGlobal => "用户全局".into(),
        Msg::StatusMemoryScopeProject => "项目记忆".into(),
        Msg::StatusMemoryPresent { path, scope } =>
            format!("    ✓ {scope}：{path}\n").into(),
        Msg::StatusMemoryMissing { path, scope } =>
            format!("    × {scope}：{path} — 未找到\n").into(),

        // ── 帮助 ──
        Msg::HelpAvailableCommands =>
            "  可用命令：\n".into(),
        Msg::KeybindingsHelp => r#"  键盘快捷键

  ── 输入 ──
    Enter                            发送消息
    \ 后接 Enter                     插入换行（所有终端通用）
    Shift / Alt / Ctrl+Enter         插入换行 *
    Ctrl+J                           插入换行 *
    /                                打开斜杠命令菜单
    Tab                              接受斜杠菜单、文件路径等补全
    Backspace / Ctrl+H               删除上一个字符
    Delete / Ctrl+?                  删除下一个字符
    Ctrl+W                           删除前一个单词
    Ctrl+U                           清空当前行
    Ctrl+K                           删除到行尾
    Ctrl+A / Home                    跳到行首
    Ctrl+E / End                     跳到行尾
    Left / Right                     光标左右移动

  ── 历史 ──
    Up / Down                        上一条 / 下一条输入
    Ctrl+R                           反向搜索；再次按下继续向前查找
    Right                            接受下一步建议（不会自动发送）

  ── 模式与模型 ──
    Tab / Shift+Tab                  无补全菜单时切换下一个 / 上一个执行模式
    F2 / Shift+F2                    下一个 / 上一个模型（Mac：Fn+F2 / Fn+Shift+F2）
    Ctrl+T                           切换 reasoning_effort

  ── 翻看输出 ──
    Shift+Up / Shift+Down            向上 / 向下滚动一行
    PageUp / PageDown                向上 / 向下滚动 10 行
    Alt+Up / Alt+Down                跳到上一条 / 下一条消息
    Ctrl+Up / Ctrl+Down              跳到上一条 / 下一条用户消息
    Home / End                       空输入时跳到对话顶部 / 底部
    鼠标滚轮                         滚动聊天区
    鼠标拖选                         选择文本
    Shift+鼠标拖选                   使用终端原生文本选择
    Ctrl+Shift+C                     复制 JeikCode 选区

  ── 流程控制 ──
    Esc                              清空输入 / 关闭弹层 / 取消当前操作
    Esc Esc                          空闲且输入为空时撤销上一轮
    Ctrl+C                           取消当前操作；空闲时再次按下退出
    Ctrl+O                           切换工具实时输出
    Ctrl+V / Ctrl+Alt+V              粘贴文本或图片 **

  ── 斜杠菜单 / 弹层导航 ──
    Up / Down                        移动选择
    Enter                            确认
    Esc                              取消 / 关闭弹层
    Tab                              在斜杠菜单中插入当前高亮命令
    1..9                             审批 / 交互提问中选择对应选项
    y / a / n                        审批时允许一次 / 始终允许 / 拒绝

  * 组合键需要终端能区分修饰键。目前已知支持的有：
     Kitty / WezTerm / iTerm2（启用 Report Modifiers）/
     Windows Terminal / Ghostty / Warp。其他终端（包括 macOS
     Apple Terminal、默认 xterm、GNOME Terminal、VS Code 集成
     终端）不区分 Shift+Enter 与 Enter，请用 \ + Enter。
  ** Ctrl+Alt+V 是终端拦截 Ctrl+V 时的备用键；Ctrl+Shift+V
     保留给终端原生纯文本粘贴。

  提示：输入 /help 查看完整斜杠命令列表。
"#.into(),

        // ── Provider 向导 ──
        Msg::ProviderWizardHeader =>
            "  管理 Provider：添加、编辑、删除或设置全局默认。按 Esc 取消。\n".into(),
        Msg::ProviderWizardCancelled =>
            "（已取消）".into(),
        Msg::ProviderMenuAdd => "添加".into(),
        Msg::ProviderMenuAddDesc => "新建 Provider 配置".into(),
        Msg::ProviderMenuEdit => "编辑".into(),
        Msg::ProviderMenuEditDesc => "修改已有 Provider 配置".into(),
        Msg::ProviderMenuDelete => "删除".into(),
        Msg::ProviderMenuDeleteDesc => "删除已有 Provider 配置".into(),
        Msg::ProviderMenuSetDefault => "设为全局默认".into(),
        Msg::ProviderMenuSetDefaultDesc => "设置默认 Provider，并切换当前会话".into(),
        Msg::ProviderImportPrompt =>
            "粘贴模板自动识别（curl / JSON / TOML），或直接回车手动填写：".into(),
        Msg::ProviderImportParsed { base_url, type_name, model } =>
            format!("已识别：{base_url} · {type_name} · {model}").into(),
        Msg::ProviderImportFailed =>
            "未能识别为模板，请重贴 curl / JSON / TOML，或留空回车手动填写。".into(),
        Msg::ProviderNoProviders =>
            "尚未配置任何 Provider。".into(),
        Msg::ProviderDeleteConfirm { name } =>
            format!("删除 \"{name}\"？[y/N]").into(),
        Msg::ProviderDeleted { name } =>
            format!("已删除 \"{name}\"。").into(),
        Msg::ProviderDeleteKept => "（已保留）".into(),
        Msg::ProviderDefaultSet { name } =>
            format!("默认已设为 {name}。").into(),
        Msg::ProviderAdded { name } =>
            format!("已添加 Provider “{name}”。已进入其模型列表，按 Ctrl+A 添加模型。").into(),
        Msg::ProviderUpdated { name } =>
            format!("已更新 \"{name}\"。").into(),
        Msg::ProviderStepName => "Provider 名称？".into(),
        Msg::ProviderStepType => {
            "类型？（chat-completions / responses / anthropic / gemini）".into()
        }
        Msg::ProviderStepTypeWithHint { current } => format!(
            "类型？[{current}]（chat-completions / responses / anthropic / gemini，留空保持不变）"
        )
        .into(),
        Msg::ProviderStepBaseUrl =>
            "Base URL？（例：https://api.deepseek.com/v1）".into(),
        Msg::ProviderStepBaseUrlWithHint { current } =>
            format!("Base URL？[{current}]（留空保持不变）").into(),
        Msg::ProviderDefaultHint => "Provider 默认值".into(),
        Msg::ProviderStepApiKey =>
            "API 密钥？（留空不设置）".into(),
        Msg::ProviderStepApiKeyWithHint { hint } =>
            format!("API 密钥？[{hint}]").into(),
        Msg::ProviderStepApiKeySet => "已设置 — 留空保持不变".into(),
        Msg::ProviderStepApiKeyUnset => "未设置".into(),
        Msg::ProviderStepModel => "模型？".into(),
        Msg::ProviderStepModelWithHint { current } =>
            format!("模型？[{current}]（留空保持不变）").into(),
        Msg::ProviderStepContextWindow { default } =>
            format!("上下文窗口？[{default}] tokens（留空使用默认值；如 128000 / 256000 / 512000 / 1000000，或 128k / 1m）").into(),
        Msg::ProviderStepContextWindowWithHint { current } =>
            format!("上下文窗口？[{current}] tokens（留空保持不变；如 128000 / 256000 / 512000 / 1000000，或 128k / 1m）").into(),
        Msg::ProviderContextWindowInvalid =>
            "上下文窗口必须是正整数 tokens，例如 128000 或 128k。".into(),
        Msg::ProviderStepPricing =>
            "每百万 token 价格（美元）？输入,输出,缓存输入（留空=未知/保持；输入 clear 可清除；如 2.5,10,0.25；免费填 0,0,0）".into(),
        Msg::ProviderStepPricingWithHint { current } =>
            format!("每百万 token 价格（美元）？[{current}]（留空保持；输入 clear 可清除）").into(),
        Msg::ProviderPricingInvalid =>
            "价格必须是三个有限且非负的数字：输入,输出,缓存输入。".into(),
        Msg::ProviderNameEmpty => "名称不能为空。".into(),
        Msg::ProviderBaseUrlEmpty => "Base URL 不能为空。".into(),
        Msg::ProviderUnknownType => {
            "未知类型。请选择 chat-completions / responses / anthropic / gemini。".into()
        }
        Msg::ProviderUnknownTypeEdit => {
            "未知类型。请选择 chat-completions / responses / anthropic / gemini 或留空。".into()
        }
        Msg::ProviderModelEmpty => "模型不能为空。".into(),
        Msg::ProviderEditKeep => "（保持不变）".into(),
        Msg::ProviderTypeInferred { type_name } =>
            format!("已识别类型：{type_name}").into(),
        Msg::ProviderStepNameDefault { default } =>
            format!("Provider 名称？[{default}]（留空使用此名）").into(),
        Msg::ProviderStepProgress { current, total } =>
            format!("（{current}/{total}）").into(),

        // ── Provider 面板 ──
        Msg::ProviderPanelTabAccounts => "提供商".into(),
        Msg::ProviderPanelTabModels => "模型".into(),
        Msg::ProviderPanelEmptyAccounts =>
            "（尚无 Provider — 按 Ctrl+A 添加）".into(),
        Msg::ProviderPanelTabEndpoints => "端点".into(),
        Msg::ProviderPanelAddEndpointRow => "+ 添加端点".into(),
        Msg::ProviderPanelEndpointsHint => "Enter 默认 · Ctrl+A 添加 · Ctrl+E 编辑 · Ctrl+Dx2 删除 · Tab · Esc".into(),
        Msg::ProviderPanelFilteredEndpointsHint { account } =>
            format!("〔{account}〕· Enter 默认 · Ctrl+A 添加 · Ctrl+E 编辑 · Ctrl+Dx2 删除 · Tab 全部 · Esc").into(),
        Msg::ProviderPanelAddEndpointTitle => "【添加端点】".into(),
        Msg::ProviderPanelEditEndpointTitle { id } =>
            format!("【编辑端点 {id}】").into(),
        Msg::ProviderPanelEndpointFormHint => "Space 勾选 · Ctrl+S 保存 · Esc 返回".into(),
        Msg::ProviderPanelEndpointSaved => "端点已保存。".into(),
        Msg::ProviderPanelNoMatchingAccounts => "（无匹配的 Provider）".into(),
        Msg::ProviderPanelEmptyModels =>
            "（尚无模型 — 按 Ctrl+A 添加，将拉取上游 /models）".into(),
        Msg::ProviderPanelNoMatchingModels => "（无匹配的模型）".into(),
        Msg::ProviderPanelLegacyBadge => "旧".into(),
        Msg::ProviderPanelDefaultBadge => "默认".into(),
        Msg::ProviderPanelModelCount { count } => format!("{count} 个模型").into(),
        Msg::ProviderPanelAddModelRow => "＋ 添加模型".into(),
        Msg::ProviderPanelAddProviderRow => "＋ 添加自定义 provider".into(),
        Msg::ProviderPanelCustomProvider => "自定义提供商".into(),
        Msg::ProviderPanelAccountsHint =>
            "Ctrl+A 添加 · Enter/Ctrl+E 编辑 · Ctrl+Dx2 删除 · Tab · Esc".into(),
        Msg::ProviderPanelModelsHint =>
            "Enter 默认 · Ctrl+A 添加 · Ctrl+E 编辑 · Ctrl+Dx2 删除 · Tab · Esc".into(),
        Msg::ProviderPanelFilteredModelsHint { account } =>
            format!("〔{account}〕· Enter 默认 · Ctrl+A 添加 · Ctrl+E 编辑 · Ctrl+Dx2 删除 · Tab 全部 · Esc").into(),
        Msg::ProviderPanelModelSaved { model } => format!("已保存模型“{model}”。").into(),
        Msg::ProviderPanelImageDirectWhileVlSet => {
            "贴图将直发本模型；要用 VL 请关闭「支持图片输入」。".into()
        }
        Msg::ProviderPanelAddTitle => "【添加 Provider】".into(),
        Msg::ProviderPanelEditAccountTitle { account } =>
            format!("【编辑提供商 {account}】").into(),
        Msg::ProviderPanelAddModelTitle => "【添加模型】".into(),
        Msg::ProviderPanelEditModelTitle => "【编辑模型】".into(),
        Msg::ProviderPanelFieldVendor => "厂商".into(),
        Msg::ProviderPanelFieldProvider => "提供商".into(),
        Msg::ProviderPanelFieldAccount => "提供商".into(),
        Msg::ProviderPanelFieldEndpoint => "端点".into(),
        Msg::ProviderPanelFieldEndpoints { count } => format!("端点 ({count})").into(),
        Msg::ProviderPanelEndpointCount { count } => format!("{count} 个端点").into(),
        Msg::ProviderPanelEndpointFullUrl => "自定义".into(),
        Msg::ProviderPanelSaveButton => "保存".into(),
        Msg::ProviderPanelFieldName => "名称".into(),
        Msg::ProviderPanelFieldProtocol => "协议".into(),
        Msg::ProviderPanelRequired => "(必填)".into(),
        Msg::ProviderPanelLocked => "(锁定)".into(),
        Msg::ProviderPanelFieldBaseUrl => "Base URL".into(),
        Msg::ProviderPanelFieldApiKey => "API 密钥".into(),
        Msg::ProviderPanelFieldModel => "模型".into(),
        Msg::ProviderPanelFieldWindow => "上下文窗口".into(),
        Msg::ProviderPanelFieldMaxTokens => "最大输出".into(),
        Msg::ProviderPanelRecommended => "推荐".into(),
        Msg::ProviderPanelCapabilitySourceVendorList => "厂商声明".into(),
        Msg::ProviderPanelCapabilitySourceModelsDev => "目录共识".into(),
        Msg::ProviderPanelCapabilitySourceNameInference => "名称推断".into(),
        Msg::ProviderPanelCapabilitySourceUnknown => "未检测到".into(),
        Msg::ProviderPanelFieldSupportsVision => "图片输入".into(),
        Msg::ProviderPanelVisionYes => "是 [✓]".into(),
        Msg::ProviderPanelVisionNo => "否 [ ]".into(),
        Msg::ProviderPanelFieldSupportsVideo => "支持视频输入？".into(),
        Msg::ProviderPanelFieldSupportsAudio => "支持音频输入？".into(),
        Msg::ProviderPanelFieldSupportsRichMedia => "支持文档与多媒体输入？".into(),
        Msg::ProviderPanelFieldReasoningModel => "思考模型".into(),
        Msg::ProviderPanelFieldReasoningHistory => "思考历史".into(),
        Msg::ProviderPanelReasoningYes => "是 [✓]".into(),
        Msg::ProviderPanelReasoningNo => "否 [ ]".into(),
        Msg::ProviderPanelFieldMakeDefault => "设为默认".into(),
        Msg::ProviderPanelSwitchHint => "".into(),
        Msg::ProviderPanelSearchHint => "Enter".into(),
        Msg::ProviderPanelPickProviderTitle => "选择提供商".into(),
        Msg::ProviderPanelPickAccountTitle => "选择提供商".into(),
        Msg::ProviderPanelPickEndpointTitle => "选择端点".into(),
        Msg::ProviderPanelSelectHint => "Enter 确认 · Esc 返回".into(),
        Msg::ProviderPanelEnterSearch => "Enter 搜索".into(),
        Msg::ProviderPanelNoMatches => "无匹配项".into(),
        Msg::ProviderPanelEnvHint { env } => format!("留空使用 ${env}").into(),
        Msg::ProviderPanelDefaultValue => "自动推荐".into(),
        Msg::ProviderPanelKeepOriginal => "留空保留原值".into(),
        Msg::ProviderPanelProviderFormHint => "Space 勾选 · Esc 返回".into(),
        Msg::ProviderPanelAccountFormHint => "Esc 返回".into(),
        Msg::ProviderPanelAddAccountHint => "Space 切换 · Ctrl+N 加端点 · Ctrl+D 删端点 · Ctrl+S 保存 · Esc 返回".into(),
        Msg::ProviderPanelEditAccountLockedHint => "Space 勾选 · Ctrl+S 保存 · Esc 返回".into(),
        Msg::ProviderPanelEditAccountHint => "Space 切换 · Ctrl+N 加端点 · Ctrl+D 删端点 · Ctrl+S 保存 · Esc 返回".into(),
        Msg::ProviderPanelAccountNeedsKeyHint => "(该 provider 尚未配置)".into(),
        Msg::ProviderPanelModelFormHint => "Space 勾选 · Ctrl+S 保存 · Esc 返回".into(),
        Msg::ProviderPanelModelPlaceholder => "—".into(),
        Msg::ProviderPanelUpstreamListLabel => "上游模型列表".into(),
        Msg::ProviderPanelUpstreamPickHint => "Tab/Enter".into(),
        Msg::ProviderPanelUpstreamLoading => "加载中…".into(),
        Msg::ProviderPanelUpstreamLoaded { n } =>
            format!("{n} 个模型").into(),
        Msg::ProviderPanelUpstreamEmpty => "上游无模型列表，可直接输入模型 id".into(),
        Msg::ProviderPanelUpstreamFailed { error } =>
            format!("上游列表请求失败（{error}），可直接输入模型 id").into(),
        Msg::ProviderPanelUpstreamNoUrl => "无可用上游地址，可直接输入模型 id".into(),
        // ── Model picker ──
        Msg::ModelPickerTitle => "选择模型".into(),
        Msg::ModelPickerSearchPlaceholder => "搜索模型、提供商或类型…".into(),
        Msg::ModelsManagerTitle => "管理模型".into(),
        Msg::ModelsManagerHint => "Enter 编辑 · Ctrl+A 添加 · Ctrl+D 删除 · Esc 返回".into(),
        Msg::ModelsAddNewRow => "+ 添加新模型".into(),
        Msg::ModelsDeleteConfirmTitle => "删除模型".into(),
        Msg::ModelsDeleteConfirmBody { provider, model } =>
            format!("确定删除 {provider} · {model}？").into(),
        Msg::ModelsDeleteConfirmYes => "删除".into(),
        Msg::ModelsDeleteConfirmNo => "取消".into(),
        Msg::ModelPickerNoModelsConfigured =>
            "(未配置模型 — 请使用 /provider 添加)".into(),
        Msg::ModelPickerNoModelsMatch => "(无匹配模型)".into(),
        Msg::ModelPickerNoModelsMatchQuery { query } =>
            format!("(无匹配 “{query}” 的模型 — 按 Backspace 清除)").into(),
        // ── Model 选择器 ──
        Msg::ModelSwitched { provider, model } =>
            format!("  当前会话已切换到 {provider} · {model}\n").into(),
        Msg::ModelSwitchedAndDefault { provider, model } =>
            format!("  已切换到 {provider} · {model}；已设为新会话默认\n").into(),

        // ── 会话选择器 ──
        Msg::SessionLoadFailed { error } =>
            format!("加载会话失败：{error}").into(),
        Msg::SessionResumedLabel { name } =>
            format!("已恢复：{name}").into(),
        Msg::SessionBusyForked { source_id, fork_id } =>
            format!(
                "最近会话（{source_id}）正在另一个窗口运行，已从其最后提交状态创建独立分支（{fork_id}）。"
            ).into(),

        // ── 待办面板 ──
        Msg::TodoPanelTitle => "待办".into(),
        Msg::TodoPanelCompleted { n } => format!("{n} 已完成").into(),
        Msg::TodoPanelMore { n } => format!("+{n} 更多…").into(),

        // ── 审批面板 ──
        Msg::ApprovalAllowOnce => "允许一次".into(),
        Msg::ApprovalAlwaysAllow { tool } => format!("本会话总是允许 {tool}").into(),
        Msg::ApprovalAlwaysAllowFolder => "本会话总是允许写入此目录".into(),
        Msg::ApprovalAlwaysAllowCommand => "本会话总是允许此命令".into(),
        Msg::ApprovalDeny => "拒绝".into(),
        Msg::ApprovalHint => "↑↓ 选择 · Enter 确认 · Esc 取消".into(),
        Msg::ApprovalHeader { tool, detail } => {
            if detail.is_empty() {
                format!("允许 {tool}？").into()
            } else {
                format!("允许 {tool}（{detail}）？").into()
            }
        }
        Msg::ToolDenied => "已拒绝".into(),

        Msg::CmdSwitchedAutoMode => "  已切换到自动模式(所有工具自动批准)。\n".into(),
        Msg::CmdSwitchedAcceptEditsMode => "  已切换到自动接受编辑模式(文件编辑免审批;bash 仍会询问)。\n".into(),

        Msg::SessionTimeJustNow => "刚刚".into(),
        Msg::SessionTimeMinAgo { n } => format!("{n}分钟前").into(),
        Msg::SessionTimeHourAgo { n } => format!("{n}小时前").into(),
        Msg::SessionTimeDayAgo { n } => format!("{n}天前").into(),
        Msg::SessionMsgCount { count } =>
            format!("{count} 条消息").into(),
        Msg::SessionNameEmpty =>
            "会话名不能为空".into(),
        Msg::SessionNameTooLong { max } =>
            format!("会话名过长（最多 {max} 个字符）").into(),
        Msg::SessionNameControlChars =>
            "会话名不能包含控制字符".into(),
        Msg::SessionListFailed { error } =>
            format!("列出会话失败：{error}").into(),
        Msg::SessionRenamed { old, new } =>
            format!("  已重命名：'{old}' -> '{new}'").into(),
        Msg::SessionSaveFailed { error } =>
            format!("保存会话失败：{error}。未持久化新名称。").into(),
        Msg::SessionNoneSelected =>
            "未选中会话".into(),
        Msg::SessionPickerHint =>
            "↑↓ 移动 · Enter 打开 · Ctrl+D×2 删除 · 输入内容搜索 · Esc 取消".into(),
        Msg::SessionPickerTitle { n, total, project } =>
            format!("恢复会话（{n}/{total} · {project}）").into(),
        Msg::SessionPickerTitleBare =>
            "恢复会话".into(),
        Msg::SessionPickerEmptyProject =>
            "（此项目暂无会话）".into(),
        Msg::SessionPickerEmptyFilter =>
            "（无匹配会话）".into(),
        Msg::SessionPickerEmptyFilterQuery { query } =>
            format!("（无匹配 \"{query}\" — Backspace 清除）").into(),
        Msg::SessionDeleted { name } =>
            format!("「{name}」已删除").into(),
        Msg::SessionDeleteConfirm { name } =>
            format!("再按 Ctrl+D 确认删除「{name}」").into(),
        Msg::SessionDeleteFailed { error } =>
            format!("删除会话失败：{error}").into(),
        Msg::SessionRenameEditing { buffer } =>
            format!("> {buffer}_  [Enter: 确认, Esc: 取消]").into(),
        Msg::SessionBranch => "分支".into(),

        // ── 目录选择器 ──
        Msg::DirPickerTitle { n, total } =>
            format!("切换工作目录（{n}/{total}）").into(),
        Msg::DirPickerHint =>
            "↑↓ 移动 · Tab 补全 · Enter 进入 · 输入内容搜索/路径 · Esc 取消".into(),
        Msg::DirPickerEmptyPath { query } =>
            format!("没有匹配的历史目录「{query}」· Enter 按路径进入").into(),
        Msg::DirCurrent => "当前".into(),
        Msg::DirNotExists { path } =>
            format!("目录已不存在：{path}").into(),
        Msg::DirChanged { path } =>
            format!("  已切换到：{path}\n").into(),
        Msg::DirNotADirectory { path } =>
            format!("不是目录：{path}").into(),

        // ── 语言 ──
        Msg::LanguageSwitched { label, locale } =>
            format!("  ✓ 已切换语言为 {label}（{locale}）。\n").into(),

        // ── 空闲/引导提示 ──
        Msg::IdleHintPrefix =>
            "输入内容，或按 ".into(),
        Msg::IdleHintSlash => "/".into(),
        Msg::IdleHintSuffix =>
            " 浏览命令".into(),
        Msg::IdleHintFull =>
            "输入内容，或按 / 浏览命令".into(),
        Msg::IdleHintProvider => "/provider".into(),
        Msg::IdleHintProviderSuffix =>
            "添加自定义模型".into(),
        Msg::IdleHintProviderFull =>
            "使用 /provider 添加自定义模型".into(),
        Msg::IdleHintWebui => "/webui".into(),
        Msg::IdleHintWebuiSuffix =>
            "在浏览器中同步会话".into(),
        Msg::IdleHintWebuiFull =>
            "使用 /webui 在浏览器中同步会话".into(),

        // ── 欢迎屏幕提示 ──
        Msg::WelcomeTipsHeading => "上手提示".into(),
        Msg::WelcomeTipProvider => "管理提供商".into(),
        Msg::WelcomeTipModels => "管理模型".into(),
        Msg::WelcomeTipModel => "设置默认模型".into(),
        Msg::WelcomeTipResume => "查看历史会话".into(),
        Msg::WelcomeTipSetup => "重新初始化环境与配置".into(),
        Msg::WelcomeTipSkills => "浏览可用技能".into(),
        Msg::WelcomeTipPlugin => "安装技能/命令插件".into(),
        Msg::WelcomeTipWebui => "打开网页端".into(),
        Msg::WelcomeTipMcp => "接入 MCP 工具".into(),
        Msg::WelcomeTipPlan => "只读规划模式".into(),
        Msg::WelcomeTipSession => "开始新会话".into(),
        Msg::WelcomeTipGoal => "为本次会话设定目标".into(),
        Msg::WelcomeTipInit => "扫描代码库生成 AGENTS.md".into(),
        Msg::WelcomeTipLanguage => "切换语言".into(),
        Msg::WelcomeTipTokens => "查看上下文占用".into(),
        Msg::WelcomeTipCtrlT => "切换思考强度".into(),
        Msg::WelcomeTipPageKeys => "Todo 列表翻页".into(),
        Msg::WelcomeTipTaskPageKeys => "任务列表翻页".into(),
        Msg::ProviderPanelFieldReasoningEffort => "思考强度".into(),
        Msg::InitCodeGraphTitle => "构建代码图谱".into(),
        Msg::InitCodeGraphBody => "请确认当前目录不是一个很大的根目录（比如 /root、C 盘根目录或超级大型混合多个不属于同一项目的根目录），否则会引起极大的噪音和性能消耗。".into(),
        Msg::InitCodeGraphConfirm => "已确认".into(),
        Msg::InitCodeGraphCancel => "取消".into(),
        Msg::InitCodeGraphBusy => "代码图谱正在初始化，请稍候…".into(),
        Msg::InitCodeGraphSuccessTitle => "图谱初始化成功".into(),
        Msg::InitCodeGraphSuccessBody => "已在当前项目生成 .jeikcode/codegraph 索引。".into(),
        Msg::InitCodeGraphFailed => "代码图谱初始化失败".into(),
        Msg::InitCodeGraphNoticeHint => "Enter / Esc 关闭".into(),
        Msg::CmdSwitchedPlanMode =>
            "  已切换到 Plan 模式（只读探索）。\n".into(),
        Msg::CmdSwitchedBuildMode =>
            "  已切换到 Build 模式（完整执行）。\n".into(),
        Msg::CmdNewSession =>
            "  新会话已开始。\n".into(),
        Msg::CmdSessionTransitionPending =>
            "  Runtime 正在重配置；就绪前会保留当前输入。\n".into(),
        Msg::CmdSessionTransitionFailed { error } =>
            format!("会话切换失败，原会话仍可用：{error}").into(),
        Msg::CmdCapabilityReloadFailed { error } =>
            format!("Runtime 能力重载失败，原 Runtime 仍可用：{error}").into(),
        Msg::CmdNoProviders =>
            "  未配置任何 Provider。\n".into(),
        Msg::CmdSessionListLoading =>
            "  正在加载会话列表…\n".into(),
        Msg::CmdSessionViewLoading =>
            "  正在打开会话…\n".into(),
        Msg::CmdNoSessions =>
            "  未找到历史会话。请先开始一段对话。\n".into(),
        Msg::CmdUnknownCommand { name } =>
            format!("未知命令：/{name}").into(),
        Msg::CmdCustomArgRequired { name } =>
            format!("/{name} 需要提供参数。用法：/{name} <你的输入>").into(),
        Msg::CmdReloadDone { provider, model } =>
            format!("  配置已重载。当前：{provider} · {model}\n").into(),
        Msg::CmdReloadFailed { error } =>
            format!("重载失败：{error}（保留先前配置）").into(),
        Msg::CmdUndoNotSupported =>
            "  撤销功能暂不支持。\n".into(),
        Msg::CmdUndoDone { target, last } =>
            format!("  ↩ 已退回到第 {target} 轮之前（删除第 {target}~{last} 轮）。你的提示词已填回输入框。\n").into(),
        Msg::CmdUndoDiskWarning =>
            "  ⚠ 仅回滚了对话记忆，磁盘文件未恢复。如需还原代码，请手动处理或用 /diff 查看。\n".into(),
        Msg::CmdUndoNoTurns =>
            "  没有可撤销的轮次。\n".into(),
        Msg::CmdUndoOutOfRange { requested, available } =>
            format!("  无效的轮次 {requested}（当前共 {available} 轮）。\n").into(),
        Msg::CmdUndoBusy =>
            "  当前回合进行中，无法撤销——请先按 Esc 取消。\n".into(),
        Msg::CmdRewindBusy =>
            "  当前回合进行中，无法回退——请先按 Esc 取消。\n".into(),
        Msg::CmdRewindUnavailable => "暂时无法打开回退".into(),
        Msg::CmdUndoBadArg =>
            "  用法：/undo 或 /undo N（N 为轮次号）。\n".into(),
        Msg::CmdNoChanges =>
            "  （无变更）\n".into(),
        Msg::CmdDiffTruncated =>
            "  … diff 输出已截断\n".into(),
        Msg::CmdCheckingUpdate =>
            "  正在检查更新...\n".into(),
        Msg::CmdNoActiveProvider =>
            "未配置活跃的 Provider。使用 /provider 添加一个。".into(),
        Msg::CmdProviderUnavailable =>
            "Provider 当前不可用。请使用 /login 登录，或用 /provider 配置。".into(),
        Msg::CmdProviderUnsupportedBuild =>
            "当前构建不支持 JeikCode 官方网关。请安装官方版本，或使用 /provider 切换其他 Provider。".into(),
        Msg::CmdProviderReloading =>
            "正在切换 Provider/模型，请等待切换完成后再发送。".into(),
        Msg::SubmitHeldUntilProviderReady =>
            "  ↳ provider 尚未就绪，消息已排队，就绪后将自动发送\n".into(),
        Msg::ApprovalPromptAlt { tool, detail } =>
            format!("允许 {}（{}）？[Y]是=回车 / [N]否 / [A]总是", tool, detail).into(),
        Msg::ApprovalWaitingLabel =>
            "▶ 等待审批：".into(),
        Msg::ApprovalAllow => " 允许  ".into(),
        Msg::ApprovalAlways => " 总是  ".into(),

        // ── 取消 / 错误前缀 ──
        Msg::Cancelled => "（已取消）".into(),
        Msg::ErrorPrefix { msg } =>
            format!("[错误：{msg}]").into(),

        // ── 升级 ──
        Msg::UpgradeSuccess { from, to } =>
            format!("  ✓ 已升级 {} → {}\n", from, to).into(),
        Msg::UpgradeManifestFetched { version } =>
            format!("  最新版本: {}\n", version).into(),
        Msg::UpgradeDownloading { pct, bytes, total } =>
            format!("  下载中 {}% ({} / {} bytes)\n", pct, bytes, total).into(),
        Msg::UpgradeVerifying =>
            "  正在校验 SHA256\n".into(),
        Msg::UpgradeReplacing =>
            "  正在替换二进制文件\n".into(),
        Msg::UpgradeDone { version, backup } =>
            format!("\n✓ 已升级到 {}（旧版本保留为 {}）\n  正在重启新版本...\n", version, backup).into(),
        Msg::UpgradeAlreadyLatest { current, latest } =>
            format!(
                "  ✓ 已是最新版本，无需更新（当前 {}，远端最新 {}）。如需重装请加 --force。\n",
                current, latest
            ).into(),
        Msg::UpgradeFailed { error } =>
            format!("升级失败: {}", error).into(),
        Msg::UpgradeRolledBack { exe, backup } =>
            format!("\n✓ 已回滚。当前二进制: {}；另一版本保存在 {}\n  正在重启回滚版本...\n", exe, backup).into(),


        // ── /config ──
        Msg::ConfigProviderLabel { provider, path } =>
            format!("  Provider：{}\n  配置文件：{}\n\n", provider, path).into(),

        // ── /cost ──
        Msg::CostReport { prompt, completion, cached, cache_rate, total, cost } =>
            format!(
                "  提示 Token：       {}\n  补全 Token：       {}\n  缓存 Token：       {}（{}% 命中率）\n  Token 总计：       {}\n  预估费用：         {}\n",
                prompt, completion, cached, cache_rate, total, cost
            ).into(),
        Msg::CostTokenReport { prompt, completion, cached, cache_rate, total } =>
            format!(
                "  提示 Token：       {}\n  补全 Token：       {}\n  缓存 Token：       {}（{}% 命中率）\n  Token 总计：       {}\n",
                prompt, completion, cached, cache_rate, total
            ).into(),
        Msg::CostFree => "免费".into(),
        Msg::CostUnattributed { tokens } =>
            format!("历史未归属用量\n  Token 总计：       {}", tokens).into(),

        // ── /think ──
        Msg::ThinkStatus { status, budget, provider } =>
            format!(
                "  深度思考：{}\n  预算：{} Token\n  Provider：{}\n\n  用法：/think on | off | budget <N>\n",
                status, budget, provider
            ).into(),
        Msg::ThinkEnabled { budget } =>
            format!("  深度思考已启用（预算：{} Token）。\n", budget).into(),
        Msg::ThinkDisabled =>
            "  深度思考已禁用。\n".into(),
        Msg::ThinkBudgetSet { n } =>
            format!("  思考预算已设为 {} Token。\n", n).into(),
        Msg::ThinkBudgetTooSmall { n } =>
            format!("预算必须 >= 1024（当前 {}）", n).into(),
        Msg::ThinkBudgetUsage =>
            "用法：/think budget <数字>".into(),
        Msg::ThinkUsage =>
            "  用法：/think [on | off | budget <N>]\n".into(),

        // ── /remember, /forget ──
        Msg::RememberUsage =>
            "用法：/remember <要记住的内容>（--global 为全局范围）".into(),
        Msg::ForgetUsage =>
            "用法：/forget <关键词>".into(),

        // ── /background ──
        Msg::BackgroundUsage =>
            "  用法：/background <任务描述>\n".into(),

        // ── /init ──
        Msg::InitKickoff =>
            "  正在分析项目并生成 AGENTS.md…\n".into(),

        // ── /cd ──
        Msg::CdWorkingDir { cwd } =>
            format!("  工作目录：{}\n  无最近项目。使用 `/cd <路径>` 切换。\n", cwd).into(),

        // ── /diff ──
        Msg::DiffFailed { error } =>
            format!("git diff 失败：{}", error).into(),

        // ── /upgrade ──
        Msg::UpgradePackageManaged =>
            "本版本由 HarmonyBrew 管理，请运行 `brew upgrade jeikcode` 升级".into(),
        Msg::UpgradeUnknownArg { arg } =>
            format!("未知的 /upgrade 参数：{}\n  用法：/upgrade [rollback|--force]", arg).into(),

        // ── /skills ──
        Msg::SkillsNone =>
            "  没有可调用的技能。\n".into(),
        Msg::SkillsAvailable =>
            "  可用技能：\n".into(),
        Msg::SkillUnknown { name } =>
            format!("未知技能：{}（输入 /skills 查看列表）", name).into(),
        Msg::SkillsLoaded { names } =>
            format!("  已请求加载 skills：{}\n", names).into(),

        // ── /mcp ──
        Msg::McpReloading { count } =>
            format!("  正在重载 MCP 服务器...（{} 个已配置）\n", count).into(),
        Msg::McpConnecting =>
            "  正在连接：\n".into(),
        Msg::McpConnectingServer { name } =>
            format!("    - {}  连接中...\n", name).into(),
        Msg::McpNoServersConfigured =>
            "  未配置 MCP 服务器。\n".into(),
        Msg::McpClearedReconnecting =>
            "  已请求重载 MCP；旧 MCP 工具会先撤下，再在后台重新连接。\n".into(),
        Msg::McpClearedNoServers =>
            "  已请求重载 MCP；旧 MCP 工具会先撤下，当前没有已配置的服务器。\n".into(),
        Msg::McpToolsUsage =>
            "  用法：/mcp tools <服务器名>\n  示例：/mcp tools filesystem\n".into(),
        Msg::McpServersHeader =>
            "  MCP 服务器：\n".into(),
        Msg::McpReloadFailed { error } =>
            format!("MCP 重载失败：无法加载 .mcp.json / $JEIKCODE_HOME/mcp.json：{:#}", error).into(),
        // /mcp login / logout
        Msg::McpOAuthLoginUsage =>
            "  用法：/mcp login <服务名>\n  示例：/mcp login github\n".into(),
        Msg::McpOAuthLogoutUsage =>
            "  用法：/mcp logout <服务名>\n  示例：/mcp logout github\n".into(),
        Msg::McpOAuthLoadConfigFailed { error } =>
            format!("  MCP OAuth 登录失败：无法加载配置：{error}\n").into(),
        Msg::McpOAuthServerNotFound { server } =>
            format!("  MCP OAuth 登录失败：配置中未找到服务 '{server}'。\n").into(),
        Msg::McpOAuthStarting { server } =>
            format!("  正在浏览器中启动 '{server}' 的 MCP OAuth 流程...\n").into(),
        Msg::McpOAuthSaved { provider, server } =>
            format!("  已保存 MCP 服务 '{server}' 的 {provider} OAuth Token。正在重载 MCP 能力。\n").into(),
        Msg::McpOAuthFailed { error } =>
            format!("  MCP OAuth 失败：{error}\n").into(),
        Msg::McpOAuthTokenRemoved { server } =>
            format!("  已移除 MCP 服务 '{server}' 保存的 OAuth Token。\n").into(),
        Msg::McpOAuthNoToken { server } =>
            format!("  未找到 MCP 服务 '{server}' 保存的 OAuth Token。\n").into(),
        Msg::McpOAuthLogoutFailed { error } =>
            format!("  MCP OAuth 登出失败：{error}\n").into(),
        Msg::McpProjectTrusted =>
            "  已信任本项目 — 正在重连 MCP。\n".into(),
        Msg::McpProjectUntrusted =>
            "  已撤销本项目信任。\n".into(),
        Msg::McpProjectNotTrusted =>
            "  本项目未被信任。\n".into(),
        Msg::LspServerStarted { name, ext } =>
            format!("✓ LSP 服务 '{name}' 已为 .{ext} 启动").into(),
        Msg::LspServerFailed { name, ext, error } =>
            format!("× LSP 服务 '{name}'（.{ext}）失败：{error}").into(),

        // ── /worktree ──
        Msg::WorktreeUsage =>
            "  用法：\n    /worktree create <分支> [基准]   创建工作树并切换\n    /worktree list                    列出所有工作树\n    /worktree done                    切回原始目录\n    /worktree cleanup <分支>          清理工作树\n".into(),
        Msg::WorktreeCreateUsage =>
            "  用法：/worktree create <分支> [基准]\n  示例：/worktree create fix-bug main\n".into(),
        Msg::WorktreeCreated { branch, base, path } =>
            format!("  ✓ 工作树已创建\n    分支：{}（基于 {}）\n    路径：{}\n    工作目录已切换\n", branch, base, path).into(),
        Msg::WorktreeCreateFailed { error } =>
            format!("工作树创建失败：{}", error).into(),
        Msg::WorktreeNoActive =>
            "  没有活跃的工作树。\n".into(),
        Msg::WorktreeListFailed { error } =>
            format!("工作树列表失败：{}", error).into(),
        Msg::WorktreeActiveHeader =>
            "  活跃工作树：\n".into(),
        Msg::WorktreeHasChanges => "（有变更）".into(),
        Msg::WorktreeClean => "（无变更）".into(),
        Msg::WorktreeCurrent => " ← 当前".into(),
        Msg::WorktreeDoneBack { path } =>
            format!("  ✓ 工作目录已切回：{}\n", path).into(),
        Msg::WorktreeDoneMergeHint { branch } =>
            format!("  提示：使用 'git merge {}' 或创建 PR 合入主分支\n", branch).into(),
        Msg::WorktreeNoSession =>
            "  没有活跃的工作树会话。先使用 /worktree create 创建一个。\n".into(),
        Msg::WorktreeCleanupUsage =>
            "  用法：/worktree cleanup <分支> [--force]\n".into(),
        Msg::WorktreeCleaned { branch } =>
            format!("  ✓ 工作树 '{}' 已清理\n", branch).into(),
        Msg::WorktreeCleanedSwitched { path } =>
            format!("  工作目录已切回：{}\n", path).into(),
        Msg::WorktreeCleanupUncommitted { branch } =>
            format!("  ⚠ 工作树 '{}' 有未提交的变更。\n  使用 /worktree cleanup {} --force 强制清理\n", branch, branch).into(),
        Msg::WorktreeCleanupFailed { error } =>
            format!("工作树清理失败：{}", error).into(),

        // ── /help commands（自定义命令） ──
        Msg::HelpCustomCommandsHeader =>
            "  自定义命令：\n".into(),
        Msg::HelpCustomNone =>
            "    （无）\n\n".into(),
        Msg::HelpCustomCreateHint =>
            "  创建方式：~/.jeikcode/commands/<名称>.md 或 .jeikcode/commands/<名称>.md\n".into(),
        Msg::HelpSourceGlobal => "全局".into(),
        Msg::HelpSourceProject => "项目".into(),

        // ── /setup ──
        Msg::SetupHeader { installed, skipped, failed, duration_ms } =>
            format!("\n✅ Setup 完成 — {} 装好, {} 跳过, {} 失败  · 耗时 {}ms\n\n", installed, skipped, failed, duration_ms).into(),
        Msg::SetupInstalledLabel =>
            "已安装:\n".into(),
        Msg::SetupSkippedLabel =>
            "\n跳过:\n".into(),
        Msg::SetupFailedLabel =>
            "\n失败:\n".into(),
        Msg::SetupInstalledRow { kind, slug, path } =>
            format!("  ✓ {}:{} → {}\n", kind, slug, path).into(),
        Msg::SetupSkippedRow { kind, slug, reason } =>
            format!("  - {}:{} ({:?})\n", kind, slug, reason).into(),
        Msg::SetupFailedRow { kind, slug, error } =>
            format!("  × {}:{} — {}\n", kind, slug, error).into(),
        Msg::CmdSetupTip =>
            // Legacy tip kept for exhaustive match; /setup command removed.
            "".into(),
        Msg::CmdSetupRunning =>
            "正在重新初始化并同步本地配置...".into(),
        Msg::SetupConfirmTitle => "/setup 重新初始化".into(),
        Msg::SetupConfirmBody =>
            "将把默认配置资产、提示词和配置项重新同步为默认值，并重载技能与命令；\n聊天记录、会话记录、项目会话记录、模型配置都会保留，不会删除。\n确认后将清屏并回到欢迎页。是否继续？".into(),
        Msg::SetupConfirmAccept => "确认重置".into(),
        Msg::SetupConfirmCancel => "取消".into(),
        Msg::SetupReinitialized { files, skills } =>
            format!("✓ JeikCode 环境与配置已重新初始化（已同步 {files} 个配置文件，已重载 {skills} 个可用技能）").into(),
        Msg::CmdSetupSkillsReloaded { count } =>
            format!("  🔄 Skills 已重载 — {} 个可用", count).into(),
        Msg::CmdSetupError { error } =>
            format!("配置错误：{error}").into(),
        Msg::CmdSetupRunningSkill =>
            "  正在分析项目配置...".into(),
        Msg::CmdSetupSkillMissing =>
            "可选 setup skill 未安装（已跳过）".into(),

        // ── /plugin ──
        Msg::PluginUsage =>
            "用法：/plugin [marketplace add|remove|update|list | install <p>@<m> | uninstall <p>@<m> | reload | list]".into(),
        Msg::PluginMarketplaceUsage =>
            "用法：/plugin marketplace [add|remove|update|list] <参数>".into(),
        Msg::PluginInstallUsage =>
            "用法：/plugin install <插件名> 或 <插件>@<市场>".into(),
        Msg::PluginInstallNotFound { plugin } =>
            format!("未在任何市场中找到插件 `{plugin}`。使用 /plugin marketplace list 查看已注册的市场。").into(),
        Msg::PluginInstallAmbiguous { plugin } =>
            format!("插件 `{plugin}` 存在于多个市场中，请指定：").into(),
        Msg::PluginUninstallUsage =>
            "用法：/plugin uninstall <插件名> 或 <插件>@<市场>".into(),
        Msg::PluginUninstallNotFound { plugin } =>
            format!("插件 `{plugin}` 未安装。使用 /plugin list 查看已安装插件。").into(),
        Msg::PluginUninstallAmbiguous { plugin } =>
            format!("插件 `{plugin}` 从多个市场安装，请指定卸载哪一个：\n").into(),
        Msg::PluginNoMarketplaces =>
            "未注册任何市场".into(),
        Msg::PluginMarketplacesHeader =>
            "已注册的市场：".into(),
        Msg::PluginNoInstalled =>
            "未安装任何插件".into(),
        Msg::PluginInstalledHeader =>
            "已安装的插件：".into(),
        Msg::PluginMarketplaceCloning { url } =>
            format!("正在从 {url} 克隆 marketplace…").into(),
        Msg::PluginMarketplaceRemoved { name } =>
            format!("已移除 marketplace `{name}`").into(),
        Msg::PluginMarketplaceRemoveFailed { error } =>
            format!("移除 marketplace 失败：{error}").into(),
        Msg::PluginMarketplaceUpdating { name } =>
            format!("正在更新 marketplace `{name}`…").into(),
        Msg::PluginMarketplaceListFailed { error } =>
            format!("列出 marketplace 失败：{error}").into(),
        Msg::PluginHooksUntrusted { count, names } => format!(
            "{count} 个插件带未信任的 hook（{names}）—— 不会运行。运行 jeikcode plugin trust <name> 授权。"
        ).into(),
        Msg::PluginInstalling { plugin, marketplace } =>
            format!("正在安装 `{plugin}@{marketplace}`…").into(),
        Msg::PluginInstallingByName { plugin } =>
            format!("正在安装 `{plugin}`…").into(),
        Msg::PluginAlreadyInstalled { id } =>
            format!("  插件 `{id}` 已安装。\n  PS: 如需重新安装，请先执行 `/plugin uninstall {id}`，然后再执行 `/plugin install {id}`\n").into(),
        Msg::PluginMgrBrowse => "浏览并安装".into(),
        Msg::PluginMgrAdd => "添加市场…".into(),
        Msg::PluginMgrRemove => "移除市场…".into(),
        Msg::PluginMgrInstalled { count } => format!("已安装 ({count})").into(),
        Msg::PluginMgrInstalledMark => "✓ 已安装".into(),
        Msg::PluginMgrInstalledStatus => "已安装".into(),
        Msg::PluginMgrInstallableStatus => "可以安装".into(),
        Msg::PluginMgrInstallingStatus => "安装中".into(),
        Msg::PluginMgrUpdatingStatus => "更新中".into(),
        Msg::PluginMgrHintNav => "↑/↓ 选择 · ⏎ 进入 · esc 返回".into(),
        Msg::PluginMgrHintToggle => "⏎ 安装/卸载 · esc 返回".into(),
        Msg::PluginMgrHintRemove => "⏎ 移除 · esc 返回".into(),
        Msg::PluginMgrHintUninstall => "⏎ 卸载 · esc 返回".into(),
        Msg::PluginMgrHintUrl => "⏎ 确认添加 · esc 取消".into(),
Msg::PluginMgrHintPending => "安装中，请稍候… · esc 返回".into(),
Msg::PluginMgrHintUpdating => "更新中，请稍候… · esc 返回".into(),
Msg::PluginMgrInstallingLabel => "安装中…".into(),
        Msg::PluginMgrEmptyMarketplaces => "暂无市场，请选「添加市场…」 · esc 返回".into(),
        Msg::PluginMgrEmptyPlugins => "该市场暂无插件 · esc 返回".into(),
        Msg::PluginMgrEmptyInstalled => "暂无已安装插件 · esc 返回".into(),
        Msg::PluginMgrCloning => "正在克隆市场…".into(),
        Msg::PluginMgrInstalling { plugin } => format!("正在安装 {plugin}…").into(),
        Msg::PluginMgrUpdating { plugin } => format!("正在更新 {plugin}…").into(),
 Msg::PluginMgrEscToCancel => "Esc 取消".into(),
        Msg::PluginMgrRemoveMarketplaceTitle => "  ◆ 移除市场".into(),
        Msg::PluginMgrRemoveMarketplacePrompt { name } => format!("  \x1b[33m您确定要移除插件市场 '{name}' 吗？\x1b[39m").into(),
        Msg::PluginMgrRemoveMarketplaceYes => "是，移除".into(),
        Msg::PluginMgrRemoveMarketplaceNo => "否，保留".into(),
        Msg::PluginMgrRemoveMarketplaceHint => "↑/↓ 选择 · Enter 确认 · Esc 取消".into(),
 Msg::PluginScopeUser => "为你安装（用户级）".into(),
Msg::PluginScopeUserDesc => "~/.jeikcode/plugins — 所有项目可见".into(),
Msg::PluginScopeProject => "为所有协作者安装（项目级）".into(),
Msg::PluginScopeProjectDesc => ".jeikcode/plugins — 通过 git 共享".into(),
Msg::PluginScopeLocal => "仅在本仓库为你安装（本地级）".into(),
Msg::PluginScopeLocalDesc => ".jeikcode/plugins/local — 不提交到 git".into(),
Msg::PluginScopeHint => "↑↓ 选择范围 · Enter 确认 · Esc 返回".into(),
Msg::PluginScopeUserShort => "用户级".into(),
Msg::PluginScopeProjectShort => "项目级".into(),
Msg::PluginScopeLocalShort => "本地级".into(),
Msg::PluginActionUninstall => "卸载".into(),
Msg::PluginActionUninstallDesc => "卸载该插件所有的组件与配置".into(),
Msg::PluginActionUpdate => "更新".into(),
Msg::PluginActionUpdateDesc => "重新拉取并安装最新版本".into(),
Msg::PluginActionDisable => "禁用".into(),
Msg::PluginActionDisableDesc => "临时禁用该插件".into(),
Msg::PluginActionBack => "返回到上一级".into(),
Msg::PluginActionBackDesc => "返回已安装插件列表".into(),
        Msg::PluginUninstalled { plugin, marketplace } =>
            format!("已卸载 `{plugin}@{marketplace}`").into(),
        Msg::PluginUninstallFailed { error } =>
            format!("卸载失败：{error}").into(),
        Msg::PluginListFailed { error } =>
            format!("列出插件失败：{error}").into(),
        Msg::PluginReloadDone { skills, warnings } =>
            format!("插件已重新加载：{skills} 个 skill，{warnings} 个警告").into(),
        Msg::PluginMarketplaceAdded { name, commit, count, plugins } =>
            format!(
                "✓ 已添加 marketplace `{name}`（commit {commit}，共 {count} 个插件）\n  \
                 插件：{plugins} —— 运行 /plugin install <插件名>@{name} 安装后才能使用其命令"
            ).into(),
        Msg::PluginMarketplaceUpdated { name, commit } =>
            format!("✓ marketplace `{name}` 已更新至 {commit}").into(),
        Msg::PluginInstallDone { plugin, marketplace: _, loaded: _, skipped: _, show_details_hint: _ } => {
            format!("  ⎿  ✓ 插件 {plugin} 已安装。运行 /reload-plugins 生效。").into()
        }
        Msg::PluginUpdateDone { plugin, marketplace: _, loaded: _, skipped: _, show_details_hint: _ } => {
            format!("  ⎿  ✓ 插件 {plugin} 已更新。运行 /reload-plugins 生效。").into()
        }
        Msg::SetupAutoReloaded { skills, warnings } =>
            format!("✓ Setup 完成，已自动刷新：{skills} 个 skill，{warnings} 个警告").into(),

        // ── 命令描述 ──
        Msg::CmdDescWebui => "打开webui".into(),
        Msg::CmdDescSetup => "重新初始化JeikCode".into(),
        Msg::CmdDescNew => "开始新对话（清除当前对话）".into(),
        Msg::CmdDescSessions => "查看并切换历史会话".into(),
        Msg::SessionSwitched { short_id } =>
            format!("已切换到会话 {short_id}").into(),
        Msg::BgUseSessionsInstead =>
            "请使用 /sessions 列出并切换会话（运行中的会话会显示标记）。".into(),
        Msg::CmdDescResume => "列出并切换会话（别名：请用 /sessions）".into(),
        Msg::CmdDescRename => "重命名当前会话".into(),
        Msg::CmdDescModel => "切换模型（设置默认 / 切换当前会话）".into(),
        Msg::CmdDescModelAdd => "管理模型".into(),
        Msg::CmdDescProvider => "添加提供商".into(),
        Msg::CmdDescStatus => "显示会话状态".into(),
        Msg::CmdDescConfig => "显示配置文件路径".into(),
        Msg::CmdDescReload => "从磁盘重新加载 $JEIKCODE_HOME/config.toml".into(),
        Msg::CmdDescCd => "切换工作目录并开启新建对话".into(),
Msg::CmdDescInit => "初始化代码图谱".into(),
Msg::CmdDescBg => "后台会话：/bg、/bg list、/bg <N>、/bg drop <N>".into(),
Msg::CmdDescBackground => "在隔离的后台上下文中运行一次性任务（只读工具子集）".into(),
        Msg::CmdDescDiff => "显示 git diff".into(),
        Msg::CmdDescClear => "清屏".into(),
        Msg::CmdDescSession => "开始新会话（清除对话）——请用 /new".into(),
        Msg::CmdDescCost => "显示 Token 费用".into(),
        Msg::CmdDescContext => "显示上下文预算明细".into(),
        Msg::CmdDescCompact => "压缩对话历史（或设置自动压缩阈值）".into(),
        Msg::CmdDescRemember => "保存记忆（/remember --global 为全局）".into(),
        Msg::CmdDescForget => "删除匹配的记忆".into(),
        Msg::CmdDescMemory => "显示所有已保存的记忆".into(),
        Msg::CmdDescMcp => "显示 MCP 服务器状态（子命令：reload）".into(),
        Msg::CmdDescUndo => "撤销：把对话记忆回退一轮（/undo 或 /undo N）".into(),
        Msg::CmdDescRewind => "回退：恢复对话（代码回退暂不可用）".into(),
        Msg::CmdDescWorktree => "Git 工作树隔离（create/list/done/cleanup）".into(),
        Msg::CmdDescUpgrade => "升级到最新版本（子命令：rollback）".into(),
        Msg::CmdDescPlan => "切换到 Plan 模式（只读探索）".into(),
        Msg::CmdDescBuild => "切换到 Build 模式（完整执行）".into(),
        Msg::CmdDescAuto => "切换到 Auto 模式（所有工具自动批准）".into(),
        Msg::CmdDescThink => "深度思考控制（on/off/budget N）".into(),
        Msg::CmdDescEffort => "DeepSeek 推理强度控制（high / max / off）".into(),
        Msg::CmdDescHelp => "显示帮助".into(),
        Msg::CmdDescKeys => "显示键盘快捷键".into(),
        Msg::CmdDescLanguage => "切换显示语言".into(),
        Msg::CmdDescQuit => "退出 JeikCode".into(),
        Msg::CmdDescSkills => "浏览已加载的技能".into(),
        Msg::CmdDescPlugin => "插件市场（子命令：marketplace, install, uninstall, reload, list）".into(),
        Msg::CmdDescPaste => "从剪贴板粘贴图片（快捷键 Alt+V / Ctrl+Alt+V；Windows Terminal 下 Ctrl+V 常被拦截）".into(),
        Msg::CmdDescCopy => "复制上一条回复里的代码块，或用 /copy msg 复制整条回复（/copy、/copy N、/copy all、/copy msg）".into(),
        Msg::CopyOk { lines, chars } => format!("已复制代码块到剪贴板（{lines} 行，{chars} 字符）").into(),
        Msg::CopyOkMsg { lines, chars } => format!("已复制回复到剪贴板（{lines} 行，{chars} 字符）").into(),
        Msg::CopyNoCodeBlock => "上一条回复里没有可复制的代码块".into(),
        Msg::CopyMsgEmpty => "上一条回复为空，没有可复制的内容".into(),
        Msg::CopyBadIndex { count } => format!("没有这个代码块——上一条回复共 {count} 个（用 /copy N，范围 1..={count}）").into(),
        Msg::CopyFailed => "剪贴板不可用——复制失败".into(),
        Msg::CmdDescSave => "把当前对话导出为 markdown 文件（/save、/save [文件名]）".into(),
        Msg::SaveOk { path } => format!("对话已保存到 {path}").into(),
        Msg::SaveEmpty => "当前没有对话内容可导出".into(),
        Msg::SaveIoError { error } => format!("保存对话失败：{error}").into(),
        Msg::SaveInvalidPath { path } => format!("路径无效——目录不存在：{path}").into(),
        Msg::SaveRefuseOverwrite { path } => format!("目标已存在且非 markdown 文件，已拒绝覆盖（避免误删源码/配置）：{path}。请换个 .md 文件名或新路径。").into(),
        Msg::CodeBlockCopied => "📋 代码块已复制到剪贴板".into(),
        Msg::CmdDescGuide => "通过 jeikcode_config_guide 查询配置与用法".into(),
        Msg::CmdDescView => "在浮层窗口中查看文件内容".into(),
        Msg::CmdDescApp => "通过中继将当前会话暴露给手机 App（扫码配对；/app stop 断开）".into(),
        Msg::CmdDescReview => "审查当前代码改动（/review · /review staged · /review <基准>）".into(),
        Msg::CmdDescGoal => "设定完成目标（自主循环直到达成）".into(),
        Msg::CmdDescProxy => "切换出站代理模式".into(),
        Msg::CmdDescTodo => "显示当前任务清单；`/todo add <任务>` 追加一条，`/todo clear` 清空".into(),
        Msg::CmdDescSchedule => "查看定时任务列表和下次运行时间".into(),
        Msg::CmdDescDesktop =>
            "打开 JeikCode 桌面端（已安装则启动，否则显示下载地址）".into(),
        Msg::DesktopOpening { name, path } =>
            format!("正在打开 {}…\n  {}\n", name, path).into(),
        Msg::DesktopNotInstalled { url } =>
            format!("未检测到 JeikCode 桌面端。下载安装：\n  {}\n", url).into(),
        Msg::DesktopLaunchFailed { path, err } =>
            format!("找到了应用但启动失败：{}\n  {}\n", err, path).into(),
        Msg::TodoNoList => "当前无任务清单（模型尚未创建 todo）。".into(),
        Msg::TodoListHeader => "当前任务清单:".into(),
        Msg::TodoAddUsage => "用法：/todo add <任务描述>".into(),
        Msg::GuideMenuHeader => "📖 JeikCode 使用指南 — 输入 /guide <问题>（走内置配置指南）".into(),
        Msg::GuideMenuTopics => "常用话题：".into(),
        Msg::GuideMenuGettingStarted => "怎么开始使用          首次安装、配置 provider".into(),
        Msg::GuideMenuSwitchModel => "怎么设置默认模型       /model /provider 操作".into(),
        Msg::GuideMenuMcp => "怎么用 MCP            MCP 服务器配置与管理".into(),
        Msg::GuideMenuSkills => "怎么用技能和插件       /skills /plugin 使用".into(),
        Msg::GuideMenuMemory => "怎么用记忆功能         /remember /forget /memory".into(),
        Msg::GuideMenuBackground => "怎么用后台任务         /bg 后台执行".into(),
        Msg::GuideMenuContext => "怎么管理上下文         /compact /context /cost".into(),
        Msg::GuideMenuKeybindings => "快捷键有哪些           键盘快捷键参考".into(),
        Msg::GuideMenuConfig => "怎么配置               config.toml 配置说明".into(),
        Msg::GuideMenuTip => "
  提示：输入 /guide <你的问题> 获取具体回答。
  例如：/guide 怎么设置默认模型
".into(),
        Msg::GuideMenuDocUrl => "".into(),
        Msg::CmdGuideFallbackPrompt { question } => format!(
            "Answer the user's JeikCode usage/config question. FIRST call the `jeikcode_config_guide` tool with the best-matching `topic` (overview, prompts, models, mcp, codeexplore, tools, project, updates, session, or all). THEN answer concisely in the user's language based only on that tool output. Do not invent settings, and do not promote third-party skill stores.\n\nUser question: {question}"
        ).into(),
        Msg::CmdGuideInstalling => "正在准备指南回答，请稍候...".into(),
        Msg::CmdGuideAutoInstall => "可选 ask skill 未安装，改用内置指南回答。".into(),
        Msg::CmdGuideAutoInvoke { topic } =>
            format!("正在回答: {}", topic).into(),
        Msg::CmdGuideSkillNotFound =>
            "未找到 ask skill，已改用内置指南。请直接重试 /guide <问题>".into(),
        Msg::CmdGuideInstallFailed { error } =>
            format!("指南准备失败: {}。请直接重试 /guide <问题>", error).into(),
        Msg::CmdPasteNoImage => "剪贴板中没有图片。".into(),
        Msg::CmdPasteNoImageOhos => {
            "鸿蒙暂不支持读取系统剪贴板图片。请把图片存成文件，然后粘贴/输入它的绝对路径（如 /storage/.../pic.png）来添加图片。".into()
        }

        // ── reasoning effort ──
        Msg::ReasoningEffortNoEffect => "当前模型不支持 reasoning_effort（仅对 DeepSeek V4 有效）".into(),

        // ── 配置保存失败 ──
        Msg::ConfigSaveFailed { error } =>
            format!("配置保存失败：{}", error).into(),

        // ── OnboardingWizard ──
        Msg::OnboardingStepHeaderWelcome => "第 1/3 步 · 欢迎".into(),
        Msg::OnboardingStepHeaderLanguage => "第 2/3 步 · 语言".into(),
        Msg::OnboardingStepHeaderInstallCli => "第 3/4 步 · 安装系统命令".into(),
        Msg::OnboardingStepHeaderSetup => "第 3/3 步 · 配置".into(),
        Msg::OnboardingPanelTitle => "JeikCode".into(),
        Msg::OnboardingIntroVersionLine { v } =>
            format!("版本 {v}  ·  在终端里运行的 AI 编程代理").into(),
        Msg::OnboardingIntroBullet1 =>
            "• 多步骤 agent loop · 内置代码图工具".into(),
        Msg::OnboardingIntroBullet2 =>
            "• 兼容所有 OpenAI 风格 API".into(),
        Msg::OnboardingIntroBullet3 =>
            "• 配置自己的 API key 即可开始".into(),
        Msg::OnboardingIntroPressEnter => "按 Enter 继续。".into(),
        Msg::OnboardingIntroCtrlC => "Ctrl+C 可随时退出。".into(),
        Msg::OnboardingIntroCompactTagline =>
            "在终端里运行的 AI 编程代理。".into(),
        Msg::OnboardingLanguageTitleBilingual =>
            "Choose your language / 选择语言".into(),
        Msg::OnboardingLanguagePrompt =>
            "选择界面语言。任何时候都可以用 `/language` 修改。".into(),
        Msg::OnboardingLanguageOptionAuto =>
            "自动检测 (LC_ALL / LANG)".into(),
        Msg::OnboardingLanguageOptionEn => "English".into(),
        Msg::OnboardingLanguageOptionZhCn => "简体中文".into(),
        Msg::OnboardingSetupTitle => "想怎么开始？".into(),
        Msg::OnboardingInstallCliPrompt =>
            "检测到你的电脑还未把 JeikCode CLI 安装进系统，是否需要把 jeikcode 安装为系统命令？".into(),
        Msg::OnboardingInstallCliYes => "是".into(),
        Msg::OnboardingInstallCliYesHint =>
            "将 jeikcode 安装到系统 PATH，方便在任意终端直接输入调用".into(),
        Msg::OnboardingInstallCliNo => "否".into(),
        Msg::OnboardingInstallCliNoHint => "暂不安装，继续完成配置".into(),
        Msg::OnboardingInstallCliInstalling => "正在将 JeikCode CLI 安装为系统命令，请稍候...".into(),
        Msg::OnboardingInstallCliSuccess { path } =>
            format!("✓ 已将 JeikCode CLI 安装为系统命令：{path}").into(),
        Msg::OnboardingInstallCliFailed { error } =>
            format!("未能将 JeikCode CLI 安装为系统命令：{error}").into(),
        Msg::OnboardingNavHint =>
            "↑↓ 选择 · Enter 确认 · ← 返回 · Esc 跳过".into(),
        Msg::OnboardingConfirmClear =>
            "/welcome 会清屏。是否继续？[y/N]".into(),
        Msg::CmdWelcomeDescription => "重新运行 onboarding 向导".into(),
        Msg::VisionPreprocessSuccess { char_count } =>
            format!("✓ VL 识别图片成功，返回 {char_count} chars").into(),
        Msg::VisionPreprocessFailed { reason } =>
            format!("VL 预处理失败：{reason} · 本轮以纯文字继续，图片已恢复可重试").into(),
        Msg::TurnSummary { turn_count, tool_call_count, total_tokens, cached_pct } =>
            format!(
                "{turn_count} 轮 · {tool_call_count} 工具 · {} tokens{}",
                super::fmt_tokens(total_tokens),
                cached_pct.map(|p| format!(" · {p}% cache")).unwrap_or_default(),
            ).into(),
        Msg::TurnSummaryError { turn_count, tool_call_count, total_tokens, reason } => {
            let cause = reason.map(|r| format!("：{r}")).unwrap_or_default();
            format!("✗ 已中断{cause} · {turn_count} 轮 · {tool_call_count} 工具 · {} tokens", super::fmt_tokens(total_tokens)).into()
        }
        Msg::CtxUsageHeader => "上下文用量".into(),
        Msg::CtxUsageNoTurns => "（请至少完成一轮对话 — 统计在每轮结束时记录）".into(),
        Msg::CtxUsageWaiting => "（等待首轮完成 — 当前仅为部分统计）".into(),
        Msg::CtxProvider => "Provider".into(),
        Msg::CtxCtxName => "ctx".into(),
        Msg::CtxLabelSystemPrompt => "系统提示".into(),
        Msg::CtxLabelSkillsPrompt => "技能提示词".into(),
        Msg::CtxLabelMcpPrompt => "MCP 提示词".into(),
        Msg::CtxLabelToolDefs => "工具定义".into(),
        Msg::CtxLabelColdZone => "冷区".into(),
        Msg::CtxLabelMessages => "消息".into(),
        Msg::CtxLabelFree => "空闲".into(),
        Msg::CtxMessagesInWindow { n } => format!("窗口内消息数：{n}").into(),
        Msg::CtxSystemPromptHeader => "=== 系统提示 ===".into(),
        Msg::CtxSystemPromptEmpty => "（为空 — 完成一轮对话后捕获）".into(),
        Msg::CtxTokensSuffix => "tokens".into(),
        Msg::CompactNothingShort => "（无需压缩 — 当前对话较短）\n".into(),
        Msg::CompactStarting => "（正在使用 LLM 摘要进行压缩...）\n".into(),
        Msg::CompactInterrupted => "（压缩已中断 — coding runtime 已变更或停止）\n".into(),
        Msg::CompactWindowTooSmall { window, overhead } =>
            format!("目标模型上下文窗口（{window}）不足以容纳系统提示词、工具定义与摘要开销（约 {overhead}），已暂停自动压缩；请调大窗口、切换更大模型或新开会话。").into(),
        Msg::CompactModelDownshiftNote { from_window, to_window } =>
            format!("已由原模型完成降窗压缩（{from_window} → {to_window}）").into(),
        Msg::CompactUnavailableDuringSync =>
            "同步模式下 /compact 暂不可用；请先执行 /sync off".into(),
        Msg::CompactUnavailableDuringResync =>
            "本地 runtime 尚未恢复最新同步会话，暂不能执行 /compact".into(),
        Msg::LocalRuntimeRestorePending =>
            "本地 runtime 正在恢复同步会话，请稍候".into(),
        Msg::LocalRuntimeRestoreTimedOut =>
            "本地 runtime 恢复超时，已重新接回 Live 同步".into(),
        Msg::CompactNothingNoSavings { before, after } =>
            format!("（无需压缩 — 压缩后不会节省 token：{} → {}）\n", before, after).into(),
        Msg::CompactDropped { messages, before, after } =>
            format!("（已压缩 — 丢弃 {} 条消息，{} → {} tokens）\n", messages, before, after).into(),
        Msg::Compacting => "正在压缩…".into(),
        Msg::CompactingSlow => "正在压缩…（较慢）".into(),
        Msg::CompactMarkDrain { messages, before, after } =>
            format!("已压缩 · 摘要 {} 条 · ~{}→~{} tok", messages, before, after).into(),
        Msg::CompactMarkStub { saved, reason } if reason.is_empty() =>
            format!("已折叠工具输出 · 节省 ~{} tok", saved).into(),
        Msg::CompactMarkStub { saved, reason } =>
            format!("已折叠工具输出（{}） · 节省 ~{} tok", reason, saved).into(),
        Msg::CompactFoldReason(reason) => match reason {
            CompactFoldReason::ColdCache => "冷缓存闲置，免费预折叠",
            CompactFoldReason::PrecomputeUnavailable => "预压缩失败，触发工程折叠",
            CompactFoldReason::MaxWatermark => "达到最大水位，触发紧急工程折叠",
            CompactFoldReason::ColdWatermark => "冷缓存达到水位，触发工程折叠",
            CompactFoldReason::Threshold => "达到压缩线，触发工程折叠",
            CompactFoldReason::Suppressed => "摘要接口被抑制，改用工程折叠",
            CompactFoldReason::SummaryFailed => "摘要失败，回退工具输出折叠",
            CompactFoldReason::SummaryTimedOut => "摘要超时，回退工具输出折叠",
            CompactFoldReason::ManualFallback => "手动压缩无可摘要轮次，回退工具输出折叠",
            CompactFoldReason::OverflowFold => "上下文溢出，紧急折叠工具输出",
            CompactFoldReason::OverflowTruncate => "上下文溢出，截断超长消息",
        }.into(),
        Msg::CompactThresholdStatus { summary, effective, path } =>
            format!(
                "  自动压缩阈值：{summary}\n  \
                 当前模型生效：{effective}\n  \
                 配置文件：{path}\n  \
                 用法：/compact threshold <350k | 35% | 0.35 | off | default>\n"
            )
            .into(),
        Msg::CompactThresholdUpdated { summary, effective, path } =>
            format!(
                "  已更新自动压缩阈值 → {summary}\n  \
                 当前模型生效：{effective}\n  \
                 已保存到：{path}\n"
            )
            .into(),
        Msg::CompactThresholdInvalid { input } =>
            format!(
                "无效的自动压缩阈值“{input}”。请使用百分比（10%-100% 或 0.1-1.0）、Token 数（>= 8000，例如 350k）、'off' 或 'default'。"
            )
            .into(),
        Msg::GoalHelp =>
            "  /goal — 朝着设定的条件自主进行多轮工作。\n  \
             用法：\n  \
             \u{20}\u{20}/goal <条件>          设定新目标；智能体循环执行直到评估器判定达成\n  \
             \u{20}\u{20}/goal                 显示当前目标状态\n  \
             \u{20}\u{20}/goal status          同上\n  \
             \u{20}\u{20}/goal clear           停止当前目标（别名：stop、off、reset、none、cancel）\n  \
             \u{20}\u{20}/goal help            显示本帮助\n  \
             说明：\n  \
             \u{20}\u{20}- 每轮由一个快速模型评估；通过 ~/.jeikcode/config.toml 中的 [providers] +\n  \
             \u{20}\u{20}\u{20}\u{20}evaluator_provider 配置。\n  \
             \u{20}\u{20}- 没有内置的轮次 / 时间上限——请在条件文本中自行表达预算\n  \
             \u{20}\u{20}\u{20}\u{20}（例如 \"或在 20 轮后停止\"）。Claude Code 的 /goal 也是这样工作的。\n  \
             \u{20}\u{20}- 随时可用 Esc / Ctrl+C 停止目标。\n".into(),
        Msg::GoalStatus { condition, round, mins, secs } =>
            format!("  ◎ 目标：{}\n  轮次：{}\n  已用时：{}分 {}秒\n", condition, round, mins, secs).into(),
        Msg::GoalNoActive =>
            "  当前没有进行中的目标。\n  用法：/goal <条件>   |   /goal help\n".into(),
        Msg::GoalCleared => "  已清除目标。\n".into(),

        Msg::ModelNoImageSupport { model } => format!(
            "当前模型 \"{}\" 不支持图片输入，且未配置 vision_preprocessor_provider。\
             请用 /model 切换到支持视觉的模型，或在配置中设置 vision_preprocessor_provider。",
            model
        )
        .into(),
        Msg::VisionPreprocessorUnresolvable { model, provider } => format!(
            "当前模型 \"{}\" 不支持图片输入；已配置的 vision_preprocessor_provider \"{}\" \
             无法解析（请检查名称是否与配置中的 provider/model 一致）。\
             请修正该名称，或用 /model 切换到支持视觉的模型。",
            model, provider
        )
        .into(),
        Msg::AttachMaxImagesLimit { limit } => format!(
            "单次请求最多可添加 {} 张图片，可在系统设置调高上限。",
            limit
        )
        .into(),
        // ── --dangerously-skip-permissions / -y ──
        Msg::BypassWarningBanner =>
            "\u{26a0} --dangerously-skip-permissions 已启用：所有工具调用将自动批准（无权限提示）\n".into(),
        Msg::BypassWarningHeadless =>
            "[headless] --dangerously-skip-permissions：所有工具调用将自动批准".into(),

        Msg::AdminWarningBanner =>
            "\x1b[33m\u{26a0} 警告：正在以管理员权限运行。\n   模型可能可以访问系统文件。\n   建议改用普通权限、并在受限的工作目录中运行 JeikCode。\x1b[39m\n".into(),
        Msg::AdminWarningHeadless =>
            "[warning] 正在以管理员权限运行 — 模型可能可以访问系统文件。".into(),

        Msg::CtrlCAgainToExit => "  （再次按 Ctrl+C 退出）\n".into(),
        Msg::EscAgainToUndo => "  （再次按 Esc 打开回退选择）\n".into(),
        Msg::BashInputHint => "回车执行 bash 命令".into(),
        Msg::ShellModeHint => "! 进入 shell 模式".into(),
        Msg::PendingMessagesTitle =>
            "将在下一次工具调用后提交的消息（按 Esc 中断并立即发送）".into(),
        Msg::PendingMessagesNotSent { count } =>
            format!("运行时已停止，{count} 条待处理消息未发送").into(),
        Msg::HintMultiLineInput =>
            "  \u{24d8} 换行输入：Ctrl+J、Shift/Ctrl+Enter、Alt+Enter全屏\n    \
            粘贴图片：Alt+V\n\n"
                .into(),

        // ── /bg（后台会话）──
        Msg::BgHelp =>
            "  /bg                 将当前会话放到后台，打开新的前台会话\n  /bg list            列出后台会话\n  /bg <N>             恢复第 N 号后台会话\n  /bg drop <N>        丢弃第 N 号后台会话\n  /bg help            显示此帮助\n".into(),
        Msg::BgListEmpty => "  没有后台会话。\n".into(),
        Msg::BgListHeader => "  #   ID        状态       创建时间   摘要\n".into(),
        Msg::BgListRow { slot, short_id, state, age, summary } =>
            format!("  {:<3} {:<8}  {:<9}  {:<8}  {}\n", slot, short_id, state, age, summary).into(),
        Msg::BgStateRunning => "运行中".into(),
        Msg::BgStateIdle => "空闲".into(),
        Msg::BgStateDone => "已完成".into(),
        Msg::BgStateCancelled => "已取消".into(),
        Msg::BgStateError => "错误".into(),
        Msg::BgAgeNow => "刚刚".into(),
        Msg::BgAgeMinutes { n } => format!("{n} 分钟").into(),
        Msg::BgAgeHours { n } => format!("{n} 小时").into(),
        Msg::BgAgeDays { n } => format!("{n} 天").into(),
        Msg::BgSlotLimitReached { max } =>
            format!("后台槽位已达上限（{max}）").into(),
        Msg::BgBackgroundCurrent { new_id, slot, old_id, state } =>
            format!("  新前台会话 [{new_id}]\n  后台：[#{slot}] {old_id}（状态：{state}）\n").into(),
        Msg::BgInvalidSlot { slot, available } =>
            format!("无效的后台槽位 {slot}（可用：{available}）").into(),
        Msg::BgNoRuntimeClient => "后台槽位没有运行时客户端".into(),
        Msg::BgResumed { slot, short_id } =>
            format!("  已恢复后台 [#{slot}] {short_id}\n").into(),
        Msg::BgPreviousForegroundMoved { slot } =>
            format!("  原前台会话已移至 [#{slot}]\n").into(),
        Msg::BgDropped { slot, short_id } =>
            format!("  已丢弃后台 [#{slot}] {short_id}\n").into(),
        Msg::BgTaskStarted { slot, short_id } =>
            format!("  后台：[#{slot}] {short_id}（状态：运行中）\n").into(),
        Msg::BgTaskTimedOut { secs } =>
            format!("后台任务超时（{secs} 秒）。").into(),
        Msg::BgTaskError { error } =>
            format!("错误：{error}").into(),
        Msg::BgTaskCancelled => "已取消。".into(),
        Msg::BgTaskNoSummary => "任务完成（无摘要文本）。".into(),
        // ── CLI jeikcode --help i18n ──
        Msg::CliAbout => "终端中的 AI 编程助手".into(),
        Msg::CliAboutStatus => "查看当前登录状态".into(),
        Msg::CliAboutUpgrade => "就地升级 jeikcode。`update` 与 `up` 等价；`up main` 或 `up beta` 选择通道，后面可跟版本号。详细教程：https://jeikcode.top/zh/guide/updates.html".into(),
        Msg::CliHelpUpgradeForce => "即使当前已是最新版本也强制重新安装".into(),
        Msg::CliHelpUpgradeYes => "升级后自动确认并应用默认配置变更，无需交互确认".into(),
        Msg::CliHelpUpgradeBeta => "从 beta（预发布）通道升级".into(),
        Msg::CliHelpUpgradeMain => "从正式版 / main 通道升级（默认）".into(),
        Msg::CliAboutList => "列出历史版本（`list` / `list main` 为正式版，`list beta` 为预览版）。详细教程：https://jeikcode.top/zh/guide/updates.html".into(),
        Msg::CliHelpListChannel => "通道：main（默认，正式版）或 beta".into(),
        Msg::CliAboutDown => "安装指定版本，包含更旧的版本（`down main <版本>` / `down beta <版本>`）。详细教程：https://jeikcode.top/zh/guide/updates.html".into(),
        Msg::CliHelpDownChannel => "通道：main 或 beta".into(),
        Msg::CliHelpDownVersion => "要安装的版本号，例如 v7.2.3 或 7.2.4-beta.8".into(),
        Msg::CliAboutRollback => "回退到上一个版本（与 .bak 交换）。详细教程：https://jeikcode.top/zh/guide/updates.html".into(),
        Msg::CliAboutMcp => "管理 .mcp.json 中的 MCP 服务器配置".into(),
        Msg::CliAboutDaemon => "启动用于 IDE 集成的 HTTP 守护进程".into(),
        Msg::CliAboutWebui => "启动本地浏览器 webui".into(),
        Msg::CliAboutServe => {
            "启动无界面 JeikCode 服务端，供远程 attach（Web UI + API）".into()
        }
        Msg::CliAboutAttach => {
            "连接正在运行的 JeikCode 服务端（打开 Web UI）".into()
        }
        Msg::CliAboutPlugin => "管理技能/命令插件".into(),
        Msg::CliAboutUninstall => "卸载 JeikCode。无参数时交互询问是否保留用户配置；simple 只删程序；all 全部删除。".into(),
        Msg::CliAboutSetup => "重新初始化 JeikCode 环境与内置配置到 ~/.jeikcode/".into(),
        Msg::CliAboutHooks => "管理钩子（列表、测试、启用/禁用）".into(),
        Msg::CliAboutHooksList => "列出所有已加载钩子及其状态".into(),
        Msg::CliAboutHooksTest => "按名称测试指定钩子".into(),
        Msg::CliAboutHooksPaths => "显示钩子配置路径".into(),
        Msg::CliAboutPluginMarketplace => "市场注册操作".into(),
        Msg::CliAboutPluginInstall => "从已注册的市场安装插件".into(),
        Msg::CliAboutPluginUninstall => "卸载已安装的插件".into(),
        Msg::CliAboutPluginList => "列出已安装的插件".into(),
        Msg::CliAboutMarketplaceAdd => "克隆市场 git 仓库并在本地注册".into(),
        Msg::CliAboutMarketplaceRemove => "删除已注册的市场".into(),
        Msg::CliAboutMarketplaceUpdate => "重新拉取已注册的市场并刷新插件索引".into(),
        Msg::CliAboutMarketplaceList => "列出已注册的市场".into(),
        Msg::CliAboutMcpAdd => "添加或替换 stdio MCP 服务器".into(),
        Msg::CliAboutMcpAddGithubOauth => "使用 OAuth 添加 GitHub 远程 MCP 服务器".into(),
        Msg::CliAboutMcpLogin => "完成远程 MCP 服务器的 OAuth 登录".into(),
        Msg::CliAboutMcpLogout => "删除远程 MCP 服务器的已保存 OAuth 凭证".into(),
        Msg::CliHelpContinue => "继续上一次会话而不是启动新会话".into(),
        Msg::CliHelpResume => "按 ID 恢复指定会话（或使用 \"latest\"）".into(),
        Msg::CliHelpInitialPrompt => "启动交互式终端界面并立即提交初始提示词".into(),
        Msg::CliHelpProvider => "指定使用的 Provider（覆盖配置默认值）".into(),
        Msg::CliHelpModel => "指定使用的模型（覆盖配置中的 Provider 模型）".into(),
        Msg::CliHelpLang => "设置界面语言（如 en、zh-CN、zh）".into(),
        Msg::CliHelpConfig => "配置文件路径".into(),
        Msg::CliHelpDir => "工作目录（默认为当前目录）".into(),
        Msg::CliHelpPrompt => "在无头（非交互）模式下运行的提示".into(),
        Msg::CliHelpPromptFile => "从文件读取提示".into(),
        Msg::CliHelpVerbose => "在 stderr 上显示工具调用、token 用量和回合摘要".into(),
        Msg::CliHelpDev => "禁用本次启动的自动更新".into(),
        Msg::CliHelpDangerouslySkipPermissions => "跳过所有权限提示 -- 自动批准每个工具调用".into(),
        Msg::CliHelpForce => "即使已是最新版本也重新安装".into(),
        Msg::CliHelpPortDaemon => "监听端口（默认：13456）".into(),
        Msg::CliHelpClient => "客户端标识".into(),
        Msg::CliHelpIdleTimeout => "空闲关闭超时（秒）；0 禁用".into(),
        Msg::CliHelpPortWebui => "端口（默认：13457）".into(),
        Msg::CliHelpHost => "绑定地址（默认：127.0.0.1）".into(),
        Msg::CliHelpUninstallYes => "跳过提示；使用每组的默认决定".into(),
        Msg::CliHelpUninstallPurge => "完全清除 ~/.jeikcode/".into(),
        Msg::CliHelpUninstallKeepData => "完全保留 ~/.jeikcode/".into(),
        Msg::CliHelpUninstallDryRun => "仅打印计划；不执行操作".into(),
        Msg::CliAboutUninstallSimple => "只删除程序和 PATH 项，保留用户配置。无交互。".into(),
        Msg::CliAboutUninstallAll => "删除程序、PATH 项和全部用户配置。无交互。".into(),
        Msg::UninstallNoTty => "jeikcode uninstall：当前没有终端，不能交互卸载。\n只删除程序请用 `jeikcode uninstall simple`；连同用户配置一起删除请用 `jeikcode uninstall all`。\n也可使用 --yes、--purge、--keep-data、--dry-run。".into(),
        Msg::UninstallConflict => "jeikcode uninstall：这些选项互相冲突。请只使用 simple、all、--purge、--keep-data 或 --yes 其中之一。".into(),
        Msg::UninstallIntro => "即将卸载 JeikCode。\n程序本体和 PATH 项一定会移除。".into(),
        Msg::UninstallRemovingBinary => "\n将移除的程序与 PATH 项：".into(),
        Msg::UninstallConfigHeader { dir } => format!("\n用户配置（{dir}）：").into(),
        Msg::UninstallNoConfig => "\n未找到用户配置。".into(),
        Msg::UninstallKeepConfig => "是否保留用户配置？[Y/n]: ".into(),
        Msg::UninstallSummaryTitle => "\n摘要：".into(),
        Msg::UninstallSummaryRemoveBinary => "  移除：程序和 PATH 项".into(),
        Msg::UninstallSummaryKeepConfig => "  保留：用户配置".into(),
        Msg::UninstallSummaryRemoveConfig => "  移除：用户配置".into(),
        Msg::UninstallContinue => "\n继续？[y/N]: ".into(),
        Msg::UninstallAborted => "已取消。".into(),
        Msg::UninstallKillFound { count } => format!("\n发现 {count} 个正在运行的 jeikcode 进程：").into(),
        Msg::UninstallKillAsk => "结束这些进程并继续？[y/N]: ".into(),
        Msg::UninstallKillDeclined => "已取消：运行中的进程未被结束。".into(),
        Msg::UninstallAutoKilled { count } => format!("正在结束其他 {count} 个 jeikcode 进程。").into(),
        Msg::UninstallKillFailed { pid, error } => format!("无法结束 pid {pid}：{error}").into(),
        Msg::UninstallDryRun => "DRY RUN — 不会做任何更改。\n".into(),
        Msg::UninstallWillRemove => "将移除".into(),
        Msg::UninstallWillKeep => "保留".into(),
        Msg::UninstallKeptHint => "已保留（之后可用 `jeikcode uninstall all` 删除）：".into(),
        Msg::UninstallRemoved => "已移除：".into(),
        Msg::UninstallFailed => "失败：".into(),
        Msg::UninstallBackups => "备份：".into(),
        Msg::UninstallGroupBinary => "[1] 程序与 PATH 项".into(),
        Msg::UninstallGroupCredentials => "[2] 凭据与全局配置".into(),
        Msg::UninstallGroupState => "[3] 本地状态与扩展".into(),
        Msg::CliHelpMcpGlobal => "写入 ~/.jeikcode/mcp.json 而非 <dir>/.mcp.json".into(),
        Msg::CliHelpMcpDir => "项目 .mcp.json 的目录".into(),
        Msg::CliHelpMcpName => "服务器键名".into(),
        Msg::CliHelpHooksTestName => "要测试的钩子名称".into(),
        Msg::CliHelpPluginSpec => "如 plugin@marketplace".into(),
        Msg::CliHelpMarketplaceUrl => "市场仓库的 Git URL".into(),
        Msg::CliHelpMarketplaceName => "市场名称".into(),
        Msg::CliAboutHelp => "打印帮助信息".into(),
        Msg::CliHelpMcpCommand => "可执行文件及参数".into(),

        // ── /usage modal ──
        Msg::ProviderInitFailed { detail } =>
            format!("模型初始化失败：{detail}").into(),
        Msg::ProviderInitSourceBuild =>
            "当前为源码构建，无法使用 JeikCode 免费网关。请用 /provider 配置一个自带 api_key \
             的模型（如 DeepSeek 官方 / GLM / OpenAI），或改用官方发布版。".into(),
        Msg::GatewayAuthUnavailable { base_url } =>
            format!(
                "provider base_url「{base_url}」是 JeikCode 网关，当前构建无法对其鉴权。请使用官方版本，\
                 或将该 provider 指向带 api_key 的标准 OpenAI 兼容端点。"
            ).into(),
        Msg::StreamStalled => "按 esc 可取消".into(),
        Msg::ConhostScrollHint =>
            "提示：经典 Windows 控制台功能受限——任务执行中无法上滚查看历史，字符与吉祥物也会降级显示。\
             换用 \x1b[1;96mWindows Terminal\x1b[0m 体验更佳。"
                .into(),
        Msg::ServeNoTokenSecurityWarning =>
            "【严重安全警告】检测到你未配置访问令牌 (Token)！\n如果你当前未设置对应防火墙，请向 JeikCode 的 AI 询问让其帮忙设立防火墙和白名单 IP，否则你的服务器很容易被黑客入侵！".into(),
        Msg::AgentRetryEmpty { attempt, max, wait } => if wait > 0 {
            format!("模型返回空响应，{wait} 秒后重试({attempt}/{max})...")
        } else {
            format!("模型返回空响应，正在重试({attempt}/{max})...")
        }.into(),
        Msg::AgentRetryThinking { attempt, max, wait } => if wait > 0 {
            format!("模型只返回了思考，{wait} 秒后重试({attempt}/{max})...")
        } else {
            format!("模型只返回了思考，正在重试({attempt}/{max})...")
        }.into(),
        Msg::AgentRetryMalformed { attempt, max, wait } => if wait > 0 {
            format!("响应格式异常，{wait} 秒后重试({attempt}/{max})...")
        } else {
            format!("响应格式异常，正在重试({attempt}/{max})...")
        }.into(),
        Msg::AgentRetryFirstToken { secs, attempt, max } =>
            format!("模型延迟高:{secs} 秒内无响应,正在重试({attempt}/{max})…").into(),
        Msg::AgentRetryApi { reason, wait, attempt, max } =>
            format!("API error {reason}，{wait} 秒后重试({attempt}/{max})...").into(),
        Msg::AgentOverWindow { estimate_k, window_k, buffer_k } =>
            format!(
                "请求约 {estimate_k}K tokens 已达上下文水位（窗口约 {window_k}K − 水位缓冲 \
                 {buffer_k}K）：请精简输入或换用更大窗口的模型。"
            ).into(),
        Msg::AgentContextOverflow { round, attempt } =>
            format!("第 {round} 轮上下文溢出（第 {attempt} 次尝试）；正在压缩并重试").into(),
        Msg::AgentReasoningCompatFallback =>
            "当前模型不兼容历史其他模型的思考记录，正在剥离不兼容思考块并自动重试".into(),
        Msg::AgentReasoningCompatRecovered =>
            "已为当前模型隔离不兼容的历史思考并恢复请求（原始思考记录仍完整保留）".into(),
        Msg::AgentStreamReconnecting { attempt, max } =>
            format!("流空闲超时 — 正在重连（{attempt}/{max}）").into(),
        Msg::AgentResponseTruncated => "响应被截断：finish_reason=length".into(),
        Msg::AgentUnsupportedSnapshot { version, supported } =>
            format!("不支持的快照版本 {version}（内核支持 {supported}）；以空会话启动").into(),
        Msg::AgentPreRequestNotAppendOnly { stored } =>
            format!(
                "pre_request 不是只追加：出站前缀与已存的 {stored} 条消息不一致 — 这会破坏本次请求的 \
                 provider 前缀缓存（pre_request hook 只能追加尾部提醒）"
            ).into(),
        Msg::AgentEchoLoopNudge => "你死循环了，请你重新思考你的动作。".into(),
        Msg::AgentEchoLoopWarning => "你死循环了，请你重新思考你的动作。若再重复相同工具和参数，本回合将停止。".into(),
        Msg::AgentModelHighLatencyTerminal { retries, secs } =>
            format!("模型延迟过高,请稍后再试(连续 {retries} 次在 {secs} 秒内未收到首token)").into(),
        Msg::AgentExhaustedMalformed { max } =>
            format!("模型连续 {max} 次返回无法解析的响应（上游偶发）。可直接重试，或稍后再试。").into(),
        Msg::AgentExhaustedThinkingOverWindowIntro { max } =>
            format!("模型连续 {max} 次只返回了思考、未给出正文或工具。如开头所述，本次请求已超过模型上下文窗口——请精简输入或 /compact 后重试。").into(),
        Msg::AgentExhaustedThinkingOverWindowSize { max, prompt_k, window_k } =>
            format!("模型连续 {max} 次只返回了思考、未给出正文或工具。当前请求约 {prompt_k}K tokens，已接近或超过模型上下文窗口（约 {window_k}K），很可能是请求过大所致。建议 /compact 或精简输入后重试。").into(),
        Msg::AgentExhaustedThinkingGeneric { max } =>
            format!("模型连续 {max} 次只返回了思考、未给出正文或工具。可直接重试，或稍后再试。").into(),
        Msg::AgentExhaustedEmptyOverWindowIntro { max } =>
            format!("模型连续 {max} 次返回空响应。如开头所述，本次请求已超过模型上下文窗口——请精简输入或 /compact 后重试。").into(),
        Msg::AgentExhaustedEmptyOverWindowSize { max, prompt_k, window_k } =>
            format!("模型连续 {max} 次返回空响应。当前请求约 {prompt_k}K tokens，已接近或超过模型上下文窗口（约 {window_k}K），很可能是请求过大所致。建议 /compact 或精简输入后重试。").into(),
        Msg::AgentExhaustedEmptyGeneric { max } =>
            format!("模型连续 {max} 次返回空响应（上游偶发，与上下文长度无关）。可直接重试，或稍后再试。").into(),
        Msg::AgentStatusRateLimited => "请求过于频繁或额度已用尽".into(),
        Msg::AgentStatusUpstreamUnavailable => "上游服务暂时不可用".into(),
        Msg::AgentStatusResponseTimeout => "模型响应超时".into(),
        Msg::AgentStatusConnectionFailed => "网络连接失败".into(),
        Msg::AgentStatusInsufficientBalance => "账户余额不足".into(),
        Msg::AgentStatusUnauthorized => "API key 未授权或已失效".into(),
        Msg::StreamReadRetryExhausted { attempts } =>
            format!("网络连接中断:远端关闭或重置了连接,自动重连 {attempts} 次后仍失败,可重试。").into(),
        Msg::StreamReadPartialResponse =>
            "响应中断:已保留可安全保存的部分回复,可继续。".into(),
        Msg::StreamReadInterrupted =>
            "网络连接中断:远端关闭或重置了连接,可重试。".into(),
        Msg::AgentAutoRetry { max } =>
            format!("连接中断,正在自动重连(最多 {max} 次),已保留当前输出…").into(),
        Msg::AgentRetryProgress { attempt, max } =>
            format!("连接中断,已保留当前输出,重试 {attempt}/{max} 次").into(),
        Msg::AgentRetryStallProgress { attempt, max, has_output } => if has_output {
            format!("流空闲超时，已保留当前输出，重试 {attempt}/{max} 次")
        } else {
            format!("流空闲超时，正在重试 {attempt}/{max} 次")
        }.into(),
        Msg::AgentRetryDropProgress { attempt, max, has_output } => if has_output {
            format!("网络连接中断，已保留当前输出，重试 {attempt}/{max} 次")
        } else {
            format!("网络连接中断，正在重试 {attempt}/{max} 次")
        }.into(),
        Msg::AgentRetryRecovered { attempts } =>
            format!("连接已恢复（重试 {attempts} 次后继续）").into(),
        Msg::AgentStreamTimeoutTerminal =>
            "自动重连后流响应仍超时，已终止本轮".into(),
        Msg::AgentRateLimitedWaiting { secs } =>
            format!("触发速率限制，{secs} 秒后自动重试…").into(),
        Msg::AgentRateLimitedPaused { detail } => if detail.trim().is_empty() {
            "达到速率限制额度，已暂停，请等待重置或切换模型后继续".into()
        } else {
            format!("达到速率限制已暂停：{detail}").into()
        },
        Msg::AgentStreamTimeoutPartialResponse =>
            "流在已产生部分回复后超时；已保留部分回复，可继续。".into(),
        Msg::StreamReadResetHint =>
            "此错误常见于公司网络或代理环境,请检查代理/VPN/防火墙设置后重试。".into(),
        Msg::StreamReadDetailsPrefix => "详情: ".into(),
        Msg::AgentEchoLoopNotice { final_warning } => if final_warning {
            "疑似复读死循环：检测到连续重复相同的输出与工具调用，已提示模型最后一次调整方向，否则将终止本轮。".into()
        } else {
            "疑似复读死循环：检测到连续重复相同的输出与工具调用，已提示模型调整方向。".into()
        },
        Msg::AgentEchoLoopTerminal { rounds } =>
            format!("已停止：模型连续 {rounds} 轮复读相同的推理、文本与工具调用模式").into(),
        Msg::AgentToolLoopWarning { threshold } =>
            format!("疑似工具调用循环：相同调用或只读批处理连续 {threshold} 次返回相同结果，已提示模型调整策略").into(),
        Msg::AgentToolLoopTerminal { threshold } =>
            format!("检测到工具调用死循环：相同调用或只读批处理连续 {threshold} 次返回相同结果，已在下次请求前停止").into(),
        Msg::AgentRepeatLoopTerminal { rounds } =>
            format!("已停止：模型连续 {rounds} 轮重复相同的工具调用模式").into(),
        Msg::AgentMaxRoundsReached { cap } =>
            format!("已达到最大轮次上限（{cap} 轮）；已停止调用工具并生成进度总结与后续建议。").into(),
        Msg::RemoteTlsEmptyDomain => "(未填写域名)".into(),
        Msg::RemoteTlsEmptyPath => "(未填写路径)".into(),
        Msg::RemoteTlsLogSelfSignedInit => "[01/04] 正在初始化局域网自签证书申请任务...".into(),
        Msg::RemoteTlsLogSelfSignedCa { ips } => format!("[02/04] 正在准备本地根 CA 与局域网 SAN 地址 ({ips})...").into(),
        Msg::RemoteTlsLogSelfSignedSaved => "[03/04] 已签发 ECDSA P-256 服务端证书并安全保存至 ~/.jeikcode/certs/self-signed/。".into(),
        Msg::RemoteTlsLogSelfSignedApply => "[04/04] 证书与私钥校验通过，正在热加载 HTTPS 监听...".into(),
        Msg::RemoteTlsLogAcmeInit => "[01/05] 正在初始化 Let's Encrypt 域名证书申请任务...".into(),
        Msg::RemoteTlsLogAcmeAccount { domain } => format!("[02/05] 正在获取 Let's Encrypt ACME 目录并注册免邮箱账户 ({domain})...").into(),
        Msg::RemoteTlsLogAcmePort80 => "[03/05] 已在 80 端口启动临时 HTTP-01 验证响应，等待 CA 回源校验...".into(),
        Msg::RemoteTlsLogAcmePort80Fallback { port, err } => format!("[03/05] 提示：未能独占绑定 80 端口（{err}）；若已由反向代理转发到本机 {port} 端口仍可完成校验...").into(),
        Msg::RemoteTlsLogAcmeTrigger => "[03/05] 已注册 HTTP-01 验证令牌并通知 Let's Encrypt 开始校验...".into(),
        Msg::RemoteTlsLogAcmeCsr { domain } => format!("[04/05] 域名验证通过，正在向 Let's Encrypt 提交 CSR 并下载受信任证书 ({domain})...").into(),
        Msg::RemoteTlsLogAcmeApply => "[05/05] 证书校验通过并已保存至 ~/.jeikcode/certs/acme/，正在自动应用 HTTPS 监听...".into(),
        Msg::RemoteTlsLogCustomInit => "[01/03] 正在初始化本地自定义证书解析任务...".into(),
        Msg::RemoteTlsLogCustomRead { cert, key } => format!("[02/03] 正在读取并校验 PEM 证书 ({cert}) 与私钥 ({key})...").into(),
        Msg::RemoteTlsLogCustomApply { hosts } => format!("[03/03] 证书校验通过（包含主机：{hosts}），正在热加载 HTTPS 监听...").into(),
        Msg::RemoteTlsLogSucceeded => "[OK] 证书申请并校验成功，已持久化生效。".into(),
        Msg::RemoteTlsLogStopped => "[STOP] 用户已手动停止当前证书申请任务。".into(),
        Msg::RemoteTlsLogRestartInterrupted => "[STOP] 检测到服务重启，上次证书申请未完成，请点击重试。".into(),
        Msg::RemoteTlsLogErrorLine { detail } => format!("[ERR] {detail}").into(),
        Msg::RemoteTlsErrRestartInterrupted => "检测到服务重启，上次证书申请已中断，请点击重试。".into(),
        Msg::RemoteTlsErrStopped => "证书申请已停止，可修改配置或点击重试。".into(),
        Msg::RemoteTlsErrNoIps => "未检测到可用监听 IP 地址，无法签发局域网自签证书。".into(),
        Msg::RemoteTlsErrCancelled => "已取消".into(),
        Msg::RemoteTlsErrCustomPathsMissing => "请填写完整的证书文件与私钥文件路径，解析本地证书后将显示访问链接。".into(),
        Msg::RemoteTlsErrCustomNoHosts => "证书未包含任何 SAN 域名/IP 或 CN 主机名，无法确定可访问链接。".into(),
        Msg::RemoteTlsErrInvalidDomain => "请输入有效的公网域名（例如 ai.example.com），不能填写 IP 地址或空值。".into(),
        Msg::RemoteTlsErrAcmeTimeout { domain } => format!("等待域名 {domain} HTTP-01 验证超时，请确认域名已解析到本机公网 IP 且 80 端口公网可达。").into(),
        Msg::RemoteTlsErrAcmeFailed { domain } => format!("域名 {domain} ACME 验证失败，请检查 DNS 解析与 80 端口连通性后重试。").into(),
        Msg::RemoteTlsErrSavedVerify { detail } => format!("已保存的证书校验失败：{detail}").into(),
        Msg::RemoteTlsErrReadFile { path, detail } => format!("读取文件 {path} 失败：{detail}").into(),
        Msg::RemoteTlsErrPemInvalid { detail } => format!("证书或私钥 PEM 无效：{detail}").into(),
        Msg::RemoteTlsErrAcmeRequest { detail } => format!("ACME 请求异常：{detail}").into(),
        Msg::RemoteTlsErrNeedSelfSigned => "尚未生成局域网自签证书，请点击「应用」生成。".into(),
        Msg::RemoteTlsErrMissingSelfSignedKey => "未找到局域网自签私钥文件。".into(),
        Msg::RemoteTlsErrNoDomainConfigured => "尚未配置自有域名。".into(),
        Msg::RemoteTlsErrNoAcmeCert { domain } => format!("域名 {domain} 尚未签发 Let's Encrypt 证书，请点击「应用」申请。").into(),
        Msg::RemoteTlsErrMissingAcmeKey { domain } => format!("未找到域名 {domain} 的私钥文件。").into(),
        Msg::StatusBgTasksBadge { count } => format!("{count} 个后台任务").into(),
        Msg::BgTaskPromotedBadge { id } => format!("[已转后台托管 {id}]").into(),
        Msg::BgTaskDetachedBadge { id } => format!("[常驻后台 {id}]").into(),
        Msg::BgTaskHandoffBadge { id } => format!("[已交给用户 {id}]").into(),
        Msg::SysEventTaskCompleted => "后台任务已完成".into(),
        Msg::SysEventTaskFailed => "后台任务执行失败".into(),
        Msg::SysEventUserTerminated => "任务已被手动终止".into(),
        Msg::SysEventExternalKilled => "后台进程被外部终止".into(),
        Msg::SysEventHardTimeout => "任务超时并强制终止".into(),
        Msg::SysEventHardTimeoutWarning => "任务即将达到超时上限".into(),
        Msg::SysEventDaemonRestarted => "服务重启前未完成任务说明".into(),
        Msg::SysEventProgressPulse => "后台定时进度巡检".into(),
        Msg::SysEventTaskUpdate => "后台任务更新".into(),
        Msg::TasksPanelHeader { foreground, background } => format!("进程 · 前台 {foreground} · 后台 {background}").into(),
        Msg::TasksPanelMore { count } => format!("… 还有 {count} 项 · /tasks 查看进程列表").into(),
        Msg::CmdDescTasks => "后台任务".into(),
        Msg::CmdDescProcess => "打开关键细节过程查看器".into(),
        Msg::TasksModalTitle => "进程列表".into(),
        Msg::TasksModalEmpty => "暂无运行中的后台任务".into(),
        Msg::TasksModalHint => "↑/↓ 选择 · Enter 日志 · t 接管终端 · k 终止 · Esc 关闭".into(),
        Msg::TasksLogTitle { id } => format!("任务日志 · {id}").into(),
        Msg::TasksLogHint => "↑/↓ 滚动 · PgUp/PgDn 翻页 · Esc 返回".into(),
        Msg::TasksLogMissing => "日志文件不可用".into(),
        Msg::TasksAttachTitle { id } => format!("任务接管 · {id}").into(),
        Msg::TasksAttachHint => "Enter 发送 · Esc 返回（进程继续运行）".into(),
        Msg::TasksAttachUnavailable => "仅运行中的 PTY 任务支持终端输入".into(),
        Msg::TasksPtyAgentControlled => "Agent 正在接管此终端，需等待 Agent 交接输入".into(),
        Msg::TasksAttachInputLabel => "输入".into(),
        Msg::Sleeping => "休眠中".into(),
        Msg::TasksPtyWaitingBadge => "等你输入".into(),
        Msg::TasksPtyWaitingHint { count } => {
            format!("{count} 个终端等待输入 · Ctrl+G").into()
        }
        Msg::TasksPtyTabHint => {
            "Tab/Shift+Tab 切换终端 · Enter 发送 · Shift+Enter 换行 · Ctrl+Enter/F2 交还 Agent · Ctrl+C 发送中断 · Ctrl+H 显隐 · Esc 返回".into()
        }
        Msg::TasksPtyLockedHint => "Tab/Shift+Tab 切换终端 · Esc/Ctrl+G 返回".into(),
        Msg::TasksPtyOwnerChanged => "输入控制权已交回 AI，未发送；按 Esc 返回。".into(),
        Msg::TasksPtyExited => "终端进程已退出。".into(),
        Msg::TasksPtyMaskOn => "掩码".into(),
        Msg::TasksPtyMaskOff => "明文".into(),
        Msg::TasksKillHint { id } => format!("再按一次 k 终止 {id}").into(),
        Msg::TasksKilled { id } => format!("已终止 {id}").into(),
        Msg::TasksKilling { id } => format!("已向 {id} 发送终止信号").into(),
        Msg::TasksKillFailed { id } => format!("终止 {id} 失败").into(),
        Msg::ProcessModalTitle => "过程查看器".into(),
        Msg::ProcessModalEmpty => "暂无过程详情".into(),
        Msg::ProcessModalHint => "↑/↓ 选择 · Enter/空格 折叠展开 · PgUp/PgDn 滚动内容 · Esc 关闭".into(),
        Msg::ProcessKindThinking => "思考".into(),
        Msg::ProcessKindTool => "工具".into(),
        Msg::ProcessKindEvent => "任务事件".into(),
        Msg::TaskKindPromoted => "前台".into(),
        Msg::TaskKindDetached => "后台".into(),
        Msg::TaskKindHandoff => "用户接管".into(),
        Msg::SystemEventOwnerUser => "用户".into(),
        Msg::SystemEventOwnerAgent => "Agent".into(),
        Msg::SystemEventReason { detail } => format!("原因：{detail}").into(),
        Msg::CacheEstimateMarker => "预估".into(),
        Msg::CmdDescTokens => "上下文用量".into(),
        Msg::TokensModalTitle => "Token 与上下文用量".into(),
        Msg::TokensModalHint => "↑/↓ 滚动 · PgUp/PgDn 翻页 · Esc 关闭".into(),
    }
}
