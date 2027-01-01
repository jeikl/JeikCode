use serde::{Deserialize, Serialize};

/// 仅原地折叠/截断（未摘除消息）时，紫线通知展示的原因标签。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompactFoldReason {
    /// 冷缓存闲置 ≥5 分钟的免费预折叠。
    ColdCache,
    /// 标准水位处预压缩失败/未就绪，退到 Tier-1.5 工程折叠。
    PrecomputeUnavailable,
    /// 达到最大水位（95%）时的紧急工程折叠。
    MaxWatermark,
    /// 冷缓存达到水位时的工程折叠。
    ColdWatermark,
    /// 传统策略达到压缩线时的工程折叠。
    Threshold,
    /// 摘要接口被抑制后的工程折叠。
    Suppressed,
    /// 同步摘要失败后回退工具输出折叠。
    SummaryFailed,
    /// 同步摘要超时后回退工具输出折叠。
    SummaryTimedOut,
    /// 手动压缩无可摘要轮次，回退工具输出折叠。
    ManualFallback,
    /// 上下文溢出时的紧急工具输出折叠。
    OverflowFold,
    /// 上下文溢出时的超长消息截断。
    OverflowTruncate,
}

/// Display-only classification of a default configuration change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigSyncChange {
    New,
    Modified,
    Obsolete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Msg<'a> {
    // Terminal configuration and session notices.
    SessionShared,
    SessionModelRequired,
    ConfigSyncIntroduction,
    ConfigSyncStatus {
        change: ConfigSyncChange,
        description: &'a str,
    },
    ConfigSyncSourceTarget {
        change: ConfigSyncChange,
        source: &'a str,
        target: &'a str,
    },
    ConfigSyncUnchanged {
        skipped: bool,
    },
    ServerServiceTableHeader,
    ServerNoServices,

    // WelcomeWizard
    WelcomeBannerLine1,
    WelcomeBannerLine2,
    WelcomeOptionConfigureManually,
    WelcomeOptionConfigureManuallyHint,
    WelcomeOptionSkip,
    WelcomeOptionSkipHint,

    // i18n self-errors
    ErrUnsupportedLocale {
        input: &'a str,
    },

    // ── Status bar (build_status) ──
    StatusNoProvider,
    StatusRuntimeUnavailable,
    /// Open-source build with an JeikCode-gateway provider configured.
    /// Sending any chat will fail with `CpOfficialBuildRequired`; this
    /// hint surfaces the same diagnosis up-front so the user doesn't
    /// have to type a message to discover the dead-end.
    StatusOfficialBuildRequired,
    StatusUpgradeHint {
        version: &'a str,
    },
    /// Right-aligned status-row hint, HarmonyBrew variant: a newer version
    /// exists, upgrade via the package manager rather than `/upgrade`.
    StatusUpgradeHintPm {
        version: &'a str,
    },
    StatusModelNotConfigured,
    /// Status hint when the clipboard holds an image (non-Windows default
    /// wording). Prefers Alt+V / Ctrl+Alt+V because Windows Terminal steals
    /// plain Ctrl+V; Ctrl+V still works when the terminal forwards it.
    StatusClipboardImageHint,
    /// Windows status hint: Alt+V / Ctrl+Alt+V / `/paste` — WT intercepts
    /// Ctrl+V, so the reliable in-app chords and the slash command are listed.
    StatusClipboardImageHintSlash,
    /// Lowest-priority status-row fallback: nudge the user toward the
    /// `/webui` command (browser UI) when no higher-priority hint
    /// (warnings / usage / upgrade) is competing for the slot.
    StatusWebuiHint,

    // ── /status command body ──
    StatusBody {
        model: &'a str,
        dir: &'a str,
        config: &'a str,
    },
    StatusInstructionFilesHeader,
    StatusInstructionScopeGlobal,
    StatusInstructionScopeProject,
    StatusInstructionPresent {
        path: &'a str,
        label: &'a str,
        scope: &'a str,
    },
    StatusInstructionMissing {
        path: &'a str,
        label: &'a str,
        scope: &'a str,
    },
    StatusMemoryFilesHeader,
    StatusMemoryScopeGlobal,
    StatusMemoryScopeProject,
    StatusMemoryPresent {
        path: &'a str,
        scope: &'a str,
    },
    StatusMemoryMissing {
        path: &'a str,
        scope: &'a str,
    },

    // ── Help / commands ──
    HelpAvailableCommands,
    /// Full keyboard-shortcuts reference dumped to scrollback by the
    /// `/keys` slash command. Carries every line of the panel as a
    /// single multi-line string so translators can adjust column
    /// alignment per locale without rebuilding rows in Rust.
    KeybindingsHelp,

    // ── Provider wizard ──
    ProviderWizardHeader,
    ProviderWizardCancelled,
    ProviderMenuAdd,
    ProviderMenuAddDesc,
    ProviderMenuEdit,
    ProviderMenuEditDesc,
    ProviderMenuDelete,
    ProviderMenuDeleteDesc,
    ProviderMenuSetDefault,
    ProviderMenuSetDefaultDesc,
    ProviderImportPrompt,
    ProviderImportParsed {
        base_url: &'a str,
        type_name: &'a str,
        model: &'a str,
    },
    ProviderImportFailed,
    ProviderNoProviders,
    ProviderDeleteConfirm {
        name: &'a str,
    },
    ProviderDeleted {
        name: &'a str,
    },
    ProviderDeleteKept,
    ProviderDefaultSet {
        name: &'a str,
    },
    ProviderAdded {
        name: &'a str,
    },
    ProviderUpdated {
        name: &'a str,
    },
    ProviderStepName,
    ProviderStepType,
    ProviderStepTypeWithHint {
        current: &'a str,
    },
    ProviderStepBaseUrl,
    ProviderStepBaseUrlWithHint {
        current: &'a str,
    },
    ProviderDefaultHint,
    ProviderStepApiKey,
    ProviderStepApiKeyWithHint {
        hint: &'a str,
    },
    ProviderStepApiKeySet,
    ProviderStepApiKeyUnset,
    ProviderStepModel,
    ProviderStepModelWithHint {
        current: &'a str,
    },
    ProviderStepContextWindow {
        default: usize,
    },
    ProviderStepContextWindowWithHint {
        current: usize,
    },
    ProviderContextWindowInvalid,
    ProviderStepPricing,
    ProviderStepPricingWithHint {
        current: &'a str,
    },
    ProviderPricingInvalid,
    ProviderNameEmpty,
    ProviderBaseUrlEmpty,
    ProviderUnknownType,
    ProviderUnknownTypeEdit,
    ProviderModelEmpty,
    ProviderEditKeep,
    ProviderTypeInferred {
        type_name: &'a str,
    },
    ProviderStepNameDefault {
        default: &'a str,
    },
    ProviderStepProgress {
        current: usize,
        total: usize,
    },
    // ── Provider panel ──
    ProviderPanelTabAccounts,
    ProviderPanelTabModels,
    ProviderPanelTabEndpoints,
    ProviderPanelAddEndpointRow,
    ProviderPanelEndpointsHint,
    ProviderPanelFilteredEndpointsHint {
        account: &'a str,
    },
    ProviderPanelAddEndpointTitle,
    ProviderPanelEditEndpointTitle {
        id: &'a str,
    },
    ProviderPanelEndpointFormHint,
    ProviderPanelEndpointSaved,
    ProviderPanelEmptyAccounts,
    ProviderPanelNoMatchingAccounts,
    ProviderPanelEmptyModels,
    ProviderPanelNoMatchingModels,
    ProviderPanelLegacyBadge,
    ProviderPanelDefaultBadge,
    ProviderPanelModelCount {
        count: usize,
    },
    ProviderPanelAddModelRow,
    ProviderPanelAddProviderRow,
    /// Localized label for the first-party custom provider entry.
    ProviderPanelCustomProvider,
    ProviderPanelAccountsHint,
    ProviderPanelModelsHint,
    ProviderPanelFilteredModelsHint {
        account: &'a str,
    },
    ProviderPanelModelSaved {
        model: &'a str,
    },
    /// Shown after saving a model with image input on while a VL preprocessor
    /// is configured: images go to this model; turn image input off to use VL.
    ProviderPanelImageDirectWhileVlSet,
    ProviderPanelAddTitle,
    ProviderPanelEditAccountTitle {
        account: &'a str,
    },
    ProviderPanelAddModelTitle,
    ProviderPanelEditModelTitle,
    ProviderPanelFieldVendor,
    ProviderPanelFieldProvider,
    ProviderPanelFieldAccount,
    ProviderPanelFieldEndpoint,
    ProviderPanelFieldEndpoints {
        count: usize,
    },
    ProviderPanelEndpointCount {
        count: usize,
    },
    ProviderPanelEndpointFullUrl,
    ProviderPanelSaveButton,
    ProviderPanelFieldName,
    ProviderPanelFieldProtocol,
    ProviderPanelRequired,
    ProviderPanelLocked,
    ProviderPanelFieldBaseUrl,
    ProviderPanelFieldApiKey,
    ProviderPanelFieldModel,
    ProviderPanelFieldWindow,
    ProviderPanelFieldMaxTokens,
    ProviderPanelRecommended,
    ProviderPanelCapabilitySourceVendorList,
    ProviderPanelCapabilitySourceModelsDev,
    ProviderPanelCapabilitySourceNameInference,
    ProviderPanelCapabilitySourceUnknown,
    /// "Does this model support image input?"
    ProviderPanelFieldSupportsVision,
    /// Toggle label when supports_vision is true.
    ProviderPanelVisionYes,
    /// Toggle label when supports_vision is false.
    ProviderPanelVisionNo,
    /// Read-only modality rows; these capabilities are not selectable yet.
    ProviderPanelFieldSupportsVideo,
    ProviderPanelFieldSupportsAudio,
    ProviderPanelFieldSupportsRichMedia,
    /// "Is this a reasoning / thinking model?"
    ProviderPanelFieldReasoningModel,
    /// "Include reasoning history?" toggle label (shown for reasoning models).
    ProviderPanelFieldReasoningHistory,
    /// "Reasoning effort" selector label (shown for reasoning models).
    ProviderPanelFieldReasoningEffort,
    /// Toggle label when reasoning_model is true.
    ProviderPanelReasoningYes,
    /// Toggle label when reasoning_model is false.
    ProviderPanelReasoningNo,
    ProviderPanelFieldMakeDefault,
    ProviderPanelSwitchHint,
    ProviderPanelSearchHint,
    ProviderPanelPickProviderTitle,
    ProviderPanelPickAccountTitle,
    ProviderPanelPickEndpointTitle,
    ProviderPanelSelectHint,
    ProviderPanelEnterSearch,
    ProviderPanelNoMatches,
    ProviderPanelEnvHint {
        env: &'a str,
    },
    ProviderPanelDefaultValue,
    ProviderPanelKeepOriginal,
    ProviderPanelProviderFormHint,
    ProviderPanelAccountFormHint,
    ProviderPanelAddAccountHint,
    ProviderPanelEditAccountLockedHint,
    ProviderPanelEditAccountHint,
    ProviderPanelAccountNeedsKeyHint,
    ProviderPanelModelFormHint,
    /// Empty model-id field placeholder while the upstream catalog loads/filters.
    ProviderPanelModelPlaceholder,
    /// Header for the fetched `/models` candidate list.
    ProviderPanelUpstreamListLabel,
    /// How to pick from the candidate list.
    ProviderPanelUpstreamPickHint,
    /// Candidate list is still loading.
    ProviderPanelUpstreamLoading,
    ProviderPanelUpstreamLoaded {
        n: usize,
    },
    ProviderPanelUpstreamEmpty,
    ProviderPanelUpstreamFailed {
        error: &'a str,
    },
    ProviderPanelUpstreamNoUrl,
    // ── Model picker ──
    ModelPickerTitle,
    ModelPickerSearchPlaceholder,
    ModelsManagerTitle,
    ModelsManagerHint,
    ModelsAddNewRow,
    ModelsDeleteConfirmTitle,
    ModelsDeleteConfirmBody {
        provider: &'a str,
        model: &'a str,
    },
    ModelsDeleteConfirmYes,
    ModelsDeleteConfirmNo,
    ModelPickerNoModelsConfigured,
    ModelPickerNoModelsMatch,
    ModelPickerNoModelsMatchQuery {
        query: &'a str,
    },
    ModelSwitched {
        provider: &'a str,
        model: &'a str,
    },
    ModelSwitchedAndDefault {
        provider: &'a str,
        model: &'a str,
    },

    // ── Session picker ──
    SessionLoadFailed {
        error: &'a str,
    },
    SessionResumedLabel {
        name: &'a str,
    },
    SessionBusyForked {
        source_id: &'a str,
        fork_id: &'a str,
    },

    // ── Todo panel ──
    TodoPanelTitle,
    TodoPanelCompleted {
        n: usize,
    },
    TodoPanelMore {
        n: usize,
    },

    // ── Approval panel ──
    ApprovalAllowOnce,
    ApprovalAlwaysAllow {
        tool: &'a str,
    },
    /// "Always" for the single-file write tools, whose grant is scoped to the
    /// target's DIRECTORY (not the whole tool) — so the label names the folder.
    ApprovalAlwaysAllowFolder,
    /// "Always" for `bash`, whose grant is scoped to THIS COMMAND (not the whole
    /// tool) — so the label says "this command", not "Always allow bash".
    ApprovalAlwaysAllowCommand,
    ApprovalDeny,
    ApprovalHint,
    /// Header line above the interactive approval options, naming what is being
    /// approved (the `▸ Tool(detail)` scrollback row can be far above / hidden).
    ApprovalHeader {
        tool: &'a str,
        detail: &'a str,
    },

    // ── Tool result markers ──
    ToolDenied,

    // ── Execution mode ──
    CmdSwitchedAutoMode,
    CmdSwitchedAcceptEditsMode,

    SessionTimeJustNow,
    SessionTimeMinAgo {
        n: u64,
    },
    SessionTimeHourAgo {
        n: u64,
    },
    SessionTimeDayAgo {
        n: u64,
    },
    SessionMsgCount {
        count: usize,
    },
    SessionNameEmpty,
    SessionNameTooLong {
        max: usize,
    },
    SessionNameControlChars,
    SessionListFailed {
        error: &'a str,
    },
    SessionRenamed {
        old: &'a str,
        new: &'a str,
    },
    SessionSaveFailed {
        error: &'a str,
    },
    SessionDeleted {
        name: &'a str,
    },
    SessionDeleteConfirm {
        name: &'a str,
    },
    SessionDeleteFailed {
        error: &'a str,
    },
    SessionNoneSelected,
    /// Persistent footer hint in the `/resume` picker advertising the key
    /// actions (open / delete / search) so they're discoverable.
    SessionPickerHint,
    /// Title row of the `/resume` picker: current 1-based position in the
    /// filtered list, total sessions in the project, and the project name.
    SessionPickerTitle {
        n: usize,
        total: usize,
        project: &'a str,
    },
    /// Bare title of the `/resume` picker when the search box is focused —
    /// no position / total / project suffix, just the heading.
    SessionPickerTitleBare,
    /// Hint shown when the project has no sessions at all.
    SessionPickerEmptyProject,
    /// Hint shown when the filter matches no sessions (empty query).
    SessionPickerEmptyFilter,
    /// Hint shown when the filter matches no sessions for a specific query.
    SessionPickerEmptyFilterQuery {
        query: &'a str,
    },
    SessionRenameEditing {
        buffer: &'a str,
    },
    SessionBranch,

    // ── Dir picker ──
    DirPickerTitle {
        n: usize,
        total: usize,
    },
    DirPickerHint,
    DirPickerEmptyPath {
        query: &'a str,
    },
    DirCurrent,
    DirNotExists {
        path: &'a str,
    },
    DirChanged {
        path: &'a str,
    },
    DirNotADirectory {
        path: &'a str,
    },

    // ── Language ──
    /// Confirmation rendered to scrollback after the user picks a
    /// locale via `/language` (modal or arg). Already includes the
    /// leading "  " indent and trailing "\n" so the call site is just
    /// `renderer.render(UiLine::CommandOutput(t(Msg::LanguageSwitched
    /// { ... }).into_owned()))`.
    LanguageSwitched {
        label: &'a str,
        locale: &'a str,
    },

    // ── Idle / onboarding hints ──
    /// "type something, or press " (text before the slash)
    IdleHintPrefix,
    /// "/" (the slash shortcut itself — kept separate for accent styling)
    IdleHintSlash,
    /// " to browse commands" (text after the slash)
    IdleHintSuffix,
    /// Complete plain-text version: "type something, or press / to browse commands"
    IdleHintFull,
    /// "/provider" command label
    IdleHintProvider,
    /// "to add a custom model" (text after /provider)
    IdleHintProviderSuffix,
    /// Complete plain-text version: "/provider  to add a custom model"
    IdleHintProviderFull,
    /// "/webui" command label
    IdleHintWebui,
    /// "open a synced session in the browser" (text after /webui)
    IdleHintWebuiSuffix,
    /// Complete plain-text version: "/webui  open a synced session in the browser"
    IdleHintWebuiFull,

    // ── Welcome screen tips ──
    /// Heading above the tips list on the welcome screen.
    WelcomeTipsHeading,
    /// Welcome tip: /provider command description.
    WelcomeTipProvider,
    WelcomeTipModels,
    /// Welcome tip: /model command description.
    WelcomeTipModel,
    /// Welcome tip: /resume command description.
    WelcomeTipResume,
    /// Welcome tip: /setup command description.
    WelcomeTipSetup,
    /// Welcome tip: /skills command description.
    WelcomeTipSkills,
    /// Welcome tip: /plugin command description.
    WelcomeTipPlugin,
    /// Welcome tip: /webui command description.
    WelcomeTipWebui,
    /// Welcome tip: /mcp command description.
    WelcomeTipMcp,
    /// Welcome tip: /plan command description.
    WelcomeTipPlan,
    /// Welcome tip: /session command description.
    WelcomeTipSession,
    /// Welcome tip: /goal command description.
    WelcomeTipGoal,
    /// Welcome tip: /init command description.
    WelcomeTipInit,
    /// Welcome tip: /language command description.
    WelcomeTipLanguage,
    /// Welcome tip: /tokens command description.
    WelcomeTipTokens,
    /// Welcome tip: Ctrl+T shortcut description.
    WelcomeTipCtrlT,
    /// Welcome tip: PageUp/PageDown shortcut description (Todo list paging).
    WelcomeTipPageKeys,
    /// Welcome tip: Ctrl+PageUp/PageDown shortcut description (Task list paging).
    WelcomeTipTaskPageKeys,

    // ── Slash-command high-frequency messages ──
    CmdSwitchedPlanMode,
    CmdSwitchedBuildMode,
    CmdNewSession,
    CmdSessionTransitionPending,
    CmdSessionTransitionFailed {
        error: &'a str,
    },
    CmdCapabilityReloadFailed {
        error: &'a str,
    },
    CmdNoProviders,
    CmdSessionListLoading,
    /// Opening a catalog session as a UI view (not a runtime reconfigure).
    CmdSessionViewLoading,
    CmdNoSessions,
    CmdUnknownCommand {
        name: &'a str,
    },
    /// /cmd with args: required but no arguments supplied.
    CmdCustomArgRequired {
        name: &'a str,
    },
    CmdReloadDone {
        provider: &'a str,
        model: &'a str,
    },
    CmdReloadFailed {
        error: &'a str,
    },
    CmdUndoNotSupported,
    CmdUndoDone {
        target: usize,
        last: usize,
    },
    CmdUndoDiskWarning,
    CmdUndoNoTurns,
    CmdUndoOutOfRange {
        requested: usize,
        available: usize,
    },
    CmdUndoBusy,
    /// `/rewind` rejected because a turn is running (rewind mutates history +
    /// files, so it must not race an active turn).
    CmdRewindBusy,
    /// `/rewind` (or the double-Esc gesture) couldn't open the checkpoint
    /// picker — used as a `"{msg}: {error}"` prefix.
    CmdRewindUnavailable,
    CmdUndoBadArg,
    CmdNoChanges,
    CmdDiffTruncated,
    CmdCheckingUpdate,
    CmdNoActiveProvider,
    CmdProviderUnavailable,
    CmdProviderUnsupportedBuild,
    CmdProviderReloading,
    SubmitHeldUntilProviderReady,

    // ── Approval prompt ──
    ApprovalPromptAlt {
        tool: &'a str,
        detail: &'a str,
    },
    ApprovalWaitingLabel,
    ApprovalAllow,
    ApprovalAlways,

    // ── Cancelled / Error prefix ──
    Cancelled,
    ErrorPrefix {
        msg: &'a str,
    },

    // ── Upgrade messages ──
    UpgradeSuccess {
        from: &'a str,
        to: &'a str,
    },
    UpgradeManifestFetched {
        version: &'a str,
    },
    UpgradeDownloading {
        pct: i32,
        bytes: u64,
        total: u64,
    },
    UpgradeVerifying,
    UpgradeReplacing,
    UpgradeDone {
        version: &'a str,
        backup: &'a str,
    },
    UpgradeAlreadyLatest {
        current: &'a str,
        latest: &'a str,
    },
    UpgradeFailed {
        error: &'a str,
    },
    UpgradeRolledBack {
        exe: &'a str,
        backup: &'a str,
    },

    // ── /config command ──
    ConfigProviderLabel {
        provider: &'a str,
        path: &'a str,
    },

    // ── /cost command ──
    CostReport {
        prompt: usize,
        completion: usize,
        cached: usize,
        cache_rate: usize,
        total: usize,
        cost: &'a str,
    },
    CostTokenReport {
        prompt: usize,
        completion: usize,
        cached: usize,
        cache_rate: usize,
        total: usize,
    },
    CostFree,
    CostUnattributed {
        tokens: u64,
    },

    // ── /usage command ──

    // ── /think command ──
    ThinkStatus {
        status: &'a str,
        budget: u32,
        provider: &'a str,
    },
    ThinkEnabled {
        budget: u32,
    },
    ThinkDisabled,
    ThinkBudgetSet {
        n: u32,
    },
    ThinkBudgetTooSmall {
        n: u32,
    },
    ThinkBudgetUsage,
    ThinkUsage,

    // ── /remember, /forget ──
    RememberUsage,
    ForgetUsage,

    // ── /background ──
    BackgroundUsage,

    // ── /init ──
    InitKickoff,
    InitCodeGraphTitle,
    InitCodeGraphBody,
    InitCodeGraphConfirm,
    InitCodeGraphCancel,
    InitCodeGraphBusy,
    InitCodeGraphSuccessTitle,
    InitCodeGraphSuccessBody,
    InitCodeGraphFailed,
    InitCodeGraphNoticeHint,

    // ── /cd ──
    CdWorkingDir {
        cwd: &'a str,
    },

    // ── /diff ──
    DiffFailed {
        error: &'a str,
    },

    // ── /upgrade ──
    /// Shown when `/upgrade` (or rollback) is invoked in a HarmonyBrew-managed
    /// build: self-update is disabled, point the user at `brew upgrade`.
    UpgradePackageManaged,
    UpgradeUnknownArg {
        arg: &'a str,
    },

    // ── /skills ──
    SkillsNone,
    SkillsAvailable,
    SkillUnknown {
        name: &'a str,
    },
    SkillsLoaded {
        names: &'a str,
    },

    // ── /mcp ──
    McpReloading {
        count: usize,
    },
    McpConnecting,
    McpConnectingServer {
        name: &'a str,
    },
    McpNoServersConfigured,
    McpClearedReconnecting,
    McpClearedNoServers,
    McpToolsUsage,
    McpServersHeader,
    McpReloadFailed {
        error: &'a str,
    },
    // /mcp login / logout
    McpOAuthLoginUsage,
    McpOAuthLogoutUsage,
    McpOAuthLoadConfigFailed {
        error: &'a str,
    },
    McpOAuthServerNotFound {
        server: &'a str,
    },
    McpOAuthStarting {
        server: &'a str,
    },
    McpOAuthSaved {
        provider: &'a str,
        server: &'a str,
    },
    McpOAuthFailed {
        error: &'a str,
    },
    McpOAuthTokenRemoved {
        server: &'a str,
    },
    McpOAuthNoToken {
        server: &'a str,
    },
    McpOAuthLogoutFailed {
        error: &'a str,
    },
    // /mcp trust / untrust
    McpProjectTrusted,
    McpProjectUntrusted,
    McpProjectNotTrusted,
    LspServerStarted {
        name: &'a str,
        ext: &'a str,
    },
    LspServerFailed {
        name: &'a str,
        ext: &'a str,
        error: &'a str,
    },

    // ── /worktree ──
    WorktreeUsage,
    WorktreeCreateUsage,
    WorktreeCreated {
        branch: &'a str,
        base: &'a str,
        path: &'a str,
    },
    WorktreeCreateFailed {
        error: &'a str,
    },
    WorktreeNoActive,
    WorktreeListFailed {
        error: &'a str,
    },
    WorktreeActiveHeader,
    WorktreeHasChanges,
    WorktreeClean,
    WorktreeCurrent,
    WorktreeDoneBack {
        path: &'a str,
    },
    WorktreeDoneMergeHint {
        branch: &'a str,
    },
    WorktreeNoSession,
    WorktreeCleanupUsage,
    WorktreeCleaned {
        branch: &'a str,
    },
    WorktreeCleanedSwitched {
        path: &'a str,
    },
    WorktreeCleanupUncommitted {
        branch: &'a str,
    },
    WorktreeCleanupFailed {
        error: &'a str,
    },

    // ── /help commands (custom commands subcommand) ──
    HelpCustomCommandsHeader,
    HelpCustomNone,
    HelpCustomCreateHint,
    HelpSourceGlobal,
    HelpSourceProject,

    // ── /setup ──
    /// Header line: "✅ Setup complete — 3 installed, 1 skipped, 0 failed · 120ms"
    SetupHeader {
        installed: usize,
        skipped: usize,
        failed: usize,
        duration_ms: u64,
    },
    /// "Installed:" section label in setup report.
    SetupInstalledLabel,
    /// "Skipped:" section label in setup report.
    SetupSkippedLabel,
    /// "Failed:" section label in setup report.
    SetupFailedLabel,
    /// Per-item installed row: "  ✓ skill:jeikcode-automation-recommender → /path"
    SetupInstalledRow {
        kind: &'a str,
        slug: &'a str,
        path: &'a str,
    },
    /// Per-item skipped row: "  - skill:xyz (hash match)"
    SetupSkippedRow {
        kind: &'a str,
        slug: &'a str,
        reason: &'a str,
    },
    /// Per-item failed row: "  × mcp:xyz — error message"
    SetupFailedRow {
        kind: &'a str,
        slug: &'a str,
        error: &'a str,
    },
    /// "💡 Tip: Run /setup …" — first-run hint shown above the prompt
    /// when the project has no setup state yet.
    CmdSetupTip,
    /// "Running jeikcode setup..." — shown while setup is in progress.
    CmdSetupRunning,
    /// `/setup` confirmation modal title.
    SetupConfirmTitle,
    /// `/setup` confirmation modal body explaining what will happen.
    SetupConfirmBody,
    /// `/setup` confirmation modal primary action label.
    SetupConfirmAccept,
    /// `/setup` confirmation modal cancel action label.
    SetupConfirmCancel,
    /// "✓ JeikCode environment re-initialized ({files} file(s) synchronized, {skills} skill(s) reloaded)"
    SetupReinitialized {
        files: usize,
        skills: usize,
    },
    /// "Skills reloaded — N available" — after setup completes and skills are reloaded.
    CmdSetupSkillsReloaded {
        count: usize,
    },
    /// "setup error: {e}" — when setup::run returns an error.
    CmdSetupError {
        error: &'a str,
    },
    /// "Running setup skill..." — after seeds installed and skill is auto-invoked.
    CmdSetupRunningSkill,
    /// "Setup skill not found..." — when the setup skill cannot be resolved or expanded.
    CmdSetupSkillMissing,

    // ── /plugin ──
    PluginUsage,
    PluginMarketplaceUsage,
    PluginInstallUsage,
    PluginInstallNotFound {
        plugin: &'a str,
    },
    PluginInstallAmbiguous {
        plugin: &'a str,
    },
    PluginUninstallUsage,
    PluginUninstallNotFound {
        plugin: &'a str,
    },
    PluginUninstallAmbiguous {
        plugin: &'a str,
    },
    PluginNoMarketplaces,
    PluginMarketplacesHeader,
    PluginNoInstalled,
    PluginInstalledHeader,
    PluginMarketplaceCloning {
        url: &'a str,
    },
    PluginMarketplaceRemoved {
        name: &'a str,
    },
    PluginMarketplaceRemoveFailed {
        error: &'a str,
    },
    PluginMarketplaceUpdating {
        name: &'a str,
    },
    PluginMarketplaceListFailed {
        error: &'a str,
    },
    /// Startup advisory: `count` installed plugins ship UNTRUSTED hooks that will
    /// not run until the user grants trust. `names` is a comma-joined plugin-name list.
    PluginHooksUntrusted {
        count: usize,
        names: &'a str,
    },
    PluginInstalling {
        plugin: &'a str,
        marketplace: &'a str,
    },
    PluginInstallingByName {
        plugin: &'a str,
    },
    PluginAlreadyInstalled {
        id: &'a str,
    },
    // Interactive `/plugin` manager modal.
    PluginMgrBrowse,
    PluginMgrAdd,
    PluginMgrRemove,
    PluginMgrInstalled {
        count: usize,
    },
    PluginMgrInstalledMark,
    PluginMgrInstalledStatus,
    PluginMgrInstallableStatus,
    PluginMgrInstallingStatus,
    PluginMgrUpdatingStatus,
    PluginMgrHintNav,
    PluginMgrHintToggle,
    PluginMgrHintRemove,
    PluginMgrHintUninstall,
    PluginMgrHintUrl,
    PluginMgrHintPending,
    PluginMgrHintUpdating,
    PluginMgrInstallingLabel,
    PluginMgrEmptyMarketplaces,
    PluginMgrEmptyPlugins,
    PluginMgrEmptyInstalled,
    PluginMgrCloning,
    PluginMgrInstalling {
        plugin: &'a str,
    },
    PluginMgrUpdating {
        plugin: &'a str,
    },
    PluginMgrEscToCancel,
    PluginMgrRemoveMarketplaceTitle,
    PluginMgrRemoveMarketplacePrompt {
        name: &'a str,
    },
    PluginMgrRemoveMarketplaceYes,
    PluginMgrRemoveMarketplaceNo,
    PluginMgrRemoveMarketplaceHint,
    // Scope selection screen.
    PluginScopeUser,
    PluginScopeUserDesc,
    PluginScopeProject,
    PluginScopeProjectDesc,
    PluginScopeLocal,
    PluginScopeLocalDesc,
    PluginScopeHint,
    PluginScopeUserShort,
    PluginScopeProjectShort,
    PluginScopeLocalShort,
    PluginActionUninstall,
    PluginActionUninstallDesc,
    PluginActionUpdate,
    PluginActionUpdateDesc,
    PluginActionDisable,
    PluginActionDisableDesc,
    PluginActionBack,
    PluginActionBackDesc,
    PluginUninstalled {
        plugin: &'a str,
        marketplace: &'a str,
    },
    PluginUninstallFailed {
        error: &'a str,
    },
    PluginListFailed {
        error: &'a str,
    },
    PluginReloadDone {
        skills: usize,
        warnings: usize,
    },
    /// Marketplace `add` completion toast. Emitted by `handle_plugin_job_event`
    /// for manual `/plugin marketplace add`. `count` is the number of plugins the
    /// marketplace exposes after cloning.
    PluginMarketplaceAdded {
        name: &'a str,
        commit: &'a str,
        count: usize,
        plugins: &'a str,
    },
    /// Marketplace `update` completion toast — HEAD actually moved. No-op
    /// pulls (HEAD unchanged) emit no toast at all so a quiet `git pull`
    /// doesn't spam the body region.
    PluginMarketplaceUpdated {
        name: &'a str,
        commit: &'a str,
    },
    /// Plugin `install` completion toast. `skipped` counts skills that the
    /// loader rejected (bad SKILL.md frontmatter, namespace collision, etc.);
    /// `show_details_hint` flips on the trailing "(Ctrl+O for details)"
    /// nudge when warnings exist and verbose mode is off.
    PluginInstallDone {
        plugin: &'a str,
        marketplace: &'a str,
        loaded: usize,
        skipped: usize,
        show_details_hint: bool,
    },
    PluginUpdateDone {
        plugin: &'a str,
        marketplace: &'a str,
        loaded: usize,
        skipped: usize,
        show_details_hint: bool,
    },
    SetupAutoReloaded {
        skills: usize,
        warnings: usize,
    },

    // ── Command descriptions (for help_text dynamic lookup) ──
    CmdDescWebui,
    /// Description of the /setup command in the slash-command menu:
    /// "Re-initialize JeikCode environment and configurations"
    CmdDescSetup,
    CmdDescNew,
    CmdDescSessions,
    /// OpenCode-style session switch confirmation (no slot numbers).
    SessionSwitched {
        short_id: &'a str,
    },
    /// Shown when user invokes hidden `/bg` — redirect to `/sessions`.
    BgUseSessionsInstead,
    CmdDescResume,
    CmdDescRename,
    CmdDescModel,
    CmdDescModelAdd,
    CmdDescProvider,
    CmdDescStatus,
    CmdDescConfig,
    CmdDescReload,
    CmdDescCd,
    CmdDescInit,
    CmdDescBg,
    CmdDescBackground,
    CmdDescDiff,
    CmdDescClear,
    CmdDescSession,
    CmdDescCost,
    CmdDescContext,
    CmdDescCompact,
    CmdDescRemember,
    CmdDescForget,
    CmdDescMemory,
    CmdDescMcp,
    CmdDescUndo,
    /// Description for the `/rewind` slash command — opens the checkpoint
    /// picker (same as the double-Esc gesture) to restore an earlier point.
    CmdDescRewind,
    CmdDescWorktree,
    CmdDescUpgrade,
    CmdDescPlan,
    CmdDescBuild,
    CmdDescAuto,
    CmdDescThink,
    CmdDescEffort,
    CmdDescHelp,
    CmdDescKeys,
    CmdDescLanguage,
    CmdDescQuit,
    CmdDescSkills,
    CmdDescPlugin,
    /// Description for the `/paste` slash command — pulls a clipboard
    /// image and attaches it as `[Image #N]`. Exists for Windows
    /// users whose Ctrl+V is swallowed by Windows Terminal / conhost
    /// before reaching the app, but works on every platform.
    CmdDescPaste,
    /// Description for the `/copy` slash command — copies a code block from the
    /// last reply to the clipboard, or with `/copy msg` the full reply markdown.
    CmdDescCopy,
    /// `/copy`: confirmation after a code block lands on the clipboard.
    CopyOk {
        lines: usize,
        chars: usize,
    },
    /// `/copy msg`: confirmation after the full reply markdown lands on the
    /// clipboard. Distinct from `CopyOk` so the hint says "reply" not "code
    /// block" — the user copied the whole message, not a fenced block.
    CopyOkMsg {
        lines: usize,
        chars: usize,
    },
    /// `/copy`: the last reply has no fenced code block to copy.
    CopyNoCodeBlock,
    /// `/copy msg`: the reply is empty/whitespace-only, so there is no message
    /// body to copy. Distinct from `CopyNoCodeBlock` so the hint can say
    /// "reply is empty" rather than "no code block".
    CopyMsgEmpty,
    /// `/copy N`: the requested index is out of range; `count` blocks exist.
    CopyBadIndex {
        count: usize,
    },
    /// `/copy`: the clipboard write failed (no arboard backend — headless/SSH).
    CopyFailed,
    /// Description for the `/save` slash command — exports the current
    /// conversation to a local markdown file.
    CmdDescSave,
    /// `/save`: the conversation was written to a file; `path` is the resolved
    /// path (display-only).
    SaveOk {
        path: &'a str,
    },
    /// `/save`: there are no conversation turns to export yet.
    SaveEmpty,
    /// `/save`: the filesystem write failed; `error` carries the underlying
    /// error message.
    SaveIoError {
        error: &'a str,
    },
    /// `/save`: the requested path's parent directory does not exist.
    SaveInvalidPath {
        path: &'a str,
    },
    /// `/save`: the target already exists and is NOT a markdown file — refused
    /// to overwrite it (likely a typo that would clobber source/config/data).
    SaveRefuseOverwrite {
        path: &'a str,
    },
    /// Hint shown after a code block is auto-copied to clipboard (issue #699).
    CodeBlockCopied,
    /// Description for the `/guide` slash command — JeikCode usage Q&A.
    CmdDescGuide,
    /// Description for the `/view` slash command — opens an overlay modal showing file content.
    CmdDescView,
    /// Description for the `/app` slash command — expose the session to the mobile App via relay.
    CmdDescApp,
    /// Description for the `/review` slash command — code review the current changes.
    CmdDescReview,
    /// Description for the `/goal` slash command — set an autonomous completion goal.
    CmdDescGoal,
    /// Description for the `/proxy` slash command — switch the outbound proxy mode.
    CmdDescProxy,
    /// Description for the `/todo` slash command — reprint the current task list.
    CmdDescTodo,
    /// Description for the `/schedule` slash command — list local scheduled tasks.
    CmdDescSchedule,
    /// Description for the `/desktop` slash command.
    CmdDescDesktop,
    /// `/desktop` — launching the found app (`name` = app, `path` = its location).
    DesktopOpening {
        name: &'a str,
        path: &'a str,
    },
    /// `/desktop` — app not found; point the user at the download URL.
    DesktopNotInstalled {
        url: &'a str,
    },
    /// `/desktop` — the app was found but the OS launch call failed.
    DesktopLaunchFailed {
        path: &'a str,
        err: &'a str,
    },
    /// `/todo` output when no todowrite call exists in the transcript yet.
    TodoNoList,
    /// `/todo` header line printed before the task list.
    TodoListHeader,
    /// `/todo add` used without any task text after it.
    TodoAddUsage,
    /// `/guide` menu header: "📖 JeikCode Guide — type /guide <question>"
    GuideMenuHeader,
    /// `/guide` menu: "Common topics:" section label
    GuideMenuTopics,
    /// `/guide` menu topic: getting started
    GuideMenuGettingStarted,
    /// `/guide` menu topic: switching models
    GuideMenuSwitchModel,
    /// `/guide` menu topic: using MCP
    GuideMenuMcp,
    /// `/guide` menu topic: skills and plugins
    GuideMenuSkills,
    /// `/guide` menu topic: memory feature
    GuideMenuMemory,
    /// `/guide` menu topic: background tasks
    GuideMenuBackground,
    /// `/guide` menu topic: context management
    GuideMenuContext,
    /// `/guide` menu topic: keyboard shortcuts
    GuideMenuKeybindings,
    /// `/guide` menu topic: configuration
    GuideMenuConfig,
    /// /guide menu tip: hint for users to type a question
    GuideMenuTip,
    /// /guide menu: documentation URL (optional; may be empty)
    GuideMenuDocUrl,
    /// `/guide`: plain fallback prompt when the optional "ask" skill is absent
    CmdGuideFallbackPrompt {
        question: &'a str,
    },
    /// `/guide`: ask skill install already in progress, please wait
    CmdGuideInstalling,
    /// `/guide`: ask skill not installed, triggering auto-install (legacy; unused)
    CmdGuideAutoInstall,
    /// `/guide`: auto-invoke completed, now answering
    CmdGuideAutoInvoke {
        topic: &'a str,
    },
    /// `/guide`: install succeeded but ask skill still not found
    CmdGuideSkillNotFound,
    /// `/guide`: install failed
    CmdGuideInstallFailed {
        error: &'a str,
    },
    /// `/paste` failed because the clipboard holds no image. Shown
    /// in scrollback as an error line so the user isn't left
    /// wondering whether the command did anything.
    CmdPasteNoImage,
    /// `/paste` on HarmonyOS (ohos): the system clipboard is not
    /// readable at all (arboard has no ohos backend, and the
    /// `ohos-pasteboard` CLI ships only in unreleased 7.0), so "no
    /// image" is misleading — point the user at the file-path workaround.
    CmdPasteNoImageOhos,

    // ── reasoning effort ──
    /// Rendered when the user tries to set reasoning_effort on a
    /// model that doesn't support it (only DeepSeek V4 / reasoner).
    ReasoningEffortNoEffect,

    // ── config save failed ──
    ConfigSaveFailed {
        error: &'a str,
    },

    // ── OnboardingWizard (multi-step first-run + `/welcome`). Spec:
    //    docs/superpowers/specs/2026-05-11-welcome-wizard-redesign-design.md
    OnboardingStepHeaderWelcome,
    OnboardingStepHeaderLanguage,
    OnboardingStepHeaderInstallCli,
    OnboardingStepHeaderSetup,
    OnboardingPanelTitle,
    OnboardingIntroVersionLine {
        v: &'a str,
    },
    OnboardingIntroBullet1,
    OnboardingIntroBullet2,
    OnboardingIntroBullet3,
    OnboardingIntroPressEnter,
    OnboardingIntroCtrlC,
    OnboardingIntroCompactTagline,
    OnboardingLanguageTitleBilingual,
    OnboardingLanguagePrompt,
    OnboardingLanguageOptionAuto,
    OnboardingLanguageOptionEn,
    OnboardingLanguageOptionZhCn,
    OnboardingSetupTitle,
    OnboardingInstallCliPrompt,
    OnboardingInstallCliYes,
    OnboardingInstallCliYesHint,
    OnboardingInstallCliNo,
    OnboardingInstallCliNoHint,
    OnboardingInstallCliInstalling,
    OnboardingInstallCliSuccess {
        path: &'a str,
    },
    OnboardingInstallCliFailed {
        error: &'a str,
    },
    OnboardingNavHint,
    OnboardingConfirmClear,
    CmdWelcomeDescription,

    /// Vision preprocessor success banner. Shown as a body line right
    /// after a VL turn finishes, in the form
    ///   `✓ VL recognised image, returned N chars`
    /// (English) /
    ///   `✓ VL 识别图片成功，返回 N chars`
    /// (zh-CN). The model key trails as a dim suffix in the renderer
    /// — kept out of this message so the wrapper styling stays
    /// renderer-side.
    VisionPreprocessSuccess {
        char_count: usize,
    },

    /// VL preprocessing failed — shown as a warning. `reason` is the underlying
    /// error; the driver restores the images so the user can retry.
    VisionPreprocessFailed {
        reason: &'a str,
    },

    /// TurnComplete separator summary stats, e.g.
    ///   `3 rounds · 2 tools · 285 tokens`
    /// Duration is rendered separately at the start of the separator in the
    /// accent colour; structural words (`rounds`/`tools`/`tokens`) localise.
    TurnSummary {
        turn_count: usize,
        tool_call_count: usize,
        total_tokens: usize,
        /// Cache-hit ratio over the turn's input, if reported. `Some(n)` appends
        /// `· n% cached`; `None` appends nothing.
        cached_pct: Option<u8>,
    },

    /// Turn-end summary when the turn terminated in an error (the red
    /// error line is rendered separately, just above this). Same stats
    /// as `TurnSummary` but with a ✗ marker and a neutral "stopped"
    /// label instead of a celebratory verb — otherwise an errored turn
    /// reads as `✓ Nailed it` right under its own error message.
    TurnSummaryError {
        turn_count: usize,
        tool_call_count: usize,
        total_tokens: usize,
        /// Short failure cause FOLDED into the separator (`✗ 已中断：<reason> · …`).
        /// Bound to the always-visible summary because the standalone mid-turn
        /// error line can be clobbered by a real terminal's Streaming→Idle redraw.
        /// `None` on resume replay (the reason is live-only, not persisted).
        reason: Option<&'a str>,
    },

    // ── OAuth login chrome (/login + /codingplan share these) ──

    // ── /context report ──
    CtxUsageHeader,
    CtxUsageNoTurns,
    CtxUsageWaiting,
    CtxProvider,
    CtxCtxName,
    CtxLabelSystemPrompt,
    CtxLabelSkillsPrompt,
    CtxLabelMcpPrompt,
    CtxLabelToolDefs,
    CtxLabelColdZone,
    CtxLabelMessages,
    CtxLabelFree,
    CtxMessagesInWindow {
        n: usize,
    },
    CtxSystemPromptHeader,
    CtxSystemPromptEmpty,
    /// Used in the "used/window tokens (pct)" line below the bar.
    CtxTokensSuffix,

    // ── /compact ──
    CompactNothingShort,
    CompactStarting,
    CompactInterrupted,
    CompactWindowTooSmall {
        window: &'a str,
        overhead: &'a str,
    },
    CompactModelDownshiftNote {
        from_window: &'a str,
        to_window: &'a str,
    },
    CompactUnavailableDuringSync,
    CompactUnavailableDuringResync,
    LocalRuntimeRestorePending,
    LocalRuntimeRestoreTimedOut,
    CompactNothingNoSavings {
        before: &'a str,
        after: &'a str,
    },
    CompactDropped {
        messages: usize,
        before: &'a str,
        after: &'a str,
    },
    /// Footer spinner label while a compaction's LLM summary runs (slow tier).
    Compacting,
    /// Spinner label variant when the compaction summary has stalled (>20s).
    CompactingSlow,
    /// Scrollback marker for a committed drain+summarize compaction (auto or
    /// manual). `messages` = exact count summarized; `before`/`after` = raw
    /// token-estimate strings (e.g. "48.2K") — the `~` marker is added by the
    /// i18n format string, not by the caller.
    CompactMarkDrain {
        messages: usize,
        before: &'a str,
        after: &'a str,
    },
    /// Scrollback marker for a committed in-place stub fold (tool results
    /// collapsed, no messages dropped). `saved` = raw token-estimate string;
    /// the `~` marker is added by the i18n format string, not by the caller.
    CompactMarkStub {
        saved: &'a str,
        /// 本地化后的折叠原因；空串表示未分类（保留旧文案）。
        reason: &'a str,
    },
    /// 仅原地折叠/截断场景的原因文案。
    CompactFoldReason(CompactFoldReason),
    /// Current auto-compaction threshold settings and config path (`/compact threshold`).
    CompactThresholdStatus {
        summary: &'a str,
        effective: &'a str,
        path: &'a str,
    },
    /// Confirmation after updating `/compact threshold <value>`.
    CompactThresholdUpdated {
        summary: &'a str,
        effective: &'a str,
        path: &'a str,
    },
    /// Error message for invalid `/compact threshold <value>` input.
    CompactThresholdInvalid {
        input: &'a str,
    },

    // ── /goal ──
    /// The full `/goal help` usage block (header + Usage + Notes).
    GoalHelp,
    /// `/goal` / `/goal status` while a goal is active. `condition` is the goal
    /// text; `round`/`mins`/`secs` are the live progress counters.
    GoalStatus {
        condition: &'a str,
        round: u32,
        mins: u64,
        secs: u64,
    },
    /// `/goal status` (or bare `/goal`) when no goal is active.
    GoalNoActive,
    /// Confirmation line after `/goal clear` (and its aliases).
    GoalCleared,

    /// Surfaced when the user pastes/attaches an image but the active
    /// model can't accept images AND no `vision_preprocessor_provider`
    /// is configured. `model` is the current model identifier.
    ModelNoImageSupport {
        model: &'a str,
    },

    /// Like `ModelNoImageSupport`, but a `vision_preprocessor_provider` IS
    /// configured — it just doesn't resolve (typo'd / removed name). Names the
    /// offending value so the user fixes the name instead of thinking they
    /// never set it. `model` = current model; `provider` = unresolvable value.
    VisionPreprocessorUnresolvable {
        model: &'a str,
        provider: &'a str,
    },
    /// User attempted to attach/paste more images than configured `max_single_request_images`.
    AttachMaxImagesLimit {
        limit: u32,
    },

    // ── --dangerously-skip-permissions / -y ──
    /// Scrollback warning banner when --dangerously-skip-permissions is active
    /// in TUI mode. Includes leading "⚠ " and trailing "\n".
    BypassWarningBanner,
    /// Headless-mode stderr warning when --dangerously-skip-permissions is active.
    BypassWarningHeadless,

    // ── admin / root privilege warning ──
    /// TUI scrollback warning when JeikCode is running as admin/root.
    /// Includes leading "⚠ " and trailing "\n".
    AdminWarningBanner,
    /// Headless-mode stderr warning when running as admin/root.
    AdminWarningHeadless,

    /// Confirmation hint after the first Ctrl+C on an empty buffer.
    /// "  (press Ctrl+C again to exit)\n" — leading indent + trailing
    /// newline are part of the template.
    CtrlCAgainToExit,

    /// Discovery hint after the first bare Esc on an empty idle buffer.
    /// A second Esc within the window rolls the conversation back a turn.
    /// "  (press Esc again to undo last turn)\n" — leading indent +
    /// trailing newline are part of the template.
    EscAgainToUndo,

    /// Footer discoverability hint shown while the input starts with `!` — a
    /// `!<cmd>` line runs a local shell command directly (user-invoked bash).
    BashInputHint,

    /// Footer affordance shown the instant the input is a BARE `!` (no command
    /// yet) — signals the user has entered `!` shell mode, before `BashInputHint`
    /// ("Enter to run…") takes over once a command is typed.
    ShellModeHint,

    /// Header for the transient list of mid-turn messages waiting for the next
    /// model/tool boundary. Also documents the Esc interrupt-and-send action.
    PendingMessagesTitle,
    /// Runtime termination prevented Esc-held messages from being replayed.
    PendingMessagesNotSent {
        count: usize,
    },

    /// Startup hint shown on terminals where Kitty CSI-u keyboard
    /// disambiguation isn't available, telling the user the
    /// guaranteed-works `\<Enter>` multi-line trick. Multi-line
    /// payload with leading indent + trailing paragraph break.
    HintMultiLineInput,

    // ── /bg (background sessions) ──
    /// Help text for `/bg help`. Multi-line string with leading indent
    /// and trailing newlines baked in.
    BgHelp,
    /// Empty state for `/bg list`.
    BgListEmpty,
    /// Table header for `/bg list`. Trailing newline baked in.
    BgListHeader,
    /// Row format for `/bg list`. `state` is the localised state label,
    /// `age` is the humanised age string, `summary` is the session name.
    BgListRow {
        slot: usize,
        short_id: &'a str,
        state: &'a str,
        age: &'a str,
        summary: &'a str,
    },
    /// Localised label for `RuntimeState::Running`.
    BgStateRunning,
    /// Localised label for `RuntimeState::Idle`.
    BgStateIdle,
    /// Localised label for `RuntimeState::Done`.
    BgStateDone,
    /// Localised label for `RuntimeState::Cancelled`.
    BgStateCancelled,
    /// Localised label for `RuntimeState::Error`.
    BgStateError,
    /// Age string: less than 60 seconds.
    BgAgeNow,
    /// Age string: minutes. `n` is the number of minutes.
    BgAgeMinutes {
        n: u64,
    },
    /// Age string: hours. `n` is the number of hours.
    BgAgeHours {
        n: u64,
    },
    /// Age string: days. `n` is the number of days.
    BgAgeDays {
        n: u64,
    },
    /// Error: too many background slots. `max` is the slot limit.
    BgSlotLimitReached {
        max: usize,
    },
    /// Output after `/bg` sends the current session to background.
    /// `new_id` is the new foreground session short id,
    /// `slot` is the background slot number,
    /// `old_id` is the backgrounded session short id,
    /// `state` is the localised runtime state.
    BgBackgroundCurrent {
        new_id: &'a str,
        slot: usize,
        old_id: &'a str,
        state: &'a str,
    },
    /// Error: invalid slot number. `slot` is the requested slot,
    /// `available` is the number of available slots.
    BgInvalidSlot {
        slot: usize,
        available: usize,
    },
    /// Error: background slot has no runtime client.
    BgNoRuntimeClient,
    /// Output after `/bg <N>` resumes a background session.
    /// `slot` is the resumed slot, `short_id` is the session short id.
    BgResumed {
        slot: usize,
        short_id: &'a str,
    },
    /// When resuming moves the previous foreground into a background slot.
    /// `slot` is the new background slot number.
    BgPreviousForegroundMoved {
        slot: usize,
    },
    /// Output after `/bg drop <N>`. `slot` is the dropped slot,
    /// `short_id` is the session short id.
    BgDropped {
        slot: usize,
        short_id: &'a str,
    },
    /// Output after `/background <task>` starts a one-shot task.
    /// `slot` is the background slot, `short_id` is the session short id.
    BgTaskStarted {
        slot: usize,
        short_id: &'a str,
    },
    /// Background task timed out. `secs` is the timeout in seconds.
    BgTaskTimedOut {
        secs: u64,
    },
    /// Background task internal error. `error` is the error message.
    BgTaskError {
        error: &'a str,
    },
    /// Background task was cancelled.
    BgTaskCancelled,
    /// Background task finished but produced no summary text.
    BgTaskNoSummary,

    // CLI jeikcode --help i18n
    CliAbout,
    CliAboutStatus,
    CliAboutUpgrade,
    CliHelpUpgradeForce,
    CliHelpUpgradeYes,
    CliHelpUpgradeBeta,
    CliHelpUpgradeMain,
    CliAboutList,
    CliHelpListChannel,
    CliAboutDown,
    CliHelpDownChannel,
    CliHelpDownVersion,
    CliAboutRollback,
    CliAboutMcp,
    CliAboutDaemon,
    CliAboutWebui,
    CliAboutServe,
    CliAboutAttach,
    CliAboutPlugin,
    CliAboutUninstall,
    CliAboutSetup,
    CliAboutHooks,
    CliAboutHooksList,
    CliAboutHooksTest,
    CliAboutHooksPaths,
    CliAboutPluginMarketplace,
    CliAboutPluginInstall,
    CliAboutPluginUninstall,
    CliAboutPluginList,
    CliAboutMarketplaceAdd,
    CliAboutMarketplaceRemove,
    CliAboutMarketplaceUpdate,
    CliAboutMarketplaceList,
    CliAboutMcpAdd,
    CliAboutMcpAddGithubOauth,
    CliAboutMcpLogin,
    CliAboutMcpLogout,
    CliHelpContinue,
    CliHelpResume,
    CliHelpInitialPrompt,
    CliHelpProvider,
    CliHelpModel,
    CliHelpLang,
    CliHelpConfig,
    CliHelpDir,
    CliHelpPrompt,
    CliHelpPromptFile,
    CliHelpVerbose,
    CliHelpDev,
    CliHelpDangerouslySkipPermissions,
    CliHelpForce,
    CliHelpPortDaemon,
    CliHelpClient,
    CliHelpIdleTimeout,
    CliHelpPortWebui,
    CliHelpHost,
    CliHelpUninstallYes,
    CliHelpUninstallPurge,
    CliHelpUninstallKeepData,
    CliHelpUninstallDryRun,
    CliAboutUninstallSimple,
    CliAboutUninstallAll,
    UninstallNoTty,
    UninstallConflict,
    UninstallIntro,
    UninstallRemovingBinary,
    UninstallConfigHeader {
        dir: &'a str,
    },
    UninstallNoConfig,
    UninstallKeepConfig,
    UninstallSummaryTitle,
    UninstallSummaryRemoveBinary,
    UninstallSummaryKeepConfig,
    UninstallSummaryRemoveConfig,
    UninstallContinue,
    UninstallAborted,
    UninstallKillFound {
        count: u64,
    },
    UninstallKillAsk,
    UninstallKillDeclined,
    UninstallAutoKilled {
        count: u64,
    },
    UninstallKillFailed {
        pid: u64,
        error: &'a str,
    },
    UninstallDryRun,
    UninstallWillRemove,
    UninstallWillKeep,
    UninstallKeptHint,
    UninstallRemoved,
    UninstallFailed,
    UninstallBackups,
    UninstallGroupBinary,
    UninstallGroupCredentials,
    UninstallGroupState,
    CliHelpMcpGlobal,
    CliHelpMcpDir,
    CliHelpMcpName,
    CliHelpHooksTestName,
    CliHelpPluginSpec,
    CliHelpMarketplaceUrl,
    CliHelpMarketplaceName,
    CliHelpMcpCommand,
    /// About for the built-in help subcommand.
    CliAboutHelp,

    // ── /usage modal ──

    // ── CodingRuntime provider init ──
    /// Frame for a provider/engine init failure surfaced to the driver.
    /// `detail` carries the underlying cause (often `GatewayAuthUnavailable`).
    ProviderInitFailed {
        detail: &'a str,
    },
    /// Calm advisory (yellow) for a SOURCE (open-source) build whose default
    /// provider is the JeikCode gateway: the request-signer is a placeholder, so
    /// no /login fixes it. Points at `/provider` (own api_key) or the official
    /// build. Replaces the red "模型初始化失败" that reads like a crash.
    ProviderInitSourceBuild,
    /// The configured `base_url` is an JeikCode gateway that this (open-source)
    /// build can't sign requests for. Points the user at the official binary
    /// or a plain OpenAI-compatible endpoint.
    GatewayAuthUnavailable {
        base_url: &'a str,
    },

    // ── streaming liveness (jeikcode-tuix spinner) ──
    /// Spinner hint shown when a streaming response has gone silent past the stall
    /// threshold. A silent stretch is OFTEN legitimate (slow first-byte prefill or
    /// long high-effort reasoning at large context), so the text makes NO judgment
    /// about speed — labelling it "slow" reads as a malfunction ("is it stuck?")
    /// when it usually isn't. The elapsed timer already conveys duration; this adds
    /// only the one thing not otherwise surfaced mid-stream — that esc cancels.
    StreamStalled,

    // ── legacy Windows console (conhost) one-shot hint ──
    /// Shown once at startup ONLY on the classic Windows console host
    /// (`TerminalCaps::legacy_conhost`), never on Windows Terminal or any
    /// other terminal. Legacy conhost snaps the viewport back to the bottom
    /// on every write, so the live footer repaint during a running task
    /// makes scrolling up to read history impossible until the task ends.
    /// This is a conhost limitation we don't fix in-app — the hint tells the
    /// user that scrolling resumes when the task finishes, and that Windows
    /// Terminal has no such limitation.
    ConhostScrollHint,
    /// Critical security warning shown in serve banner when bound to 0.0.0.0 without token.
    ServeNoTokenSecurityWarning,
    // ── kernel liveness / retry advisories (yellow notices) ──
    /// Empty 200 from the gateway; the kernel re-issues the request.
    AgentRetryEmpty {
        attempt: u32,
        max: u32,
        wait: u64,
    },
    /// The model streamed reasoning only, no visible answer; retried.
    AgentRetryThinking {
        attempt: u32,
        max: u32,
        wait: u64,
    },
    /// The adapter dropped unparseable chunks; retried with a distinct wording.
    AgentRetryMalformed {
        attempt: u32,
        max: u32,
        wait: u64,
    },
    /// No first token within the timeout; the request is re-issued.
    AgentRetryFirstToken {
        secs: u64,
        attempt: u32,
        max: u32,
    },
    /// Transient provider API error; the request is retried after a backoff.
    AgentRetryApi {
        reason: &'a str,
        wait: u64,
        attempt: u32,
        max: u32,
    },
    /// 统一重试：一次故障只弹一次，后续重试静默。
    AgentAutoRetry {
        max: u32,
    },
    /// 重试进度（可落盘）：同一条记录按 `attempt` 原地更新。
    AgentRetryProgress {
        attempt: u32,
        max: u32,
    },
    /// 流空闲卡死重试进度：区分连接断流与空闲超时。
    AgentRetryStallProgress {
        attempt: u32,
        max: u32,
        has_output: bool,
    },
    /// 连接断流/传输瞬断重试进度：区分连接断流与空闲超时。
    AgentRetryDropProgress {
        attempt: u32,
        max: u32,
        has_output: bool,
    },
    /// 重试成功恢复生成后的收口提示。
    AgentRetryRecovered {
        attempts: u32,
    },
    /// 自动重连耗尽后的流超时终态。
    AgentStreamTimeoutTerminal,
    /// 429 自动退避等待通知。
    AgentRateLimitedWaiting {
        secs: u64,
    },
    /// 429 配额/速率限制暂停终态。
    AgentRateLimitedPaused {
        detail: &'a str,
    },
    /// 已产生部分回复后流超时：保留部分内容，回合以超时结束。
    AgentStreamTimeoutPartialResponse,
    /// Context-pressure advisory before a request that is at/over the watermark.
    AgentOverWindow {
        estimate_k: u32,
        window_k: u32,
        buffer_k: u32,
    },
    /// Mid-turn context overflow; the kernel compacts then retries the round.
    AgentContextOverflow {
        round: u32,
        attempt: u32,
    },
    /// Upstream rejected historical cross-model reasoning/signature payload; stripping and retrying.
    AgentReasoningCompatFallback,
    /// Stripped retry succeeded; foreign reasoning isolated for current model without modifying history.
    AgentReasoningCompatRecovered,
    /// Stream went byte-idle; reconnecting.
    AgentStreamReconnecting {
        attempt: u32,
        max: u32,
    },
    /// The model's response hit the output ceiling.
    AgentResponseTruncated,
    /// A resumed snapshot has a version the kernel does not support.
    AgentUnsupportedSnapshot {
        version: u32,
        supported: u32,
    },
    /// A `pre_request` hook mutated the historical prefix (cache poison warning).
    AgentPreRequestNotAppendOnly {
        stored: usize,
    },
    /// Agent echo/tool loop course correction nudge.
    AgentEchoLoopNudge,
    /// Agent echo/tool loop terminal warning.
    AgentEchoLoopWarning,
    /// Terminal timeout: consecutive failures without receiving a first token.
    AgentModelHighLatencyTerminal {
        retries: u32,
        secs: u64,
    },
    /// Model exhausted retries returning unparseable responses.
    AgentExhaustedMalformed {
        max: u32,
    },
    /// Model exhausted retries returning only thinking, request over window (intro).
    AgentExhaustedThinkingOverWindowIntro {
        max: u32,
    },
    /// Model exhausted retries returning only thinking, request over window (size aware).
    AgentExhaustedThinkingOverWindowSize {
        max: u32,
        prompt_k: u32,
        window_k: u32,
    },
    /// Model exhausted retries returning only thinking (generic).
    AgentExhaustedThinkingGeneric {
        max: u32,
    },
    /// Model exhausted retries returning empty response, request over window (intro).
    AgentExhaustedEmptyOverWindowIntro {
        max: u32,
    },
    /// Model exhausted retries returning empty response, request over window (size aware).
    AgentExhaustedEmptyOverWindowSize {
        max: u32,
        prompt_k: u32,
        window_k: u32,
    },
    /// Model exhausted retries returning empty response (generic).
    AgentExhaustedEmptyGeneric {
        max: u32,
    },
    /// HTTP 429 status reason.
    AgentStatusRateLimited,
    /// HTTP 5xx / 529 status reason.
    AgentStatusUpstreamUnavailable,
    /// Model response timeout reason.
    AgentStatusResponseTimeout,
    /// Network connection failed reason.
    AgentStatusConnectionFailed,
    /// Account balance insufficient reason.
    AgentStatusInsufficientBalance,
    /// API key unauthorized reason.
    AgentStatusUnauthorized,
    /// Stream read interrupted and reconnect exhausted.
    StreamReadRetryExhausted {
        attempts: u32,
    },
    /// Stream read interrupted mid-response, preserving partial output to avoid replay.
    StreamReadPartialResponse,
    /// Stream read interrupted before any output; a neutral lead for the retry engine.
    StreamReadInterrupted,
    /// OS error 10054 (connection reset) proxy hint.
    StreamReadResetHint,
    /// Details prefix.
    StreamReadDetailsPrefix,
    /// User-visible warning notice when an echo loop is detected.
    AgentEchoLoopNotice {
        final_warning: bool,
    },
    /// Turn stopped due to repeated identical echo pattern.
    AgentEchoLoopTerminal {
        rounds: u32,
    },
    /// User-visible warning notice when an exact tool loop crosses the warning threshold.
    AgentToolLoopWarning {
        threshold: u32,
    },
    /// Turn stopped due to exact tool loop threshold.
    AgentToolLoopTerminal {
        threshold: u32,
    },
    /// Turn stopped due to repeated identical tool-call pattern.
    AgentRepeatLoopTerminal {
        rounds: u32,
    },
    /// User-visible warning notice when the explicit max_rounds cap is reached
    /// and the agent enters a tool-disabled soft-landing summary round.
    AgentMaxRoundsReached {
        cap: u32,
    },

    // ── Remote access HTTPS / TLS provisioning ──
    RemoteTlsEmptyDomain,
    RemoteTlsEmptyPath,
    RemoteTlsLogSelfSignedInit,
    RemoteTlsLogSelfSignedCa {
        ips: &'a str,
    },
    RemoteTlsLogSelfSignedSaved,
    RemoteTlsLogSelfSignedApply,
    RemoteTlsLogAcmeInit,
    RemoteTlsLogAcmeAccount {
        domain: &'a str,
    },
    RemoteTlsLogAcmePort80,
    RemoteTlsLogAcmePort80Fallback {
        port: u16,
        err: &'a str,
    },
    RemoteTlsLogAcmeTrigger,
    RemoteTlsLogAcmeCsr {
        domain: &'a str,
    },
    RemoteTlsLogAcmeApply,
    RemoteTlsLogCustomInit,
    RemoteTlsLogCustomRead {
        cert: &'a str,
        key: &'a str,
    },
    RemoteTlsLogCustomApply {
        hosts: &'a str,
    },
    RemoteTlsLogSucceeded,
    RemoteTlsLogStopped,
    RemoteTlsLogRestartInterrupted,
    RemoteTlsLogErrorLine {
        detail: &'a str,
    },
    RemoteTlsErrRestartInterrupted,
    RemoteTlsErrStopped,
    RemoteTlsErrNoIps,
    RemoteTlsErrCancelled,
    RemoteTlsErrCustomPathsMissing,
    RemoteTlsErrCustomNoHosts,
    RemoteTlsErrInvalidDomain,
    RemoteTlsErrAcmeTimeout {
        domain: &'a str,
    },
    RemoteTlsErrAcmeFailed {
        domain: &'a str,
    },
    RemoteTlsErrSavedVerify {
        detail: &'a str,
    },
    RemoteTlsErrReadFile {
        path: &'a str,
        detail: &'a str,
    },
    RemoteTlsErrPemInvalid {
        detail: &'a str,
    },
    RemoteTlsErrAcmeRequest {
        detail: &'a str,
    },
    RemoteTlsErrNeedSelfSigned,
    RemoteTlsErrMissingSelfSignedKey,
    RemoteTlsErrNoDomainConfigured,
    RemoteTlsErrNoAcmeCert {
        domain: &'a str,
    },
    RemoteTlsErrMissingAcmeKey {
        domain: &'a str,
    },
    StatusBgTasksBadge {
        count: usize,
    },
    BgTaskPromotedBadge {
        id: &'a str,
    },
    BgTaskDetachedBadge {
        id: &'a str,
    },
    BgTaskHandoffBadge {
        id: &'a str,
    },
    SysEventTaskCompleted,
    SysEventTaskFailed,
    SysEventUserTerminated,
    SysEventExternalKilled,
    SysEventHardTimeout,
    SysEventHardTimeoutWarning,
    SysEventDaemonRestarted,
    SysEventProgressPulse,
    SysEventTaskUpdate,
    TasksPanelHeader {
        foreground: usize,
        background: usize,
    },
    TasksPanelMore {
        count: usize,
    },
    CmdDescTasks,
    CmdDescProcess,
    TasksModalTitle,
    TasksModalEmpty,
    TasksModalHint,
    TasksLogTitle {
        id: &'a str,
    },
    TasksLogHint,
    TasksLogMissing,
    TasksAttachTitle {
        id: &'a str,
    },
    TasksAttachHint,
    TasksAttachUnavailable,
    TasksPtyAgentControlled,
    TasksAttachInputLabel,
    Sleeping,
    TasksPtyWaitingBadge,
    TasksPtyWaitingHint {
        count: usize,
    },
    TasksPtyTabHint,
    TasksPtyLockedHint,
    TasksPtyOwnerChanged,
    TasksPtyExited,
    TasksPtyMaskOn,
    TasksPtyMaskOff,
    TasksKillHint {
        id: &'a str,
    },
    TasksKilled {
        id: &'a str,
    },
    TasksKilling {
        id: &'a str,
    },
    TasksKillFailed {
        id: &'a str,
    },
    ProcessModalTitle,
    ProcessModalEmpty,
    ProcessModalHint,
    ProcessKindThinking,
    ProcessKindTool,
    ProcessKindEvent,
    TaskKindPromoted,
    TaskKindDetached,
    TaskKindHandoff,
    SystemEventOwnerUser,
    SystemEventOwnerAgent,
    SystemEventReason {
        detail: &'a str,
    },
    CacheEstimateMarker,
    CmdDescTokens,
    TokensModalTitle,
    TokensModalHint,
}
