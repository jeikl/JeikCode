use super::messages::{CompactFoldReason, Msg};
use std::borrow::Cow;

pub(super) fn en(msg: Msg<'_>) -> Cow<'static, str> {
    match msg {
        Msg::SessionShared => "Current session shared (live sync with the browser)".into(),
        Msg::SessionModelRequired => "No model configured: use /model or /provider to add a provider and model before chatting.".into(),
        Msg::ConfigSyncIntroduction => "\n🔍 Default configuration changes detected (custom models, default model selections and tiers are protected):\n   MCP / skills items are unchecked by default (usually custom connections); select them with Space to overwrite.\n   Files or directories to overwrite (↑/↓ navigate, [Space] select/deselect, [d] view diff, [a] select all, [Enter] update, [ESC] skip):\n".into(),
        Msg::ConfigSyncStatus { change, description } => {
            let status = match change {
                super::ConfigSyncChange::New => " (new file)",
                super::ConfigSyncChange::Modified => " (updated/modified)",
                super::ConfigSyncChange::Obsolete => " (obsolete/cleanup recommended)",
            };
            format!("{description}{status}").into()
        },
        Msg::ConfigSyncSourceTarget { change, source, target } => match change {
            super::ConfigSyncChange::New => format!("Source: {source} -> Target (create): {target}").into(),
            super::ConfigSyncChange::Modified => format!("Source: {source} -> Target (overwrite): {target}").into(),
            super::ConfigSyncChange::Obsolete => format!("Target (remove/migrate): {target}").into(),
        },
        Msg::ConfigSyncUnchanged { skipped } => if skipped {
            "⏩ Skipped default configuration updates with [ESC]; local configuration is unchanged.".into()
        } else {
            "ℹ️ No updates selected; configuration is unchanged.".into()
        },
        Msg::ServerNoServices => "No JeikCode host services are installed.".into(),
        Msg::ServerServiceTableHeader => "ID   Service name                   Port   Status     Platform   Path".into(),
        Msg::WelcomeBannerLine1 =>
            "Welcome to JeikCode. Pick an option to get started:".into(),
        Msg::WelcomeBannerLine2 =>
            "(↑↓ to navigate, Enter to confirm, Esc to skip)".into(),
        Msg::WelcomeOptionConfigureManually => "Configure manually".into(),
        Msg::WelcomeOptionConfigureManuallyHint => "API key".into(),
        Msg::WelcomeOptionSkip => "Skip for now".into(),
        Msg::WelcomeOptionSkipHint => "explore first".into(),


        Msg::ErrUnsupportedLocale { input } =>
            format!("unsupported locale: {input}").into(),

        // ── Status bar ──
        Msg::StatusNoProvider =>
            "no provider · /provider to configure".into(),
        Msg::StatusRuntimeUnavailable =>
            "runtime unavailable · restart or inspect the error above".into(),
        Msg::StatusOfficialBuildRequired =>
            "JeikCode gateway signing is not available in this build — use /provider".into(),
        Msg::StatusUpgradeHint { version } =>
            format!("↑ {version} available · /upgrade").into(),
        Msg::StatusUpgradeHintPm { version } =>
            format!("↑ {version} available · brew upgrade jeikcode").into(),
        Msg::StatusModelNotConfigured =>
            "(not configured)".into(),
        Msg::StatusClipboardImageHint =>
            "Image in clipboard · alt+v / ctrl+alt+v to paste".into(),
        Msg::StatusClipboardImageHintSlash =>
            "Image in clipboard · alt+v / ctrl+alt+v / /paste".into(),
        Msg::StatusWebuiHint =>
            "Tips: Use /webui to open JeikCode in your browser".into(),

        // ── /status command body ──
        Msg::StatusBody { model, dir, config } =>
            format!(
                "  Model:  {}\n  Dir:    {}\n  Config: {}\n",
                model, dir, config,
            ).into(),
        Msg::StatusInstructionFilesHeader =>
            "  Instruction files:\n".into(),
        Msg::StatusInstructionScopeGlobal => "User global".into(),
        Msg::StatusInstructionScopeProject => "Project shared".into(),
        Msg::StatusInstructionPresent { path, label, scope } =>
            format!("    ✓ {scope} ({label}): {path}\n").into(),
        Msg::StatusInstructionMissing { path, label, scope } =>
            format!("    × {scope} ({label}): {path} — not found\n").into(),
        Msg::StatusMemoryFilesHeader => "  Memory files:\n".into(),
        Msg::StatusMemoryScopeGlobal => "User global".into(),
        Msg::StatusMemoryScopeProject => "Project memory".into(),
        Msg::StatusMemoryPresent { path, scope } =>
            format!("    ✓ {scope}: {path}\n").into(),
        Msg::StatusMemoryMissing { path, scope } =>
            format!("    × {scope}: {path} — not found\n").into(),

        // ── Help ──
        Msg::HelpAvailableCommands =>
            "  Available commands:\n".into(),
        Msg::KeybindingsHelp => r#"  Keyboard shortcuts

  ── Input ──
    Enter                            Send message
    \ then Enter                     Insert newline (works in every terminal)
    Shift / Alt / Ctrl+Enter         Insert newline *
    Ctrl+J                           Insert newline *
    /                                Open slash command menu
    Tab                              Accept slash-command or file completion
    Backspace / Ctrl+H               Delete previous char
    Delete / Ctrl+?                  Delete next char
    Ctrl+W                           Delete word backward
    Ctrl+U                           Clear current line
    Ctrl+K                           Delete to end of line
    Ctrl+A / Home                    Jump to line start
    Ctrl+E / End                     Jump to line end
    Left / Right                     Move cursor

  ── History ──
    Up / Down                        Previous / next input
    Ctrl+R                           Reverse-search; press again for older match
    Right                            Accept next-prompt suggestion (does not send)

  ── Mode and model ──
    Tab / Shift+Tab                  Without a menu, cycle next / previous mode
    F2 / Shift+F2                    Next / previous model (Mac: Fn+F2 / Fn+Shift+F2)
    Ctrl+T                           Cycle reasoning_effort

  ── Browse output ──
    Shift+Up / Shift+Down            Scroll up / down one line
    PageUp / PageDown                Scroll up / down 10 lines
    Alt+Up / Alt+Down                Jump to previous / next message
    Ctrl+Up / Ctrl+Down              Jump to previous / next user message
    Home / End                       With empty input, jump to top / bottom
    Mouse wheel                      Scroll the chat area
    Mouse drag                       Select text
    Shift+mouse drag                 Use the terminal's native selection
    Ctrl+Shift+C                     Copy the JeikCode selection

  ── Control flow ──
    Esc                              Clear input / close modal / cancel action
    Esc Esc                          Undo previous turn when idle with empty input
    Ctrl+C                           Cancel action; press again while idle to exit
    Ctrl+O                           Toggle tool real-time output
    Ctrl+V / Ctrl+Alt+V              Paste text or image **

  ── Slash menu / modal navigation ──
    Up / Down                        Move selection
    Enter                            Confirm
    Esc                              Cancel / close modal
    Tab                              Insert highlighted slash command
    1..9                             Pick an approval / question option
    y / a / n                        Approval: allow once / always / deny

  * Modified Enter requires a terminal that disambiguates modifiers.
     Known-supported: Kitty / WezTerm / iTerm2 (with Report Modifiers
     enabled) / Windows Terminal / Ghostty / Warp. Other terminals
     (macOS Apple Terminal, default xterm, GNOME Terminal, VS Code's
     integrated terminal) collapse Shift+Enter into plain Enter —
     use \ + Enter instead.
  ** Ctrl+Alt+V is the fallback when the terminal intercepts Ctrl+V;
     Ctrl+Shift+V remains the terminal's plain-text paste shortcut.

  Tip: run /help for the full slash command list.
"#.into(),

        // ── Provider wizard ──
        Msg::ProviderWizardHeader =>
            "  Manage providers: add, edit, delete, or set the global default. Press Esc to cancel.\n".into(),
        Msg::ProviderWizardCancelled =>
            "(cancelled)".into(),
        Msg::ProviderMenuAdd => "Add".into(),
        Msg::ProviderMenuAddDesc => "Create a provider configuration".into(),
        Msg::ProviderMenuEdit => "Edit".into(),
        Msg::ProviderMenuEditDesc => "Modify an existing provider configuration".into(),
        Msg::ProviderMenuDelete => "Delete".into(),
        Msg::ProviderMenuDeleteDesc => "Delete an existing provider configuration".into(),
        Msg::ProviderMenuSetDefault => "Set global default".into(),
        Msg::ProviderMenuSetDefaultDesc =>
            "Set the default provider and switch this session".into(),
        Msg::ProviderImportPrompt =>
            "Paste a template to auto-detect (curl / JSON / TOML), or Enter to fill manually:".into(),
        Msg::ProviderImportParsed { base_url, type_name, model } =>
            format!("Detected: {base_url} · {type_name} · {model}").into(),
        Msg::ProviderImportFailed =>
            "Not recognized as a template. Paste curl / JSON / TOML, or Enter to fill manually.".into(),
        Msg::ProviderNoProviders =>
            "No providers configured yet.".into(),
        Msg::ProviderDeleteConfirm { name } =>
            format!("Delete \"{name}\"? [y/N]").into(),
        Msg::ProviderDeleted { name } =>
            format!("Deleted \"{name}\".").into(),
        Msg::ProviderDeleteKept => "(kept)".into(),
        Msg::ProviderDefaultSet { name } =>
            format!("Default set to {name}.").into(),
        Msg::ProviderAdded { name } =>
            format!("Added provider \"{name}\". Opened its model list; press Ctrl+A to add a model.").into(),
        Msg::ProviderUpdated { name } =>
            format!("Updated \"{name}\".").into(),
        Msg::ProviderStepName => "Provider name?".into(),
        Msg::ProviderStepType => {
            "Type? (chat-completions / responses / anthropic / gemini)".into()
        }
        Msg::ProviderStepTypeWithHint { current } => format!(
            "Type? [{current}] (chat-completions / responses / anthropic / gemini, blank to keep)"
        )
        .into(),
        Msg::ProviderStepBaseUrl =>
            "Base URL? (e.g. https://api.deepseek.com/v1)".into(),
        Msg::ProviderStepBaseUrlWithHint { current } =>
            format!("Base URL? [{current}] (blank to keep)").into(),
        Msg::ProviderDefaultHint => "provider default".into(),
        Msg::ProviderStepApiKey =>
            "API key? (blank to leave unset)".into(),
        Msg::ProviderStepApiKeyWithHint { hint } =>
            format!("API key? [{hint}]").into(),
        Msg::ProviderStepApiKeySet => "set — blank to keep".into(),
        Msg::ProviderStepApiKeyUnset => "unset".into(),
        Msg::ProviderStepModel => "Model?".into(),
        Msg::ProviderStepModelWithHint { current } =>
            format!("Model? [{current}] (blank to keep)").into(),
        Msg::ProviderStepContextWindow { default } =>
            format!("Context window? [{default}] tokens (blank to use default; e.g. 128000 / 256000 / 512000 / 1000000, or 128k / 1m)").into(),
        Msg::ProviderStepContextWindowWithHint { current } =>
            format!("Context window? [{current}] tokens (blank to keep; e.g. 128000 / 256000 / 512000 / 1000000, or 128k / 1m)").into(),
        Msg::ProviderContextWindowInvalid =>
            "Context window must be a positive number of tokens, e.g. 128000 or 128k.".into(),
        Msg::ProviderStepPricing =>
            "Pricing USD per 1M tokens? input,output,cached-input (blank = unknown/keep; `clear` removes; e.g. 2.5,10,0.25; free = 0,0,0)".into(),
        Msg::ProviderStepPricingWithHint { current } =>
            format!("Pricing USD per 1M tokens? [{current}] (blank to keep; `clear` removes)").into(),
        Msg::ProviderPricingInvalid =>
            "Pricing must be three finite non-negative numbers: input,output,cached-input.".into(),
        Msg::ProviderNameEmpty => "Name cannot be empty.".into(),
        Msg::ProviderBaseUrlEmpty => "Base URL cannot be empty.".into(),
        Msg::ProviderUnknownType => {
            "Unknown type. Choose chat-completions / responses / anthropic / gemini.".into()
        }
        Msg::ProviderUnknownTypeEdit => {
            "Unknown type. Choose chat-completions / responses / anthropic / gemini or leave blank."
                .into()
        }
        Msg::ProviderModelEmpty => "Model cannot be empty.".into(),
        Msg::ProviderEditKeep => "(keep)".into(),
        Msg::ProviderTypeInferred { type_name } =>
            format!("Detected type: {type_name}").into(),
        Msg::ProviderStepNameDefault { default } =>
            format!("Provider name? [{default}] (blank to use this)").into(),
        Msg::ProviderStepProgress { current, total } =>
            format!("({current}/{total})").into(),

        // ── Provider panel ──
        Msg::ProviderPanelTabAccounts => "Providers".into(),
        Msg::ProviderPanelTabModels => "Models".into(),
        Msg::ProviderPanelEmptyAccounts =>
            "(No providers yet — press Ctrl+A to add one)".into(),
        Msg::ProviderPanelTabEndpoints => "Endpoints".into(),
        Msg::ProviderPanelAddEndpointRow => "+ Add endpoint".into(),
        Msg::ProviderPanelEndpointsHint => "Enter default · Ctrl+A add · Ctrl+E edit · Ctrl+Dx2 delete · Tab · Esc".into(),
        Msg::ProviderPanelFilteredEndpointsHint { account } =>
            format!("[{account}] · Enter default · Ctrl+A add · Ctrl+E edit · Ctrl+Dx2 delete · Tab all · Esc").into(),
        Msg::ProviderPanelAddEndpointTitle => "[Add endpoint]".into(),
        Msg::ProviderPanelEditEndpointTitle { id } =>
            format!("[Edit endpoint {id}]").into(),
        Msg::ProviderPanelEndpointFormHint => "Space toggle · Ctrl+S save · Esc back".into(),
        Msg::ProviderPanelEndpointSaved => "Endpoint saved.".into(),
        Msg::ProviderPanelNoMatchingAccounts => "(No matching providers)".into(),
        Msg::ProviderPanelEmptyModels =>
            "(No models yet — press Ctrl+A to add one; fetches upstream /models)".into(),
        Msg::ProviderPanelNoMatchingModels => "(No matching models)".into(),
        Msg::ProviderPanelLegacyBadge => "legacy".into(),
        Msg::ProviderPanelDefaultBadge => "default".into(),
        Msg::ProviderPanelModelCount { count } =>
            format!("{count} model{}", if count == 1 { "" } else { "s" }).into(),
        Msg::ProviderPanelAddModelRow => "+ Add model".into(),
        Msg::ProviderPanelAddProviderRow => "+ Add custom provider".into(),
        Msg::ProviderPanelCustomProvider => "Custom provider".into(),
        Msg::ProviderPanelAccountsHint =>
            "Ctrl+A add · Enter/Ctrl+E edit · Ctrl+Dx2 delete · Tab · Esc".into(),
        Msg::ProviderPanelModelsHint =>
            "Enter default · Ctrl+A add · Ctrl+E edit · Ctrl+Dx2 delete · Tab · Esc".into(),
        Msg::ProviderPanelFilteredModelsHint { account } =>
            format!("[{account}] · Enter default · Ctrl+A add · Ctrl+E edit · Ctrl+Dx2 delete · Tab all · Esc").into(),
        Msg::ProviderPanelModelSaved { model } => format!("Saved model \"{model}\".").into(),
        Msg::ProviderPanelImageDirectWhileVlSet => {
            "Images go to this model; turn off image input to use VL.".into()
        }
        Msg::ProviderPanelAddTitle => "[Add provider]".into(),
        Msg::ProviderPanelEditAccountTitle { account } =>
            format!("[Edit provider {account}]").into(),
        Msg::ProviderPanelAddModelTitle => "[Add model]".into(),
        Msg::ProviderPanelEditModelTitle => "[Edit model]".into(),
        Msg::ProviderPanelFieldVendor => "Provider".into(),
        Msg::ProviderPanelFieldProvider => "Provider".into(),
        Msg::ProviderPanelFieldAccount => "Provider".into(),
        Msg::ProviderPanelFieldEndpoint => "Endpoint".into(),
        Msg::ProviderPanelFieldEndpoints { count } => format!("Endpoints ({count})").into(),
        Msg::ProviderPanelEndpointCount { count } => format!("{count} endpoint{}", if count == 1 { "" } else { "s" }).into(),
        Msg::ProviderPanelEndpointFullUrl => "Custom".into(),
        Msg::ProviderPanelSaveButton => "Save".into(),
        Msg::ProviderPanelFieldName => "Name".into(),
        Msg::ProviderPanelFieldProtocol => "Protocol".into(),
        Msg::ProviderPanelRequired => "(required)".into(),
        Msg::ProviderPanelLocked => "(locked)".into(),
        Msg::ProviderPanelFieldBaseUrl => "Base URL".into(),
        Msg::ProviderPanelFieldApiKey => "API key".into(),
        Msg::ProviderPanelFieldModel => "Model".into(),
        Msg::ProviderPanelFieldWindow => "Context window".into(),
        Msg::ProviderPanelFieldMaxTokens => "Max output".into(),
        Msg::ProviderPanelRecommended => "Recommended".into(),
        Msg::ProviderPanelCapabilitySourceVendorList => "vendor list".into(),
        Msg::ProviderPanelCapabilitySourceModelsDev => "models.dev consensus".into(),
        Msg::ProviderPanelCapabilitySourceNameInference => "name inference".into(),
        Msg::ProviderPanelCapabilitySourceUnknown => "not detected".into(),
        Msg::ProviderPanelFieldSupportsVision => "Image input".into(),
        Msg::ProviderPanelVisionYes => "Yes [✓]".into(),
        Msg::ProviderPanelVisionNo => "No [ ]".into(),
        Msg::ProviderPanelFieldSupportsVideo => "Support video input?".into(),
        Msg::ProviderPanelFieldSupportsAudio => "Support audio input?".into(),
        Msg::ProviderPanelFieldSupportsRichMedia => "Support document and rich media input?".into(),
        Msg::ProviderPanelFieldReasoningModel => "Reasoning model".into(),
        Msg::ProviderPanelFieldReasoningHistory => "Reasoning history".into(),
        Msg::ProviderPanelReasoningYes => "Yes [✓]".into(),
        Msg::ProviderPanelReasoningNo => "No [ ]".into(),
        Msg::ProviderPanelFieldMakeDefault => "Set as default".into(),
        Msg::ProviderPanelSwitchHint => "".into(),
        Msg::ProviderPanelSearchHint => "Enter".into(),
        Msg::ProviderPanelPickProviderTitle => "Select provider".into(),
        Msg::ProviderPanelPickAccountTitle => "Select provider".into(),
        Msg::ProviderPanelPickEndpointTitle => "Select endpoint".into(),
        Msg::ProviderPanelSelectHint => "Enter confirm · Esc back".into(),
        Msg::ProviderPanelEnterSearch => "Enter search".into(),
        Msg::ProviderPanelNoMatches => "No matching options".into(),
        Msg::ProviderPanelEnvHint { env } => format!("blank uses ${env}").into(),
        Msg::ProviderPanelDefaultValue => "auto-recommended".into(),
        Msg::ProviderPanelKeepOriginal => "blank keeps current value".into(),
        Msg::ProviderPanelProviderFormHint => "Space toggle · Esc back".into(),
        Msg::ProviderPanelAccountFormHint => "Esc back".into(),
        Msg::ProviderPanelAddAccountHint => "Space toggle · Ctrl+N add · Ctrl+D remove · Ctrl+S save · Esc back".into(),
        Msg::ProviderPanelEditAccountLockedHint => "Space toggle · Ctrl+S save · Esc back".into(),
        Msg::ProviderPanelEditAccountHint => "Space toggle · Ctrl+N add · Ctrl+D remove · Ctrl+S save · Esc back".into(),
        Msg::ProviderPanelAccountNeedsKeyHint => "(provider not yet configured)".into(),
        Msg::ProviderPanelModelFormHint => "Space toggle · Ctrl+S save · Esc back".into(),
        Msg::ProviderPanelModelPlaceholder => "—".into(),
        Msg::ProviderPanelUpstreamListLabel => "Upstream models".into(),
        Msg::ProviderPanelUpstreamPickHint => "Tab/Enter".into(),
        Msg::ProviderPanelUpstreamLoading => "loading…".into(),
        Msg::ProviderPanelUpstreamLoaded { n } =>
            format!("{n} models").into(),
        Msg::ProviderPanelUpstreamEmpty =>
            "Upstream catalog empty — type a model id".into(),
        Msg::ProviderPanelUpstreamFailed { error } =>
            format!("Upstream list failed ({error}) — type a model id").into(),
        Msg::ProviderPanelUpstreamNoUrl =>
            "No upstream URL — type a model id".into(),
        // ── Model picker ──
        Msg::ModelPickerTitle => "Select model".into(),
        Msg::ModelPickerSearchPlaceholder => "Search model, provider, or type…".into(),
        Msg::ModelsManagerTitle => "Manage models".into(),
        Msg::ModelsManagerHint => "Enter edit · Ctrl+A add · Ctrl+D delete · Esc back".into(),
        Msg::ModelsAddNewRow => "+ Add new model".into(),
        Msg::ModelsDeleteConfirmTitle => "Delete model".into(),
        Msg::ModelsDeleteConfirmBody { provider, model } =>
            format!("Delete {provider} · {model}?").into(),
        Msg::ModelsDeleteConfirmYes => "Delete".into(),
        Msg::ModelsDeleteConfirmNo => "Cancel".into(),
        Msg::ModelPickerNoModelsConfigured =>
            "(no models configured — use /provider to add)".into(),
        Msg::ModelPickerNoModelsMatch => "(no models match)".into(),
        Msg::ModelPickerNoModelsMatchQuery { query } =>
            format!("(no models match \"{query}\" — Backspace to clear)").into(),
        Msg::ModelSwitched { provider, model } =>
            format!("  Switched to {provider} · {model} for this session\n").into(),
        Msg::ModelSwitchedAndDefault { provider, model } =>
            format!("  Switched to {provider} · {model}; set as default for new sessions\n").into(),

        // ── Session picker ──
        Msg::SessionLoadFailed { error } =>
            format!("load session failed: {error}").into(),
        Msg::SessionResumedLabel { name } =>
            format!("resumed: {name}").into(),
        Msg::SessionBusyForked { source_id, fork_id } =>
            format!(
                "The latest session ({source_id}) is active in another window. \
                 Created an independent fork ({fork_id}) from its last committed state."
            ).into(),

        // ── Todo panel ──
        Msg::TodoPanelTitle => "Todos".into(),
        Msg::TodoPanelCompleted { n } => format!("{n} completed").into(),
        Msg::TodoPanelMore { n } => format!("+{n} more…").into(),

        // ── Approval panel ──
        Msg::ApprovalAllowOnce => "Allow once".into(),
        Msg::ApprovalAlwaysAllow { tool } => format!("Always allow {tool} (this session)").into(),
        Msg::ApprovalAlwaysAllowFolder => {
            "Always allow writes to this folder (this session)".into()
        }
        Msg::ApprovalAlwaysAllowCommand => "Always allow this command (this session)".into(),
        Msg::ApprovalDeny => "Deny".into(),
        Msg::ApprovalHint => "↑↓ select · Enter confirm · Esc cancel".into(),
        Msg::ApprovalHeader { tool, detail } => {
            if detail.is_empty() {
                format!("Allow {tool}?").into()
            } else {
                format!("Allow {tool}({detail})?").into()
            }
        }
        Msg::ToolDenied => "denied".into(),

        Msg::CmdSwitchedAutoMode => "  Switched to auto mode (all tools auto-approved).\n".into(),
        Msg::CmdSwitchedAcceptEditsMode => {
            "  Switched to accept-edits mode (file edits auto-approved; bash still prompts).\n".into()
        }

        Msg::SessionTimeJustNow => "just now".into(),
        Msg::SessionTimeMinAgo { n } => format!("{n}m ago").into(),
        Msg::SessionTimeHourAgo { n } => format!("{n}h ago").into(),
        Msg::SessionTimeDayAgo { n } => format!("{n}d ago").into(),
        Msg::SessionMsgCount { count } =>
            format!("{count} msgs").into(),
        Msg::SessionNameEmpty =>
            "Session name cannot be empty".into(),
        Msg::SessionNameTooLong { max } =>
            format!("Session name too long (max {max} characters)").into(),
        Msg::SessionNameControlChars =>
            "Session name cannot contain control characters".into(),
        Msg::SessionListFailed { error } =>
            format!("list sessions failed: {error}").into(),
        Msg::SessionRenamed { old, new } =>
            format!("  Renamed: '{old}' -> '{new}'").into(),
        Msg::SessionSaveFailed { error } =>
            format!("Failed to save session: {error}. The name was not persisted.").into(),
        Msg::SessionNoneSelected =>
            "No session selected".into(),
        Msg::SessionPickerHint =>
            "↑↓ move · Enter open · Ctrl+D×2 delete · Type to search · Esc cancel".into(),
        Msg::SessionPickerTitle { n, total, project } =>
            format!("Resume session ({n}/{total} · {project})").into(),
        Msg::SessionPickerTitleBare =>
            "Resume session".into(),
        Msg::SessionPickerEmptyProject =>
            "(no sessions in this project yet)".into(),
        Msg::SessionPickerEmptyFilter =>
            "(no sessions match)".into(),
        Msg::SessionPickerEmptyFilterQuery { query } =>
            format!("(no sessions match \"{query}\" — Backspace to clear)").into(),
        Msg::SessionDeleted { name } =>
            format!("\"{name}\" deleted").into(),
        Msg::SessionDeleteConfirm { name } =>
            format!("Press Ctrl+D again to delete \"{name}\"").into(),
        Msg::SessionDeleteFailed { error } =>
            format!("Failed to delete session: {error}").into(),
        Msg::SessionRenameEditing { buffer } =>
            format!("> {buffer}_  [Enter: confirm, Esc: cancel]").into(),
        Msg::SessionBranch => "branch".into(),

        // ── Dir picker ──
        Msg::DirPickerTitle { n, total } =>
            format!("Change working directory ({n}/{total})").into(),
        Msg::DirPickerHint =>
            "↑↓ move · Tab complete · Enter open · Type to search/path · Esc cancel".into(),
        Msg::DirPickerEmptyPath { query } =>
            format!("No saved project matches \"{query}\" · Enter to open it as a path").into(),
        Msg::DirCurrent => "current".into(),
        Msg::DirNotExists { path } =>
            format!("directory no longer exists: {path}").into(),
        Msg::DirChanged { path } =>
            format!("  Changed to: {path}\n").into(),
        Msg::DirNotADirectory { path } =>
            format!("Not a directory: {path}").into(),

        // ── Language ──
        Msg::LanguageSwitched { label, locale } =>
            format!("  ✓ Language switched to {label} ({locale}).\n").into(),

        // ── Idle / onboarding hints ──
        Msg::IdleHintPrefix =>
            "type something, or press ".into(),
        Msg::IdleHintSlash => "/".into(),
        Msg::IdleHintSuffix =>
            " to browse commands".into(),
        Msg::IdleHintFull =>
            "type something, or press / to browse commands".into(),
        Msg::IdleHintProvider => "/provider".into(),
        Msg::IdleHintProviderSuffix =>
            "to add a custom model".into(),
        Msg::IdleHintProviderFull =>
            "/provider  to add a custom model".into(),
        Msg::IdleHintWebui => "/webui".into(),
        Msg::IdleHintWebuiSuffix =>
            "open a synced session in the browser".into(),
        Msg::IdleHintWebuiFull =>
            "/webui  open a synced session in the browser".into(),

        // ── Welcome screen tips ──
        Msg::WelcomeTipsHeading => "Tips for getting started".into(),
        Msg::WelcomeTipProvider => "manage providers".into(),
        Msg::WelcomeTipModels => "manage models".into(),
        Msg::WelcomeTipModel => "set the default model".into(),
        Msg::WelcomeTipResume => "view session history".into(),
        Msg::WelcomeTipSetup => "re-initialize environment and configurations".into(),
        Msg::WelcomeTipSkills => "browse available skills".into(),
        Msg::WelcomeTipPlugin => "install skill/command plugins".into(),
        Msg::WelcomeTipWebui => "open the web UI".into(),
        Msg::WelcomeTipMcp => "connect MCP tools".into(),
        Msg::WelcomeTipPlan => "read-only planning mode".into(),
        Msg::WelcomeTipSession => "start a fresh session".into(),
        Msg::WelcomeTipGoal => "set a goal for the session".into(),
        Msg::WelcomeTipInit => "scan the codebase into AGENTS.md".into(),
        Msg::WelcomeTipLanguage => "switch language".into(),
        Msg::WelcomeTipTokens => "view context usage".into(),
        Msg::WelcomeTipCtrlT => "cycle thinking effort".into(),
        Msg::WelcomeTipPageKeys => "page the todo list".into(),
        Msg::WelcomeTipTaskPageKeys => "page the task list".into(),
        Msg::ProviderPanelFieldReasoningEffort => "Reasoning effort".into(),
        Msg::InitCodeGraphTitle => "Build Code Graph".into(),
        Msg::InitCodeGraphBody => "Please confirm the current directory is not a huge root directory (such as /root, C: drive root, or a massive directory mixing multiple unrelated projects); otherwise it can cause severe noise and performance overhead.".into(),
        Msg::InitCodeGraphConfirm => "Confirmed".into(),
        Msg::InitCodeGraphCancel => "Cancel".into(),
        Msg::InitCodeGraphBusy => "Code graph initialization is in progress...".into(),
        Msg::InitCodeGraphSuccessTitle => "Code graph initialized".into(),
        Msg::InitCodeGraphSuccessBody => "Generated the .jeikcode/codegraph index for the current project.".into(),
        Msg::InitCodeGraphFailed => "Code graph initialization failed".into(),
        Msg::InitCodeGraphNoticeHint => "Enter / Esc to close".into(),
        Msg::CmdSwitchedPlanMode =>
            "  Switched to Plan mode (read-only exploration).\n".into(),
        Msg::CmdSwitchedBuildMode =>
            "  Switched to Build mode (full execution).\n".into(),
        Msg::CmdNewSession =>
            "  New session started.\n".into(),
        Msg::CmdSessionTransitionPending =>
            "  Runtime is reconfiguring; your input is preserved until it is ready.\n".into(),
        Msg::CmdSessionTransitionFailed { error } =>
            format!("Session switch failed; the previous session is still active: {error}").into(),
        Msg::CmdCapabilityReloadFailed { error } =>
            format!("Runtime capability reload failed; the previous runtime is still active: {error}").into(),
        Msg::CmdNoProviders =>
            "  No providers configured.\n".into(),
        Msg::CmdSessionListLoading =>
            "  Loading sessions…\n".into(),
        Msg::CmdSessionViewLoading =>
            "  Opening session…\n".into(),
        Msg::CmdNoSessions =>
            "  No previous sessions found. Start a conversation first.\n".into(),
        Msg::CmdUnknownCommand { name } =>
            format!("Unknown command: /{name}").into(),
        Msg::CmdCustomArgRequired { name } =>
            format!("/{name} requires an argument. Usage: /{name} <your-input>").into(),
        Msg::CmdReloadDone { provider, model } =>
            format!("  Config reloaded. Active: {provider} · {model}\n").into(),
        Msg::CmdReloadFailed { error } =>
            format!("reload failed: {error} (kept previous config)").into(),
        Msg::CmdUndoNotSupported =>
            "  Undo is not yet supported.\n".into(),
        Msg::CmdUndoDone { target, last } =>
            format!("  ↩ Rolled back to before turn {target} (removed turns {target}–{last}). Your prompt is back in the input box.\n").into(),
        Msg::CmdUndoDiskWarning =>
            "  ⚠ Only conversation memory was rolled back — files on disk were NOT restored. Use /diff to review.\n".into(),
        Msg::CmdUndoNoTurns =>
            "  Nothing to undo (no prompts yet).\n".into(),
        Msg::CmdUndoOutOfRange { requested, available } =>
            format!("  Invalid turn {requested} (conversation has {available} turn(s)).\n").into(),
        Msg::CmdUndoBusy =>
            "  Can't undo while the agent is working — press Esc to cancel first.\n".into(),
        Msg::CmdRewindBusy =>
            "  Can't rewind while the agent is working — press Esc to cancel first.\n".into(),
        Msg::CmdRewindUnavailable => "Rewind is unavailable".into(),
        Msg::CmdUndoBadArg =>
            "  Usage: /undo  or  /undo N  (N = turn number).\n".into(),
        Msg::CmdNoChanges =>
            "  (no changes)\n".into(),
        Msg::CmdDiffTruncated =>
            "  … diff output truncated\n".into(),
        Msg::CmdCheckingUpdate =>
            "  Checking for updates...\n".into(),
        Msg::CmdNoActiveProvider =>
            "No active provider configured. Use /provider to add one.".into(),
        Msg::CmdProviderUnavailable =>
            "Provider is unavailable. Use /login to sign in or /provider to configure one.".into(),
        Msg::CmdProviderUnsupportedBuild =>
            "This build cannot access the JeikCode gateway. Install an official build or use /provider to switch providers.".into(),
        Msg::CmdProviderReloading =>
            "Provider/model is switching. Send after the switch completes.".into(),
        Msg::SubmitHeldUntilProviderReady =>
            "  ↳ provider not ready yet — message queued, will send automatically once ready\n".into(),
        Msg::ApprovalPromptAlt { tool, detail } =>
            format!("Allow {}({})? [Y]es=Enter / [N]o / [A]lways", tool, detail).into(),
        Msg::ApprovalWaitingLabel =>
            "▶ Waiting for approval: ".into(),
        Msg::ApprovalAllow => " Allow  ".into(),
        Msg::ApprovalAlways => " Always  ".into(),

        // ── Cancelled / Error prefix ──
        Msg::Cancelled => "(cancelled)".into(),
        Msg::ErrorPrefix { msg } =>
            format!("[Error: {msg}]").into(),

        // ── Upgrade ──
        Msg::UpgradeSuccess { from, to } =>
            format!("  ✓ Upgraded {} → {}\n", from, to).into(),
        Msg::UpgradeManifestFetched { version } =>
            format!("  Latest version: {}\n", version).into(),
        Msg::UpgradeDownloading { pct, bytes, total } =>
            format!("  Downloading {}% ({} / {} bytes)\n", pct, bytes, total).into(),
        Msg::UpgradeVerifying =>
            "  Verifying SHA256\n".into(),
        Msg::UpgradeReplacing =>
            "  Replacing binary\n".into(),
        Msg::UpgradeDone { version, backup } =>
            format!("\n✓ Upgraded to {} (previous version kept at {})\n  Restarting new version...\n", version, backup).into(),
        Msg::UpgradeAlreadyLatest { current, latest } =>
            format!(
                "  ✓ Already on the latest version. already on {} (latest is {}). Pass --force to reinstall.\n",
                current, latest
            ).into(),
        Msg::UpgradeFailed { error } =>
            format!("Upgrade failed: {}", error).into(),
        Msg::UpgradeRolledBack { exe, backup } =>
            format!("\n✓ Rolled back. Current binary: {}; other version saved at {}\n  Restarting rolled-back version...\n", exe, backup).into(),


        // ── /config ──
        Msg::ConfigProviderLabel { provider, path } =>
            format!("  Provider: {}\n  Config: {}\n\n", provider, path).into(),

        // ── /cost ──
        Msg::CostReport { prompt, completion, cached, cache_rate, total, cost } =>
            format!(
                "  Prompt tokens:     {}\n  Completion tokens: {}\n  Cached tokens:     {} ({}% hit rate)\n  Total tokens:      {}\n  Estimated cost:    {}\n",
                prompt, completion, cached, cache_rate, total, cost
            ).into(),
        Msg::CostTokenReport { prompt, completion, cached, cache_rate, total } =>
            format!(
                "  Prompt tokens:     {}\n  Completion tokens: {}\n  Cached tokens:     {} ({}% hit rate)\n  Total tokens:      {}\n",
                prompt, completion, cached, cache_rate, total
            ).into(),
        Msg::CostFree => "free".into(),
        Msg::CostUnattributed { tokens } =>
            format!("Unattributed legacy usage\n  Total tokens:      {}", tokens).into(),

        // ── /think ──
        Msg::ThinkStatus { status, budget, provider } =>
            format!(
                "  Extended thinking: {}\n  Budget: {} tokens\n  Provider: {}\n\n  Usage: /think on | off | budget <N>\n",
                status, budget, provider
            ).into(),
        Msg::ThinkEnabled { budget } =>
            format!("  Extended thinking enabled (budget: {} tokens).\n", budget).into(),
        Msg::ThinkDisabled =>
            "  Extended thinking disabled.\n".into(),
        Msg::ThinkBudgetSet { n } =>
            format!("  Thinking budget set to {} tokens.\n", n).into(),
        Msg::ThinkBudgetTooSmall { n } =>
            format!("Budget must be >= 1024 (got {})", n).into(),
        Msg::ThinkBudgetUsage =>
            "Usage: /think budget <number>".into(),
        Msg::ThinkUsage =>
            "  Usage: /think [on | off | budget <N>]\n".into(),

        // ── /remember, /forget ──
        Msg::RememberUsage =>
            "Usage: /remember <fact to remember>  (--global for global scope)".into(),
        Msg::ForgetUsage =>
            "Usage: /forget <keyword>".into(),

        // ── /background ──
        Msg::BackgroundUsage =>
            "  Usage: /background <task description>\n".into(),

        // ── /init ──
        Msg::InitKickoff =>
            "  Analyzing the project and generating AGENTS.md…\n".into(),

        // ── /cd ──
        Msg::CdWorkingDir { cwd } =>
            format!("  Working directory: {}\n  No recent projects. Use `/cd <path>` to switch.\n", cwd).into(),

        // ── /diff ──
        Msg::DiffFailed { error } =>
            format!("git diff failed: {}", error).into(),

        // ── /upgrade ──
        Msg::UpgradePackageManaged =>
            "This build is managed by HarmonyBrew. Run `brew upgrade jeikcode` to upgrade.".into(),
        Msg::UpgradeUnknownArg { arg } =>
            format!("unknown /upgrade argument: {}\n  usage: /upgrade [rollback|--force]", arg).into(),

        // ── /skills ──
        Msg::SkillsNone =>
            "  No user-invocable skills loaded.\n".into(),
        Msg::SkillsAvailable =>
            "  Available skills:\n".into(),
        Msg::SkillUnknown { name } =>
            format!("Unknown skill: {} (try /skills to list)", name).into(),
        Msg::SkillsLoaded { names } =>
            format!("  Requested skill load: {}\n", names).into(),

        // ── /mcp ──
        Msg::McpReloading { count } =>
            format!("  Reloading MCP servers... ({} configured)\n", count).into(),
        Msg::McpConnecting =>
            "  Connecting:\n".into(),
        Msg::McpConnectingServer { name } =>
            format!("    - {}  connecting...\n", name).into(),
        Msg::McpNoServersConfigured =>
            "  No MCP servers configured.\n".into(),
        Msg::McpClearedReconnecting =>
            "  MCP reload requested. Old MCP tools are withdrawn before reconnecting in the background.\n".into(),
        Msg::McpClearedNoServers =>
            "  MCP reload requested. Old MCP tools are withdrawn; no servers are configured.\n".into(),
        Msg::McpToolsUsage =>
            "  Usage: /mcp tools <server>\n  Example: /mcp tools filesystem\n".into(),
        Msg::McpServersHeader =>
            "  MCP Servers:\n".into(),
        Msg::McpReloadFailed { error } =>
            format!("mcp reload failed: failed to load .mcp.json / $JEIKCODE_HOME/mcp.json: {:#}", error).into(),
        // /mcp login / logout
        Msg::McpOAuthLoginUsage =>
            "  Usage: /mcp login <server>\n  Example: /mcp login github\n".into(),
        Msg::McpOAuthLogoutUsage =>
            "  Usage: /mcp logout <server>\n  Example: /mcp logout github\n".into(),
        Msg::McpOAuthLoadConfigFailed { error } =>
            format!("  MCP OAuth login failed to load config: {error}\n").into(),
        Msg::McpOAuthServerNotFound { server } =>
            format!("  MCP OAuth login failed: server '{server}' not found in config.\n").into(),
        Msg::McpOAuthStarting { server } =>
            format!("  Starting MCP OAuth for '{server}' in your browser...\n").into(),
        Msg::McpOAuthSaved { provider, server } =>
            format!("  Saved {provider} OAuth token for MCP server '{server}'. Reloading MCP capabilities.\n").into(),
        Msg::McpOAuthFailed { error } =>
            format!("  MCP OAuth failed: {error}\n").into(),
        Msg::McpOAuthTokenRemoved { server } =>
            format!("  Removed saved OAuth token for MCP server '{server}'.\n").into(),
        Msg::McpOAuthNoToken { server } =>
            format!("  No saved OAuth token found for MCP server '{server}'.\n").into(),
        Msg::McpOAuthLogoutFailed { error } =>
            format!("  MCP OAuth logout failed: {error}\n").into(),
        Msg::McpProjectTrusted =>
            "  Project trusted — reloading MCP servers.\n".into(),
        Msg::McpProjectUntrusted =>
            "  Project trust revoked.\n".into(),
        Msg::McpProjectNotTrusted =>
            "  This project was not trusted.\n".into(),
        Msg::LspServerStarted { name, ext } =>
            format!("✓ LSP server '{name}' started for .{ext}").into(),
        Msg::LspServerFailed { name, ext, error } =>
            format!("× LSP server '{name}' for .{ext} failed: {error}").into(),

        // ── /worktree ──
        Msg::WorktreeUsage =>
            "  Usage:\n    /worktree create <branch> [base]  Create worktree and switch\n    /worktree list                     List all worktrees\n    /worktree done                     Switch back to original directory\n    /worktree cleanup <branch>         Clean up worktree\n".into(),
        Msg::WorktreeCreateUsage =>
            "  Usage: /worktree create <branch> [base]\n  Example: /worktree create fix-bug main\n".into(),
        Msg::WorktreeCreated { branch, base, path } =>
            format!("  ✓ Worktree created\n    Branch: {} (based on {})\n    Path: {}\n    Working directory switched\n", branch, base, path).into(),
        Msg::WorktreeCreateFailed { error } =>
            format!("worktree create failed: {}", error).into(),
        Msg::WorktreeNoActive =>
            "  No active worktrees.\n".into(),
        Msg::WorktreeListFailed { error } =>
            format!("worktree list failed: {}", error).into(),
        Msg::WorktreeActiveHeader =>
            "  Active worktrees:\n".into(),
        Msg::WorktreeHasChanges => "(has changes)".into(),
        Msg::WorktreeClean => "(clean)".into(),
        Msg::WorktreeCurrent => " ← current".into(),
        Msg::WorktreeDoneBack { path } =>
            format!("  ✓ Switched back to: {}\n", path).into(),
        Msg::WorktreeDoneMergeHint { branch } =>
            format!("  Hint: use 'git merge {}' or create a PR to merge into main branch\n", branch).into(),
        Msg::WorktreeNoSession =>
            "  No active worktree session. Use /worktree create first.\n".into(),
        Msg::WorktreeCleanupUsage =>
            "  Usage: /worktree cleanup <branch> [--force]\n".into(),
        Msg::WorktreeCleaned { branch } =>
            format!("  ✓ Worktree '{}' cleaned up\n", branch).into(),
        Msg::WorktreeCleanedSwitched { path } =>
            format!("  Switched back to: {}\n", path).into(),
        Msg::WorktreeCleanupUncommitted { branch } =>
            format!("  ⚠ Worktree '{}' has uncommitted changes.\n  Use /worktree cleanup {} --force to force cleanup\n", branch, branch).into(),
        Msg::WorktreeCleanupFailed { error } =>
            format!("worktree cleanup failed: {}", error).into(),

        // ── /help commands (custom) ──
        Msg::HelpCustomCommandsHeader =>
            "  Custom commands:\n".into(),
        Msg::HelpCustomNone =>
            "    (none)\n\n".into(),
        Msg::HelpCustomCreateHint =>
            "  Create: ~/.jeikcode/commands/<name>.md or .jeikcode/commands/<name>.md\n".into(),
        Msg::HelpSourceGlobal => "global".into(),
        Msg::HelpSourceProject => "project".into(),

        // ── /setup ──
        Msg::SetupHeader { installed, skipped, failed, duration_ms } =>
            format!("\n✅ Setup complete — {} installed, {} skipped, {} failed  · {}ms\n\n", installed, skipped, failed, duration_ms).into(),
        Msg::SetupInstalledLabel =>
            "Installed:\n".into(),
        Msg::SetupSkippedLabel =>
            "\nSkipped:\n".into(),
        Msg::SetupFailedLabel =>
            "\nFailed:\n".into(),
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
            "Re-initializing and synchronizing local configurations...".into(),
        Msg::SetupConfirmTitle => "/setup re-initialize".into(),
        Msg::SetupConfirmBody =>
            "Default config assets, prompts, and settings will be re-synchronized to defaults, and skills/commands reloaded.\nChat history, session records, project session records, and model configuration are kept and will NOT be deleted.\nAfter confirmation the screen is cleared and returns to the welcome page. Continue?".into(),
        Msg::SetupConfirmAccept => "Confirm reset".into(),
        Msg::SetupConfirmCancel => "Cancel".into(),
        Msg::SetupReinitialized { files, skills } =>
            format!("✓ JeikCode environment and configurations re-initialized ({files} file(s) synchronized, {skills} skill(s) reloaded)").into(),
        Msg::CmdSetupSkillsReloaded { count } =>
            format!("  🔄 Skills reloaded — {} available", count).into(),
        Msg::CmdSetupError { error } =>
            format!("config error: {error}").into(),
        Msg::CmdSetupRunningSkill =>
            "  Analyzing project config...".into(),
        Msg::CmdSetupSkillMissing =>
            "optional setup skill not installed (skipped)".into(),

        // ── /plugin ──
        Msg::PluginUsage =>
            "usage: /plugin [marketplace add|remove|update|list | install <p>@<m> | uninstall <p>@<m> | reload | list]".into(),
        Msg::PluginMarketplaceUsage =>
            "usage: /plugin marketplace [add|remove|update|list] <args>".into(),
        Msg::PluginInstallUsage =>
            "usage: /plugin install <plugin> or <plugin>@<marketplace>".into(),
        Msg::PluginInstallNotFound { plugin } =>
            format!("plugin `{plugin}` not found in any marketplace. Use /plugin marketplace list to see registered marketplaces.").into(),
        Msg::PluginInstallAmbiguous { plugin } =>
            format!("plugin `{plugin}` exists in multiple marketplaces, please specify one:").into(),
        Msg::PluginUninstallUsage =>
            "usage: /plugin uninstall <plugin> or <plugin>@<marketplace>".into(),
        Msg::PluginUninstallNotFound { plugin } =>
            format!("plugin `{plugin}` is not installed. Use /plugin list to see installed plugins.").into(),
        Msg::PluginUninstallAmbiguous { plugin } =>
            format!("plugin `{plugin}` is installed from multiple marketplaces, please specify:\n").into(),
        Msg::PluginNoMarketplaces =>
            "no marketplaces registered".into(),
        Msg::PluginMarketplacesHeader =>
            "registered marketplaces:".into(),
        Msg::PluginNoInstalled =>
            "no installed plugins".into(),
        Msg::PluginInstalledHeader =>
            "installed plugins:".into(),
        Msg::PluginMarketplaceCloning { url } =>
            format!("cloning marketplace from {url}…").into(),
        Msg::PluginMarketplaceRemoved { name } =>
            format!("marketplace `{name}` removed").into(),
        Msg::PluginMarketplaceRemoveFailed { error } =>
            format!("remove marketplace: {error}").into(),
        Msg::PluginMarketplaceUpdating { name } =>
            format!("updating marketplace `{name}`…").into(),
        Msg::PluginMarketplaceListFailed { error } =>
            format!("list marketplaces: {error}").into(),
        Msg::PluginHooksUntrusted { count, names } => format!(
            "{count} plugin(s) ship untrusted hooks ({names}) — they won't run. Trust: jeikcode plugin trust <name>"
        ).into(),
        Msg::PluginInstalling { plugin, marketplace } =>
            format!("installing `{plugin}@{marketplace}`…").into(),
        Msg::PluginInstallingByName { plugin } =>
            format!("installing `{plugin}`…").into(),
        Msg::PluginAlreadyInstalled { id } =>
            format!("  plugin `{id}` is already installed.\n  PS: To reinstall, first run `/plugin uninstall {id}` then `/plugin install {id}`\n").into(),
        Msg::PluginMgrBrowse => "Browse & install".into(),
        Msg::PluginMgrAdd => "Add marketplace…".into(),
        Msg::PluginMgrRemove => "Remove marketplace…".into(),
        Msg::PluginMgrInstalled { count } => format!("Installed ({count})").into(),
        Msg::PluginMgrInstalledMark => "✓ installed".into(),
        Msg::PluginMgrInstalledStatus => "installed".into(),
        Msg::PluginMgrInstallableStatus => "can be installed".into(),
        Msg::PluginMgrInstallingStatus => "installing".into(),
        Msg::PluginMgrUpdatingStatus => "updating".into(),
        Msg::PluginMgrHintNav => "↑/↓ select · ⏎ open · esc back".into(),
        Msg::PluginMgrHintToggle => "⏎ install/uninstall · esc back".into(),
        Msg::PluginMgrHintRemove => "⏎ remove · esc back".into(),
        Msg::PluginMgrHintUninstall => "⏎ uninstall · esc back".into(),
        Msg::PluginMgrHintUrl => "Enter to add · Esc to cancel".into(),
Msg::PluginMgrHintPending => "Installing, please wait… · esc back".into(),
Msg::PluginMgrHintUpdating => "Updating, please wait… · esc back".into(),
Msg::PluginMgrInstallingLabel => "Installing…".into(),
        Msg::PluginMgrEmptyMarketplaces => "No marketplaces. Pick “Add marketplace…” · esc back".into(),
        Msg::PluginMgrEmptyPlugins => "No plugins in this marketplace · esc back".into(),
        Msg::PluginMgrEmptyInstalled => "No plugins installed · esc back".into(),
        Msg::PluginMgrCloning => "Cloning marketplace…".into(),
        Msg::PluginMgrInstalling { plugin } => format!("Installing {plugin}…").into(),
        Msg::PluginMgrUpdating { plugin } => format!("Updating {plugin}…").into(),
        Msg::PluginMgrEscToCancel => "Esc to cancel".into(),
        Msg::PluginMgrRemoveMarketplaceTitle => "  ◆ Remove Marketplace".into(),
        Msg::PluginMgrRemoveMarketplacePrompt { name } => format!("  \x1b[33mAre you sure you want to remove marketplace '{name}'?\x1b[39m").into(),
        Msg::PluginMgrRemoveMarketplaceYes => "Yes, remove".into(),
        Msg::PluginMgrRemoveMarketplaceNo => "No, keep".into(),
        Msg::PluginMgrRemoveMarketplaceHint => "↑/↓ select · ⏎ confirm · esc cancel".into(),
        Msg::PluginScopeUser => "Install for you (user scope)".into(),
        Msg::PluginScopeUserDesc => "~/.jeikcode/plugins — all projects".into(),
        Msg::PluginScopeProject => "Install for all collaborators (project scope)".into(),
        Msg::PluginScopeProjectDesc => ".jeikcode/plugins — shared via git".into(),
        Msg::PluginScopeLocal => "Install for you, in this repo only (local scope)".into(),
        Msg::PluginScopeLocalDesc => ".jeikcode/plugins/local — not committed".into(),
        Msg::PluginScopeHint => "↑↓ Select scope · Enter confirm · Esc back".into(),
        Msg::PluginScopeUserShort => "user".into(),
        Msg::PluginScopeProjectShort => "project".into(),
        Msg::PluginScopeLocalShort => "local".into(),
        Msg::PluginActionUninstall => "Uninstall".into(),
        Msg::PluginActionUninstallDesc => "Uninstall all components and settings".into(),
        Msg::PluginActionUpdate => "Update".into(),
        Msg::PluginActionUpdateDesc => "Reinstall / Upgrade to latest version".into(),
        Msg::PluginActionDisable => "Disable".into(),
        Msg::PluginActionDisableDesc => "Temporarily disable this plugin".into(),
        Msg::PluginActionBack => "Back to parent".into(),
        Msg::PluginActionBackDesc => "Return to the installed list".into(),
        Msg::PluginUninstalled { plugin, marketplace } =>
            format!("uninstalled `{plugin}@{marketplace}`").into(),
        Msg::PluginUninstallFailed { error } =>
            format!("uninstall: {error}").into(),
        Msg::PluginListFailed { error } =>
            format!("list plugins: {error}").into(),
        Msg::PluginReloadDone { skills, warnings } =>
            format!("Plugins reloaded: {skills} skill(s), {warnings} warning(s)").into(),
        Msg::PluginMarketplaceAdded { name, commit, count, plugins } =>
            format!(
                "✓ marketplace `{name}` added at {commit} ({count} plugins)\n  \
                 Plugins: {plugins} — run /plugin install <plugin>@{name} to install before using its commands"
            ).into(),
        Msg::PluginMarketplaceUpdated { name, commit } =>
            format!("✓ marketplace `{name}` updated to {commit}").into(),
        Msg::PluginInstallDone { plugin, marketplace: _, loaded: _, skipped: _, show_details_hint: _ } => {
            format!("  ⎿  ✓ Installed {plugin}. Run /reload-plugins to apply.").into()
        }
        Msg::PluginUpdateDone { plugin, marketplace: _, loaded: _, skipped: _, show_details_hint: _ } => {
            format!("  ⎿  ✓ Updated {plugin}. Run /reload-plugins to apply.").into()
        }
        Msg::SetupAutoReloaded { skills, warnings } =>
            format!("✓ Setup complete, auto-reloaded: {skills} skill(s), {warnings} warning(s)").into(),

        // ── Command descriptions ──
        Msg::CmdDescWebui => "Open WebUI".into(),
        Msg::CmdDescSetup => "Re-initialize JeikCode".into(),
        Msg::CmdDescNew => "Start a new conversation (clears chat)".into(),
        Msg::CmdDescSessions => "View and switch session history".into(),
        Msg::SessionSwitched { short_id } =>
            format!("Switched to session {short_id}").into(),
        Msg::BgUseSessionsInstead =>
            "Use /sessions to list and switch sessions (running sessions show a badge).".into(),
        Msg::CmdDescResume => "List and switch between sessions (alias: use /sessions)".into(),
        Msg::CmdDescRename => "Rename current session".into(),
        Msg::CmdDescModel => "Switch model (set default / switch for this session)".into(),
        Msg::CmdDescModelAdd => "Manage models".into(),
        Msg::CmdDescProvider => "Add a provider".into(),
        Msg::CmdDescStatus => "Show session status".into(),
        Msg::CmdDescConfig => "Show config path".into(),
        Msg::CmdDescReload => "Reload $JEIKCODE_HOME/config.toml from disk".into(),
        Msg::CmdDescCd => "Change working directory and start a new session".into(),
Msg::CmdDescInit => "Initialize the code graph".into(),
Msg::CmdDescBg => "Background sessions: /bg, /bg list, /bg <N>, /bg drop <N>".into(),
Msg::CmdDescBackground => "Run a one-shot task in an isolated background context (read-only-ish tool subset)".into(),
        Msg::CmdDescDiff => "Show git diff".into(),
        Msg::CmdDescClear => "Clear screen".into(),
        Msg::CmdDescSession => "Start a new session (clears conversation) — use /new".into(),
        Msg::CmdDescCost => "Show token cost".into(),
        Msg::CmdDescContext => "Show context budget breakdown".into(),
        Msg::CmdDescCompact => "Compact conversation history (or configure auto-compact threshold)".into(),
        Msg::CmdDescRemember => "Save a fact to memory (/remember --global for global)".into(),
        Msg::CmdDescForget => "Remove matching memories".into(),
        Msg::CmdDescMemory => "Show all saved memories".into(),
        Msg::CmdDescMcp => "Show MCP server status (subcommand: reload)".into(),
        Msg::CmdDescUndo => "Undo: roll conversation memory back a turn (/undo or /undo N)".into(),
        Msg::CmdDescRewind => "Rewind: restore the conversation (code rewind is temporarily unavailable)".into(),
        Msg::CmdDescWorktree => "Git worktree isolation (create/list/done/cleanup)".into(),
        Msg::CmdDescUpgrade => "Upgrade jeikcode to latest (subcommand: rollback)".into(),
        Msg::CmdDescPlan => "Switch to Plan mode (read-only exploration)".into(),
        Msg::CmdDescBuild => "Switch to Build mode (full execution)".into(),
        Msg::CmdDescAuto => "Switch to Auto mode (auto-approve all tools)".into(),
        Msg::CmdDescThink => "Extended thinking control (on/off/budget N)".into(),
        Msg::CmdDescEffort => "DeepSeek reasoning effort control (high / max / off)".into(),
        Msg::CmdDescHelp => "Show this help".into(),
        Msg::CmdDescKeys => "Show keyboard shortcuts".into(),
        Msg::CmdDescLanguage => "Switch display language".into(),
        Msg::CmdDescQuit => "Exit JeikCode".into(),
        Msg::CmdDescSkills => "Browse loaded skills".into(),
        Msg::CmdDescPlugin => "Plugin marketplace (subcommands: marketplace, install, uninstall, reload, list)".into(),
        Msg::CmdDescPaste => "Attach an image from the clipboard (also Alt+V / Ctrl+Alt+V)".into(),
        Msg::CmdDescCopy => "Copy a code block, or the full reply with /copy msg (/copy, /copy N, /copy all, /copy msg)".into(),
        Msg::CopyOk { lines, chars } => format!("Copied code block to clipboard ({lines} lines, {chars} chars)").into(),
        Msg::CopyOkMsg { lines, chars } => format!("Copied reply to clipboard ({lines} lines, {chars} chars)").into(),
        Msg::CopyNoCodeBlock => "No code block in the last reply to copy".into(),
        Msg::CopyMsgEmpty => "The last reply is empty — nothing to copy".into(),
        Msg::CopyBadIndex { count } => format!("No such code block — the last reply has {count} (use /copy N, 1..={count})").into(),
        Msg::CopyFailed => "Clipboard unavailable — could not copy".into(),
        Msg::CmdDescSave => "Save the current conversation to a markdown file (/save, /save [filename])".into(),
        Msg::SaveOk { path } => format!("Conversation saved to {path}").into(),
        Msg::SaveEmpty => "No conversation to export yet".into(),
        Msg::SaveIoError { error } => format!("Failed to save conversation: {error}").into(),
        Msg::SaveInvalidPath { path } => format!("Invalid path — directory does not exist: {path}").into(),
        Msg::SaveRefuseOverwrite { path } => format!("Target exists and isn't a markdown file — refused to overwrite it (avoids clobbering source/config): {path}. Use a .md filename or a new path.").into(),
        Msg::CodeBlockCopied => "📋 Copied code block to clipboard".into(),
        Msg::CmdDescGuide => "Ask JeikCode config/usage via jeikcode_config_guide".into(),
        Msg::CmdDescView => "View file content in an overlay modal".into(),
        Msg::CmdDescApp => "Expose this session to the mobile App via relay (QR pairing; /app stop to detach)".into(),
        Msg::CmdDescReview => "Code review the current changes (/review · /review staged · /review <base>)".into(),
        Msg::CmdDescGoal => "Set a completion goal (autonomous loop until met)".into(),
        Msg::CmdDescProxy => "Switch outbound proxy mode".into(),
        Msg::CmdDescTodo => "Show the current todo list; `/todo add <task>` appends one, `/todo clear` wipes it".into(),
        Msg::CmdDescSchedule => "List scheduled tasks and next run times".into(),
        Msg::CmdDescDesktop =>
            "Open the JeikCode desktop app (launch it if installed, else show the download link)".into(),
        Msg::DesktopOpening { name, path } =>
            format!("Opening {}…\n  {}\n", name, path).into(),
        Msg::DesktopNotInstalled { url } =>
            format!("JeikCode desktop app not found. Download & install:\n  {}\n", url).into(),
        Msg::DesktopLaunchFailed { path, err } =>
            format!("Found the app but couldn't launch it: {}\n  {}\n", err, path).into(),
        Msg::TodoNoList => "No task list yet (the model hasn't created todos).".into(),
        Msg::TodoListHeader => "Current tasks:".into(),
        Msg::TodoAddUsage => "Usage: /todo add <task description>".into(),
        Msg::GuideMenuHeader => "📖 JeikCode Guide — type /guide <question> (built-in config guide)".into(),
        Msg::GuideMenuTopics => "Common topics:".into(),
        Msg::GuideMenuGettingStarted => "Getting started          First install, provider setup".into(),
        Msg::GuideMenuSwitchModel => "Set default model        /model /provider usage".into(),
        Msg::GuideMenuMcp => "Using MCP                MCP server config & management".into(),
        Msg::GuideMenuSkills => "Skills and plugins       /skills /plugin usage".into(),
        Msg::GuideMenuMemory => "Memory feature           /remember /forget /memory".into(),
        Msg::GuideMenuBackground => "Background tasks         /bg background execution".into(),
        Msg::GuideMenuContext => "Context management       /compact /context /cost".into(),
        Msg::GuideMenuKeybindings => "Keyboard shortcuts       Keyboard shortcut reference".into(),
        Msg::GuideMenuConfig => "Configuration            config.toml reference".into(),
        Msg::GuideMenuTip => "
  Tip: type /guide <your question> for a specific answer.
  Example: /guide How to set the default model
".into(),
        Msg::GuideMenuDocUrl => "".into(),
        Msg::CmdGuideFallbackPrompt { question } => format!(
            "Answer the user's JeikCode usage/config question. FIRST call the `jeikcode_config_guide` tool with the best-matching `topic` (overview, prompts, models, mcp, codeexplore, tools, project, updates, session, or all). THEN answer concisely in the user's language based only on that tool output. Do not invent settings, and do not promote third-party skill stores.\n\nUser question: {question}"
        ).into(),
        Msg::CmdGuideInstalling => "Preparing guide answer, please wait...".into(),
        Msg::CmdGuideAutoInstall => "Optional ask skill not installed — using built-in guide.".into(),
        Msg::CmdGuideAutoInvoke { topic } =>
            format!("Answering: {}", topic).into(),
        Msg::CmdGuideSkillNotFound =>
            "ask skill not found — use /guide <question> again with the built-in guide".into(),
        Msg::CmdGuideInstallFailed { error } =>
            format!("Guide prep failed: {}. Retry /guide <question>", error).into(),
        Msg::CmdPasteNoImage => "No image in clipboard.".into(),
        Msg::CmdPasteNoImageOhos => {
            "HarmonyOS can't read images from the system clipboard yet. Save the image to a file, then paste/type its absolute path (e.g. /storage/.../pic.png) to attach it.".into()
        }

        // ── reasoning effort ──
        Msg::ReasoningEffortNoEffect => "reasoning_effort has no effect on the current model (only DeepSeek V4)".into(),

        // ── config save failed ──
        Msg::ConfigSaveFailed { error } =>
            format!("config save failed: {}", error).into(),

        // ── OnboardingWizard ──
        Msg::OnboardingStepHeaderWelcome => "Step 1/3 · Welcome".into(),
        Msg::OnboardingStepHeaderLanguage => "Step 2/3 · Language".into(),
        Msg::OnboardingStepHeaderInstallCli => "Step 3/4 · Install CLI".into(),
        Msg::OnboardingStepHeaderSetup => "Step 3/3 · Setup".into(),
        Msg::OnboardingPanelTitle => "JeikCode".into(),
        Msg::OnboardingIntroVersionLine { v } =>
            format!("Version {v}  ·  AI coding agent in your terminal").into(),
        Msg::OnboardingIntroBullet1 =>
            "• Multi-step agent loop · built-in code-graph tools".into(),
        Msg::OnboardingIntroBullet2 =>
            "• Connects to any OpenAI-compatible API".into(),
        Msg::OnboardingIntroBullet3 =>
            "• Configure your own API key to get started".into(),
        Msg::OnboardingIntroPressEnter => "Press Enter to continue.".into(),
        Msg::OnboardingIntroCtrlC => "Ctrl+C exits at any point.".into(),
        Msg::OnboardingIntroCompactTagline =>
            "AI coding agent that lives in your terminal.".into(),
        Msg::OnboardingLanguageTitleBilingual =>
            "Choose your language / 选择语言".into(),
        Msg::OnboardingLanguagePrompt =>
            "Pick the UI language. You can change it any time with `/language`.".into(),
        Msg::OnboardingLanguageOptionAuto =>
            "Auto-detect (LC_ALL / LANG)".into(),
        Msg::OnboardingLanguageOptionEn => "English".into(),
        Msg::OnboardingLanguageOptionZhCn => "简体中文".into(),
        Msg::OnboardingSetupTitle => "How would you like to set up?".into(),
        Msg::OnboardingInstallCliPrompt =>
            "JeikCode CLI is not installed on your system PATH yet. Install jeikcode as a system command?".into(),
        Msg::OnboardingInstallCliYes => "Yes".into(),
        Msg::OnboardingInstallCliYesHint =>
            "Install jeikcode into PATH so you can run it from anywhere".into(),
        Msg::OnboardingInstallCliNo => "No".into(),
        Msg::OnboardingInstallCliNoHint => "Skip for now and continue setup".into(),
        Msg::OnboardingInstallCliInstalling => "Installing JeikCode CLI to PATH...".into(),
        Msg::OnboardingInstallCliSuccess { path } =>
            format!("✓ JeikCode CLI installed to PATH: {path}").into(),
        Msg::OnboardingInstallCliFailed { error } =>
            format!("Could not install JeikCode CLI to PATH: {error}").into(),
        // Arrows, not a digit range: step 2 lists every shipped locale
        // (11 rows, and the number-key shortcut only reaches 1-9).
        Msg::OnboardingNavHint =>
            "↑↓ select · Enter confirm · ← back · Esc skip".into(),
        Msg::OnboardingConfirmClear =>
            "/welcome will clear the screen. Continue? [y/N]".into(),
        Msg::CmdWelcomeDescription => "Re-run the onboarding wizard".into(),
        Msg::VisionPreprocessSuccess { char_count } =>
            format!("✓ VL recognised image, returned {char_count} chars").into(),
        Msg::VisionPreprocessFailed { reason } =>
            format!("VL preprocessing failed: {reason} · continuing text-only this turn; images restored, retry to re-run recognition").into(),
        Msg::TurnSummary { turn_count, tool_call_count, total_tokens, cached_pct } =>
            format!(
                "{turn_count} rounds · {tool_call_count} tools · {} tokens{}",
                super::fmt_tokens(total_tokens),
                cached_pct.map(|p| format!(" · {p}% cache")).unwrap_or_default(),
            ).into(),
        Msg::TurnSummaryError { turn_count, tool_call_count, total_tokens, reason } => {
            let cause = reason.map(|r| format!(": {r}")).unwrap_or_default();
            format!("✗ Stopped{cause} · {turn_count} rounds · {tool_call_count} tools · {} tokens", super::fmt_tokens(total_tokens)).into()
        }
        Msg::CtxUsageHeader => "Context Usage".into(),
        Msg::CtxUsageNoTurns => "(run at least one turn first — stats are captured per turn)".into(),
        Msg::CtxUsageWaiting => "(waiting for first complete turn — partial stats only)".into(),
        Msg::CtxProvider => "Provider".into(),
        Msg::CtxCtxName => "ctx".into(),
        Msg::CtxLabelSystemPrompt => "System prompt".into(),
        Msg::CtxLabelSkillsPrompt => "Skills prompt".into(),
        Msg::CtxLabelMcpPrompt => "MCP prompt".into(),
        Msg::CtxLabelToolDefs => "Tool defs".into(),
        Msg::CtxLabelColdZone => "Cold zone".into(),
        Msg::CtxLabelMessages => "Messages".into(),
        Msg::CtxLabelFree => "Free".into(),
        Msg::CtxMessagesInWindow { n } => format!("Messages in window: {n}").into(),
        Msg::CtxSystemPromptHeader => "=== SYSTEM PROMPT ===".into(),
        Msg::CtxSystemPromptEmpty => "(empty — wait for one complete turn to capture)".into(),
        Msg::CtxTokensSuffix => "tokens".into(),
        Msg::CompactNothingShort => "(nothing to compact — conversation is short)\n".into(),
        Msg::CompactStarting => "(compacting with LLM summary...)\n".into(),
        Msg::CompactInterrupted =>
            "(compaction interrupted — the coding runtime changed or stopped)\n".into(),
        Msg::CompactWindowTooSmall { window, overhead } =>
            format!("Target model context window ({window}) is too small for system instructions, tool definitions, and summary overhead (~{overhead}). Auto-compaction is paused; increase the context window, switch to a larger model, or start a new session.").into(),
        Msg::CompactModelDownshiftNote { from_window, to_window } =>
            format!("Compacted with the previous model ({from_window} → {to_window})").into(),
        Msg::CompactUnavailableDuringSync =>
            "Cannot compact while live sync is active; run /sync off first".into(),
        Msg::CompactUnavailableDuringResync =>
            "Cannot compact until the local runtime has restored the latest synced conversation".into(),
        Msg::LocalRuntimeRestorePending =>
            "The local runtime is restoring the synced conversation; please wait".into(),
        Msg::LocalRuntimeRestoreTimedOut =>
            "The local runtime restore timed out; Live sync has been restored".into(),
        Msg::CompactNothingNoSavings { before, after } =>
            format!("(nothing to compact — would not save tokens: {} → {})\n", before, after).into(),
        Msg::CompactDropped { messages, before, after } => {
            let plural = if messages == 1 { "" } else { "s" };
            format!("(compacted — dropped {} message{}, {} → {} tokens)\n", messages, plural, before, after).into()
        }
        Msg::Compacting => "Compacting…".into(),
        Msg::CompactingSlow => "Compacting… (slow)".into(),
        Msg::CompactMarkDrain { messages, before, after } => {
            let plural = if messages == 1 { "" } else { "s" };
            format!("Compacted · {} message{} summarized · ~{}→~{} tok", messages, plural, before, after).into()
        }
        Msg::CompactMarkStub { saved, reason } if reason.is_empty() =>
            format!("Tool output folded · saved ~{} tok", saved).into(),
        Msg::CompactMarkStub { saved, reason } =>
            format!("Tool output folded ({}) · saved ~{} tok", reason, saved).into(),
        Msg::CompactFoldReason(reason) => match reason {
            CompactFoldReason::ColdCache => "cold-cache idle free fold",
            CompactFoldReason::PrecomputeUnavailable =>
                "precompute failed; engineering fold triggered",
            CompactFoldReason::MaxWatermark =>
                "max watermark reached; emergency engineering fold",
            CompactFoldReason::ColdWatermark => "cold-cache watermark reached; engineering fold",
            CompactFoldReason::Threshold => "compaction threshold reached; engineering fold",
            CompactFoldReason::Suppressed => "summary suppressed; using engineering fold",
            CompactFoldReason::SummaryFailed =>
                "summary failed; falling back to tool-output fold",
            CompactFoldReason::SummaryTimedOut =>
                "summary timed out; falling back to tool-output fold",
            CompactFoldReason::ManualFallback =>
                "manual compact had nothing to summarize; fell back to tool-output fold",
            CompactFoldReason::OverflowFold => "context overflow; emergency tool-output fold",
            CompactFoldReason::OverflowTruncate =>
                "context overflow; oversized messages truncated",
        }
        .into(),
        Msg::CompactThresholdStatus { summary, effective, path } =>
            format!(
                "  Auto-compaction threshold: {summary}\n  \
                 Effective on active model: {effective}\n  \
                 Config: {path}\n  \
                 Usage: /compact threshold <350k | 35% | 0.35 | off | default>\n"
            )
            .into(),
        Msg::CompactThresholdUpdated { summary, effective, path } =>
            format!(
                "  Updated auto-compaction threshold → {summary}\n  \
                 Effective on active model: {effective}\n  \
                 Saved to: {path}\n"
            )
            .into(),
        Msg::CompactThresholdInvalid { input } =>
            format!(
                "Invalid auto-compaction threshold '{input}'. Use a percentage (10%-100% or 0.1-1.0), token count (>= 8000, e.g. 350k), 'off', or 'default'."
            )
            .into(),
        Msg::GoalHelp =>
            "  /goal — autonomous multi-round work toward a stated condition.\n  \
             Usage:\n  \
             \u{20}\u{20}/goal <condition>     set a new goal; agent loops until the evaluator says met\n  \
             \u{20}\u{20}/goal                 show current goal status\n  \
             \u{20}\u{20}/goal status          same as above\n  \
             \u{20}\u{20}/goal clear           stop the active goal (aliases: stop, off, reset, none, cancel)\n  \
             \u{20}\u{20}/goal help            this help\n  \
             Notes:\n  \
             \u{20}\u{20}- A fast model evaluates each round; configure via [providers] +\n  \
             \u{20}\u{20}\u{20}\u{20}evaluator_provider in ~/.jeikcode/config.toml.\n  \
             \u{20}\u{20}- No built-in round / time cap — express budgets in the condition\n  \
             \u{20}\u{20}\u{20}\u{20}text itself (e.g. \"or stop after 20 turns\"). CC's /goal works the same way.\n  \
             \u{20}\u{20}- Esc / Ctrl+C stops the goal at any time.\n".into(),
        Msg::GoalStatus { condition, round, mins, secs } =>
            format!("  ◎ Goal: {}\n  Round: {}\n  Elapsed: {}m {}s\n", condition, round, mins, secs).into(),
        Msg::GoalNoActive =>
            "  No active goal.\n  Usage: /goal <condition>   |   /goal help\n".into(),
        Msg::GoalCleared => "  Goal cleared.\n".into(),

        Msg::ModelNoImageSupport { model } => format!(
            "Current model \"{}\" does not support image input and no \
             vision_preprocessor_provider is configured. Use /model to \
             switch to a vision-capable model, or set \
             vision_preprocessor_provider in config.",
            model
        )
        .into(),
        Msg::VisionPreprocessorUnresolvable { model, provider } => format!(
            "Current model \"{}\" does not support image input; the configured \
             vision_preprocessor_provider \"{}\" does not resolve (check the name \
             matches a provider/model in your config). Fix the name, or use \
             /model to switch to a vision-capable model.",
            model, provider
        )
        .into(),
        Msg::AttachMaxImagesLimit { limit } => format!(
            "You can attach up to {} images per request. You can raise this limit in System Settings.",
            limit
        )
        .into(),
        // ── --dangerously-skip-permissions / -y ──
        Msg::BypassWarningBanner =>
            "\u{26a0} --dangerously-skip-permissions is active: all tool calls are auto-approved (no permission prompts)\n".into(),
        Msg::BypassWarningHeadless =>
            "[headless] --dangerously-skip-permissions: all tool calls are auto-approved".into(),

        Msg::AdminWarningBanner =>
            "\x1b[33m\u{26a0} Warning: Running with Administrator privileges.\n   The model may have access to system files.\n   Consider running without elevation, inside a scoped working directory.\x1b[39m\n".into(),
        Msg::AdminWarningHeadless =>
            "[warning] Running with Administrator privileges — model may have access to system files.".into(),

        Msg::CtrlCAgainToExit => "  (press Ctrl+C again to exit)\n".into(),
        Msg::EscAgainToUndo => "  (press Esc again to open Rewind)\n".into(),
        Msg::BashInputHint => "Enter to run as a bash command".into(),
        Msg::ShellModeHint => "! for shell mode".into(),
        Msg::PendingMessagesTitle =>
            "Messages to be submitted after next tool call (press esc to interrupt and send immediately)".into(),
        Msg::PendingMessagesNotSent { count } =>
            format!("{count} pending message(s) were not sent because the runtime stopped").into(),
        Msg::HintMultiLineInput =>
            "  \u{24d8} Newline input: Ctrl+J, Shift/Ctrl+Enter, Alt+Enter fullscreen\n    \
            Paste image: Alt+V\n\n"
                .into(),

        // ── /bg (background sessions) ──
        Msg::BgHelp =>
            "  /bg                 Send current session to background and open a new foreground\n  /bg list            List background sessions\n  /bg <N>             Resume background slot N\n  /bg drop <N>        Drop background slot N\n  /bg help            Show this help\n".into(),
        Msg::BgListEmpty => "  No background sessions.\n".into(),
        Msg::BgListHeader => "  #   ID        State      Created   Summary\n".into(),
        Msg::BgListRow { slot, short_id, state, age, summary } =>
            format!("  {:<3} {:<8}  {:<9}  {:<8}  {}\n", slot, short_id, state, age, summary).into(),
        Msg::BgStateRunning => "running".into(),
        Msg::BgStateIdle => "idle".into(),
        Msg::BgStateDone => "done".into(),
        Msg::BgStateCancelled => "cancelled".into(),
        Msg::BgStateError => "error".into(),
        Msg::BgAgeNow => "now".into(),
        Msg::BgAgeMinutes { n } => format!("{n}m").into(),
        Msg::BgAgeHours { n } => format!("{n}h").into(),
        Msg::BgAgeDays { n } => format!("{n}d").into(),
        Msg::BgSlotLimitReached { max } =>
            format!("background slot limit reached ({max})").into(),
        Msg::BgBackgroundCurrent { new_id, slot, old_id, state } =>
            format!("  New foreground session [{new_id}]\n  Background: [#{slot}] {old_id} (state: {state})\n").into(),
        Msg::BgInvalidSlot { slot, available } =>
            format!("invalid background slot {slot} (available: {available})").into(),
        Msg::BgNoRuntimeClient => "background slot has no runtime client".into(),
        Msg::BgResumed { slot, short_id } =>
            format!("  Resumed background [#{slot}] {short_id}\n").into(),
        Msg::BgPreviousForegroundMoved { slot } =>
            format!("  Previous foreground moved to [#{slot}]\n").into(),
        Msg::BgDropped { slot, short_id } =>
            format!("  Dropped background [#{slot}] {short_id}\n").into(),
        Msg::BgTaskStarted { slot, short_id } =>
            format!("  Background: [#{slot}] {short_id} (state: running)\n").into(),
        Msg::BgTaskTimedOut { secs } =>
            format!("Background task timed out after {secs}s.").into(),
        Msg::BgTaskError { error } =>
            format!("Error: {error}").into(),
        Msg::BgTaskCancelled => "Cancelled.".into(),
        Msg::BgTaskNoSummary => "Task completed (no summary text).".into(),
        // -- CLI jeikcode --help i18n --
        Msg::CliAbout => "AI coding assistant in your terminal".into(),
        Msg::CliAboutStatus => "Show current login status".into(),
        Msg::CliAboutUpgrade => "Upgrade jeikcode in place. `update` and `up` are aliases. `up main` or `up beta` selects the channel; an optional version installs that release. Tutorial: https://jeikcode.top/guide/updates.html".into(),
        Msg::CliHelpUpgradeForce => "Reinstall even when already on the latest version".into(),
        Msg::CliHelpUpgradeYes => "Automatically apply default config changes without interactive prompts".into(),
        Msg::CliHelpUpgradeBeta => "Upgrade from the beta (prerelease) channel".into(),
        Msg::CliHelpUpgradeMain => "Upgrade from the stable/main channel (default)".into(),
        Msg::CliAboutList => "List historical versions (`list` / `list main` = stable, `list beta` = beta). Tutorial: https://jeikcode.top/guide/updates.html".into(),
        Msg::CliHelpListChannel => "Channel: main (default, stable) or beta".into(),
        Msg::CliAboutDown => "Install a specific release, including older versions (`down main <version>` / `down beta <version>`). Tutorial: https://jeikcode.top/guide/updates.html".into(),
        Msg::CliHelpDownChannel => "Channel: main or beta".into(),
        Msg::CliHelpDownVersion => "Version to install, for example v7.2.3 or 7.2.4-beta.8".into(),
        Msg::CliAboutRollback => "Roll back to the previous version (swap with .bak on disk). Tutorial: https://jeikcode.top/guide/updates.html".into(),
        Msg::CliAboutMcp => "Manage MCP server entries in .mcp.json".into(),
        Msg::CliAboutDaemon => "Start the HTTP daemon for IDE integration".into(),
        Msg::CliAboutWebui => "Start the local browser webui".into(),
        Msg::CliAboutServe => {
            "Start a headless JeikCode server for remote attach (web UI + API)".into()
        }
        Msg::CliAboutAttach => {
            "Attach a local client to a running JeikCode server (open web UI)".into()
        }
        Msg::CliAboutPlugin => "Manage skill/command plugins".into(),
        Msg::CliAboutUninstall => "Uninstall JeikCode. With no arguments, ask whether to keep user configuration. `simple` removes only the program. `all` removes everything.".into(),
        Msg::CliAboutSetup => "Re-initialize JeikCode environment and bundled configurations to ~/.jeikcode/".into(),
        Msg::CliAboutHooks => "Manage hooks (list, test, enable/disable)".into(),
        Msg::CliAboutHooksList => "List all loaded hooks with their status".into(),
        Msg::CliAboutHooksTest => "Test a specific hook by name".into(),
        Msg::CliAboutHooksPaths => "Show hook configuration paths".into(),
        Msg::CliAboutPluginMarketplace => "Marketplace registry operations".into(),
        Msg::CliAboutPluginInstall => "Install a plugin from a registered marketplace".into(),
        Msg::CliAboutPluginUninstall => "Uninstall a previously-installed plugin".into(),
        Msg::CliAboutPluginList => "List installed plugins".into(),
        Msg::CliAboutMarketplaceAdd => "Clone a marketplace git repo and register it locally".into(),
        Msg::CliAboutMarketplaceRemove => "Drop a registered marketplace".into(),
        Msg::CliAboutMarketplaceUpdate => "Re-pull a registered marketplace and refresh its plugin index".into(),
        Msg::CliAboutMarketplaceList => "List registered marketplaces".into(),
        Msg::CliAboutMcpAdd => "Add or replace a stdio MCP server".into(),
        Msg::CliAboutMcpAddGithubOauth => "Add GitHub remote MCP server using OAuth".into(),
        Msg::CliAboutMcpLogin => "Complete OAuth login for a remote MCP server".into(),
        Msg::CliAboutMcpLogout => "Remove saved OAuth credentials for a remote MCP server".into(),
        Msg::CliHelpContinue => "Continue the previous session instead of starting a new one".into(),
        Msg::CliHelpResume => "Resume a specific session by ID (or \"latest\")".into(),
        Msg::CliHelpInitialPrompt => "Launch the interactive TUI and submit an initial prompt".into(),
        Msg::CliHelpProvider => "Provider to use (overrides config default)".into(),
        Msg::CliHelpModel => "Model to use (overrides config provider model)".into(),
        Msg::CliHelpLang => "Set interface language (e.g. en, zh-CN, zh)".into(),
        Msg::CliHelpConfig => "Path to config file".into(),
        Msg::CliHelpDir => "Working directory (defaults to current directory)".into(),
        Msg::CliHelpPrompt => "Prompt to run in headless (non-interactive) mode".into(),
        Msg::CliHelpPromptFile => "Read the prompt from a file".into(),
        Msg::CliHelpVerbose => "Show tool calls, token usage, and turn summary on stderr".into(),
        Msg::CliHelpDev => "Disable auto-update for this launch".into(),
        Msg::CliHelpDangerouslySkipPermissions => "Skip all permission prompts -- auto-approve every tool call".into(),
        Msg::CliHelpForce => "Reinstall even when already on the latest version".into(),
        Msg::CliHelpPortDaemon => "Port to listen on (default: 13456)".into(),
        Msg::CliHelpClient => "Client identifier".into(),
        Msg::CliHelpIdleTimeout => "Idle-shutdown timeout in seconds; 0 disables".into(),
        Msg::CliHelpPortWebui => "Port (default: 13457)".into(),
        Msg::CliHelpHost => "Bind address (default: 127.0.0.1)".into(),
        Msg::CliHelpUninstallYes => "Skip prompts; use per-group default decisions".into(),
        Msg::CliHelpUninstallPurge => "Wipe ~/.jeikcode/ entirely".into(),
        Msg::CliHelpUninstallKeepData => "Keep ~/.jeikcode/ entirely".into(),
        Msg::CliHelpUninstallDryRun => "Print the plan; do nothing".into(),
        Msg::CliAboutUninstallSimple => "Remove only the program and PATH entry. Keep user configuration. No prompts.".into(),
        Msg::CliAboutUninstallAll => "Remove the program, PATH entry, and all user configuration. No prompts.".into(),
        Msg::UninstallNoTty => "jeikcode uninstall: refusing to run interactively without a TTY.\nUse `jeikcode uninstall simple` to remove only the program, or `jeikcode uninstall all` to remove the program and user configuration.\nFlags: --yes, --purge, --keep-data, --dry-run.".into(),
        Msg::UninstallConflict => "jeikcode uninstall: those options conflict. Use one of `simple`, `all`, --purge, --keep-data, or --yes.".into(),
        Msg::UninstallIntro => "This will uninstall JeikCode.\nThe program and its PATH entry are always removed.".into(),
        Msg::UninstallRemovingBinary => "\nProgram and PATH entry to remove:".into(),
        Msg::UninstallConfigHeader { dir } => format!("\nUser configuration ({dir}):").into(),
        Msg::UninstallNoConfig => "\nNo user configuration was found.".into(),
        Msg::UninstallKeepConfig => "Keep user configuration? [Y/n]: ".into(),
        Msg::UninstallSummaryTitle => "\nSummary:".into(),
        Msg::UninstallSummaryRemoveBinary => "  Remove: program and PATH entry".into(),
        Msg::UninstallSummaryKeepConfig => "  Keep: user configuration".into(),
        Msg::UninstallSummaryRemoveConfig => "  Remove: user configuration".into(),
        Msg::UninstallContinue => "\nContinue? [y/N]: ".into(),
        Msg::UninstallAborted => "aborted.".into(),
        Msg::UninstallKillFound { count } => format!("\nFound {count} running jeikcode process(es):").into(),
        Msg::UninstallKillAsk => "Stop them and continue? [y/N]: ".into(),
        Msg::UninstallKillDeclined => "aborted: running processes were not stopped.".into(),
        Msg::UninstallAutoKilled { count } => format!("Stopping {count} other jeikcode process(es).").into(),
        Msg::UninstallKillFailed { pid, error } => format!("could not stop pid {pid}: {error}").into(),
        Msg::UninstallDryRun => "DRY RUN — no changes will be made.\n".into(),
        Msg::UninstallWillRemove => "WILL REMOVE".into(),
        Msg::UninstallWillKeep => "KEEP".into(),
        Msg::UninstallKeptHint => "Kept (run `jeikcode uninstall all` to remove later):".into(),
        Msg::UninstallRemoved => "Removed:".into(),
        Msg::UninstallFailed => "Failed:".into(),
        Msg::UninstallBackups => "Backups:".into(),
        Msg::UninstallGroupBinary => "[1] Program and PATH entry".into(),
        Msg::UninstallGroupCredentials => "[2] Credentials and global config".into(),
        Msg::UninstallGroupState => "[3] Local state and extensions".into(),
        Msg::CliHelpMcpGlobal => "Write ~/.jeikcode/mcp.json instead of <dir>/.mcp.json".into(),
        Msg::CliHelpMcpDir => "Directory for project .mcp.json".into(),
        Msg::CliHelpMcpName => "Server key".into(),
        Msg::CliHelpHooksTestName => "Hook name to test".into(),
        Msg::CliHelpPluginSpec => "e.g. plugin@marketplace".into(),
        Msg::CliHelpMarketplaceUrl => "Git URL of a marketplace repo".into(),
        Msg::CliHelpMarketplaceName => "Marketplace name".into(),
        Msg::CliAboutHelp => "Print this message or the help of the given subcommand(s)".into(),
        Msg::CliHelpMcpCommand => "Executable and arguments".into(),

        // ── /usage modal ──
        Msg::ProviderInitFailed { detail } =>
            format!("provider init failed: {detail}").into(),
        Msg::ProviderInitSourceBuild =>
            "This is a source build — the JeikCode free gateway isn't available. Use /provider to \
             configure a model with your own api_key (e.g. DeepSeek / GLM / OpenAI), or switch to \
             an official release build.".into(),
        Msg::GatewayAuthUnavailable { base_url } =>
            format!(
                "provider base_url '{base_url}' is an JeikCode gateway this build can't \
                 authenticate against. Use the official binary, or point the provider at a \
                 plain OpenAI-compatible endpoint with an api_key."
            ).into(),
        Msg::StreamStalled => "esc to cancel".into(),
        Msg::ConhostScrollHint =>
            "Tip: the classic Windows console is limited — no scroll-back while a task runs, \
             and glyphs/the mascot render degraded. \x1b[1;96mWindows Terminal\x1b[0m gives the full experience."
                .into(),
        Msg::ServeNoTokenSecurityWarning =>
            "[CRITICAL SECURITY WARNING] No access token configured!\nIf you have not set up a corresponding firewall, please ask JeikCode AI to help establish firewall rules and whitelist IPs; otherwise, your server can easily be compromised by hackers!".into(),
        Msg::AgentRetryEmpty { attempt, max, wait } => if wait > 0 {
            format!("Model returned an empty response, retrying in {wait}s ({attempt}/{max})...")
        } else {
            format!("Model returned an empty response, retrying ({attempt}/{max})...")
        }.into(),
        Msg::AgentRetryThinking { attempt, max, wait } => if wait > 0 {
            format!("Model returned only reasoning, retrying in {wait}s ({attempt}/{max})...")
        } else {
            format!("Model returned only reasoning, retrying ({attempt}/{max})...")
        }.into(),
        Msg::AgentRetryMalformed { attempt, max, wait } => if wait > 0 {
            format!("Malformed response, retrying in {wait}s ({attempt}/{max})...")
        } else {
            format!("Malformed response, retrying ({attempt}/{max})...")
        }.into(),
        Msg::AgentRetryFirstToken { secs, attempt, max } =>
            format!("Model is slow: no token within {secs}s, retrying ({attempt}/{max})…").into(),
        Msg::AgentRetryApi { reason, wait, attempt, max } =>
            format!("API error {reason}, retrying in {wait}s ({attempt}/{max})...").into(),
        Msg::AgentOverWindow { estimate_k, window_k, buffer_k } =>
            format!(
                "Request is ~{estimate_k}K tokens, at the context watermark \
                 (window ~{window_k}K − buffer {buffer_k}K): trim the input or switch \
                 to a larger-window model."
            ).into(),
        Msg::AgentContextOverflow { round, attempt } =>
            format!("Context overflow on round {round} (attempt {attempt}); compacting and retrying").into(),
        Msg::AgentReasoningCompatFallback =>
            "Current model rejected prior cross-model reasoning history; stripping incompatible blocks and retrying".into(),
        Msg::AgentReasoningCompatRecovered =>
            "Retried without incompatible prior reasoning for this model; original history stays preserved".into(),
        Msg::AgentStreamReconnecting { attempt, max } =>
            format!("Stream idle timeout — reconnecting ({attempt}/{max})").into(),
        Msg::AgentResponseTruncated => "Response truncated: finish_reason=length".into(),
        Msg::AgentUnsupportedSnapshot { version, supported } =>
            format!("Unsupported snapshot version {version} (kernel supports {supported}); starting empty").into(),
        Msg::AgentPreRequestNotAppendOnly { stored } =>
            format!(
                "pre_request is not append-only: the outgoing prefix diverges from the {stored} \
                 stored message(s) — this poisons the provider prefix cache for this request \
                 (a pre_request hook may only APPEND tail reminders)"
            ).into(),
        Msg::AgentEchoLoopNudge => "You are in a loop. Please reconsider your actions.".into(),
        Msg::AgentEchoLoopWarning => "You are in a loop. Please reconsider your actions. Repeating the same tool and arguments again will stop this turn.".into(),
        Msg::AgentModelHighLatencyTerminal { retries, secs } =>
            format!("Model latency is too high, please try again later ({retries} consecutive attempts without first token in {secs}s)").into(),
        Msg::AgentExhaustedMalformed { max } =>
            format!("Model returned unparseable responses {max} times consecutively (sporadic upstream issue). You can retry directly or try again later.").into(),
        Msg::AgentExhaustedThinkingOverWindowIntro { max } =>
            format!("Model only returned thinking without text or tools for {max} consecutive times. As noted earlier, this request exceeds the model's context window — please trim input or /compact and retry.").into(),
        Msg::AgentExhaustedThinkingOverWindowSize { max, prompt_k, window_k } =>
            format!("Model only returned thinking without text or tools for {max} consecutive times. Current request is ~{prompt_k}K tokens, near or exceeding model window (~{window_k}K), likely due to an oversized request. Consider /compact or trimming input.").into(),
        Msg::AgentExhaustedThinkingGeneric { max } =>
            format!("Model only returned thinking without text or tools for {max} consecutive times. You can retry directly or try again later.").into(),
        Msg::AgentExhaustedEmptyOverWindowIntro { max } =>
            format!("Model returned empty responses {max} times consecutively. As noted earlier, this request exceeds the model's context window — please trim input or /compact and retry.").into(),
        Msg::AgentExhaustedEmptyOverWindowSize { max, prompt_k, window_k } =>
            format!("Model returned empty responses {max} times consecutively. Current request is ~{prompt_k}K tokens, near or exceeding model window (~{window_k}K), likely due to an oversized request. Consider /compact or trimming input.").into(),
        Msg::AgentExhaustedEmptyGeneric { max } =>
            format!("Model returned empty responses {max} times consecutively (sporadic upstream issue, unrelated to context length). You can retry directly or try again later.").into(),
        Msg::AgentStatusRateLimited => "Request rate limit exceeded or quota exhausted".into(),
        Msg::AgentStatusUpstreamUnavailable => "Upstream service is temporarily unavailable".into(),
        Msg::AgentStatusResponseTimeout => "Model response timed out".into(),
        Msg::AgentStatusConnectionFailed => "Network connection failed".into(),
        Msg::AgentStatusInsufficientBalance => "Insufficient account balance".into(),
        Msg::AgentStatusUnauthorized => "API key is unauthorized or has expired".into(),
        Msg::StreamReadRetryExhausted { attempts } =>
            format!("Network connection interrupted: remote host closed or reset connection, reconnect failed after {attempts} attempts. You can retry.").into(),
        Msg::StreamReadPartialResponse =>
            "Response interrupted: the safe partial response was preserved, you can continue.".into(),
        Msg::StreamReadInterrupted =>
            "Network connection interrupted: remote host closed or reset connection. You can retry.".into(),
        Msg::AgentAutoRetry { max } =>
            format!("Connection dropped; reconnecting automatically (up to {max} attempts), current output preserved…").into(),
        Msg::AgentRetryProgress { attempt, max } =>
            format!("Connection interrupted; current output preserved; retry {attempt}/{max}").into(),
        Msg::AgentRetryStallProgress { attempt, max, has_output } => if has_output {
            format!("Stream stalled (idle timeout); output preserved, retrying {attempt}/{max}")
        } else {
            format!("Stream stalled (idle timeout), retrying {attempt}/{max}")
        }.into(),
        Msg::AgentRetryDropProgress { attempt, max, has_output } => if has_output {
            format!("Connection dropped; output preserved, retrying {attempt}/{max}")
        } else {
            format!("Connection dropped, retrying {attempt}/{max}")
        }.into(),
        Msg::AgentRetryRecovered { attempts } =>
            format!("Connection recovered after {attempts} retries, continuing").into(),
        Msg::AgentStreamTimeoutTerminal =>
            "Stream timeout after automatic reconnects".into(),
        Msg::AgentRateLimitedWaiting { secs } =>
            format!("Rate limited, retrying in {secs}s...").into(),
        Msg::AgentRateLimitedPaused { detail } => if detail.trim().is_empty() {
            "Rate limit reached; paused until window resets".into()
        } else {
            format!("Rate limit paused: {detail}").into()
        },
        Msg::AgentStreamTimeoutPartialResponse =>
            "Stream timeout after partial response; the partial response was preserved and can be continued.".into(),
        Msg::StreamReadResetHint =>
            "This error is common in corporate network or proxy environments; please check proxy/VPN/firewall settings.".into(),
        Msg::StreamReadDetailsPrefix => "Details: ".into(),
        Msg::AgentEchoLoopNotice { final_warning } => if final_warning {
            "Possible echo loop: repeated output and tool pattern detected; asking the model to change course before stopping this turn.".into()
        } else {
            "Possible echo loop: repeated output and tool pattern detected; asking the model to change course.".into()
        },
        Msg::AgentEchoLoopTerminal { rounds } =>
            format!("stopped: the model replayed the same reasoning/text and tool-call pattern for {rounds} consecutive rounds").into(),
        Msg::AgentToolLoopWarning { threshold } =>
            format!("possible tool loop: the same call or read-only batch returned the same result(s) {threshold} times; asking the model to change course").into(),
        Msg::AgentToolLoopTerminal { threshold } =>
            format!("tool loop detected: the same call or read-only batch returned the same result(s) {threshold} times; stopping before another model request").into(),
        Msg::AgentRepeatLoopTerminal { rounds } =>
            format!("stopped: the model repeated the same tool-call pattern for {rounds} consecutive rounds").into(),
        Msg::AgentMaxRoundsReached { cap } =>
            format!("Round limit ({cap}) reached; paused tool execution to summarize progress and next steps.").into(),
        Msg::RemoteTlsEmptyDomain => "(domain not set)".into(),
        Msg::RemoteTlsEmptyPath => "(path not set)".into(),
        Msg::RemoteTlsLogSelfSignedInit => "[01/04] Initializing LAN self-signed certificate provisioning...".into(),
        Msg::RemoteTlsLogSelfSignedCa { ips } => format!("[02/04] Preparing local root CA and LAN SAN addresses ({ips})...").into(),
        Msg::RemoteTlsLogSelfSignedSaved => "[03/04] Issued ECDSA P-256 server certificate and saved to ~/.jeikcode/certs/self-signed/.".into(),
        Msg::RemoteTlsLogSelfSignedApply => "[04/04] Certificate and private key verified; hot-reloading HTTPS listener...".into(),
        Msg::RemoteTlsLogAcmeInit => "[01/05] Initializing Let's Encrypt domain certificate provisioning...".into(),
        Msg::RemoteTlsLogAcmeAccount { domain } => format!("[02/05] Fetching Let's Encrypt ACME directory and registering email-less account ({domain})...").into(),
        Msg::RemoteTlsLogAcmePort80 => "[03/05] Started temporary HTTP-01 challenge listener on port 80; waiting for CA verification...".into(),
        Msg::RemoteTlsLogAcmePort80Fallback { port, err } => format!("[03/05] Note: could not bind port 80 directly ({err}); verification can still succeed if a reverse proxy forwards traffic to port {port}...").into(),
        Msg::RemoteTlsLogAcmeTrigger => "[03/05] Registered HTTP-01 challenge token and notified Let's Encrypt to validate...".into(),
        Msg::RemoteTlsLogAcmeCsr { domain } => format!("[04/05] Domain ownership verified; submitting CSR and downloading trusted certificate ({domain})...").into(),
        Msg::RemoteTlsLogAcmeApply => "[05/05] Certificate verified and saved to ~/.jeikcode/certs/acme/; applying HTTPS listener...".into(),
        Msg::RemoteTlsLogCustomInit => "[01/03] Initializing custom local certificate parser...".into(),
        Msg::RemoteTlsLogCustomRead { cert, key } => format!("[02/03] Reading and verifying PEM certificate ({cert}) and private key ({key})...").into(),
        Msg::RemoteTlsLogCustomApply { hosts } => format!("[03/03] Certificate verified (hosts: {hosts}); hot-reloading HTTPS listener...").into(),
        Msg::RemoteTlsLogSucceeded => "[OK] Certificate issued and verified successfully; persisted and active.".into(),
        Msg::RemoteTlsLogStopped => "[STOP] Certificate provisioning stopped by user.".into(),
        Msg::RemoteTlsLogRestartInterrupted => "[STOP] Service restart detected; previous certificate provisioning did not finish. Click Retry.".into(),
        Msg::RemoteTlsLogErrorLine { detail } => format!("[ERR] {detail}").into(),
        Msg::RemoteTlsErrRestartInterrupted => "Previous certificate provisioning was interrupted by service restart; click Retry to continue.".into(),
        Msg::RemoteTlsErrStopped => "Certificate provisioning stopped. Update settings or click Retry.".into(),
        Msg::RemoteTlsErrNoIps => "No listen IP address detected; cannot issue a LAN self-signed certificate.".into(),
        Msg::RemoteTlsErrCancelled => "Cancelled".into(),
        Msg::RemoteTlsErrCustomPathsMissing => "Enter both certificate and private key file paths to parse the local certificate before showing access links.".into(),
        Msg::RemoteTlsErrCustomNoHosts => "Certificate contains no SAN domain/IP or CN hostname; cannot determine access links.".into(),
        Msg::RemoteTlsErrInvalidDomain => "Enter a valid public domain (e.g. ai.example.com); IP addresses or empty values are not allowed.".into(),
        Msg::RemoteTlsErrAcmeTimeout { domain } => format!("Timed out waiting for HTTP-01 validation on {domain}. Confirm DNS points to this machine and port 80 is reachable.").into(),
        Msg::RemoteTlsErrAcmeFailed { domain } => format!("ACME validation failed for {domain}; check DNS records and port 80 connectivity, then retry.").into(),
        Msg::RemoteTlsErrSavedVerify { detail } => format!("Saved certificate validation failed: {detail}").into(),
        Msg::RemoteTlsErrReadFile { path, detail } => format!("Failed to read file {path}: {detail}").into(),
        Msg::RemoteTlsErrPemInvalid { detail } => format!("Invalid certificate/key PEM: {detail}").into(),
        Msg::RemoteTlsErrAcmeRequest { detail } => format!("ACME request error: {detail}").into(),
        Msg::RemoteTlsErrNeedSelfSigned => "LAN self-signed certificate has not been generated yet; click Apply to generate.".into(),
        Msg::RemoteTlsErrMissingSelfSignedKey => "LAN self-signed private key file not found.".into(),
        Msg::RemoteTlsErrNoDomainConfigured => "No domain configured yet.".into(),
        Msg::RemoteTlsErrNoAcmeCert { domain } => format!("No Let's Encrypt certificate issued for {domain} yet; click Apply to issue.").into(),
        Msg::RemoteTlsErrMissingAcmeKey { domain } => format!("Private key file for domain {domain} not found.").into(),
        Msg::StatusBgTasksBadge { count } => format!("{count} bg tasks").into(),
        Msg::BgTaskPromotedBadge { id } => format!("[promoted {id}]").into(),
        Msg::BgTaskDetachedBadge { id } => format!("[detached {id}]").into(),
        Msg::BgTaskHandoffBadge { id } => format!("[handed off {id}]").into(),
        Msg::SysEventTaskCompleted => "Background task completed".into(),
        Msg::SysEventTaskFailed => "Background task failed".into(),
        Msg::SysEventUserTerminated => "Task terminated by user".into(),
        Msg::SysEventExternalKilled => "Task killed externally".into(),
        Msg::SysEventHardTimeout => "Task hard timeout reached".into(),
        Msg::SysEventHardTimeoutWarning => "Task approaching hard timeout".into(),
        Msg::SysEventDaemonRestarted => "Unfinished task lost on service restart".into(),
        Msg::SysEventProgressPulse => "Progress check".into(),
        Msg::SysEventTaskUpdate => "Background task update".into(),
        Msg::TasksPanelHeader { foreground, background } => format!("Processes · foreground {foreground} · background {background}").into(),
        Msg::TasksPanelMore { count } => format!("… +{count} more · /tasks for process list").into(),
        Msg::CmdDescTasks => "Background tasks".into(),
        Msg::CmdDescProcess => "Open the key-details process inspector".into(),
        Msg::TasksModalTitle => "Processes".into(),
        Msg::TasksModalEmpty => "No active background tasks".into(),
        Msg::TasksModalHint => "↑/↓ select · Enter log · t attach · k kill · Esc close".into(),
        Msg::TasksLogTitle { id } => format!("Task log · {id}").into(),
        Msg::TasksLogHint => "↑/↓ scroll · PgUp/PgDn page · Esc back".into(),
        Msg::TasksLogMissing => "Log file unavailable".into(),
        Msg::TasksAttachTitle { id } => format!("Task takeover · {id}").into(),
        Msg::TasksAttachHint => "Enter send · Esc back (process keeps running)".into(),
        Msg::TasksAttachUnavailable => {
            "Terminal input is available only for running PTY tasks".into()
        }
        Msg::TasksPtyAgentControlled => {
            "Agent is taking over this terminal; wait for Agent to hand input to you".into()
        }
        Msg::TasksAttachInputLabel => "Input".into(),
        Msg::Sleeping => "Sleeping".into(),
        Msg::TasksPtyWaitingBadge => "input".into(),
        Msg::TasksPtyWaitingHint { count } => {
            format!("{count} terminal waiting for input · Ctrl+G").into()
        }
        Msg::TasksPtyTabHint => {
            "Tab/Shift+Tab switch · Enter send · Shift+Enter newline · Ctrl+Enter/F2 return to Agent · Ctrl+C ^C · Ctrl+H mask · Esc back".into()
        }
        Msg::TasksPtyLockedHint => "Tab/Shift+Tab switch · Esc/Ctrl+G back".into(),
        Msg::TasksPtyOwnerChanged => {
            "Input control returned to AI before sending; press Esc to go back.".into()
        }
        Msg::TasksPtyExited => "Terminal process has exited.".into(),
        Msg::TasksPtyMaskOn => "masked".into(),
        Msg::TasksPtyMaskOff => "plain".into(),
        Msg::TasksKillHint { id } => format!("Press k again to kill {id}").into(),
        Msg::TasksKilled { id } => format!("Killed {id}").into(),
        Msg::TasksKilling { id } => format!("Stop signal sent to {id}").into(),
        Msg::TasksKillFailed { id } => format!("Failed to kill {id}").into(),
        Msg::ProcessModalTitle => "Process inspector".into(),
        Msg::ProcessModalEmpty => "No process details yet".into(),
        Msg::ProcessModalHint => "↑/↓ select · Enter/Space fold · PgUp/PgDn scroll body · Esc close".into(),
        Msg::ProcessKindThinking => "Thinking".into(),
        Msg::ProcessKindTool => "Tool".into(),
        Msg::ProcessKindEvent => "Task event".into(),
        Msg::TaskKindPromoted => "foreground".into(),
        Msg::TaskKindDetached => "background".into(),
        Msg::TaskKindHandoff => "handoff".into(),
        Msg::SystemEventOwnerUser => "User".into(),
        Msg::SystemEventOwnerAgent => "Agent".into(),
        Msg::SystemEventReason { detail } => format!("reason: {detail}").into(),
        Msg::CacheEstimateMarker => "est".into(),
        Msg::CmdDescTokens => "Context usage".into(),
        Msg::TokensModalTitle => "Token & context usage".into(),
        Msg::TokensModalHint => "↑/↓ scroll · PgUp/PgDn page · Esc close".into(),
    }
}
