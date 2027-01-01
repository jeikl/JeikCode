// Chat 主视图：消息时间线渲染、流式输出、工具调用展示、输入与发送、
// 技能 / @ 提及、权限卡、会话内搜索。
//
// 数据来源只有三条：`/chat/watch`（带 seq 的会话流）、`GET /sessions`（四个拉取
// 时机）、本地意图（乐观草稿）。身份与排序契约见
// `refactor-plan/canvas-message-plan-v2.md`：记录靠 `id` 认人、靠 `seq` 排队、
// 缓存靠 `revision` 设闸门。

import { VNode } from 'preact';
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'preact/hooks';
import { InputHistory, canNavigateInputHistory, inputHistoryKey } from '../lib/inputHistory';
import { isLoopbackHost, stripExtendedPathPrefix } from '../lib/displayPath';
import { resolveComposerEnterAction, resolveComposerEscapeAction, canEscapeRestoreLastTurn, isMobileComposer, tailQueuedCard, ESC_STOP_CONFIRM_WINDOW_MS, hasModelOutputSinceLastUser, lastUserMessageIsSteer } from '../lib/composerShortcuts';
import { createTimelineFollow } from '../lib/timelineFollow';
import {
  collapseComposerTextarea,
  doesDraftExceedSingleLine,
  estimateCompactSingleLineCapacity,
  isTouchSoftKeyboardDevice,
  measureElementTextWidth,
  resizeComposerTextarea,
  shouldMobileComposerBeCompact,
} from '../lib/composerLayout';
import { isSoftKeyboardOpen, subscribeSoftKeyboardOpen } from '../lib/viewport';

/** First paint / page size for long transcripts. Older messages load on demand.
 *  Hard cap: a tail must not grow past this when the cut falls mid-turn.
 *  Walking back to the opening question pulls a whole tool turn into the timeline. */
const HISTORY_PAGE = 48;
/**
 * 回前台增量续传的页大小。
 *
 * `after_seq` 是实时性最高的路径：只拉“离开期间新增的行”，**不设人为上限**，
 * 有多少拿多少（漏了会让直播尾巴孤悬在断层之后）。只用一个足够大的分页值
 * 避免服务端一次返回过多，而不人为截断。
 */
const DELTA_PAGE = 2000;
/** 「立即发送」程序化停止标记的有效期：后端 /chat/stop 的 stop_and_wait 上限仅 2.5s。 */
const PROGRAMMATIC_STOP_MARK_TTL_MS = 15000;
/** A displaced turn's operation id is a stronger, longer-lived identity than
 *  the legacy session mark; slow tools can finish well after 15s. */
const DISPLACED_TERMINAL_MARK_TTL_MS = 120000;
/** Survive a refresh: a late terminal for the displaced turn must still be
 *  recognized as programmatic, not as the user stopping the replacement turn. */
const PROGRAMMATIC_STOP_STORAGE_KEY = 'jeikcode.programmaticStopMark';

function readPersistedProgrammaticStopMark(): ProgrammaticStopMark | null {
  try {
    const raw = sessionStorage.getItem(PROGRAMMATIC_STOP_STORAGE_KEY);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as Partial<ProgrammaticStopMark>;
    if (
      typeof parsed?.sessionId === 'string' &&
      typeof parsed?.expiresAt === 'number' &&
      parsed.expiresAt > Date.now()
    ) {
      return {
        sessionId: parsed.sessionId,
        expiresAt: parsed.expiresAt,
        ...(typeof parsed.operationId === 'string' ? { operationId: parsed.operationId } : {}),
      };
    }
    sessionStorage.removeItem(PROGRAMMATIC_STOP_STORAGE_KEY);
  } catch {
    // sessionStorage unavailable / malformed: fall back to the in-memory mark.
  }
  return null;
}

function persistProgrammaticStopMark(mark: ProgrammaticStopMark | null): void {
  try {
    if (mark) sessionStorage.setItem(PROGRAMMATIC_STOP_STORAGE_KEY, JSON.stringify(mark));
    else sessionStorage.removeItem(PROGRAMMATIC_STOP_STORAGE_KEY);
  } catch {
    // Best effort; the in-memory mark still covers the same tab without a refresh.
  }
}
/**
 * 上一轮 done 后，判定「转向卡是否已被内核自然发出」的宽限窗口。
 * 内核会在轮末把残留 steer 缓冲落成新一轮；若本端同期把它改回 queue 再 drain，
 * 就是一次 POST 抢占/重启那一轮（同一条回答跑两遍）。必须在窗口后再定性。
 */
const STEER_NATURAL_DRAIN_GRACE_MS = 1500;
/**
 * 页面长时间隐藏（手机后台挂起、系统休眠）后才允许失焦重连 watch。
 * 短暂失焦（截图工具、切窗口回来）绝不断开重连：重连会强制后端重放整轮事件
 * （subscribe_live_with_replay），把已画完的正文/思考再落一遍。
 */
const WATCH_REATTACH_AFTER_HIDDEN_MS = 60000;
import { postChatPrompt, stopChat, postChatSteer, admitChatSteer, cancelChatSteer, postSystemNotify, getActiveChatSessions, getChatRuntime, getChatPending, watchChatSession, watchSessionView, SSEEvent, type SessionViewFrame, getSessionFreshness, getSessionTasks, killSessionTask, type TaskView, SessionDetail, SessionMetaWithProject, listProjectSessions, getModels, ModelInfo, ImageData, postLiveProvider, postLiveMode, getApprovalMode, getApprovalModeState, peekBootstrapCache, ApprovalMode, SessionMessage, SessionTokenUsage, SessionTurnOutline, getSkills, SkillInfo, getCommands, CommandInfo, listDir, changeDir, postConfigReload, postMcpReload, getMcpStatus, postLiveMcpTrust, postCommand, setDefaultProvider, uploadSessionFiles, pickDirectoryWithFallback, checkFsPath, stageLocalSessionFile, readDesktopDroppedFile, type CommandResult, type UploadProgress, UserInputRequestEvent, getChatQueue, saveChatQueue, claimChatQueue, releaseChatQueue, type QueuedMessageApiItem, patchSessionMessage, deleteSessionMessage, truncateSession, forkSession, type ProjectInfo, type SessionMutationEvent, getSessionRequestParams, patchSessionRequestParams, type SessionRequestParams, type SessionRequestParamsPatch } from '../api';
import {
  sessionViewStore,
  type SessionViewSnapshot,
  type TasksView,
} from '../lib/sessionViewStore';
import { ForkSessionPopover, executeForkSession, type ForkActionMode } from './chat/ForkSessionPopover';
import { pullSession } from '../lib/sessionPull';
import { InlineBubbleEditor } from './InlineBubbleEditor';
import {
  applyDraftSessionRequestPatch,
  buildChatPromptEffortSeed,
  buildChatPromptSessionRequestSeed,
  buildDraftSessionRequestParamsMap,
  type DraftSessionRequestOverrides,
} from '../lib/sessionRequestDraft';
import {
  estimateAllMessagesTokens,
  estimateMessageTokens,
  estimateSessionTokens,
  estimateTextTokens,
  formatTokenMetric,
  promptTokensBeforeLastUser,
  settleTokenUsage,
  contextBreakdownFromWireFields,
  type ContextBreakdown,
  type TokenUsage,
} from '../lib/tokenEstimate';
import {
  collectReplayModelPerfFrames,
  isReplayTelemetryFrame,
  reduceReplayContextBreakdown,
  reduceReplaySessionStatus,
  reduceReplayTokens,
  type ReplayTelemetryFrame,
} from '../lib/replayTelemetry';
import { formatMsgTime, formatMsgTimeFull, precedingUserTs } from '../lib/messageTime';
import { anchorForSteer, decideSteerPaint } from '../lib/steerAnchor';
import { imagesToPending, pendingImageData, sameImageSet } from '../lib/imageIdentity';
import { collectImageSrcs } from '../lib/imageGallery';
import { formatArgs } from '../lib/toolArgs';
import { unwrapMcpDisplayEvent, unwrapMcpHistoryMessage } from '../lib/mcpDisplay';
import { detachUnfinishedTodoFromLatestAssistant, freezeTodosIntoLastAssistant } from '../lib/todoMessages';
import {
  cacheMissingSettledAssistant,
  diskHasCanvasUser,
  lastUserPlain,
  reconcileSnapshotWithCache,
} from '../lib/sessionReconcile';
import { ImageLightbox, MsgImage, imageDataUrl } from './chat/ImageLightbox';
import { UserMessageView } from './chat/UserMessageView';
import { AssistantMessageView } from './chat/AssistantMessageView';
import { TurnKeyDetailsView } from './chat/TurnProcessCard';
import { projectTimelineForKeyDetails } from '../lib/processDisplay';
import { QueuedMessageCard } from './chat/QueuedMessageCard';
import { StatusRow } from './chat/StatusRow';
import { NoticeCard } from './chat/NoticeCard';
import { AttachmentTray } from './chat/AttachmentTray';
import { CwdPicker } from './CwdPicker';
import { SlashMenu } from './chat/SlashMenu';
import { AtMentionMenu } from './chat/AtMentionMenu';
import { JumpToBottomButton } from './chat/JumpToBottomButton';
import { MainTabStage } from './chat/MainTabStage';
import type { OpenDiffTab } from '../lib/openDiffTab';
import { ToolGroupView } from './chat/ToolViews';
import { messageFullText, messageText } from './chat/messageText';
import { ReasoningBlock } from './chat/ReasoningBlock';
import { SessionTodoPanel } from './chat/SessionTodoPanel';
import { RunningTasksPanel } from './chat/RunningTasksPanel';
import { SystemEventCard } from './chat/SystemEventCard';
import { TaskActionsContext, type OpenTaskLogPayload, type TaskActionsContextValue } from './chat/taskActionsContext';
import { backgroundKindToToolStatus } from '../lib/toolRows';
import { highlightText } from './chat/highlight';
import { DiffStatBadge, ToolArgPreview, ToolStatusIcon } from './chat/ToolBits';
import { AlertTriangle } from 'lucide-react';
import { ConfirmDialog, type ConfirmDialogIcon } from './ConfirmDialog';
import { showToast } from './Toast';
import {
  loadComposerDraft,
  saveComposerDraft,
  clearComposerDraft,
  getComposerDraftKey,
  loadBubbleEditDraft,
  saveBubbleEditDraft,
  clearBubbleEditDraft,
  type BubbleEditDraft,
} from '../lib/composerDraft';
import {
  parseSlashCommand,
  buildCommandMap,
  dispatchSlashCommand,
  buildSlashMenuItems,
  formatMcpStatusText,
  FRONTEND_COMMANDS,
  type SlashHandlers,
} from '../lib/slashCommands';
import { messageSearchableFullText as searchableMessageText, textMatchesSearch, toolMatchesSearch, type PendingChatSearchJump } from '../lib/canvasSearch';
import { normalizeCanvas as normalizeCanvasRows, reduceCanvas, type CanvasAction } from '../lib/canvas/canvasStore';
import { projectCanvas } from '../lib/canvas/project';
import { isCanvasEventAction, reduceCanvasEvent, type CanvasEventAction } from '../lib/canvas/actions';
import type { CanvasRecord as Message } from '../lib/canvas/records';
import { beginModeSwitch, completeModeSwitch, failModeSwitch, initModeState, modeForSessionOrigin } from '../lib/modeSwitch';
import { buildTurnNavItems, buildTurnNavItemsFromOutline, canLoadOlder, compactTurnNavText, computeEffectiveHasOlder, filterTurnNavItems, fullerOutline, hasOlderVisibleMessages, historyCursorFor, mergeServerWithLocalOutline, remainingUnloadedTurns, removeOutlineRowsById, resolveActiveTurnId, turnNavId, turnNavScrollTop, visibleOlderRemainingCount } from '../lib/turnNav';
import { foldCanvasTailWindow, snapOlderPageStart } from '../lib/canvasTailWindow';
import { randomUUID } from '../lib/randomId';
import {
  dispatchSystemNotification,
  isWindowAway,
  recordUserManualStop,
  recordUserSteer,
  showPermissionNotice,
  terminalKindFromDone,
} from '../lib/sessionNotify';
import { createPortal, memo } from 'preact/compat';
import { Markdown } from './Markdown';
import { ModelSelector } from './ModelSelector';
import { ModelPerfBadge } from './ModelPerfBadge';
import {
  consumePreActivationModelPerfEvent,
  isModelPerfReplayFrame,
  modelPerfStore,
} from '../lib/modelPerfStore';
import { ModeSelector } from './ModeSelector';
import { getPageZoom } from '../lib/pageZoom';
import {
  FLOATING_WIDGET_EDGE_GAP,
  FLOATING_WIDGET_POS_STORAGE_KEY,
  FLOATING_WIDGET_SIZE,
  LEGACY_FLOATING_WIDGET_POS_KEY,
  LEGACY_FLOATING_WIDGET_TOP_KEY,
  clampFloatingWidgetPos,
  moveFloatingWidget,
  parseFloatingWidgetPos,
  type FloatingWidgetPos,
} from '../lib/floatingWidget';
import { useBackdropDismiss } from '../lib/backdropDismiss';
import { onSoftRefresh } from '../lib/appRefresh';

// 动态懒加载非首屏必需的重型 Git / Diff 面板，削减初始 JS 主包体积，加速桌面端冷启动与弱网访问
import { dropEditorTabSnapshot, mainEditorStateKey } from '../lib/editorTabState';
import { dispatchOrQueueTerminalCommand, getSavedTerminalCount } from '../lib/terminalStorage';
import { dispatchOpenTaskLogInPreview, ensurePreviewOpenQueue, getSavedPreviewCount } from '../lib/previewStorage';
import { RightInspector, isRightPanelTab, type RightPanelTab } from './RightInspectorPanel';
import {
  fetchGitFileDiff,
  fetchGitWorkingDiff,
  fetchGitRepos,
  type GitCommitItem,
  type GitCommitFile,
  type GitStatusItem,
} from '../api';
import { lookupMarkdownGitFile } from '../lib/markdownGitFile';
import { useSettings } from '../settings';
import type { MsgKey } from '../i18n';
import {
  MAX_IMAGE_BYTES,
  MAX_IMAGE_MB,
  MAX_TOTAL_IMAGE_BASE64_BYTES,
  MAX_TOTAL_IMAGE_MB,
  adaptiveImageBudget,
  appendImagesWithinBudget,
  countPending,
  fileToImageData,
  formatUserMessageWithAttachments,
  imageBase64Bytes,
  isImageFile,
  isImageFileName,
  looksLikeHeif,
  normalizeMimeType,
  partitionDroppedDataTransfer,
  type PendingAttach,
  type PendingFile,
  type PendingImage,
  type PendingLocalPath,
} from '../lib/attachments';
import {
  collectClipboardFiles,
  copyTextAndImages,
  copyTextToClipboard,
  buildCopyHtml,
} from '../lib/clipboard';
import {
  applyAtMentionSelection,
  detectAtMentionRange,
  ensureActiveDescendantVisible,
  splitAtToken,
} from '../lib/atMention';
import {
  detectHashReferenceRange,
  hasReferenceLabel,
  mergeHashReferences,
  replaceHashReferenceRange,
  upsertHashReference,
} from '../lib/hashReference';
import {
  finalizeToolsAfterTurn,
  mergeToolStateIntoDiskRows,
  settleToolRow,
  toolResultStatus,
  withTrailingTodoList,
  type ToolRow,
  type MsgPart,
} from '../lib/toolRows';
import {
  jsonArgString,
  resolveToolDiffPreview,
  colorizeInlineJson,
  prettyToolText,
  toolCategory,
  toolGlyph,
  toolRendersAsDiff,
  isWritingTool,
  isViewOnlyShellDiff,
  computeToolDiffStats,
  frontendToolAlias,
  type DiffPreviewLine,
} from '../lib/toolDisplay';
import {
  applySubtaskProgress,
  settleSubtasksFromOutput,
  subtasksFromTaskArgs,
  subtaskCounts,
  taskArgsSummary,
} from '../lib/subtasks';
import {
  foldTodoToolCall,
  isTodoTool,
  liveTodoPanelItems,
  parseTodosFromOutput,
  placeArchivedTodos,
  reduceLiveTodo,
  settleLiveTodo,
  todoCallIdsFromMessages,
  todoCounts,
  type LiveTodoDocument,
  type TodoItem,
} from '../lib/todos';
import { displayPath, pathBasename, getRelativePathToProject } from '../lib/displayPath';
import { toolTouchesWorktree } from '../lib/gitRefresh';
import {
  getSessionCache,
  commitCanvasCache,
  deleteSessionCache,
  clearAllSessionCache,
  getMemorySession,
  flushPendingPersist,
  stripUnbackedProvisionalTurns,
  updateSessionCacheMeta,
} from '../lib/sessionCache';
import { gitStore, type GitProjectState } from '../lib/gitStore';
import { registerPerfCacheStats } from '../lib/perfMonitor';
import { isInternalHistoryAssistantMessage } from '../lib/historyMessages';
import { legacyUserTextsMatch as userTextsMatch, resolveEditable, resolveInternal, resolveUserDisplayText, stripInjectedRemindersForDisplay, stripSteerEnvelopeForDisplay, visibleUserText } from '../lib/wire/legacy';
import {
  deserializeQueuedCard,
  loadQueuedFromStorage,
  mergeQueuedCardState,
  mergeQueuedIntoDraft,
  saveQueuedToStorage,
  serializeQueuedCard,
  stashSessionQueued,
  restoreSessionQueued,
} from '../lib/queuedDraft';
import { arbitrateRevisionStamp, shouldApplyRevision, type RevisionStamp } from '../lib/stateRevision';
import {
  bumpSessionSendNowEpoch,
  classifyStopAliasOutcome,
  consumesProgrammaticStopMark,
  isCurrentSessionSendNowEpoch,
  isStaleProgrammaticStopFrame,
  isStaleTerminalForArmedTurn,
  isTurnHandoverProtected,
  runningTurnStopAliases,
  stopAliasAllowsNextTurn,
  summarizeStopAliasOutcomes,
  type ProgrammaticStopMark,
  type StopTurnOutcome,
} from '../lib/turnStop';
import { loadAppliedTodoCallIds, saveAppliedTodoCallIds } from '../lib/todoAppliedIds';
import {
  chatRecoveryPolicy,
  classifyChatDone,
  createLiveLifecycleState,
  isCurrentChatStream,
  liveDetachDisposition,
  reduceChatRecovery,
  resolveUserInputRequest,
  toolResultClearsUserInput,
  transcriptLatestUserInputIsResolved,
  transcriptToolCallIsResolved,
  stayOnNewSessionLanding,
  resumeTurnStartedAt,
  transcriptHasInFlightAssistant,
  transcriptHasOpenUserTurn,
  sessionAssignedClaimsLocalTurn,
  shouldKeepCachedTranscript,
  shouldClearCanvasOnSwitch,
  thisTabOwnsTurn,
  shouldLockSendAsDetached,
  isWatchTurnActivationEvent,
  resolveTokenCache,
  formatCacheHitRate,
  buildComposerContextMeter,
  createTokenCacheState,
  resetTokenCacheState,
  resolveActiveTurnTokenRestore,
  estimateLocalCached,
  estimateCacheFromHistoryPrompt,
  type TokenCacheState,
  estimatePrefixCached,
  clampCachedToPrompt,
  isStackedTurnBillingUsage,
  userMessageAlreadyOnCanvas,
  findPaintedUserRow,
  queueCardAlreadyDelivered,
  queueCardAlreadyOnCanvas,
  queueCardPresentInOutline,
  shouldAcceptUserFrame,
  findPendingSelfEchoIndex,
  dropSnapshotDuplicates,
  mergeAuthoritativeTail,
  findCausalGap,
  isTerminalNoticeAlreadyExplained,
  isErrorNoticeAlreadyRenderedForCurrentTurn,
  filterUnpersistedLocalNotices,
  mergeUnpersistedLocalNotices,
  reconcileUnpersistedLocalTail,
  isCancelledChatStopReason,
  type ChatRecoveryEvent,
  type ChatRecoveryState,
} from '../lib/chatTerminal';
import {
  collectTurnAssistantEnds,
  formatTurnElapsed,
  isSteerUserMessage,
  resolveDoneTurnElapsedMs,
  resumeTurnClockEpoch,
  rootTurnUserTs,
  stampLastAssistantElapsed,
  turnDurationMs,
} from '../lib/turnTimer';
import {
  effectiveTurnPausedMs,
  emptyTurnTimerPause,
  syncTurnTimerPause,
  type TurnTimerPauseState,
} from '../lib/turnTimerPause';
import { resolveLiveElapsedAnchor, standaloneStatusMode } from '../lib/compactionPhase';
import {
  acknowledgeLiveSteers,
  dropFoldedQueuedCards,
  pendingSteersToDraft,
  resolveLingeringSteers,
  type PendingLiveSteer,
} from '../lib/liveSteer';
import { onGlobalEvent } from '../lib/globalEvents';
import { SessionStore } from '../lib/canvas/sessionStore';
import { SessionStoreMap } from '../lib/canvas/sessionStoreMap';
import { resolveSessionLifecycle } from '../lib/sessionLifecycle';
import {
  isRunningProofFrame,
  resolveRuntimeBusyAction,
  resolveDoneConfirmation,
  serverRuntimeRunning,
  type ServerChatRuntime,
} from '../lib/serverRuntime';
import {
  acceptReplayFrame,
  createReplayFold,
  needsReplayDedup as needsReplayDedupFromFrame,
  replayFrameAnchor,
  replayFrameOnCanvas,
} from '../lib/replayFold';
import {
  bindUserMessageIdentity,
  foldLiveTodo,
  hydrateSession,
  paintAssistantReasoning,
  paintAssistantText,
  paintAssistantNotice,
  paintCachedAssistantDelta,
  paintUserMessage,
  placeRecoveredTurnUsers,
  mergeOlderMessages,
  unionOlderHistory,
  cachedHeadIsContiguous,
  resolveHistoryOffset,
  stampUserClientInputId,
  stampUserSourceIndex,
  steerInsertAfterAnchor,
  withAssistantIdentity,
  type TurnUserAnchor,
} from '../lib/sessionProjection';
import {
  drainPendingAnchoredNotices,
  enqueuePendingAnchoredNotice,
  hasNoticeAnchorInRows,
  systemNoticeActionFromWire,
  type SystemNoticeWire,
} from '../lib/canvas/actions';
import {
  clearStreamCursor,
  readStreamCursor,
  resolveAfterSeq,
  writeStreamCursor,
} from '../lib/streamCursor';
import {
  lastAssistantTextLen,
  ownsRunningLocalSend,
  shouldAdoptAuthoritativeTail,
  tailAssistantHasUnresolvedTools,
} from '../lib/chatSettle';
import { serverNowMs } from '../lib/serverClock';
import {
  canUseStreamMux,
  isMuxChatWatcherSubscribed,
  isMuxFallbackActive,
  probeMuxOnWakeup,
} from '../lib/streamMux';

/**
 * Freeze a todo snapshot onto the last assistant message's trailing `todo_list`
 * part. Used when the user starts the next turn (sticky → history) and when
 * caching a session that still has a live sticky panel.
 */

import { resolveSendNowSteerAction, type QueuedMessage } from '../lib/queuedMessage';

/** Concatenate all text segments (error-detection, skill-title, search, etc.). */
/** 图片集合相等（纯图片 / 空文本卡片无法用文本判定身份时使用）。 */

type SessionTokenSnapshot = {
  tokens: TokenUsage;
  cacheState: TokenCacheState;
  /** True when the snapshot came from provider telemetry or persisted server usage. */
  authoritative: boolean;
  /** Set by a committed compaction until the next REAL usage frame. A persisted
   *  turn stat can still report the pre-compaction size; this lets the smaller,
   *  newer compaction value win instead of snapping the meter back. */
  compacted?: boolean;
};

type RuntimeAuthoritySnapshot = {
  runtime: { running?: boolean; turn_id?: string | null } | null;
  running: boolean;
};

interface PermissionRequestEvent {
  type: 'permission_request';
  session_id: string;
  approval_id: string;
  tool_name: string;
  reason: string;
  call_id: string;
  arguments: unknown;
}

interface ChatProps {
  sessionId: string | null;
  /** 全局运行列表（Sidebar / Header 转圈同源）是否标记当前会话处于运行中。 */
  liveRunning?: boolean;
  /** 回传会话 id。`claimView=false` 表示只做侧栏/列表对齐，绝不切换当前视图
   *  （用户在 POST 飞行期间已切到别的会话时必须用这个模式，否则视图会被拽回）。 */
  onSessionId: (id: string, opts?: { claimView?: boolean }) => void;
  cwd: string;
  /** 当前项目的稳定 hash，用于隔离尚未分配 session id 的新建草稿。 */
  projectHash?: string;
  projects?: ProjectInfo[];
  onSelectSession?: (session: SessionMetaWithProject) => void;
  onPermission: (req: PermissionRequestEvent) => void;
  hasPendingPermission?: boolean;
  /** 审批已被解决时通知 App 清掉 /chat 的审批卡片：传 call_id 仅在匹配时清（工具已执行），
   *  传 null 则无条件清（回合 done/stopped/error 或用户中止——此时不可能再有待批准项）。 */
  onPermissionResolved?: (callId: string | null) => void;
  /** Metadata of the currently-active session (for loading history) */
  activeSession?: SessionMetaWithProject | null;
  /** 刷新后正按 URL 短 id 还原会话；为 true 时抑制新建落地页，避免闪屏。 */
  restoring?: boolean;
  /** /live turn 完成后通知 App 刷新侧栏列表（session 已落盘，列表需更新）。 */
  onTurnDone?: () => void;
  /** /live 回合运行态变化：侧栏/标题头转圈，与 `--host` 的 /chat/active 一致。 */
  onTurnRunningChange?: (sessionId: string | null, running: boolean) => void;
  /** 首条消息发出瞬间上报标题（取消息前 10 字），供 App 乐观插入侧栏，
   *  让会话即时出现；待后端落盘并自动命名后，列表刷新会换成真实标题。 */
  onOptimisticSession?: (title: string) => void;
  /** 打开工作目录选择器（cwd 面包屑已从顶栏移到输入框下方，由本组件渲染）。 */
  onOpenCwd?: () => void;
  /** 另一端（TUI /cd、worktree、其他 webui tab）切了工作目录：实时流送来 working_dir
   *  事件时上报新路径，供 App 更新 cwd 面包屑 + 侧栏目录过滤。 */
  onCwdChanged?: (dir: string) => void;
  /** AI 自动命名了当前会话：实时流送来 session_renamed 事件时上报新名称，
   *  供 App 更新顶部标题头，无需再发请求拉取会话列表。 */
  onSessionRenamed?: (name: string) => void;
  /** 上报是否处于落地（空对话）态，供 App 决定是否显示会话标题头。 */
  onLanding?: (landing: boolean) => void;
  /** 侧栏「技能」菜单选中的技能：变化时把 `/name ` 插入输入框。 */
  skillInsert?: { name: string; seq: number } | null;
  /** 打开会话侧栏（/sessions 命令）。 */
  onOpenSidebar?: () => void;
  /** 开始新会话（/new 命令）。 */
  onNewSession?: () => void;
  diffTabs?: any[];
  setDiffTabs?: (tabs: any[] | ((prev: any[]) => any[])) => void;
  activeMainTabId?: string;
  setActiveMainTabId?: (id: string) => void;
  /** 打开模型配置（和模型选择框绑在一起）。 */
  onOpenModelConfig?: () => void;
  /** 打开上下文与压缩配置（和上下文详情弹窗绑在一起）。 */
  onOpenContextConfig?: () => void;
  /** 打开模式配置（跳转到系统设置 -> Agent 模式）。 */
  onOpenModeSettings?: () => void;
  /** 当前会话的审批 / 提问，交给右下角通知栈，而不是居中弹层。 */
  onLiveReview?: (review: {
    sessionId: string | null;
    permission: { runtime_instance_id: string; generation: number; request_id: number; tool_name: string; reason: string; call_id: string; arguments: unknown } | null;
    userInput: UserInputRequestEvent | null;
  }) => void;
  /** 通知栈提交后清掉本会话的实时卡片。 */
  onBindReviewDismiss?: (fns: {
    permission: (runtimeInstanceId: string, generation: number, requestId: number, callId: string) => void;
    userInput: (requestId?: number) => void;
  }) => void;
  /** 从侧栏全局穿透搜索跳转进会话时自动唤起 Ctrl+F 并定位到指定消息/部件。 */
  pendingChatSearch?: PendingChatSearchJump | null;
  onConsumePendingChatSearch?: () => void;
}


// Mirror of the TUI's `display_tool_name` (event_loop/mod.rs): MCP wire names
// `mcp__server__tool` render as `mcp · server · tool`; everything else is
// snake_case → PascalCase (`read_file` → `ReadFile`). Keeps the webui's tool
// headers identical to the terminal instead of showing raw `mcp__…` names.

// 识别「技能/文档型」用户消息：首个非空字符是 markdown 标题、且内容较长。
// TUI 调用 /skill 时会把整段 SKILL.md 模板塞进用户消息，webui 历史里会把它
// 渲染成一大坨原文；命中则返回标题文本用作折叠徽章标签，否则返回 null（普通气泡）。


export function Chat({
  sessionId,
  liveRunning = false,
  onSessionId,
  cwd,
  projectHash = '',
  projects = [],
  onSelectSession,
  onPermission,
  hasPendingPermission = false,
  onPermissionResolved,
  activeSession,
  restoring,
  onTurnDone,
  onTurnRunningChange,
  onOptimisticSession,
  onOpenCwd,
  onCwdChanged,
  onLanding,
  skillInsert,
  onSessionRenamed,
  onOpenSidebar,
  onNewSession,
  diffTabs: externalDiffTabs,
  setDiffTabs: externalSetDiffTabs,
  activeMainTabId: externalActiveMainTabId,
  setActiveMainTabId: externalSetActiveMainTabId,
  onOpenModelConfig,
  onOpenContextConfig,
  onOpenModeSettings,
  onLiveReview,
  onBindReviewDismiss,
  pendingChatSearch,
  onConsumePendingChatSearch,
}: ChatProps) {
  const {
    t,
    escUndoEnabled,
    chatModifiedFileAction,
    processDisplayMode,
    maxSingleRequestImages,
    imageCompressionMode,
  } = useSettings();
  // Read by window-level keydown handlers that intentionally keep a stable
  // listener instead of re-subscribing on every settings change.
  const escUndoEnabledRef = useRef(escUndoEnabled);
  escUndoEnabledRef.current = escUndoEnabled;
  const [messages, setMessagesState] = useState<Message[]>([]);
  const [modelPickerOpenSignal, setModelPickerOpenSignal] = useState(0);
  const [forkTarget, setForkTarget] = useState<{
    anchorEl: HTMLElement;
    sourceIndex: number;
    messageId?: string;
    expectedText?: string;
    expectedRole: 'user' | 'assistant';
  } | null>(null);
  const [forkSubmitting, setForkSubmitting] = useState(false);
  const activeStoreRef = useRef<SessionStore<Message> | null>(null);
  if (!activeStoreRef.current) activeStoreRef.current = new SessionStore<Message>();
  /**
   * 画布唯一写入口。
   *
   * 所有 `setMessages(updater)` 先执行调用方逻辑，再按 `id` 归一：
   * 同一条消息只保留一个位置，后到帧只更新内容、绝不叠加。这是重放/竞态/
   * 跨端回写共用的唯一收敛点 —— 任何调用点都不需要自己再判重。
   */
  const setMessages = useCallback(
    (action: CanvasAction<Message> | CanvasEventAction) => {
      activeStoreRef.current!.replace(messagesRef.current);
      const next = activeStoreRef.current!.dispatch(action);
      // 最后一道防线：任何动作都不得把画布状态写成非数组，否则下一次 render
      // 在遍历 `messages` 时会抛 "is not iterable"，整页崩坏且无法发送。
      if (!Array.isArray(next)) return;
      messagesRef.current = next;
      setMessagesState(next);
    },
    [],
  );
  const composerDraftScope = { projectHash, cwd };
  const composerDraftScopeRef = useRef(composerDraftScope);
  const initialDraft = loadComposerDraft(sessionId, composerDraftScope);
  const [input, setInput] = useState(() => initialDraft?.text ?? '');
  const inputRef = useRef(input);
  inputRef.current = input;
  const [busy, setBusy] = useState(false);
  const [globalPreviewImage, setGlobalPreviewImage] = useState<string | null>(null);
  // 当前会话可切换的全部图片（灯箱「上一张 / 下一张」的数据源）。
  const [previewGallery, setPreviewGallery] = useState<string[]>([]);

  const collectCurrentSessionImages = useCallback((currentSrc?: string): string[] => {
    const roots = typeof document !== 'undefined'
      ? [
          document.querySelector('.messages-container'),
          ...Array.from(document.querySelectorAll('.input-thumbs, .inline-bubble-editor-attachments')),
        ]
      : [];
    // Include attachments from the message store as well as the rendered DOM:
    // a virtualized/collapsed history may not keep every <img> mounted, which
    // used to leave the lightbox with a one-image gallery and no next/prev.
    const historySrcs = messagesRef.current.flatMap((message) =>
      (message.images ?? []).map((image) => imageDataUrl(image)),
    );
    const pendingSrcs = pendingAttachRef.current
      .filter((item): item is PendingImage => item.kind === 'image' && !!item.image?.data)
      .map((item) => imageDataUrl(item.image));
    return collectImageSrcs(roots, currentSrc, [...historySrcs, ...pendingSrcs]);
  }, []);

  // 全局图片大图预览监听：捕获来自 Markdown/助理回复/附件中的任意图片点击
  useEffect(() => {
    const handleImg = (e: Event) => {
      const src = (e as CustomEvent<{ src?: string }>).detail?.src;
      if (!src) return;
      // 按画布与输入框 DOM 顺序收齐本会话图片（含用户附件、输入区待发图片与 Markdown 渲染图），
      // 并保证刚点开的这张一定在列表里，灯箱才能在电脑端与手机端都正确显示左右切换按钮。
      setPreviewGallery(collectCurrentSessionImages(src));
      setGlobalPreviewImage(src);
    };
    window.addEventListener('jeikcode:preview:image', handleImg);
    return () => window.removeEventListener('jeikcode:preview:image', handleImg);
  }, [collectCurrentSessionImages]);
  // Mirror of `busy` in a ref so pushCommandNotice can read it synchronously
  // without a stale closure (refs always reflect the latest render value).
  const busyRef = useRef(false);
  busyRef.current = busy;
  // Last content event (text/tool/user), not the 15s keepalive. Catch-up reads
  // the saved transcript when this goes quiet while the cursor is still blinking.
  const lastLiveContentRef = useRef<number>(Date.now());
  // Live turn stopwatch: epoch when the latest user message started this turn.
  // startTurnClock is idempotent so tool rounds / thinking / partial assistant
  // chunks do NOT reset to 0. Cleared (and stamped onto the last assistant
  // message) when the turn's final body returns / is cancelled.
  const [turnStartedAt, setTurnStartedAt] = useState<number | null>(null);
  const turnStartedAtRef = useRef<number | null>(null);
  const turnStartedAtIsLocalFallbackRef = useRef<boolean>(false);
  const turnStartedAtBySessionRef = useRef<Map<string, number>>(new Map());
  const turnPauseBySessionRef = useRef<Map<string, TurnTimerPauseState>>(new Map());
  const [turnTimerPause, setTurnTimerPause] = useState<TurnTimerPauseState>(() =>
    emptyTurnTimerPause(),
  );
  const pauseStorageKey = (sid?: string | null) => sid ?? '__new__';
  const prevSessionIdForPauseRef = useRef<string | null>(sessionId);
  function hydrateTurnPauseFromRuntime(
    sid: string,
    runtime: ServerChatRuntime | null | undefined,
  ) {
    if (!sid || !runtime || !runtime.running) return;
    if (
      runtime.paused_since_ms === undefined &&
      runtime.accumulated_paused_ms === undefined
    ) {
      return;
    }
    const next: TurnTimerPauseState = {
      pausedSinceMs:
        typeof runtime.paused_since_ms === 'number' && runtime.paused_since_ms > 0
          ? runtime.paused_since_ms
          : null,
      accumulatedPausedMs:
        typeof runtime.accumulated_paused_ms === 'number' && runtime.accumulated_paused_ms > 0
          ? runtime.accumulated_paused_ms
          : 0,
    };
    turnPauseBySessionRef.current.set(sid, next);
    if ((activeIdRef.current ?? sessionId) === sid) {
      setTurnTimerPause((cur) =>
        cur.pausedSinceMs === next.pausedSinceMs &&
        cur.accumulatedPausedMs === next.accumulatedPausedMs
          ? cur
          : next,
      );
    }
  }
  /** A real terminal ended the previous task. The next clock start must treat the
   *  following user row as a NEW root, even when it is a steer card. A programmatic
   *  stop (send-now while the turn is running) deliberately does NOT set this. */
  const terminalSeenBySessionRef = useRef<Set<string>>(new Set());
  const terminalAtBySessionRef = useRef<Map<string, number>>(new Map());

  const STEER_STORAGE_PREFIX = 'jeikcode:pending_steers:';
  const CLOCK_STORAGE_PREFIX = 'jeikcode:turn_clock:';

  function getStoredSteers(sid: string): PendingLiveSteer[] {
    try {
      if (typeof window === 'undefined' || !window.sessionStorage) return [];
      const raw = window.sessionStorage.getItem(STEER_STORAGE_PREFIX + sid);
      return raw ? JSON.parse(raw) : [];
    } catch { return []; }
  }
  function setStoredSteers(sid: string, steers: PendingLiveSteer[]) {
    try {
      if (typeof window === 'undefined' || !window.sessionStorage) return;
      if (steers.length > 0) window.sessionStorage.setItem(STEER_STORAGE_PREFIX + sid, JSON.stringify(steers));
      else window.sessionStorage.removeItem(STEER_STORAGE_PREFIX + sid);
    } catch {}
  }

  function getStoredTurnClock(sid: string): number | null {
    try {
      if (typeof window === 'undefined' || !window.sessionStorage) return null;
      const raw = window.sessionStorage.getItem(CLOCK_STORAGE_PREFIX + sid);
      const val = raw ? Number(raw) : null;
      return val && Number.isFinite(val) ? val : null;
    } catch { return null; }
  }
  function setStoredTurnClock(sid: string, ts: number | null) {
    try {
      if (typeof window === 'undefined' || !window.sessionStorage) return;
      if (ts != null) window.sessionStorage.setItem(CLOCK_STORAGE_PREFIX + sid, String(ts));
      else window.sessionStorage.removeItem(CLOCK_STORAGE_PREFIX + sid);
    } catch {}
  }

  // 当前会话的权威工作目录：优先使用当前会话自身的 working_dir，回退到传入的全局 cwd。
  // 防止多项目切换或新建会话时由于外层 cwd 暂时漂移导致把当前会话的消息发往错误目录。
  const effectiveWorkingDir = stripExtendedPathPrefix(
    (activeSession && activeSession.id === sessionId && activeSession.working_dir)
      ? activeSession.working_dir
      : cwd || '',
  );
  /** Mark an AUTHORITATIVE turn terminal (done/stopped/error), NOT a programmatic
   *  send-now stop. It tells the next clock start that the previous task completed. */
  function markTurnTerminal(sid?: string | null) {
    if (!sid) return;
    terminalSeenBySessionRef.current.add(sid);
    terminalAtBySessionRef.current.set(sid, serverNowMs());
    turnClockOperationBySessionRef.current.delete(sid);
  }

  function startTurnClock(sessionId?: string | null, explicitStartTs?: number) {
    // 同一 turn 内（含中途 steer / 立即发送的方向改变）绝不重置计时器。
    // 只有真正的 turn 终态会经由 finishTurnClock 清空 epoch，下一 turn 才会重新计时。
    if (turnStartedAtRef.current != null) return;
    const now = serverNowMs();
    const targetId = sessionId ?? activeIdRef.current;
    const afterTerminal = !!targetId && terminalSeenBySessionRef.current.has(targetId);
    const terminalAt = targetId ? terminalAtBySessionRef.current.get(targetId) : undefined;
    let epoch = explicitStartTs;
    let usedLocalFallback = false;
    if (epoch == null && targetId && !afterTerminal) {
      const stored = getStoredTurnClock(targetId);
      if (stored && stored > 0 && stored <= now) epoch = stored;
    }
    const lastCanvasMsg = messagesRef.current[messagesRef.current.length - 1];
    const canvasLooksSettledTurn =
      lastCanvasMsg?.role === 'assistant' && lastCanvasMsg.elapsedMs != null;
    if (epoch == null && !afterTerminal && !canvasLooksSettledTurn) {
      // 同一未结算回合内的恢复/中途 steer 要穿透到本轮最初提问；
      // 若上一回合已经结束，绝不能拿上一回合的提问时间戳当作新回合的起点。
      const lastUserTs = rootTurnUserTs(messagesRef.current, messagesRef.current.length, {
        penetrateSteers: true,
      });
      if (lastUserTs && Number.isFinite(lastUserTs) && lastUserTs > 0 && lastUserTs <= now) {
        epoch = lastUserTs;
      } else if (transcriptHasOpenUserTurn(messagesRef.current)) {
        epoch = resumeTurnClockEpoch(now, lastUserTs);
        usedLocalFallback = lastUserTs == null || !Number.isFinite(lastUserTs) || lastUserTs <= 0;
      }
    }
    if (epoch == null && (afterTerminal || canvasLooksSettledTurn)) {
      epoch = now;
      usedLocalFallback = true;
    }
    if (epoch == null || epoch > now) {
      epoch = now;
      usedLocalFallback = true;
    }
    turnStartedAtRef.current = epoch;
    turnStartedAtIsLocalFallbackRef.current = usedLocalFallback;
    if (targetId) {
      turnStartedAtBySessionRef.current.set(targetId, epoch);
      setStoredTurnClock(targetId, epoch);
      // The new task owns the clock now; a later steer inside it continues it.
      terminalSeenBySessionRef.current.delete(targetId);
      terminalAtBySessionRef.current.delete(targetId);
    }
    turnPauseBySessionRef.current.delete(pauseStorageKey(targetId));
    setTurnTimerPause(emptyTurnTimerPause());
    setTurnStartedAt(epoch);
  }
  function adoptTurnUserTs(ts?: number, force = false) {
    if (ts == null || !Number.isFinite(ts) || ts <= 0) return;
    const now = serverNowMs();
    const effectiveTs = ts > now ? now : ts;
    if (
      force ||
      turnStartedAtIsLocalFallbackRef.current ||
      turnStartedAtRef.current == null ||
      effectiveTs < turnStartedAtRef.current
    ) {
      turnStartedAtRef.current = effectiveTs;
      turnStartedAtIsLocalFallbackRef.current = false;
      setTurnStartedAt(effectiveTs);
      const sid = activeIdRef.current;
      if (sid) {
        turnStartedAtBySessionRef.current.set(sid, effectiveTs);
        setStoredTurnClock(sid, effectiveTs);
      }
    }
  }
  function finishTurnClock(opts?: { stamp?: boolean; sessionId?: string | null }) {
    const started = turnStartedAtRef.current;
    const targetId = opts?.sessionId ?? activeIdRef.current;
    const pauseKey = pauseStorageKey(targetId);
    const pauseSnapshot = turnPauseBySessionRef.current.get(pauseKey) ?? emptyTurnTimerPause();
    if (targetId && opts?.stamp !== false) {
      turnStartedAtBySessionRef.current.delete(targetId);
      setStoredTurnClock(targetId, null);
      turnPauseBySessionRef.current.delete(pauseKey);
    }
    turnStartedAtRef.current = null;
    turnStartedAtIsLocalFallbackRef.current = false;
    setTurnStartedAt(null);
    setTurnTimerPause(emptyTurnTimerPause());
    if (started == null || opts?.stamp === false) return;
    const now = serverNowMs();
    const pausedMs = effectiveTurnPausedMs(pauseSnapshot, now);
    const totalElapsed = Math.max(0, now - started - pausedMs);
    const stamped = stampLastAssistantElapsed(messagesRef.current, totalElapsed, now, { overwrite: true });
    messagesRef.current = stamped;
    if (targetId) {
      messageCacheRef.current.set(targetId, unionOlderHistory(stamped, messageCacheRef.current.get(targetId)));
    }
    setMessages({ type: 'replace', rows: stamped });
  }
  function stampAuthoritativeTurnElapsed(
    sid: string | null | undefined,
    elapsedMs: number | undefined,
    finishedAt?: number,
  ) {
    if (!sid || elapsedMs == null || !Number.isFinite(elapsedMs) || elapsedMs < 0) return;
    const stamp = (rows: Message[]) =>
      stampLastAssistantElapsed(rows, elapsedMs, finishedAt, {
        overwrite: true,
        authoritative: true,
      });
    const cached = messageCacheRef.current.get(sid);
    if (cached) {
      const next = stamp(cached);
      if (next !== cached) messageCacheRef.current.set(sid, next);
    }
    if (activeIdRef.current === sid) {
      const prev = messagesRef.current;
      const next = stamp(prev);
      if (next !== prev) {
        messagesRef.current = next;
        setMessages({ type: 'replace', rows: next });
      }
    }
  }
  function setBusyAndClock(next: boolean, explicitStartTs?: number, opts?: { stamp?: boolean }) {
    if (next) {
      startTurnClock(undefined, explicitStartTs);
      lastLiveContentRef.current = serverNowMs();
    } else {
      finishTurnClock(opts);
      clearPreparingTools(activeIdRef.current);
    }
    busyRef.current = next;
    setBusy(next);
  }

  /**
   * 服务端已确认「这个会话有回合 / 运行时控制器在跑」时点亮运行态。
   * 与 `deliver` / `steered` 的口径一致：只点亮本端视图或后台会话集合，绝不把
   * 其他会话的运行态写进当前视图的 busy。
   */
  function armRunningForSession(sid: string, explicitStartTs?: number) {
    if (!sid) return;
    localTurnSessionsRef.current.add(sid);
    if (activeIdRef.current !== sid) {
      if (!backgroundRunningSessionsRef.current.has(sid)) {
        backgroundRunningSessionsRef.current.add(sid);
        onTurnRunningChange?.(sid, true);
      }
      // A background loop that starts after an authoritative idle observation
      // must not be left without a watcher until the user switches back. The
      // old branch only marked the sidebar running and never reattached the
      // stream, so late steer/tool frames were invisible.
      const bgHash =
        projectHashBySessionRef.current.get(sid) ||
        viewedProjectHashRef.current ||
        '';
      const bgWatcher = sessionWatchersRef.current.get(sid);
      const bgWatcherAlive = !!bgWatcher && !bgWatcher.signal.aborted;
      if (bgHash && !bgWatcherAlive) {
        startDetachedHistoryPoll(bgHash, sid, sessionGenerationRef.current, { background: true });
      }
      return;
    }
    liveLifecycleRef.current = { running: true, terminalConsumed: false };
    const fgHash =
      projectHashBySessionRef.current.get(sid) ||
      activeSession?.project_hash ||
      viewedProjectHashRef.current ||
      '';
    const fgWatcher = sessionWatchersRef.current.get(sid);
    const fgWatcherAlive = !!fgWatcher && !fgWatcher.signal.aborted;
    const hasForegroundPost =
      abortRef.current !== null || activeStreamRequestIdRef.current !== null;
    if (fgHash && !fgWatcherAlive && !hasForegroundPost && canvasReadySessionIdRef.current === sid) {
      startDetachedHistoryPoll(fgHash, sid, sessionGenerationRef.current);
    }
    if (busyRef.current) return; // 已经在运行态：不重复广播。
    onTurnRunningChange?.(sid, true);
    setBusyAndClock(true, explicitStartTs);
    busyRef.current = true;
  }

  /**
   * 应用一次服务端权威运行态快照（`GET /chat/runtime`）。
   *
   * 只做两件事：把 busy 点亮，或在服务端确认空闲且没有在途 POST / 停止防抖
   * 时收尾。这里不是轮询入口：调用点只有会话装载/切换、页面重新可见或回到前台、
   * 以及终态确认这些「边沿」；运行中的后续变化由 activity 推送与直播帧自愈承担。
   */
  function applyServerRuntime(
    sid: string,
    runtime: ServerChatRuntime | null | undefined,
    opts?: { ensureIdleWatch?: boolean },
  ) {
    if (!sid || activeIdRef.current !== sid) return;
    if (typeof runtime?.revision === 'number') {
      const known = runtimeRevisionBySessionRef.current.get(sid) ?? -1;
      if (runtime.revision < known) return;
      runtimeRevisionBySessionRef.current.set(sid, runtime.revision);
      markRuntimeAuthoritative(sid);
    }
    const phase = runtime?.phase ?? runtime?.status;
    if (phase === 'compacting' && runtime?.running !== false) {
      // 刷新/重新聚焦后由服务端恢复压缩阶段：标记与计时起点必须一起恢复。
      setSessionCompacting(
        sid,
        true,
        runtime?.phase_started_at ?? runtime?.compaction_started_at ?? runtime?.started_at ?? undefined,
      );
      setSessionSleeping(sid, false);
    } else if (phase === 'sleeping' && runtime?.running !== false) {
      setSessionCompacting(sid, false);
      setSessionSleeping(sid, true);
    } else if (
      runtime &&
      runtime.running === false &&
      abortRef.current === null &&
      activeStreamRequestIdRef.current === null
    ) {
      // 只有权威空闲才结束阶段。在途 POST 尚未 admit 时旧快照仍报 idle，
      // 不能据此把刚点下的压缩/休眠标记抹掉。
      setSessionCompacting(sid, false);
      setSessionSleeping(sid, false);
    } else if (
      runtime &&
      Object.prototype.hasOwnProperty.call(runtime, 'phase') &&
      abortRef.current === null &&
      activeStreamRequestIdRef.current === null
    ) {
      // 新 daemon 显式返回 phase（null 也表示“当前不在压缩/休眠”）。revision 闸门
      // 已经保证旧快照不会覆盖刚点下的状态；这里可以安全结束幽灵标记。
      setSessionCompacting(sid, false);
      setSessionSleeping(sid, false);
    }
    const running = serverRuntimeRunning(runtime);
    const prevKnownOp = currentOperationBySessionRef.current.get(sid);
    const turnChanged =
      Boolean(runtime?.turn_id) &&
      runtime?.turn_id !== prevKnownOp &&
      !isCancelledOperation(sid, runtime?.turn_id);
    if (running) {
      suppressedIdleBySessionRef.current.delete(sid);
      clearTrailingHandoverIdleVerify(sid);
      if (runtime?.turn_id && !isCancelledOperation(sid, runtime.turn_id)) {
        noteTurnOperation(sid, runtime.turn_id);
        if (turnChanged) {
          cancelledTokenSessionsRef.current.delete(sid);
          modelPerfStore.unlockCancelled(sid);
        }
      }
      hydrateTurnPauseFromRuntime(sid, runtime);
    }
    const noForeground =
      abortRef.current === null && activeStreamRequestIdRef.current === null;
    const pendingHandover = isSessionTurnHandoverProtected(sid);
    const guarded = isSessionInManualStopGuard(sid);
    const action = resolveRuntimeBusyAction({
      serverRunning: running,
      busy: busyRef.current,
      hasForegroundSend: !noForeground,
      hasPendingTurnHandover: pendingHandover,
      inManualStopGuard: guarded,
    });
    const authStartedAt =
      typeof runtime?.compaction_started_at === 'number' && runtime.compaction_started_at > 0
        ? runtime.compaction_started_at
        : typeof runtime?.started_at === 'number' && runtime.started_at > 0
          ? runtime.started_at
          : undefined;
    if (action === 'arm') {
      if (runtime?.turn_id && authStartedAt !== undefined) {
        turnClockOperationBySessionRef.current.set(sid, runtime.turn_id);
      }
      armRunningForSession(sid, authStartedAt);
      return;
    }
    // 已处于 busy 时校准计时器：若换了新回合（turn_id 变更）或当前仍使用本地兜底时钟，强制拉齐到权威 started_at。
    if (running && authStartedAt !== undefined) {
      const clockOp = turnClockOperationBySessionRef.current.get(sid);
      const forceSyncClock =
        (Boolean(runtime?.turn_id) && clockOp !== runtime?.turn_id) ||
        (!hasRunningLocalSend(sid) && turnStartedAtIsLocalFallbackRef.current);
      if (runtime?.turn_id && forceSyncClock) {
        turnClockOperationBySessionRef.current.set(sid, runtime.turn_id);
      }
      adoptTurnUserTs(authStartedAt, forceSyncClock);
    }
    if (action === 'settle') {
      suppressedIdleBySessionRef.current.delete(sid);
      clearTrailingHandoverIdleVerify(sid);
      settleBusyFromAuthority(sid);
      return;
    }
    if (!running && pendingHandover && noForeground && !guarded) {
      // 本次权威查询为 idle，但当前正处于交接/未见首帧保护窗口而暂缓收尾：
      // 记录并在交接结束后做一次尾随复核，防止再无后续 activity 导致按钮与队列死锁。
      suppressedIdleBySessionRef.current.add(sid);
      scheduleTrailingHandoverIdleVerify(sid, 300);
      return;
    }
    if (!running && opts?.ensureIdleWatch && noForeground && !guarded && !pendingHandover) {
      settleBusyFromAuthority(sid);
    }
  }

  /**
   * 异步广播 `activity(running: false)` 没有 operation_id，在跨 SSE 流并发下可能晚于
   * 新回合 `/chat/watch` 的首帧到达（此时 `!frameSeen` 保护已解除）。
   * 收尾前向服务端 `/chat/runtime` 做一次权威确认，杜绝旧回合迟到广播误杀新回合。
   */
  function confirmActivityIdleFromAuthority(sid: string, opts?: { ensureIdleWatch?: boolean }) {
    if (!sid) return;
    const confirmOp = currentOperationBySessionRef.current.get(sid) ?? null;
    void fetchRuntimeAuthority(sid)
      .then(({ runtime, running }) => {
        // 仅当同一会话已换发更新回合（operation_id 变化）时才丢弃本次确认；
        // 用户切换到其他会话（sessionGenerationRef 递增）时绝不能放弃清理，否则切回会残留假 busy。
        if ((currentOperationBySessionRef.current.get(sid) ?? null) !== confirmOp) return;
        if (activeIdRef.current === sid) {
          applyServerRuntime(sid, runtime ?? { running }, opts);
          return;
        }
        if (running) {
          suppressedIdleBySessionRef.current.delete(sid);
          clearTrailingHandoverIdleVerify(sid);
          return;
        }
        if (isSessionTurnHandoverProtected(sid)) {
          suppressedIdleBySessionRef.current.add(sid);
          scheduleTrailingHandoverIdleVerify(sid, 300);
          return;
        }
        settleBackgroundSessionFromAuthority(sid);
      })
      .catch(() => {});
  }

  function settleBackgroundSessionFromAuthority(targetSid: string) {
    if (!targetSid || activeIdRef.current === targetSid) return;
    settleLostTurnTelemetry(targetSid);
    backgroundRunningSessionsRef.current.delete(targetSid);
    localTurnSessionsRef.current.delete(targetSid);
    onTurnRunningChange?.(targetSid, false);
    sessionWatchersRef.current.get(targetSid)?.abort();
    sessionWatchersRef.current.delete(targetSid);
    localActiveStreamsBySessionRef.current.delete(targetSid);
    // 后台会话只能使用其自身的项目桶 hash，绝不能误借当前前台视图的 `viewedProjectHashRef`（多项目会串桶）。
    const ph =
      projectHashBySessionRef.current.get(targetSid) ||
      (activeSession?.id === targetSid ? activeSession.project_hash : '') ||
      '';
    if (ph) void syncSessionCacheFromDisk(ph, targetSid);
  }

  /** 服务端确认空闲后的统一收尾：停表、释放运行集、落盘并重新挂上待机 watch。 */
  function settleBusyFromAuthority(sid: string) {
    if (!sid) return;
    settleLostTurnTelemetry(sid);
    localTurnSessionsRef.current.delete(sid);
    backgroundRunningSessionsRef.current.delete(sid);
    const ph =
      projectHashBySessionRef.current.get(sid) ||
      viewedProjectHashRef.current ||
      activeSession?.project_hash ||
      '';
    if (ph) {
      settleToIdleWatch(ph, sid, sessionGenerationRef.current);
    } else {
      setBusyAndClock(false);
      busyRef.current = false;
      onTurnRunningChange?.(sid, false);
    }
  }
  const [chatRecovery, setChatRecovery] = useState<ChatRecoveryState>('ready');
  const chatRecoveryRef = useRef<ChatRecoveryState>('ready');
  chatRecoveryRef.current = chatRecovery;
  const recoveryPolicy = chatRecoveryPolicy(chatRecovery);

  function transitionChatRecovery(event: ChatRecoveryEvent): ChatRecoveryState {
    const next = reduceChatRecovery(chatRecoveryRef.current, event);
    chatRecoveryRef.current = next;
    setChatRecovery(next);
    return next;
  }
  // True for the entire duration of a /compact postCommand await so sendMessage
  // can refuse to fire while the session .json is being rewritten on disk.
  const compactingRef = useRef(false);
  const compactingSessionsRef = useRef<Set<string>>(new Set());
  const sleepingSessionsRef = useRef<Set<string>>(new Set());
  /** sync 模式 /compact 的“正在压缩”占位行：提交完成后再撤回，
   *  真正的标记由提交成功的 `/live` Warning 提供。 */
  const compactPendingNoteRef = useRef<Message | null>(null);
  // AI 执行中输入的消息排队于此，待当前回合 done 后依次自动发送（对齐 VSCode 插件）。
  // 初始化即从硬盘（localStorage）中水合恢复当前会话的队列消息（含未消费的转向消息），
  // 杜绝刷新页面时卡片瞬间丢失。
  const [queued, setQueuedState] = useState<QueuedMessage[]>(() => {
    try {
      const sid = sessionId;
      if (sid) {
        const map = loadQueuedFromStorage<QueuedMessage>();
        return map.get(sid) ?? [];
      }
    } catch {}
    return [];
  });
  const queuedRef = useRef(queued);
  queuedRef.current = queued;
  /**
   * Esc 双击停止的待确认态：仅当前会话的当前运行回合内有效。
   * 第一次 Esc 只提示（高亮停止按钮），窗口内第二次才真正停止。
   */
  const escStopArmedRef = useRef<{ sid: string | null; at: number } | null>(null);
  const escStopArmedTimerRef = useRef<number | null>(null);
  const [escStopArmed, setEscStopArmed] = useState(false);
  // 武装期间用户继续按键或点击别处即撤销确认，避免下一次 Esc 误停。
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') disarmEscStop();
    };
    const onPointer = () => disarmEscStop();
    window.addEventListener('keydown', onKey, true);
    window.addEventListener('pointerdown', onPointer, true);
    return () => {
      window.removeEventListener('keydown', onKey, true);
      window.removeEventListener('pointerdown', onPointer, true);
      if (escStopArmedTimerRef.current != null) {
        window.clearTimeout(escStopArmedTimerRef.current);
        escStopArmedTimerRef.current = null;
      }
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  /**
   * 需要接管键盘焦点的待发卡片 id：用户在输入框按回车生成卡片后，卡片按钮
   * 立刻获得焦点，方向键即可在「转向 / 立即发送 / 取消」之间移动、回车即点击。
   */
  const [focusCardId, setFocusCardId] = useState<string | null>(null);
  const queuedBySessionRef = useRef<Map<string, QueuedMessage[]>>(loadQueuedFromStorage());
  // 「立即发送」发起的程序化停止标记：命中后旧回合的 stopped 终态不得再把其余排队卡片回吐到输入框。
  const programmaticStopMarkRef = useRef<ProgrammaticStopMark | null>(null);
  /** Daemon capability list from the last session detail. New daemons advertise
   *  `terminal_operation_id`; the local stop mark is only a legacy fallback. */
  const serverCapsRef = useRef<string[]>([]);
  // Refresh during the stop → start transition loses the in-memory mark. Restore
  // it once so a late terminal for the displaced turn is still classified as
  // programmatic, not as the user stopping the replacement turn.
  useEffect(() => {
    if (!programmaticStopMarkRef.current) {
      programmaticStopMarkRef.current = readPersistedProgrammaticStopMark();
    }
  }, []);
  // Client correlation id of the turn currently owning each session. The
  // daemon stamps terminal frames with the same id; a late terminal from a
  // displaced turn is ignored instead of clearing the replacement turn.
  const currentOperationBySessionRef = useRef<Map<string, string>>(new Map());
  const cancelledOperationIdsBySessionRef = useRef<Map<string, Set<string>>>(new Map());
  const turnClockOperationBySessionRef = useRef<Map<string, string>>(new Map());
  /** 执行态 revision 闸门：只接受更高的 runtime_activity / /chat/runtime 快照。 */
  const runtimeRevisionBySessionRef = useRef<Map<string, number>>(new Map());
  /** 该会话已从服务端拿到带 revision 的执行态；只有这类会话才忽略旧 activity。 */
  const runtimeAuthoritativeBySessionRef = useRef<Set<string>>(new Set());
  /** Forces the queue-drain effect to re-evaluate once runtime authority lands. */
  const [runtimeAuthorityEpoch, setRuntimeAuthorityEpoch] = useState(0);
  const runtimeAuthorityFetchRef = useRef<Map<string, Promise<RuntimeAuthoritySnapshot>>>(new Map());
  function markRuntimeAuthoritative(sid: string) {
    if (runtimeAuthoritativeBySessionRef.current.has(sid)) return;
    runtimeAuthoritativeBySessionRef.current.add(sid);
    setRuntimeAuthorityEpoch((epoch) => epoch + 1);
  }
  function fetchRuntimeAuthority(sid: string): Promise<RuntimeAuthoritySnapshot> {
    const key = `${sid}|${currentOperationBySessionRef.current.get(sid) ?? ''}`;
    const existing = runtimeAuthorityFetchRef.current.get(key);
    if (existing) return existing;
    const promise = getChatRuntime(sid)
      .then((runtime) => ({ runtime, running: serverRuntimeRunning(runtime) }))
      .catch(() => getActiveChatSessions()
        .then((actives) => ({ runtime: null, running: actives.includes(sid) }))
        .catch(() => ({ runtime: null, running: false })))
      .finally(() => {
        if (runtimeAuthorityFetchRef.current.get(key) === promise) {
          runtimeAuthorityFetchRef.current.delete(key);
        }
      });
    runtimeAuthorityFetchRef.current.set(key, promise);
    return promise;
  }
  function recordCancelledOperation(sid: string | null | undefined, operationId: string | null | undefined) {
    if (!sid || !operationId) return;
    let set = cancelledOperationIdsBySessionRef.current.get(sid);
    if (!set) {
      set = new Set();
      cancelledOperationIdsBySessionRef.current.set(sid, set);
    }
    if (set.size >= 32) {
      const oldest = set.values().next().value;
      if (oldest !== undefined) set.delete(oldest);
    }
    set.add(operationId);
  }
  function isCancelledOperation(sid: string | null | undefined, operationId: string | null | undefined): boolean {
    if (!sid || !operationId) return false;
    if (cancelledTokenOperationRef.current.get(sid) === operationId) return true;
    return cancelledOperationIdsBySessionRef.current.get(sid)?.has(operationId) ?? false;
  }
  function shouldDropStaleUserFrame(
    sid: string | null | undefined,
    echoedOperation: string | null | undefined,
    isReplay: boolean,
  ): boolean {
    if (!sid) return false;
    if (echoedOperation && isCancelledOperation(sid, echoedOperation)) return true;
    const activeOperation = currentOperationBySessionRef.current.get(sid);
    // 只有「重连回放帧」且当前端已有在跑的更新回合/活跃操作时，不同 operation 才可能是旧回合迟到回放；
    // 实时直播（!isReplay）的 user 帧代表服务端刚准入的新回合，异地切过来发消息必须立即接管。
    if (
      isReplay &&
      echoedOperation &&
      activeOperation &&
      echoedOperation !== activeOperation &&
      (hasRunningLocalSend(sid) || activeTokenTurnsRef.current.has(sid))
    ) {
      return true;
    }
    return false;
  }
  function noteTurnOperation(sid: string | null | undefined, operationId: string | null | undefined) {
    if (!sid || !operationId) return;
    if (isCancelledOperation(sid, operationId)) return;
    const cancelledOperation = cancelledTokenOperationRef.current.get(sid);
    if (cancelledOperation && cancelledOperation !== operationId) {
      // 权威的新 operation 是解除取消保护的唯一证据；旧 operation 的回声无效。
      cancelledTokenOperationRef.current.delete(sid);
      cancelledTokenSessionsRef.current.delete(sid);
    }
    currentOperationBySessionRef.current.set(sid, operationId);
  }
  function isTerminalFromOtherTurn(
    event: { operation_id?: string; session_id?: string },
    sid: string | null | undefined,
  ): boolean {
    const operationId = event.operation_id;
    // Legacy daemons do not stamp terminals: keep the previous classification.
    if (!operationId) return false;
    const target = sid ?? event.session_id;
    const current = target ? currentOperationBySessionRef.current.get(target) : undefined;
    if (!current) return false;
    return current !== operationId;
  }
  /** 本实例正在 HTTP 飞行中（尚未被服务端 `/chat/queue` 确认）的卡片身份集合。
   *  仅对这些由本标签页发起且在途的卡片做防闪烁保留；其它端撤回（Esc/取消）或已消费的卡片
   *  一旦从服务端队列消失，收到 `queue_updated` 时必须立即从本端同步移除。 */
  const localUnsyncedQueueIdsRef = useRef<Set<string>>(new Set());
  // Per-session steer submission chain. A second card clicked while the first
  // POST is in flight must not race its `/chat/steer/admit`; server-side
  // admission order is the queue/click order the kernel folds.
  const steerSubmitChainRef = useRef<Map<string, Promise<void>>>(new Map());
  /** One deterministic replay of a server-owned `steering` card per page. */
  const steerReplayAttemptedRef = useRef<Set<string>>(new Set());
  function queueCardSyncKey(item: { id: number | string; clientInputId?: string }): string {
    return item.clientInputId || String(item.id);
  }
  /**
   * 队列三处一致性写入的唯一出口：内存会话映射 + localStorage + 后端 `/chat/queue`。
   * 任何队列变更都必须走这里，否则刷新/换端时后端旧副本会把已出队的卡片复活。
   */
  function persistSessionQueue(sid: string, next: QueuedMessage[]) {
    if (next.length > 0) {
      queuedBySessionRef.current.set(sid, [...next]);
    } else {
      queuedBySessionRef.current.delete(sid);
    }
    saveQueuedToStorage(queuedBySessionRef.current);
    const inFlightKeys = next.map(queueCardSyncKey);
    for (const key of inFlightKeys) localUnsyncedQueueIdsRef.current.add(key);
    const baseRevision = queueRevisionBySessionRef.current.get(sid);
    // Never issue an unconditional whole-list write while the server snapshot is
    // still loading. The next authoritative queue read will merge and flush these
    // local changes with its revision.
    if (baseRevision === undefined) {
      refreshQueuedFromServer(sid);
      return;
    }
    if (next.length === 0 && queueEmptyWriteInFlightRef.current.has(sid)) return;
    if (next.length === 0) queueEmptyWriteInFlightRef.current.add(sid);
    void saveChatQueue(
      sid,
      next.map(serializeQueuedCard) as QueuedMessageApiItem[],
      baseRevision,
    )
      .then((result) => {
        queueRevisionBySessionRef.current.set(sid, result.revision);
        if (result.conflict) {
          // Keep local mutations marked until the conflict snapshot has merged
          // them and a CAS retry succeeds.
          refreshQueuedFromServer(sid);
        } else {
          for (const key of inFlightKeys) localUnsyncedQueueIdsRef.current.delete(key);
        }
      })
      .catch(() => {})
      .finally(() => {
        if (next.length === 0) queueEmptyWriteInFlightRef.current.delete(sid);
      });
  }

  function setQueuedLocal(next: QueuedMessage[]) {
    queuedRef.current = next;
    const sid = activeIdRef.current;
    if (sid) {
      if (next.length > 0) queuedBySessionRef.current.set(sid, [...next]);
      else queuedBySessionRef.current.delete(sid);
      saveQueuedToStorage(queuedBySessionRef.current);
    }
    setQueuedState(next);
  }

  /**
   * 定向更新某个会话的队列：前台就是该会话时走响应式 `setQueued`，否则只改该会话缓存；
   * 两条路都会镜像到 localStorage 与后端 `/chat/queue`，保证跨会话操作后三处依旧一致。
   */
  function updateQueuedForSession(
    sid: string | null | undefined,
    updater: (items: QueuedMessage[]) => QueuedMessage[],
  ) {
    if (!sid) return;
    if (activeIdRef.current === sid) {
      setQueued(updater);
      return;
    }
    persistSessionQueue(sid, updater(queuedBySessionRef.current.get(sid) ?? []));
  }

  function setQueued(
    update: QueuedMessage[] | ((current: QueuedMessage[]) => QueuedMessage[]),
  ) {
    // SSE callbacks can run before Preact commits the next render. Keep the ref
    // authoritative synchronously so a reconnect snapshot cannot miss a just-
    // queued message and accidentally drain it under an unknown terminal.
    const next = typeof update === 'function' ? update(queuedRef.current) : update;
    queuedRef.current = next;
    const sid = activeIdRef.current;
    if (sid) persistSessionQueue(sid, next);
    setQueuedState(next);
  }

  /**
   * 权威卡片队列落地（跨端广播 / 本会话 `queue_updated` 帧）。
   *
   * 卡片生命周期（创建 → 点转向 → 转为用户气泡 / 按 Esc 取消）必须在每个端一致可见，
   * 但队列的真相在后端：收到信号后拉一次全量，本地只做两件事：
   * 1. 丢掉已进入正文的卡片（已消费的转向不能复活）；
   * 2. 仅保留本标签页自己仍在 HTTP 飞行中（尚未落到服务端 `/chat/queue`）的卡片；
   *    对端已撤回（Esc/取消）或已消费的 `steer` 卡片必须立即移除。
   * 只写本地三处（内存映射 / localStorage / 前台 state），**不回写后端** ——
   * 否则“广播 → 回写 → 再广播”会回声。
   */
  function applyServerQueue(
    sid: string,
    serverItems: QueuedMessageApiItem[] | null | undefined,
    opts?: { hydration?: boolean },
  ) {
    if (!sid || !Array.isArray(serverItems)) return;
    const isCurrentView = activeIdRef.current === sid;
    const known = [
      ...(isCurrentView ? messagesRef.current : []),
      ...(messageCacheRef.current.get(sid) ?? []),
    ];
    // The server queue is authoritative except for this tab's unconfirmed writes.
    const local = isCurrentView ? queuedRef.current : (queuedBySessionRef.current.get(sid) ?? []);
    const items = (serverItems.map(deserializeQueuedCard) as unknown as QueuedMessage[]).filter(
      (item) => !queuedCardOnCanvas(known, item, sid) && !steerCardAlreadyFolded(item, sid, known),
    );
    const localByKey = new Map<string, QueuedMessage>();
    for (const card of local) {
      if (card.clientInputId) localByKey.set(card.clientInputId, card);
      localByKey.set(String(card.id), card);
    }

    const mergedServerItems = items.map((serverCard) => {
      const match = (serverCard.clientInputId ? localByKey.get(serverCard.clientInputId) : undefined)
        ?? localByKey.get(String(serverCard.id));
      if (!match) return serverCard;
      const localMutationInFlight = [
        queueCardSyncKey(match),
        match.clientInputId,
        String(match.id),
      ].some((key) => !!key && localUnsyncedQueueIdsRef.current.has(key));
      // Only an unconfirmed mutation in this tab may outrank the server.
      // After refresh, the revisioned server snapshot decides whether a steer
      // was accepted or must return to the ordinary queue state.
      const ranked = mergeQueuedCardState(serverCard, match, localMutationInFlight);
      const images =
        serverCard.images && serverCard.images.length > 0
          ? serverCard.images
          : match.images;
      return { ...ranked, ...(images && images.length > 0 ? { images } : {}), ...(!serverCard.contextReferences?.length && match.contextReferences?.length ? { contextReferences: match.contextReferences, referenceLabels: match.referenceLabels } : {}) };
    });
    // Once the server confirms steering/steer, its queue record is authoritative.
    // Drop the local unsynced marker so no whole-list echo is written back.
    for (const item of mergedServerItems) {
      if (item.kind === 'steering' || item.kind === 'steer') {
        localUnsyncedQueueIdsRef.current.delete(queueCardSyncKey(item));
      }
    }
    const serverIds = new Set(mergedServerItems.map((item) => String(item.id)));
    const serverClientIds = new Set(
      mergedServerItems.map((item) => item.clientInputId).filter((id): id is string => !!id),
    );
    const next = [
      ...mergedServerItems,
      ...local.filter(
        (item) =>
          !serverIds.has(String(item.id)) &&
          (!item.clientInputId || !serverClientIds.has(item.clientInputId)) &&
          !queuedCardOnCanvas(known, item, sid) &&
          !steerCardAlreadyFolded(item, sid, known) &&
          localUnsyncedQueueIdsRef.current.has(queueCardSyncKey(item)),
      ),
    ];
    if (next.length > 0) queuedBySessionRef.current.set(sid, next);
    else queuedBySessionRef.current.delete(sid);
    saveQueuedToStorage(queuedBySessionRef.current);
    const unsynced = next.filter((item) =>
      localUnsyncedQueueIdsRef.current.has(queueCardSyncKey(item)),
    );
    const revision = queueRevisionBySessionRef.current.get(sid);
    if (unsynced.length > 0 && revision === undefined) {
      refreshQueuedFromServer(sid);
    } else if (unsynced.length > 0) {
      const persisted = serverItems.map(deserializeQueuedCard) as unknown as QueuedMessage[];
      for (const localCard of unsynced) {
        const index = persisted.findIndex((item) =>
          (localCard.clientInputId && item.clientInputId === localCard.clientInputId) ||
          String(item.id) === String(localCard.id),
        );
        if (index < 0) {
          persisted.push(localCard);
          continue;
        }
        const serverCard = persisted[index]!;
        const kindRank = (kind: QueuedMessage['kind']) =>
          kind === 'steer' ? 2 : kind === 'steering' ? 1 : 0;
        persisted[index] = {
          ...serverCard,
          ...(kindRank(localCard.kind) > kindRank(serverCard.kind) ? { kind: localCard.kind } : {}),
          ...(localCard.images?.length && !serverCard.images?.length ? { images: localCard.images } : {}),
        };
      }
      const keys = unsynced.map(queueCardSyncKey);
      void saveChatQueue(
        sid,
        persisted.map(serializeQueuedCard) as QueuedMessageApiItem[],
        queueRevisionBySessionRef.current.get(sid),
      )
        .then((result) => {
          queueRevisionBySessionRef.current.set(sid, result.revision);
          if (result.conflict) {
            refreshQueuedFromServer(sid);
          } else {
            for (const key of keys) localUnsyncedQueueIdsRef.current.delete(key);
          }
        })
        .catch(() => {});
    }
    if (isCurrentView) {
      queuedRef.current = next;
      setQueuedState(next);
    }
    if (opts?.hydration) {
      // The queue record is the durable intent. Replaying its submission is
      // deterministic and idempotent on the server; no local intent key needed.
      replayServerSteeringCards(sid, next.filter((item) => item.kind === 'steering'));
    }
  }

  /** Replay one server-recorded `steering` admission per page identity. */
  function replayServerSteeringCards(sid: string, cards: QueuedMessage[]) {
    for (const card of cards) {
      const key = queueCardSyncKey(card);
      if (steerReplayAttemptedRef.current.has(key)) continue;
      steerReplayAttemptedRef.current.add(key);
      void handleSteerQueuedMessage({ ...card, kind: 'queue' }, { silentFailure: true });
    }
  }

  /** 按后端队列拉取并落地（只用于 `queue_updated` 这类轻量失效信号）。 */
  function refreshQueuedFromServer(sid: string) {
    if (!sid) return;
    void getChatQueue(sid)
      .then((snapshot) => {
        const known = queueRevisionBySessionRef.current.get(sid) ?? 0;
        if (!shouldApplyRevision(known, snapshot.revision)) return;
        queueRevisionBySessionRef.current.set(sid, snapshot.revision);
        applyServerQueue(sid, snapshot.items);
      })
      .catch(() => {});
  }

  /**
   * 上一轮结束后仍留在队列里的 `steer`/`steering` 卡片：可能是内核正把它落成
   * 新一轮的“自然发出”，也可能真的没被消费。延迟一拍再判定，避免本端 drain
   * 与内核抢同一句话（同一条回答跑两遍）。
   * - 会话重新跑起来 / 气泡已在画布上 → 卡片销毁；
   * - 否则降级为普通排队卡，由 drain 接管，保证不会被默默丢掉。
   */
  function resolveLingeringSteerCards(sid: string) {
    if (!sid) return;
    const isCurrentView = activeIdRef.current === sid;
    const items = isCurrentView ? queuedRef.current : (queuedBySessionRef.current.get(sid) ?? []);
    const lingering = items.filter((item) => item.kind === 'steer' || item.kind === 'steering');
    if (lingering.length === 0) return;
    const running =
      (isCurrentView && busyRef.current) ||
      localTurnSessionsRef.current.has(sid) ||
      backgroundRunningSessionsRef.current.has(sid);
    const known = [
      ...(isCurrentView ? messagesRef.current : []),
      ...(messageCacheRef.current.get(sid) ?? []),
    ];
    const isOnCanvas = (item: QueuedMessage): boolean => {
      // 身份优先；仅无 id 的历史卡才走带时间保护的文本兜底。
      return queueCardAlreadyOnCanvas(known, item);
    };
    updateQueuedForSession(sid, (list) => resolveLingeringSteers(list, running, isOnCanvas));
  }
  // Stop restores the queue into the composer. Block one drain so a busy→idle
  // render cannot send those messages before the cleared queue commits.
  const blockQueueDrainRef = useRef(false);
  // A deferred disk catch-up for the previous tail. The old terminal skips it
  // while the next steer/queued turn is starting; if that next turn fails or
  // stalls, this timer (guarded by busy/local-turn) recovers the tail without
  // waiting for a manual refresh.
  const deferredReconcileTimerRef = useRef<number | null>(null);
  // Last authoritative user-prompt id per session. A synthetic terminal
  // (`watch_closed`) has no daemon message_id; anchor its notice to the turn's
  // own prompt instead of whatever assistant happens to be newest.
  const turnUserAnchorBySessionRef = useRef<Map<string, string>>(new Map());
  // Anchored v5 `system_notice` frames whose `anchor_message_id` is not yet on canvas
  // (e.g. scrolled out above the tail window or waiting on `user_identified`). Coalesced by
  // `event_id` and drained cleanly as soon as the anchor lands on canvas or older pages load.
  const pendingAnchoredNoticesRef = useRef<Map<string, SystemNoticeWire[]>>(new Map());
  // Inputs accepted by the live runtime as in-turn steers but not yet folded at
  // a kernel round boundary. Unlike `queued`, these already belong to the active
  // turn and must be recovered if that turn is cancelled before acknowledgement.
  const [pendingSteers, setPendingSteersState] = useState<PendingLiveSteer[]>([]);
  const pendingSteersRef = useRef(pendingSteers);
  pendingSteersRef.current = pendingSteers;
  const pendingSteersBySessionRef = useRef(new Map<string, PendingLiveSteer[]>());
  type PreparingToolCall = {
    index: number;
    id?: string;
    name?: string;
    argChars: number;
    hint?: string;
    messageId?: string;
  };
  const [preparingTools, setPreparingTools] = useState<PreparingToolCall[]>([]);
  const preparingToolsBySessionRef = useRef(new Map<string, PreparingToolCall[]>());
  function setPreparingToolsForSession(sid: string | null | undefined, next: PreparingToolCall[]) {
    if (!sid) return;
    if (next.length > 0) preparingToolsBySessionRef.current.set(sid, next);
    else preparingToolsBySessionRef.current.delete(sid);
    if (activeIdRef.current === sid) setPreparingTools(next);
  }
  function upsertPreparingTool(
    sid: string | null | undefined,
    frame: {
      index: number;
      id?: string;
      name?: string;
      arg_chars: number;
      hint?: string;
      message_id?: string;
    },
  ) {
    if (!sid) return;
    const rawPrev = preparingToolsBySessionRef.current.get(sid) ?? [];
    // 若进入新的 assistant 消息轮次，丢弃上一轮残留的 preparing 项。
    const prev =
      frame.message_id && rawPrev.some((item) => item.messageId && item.messageId !== frame.message_id)
        ? []
        : rawPrev;
    const idx = prev.findIndex((item) => item.index === frame.index);
    const prevItem = idx >= 0 ? prev[idx] : undefined;
    const entry: PreparingToolCall = {
      index: frame.index,
      id: frame.id ?? prevItem?.id,
      name: frame.name ?? prevItem?.name,
      argChars: frame.arg_chars,
      hint: frame.hint ?? prevItem?.hint,
      messageId: frame.message_id ?? prevItem?.messageId,
    };
    const next =
      idx >= 0
        ? prev.map((item, i) => (i === idx ? { ...item, ...entry } : item))
        : [...prev, entry].sort((a, b) => a.index - b.index);
    setPreparingToolsForSession(sid, next);
  }
  function removePreparingToolOnStart(
    sid: string | null | undefined,
    id: string,
    name: string,
  ) {
    if (!sid) return;
    const prev = preparingToolsBySessionRef.current.get(sid);
    if (!prev || prev.length === 0) return;
    const matchById = prev.findIndex((item) => item.id && item.id === id);
    const matchByName =
      matchById >= 0 ? matchById : prev.findIndex((item) => item.name && item.name === name);
    const dropIdx =
      matchByName >= 0
        ? matchByName
        : prev.length === 1 && !prev[0]!.id && !prev[0]!.name
          ? 0
          : -1;
    if (dropIdx < 0) return;
    setPreparingToolsForSession(
      sid,
      prev.filter((_, i) => i !== dropIdx),
    );
  }
  function prunePreparingToolsForMessage(
    sid: string | null | undefined,
    messageId: string | undefined,
  ) {
    if (!sid || !messageId) return;
    const prev = preparingToolsBySessionRef.current.get(sid);
    if (!prev || prev.length === 0) return;
    if (prev.some((item) => item.messageId && item.messageId !== messageId)) {
      const kept = prev.filter((item) => !item.messageId || item.messageId === messageId);
      setPreparingToolsForSession(sid, kept);
    }
  }
  function clearPreparingTools(sid: string | null | undefined) {
    if (!sid) {
      setPreparingTools([]);
      return;
    }
    preparingToolsBySessionRef.current.delete(sid);
    if (activeIdRef.current === sid) setPreparingTools([]);
  }
  function formatPreparingChars(count: number): string {
    if (count >= 1000) return `${(count / 1000).toFixed(1)}K`;
    return String(count);
  }
  // 已被内核 fold（`steered` 回执）的转向指纹，保留到本回合终态。
  // 终态判断排队卡是否已经并入本轮时必须先看这份账本：画布可能因刷新/缓存落后丢了气泡，
  // 但内核确实已经消费过这条转向；只看画布会把它当成未发送再 drain 一遍，
  // 模型会对同一条指令回答两次（表现为结算后最新回答重复一份）。
  const foldedSteersBySessionRef = useRef(
    new Map<string, Array<{ text: string; images?: ImageData[]; clientInputId?: string }>>(),
  );
  // Steered inputs whose authoritative anchor assistant row was not yet on the
  // canvas/cache when the `steered` frame arrived. The queue card is consumed at
  // fold time; dropping the bubble here is the "q3 disappears until display
  // flush" bug. Keep the batch and retry as soon as the anchor row exists.
  const deferredSteersBySessionRef = useRef(
    new Map<string, Array<{
      key: string;
      inputs: Array<{ text: string; images?: ImageData[]; message_id?: string; created_at?: number }>;
      clientInputIds?: Array<string | null>;
      timestamps?: Array<number | null | undefined>;
      anchor: TurnUserAnchor;
    }>>(),
  );
  function setPendingSteers(
    update: PendingLiveSteer[] | ((current: PendingLiveSteer[]) => PendingLiveSteer[]),
  ) {
    const next = typeof update === 'function' ? update(pendingSteersRef.current) : update;
    pendingSteersRef.current = next;
    const sid = activeIdRef.current;
    if (sid) {
      if (next.length > 0) {
        pendingSteersBySessionRef.current.set(sid, [...next]);
        setStoredSteers(sid, next);
      } else {
        pendingSteersBySessionRef.current.delete(sid);
        setStoredSteers(sid, []);
      }
    }
    setPendingSteersState(next);
  }
  function restorePendingSteers(includeSubmitting = true) {
    const pending = pendingSteersRef.current.filter(
      (item) => includeSubmitting || item.confirmed,
    );
    if (pending.length === 0) return;
    const draft = pendingSteersToDraft(pending);
    const pendingIds = new Set(pending.map((item) => item.id));
    setMessages({ type: 'removeWhere', predicate: (message) =>
      message.pendingSteerId !== undefined && pendingIds.has(message.pendingSteerId),
    });
    setInput((current) => [draft.text, current].filter(Boolean).join('\n'));
    setPendingAttach((current) => [...imagesToPending(draft.images), ...current]);
    setPendingSteers((current) => current.filter((item) => !pendingIds.has(item.id)));
    showToast(t('chat.steerRecovered'), 'info');
  }
  const [tokens, setTokens] = useState<TokenUsage | null>(null);
  const tokensRef = useRef<TokenUsage | null>(null);
  const tokenCacheRef = useRef(createTokenCacheState());
  const tokenUsageCacheRef = useRef<Map<string, SessionTokenSnapshot>>(new Map());
  /** 每个用户回合开始前的最后一次有效 Token 快照；取消时只恢复它。 */
  const tokenBaselineCacheRef = useRef<Map<string, SessionTokenSnapshot>>(new Map());
  /** 当前用户回合 → request id。 */
  const activeTokenTurnsRef = useRef<Map<string, string>>(new Map());
  /** 已取消会话忽略终态前迟到的 text/reasoning/tokens，直到新回合开始。 */
  const cancelledTokenSessionsRef = useRef<Set<string>>(new Set());
  /** 取消保护所属的 operation；同一条迟到回声不是新回合。 */
  const cancelledTokenOperationRef = useRef<Map<string, string>>(new Map());
  /** Blocks token snapshots from bleeding across a session switch render. */
  const tokenSaveGenerationRef = useRef(0);
  const tokensAuthoritativeRef = useRef(false);
  const lastUserTokensRef = useRef(0);
  const [showTokenDetails, setShowTokenDetails] = useState(false);
  const [composerFocused, setComposerFocused] = useState(false);
  const [softKeyboardOpen, setSoftKeyboardOpen] = useState(() => isSoftKeyboardOpen());
  const [modeMenuOpen, setModeMenuOpen] = useState(false);
  const inputBoxRef = useRef<HTMLDivElement>(null);
  const [composerBoxWidth, setComposerBoxWidth] = useState(0);
  const prevSoftKeyboardOpenRef = useRef(softKeyboardOpen);
  useEffect(() => {
    setSoftKeyboardOpen(isSoftKeyboardOpen());
    return subscribeSoftKeyboardOpen((open) => {
      setSoftKeyboardOpen(open);
    });
  }, []);
  // 移动端手动收起软键盘时（如 Android 返回键/收起键）浏览器往往不会 blur textarea；
  // 视觉上已立即随 softKeyboardOpen=false 收缩，这里延迟一拍确认键盘确实收起后清除残留焦点，
  // 避免收起态遗留闪烁光标与 focus-within 高亮环，同时不误伤输入法面板瞬时切换。
  useEffect(() => {
    const wasOpen = prevSoftKeyboardOpenRef.current;
    prevSoftKeyboardOpenRef.current = softKeyboardOpen;
    if (!wasOpen || softKeyboardOpen || !isMobileComposer()) return;
    const timer = window.setTimeout(() => {
      if (isSoftKeyboardOpen()) return;
      const ta = textareaRef.current;
      if (ta && document.activeElement === ta) {
        ta.blur();
      }
      setComposerFocused(false);
    }, 120);
    return () => window.clearTimeout(timer);
  }, [softKeyboardOpen]);
  const tokenPopoverRef = useRef<HTMLDivElement>(null);
  const tokenTriggerRef = useRef<HTMLButtonElement>(null);
  const [tokenPopoverPos, setTokenPopoverPos] = useState<Record<string, string> | null>(null);
  const [contextBreakdown, setContextBreakdown] = useState<ContextBreakdown | null>(null);
  const contextBreakdownCacheRef = useRef<Map<string, ContextBreakdown>>(new Map());

  const rememberContextBreakdown = (
    sid: string | null | undefined,
    breakdown: ContextBreakdown | null,
  ) => {
    if (sid) {
      if (breakdown) contextBreakdownCacheRef.current.set(sid, breakdown);
      else contextBreakdownCacheRef.current.delete(sid);
    }
    if (!sid || sid === (activeIdRef.current ?? sessionId)) {
      setContextBreakdown(breakdown);
    }
  };

  const contextBreakdownFromWire = (
    event: Extract<SSEEvent, { type: 'context_breakdown' }>,
  ): ContextBreakdown =>
    contextBreakdownFromWireFields(event) ?? {
      prompt: 0,
      systemPrompt: 0,
      userPrompt: 0,
      skillsPrompt: 0,
      mcpPrompt: 0,
      toolDefs: 0,
      userRequest: 0,
      modelOutput: 0,
      toolResult: 0,
      coldSummary: 0,
      other: 0,
      requestId: event.request_id,
    };

  // refs 是同步事实，state 只是渲染镜像；取消路径必须在同一帧读到最新值。
  const commitTokenUsage = (
    usage: TokenUsage | null,
    cacheState?: TokenCacheState,
    authoritative = tokensAuthoritativeRef.current,
  ) => {
    if (cacheState) tokenCacheRef.current = { ...cacheState };
    tokensAuthoritativeRef.current = authoritative;
    tokensRef.current = usage ? { ...usage } : null;
    setTokens(tokensRef.current);
  };

  const applyAuthoritativeTokenUsage = (usage: {
    prompt: number;
    completion: number;
    total: number;
    cached?: number;
    reasoning?: number;
    tool?: number;
    body?: number;
    turn_completion?: number;
    turn_billable?: number;
  }) => {
    const resolved = resolveTokenCache(
      { prompt: usage.prompt, cached: usage.cached },
      tokenCacheRef.current,
    );
    const prev = tokensRef.current;
    const reasoning = usage.reasoning ?? prev?.reasoning ?? 0;
    const tool = usage.tool ?? prev?.tool ?? 0;
    commitTokenUsage({
      prompt: usage.prompt,
      completion: usage.completion,
      total: usage.total,
      cached: resolved.cached,
      cached_estimated: resolved.cached_estimated,
      reasoning,
      tool,
      body: usage.body ?? prev?.body ?? Math.max(0, usage.completion - reasoning - tool),
      turn_completion: usage.turn_completion ?? prev?.turn_completion ?? usage.completion,
      turn_billable: usage.turn_billable ?? prev?.turn_billable ?? (usage.completion + Math.max(0, usage.prompt - resolved.cached)),
      round_reasoning: prev?.round_reasoning ?? 0,
      round_tool: prev?.round_tool ?? 0,
      round_body: prev?.round_body ?? 0,
      settled_request_id: prev?.settled_request_id ?? null,
      turn_id: prev?.turn_id ?? null,
    }, resolved.nextState, true);
  };

  const mergeLocalTokens = (
    prev: TokenUsage | null,
    next: {
      prompt: number;
      completion: number;
      total: number;
      reasoning?: number;
      tool?: number;
      body?: number;
      turn_completion?: number;
      turn_billable?: number;
      round_reasoning?: number;
      round_tool?: number;
      round_body?: number;
      settled_request_id?: number | null;
      turn_id?: number | null;
    },
  ): TokenUsage => ({
    prompt: next.prompt,
    completion: next.completion,
    total: next.total,
    cached: prev?.cached ?? 0,
    cached_estimated: prev?.cached_estimated ?? false,
    reasoning: next.reasoning ?? prev?.reasoning ?? 0,
    tool: next.tool ?? prev?.tool ?? 0,
    body: next.body ?? prev?.body ?? 0,
    turn_completion: next.turn_completion ?? prev?.turn_completion ?? 0,
    turn_billable: next.turn_billable ?? prev?.turn_billable ?? 0,
    round_reasoning: next.round_reasoning ?? prev?.round_reasoning ?? 0,
    round_tool: next.round_tool ?? prev?.round_tool ?? 0,
    round_body: next.round_body ?? prev?.round_body ?? 0,
    settled_request_id:
      next.settled_request_id !== undefined
        ? next.settled_request_id
        : (prev?.settled_request_id ?? null),
    turn_id: next.turn_id !== undefined ? next.turn_id : (prev?.turn_id ?? null),
  });

  const applyLocalTokenDelta = (next: {
    prompt: number;
    completion: number;
    total: number;
    reasoning?: number;
    tool?: number;
    body?: number;
    turn_completion?: number;
    turn_billable?: number;
    round_reasoning?: number;
    round_tool?: number;
    round_body?: number;
    settled_request_id?: number | null;
    turn_id?: number | null;
  }) => {
    const prev = tokensRef.current;
    const merged = mergeLocalTokens(prev, next);
    const local = estimateLocalCached(tokenCacheRef.current, merged.prompt, prev);
    commitTokenUsage({
      ...merged,
      cached: local.cached,
      cached_estimated: local.cached_estimated,
    }, undefined, false);
  };

  const resetTokenTelemetry = () => {
    commitTokenUsage(null, createTokenCacheState(), false);
  };

  const sessionTokensRunning = (sid: string) =>
    (activeIdRef.current === sid && busyRef.current)
    || localTurnSessionsRef.current.has(sid)
    || backgroundRunningSessionsRef.current.has(sid);

  const saveTokenSnapshot = (sid: string, authoritative = tokensAuthoritativeRef.current) => {
    // 这里保存会话当前值（含在途实时值）；取消基线独立保存在 tokenBaselineCacheRef。
    if (!tokensRef.current) return;
    const prev = tokenUsageCacheRef.current.get(sid);
    tokenUsageCacheRef.current.set(sid, {
      tokens: { ...tokensRef.current },
      cacheState: { ...tokenCacheRef.current },
      authoritative,
      // 真实 usage 入场才清除压缩标记；本地估算必须保留，否则压缩后的低值
      // 会在下一次 tokens effect 里被自己抹掉。
      ...(authoritative ? { compacted: false } : prev?.compacted ? { compacted: true } : {}),
    });
  };

  /**
   * 写缓存时应该落的 token 度量。
   *
   * 旧代码把 `tokensAuthoritativeRef.current`（boolean）传给了 `tokenUsage` 参数，
   * 缓存里存的一直是 true/false，刷新后只能重算估算值。这里统一取本会话的
   * 真实快照；没有快照时为 `null`（显式清空，避免把别的会话的度量写进来）。
   */
  const cachedTokenUsageFor = (sid: string | null | undefined) =>
    sid ? (tokenUsageCacheRef.current.get(sid)?.tokens ?? null) : null;

  const applyTokenUsage = (
    usage: TokenUsage,
    cacheState?: TokenCacheState,
    authoritative = tokensAuthoritativeRef.current,
  ) => {
    commitTokenUsage(usage, cacheState, authoritative);
  };

  const applyServerTokenUsage = (usage: SessionTokenUsage) => {
    // Same formula as the live `tokens` event: last-request prompt + completion.
    // Never take a larger persisted `total` — that used to be turn-billing sum.
    const prompt = Math.max(0, usage.prompt);
    const completion = Math.max(0, usage.completion);
    const cached = clampCachedToPrompt(usage.cached, prompt);
    const cacheState: TokenCacheState = {
      lastPrompt: prompt,
      providerReportsCache: cached > 0 && !usage.cached_estimated,
    };
    const outputBucketsKnown =
      usage.turn_reasoning != null || usage.turn_tool != null || usage.turn_body != null;
    const turnOutput = usage.turn_output ?? 0;
    const reasoning = usage.turn_reasoning ?? 0;
    const tool = usage.turn_tool ?? 0;
    const body =
      usage.turn_body ?? Math.max(0, turnOutput - reasoning - tool);
    applyTokenUsage({
      prompt,
      completion,
      total: prompt + completion,
      cached,
      cached_estimated: Boolean(usage.cached_estimated),
      ...(usage.turn_output != null
        ? {
            turn_completion: usage.turn_output,
            ...(usage.turn_billable != null ? { turn_billable: usage.turn_billable } : {}),
            ...(usage.turn_id != null ? { turn_id: usage.turn_id } : {}),
          }
        : { reasoning: 0 }),
      ...(outputBucketsKnown ? { reasoning, tool, body } : {}),
    }, cacheState, true);
  };

  /** 已结算的权威用量（来自完整 LLM 轮次结束后的 Usage 事件）同步推进取消恢复基线，避免多轮工具取消倒退回旧轮次。 */
  const recordAuthoritativeTokenBaseline = (
    sid: string,
    usage: TokenUsage,
    cacheState: TokenCacheState,
  ) => {
    const snap: SessionTokenSnapshot = {
      tokens: { ...usage },
      cacheState: { ...cacheState },
      authoritative: true,
    };
    tokenUsageCacheRef.current.set(sid, snap);
    tokenBaselineCacheRef.current.set(sid, {
      tokens: { ...usage },
      cacheState: { ...cacheState },
      authoritative: true,
    });
  };

  const applyCompactedTokenSnapshot = (sid: string | null | undefined, rawTokens: number) => {
    const prompt = Math.max(0, rawTokens);
    const cacheState: TokenCacheState = {
      lastPrompt: prompt,
      providerReportsCache: false,
    };
    const base = (sid ? tokenUsageCacheRef.current.get(sid)?.tokens : tokensRef.current) ?? tokensRef.current;
    const tokensSnapshot: TokenUsage = {
      ...(base ?? {}),
      prompt,
      completion: 0,
      total: prompt,
      cached: 0,
      cached_estimated: false,
      // 压缩只改写上下文占用：本轮累计输出/计费保持不变，当前小轮流式估算清零。
      round_reasoning: 0,
      round_tool: 0,
      round_body: 0,
    };
    applyTokenUsage(tokensSnapshot, cacheState, false);
    if (sid) {
      tokenUsageCacheRef.current.set(sid, {
        tokens: { ...tokensSnapshot },
        cacheState: { ...cacheState },
        authoritative: false,
        compacted: true,
      });
      tokenBaselineCacheRef.current.set(sid, {
        tokens: { ...tokensSnapshot },
        cacheState: { ...cacheState },
        authoritative: false,
        compacted: true,
      });
    }
    rememberContextBreakdown(sid, null);
  };

  const beginTokenTurn = (sid: string | null | undefined, requestId: string): boolean => {
    if (!sid || !requestId) return false;
    const active = activeTokenTurnsRef.current.get(sid);
    if (active && active !== requestId && hasRunningLocalSend(sid)) {
      // 本地还有在途发送时，旧发送的迟到回声不能抢走新回合；但非本地发送（异地接管）必须接管。
      return false;
    }
    if (isCancelledOperation(sid, requestId)) return false;
    // 必须在用户 token 估算与任何流式 delta 之前冻结取消前基线。
    // 切会话/立即发送可能复用同一基线；正常完成后会清除，下一回合再捕获新值。
    if (!tokenBaselineCacheRef.current.has(sid)) {
      if (activeIdRef.current === sid) saveTokenSnapshot(sid);
      const baseline = tokenUsageCacheRef.current.get(sid);
      if (baseline) {
        tokenBaselineCacheRef.current.set(sid, {
          tokens: { ...baseline.tokens },
          cacheState: { ...baseline.cacheState },
          authoritative: baseline.authoritative,
          ...(baseline.compacted ? { compacted: true } : {}),
        });
      }
    }
    cancelledTokenOperationRef.current.delete(sid);
    cancelledTokenSessionsRef.current.delete(sid);
    activeTokenTurnsRef.current.set(sid, requestId);
    modelPerfStore.unlockCancelled(sid);
    return true;
  };

  const restoreTokenBaseline = (
    sid: string | null | undefined,
    expectedRequestId?: string | null,
  ): boolean => {
    if (!sid) {
      resetTokenTelemetry();
      return true;
    }
    const active = activeTokenTurnsRef.current.get(sid);
    if (active && expectedRequestId && active !== expectedRequestId) return false;
    activeTokenTurnsRef.current.delete(sid);
    cancelledTokenSessionsRef.current.add(sid);
    const operation = currentOperationBySessionRef.current.get(sid);
    if (operation) {
      cancelledTokenOperationRef.current.set(sid, operation);
      recordCancelledOperation(sid, operation);
    }
    const fallback =
      tokenBaselineCacheRef.current.get(sid) ??
      (() => {
        const mem = tokenUsageCacheRef.current.get(sid);
        return mem && mem.authoritative && (mem.tokens.total ?? 0) > 0 ? mem : undefined;
      })();
    if (fallback) {
      tokenUsageCacheRef.current.set(sid, fallback);
      if (activeIdRef.current === sid) {
        applyTokenUsage(fallback.tokens, fallback.cacheState, fallback.authoritative);
      }
    } else {
      tokenUsageCacheRef.current.delete(sid);
      if (activeIdRef.current === sid) resetTokenTelemetry();
    }
    if (activeIdRef.current === sid) saveTokenSnapshot(sid);
    return true;
  };

  const completeTokenTurn = (sid: string | null | undefined, expectedRequestId?: string | null): boolean => {
    if (!sid) return false;
    const active = activeTokenTurnsRef.current.get(sid);
    if (active && expectedRequestId && active !== expectedRequestId) return false;
    activeTokenTurnsRef.current.delete(sid);
    cancelledTokenSessionsRef.current.delete(sid);
    cancelledTokenOperationRef.current.delete(sid);
    tokenBaselineCacheRef.current.delete(sid);
    if (activeIdRef.current === sid) saveTokenSnapshot(sid);
    return true;
  };

  /** 投递失败/409：撤销本地估算与等待计时，但不能屏蔽仍在运行的权威回合。 */
  const rollbackTokenTurn = (
    sid: string | null | undefined,
    expectedRequestId?: string | null,
    rollbackPerf?: () => void,
  ): boolean => {
    if (!sid) return false;
    const active = activeTokenTurnsRef.current.get(sid);
    if (active && expectedRequestId && active !== expectedRequestId) return false;
    activeTokenTurnsRef.current.delete(sid);
    const baseline = tokenBaselineCacheRef.current.get(sid);
    if (baseline) {
      tokenUsageCacheRef.current.set(sid, baseline);
      if (activeIdRef.current === sid) {
        applyTokenUsage(baseline.tokens, baseline.cacheState, baseline.authoritative);
      }
    } else if (activeIdRef.current === sid) {
      resetTokenTelemetry();
    }
    rollbackPerf?.();
    tokenBaselineCacheRef.current.delete(sid);
    return true;
  };

  /** 所有用户主动停止/回退入口共用：先恢复指标，再 abort 本地流。 */
  const cancelTurnTelemetry = (sid: string | null | undefined) => {
    modelPerfStore.cancel(sid);
    restoreTokenBaseline(sid);
  };

  /** 终态丢失/权威空闲：停掉计时；已有流式指标先冻结，随后由磁盘权威投影校正。 */
  const settleLostTurnTelemetry = (sid: string | null | undefined) => {
    if (!sid) return;
    const active = activeTokenTurnsRef.current.has(sid);
    const phase = modelPerfStore.getSnapshot(sid).phase;
    if (!active && phase !== 'waiting' && phase !== 'streaming') return;
    if (phase === 'waiting') {
      cancelTurnTelemetry(sid);
      return;
    }
    // 已经手动恢复过基线：仍要确保迟到等待帧不会重启计时。
    if (cancelledTokenSessionsRef.current.has(sid)) {
      modelPerfStore.cancel(sid);
      return;
    }
    modelPerfStore.settle(sid);
    if (active) completeTokenTurn(sid);
  };

  const clearTokenTelemetry = (sid: string | null | undefined) => {
    if (!sid) {
      resetTokenTelemetry();
      return;
    }
    tokenUsageCacheRef.current.delete(sid);
    tokenBaselineCacheRef.current.delete(sid);
    activeTokenTurnsRef.current.delete(sid);
    cancelledTokenSessionsRef.current.delete(sid);
    cancelledTokenOperationRef.current.delete(sid);
    contextBreakdownCacheRef.current.delete(sid);
    modelPerfStore.clear(sid);
    if (activeIdRef.current === sid) {
      resetTokenTelemetry();
      setContextBreakdown(null);
    }
  };

  const applySessionTokens = (
    sid: string | null,
    messages: Message[],
    serverUsage?: SessionTokenUsage | null,
    opts?: { trustServerUsage?: boolean },
  ) => {
    if (!sid) {
      resetTokenTelemetry();
      return;
    }
    // Session-view usage authority is already compacted server-side. Unlike a
    // late disk snapshot, a newer authoritative value after compaction must be
    // accepted — otherwise the footer stays pinned at the compacted snapshot.
    const trustServerUsage = opts?.trustServerUsage === true && serverUsage != null;
    if (serverUsage?.context_breakdown) {
      const parsedBreakdown = contextBreakdownFromWireFields(serverUsage.context_breakdown);
      if (parsedBreakdown) rememberContextBreakdown(sid, parsedBreakdown);
    }
    const mem = tokenUsageCacheRef.current.get(sid);
    const running = sessionTokensRunning(sid);
    // 运行中的会话已经持有权威实时投影（live tokens 或回放归约结果）时，
    // 迟到的磁盘/IndexedDB 快照绝不能覆盖它（否则会先闪回旧值/0 再被实时帧拉回来）。
    const hasLiveTurnProjection = Boolean(
      mem &&
        (mem.authoritative ||
          mem.tokens.settled_request_id != null ||
          mem.tokens.turn_id != null),
    );
    if (!trustServerUsage && running && hasLiveTurnProjection && mem) {
      if (activeIdRef.current === sid) {
        applyTokenUsage(mem.tokens, mem.cacheState, mem.authoritative);
      }
      return;
    }
    const hasUsage = serverUsage != null && (serverUsage.prompt > 0 || serverUsage.total > 0);
    // 新 daemon 始终下发 token_usage；null/全零是回溯或首轮取消后的权威空基线。
    // 旧 daemon 缺字段才允许本地估算。
    const hasAuthoritativeUsage = serverUsage !== undefined;
    // 取消保护优先：先恢复本地基线，再决定是否采用服务端跳过 cancelled 后的值。
    if (!trustServerUsage && cancelledTokenSessionsRef.current.has(sid)) {
      if (activeIdRef.current === sid) {
        if (mem) applyTokenUsage(mem.tokens, mem.cacheState, mem.authoritative);
        else resetTokenTelemetry();
      }
      if (hasAuthoritativeUsage && !running) {
        if (hasUsage) {
          if (!mem) {
            const prompt = Math.max(0, serverUsage!.prompt);
            const completion = Math.max(0, serverUsage!.completion);
            const cached = clampCachedToPrompt(serverUsage!.cached, prompt);
            tokenUsageCacheRef.current.set(sid, {
              tokens: {
                prompt,
                completion,
                total: prompt + completion,
                cached,
                cached_estimated: Boolean(serverUsage!.cached_estimated),
                ...(serverUsage!.turn_output != null
                  ? {
                      turn_completion: serverUsage!.turn_output,
                      ...(serverUsage!.turn_billable != null ? { turn_billable: serverUsage!.turn_billable } : {}),
                      ...(serverUsage!.turn_id != null ? { turn_id: serverUsage!.turn_id } : {}),
                    }
                  : { reasoning: 0 }),
              },
              cacheState: {
                lastPrompt: prompt,
                providerReportsCache: cached > 0 && !serverUsage!.cached_estimated,
              },
              authoritative: true,
            });
          }
        } else {
          clearTokenTelemetry(sid);
        }
      }
      if (hasAuthoritativeUsage && !running) {
        modelPerfStore.hydrate(sid, {
          ttftMs: serverUsage?.ttft_ms ?? null,
          tps: serverUsage?.output_tps ?? null,
        }, { ignoreEmpty: true });
      }
      return;
    }
    if (!trustServerUsage && activeTokenTurnsRef.current.has(sid)) {
      // 在途请求若前台已有实时值，绝不被磁盘旧快照覆盖；
      // 但若用户从别的会话切回正在休眠/运行的会话，或刷新重连时 `tokens` 仍为空，必须用内存/服务端用量立即恢复，避免显示 `0/1.0M`。
      const action = resolveActiveTurnTokenRestore({
        isActiveView: activeIdRef.current === sid,
        hasLiveTokensOnScreen: tokensRef.current !== null,
        mem,
        serverUsage,
        hasMessages: messages.length > 0,
      });
      if (action.kind === 'use_mem' && mem) {
        applyTokenUsage(mem.tokens, mem.cacheState, mem.authoritative);
      } else if (action.kind === 'use_server' && serverUsage) {
        applyServerTokenUsage(serverUsage);
        saveTokenSnapshot(sid, true);
        if (!tokenBaselineCacheRef.current.has(sid)) {
          const snap = tokenUsageCacheRef.current.get(sid);
          if (snap) {
            tokenBaselineCacheRef.current.set(sid, {
              tokens: { ...snap.tokens },
              cacheState: { ...snap.cacheState },
              authoritative: snap.authoritative,
            });
          }
        }
      } else if (action.kind === 'estimate_messages') {
        const est = estimateSessionTokens(messages);
        applyTokenUsage(est.tokens, est.cacheState, false);
      }
      return;
    }
    // A just-committed compaction is NEWER than the persisted turn stat, which
    // still describes the pre-compaction context. Never let that stale (larger)
    // number snap the footer back; the next real usage frame replaces this.
    if (!trustServerUsage && mem?.compacted && serverUsage && serverUsage.total > (mem.tokens.total ?? 0)) {
      applyTokenUsage(mem.tokens, mem.cacheState, false);
      return;
    }
    if (hasAuthoritativeUsage && !running) {
      if (hasUsage) {
        applyServerTokenUsage(serverUsage!);
        saveTokenSnapshot(sid, true);
      } else {
        // 同时清除取消保护，否则后续 messages effect 仍可能把半成品估算写回来。
        tokenUsageCacheRef.current.set(sid, {
          tokens: { prompt: 0, completion: 0, total: 0, cached: 0, cached_estimated: false, reasoning: 0 },
          cacheState: createTokenCacheState(),
          authoritative: true,
        });
        if (activeIdRef.current === sid) resetTokenTelemetry();
      }
      modelPerfStore.hydrate(sid, {
        ttftMs: serverUsage?.ttft_ms ?? null,
        tps: serverUsage?.output_tps ?? null,
      }, { ignoreEmpty: hasUsage });
      return;
    }
    if (hasUsage) {
      // Persisted turn stats are the idle baseline. During an active turn only
      // prefer in-memory telemetry when it is authoritative and ahead of disk.
      if (running && mem?.authoritative && (mem.tokens.total ?? 0) > serverUsage.total) {
        applyTokenUsage(mem.tokens, mem.cacheState, true);
        return;
      }
      // Older daemons restored turn-cumulative billing (every LLM round summed)
      // as occupancy. That is a different 口径 from the live last-frame
      // (prompt+completion of the last request). Ignore the stacked payload
      // rather than paint 1.7M; fall through to occupancy from messages/mem.
      const windowLimit = serverUsage.ctx_window ?? null;
      if (!isStackedTurnBillingUsage(serverUsage!, windowLimit)) {
        applyServerTokenUsage(serverUsage!);
        if (!running) modelPerfStore.hydrate(sid, {
          ttftMs: serverUsage.ttft_ms ?? null,
          tps: serverUsage.output_tps ?? null,
        });
        saveTokenSnapshot(sid, true);
        return;
      }
    }

    if (mem && (running || mem.authoritative || mem.compacted)) {
      applyTokenUsage(mem.tokens, mem.cacheState, mem.authoritative);
      return;
    }

    if (messages.length > 0) {
      const est = estimateSessionTokens(messages);
      applyTokenUsage(est.tokens, est.cacheState, false);
      return;
    }
    resetTokenTelemetry();
  };

  /** 回放末态阶段落定：有序回放的最后一个 session_status 即当前阶段。 */
  function applyReplaySessionStatus(sid: string, status: string) {
    const normalized = status.trim().toLowerCase();
    if (!sid || !normalized) return;
    if (normalized === 'compacting') {
      setSessionCompacting(sid, true);
      setSessionSleeping(sid, false);
    } else if (normalized === 'sleeping') {
      setSessionCompacting(sid, false);
      setSessionSleeping(sid, true);
    } else {
      setSessionCompacting(sid, false);
      setSessionSleeping(sid, false);
    }
  }

  /**
   * 回放批次落地：把整段 `/chat/watch` 回放中的遥测归约成一份最终状态后一次性应用。
   * 避免逐帧驱动 tokens / model perf / session status 造成刷新后数字跳动与休眠态残留。
   */
  function applyReplayTelemetry(
    targetSid: string,
    frames: Array<ReplayTelemetryFrame>,
    opts?: { fullReplay?: boolean },
  ) {
    if (!targetSid || frames.length === 0) return;
    const isActiveView = activeIdRef.current === targetSid;
    const memSnapshot = tokenUsageCacheRef.current.get(targetSid);
    const tokenReduction = reduceReplayTokens({
      frames,
      fullReplay: opts?.fullReplay === true,
      seedTokens: isActiveView ? tokensRef.current : (memSnapshot?.tokens ?? null),
      seedCacheState: isActiveView
        ? tokenCacheRef.current
        : (memSnapshot?.cacheState ?? createTokenCacheState()),
      seedAuthoritative: isActiveView
        ? tokensAuthoritativeRef.current
        : Boolean(memSnapshot?.authoritative),
      cancelled: cancelledTokenSessionsRef.current.has(targetSid),
    });
    if (tokenReduction) {
      if (isActiveView) {
        commitTokenUsage(
          tokenReduction.tokens,
          tokenReduction.cacheState,
          tokenReduction.authoritative,
        );
      }
      const prevMem = tokenUsageCacheRef.current.get(targetSid);
      const nextSnap: SessionTokenSnapshot = {
        tokens: { ...tokenReduction.tokens },
        cacheState: { ...tokenReduction.cacheState },
        authoritative: tokenReduction.authoritative,
        ...(tokenReduction.authoritative
          ? {}
          : prevMem?.compacted
            ? { compacted: true }
            : {}),
      };
      tokenUsageCacheRef.current.set(targetSid, nextSnap);
      if (tokenReduction.authoritative) {
        tokenBaselineCacheRef.current.set(targetSid, {
          tokens: { ...nextSnap.tokens },
          cacheState: { ...nextSnap.cacheState },
          authoritative: true,
        });
      }
    }
    const breakdown = reduceReplayContextBreakdown(frames);
    if (breakdown?.applied) {
      rememberContextBreakdown(targetSid, breakdown.value);
    }
    const perfFrames = collectReplayModelPerfFrames(frames);
    if (perfFrames.length > 0) {
      modelPerfStore.applyReplay(targetSid, perfFrames);
    }
    const status = reduceReplaySessionStatus(frames);
    if (status) applyReplaySessionStatus(targetSid, status);
  }

  useEffect(() => {
    if (!showTokenDetails) return;
    const handleClickOutside = (e: MouseEvent) => {
      const target = e.target as Node;
      if (
        tokenPopoverRef.current && !tokenPopoverRef.current.contains(target) &&
        !(tokenTriggerRef.current && tokenTriggerRef.current.contains(target))
      ) {
        setShowTokenDetails(false);
      }
    };
    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setShowTokenDetails(false);
    };
    document.addEventListener('mousedown', handleClickOutside);
    document.addEventListener('keydown', handleKeyDown);
    return () => {
      document.removeEventListener('mousedown', handleClickOutside);
      document.removeEventListener('keydown', handleKeyDown);
    };
  }, [showTokenDetails]);

  // 智能视口避让定位：渲染到 body portal 并按触发按钮与 zoom 归一化，防止被左侧栏/右侧栏或窗口边缘裁切。
  useLayoutEffect(() => {
    if (!showTokenDetails || typeof window === 'undefined') {
      setTokenPopoverPos(null);
      return;
    }
    const updatePosition = () => {
      const trigger = tokenTriggerRef.current;
      if (!trigger) return;
      const zoom = getPageZoom() || 1.0;
      const vv = window.visualViewport;
      const vpLeft = (vv?.offsetLeft ?? 0) / zoom;
      const vpTop = (vv?.offsetTop ?? 0) / zoom;
      const vpWidth = (vv?.width ?? window.innerWidth) / zoom;
      const vpHeight = (vv?.height ?? window.innerHeight) / zoom;
      const layoutVh = window.innerHeight / zoom;
      const rect = trigger.getBoundingClientRect();
      const margin = 10;
      const gap = 10;
      const width = Math.min(316, vpWidth - margin * 2);
      const triggerCenterX = (rect.left + rect.right) / (2 * zoom);
      const left = Math.max(vpLeft + margin, Math.min(triggerCenterX - width / 2, vpLeft + vpWidth - margin - width));
      const spaceAbove = rect.top / zoom - vpTop - margin - gap;
      const spaceBelow = vpTop + vpHeight - rect.bottom / zoom - margin - gap;
      if (spaceAbove >= 220 || spaceAbove >= spaceBelow) {
        setTokenPopoverPos({
          position: 'fixed',
          left: `${Math.round(left)}px`,
          right: 'auto',
          top: 'auto',
          bottom: `${Math.round(layoutVh - rect.top / zoom + gap)}px`,
          width: `${Math.round(width)}px`,
          maxHeight: `${Math.max(160, Math.min(480, Math.floor(spaceAbove)))}px`,
        });
      } else {
        setTokenPopoverPos({
          position: 'fixed',
          left: `${Math.round(left)}px`,
          right: 'auto',
          bottom: 'auto',
          top: `${Math.round(rect.bottom / zoom + gap)}px`,
          width: `${Math.round(width)}px`,
          maxHeight: `${Math.max(160, Math.min(480, Math.floor(spaceBelow)))}px`,
        });
      }
    };
    updatePosition();
    const vv = window.visualViewport;
    window.addEventListener('resize', updatePosition);
    window.addEventListener('scroll', updatePosition, true);
    window.addEventListener('jeikcode:zoom_change', updatePosition);
    vv?.addEventListener('resize', updatePosition);
    vv?.addEventListener('scroll', updatePosition);
    return () => {
      window.removeEventListener('resize', updatePosition);
      window.removeEventListener('scroll', updatePosition, true);
      window.removeEventListener('jeikcode:zoom_change', updatePosition);
      vv?.removeEventListener('resize', updatePosition);
      vv?.removeEventListener('scroll', updatePosition);
    };
  }, [showTokenDetails]);

  const [modelCatalog, setModelCatalog] = useState<ModelInfo[]>(
    () => peekBootstrapCache()?.models ?? [],
  );
  const modelCatalogRef = useRef<ModelInfo[]>(modelCatalog);
  modelCatalogRef.current = modelCatalog;
  const [historyHint, setHistoryHint] = useState<string | null>(null);
  const [isCompacting, setIsCompacting] = useState(false);
  const isCompactingRef = useRef(false);
  isCompactingRef.current = isCompacting;
  // 回合收尾或切换会话时立刻撤销 Esc 待确认停止，防止新回合/新会话被误停。
  useEffect(() => {
    if (!busy && !isCompacting) disarmEscStop();
  }, [busy, isCompacting]);
  useEffect(() => {
    disarmEscStop();
  }, [sessionId]);
  const [isSleeping, setIsSleeping] = useState(false);
  /** 当前会话压缩 pass 的墙钟起点：计时器在压缩期间必须锚定它，而不是上一轮提问。 */
  const [compactionStartedAt, setCompactionStartedAt] = useState<number | null>(null);
  const compactionStartedAtBySessionRef = useRef<Map<string, number>>(new Map());

  function setSessionSleeping(targetSid: string | null | undefined, sleeping: boolean) {
    if (!targetSid) return;
    if (sleeping) {
      sleepingSessionsRef.current.add(targetSid);
    } else {
      sleepingSessionsRef.current.delete(targetSid);
    }
    const currentSid = activeIdRef.current ?? sessionId;
    if (currentSid === targetSid) {
      setIsSleeping(sleeping);
    }
  }

  function setSessionCompacting(
    targetSid: string | null | undefined,
    compacting: boolean,
    startedAt?: number | null,
  ) {
    if (!targetSid) return;
    modelPerfStore.setCompacting(targetSid, compacting);
    let phaseStartedAt: number | null = null;
    if (compacting) {
      // 同一 pass 的重复事件（activity / session_status / runtime 恢复）保留最早起点。
      const known = compactionStartedAtBySessionRef.current.get(targetSid);
      phaseStartedAt = startedAt ?? known ?? Date.now();
      compactionStartedAtBySessionRef.current.set(targetSid, phaseStartedAt);
      compactingSessionsRef.current.add(targetSid);
      // 推送帧（activity / session_status）不带起点时先用收到时刻顶上，同时做一次
      // 边沿对齐把权威的 `compaction_started_at` 拉回来（回放或晚连时修正偏差）。
      if (startedAt == null && known == null) {
        void getChatRuntime(targetSid)
          .then((runtime) => {
            if (!compactingSessionsRef.current.has(targetSid)) return;
            const authStart = runtime.compaction_started_at ?? runtime.started_at;
            if (typeof authStart === 'number' && authStart > 0) {
              compactionStartedAtBySessionRef.current.set(targetSid, authStart);
              if ((activeIdRef.current ?? sessionId) === targetSid) {
                setCompactionStartedAt(authStart);
              }
            }
          })
          .catch(() => {});
      }
    } else {
      compactionStartedAtBySessionRef.current.delete(targetSid);
      compactingSessionsRef.current.delete(targetSid);
    }
    const currentSid = activeIdRef.current ?? sessionId;
    if (currentSid === targetSid) {
      setIsCompacting(compacting);
      setCompactionStartedAt(compacting ? phaseStartedAt : null);
      compactingRef.current = compacting;
      isCompactingRef.current = compacting;
    }
  }
  const [activeTodos, setActiveTodos] = useState<TodoItem[] | null>(null);
  const activeTodosRef = useRef<TodoItem[] | null>(null);
  activeTodosRef.current = activeTodos;
  // 底部运行中任务看板、日志抽屉与高亮脉冲定位状态。
  const [sessionTasks, setSessionTasks] = useState<TaskView[]>([]);
  const [configuredMaxTimeoutSecs, setConfiguredMaxTimeoutSecs] = useState<number>(3600);
  const [nextPulseAtMs, setNextPulseAtMs] = useState<number | null>(null);
  const [pulseIntervalSecs, setPulseIntervalSecs] = useState<number | null>(null);
  const [killingTaskIds, setKillingTaskIds] = useState<Set<string>>(() => new Set());
  const [highlightedTaskId, setHighlightedTaskId] = useState<string | null>(null);
  const [dockLocateVersion, setDockLocateVersion] = useState(0);
  const taskHighlightTimerRef = useRef<number | null>(null);
  // 非阻塞序号守卫（无互斥锁/无死锁风险）：多个任务同时结束时可能并发触发多次拉取，
  // 只允许最新一次请求回写，避免旧响应晚到把已结束任务重新塞回蓝绿计数。
  const sessionTasksRequestSeqRef = useRef<Map<string, number>>(new Map());

  const refreshSessionTasks = useCallback(async (targetSid?: string | null) => {
    const sid = targetSid ?? activeIdRef.current ?? sessionId;
    if (!sid) {
      setSessionTasks([]);
      setNextPulseAtMs(null);
      setPulseIntervalSecs(null);
      return;
    }
    const seq = (sessionTasksRequestSeqRef.current.get(sid) ?? 0) + 1;
    sessionTasksRequestSeqRef.current.set(sid, seq);
    const viewRevAtStart = sessionViewStore.get(sid)?.tasks.revision ?? null;
    try {
      const res = await getSessionTasks(sid);
      if ((activeIdRef.current ?? sessionId) !== sid) return;
      if (sessionTasksRequestSeqRef.current.get(sid) !== seq) return;
      // If an authoritative view frame landed while this legacy fetch was in
      // flight, do not overwrite it with the older HTTP snapshot.
      const viewRevNow = sessionViewStore.get(sid)?.tasks.revision ?? null;
      if (viewRevAtStart !== viewRevNow) return;
      setSessionTasks(res.tasks);
      setNextPulseAtMs(typeof res.next_pulse_at_ms === 'number' ? res.next_pulse_at_ms : null);
      setPulseIntervalSecs(typeof res.pulse_interval_secs === 'number' ? res.pulse_interval_secs : null);
      if (res.configured_max_timeout_secs > 0) {
        setConfiguredMaxTimeoutSecs(res.configured_max_timeout_secs);
      }
    } catch {
      // 旧版 daemon 或瞬断时静默保底，不干扰主对话。
    }
  }, [sessionId]);

  const handleKillSessionTask = useCallback(async (taskId: string) => {
    setKillingTaskIds((prev) => {
      const next = new Set(prev);
      next.add(taskId);
      return next;
    });
    try {
      await killSessionTask(taskId, activeIdRef.current ?? sessionId ?? undefined);
      await refreshSessionTasks(activeIdRef.current ?? sessionId);
    } catch (err) {
      showToast(err instanceof Error && err.message ? err.message : t('common.error'), 'error');
    } finally {
      setKillingTaskIds((prev) => {
        if (!prev.has(taskId)) return prev;
        const next = new Set(prev);
        next.delete(taskId);
        return next;
      });
    }
  }, [refreshSessionTasks, sessionId, t]);

  const taskActionsValue = useMemo<TaskActionsContextValue>(
    () => ({
      openTaskLog: (payload) => {
        setRightPanelTab('preview');
        setRightPanelCollapsed(false);
        dispatchOpenTaskLogInPreview({
          ...payload,
          sessionId: payload.sessionId ?? activeIdRef.current ?? sessionId ?? undefined,
        });
      },
      locateTaskInDock: (taskId) => {
        setHighlightedTaskId(taskId);
        setDockLocateVersion((v) => v + 1);
        if (taskHighlightTimerRef.current != null) {
          window.clearTimeout(taskHighlightTimerRef.current);
        }
        taskHighlightTimerRef.current = window.setTimeout(() => {
          setHighlightedTaskId((prev) => (prev === taskId ? null : prev));
        }, 1600);
      },
    }),
    [sessionId],
  );

  useEffect(() => {
    setHighlightedTaskId(null);
    if (!sessionId) {
      setSessionTasks([]);
      return;
    }
    // Render-first: paint the cached authoritative task snapshot synchronously
    // when switching sessions, then reconcile in the background. Keeping the
    // seq map monotonic prevents an older in-flight response for a revisited
    // session from overwriting newer data.
    const cachedView = sessionViewStore.get(sessionId);
    if (cachedView) {
      const cachedTasks = tasksFromView(cachedView.tasks.value);
      setSessionTasks(cachedTasks);
      setConfiguredMaxTimeoutSecs(cachedView.tasks.value.configured_max_timeout_secs || 3600);
      setNextPulseAtMs(
        typeof cachedView.tasks.value.next_pulse_at_ms === 'number'
          ? cachedView.tasks.value.next_pulse_at_ms
          : null,
      );
      setPulseIntervalSecs(
        typeof cachedView.tasks.value.pulse_interval_secs === 'number'
          ? cachedView.tasks.value.pulse_interval_secs
          : null,
      );
    } else {
      // Never leave the previous session's process list visible while loading.
      setSessionTasks([]);
    }
    void refreshSessionTasks(sessionId);
    const onConfigReload = () => {
      const targetSid = activeIdRef.current ?? sessionId;
      if (targetSid) void refreshSessionTasks(targetSid);
    };
    window.addEventListener('jeikcode:config-reloaded', onConfigReload);
    return () => {
      window.removeEventListener('jeikcode:config-reloaded', onConfigReload);
    };
  }, [sessionId, refreshSessionTasks]);

  /** Last applied server snapshot stamp per session (daemon instance + revision). */
  const todoStampBySessionRef = useRef(new Map<string, RevisionStamp>());
  /** Last queue revision observed from `/chat/queue`; guards stale whole-list writes. */
  const queueRevisionBySessionRef = useRef(new Map<string, number>());
  /** Coalesce empty whole-list clears fired by duplicate mount effects. */
  const queueEmptyWriteInFlightRef = useRef<Set<string>>(new Set());
  const activeTodosBySessionRef = useRef<Map<string, TodoItem[]>>(new Map());
  // 每个会话一份实时清单。revision 是总线上最后一次 todo 调用，重放同一调用不会改文档。
  const todoLiveBySessionRef = useRef<Map<string, LiveTodoDocument>>(new Map());
  /**
   * 服务端最后一次权威快照是否为空（板已关闭/清空）。
   *
   * `/chat/watch` 会在重连时重放旧回合的 todo 工具帧；如果权威快照已经明确为空，
   * 这些历史帧必须被丢弃，否则旧计划会从回放里复活。只有 replay=false 的实时帧
   * （新一轮真正创建清单）才允许重新打开文档。
   */
  const todoBoardEmptyRef = useRef<Set<string>>(new Set());
  /**
   * 实时清单的本地版本号：每写入一次 +1。
   *
   * 服务端权威清单是异步取回的；只有版本号在请求期间未变，才允许用它整表覆盖。
   * 否则会用一份更旧的快照回滚刚刚落地的实时帧 —— 这是并发控制，不是防抖。
   */
  const todoLiveEpochRef = useRef<Map<string, number>>(new Map());
  function todoLiveEpoch(sessionId: string | null | undefined): number {
    return (sessionId && todoLiveEpochRef.current.get(sessionId)) || 0;
  }
  function bumpTodoLiveEpoch(sessionId: string | null | undefined) {
    if (!sessionId) return;
    todoLiveEpochRef.current.set(sessionId, todoLiveEpoch(sessionId) + 1);
  }

  /** Map the server-projected task section to the render TaskView shape. */
  function tasksFromView(view: TasksView | null | undefined): TaskView[] {
    if (!view || !Array.isArray(view.items)) return [];
    const now = typeof serverNowMs === 'function' ? serverNowMs() : Date.now();
    return view.items.map((row) => ({
      task_id: row.task_id,
      kind: (row.kind === 'detached_service' || row.kind === 'user_handoff'
        ? row.kind
        : 'promoted_foreground') as TaskView['kind'],
      pid: row.pid,
      command: row.command,
      uptime_secs:
        row.started_at_ms > 0
          ? Math.max(0, Math.floor((now - row.started_at_ms) / 1000))
          : row.uptime_secs,
      log_path: row.log_path,
      hard_limit_secs: row.hard_limit_secs,
      started_at_ms: row.started_at_ms,
      pty: row.pty ?? false,
      input_owner: row.input_owner,
    }));
  }

  /** Track last applied per-section revisions so unrelated deltas stay cheap. */
  const viewAppliedSectionsRef = useRef<
    Map<
      string,
      {
        boot: string;
        todos: number;
        tasks: number;
        steers: number;
        config: number;
        interactive: number;
        activity: number;
        usage: number;
      }
    >
  >(new Map());
  const lastViewActivityStatusRef = useRef<Map<string, string>>(new Map());
  const authorityPermissionCallIdRef = useRef<Map<string, string>>(new Map());
  const authorityUserInputIdRef = useRef<Map<string, number>>(new Map());

  function applyAuthorityTodos(sessionIdArg: string, view: SessionViewSnapshot['todos']['value'], bootId: string, epochChanged: boolean) {
    if (epochChanged) {
      todoStampBySessionRef.current.delete(sessionIdArg);
    }
    const items: TodoItem[] = (view.items ?? []).map((item) => ({
      ...(item.id ? { id: item.id } : {}),
      content: item.content,
      status:
        item.status === 'completed'
          ? 'completed'
          : item.status === 'in_progress'
            ? 'in_progress'
            : 'pending',
    }));
    // Reuse the existing authoritative snapshot path: it handles revision
    // arbitration, empty-board close, epoch bump and cache persistence.
    applyAuthoritativeTodos(sessionIdArg, items, undefined, view.revision, undefined);
  }

  function applyAuthoritySessionConfig(
    sid: string,
    config: SessionViewSnapshot['config']['value'],
  ) {
    const isActive = activeIdRef.current === sid;
    const hash =
      projectHashBySessionRef.current.get(sid) ??
      (isActive ? viewedProjectHashRef.current : null);
    if (config.provider) {
      const knownProvider =
        providerCacheRef.current.get(providerCacheKey(sid)) ??
        (isActive ? providerRef.current : null);
      if (config.provider !== knownProvider) {
        providerCacheRef.current.set(providerCacheKey(sid), config.provider);
        if (hash) updateSessionCacheMeta(hash, sid, { preferredModel: config.provider });
        if (isActive) {
          setProvider(config.provider);
          providerPinnedRef.current = true;
        }
      }
    }
    // 无会话级覆盖（config 为 null）统一按「继承模型默认」表示（undefined），
    // 与快照缺字段 / 落地页回退显示同口径，避免闪现或停在 Default。
    const effort = config.reasoning_effort ?? undefined;
    const budget = config.thinking_budget ?? undefined;
    const knownEffort = effortCacheRef.current.get(sid);
    if (!knownEffort || knownEffort.effort !== effort || knownEffort.budget !== budget) {
      effortCacheRef.current.set(sid, { effort, budget });
      if (hash) {
        updateSessionCacheMeta(hash, sid, {
          reasoningEffort: effort ?? null,
          thinkingBudget: budget ?? null,
        });
      }
      if (isActive) {
        setSessionEffort(effort);
        setSessionBudget(budget);
      }
    }
    const normalizedMode = String(config.approval_mode || '').trim().toLowerCase();
    const mode: ApprovalMode | null =
      normalizedMode === 'build' ||
      normalizedMode === 'accept_edits' ||
      normalizedMode === 'bypass' ||
      normalizedMode === 'plan'
        ? (normalizedMode as ApprovalMode)
        : null;
    if (config.global_mode !== globalModeRef.current) {
      globalModeRef.current = config.global_mode;
      setGlobalModeEnabled(config.global_mode);
    }
    if (mode) {
      const key = modeCacheKey(sid);
      if (!config.global_mode) modeCacheRef.current.set(sid, mode);
      if (isActive) {
        if (nativeModeRef.current !== mode || modeState.confirmedMode !== mode) {
          nativeModeRef.current = mode;
          setModeState(initModeState(mode));
        }
      } else if (modeCacheRef.current.get(key) !== mode) {
        modeCacheRef.current.set(key, mode);
      }
    }
  }

  function applyAuthorityInteractive(
    sid: string,
    view: SessionViewSnapshot['interactive']['value'],
  ) {
    if (activeIdRef.current !== sid) return;
    const pending = Array.isArray(view?.pending) ? view.pending : [];
    const permissionItem = pending.find((item) => item.kind === 'permission_request');
    const previousCallId = authorityPermissionCallIdRef.current.get(sid) ?? null;
    if (permissionItem) {
      const payload = permissionItem.payload as unknown as PermissionRequestEvent;
      const callId = typeof payload?.call_id === 'string' ? payload.call_id : '';
      if (callId && callId !== previousCallId) {
        if (
          nativeModeRef.current === 'bypass' ||
          modeState.confirmedMode === 'bypass' ||
          transcriptToolCallIsResolved(messagesRef.current, callId)
        ) {
          authorityPermissionCallIdRef.current.delete(sid);
        } else {
          authorityPermissionCallIdRef.current.set(sid, callId);
          updateToolInLastAssistant(callId, { status: 'waiting_approval' });
          onPermission(payload);
        }
      }
    } else if (previousCallId) {
      authorityPermissionCallIdRef.current.delete(sid);
      onPermissionResolved?.(previousCallId);
    }
    const userInputItem = pending.find((item) => item.kind === 'user_input_request');
    const previousInputId = authorityUserInputIdRef.current.get(sid) ?? null;
    if (userInputItem) {
      const payload = userInputItem.payload as unknown as UserInputRequestEvent;
      const reqId = Number((payload as { request_id?: number }).request_id ?? userInputItem.request_id);
      if (Number.isFinite(reqId) && reqId !== previousInputId) {
        authorityUserInputIdRef.current.set(sid, reqId);
        setUserInputReq(payload);
      }
    } else if (previousInputId != null) {
      authorityUserInputIdRef.current.delete(sid);
      setUserInputReq((cur) =>
        cur && Number((cur as { request_id?: number }).request_id) === previousInputId ? null : cur,
      );
    }
  }

  function applyAuthoritySessionUsage(sid: string, value: unknown) {
    if (!value || typeof value !== 'object') return;
    const raw = value as Partial<SessionTokenUsage> & Record<string, unknown>;
    if (
      typeof raw.prompt !== 'number' ||
      typeof raw.completion !== 'number' ||
      typeof raw.total !== 'number'
    ) {
      return;
    }
    if (Object.prototype.hasOwnProperty.call(raw, 'context_breakdown') && !raw.context_breakdown) {
      rememberContextBreakdown(sid, null);
    }
    applySessionTokens(sid, messageCacheRef.current.get(sid) ?? [], raw as SessionTokenUsage, {
      trustServerUsage: true,
    });
  }

  function applyAuthorityFrame(sid: string, frame: SessionViewFrame, forceSections = false) {
    const result =
      frame.type === 'view_snapshot'
        ? sessionViewStore.applySnapshot(frame)
        : sessionViewStore.applyDelta(frame);
    if (!result.accepted) {
      if (!(forceSections && frame.type === 'view_snapshot')) {
        if (result.gap) throw new Error('session_view_gap');
        return;
      }
    }
    const snap = sessionViewStore.get(sid) ?? (frame.type === 'view_snapshot' ? frame : null);
    if (!snap) return;
    if (result.epochChanged) {
      // Daemon restart: revision watermarks reset for this session.
      todoStampBySessionRef.current.delete(sid);
      queueRevisionBySessionRef.current.delete(sid);
      viewAppliedSectionsRef.current.delete(sid);
      lastViewActivityStatusRef.current.delete(sid);
      authorityPermissionCallIdRef.current.delete(sid);
      authorityUserInputIdRef.current.delete(sid);
    }
    if (forceSections) {
      viewAppliedSectionsRef.current.delete(sid);
      lastViewActivityStatusRef.current.delete(sid);
      authorityPermissionCallIdRef.current.delete(sid);
      authorityUserInputIdRef.current.delete(sid);
    }
    const applied = viewAppliedSectionsRef.current.get(sid);
    const needs = (
      section: 'todos' | 'tasks' | 'steers' | 'config' | 'interactive' | 'activity' | 'usage',
    ): boolean => {
      if (!applied || applied.boot !== snap.boot_id) return true;
      return snap[section].revision > applied[section];
    };
    if (needs('todos')) {
      applyAuthorityTodos(sid, snap.todos.value, snap.boot_id, result.epochChanged);
    }
    if (needs('tasks')) {
      const cachedTasks = tasksFromView(snap.tasks.value);
      if (activeIdRef.current === sid) {
        setSessionTasks(cachedTasks);
        const cfg = snap.tasks.value.configured_max_timeout_secs;
        if (cfg > 0) setConfiguredMaxTimeoutSecs(cfg);
        setNextPulseAtMs(
          typeof snap.tasks.value.next_pulse_at_ms === 'number'
            ? snap.tasks.value.next_pulse_at_ms
            : null,
        );
        setPulseIntervalSecs(
          typeof snap.tasks.value.pulse_interval_secs === 'number'
            ? snap.tasks.value.pulse_interval_secs
            : null,
        );
      }
    }
    if (needs('steers')) {
      const queueView = snap.steers.value;
      const known = queueRevisionBySessionRef.current.get(sid) ?? 0;
      if (shouldApplyRevision(known, queueView.queue_revision)) {
        queueRevisionBySessionRef.current.set(sid, queueView.queue_revision);
        applyServerQueue(
          sid,
          queueView.queue as unknown as QueuedMessageApiItem[],
        );
      }
    }
    if (needs('config')) {
      applyAuthoritySessionConfig(sid, snap.config.value);
    }
    if (needs('interactive')) {
      applyAuthorityInteractive(sid, snap.interactive.value);
    }
    if (needs('activity')) {
      const status = snap.activity.value.status;
      if (lastViewActivityStatusRef.current.get(sid) !== status) {
        lastViewActivityStatusRef.current.set(sid, status);
        if (sid === activeIdRef.current) {
          applyReplaySessionStatus(sid, status);
        }
      }
    }
    if (needs('usage')) {
      applyAuthoritySessionUsage(sid, snap.usage.value);
    }
    viewAppliedSectionsRef.current.set(sid, {
      boot: snap.boot_id,
      todos: snap.todos.revision,
      tasks: snap.tasks.revision,
      steers: snap.steers.revision,
      config: snap.config.revision,
      interactive: snap.interactive.revision,
      activity: snap.activity.revision,
      usage: snap.usage.revision,
    });
  }

  // Subscribe to the unified view authority for the active session. Cached
  // snapshots are painted synchronously on switch; deltas are revision-checked
  // and a gap / boot change triggers a clean reconnect snapshot.
  useEffect(() => {
    const sid = sessionId;
    if (!sid) return;
    let cancelled = false;
    const abort = new AbortController();
    const cached = sessionViewStore.get(sid);
    if (cached) {
      // Restore cached sections synchronously before any network round-trip.
      applyAuthorityFrame(sid, { type: 'view_snapshot', ...cached }, true);
    }
    const run = async () => {
      while (!cancelled && !abort.signal.aborted) {
        try {
          await watchSessionView(
            sid,
            (frame) => applyAuthorityFrame(sid, frame),
            abort.signal,
          );
        } catch (error) {
          if ((error as { name?: string })?.name === 'AbortError' || abort.signal.aborted) {
            break;
          }
          const message = error instanceof Error ? error.message : String(error);
          if (/HTTP (400|404)\b/.test(message)) {
            // Older daemons may not expose /sessions/:id/view; legacy
            // /sessions/:id/tasks + /chat queue hydration remain the fallback.
            break;
          }
        }
        if (cancelled || abort.signal.aborted) break;
        await new Promise((resolve) => window.setTimeout(resolve, 800));
      }
    };
    void run();
    return () => {
      cancelled = true;
      abort.abort();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [sessionId]);
  // 幂等键必须跨刷新存活：/chat/watch 会重放整轮事件，而 todowrite 的 plan/批量 add 是
  // 整表替换（todos.ts），重复折叠会把最新清单打回旧状态。直接从 localStorage 水合恢复。
  const todoAppliedCallIdsRef = useRef<Map<string, Set<string>>>(loadAppliedTodoCallIds());
  function persistAppliedTodoIds() {
    saveAppliedTodoCallIds(todoAppliedCallIdsRef.current);
  }
  /**
   * 幂等键种子：只做"并入"，绝不覆盖。
   * 种子来源（画布窗口内的 todo 调用）天然看不到窗口外的历史 plan，覆盖式种子会把
   * 持久化下来的保护集合冲掉，重放又能把已完成清单打回旧状态。
   */
  function seedAppliedTodoIds(sessionId: string | null | undefined, ids: Iterable<string | null | undefined>) {
    if (!sessionId) return;
    const applied = appliedTodoIdsFor(sessionId);
    let changed = false;
    for (const id of ids) {
      if (id && !applied.has(id)) {
        applied.add(id);
        changed = true;
      }
    }
    if (changed) persistAppliedTodoIds();
  }
  function areTodosEqual(
    a: Array<{ content: string; status: string }> | null | undefined,
    b: Array<{ content: string; status: string }> | null | undefined,
  ): boolean {
    if (!a && !b) return true;
    if (!a || !b) return false;
    if (a.length !== b.length) return false;
    for (let i = 0; i < a.length; i++) {
      const itemA = a[i];
      const itemB = b[i];
      if (!itemA || !itemB) return false;
      if (itemA.content !== itemB.content || itemA.status !== itemB.status) return false;
    }
    return true;
  }

  function applySessionStickyTodos(sessionId: string | null | undefined, items: TodoItem[] | null) {
    const sticky = items && items.length > 0 ? items.map((i) => ({ ...i })) : null;
    const current = activeTodosRef.current;
    if (sessionId) {
      if (sticky) activeTodosBySessionRef.current.set(sessionId, sticky);
      else {
        // 关键防线：清单全完成时**绝不能**清空幂等键。那正是最容易被重放覆盖的时刻
        // （旧 plan 一重折就把打钩状态打回原形并定格）。新计划自带新 callId，无需清空。
        activeTodosBySessionRef.current.delete(sessionId);
      }
    }
    // 会话隔离硬约束：后台会话的晚到响应只更新 per-session 缓存，绝不写当前视图。
    // 否则 A 会话的 todo 会串进正在查看的 B 会话面板与缓存。
    if (sessionId && sessionId !== activeIdRef.current) return;
    // 关键防抖：全量比对（数量、内容、状态）。若完全相等，直接跳过，杜绝任何 DOM 抖动闪烁！
    if (areTodosEqual(current, sticky)) return;
    // 只要有任何一处不一致（无论是数量变化还是状态变动），直接以服务端为权威整体覆盖并反写缓存，干脆快速！
    setActiveTodos(sticky);
    activeTodosRef.current = sticky;
    if (sessionId) {
      scheduleCanvasCacheSave();
    }
  }

  /**
   * 转录被物理回退（回溯 / 删除整轮 / 删除回答 / 停止回落）之后重新对齐清单。
   *
   * 旧策略是一刀切清空：同一轮内建立又删除时没错，但跨轮次会误杀 —— A 轮建立的计划
   * 若只在 steer 之后被改过几项，回溯掉 steer 之后的消息不该把 A 轮的计划一起清掉。
   * 现在后端按「剩余转录」重新推导 todo 板（derive_current_todos），前端直接拉回权威清单：
   * 该操作消息之前的动作原样保留，被删掉的动作自然消失；整轮删完则为空（与旧行为等价）。
   *
   * 不动幂等键：被删行的 callId 留着无害（防旧帧重放），剩余行仍需保护。
   */
  function resyncTodosAfterMutation(sessionId: string | null | undefined) {
    if (!sessionId) return;
    const hash =
      projectHashBySessionRef.current.get(sessionId) ||
      (sessionId === activeIdRef.current ? viewedProjectHashRef.current : null) ||
      activeSession?.project_hash ||
      '';
    if (!hash) {
      // 拿不到 project hash（极早期）→ 先清本地文档，下次会话加载以服务端为准重建。
      writeLiveTodo(sessionId, null);
      return;
    }
    void pullSession({ projectHash: hash, sessionId, mode: 'snapshot', limit: 1 })
      .then((detail) => {
        const items = Array.isArray(detail?.todos) ? detail.todos : [];
        applyAuthoritativeTodos(
          sessionId,
          items,
          undefined,
          detail?.todos_revision,
          detail?.daemon_instance_id,
        );
      })
      .catch(() => {
        writeLiveTodo(sessionId, null);
      });
  }
  function adoptStickyFromMessages(
    sessionId: string | null | undefined,
    messages: Message[],
    stashed?: TodoItem[] | null,
    authoritativeTodos?: TodoItem[] | null,
  ) {
    const surface = hydrateSession(messages, authoritativeTodos, stashed);
    applySessionStickyTodos(sessionId, surface.todos);
    if (sessionId) {
      bumpTodoLiveEpoch(sessionId);
      const hydrated = reduceLiveTodo(null, { type: 'hydrate', items: surface.todos ?? [] });
      if (hydrated) todoLiveBySessionRef.current.set(sessionId, hydrated);
      else todoLiveBySessionRef.current.delete(sessionId);
    }
    if (!sessionId) return;
    seedAppliedTodoIds(sessionId, surface.appliedTodoIds);
  }
  /**
   * 以服务端 `todos` 为唯一权威，整表覆盖本地实时清单。
   *
   * `todos` 来自会话唯一的 `TodoBoard`（工具每次执行同步提交），不是滞后的磁盘快照：
   *  - 有任何一项不同 → 整体替换；
   *  - 空表同样是权威 —— 全部完成已关闭 / 已回溯，必须清空面板与缓存。
   *
   * `requestEpoch` 是发起请求时的本地版本号：期间若有实时帧推进了清单，这份响应
   * 已经过期，丢弃（避免旧快照回滚新状态）。
   */
  function applyAuthoritativeTodos(
    sessionId: string | null | undefined,
    items: TodoItem[] | null | undefined,
    requestEpoch?: number,
    revision?: number,
    daemonInstanceId?: string,
  ): boolean {
    if (!sessionId) return false;
    if (requestEpoch !== undefined && todoLiveEpoch(sessionId) !== requestEpoch) return false;
    if (!Array.isArray(items)) return false;
    // 版本仲裁：服务端是唯一写入者，低 revision 的晚到快照绝不能回滚高版本。
    // revision 只在同一个 daemon 实例内单调；实例变化（daemon 重启）时开启新纪元，
    // 否则重启后的权威空快照（revision 0/N）会被旧实例的高 revision 永久拒绝。
    if (daemonInstanceId || typeof revision === 'number') {
      const decision = arbitrateRevisionStamp(todoStampBySessionRef.current.get(sessionId), {
        instance: daemonInstanceId,
        revision,
      });
      if (!decision.accept) return false;
      todoStampBySessionRef.current.set(sessionId, decision.stamp);
    }
    writeLiveTodo(sessionId, reduceLiveTodo(null, { type: 'hydrate', items }));
    if (items.length === 0) todoBoardEmptyRef.current.add(sessionId);
    else todoBoardEmptyRef.current.delete(sessionId);
    return true;
  }
  /** Record whether a LIVE todo frame left the board empty; replay must not reopen it. */
  function noteLiveTodoDocument(
    sessionId: string | null | undefined,
    doc: LiveTodoDocument | null,
  ) {
    if (!sessionId) return;
    if (doc && doc.items.length > 0) todoBoardEmptyRef.current.delete(sessionId);
    else todoBoardEmptyRef.current.add(sessionId);
  }
  function liveTodoDoc(sessionId: string | null | undefined): LiveTodoDocument | null {
    if (sessionId) {
      const stored = todoLiveBySessionRef.current.get(sessionId);
      if (stored) return stored;
    }
    const items = sessionId
      ? activeTodosBySessionRef.current.get(sessionId) ?? null
      : activeTodosRef.current;
    if (!items || items.length === 0) return null;
    return { items, revision: null, resultApplied: false };
  }
  function writeLiveTodo(
    sessionId: string | null | undefined,
    doc: LiveTodoDocument | null,
    opts?: { bumpEpoch?: boolean },
  ) {
    // 重放帧描述的是历史状态，不是“更新的一次写入”。若它也推进 epoch，
    // 正在飞行中的权威快照（尤其是空板清空）会因 epoch 变化被丢弃，旧清单复活。
    if (opts?.bumpEpoch !== false) bumpTodoLiveEpoch(sessionId);
    if (sessionId) {
      if (doc) todoLiveBySessionRef.current.set(sessionId, doc);
      else todoLiveBySessionRef.current.delete(sessionId);
    }
    const items = doc?.items ?? null;
    if (!sessionId || sessionId === activeIdRef.current) {
      applySessionStickyTodos(sessionId, items);
      return;
    }
    if (items && items.length > 0) activeTodosBySessionRef.current.set(sessionId, items);
    else activeTodosBySessionRef.current.delete(sessionId);
  }
  /** 最终停止且正文已经落地。只有全部勾完才贴到最后一条助手消息，然后清掉实时清单。 */
  function commitActiveTodosIntoLastAssistant() {
    const sid = activeIdRef.current;
    if (!sid) return;
    const doc = liveTodoDoc(sid);
    const settled = settleLiveTodo(doc);
    if (!settled.archive) return;
    const next = placeArchivedTodos(messagesRef.current, settled.archive, doc?.revision ?? null);
    messagesRef.current = next;
    // 折叠渲染时 messagesRef 只是窗口：补回缓存里更早的历史，不能整张覆盖。
    messageCacheRef.current.set(sid, unionOlderHistory(next, messageCacheRef.current.get(sid)));
    writeLiveTodo(sid, settled.next);
    // 归档会把 todo 面板从输入区搬进正文：高度变化必须走阅读锚点事务，
    // 否则浏览器按像素保留 scrollTop，滚动条会自己跳到中间。
    timelineFollowRef.current?.beginSwap();
    setMessages({ type: 'replace', rows: next });
    timelineFollowRef.current?.endSwap();
  }
  function archiveBackgroundTodos(sessionId: string) {
    if (!sessionId || sessionId === activeIdRef.current) return;
    const doc = liveTodoDoc(sessionId);
    const settled = settleLiveTodo(doc);
    if (!settled.archive) return;
    const cached = messageCacheRef.current.get(sessionId);
    if (cached) {
      messageCacheRef.current.set(
        sessionId,
        placeArchivedTodos(cached, settled.archive, doc?.revision ?? null),
      );
    }
    writeLiveTodo(sessionId, settled.next);
  }
  function appliedTodoIdsFor(sessionId: string | null | undefined): Set<string> {
    if (!sessionId) return new Set();
    let ids = todoAppliedCallIdsRef.current.get(sessionId);
    if (!ids) {
      ids = new Set();
      todoAppliedCallIdsRef.current.set(sessionId, ids);
    }
    return ids;
  }
  // Auxiliary persistence failures belong to application chrome, not the
  // assistant transcript. Replacing this value also deduplicates repeated
  // failures for the same session/path.
  const [persistenceWarning, setPersistenceWarning] = useState<string | null>(null);
  // 正在拉取某会话历史：用于抑制落地页，避免切到「有内容的会话」时先闪一下落地页。
  const [loading, setLoading] = useState(false);
  const [provider, setProvider] = useState<string | null>(null);
  const providerRef = useRef<string | null>(provider);
  providerRef.current = provider;
  const providerPinnedRef = useRef(false);
  const providerOwnerSessionIdRef = useRef<string | null>(sessionId ?? null);
  const prevLayoutSessionIdRef = useRef<string | null>(sessionId ?? null);
  const providerResetInLayoutRef = useRef(false);
  const NEW_SESSION_PROVIDER_KEY = '__new__';
  const providerCacheRef = useRef(new Map<string, string>());
  const NEW_SESSION_MODE_KEY = '__new__';
  const modeCacheRef = useRef(new Map<string, ApprovalMode>());
  const effortCacheRef = useRef(
    new Map<string, { effort: string | undefined; budget: number | undefined }>(),
  );
  const [sessionEffort, setSessionEffort] = useState<string | null | undefined>(undefined);
  const [sessionBudget, setSessionBudget] = useState<number | null | undefined>(undefined);
  const sessionRequestParamsBySessionRef = useRef(
    new Map<string, Record<string, SessionRequestParams>>(),
  );
  const [sessionRequestParams, setSessionRequestParams] = useState<
    Record<string, SessionRequestParams>
  >({});
  const draftRequestOverridesRef = useRef<DraftSessionRequestOverrides>({});
  const prevRequestSessionIdRef = useRef<string | null>(sessionId ?? null);
  const requestParamsLoadSeqRef = useRef(0);
  const updateSessionRequestParams = useCallback(
    (sid: string | null, provider: string, params: SessionRequestParams) => {
      if (!sid) return;
      if (activeIdRef.current === sid) {
        requestParamsLoadSeqRef.current += 1;
      }
      const current = sessionRequestParamsBySessionRef.current.get(sid) ?? {};
      const next = { ...current, [provider]: params };
      sessionRequestParamsBySessionRef.current.set(sid, next);
      if (activeIdRef.current === sid) setSessionRequestParams(next);
    },
    [],
  );

  const refreshSessionRequestParams = useCallback(
    (targetSessionId?: string | null) => {
      const sid = targetSessionId !== undefined ? targetSessionId : activeIdRef.current;
      if (!sid) return;
      const seq = ++requestParamsLoadSeqRef.current;
      void getSessionRequestParams(sid)
        .then((result) => {
          if (seq !== requestParamsLoadSeqRef.current) return;
          const map = result as Record<string, SessionRequestParams>;
          sessionRequestParamsBySessionRef.current.set(sid, map);
          if (activeIdRef.current === sid) {
            setSessionRequestParams(map);
          }
        })
        .catch(() => {});
    },
    [],
  );

  useEffect(() => {
    const sid = sessionId ?? null;
    const prevSid = prevRequestSessionIdRef.current;
    prevRequestSessionIdRef.current = sid;
    if (!sid) {
      requestParamsLoadSeqRef.current += 1;
      if (prevSid) {
        draftRequestOverridesRef.current = {};
      }
      setSessionRequestParams(
        buildDraftSessionRequestParamsMap(
          draftRequestOverridesRef.current,
          modelCatalogRef.current,
        ),
      );
      return;
    }
    const cached = sessionRequestParamsBySessionRef.current.get(sid);
    setSessionRequestParams(cached ?? {});
    refreshSessionRequestParams(sid);
  }, [sessionId, refreshSessionRequestParams]);

  useEffect(() => {
    if (sessionId ?? activeIdRef.current) return;
    setSessionRequestParams(
      buildDraftSessionRequestParamsMap(draftRequestOverridesRef.current, modelCatalog),
    );
  }, [sessionId, modelCatalog]);
  const rememberSessionEffort = useCallback(
    (sid: string | null, effort: string | null | undefined, budget: number | null | undefined) => {
      // 无会话级覆盖（服务端 null / 缺省）统一按「继承模型默认」表示（undefined）：
      // 不再显示成显式 Default，而是回退到模型默认档位，与落地页回退显示保持一致。
      const nextEffort = effort ?? undefined;
      const nextBudget = budget ?? undefined;
      setSessionEffort(nextEffort);
      setSessionBudget(nextBudget);
      if (sid) {
        effortCacheRef.current.set(sid, { effort: nextEffort, budget: nextBudget });
        const hash = projectHashBySessionRef.current.get(sid) || viewedProjectHashRef.current;
        if (hash) {
          updateSessionCacheMeta(hash, sid, {
            reasoningEffort: nextEffort ?? null,
            thinkingBudget: nextBudget ?? null,
          });
        }
      }
    },
    [],
  );
  const restoreSessionEffort = useCallback(
    (sid: string | null, fallback: { effort?: string | null; budget?: number | null } | null) => {
      const cached = sid ? effortCacheRef.current.get(sid) : undefined;
      if (cached) {
        setSessionEffort(cached.effort);
        setSessionBudget(cached.budget);
        return;
      }
      // 会话自己存过强度就用它；否则回退到 provider 继承（undefined）。
      setSessionEffort(fallback?.effort ?? undefined);
      setSessionBudget(fallback?.budget ?? undefined);
    },
    [],
  );
  const modeCacheKey = useCallback(
    (sid: string | null) => sid ?? NEW_SESSION_MODE_KEY,
    [],
  );
  const restoreModeForSession = useCallback(
    (sid: string | null, fallbackMode?: ApprovalMode | null, isProtocol?: boolean) => {
      if (isProtocol) {
        nativeModeRef.current = 'bypass';
        setModeState(initModeState('bypass'));
        return;
      }
      const cached = modeCacheRef.current.get(modeCacheKey(sid));
      if (cached) {
        nativeModeRef.current = cached;
        setModeState(initModeState(cached));
        return;
      }
      if (fallbackMode) {
        modeCacheRef.current.set(modeCacheKey(sid), fallbackMode);
        nativeModeRef.current = fallbackMode;
        setModeState(initModeState(fallbackMode));
        return;
      }
      if (sid) {
        getApprovalMode(sid)
          .then((m) => {
            if (activeIdRef.current === sid) {
              modeCacheRef.current.set(modeCacheKey(sid), m);
              nativeModeRef.current = m;
              setModeState(initModeState(m));
            }
          })
          .catch(() => {});
      }
    },
    [modeCacheKey],
  );
  const localTurnSessionsRef = useRef(new Set<string>());
  const backgroundRunningSessionsRef = useRef(new Set<string>());
  /** Project bucket for a session we may finish off-screen. */
  const projectHashBySessionRef = useRef(new Map<string, string>());
  const backgroundFinishTimerRef = useRef<number | null>(null);
  const defaultProviderName = useCallback(
    () => modelCatalog.find((m) => m.is_default)?.provider
      ?? modelCatalog[0]?.provider
      ?? null,
    [modelCatalog],
  );
  const providerCacheKey = useCallback(
    (sid: string | null) => sid ?? NEW_SESSION_PROVIDER_KEY,
    [],
  );
  const restoreProviderForSession = useCallback(
    (sid: string | null, fallbackPreferred?: string | null) => {
      const cached = providerCacheRef.current.get(providerCacheKey(sid));
      if (cached) {
        setProvider(cached);
        providerPinnedRef.current = true;
        return;
      }
      if (fallbackPreferred) {
        setProvider(fallbackPreferred);
        providerCacheRef.current.set(providerCacheKey(sid), fallbackPreferred);
        providerPinnedRef.current = true;
        return;
      }
      setProvider(defaultProviderName());
      providerPinnedRef.current = false;
    },
    [defaultProviderName, providerCacheKey],
  );
  const followDefaultProvider = useCallback(
    (name: string) => {
      if (providerPinnedRef.current) return;
      // 只有在空会话落地页（无消息、无历史）时才跟随全局默认模型！已有会话坚决不跟随！
      const isNewLanding =
        !activeIdRef.current ||
        (activeSession?.id === activeIdRef.current &&
          (activeSession?.message_count ?? 0) === 0 &&
          messagesRef.current.length === 0);
      if (!isNewLanding) return;
      setProvider(name);
    },
    [activeSession],
  );

  useEffect(() => {
    let active = true;
    const fetchCatalog = () => {
      getModels()
        .then((m) => {
          if (active) setModelCatalog(m);
          refreshSessionRequestParams();
        })
        .catch(() => {});
    };
    fetchCatalog();

    window.addEventListener('jeikcode:config-reloaded', fetchCatalog);
    window.addEventListener('jeikcode:reload-models', fetchCatalog);
    return () => {
      active = false;
      window.removeEventListener('jeikcode:config-reloaded', fetchCatalog);
      window.removeEventListener('jeikcode:reload-models', fetchCatalog);
    };
  }, [provider, refreshSessionRequestParams]);

  const activeModelMeta = modelCatalog.find((m) => m.provider === provider)
    ?? modelCatalog.find((m) => m.is_default)
    ?? modelCatalog[0];
  const effectiveProvider = provider ?? activeModelMeta?.provider ?? '';
  const contextLimit = sessionRequestParams[effectiveProvider]?.context_window
    ?? activeModelMeta?.context_window;
  // 审批模式（build / accept_edits / bypass / plan）。进程级 runtime 状态，
  // 由 /live snapshot + 'mode' 事件同步，切换调 postLiveMode（当前回合立即生效）。
  // confirmedMode 是 daemon 已确认值。--host 新建会话默认 Build；协议会话观察时显示 Auto。
  const cachedBootMode = peekBootstrapCache()?.approval_mode;
  const [modeState, setModeState] = useState(() =>
    initModeState((cachedBootMode?.mode ?? 'build') as ApprovalMode),
  );
  /** 全局模式开关（默认关闭）。开启后所有会话统一跟随 `modeState.confirmedMode`。 */
  const [globalModeEnabled, setGlobalModeEnabled] = useState(() => Boolean(cachedBootMode?.global));
  const globalModeRef = useRef(globalModeEnabled);
  globalModeRef.current = globalModeEnabled;
  /** 由渲染作用域赋值；事件处理器通过 ref 调用以拿到最新闭包。 */
  const applyOwnSessionModeRef = useRef<(sid: string) => void>(() => {});
  const nativeModeRef = useRef<ApprovalMode>((cachedBootMode?.mode ?? 'build') as ApprovalMode);
  const protocolSessionRef = useRef(false);
  const [pendingAttach, setPendingAttach] = useState<PendingAttach[]>(() =>
    initialDraft?.images ? imagesToPending(initialDraft.images) : [],
  );
  const pendingAttachRef = useRef(pendingAttach);
  pendingAttachRef.current = pendingAttach;
  const initialBubbleDraft = sessionId ? loadBubbleEditDraft(sessionId) : null;
  const [editingSourceIndex, setEditingSourceIndex] = useState<number | null>(() =>
    initialBubbleDraft?.sourceIndex ?? null,
  );
  const [bubbleEditDraft, setBubbleEditDraft] = useState<BubbleEditDraft | null>(() => initialBubbleDraft);
  const isFirstMountRef = useRef(true);
  const nativeFileInputRef = useRef<HTMLInputElement>(null);
  const attachFolderPickInFlightRef = useRef(false);
  const [attachFolderPickerOpen, setAttachFolderPickerOpen] = useState(false);
  const [dragOver, setDragOver] = useState(false);
  const [uploading, setUploading] = useState(false);
  const [uploadProgress, setUploadProgress] = useState<UploadProgress | null>(null);
  const [attachError, setAttachError] = useState<string | null>(null);
  const [confirmModal, setConfirmModal] = useState<{
    open: boolean;
    title: string;
    body: string;
    danger?: boolean;
    confirmLabel?: string;
    cancelLabel?: string;
    icon?: ConfirmDialogIcon;
    onConfirm: () => Promise<void> | void;
  }>({
    open: false,
    title: '',
    body: '',
    onConfirm: () => {},
  });
  const [slashSkills, setSlashSkills] = useState<SkillInfo[] | null>(null);
  const [slashUserCommands, setSlashUserCommands] = useState<CommandInfo[] | null>(null);
  useEffect(() => {
    setSlashSkills(null);
    setSlashUserCommands(null);
  }, [effectiveWorkingDir]);
  const [slashLoading, setSlashLoading] = useState(false);
  const [slashCommandsLoading, setSlashCommandsLoading] = useState(false);
  const [slashOpen, setSlashOpen] = useState(false);
  const [slashQuery, setSlashQuery] = useState('');
  const [slashIndex, setSlashIndex] = useState(0);
  // The /skills command opens a pure skills browser (no commands). Set while that
  // browser is showing; cleared as soon as the user types (normal mixed filtering).
  const [slashSkillsOnly, setSlashSkillsOnly] = useState(false);
  const [hashReferences, setHashReferences] = useState<{ label: string; project_hash: string; session_id?: string }[]>(() => loadComposerDraft(sessionId, composerDraftScope)?.references ?? []);
  const hashReferencesRef = useRef(hashReferences);
  hashReferencesRef.current = hashReferences;
  const [hashOpen, setHashOpen] = useState(false);
  const [hashProject, setHashProject] = useState<ProjectInfo | null>(null);
  const [hashSessions, setHashSessions] = useState<SessionMetaWithProject[]>([]);
  const [hashIndex, setHashIndex] = useState(0);
  const [hashLoading, setHashLoading] = useState(false);
  const hashRequestRef = useRef(0);
  const [atOpen, setAtOpen] = useState(false);
  const [atQuery, setAtQuery] = useState('');
  const [atIndex, setAtIndex] = useState(0);
  const [atItems, setAtItems] = useState<{ name: string; is_dir: boolean }[]>([]);
  const [atLoading, setAtLoading] = useState(false);
  // Pending structured input from either transport. The event's optional session_id
  // selects `/chat/user-input`; legacy live requests used the bound `/live` runtime.
  const [userInputReq, setUserInputReq] = useState<UserInputRequestEvent | null>(null);
  useEffect(() => {
    onBindReviewDismiss?.({
      // /live permission cards were retired with the live transport; /chat uses
      // the `onPermission` prop and `/chat/permission` instead.
      permission: () => {},
      userInput: (requestId?: number) =>
        setUserInputReq((cur) =>
          requestId !== undefined ? resolveUserInputRequest(cur, requestId) : null,
        ),
    });
  }, [onBindReviewDismiss]);
  const abortRef = useRef<AbortController | null>(null);
  const requestIdRef = useRef<string | null>(null);
  /** 专用于跟踪当前正在活跃接收 streamChat 的本地请求 ID（UUID），防止被后台查询异步改写的 requestIdRef 干扰 */
  const activeStreamRequestIdRef = useRef<string | null>(null);
  /** 按会话隔离本端发起的活跃本地流，切会话时保留控制器并在切回时无缝接管，杜绝双流并行与重放重叠 */
  const localActiveStreamsBySessionRef = useRef<Map<string, {
    abortController: AbortController;
    requestId: string;
    /** `/chat/watch` 观察流注册的条目：只代表“看见它在跑”，不代表本端拥有回合。 */
    watchOnly?: boolean;
  }>>(new Map());
  /** 按会话隔离待去重自身用户消息 echo */
  const pendingSelfEchoBySessionRef = useRef<Map<string, Array<{ id: string; text: string }>>>(new Map());
  /** 会话切入时的画布就绪标记：当前会话内存缓存已完全同步落入 messagesRef.current 和 state 后标记为该 sessionId */
  const canvasReadySessionIdRef = useRef<string | null>(null);
  /** 挂载就绪前的推流暂存队列（按 sessionId 隔离） */
  const preMountStreamBufferRef = useRef<Map<string, Array<{ frame: SSEEvent; opts?: any }>>>(new Map());

  function flushPreMountStreamBuffer(sid: string | null) {
    if (!sid || activeIdRef.current !== sid) return;
    const buffer = preMountStreamBufferRef.current.get(sid);
    if (!buffer || buffer.length === 0) return;
    preMountStreamBufferRef.current.delete(sid);
    for (const item of buffer) {
      if (item.frame.type === 'text' || item.frame.type === 'reasoning') {
        ensureAssistantBubbleForWatch();
      }
      handleEvent(item.frame, item.opts);
    }
    timelineFollow.changed();
  }
  const liveLifecycleRef = useRef(createLiveLifecycleState());
  const bottomRef = useRef<HTMLDivElement>(null);
  // Scroll container + "am I at the bottom?" tracking. Auto-follow during streaming
  // ONLY while the user is at the bottom; scrolling up releases the follow so history
  // stays put. A ref (not state) avoids re-rendering on every scroll event.
  const scrollRef = useRef<HTMLDivElement>(null);
  const atBottomRef = useRef(true);
  // One-shot layout settle for the initial tail. Async Markdown/tool-card
  // expansion can finish after the first bottom write; do not keep re-pinning
  // after the user starts loading older history.
  const initialPinPendingRef = useRef(false);
  const [showJumpBtn, setShowJumpBtn] = useState(false);
  const timelineFollowRef = useRef<ReturnType<typeof createTimelineFollow> | null>(null);
  if (!timelineFollowRef.current) {
    timelineFollowRef.current = createTimelineFollow(atBottomRef, setShowJumpBtn);
  }
  const timelineFollow = timelineFollowRef.current;
  // 输入框自适应高度期间绝不能改变消息视口：浏览器会把 scrollTop 夹到新的
  // 底部并发出 scroll 事件，既丢跟随又会把阅读位置顶上去。统一走 composerLayout
  // 的视口冻结版本，见该文件头部对失效链路的说明。
  const resizeComposer = (ta: HTMLTextAreaElement | null, maxHeight?: number) =>
    resizeComposerTextarea(ta, scrollRef.current, maxHeight);
  const collapseComposer = (ta: HTMLTextAreaElement | null) =>
    collapseComposerTextarea(ta, scrollRef.current);
  const attachTimeline = useCallback((node: HTMLDivElement | null) => {
    scrollRef.current = node;
    timelineFollow.attach(node);
  }, [timelineFollow]);
  useEffect(() => () => timelineFollow.dispose(), [timelineFollow]);
  const textareaRef = useRef<HTMLTextAreaElement>(null);
  const inputHistoryRef = useRef(new InputHistory());
  const historyProject = activeSession?.id === sessionId
    ? activeSession.project_hash || effectiveWorkingDir || '' : effectiveWorkingDir || '';
  const historyContext = inputHistoryKey(historyProject, sessionId);
  const pendingHistoryCaretRef = useRef<{ context: string; value: string; start: number; end: number } | null>(null);
  useLayoutEffect(() => {
    inputHistoryRef.current.switchContext(historyContext);
    pendingHistoryCaretRef.current = null;
    return () => { pendingHistoryCaretRef.current = null; };
  }, [historyContext]);
  useLayoutEffect(() => {
    const pending = pendingHistoryCaretRef.current;
    pendingHistoryCaretRef.current = null;
    const ta = textareaRef.current;
    if (!pending || !ta || pending.context !== historyContext || pending.value !== input) return;
    ta.setSelectionRange(pending.start, pending.end);
    resizeComposer(ta);
  }, [input, historyContext]);

  // 首次挂载时如果恢复了草稿，自适应调整 textarea 高度
  useEffect(() => {
    const ta = textareaRef.current;
    if (ta && input) resizeComposer(ta);
  }, []);

  // 实时持久化当前活动会话的输入框草稿（文字与图片附件），确保刷新或重启页面后不丢失
  useEffect(() => {
    if (activeIdRef.current === sessionId) {
      saveComposerDraft(sessionId, {
        text: input,
        references: hashReferences,
        images: pendingImageData(pendingAttach),
      }, composerDraftScope);
    }
  }, [input, pendingAttach, sessionId, hashReferences]);
  const slashRef = useRef<HTMLDivElement>(null);
  const atRef = useRef<HTMLDivElement>(null);
  // 当前 Chat 正在显示的会话 id。用于区分「外部切换会话(需重置+加载历史)」
  // 与「本次新建会话首条消息完成后自己拿到的 id(不应重置)」。
  const activeIdRef = useRef<string | null>(null);

  let activeTurnHasWaitingInteractiveTool = false;
  if (busy && !isCompacting) {
    for (let i = messages.length - 1; i >= 0; i--) {
      const m = messages[i]!;
      if (m.role === 'user') break;
      if (m.role !== 'assistant') continue;
      for (const p of m.parts) {
        if (p.kind !== 'tool' || !('tool' in p) || !p.tool) continue;
        const status = p.tool.status;
        const name = (p.tool.name || '').toLowerCase();
        if (
          status === 'waiting_approval' ||
          (status === 'pending' &&
            (name === 'request_user_input' || name === 'ask_user_question'))
        ) {
          activeTurnHasWaitingInteractiveTool = true;
          break;
        }
      }
      if (activeTurnHasWaitingInteractiveTool) break;
    }
  }
  const isWaitingInteractive =
    busy &&
    !isCompacting &&
    Boolean(userInputReq || hasPendingPermission || activeTurnHasWaitingInteractiveTool);

  useEffect(() => {
    const prevSid = prevSessionIdForPauseRef.current;
    prevSessionIdForPauseRef.current = sessionId;
    const key = pauseStorageKey(sessionId);
    if (prevSid == null && sessionId && busy) {
      const draftPause = turnPauseBySessionRef.current.get('__new__');
      if (draftPause && !turnPauseBySessionRef.current.has(key)) {
        turnPauseBySessionRef.current.set(key, draftPause);
      }
      turnPauseBySessionRef.current.delete('__new__');
    }
    if (!busy) {
      turnPauseBySessionRef.current.delete(key);
      setTurnTimerPause((prev) =>
        prev.pausedSinceMs === null && prev.accumulatedPausedMs === 0
          ? prev
          : emptyTurnTimerPause(),
      );
      return;
    }
    const prev = turnPauseBySessionRef.current.get(key) ?? emptyTurnTimerPause();
    const next = syncTurnTimerPause(prev, isWaitingInteractive, serverNowMs());
    if (next !== prev) {
      turnPauseBySessionRef.current.set(key, next);
    }
    setTurnTimerPause((cur) =>
      cur.pausedSinceMs === next.pausedSinceMs &&
      cur.accumulatedPausedMs === next.accumulatedPausedMs
        ? cur
        : next,
    );
  }, [sessionId, busy, isWaitingInteractive]);
  /** First sync is the initial attach; later syncs are reconnects that may have missed events. */
  const globalSyncCountRef = useRef(0);
  // Distinguish async work from A -> B -> A session switches. Comparing only
  // the session id would let the first A's late active-check/cancel result
  // mutate the replacement A view.
  const sessionGenerationRef = useRef(0);
  const renderedSessionIdRef = useRef(sessionId);
  if (renderedSessionIdRef.current !== sessionId) {
    // Advance during render, before a passive effect can abort the old reader.
    // An accepted first-turn `done` pre-binds activeIdRef to its new id, so that
    // normal null -> canonical-id prop update does not invalidate its own tail.
    if (activeIdRef.current !== sessionId) sessionGenerationRef.current += 1;
    renderedSessionIdRef.current = sessionId;
  }
  // 已为哪个 sessionId 触发过历史加载（或它是本 Chat 自建的会话）。用于避免
  // project_hash 迟到（刷新后由 App 异步回填）导致的重复加载 / 覆盖当前对话。
  const loadedForRef = useRef<string | null>(null);
  const historyOffsetRef = useRef(0);
  const historyTotalRef = useRef(0);
  const [hasOlder, setHasOlder] = useState(false);
  const [loadingOlder, setLoadingOlder] = useState(false);
  const historyOffsetBySessionRef = useRef<Map<string, number>>(new Map());
  const historyTotalBySessionRef = useRef<Map<string, number>>(new Map());
  const hasOlderBySessionRef = useRef<Map<string, boolean>>(new Map());
  const [turnOutline, setTurnOutline] = useState<SessionTurnOutline[]>([]);
  const turnOutlineRef = useRef(turnOutline);
  turnOutlineRef.current = turnOutline;
  const turnOutlineBySessionRef = useRef<Map<string, SessionTurnOutline[]>>(new Map());
  /** Stable turn-nav id pending a scroll-jump after older history loads. */
  const pendingJumpIdRef = useRef<string | null>(null);
  // While another client (OpenAI API) owns `/chat/active`:
  // 1) `GET /chat/watch` reattaches to the live event bus (real-time progress)
  // 2) light history poll as a fallback for events missed before join
  const detachedPollTimerRef = useRef<number | null>(null);
  const detachedWatchAbortRef = useRef<AbortController | null>(null);
  const sessionWatchersRef = useRef<Map<string, AbortController>>(new Map());
  // 终端收尾/停止屏障：记录刚刚收尾结束或手动停止的会话与其保护截止时间戳。
  // 设立 2.5 秒的屏障，防止刚结算/被 stop 的后端任务在短暂退出期内重放旧 user/残余事件给新的 idle watch，
  // 导致会话状态被错误“弹回”忙碌(busy)状态。
  const terminalSettleGuardUntilRef = useRef<Map<string, number>>(new Map());
  function markSessionTerminalSettled(sid: string) {
    if (!sid) return;
    terminalSettleGuardUntilRef.current.set(sid, Date.now() + 2500);
  }
  function markSessionManuallyStopped(sid: string) {
    if (!sid) return;
    recordUserManualStop(sid);
    markSessionTerminalSettled(sid);
  }
  function isSessionTerminalSettled(sid: string): boolean {
    if (!sid) return false;
    const until = terminalSettleGuardUntilRef.current.get(sid);
    if (!until) return false;
    if (Date.now() > until) {
      terminalSettleGuardUntilRef.current.delete(sid);
      return false;
    }
    return true;
  }
  function isSessionInManualStopGuard(sid: string): boolean {
    return isSessionTerminalSettled(sid);
  }
  function clearManualStopGuard(sid: string) {
    if (sid) terminalSettleGuardUntilRef.current.delete(sid);
  }
  /**
   * 「立即发送」停掉的旧回合，其 `stopped` 终态可能晚于新一轮的首帧到达。
   * 它属于被换掉的那一轮，绝不能收尾当前连接 / 把 busy 清回发送箭头（否则 agent
   * 明明在跑，按钮却是可发送状态）。帧本身也不能作废这个标记（见 handleEvent）。
   */
  function isStaleProgrammaticStop(frame: SSEEvent, sid: string): boolean {
    return isStaleProgrammaticStopFrame(
      programmaticStopMarkRef.current,
      frame,
      sid,
      Date.now(),
    );
  }
  function stopDetachedHistoryPoll(targetSid?: string) {
    if (detachedPollTimerRef.current != null) {
      window.clearInterval(detachedPollTimerRef.current);
      detachedPollTimerRef.current = null;
    }
    if (targetSid) {
      sessionWatchersRef.current.get(targetSid)?.abort();
      sessionWatchersRef.current.delete(targetSid);
      localActiveStreamsBySessionRef.current.delete(targetSid);
    } else {
      for (const ctrl of sessionWatchersRef.current.values()) {
        ctrl.abort();
      }
      sessionWatchersRef.current.clear();
      if (detachedWatchAbortRef.current) {
        detachedWatchAbortRef.current.abort();
        detachedWatchAbortRef.current = null;
      }
    }
    // 一并清待机 watch：升级时它的 abort 已交给 detachedWatchAbortRef（上方
    // 已 abort），纯空闲态时仅存在于 idleWatchAbortRef，这里兜底。
    stopIdleWatch();
  }
  function stopBackgroundFinishWatch() {
    if (backgroundFinishTimerRef.current != null) {
      window.clearInterval(backgroundFinishTimerRef.current);
      backgroundFinishTimerRef.current = null;
    }
  }
  /** Sessions left mid-turn. Their SSE was aborted, so `done` never arrives
   *  here — poll `/chat/active` and, once the daemon drops them, swap the
   *  partial cache for the persisted transcript and stop the sidebar spinner. */
  function ensureBackgroundFinishWatch() {
    if (backgroundFinishTimerRef.current != null) return;
    const tick = async () => {
      if (typeof document !== 'undefined' && document.hidden) return;
      const away = new Set<string>();
      for (const id of backgroundRunningSessionsRef.current) away.add(id);
      for (const id of localTurnSessionsRef.current) away.add(id);
      const viewed = activeIdRef.current;
      if (viewed) away.delete(viewed);
      if (away.size === 0) {
        stopBackgroundFinishWatch();
        return;
      }
      let active: string[] = [];
      try {
        active = await getActiveChatSessions();
      } catch {
        return;
      }
      for (const id of away) {
        if (active.includes(id)) continue;
        if (activeIdRef.current === id) continue;
        backgroundRunningSessionsRef.current.delete(id);
        localTurnSessionsRef.current.delete(id);
        onTurnRunningChange?.(id, false);
        const hash = projectHashBySessionRef.current.get(id) || viewedProjectHashRef.current || activeSession?.project_hash;
        if (!hash) continue;
        try {
          const session = await pullSession({ projectHash: hash, sessionId: id, mode: 'snapshot', limit: HISTORY_PAGE });
          if (activeIdRef.current === id) continue;
          if (!session || !Array.isArray(session.messages)) continue;
          const loaded = sessionMessagesToDisplay(session.messages, session.offset ?? 0, session.pinned_user_index);
          const cached = messageCacheRef.current.get(id);
          // 纯净真相源：后台会话跑完后若内存已有完整状态，保持内存真相源，绝不用截断切片覆盖已展开的历史
          if (!cached || cached.length === 0) {
            messageCacheRef.current.set(id, loaded);
          }
          const surface = hydrateSession(
            loaded,
            // undefined = 服务端明确回答“本回合没有计划”，不能当成“未知”去回退本地遗留文档。
            Array.isArray(session.todos) ? session.todos : [],
            activeTodosBySessionRef.current.get(id),
          );
          writeLiveTodo(id, reduceLiveTodo(null, { type: 'hydrate', items: surface.todos ?? [] }));
          seedAppliedTodoIds(id, surface.appliedTodoIds);
        } catch {
          /* return path refetches disk */
        }
      }
    };
    void tick();
    backgroundFinishTimerRef.current = window.setInterval(() => {
      void tick();
    }, 8000);
  }
  function ensureAssistantBubbleForWatch(targetId?: string, targetSid?: string) {
    if (targetSid && activeIdRef.current !== targetSid) return;
    setMessages({ type: 'assistant_placeholder', messageId: targetId });
  }
  /** 这条 watch 对应的页偏移。正在看的会话用实时偏移，后台会话用切走时记下的偏移。 */
  function watchReplayOffset(sessionId: string): number {
    if (activeIdRef.current === sessionId) return historyOffsetRef.current;
    return historyOffsetBySessionRef.current.get(sessionId) ?? 0;
  }
  /** 判断回放帧是否已经在当前页上：前台看画布，后台看该会话缓存。 */
  function watchReplayCanvas(sessionId: string): Message[] {
    if (activeIdRef.current === sessionId) return messagesRef.current;
    return messageCacheRef.current.get(sessionId) ?? [];
  }
  /**
   * 「新一轮已投递但还没吐任何帧」的窗口：此时到达的终态是**上一回合的缓存终态**
   * （`/chat/watch` 对判定空闲的会话会补发 `session_terminal`）。它绝不能当作
   * 本轮终态去清 busy / 收尾连接，否则按钮会变回发送箭头而 agent 仍在跑。
   */
  const turnArmedAtRef = useRef<Map<string, number>>(new Map());
  const turnFrameSeenRef = useRef<Set<string>>(new Set());
  /** 「立即发送」从停止旧回合到新回合投递落定期间的交接窗口，防止旧回合滞后空闲广播误杀新回合。 */
  const sendNowHandoverBySessionRef = useRef<Map<string, number>>(new Map());
  const sendNowEpochBySessionRef = useRef<Map<string, number>>(new Map());
  /** 交接/未见首帧窗口期间曾暂缓过一次权威 idle 结论：窗口退出后必须做一次尾随复核。 */
  const suppressedIdleBySessionRef = useRef<Set<string>>(new Set());
  const handoverIdleVerifyTimersRef = useRef<Map<string, number>>(new Map());
  function clearTrailingHandoverIdleVerify(sid?: string | null) {
    if (!sid) {
      for (const timer of handoverIdleVerifyTimersRef.current.values()) {
        window.clearTimeout(timer);
      }
      handoverIdleVerifyTimersRef.current.clear();
      return;
    }
    const existing = handoverIdleVerifyTimersRef.current.get(sid);
    if (existing != null) {
      window.clearTimeout(existing);
      handoverIdleVerifyTimersRef.current.delete(sid);
    }
  }
  function scheduleTrailingHandoverIdleVerify(sid: string | null | undefined, delayMs = 300) {
    if (!sid) return;
    clearTrailingHandoverIdleVerify(sid);
    const verifyGen = sessionGenerationRef.current;
    const timer = window.setTimeout(() => {
      handoverIdleVerifyTimersRef.current.delete(sid);
      const now = Date.now();
      const handoverUntil = sendNowHandoverBySessionRef.current.get(sid);
      if (handoverUntil != null && now <= handoverUntil) {
        // stopRunningTurn -> deliver 仍在进行中：继续等待交接完成。
        scheduleTrailingHandoverIdleVerify(sid, 250);
        return;
      }
      sendNowHandoverBySessionRef.current.delete(sid);
      const hasInFlightPost =
        activeIdRef.current === sid &&
        (abortRef.current !== null || activeStreamRequestIdRef.current !== null);
      if (hasInFlightPost) {
        scheduleTrailingHandoverIdleVerify(sid, 250);
        return;
      }
      // POST /chat 在返回 202 前已完成 active_chats.admit：此刻若服务端仍报 running:false，
      // 证明新回合要么未投递（如 409 重试耗尽）、要么已在吐首帧前异常退出，必须解除武装并结算空闲。
      const finishIfTrulyIdle = (running: boolean, turnId?: string | null) => {
        if (running) {
          suppressedIdleBySessionRef.current.delete(sid);
          if (activeIdRef.current === sid && sessionGenerationRef.current === verifyGen) {
            applyServerRuntime(sid, { running: true, turn_id: turnId });
          }
          return;
        }
        const refreshedHandover = sendNowHandoverBySessionRef.current.get(sid);
        if (refreshedHandover != null && Date.now() <= refreshedHandover) return;
        if (
          activeIdRef.current === sid &&
          (abortRef.current !== null || activeStreamRequestIdRef.current !== null)
        ) {
          return;
        }
        suppressedIdleBySessionRef.current.delete(sid);
        disarmTurn(sid);
        if (programmaticStopMarkRef.current?.sessionId === sid) {
          programmaticStopMarkRef.current = null;
          persistProgrammaticStopMark(null);
        }
        if (activeIdRef.current === sid) {
          if (sessionGenerationRef.current !== verifyGen) return;
          applyServerRuntime(sid, { running: false }, { ensureIdleWatch: true });
        } else {
          settleBackgroundSessionFromAuthority(sid);
        }
      };
      void getChatRuntime(sid)
        .then((runtime) => finishIfTrulyIdle(serverRuntimeRunning(runtime), runtime?.turn_id))
        .catch(() => {
          void getActiveChatSessions()
            .then((actives) => finishIfTrulyIdle(actives.includes(sid)))
            .catch(() => {});
        });
    }, delayMs);
    handoverIdleVerifyTimersRef.current.set(sid, timer);
  }
  function beginSendNowHandover(sid: string | null | undefined, ttlMs = 15_000): number {
    const epoch = bumpSessionSendNowEpoch(sendNowEpochBySessionRef.current, sid);
    if (sid) sendNowHandoverBySessionRef.current.set(sid, Date.now() + ttlMs);
    return epoch;
  }
  function isSendNowEpochAlive(sid: string | null | undefined, epoch: number): boolean {
    return isCurrentSessionSendNowEpoch(sendNowEpochBySessionRef.current, sid, epoch);
  }
  function endSendNowHandover(sid: string | null | undefined) {
    if (sid) sendNowHandoverBySessionRef.current.delete(sid);
  }
  const confirmIdleEpochBySessionRef = useRef<Map<string, number>>(new Map());
  const stopRestoringQueueRef = useRef(false);
  function bumpConfirmIdleEpoch(sid: string | null | undefined): number {
    if (!sid) return 0;
    const next = (confirmIdleEpochBySessionRef.current.get(sid) ?? 0) + 1;
    confirmIdleEpochBySessionRef.current.set(sid, next);
    return next;
  }
  function currentConfirmIdleEpoch(sid: string | null | undefined): number {
    return sid ? confirmIdleEpochBySessionRef.current.get(sid) ?? 0 : 0;
  }
  function armTurn(sid: string | null | undefined) {
    if (!sid) return;
    turnArmedAtRef.current.set(sid, Date.now());
    turnFrameSeenRef.current.delete(sid);
  }
  function disarmTurn(sid: string | null | undefined) {
    if (!sid) return;
    turnArmedAtRef.current.delete(sid);
    turnFrameSeenRef.current.delete(sid);
  }
  function markTurnFrameSeen(sid: string) {
    if (turnArmedAtRef.current.has(sid)) {
      turnFrameSeenRef.current.add(sid);
      suppressedIdleBySessionRef.current.delete(sid);
      clearTrailingHandoverIdleVerify(sid);
    }
  }
  function isTerminalForArmedTurnWithoutFrames(sid: string): boolean {
    return isStaleTerminalForArmedTurn({
      armedAt: turnArmedAtRef.current.get(sid),
      frameSeen: turnFrameSeenRef.current.has(sid),
      now: Date.now(),
    });
  }
  function isSessionTurnHandoverProtected(sid: string | null | undefined): boolean {
    if (!sid) return false;
    const now = Date.now();
    const handoverUntil = sendNowHandoverBySessionRef.current.get(sid);
    if (handoverUntil != null && now > handoverUntil) {
      sendNowHandoverBySessionRef.current.delete(sid);
    }
    return isTurnHandoverProtected({
      sessionId: sid,
      now,
      sendNowUntil: sendNowHandoverBySessionRef.current.get(sid),
      armedAt: turnArmedAtRef.current.get(sid),
      frameSeen: turnFrameSeenRef.current.has(sid),
      mark: programmaticStopMarkRef.current,
    });
  }
  /** 该会话是否有一条**新的本地回合**正在投递/运行（旧终态与磁盘对账不得收尾它）。 */
  function isLocalTurnInFlight(sid: string | null | undefined): boolean {
    if (!sid) return false;
    return (
      localTurnSessionsRef.current.has(sid) ||
      backgroundRunningSessionsRef.current.has(sid) ||
      localActiveStreamsBySessionRef.current.has(sid)
    );
  }
  /**
   * 本端是否仍持有一条真正在收发的**发送**流。
   *
   * 权威磁盘对账只能被「本端确实还在发」否决；`/chat/watch` 观察流条目与后台观测
   * 集合断网后永远收不到终态，拿它们当依据会让收尾永久无法发生（停止按钮常亮）。
   */
  function hasRunningLocalSend(sid: string | null | undefined): boolean {
    if (!sid) return false;
    return ownsRunningLocalSend(localActiveStreamsBySessionRef.current.get(sid));
  }
  /** Identity first: a persisted outline id matches exactly. Text is only the
   * legacy fallback for rows written before ids. */
  function outlineMatchesPrompt(
    turn: SessionTurnOutline,
    content: string,
    messageId?: string,
  ): boolean {
    if (messageId && turn.id) return turn.id === messageId;
    const raw = turn.label ?? (turn as { text?: string }).text ?? '';
    return userTextsMatch(raw, content);
  }

  /**
   * 只有服务端确认过的大纲下标才能当作转录坐标使用。
   * 本地 provisional 条目只是右栏的临时位置；把它写进消息的 `sourceIndex`
   * 会在运行中对账时把转向行插到已经在它前面的工具轮之前。
   */
  function authoritativeOutlineIndex(
    outline: SessionTurnOutline[],
    content: string,
    messageId?: string,
  ): number | undefined {
    return [...outline]
      .reverse()
      .find((turn) => turn.provisional !== true && outlineMatchesPrompt(turn, content, messageId))
      ?.index;
  }

  /** 回放帧的提问是否落在折叠线以上（右栏大纲里它的绝对下标早于当前窗口起点）。 */
  function replayQueryAboveFold(sessionId: string, event: SSEEvent): boolean {
    if (event.type !== 'user' || typeof event.content !== 'string') return false;
    const storedOutline = turnOutlineBySessionRef.current.get(sessionId);
    const outline =
      storedOutline && storedOutline.length > 0
        ? storedOutline
        : sessionId === activeIdRef.current
          ? turnOutlineRef.current
          : [];
    if (outline.length === 0) return false;
    const hit = [...outline].reverse().find((turn) =>
      outlineMatchesPrompt(turn, event.content!, event.message_id ?? event.client_input_id),
    );
    return !!hit && hit.index < watchReplayOffset(sessionId);
  }

  /** 回放里被页切掉的提问插回这一轮前面，再画后面的帧。 */
  function placeReplayUsers(
    sessionId: string,
    accepted: { placeUsers: Array<{ type: string; content?: string; created_at?: number; message_id?: string; client_input_id?: string }>; before?: { messageId?: string; toolId?: string } },
  ) {
    if (accepted.placeUsers.length === 0) return;
    const base = watchReplayCanvas(sessionId);
    const offset = watchReplayOffset(sessionId);
    // 回放帧只带内容、不带绝对下标：用右栏大纲把它补上。被折叠线切掉的开场提问
    // 只有靠这个下标才能回到真实顺序位置，否则会落在折叠线（~48 行）附近，随后又
    // 被 mergeOlderMessages 当成“无下标在途消息”排到末尾。
    const storedOutline = turnOutlineBySessionRef.current.get(sessionId);
    const outline =
      storedOutline && storedOutline.length > 0
        ? storedOutline
        : sessionId === activeIdRef.current
          ? turnOutlineRef.current
          : [];
    const withIndex = accepted.placeUsers
      .map((event) => {
        if (event.type !== 'user' || typeof event.content !== 'string') return event;
        const hit = [...outline]
          .reverse()
          .find((turn) => turn.provisional !== true && outlineMatchesPrompt(turn, event.content!, event.message_id ?? event.client_input_id));
        return hit ? { ...event, source_index: hit.index } : event;
      })
      .filter((event) => {
        if (event.type !== 'user') return true;
        const srcIdx = (event as { source_index?: number }).source_index;
        // 窗口连续性契约：当 `srcIdx < offset`（开场提问落在折叠线之上）且当前窗口 `[offset..]`
        // 内已经存在排在它之后的其它用户提问（`m.sourceIndex > srcIdx`，如中途转向或后续轮次）时，
        // `srcIdx` 及其回答段属于尚未加载的更早分页，不能跨过中间未加载段塞进当前窗口。
        if (
          typeof srcIdx === 'number' &&
          srcIdx < offset &&
          base.some(
            (m) => m.role === 'user' && (m.sourceIndex == null || m.sourceIndex > srcIdx),
          )
        ) {
          return false;
        }
        return true;
      });
    if (withIndex.length === 0) return;
    const placed = placeRecoveredTurnUsers(base, withIndex, accepted.before);
    if (placed === base) return;
    messageCacheRef.current.set(sessionId, unionOlderHistory(placed, messageCacheRef.current.get(sessionId)));
    if (activeIdRef.current === sessionId) {
      messagesRef.current = placed;
      setMessages({ type: 'replace', rows: placed });
    }
  }
  /** Restore Build / AcceptEdits / Plan approval (and user-input) cards after
   *  refresh or session switch. Auto never parks; only non-Auto modes emit these. */
  function restorePendingInteractive(loadId: string, loadGeneration: number) {
    void getChatPending(loadId)
      .then((pending) => {
        if (
          activeIdRef.current !== loadId ||
          sessionGenerationRef.current !== loadGeneration
        ) {
          return;
        }
        if (pending.permission) {
          const auto =
            nativeModeRef.current === 'bypass' || modeState.confirmedMode === 'bypass';
          if (
            !auto
            && !transcriptToolCallIsResolved(messagesRef.current, pending.permission.call_id)
          ) {
            updateToolInLastAssistant(pending.permission.call_id, {
              status: 'waiting_approval',
            });
            onPermission(pending.permission as PermissionRequestEvent);
          }
        }
        if (pending.user_input && !transcriptLatestUserInputIsResolved(messagesRef.current)) {
          setUserInputReq(pending.user_input);
        }
      })
      .catch(() => {
        /* watch replay is the primary path; pending is a backup */
      });
  }

  /**
   * `/chat/watch` 的唯一帧处理管线（供活跃重连 `startDetachedHistoryPoll` 与
   * 空闲待机 `startIdleWatch` 共用）。
   *
   * 统一负责：
   * 1. `session_start` 能力协商与初始游标落盘；
   * 2. `not_active / watch_closed` 合成结束信号拦截；
   * 3. `acceptReplayFrame` 折叠线过滤与页外提问归位（`placeReplayUsers`）；
   * 4. 流空间游标推进、跨轮陈旧终态过滤、首屏未就绪帧缓冲（`preMountStreamBufferRef`）；
   * 5. 前台 `handleEvent` / `steerAnchor` 追踪，以及后台会话 `applyEventToSessionCache`。
   */
  function createWatchEventHandler(params: {
    loadId: string;
    attachNeedsDedup: boolean;
    loadGeneration?: number;
    onValidEvent?: () => void;
    onSyntheticDisconnect?: () => void;
    onBeforeForegroundFrame?: (frame: SSEEvent) => 'proceed' | 'skip' | 'handled';
    onForegroundTerminal: () => void;
    onBackgroundTerminal: () => void;
    /** Current running operation: above-fold frames are its own open turn. */
    allowAboveFoldPaint?: boolean;
  }): ((event: SSEEvent) => void) & { flushReplayTelemetry: () => void } {
    const fold = createReplayFold();
    let steerAnchor: TurnUserAnchor | undefined;
    const replayFrames: ReplayTelemetryFrame[] = [];
    const flushReplayTelemetry = () => {
      if (replayFrames.length === 0) return;
      const batch = replayFrames.splice(0, replayFrames.length);
      applyReplayTelemetry(params.loadId, batch, {
        fullReplay: params.attachNeedsDedup === true,
      });
    };

    const handler = (event: SSEEvent) => {
      params.onValidEvent?.();
      if (event.type === 'resync') return;
      // 握手帧带 cursor。回放帧的 seq 要等决定落笔后再推进：
      // 折叠线以上先按住的帧如果提前记账，断线重连会把还没画上的新回合跳过。
      if (event.type === 'session_start') {
        if (Array.isArray(event.caps)) {
          serverCapsRef.current = event.caps;
        }
        writeStreamCursor(params.loadId, event.cursor);
        return;
      }
      // 回放期间的遥测帧只收集、不逐帧落笔；整段回放结束（replay_last）或下一条直播帧到来时
      // 一次性归约成最终状态，避免刷新后上下文/TTFT/TPS 沿历史各轮持续跳动。
      const replayFrame = isReplayUserFrame(event as SSEEvent & { replay?: boolean; seq?: number });
      if (replayFrame) {
        replayFrames.push(event as ReplayTelemetryFrame);
        if ((event as ReplayTelemetryFrame).replay_last === true) {
          flushReplayTelemetry();
        }
      } else if (replayFrames.length > 0) {
        flushReplayTelemetry();
      }
      // Ignore synthetic done events from clean idle/watch disconnects.
      if (
        event.type === 'done' &&
        ((event as { stop_reason?: string }).stop_reason === 'not_active' ||
          (event as { stop_reason?: string }).stop_reason === 'watch_closed')
      ) {
        params.onSyntheticDisconnect?.();
        return;
      }

      // 折叠线以上的工具/正文先按住。被页切掉的提问插回这一轮前面，不能丢掉，也不能补到回答下面。
      const accepted = acceptReplayFrame(
        fold,
        event,
        watchReplayOffset(params.loadId),
        (candidate) => replayFrameOnCanvas(watchReplayCanvas(params.loadId), candidate),
        transcriptHasOpenUserTurn(watchReplayCanvas(params.loadId)),
        (candidate) => replayQueryAboveFold(params.loadId, candidate),
        params.allowAboveFoldPaint === true,
        serverCapsRef.current.includes('explicit_replay'),
      );
      placeReplayUsers(params.loadId, accepted);
      const insertBeforeMessageId = accepted.before?.messageId ?? accepted.before?.toolId;
      for (const frame of accepted.paint) {
        const anchoredFrame = insertBeforeMessageId
          && frame.type !== 'user'
          && frame.type !== 'user_identified'
          ? ({ ...frame, insert_before_message_id: insertBeforeMessageId } as unknown as SSEEvent)
          : frame;
        if (typeof frame.seq === 'number') {
          const prevSeq = readStreamCursor(params.loadId)?.seq ?? 0;
          if (frame.seq > prevSeq) writeStreamCursor(params.loadId, frame.seq);
        }
        const frameIsTerminal =
          frame.type === 'done' || frame.type === 'stopped' || frame.type === 'error';
        const frameOpId = (frame as { operation_id?: unknown }).operation_id;
        const currentOpId = currentOperationBySessionRef.current.get(params.loadId);
        const matchesCurrentOperation =
          typeof frameOpId === 'string' &&
          frameOpId.length > 0 &&
          Boolean(currentOpId) &&
          frameOpId === currentOpId;
        // 新一轮刚投递、这轮还没吐过任何帧：此时到达的终态属于上一回合；
        // 但若帧显式携带了本回合 operation_id，则属于当前回合自己的终态，绝不能误杀。
        if (
          frameIsTerminal &&
          ((!matchesCurrentOperation && isTerminalForArmedTurnWithoutFrames(params.loadId)) ||
            isTerminalFromOtherTurn(frame, params.loadId))
        ) {
          continue;
        }
        if (
          !frameIsTerminal &&
          frame.type !== 'state' &&
          frame.type !== 'session_status'
        ) {
          markTurnFrameSeen(params.loadId);
        }
        // 回放遥测已随批次归约（见 applyReplayTelemetry），这里不再逐帧 dispatch，
        // 否则会重复累加本地估算并驱动 TTFT/TPS/session_status 抖动。
        if (
          isReplayUserFrame(frame as SSEEvent & { replay?: boolean; seq?: number }) &&
          isReplayTelemetryFrame(frame.type)
        ) {
          continue;
        }
        const isCurrentView = activeIdRef.current === params.loadId;
        if (!isCurrentView) {
          // 后台会话切走期间同样保持 TTFT/TPS 状态机同步，切回时无需重新拉盘。
          forwardModelPerfEvent(params.loadId, anchoredFrame);
          // 会话在后台运行时，总线推流实时反哺进会话专属缓存 messageCacheRef。
          applyEventToSessionCache(params.loadId, anchoredFrame);
          if (frameIsTerminal) {
            if (isStaleProgrammaticStop(frame, params.loadId)) continue;
            disarmTurn(params.loadId);
            params.onBackgroundTerminal();
            sessionWatchersRef.current.delete(params.loadId);
            localActiveStreamsBySessionRef.current.delete(params.loadId);
            backgroundRunningSessionsRef.current.delete(params.loadId);
            localTurnSessionsRef.current.delete(params.loadId);
            onTurnRunningChange?.(params.loadId, false);
            archiveBackgroundTodos(params.loadId);
          }
          continue;
        }

        if (
          params.loadGeneration !== undefined &&
          sessionGenerationRef.current !== params.loadGeneration &&
          activeIdRef.current !== params.loadId
        ) {
          forwardModelPerfEvent(params.loadId, anchoredFrame);
          applyEventToSessionCache(params.loadId, anchoredFrame);
          continue;
        }
        if (canvasReadySessionIdRef.current !== params.loadId) {
          // 关键架构保证：内存尚未完全装载落定！推流事件进入预挂载缓冲队列，严格排队等候，绝不抢跑！
          let buf = preMountStreamBufferRef.current.get(params.loadId);
          if (!buf) {
            buf = [];
            preMountStreamBufferRef.current.set(params.loadId, buf);
          }
          buf.push({
            frame: anchoredFrame,
            opts: {
              requireReplayDedup: needsReplayDedup(frame, params.attachNeedsDedup),
              repeatUserAfterSettled: false,
              steerAnchor: frame.type === 'steered' ? steerAnchor : undefined,
              insertBeforeMessageId,
            },
          });
          steerAnchor = frame.type === 'steered' ? undefined : (anchorForSteer(frame) ?? steerAnchor);
          continue;
        }
        if (params.onBeforeForegroundFrame) {
          const gate = params.onBeforeForegroundFrame(frame);
          if (gate === 'skip') continue;
          if (gate === 'handled') {
            timelineFollow.changed();
            continue;
          }
        }
        if (activeIdRef.current !== params.loadId) {
          forwardModelPerfEvent(params.loadId, anchoredFrame);
          applyEventToSessionCache(params.loadId, anchoredFrame);
          // Background cache retry: the anchor assistant row may have just landed.
          retryDeferredSteers(params.loadId);
          continue;
        }
        if (frame.type === 'text' || frame.type === 'reasoning') {
          ensureAssistantBubbleForWatch(frame.message_id, params.loadId);
        }
        handleEvent(anchoredFrame, {
          requireReplayDedup: needsReplayDedup(frame, params.attachNeedsDedup),
          repeatUserAfterSettled: false,
          steerAnchor: frame.type === 'steered' ? steerAnchor : undefined,
          targetSid: params.loadId,
          insertBeforeMessageId,
        });
        // 记账：这一帧落到哪条助手行 —— 下一个 steered 要插在它后面。
        // 无身份帧（如 tokens / artifact_* / warning）必须沿用上一条有效锚点，绝不能清空。
        steerAnchor = frame.type === 'steered' ? undefined : (anchorForSteer(frame) ?? steerAnchor);
        timelineFollow.changed();
        if (frameIsTerminal) {
          if (isStaleProgrammaticStop(frame, params.loadId)) continue;
          disarmTurn(params.loadId);
          params.onForegroundTerminal();
        }
      }
    };
    (handler as ((event: SSEEvent) => void) & { flushReplayTelemetry?: () => void }).flushReplayTelemetry =
      flushReplayTelemetry;
    return handler as ((event: SSEEvent) => void) & { flushReplayTelemetry: () => void };
  }

  function startDetachedHistoryPoll(
    projectHash: string,
    loadId: string,
    loadGeneration: number,
    opts?: { localReattach?: boolean; background?: boolean },
  ) {
    // 同一会话只允许一条实时订阅。待机 watch（standby）在 daemon admit 时会被转成
    // live 订阅；若这里不复位它，重连后会与它并行收到同一批实时帧。实时帧不带 seq，
    // 画布按直播增量无条件追加 —— 直接表现为正文重复。
    // 只在「这条 watch 属于当前视图」时复位：待机 watch 永远跟随当前视图，后台会话的
    // detached watch 不能误杀它，否则当前视图会失去推送唤醒。
    if (activeIdRef.current === loadId) stopIdleWatch();
    // 针对指定会话先停止其既有 watcher，但绝不误杀其他正在后台运行的会话流！
    sessionWatchersRef.current.get(loadId)?.abort();
    sessionWatchersRef.current.delete(loadId);

    // Show running UI; send stays locked via recovery / requestId for foreign turns.
    // 后台会话（用户已切走，只订阅推流写缓存）绝不污染当前视图的 busy / 时钟状态。
    if (!opts?.background) {
      setBusyAndClock(true);
      busyRef.current = true;
    }
    // Disk (or the in-memory cache) stays on screen. Watch replay is a delta:
    // events already painted are skipped, and only the unpainted suffix is
    // appended. Deleting the trailing assistant here is what made a refresh
    // drop the in-flight turn and leave only the steer card.
    // 后台会话没有前台画布，幂等键必须从该会话自己的缓存取，不能读当前视图的 messagesRef。
    const todoSeedCanvas =
      activeIdRef.current === loadId ? messagesRef.current : (messageCacheRef.current.get(loadId) ?? []);
    seedAppliedTodoIds(loadId, todoCallIdsFromMessages(todoSeedCanvas));
    // Backup path: explicit pending query restores approval cards even if the
    // watch stream drops the edge event (or a mid-turn race loses the snapshot).
    restorePendingInteractive(loadId, loadGeneration);

    // Live reattach via event bus fan-out.
    const watchAbort = new AbortController();
    if (!opts?.background && activeIdRef.current === loadId) {
      detachedWatchAbortRef.current = watchAbort;
    }
    sessionWatchersRef.current.set(loadId, watchAbort);
    localActiveStreamsBySessionRef.current.set(loadId, {
      abortController: watchAbort,
      requestId: loadId,
      // 观察流不是本端回合：它断网后永远不会更新，不能用来否决服务端的权威空闲结论。
      watchOnly: true,
    });

    const isForegroundPoll = activeIdRef.current === loadId;
    const effectiveProjectHash =
      projectHash ||
      projectHashBySessionRef.current.get(loadId) ||
      (activeSession?.id === loadId ? activeSession.project_hash : '') ||
      (isForegroundPoll ? (viewedProjectHashRef.current ?? '') : '') ||
      '';
    if (effectiveProjectHash) {
      projectHashBySessionRef.current.set(loadId, effectiveProjectHash);
    }

    // 活跃会话切回对账：画布仅在本地为空时用快照垫底（避免滞后磁盘尾部覆盖在途内容）；
    // todo 清单则一律以服务端 TodoBoard 为准整表覆盖 —— 它与画布不同，不是磁盘快照，
    // 而是工具每次执行同步提交的实时真值。
    if (effectiveProjectHash) {
      const todoEpochAtPull = todoLiveEpoch(loadId);
      pullSession({
        projectHash: effectiveProjectHash,
        sessionId: loadId,
        mode: 'snapshot',
        limit: HISTORY_PAGE,
        signal: watchAbort.signal,
      }).then((detail) => {
        if (
          activeIdRef.current === loadId &&
          sessionGenerationRef.current === loadGeneration &&
          (busyRef.current ||
            backgroundRunningSessionsRef.current.has(loadId) ||
            localTurnSessionsRef.current.has(loadId))
        ) {
          // 重连必须用服务端权威整表覆盖本地清单（含空表清空）。旧实现在“本地已有清单”时
          // 直接丢弃服务端结果，导致断网期间推进的 todo 永远追不回来。
          applyAuthoritativeTodos(
            loadId,
            detail?.todos,
            todoEpochAtPull,
            detail?.todos_revision,
            detail?.daemon_instance_id,
          );
          if (detail && Array.isArray(detail.messages) && detail.messages.length > 0 && messagesRef.current.length === 0) {
            const loaded = sessionMessagesToDisplay(detail.messages, detail.offset ?? 0, detail.pinned_user_index, { running: true });
            adoptAuthoritativeDiskTail(effectiveProjectHash, loadId, loaded, detail.offset ?? 0, detail, todoEpochAtPull);
          }
        }
      }).catch(() => {});
    }
    // 本端是否已收到终态；决定流正常关闭后要不要补一次磁盘对账。
    let terminalSeen = false;
    // 最后一帧（不含 15s 心跳）的时间。观察流在半开/待机状态下只有心跳，
    // 终态帧可能永远到不了（手机挂起、daemon 重启、回放缓冲已随回合清空）。
    let lastFrameAt = Date.now();
    let lastProbeAt = Date.now();

    // 带游标自愈推流循环 (Self-Healing Stream with Cursor)：
    // 彻底解决网络颠簸、TCP假死超时或长锁屏断网导致的“推流停止卡住”顽疾；
    // 只要未收到终态且服务端未明确返回空闲，就在 200ms..15s 退避下持续重连并在联网/亮屏瞬间零延迟唤醒。
    const waitForRetryOrWakeup = (delayMs: number, signal: AbortSignal) =>
      new Promise<void>((resolve) => {
        if (signal.aborted) {
          resolve();
          return;
        }
        let settled = false;
        const finish = () => {
          if (settled) return;
          settled = true;
          clearTimeout(timer);
          signal.removeEventListener('abort', finish);
          if (typeof window !== 'undefined') window.removeEventListener('online', onWake);
          if (typeof document !== 'undefined') document.removeEventListener('visibilitychange', onWake);
          resolve();
        };
        const onWake = () => {
          if (typeof document === 'undefined' || document.visibilityState !== 'hidden') {
            finish();
          }
        };
        const timer = setTimeout(finish, delayMs);
        signal.addEventListener('abort', finish, { once: true });
        if (typeof window !== 'undefined') window.addEventListener('online', onWake);
        if (typeof document !== 'undefined') document.addEventListener('visibilitychange', onWake);
      });

    const probeServerRuntime = () =>
      getChatRuntime(loadId)
        .catch(() =>
          getActiveChatSessions().then((actives) => ({
            running: Array.isArray(actives) && actives.includes(loadId),
          })),
        )
        .catch(() => null);

    const runStreamWithAutoRecovery = async () => {
      let retryCount = 0;

      while (!terminalSeen && !watchAbort.signal.aborted) {
        if (
          sessionGenerationRef.current !== loadGeneration &&
          !backgroundRunningSessionsRef.current.has(loadId)
        ) {
          break;
        }

        // 每次重连重新判断折叠线。游标已经越过页外前缀时，不会再把它们补进画布。
        // 注意：画布上的 Message.seq 是磁盘 DisplayRecord.seq，与 SSE ReplayLog 游标分属不同坐标系；
        // 新文档无流游标时必须走 undefined 全量幂等补发，绝不能传 -1 或拿画布 seq 充当 after_seq
        // （传 -1 会导致服务端抛弃正在运行回合的全部思考块与工具开始帧，引发异地/刷新时工具空参及思考丢失！）。
        const attachCursor = readStreamCursor(loadId);
        const attachAfterSeq = attachCursor ? attachCursor.seq : undefined;
        const attachNeedsDedup = attachAfterSeq === undefined;

        const watchEventHandler = createWatchEventHandler({
          loadId,
          attachNeedsDedup,
          // Active reconnect: the replay belongs to the current operation,
              // whose early frames may legitimately start above the tail window.
              allowAboveFoldPaint: true,
              onValidEvent: () => {
                retryCount = 0; // 成功收到有效事件立即重置重试计数器
                const nowMs = Date.now();
                lastFrameAt = nowMs;
                lastProbeAt = nowMs;
              },
              onSyntheticDisconnect: () => {
                // 若当前连接已被新回合的新 watcher 取代，或正处于「立即发送」交接/未吐帧保护期，
                // 绝不能清理继任者的 watcher 或熄灭 busy。
                if (
                  watchAbort.signal.aborted ||
                  sessionWatchersRef.current.get(loadId) !== watchAbort
                ) {
                  terminalSeen = true;
                  return;
                }
                if (isSessionTurnHandoverProtected(loadId)) {
                  return;
                }
                terminalSeen = true;
                watchAbort.abort();
                if (sessionWatchersRef.current.get(loadId) === watchAbort) {
                  sessionWatchersRef.current.delete(loadId);
                }
                if (localActiveStreamsBySessionRef.current.get(loadId)?.abortController === watchAbort) {
                  localActiveStreamsBySessionRef.current.delete(loadId);
                }
                settleSessionRunningState(loadId);
                archiveBackgroundTodos(loadId);
                if (activeIdRef.current === loadId) {
                  setBusyAndClock(false);
                  busyRef.current = false;
                  settleToIdleWatch(effectiveProjectHash, loadId, sessionGenerationRef.current);
                  void syncSessionCacheFromDisk(effectiveProjectHash, loadId);
                }
              },
              onForegroundTerminal: () => {
                terminalSeen = true;
                watchAbort.abort();
                if (sessionWatchersRef.current.get(loadId) === watchAbort) {
                  sessionWatchersRef.current.delete(loadId);
                }
                if (localActiveStreamsBySessionRef.current.get(loadId)?.abortController === watchAbort) {
                  localActiveStreamsBySessionRef.current.delete(loadId);
                }
                settleToIdleWatch(effectiveProjectHash, loadId, sessionGenerationRef.current);
              },
          onBackgroundTerminal: () => {
            terminalSeen = true;
          },
        });
        try {
          await watchChatSession(
            loadId,
            watchEventHandler,
            watchAbort.signal,
            { afterSeq: attachAfterSeq },
          );
        } catch (err: any) {
          if (err?.name === 'AbortError' || watchAbort.signal.aborted) break;
        } finally {
          // 流半途关闭时同样落定已收集的回放遥测，保证游标与已应用状态一致。
          watchEventHandler.flushReplayTelemetry();
        }

        // 终态达成或被主动终止：正常退出自愈循环
        if (terminalSeen || watchAbort.signal.aborted) break;

        // 走到这里说明推流意外中断（未收终态 EOF、假死超时被看门狗中断、滞后 resync 或网络抖动）。
        // 只有服务端明确确认空闲时才结束观察；离线探测失败绝对不能误判成空闲！
        const probed = await probeServerRuntime();
        if (watchAbort.signal.aborted) break;
        if (probed !== null && !serverRuntimeRunning(probed)) {
          break;
        }
        if (probed && serverRuntimeRunning(probed) && activeIdRef.current === loadId) {
          applyServerRuntime(loadId, probed);
        }

        retryCount += 1;
        // 指数退避封顶 15s，且在亮屏 / online 瞬间立即唤醒重连
        const delay = Math.min(200 * Math.pow(2, Math.min(retryCount - 1, 6)), 15_000);
        await waitForRetryOrWakeup(delay, watchAbort.signal);
      }

      // 无论何种非正常退出（后端收尾确认空闲），若尚未送达终态，仅当服务端明确返回空闲时收尾；
      // 若此时仍然处于断网状态（runtime === null），延迟重挂而不是假收尾成停止态！
      if (!terminalSeen && !watchAbort.signal.aborted) {
        const currentWatcher = sessionWatchersRef.current.get(loadId);
        if (currentWatcher && currentWatcher !== watchAbort) return;
        if (currentWatcher === watchAbort) {
          sessionWatchersRef.current.delete(loadId);
        }
        if (localActiveStreamsBySessionRef.current.get(loadId)?.abortController === watchAbort) {
          localActiveStreamsBySessionRef.current.delete(loadId);
        }
        if (isSessionTurnHandoverProtected(loadId)) return;
        const exitGen = sessionGenerationRef.current;
        void probeServerRuntime().then((runtime) => {
          if (sessionGenerationRef.current !== exitGen) return;
          if (sessionWatchersRef.current.get(loadId)) return;
          if (hasRunningLocalSend(loadId) || isSessionTurnHandoverProtected(loadId)) return;
          if (runtime === null || serverRuntimeRunning(runtime)) {
            if (runtime && activeIdRef.current === loadId) {
              applyServerRuntime(loadId, runtime);
            }
            if (!isSessionInManualStopGuard(loadId)) {
              startDetachedHistoryPoll(effectiveProjectHash, loadId, exitGen, {
                localReattach: true,
                background: activeIdRef.current !== loadId,
              });
            }
            return;
          }
          settleSessionRunningState(loadId);
          if (activeIdRef.current === loadId) {
            setBusyAndClock(false);
            busyRef.current = false;
            if (effectiveProjectHash) {
              settleToIdleWatch(effectiveProjectHash, loadId, exitGen);
              void syncSessionCacheFromDisk(effectiveProjectHash, loadId);
            }
          } else {
            // 后台会话收尾绝不能调用前台结算路径污染当前正在运行的前台会话 busy/idleWatch。
            settleBackgroundSessionFromAuthority(loadId);
          }
        });
      }
    };

    // 静默看门狗：既周期检查 30s 静默期，也即时捕获“复用 WebSocket 已掉线但 AbortController 未知”的孤儿流，
    // 发现通道死亡立即重构重连并拉齐服务端计时锚点；仅当服务端明确空闲时才收尾。
    const silenceProbe = window.setInterval(() => {
      if (terminalSeen || watchAbort.signal.aborted || !effectiveProjectHash) return;
      const nowMs = Date.now();
      const silenceMs = nowMs - lastFrameAt;
      const sinceProbeMs = nowMs - lastProbeAt;
      const muxOrphaned =
        canUseStreamMux() &&
        !isMuxFallbackActive() &&
        !isMuxChatWatcherSubscribed(loadId) &&
        silenceMs >= 8000;
      if (!muxOrphaned && (silenceMs < 30000 || sinceProbeMs < 30000)) return;
      // 只更新探测时间，不重置 lastFrameAt：这样后续若持续静默到 60s，才能真正触发重连。
      lastProbeAt = nowMs;
      probeMuxOnWakeup();
      getChatRuntime(loadId)
        .catch(() =>
          getActiveChatSessions().then((active) => ({
            running: Array.isArray(active) && active.includes(loadId),
          })),
        )
        .then((runtime) => {
          if (terminalSeen || watchAbort.signal.aborted) return;
          if (hasRunningLocalSend(loadId) || isSessionTurnHandoverProtected(loadId)) return;
          if (serverRuntimeRunning(runtime)) {
            if (activeIdRef.current === loadId) {
              applyServerRuntime(loadId, runtime);
            }
            if (muxOrphaned || silenceMs >= 60000) {
              watchAbort.abort();
              if (sessionWatchersRef.current.get(loadId) === watchAbort) {
                sessionWatchersRef.current.delete(loadId);
              }
              if (localActiveStreamsBySessionRef.current.get(loadId)?.abortController === watchAbort) {
                localActiveStreamsBySessionRef.current.delete(loadId);
              }
              if (!isSessionInManualStopGuard(loadId)) {
                startDetachedHistoryPoll(
                  effectiveProjectHash,
                  loadId,
                  activeIdRef.current === loadId ? sessionGenerationRef.current : loadGeneration,
                  {
                    localReattach: true,
                    background: activeIdRef.current !== loadId,
                  },
                );
              }
            }
            return;
          }
          terminalSeen = true;
          watchAbort.abort();
          if (sessionWatchersRef.current.get(loadId) === watchAbort) {
            sessionWatchersRef.current.delete(loadId);
          }
          if (localActiveStreamsBySessionRef.current.get(loadId)?.abortController === watchAbort) {
            localActiveStreamsBySessionRef.current.delete(loadId);
          }
          settleSessionRunningState(loadId);
          if (activeIdRef.current === loadId) {
            setBusyAndClock(false);
            busyRef.current = false;
            settleToIdleWatch(effectiveProjectHash, loadId, sessionGenerationRef.current);
            void syncSessionCacheFromDisk(effectiveProjectHash, loadId);
          } else {
            settleBackgroundSessionFromAuthority(loadId);
          }
        })
        .catch(() => {});
    }, 10000);

    void runStreamWithAutoRecovery().finally(() => {
      window.clearInterval(silenceProbe);
    });
  }
  // ── Detached tick ── 2s 兜底:watch 实时流连着时只 append-only 补帧 (不抹
  // 流式增量),watch 断开时整体替换;同时监测 stillActive 终结回合。供
  // startDetachedHistoryPoll (切入已活跃会话) 与 startIdleWatch (原地升级)
  // 共用。
  /**
   * 采用磁盘权威尾部：把结算后的磁盘切片安全拼进画布/缓存。
   *
   * 只替换「切片覆盖到的尾部」：早于切片起点的更早历史、以及尚未落盘的乐观提问 /
   * 新回合都原样保留（`spliceAuthoritativeDiskTail` + `mergeDiskWithUnpersistedTail`）。
   * 终态对账与断流兜底共用这一条路径，避免两边各修一半。
   */
  /**
   * 画布被权威尾部整段替换/裁剪后，分页游标必须跟着画布走。
   *
   * 游标（historyOffset）的语义是「连续加载到的头部」。它一旦比画布实际头部
   * 更靠前，右栏点更早的提问就会被判成“已加载”而不再拉取（死链），
   * “加载更早消息”按钮也会连带消失。这里以画布上最小的绝对下标重新对齐。
   */
  function resyncHistoryCursor(
    sid: string,
    messages: Message[],
    turns?: SessionTurnOutline[] | null,
  ) {
    const outline = turns && turns.length > 0
      ? turns
      : (turnOutlineBySessionRef.current.get(sid) ?? []);
    const cursor = historyCursorFor(messages, outline);
    if (!cursor) return;
    historyOffsetBySessionRef.current.set(sid, cursor.offset);
    hasOlderBySessionRef.current.set(sid, cursor.hasOlder);
    if (activeIdRef.current === sid) {
      historyOffsetRef.current = cursor.offset;
      setHasOlder(cursor.hasOlder);
    }
  }

  /**
   * 把全量画布折成默认尾窗（对齐后端 `tail=N` 的轮次边界规则）。
   *
   * 缓存（L1/L2）始终保留全量历史；切回会话时只把「最近一窗」送进渲染，
   * 窗口起点同步写回分页游标；向上展开时由 `loadOlderMessages` 直接从缓存切片补齐。
   */
  function foldCachedCanvasForRender(
    sid: string,
    full: Message[],
    outline?: SessionTurnOutline[] | null,
  ): { rows: Message[]; offset: number; hasOlder: boolean; folded: boolean } {
    const turns = outline && outline.length > 0
      ? outline
      : (turnOutlineBySessionRef.current.get(sid) ?? []);
    const folded = foldCanvasTailWindow(full, HISTORY_PAGE, { turns });
    const firstTurnIdx = turns[0]?.index ?? 0;
    const hasOlder = folded.folded || hasOlderVisibleMessages({
      offset: folded.offset,
      firstTurnIndex: firstTurnIdx,
      canvasHasFirstTurn: folded.rows.some(
        (m) => typeof m.sourceIndex === 'number' && m.sourceIndex <= firstTurnIdx,
      ),
      oldestSeq: folded.rows[0]?.seq,
    });
    return { rows: folded.rows, offset: folded.offset, hasOlder, folded: folded.folded };
  }

  /**
   * 活动画布（渲染窗口）→ L1 全量缓存：窗口内以渲染层为权威（含删除/回溯/改写），
   * 只从缓存补回严格早于窗口头部的历史。折叠渲染后 `messagesRef` 只剩尾窗，
   * 直接 `set(sid, messagesRef.current)` 会把缓存截断成窗口，统一走这里。
   */
  function cacheActiveCanvasPreservingOlder(sid: string): Message[] {
    const cached = messageCacheRef.current.get(sid);
    const next = unionOlderHistory(messagesRef.current, cached);
    if (next !== cached) messageCacheRef.current.set(sid, next);
    return next;
  }

  /**
   * 回溯/截断后的缓存合成：窗口内以截断后的窗口为准，缓存只保留严格早于截断点的历史。
   * 窗口被截空时（截在窗口头部提问上）用截断点绝对下标取缓存里的更早部分。
   */
  function unionAfterTruncate(
    sid: string,
    windowAfter: Message[],
    cutAbsIndex?: number,
  ): Message[] {
    if (windowAfter.length > 0) return unionOlderHistory(windowAfter, messageCacheRef.current.get(sid));
    const cached = messageCacheRef.current.get(sid);
    if (!Array.isArray(cached) || cached.length === 0) return windowAfter;
    if (typeof cutAbsIndex === 'number' && Number.isFinite(cutAbsIndex)) {
      return cached.filter(
        (m) => typeof m.sourceIndex === 'number' && Number.isFinite(m.sourceIndex) && m.sourceIndex < cutAbsIndex,
      );
    }
    return [];
  }

  /** 记录某会话已见过的最大 revision（只许前进）。 */
  function noteCacheRevision(sid: string | null | undefined, revision?: number | null) {
    if (!sid || typeof revision !== 'number' || !Number.isFinite(revision)) return;
    const current = cacheRevisionBySessionRef.current.get(sid) ?? 0;
    if (revision >= current) cacheRevisionBySessionRef.current.set(sid, revision);
  }

  function adoptAuthoritativeDiskTail(
    hash: string,
    sid: string,
    diskTail: Message[],
    diskOffset: number,
    meta: {
      todos?: Array<{ content: string; status: 'pending' | 'in_progress' | 'completed' }>;
      todos_revision?: number;
      daemon_instance_id?: string;
      turns?: SessionTurnOutline[];
      token_usage?: SessionTokenUsage | null;
      revision?: number;
      message_count?: number;
      preferred_model?: string | null;
      reasoning_effort?: string | null;
      thinking_budget?: number | null;
    },
    todoEpochAtPull?: number,
  ): { messages: Message[]; keptUnpersistedTail: boolean } {
    const cachedCanvas = messageCacheRef.current.get(sid);
    const activeWindow = activeIdRef.current === sid ? messagesRef.current : undefined;
    // 折叠渲染后 messagesRef 只剩渲染窗口：合并基准必须是「窗口 ∪ L1 全量缓存」，
    // 否则磁盘尾部对账会把整张全量缓存截断成窗口。
    const canvas = activeWindow
      ? unionOlderHistory(activeWindow, cachedCanvas)
      : (cachedCanvas ?? []);
    // 关键根因防线：若版本发生跃迁（离开期间在别处执行了编辑/删除/回溯/分支截断），
    // 或者当前画布与磁盘切片之间存在因果断层（例如画布停在开场白 a，而磁盘切片从 222 开始），
    // 本地旧历史必须作废，绝不能把已删除/已回溯的旧消息重新拼回！直接以磁盘权威切片为基准！
    const knownRevision =
      cacheRevisionBySessionRef.current.get(sid) ??
      (hash ? getMemorySession(hash, sid)?.revision : undefined);
    const revisionAdvanced =
      typeof meta.revision === 'number' &&
      typeof knownRevision === 'number' &&
      meta.revision !== knownRevision;
    const hasCausalGap = revisionAdvanced || (canvas.length > 0 && !cachedHeadIsContiguous(canvas, diskOffset));
    // 子代理进度是临时状态；即使 revision 跃迁需要丢弃旧正文，也要按稳定工具调用 ID
    // 保留仍有效的运行状态，避免权威切片把面板重置回等待态。
    const diskWithLiveToolState = mergeToolStateIntoDiskRows(diskTail, canvas);
    const merged = hasCausalGap
      ? diskWithLiveToolState
      : mergeAuthoritativeTail(diskWithLiveToolState, canvas, diskOffset);
    // 保全本地尚未在磁盘落盘的系统命令通知（如 /compact 本地回退或尚在当前窗口的实时通知）：
    // 按锚点归位，历史窗口外的旧通知绝不追加到对话结尾。
    const unpersistedLocalNotices = filterUnpersistedLocalNotices(canvas, diskTail);

    let clean = reconcileUnpersistedLocalTail(merged, canvas, diskTail, isLocalTurnInFlight(sid));
    clean = mergeUnpersistedLocalNotices(clean, unpersistedLocalNotices);
    messageCacheRef.current.set(sid, clean);
    noteCacheRevision(sid, meta.revision);
    // The disk/catch-up outline may predate the current turn's pending steer.
    // Compute the merged rail once and use the SAME result for cache + canvas;
    // writing raw `meta.turns` here made the title appear and then vanish on the
    // next refresh.
    const localTurnsBeforeCatchUp = turnOutlineBySessionRef.current.get(sid) ?? [];
    const mergedTurnsForCatchUp = mergeServerWithLocalOutline(
      meta.turns ?? [],
      localTurnsBeforeCatchUp,
    );
    // 权威反写缓存：必须带上历史偏移与总数，杜绝 IndexedDB 缓存保留旧的 0 偏移！
    commitCanvasCache(hash, sid, {
      messages: clean,
      todos: meta.todos,
      todoRevision: meta.todos_revision ?? 0,
      turns: mergedTurnsForCatchUp,
      tokenUsage: meta.token_usage,
      revision: meta.revision,
      historyOffset: hasCausalGap ? diskOffset : undefined,
      historyTotal: meta.message_count,
    });
    // 对账可能把画布裁回尾部窗口：游标必须随之归位，否则更早的提问会变成死链。
    resyncHistoryCursor(sid, clean, meta.turns);
    if (activeIdRef.current === sid) {
      // 对账后渲染层仍只拿默认折叠尾窗（对齐后端 tail=N）；全量留在 clean 与 L1/L2。
      const renderWindow = foldCachedCanvasForRender(sid, clean, mergedTurnsForCatchUp);
      messagesRef.current = renderWindow.rows;
      // 磁盘对账会整表替换画布：锚定阅读位置，避免终态时滚动条跳走。
      timelineFollowRef.current?.beginSwap();
      commitActiveTodosIntoLastAssistant();
      setMessages({ type: 'replace', rows: renderWindow.rows });
      timelineFollowRef.current?.endSwap();
      historyOffsetRef.current = renderWindow.offset;
      setHasOlder(renderWindow.hasOlder);
      historyOffsetBySessionRef.current.set(sid, renderWindow.offset);
      hasOlderBySessionRef.current.set(sid, renderWindow.hasOlder);
      if (meta.turns && meta.turns.length > 0) {
        // Even on a causal gap, the disk outline may be a tail window that
        // predates the current pending steer. Merge unconditionally: identity
        // rows from the server win, while provisional/newer local rows survive.
        turnOutlineBySessionRef.current.set(sid, mergedTurnsForCatchUp);
        setTurnOutline(mergedTurnsForCatchUp);
      }
      // revision 前进也可能只是取消回合正常落盘；不能据此删除取消前基线。
      // 真正的回溯/压缩由 mutation 重载路径显式失效化。
      if (meta.token_usage || revisionAdvanced) {
        applySessionTokens(sid, clean, meta.token_usage ?? null);
      }
      // 对账同步会话级模型与思考参数；绝不碰审批模式，以免全局 Auto 覆盖被单会话元数据覆盖。
      if (meta.preferred_model) {
        providerCacheRef.current.set(sid, meta.preferred_model);
        if (hash) updateSessionCacheMeta(hash, sid, { preferredModel: meta.preferred_model });
        setProvider(meta.preferred_model);
        providerPinnedRef.current = true;
      }
      if (meta.reasoning_effort !== undefined || meta.thinking_budget !== undefined) {
        rememberSessionEffort(sid, meta.reasoning_effort ?? null, meta.thinking_budget ?? null);
      }
      // 服务端 board 是清单唯一真值（工具每次执行同步提交），不是滞后的磁盘快照：
      // 运行中同样整表覆盖，空表 = 权威清空（全部完成已关闭 / 已回溯）。
      // 响应期间若有实时帧推进了清单，epoch 已变化，本次响应直接丢弃。
      applyAuthoritativeTodos(
        sid,
        meta.todos,
        todoEpochAtPull,
        meta.todos_revision,
        meta.daemon_instance_id,
      );
      pruneDeliveredQueuedCards(sid, clean);
    }
    return { messages: clean, keptUnpersistedTail: clean.length !== diskTail.length };
  }

  /**
   * 服务端已确认没有回合在跑：画布上仍挂着的 pending / waiting 工具行不会再有结果帧
   * （daemon 重启、回放缓冲已随回合清空、或结果帧丢在断网期）。标成 incomplete，
   * 绝不让它继续转圈；真正的结果出现在磁盘上时会被权威对账替换。
   */
  function finalizeOrphanPendingTools(sid: string) {
    const settle = (list: Message[]): Message[] => {
      let changed = false;
      const next = list.map((message) => {
        if (message.role !== 'assistant') return message;
        const parts = finalizeToolsAfterTurn(message.parts, { keepAwaitingBashDecision: false });
        if (parts === message.parts) return message;
        changed = true;
        return { ...message, parts };
      });
      return changed ? next : list;
    };
    const cached = messageCacheRef.current.get(sid);
    if (cached) messageCacheRef.current.set(sid, settle(cached));
    if (activeIdRef.current === sid) {
      const next = settle(messagesRef.current);
      if (next !== messagesRef.current) {
        messagesRef.current = next;
        setMessages({ type: 'replace', rows: next });
      }
    }
  }

  /**
   * 服务端已权威空闲：清掉本端所有“仍在运行”的残影。
   *
   * `backgroundRunningSessions` 与观察流条目只是“看见它跑过”的本地笔记：手机断网
   * 后它们永远收不到终态。留着就会让 `settleToIdleWatch` / `catchUpFromDisk` 一直
   * 早退，表现就是停止按钮与僵尸工具行永久保留，直到另一台设备发下一条消息把状态冲开。
   */
  function settleSessionRunningState(sid: string) {
    settleLostTurnTelemetry(sid);
    localTurnSessionsRef.current.delete(sid);
    backgroundRunningSessionsRef.current.delete(sid);
    const stream = localActiveStreamsBySessionRef.current.get(sid);
    if (!stream || stream.watchOnly) {
      localActiveStreamsBySessionRef.current.delete(sid);
    }
    const watcher = sessionWatchersRef.current.get(sid);
    if (watcher) {
      watcher.abort();
      sessionWatchersRef.current.delete(sid);
    }
    setSessionCompacting(sid, false);
    setSessionSleeping(sid, false);
    setBusyAndClock(false);
    busyRef.current = false;
    liveLifecycleRef.current = { running: false, terminalConsumed: true };
    onTurnRunningChange?.(sid, false);
    flushDeferredSteers(sid);
    // 没有回合在跑了：残留的 pending 工具行不会再有结果帧，收尾成 incomplete。
    finalizeOrphanPendingTools(sid);
  }

  /** Live tokens win. Disk is touched only after the stream goes quiet, and
   *  only the transcript body is read when the file size or mtime changed. */
  async function catchUpFromDisk(
    hash: string,
    id: string,
    opts?: { force?: boolean },
  ): Promise<boolean | null> {
    // force：回合收尾（终态到达 / 用户停止）时的一次性对账，必须跳过“流刚吐过内容”的
    // 静默守卫，否则最后一段正文永远补不回来（表现为通知已响、正文要刷新/失焦才出现）。
    const force = opts?.force === true;
    if (!force && Date.now() - lastLiveContentRef.current < 1500) return null;
    const fresh = await getSessionFreshness(hash, id);
    const sig = `${fresh.bytes}:${fresh.mtime_ms}`;
    // Right after Send, /chat/active and the file can still say "idle" for a
    // moment. Trusting that flips the button back to the send arrow while the
    // turn is already running.
    const sinceSend = turnStartedAtRef.current == null
      ? Number.POSITIVE_INFINITY
      : Date.now() - turnStartedAtRef.current;
    if (!force && !fresh.running && sinceSend < 2500) return true;
    if (sig === freshnessSigRef.current) {
      // 文件没变但会话已经停了：上次轮询还在跑，这次不能因为签名相同就留下计时器和画板。
      if (!fresh.running && activeIdRef.current === id && busyRef.current) {
        if (isSessionTurnHandoverProtected(id)) {
          return true;
        }
        // 新一轮已经在投递/运行（自动 drain 的 steer、立即发送的新回合）：
        // 这份“空闲”签名来自尚未登记新回合的磁盘，绝不能据此清掉 busy。
        if (hasRunningLocalSend(id)) return true;
        settleSessionRunningState(id);
        transitionChatRecovery({ type: 'authoritative_terminal' });
        commitActiveTodosIntoLastAssistant();
      }
      return fresh.running;
    }
    freshnessSigRef.current = sig;

    // ── 核心架构铁律：推流运行期间 (fresh.running)，后续内容完全由自然推流增量画到画布 ──
    // 严禁在此期间去读磁盘并调用任何模糊合并算法覆盖/重写画布，彻底杜绝历史被重复追加与撕裂！
    if (fresh.running) {
      return true;
    }

    const todoEpochAtPull = todoLiveEpoch(id);
    const detail = await pullSession({ projectHash: hash, sessionId: id, mode: 'snapshot', limit: HISTORY_PAGE });
    if (activeIdRef.current !== id || !detail || !Array.isArray(detail.messages)) {
      // 本次对账没落地（离线 / 切走了会话 / 解析失败）：绝不要留下签名，
      // 否则下一次会以为“文件没变”而永久跳过读盘，尾段再也补不回来。
      freshnessSigRef.current = '';
      return null;
    }
    const disk = sessionMessagesToDisplay(detail.messages, detail.offset ?? 0, detail.pinned_user_index);
    const canvas = messagesRef.current;
    const diskHasUser = diskHasCanvasUser(disk, canvas);
    const diskSettled = diskHasUser && !transcriptHasInFlightAssistant(disk) && !fresh.running;
    // 断线重连时画布永远非空：只要服务端已结算，就必须用磁盘权威尾部校正画布。
    // 否则断流期间丢掉的 tool_result / 末段正文会永久停在「运行中」（只能靠刷新或手动停止恢复）。
    if (shouldAdoptAuthoritativeTail({
      running: fresh.running,
      diskHasUser,
      diskSettled,
      canvasInFlight: transcriptHasInFlightAssistant(canvas),
      // 被收尾成 incomplete 的僵尸工具行也要允许磁盘权威结果把它整行换掉。
      canvasUnresolvedTools: tailAssistantHasUnresolvedTools(canvas),
      diskLastTextLen: lastAssistantTextLen(disk),
      canvasLastTextLen: lastAssistantTextLen(canvas),
    })) {
      adoptAuthoritativeDiskTail(hash, id, disk, detail.offset ?? 0, detail, todoEpochAtPull);
    }
    if (isSessionTurnHandoverProtected(id)) {
      return true;
    }
    // 旧回合的终态对账绝不能收尾已经在跑的新回合（否则按钮变回发送箭头）。
    // 只认本端真正在收发的发送流：观察流条目断网后永不更新，不能拿来否决权威空闲。
    if (hasRunningLocalSend(id)) return true;
    // 会话已停就收尾：停表、把本轮勾完的清单冻到尾部。
    // 服务端在空闲时不会再把已完成清单当作活跃画板返回，这里也不能把那份历史清单贴回输入框上方。
    settleSessionRunningState(id);
    transitionChatRecovery({ type: 'authoritative_terminal' });
    commitActiveTodosIntoLastAssistant();
    // 服务端 board 是唯一真值：整表覆盖（空表 = 权威清空）。部分完成（中途 Stop）会
    // 原样返回全量清单，不能被“全完成才保留”的展示过滤掉。
    applyAuthoritativeTodos(
      id,
      detail.todos,
      todoEpochAtPull,
      detail.todos_revision,
      detail.daemon_instance_id,
    );
    seedAppliedTodoIds(id, todoCallIdsFromMessages(messagesRef.current));
    return fresh.running;
  }

  /**
   * 回合收尾的一次性磁盘对账（终态到达、用户停止、或视图流未送终态即关闭）。
   *
   * 画布只靠 `/chat/watch` 一条流推进，而终态通知是另一套轮询（`/chat/active`）发出的——
   * 因此“右下角已提示完成、最后一段正文却要刷新/失焦才出现”的根因就是：流可能没把尾段
   * 或终态送到，而画布路径此前从不回读磁盘。磁盘是回合结算后的权威，这里强制拉取一次
   * （仍在运行时按 800ms 重试至多 3 次），把尾段正文与 busy/看门狗状态一次性对齐。
   */
  /**
   * 磁盘历史增量对账：直接拉取磁盘权威 transcript 并更新会话内存缓存与持久化缓存。
   * 如果该会话正好在屏幕上呈现，同步平滑更新画布、大纲与状态，彻底杜绝“通知响了/会话切回却卡在旧命令转圈”的断层。
   */
  const syncSessionCacheFromDisk = useCallback(async (
    hash: string,
    sid: string,
    opts?: { allowLiveMutation?: boolean },
  ): Promise<boolean> => {
    if (!hash || !sid) return false;
    // 单事件总线（RPC 202 + `/chat/watch`）模式下，在途回合由存活的观察流与运行态集合共同标识：
    // 若本端有真实发送流或存活观察流正在推流本回合，拒绝非权威的中间态磁盘回读，防止旧快照抹掉新提问与流式正文。
    // 若触发源是权威 `session_mutated`（压缩/回溯/删除），允许探测磁盘 revision 是否发生跃迁后再决定是否接管。
    const liveWatcher = sessionWatchersRef.current.get(sid);
    const activeLiveTurn =
      Boolean(liveWatcher && !liveWatcher.signal.aborted) &&
      (localTurnSessionsRef.current.has(sid) || backgroundRunningSessionsRef.current.has(sid));
    const turnInFlight = hasRunningLocalSend(sid) || activeLiveTurn;
    if (turnInFlight && opts?.allowLiveMutation !== true) return true;
    try {
      const todoEpochAtPull = todoLiveEpoch(sid);
      const detail = await pullSession({ projectHash: hash, sessionId: sid, mode: 'snapshot', limit: HISTORY_PAGE });
      if (!detail || !Array.isArray(detail.messages)) return false;
      const knownRevision = cacheRevisionBySessionRef.current.get(sid);
      const revisionMoved =
        typeof detail.revision === 'number' &&
        typeof knownRevision === 'number' &&
        detail.revision !== knownRevision;
      if (turnInFlight && !revisionMoved) return true;
      if (revisionMoved) {
        clearStreamCursor(sid);
      }
      if (Array.isArray(detail.caps)) serverCapsRef.current = detail.caps;
      const loaded = sessionMessagesToDisplay(detail.messages, detail.offset ?? 0, detail.pinned_user_index);
      // 立即发送会先把用户气泡画上。停止触发的这次对账往往早于落盘，
      // 直接覆盖会把气泡抹掉，直到刷新才从磁盘重新出现——
      // 拼接时由 `mergeDiskWithUnpersistedTail` 保留未落盘的尾巴。
      const { keptUnpersistedTail } = adoptAuthoritativeDiskTail(
        hash,
        sid,
        loaded,
        detail.offset ?? 0,
        detail,
        todoEpochAtPull,
      );
      if (activeIdRef.current === sid) {
        const hasLocalSend =
          abortRef.current !== null ||
          activeStreamRequestIdRef.current !== null ||
          localTurnSessionsRef.current.has(sid) ||
          backgroundRunningSessionsRef.current.has(sid);
        if (!keptUnpersistedTail && !hasLocalSend) {
          setBusyAndClock(false);
          busyRef.current = false;
        }
        // 画布、大纲、token、sticky 清单已由 adoptAuthoritativeDiskTail 统一落定。
      }
      return true;
    } catch {
      return false;
    }
  }, []);

  function settleDiskCatchUp(projectHash: string, sid: string) {
    if (!projectHash || !sid) return;
    const attempt = (delay: number, triesLeft: number) => {
      window.setTimeout(() => {
        void syncSessionCacheFromDisk(projectHash, sid)
          .catch(() => {
            if (triesLeft > 0) attempt(1600, triesLeft - 1);
          });
      }, delay);
    };
    attempt(0, 3);
  }

  function startDetachedTick(
    projectHash: string,
    loadId: string,
    loadGeneration: number,
  ) {
    if (detachedPollTimerRef.current != null) {
      window.clearInterval(detachedPollTimerRef.current);
      detachedPollTimerRef.current = null;
    }
    const tick = async () => {
      if (typeof document !== 'undefined' && document.hidden) return;
      if (
        activeIdRef.current !== loadId ||
        sessionGenerationRef.current !== loadGeneration
      ) {
        stopDetachedHistoryPoll(loadId);
        return;
      }
      try {
        const stillActive = await catchUpFromDisk(projectHash, loadId);
        if (
          activeIdRef.current !== loadId ||
          sessionGenerationRef.current !== loadGeneration
        ) {
          stopDetachedHistoryPoll(loadId);
          return;
        }
        if (stillActive === null || stillActive) return;
        {
          transitionChatRecovery({ type: 'authoritative_terminal' });
          const loadedDone = unionOlderHistory(messagesRef.current, messageCacheRef.current.get(loadId));
          messageCacheRef.current.set(loadId, loadedDone);
          commitActiveTodosIntoLastAssistant();
          // 回空闲态重新待机,让下一个 API turn 仍能被推到(watch 中途死掉时
          // 由 tick 兜底检测到回合结束,同样要重挂 idle watch)。
          settleToIdleWatch(projectHash, loadId, loadGeneration);
        }
      } catch {
        // Keep polling.
      }
    };
    detachedPollTimerRef.current = window.setInterval(() => {
      void tick();
    }, 8000);
  }
  // 空闲态（已就绪、非 busy）维持待机 watch 连接
  // 让 daemon 在 API/native turn admit 的瞬间把该连接接入 fan-out
  // （event-driven push），避免「停留在会话上、对端起 turn 后 WebUI 无感知
  // 只能刷新才看见」。收到首个 turn 事件即原地升级为观察模式渲染，共用同一
  // watch 连接（无事件丢失），done 退回空闲并重新进入待机。
  const idleWatchAbortRef = useRef<AbortController | null>(null);
  const idleWatchTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const idleWatchFlashDisconnectsRef = useRef<Map<string, { count: number; lastFailedAt: number }>>(new Map());
  function stopIdleWatch() {
    if (idleWatchTimerRef.current) {
      clearTimeout(idleWatchTimerRef.current);
      idleWatchTimerRef.current = null;
    }
    if (idleWatchAbortRef.current) {
      idleWatchAbortRef.current.abort();
      idleWatchAbortRef.current = null;
    }
  }
  // 回合结束（done/stopped/error）后回到空闲待机态:清掉 detached 状态并立即
  // 重新挂上 idle watch,让下一个 API turn 一 admit 就被 push 过来。
  // 必须在同一同步块里把 busyRef 同步清掉——`setBusy` 是异步的,直接调
  // `startIdleWatch` 会被上一轮的 `busyRef.current === true` 入口守卫挡掉,
  // 导致第一轮结束后 watch 失联、第二轮无法同步。
  function scheduleDeferredReconcile(
    projectHash: string,
    loadId: string,
    delayMs = 5000,
  ) {
    if (!projectHash || !loadId) return;
    if (deferredReconcileTimerRef.current != null) {
      window.clearTimeout(deferredReconcileTimerRef.current);
    }
    deferredReconcileTimerRef.current = window.setTimeout(() => {
      deferredReconcileTimerRef.current = null;
      if (activeIdRef.current !== loadId && !messageCacheRef.current.has(loadId)) return;
      // A live next turn owns the canvas; its own terminal will reconcile.
      // Re-arm instead of giving up: a hung turn that never emits a terminal
      // must still recover the previous tail once it is finally cleared.
      if (busyRef.current || isLocalTurnInFlight(loadId)) {
        scheduleDeferredReconcile(projectHash, loadId, delayMs);
        return;
      }
      settleDiskCatchUp(projectHash, loadId);
    }, delayMs);
  }

  function settleToIdleWatch(
    projectHash: string,
    loadId: string,
    loadGeneration: number,
  ) {
    // The next turn (auto-drained steer / send-now) may already own the stream.
    // Never let the previous terminal's idle settlement abort it or clear busy.
    if (
      localTurnSessionsRef.current.has(loadId) ||
      backgroundRunningSessionsRef.current.has(loadId)
    ) {
      return;
    }
    const isForeground = activeIdRef.current === loadId;
    settleLostTurnTelemetry(loadId);
    sessionWatchersRef.current.get(loadId)?.abort();
    sessionWatchersRef.current.delete(loadId);
    localActiveStreamsBySessionRef.current.delete(loadId);
    stopDetachedHistoryPoll(loadId);
    if (isForeground) {
      pendingSelfEchoRef.current = [];
      if (requestIdRef.current === loadId) requestIdRef.current = null;
      // 观察结束回空闲:recovery 状态机复位,否则 allowSend/allowQueueDrain 会一直
      // 停在 detached_active(false),输入框被锁住。
      transitionChatRecovery({ type: 'authoritative_terminal' });
    } else {
      pendingSelfEchoBySessionRef.current.delete(loadId);
    }
    backgroundRunningSessionsRef.current.delete(loadId);
    localTurnSessionsRef.current.delete(loadId);
    flushDeferredSteers(loadId);
    onTurnRunningChange?.(loadId, false);
    markSessionTerminalSettled(loadId);
    if (isForeground) {
      setHistoryHint(null);
      setBusyAndClock(false);
      busyRef.current = false;
      commitActiveTodosIntoLastAssistant();
    } else {
      archiveBackgroundTodos(loadId);
    }
    const currentOutline =
      turnOutlineBySessionRef.current.get(loadId) ??
      (isForeground && turnOutlineRef.current.length > 0 ? turnOutlineRef.current : []);
    // 回合结束进入待机：输入框上方已归档沉淀，持久化缓存写入 null，绝不残留脏待办。
    // 用 L1 全量画布 ∪ 当前窗口，避免温切换的 48 条窗口把更早历史从 L2 截断。
    const payload = canvasCachePayload(loadId);
    if (projectHash) {
      commitCanvasCache(projectHash, loadId, {
        messages: payload.messages,
        todos: null,
        turns: currentOutline,
        tokenUsage: cachedTokenUsageFor(loadId),
        historyOffset: payload.offset,
        historyTotal: payload.total,
        revision: cacheRevisionBySessionRef.current.get(loadId),
        phase: 'terminal',
        operationId: null,
        lastSeq: null,
      });
    }
    // API turn 已落盘:通知 App 刷新侧栏(消息数/自动命名标题),新建会话才会出现。
    onTurnDone?.();
    // 只有前台当前正在查看的会话才允许挂载全局单槽 `idleWatchAbortRef`；
    // 后台会话绝不能劫持前台的 idleWatch 或熄灭前台正在运行会话的 busy！
    if (isForeground && projectHash) {
      startIdleWatch(projectHash, loadId, loadGeneration);
    }
    // 终态已到：磁盘已结算，强制对账一次，补回流里可能丢掉（或被去重吞掉）的尾段正文。
    // 但若队列里还有待发的 steer/queue，下一回合马上会被 drain 发出；此时先去
    // 对账旧磁盘会把新回合的乐观气泡/首个 loop 覆盖掉（用户气泡消失 + 新 loop
    // 被接到上一轮下面）。让新回合自己的终态再做一次权威对账。
    const targetQueued = isForeground
      ? queuedRef.current
      : (queuedBySessionRef.current.get(loadId) ?? []);
    const hasQueuedNextTurn = targetQueued.some(
      (item) => item.kind === 'queue' || item.kind === 'steer' || item.kind === 'steering',
    );
    if (!hasQueuedNextTurn && projectHash) {
      settleDiskCatchUp(projectHash, loadId);
    } else if (projectHash) {
      // If the queued/steer turn never starts (or dies without a terminal),
      // recover the previous tail once it is safe. The callback re-checks
      // busy/local-turn, so a healthy new turn is never clobbered.
      scheduleDeferredReconcile(projectHash, loadId);
    }
  }
  function startIdleWatch(
    projectHash: string,
    loadId: string,
    loadGeneration: number,
    opts?: { replayIfLive?: boolean },
  ) {
    // 该会话已经有实时订阅（detached watch）在跑：待机 watch 必须让位。
    // 否则 standby 在 admit 时会被 daemon 转成 live，两条连接同时收帧；实时帧
    // 不带 seq，画布会无条件追加，造成正文重复。
    const liveWatcher = sessionWatchersRef.current.get(loadId);
    if (liveWatcher && !liveWatcher.signal.aborted) return;
    if (
      idleWatchAbortRef.current &&
      !idleWatchAbortRef.current.signal.aborted
    ) {
      return;
    }
    // 熔断保护检查：若该会话短时间内连续闪断（>= 3次），且处于 30 秒冷却期内，跳过自动重连
    const flashRecord = idleWatchFlashDisconnectsRef.current.get(loadId);
    if (flashRecord && flashRecord.count >= 3 && Date.now() - flashRecord.lastFailedAt < 30000) {
      return;
    }
    stopIdleWatch();
    const abort = new AbortController();
    idleWatchAbortRef.current = abort;
    let activated = false;
    let terminalSeen = false;
    const connectedAt = Date.now();
    // 待机连接不会补发（standby=true），直接按「无历史」握手；replayIfLive 的重连才续传。
    const idleAfterSeq = opts?.replayIfLive === true
      ? resolveAfterSeq(readStreamCursor(loadId), messagesRef.current.length === 0)
      : -1;
    const idleNeedsDedup = idleAfterSeq === undefined;
    const idleWatchEventHandler = createWatchEventHandler({
      loadId,
      attachNeedsDedup: idleNeedsDedup,
      loadGeneration,
        onBeforeForegroundFrame: (frame) => {
          if (activated) return 'proceed';
          let skipSecondHandle = false;
          if (frame.type === 'user') {
            const cleanText = visibleUserText(frame.content).trim();
            const userId = frame.message_id ?? frame.client_input_id;
            // 身份优先：带关联键或消息 id 时只看“这一行是否已在画布上”，不再用文本启发式——
            // 否则用户连发两条一模一样的提问时，第二条帧会被误判为旧帧而漏激活。
            const alreadyPresent = userId
              ? messagesRef.current.some(
                  (m) => m.role === 'user' && (m.id === userId || m.clientInputId === userId),
                )
              : messagesRef.current.some((m) => {
                  if (m.role !== 'user') return false;
                  return m.parts.some((p) => p.kind === 'text' && userTextsMatch(p.text, cleanText));
                });
            if (alreadyPresent) {
              // 关键防线：该用户提问早已存在于当前画布上，纯属后端重放的旧提问帧，坚决不能误激活为新轮次！
              const knownOperation = userId ?? null;
              const currentOperation = currentOperationBySessionRef.current.get(loadId);
              if (
                !isReplayUserFrame(frame)
                && (!knownOperation || !currentOperation || knownOperation === currentOperation)
              ) {
                // 画面去重不能吞掉服务端受理事实：解除上一轮取消保护，后续 usage/终态才会被接受。
                beginTokenTurn(loadId, knownOperation ?? `remote:${Date.now()}`);
              }
              return 'skip';
            }
            // 确认为画布上尚未存在的全新用户提问：立即解除上一轮结算/停止的 2.5s 防抖屏障，
            // 防止连发提问、队列自动 drain 或立即发送时异地实例把新提问气泡静默丢弃！
            clearManualStopGuard(loadId);
            handleEvent(frame);
            skipSecondHandle = true;
          } else if (frame.type === 'steered') {
            clearManualStopGuard(loadId);
          } else if (isSessionInManualStopGuard(loadId)) {
            // 用户刚手动点击了停止或会话刚完成终端结算，后端正在退出期间可能重放残余事件，坚决不能误激活为新轮次！
            return 'skip';
          } else {
            const perfGate = consumePreActivationModelPerfEvent(loadId, frame);
            if (perfGate !== null) return perfGate;
            if (!isWatchTurnActivationEvent(frame.type)) return 'skip';
          }
          activated = true;
          idleWatchFlashDisconnectsRef.current.delete(loadId);
          idleWatchAbortRef.current = null;
          detachedWatchAbortRef.current = abort;
          sessionWatchersRef.current.set(loadId, abort);
          transitionChatRecovery({ type: 'active_check_succeeded', active: true });
          requestIdRef.current = loadId;
          setBusyAndClock(true);
          busyRef.current = true;
          // A remote turn preserves the reader's current follow intent.
          seedAppliedTodoIds(loadId, todoCallIdsFromMessages(messagesRef.current));
          // Backup: restore Build/AcceptEdits/Plan approval cards mid-turn.
          restorePendingInteractive(loadId, loadGeneration);
          // API turn 已 admit(会话已建):通知 App 刷新侧栏,让新建会话实时出现。
          onTurnDone?.();
          return skipSecondHandle ? 'handled' : 'proceed';
        },
        onForegroundTerminal: () => {
          terminalSeen = true;
          // 游标会话级递增，跨回合不清（清了就没法续传断线期间的内容）。
          idleWatchFlashDisconnectsRef.current.delete(loadId);
          // 回合结束:回空闲态重新待机,保证下一个 API turn 一 admit 就被推到。
          settleToIdleWatch(projectHash, loadId, loadGeneration);
        },
      onBackgroundTerminal: () => {
        terminalSeen = true;
      },
    });
    void watchChatSession(
      loadId,
      idleWatchEventHandler,
      abort.signal,
      // 刷新时 /chat/active 可能还没标上这个会话。standby 会跳过已经在跑的回放，
      // 思考和正文要等下一次落盘。第一次连接先要完整回放；回合真的空闲时服务端
      // 没有回放缓冲，仍然只是待机。
      { standbyOnly: opts?.replayIfLive !== true, afterSeq: idleAfterSeq },
    ).then(() => {
      // 连接在未收到终端事件的情况下被服务端关闭(Live-dying 竞态 / daemon
      // 重启 / 网络断)。若当前还是这条连接的 controller,说明没人接手——
      // 回到空闲态重新待机,别让下一个 turn 失联。
      if (idleWatchAbortRef.current === abort || detachedWatchAbortRef.current === abort) {
        idleWatchAbortRef.current = null;
        if (activated && !terminalSeen) {
          idleWatchFlashDisconnectsRef.current.delete(loadId);
          settleToIdleWatch(projectHash, loadId, loadGeneration);
        } else {
          // 本端自己的 turn 刚结束:busy 可能尚未复位(流关闭与 /chat done 处理
          // 竞态),直接绕过 busy 守卫重新待机;待机连接不会干扰 busy 状态管理。
          busyRef.current = false;
          const duration = Date.now() - connectedAt;
          if (duration > 3000) {
            idleWatchFlashDisconnectsRef.current.delete(loadId);
          }
          const isFlash = duration <= 3000;
          if (isFlash) {
            const cur = idleWatchFlashDisconnectsRef.current.get(loadId) ?? { count: 0, lastFailedAt: 0 };
            cur.count += 1;
            cur.lastFailedAt = Date.now();
            idleWatchFlashDisconnectsRef.current.set(loadId, cur);
            if (cur.count >= 3) {
              const slowDelay = Math.min(5000 * Math.pow(2, Math.min(cur.count - 3, 2)), 15000);
              idleWatchTimerRef.current = setTimeout(() => {
                idleWatchTimerRef.current = null;
                if (activeIdRef.current === loadId && sessionGenerationRef.current === loadGeneration) {
                  startIdleWatch(projectHash, loadId, loadGeneration);
                }
              }, slowDelay);
              return;
            }
          }
          const retryDelay = isFlash ? 1000 : 200;
          idleWatchTimerRef.current = setTimeout(() => {
            idleWatchTimerRef.current = null;
            if (activeIdRef.current === loadId && sessionGenerationRef.current === loadGeneration) {
              startIdleWatch(projectHash, loadId, loadGeneration);
            }
          }, retryDelay);
        }
      }
    }).catch((err) => {
      if (err?.name === 'AbortError' || abort.signal.aborted) return;
      if (idleWatchAbortRef.current !== abort && detachedWatchAbortRef.current !== abort) return;
      if (idleWatchAbortRef.current === abort) idleWatchAbortRef.current = null;
      if (sessionWatchersRef.current.get(loadId) === abort) {
        sessionWatchersRef.current.delete(loadId);
      }
      if (activeIdRef.current !== loadId || sessionGenerationRef.current !== loadGeneration) return;
      // WS 重置 / 断网 / lag resync 绝不能让活跃升级或待机监听静默死亡：按权威运行态决定接力推流或带退避重挂待机。
      if (activated && !terminalSeen) {
        void getChatRuntime(loadId)
          .then((runtime) => {
            if (activeIdRef.current !== loadId || sessionGenerationRef.current !== loadGeneration) return;
            if (serverRuntimeRunning(runtime)) {
              applyServerRuntime(loadId, runtime);
              if (!isSessionInManualStopGuard(loadId)) {
                startDetachedHistoryPoll(projectHash, loadId, loadGeneration, { localReattach: true });
              }
            } else {
              settleToIdleWatch(projectHash, loadId, loadGeneration);
              void syncSessionCacheFromDisk(projectHash, loadId);
            }
          })
          .catch(() => {
            if (activeIdRef.current !== loadId || sessionGenerationRef.current !== loadGeneration) return;
            if (!isSessionInManualStopGuard(loadId)) {
              startDetachedHistoryPoll(projectHash, loadId, loadGeneration, { localReattach: true });
            }
          });
        return;
      }
      const cur = idleWatchFlashDisconnectsRef.current.get(loadId) ?? { count: 0, lastFailedAt: 0 };
      const isFlash = Date.now() - connectedAt <= 3000;
      if (isFlash) {
        cur.count += 1;
        cur.lastFailedAt = Date.now();
        idleWatchFlashDisconnectsRef.current.set(loadId, cur);
      } else {
        idleWatchFlashDisconnectsRef.current.delete(loadId);
      }
      const backoffMs = isFlash
        ? Math.min(1500 * Math.pow(2, Math.min(cur.count - 1, 3)), 15000)
        : 1000;
      idleWatchTimerRef.current = setTimeout(() => {
        idleWatchTimerRef.current = null;
        if (activeIdRef.current === loadId && sessionGenerationRef.current === loadGeneration) {
          startIdleWatch(projectHash, loadId, loadGeneration);
        }
      }, backoffMs);
    }).finally(() => {
      idleWatchEventHandler.flushReplayTelemetry();
    });
  }
  // Cache of session messages, used to preserve in-progress streaming turns when switching sessions.
  const messageCacheRef = useRef<SessionStoreMap<Message>>(new SessionStoreMap<Message>());
  useEffect(
    () => registerPerfCacheStats('chat_message_cache', () => messageCacheRef.current.getStats()),
    [],
  );
  /** 每个会话已水合到的后端 revision；写缓存前用它做闸门，旧快照不得覆盖新快照。 */
  const cacheRevisionBySessionRef = useRef<Map<string, number>>(new Map());
  // Mirror of messages state to read the latest value without dependency tracking.
  // Active canvas rows are owned by SessionStore. Every existing
  // `messagesRef.current` read/write therefore converges on the store even on
  // paths that intentionally skip React state (background reconcile).
  const messagesRef = useRef<{ current: Message[] }>({
    get current() {
      return activeStoreRef.current!.current;
    },
    set current(rows: Message[]) {
      activeStoreRef.current!.replace(rows);
    },
  }).current;
  /** Live text deltas batched into one render per animation frame (C3-lite). */
  const pendingTextRef = useRef<Array<{
    content: string;
    messageId?: string;
    partId?: string;
    partRev?: number;
    recordSeq?: number;
    beforeMessageId?: string;
  }>>([]);
  const pendingTextSessionIdRef = useRef<string | null>(null);
  const textRafRef = useRef<number | null>(null);
  useEffect(() => {
    return () => {
      stopDetachedHistoryPoll();
      stopBackgroundFinishWatch();
      clearTrailingHandoverIdleVerify();
      runtimeAuthorityFetchRef.current.clear();
      if (textRafRef.current != null) {
        window.cancelAnimationFrame(textRafRef.current);
        textRafRef.current = null;
        pendingTextRef.current = [];
        pendingTextSessionIdRef.current = null;
      }
    };
  }, []);
  useEffect(() => {
    onLiveReview?.({
      sessionId: sessionId ?? activeIdRef.current,
      permission: null,
      userInput: userInputReq,
    });
  }, [onLiveReview, sessionId, userInputReq]);
  // 跨实例增量：待交互卡在别处被解决时，同步清掉本画布的待批准/待回答状态；同步压缩状态。
  // 同时监听全局 activity 终态：当后台会话结束时，即时在后台同步磁盘最新历史并刷新该会话缓存。
  useEffect(
    () =>
      onGlobalEvent((event) => {
        if (event.type === 'sync') {
          const reconnect = ++globalSyncCountRef.current > 1;
          const sid = activeIdRef.current;
          if (sid) {
            restorePendingInteractive(sid, sessionGenerationRef.current);
            if (reconnect) {
              const hash =
                projectHashBySessionRef.current.get(sid) || viewedProjectHashRef.current;
              if (hash) {
                // A missed terminal event can leave busy=true forever. Read the
                // one-shot runtime authority, then reconcile the disk tail once.
                void getChatRuntime(sid)
                  .then((runtime) => {
                    if (activeIdRef.current !== sid) return;
                    if (
                      !serverRuntimeRunning(runtime) &&
                      !hasRunningLocalSend(sid) &&
                      !isSessionTurnHandoverProtected(sid)
                    ) {
                      settleSessionRunningState(sid);
                      setBusyAndClock(false);
                      busyRef.current = false;
                      settleToIdleWatch(hash, sid, sessionGenerationRef.current);
                    }
                    scheduleDeferredReconcile(hash, sid, 0);
                  })
                  .catch(() => scheduleDeferredReconcile(hash, sid, 0));
              }
            }
          }
          return;
        }
        // 会话被删除（任意端）：该会话的全部本地派生状态必须一起消失，
        // 否则 L1 画布 / watcher / 队列 / 转向卡会在下一次切回时“复活”。
        if (event.type === 'session_deleted') {
          const sid = event.session_id;
          sessionWatchersRef.current.get(sid)?.abort();
          sessionWatchersRef.current.delete(sid);
          localActiveStreamsBySessionRef.current.delete(sid);
          localTurnSessionsRef.current.delete(sid);
          backgroundRunningSessionsRef.current.delete(sid);
          messageCacheRef.current.delete(sid);
          cacheRevisionBySessionRef.current.delete(sid);
          runtimeRevisionBySessionRef.current.delete(sid);
          runtimeAuthoritativeBySessionRef.current.delete(sid);
          activeTodosBySessionRef.current.delete(sid);
          todoLiveBySessionRef.current.delete(sid);
          queuedBySessionRef.current.delete(sid);
          pendingSteersBySessionRef.current.delete(sid);
          turnOutlineBySessionRef.current.delete(sid);
          historyOffsetBySessionRef.current.delete(sid);
          historyTotalBySessionRef.current.delete(sid);
          hasOlderBySessionRef.current.delete(sid);
          turnStartedAtBySessionRef.current.delete(sid);
          turnPauseBySessionRef.current.delete(sid);
          tokenUsageCacheRef.current.delete(sid);
          tokenBaselineCacheRef.current.delete(sid);
          activeTokenTurnsRef.current.delete(sid);
          cancelledTokenSessionsRef.current.delete(sid);
          cancelledTokenOperationRef.current.delete(sid);
          sessionRequestParamsBySessionRef.current.delete(sid);
          modelPerfStore.clear(sid);
          clearStreamCursor(sid);
          void deleteSessionCache(event.project_hash, sid);
          onTurnRunningChange?.(sid, false);
          if (activeIdRef.current === sid) {
            messagesRef.current = [];
            setMessages({ type: 'replace', rows: [] });
            setBusyAndClock(false);
          }
          return;
        }
        // 一条展示记录刚写盘：它未必推进 snapshot 的 cache_epoch，不能用
        // revision 闸门判断；直接做一次定向磁盘尾部对账（通知/压缩边界）。
        if (event.type === 'display_appended') {
          const sid = event.session_id;
          const isActive = activeIdRef.current === sid;
          const hash =
            projectHashBySessionRef.current.get(sid) ??
            (isActive ? activeSession?.project_hash : undefined) ??
            (isActive ? viewedProjectHashRef.current : undefined) ??
            '';
          if (!hash) return;
          if (isActive) {
            void syncSessionCacheFromDisk(hash, sid);
          } else {
            // 后台会话正在运行时，绝对不能删除 L1 `messageCacheRef`：否则 `applyEventToSessionCache`
            // 会在 `!msgs || msgs.length === 0` 处丢弃该会话后续所有流式帧；待后台结算时再统一对账。
            const bgRunning =
              backgroundRunningSessionsRef.current.has(sid) ||
              localTurnSessionsRef.current.has(sid);
            if (!bgRunning) {
              messageCacheRef.current.delete(sid);
              turnOutlineBySessionRef.current.delete(sid);
              historyOffsetBySessionRef.current.delete(sid);
              historyTotalBySessionRef.current.delete(sid);
              hasOlderBySessionRef.current.delete(sid);
              void deleteSessionCache(hash, sid);
            }
          }
          return;
        }
        // 会话转录被变更（编辑 / 删除单条 / 回溯）：按 revision 收敛。
        // 绝不用增量帧把 mutation 套到画布上——那正是多端互相污染的老路。
        if (event.type === 'session_mutated') {
          const sid = event.session_id;
          const known = cacheRevisionBySessionRef.current.get(sid);
          if (typeof known === 'number' && event.revision < known) return;
          // This tab already applied the mutation at this revision (canvas +
          // cache + outline written together). A redundant full refetch would
          // only cause flicker and can race a newer local edit.
          if (typeof known === 'number' && event.revision === known) return;
          const isActive = activeIdRef.current === sid;
          const hash =
            projectHashBySessionRef.current.get(sid) ??
            (isActive ? activeSession?.project_hash : undefined) ??
            (isActive ? viewedProjectHashRef.current : undefined) ??
            '';
          if (isActive) {
            // 前台：不提前覆盖 `cacheRevisionBySessionRef`，交给 `adoptAuthoritativeDiskTail`
            // 感知版本跃迁并清空旧缓存后统一写入新 revision，防止首次或手动压缩绕过作废防线。
            if (hash) void syncSessionCacheFromDisk(hash, sid, { allowLiveMutation: true });
          } else {
            // 后台：若仍在运行中，保留内存缓存与旧 revision 基线以免后续流式帧丢弃，待回前台/终态统一作废对账；
            // 空闲时先清掉过期 L1/L2 缓存再记录新 revision。
            const bgRunning =
              backgroundRunningSessionsRef.current.has(sid) ||
              localTurnSessionsRef.current.has(sid);
            if (!bgRunning) {
              cacheRevisionBySessionRef.current.set(sid, event.revision);
              messageCacheRef.current.delete(sid);
              tokenUsageCacheRef.current.delete(sid);
              tokenBaselineCacheRef.current.delete(sid);
              activeTokenTurnsRef.current.delete(sid);
              cancelledTokenSessionsRef.current.delete(sid);
              cancelledTokenOperationRef.current.delete(sid);
              modelPerfStore.clear(sid);
              // A deleted/rewritten branch must not survive in the rail cache:
              // its indices point at rows that no longer exist.
              turnOutlineBySessionRef.current.delete(sid);
              historyOffsetBySessionRef.current.delete(sid);
              historyTotalBySessionRef.current.delete(sid);
              hasOlderBySessionRef.current.delete(sid);
              if (hash) void deleteSessionCache(hash, sid);
            }
          }
          return;
        }
        // 另一个实例刚弹出了待交互卡：对当前会话做一次定向 pending 拉取
        // （单会话、小请求），避免本实例漏帧而永久看不到卡片。
        if (event.type === 'review_asked') {
          const sid = activeIdRef.current;
          if (sid && event.session_id === sid) {
            restorePendingInteractive(sid, sessionGenerationRef.current);
          }
          return;
        }
        // 其它端刚改了该会话的待发卡片（创建 / 点转向 / 取消 / 已被内核消费）：
        // 拉一次单会话队列并就地落地 —— 卡片的三个阶段都要跨端一致。
        if (event.type === 'queue_updated') {
          refreshQueuedFromServer(event.session_id);
          return;
        }
        // 其它端把中途转向并入了正在跑的回合：把这条提问提前写进该会话的
        // 本地画布缓存（活跃视图由 /chat/watch 的 `steered` 帧负责归位落笔），
        // 这样切过去或冷启动时用户气泡已经在里面。
        if (event.type === 'steer_folded') {
          const sid = event.session_id;
          if (!sid) return;
          // 1) 画布与缓存幂等落笔：`foldSteeredInputs` 按 `steerId` 严格幂等。
          // 即使当前处于活跃视图，当 `/chat/watch` 因重连或待机切换漏掉 `steered` 帧时，
          // 全局 `steer_folded` 也能立即将转向卡片消费并落地为用户气泡（不再卡死在待发区）。
          foldSteeredInputs(
            event.inputs ?? [],
            event.client_input_ids,
            sid,
            event.timestamps,
            {
              skipQueued: true,
              seq: (event as { seq?: number }).seq,
              ...(event.anchor_message_id
                ? { replay: true, anchor: { messageId: event.anchor_message_id, authoritative: true } }
                : {}),
            },
          );
          // 2) 卡片队列清理（纯本地回写，不触发 saveChatQueue 避免回声）：
          const cachedQueue = activeIdRef.current === sid
            ? queuedRef.current
            : (queuedBySessionRef.current.get(sid) ?? []);
          const foldedInputs = (event.inputs ?? []).map((input, idx) => {
            const cid = event.client_input_ids?.[idx] ?? input.message_id ?? null;
            const localCard = cid
              ? cachedQueue.find(
                  (card) => card.clientInputId === cid || String(card.id) === cid,
                )
              : undefined;
            return {
              text: input.text,
              // 广播不带图片本体：本端折叠优先用队列卡片；跨端/刷新后由展示转录对账补齐。
              images: localCard?.images ?? [],
            };
          });
          const candidateIds = (event.inputs ?? []).map(
            (input, idx) => event.client_input_ids?.[idx] ?? input.message_id ?? null,
          );
          const prunedQueue = dropFoldedQueuedCards(
            cachedQueue,
            foldedInputs,
            candidateIds,
          );
          if (prunedQueue !== cachedQueue) {
            if (prunedQueue.length > 0) queuedBySessionRef.current.set(sid, prunedQueue);
            else queuedBySessionRef.current.delete(sid);
            saveQueuedToStorage(queuedBySessionRef.current);
            if (activeIdRef.current === sid) {
              queuedRef.current = prunedQueue;
              setQueuedState(prunedQueue);
            }
          }
          return;
        }
        // 模型配置（会话模型 / 提供商 / 模型 id / 思考强度 / 预算）在任意实例变更：
        // 各端只改自己的会话缓存与下拉框，绝不回写后端（避免回声）。
        if (event.type === 'model_config') {
          const sid = event.session_id ?? null;
          const isActive = sid != null && activeIdRef.current === sid;
          const hash = sid
            ? (projectHashBySessionRef.current.get(sid) ?? (isActive ? viewedProjectHashRef.current : null))
            : null;
          if (event.request_params) {
            const request = event.request_params;
            if (sid) {
              updateSessionRequestParams(sid, event.provider ?? request.model, request);
            } else if (activeIdRef.current == null && !providerPinnedRef.current) {
              const key = event.provider ?? request.model;
              if (!draftRequestOverridesRef.current[key]) {
                setSessionRequestParams((prev) => ({
                  ...prev,
                  [key]: request,
                }));
              }
            }
          }
          if (!event.request_params_only && event.provider) {
            const provider = event.provider;
            if (sid) {
              providerCacheRef.current.set(sid, provider);
              if (hash) updateSessionCacheMeta(hash, sid, { preferredModel: provider });
              if (isActive) {
                setProvider(provider);
                providerPinnedRef.current = true;
              }
            } else if (activeIdRef.current == null && !providerPinnedRef.current) {
              // 新会话默认模型变了（尚未进入具体会话/尚未固定选择）。
              setProvider(provider);
            }
          }
          if (event.effort) {
            // 无覆盖（null）与缺字段同义：按「继承模型默认」处理（undefined），不落成显式 Default。
            const effort = event.effort.reasoning_effort ?? undefined;
            const budget = event.effort.thinking_budget ?? undefined;
            if (sid) {
              effortCacheRef.current.set(sid, { effort, budget });
              if (hash) {
                updateSessionCacheMeta(hash, sid, {
                  reasoningEffort: effort ?? null,
                  thinkingBudget: budget ?? null,
                });
              }
              if (isActive) {
                setSessionEffort(effort);
                setSessionBudget(budget);
              }
            } else {
              // 无会话作用域 = 某模型默认强度变了：只有当前会话正在使用该模型且无会话覆盖时才跟随，
              // 避免修改其它模型的默认思考强度时误改当前对话的下拉显示。
              const activeSid = activeIdRef.current;
              const activeProvider = activeSid
                ? (providerCacheRef.current.get(activeSid) ?? providerRef.current)
                : providerRef.current;
              const matchesProvider =
                !event.provider || !activeProvider || activeProvider === event.provider;
              if (matchesProvider && (!activeSid || !effortCacheRef.current.has(activeSid))) {
                setSessionEffort(effort);
                setSessionBudget(budget);
              }
            }
          }
          return;
        }
        if (event.type === 'runtime_activity') {
          const sid = event.session_id;
          const known = runtimeRevisionBySessionRef.current.get(sid) ?? -1;
          if (event.revision < known) return;
          runtimeRevisionBySessionRef.current.set(sid, event.revision);
          markRuntimeAuthoritative(sid);
          if (event.phase === 'compacting' && event.running !== false) {
            setSessionCompacting(sid, true, event.phase_started_at ?? undefined);
            setSessionSleeping(sid, false);
          } else if (event.phase === 'sleeping' && event.running !== false) {
            setSessionCompacting(sid, false);
            setSessionSleeping(sid, true);
          } else {
            // 新 daemon 的阶段快照是权威：phase 缺失即“已结束压缩/休眠”。
            setSessionCompacting(sid, false);
            setSessionSleeping(sid, false);
          }
          if (activeIdRef.current === sid) {
            if (event.running) {
              if (!isSessionInManualStopGuard(sid)) {
                armRunningForSession(
                  sid,
                  event.phase === 'compacting' ? event.phase_started_at ?? undefined : undefined,
                );
              }
            } else {
              confirmActivityIdleFromAuthority(sid, { ensureIdleWatch: true });
            }
          } else if (!event.running) {
            confirmActivityIdleFromAuthority(sid);
          }
          return;
        }
        if (event.type === 'activity') {
          const sid = activeIdRef.current;
          const targetSid = event.session_id;
          if (targetSid) {
            // 新 daemon 的 runtime_activity 已按 revision 处理阶段；旧 activity
            // 只服务旧客户端协议，不能倒灌覆盖新快照。
            if (!runtimeAuthoritativeBySessionRef.current.has(targetSid)) {
              // `status` 是可选阶段字段：缺失只代表这次 activity 不携带阶段变化
              // （loop/goal 进度、用户回声、转向受理…），不能当成“压缩结束”。
              // 结束压缩必须由显式非 compacting 状态或权威 idle 驱动。
              const status = event.status;
              if (status === 'compacting') {
                setSessionCompacting(targetSid, true);
                setSessionSleeping(targetSid, false);
              } else if (status === 'sleeping') {
                setSessionCompacting(targetSid, false);
                setSessionSleeping(targetSid, true);
              } else if (status != null || event.running === false) {
                setSessionCompacting(targetSid, false);
                setSessionSleeping(targetSid, false);
              }
            }
          }
          if (sid && targetSid === sid) {
            // 服务端 `activity` 推送：running:true 立即点亮；running:false 或带 terminal 时，
            // 因为跨 SSE 连接下旧回合的空闲广播可能晚于新回合首帧到达，必须经由
            // `GET /chat/runtime` 做一次权威确认后再 settle，彻底根除迟到帧误杀新回合。
            const settledRunning = event.running === true && !event.terminal;
            const noForeground =
              abortRef.current === null && activeStreamRequestIdRef.current === null;
            const pendingHandover = isSessionTurnHandoverProtected(sid);
            const guarded = isSessionInManualStopGuard(sid);
            const action = resolveRuntimeBusyAction({
              serverRunning: settledRunning,
              busy: busyRef.current,
              hasForegroundSend: !noForeground,
              hasPendingTurnHandover: pendingHandover,
              inManualStopGuard: guarded,
            });
            if (action === 'arm') {
              armRunningForSession(sid);
            } else if (
              action === 'settle' ||
              (event.terminal && noForeground && !guarded && !pendingHandover)
            ) {
              confirmActivityIdleFromAuthority(sid, {
                ensureIdleWatch: Boolean(event.terminal),
              });
            }
          }
          if (!event.running || event.terminal) {
            // 后台会话同样经权威确认后收敛，避免跨会话切换瞬间旧回合迟到广播误杀新回合。
            if (activeIdRef.current !== targetSid && !isSessionTurnHandoverProtected(targetSid)) {
              confirmActivityIdleFromAuthority(targetSid);
            }
          }
        }
        if (event.type !== 'review_resolved' || event.request_id == null) return;
        const resolvedReqId = event.request_id;
        setUserInputReq((cur) => {
          if (!cur) return null;
          if (cur.session_id && event.session_id && cur.session_id !== event.session_id) {
            return cur;
          }
          return resolveUserInputRequest(cur, resolvedReqId);
        });
      }),
    [activeSession?.project_hash, onTurnRunningChange, syncSessionCacheFromDisk],
  );

  /**
   * 服务端权威运行态的「边沿」对齐：没有定时轮询。
   *
   * 运行中的状态变化完全由推送承担（`activity` 广播 + 直播帧自愈 + 终态帧）；
   * 这里只在会话装载/切换、页面重新可见、窗口回到前台、网络恢复这些边沿上
   * 各拉一次 `GET /chat/runtime`，用于补上「页面不在场」期间错过的事件。
   */
  useEffect(() => {
    const sid = sessionId ?? activeIdRef.current;
    if (!sid || loading) return;
    let cancelled = false;
    const refresh = async (opts?: { includeMetadata?: boolean }) => {
      try {
        const runtime = await getChatRuntime(sid);
        if (cancelled) return;
        applyServerRuntime(sid, runtime);
      } catch {
        /* 旧 daemon / 离线：保持事件驱动判定，不刷屏重试。 */
      }
      if (!cancelled && opts?.includeMetadata) {
        refreshSessionRequestParams(sid);
        restorePendingInteractive(sid, sessionGenerationRef.current);
      }
    };
    void refresh();
    let syncSeen = 0;
    const unsubscribeSync = onGlobalEvent((ev) => {
      if (ev.type === 'sync' && ++syncSeen > 1) {
        void refresh({ includeMetadata: true });
      }
      if (ev.type === 'tasks_changed' && ev.session_id === (activeIdRef.current ?? sessionId)) {
        void refreshSessionTasks(ev.session_id);
      }
    });
    const onWake = () => {
      if (document.visibilityState !== 'hidden') {
        void refresh({ includeMetadata: true });
        void refreshSessionTasks(activeIdRef.current ?? sessionId);
      }
    };
    document.addEventListener('visibilitychange', onWake);
    window.addEventListener('focus', onWake);
    window.addEventListener('online', onWake);
    // L2 写入合并后，页面隐藏/卸载前必须强制冲刷，否则最后一次画布状态会丢。
    const flushOnHide = () => {
      if (typeof document !== 'undefined' && document.visibilityState === 'hidden') {
        void flushPendingPersist();
      }
    };
    const flushOnUnload = () => {
      void flushPendingPersist();
    };
    document.addEventListener('visibilitychange', flushOnHide);
    window.addEventListener('pagehide', flushOnUnload);
    window.addEventListener('beforeunload', flushOnUnload);

    return () => {
      cancelled = true;
      unsubscribeSync();
      void flushPendingPersist();
      document.removeEventListener('visibilitychange', flushOnHide);
      window.removeEventListener('pagehide', flushOnUnload);
      window.removeEventListener('beforeunload', flushOnUnload);
      document.removeEventListener('visibilitychange', onWake);
      window.removeEventListener('focus', onWake);
      window.removeEventListener('online', onWake);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [sessionId, loading]);

  /** Project hash for the session on screen, including before App metadata arrives. */
  const viewedProjectHashRef = useRef<string | null>(activeSession?.project_hash ?? null);
  // 随当前会话与 `activeSession` 实时同步，切换工作目录进入空白新会话时立刻清空，
  // 杜绝旧项目 A 的 hash 泄漏到项目 B 的新建/观察请求中。
  viewedProjectHashRef.current =
    sessionId == null
      ? null
      : activeSession?.id === sessionId
        ? (activeSession.project_hash ?? projectHashBySessionRef.current.get(sessionId) ?? null)
        : (projectHashBySessionRef.current.get(sessionId) ?? null);
  /** 正在飞行中的后端停止请求（按会话索引），供紧随其后的发送/编辑/截断/删除操作顺序等待，杜绝 Stop 与后续动作竞态。 */
  const stopInFlightPromiseRef = useRef<Map<string, Promise<StopTurnOutcome>>>(new Map());
  /** Last freshness signature we already parsed. Unchanged files are not read. */
  const freshnessSigRef = useRef('');
  /** Snapshot of a finished transcript. Ignore a leftover `state.running=true`
   * in the same reconnect replay so a completed session does not steal the
   * sidebar spinner or arm the stop button. */
  const liveIdleSnapshotRef = useRef(false);
  /** User echo held because it repeated the previous prompt during an idle
   *  snapshot. Released only when a delta is not already painted, so a
   *  finished turn's thinking replay cannot open a second bubble. */
  const heldDuplicateUserRef = useRef<string | null>(null);
  /** Once an idle-snapshot delta is recognized as more of the current
   *  assistant, a later token must not be treated as the next turn. */
  const replayBoundToAssistantRef = useRef(false);
  // 是否已为「当前会话」上报过乐观侧栏条目。每次切换/新建会话时复位，
  // 避免同一会话第二条消息（尤其 sync 路径本地不落消息）重复上报、改写标题。
  const optimisticFiredRef = useRef(false);
  // Sync path: text of a message THIS tab just optimistically appended (so the
  // view leaves the "new conversation" landing page instantly instead of waiting
  // for the server `user` echo, which only arrives after VL preprocessing). The
  // matching self-echo is deduped in the `user` case so we don't render it twice.
  // Turns are serialized (hub `turn_active`), so the next `user` echo after a send
  // is this tab's own; a peer's message (different text, or after the ref clears)
  // still appends normally.
  const pendingSelfEchoRef = useRef<Array<{ id: string; text: string }>>([]);
  // Artifact (code block) streaming: the daemon's ArtifactDetector strips fenced
  // code blocks from TextDelta and emits them as artifact_start / content / end.
  // Stream the reconstructed fence incrementally so a mid-turn cancel still
  // keeps whatever code already arrived (buffering until artifact_end used to
  // swallow the whole block).
  const artifactOpenRef = useRef(false);
  const artifactFenceLenRef = useRef(3);
  const artifactOpenBySessionRef = useRef<Map<string, number>>(new Map());

  // 切会话前在绘制前同步重置模型选择，防止新建页先闪现上一个会话的模型。
  useLayoutEffect(() => {
    const prevLayoutId = prevLayoutSessionIdRef.current;
    prevLayoutSessionIdRef.current = sessionId;
    if (prevLayoutId === sessionId) return;
    // `session_assigned` already bound `activeIdRef` to a brand-new turn; keep
    // the model that turn was sent with instead of resetting to default.
    if (sessionId !== null && activeIdRef.current === sessionId) {
      providerOwnerSessionIdRef.current = sessionId;
      return;
    }
    if (prevLayoutId && providerOwnerSessionIdRef.current === prevLayoutId && providerRef.current) {
      providerCacheRef.current.set(prevLayoutId, providerRef.current);
    }
    providerOwnerSessionIdRef.current = sessionId;
    providerResetInLayoutRef.current = true;
    if (sessionId === null) {
      providerCacheRef.current.delete(NEW_SESSION_PROVIDER_KEY);
      setProvider(defaultProviderName());
      providerPinnedRef.current = false;
      return;
    }
    const cachedProvider = providerCacheRef.current.get(sessionId);
    if (cachedProvider) {
      setProvider(cachedProvider);
      providerPinnedRef.current = true;
      return;
    }
    const preferred = activeSession?.id === sessionId ? activeSession.preferred_model : null;
    if (preferred) {
      setProvider(preferred);
      providerCacheRef.current.set(sessionId, preferred);
      providerPinnedRef.current = true;
      return;
    }
    setProvider(defaultProviderName());
    providerPinnedRef.current = false;
  }, [sessionId, projectHash, cwd]);

  // 切换/恢复会话时重置画布并加载历史。依赖 project_hash：刷新后 sessionId 先于
  // 元数据就绪，此时只显示提示；待 App 从会话列表回填 project_hash，本 effect 因
  // 依赖变化重跑，再真正拉取历史。
  useEffect(() => {
    const previousDraftScope = composerDraftScopeRef.current;
    const newDraftScopeChanged = sessionId === null &&
      getComposerDraftKey(null, previousDraftScope) !== getComposerDraftKey(null, composerDraftScope);
    composerDraftScopeRef.current = composerDraftScope;
    // 会话 id 变化或新建页项目变化才重置画布。本 Chat 自建会话首条消息完成后
    // sessionId 变成自己的 id（activeIdRef 已同步），不重置，以免清空刚看到的对话。
    if (sessionId !== activeIdRef.current || newDraftScopeChanged) {
      blockQueueDrainRef.current = true;
      const prevId = activeIdRef.current;
      const providerResetInLayout = providerResetInLayoutRef.current;
      providerResetInLayoutRef.current = false;
      if (!isFirstMountRef.current) {
        saveComposerDraft(prevId, {
          text: inputRef.current,
          references: hashReferencesRef.current,
          images: pendingImageData(pendingAttachRef.current),
        }, previousDraftScope);
      } else {
        isFirstMountRef.current = false;
      }
      if (prevId && provider && providerOwnerSessionIdRef.current === prevId) {
        providerCacheRef.current.set(prevId, provider);
      }
      if (prevId && !globalModeRef.current) {
        modeCacheRef.current.set(prevId, modeState.confirmedMode);
      }
      if (pendingSteersRef.current.length > 0 && prevId) {
        pendingSteersBySessionRef.current.set(prevId, [...pendingSteersRef.current]);
      }
      if (prevId) {
        stashSessionQueued(queuedBySessionRef.current, prevId, queuedRef.current);
      }
      if (prevId) {
        if (turnOutlineRef.current.length > 0) {
          turnOutlineBySessionRef.current.set(prevId, turnOutlineRef.current);
        } else {
          turnOutlineBySessionRef.current.delete(prevId);
        }
        historyOffsetBySessionRef.current.set(prevId, historyOffsetRef.current);
        historyTotalBySessionRef.current.set(prevId, historyTotalRef.current);
        const prevHasOlder = historyOffsetRef.current > 0 || hasOlder;
        hasOlderBySessionRef.current.set(prevId, prevHasOlder);
      }
      // 离开当前会话前先刷出 rAF 缓冲文本，再读取 `messagesRef.current` 写入缓存，
      // 防止切走瞬间最后一批尚未绘制的流式文本被直接丢弃。
      if (textRafRef.current != null) {
        window.cancelAnimationFrame(textRafRef.current);
        textRafRef.current = null;
      }
      flushPendingText();
      pendingTextRef.current = [];
      pendingTextSessionIdRef.current = null;
      const detachedController = abortRef.current;
      // Prefer the ref: disk settlement writes it immediately, while React
      // state can still be the longer partial canvas from before the turn ended.
      const leavingMessages = messagesRef.current.length > 0 ? messagesRef.current : messages;
      const prevWasRunning = !!(prevId && (
        busyRef.current ||
        localTurnSessionsRef.current.has(prevId) ||
        backgroundRunningSessionsRef.current.has(prevId)
      ));
      if (
        prevId &&
        activeSession?.id === prevId &&
        activeSession.project_hash
      ) {
        projectHashBySessionRef.current.set(prevId, activeSession.project_hash);
      }
      if (prevId && leavingMessages.length > 0) {
        const sticky = activeTodosRef.current;
        const allDone = !!(sticky && sticky.length > 0 && sticky.every((t) => t.status === 'completed'));
        let cached: Message[];
        if (sticky && sticky.length > 0 && prevWasRunning) {
          // 回合还在跑：勾完也不归档，切回来画板还在。
          activeTodosBySessionRef.current.set(prevId, sticky);
          cached = detachUnfinishedTodoFromLatestAssistant(leavingMessages);
        } else if (allDone && sticky) {
          const doc = liveTodoDoc(prevId);
          cached = placeArchivedTodos(leavingMessages, sticky, doc?.revision ?? null);
          writeLiveTodo(prevId, null);
        } else if (sticky && sticky.length > 0) {
          activeTodosBySessionRef.current.set(prevId, sticky);
          cached = detachUnfinishedTodoFromLatestAssistant(leavingMessages);
        } else {
          activeTodosBySessionRef.current.delete(prevId);
          cached = detachUnfinishedTodoFromLatestAssistant(leavingMessages);
        }
        // Stamp the leaving session's live stopwatch into its cache ONLY when it
        // is already settled. Stamping elapsedMs onto an in-flight streaming
        // assistant row makes it look like a settled historical turn on return,
        // causing replayed prompts to append after it with a ghost Working row!
        if (turnStartedAtRef.current != null) {
          turnStartedAtBySessionRef.current.set(prevId, turnStartedAtRef.current);
          if (!prevWasRunning) {
            cached = stampLastAssistantElapsed(cached, Date.now() - turnStartedAtRef.current, undefined, { overwrite: true });
          }
        }
        // 折叠渲染时 leavingMessages 只是窗口：补回 L1 里更早的历史，绝不把全量缓存截断成窗口。
        messageCacheRef.current.set(prevId, unionOlderHistory(cached, messageCacheRef.current.get(prevId)));
      } else if (prevId) {
        if (turnStartedAtRef.current != null) {
          turnStartedAtBySessionRef.current.set(prevId, turnStartedAtRef.current);
        }
        const sticky = activeTodosRef.current;
        if (sticky && sticky.length > 0 && (prevWasRunning || sticky.some((t) => t.status !== 'completed'))) {
          activeTodosBySessionRef.current.set(prevId, sticky);
        }
      }

      // Invalidate in-flight /chat event handlers for the session we are leaving
      // (isCurrentChatStream checks generation). Do this BEFORE rebinding ids so
      // a late SSE chunk cannot paint into the destination session. Capture the
      // post-bump generation for async switch callbacks (A→B→A races).
      sessionGenerationRef.current += 1;
      freshnessSigRef.current = '';
      const switchGeneration = sessionGenerationRef.current;
      if (prevId && tokensRef.current) {
        saveTokenSnapshot(prevId, tokensAuthoritativeRef.current);
      }
      if (prevId && !activeTokenTurnsRef.current.has(prevId) && !cancelledTokenSessionsRef.current.has(prevId)) {
        // 切换会话是正常结束观察：只冻结当前值，不把半成品提升为取消恢复基线。
        completeTokenTurn(prevId);
      }
      tokenSaveGenerationRef.current = switchGeneration;
      resetTokenTelemetry();
      if (prevId && abortRef.current && activeStreamRequestIdRef.current) {
        localActiveStreamsBySessionRef.current.set(prevId, {
          abortController: abortRef.current,
          requestId: activeStreamRequestIdRef.current,
        });
      }
      if (prevId && pendingSelfEchoRef.current.length > 0) {
        pendingSelfEchoBySessionRef.current.set(prevId, [...pendingSelfEchoRef.current]);
      } else if (prevId) {
        pendingSelfEchoBySessionRef.current.delete(prevId);
      }
      // 切会话立刻清空旧会话的提问弹窗状态，防止 `onLiveReview` 瞬态把旧弹窗挂到新 sessionId 上。
      setUserInputReq(null);
      activeIdRef.current = sessionId;
      setContextBreakdown(sessionId ? (contextBreakdownCacheRef.current.get(sessionId) ?? null) : null);
      canvasReadySessionIdRef.current = null;
      if (sessionId) {
        preMountStreamBufferRef.current.set(sessionId, []);
      }
      const nextCompacting = sessionId ? compactingSessionsRef.current.has(sessionId) : false;
      const nextSleeping = sessionId ? sleepingSessionsRef.current.has(sessionId) : false;
      setIsCompacting(nextCompacting);
      setIsSleeping(nextSleeping);
      setCompactionStartedAt(
        nextCompacting && sessionId
          ? compactionStartedAtBySessionRef.current.get(sessionId) ?? null
          : null,
      );
      compactingRef.current = nextCompacting;
      isCompactingRef.current = nextCompacting;
      // 进入新建空白会话时清掉临时草稿模型缓存，确保每次新建都从最新全局默认起步。
      if (!providerResetInLayout) {
        if (sessionId === null && prevId !== null) {
          providerCacheRef.current.delete(NEW_SESSION_PROVIDER_KEY);
        }
        providerOwnerSessionIdRef.current = sessionId;
        restoreProviderForSession(
          sessionId,
          activeSession?.id === sessionId ? activeSession.preferred_model : null,
        );
      } else if (
        sessionId !== null &&
        !providerPinnedRef.current &&
        activeSession?.id === sessionId &&
        activeSession.preferred_model
      ) {
        restoreProviderForSession(sessionId, activeSession.preferred_model);
      }
      restoreSessionEffort(
        sessionId,
        activeSession?.id === sessionId
          ? { effort: activeSession.reasoning_effort, budget: activeSession.thinking_budget }
          : null,
      );
      // 全局开关开启时，所有会话共用同一个模式：不把临时全局值写进会话级缓存，
      // 避免关闭全局后误把全局值当成该会话自己的记忆模式。
      if (globalModeRef.current) {
        // Use the live ref: this effect can resolve after the async global-mode
        // fetch, while its captured modeState closure still says 'build'.
        const globalMode = nativeModeRef.current;
        setModeState(initModeState(globalMode));
      } else {
        restoreModeForSession(
          sessionId,
          activeSession?.id === sessionId ? (activeSession.approval_mode as ApprovalMode) : null,
        );
      }

      // 恢复当前项目新会话的输入框草稿
      const nextDraft = loadComposerDraft(sessionId, composerDraftScope);
      hashRequestRef.current++;
      setHashOpen(false);
      setHashProject(null);
      setHashLoading(false);
      setHashReferences(nextDraft?.references ?? []);
      setInput(nextDraft?.text ?? '');
      setPendingAttach(nextDraft?.images ? imagesToPending(nextDraft.images) : []);
      if (textareaRef.current) {
        // 切会话先折叠回单行；草稿文本在下一帧按新内容重新测量。
        collapseComposer(textareaRef.current);
        if (nextDraft?.text) {
          window.requestAnimationFrame(() => resizeComposer(textareaRef.current));
        }
      }

      // 恢复新会话的气泡编辑草稿
      const nextBubbleDraft = sessionId ? loadBubbleEditDraft(sessionId) : null;
      setBubbleEditDraft(nextBubbleDraft);
      setEditingSourceIndex(nextBubbleDraft?.sourceIndex ?? null);
      const stashedSteers = sessionId
        ? (pendingSteersBySessionRef.current.get(sessionId) || getStoredSteers(sessionId))
        : undefined;
      if (stashedSteers?.length && sessionId) {
        setPendingSteers(stashedSteers);
      } else {
        setPendingSteers([]);
      }
      setPreparingTools(
        sessionId ? (preparingToolsBySessionRef.current.get(sessionId) ?? []) : [],
      );
      loadedForRef.current = null;
      const openFence = sessionId ? artifactOpenBySessionRef.current.get(sessionId) : undefined;
      artifactOpenRef.current = openFence != null;
      artifactFenceLenRef.current = openFence || 3;
      if (!prevWasRunning && prevId) {
        sessionWatchersRef.current.get(prevId)?.abort();
        sessionWatchersRef.current.delete(prevId);
      }
      stopIdleWatch();
      optimisticFiredRef.current = false;
      const restoredActiveStream = sessionId ? localActiveStreamsBySessionRef.current.get(sessionId) : undefined;
      if (restoredActiveStream && !restoredActiveStream.abortController.signal.aborted) {
        abortRef.current = restoredActiveStream.abortController;
        activeStreamRequestIdRef.current = restoredActiveStream.requestId;
      } else {
        abortRef.current = null;
        activeStreamRequestIdRef.current = null;
        if (sessionId) localActiveStreamsBySessionRef.current.delete(sessionId);
      }
      pendingSelfEchoRef.current = sessionId
        ? (pendingSelfEchoBySessionRef.current.get(sessionId) ?? [])
        : [];
      // An existing session stays send-locked until `/chat/active` proves it
      // has no detached operation. Its canonical id is already a safe stop
      // alias, including while the discovery request is pending or unavailable.
      requestIdRef.current = sessionId;
      transitionChatRecovery({ type: 'session_switch', hasSession: sessionId !== null });
      // 离开会话时，不再粗暴 abort 正在运行中的后台会话读者流！
      // 后台流在存活状态下继续接收事件并通过 applyEventToSessionCache 实时同步进缓存，
      // 彻底消除切回会话时正文丢失、状态断层的顽疾。
      // （仅在用户主动点击「停止」按钮时才显式 abort）
      if (prevWasRunning && prevId) {
        backgroundRunningSessionsRef.current.add(prevId);
        onTurnRunningChange?.(prevId, true);
        ensureBackgroundFinishWatch();
      }
      const cached = sessionId ? messageCacheRef.current.get(sessionId) : undefined;
      const destRunning = !!(
        sessionId &&
        (backgroundRunningSessionsRef.current.has(sessionId) ||
          localTurnSessionsRef.current.has(sessionId))
      );
      const destElapsed = destRunning
        ? [...(cached ?? [])].reverse().find((m) => m.role === 'assistant')?.elapsedMs
        : undefined;
      liveLifecycleRef.current = destRunning
        ? { running: true, terminalConsumed: false }
        : createLiveLifecycleState();
      finishTurnClock({ stamp: false });
      if (destRunning) {
        const sessionStarted = sessionId ? turnStartedAtBySessionRef.current.get(sessionId) : undefined;
        // Fallback to the root user message's send timestamp (penetrating steers) if stashed clock is absent
        const lastUserTs = rootTurnUserTs(cached ?? [], (cached ?? []).length);
        const started = sessionStarted ?? lastUserTs ?? resumeTurnStartedAt(Date.now(), destElapsed);
        if (sessionId) {
          turnStartedAtBySessionRef.current.set(sessionId, started);
        }
        turnStartedAtRef.current = started;
        setTurnStartedAt(started);
        setTurnTimerPause(
          sessionId
            ? (turnPauseBySessionRef.current.get(sessionId) ?? emptyTurnTimerPause())
            : emptyTurnTimerPause(),
        );
        busyRef.current = true;
        setBusy(true);
      } else {
        // Do NOT eagerly delete turnStartedAtBySessionRef here if the session might still be active
        // or reconnecting via detached watch; only reset when truly idle or terminal
        busyRef.current = false;
        setBusy(false);
      }
      // 恢复该会话暂存的排队消息（含等待当前步骤完成的转向卡片）。
      // 关键防线：只有内容已经正式作为用户提问出现在历史中的卡片（已落盘/已渲染），才需要剔除；
      // 尚在内核缓冲区排队等待当前步骤完成的转向卡片（kind === 'steer'），必须屹立不倒，继续展示「转向已排队」和取消按钮！
      const allKnown = [
        ...messagesRef.current,
        ...(sessionId ? (messageCacheRef.current.get(sessionId) ?? []) : []),
      ];
      // Identity first; steer cards additionally fall back to exact text/image
      // because a reconnect may lose the client-id ↔ kernel-id mapping.
      const queuedItemOnCanvas = (item: QueuedMessage) => queuedCardOnCanvas(allKnown, item, sessionId);

      const stashedQueued = restoreSessionQueued(queuedBySessionRef.current, sessionId).filter(
        (item) => !queuedItemOnCanvas(item),
      );
      setQueuedLocal(stashedQueued);
      // 异步与后端同步队列（跨设备/换手机打开该会话时无缝同步恢复）。
      // 后端是“哪些卡片真的会被发送”的权威：本地存储里已被对端消费的旧卡片
      // 必须在这里被剔除，否则刷新/冷启动会把已转向成功的卡片复活并再发一次。
      if (sessionId) {
        const queueSid = sessionId;
        const queueGeneration = sessionGenerationRef.current;
        void getChatQueue(queueSid).then((snapshot) => {
          if (
            activeIdRef.current !== queueSid ||
            sessionGenerationRef.current !== queueGeneration
          ) {
            return;
          }
          const known = queueRevisionBySessionRef.current.get(queueSid) ?? 0;
          if (!shouldApplyRevision(known, snapshot.revision)) return;
          queueRevisionBySessionRef.current.set(queueSid, snapshot.revision);
          applyServerQueue(queueSid, snapshot.items, { hydration: true });
        });
      }
      setUserInputReq(null);
      onPermissionResolved?.(null);
      applySessionStickyTodos(
        sessionId,
        sessionId ? activeTodosBySessionRef.current.get(sessionId) ?? null : null,
      );
      timelineFollow.reset();
      // 切回会话一律回到默认折叠尾窗（对齐后端 tail=N 的轮次边界）：
      // L1/L2 仍保留全量画布，只把最近一窗送进渲染，避免每次切回重画整张 DOM。
      const cachedWindow = cached && cached.length > 0
        ? foldCachedCanvasForRender(
            sessionId || '',
            cached,
            sessionId ? turnOutlineBySessionRef.current.get(sessionId) : undefined,
          )
        : null;
      if (cached && cachedWindow) {
        const cleanCached = cached;
        if (sessionId) messageCacheRef.current.set(sessionId, cleanCached);

        messagesRef.current = cachedWindow.rows;
        setMessages({ type: 'replace', rows: cachedWindow.rows });
        canvasReadySessionIdRef.current = sessionId;
        flushPreMountStreamBuffer(sessionId);
        pinTimelineToBottom();
      } else {
        // 新建会话（sessionId === null）时，上一个会话的回合可能还在跑：
        // 此时画布上就是那一轮的乐观提问 + Working。旧实现用 sessionId 判活跃，
        // sessionId 为 null 时恒为 false → 直接清屏，把正在跑的画布抹成空白，
        // 看起来就是“老会话记录被清空，只剩用户气泡和 Working”。
        // 活跃判定必须看**来源会话**（prevId），不是看即将进入的新会话。
        const sourceSid = prevId ?? sessionId;
        const sourceActive = !!(
          sourceSid &&
          (localTurnSessionsRef.current.has(sourceSid) ||
            backgroundRunningSessionsRef.current.has(sourceSid))
        );
        if (shouldClearCanvasOnSwitch({
          targetSessionId: sessionId,
          sourceSessionId: sourceSid,
          canvasLen: messagesRef.current.length,
          sourceActive,
        })) {
          messagesRef.current = [];
          setMessages({ type: 'replace', rows: [] });
          atBottomRef.current = true;
          setShowJumpBtn(false);
          const el = scrollRef.current;
          if (el) el.scrollTop = 0;
        }
        canvasReadySessionIdRef.current = sessionId;
        flushPreMountStreamBuffer(sessionId);
      }

      cancelTurnNavScroll();
      setTurnNavQuery('');
      setActiveTurnId(null);
      turnNavPinUntilRef.current = 0;
      const cachedOffset = cachedWindow
        ? cachedWindow.offset
        : sessionId ? (historyOffsetBySessionRef.current.get(sessionId) ?? 0) : 0;
      const cachedTotal = sessionId ? (historyTotalBySessionRef.current.get(sessionId) ?? 0) : 0;
      const cachedOutline = sessionId ? turnOutlineBySessionRef.current.get(sessionId) : undefined;
      const firstTurnIdx = cachedOutline?.[0]?.index ?? 0;
      const cachedHasOlder = cachedWindow
        ? cachedWindow.hasOlder
        : sessionId
          ? hasOlderVisibleMessages({
              offset: cachedOffset,
              firstTurnIndex: firstTurnIdx,
              canvasHasFirstTurn: cached?.some((m) => typeof m.sourceIndex === 'number' && m.sourceIndex <= firstTurnIdx),
              // 身份优先：优先用画布首行的 seq 对账，而不是缓存里粘着的 hasOlder。
              oldestSeq: cached?.[0]?.seq,
            })
          : false;
      setHasOlder(cachedHasOlder);
      setLoadingOlder(false);
      historyOffsetRef.current = cachedOffset;
      historyTotalRef.current = cachedTotal;
      if (sessionId && cachedWindow) {
        // 折叠后游标必须指向渲染窗口头部，否则「加载更早」入口与分页对齐会错位。
        historyOffsetBySessionRef.current.set(sessionId, cachedOffset);
        hasOlderBySessionRef.current.set(sessionId, cachedHasOlder);
      }
      pendingJumpIdRef.current = null;
      const nextOutline = fullerOutline(
        cachedOutline,
        sessionId ? turnOutlineBySessionRef.current.get(sessionId) : undefined,
      );
      setTurnOutline(nextOutline);
      if (sessionId && nextOutline.length > 0) {
        turnOutlineBySessionRef.current.set(sessionId, nextOutline);
      }

      // bot review P2: 切换会话时重置搜索状态与图片灯箱,避免残留关键词或上一会话隐藏预览串台。
      setSearch('');
      setMatchIdx(0);
      setGlobalPreviewImage(null);
      setPreviewGallery([]);
      setHistoryHint(null);
      setPersistenceWarning(null);
      applySessionTokens(sessionId, cached && cached.length > 0 ? cached : []);
      // 切到有内容的历史会话才进「加载中」抑制落地页。新建/draft（message_count=0）
      // 以及元数据尚未对齐的 id 必须保持落地，否则会闪一下空聊天框再跳回落地页。
      setLoading(
        sessionId != null &&
          !cached &&
          !stayOnNewSessionLanding({ sessionId, activeSession }),
      );
    }

    if (!sessionId) {
      requestIdRef.current = null;
      return;
    }
    // 已为该会话加载过历史（或它是本 Chat 自建会话）→ 不重复加载、不覆盖。
    if (loadedForRef.current === sessionId) return;

    // ── 架构核心改进：会话来回切换（Warm Switch）属于内存热切换，绝不算冷启动！──
    // 只要当前会话在内存缓存中已有数据，0ms 瞬间恢复画布，完全不需要等待 project_hash 或向后台发网络请求（getSession），
    // 极大减轻后台与磁盘 I/O 压力，消除切会话时的多余闪烁与重绘，彻底拔除老架构将内存缓存阻塞在 projectHash 门禁后的隐患！
    const cached = messageCacheRef.current.get(sessionId);
    if (cached && cached.length > 0) {
      loadedForRef.current = sessionId;
      const effectiveHash =
        (activeSession?.id === sessionId ? activeSession.project_hash : undefined) ||
        projectHashBySessionRef.current.get(sessionId) ||
        '';
      if (effectiveHash) projectHashBySessionRef.current.set(sessionId, effectiveHash);

      setLoading(false);
      // 热切回以内存为唯一真相源，但缓存里可能残留历史清理前的重复节点；
      // 上屏前清洗并回写，保证下一轮终态对账基于干净画布拼接（重复不会累积）。
      const cleanCached = cached;
      messageCacheRef.current.set(sessionId, cleanCached);

      const cachedTurns = turnOutlineBySessionRef.current.get(sessionId);
      if (cachedTurns && cachedTurns.length > 0) {
        setTurnOutline(cachedTurns);
      }
      // 切回一律恢复默认折叠尾窗：全量画布留在 L1，只把最近一窗（对齐后端
      // tail=N 轮次边界）送进渲染；向上展开由 loadOlderMessages 从缓存切片补齐。
      const cachedWindow = foldCachedCanvasForRender(sessionId, cleanCached, cachedTurns);

      messagesRef.current = cachedWindow.rows;
      setMessages({ type: 'replace', rows: cachedWindow.rows });
      canvasReadySessionIdRef.current = sessionId;
      flushPreMountStreamBuffer(sessionId);
      if (scrollRef.current) {
        scrollRef.current.scrollTop = scrollRef.current.scrollHeight;
      }
      timelineFollow.jump();

      const savedOffset = cachedWindow.offset;
      const savedTotal = historyTotalBySessionRef.current.get(sessionId) ?? 0;
      const savedHasOlder =
        cachedWindow.hasOlder ||
        (hasOlderBySessionRef.current.get(sessionId) === true) ||
        (activeSession?.id === sessionId && (activeSession.message_count ?? 0) > cleanCached.length);
      historyOffsetRef.current = savedOffset;
      historyTotalRef.current = savedTotal;
      setHasOlder(savedHasOlder);
      // Keep the per-session cursor/flag in sync with the trimmed canvas; the
      // old code left the full-history offset (often 0) here, so the next warm
      // switch thought everything was loaded and never offered "load earlier".
      historyOffsetBySessionRef.current.set(sessionId, savedOffset);
      hasOlderBySessionRef.current.set(sessionId, savedHasOlder);
      const cachedProv =
        providerCacheRef.current.get(sessionId) ||
        (activeSession?.id === sessionId ? activeSession.preferred_model : null);
      if (cachedProv) {
        setProvider(cachedProv);
        providerPinnedRef.current = true;
      }
      const cachedMode =
        modeCacheRef.current.get(sessionId) ||
        (activeSession?.id === sessionId ? (activeSession.approval_mode as ApprovalMode) : null);
      if (globalModeRef.current) {
        // 全局开关开启：所有会话共用同一模式，忽略会话级残留。
        // 读 live ref，不能读 effect 捕获的旧 modeState。
        setModeState(initModeState(nativeModeRef.current));
      } else if (cachedMode) {
        nativeModeRef.current = cachedMode;
        setModeState(initModeState(cachedMode));
      } else {
        getApprovalMode(sessionId)
          .then((current) => {
            if (activeIdRef.current === sessionId) {
              modeCacheRef.current.set(sessionId, current);
              nativeModeRef.current = current;
              setModeState(initModeState(current));
            }
          })
          .catch(() => {});
      }
      const localLifecycle = resolveSessionLifecycle({
        serverActive: false,
        localTurn: localTurnSessionsRef.current.has(sessionId),
        backgroundTurn: backgroundRunningSessionsRef.current.has(sessionId),
      });
      const enterRunningSession = () => {
        setBusyAndClock(true);
        busyRef.current = true;
        requestIdRef.current = sessionId;
        backgroundRunningSessionsRef.current.add(sessionId);
        startDetachedHistoryPoll(effectiveHash, sessionId, sessionGenerationRef.current);
        const cachedTodos = activeTodosBySessionRef.current.get(sessionId);
        applySessionStickyTodos(sessionId, cachedTodos ?? null);
      };
      const enterIdleSession = () => {
        setBusyAndClock(false);
        busyRef.current = false;
        // 关键根因修复：切入空闲会话时，保留本会话内存中的未完成清单与画板，并静默拉取磁盘最新消息！
        const cachedTodos = activeTodosBySessionRef.current.get(sessionId);
        applySessionStickyTodos(sessionId, cachedTodos ?? null);
        if (effectiveHash) {
          void syncSessionCacheFromDisk(effectiveHash, sessionId);
        }
        startIdleWatch(effectiveHash, sessionId, sessionGenerationRef.current);
      };
      if (localLifecycle.phase === 'live') {
        enterRunningSession();
      } else {
        // A stale IndexedDB canvas must not decide that the session is idle. A
        // new browser/tab has no local running refs, but the daemon may already
        // be streaming this turn; ask `/chat/active` before attaching standby.
        const checkSid = sessionId;
        const checkGen = sessionGenerationRef.current;
        void getActiveChatSessions()
          .then((actives) => {
            if (activeIdRef.current !== checkSid || sessionGenerationRef.current !== checkGen) return;
            const lifecycle = resolveSessionLifecycle({
              serverActive: actives.includes(checkSid),
            });
            if (lifecycle.phase === 'live') enterRunningSession();
            else enterIdleSession();
          })
          .catch(() => enterIdleSession());
      }
      return;
    }

    const projectHash = activeSession?.project_hash;
    const hideLoadChrome = stayOnNewSessionLanding({ sessionId, activeSession });
    if (hideLoadChrome) {
      setHistoryHint(null);
      setLoading(false);
    }
    if (!projectHash || !activeSession || activeSession.id !== sessionId) {
      // 0ms 离线首屏加速：在 projectHash / activeSession 尚在远程解析期间，优先按 sessionId
      // 从本地 IndexedDB 0ms 秒出历史画布，彻底拔除等待网络解析导致的前置空白！
      if (!hideLoadChrome && sessionId && !messageCacheRef.current.has(sessionId)) {
        const earlySid = sessionId;
        const earlyGen = sessionGenerationRef.current;
        void getSessionCache('', earlySid).then((idb) => {
          if (
            idb &&
            idb.messages.length > 0 &&
            activeIdRef.current === earlySid &&
            sessionGenerationRef.current === earlyGen
          ) {
            if (!messageCacheRef.current.has(earlySid)) {
              const clean = idb.messages;
              messageCacheRef.current.set(earlySid, clean);
              const earlyOutline = idb.turns && idb.turns.length > 0
                ? fullerOutline(idb.turns, turnOutlineBySessionRef.current.get(earlySid))
                : (turnOutlineBySessionRef.current.get(earlySid) ?? []);
              // L2 里存的是全量画布：首屏同样只渲染默认折叠尾窗（对齐后端 tail=N）。
              const earlyWindow = foldCachedCanvasForRender(earlySid, clean, earlyOutline);
              messagesRef.current = earlyWindow.rows;
              setMessages({ type: 'replace', rows: earlyWindow.rows });
              setLoading(false);
              noteCacheRevision(earlySid, idb.revision);
              if (idb.projectHash) {
                projectHashBySessionRef.current.set(earlySid, idb.projectHash);
              }
              if (earlyOutline.length > 0) {
                turnOutlineBySessionRef.current.set(earlySid, earlyOutline);
                setTurnOutline(earlyOutline);
              }
              historyOffsetRef.current = earlyWindow.offset;
              historyTotalRef.current = idb.historyTotal ?? clean.length;
              setHasOlder(earlyWindow.hasOlder);
              historyOffsetBySessionRef.current.set(earlySid, earlyWindow.offset);
              historyTotalBySessionRef.current.set(earlySid, idb.historyTotal ?? clean.length);
              hasOlderBySessionRef.current.set(earlySid, earlyWindow.hasOlder);
              if (scrollRef.current) {
                scrollRef.current.scrollTop = scrollRef.current.scrollHeight;
              }
              timelineFollow.jump();
            }
          }
        });
      }
      return;
    }

    // 标记已为该会话发起加载，避免并发/重复。
    loadedForRef.current = sessionId;
    if (projectHash) projectHashBySessionRef.current.set(sessionId, projectHash);

    // ── 冷启动优化：优先从 IndexedDB 异步直出首屏（1~3ms），杜绝白屏与加载中等待 ──
    const loadId = sessionId;
    const loadGeneration = sessionGenerationRef.current;
    if (!hideLoadChrome) {
      getSessionCache(projectHash, loadId).then((idb) => {
        const cursorSeq = readStreamCursor(loadId)?.seq;
        const cacheSeqBehind =
          typeof idb?.lastSeq === 'number' &&
          typeof cursorSeq === 'number' &&
          idb.lastSeq < cursorSeq;
        if (idb && !cacheSeqBehind && idb.messages.length > 0 && activeIdRef.current === loadId && sessionGenerationRef.current === loadGeneration) {
          const cachedTurns = stripUnbackedProvisionalTurns(idb.turns, idb.messages) ?? [];
          const idbOutline = cachedTurns.length > 0
            ? fullerOutline(cachedTurns, turnOutlineBySessionRef.current.get(loadId))
            : (turnOutlineBySessionRef.current.get(loadId) ?? []);
          // L2 保存的是全量画布：首屏同样只渲染默认折叠尾窗（对齐后端 tail=N）。
          const idbWindow = foldCachedCanvasForRender(loadId, idb.messages, idbOutline);
          if (!messageCacheRef.current.has(loadId)) {
            const cleanIdbMessages = idb.messages;
            messageCacheRef.current.set(loadId, cleanIdbMessages);
            messagesRef.current = idbWindow.rows;
            setMessages({ type: 'replace', rows: idbWindow.rows });
            setLoading(false);
            noteCacheRevision(loadId, idb.revision);
            if (scrollRef.current) {
              scrollRef.current.scrollTop = scrollRef.current.scrollHeight;
            }
            timelineFollow.jump();
          }
          if (cachedTurns.length > 0) {
            const nextOutline = idbOutline;
            turnOutlineRef.current = nextOutline;
            turnOutlineBySessionRef.current.set(loadId, nextOutline);
            setTurnOutline(nextOutline);
          }
          if (idb.historyOffset !== undefined || idbWindow.folded) {
            const diskTotal = idb.historyTotal ?? (idb.messages.length + (idb.historyOffset ?? 0));
            historyOffsetRef.current = idbWindow.offset;
            historyTotalRef.current = diskTotal;
            setHasOlder(idbWindow.hasOlder);
            historyOffsetBySessionRef.current.set(loadId, idbWindow.offset);
            historyTotalBySessionRef.current.set(loadId, diskTotal);
            hasOlderBySessionRef.current.set(loadId, idbWindow.hasOlder);
          }
          // 缓存里的待办只能做「服务端快照尚未到达」的首屏垫底。
          // 关键：绝不能把 cachedTodoRevision 写进 todoStampBySessionRef —— 那个 map
          // 是**服务端快照**的仲裁水位。旧 daemon/旧缓存的高 revision 一旦占位，服务端
          // 重启后（或关闭板后）的权威空快照 revision 更低，会被永久拒绝，旧清单就复活了。
          const hasAuthoritativeTodoSnapshot =
            todoStampBySessionRef.current.has(loadId) ||
            todoLiveBySessionRef.current.has(loadId);
          if (!hasAuthoritativeTodoSnapshot) {
            if (idb.todos && idb.todos.length > 0 && idb.todos.some((t: any) => t.status !== 'completed')) {
              applySessionStickyTodos(loadId, idb.todos);
            } else {
              applySessionStickyTodos(loadId, null);
            }
          }
          // Queue state is hydrated from localStorage and then reconciled with
          // `/chat/queue`; the canvas cache can predate a steer state transition.
          if (
            idb.approvalMode &&
            !globalModeRef.current &&
            !(activeSession?.id === loadId && activeSession.approval_mode)
          ) {
            modeCacheRef.current.set(loadId, idb.approvalMode as ApprovalMode);
            if (activeIdRef.current === loadId && !modeState.pendingMode) {
              nativeModeRef.current = idb.approvalMode as ApprovalMode;
              setModeState(initModeState(idb.approvalMode as ApprovalMode));
            }
          }
          if (idb.preferredModel) {
            providerCacheRef.current.set(loadId, idb.preferredModel);
            if (activeIdRef.current === loadId) {
              setProvider(idb.preferredModel);
              providerPinnedRef.current = true;
            }
          }
          if (idb.reasoningEffort !== undefined || idb.thinkingBudget !== undefined) {
            rememberSessionEffort(
              loadId,
              (idb.reasoningEffort as string | null) ?? null,
              (idb.thinkingBudget as number | null) ?? null,
            );
          }
          if (idb.tokenUsage) {
            if (idb.compacted) {
              // 压缩后的占用比磁盘里最后一条 assistant 的 usage 更新：先恢复快照，
              // applySessionTokens 的 compacted 守卫才会拒绝被压缩前的旧值覆盖。
              tokenUsageCacheRef.current.set(loadId, {
                tokens: idb.tokenUsage,
                cacheState: {
                  lastPrompt: idb.tokenUsage.prompt ?? 0,
                  providerReportsCache: false,
                },
                authoritative: false,
                compacted: true,
              });
            }
            applySessionTokens(loadId, idb.messages, idb.tokenUsage);
          }
        }
      });
      if (!messageCacheRef.current.has(loadId)) {
        setLoading(true);
      }
    }
    const todoEpochAtLoad = todoLiveEpoch(loadId);
    const loadAbort = typeof AbortController === 'function' ? new AbortController() : null;
    Promise.allSettled([
      pullSession({
        projectHash,
        sessionId: loadId,
        mode: 'snapshot',
        limit: HISTORY_PAGE,
        signal: loadAbort?.signal,
      }),
      getActiveChatSessions(),
      getChatRuntime(loadId),
    ])
      .then(([sessionResult, activeResult, runtimeResult]) => {
        // Generation also covers A -> B -> A; id equality alone is insufficient.
        if (
          loadAbort?.signal.aborted ||
          activeIdRef.current !== loadId ||
          sessionGenerationRef.current !== loadGeneration
        ) return;

        const hydratedRuntime = runtimeResult.status === 'fulfilled' ? runtimeResult.value : null;
        const knownRuntimeRevision = runtimeRevisionBySessionRef.current.get(loadId) ?? -1;
        const hydratedRevision = typeof hydratedRuntime?.revision === 'number'
          ? hydratedRuntime.revision
          : -1;
        if (hydratedRevision >= knownRuntimeRevision) {
          runtimeRevisionBySessionRef.current.set(loadId, hydratedRevision);
          if (typeof hydratedRuntime?.revision === 'number') {
            markRuntimeAuthoritative(loadId);
          }
        }
        const hydratedPhase = hydratedRuntime?.phase ?? hydratedRuntime?.status;
        if (hydratedPhase === 'compacting') {
          setSessionCompacting(
            loadId,
            true,
            hydratedRuntime?.phase_started_at ??
              hydratedRuntime?.compaction_started_at ??
              hydratedRuntime?.started_at ??
              undefined,
          );
          setSessionSleeping(loadId, false);
        } else if (hydratedPhase === 'sleeping') {
          setSessionCompacting(loadId, false);
          setSessionSleeping(loadId, true);
        } else if (
          hydratedRuntime &&
          hydratedRevision >= knownRuntimeRevision &&
          Object.prototype.hasOwnProperty.call(hydratedRuntime, 'phase') &&
          abortRef.current === null &&
          activeStreamRequestIdRef.current === null
        ) {
          // 同一/更高 revision 的权威快照明确表示“不在压缩/休眠”：清掉切会话后
          // 可能残留的本地阶段。更旧的快照（< known）不得覆盖刚点下的状态。
          setSessionCompacting(loadId, false);
          setSessionSleeping(loadId, false);
        }
        if (hydratedRuntime?.turn_id && serverRuntimeRunning(hydratedRuntime)) {
          noteTurnOperation(loadId, hydratedRuntime.turn_id);
        }

        let nextHint: string | null = null;
        let resumeClockFrom: number | undefined;
        const currentCached = messageCacheRef.current.get(loadId);
        const runtimeIsRunning = serverRuntimeRunning(hydratedRuntime);
        const serverActive =
          activeResult.status === 'fulfilled'
            ? activeResult.value.includes(loadId) || runtimeIsRunning
            : runtimeIsRunning ? true : null;
        if (serverActive === false) {
          localTurnSessionsRef.current.delete(loadId);
          backgroundRunningSessionsRef.current.delete(loadId);
          onTurnRunningChange?.(loadId, false);
        }
        if (sessionResult.status === 'fulfilled' && sessionResult.value && Array.isArray(sessionResult.value.messages)) {
          serverCapsRef.current = sessionResult.value.caps ?? [];
          // 能力协商：新 daemon 声明 `id` 后，前端关闭所有文本兜底。
          // 能力协商已收编为身份唯一，无需再写全局开关。
          const preferred = sessionResult.value.preferred_model;
          if (preferred) {
            setProvider(preferred);
            providerCacheRef.current.set(loadId, preferred);
            providerPinnedRef.current = true;
          } else {
            const cachedProv =
              providerCacheRef.current.get(loadId) ||
              (activeSession?.id === loadId ? activeSession.preferred_model : null);
            if (cachedProv) {
              setProvider(cachedProv);
              providerPinnedRef.current = true;
            } else {
              restoreProviderForSession(loadId);
            }
          }
          if (
            sessionResult.value.reasoning_effort !== undefined ||
            sessionResult.value.thinking_budget !== undefined
          ) {
            rememberSessionEffort(
              loadId,
              sessionResult.value.reasoning_effort ?? null,
              sessionResult.value.thinking_budget ?? null,
            );
          } else {
            // 服务端未配置单会话覆盖，清掉本地 IDB/内存残留锁，恢复跟随模型默认强度。
            effortCacheRef.current.delete(loadId);
            const syncHash = projectHashBySessionRef.current.get(loadId) || viewedProjectHashRef.current;
            if (syncHash) {
              updateSessionCacheMeta(syncHash, loadId, {
                reasoningEffort: undefined,
                thinkingBudget: undefined,
              });
            }
            if (activeIdRef.current === loadId) {
              setSessionEffort(undefined);
              setSessionBudget(undefined);
            }
          }
          // 无论当前会话是否处于实时推流（serverActive），服务端的全局元数据（大纲、总数、偏移）
          // 始终具有权威完整性，必须立刻更新！不能锁在 canvasEmpty / serverActive 门禁内部，
          // 否则异地冷启动接入运行中会话时大纲会丢失（退化为仅有推流的 3-5 条）且无法向上加载历史！
          const totalOnDisk = sessionResult.value.message_count ?? (sessionResult.value.messages.length + (sessionResult.value.offset ?? 0));
          const diskOffset = sessionResult.value.offset ?? 0;
          const cachedTotal = historyTotalBySessionRef.current.get(loadId) ?? 0;
          // A shrinking transcript means compaction renumbered the snapshot array.
          // Cached source indices are from the OLD array: merging them by index is
          // what produced "old question below later answers". Fall back to the
          // authoritative tail instead of mixing two coordinate systems.
          const cacheShrank = cachedTotal > 0 && totalOnDisk > 0 && totalOnDisk < cachedTotal;
          // A cache that ends before the disk tail leaves an unrendered hole when
          // spliced. On an idle session, prefer the authoritative tail instead.
          const cacheHasGap =
            !!currentCached &&
            currentCached.length > 0 &&
            !cachedHeadIsContiguous(currentCached, diskOffset);
          // The API always answers with the 48-row tail offset. If L2 already holds
          // earlier pages, keep its cursor; otherwise "load earlier" fetches rows
          // already on screen and silently adds nothing.
          const effectiveOffset = cacheShrank || cacheHasGap
            ? diskOffset
            : resolveHistoryOffset({
                cachedMessages: currentCached,
                cachedOffset: historyOffsetBySessionRef.current.get(loadId),
                diskOffset,
              });
          const firstTurnIdx = sessionResult.value.turns?.[0]?.index ?? 0;
          const diskHeadSeq = oldestDisplaySeq(sessionResult.value.messages ?? []);
          const effectiveOlderExists = computeEffectiveHasOlder({
            offset: effectiveOffset,
            firstTurnIndex: firstTurnIdx,
            oldestSeq: sessionResult.value.cursor?.oldest_seq ?? diskHeadSeq,
            firstTurnSeq: sessionResult.value.turns?.[0]?.seq,
            canvasHeadSeq: oldestDisplaySeq(currentCached ?? []),
            pageHeadSeq: diskHeadSeq,
            hasCanvasRows: (currentCached?.length ?? 0) > 0,
          });
          historyTotalRef.current = totalOnDisk;
          historyOffsetRef.current = effectiveOffset;
          setHasOlder(effectiveOlderExists);
          historyOffsetBySessionRef.current.set(loadId, effectiveOffset);
          historyTotalBySessionRef.current.set(loadId, totalOnDisk);
          hasOlderBySessionRef.current.set(loadId, effectiveOlderExists);
          const serverRevision = sessionResult.value.revision ?? 0;
          const cachedEntry = getMemorySession(projectHash, loadId);
          const cachedRevision =
            cacheRevisionBySessionRef.current.get(loadId) ?? cachedEntry?.revision;
          const cacheStale =
            typeof cachedRevision === 'number' && cachedRevision !== serverRevision;
          const cursorSeq = readStreamCursor(loadId)?.seq;
          // L1 内存画布 `currentCached` 与 `streamCursor` 同步逐帧推进；只有无 L1 缓存、
          // 仅凭 L2 快照恢复时才检查 `cachedEntry.lastSeq < cursorSeq`。
          const cacheSeqBehind =
            (!currentCached || currentCached.length === 0) &&
            typeof cachedEntry?.lastSeq === 'number' &&
            typeof cursorSeq === 'number' &&
            cachedEntry.lastSeq < cursorSeq;
          noteCacheRevision(loadId, serverRevision);

          if (sessionResult.value.turns && sessionResult.value.turns.length > 0) {
            // 服务端大纲来源是显示日志：显示日志要等 turn_complete 才落盘；
            // 运行中 API 会用 admitted user 临时补一条，但终态前后仍有短暂窗口。
            // 本地缓存的大纲是唯一不会晚到的那份，冷启动必须合并而不是替换。
            // 关键：若缓存已发生版本变异或因果断层，旧大纲不可信，直接采用服务端最新权威大纲！
            const mergedTurns = cacheStale || cacheShrank || cacheHasGap
              ? sessionResult.value.turns
              : mergeServerWithLocalOutline(
                  sessionResult.value.turns,
                  turnOutlineBySessionRef.current.get(loadId) ?? [],
                );
            turnOutlineRef.current = mergedTurns;
            setTurnOutline(mergedTurns);
            turnOutlineBySessionRef.current.set(loadId, mergedTurns);
          }

          // Live reconnect restores from the /live snapshot. Disk history can
          // race that snapshot (stale, missing in-flight turns) and must not
          // overlay a canvas that already has turns. If the live projection is
          // empty (view-only hub snapshot) the canvas is also empty — then disk
          // is the recovery path after switching away and back.
          // When serverActive === false, the turn finished while away; disk history
          // is authoritative and must replace any stale in-flight cache.
          const canvasEmpty =
            messagesRef.current.length === 0 &&
            !(currentCached && currentCached.length > 0);
          {
            const loaded = sessionMessagesToDisplay(
              sessionResult.value.messages,
              diskOffset,
              sessionResult.value.pinned_user_index,
              { running: serverActive === true },
            );
            const canUseCache =
              !cacheShrank && !cacheHasGap && !cacheStale && !cacheSeqBehind && !!currentCached && currentCached.length > 0;
            let displayMessages: Message[] = canUseCache ? currentCached! : loaded;

            if (canUseCache) {
              // 缓存分支里 displayMessages 是全量合并后的画布；渲染层只上默认折叠尾窗，
              // 全量仍留在 L1/L2，向上展开从缓存切片补齐。
              const applyRenderWindow = (full: Message[]) => {
                const renderWindow = foldCachedCanvasForRender(
                  loadId,
                  full,
                  turnOutlineBySessionRef.current.get(loadId),
                );
                messagesRef.current = renderWindow.rows;
                setMessages({ type: 'replace', rows: renderWindow.rows });
                historyOffsetRef.current = renderWindow.offset;
                setHasOlder(renderWindow.hasOlder);
                historyOffsetBySessionRef.current.set(loadId, renderWindow.offset);
                hasOlderBySessionRef.current.set(loadId, renderWindow.hasOlder);
              };
              // A finished session's disk tail is authoritative. ALWAYS splice it
              // into the cached head when the server says idle: the cache may be
              // a complete answer from an earlier visit, yet miss every turn that
              // landed afterwards. Only checking `lastAssistantHasAnswer` left the
              // canvas stuck on the old 48-row window after a refresh.
              if (serverActive === false) {
                // 磁盘尾部是结算后的权威，但「磁盘还没落盘的最后一问」只存在于画布缓存里：
                // 刚发出的提问、刚被内核 fold 的中途转向（它要等回合终态才写进 display 日志）、
                // 以及新一轮 loop 已流出的正文。`mergeAuthoritativeTail` 在磁盘未覆盖尾部时
                // 不会先 splice，避免当前提问被窗口判断丢掉、只剩上一轮和孤立回答。
                const rescued = mergeAuthoritativeTail(loaded, currentCached!, diskOffset);
                displayMessages = rescued;
                messageCacheRef.current.set(loadId, displayMessages);
                applyRenderWindow(displayMessages);
              } else {
                // 运行中：缓存可能停在很久以前（离开期间 B 又跑完了多个回合，其中还包括
                // 限流/断链等异常后的重试）。此时绝不能“只用缓存”—— 磁盘尾部必须增量并入，
                // 否则回来后只剩当前正在渲染的尾巴，中间整段消失。
                // 缓存里未落盘的当前回合行由 `mergeAuthoritativeTail` 以 overlay tail 保留。
                displayMessages = mergeAuthoritativeTail(loaded, currentCached!, diskOffset);
                messageCacheRef.current.set(loadId, displayMessages);
                applyRenderWindow(displayMessages);
                // Never resurrect a stream cursor from L2: it belongs to a previous
                // page document and may sit ahead of a partially flushed canvas.
                // A new document must replay from the server and dedupe by identity;
                // restoring the cached high-water mark skipped already-rendered SSE
                // text on fast refreshes.
                if (atBottomRef.current) {
                  timelineFollow.jump();
                }
              }
              // 懒补页：首次加载只保证当前窗口与已展开内容的完整性，
              // 跨回合的因果缺口留给用户动作（点大纲 / 点向上展开）时补，
              // 避免弱网下首屏多拉几十 KB。
              canvasReadySessionIdRef.current = loadId;
              flushPreMountStreamBuffer(loadId);
              if (projectHash && findCausalGap(displayMessages, 24)) {
                scheduleGapBackfill(projectHash, loadId);
              }
            } else if (loaded.length > 0) {
              // 未采用本地缓存（冷启动或存在因果断层 `cacheHasGap` / `cacheShrank` / `cacheStale`）：
              // 画布已重置为磁盘快照 `loaded`，旧的流空间游标不再对应当前画布，必须清除，
              // 让 `/chat/watch` 用完整快照按画布身份幂等补齐在途工具，杜绝跳过在途 `ToolCallStarted` 产生无参空工具！
              clearStreamCursor(loadId);
              displayMessages = loaded;
              messagesRef.current = displayMessages;
              messageCacheRef.current.set(loadId, displayMessages);
              setMessages({ type: 'replace', rows: displayMessages });
              canvasReadySessionIdRef.current = loadId;
              flushPreMountStreamBuffer(loadId);
              pinTimelineToBottom();
            } else {
              clearStreamCursor(loadId);
              canvasReadySessionIdRef.current = loadId;
              flushPreMountStreamBuffer(loadId);
            }
            // Persist the FULL rendered window, never just the 48-row tail we
            // happened to fetch. Saving `loaded` here truncated the L2 cache on
            // every refresh; the next cold start then had only 48 rows left.
            if (displayMessages.length > 0) {
              pruneDeliveredQueuedCards(loadId, displayMessages);
              commitCanvasCache(projectHash, loadId, {
                messages: displayMessages,
                todos: sessionResult.value.todos,
                todoRevision: sessionResult.value.todos_revision ?? 0,
                turns: turnOutlineBySessionRef.current.get(loadId) ?? sessionResult.value.turns,
                tokenUsage: sessionResult.value.token_usage,
                historyOffset: historyOffsetRef.current,
                historyTotal: totalOnDisk,
                revision: sessionResult.value.revision,
              });
            }
            // 服务端 board 是清单唯一真值：整表覆盖（空表 = 权威清空）。
            // 运行中也不能用“本地已有清单”挡住权威 —— 那正是断网重连后停在旧计划的原因。
            const turnStillRunning =
              serverActive === true ||
              localTurnSessionsRef.current.has(loadId) ||
              backgroundRunningSessionsRef.current.has(loadId);
            applyAuthoritativeTodos(
              loadId,
              sessionResult.value.todos,
              todoEpochAtLoad,
              sessionResult.value.todos_revision,
              sessionResult.value.daemon_instance_id,
            );
            if (!turnStillRunning) {
              // 运行中决不能提前将 displayMessages 里的在途 todo 调用塞进 seedAppliedTodoIds，
              // 否则 /chat/watch 随后的实时重放会被当成已消费跳过，导致面板卡在初始 0/N 状态！
              seedAppliedTodoIds(loadId, todoCallIdsFromMessages(displayMessages));
            }
            applySessionTokens(loadId, displayMessages, sessionResult.value.token_usage ?? undefined);
            resumeClockFrom = rootTurnUserTs(displayMessages, displayMessages.length);
          }
          const origin = sessionResult.value.origin;
          protocolSessionRef.current = origin === 'protocol';
          const sessionMode = sessionResult.value.approval_mode;
          if (!modeState.pendingMode && globalModeRef.current) {
            // 全局开关开启：不读会话级记录，统一沿用当前全局模式。
            // nativeModeRef is updated synchronously by the global-mode fetch.
            setModeState(initModeState(nativeModeRef.current));
          } else if (!modeState.pendingMode) {
            const targetMode = sessionMode
              ? sessionMode
              : origin === 'protocol'
              ? modeForSessionOrigin(origin)
              : modeCacheRef.current.get(loadId)
              ?? (activeSession?.id === loadId ? (activeSession.approval_mode as ApprovalMode) : null)
              ?? 'build';
            nativeModeRef.current = targetMode;
            setModeState(initModeState(targetMode));
            modeCacheRef.current.set(loadId, targetMode);
            if (projectHash && sessionMode) {
              updateSessionCacheMeta(projectHash, loadId, { approvalMode: sessionMode });
            }
          }
        } else {
          // Draft / brand-new empty sessions 404 on disk until first persist —
          // that is not "continue a historical session".
          const isEmptyNew =
            activeSession?.id === loadId && (activeSession?.message_count ?? 0) === 0;
          loadedForRef.current = isEmptyNew ? loadId : null;
          if (isEmptyNew) {
            protocolSessionRef.current = false;
            if (globalModeRef.current) {
              // New empty sessions must inherit the live global mode immediately,
              // not the 'build' initial state captured before the fetch landed.
              setModeState(initModeState(nativeModeRef.current));
            } else {
              getApprovalMode(loadId)
                .then((current) => {
                  if (activeIdRef.current === loadId && !globalModeRef.current) {
                    modeCacheRef.current.set(loadId, current);
                    nativeModeRef.current = current;
                    setModeState(initModeState(current));
                  }
                })
                .catch(() => {
                  if (!globalModeRef.current) setModeState(initModeState(nativeModeRef.current));
                });
            }
          }
          if (!isEmptyNew) {
            nextHint = t('chat.continueSession', { id: loadId.slice(0, 8) });
          }
          canvasReadySessionIdRef.current = loadId;
          flushPreMountStreamBuffer(loadId);
        }

        if (activeResult.status === 'fulfilled' || serverRuntimeRunning(hydratedRuntime)) {
          const active =
            (activeResult.status === 'fulfilled' && activeResult.value.includes(loadId)) ||
            serverRuntimeRunning(hydratedRuntime);
          const isLocalTurn = localTurnSessionsRef.current.has(loadId);
          const ownsTurn = thisTabOwnsTurn({ isLiveSession: false, isLocalTurn });
          transitionChatRecovery({
            type: 'active_check_succeeded',
            active: shouldLockSendAsDetached({ turnActive: active, thisTabOwnsTurn: ownsTurn }),
          });
          if (active) {
            backgroundRunningSessionsRef.current.add(loadId);
            onTurnRunningChange?.(loadId, true);
            liveIdleSnapshotRef.current = false;
            heldDuplicateUserRef.current = null;
            liveLifecycleRef.current = { running: true, terminalConsumed: false };
            const authoritativeStart =
              hydratedRuntime?.phase === 'compacting' || hydratedRuntime?.status === 'compacting'
                ? hydratedRuntime.phase_started_at ??
                  hydratedRuntime.compaction_started_at ??
                  hydratedRuntime.started_at ??
                  undefined
                : typeof hydratedRuntime?.compaction_started_at === 'number' &&
                    hydratedRuntime.compaction_started_at > 0
                  ? hydratedRuntime.compaction_started_at
                  : typeof hydratedRuntime?.started_at === 'number' && hydratedRuntime.started_at > 0
                    ? hydratedRuntime.started_at
                    : undefined;
            const fallbackRoot =
              resumeClockFrom ?? rootTurnUserTs(messagesRef.current, messagesRef.current.length);
            const effectiveResumeTs =
              hydratedRuntime?.phase === 'compacting' || hydratedRuntime?.status === 'compacting'
                ? authoritativeStart ?? fallbackRoot
                : fallbackRoot && authoritativeStart
                  ? Math.min(fallbackRoot, authoritativeStart)
                  : (fallbackRoot ?? authoritativeStart);
            setBusyAndClock(true, effectiveResumeTs);
            busyRef.current = true;
            requestIdRef.current = loadId;
            if (effectiveResumeTs) {
              adoptTurnUserTs(effectiveResumeTs, true);
            }
            hydrateTurnPauseFromRuntime(loadId, hydratedRuntime);
              // 彻底贯彻后台推送机制：只要后台处于活跃中，连入后台推送流（/chat/watch），
              // 让后台把离开期间积累的 Replay 快照和后续实时事件（工具调用、thinking等）源源不断推给前台。
              // 仅当当前页面持有在途 POST /chat 或已有存活的 watcher 时跳过重复建连。
              const activeWatcher = sessionWatchersRef.current.get(loadId);
              const hasLocalActiveStream =
                abortRef.current !== null ||
                activeStreamRequestIdRef.current !== null ||
                (!!activeWatcher && !activeWatcher.signal.aborted);
              if (!hasLocalActiveStream) {
                startDetachedHistoryPoll(projectHash, loadId, loadGeneration, {
                  localReattach: ownsTurn,
                });
              }
          } else if (!active) {
            // 关键防线：只有当前页面真实持有正在发送的 HTTP 传输流时才保持 busy；
            // 若服务端已明确返回会话空闲（!active），绝不能因残留的状态集合盲目死锁在 busy 停止态！
            const isLocalActiveInFlight =
              (abortRef.current !== null && !abortRef.current.signal.aborted) ||
              (activeStreamRequestIdRef.current !== null && activeIdRef.current === loadId);
            if (isLocalActiveInFlight) {
              setBusyAndClock(true);
              busyRef.current = true;
            } else {
              localTurnSessionsRef.current.delete(loadId);
              backgroundRunningSessionsRef.current.delete(loadId);
              onTurnRunningChange?.(loadId, false);
              liveLifecycleRef.current = createLiveLifecycleState();
              setBusyAndClock(false);
              busyRef.current = false;
              if (requestIdRef.current === loadId) requestIdRef.current = null;
              onTurnDone?.();
              // 服务端已完结：拉取最新落盘记录，消除断连重入时最后一条正文未显示问题
              void syncSessionCacheFromDisk(projectHash, loadId);
            }
          } else if (requestIdRef.current === loadId) {
            requestIdRef.current = null;
          }
        } else {
          // `/chat` has no stream reattach endpoint. The registry is authoritative
          // when available; if discovery fails, keep the canonical stop alias and
          // fail closed instead of allowing a possibly concurrent send.
          requestIdRef.current = loadId;
          transitionChatRecovery({ type: 'active_check_failed' });
          setBusyAndClock(false);
          nextHint = t('chat.activeCheckFailed', { error: String(activeResult.reason) });
          // Allow a later metadata/session refresh to retry discovery.
          loadedForRef.current = null;
        }

        setHistoryHint(nextHint);
        setLoading(false);
        // 空闲态（非 active）：维持待机 watch，收到对端 turn 推送即升级。
        // 关键防线：若本页面正在执行本地发送主流（abortRef/activeStream 存在，或 localTurnSessions 包含本会话），
        // 坚决杜绝创建任何待机 watch 连接，彻底斩断双流并行与撕裂隐患！
        if (
          activeResult.status === 'fulfilled' &&
          !activeResult.value.includes(loadId) &&
          abortRef.current === null &&
          activeStreamRequestIdRef.current === null &&
          !localActiveStreamsBySessionRef.current.has(loadId) &&
          !localTurnSessionsRef.current.has(loadId)
        ) {
          startIdleWatch(projectHash, loadId, loadGeneration, { replayIfLive: true });
        }
      });
    return () => {
      loadAbort?.abort();
    };
    // 新建页切换项目时也必须重跑该 effect，先保存旧项目草稿，再加载目标项目草稿
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [sessionId, activeSession?.project_hash, projectHash, cwd]);

  // 侧栏/标题栏全局运行圈与聊天发送态一致化：当全局标记仍在转圈但本地发送框处于停驻态时，
  // 短暂防抖后向服务端 `/chat/runtime` 核验真伪，仍在跑则接入观察流与忙碌态，已空闲则熄灭幽灵转圈。
  useEffect(() => {
    const sid = sessionId;
    if (!sid || !liveRunning || busy || loading) return;
    if (activeIdRef.current !== sid) return;
    if (stopInFlightPromiseRef.current.has(sid)) return;
    if (abortRef.current || localTurnSessionsRef.current.has(sid)) return;
    const delayMs = isSessionInManualStopGuard(sid) ? 2600 : 450;
    let cancelled = false;
    const timer = window.setTimeout(() => {
      if (cancelled) return;
      if (activeIdRef.current !== sid || busyRef.current || stopInFlightPromiseRef.current.has(sid)) return;
      if (abortRef.current || localTurnSessionsRef.current.has(sid)) return;
      void getChatRuntime(sid)
        .then((runtime) => {
          if (cancelled || activeIdRef.current !== sid || busyRef.current) return;
          if (serverRuntimeRunning(runtime)) {
            if (isSessionInManualStopGuard(sid)) return;
            const projectHash =
              activeSession?.project_hash ||
              projectHashBySessionRef.current.get(sid) ||
              viewedProjectHashRef.current ||
              '';
            const watcher = sessionWatchersRef.current.get(sid);
            if (!watcher || watcher.signal.aborted) {
              startDetachedHistoryPoll(projectHash, sid, sessionGenerationRef.current);
            }
            setBusyAndClock(true);
            busyRef.current = true;
            requestIdRef.current = sid;
            return;
          }
          onTurnRunningChange?.(sid, false);
        })
        .catch(() => {});
    }, delayMs);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [liveRunning, busy, loading, sessionId]);

  // History responses may arrive after the user starts reading: only the
  // session reset (above), or an explicit jump/send, may re-enable following.
  const pinTimelineToBottom = () => {
    initialPinPendingRef.current = true;
    timelineFollow.changed();
  };
  const scrollToBottom = (behavior: ScrollBehavior = 'smooth') =>
    timelineFollow.jump({ smooth: behavior === 'smooth' });
  useEffect(() => {
    timelineFollow.changed();
    // Markdown/tool cards can grow after Preact's commit without a second
    // ResizeObserver tick (notably remote cold starts). Settle ONLY the initial
    // tail; never re-pin 350ms after an older-history prepend, which would
    // destroy the reader's top anchor.
    if (!initialPinPendingRef.current) return;
    const settle = window.setTimeout(() => {
      if (!initialPinPendingRef.current) return;
      initialPinPendingRef.current = false;
      timelineFollow.changed();
    }, 350);
    return () => window.clearTimeout(settle);
  }, [messages, tokens, timelineFollow]);

  // 消息变化且当前无精确 tokens（如切会话、加载历史）时，根据消息或内存快照恢复 tokens。
  useEffect(() => {
    const sid = activeIdRef.current;
    if (!sid || tokens || messages.length === 0) return;
    applySessionTokens(sid, messages);
  }, [messages, tokens, sessionId]);

  // 同 session 内 tokens 变化时写入内存快照（切换回来在 getSession 返回前也能恢复）。
  useEffect(() => {
    const sid = activeIdRef.current;
    if (!sid || !tokens || sessionId !== sid) return;
    if (sessionGenerationRef.current !== tokenSaveGenerationRef.current) return;
    const prev = tokenUsageCacheRef.current.get(sid);
    if (cancelledTokenSessionsRef.current.has(sid)) {
      // 恢复值已在取消入口同步提交；渲染镜像只保存它，不能反向重建基线。
      saveTokenSnapshot(sid, tokensAuthoritativeRef.current);
      return;
    }
    if (activeTokenTurnsRef.current.has(sid)) return;
    if (!tokensAuthoritativeRef.current && !sessionTokensRunning(sid)) {
      // Idle non-authoritative deltas must not replace a persisted authoritative snapshot.
      if (prev?.authoritative) return;
    }
    saveTokenSnapshot(sid, tokensAuthoritativeRef.current);
  }, [tokens, sessionId]);

  // ── 空闲智能预热器 (Idle Prefetcher)：当前无会话运行/打字时，静默预加载前 3~5 个高频会话 ──
  useEffect(() => {
    const curHash = activeSession?.project_hash || projectHashBySessionRef.current.get(sessionId || '') || viewedProjectHashRef.current;
    if (!curHash || loading || busy) return;
    let timer: number | null = null;
    let cancelled = false;

    timer = window.setTimeout(async () => {
      if (cancelled || busy || !curHash) return;
      try {
        const projectSessions = await listProjectSessions(curHash);
        // 只预热轻量会话：大会话首屏本身就有几十~上百 KB，后台预取会与
        // 用户正在切换的大上下文抢磁盘/网络，正是“来回切很卡”的来源之一。
        const candidates = (projectSessions || [])
          .filter((cand) => cand.id !== sessionId && (cand.message_count ?? 0) <= 120)
          .slice(0, 2);
        for (const cand of candidates) {
          if (cancelled || busy) break;
          if (messageCacheRef.current.has(cand.id)) continue;
          const existing = await getSessionCache(curHash, cand.id);
          if (existing) continue;

          // 随机 8~15 秒延迟加载一个，且永远不预取大会话。
          const delay = 8000 + Math.random() * 7000;
          await new Promise((r) => setTimeout(r, delay));
          if (cancelled || busy) break;

          const res = await pullSession({ projectHash: curHash, sessionId: cand.id, mode: 'snapshot', limit: HISTORY_PAGE });
          if (res && Array.isArray(res.messages)) {
            const loaded = sessionMessagesToDisplay(res.messages, res.offset ?? 0, res.pinned_user_index);
            messageCacheRef.current.set(cand.id, loaded);
            commitCanvasCache(curHash, cand.id, {
              messages: loaded,
              todos: res.todos,
              turns: res.turns,
              tokenUsage: res.token_usage,
              revision: res.revision,
            });
          }
        }
      } catch {}
    }, 4000);

    return () => {
      cancelled = true;
      if (timer != null) window.clearTimeout(timer);
    };
  }, [activeSession?.project_hash, sessionId, loading, busy]);

  // Ctrl + F5 强制清理所有本地会话缓存
  useEffect(() => {
    const onHardReload = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key === 'F5') {
        void clearAllSessionCache();
      }
    };
    window.addEventListener('keydown', onHardReload);
    return () => window.removeEventListener('keydown', onHardReload);
  }, []);

  // 页面进入隐藏（切后台/挂起）的时刻；仅用于判定失焦重进是否需要重连 watch。
  const pageHiddenSinceRef = useRef<number | null>(null);
  /**
   * 离开前台那一刻的会话上下文（会话 id + 当时的游标）。
   *
   * 回前台时用它确认“还是同一会话”，然后直接把画布的因果缺口补干净：
   * 用户离开期间服务端可能跑完多个回合、窗口已经往后滑，只靠缓存 + 最新窗口
   * 会留下“离开前那一段 → 最新一轮”的断层。补多了没关系（合并按身份去重 / 按位次
   * 插入，自然折叠），补少了才是可见的丢内容。
   */
  const awayPageRef = useRef<{
    sid: string;
    offset: number;
    total: number;
    headSeq?: number;
  } | null>(null);
  // A separate flag survives the focus-before-visibility ordering on mobile:
  // idle sessions still get one disk catch-up after ANY hidden period, even if
  // the hidden timestamp was never observed.
  const pageWasHiddenRef = useRef(false);
  // 断网期间服务端可能已经追加了新消息；恢复联网后即使本地会话是空闲态，
  // 也必须做一次磁盘权威尾部对账，不能只依赖 active/watch 分支。
  const networkOfflineRef = useRef(false);

  useEffect(() => {
    let cancelled = false;
    const initialSid = activeIdRef.current;
    getApprovalModeState(initialSid || undefined)
      .then((current) => {
        if (cancelled) return;
        globalModeRef.current = current.global;
        setGlobalModeEnabled(current.global);
        if (protocolSessionRef.current) return;
        if (current.global) {
          nativeModeRef.current = current.mode;
          setModeState(initModeState(current.mode));
          return;
        }
        if (initialSid && modeCacheRef.current.has(initialSid)) return;
        nativeModeRef.current = current.mode;
        setModeState(initModeState(current.mode));
        if (initialSid) modeCacheRef.current.set(initialSid, current.mode);
      })
      .catch(() => {});

    const applyIncomingMode = (nextMode: ApprovalMode) => {
      if (cancelled || protocolSessionRef.current) return;
      setModeState((cur) => {
        if (cur.pendingMode || cur.confirmedMode === nextMode) return cur;
        nativeModeRef.current = nextMode;
        if (nextMode === 'bypass') {
          onPermissionResolved?.(null);
        }
        return initModeState(nextMode);
      });
    };

    // 远程模式变更：无论当前视口在哪，都先落地到会话级缓存（内存 + IndexedDB），
    // 这样切回该会话时立即命中，不会退回旧值。广播是低频事件，写一次可忽略不计。
    const persistRemoteMode = (sid: string | null | undefined, mode: ApprovalMode) => {
      if (!sid) return;
      modeCacheRef.current.set(sid, mode);
      const hash = projectHashBySessionRef.current.get(sid) || viewedProjectHashRef.current;
      if (hash) updateSessionCacheMeta(hash, sid, { approvalMode: mode });
    };

    const handleCustomEvent = (e: Event) => {
      const detail = (e as CustomEvent<ApprovalMode | { mode: ApprovalMode; session_id?: string }>).detail;
      const mode = typeof detail === 'string' ? detail : detail?.mode;
      const targetSessionId = typeof detail === 'object' ? detail?.session_id : undefined;
      if (targetSessionId && mode) persistRemoteMode(targetSessionId, mode);
      if (!targetSessionId || targetSessionId === activeIdRef.current) {
        if (mode) applyIncomingMode(mode);
      }
    };

    const handleRemoteSessionMode = (e: Event) => {
      const detail = (e as CustomEvent<{ session_id?: string | null; mode: ApprovalMode }>).detail;
      if (!detail || !detail.mode) return;
      persistRemoteMode(detail.session_id, detail.mode);
      if (!detail.session_id || detail.session_id === activeIdRef.current) {
        applyIncomingMode(detail.mode);
      }
    };

    // 全局开关播：开启时所有会话统一跟随广播模式；关闭时把当前会话恢复成
    // 自己的模式（向服务端定向拉一次，成本极小，不会轮询）。
    const handleGlobalModeSwitch = (e: Event) => {
      const detail = (e as CustomEvent<{ enabled: boolean; mode: ApprovalMode }>).detail;
      if (!detail) return;
      globalModeRef.current = !!detail.enabled;
      setGlobalModeEnabled(!!detail.enabled);
      if (detail.enabled) {
        if (detail.mode) applyIncomingMode(detail.mode);
        return;
      }
      const sid = activeIdRef.current;
      if (!sid) {
        if (detail.mode) applyIncomingMode(detail.mode);
        return;
      }
      // 恢复本会话自己的模式。优先用本地已知值（0 请求），只有在缓存与会话
      // 元数据都缺失时才拉一次，避免「关闭全局」引发多端请求风暴。
      applyOwnSessionModeRef.current(sid);
    };

    window.addEventListener('jeikcode:approval_mode_changed', handleCustomEvent);
    window.addEventListener('jeikcode:session_mode_changed', handleRemoteSessionMode);
    window.addEventListener('jeikcode:mode_global_changed', handleGlobalModeSwitch);

    let bc: BroadcastChannel | null = null;
    try {
      if (typeof BroadcastChannel !== 'undefined') {
        bc = new BroadcastChannel('jeikcode_approval_mode');
        bc.onmessage = (ev) => {
          if (ev.data?.type === 'mode' && ev.data.mode) {
            if (typeof ev.data.global === 'boolean') {
              globalModeRef.current = ev.data.global;
              setGlobalModeEnabled(ev.data.global);
            }
            persistRemoteMode(ev.data.session_id, ev.data.mode);
            if (!ev.data.session_id || ev.data.session_id === activeIdRef.current) {
              applyIncomingMode(ev.data.mode);
            }
          }
        };
      }
    } catch {
      // ignore
    }

    const refreshOnFocus = () => {
      if (document.visibilityState !== 'visible') {
        // Record the FIRST hidden instant. Some mobile webviews fire `focus`
        // before `visibilitychange` on return; overwriting this timestamp here
        // made a 10-minute background look like a 0ms blur, so an idle session
        // skipped its disk catch-up while a running session still reattached.
        if (pageHiddenSinceRef.current == null) {
          pageHiddenSinceRef.current = Date.now();
          // 记下离开前的页上下文：回来时按它补历史（补多无妨）。
          const awaySid = activeIdRef.current;
          awayPageRef.current = awaySid
            ? {
                sid: awaySid,
                offset: historyOffsetRef.current,
                total: historyTotalRef.current,
                headSeq: messagesRef.current[0]?.seq,
              }
            : null;
        }
        pageWasHiddenRef.current = true;
        return;
      }
      const wasHidden = pageWasHiddenRef.current;
      pageWasHiddenRef.current = false;
      const hiddenForLong =
        pageHiddenSinceRef.current != null &&
        Date.now() - pageHiddenSinceRef.current >= WATCH_REATTACH_AFTER_HIDDEN_MS;
      pageHiddenSinceRef.current = null;
      // `online` may fire without a matching `offline` in some mobile webviews.
      // Keep the flag until a visible, actually-online wakeup consumes it.
      const recoveredFromOffline =
        networkOfflineRef.current &&
        (typeof navigator === 'undefined' || navigator.onLine !== false);
      if (recoveredFromOffline) networkOfflineRef.current = false;
      const connectionDoubtful = wasHidden || recoveredFromOffline || hiddenForLong;
      if (connectionDoubtful) {
        // 先行主动探测并清理已半开的复用 WebSocket，避免后续活跃校验误把幽灵通道当成存活。
        probeMuxOnWakeup();
      }
      {
        getApprovalModeState(activeIdRef.current ?? undefined)
          .then((current) => {
            if (cancelled) return;
            globalModeRef.current = current.global;
            setGlobalModeEnabled(current.global);
            applyIncomingMode(current.mode);
          })
          .catch(() => {});

        const sid = activeIdRef.current;
        const projectHash =
          (sid ? projectHashBySessionRef.current.get(sid) : undefined) ||
          viewedProjectHashRef.current ||
          activeSession?.project_hash;
        if (sid && projectHash) {
          // 手机/移动端切回前台：静默检测后端会话是否活跃，无缝自动恢复断开的 watch 连接
          getActiveChatSessions()
            .then((activeSessions) => {
              if (cancelled || activeIdRef.current !== sid) return;
              const isRunning = Array.isArray(activeSessions) && activeSessions.includes(sid);
              if (isRunning) {
                const watcher = sessionWatchersRef.current.get(sid);
                const watcherAlive =
                  !!watcher &&
                  !watcher.signal.aborted &&
                  (!canUseStreamMux() || isMuxFallbackActive() || isMuxChatWatcherSubscribed(sid));
                if (watcherAlive && !connectionDoubtful) return;
                if (
                  connectionDoubtful ||
                  (abortRef.current === null &&
                    activeStreamRequestIdRef.current === null &&
                    !localTurnSessionsRef.current.has(sid))
                ) {
                  startDetachedHistoryPoll(projectHash, sid, sessionGenerationRef.current);
                }
              } else {
                // 后台切回时服务端已空闲：本端所有“运行中”都只是断网/挂起期间的残影。
                // 必须连「观察流仍挂着」「恢复态仍允许停止」一起收尾 —— 否则停止按钮与
                // 僵尸工具行会一直保留，直到另一台设备发下一条消息把状态冲开。
                const attachedWatcher = sessionWatchersRef.current.get(sid);
                const staleLiveState =
                  busyRef.current ||
                  localTurnSessionsRef.current.has(sid) ||
                  backgroundRunningSessionsRef.current.has(sid) ||
                  liveLifecycleRef.current.running ||
                  chatRecoveryPolicy(chatRecoveryRef.current).allowStop ||
                  (!!attachedWatcher && !attachedWatcher.signal.aborted);
                if (staleLiveState) {
                  const away = awayPageRef.current;
                  awayPageRef.current = null;
                  settleSessionRunningState(sid);
                  transitionChatRecovery({ type: 'authoritative_terminal' });
                  // 停止通道已经不可达；直接向服务端同步最新权威快照，拉回最新轮次并对齐画布！
                  void syncSessionCacheFromDisk(projectHash, sid);
                } else if (hiddenForLong || wasHidden || recoveredFromOffline) {
                  // 单通道唤醒对账：优先尝试 after_seq 增量（无新增时 0 渲染），
                  // 游标或版本不满足时自动降级为一次权威磁盘快照（内含大纲与 token），
                  // 避免 snapshot + delta + outline 三路并发争抢写画布。
                  void restoreAwayPage(projectHash, sid).catch(() => {});
                } else {
                  // 普通窗口聚焦：执行一次权威快照同步，确保离开期间服务端跑完的新轮次立即上屏！
                  void syncSessionCacheFromDisk(projectHash, sid);
                }
                if (staleLiveState || hiddenForLong) {
                  // 挂起/断网后待机 watch 多半已被系统戒断：强制重挂，
                  // 否则对端新回合永远推不过来（不拉新量）。
                  stopIdleWatch();
                  startIdleWatch(projectHash, sid, sessionGenerationRef.current, { replayIfLive: true });
                } else if (recoveredFromOffline) {
                  // Same recovery must also re-arm the standby watch if the
                  // offline period silently killed it; startIdleWatch no-ops
                  // when a live/idle watcher is already healthy.
                  startIdleWatch(projectHash, sid, sessionGenerationRef.current, { replayIfLive: true });
                }
              }
            })
            .catch(() => {
              // The active-session probe can fail on a flaky reconnect; the
              // offline/hidden catch-up must still run so an idle tab gets its tail.
              if (recoveredFromOffline || hiddenForLong || wasHidden) {
                void syncSessionCacheFromDisk(projectHash, sid);
              }
            });
        }
      }
    };

    window.addEventListener('focus', refreshOnFocus);
    document.addEventListener('visibilitychange', refreshOnFocus);
    // 应用内软刷新：重新对账当前会话的磁盘尾部/大纲，但绝不重建组件树。
    // 数据刷新完成后把焦点交还输入框（刷新按钮是用户主动点击，不抢其它输入）。
    const unsubscribeSoftRefresh = onSoftRefresh(() => {
      if (typeof document !== 'undefined' && document.visibilityState !== 'visible') return;
      refreshOnFocus();
      const sid = activeIdRef.current;
      const hash =
        (sid ? projectHashBySessionRef.current.get(sid) : undefined) ||
        viewedProjectHashRef.current;
      if (sid && hash) void refreshOutline(hash, sid);
      requestAnimationFrame(() => {
        const ta = textareaRef.current;
        if (!ta) return;
        if (document.querySelector('.modal-overlay, .confirm-modal-overlay')) return;
        ta.focus({ preventScroll: true });
      });
    });
    // 手机网络恢复不一定伴随 focus/visibility（熄屏直起、地铁出隧道）：
    // 必须在 online 时走同一条唤醒自愈，否则断网期间的半开连接会让会话永远停在运行中。
    const onOffline = () => {
      networkOfflineRef.current = true;
    };
    const onOnline = () => {
      // Set explicitly too: some embedded webviews restore the network without
      // emitting `offline`, and an idle session still needs one disk catch-up.
      // Keep it pending when hidden; visibilitychange will consume it later.
      networkOfflineRef.current = true;
      if (typeof document !== 'undefined' && document.visibilityState !== 'visible') return;
      refreshOnFocus();
    };
    window.addEventListener('offline', onOffline);
    window.addEventListener('online', onOnline);

    // 运行态看门狗：只在本端认为仍在运行、且当前会话是活动会话时生效。
    // 任何一次终帧丢失/断流/半开连接都不会再让停止按钮永久卡住：
    // 服务端权威状态一变为空闲，5 秒内自动复位并做一次磁盘对账。
    const busyWatchdog = window.setInterval(() => {
      if (typeof document !== 'undefined' && document.hidden) return;
      const sid = activeIdRef.current;
      if (!sid || !busyRef.current) return;
      if (
        abortRef.current !== null ||
        activeStreamRequestIdRef.current !== null ||
        hasRunningLocalSend(sid) ||
        isSessionTurnHandoverProtected(sid) ||
        compactingSessionsRef.current.has(sid)
      ) {
        return;
      }
      void getChatRuntime(sid)
        .then((runtime) => {
          if (!busyRef.current || activeIdRef.current !== sid) return;
          if (
            abortRef.current !== null ||
            activeStreamRequestIdRef.current !== null ||
            hasRunningLocalSend(sid) ||
            isSessionTurnHandoverProtected(sid) ||
            compactingSessionsRef.current.has(sid)
          ) {
            return;
          }
          if (serverRuntimeRunning(runtime)) return;
          settleSessionRunningState(sid);
          setBusyAndClock(false);
          busyRef.current = false;
          onTurnRunningChange?.(sid, false);
          const ph =
            projectHashBySessionRef.current.get(sid) ||
            viewedProjectHashRef.current ||
            '';
          if (ph) {
            settleToIdleWatch(ph, sid, sessionGenerationRef.current);
            void syncSessionCacheFromDisk(ph, sid);
          }
        })
        .catch(() => {});
    }, 5000);

    return () => {
      cancelled = true;
      window.clearInterval(busyWatchdog);
      window.removeEventListener('jeikcode:approval_mode_changed', handleCustomEvent);
      window.removeEventListener('jeikcode:session_mode_changed', handleRemoteSessionMode);
      window.removeEventListener('jeikcode:mode_global_changed', handleGlobalModeSwitch);
      window.removeEventListener('focus', refreshOnFocus);
      document.removeEventListener('visibilitychange', refreshOnFocus);
      unsubscribeSoftRefresh();
      window.removeEventListener('offline', onOffline);
      window.removeEventListener('online', onOnline);
      try {
        bc?.close();
      } catch {
        // ignore
      }
    };
  }, []);

  // 斜杠菜单：点击外部关闭
  useEffect(() => {
    if (!slashOpen) return;
    const h = (e: MouseEvent) => {
      if (slashRef.current && !slashRef.current.contains(e.target as Node)) {
        setSlashOpen(false);
      }
    };
    document.addEventListener('mousedown', h);
    return () => document.removeEventListener('mousedown', h);
  }, [slashOpen]);

  // @ 菜单：点击外部关闭
  useEffect(() => {
    if (!atOpen) return;
    const h = (e: MouseEvent) => {
      if (atRef.current && !atRef.current.contains(e.target as Node)) {
        setAtOpen(false);
      }
    };
    document.addEventListener('mousedown', h);
    return () => document.removeEventListener('mousedown', h);
  }, [atOpen]);

  // @ 文件菜单：把 @ 后文本拆成「目录段 + 过滤词」，以支持进入子目录 / 返回上级。
  // 例如 "examples/fo" → 列 cwd/examples 的内容，并按前缀 "fo" 过滤。
  const { scopeDir: atDirPart, filter: atFilter } = splitAtToken(atQuery);
  const atTargetDir =
    atDirPart === ''
      ? effectiveWorkingDir
      : atDirPart.startsWith('/') || atDirPart.startsWith('~')
        ? atDirPart
        : effectiveWorkingDir.replace(/\/+$/, '') + '/' + atDirPart;

  // 目录变化（cwd 切换 / 进入子目录）时重新拉取；仅过滤词变化不触发。后端会 canonicalize `..`。
  useEffect(() => {
    if (!atOpen) return;
    let cancelled = false;
    setAtLoading(true);
    listDir(atTargetDir)
      .then((r) => {
        if (cancelled) return;
        const items: { name: string; is_dir: boolean }[] = [];
        for (const d of r.dirs) items.push({ name: d, is_dir: true });
        if (r.files) for (const f of r.files) items.push({ name: f, is_dir: false });
        items.sort((a, b) => a.name.localeCompare(b.name));
        setAtItems(items);
      })
      .catch(() => { if (!cancelled) setAtItems([]); })
      .finally(() => { if (!cancelled) setAtLoading(false); });
    return () => { cancelled = true; };
  }, [atOpen, atTargetDir]);

  // 菜单可见行：进入子目录后首行为「..」返回上级（仅无过滤词时展示）；其余按过滤词前缀匹配。
  const atRows: { name: string; is_dir: boolean; up?: boolean }[] = [];
  if (atDirPart && atFilter === '') atRows.push({ name: '..', is_dir: true, up: true });
  for (const it of atItems) {
    if (it.name.toLowerCase().startsWith(atFilter.toLowerCase())) atRows.push(it);
  }

  useEffect(() => {
    if (!atOpen) return;
    requestAnimationFrame(() => {
      const container = atRef.current;
      const active = container?.querySelector<HTMLButtonElement>('.at-row.active');
      if (container && active) ensureActiveDescendantVisible(container, active);
    });
  }, [atIndex, atOpen, atRows.length]);

  // ── 遗留的 /live 实时流逻辑已彻底退役，统一收敛至 Single Event Bus (/chat/watch) ──


  // 同步模式已移除。画布只走 /chat + /chat/watch 这一条链路。
  // 旧书签里的 ?sync=1 不再打开第二条实时流，挂载时清掉。
  useEffect(() => {
    try {
      const url = new URL(location.href);
      if (!url.searchParams.has('sync')) return;
      url.searchParams.delete('sync');
      history.replaceState(history.state, '', url.toString());
    } catch { /* URL/history 不可用时忽略 */ }
  }, []);

  // ── Shared history → display conversion (reused by session load AND live snapshot) ──
  function sessionMessagesToDisplay(
    msgs: SessionMessage[],
    sourceOffset = 0,
    pinnedUserIndex?: number,
    opts?: { running?: boolean },
  ): Message[] {
    // Wire-boundary guard: a failed/partial pull must never reach `.entries()`
    // and take down the whole chat render.
    if (!Array.isArray(msgs)) return [];
    const loaded: Message[] = [];
    // Running session-level todo list across turns.
    // Baseline is the last full plan; subsequent actions fold over it.
    let sessionTodoList: TodoItem[] = [];
    // 未完成清单跨大轮保留。只有全部完成时才贴到当前最后一条助手消息，然后清空，下一轮从空清单开始。
    const closeCompletedTurnTodos = () => {
      if (opts?.running) return;
      const list = sessionTodoList;
      const isAllDone = list.length > 0 && list.every((t) => t.status === 'completed');
      if (!isAllDone) return;
      sessionTodoList = [];
      for (let i = loaded.length - 1; i >= 0; i--) {
        if (loaded[i]!.role !== 'assistant') continue;
        loaded[i] = {
          ...loaded[i]!,
          parts: withTrailingTodoList(loaded[i]!.parts, list),
        };
        break;
      }
    };
    const pinned = typeof pinnedUserIndex === 'number';
    for (const [rawIndex, rawMsg] of msgs.entries()) {
      const msg = unwrapMcpHistoryMessage(rawMsg);
      const sourceIndex = pinned && rawIndex === 0
        ? pinnedUserIndex
        : sourceOffset + (pinned ? rawIndex - 1 : rawIndex);
      const displayOrigin = msg.internal_origin ?? msg.internalOrigin;
      const readOnly = resolveEditable(msg) === false ? true : undefined;
      const readOnlyReason = readOnly
        ? (displayOrigin === 'display_only' ? 'display_only' : 'archive')
        : undefined;
      if (msg.role === 'user') {
        const internal = resolveInternal(msg);
        if (!internal && !msg.system_event) closeCompletedTurnTodos();
        if (internal) continue;
        const rawContent = msg.content ?? '';
        const isSteer =
          !msg.system_event && (
            msg.is_steer === true ||
            displayOrigin === 'promoted_steer' ||
            isSteerUserMessage({ role: 'user', content: rawContent })
          );
        // Server text wins. The legacy adapter is the only place that parses
        // protocol strings, and only when `display_text` is absent.
        const visible = resolveUserDisplayText(msg);
        if (!visible && !msg.system_event && !(msg.images && msg.images.length)) continue;
        // 身份优先：同 id 才是同一条提问；位置不再参与判重。
        const lastLoaded = loaded[loaded.length - 1];
        const isDuplicateUser =
          lastLoaded &&
          lastLoaded.role === 'user' &&
          !!lastLoaded.id &&
          !!msg.id &&
          lastLoaded.id === msg.id;
        if (isDuplicateUser) {
          continue;
        }
        const authenticSeq =
          typeof msg.seq === 'number' && Number.isInteger(msg.seq) && msg.seq >= 0
            ? msg.seq
            : undefined;
        loaded.push({
          role: 'user',
          parts: [{ kind: 'text', text: visible }],
          images: msg.images && msg.images.length ? msg.images : undefined,
          ts: msg.created_at,
          isSteer: isSteer ? true : undefined,
          sourceIndex,
          sourceIndexAuthority: 'disk',
          // P0: the server's display-order seq is the ONLY order key. `sourceIndex`
          // stays as a pagination cursor for older daemons that do not send seq.
          seq: msg.seq,
          ...(authenticSeq !== undefined ? { serverSeq: authenticSeq } : {}),
          turnId: msg.turn_id,
          id: msg.id,
          clientInputId: msg.client_input_id,
          readOnly,
          readOnlyReason,
          pendingInput: displayOrigin === 'pending_input' || undefined,
          ...(msg.system_event ? { systemEvent: msg.system_event } : {}),
          ...(msg.turn_root_message_id ? { turnRootMessageId: msg.turn_root_message_id } : {}),
        });
      } else if (msg.role === 'assistant') {
        if (isInternalHistoryAssistantMessage(msg)) continue;
        const origin = displayOrigin;
        if (origin === 'turn_diagnostic') {
          const text = (msg.content ?? '').trim();
          const noticeMeta = msg.notice;
          if (text) {
            const authenticSeq =
              typeof msg.seq === 'number' && Number.isInteger(msg.seq) && msg.seq >= 0
                ? msg.seq
                : undefined;
            const eventId = noticeMeta?.event_id ?? msg.id;
            const partId = noticeMeta?.part_id ?? (msg.id ? `${msg.id}:1:notice` : undefined);
            // 诊断/压缩标记是只读通知，不是模型回答：必须落成 system 行，
            // 并完整透传 v5 结构化元数据（kind/severity/status/revision/anchor）。
            loaded.push({
              role: 'system',
              parts: [
                {
                  kind: 'notice',
                  text,
                  ...(partId ? { id: partId, partId } : {}),
                  ...(eventId ? { eventId } : {}),
                  ...(noticeMeta?.notice_kind ? { noticeKind: noticeMeta.notice_kind } : {}),
                  ...(noticeMeta?.severity ? { severity: noticeMeta.severity } : {}),
                  ...(noticeMeta?.status ? { status: noticeMeta.status } : {}),
                  ...(typeof noticeMeta?.revision === 'number' ? { revision: noticeMeta.revision } : {}),
                  ...(noticeMeta?.anchor_message_id ? { anchorMessageId: noticeMeta.anchor_message_id } : {}),
                  ...(noticeMeta?.anchor_part_id ? { anchorPartId: noticeMeta.anchor_part_id } : {}),
                },
              ],
              // 账本行：跨刷新保留，且不因文本关键词被缓存剥离误杀。
              persistent: true,
              ts: msg.created_at,
              id: msg.id ?? eventId,
              ...(typeof msg.turn_id === 'number' && msg.turn_id > 0 ? { turnId: msg.turn_id } : {}),
              sourceIndex,
              sourceIndexAuthority: 'disk',
              seq: msg.seq,
              ...(authenticSeq !== undefined ? { serverSeq: authenticSeq } : {}),
            });
          }
          continue;
        }
        // Text comes first (the LLM speaks, then calls tools), so the part
        // order for a persisted round is [reasoning?, text, tool, tool, …].
        // 段编号必须与线协议一致（`{轮id}:{段序}:{类型}`，段序「类型变化才 +1」）：
        // 有思考时正文是 2，没思考时正文是 1。补上编号后，回放帧能按 id 精确对号
        // 入座（而不需要拿文本拼接去猜），且压缩/重写历史也不会让路由失效。
        const parts: MsgPart[] = [];
        if (msg.reasoning) {
          parts.push({
            kind: 'reasoning',
            text: msg.reasoning,
            ...(msg.id ? { id: `${msg.id}:1:reasoning` } : {}),
          });
        }
        if (msg.content) {
          parts.push({
            kind: 'text',
            text: msg.content,
            ...(msg.id ? { id: `${msg.id}:${msg.reasoning ? 2 : 1}:text` } : {}),
          });
        }
        for (const tc of msg.tool_calls ?? []) {
          const rawArgs = tc.arguments || tc.display || '';
          // Rebuild parallel subagent panel for `task` (same as live tool_start).
          const subtasks =
            tc.name === 'task' ? subtasksFromTaskArgs(rawArgs) ?? undefined : undefined;
          parts.push({
            kind: 'tool',
            tool: {
              id: tc.id,
              name: tc.name,
              // Keep raw JSON for expand/debug, but UI prefers subtasks panel.
              args: rawArgs,
              // A cold-start slice can contain a tool call whose result is not in
              // this page yet. The persisted metrics status is authoritative when
              // present (a crashed `running` row becomes `incomplete` on an idle
              // session); otherwise keep the legacy running/done default. A real
              // tool_result below still overrides both states.
              status:
                tc.status === 'promoted' || tc.status === 'detached'
                  ? tc.status
                  : backgroundKindToToolStatus(tc.background_kind) ?? (
                      tc.status === 'error' || tc.status === 'incomplete' || tc.status === 'done'
                        ? tc.status
                        : tc.status === 'running'
                          ? (opts?.running ? 'pending' : 'incomplete')
                          : opts?.running
                            ? 'pending'
                            : 'done'
                    ),
              // Persisted timing anchors (server epoch ms) from the session
              // tool-metrics sidecar; absent on older daemons.
              ...(tc.started_at != null ? { started_at: tc.started_at } : {}),
              ...(tc.finished_at != null ? { finished_at: tc.finished_at } : {}),
              ...(tc.duration_ms != null ? { duration_ms: tc.duration_ms } : {}),
              ...(tc.switch_ms != null ? { switch_ms: tc.switch_ms } : {}),
              ...(tc.task_id ? { task_id: tc.task_id } : {}),
              ...(tc.background_kind ? { background_kind: tc.background_kind } : {}),
              ...(subtasks ? { subtasks } : {}),
            },
          });
          if (isTodoTool(tc.name)) {
            sessionTodoList = foldTodoToolCall(sessionTodoList, tc.name, rawArgs) ?? [];
          }
        }
        const authenticSeq =
          typeof msg.seq === 'number' && Number.isInteger(msg.seq) && msg.seq >= 0
            ? msg.seq
            : undefined;
        loaded.push({
          role: 'assistant',
          parts,
          ts: msg.created_at,
          elapsedMs: msg.elapsed_ms,
          ...(msg.elapsed_authoritative ? { elapsedAuthoritative: true } : {}),
          sourceIndex,
          sourceIndexAuthority: 'disk',
          seq: msg.seq,
          ...(authenticSeq !== undefined ? { serverSeq: authenticSeq } : {}),
          turnId: msg.turn_id,
          id: msg.id,
          readOnly,
          readOnlyReason,
          ...(msg.switch_to ? { switchTo: msg.switch_to } : {}),
          ...(msg.switch_effort ? { switchEffort: msg.switch_effort } : {}),
        });
      } else if (msg.role === 'tool' && msg.tool_result) {
        const result = msg.tool_result;
        // Prefer full `content` over truncated `summary` so history reload still
        // shows multi-line SQL/table output (API always sends both).
        const output =
          (msg.content && msg.content.length > 0 ? msg.content : null) ??
          result.summary ??
          '';
        let todoResult = false;
        outer: for (let i = loaded.length - 1; i >= 0; i--) {
          const m = loaded[i];
          if (m.role !== 'assistant') continue;
          for (const p of m.parts) {
            if (p.kind === 'tool' && p.tool.id === result.call_id) {
              p.tool.output = output;
              const bgFromResult =
                result.status === 'promoted' || result.status === 'detached'
                  ? result.status
                  : backgroundKindToToolStatus(result.background_kind);
              const existingBgStatus =
                p.tool.status === 'promoted' || p.tool.status === 'detached'
                  ? p.tool.status
                  : undefined;
              p.tool.status =
                bgFromResult ?? (
                  result.status === 'incomplete'
                    ? 'incomplete'
                    : result.status === 'error'
                      ? 'error'
                      : result.status === 'done'
                        ? (existingBgStatus ?? 'done')
                        : (existingBgStatus ?? toolResultStatus(result.success, output, p.tool.name))
                );
              if (result.task_id) p.tool.task_id = result.task_id;
              if (result.background_kind) p.tool.background_kind = result.background_kind;
              if (result.duration_ms != null) p.tool.duration_ms = result.duration_ms;
              if (result.started_at != null) p.tool.started_at = result.started_at;
              if (result.finished_at != null) p.tool.finished_at = result.finished_at;
              if (result.switch_ms != null) p.tool.switch_ms = result.switch_ms;
              todoResult = isTodoTool(p.tool.name);
              // Same settle rule as the live `tool_result` path (history + live must
              // share one reconciliation rule, or the two views disagree).
              const settledSubtasks = settleSubtasksFromOutput(p.tool, output);
              if (settledSubtasks) p.tool.subtasks = settledSubtasks.subtasks;
              break outer;
            }
          }
        }
        if (todoResult) {
          const authoritative = parseTodosFromOutput(output);
          if (authoritative !== null) {
            sessionTodoList = authoritative;
          }
        }
      }
      // system messages: skip
    }
    closeCompletedTurnTodos();
    return loaded;
  }

  /** 往前补页时，首屏钉住的那条提问已经在画布上，按 id / 绝对下标严格去重并按时序升序对齐。 */
  function prependOlderMessages(prev: Message[], older: Message[]): Message[] {
    return mergeOlderMessages(prev, older);
  }

  // ── Live SSE adapter: map LiveWireEvent → SSEEvent (for variants that overlap) ──

  function flushHeldDuplicateUser(text: string) {
    const userText = visibleUserText(text) || text;
    const isSteer = isSteerUserMessage({ role: 'user', content: text });
    const now = Date.now();
    rememberTurnOutline(userText, nextTurnNavIndex(), nextOutlineOrdinal());
    setMessages({
      type: 'user',
      text: userText,
      ts: now,
      row: { ts: now, ...(isSteer ? { isSteer: true } : {}) },
    });
  }

  // ── Live event handler ──

  // ── Sync mode removed as obsolete / redundant ──

  // Identity stamping (`withAssistantIdentity`) lives in the projection module so the
  // background-cache path (`applyEventToSessionCache`) and this live path share one contract.

  function needsReplayDedup(
    frame: SSEEvent & { seq?: number; part_rev?: number; replay?: boolean },
    attachNeedsDedup: boolean,
  ): boolean {
    return needsReplayDedupFromFrame(frame, attachNeedsDedup);
  }

  function isReplayUserFrame(event: SSEEvent & { replay?: boolean; seq?: number }): boolean {
    if (typeof event.replay === 'boolean') return event.replay;
    return !serverCapsRef.current.includes('explicit_replay') && typeof event.seq === 'number';
  }

  function forwardModelPerfEvent(
    targetSid: string | null | undefined,
    event: SSEEvent,
  ) {
    const replay = isModelPerfReplayFrame(event);
    if (event.type === 'user') {
      const operation = event.client_input_id ?? event.message_id;
      // 仅过滤真正已取消操作或重连旧回放帧；异地实时新回合 user 必须解开 modelPerfStore 的取消保护并重启 TTFT。
      if (shouldDropStaleUserFrame(targetSid, operation, replay)) return;
      if (targetSid && event.internal !== true) {
        modelPerfStore.unlockCancelled(targetSid);
      }
    }
    if (
      (event.type === 'done' || event.type === 'stopped' || event.type === 'error') &&
      targetSid &&
      (isTerminalFromOtherTurn(event, targetSid) || isStaleProgrammaticStop(event, targetSid))
    ) return;
    // 回放帧由 watch 回放批次统一归约（applyReplayTelemetry → modelPerfStore.applyReplay），
    // 逐帧驱动会让刷新/重连时 TTFT/TPS 沿历史各轮来回跳动。
    if (replay) return;
    modelPerfStore.handleEvent(targetSid, event);
  }

  function flushPendingText() {
    if (textRafRef.current != null) {
      window.cancelAnimationFrame(textRafRef.current);
      textRafRef.current = null;
    }
    const textSid = pendingTextSessionIdRef.current;
    const items = pendingTextRef.current;
    if (items.length === 0) return;
    pendingTextRef.current = [];
    pendingTextSessionIdRef.current = null;
    // 会话防串染守卫：若文字缓冲所属会话不属于当前可见画布，立即重定向到后台会话缓存，绝不污染新会话画布！
    if (textSid && activeIdRef.current !== textSid) {
      for (const item of items) {
        applyEventToSessionCache(textSid, {
          type: 'text',
          content: item.content,
          message_id: item.messageId,
          part_id: item.partId,
          part_rev: item.partRev,
          seq: item.recordSeq,
          insert_before_message_id: item.beforeMessageId,
        } as any);
      }
      return;
    }
    setMessages({ type: 'text_batch', items });
  }

  function appendToLastAssistant(
    content: string,
    opts?: { skipReplayDedup?: boolean; requireReplayDedup?: boolean },
    ids?: { messageId?: string; partId?: string; partRev?: number; seq?: number; beforeMessageId?: string },
    targetSid?: string,
  ) {
    const replay = opts?.requireReplayDedup === true && opts?.skipReplayDedup !== true;
    if (replay) {
      // Replay frames must keep their wire order: flush live deltas first.
      flushPendingText();
      if (targetSid && activeIdRef.current !== targetSid) {
        applyEventToSessionCache(targetSid, {
          type: 'text',
          content,
          message_id: ids?.messageId,
          part_id: ids?.partId,
          part_rev: ids?.partRev,
          seq: ids?.seq,
          insert_before_message_id: ids?.beforeMessageId,
        } as any);
        return;
      }
      setMessages({
        type: 'text',
        content,
        replay: true,
        messageId: ids?.messageId,
        partId: ids?.partId,
        partRev: ids?.partRev,
        recordSeq: ids?.seq,
        beforeMessageId: ids?.beforeMessageId,
      });
      return;
    }
    pendingTextSessionIdRef.current = targetSid ?? activeIdRef.current;
    pendingTextRef.current.push({
      content,
      messageId: ids?.messageId,
      partId: ids?.partId,
      partRev: ids?.partRev,
      recordSeq: ids?.seq,
      beforeMessageId: ids?.beforeMessageId,
    });
    if (textRafRef.current == null) {
      textRafRef.current = window.requestAnimationFrame(() => {
        textRafRef.current = null;
        flushPendingText();
      });
    }
  }

  // 命令输出以独立 system 消息追加进转录，与 assistant 消息分离。
  // 若流式 assistant 回复正在进行（busy），把 notice 插到它之前，
  // 确保 appendToLastAssistant 始终以真正的 assistant 气泡为最后一条。
  //
  // 插入位置不是永久身份：磁盘对账会用权威切片重建画布，没有身份的通知行
  // 会被当成“未落盘直播尾巴”拖到会话末尾（压缩标记逐轮跑到尾部就是这个）。
  // 通知是本地瞬态记录，但必须带一个落在锚点之后的 seq：既不需要 anchorId，
  /** 同一次压缩的完成提示可能同时来自服务端 system_notice 与 /compact CLI 返回：
   *  按结构化 `noticeKind === 'compaction'` 或 `eventId` 前缀判重，仅检查最近的
   *  turn 边界（遇到 user 行即停），避免跨语言文案脆弱猜测。 */
  function hasRecentCompactionNotice(msgs: Message[]): boolean {
    for (let i = msgs.length - 1; i >= 0; i--) {
      const m = msgs[i]!;
      if (m.role === 'user') return false;
      if (
        Array.isArray(m.parts) &&
        m.parts.some(
          (p) =>
            p.kind === 'notice' &&
            (p.noticeKind === 'compaction' ||
              (typeof p.eventId === 'string' && p.eventId.startsWith('compact:'))),
        )
      ) {
        return true;
      }
    }
    return false;
  }

  function pushCommandNotice(text: string, opts?: { forceTail?: boolean }) {
    const last = messagesRef.current[messagesRef.current.length - 1];
    setMessages({
      type: 'system',
      text,
      id: 'notice-' + randomUUID(),
      // 压缩标记是轮次边界事实，必须落在尾部，不能因为 compact 期间 busy=true
      // 被当成“流式回答前的提示”插到回答上方。
      beforeLastAssistant:
        !opts?.forceTail && !!last && last.role === 'assistant' && busyRef.current,
    });
    const currentSid = sessionId ?? activeIdRef.current;
    if (currentSid) {
      cacheActiveCanvasPreservingOlder(currentSid);
      scheduleCanvasCacheSave();
    }
  }

  /** sync 模式：压缩已提交（或已失败），撤回临时的“正在压缩…”占位行。 */
  function retireCompactPendingNotice() {
    const note = compactPendingNoteRef.current;
    if (!note) return;
    compactPendingNoteRef.current = null;
    setMessages({ type: 'removeWhere', predicate: (message) => message === note });
  }

  const slashCommandMap = useMemo(() => buildCommandMap(FRONTEND_COMMANDS), []);
  // Right-rail derivation only changes when the set of user rows changes, not
  // on every streamed text/reasoning token. The signature is cheap; the full
  // outline rebuild (label stripping + maps) is what we avoid.
  const userRowsSignature = useMemo(() => {
    let count = 0;
    let last: Message | undefined;
    for (const m of messages) {
      if (m.role === 'user') {
        count += 1;
        last = m;
      }
    }
    return `${count}:${last?.id ?? ''}:${last?.seq ?? ''}:${last?.sourceIndex ?? ''}`;
  }, [messages]);

  const turnNavItems = useMemo(
    () => {
      const rows = messagesRef.current;
      if (turnOutline.length > 0) {
        // The outline only carries a short label. Resolve the full question from
        // the loaded canvas messages so hover/search still see the whole text;
        // unloaded turns fall back to the label until their page is fetched.
        const fullByIndex = new Map<number, string>();
        const indexByMessageId = new Map<string, number>();
        for (const m of rows) {
          if (m.role !== 'user' || m.sourceIndex == null) continue;
          fullByIndex.set(m.sourceIndex, messageText(m));
          if (m.id) indexByMessageId.set(m.id, m.sourceIndex);
          // Pending/optimistic outlines may carry the client correlation id
          // while the canvas row is identified by its persisted message id (or
          // vice versa). Both map to the same physical anchor.
          if (m.clientInputId) indexByMessageId.set(m.clientInputId, m.sourceIndex);
        }
        return buildTurnNavItemsFromOutline(turnOutline)
          .map((item) => {
            // Identity first: the canvas row is the physical anchor. A stale
            // provisional outline index must never place the rail entry
            // somewhere the bubble is not.
            const resolved = item.messageId ? indexByMessageId.get(item.messageId) : undefined;
            if (resolved == null || resolved === item.index) {
              const fullText = fullByIndex.get(item.index);
              return fullText ? { ...item, fullText } : item;
            }
            const fullText = fullByIndex.get(resolved) ?? fullByIndex.get(item.index);
            return {
              ...item,
              id: turnNavId(item.messageId, resolved),
              index: resolved,
              ...(fullText ? { fullText } : {}),
            };
          })
          .sort((a, b) => a.index - b.index);
      }
      return buildTurnNavItems(
        rows.map((m) => ({
          role: m.role,
          text: messageText(m),
          sourceIndex: m.sourceIndex,
          id: m.id ?? m.clientInputId,
        })),
        historyOffsetRef.current,
      );
    },
    [turnOutline, userRowsSignature],
  );
  // 加载按钮只报「还没上画布的提问数」。旧口径把 tool/tool_result 原始行
  // 也算进去，长回合会显示成「还剩 568 条消息」，与用户看到的卡片数量严重不符。
  const unloadedTurnCount = useMemo(
    () => remainingUnloadedTurns(turnOutline, messagesRef.current),
    [turnOutline, userRowsSignature],
  );
  const [turnNavQuery, setTurnNavQuery] = useState('');
  const filteredTurnNavItems = useMemo(
    () => filterTurnNavItems(turnNavItems, turnNavQuery),
    [turnNavItems, turnNavQuery],
  );
  const [activeTurnId, setActiveTurnIdState] = useState<string | null>(null);
  const activeTurnIdRef = useRef<string | null>(null);
  const turnNavItemsRef = useRef(turnNavItems);
  turnNavItemsRef.current = turnNavItems;
  const turnNavPinUntilRef = useRef(0);
  const turnNavScrollCleanupRef = useRef<(() => void) | null>(null);
  /** Absolute turn offsets are scroll-invariant; only re-measure when the
   *  transcript height or the outline changes. Avoids O(turns) forced layout
   *  on every scroll event while the reader browses history. */
  const turnNavOffsetCacheRef = useRef<{ key: string; tops: Map<string, number> }>({
    key: '',
    tops: new Map(),
  });

  // Track whether the current workspace has any git repositories (single repo or multi-repo)
  const [hasGitRepos, setHasGitRepos] = useState<boolean>(false);
  const hasGitReposRef = useRef<boolean>(false);

  useEffect(() => {
    let unmounted = false;
    if (!effectiveWorkingDir) {
      setHasGitRepos(false);
      hasGitReposRef.current = false;
      return;
    }
    fetchGitRepos(effectiveWorkingDir)
      .then((res) => {
        if (unmounted) return;
        const hasGit = Array.isArray(res.repos) && res.repos.length > 0;
        setHasGitRepos(hasGit);
        hasGitReposRef.current = hasGit;
      })
      .catch(() => {
        if (!unmounted) {
          setHasGitRepos(false);
          hasGitReposRef.current = false;
        }
      });
    return () => {
      unmounted = true;
    };
  }, [effectiveWorkingDir]);

  // Right Inspector Panel: Multi-tab ('questions' | 'git' | 'terminal' | 'preview'), resizable, collapsible
  const [rightPanelTab, setRightPanelTabState] = useState<RightPanelTab>(() => {
    try {
      const saved = localStorage.getItem('jeikcode:right-panel-tab');
      if (isRightPanelTab(saved)) return saved;
    } catch {}
    return 'git';
  });
  const setRightPanelTab = (tab: RightPanelTab) => {
    setRightPanelTabState(tab);
    try {
      localStorage.setItem('jeikcode:right-panel-tab', tab);
    } catch {}
  };

  // 游标眼睛按钮悬停拖拽自动选中与打开
  const [eyeDragOver, setEyeDragOver] = useState(false);
  // 悬停只高亮、不展开：展开会立刻卸载浮动条并改变落点，真正的 drop 会落到别处
  //（甚至冒泡到主舞台打开主编辑区）。展开与打开统一放到 drop 里做。
  const handleEyeDragOver = (e: DragEvent) => {
    e.preventDefault();
    if (e.dataTransfer) {
      e.dataTransfer.dropEffect = 'copy';
    }
    setEyeDragOver(true);
  };
  const handleEyeDragLeave = () => {
    setEyeDragOver(false);
  };
  const handleEyeDrop = (e: DragEvent) => {
    e.preventDefault();
    e.stopPropagation();
    setEyeDragOver(false);
    setRightPanelTab('preview');
    setRightPanelCollapsed(false);
    try {
      const raw = e.dataTransfer?.getData('application/jeikcode-tab');
      const data = raw ? JSON.parse(raw) : (window as any).__jeikcode_dragged_tab;
      const targetPath = data?.filePath || e.dataTransfer?.getData('text/plain');
      if (targetPath) {
        window.dispatchEvent(
          new CustomEvent('jeikcode:preview:open_file', {
            detail: typeof data === 'object' && data?.filePath ? data : { filePath: targetPath },
          }),
        );
        return;
      }
      if (e.dataTransfer?.files && e.dataTransfer.files.length > 0) {
        for (let i = 0; i < e.dataTransfer.files.length; i++) {
          const file = e.dataTransfer.files[i];
          const p = (file as any).path || file.name;
          if (p) {
            window.dispatchEvent(
              new CustomEvent('jeikcode:preview:open_file', {
                detail: { filePath: p, fileName: file.name },
              }),
            );
          }
        }
      }
    } catch {}
  };

  // 拖拽在别处结束或被取消时，眼睛按钮可能已卸载收不到 dragleave：统一兜底清高亮。
  useEffect(() => {
    const reset = () => setEyeDragOver(false);
    window.addEventListener('dragend', reset);
    window.addEventListener('drop', reset);
    return () => {
      window.removeEventListener('dragend', reset);
      window.removeEventListener('drop', reset);
    };
  }, []);

  // 中间主区域拖拽文件支持（彻底杜绝桌面端与浏览器拖动时鼠标出现禁止/被Ban警告）
  const handleMainStageDragOver = (e: DragEvent) => {
    e.preventDefault();
    if (e.dataTransfer) {
      e.dataTransfer.dropEffect = 'copy';
    }
  };
  const handleMainStageDrop = (e: DragEvent) => {
    if (e.defaultPrevented) return;
    e.preventDefault();
    e.stopPropagation();
    try {
      const raw = e.dataTransfer?.getData('application/jeikcode-tab');
      const data = raw ? JSON.parse(raw) : (window as any).__jeikcode_dragged_tab;
      const targetPath = data?.filePath || e.dataTransfer?.getData('text/plain');
      if (targetPath && typeof targetPath === 'string' && targetPath.trim()) {
        window.dispatchEvent(new CustomEvent('jeikcode:open_file', { detail: { path: targetPath.trim() } }));
        return;
      }
      if (e.dataTransfer?.files && e.dataTransfer.files.length > 0) {
        for (let i = 0; i < e.dataTransfer.files.length; i++) {
          const file = e.dataTransfer.files[i];
          const p = (file as any).path || file.name;
          if (p) {
            window.dispatchEvent(new CustomEvent('jeikcode:open_file', { detail: { path: p } }));
          }
        }
      }
    } catch {}
  };

  const [rightPanelCollapsed, setRightPanelCollapsedState] = useState<boolean>(() => {
    try {
      const saved = localStorage.getItem('jeikcode:right-panel-collapsed');
      if (saved === 'false') return false;
      if (saved === 'true') return true;
      // 宽屏桌面默认展开：分支、改动、终端等参数首屏可见；窄屏和手机先保证对话宽度。
      return typeof window !== 'undefined' ? window.innerWidth < 1280 : true;
    } catch {}
    return true;
  });
  const setRightPanelCollapsed = (val: boolean) => {
    setRightPanelCollapsedState(val);
    try {
      localStorage.setItem('jeikcode:right-panel-collapsed', String(val));
    } catch {}
  };
  const rightPanelCollapsedRef = useRef(rightPanelCollapsed);
  rightPanelCollapsedRef.current = rightPanelCollapsed;
  // 欢迎页语义只看会话是否为空，不受当前主标签影响；landing 的显示条件另行计算。
  const isWelcomeSessionRef = useRef(true);
  const chatModifiedFileActionRef = useRef(chatModifiedFileAction);
  chatModifiedFileActionRef.current = chatModifiedFileAction;
  const chatOpenCwdRef = useRef('');
  chatOpenCwdRef.current = effectiveWorkingDir || cwd || '';
  const chatOpenSeqRef = useRef(0);
  const workingDiffRequests = useRef(new Map<string, object>());
  const handleOpenWorkingDiffRef = useRef<(file: GitStatusItem, staged: boolean, repoRoot?: string) => void>(() => {});

  // 桌面缩到手机宽度时，面板从双列退化为底部弹层：必须先收起，
  // 否则弹层会直接盖住整个对话。手机用户主动点开面板不受影响。
  useEffect(() => {
    if (typeof window === 'undefined') return;
    const mq = window.matchMedia('(max-width: 768px)');
    const onChange = (e: MediaQueryListEvent) => {
      if (e.matches) setRightPanelCollapsed(true);
    };
    mq.addEventListener('change', onChange);
    return () => mq.removeEventListener('change', onChange);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // 监听全局切右侧面板 Tab 事件 (如 AI 画布点击文件链接自动切至 preview 眼睛标签并展开)
  useEffect(() => {
    ensurePreviewOpenQueue();
    const handleSwitchRightTab = (e: CustomEvent<string>) => {
      const tab = e.detail;
      if (isRightPanelTab(tab)) {
        setRightPanelTab(tab);
        setRightPanelCollapsed(false);
      }
    };
    window.addEventListener('jeikcode:switch_right_tab', handleSwitchRightTab as EventListener);
    return () => window.removeEventListener('jeikcode:switch_right_tab', handleSwitchRightTab as EventListener);
  }, []);

  // 资源管理器打开路由：
  // - 欢迎页、或桌面端右侧真正折叠时 -> 主编辑器；
  // - 会话中右侧展开 -> 右侧预览；
  // - 移动端顶部常驻面板始终可见，不参与折叠判断。
  useEffect(() => {
    const handleExplorerOpen = (event: Event) => {
      const detail = (event as CustomEvent).detail || {};
      const filePath = detail.filePath;
      if (!filePath) return;
      const mobileDocked =
        typeof window !== 'undefined' && window.matchMedia('(max-width: 768px)').matches;
      const useMain = isWelcomeSessionRef.current || (!mobileDocked && rightPanelCollapsedRef.current);
      if (useMain) {
        window.dispatchEvent(
          new CustomEvent('jeikcode:open_file', {
            detail: { path: filePath, startLine: detail.line, endLine: detail.endLine },
          }),
        );
        return;
      }
      window.dispatchEvent(
        new CustomEvent('jeikcode:preview:open_file', {
          detail: {
            filePath,
            fileName: detail.fileName,
            startLine: detail.line,
            endLine: detail.endLine,
          },
        }),
      );
      window.dispatchEvent(new CustomEvent('jeikcode:switch_right_tab', { detail: 'preview' }));
    };
    window.addEventListener('jeikcode:explorer_open_file', handleExplorerOpen);
    return () => window.removeEventListener('jeikcode:explorer_open_file', handleExplorerOpen);
  }, []);

  // 聊天文件链接路由：默认预览遵循智能位置；模型回答中的已修改文件默认动作由系统设置决定。
  // 选择「查看 diff」时，右侧可见则在右侧 diff 打开，否则才落到主舞台 working diff。
  useEffect(() => {
    const handleChatOpen = async (event: Event) => {
      const detail = (event as CustomEvent).detail || {};
      const filePath = detail.filePath;
      if (!filePath) return;
      const fileName = detail.fileName;
      const startLine = detail.startLine ?? detail.line;
      const endLine = detail.endLine;
      const requestId = ++chatOpenSeqRef.current;
      const mobileDocked =
        typeof window !== 'undefined' && window.matchMedia('(max-width: 768px)').matches;
      const useMain = isWelcomeSessionRef.current || (!mobileDocked && rightPanelCollapsedRef.current);
      const openPreview = () => {
        if (requestId !== chatOpenSeqRef.current) return;
        if (useMain) {
          window.dispatchEvent(
            new CustomEvent('jeikcode:open_file', {
              detail: { path: filePath, startLine, endLine },
            }),
          );
          return;
        }
        window.dispatchEvent(
          new CustomEvent('jeikcode:preview:open_file', {
            detail: { filePath, fileName, startLine, endLine },
          }),
        );
        window.dispatchEvent(new CustomEvent('jeikcode:switch_right_tab', { detail: 'preview' }));
      };

      if (chatModifiedFileActionRef.current !== 'diff') {
        openPreview();
        return;
      }

      try {
        const changed = await lookupMarkdownGitFile(filePath, chatOpenCwdRef.current);
        if (requestId !== chatOpenSeqRef.current) return;
        if (!changed) {
          openPreview();
          return;
        }
        if (useMain) {
          handleOpenWorkingDiffRef.current(changed.file, changed.staged, changed.repoRoot);
          return;
        }
        window.dispatchEvent(
          new CustomEvent('jeikcode:preview:open_file', {
            detail: { filePath, fileName, startLine, endLine, viewMode: 'diff', changed },
          }),
        );
        window.dispatchEvent(new CustomEvent('jeikcode:switch_right_tab', { detail: 'preview' }));
      } catch {
        openPreview();
      }
    };
    window.addEventListener('jeikcode:chat_open_file', handleChatOpen);
    return () => window.removeEventListener('jeikcode:chat_open_file', handleChatOpen);
  }, []);

  const [rightPanelWidth, setRightPanelWidthState] = useState<number>(() => {
    try {
      const saved = localStorage.getItem('jeikcode:right-panel-width');
      if (saved) {
        const parsed = parseInt(saved, 10);
        if (parsed >= 200 && parsed <= 1200) return parsed;
      }
    } catch {}
    return 360;
  });

  // 浮动 Git / 提问入口：自由拖拽，但水平方向锚定到最近的视口边缘。
  // 页面缩放改的是布局视口宽度，保存绝对 left 会在缩放后留下巨大空隙；
  // 保存到“所贴边的距离”才能让贴右的工具条在缩放 / 改窗后继续贴住右边缘。
  const readWidgetViewport = () => {
    const zoom = getPageZoom() || 1.0;
    return {
      width: typeof window !== 'undefined' ? Math.round(window.innerWidth / zoom) : 0,
      height: typeof window !== 'undefined' ? Math.round(window.innerHeight / zoom) : 0,
    };
  };
  const [widgetPos, setWidgetPos] = useState<FloatingWidgetPos>(() => {
    const viewport = readWidgetViewport();
    try {
      const saved = parseFloatingWidgetPos(
        localStorage.getItem(FLOATING_WIDGET_POS_STORAGE_KEY),
        viewport,
      );
      if (saved) return saved;
      // 旧版只记录过顶部位置（横向坐标由当时的缩放比例临时算出），迁移时只继承顶部，
      // 横向回落到贴右，避免把旧缩放下算出的绝对 left 一起带进来。
      let legacyTop: number | null = null;
      const legacyRaw = localStorage.getItem(LEGACY_FLOATING_WIDGET_POS_KEY);
      if (legacyRaw) {
        const legacyTopValue = Number((JSON.parse(legacyRaw) as { top?: unknown })?.top);
        if (Number.isFinite(legacyTopValue)) legacyTop = legacyTopValue;
      }
      if (legacyTop == null) {
        const topOnly = parseInt(localStorage.getItem(LEGACY_FLOATING_WIDGET_TOP_KEY) ?? '', 10);
        if (Number.isFinite(topOnly)) legacyTop = topOnly;
      }
      if (legacyTop != null) {
        return clampFloatingWidgetPos(
          { edge: 'right', offset: FLOATING_WIDGET_EDGE_GAP, top: legacyTop },
          viewport,
        );
      }
    } catch {}
    return { edge: 'right', offset: FLOATING_WIDGET_EDGE_GAP, top: 130 };
  });
  const widgetPosRef = useRef(widgetPos);
  widgetPosRef.current = widgetPos;

  const handleWidgetMouseDown = (e: MouseEvent | TouchEvent) => {
    e.preventDefault();
    e.stopPropagation();
    const point = 'touches' in e ? (e as TouchEvent).touches[0] : (e as MouseEvent);
    if (!point) return;
    const startX = point.clientX;
    const startY = point.clientY;
    const start = widgetPosRef.current;
    const rail = (e.currentTarget as HTMLElement).closest('.draggable-floating-widget') as HTMLElement | null;
    const size = {
      width: rail?.offsetWidth ?? FLOATING_WIDGET_SIZE.width,
      height: rail?.offsetHeight ?? FLOATING_WIDGET_SIZE.height,
    };
    // 拖拽结束时可能还有一次 move 尚未提交到 state，直接记住最后一次计算结果。
    let latest = start;

    const onMove = (moveEv: MouseEvent | TouchEvent) => {
      const cur = 'touches' in moveEv ? (moveEv as TouchEvent).touches[0] : (moveEv as MouseEvent);
      if (!cur) return;
      const zoom = getPageZoom() || 1.0;
      latest = moveFloatingWidget(
        start,
        (cur.clientX - startX) / zoom,
        (cur.clientY - startY) / zoom,
        readWidgetViewport(),
        size,
      );
      setWidgetPos(latest);
    };

    const onEnd = () => {
      document.body.style.userSelect = '';
      window.removeEventListener('mousemove', onMove as any);
      window.removeEventListener('mouseup', onEnd);
      window.removeEventListener('touchmove', onMove as any);
      window.removeEventListener('touchend', onEnd);
      try {
        localStorage.setItem(FLOATING_WIDGET_POS_STORAGE_KEY, JSON.stringify(latest));
      } catch {}
    };

    document.body.style.userSelect = 'none';
    window.addEventListener('mousemove', onMove as any);
    window.addEventListener('mouseup', onEnd);
    window.addEventListener('touchmove', onMove as any, { passive: false });
    window.addEventListener('touchend', onEnd);
  };

  useEffect(() => {
    const clamp = () => {
      const next = clampFloatingWidgetPos(widgetPosRef.current, readWidgetViewport());
      if (next === widgetPosRef.current) return;
      widgetPosRef.current = next;
      setWidgetPos(next);
      // 夹取后的位置才是下一次渲染的真实坐标，顺手落盘避免重载后再次越界。
      try {
        localStorage.setItem(FLOATING_WIDGET_POS_STORAGE_KEY, JSON.stringify(next));
      } catch {}
    };
    window.addEventListener('resize', clamp);
    window.addEventListener('jeikcode:zoom_change', clamp);
    clamp();
    return () => {
      window.removeEventListener('resize', clamp);
      window.removeEventListener('jeikcode:zoom_change', clamp);
    };
  }, []);

  const setRightPanelWidth = (w: number) => {
    const clamped = Math.max(200, Math.min(1200, Math.round(w)));
    setRightPanelWidthState(clamped);
  };


  // Git refresh trigger (incremented when turn finishes, branch switches,
  // or a tool that can change the worktree / index has just finished).
  const isRightPanelVisible = !rightPanelCollapsed;
  const [gitRefreshTrigger, setGitRefreshTrigger] = useState(0);
  const scheduleGitRefresh = (immediate = false) => {
    if (!isRightPanelVisible || rightPanelTab !== 'git') return;
    gitStore.scheduleRefresh(effectiveWorkingDir, { immediate });
    if (immediate) {
      setGitRefreshTrigger((n) => n + 1);
    }
  };

  // 终端活跃标签页数量与预览/差异标签页数量（角标与提问历史对齐）
  const [terminalCount, setTerminalCount] = useState<number>(() =>
    getSavedTerminalCount(effectiveWorkingDir || cwd),
  );
  const [previewCount, setPreviewCount] = useState<number>(() =>
    getSavedPreviewCount(effectiveWorkingDir || cwd),
  );
  useEffect(() => {
    setTerminalCount(getSavedTerminalCount(effectiveWorkingDir || cwd));
    setPreviewCount(getSavedPreviewCount(effectiveWorkingDir || cwd));
  }, [effectiveWorkingDir, cwd]);
  useEffect(() => {
    const handleRemoteUpdate = () => {
      setTerminalCount(getSavedTerminalCount(effectiveWorkingDir || cwd));
    };
    window.addEventListener('jeikcode:terminal:remote_updated', handleRemoteUpdate);
    return () => {
      window.removeEventListener('jeikcode:terminal:remote_updated', handleRemoteUpdate);
    };
  }, [effectiveWorkingDir, cwd]);

  // 订阅项目全局 Git 状态（仅在展开 Git 面板时触发冷启动主动刷新）
  const [gitProjectState, setGitProjectState] = useState<GitProjectState>(() =>
    gitStore.getState(effectiveWorkingDir),
  );
  useEffect(() => {
    setGitProjectState(gitStore.getState(effectiveWorkingDir));
    if (effectiveWorkingDir && isRightPanelVisible && rightPanelTab === 'git') {
      gitStore.scheduleRefresh(effectiveWorkingDir, { immediate: true });
    }
    return gitStore.subscribe(effectiveWorkingDir, setGitProjectState);
  }, [effectiveWorkingDir, isRightPanelVisible, rightPanelTab]);

  const gitChangedCount = useMemo(() => {
    if (!gitProjectState || !gitProjectState.gitStatus) return 0;
    const staged = gitProjectState.gitStatus.staged?.length ?? 0;
    const unstaged = gitProjectState.gitStatus.unstaged?.length ?? 0;
    const untracked = gitProjectState.gitStatus.untracked?.length ?? 0;
    return staged + unstaged + untracked;
  }, [gitProjectState]);

  // Auto-refresh Git state whenever turnNavItems length changes or turns complete
  useEffect(() => {
    setGitRefreshTrigger((n) => n + 1);
  }, [turnNavItems.length]);

  const prevLoadingRef = useRef(loading);
  useEffect(() => {
    if (prevLoadingRef.current && !loading) {
      setGitRefreshTrigger((n) => n + 1);
    }
    prevLoadingRef.current = loading;
  }, [loading]);

  const stageRef = useRef<HTMLDivElement>(null);
  const isResizingRef = useRef(false);

  // 拖动期间只改舞台的 CSS 变量，不动 state：Chat 是巨型组件，若每个 pointermove
  // 都 setState，会把整条时间线重渲染几十次并反复强制布局。松手才提交一次。
  const handleResizerPointerDown = (e: PointerEvent) => {
    if (e.pointerType === 'mouse' && e.button !== 0) return;
    e.preventDefault();
    const stage = stageRef.current;
    if (!stage) return;
    const handle = e.currentTarget as HTMLElement | null;
    let lastWidth = Math.max(
      200,
      Math.min(1200, Math.round(stage.getBoundingClientRect().right - e.clientX)),
    );
    isResizingRef.current = true;
    handle?.classList.add('resizing');
    document.body.style.cursor = 'col-resize';
    document.body.style.userSelect = 'none';

    const apply = (clientX: number) => {
      const rect = stage.getBoundingClientRect();
      lastWidth = Math.max(200, Math.min(1200, Math.round(rect.right - clientX)));
      stage.style.setProperty('--right-panel-width', `${lastWidth}px`);
    };

    const onMove = (moveEvent: PointerEvent) => {
      if (isResizingRef.current) apply(moveEvent.clientX);
    };

    const finish = () => {
      if (!isResizingRef.current) return;
      isResizingRef.current = false;
      handle?.classList.remove('resizing');
      document.body.style.cursor = '';
      document.body.style.userSelect = '';
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', finish);
      window.removeEventListener('pointercancel', finish);
      window.removeEventListener('blur', finish);
      setRightPanelWidth(lastWidth);
      try {
        localStorage.setItem('jeikcode:right-panel-width', String(lastWidth));
      } catch {}
    };

    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', finish);
    window.addEventListener('pointercancel', finish);
    window.addEventListener('blur', finish);
  };

  // 面板宽度走 CSS 变量而不是 JSX style：拖动中即使因流式输出重渲染，
  // 也不会把正在拖的宽度覆盖回旧值。
  useEffect(() => {
    if (isResizingRef.current) return;
    stageRef.current?.style.setProperty('--right-panel-width', `${rightPanelWidth}px`);
  });

  // Open Diff Tabs (VSCode style tabs for inspecting commit file diffs)
  const [internalDiffTabs, setInternalDiffTabs] = useState<OpenDiffTab[]>([]);
  const diffTabs = externalDiffTabs ?? internalDiffTabs;
  const setDiffTabs = externalSetDiffTabs ?? setInternalDiffTabs;

  const [internalActiveMainTabId, setInternalActiveMainTabId] = useState<string>('chat');
  const activeMainTabId = externalActiveMainTabId ?? internalActiveMainTabId;
  useEffect(() => { timelineFollow.changed(); }, [activeMainTabId, timelineFollow]);
  const setActiveMainTabId = externalSetActiveMainTabId ?? setInternalActiveMainTabId;

  useEffect(() => {
    const openCommit = (event: Event) => {
      const detail = (event as CustomEvent).detail;
      if (typeof detail?.hash !== 'string' || !detail.hash.trim() || (detail.cwd != null && typeof detail.cwd !== 'string')) return;
      const hash = detail.hash.trim();
      const repoCwd = detail.cwd || cwd || undefined;
      const id = `commit:${JSON.stringify([repoCwd || '', hash])}`;
      setDiffTabs((tabs: OpenDiffTab[]) => tabs.some((tab) => tab.id === id) ? tabs : [...tabs, {
        id, type: 'commit' as const, commitHash: hash, commitShortHash: hash.slice(0, 8), commitCwd: repoCwd,
        commitMessage: '', filePath: hash, fileName: hash.slice(0, 8), fileStatus: 'C', diffText: '', loading: false,
      }]);
      setActiveMainTabId(id);
    };
    window.addEventListener('jeikcode:open_commit', openCommit);
    return () => window.removeEventListener('jeikcode:open_commit', openCommit);
  }, [cwd, setDiffTabs, setActiveMainTabId]);

  const handleOpenFileDiff = async (commit: GitCommitItem, file: GitCommitFile, repoRoot?: string) => {
    const projectRoot = effectiveWorkingDir || cwd || '';
    const fullRelativePath = getRelativePathToProject(file.path, repoRoot, projectRoot);
    const tabId = `${commit.short_hash}:${fullRelativePath}`;
    const targetCwd = repoRoot || cwd;
    const existing = diffTabs.find((t) => t.id === tabId);
    if (existing) {
      setActiveMainTabId(tabId);
      return;
    }

    const fileName = file.path.split('/').pop() || file.path;
    const newTab: OpenDiffTab = {
      id: tabId,
      commitHash: commit.hash,
      commitShortHash: commit.short_hash,
      commitMessage: commit.message,
      filePath: fullRelativePath,
      fileName,
      fileStatus: file.status,
      diffText: '',
      loading: true,
    };

    setDiffTabs((prev: OpenDiffTab[]) => [...prev, newTab]);
    setActiveMainTabId(tabId);

    try {
      const res = await fetchGitFileDiff(commit.hash, file.path, targetCwd);
      setDiffTabs((prev: OpenDiffTab[]) =>
        prev.map((t: OpenDiffTab) => (t.id === tabId ? { ...t, diffText: res.diff, loading: false } : t))
      );
    } catch (err: any) {
      setDiffTabs((prev: OpenDiffTab[]) =>
        prev.map((t: OpenDiffTab) =>
          t.id === tabId ? { ...t, diffText: `Error: ${err?.message || 'Failed to load diff'}`, loading: false } : t
        )
      );
    }
  };

  const handleOpenWorkingDiff = async (file: GitStatusItem, staged: boolean, repoRoot?: string) => {
    const projectRoot = effectiveWorkingDir || cwd || '';
    const fullRelativePath = getRelativePathToProject(file.path, repoRoot, projectRoot);
    const tabId = `working:${staged ? 'staged' : 'unstaged'}:${fullRelativePath}`;
    const targetCwd = repoRoot || cwd;
    const request = {};
    workingDiffRequests.current.set(tabId, request);

    const fileName = file.path.split('/').pop() || file.path;
    const newTab: OpenDiffTab = {
      id: tabId,
      commitHash: staged ? 'STAGED' : 'WORKING',
      commitShortHash: staged ? 'Staged' : 'Working Tree',
      commitMessage: staged ? t('git.stagedChanges') : t('git.workingTree'),
      filePath: fullRelativePath,
      fileName,
      fileStatus: file.status === '?' ? 'U' : file.status,
      diffText: '',
      loading: true,
    };

    setDiffTabs((prev: OpenDiffTab[]) =>
      prev.some((tab) => tab.id === tabId)
        ? prev.map((tab) => (tab.id === tabId ? newTab : tab))
        : [...prev, newTab],
    );
    setActiveMainTabId(tabId);

    try {
      const res = await fetchGitWorkingDiff(file.path, staged, targetCwd);
      if (workingDiffRequests.current.get(tabId) !== request) return;
      setDiffTabs((prev: OpenDiffTab[]) =>
        prev.map((t: OpenDiffTab) => (t.id === tabId ? { ...t, diffText: res.diff, loading: false } : t))
      );
    } catch (err: any) {
      if (workingDiffRequests.current.get(tabId) !== request) return;
      setDiffTabs((prev: OpenDiffTab[]) =>
        prev.map((t: OpenDiffTab) =>
          t.id === tabId ? { ...t, diffText: `Error: ${err?.message || 'Failed to load diff'}`, loading: false } : t
        )
      );
    }
  };
  handleOpenWorkingDiffRef.current = handleOpenWorkingDiff;

  const handleCloseDiffTab = (tabId: string) => {
    workingDiffRequests.current.delete(tabId);
    const closing = diffTabs.find((t: OpenDiffTab) => t.id === tabId);
    if (closing?.type === 'editor' && closing.filePath) {
      dropEditorTabSnapshot(mainEditorStateKey(closing.filePath));
    }
    setDiffTabs((prev: OpenDiffTab[]) => {
      const next = prev.filter((t: OpenDiffTab) => t.id !== tabId);
      if (activeMainTabId === tabId) {
        if (next.length > 0) {
          setActiveMainTabId(next[next.length - 1]!.id);
        } else {
          setActiveMainTabId('chat');
        }
      }
      return next;
    });
  };
  function setActiveTurnId(id: string | null) {
    activeTurnIdRef.current = id;
    setActiveTurnIdState(id);
  }
  function syncTurnNavFromScroll() {
    if (Date.now() < turnNavPinUntilRef.current) return;
    const root = scrollRef.current;
    const items = turnNavItemsRef.current;
    if (!root || items.length === 0) return;
    const rootRect = root.getBoundingClientRect();
    const cacheKey = `${root.scrollHeight}|${items.length}`;
    if (turnNavOffsetCacheRef.current.key !== cacheKey) {
      turnNavOffsetCacheRef.current = { key: cacheKey, tops: new Map() };
    }
    const tops = turnNavOffsetCacheRef.current.tops;
    const next = resolveActiveTurnId(
      items,
      (id) => {
        const cached = tops.get(id);
        if (cached !== undefined) return cached;
        const el = root.querySelector(`[data-turn-nav="${id}"]`);
        if (!el) return undefined;
        const top = el.getBoundingClientRect().top - rootRect.top + root.scrollTop;
        tops.set(id, top);
        return top;
      },
      { scrollTop: root.scrollTop, clientHeight: root.clientHeight, scrollHeight: root.scrollHeight },
    );
    if (next && next !== activeTurnIdRef.current) setActiveTurnId(next);
  }
  function rememberTurnOutline(
    text: string,
    index: number,
    ordinal: number,
    id?: string,
    targetSid?: string,
  ) {
    const clean = stripSteerEnvelopeForDisplay(stripInjectedRemindersForDisplay(text));
    const compact = compactTurnNavText(clean);
    if (!compact) return;
    const sid = targetSid ?? activeIdRef.current ?? sessionId;
    const entry: SessionTurnOutline = {
      ordinal,
      index,
      label: compact,
      provisional: true,
      ...(id ? { id } : {}),
    };
    const merge = (prev: SessionTurnOutline[]): SessionTurnOutline[] => {
      // 身份优先：同一落盘 id 只允许一条；index 只是“这次没拿到 id”时的兜底。
      if (id) {
        const idx = prev.findIndex((item) => item.id === id);
        if (idx >= 0) {
          const existing = prev[idx]!;
          // The durable pending projection is now superseded by the persisted
          // row: clear the badge without changing the already-rendered anchor.
          if (!existing.pending) return prev;
          const next = prev.slice();
          next[idx] = {
            ...existing,
            pending: false,
            provisional: true,
            ...(compact.length > existing.label.length ? { label: compact } : {}),
          };
          return next;
        }
      }
      if (!id && prev.some((item) => item.index === index)) return prev;
      return [...prev, entry].sort((a, b) => a.index - b.index);
    };
    if (!sid) {
      setTurnOutline((prev) => merge(prev));
      return;
    }
    const isActive = sid === activeIdRef.current;
    if (isActive) {
      setTurnOutline((prev) => {
        const next = merge(prev);
        // Keep the ref/map in lockstep with state so cache writes in the same
        // tick already contain this row (the old 800ms debounce could race).
        turnOutlineRef.current = next;
        turnOutlineBySessionRef.current.set(sid, next);
        return next;
      });
      return;
    }
    const prev = turnOutlineBySessionRef.current.get(sid) ?? [];
    const next = merge(prev);
    if (next !== prev) turnOutlineBySessionRef.current.set(sid, next);
  }

  /** A folded steer supersedes its durable pending input row. */
  function forgetPendingTurnOutline(
    targetSid: string | null | undefined,
    inputId: string | null | undefined,
  ) {
    if (!inputId) return;
    const sid = targetSid ?? activeIdRef.current ?? sessionId;
    if (!sid) return;
    const remove = (prev: SessionTurnOutline[]) =>
      prev.filter((turn) => !(turn.pending === true && turn.id === inputId));
    if (sid === activeIdRef.current) {
      setTurnOutline((prev) => {
        const next = remove(prev);
        if (next.length === prev.length) return prev;
        turnOutlineRef.current = next;
        turnOutlineBySessionRef.current.set(sid, next);
        return next;
      });
      return;
    }
    const prev = turnOutlineBySessionRef.current.get(sid) ?? [];
    const next = remove(prev);
    if (next.length !== prev.length) {
      turnOutlineBySessionRef.current.set(sid, next);
    }
  }

  /** Cancelling a steer retires its local provisional outline immediately. */
  function forgetCancelledSteerOutline(
    targetSid: string | null | undefined,
    q: QueuedMessage,
  ) {
    const sid = targetSid ?? activeIdRef.current ?? sessionId;
    if (!sid) return;
    const ids = new Set<string>();
    if (q.clientInputId) ids.add(q.clientInputId);
    if (q.id != null) ids.add(String(q.id));
    if (ids.size === 0) return;
    const remove = (prev: SessionTurnOutline[]) => removeOutlineRowsById(
      prev,
      ids,
      (turn) => turn.provisional === true || turn.pending === true,
    );
    if (sid === activeIdRef.current) {
      setTurnOutline((prev) => {
        const next = remove(prev);
        if (next === prev) return prev;
        turnOutlineRef.current = next;
        turnOutlineBySessionRef.current.set(sid, next);
        return next;
      });
      return;
    }
    const prev = turnOutlineBySessionRef.current.get(sid) ?? [];
    const next = remove(prev);
    if (next !== prev) turnOutlineBySessionRef.current.set(sid, next);
  }

  /** A real user echo/persisted row supersedes its pending-input projection. */
  function clearPendingInputFlag(rows: Message[], id: string | null | undefined): Message[] {
    if (!id) return rows;
    let changed = false;
    const next = rows.map((message) => {
      if (
        message.role === 'user' &&
        message.pendingInput &&
        (message.id === id || message.clientInputId === id)
      ) {
        changed = true;
        return { ...message, pendingInput: undefined };
      }
      return message;
    });
    return changed ? next : rows;
  }

  function nextTurnNavIndex(current: Message[] = messagesRef.current): number {
    let next = historyTotalRef.current;
    for (const message of current) {
      if (message.sourceIndex != null) next = Math.max(next, message.sourceIndex + 1);
    }
    for (const item of turnNavItemsRef.current) next = Math.max(next, item.index + 1);
    return next;
  }

  /** Oldest server display seq on the canvas (legacy rows may have none). */
  function oldestDisplaySeq(rows: Array<{ seq?: number }>): number | undefined {
    for (const row of rows) {
      if (typeof row.seq === 'number') return row.seq;
    }
    return undefined;
  }

  /** 首行真实的后端整数 Display seq；绝不读取本地插值小数，也不越过旧历史头行错取后排 seq。 */
  function oldestAuthenticServerSeq(rows: Array<{ serverSeq?: number }>): number | undefined {
    const s = rows[0]?.serverSeq;
    return typeof s === 'number' && Number.isInteger(s) && s > 0 ? s : undefined;
  }

  function nextOutlineOrdinal(): number {
    const outline = turnNavItemsRef.current;
    return (outline[outline.length - 1]?.ordinal ?? -1) + 1;
  }

  function foldSteeredInputs(
    inputs: { text: string; display_text?: string; images?: ImageData[]; message_id?: string; created_at?: number }[],
    clientInputIds?: Array<string | null>,
    targetSessionId?: string,
    timestamps?: Array<number | null | undefined>,
    opts?: { replay?: boolean; anchor?: TurnUserAnchor; skipQueued?: boolean; skipLedger?: boolean; seq?: number },
  ) {
    const steeredInputs = (inputs ?? []).map((input) => ({
      text: stripSteerEnvelopeForDisplay(input.display_text ?? input.text ?? ''),
      images: input.images ?? [],
      // 内核回传的落盘消息 id（优先于本地 client id，让 id 收敛不依赖文本启发）
      messageId: input.message_id,
    }));
    if (steeredInputs.length === 0) return;

    const sid = targetSessionId || activeIdRef.current;
    const isCurrentView = !!sid && activeIdRef.current === sid;
    // The kernel folded these inputs: retire the durable pending projection by
    // the same client id (the persisted row carries its own kernel id).
    for (let i = 0; i < steeredInputs.length; i++) {
      forgetPendingTurnOutline(sid, clientInputIds?.[i] ?? null);
      forgetPendingTurnOutline(sid, steeredInputs[i]?.messageId ?? null);
    }

    // 1. 从排队消息 queued 中移除已被内核 fold 的转向消息，并暂存其携带的多模态原图
    const matchedQueuedItems: (QueuedMessage | undefined)[] = [];
    const updateQueuedList = (prevQueued: QueuedMessage[]): QueuedMessage[] => {
      let nextQueued = prevQueued.slice();
      for (let i = 0; i < steeredInputs.length; i++) {
        const s = steeredInputs[i];
        const clean = s.text.trim();
        const cid = clientInputIds?.[i];
        // Prefer stable identity. Text is only a fallback when exactly one card matches.
        let matchIdx = cid ? nextQueued.findIndex((q) => q.clientInputId === cid) : -1;
        if (matchIdx < 0) {
          const textMatches = nextQueued
            .map((q, index) => ({ q, index }))
            .filter(({ q }) => q.text.trim() === clean);
          if (textMatches.length === 1) matchIdx = textMatches[0]!.index;
        }
        if (matchIdx >= 0) {
          matchedQueuedItems.push(nextQueued[matchIdx]);
          nextQueued.splice(matchIdx, 1);
        } else {
          matchedQueuedItems.push(undefined);
        }
      }
      return nextQueued;
    };

    if (sid && opts?.skipQueued) {
      // 跨端广播回写缓存时：只借本地卡片补齐原图/时间戳，不修改也不回写队列 ——
      // 队列真相在后端，此时回写可能把对端刚落地的卡片覆盖掉。
      updateQueuedList(queuedBySessionRef.current.get(sid) ?? []);
    } else {
      if (sid) {
        updateQueuedForSession(sid, updateQueuedList);
      }
      if (isCurrentView) {
        setQueued(updateQueuedList);
      }
    }

    // 2. 将转向消息作为真实普通用户消息发送并追加到会话中，并在其后紧跟新的 assistant 占位
    const foldIntoMessageList = (prev: Message[]): Message[] => {
      // 幂等折叠：`steered` 帧与全局 `steer_folded` 广播会先后到达；第二次折叠
      // 若没有任何行变化必须返回原数组，避免触发多余的整表 replace / 滚动交换事务。
      let next = prev;
      const ensureCopy = () => {
        if (next === prev) next = prev.slice();
        return next;
      };
      // A pending-input bubble (admitted but not folded) is replaced by the
      // persisted steer row; never leave both on the canvas.
      const pendingIds = new Set<string>();
      for (const inputId of clientInputIds ?? []) if (inputId) pendingIds.add(inputId);
      for (const s of steeredInputs) if (s.messageId) pendingIds.add(s.messageId);
      if (pendingIds.size > 0) {
        const filtered = next.filter(
          (message) =>
            !(message.role === 'user' && message.pendingInput && message.id && pendingIds.has(message.id)),
        );
        if (filtered.length !== next.length) next = filtered;
      }
      const now = Date.now();
      // 回放 / 跨流广播补回的转向：只在「锚点之后没有任何助手内容」时才插回中间。
      // 锚点自身不可靠（它只是上一条真正上屏的帧），一旦后面还跟着同一批工具卡 /
      // 同一轮回答，插进去就会把 `Read / Read` 劈成两段——两台端因此渲染出不同顺序。
      // 老协议定位不到时追加到尾部：晚一位可以接受，插中间是可见错误。
      //
      // 服务端权威锚点（`anchor_message_id`）是身份契约：锚点不在当前窗口里，说明
      // 这条转向属于已加载切片之上。绝不能把它追加到尾部（这正是 B 端刷新/中途
      // 进入后“转向气泡掉到用户消息下面、回合结束才恢复”的根因）；队列卡照常消费，
      // 画布位置留给磁盘转录/服务端大纲，绝不做位置兜底。
      const decision = decideSteerPaint(next, opts?.anchor, opts?.replay === true);
      let insertion = decision.at;
      // One deferred batch per steered event, not one entry per input: retrying
      // the whole batch keeps click order and lets already-painted rows no-op.
      let deferredBatchQueued = false;
      for (let i = 0; i < steeredInputs.length; i++) {
        const s = steeredInputs[i];
        let cleanText = s.text.trim();
        const matchedItem = matchedQueuedItems[i];
        // 优先保留多模态原图（避免纯文本模型经过 VL 预处理后丢失图片实体展示）
        const resolvedImages = (s.images && s.images.length > 0)
          ? s.images
          : (matchedItem?.images && matchedItem.images.length > 0)
            ? matchedItem.images
            : undefined;

        // 若为纯图片转向，剥离占位文案，直接以纯图片气泡展示
        if (
          (cleanText === '（用户附加了新的图片）' || cleanText === '(The user attached image(s))') &&
          resolvedImages &&
          resolvedImages.length > 0
        ) {
          cleanText = '';
        }

        if (!cleanText && (!resolvedImages || resolvedImages.length === 0)) continue;

        const steerId = s.messageId ?? clientInputIds?.[i] ?? undefined;
        const alreadyPresentByIdentity = !!steerId && next.some(
          (m) => m.role === 'user' && (m.id === steerId || m.clientInputId === steerId),
        );
        // TUI-originated steers can be replayed before/without a matching client id.
        // If the persisted steer bubble is already on the canvas, never paint a
        // second tail copy on refresh (the known duplicate-steer-card bug).
        const alreadyPresentBySteerText = next.some((m) => {
          if (m.role !== 'user' || m.isSteer !== true) return false;
          const rowText = (m.parts ?? [])
            .map((part) => (part.kind === 'text' ? part.text || '' : ''))
            .join('');
          return userTextsMatch(visibleUserText(rowText), visibleUserText(cleanText));
        });
        const alreadyPresent = alreadyPresentByIdentity || alreadyPresentBySteerText;
        if (alreadyPresent) {
          // 乐观气泡已存在（本地发送时已画）：清 pending 标记 + 采纳落盘身份，
          // 让后续刷新/切换/回放按 id 收敛，而非回退文本启发。
          const storedId = s.messageId;
          // 唯一性守卫：同一个落盘 id 绝不贴到第二条消息上。
          const adoptStoredId = !!storedId && !next.some((other) => other.id === storedId);
          let anchorIndex: number | undefined;
          let patchedAny = false;
          const patchedRows = next.map((m) => {
            const isMatch =
              !!steerId && m.role === 'user' && (m.id === steerId || m.clientInputId === steerId);
            if (isMatch) {
              anchorIndex = m.sourceIndex;
              const nextImages = m.images && m.images.length > 0 ? m.images : resolvedImages;
              const idChanged = adoptStoredId && m.id !== storedId;
              const needsPatch =
                m.isSteer !== true ||
                m.pendingSteerId !== undefined ||
                idChanged ||
                nextImages !== m.images;
              if (!needsPatch) return m;
              patchedAny = true;
              const patched: Message = {
                ...m,
                images: nextImages,
                // 回声可能先于 `steered` 到达并由普通 user 路径创建；fold 回执必须
                // 补上转向身份，否则卡片样式与后续合并都会把它当普通提问。
                isSteer: true,
                pendingSteerId: undefined,
              };
              if (idChanged && storedId) patched.id = storedId;
              return patched;
            }
            if (m.pendingSteerId !== undefined) {
              patchedAny = true;
              return { ...m, pendingSteerId: undefined };
            }
            return m;
          });
          if (patchedAny) next = patchedRows;
          // 气泡在画布上不等于右栏有它：刷新/回放补齐的画布行也要补大纲。
          if (sid && anchorIndex != null) {
            rememberTurnOutline(
              cleanText || (resolvedImages && resolvedImages.length > 0 ? '[图片]' : ''),
              anchorIndex,
              nextOutlineOrdinal(),
              steerId,
              sid,
            );
          }
          continue;
        }

        if (decision.defer) {
          // Anchor row is outside this window. The steer is already folded and its
          // queue card was consumed above; do not paint a tail copy or a tail
          // outline. Remember the batch and retry when the anchor row appears.
          if (!deferredBatchQueued && sid && opts?.anchor) {
            const key = steeredInputs
              .map((input, idx) => `${input.messageId ?? clientInputIds?.[idx] ?? input.text}`)
              .join('\u0001');
            const deferred = deferredSteersBySessionRef.current.get(sid) ?? [];
            if (!deferred.some((entry) => entry.key === key)) {
              deferred.push({
                key,
                inputs: steeredInputs.map((input, idx) => ({
                  text: input.text,
                  images: input.images.length > 0 ? input.images : matchedQueuedItems[idx]?.images,
                  message_id: input.messageId,
                  created_at: timestamps?.[idx] ?? matchedQueuedItems[idx]?.createdAt,
                })),
                clientInputIds,
                timestamps,
                anchor: opts.anchor,
              });
              deferredSteersBySessionRef.current.set(sid, deferred);
            }
            deferredBatchQueued = true;
          }
          continue;
        }

        const turnIndex = nextTurnNavIndex(next);
        const turnOrdinal = nextOutlineOrdinal();
        if (sid) {
          // 当前视图与后台会话都必须记大纲：后台会话切回来时不能只看到气泡、
          // 看不到右栏条目。id 是唯一身份，index 只作展示坐标。
          rememberTurnOutline(
            cleanText || '[图片]',
            turnIndex,
            turnOrdinal,
            s.messageId ?? clientInputIds?.[i] ?? undefined,
            sid,
          );
        }

        const resolvedSteerId = s.messageId ?? clientInputIds?.[i] ?? undefined;
        const resolvedClientInputId = clientInputIds?.[i] ?? s.messageId ?? undefined;
        const userRow: Message = {
          role: 'user',
          parts: [{ kind: 'text', text: cleanText }],
          images: resolvedImages,
          ts: timestamps?.[i] ?? matchedItem?.createdAt ?? now,
          isSteer: true,
          // 不写 seq：渲染顺序只认数组因果序，`seq` 仅用于分页/身份。
          // 旧实现在中间插入时捏造夹心 seq，一旦与磁盘坐标系混排就会把整段搬到开头。
          // 内核身份优先；旧 daemon 无此字段时退回本地 client id。
          id: resolvedSteerId,
          ...(resolvedClientInputId ? { clientInputId: resolvedClientInputId } : {}),
        };
        // Working is transient UI; no empty assistant row is persisted or
        // inserted. The first text/tool frame opens the real assistant row.
        if (insertion >= 0) {
          ensureCopy().splice(insertion, 0, userRow);
          insertion += 1;
        } else {
          const list = ensureCopy();
          const tail = list[list.length - 1];
          if (tail && tail.role === 'assistant' && (!tail.parts || tail.parts.length === 0)) {
            list.pop();
          }
          list.push(userRow);
        }
      }
      return next;
    };

    if (isCurrentView) {
      const prevRows = messagesRef.current;
      const next = foldIntoMessageList(prevRows);
      if (next !== prevRows) {
        const follow = timelineFollowRef.current;
        follow?.beginSwap();
        setMessages({ type: 'replace', rows: next });
        follow?.endSwap();
        const normalizedNext = messagesRef.current;
        if (sid) {
          const cachedNext = unionOlderHistory(normalizedNext, messageCacheRef.current.get(sid));
          messageCacheRef.current.set(sid, cachedNext);
          const ph = activeSession?.project_hash || projectHashBySessionRef.current.get(sid) || viewedProjectHashRef.current || '';
          if (ph) {
            const currentOutline = turnOutlineRef.current.length > 0 ? turnOutlineRef.current : (turnOutlineBySessionRef.current.get(sid) ?? []);
            commitCanvasCache(ph, sid, {
              messages: cachedNext,
              todos: activeTodosRef.current,
              turns: currentOutline,
              tokenUsage: cachedTokenUsageFor(sid),
            });
          }
        }
      }
    } else if (sid) {
      const msgs = messageCacheRef.current.get(sid) ?? [];
      // 注意：**不要求 msgs 非空**。另一台实例可能从未打开过该会话（缓存为空），
      // 但内核已经把这条 steer 合并进回合了 —— 若因为“没有画布”就跳过，
      // 该实例永远看不到这张转向卡（用户看到的“别的实例看不见”）。
      // 空画布时就从零开始建一份，后续冷启动/切换会以它为基础合并。
      const next = normalizeCanvasRows(foldIntoMessageList(msgs));
      messageCacheRef.current.set(sid, next);
      const ph = projectHashBySessionRef.current.get(sid) || viewedProjectHashRef.current || '';
      if (ph) {
        commitCanvasCache(ph, sid, {
          messages: next,
          turns: turnOutlineBySessionRef.current.get(sid) ?? [],
          tokenUsage: cachedTokenUsageFor(sid),
        });
      }
    }

    // 3. A folded steer is still an ACTIVE turn. If the previous loop's done
    //    already cleared busy (natural drain race), restore the running state so
    //    the button returns to stop and the new loop is not left looking idle.
    if (sid) {
      localTurnSessionsRef.current.add(sid);
      onTurnRunningChange?.(sid, true);
      if (isCurrentView) {
        liveLifecycleRef.current = { running: true, terminalConsumed: false };
        setBusyAndClock(true);
        busyRef.current = true;
      } else {
        backgroundRunningSessionsRef.current.add(sid);
      }
    }

    // 4. 消费 pendingSteers
    if (sid) {
      // 账本：内核已回执 fold 的转向（即使画布上暂时看不到它，也绝不能再投递一次）。
      // A deferred retry must not append the same identities a second time.
      if (!opts?.skipLedger) {
        const ledger = foldedSteersBySessionRef.current.get(sid) ?? [];
        for (let i = 0; i < steeredInputs.length; i++) {
          ledger.push({
            text: steeredInputs[i].text,
            images: steeredInputs[i].images.length > 0
              ? steeredInputs[i].images
              : matchedQueuedItems[i]?.images,
            clientInputId: clientInputIds?.[i] ?? steeredInputs[i].messageId ?? undefined,
          });
        }
        foldedSteersBySessionRef.current.set(sid, ledger);
      }
      const effectiveClientIds = steeredInputs.map(
        (s, idx) => clientInputIds?.[idx] ?? s.messageId ?? null,
      );
      const curSteers = pendingSteersBySessionRef.current.get(sid) ?? [];
      const nextSteers = acknowledgeLiveSteers(curSteers, steeredInputs, effectiveClientIds);
      if (nextSteers.length > 0) {
        pendingSteersBySessionRef.current.set(sid, nextSteers);
        setStoredSteers(sid, nextSteers);
      } else {
        pendingSteersBySessionRef.current.delete(sid);
        setStoredSteers(sid, []);
      }
    }
    if (isCurrentView) {
      const effectiveClientIds = steeredInputs.map(
        (s, idx) => clientInputIds?.[idx] ?? s.messageId ?? null,
      );
      setPendingSteers((pending) => acknowledgeLiveSteers(pending, steeredInputs, effectiveClientIds));
    }
  }

  /** Retry deferred steered inputs once their authoritative anchor assistant row
   *  is present. The queue card was already consumed at fold time; this only
   *  restores the user bubble at the correct causal position. */
  function retryDeferredSteers(targetSessionId?: string) {
    const sid = targetSessionId || activeIdRef.current;
    if (!sid) return;
    const pending = deferredSteersBySessionRef.current.get(sid);
    if (!pending || pending.length === 0) return;
    const current = activeIdRef.current === sid;
    const rows = current ? messagesRef.current : (messageCacheRef.current.get(sid) ?? []);
    const ready: typeof pending = [];
    const remaining: typeof pending = [];
    for (const entry of pending) {
      const at = steerInsertAfterAnchor(
        rows as Parameters<typeof steerInsertAfterAnchor>[0],
        entry.anchor,
      );
      if (at >= 0) ready.push(entry);
      else remaining.push(entry);
    }
    if (ready.length === 0) return;
    if (remaining.length > 0) deferredSteersBySessionRef.current.set(sid, remaining);
    else deferredSteersBySessionRef.current.delete(sid);
    for (const entry of ready) {
      foldSteeredInputs(entry.inputs, entry.clientInputIds, sid, entry.timestamps, {
        replay: true,
        anchor: entry.anchor,
        skipQueued: true,
        skipLedger: true,
      });
    }
  }

  /** Terminal fallback: release still-deferred steers instead of losing them. */
  function flushDeferredSteers(sid: string) {
    const pending = deferredSteersBySessionRef.current.get(sid);
    if (!pending || pending.length === 0) return;
    deferredSteersBySessionRef.current.delete(sid);
    for (const entry of pending) {
      foldSteeredInputs(entry.inputs, entry.clientInputIds, sid, entry.timestamps, {
        replay: true,
        anchor: undefined,
        skipQueued: true,
        skipLedger: true,
      });
    }
  }

  // Foreground retry trigger: every canvas mutation (including the assistant
  // row that finally carries the anchor) re-checks deferred steers.
  useEffect(() => {
    const sid = activeIdRef.current;
    if (sid) retryDeferredSteers(sid);
  }, [messages]);

  function cancelTurnNavScroll() {
    const cleanup = turnNavScrollCleanupRef.current;
    turnNavScrollCleanupRef.current = null;
    cleanup?.();
  }

  /** Scroll only the transcript container. `scrollIntoView` also scrolls outer
   * ancestors and races the bottom-follow observer during session replacement. */
  function scrollToTurnId(id: string, behavior: ScrollBehavior = 'smooth'): boolean {
    const root = scrollRef.current;
    if (!root) return false;
    const navItem = turnNavItemsRef.current.find((it) => it.id === id);
    let target = root.querySelector(`[data-turn-nav="${id}"]`);
    if (!target) {
      target = root.querySelector(`#${id}`);
    }
    // Identity fallback: a stale provisional index must not make the click
    // land on the previous question. The bubble carries the persisted id
    // (and, for optimistic rows, the client correlation id).
    if (!target && navItem?.messageId) {
      const bubbles = root.querySelectorAll('[data-message-id], [data-client-input-id]');
      for (const bubble of bubbles) {
        if (
          bubble.getAttribute('data-message-id') === navItem.messageId ||
          bubble.getAttribute('data-client-input-id') === navItem.messageId
        ) {
          target = bubble;
          break;
        }
      }
    }
    if (!target) {
      // 智能容错：若热重载中序号丢失，尝试从大纲中找到对应文本模糊命中 user 气泡
      const item = navItem;
      if (item && item.text) {
        const clean = item.text.slice(0, 15).toLowerCase();
        const bubbles = root.querySelectorAll('.user-message-wrapper');
        for (const bubble of bubbles) {
          if (bubble.textContent?.toLowerCase().includes(clean)) {
            target = bubble;
            break;
          }
        }
      }
    }
    if (!(target instanceof HTMLElement)) return false;

    cancelTurnNavScroll();
    timelineFollow.pause();
    const top = turnNavScrollTop(
      root.scrollTop,
      root.getBoundingClientRect().top,
      target.getBoundingClientRect().top,
    );
    root.scrollTo({ top, behavior });

    // 醒目视觉高亮反馈，让用户明确感知跳到了目标
    target.classList.add('is-active-search-match');
    window.setTimeout(() => target?.classList.remove('is-active-search-match'), 2000);

    let timer: number | null = null;
    const cleanup = () => {
      root.removeEventListener('scrollend', finish);
      if (timer != null) window.clearTimeout(timer);
      if (turnNavScrollCleanupRef.current === cleanup) {
        turnNavScrollCleanupRef.current = null;
      }
    };
    const finish = () => {
      cleanup();
      turnNavPinUntilRef.current = 0;
      syncTurnNavFromScroll();
    };
    root.addEventListener('scrollend', finish, { once: true });
    timer = window.setTimeout(finish, 1600);
    turnNavScrollCleanupRef.current = cleanup;
    return true;
  }

  async function ensureHistoryIncludes(
    index: number,
    opts?: { force?: boolean; recordId?: string },
  ): Promise<boolean> {
    const projectHash = activeSession?.project_hash;
    const sid = sessionId;
    if (!projectHash || !sid) return false;
    const generation = sessionGenerationRef.current;
    const prevOffset = historyOffsetRef.current;
    const force = opts?.force === true;
    if (!force && index >= prevOffset) return true;
    setLoadingOlder(true);
    try {
      const reqOffset = Math.max(0, Math.min(index, prevOffset));
      const reqLimit = Math.max(HISTORY_PAGE, prevOffset - reqOffset);
      // 有全量缓存时直接切出缓存里的 [目标..窗口起点) 区间，不请求后端；
      // 起点与后端 offset+limit 分页同一边界规则（回退到轮次提问起点）。
      let older: Message[] | null = null;
      let newOffset = reqOffset;
      let newTotal = historyTotalRef.current;
      let detailTurns: SessionTurnOutline[] | null = null;
      let detailRevision: number | undefined;
      const cachedFull = messageCacheRef.current.get(sid);
      if (cachedFull && cachedFull.length > 0) {
        const snapped = snapOlderPageStart(cachedFull, reqOffset, { turns: turnOutlineRef.current });
        const fromCache = cachedFull.filter(
          (m) => typeof m.sourceIndex === 'number' && m.sourceIndex >= snapped && m.sourceIndex < prevOffset,
        );
        if (fromCache.length > 0) {
          older = fromCache;
          newOffset = Math.min(...fromCache.map((m) => m.sourceIndex!));
        }
      }
      if (!older) {
        const detail = opts?.recordId && index >= prevOffset
          ? await pullSession({ projectHash, sessionId: sid, mode: 'jump', around: opts.recordId })
          : await pullSession({
              projectHash,
              sessionId: sid,
              mode: 'older',
              offset: reqOffset,
              limit: reqLimit,
            });
        if (
          activeIdRef.current !== sid ||
          sessionGenerationRef.current !== generation
        ) return false;
        older = sessionMessagesToDisplay(detail.messages, detail.offset ?? reqOffset);
        newOffset = detail.offset ?? reqOffset;
        newTotal = detail.message_count ?? historyTotalRef.current;
        detailTurns = detail.turns ?? null;
        detailRevision = detail.revision;
      }
      const firstTurnIdx = detailTurns?.[0]?.index ?? (turnOutlineRef.current[0]?.index ?? 0);
      const nextOffsetValue = Math.min(prevOffset, newOffset);
      const olderExists = hasOlderVisibleMessages({
        offset: nextOffsetValue,
        firstTurnIndex: firstTurnIdx,
        canvasHasFirstTurn: older.some((m) => typeof m.sourceIndex === 'number' && m.sourceIndex <= firstTurnIdx),
        oldestSeq: older[0]?.seq,
      });
      historyOffsetRef.current = nextOffsetValue;
      historyTotalRef.current = newTotal;
      setHasOlder(olderExists);
      historyOffsetBySessionRef.current.set(sid, nextOffsetValue);
      historyTotalBySessionRef.current.set(sid, newTotal);
      hasOlderBySessionRef.current.set(sid, olderExists);
      if (detailTurns && detailTurns.length > 0) {
        const mergedTurns = mergeServerWithLocalOutline(detailTurns, turnOutlineRef.current);
        turnOutlineBySessionRef.current.set(sid, mergedTurns);
        setTurnOutline(mergedTurns);
      }
      // 大纲定位与向前翻页统一走 `older` 增量合并，保留画布上已有的全部后续回合与在途流式内容，
      // 严禁使用 `replace` 将画布替换成单轮切片导致其它内容全部消失！
      setMessages({ type: 'older', rows: older });
      cacheActiveCanvasPreservingOlder(sid);
      const payload = canvasCachePayload(sid);
      commitCanvasCache(projectHash, sid, {
        messages: payload.messages,
        turns: detailTurns ?? undefined,
        historyOffset: payload.offset,
        historyTotal: payload.total,
        revision: detailRevision,
      });
      await new Promise<void>((resolve) => {
        requestAnimationFrame(() => resolve());
      });
      return true;
    } catch {
      return false;
    } finally {
      if (
        activeIdRef.current === sid &&
        sessionGenerationRef.current === generation
      ) setLoadingOlder(false);
    }
  }

  async function jumpToTurn(id: string) {
    const item = turnNavItemsRef.current.find((candidate) => candidate.id === id);
    if (!item) return;
    // Prefer the canvas row's own absolute index when the outline still holds a
    // provisional coordinate. Otherwise the click can land on the previous
    // question (A-1) even though the target is A.
    const anchored = messagesRef.current.find((message) => {
      if (message.role !== 'user') return false;
      if (item.messageId && (message.id === item.messageId || message.clientInputId === item.messageId)) {
        return true;
      }
      return !item.messageId && message.sourceIndex === item.index;
    });
    const index = anchored?.sourceIndex ?? item.index;
    const sid = activeIdRef.current;
    const generation = sessionGenerationRef.current;
    setActiveTurnId(id);
    turnNavPinUntilRef.current = Date.now() + 1800;
    // A pending steer has no transcript bubble yet. Its outline index is a
    // synthetic insertion point, so loading history by that index lands on an
    // unrelated tool row. Anchor to the actual queue card, or keep the view at
    // the pending tail where the bubble will appear after the fold.
    if (item.pending && !anchored) {
      pendingJumpIdRef.current = null;
      const root = scrollRef.current;
      const key = item.messageId ?? '';
      const card = key
        ? root?.querySelector<HTMLElement>(
            `.user-message-wrapper.queued[data-client-input-id="${CSS.escape(key)}"]`,
          )
        : null;
      if (root) {
        timelineFollow.pause();
        const nextTop = card
          ? Math.max(
              0,
              card.getBoundingClientRect().top -
                root.getBoundingClientRect().top +
                root.scrollTop -
                24,
            )
          : root.scrollHeight;
        root.scrollTo({ top: nextTop, behavior: 'smooth' });
      }
      return;
    }
    pendingJumpIdRef.current = id;
    const busyGuard = () =>
      activeIdRef.current !== sid || sessionGenerationRef.current !== generation;
    // 判据必须是“**画布上真的有这一行**”：已在画布上时直接滚动定位，绝不发起多余拉取或替换画布！
    if (!anchored) {
      await ensureHistoryIncludes(index, { force: true, recordId: item.messageId });
    }
    if (busyGuard()) {
      if (pendingJumpIdRef.current === id) pendingJumpIdRef.current = null;
      return;
    }
    // The messages effect may already have completed the pending jump after a
    // history prepend. Otherwise try the current DOM and then bounded retries.
    if (pendingJumpIdRef.current === id && scrollToTurnId(id)) {
      pendingJumpIdRef.current = null;
      return;
    }
    for (const ms of [50, 150, 300]) {
      await new Promise<void>((resolve) => window.setTimeout(resolve, ms));
      if (busyGuard() || pendingJumpIdRef.current !== id) return;
      if (scrollToTurnId(id)) {
        pendingJumpIdRef.current = null;
        return;
      }
    }
    // 最后一道防线：分页游标只记录「连续加载到的头部」，画布被权威尾部对账
    // 整段替换过时它会比实际画布更靠前。此时“已加载”只是游标的错觉——
    // 直接按绝对下标把那一条提问所在的回合取回来，让右栏点击永不落空。
    await ensureHistoryIncludes(index, { force: true, recordId: item.messageId });
    if (busyGuard()) return;
    for (const ms of [0, 120, 320]) {
      if (ms > 0) await new Promise<void>((resolve) => window.setTimeout(resolve, ms));
      if (busyGuard() || pendingJumpIdRef.current !== id) return;
      if (scrollToTurnId(id)) {
        pendingJumpIdRef.current = null;
        return;
      }
    }
    // 真的定位不到（提问已被压缩/删改）：清掉 pending，绝不让后续消息变更
    // 反复拿一个不存在的锚点滚屏。
    pendingJumpIdRef.current = null;
  }
  // 提问导航取消与滚动同步由主 session-switch effect 维护大纲生命周期。
  useEffect(() => () => cancelTurnNavScroll(), []);
  useEffect(() => {
    const id = requestAnimationFrame(() => syncTurnNavFromScroll());
    return () => cancelAnimationFrame(id);
  }, [turnNavItems]);

  // After older messages load (or any messages change), scroll to the pending
  // turn-jump target that couldn't be resolved immediately.
  useEffect(() => {
    const id = pendingJumpIdRef.current;
    if (id == null) return;
    if (!scrollToTurnId(id)) return;
    pendingJumpIdRef.current = null;
  }, [messages]);

  /**
   * 回前台增量续传（#1）：有可信游标 + total 对得上时，只拉 `seq > lastSeq` 的新增行。
   *
   * 安全守卫（三条，任一不满足就降级全量，绝不静默跳帧）：
   * 1. 游标必须属于同一 daemon 纪元（游标读取时已校验）；
   * 2. 新增行数 + 已知行数必须等于服务端 `cursor.total`（对不上说明会话被
   *    truncate/压缩过，游标不可信）；
   * 3. 返回 0 行但 total 变大 → 增量失效，降级全量。
   *
   * 成功时只把新增行按身份合并进画布，不重画整表；失败返回 false 由调用方走全量。
   */
  async function syncSessionDelta(hash: string, sid: string): Promise<boolean> {
    const cached = messageCacheRef.current.get(sid);
    if (!cached || cached.length === 0) return false;
    // 画布尾部若有尚未落盘的本地行（乐观提问 / 在途工具或流式助手），必须走 snapshot 权威尾部合并。
    if (transcriptHasOpenUserTurn(cached) || transcriptHasInFlightAssistant(cached)) {
      return false;
    }
    const lastRow = cached[cached.length - 1];
    // 末行必须带有服务端落盘下标与单调 seq（排除本地 normalizeCanvas 合成的临时 seq）。
    if (typeof lastRow?.sourceIndex !== 'number' || typeof lastRow?.seq !== 'number') {
      return false;
    }
    const lastDisplaySeq = lastRow.seq;
    const knownTotal = historyTotalRef.current;
    const knownRevision =
      cacheRevisionBySessionRef.current.get(sid) ?? getMemorySession(hash, sid)?.revision;
    try {
      const todoEpochAtPull = todoLiveEpoch(sid);
      const detail = await pullSession({
        projectHash: hash,
        sessionId: sid,
        mode: 'delta',
        afterSeq: lastDisplaySeq,
        // 离开期间可能新增几百行（极端情况 500+ 轮）。一次多拿一些，
        // 剩下的缺口交给 `backfillCausalGaps` 并行补；两段都按身份插入，
        // 不会重复也不会错位。
        limit: DELTA_PAGE,
      });
      if (activeIdRef.current !== sid) return false;
      // 守卫 1：服务端 revision 发生变化（编辑 / 删除 / 回溯 / 压缩）→ 游标失效，降级全量快照。
      if (
        typeof detail.revision === 'number' &&
        typeof knownRevision === 'number' &&
        detail.revision !== knownRevision
      ) {
        return false;
      }
      const total = detail.cursor?.total ?? detail.message_count ?? -1;
      const rows = detail.messages ?? [];
      // 守卫 2：会话被回退/压缩过 → total 变小或对不上，游标不可信。
      if (total >= 0 && total < knownTotal) return false;
      if (detail.turns && detail.turns.length > 0) {
        const mergedTurns = mergeServerWithLocalOutline(detail.turns, turnOutlineRef.current);
        turnOutlineRef.current = mergedTurns;
        turnOutlineBySessionRef.current.set(sid, mergedTurns);
        setTurnOutline(mergedTurns);
      }
      if (detail.todos !== undefined) {
        // 唤醒对账同样以服务端 board 为准（含空表清空）；即使没有新消息也要对齐。
        applyAuthoritativeTodos(
          sid,
          detail.todos,
          todoEpochAtPull,
          detail.todos_revision,
          detail.daemon_instance_id,
        );
      }
      if (rows.length === 0) {
        // 没有新内容：total 一致就算成功（零渲染），否则降级。
        return total < 0 || total === knownTotal;
      }
      if (!Array.isArray(rows) || rows.length === 0) return false;
      const appended = sessionMessagesToDisplay(rows, detail.offset ?? 0);
      if (appended.length === 0) return true;
      setMessages({ type: 'older', rows: appended });
      const next = unionOlderHistory(messagesRef.current, messageCacheRef.current.get(sid));
      messageCacheRef.current.set(sid, next);
      const nextTotal = total >= 0 ? total : knownTotal + appended.length;
      historyTotalRef.current = nextTotal;
      historyTotalBySessionRef.current.set(sid, nextTotal);
      noteCacheRevision(sid, detail.revision);
      if (detail.token_usage) {
        applySessionTokens(sid, next, detail.token_usage);
      }
      commitCanvasCache(hash, sid, {
        messages: next,
        todos: detail.todos,
        todoRevision: detail.todos_revision ?? 0,
        turns: turnOutlineRef.current,
        tokenUsage: detail.token_usage,
        historyTotal: nextTotal,
        revision: detail.revision,
      });
      return true;
    } catch {
      return false;
    }
  }

  /**
   * 回前台 / 离线恢复的单通道对账入口：
   * 1. 优先尝试 `after_seq` 增量续传（无新增时 0 渲染，有新增时顺带更新大纲与缓存）；
   * 2. 游标或版本不满足时降级为一次权威磁盘快照（`syncSessionCacheFromDisk`）；
   * 3. 若用户未手动跳转过历史，将跨回合因果缺口补齐推迟到空闲时段并行完成。
   */
  async function restoreAwayPage(hash: string, sid: string): Promise<void> {
    const away = awayPageRef.current;
    awayPageRef.current = null;
    if (activeIdRef.current !== sid) return;
    // 增量续传（#1）是实时路径：只拉离开期间新增的行，必须**先完成、不延后**。
    const deltaOk = await syncSessionDelta(hash, sid).catch(() => false);
    if (!deltaOk) {
      // 游标不可信（纪元/版本变化 / total 对不上 / 含未落盘尾巴）→ 降级为常规全量对账。
      await syncSessionCacheFromDisk(hash, sid).catch(() => {});
    }
    // 历史缺口补齐是“锦上添花”，但有两个前提：
    // 1. 用户没有手动跳转过历史（跳转后的画布本来就分两段，那是用户意图，不是缺口）；
    // 2. 推到空闲时段，不阻塞上面的实时路径与首屏。
    // 判定用身份：画布首行与离开前首行仍一致 → 用户没动过历史。
    const headNow = messagesRef.current[0]?.seq;
    const headUnchanged =
      !away ||
      away.sid !== sid ||
      typeof away.headSeq !== 'number' ||
      typeof headNow !== 'number' ||
      headNow === away.headSeq;
    if (headUnchanged) scheduleGapBackfill(hash, sid);
  }

  /** 把缺口补齐推到空闲时段：不阻塞首次渲染与直播上屏。 */
  function scheduleGapBackfill(hash: string, sid: string): void {
    const run = () => {
      if (activeIdRef.current !== sid) return;
      void backfillCausalGaps(hash, sid).catch(() => {});
    };
    const ric = (globalThis as {
      requestIdleCallback?: (cb: () => void, opts?: { timeout: number }) => number;
    }).requestIdleCallback;
    if (typeof ric === 'function') ric(run, { timeout: 1500 });
    else setTimeout(run, 120);
  }

  /** 大纲新鲜性：回前台/恢复网络时重新拉一次服务端大纲（只用元数据，不拉正文）。 */
  async function refreshOutline(hash: string, sid: string): Promise<void> {
    const detail = await pullSession({ projectHash: hash, sessionId: sid, mode: 'outline' });
    if (activeIdRef.current !== sid) return;
    if (!detail.turns || detail.turns.length === 0) return;
    const mergedTurns = mergeServerWithLocalOutline(detail.turns, turnOutlineRef.current);
    turnOutlineRef.current = mergedTurns;
    turnOutlineBySessionRef.current.set(sid, mergedTurns);
    setTurnOutline(mergedTurns);
  }

  /**
   * 按因果缺口补页（有界循环，最多 4 页）。
   *
   * 性能要点：
   * 1. **并行取页**：缺口大小已知，按 offset 同时发多个 `older` 请求，
   *    把 k 轮 RTT 压成 1 轮（串行时 4 页就是 4 个往返）；
   * 2. **一次性落屏**：所有页合并去重后只 `setMessages` 一次、只写一次缓存，
   *    避免每页触发一次渲染/布局与 IndexedDB 写入；
   * 3. **有界**：单次最多补 400 行、最多两轮，且每轮都有“没新增就停”的守卫。
   */
  async function backfillCausalGaps(hash: string, sid: string): Promise<void> {
    // 缺口上限：常规会话 400 行足够；极长会话（500+ 轮）一次断开可能出现
    // 上千行的缺口，提到 2000 行才能一次补齐。只按**实际缺口大小**取，
    // 没缺口时零请求，不会凭空多拉。
    const MAX_ROWS = 2000;
    /** 单个并行请求的页大小：并行页越多越吃连接数，取大页减少并发数。 */
    const PAGE = 200;
    for (let round = 0; round < 2; round += 1) {
      if (activeIdRef.current !== sid) return;
      const gap = findCausalGap(messagesRef.current, 24);
      if (!gap || gap.after <= gap.before + 1) return;
      const missing = Math.min(gap.after - gap.before - 1, MAX_ROWS);
      const start = gap.before + 1;
      const requests: Promise<{ offset: number; rows: any[] }>[] = [];
      for (let offset = start; offset < start + missing; offset += PAGE) {
        const limit = Math.min(PAGE, start + missing - offset);
        requests.push(
          pullSession({ projectHash: hash, sessionId: sid, mode: 'older', offset, limit })
            .then((detail) => ({ offset: detail.offset ?? offset, rows: detail.messages ?? [] }))
            .catch(() => ({ offset, rows: [] as any[] })),
        );
      }
      const pages = await Promise.all(requests);
      if (activeIdRef.current !== sid) return;
      const seen = new Set<string>();
      const filled: Message[] = [];
      for (const page of pages.sort((a, b) => a.offset - b.offset)) {
        for (const row of sessionMessagesToDisplay(page.rows, page.offset)) {
          if (row.id) {
            if (seen.has(row.id)) continue;
            seen.add(row.id);
          }
          filled.push(row);
        }
      }
      if (filled.length === 0) return; // 已到磁盘开头
      const before = messagesRef.current.length;
      setMessages({ type: 'older', rows: filled });
      cacheActiveCanvasPreservingOlder(sid);
      // 大缺口可能跨多轮：只有真的还在增长时才继续，否则立即退出。
      if (messagesRef.current.length === before) return;
    }
  }

  // Reload one session's transcript from disk into the view, guarded against a
  // session switch racing the async fetch. Mirrors the session-load effect's activeIdRef guard.
  async function loadOlderMessages() {
    const projectHash = activeSession?.project_hash;
    const id = sessionId;
    if (!projectHash || !id || loadingOlder) return;
    // 注意：这里**不调 backfillCausalGaps**。
    // 「向上展开」本身就是从当前首行往前翻一页；再并发补“因果缺口”会用另一套
    // offset 写同一张画布，两者互相覆盖，表现为消息篡位/重复/缺失。
    // 缺口补齐只保留“回前台空闲时段”那一条路径。
    // 偏移量可能已经归零（画布头部就在会话开头），但只要首行带服务端 seq，
    // 仍可用 `before_seq` 真正往前翻。旧实现直接 return，于是「向上展开」变成
    // 一个点了没反应的幽灵按钮。
    const headSeqNow = oldestAuthenticServerSeq(messagesRef.current);
    if (!canLoadOlder({ hasOlder: true, offset: historyOffsetRef.current, headSeq: headSeqNow })) return;
    // Loading history is reader intent: stop the bottom-follow and keep the
    // pre-prepend reading anchor instead of letting the 350ms initial settle
    // pull the transcript back to the tail.
    initialPinPendingRef.current = false;
    timelineFollow.pause();
    const generation = sessionGenerationRef.current;
    const prevOffset = historyOffsetRef.current;
    const page = prevOffset > 0 ? Math.min(HISTORY_PAGE, prevOffset) : HISTORY_PAGE;
    const nextOffset = Math.max(0, prevOffset - page);

    // Warm switch trims the DOM to the active window but keeps the full canvas
    // in L1. Expand instantly from that in-memory copy before touching the disk:
    // this is the "早先历史在内存中完整保留，展开时 0ms 补齐" contract, and it
    // also avoids a disk page whose boundary could split tool calls from results.
    let cachedFull = messageCacheRef.current.get(id);
    // A session switch can leave L1 with only the 42-row active window while L2
    // still has the complete 179-row canvas. Hydrate from IndexedDB before the
    // network fallback so offline "load earlier" keeps working instead of
    // ending in Failed to fetch with a half-filled transcript.
    const cachedIdb = await getSessionCache(projectHash, id, { preferPersisted: true });
    const currentRevision = cacheRevisionBySessionRef.current.get(id);
    const idbRevisionMatches =
      typeof currentRevision !== 'number' ||
      (typeof cachedIdb?.revision === 'number' && cachedIdb.revision === currentRevision);
    if (
      idbRevisionMatches &&
      cachedIdb?.messages?.length &&
      (!cachedFull || cachedIdb.messages.length > cachedFull.length)
    ) {
      cachedFull = cachedIdb.messages;
      messageCacheRef.current.set(id, cachedFull);
    } else if (cachedIdb && !idbRevisionMatches) {
      void deleteSessionCache(projectHash, id);
    }
    if (cachedFull && cachedFull.length > 0) {
      // 与后端 before_seq 分页同一边界规则：候选起点落在某一轮中间时回退到该轮提问行。
      const snappedOffset = snapOlderPageStart(cachedFull, nextOffset, { turns: turnOutlineRef.current });
      const cachedOlder = cachedFull.filter(
        (m) => typeof m.sourceIndex === 'number' && m.sourceIndex >= snappedOffset && m.sourceIndex < prevOffset,
      );
      if (cachedOlder.length > 0) {
        const earliest = Math.min(...cachedOlder.map((m) => m.sourceIndex!));
        const firstTurnIdx = turnOutlineRef.current[0]?.index ?? 0;
        const olderExists = hasOlderVisibleMessages({
          offset: earliest,
          firstTurnIndex: firstTurnIdx,
          canvasHasFirstTurn:
            messagesRef.current.some(
              (m) => typeof m.sourceIndex === 'number' && m.sourceIndex <= firstTurnIdx,
            ) ||
            cachedOlder.some(
              (m) => typeof m.sourceIndex === 'number' && m.sourceIndex <= firstTurnIdx,
            ),
        });
        const root = scrollRef.current;
        const prevHeight = root?.scrollHeight ?? 0;
        const prevTop = root?.scrollTop ?? 0;
        const beforeLen = messagesRef.current.length;
        setMessages({ type: 'older', rows: cachedOlder });
        if (messagesRef.current.length === beforeLen) {
          // 这一页全部是画布已有的行（同步异常导致游标与画布错位）：
          // 再点也只会闪一下 —— 直接收起入口，绝不留下幽灵按钮。
          setHasOlder(false);
          hasOlderBySessionRef.current.set(id, false);
          return;
        }
        historyOffsetRef.current = earliest;
        setHasOlder(olderExists);
        historyOffsetBySessionRef.current.set(id, earliest);
        hasOlderBySessionRef.current.set(id, olderExists);
        requestAnimationFrame(() => {
          if (activeIdRef.current !== id || sessionGenerationRef.current !== generation) return;
          const el = scrollRef.current;
          if (!el) return;
          el.scrollTop = prevTop + (el.scrollHeight - prevHeight);
        });
        return;
      }
    }

    setLoadingOlder(true);
    const root = scrollRef.current;
    const prevHeight = root?.scrollHeight ?? 0;
    const prevTop = root?.scrollTop ?? 0;
    const beforeLen = messagesRef.current.length;
    try {
      // 只把真实后端整数 `serverSeq` 当作 `before_seq` 游标；若失败或未翻出内容且存在历史 offset，自动回退按 offset 翻页
      const headServerSeq = oldestAuthenticServerSeq(messagesRef.current);
      let detail: SessionDetail | null = null;
      if (headServerSeq !== undefined) {
        try {
          detail = await pullSession({
            projectHash,
            sessionId: id,
            mode: 'older',
            beforeSeq: headServerSeq,
            limit: page,
          });
        } catch {
          if (!(prevOffset > 0)) throw new Error('before_seq failed without offset fallback');
          detail = null;
        }
      }
      if (!detail) {
        detail = await pullSession({ projectHash, sessionId: id, mode: 'older', offset: nextOffset, limit: page });
      }
      if (
        activeIdRef.current !== id ||
        sessionGenerationRef.current !== generation
      ) return;
      let older = sessionMessagesToDisplay(detail.messages, detail.offset ?? nextOffset);
      // 若按 beforeSeq 没拉到消息，但已知上一轮历史 offset 仍大于首问，说明首行 seq 游标存在偏差，自动回退按 offset 补翻一次！
      if (older.length === 0 && headServerSeq !== undefined && prevOffset > 0) {
        detail = await pullSession({ projectHash, sessionId: id, mode: 'older', offset: nextOffset, limit: page });
        if (
          activeIdRef.current !== id ||
          sessionGenerationRef.current !== generation
        ) return;
        older = sessionMessagesToDisplay(detail.messages, detail.offset ?? nextOffset);
      }
      if (older.length === 0) {
        // 真的到顶了：立刻收起入口，绝不留下一个点了没反应的幽灵按钮。
        historyOffsetRef.current = 0;
        setHasOlder(false);
        hasOlderBySessionRef.current.set(id, false);
        historyOffsetBySessionRef.current.set(id, 0);
        return;
      }
      const newOffset = detail.offset ?? nextOffset;
      const newTotal = detail.message_count ?? historyTotalRef.current;
      const firstTurnIdx = detail.turns?.[0]?.index ?? (turnOutlineRef.current[0]?.index ?? 0);
      const olderHeadSeq = oldestDisplaySeq(older);
      const effectiveOlderExists = computeEffectiveHasOlder({
        offset: newOffset,
        firstTurnIndex: firstTurnIdx,
        canvasHasFirstTurn: older.some((m) => typeof m.sourceIndex === 'number' && m.sourceIndex <= firstTurnIdx),
        oldestSeq: olderHeadSeq ?? oldestDisplaySeq(detail.messages),
        firstTurnSeq: detail.turns?.[0]?.seq,
        canvasHeadSeq: oldestDisplaySeq(messagesRef.current),
        pageHeadSeq: olderHeadSeq,
      });
      historyOffsetRef.current = newOffset;
      historyTotalRef.current = newTotal;
      setHasOlder(effectiveOlderExists);
      historyOffsetBySessionRef.current.set(id, newOffset);
      historyTotalBySessionRef.current.set(id, newTotal);
      hasOlderBySessionRef.current.set(id, effectiveOlderExists);
      if (detail.turns && detail.turns.length > 0) {
        const mergedTurns = mergeServerWithLocalOutline(detail.turns, turnOutlineRef.current);
        turnOutlineBySessionRef.current.set(id, mergedTurns);
        setTurnOutline(mergedTurns);
      }
      setMessages({ type: 'older', rows: older });
      const next = messagesRef.current;
      if (next.length === beforeLen) {
        // 服务端这一页没有任何“上画布的新行”（全是重复身份）：
        // 继续显示「向上展开」只会点一次闪一次，直接判定到顶。
        historyOffsetRef.current = 0;
        setHasOlder(false);
        hasOlderBySessionRef.current.set(id, false);
        historyOffsetBySessionRef.current.set(id, 0);
        return;
      }
      // 折叠渲染后 next 只是窗口 ∪ 新页：用 L1 里更早的历史合成全量再落缓存。
      const fullNext = unionOlderHistory(next, messageCacheRef.current.get(id));
      messageCacheRef.current.set(id, fullNext);
        if (projectHash) {
          commitCanvasCache(projectHash, id, {
            messages: fullNext,
            turns: detail.turns,
            historyOffset: newOffset,
            historyTotal: newTotal,
            revision: detail.revision,
          });
        }
      requestAnimationFrame(() => {
        if (
          activeIdRef.current !== id ||
          sessionGenerationRef.current !== generation
        ) return;
        const el = scrollRef.current;
        if (!el) return;
        el.scrollTop = prevTop + (el.scrollHeight - prevHeight);
      });
    } catch {
      if (
        activeIdRef.current === id &&
        sessionGenerationRef.current === generation
      ) historyOffsetRef.current = prevOffset;
    } finally {
      if (
        activeIdRef.current === id &&
        sessionGenerationRef.current === generation
      ) setLoadingOlder(false);
    }
  }

  async function reloadSessionTranscript(id: string, projectHashOverride?: string) {
    const projectHash = projectHashOverride || activeSession?.project_hash;
    if (!projectHash) return;
    const generation = sessionGenerationRef.current;
    try {
      // 压缩/回溯会让转录变短，旧的分页 offset 可能已经越过新的尾部；
      // 再按 offset 拉取会得到空窗口，把画布清空并切回落地页。
      // 这里始终重拉权威尾部，并按响应重置 offset/total 与大纲。
      const detail = await pullSession({ projectHash, sessionId: id, mode: 'snapshot', limit: HISTORY_PAGE });
      if (
        activeIdRef.current === id &&
        sessionGenerationRef.current === generation
      ) {
        if (!Array.isArray(detail.messages)) return;
        const loaded = sessionMessagesToDisplay(
          detail.messages,
          detail.offset ?? 0,
          detail.pinned_user_index,
        );
        const newOffset = detail.offset ?? 0;
        const newTotal = detail.message_count ?? (newOffset + loaded.length);
        // A partial/empty window for a non-empty transcript must not clear the
        // canvas: that flips the whole view into the landing layout.
        if (loaded.length === 0 && newTotal > 0) return;
        const firstTurnIdx = detail.turns?.[0]?.index ?? 0;
        const olderExists = hasOlderVisibleMessages({ offset: newOffset, firstTurnIndex: firstTurnIdx });
        historyTotalRef.current = newTotal;
        historyOffsetRef.current = newOffset;
        setHasOlder(olderExists);
        historyOffsetBySessionRef.current.set(id, newOffset);
        historyTotalBySessionRef.current.set(id, newTotal);
        hasOlderBySessionRef.current.set(id, olderExists);
        // 压缩会重排/删除转录行，旧大纲的绝对下标已经失效；但 pending steer
        // 不是“旧下标”，它必须在重载后继续存在。按 identity 合并，服务端行
        // 覆盖坐标，provisional/更晚的本地行保留。
        if (Array.isArray(detail.turns)) {
          const nextOutline = mergeServerWithLocalOutline(detail.turns, turnOutlineRef.current);
          turnOutlineRef.current = nextOutline;
          turnOutlineBySessionRef.current.set(id, nextOutline);
          setTurnOutline(nextOutline);
        }
        messagesRef.current = loaded;
        messageCacheRef.current.set(id, loaded);
        tokenUsageCacheRef.current.delete(id);
        tokenBaselineCacheRef.current.delete(id);
        activeTokenTurnsRef.current.delete(id);
        cancelledTokenSessionsRef.current.delete(id);
        cancelledTokenOperationRef.current.delete(id);
        applySessionTokens(id, loaded, detail.token_usage ?? null);
        setMessages({ type: 'replace', rows: loaded });
        clearStreamCursor(id);
        noteCacheRevision(id, detail.revision);
        setHistoryHint(null);
        scheduleCanvasCacheSave();
        applyAuthoritativeTodos(
          id,
          detail.todos,
          undefined,
          detail.todos_revision,
          detail.daemon_instance_id,
        );
        seedAppliedTodoIds(id, todoCallIdsFromMessages(loaded));
      }
    } catch { /* refresh failure is non-fatal; the notice still gives feedback */ }
  }

  // ── Shared mode / provider switch helpers ──────────────────────────────────
  // Defined in render scope (not memoized) so they always close over the latest
  // modeState / sync. Both call sites — ModeSelector.onChange / slashHandlers
  // and ModelSelector.onChange / slashHandlers — call these directly.

  /** Initiate a mode switch. onConfirmed is called with the server-confirmed
   *  mode after the backend round-trip completes (used by slash commands to
   *  emit a notice with the ACTUAL confirmed mode, not the requested one). */
  function switchMode(m: ApprovalMode, onConfirmed?: (confirmed: ApprovalMode) => void) {
    if (modeState.pendingMode) return;
    const nextState = beginModeSwitch(modeState, m);
    if (nextState === modeState) return;
    // Capture the origin session: the round-trip may outlive a view switch and
    // must never apply its result to whichever session the user moved to.
    const targetSid = sessionId ?? null;
    const stillOnTarget = () => (activeIdRef.current ?? null) === targetSid;
    // 全局开启时，切换改变的是全局模式，不写入任何会话级缓存：
    // 关掉全局后各会话必须能回到自己原来的模式。
    const writeModeCache = !globalModeRef.current;
    setModeState(nextState);
    if (!protocolSessionRef.current) nativeModeRef.current = m;
    if (targetSid && writeModeCache) {
      modeCacheRef.current.set(targetSid, m);
      const hash = projectHashBySessionRef.current.get(targetSid) || viewedProjectHashRef.current;
      if (hash) updateSessionCacheMeta(hash, targetSid, { approvalMode: m });
    }
    if (m === 'bypass') {
      onPermissionResolved?.(null);
    }
    void postLiveMode(m, targetSid, undefined)
      .then((confirmed) => {
        // The cache is per-session and always authoritative for that session.
        if (targetSid && writeModeCache) {
          modeCacheRef.current.set(targetSid, confirmed);
          const hash =
            projectHashBySessionRef.current.get(targetSid) || viewedProjectHashRef.current;
          if (hash) updateSessionCacheMeta(hash, targetSid, { approvalMode: confirmed });
        }
        if (!stillOnTarget()) return;
        setModeState((cur) => completeModeSwitch(cur, confirmed));
        onConfirmed?.(confirmed);
        if (confirmed === 'bypass') {
          onPermissionResolved?.(null);
        }
        // Backend may reject (runtime busy) and echo the previous mode — surface that.
        if (confirmed !== m) {
          showToast(
            t('cmd.mode.rejected', { requested: m, confirmed }),
            'warning',
          );
        }
      })
      .catch(() => {
        if (targetSid && writeModeCache) {
          modeCacheRef.current.set(targetSid, modeState.confirmedMode);
        }
        if (!stillOnTarget()) return;
        setModeState((cur) => failModeSwitch(cur));
        showToast(t('cmd.mode.failed'), 'error');
      });
  }

  /**
   * 全局关闭后恢复该会话自己的模式。
   *
   * 优先读本地已知值（会话级缓存 → 会话列表元数据），均为 0 网络；
   * 只有两者都缺失（例如本端从未看过该会话）时才拉一次 `/approval_mode`。
   * 这样「关闭全局」的代价是一条广播帧，而不是 N 个会话的请求。
   */
  function applyOwnSessionMode(sid: string) {
    // 只用会话级缓存：会话列表元数据在全局开启期间被服务端报成了全局值，
    // 此刻读它会拿到刚刚失效的全局模式。缓存缺失时多拉一次，依然是一次小请求。
    const local = modeCacheRef.current.get(sid) ?? null;
    if (local) {
      if (activeIdRef.current !== sid) return;
      nativeModeRef.current = local;
      setModeState(initModeState(local));
      return;
    }
    getApprovalModeState(sid)
      .then((cur) => {
        if (activeIdRef.current !== sid) return;
        modeCacheRef.current.set(sid, cur.mode);
        nativeModeRef.current = cur.mode;
        setModeState(initModeState(cur.mode));
      })
      .catch(() => {});
  }
  applyOwnSessionModeRef.current = applyOwnSessionMode;

  /**
   * 切换「全局」胶囊开关。
   *
   * 开启：把当前确认模式提升为全局，所有会话（含后台运行中）立即跟随；
   * 关闭：各会话恢复自己记录的模式（本地已知值即可，无需逐会话拉取）。
   * 两次都是单次 RPC + 一条广播，无轮询。
   */
  function toggleGlobalMode(enabled: boolean) {
    const previous = globalModeRef.current;
    if (previous === enabled) return;
    globalModeRef.current = enabled;
    setGlobalModeEnabled(enabled);
    const targetSid = sessionId ?? null;
    const requested = modeState.confirmedMode;
    void postLiveMode(requested, targetSid, enabled)
      .then((confirmed) => {
        setModeState(initModeState(confirmed));
        nativeModeRef.current = confirmed;
        if (enabled) return;
        // 关闭全局：恢复当前会话自己的模式（服务端已按会话重下发）。
        if (targetSid) applyOwnSessionMode(targetSid);
      })
      .catch(() => {
        globalModeRef.current = previous;
        setGlobalModeEnabled(previous);
        showToast(t('cmd.mode.failed'), 'error');
      });
  }

  /** Persist one session-local request parameter without touching model config. */
  async function changeSessionRequestParams(
    targetProvider: string,
    patch: SessionRequestParamsPatch,
  ): Promise<boolean> {
    const sid = sessionId ?? activeIdRef.current;
    if (!sid) {
      const modelMeta = modelCatalogRef.current.find((m) => m.provider === targetProvider);
      if (!modelMeta) return false;
      draftRequestOverridesRef.current = applyDraftSessionRequestPatch(
        draftRequestOverridesRef.current,
        modelMeta,
        patch,
      );
      setSessionRequestParams(
        buildDraftSessionRequestParamsMap(
          draftRequestOverridesRef.current,
          modelCatalogRef.current,
        ),
      );
      return true;
    }
    try {
      const result = await patchSessionRequestParams(sid, targetProvider, patch);
      updateSessionRequestParams(sid, targetProvider, result.request_params);
      if (result.queued) showToast(t('cmd.model.queued'), 'info');
      if (result.deferred) showToast(t('cmd.model.deferred'), 'warning');
      return true;
    } catch (error) {
      showToast(error instanceof Error ? error.message : String(error), 'error');
      return false;
    }
  }

  /** 切换模型/提供商时清空上一个模型的缓存命中估算基线，防止给新模型画出假缓存命中率。 */
  const resetProviderCacheTelemetry = (targetSid: string | null) => {
    const freshCache = createTokenCacheState();
    tokenCacheRef.current = freshCache;
    if (tokensRef.current) {
      const cleared: TokenUsage = {
        ...tokensRef.current,
        cached: 0,
        cached_estimated: false,
      };
      commitTokenUsage(cleared, freshCache, tokensAuthoritativeRef.current);
      if (targetSid) {
        const prevSnap = tokenUsageCacheRef.current.get(targetSid);
        tokenUsageCacheRef.current.set(targetSid, {
          tokens: { ...cleared },
          cacheState: { ...freshCache },
          authoritative: prevSnap?.authoritative ?? tokensAuthoritativeRef.current,
          ...(prevSnap?.compacted ? { compacted: true } : {}),
        });
        const prevBase = tokenBaselineCacheRef.current.get(targetSid);
        if (prevBase) {
          tokenBaselineCacheRef.current.set(targetSid, {
            ...prevBase,
            tokens: { ...prevBase.tokens, cached: 0, cached_estimated: false },
            cacheState: { ...freshCache },
          });
        }
      }
    }
  };

  /** Switch the active provider; on a new session keep it local until Send promotes global default. */
  function switchProvider(name: string) {
    providerPinnedRef.current = true;
    providerCacheRef.current.set(providerCacheKey(sessionId), name);
    const targetSid = sessionId ?? null;
    if (targetSid) {
      const hash = projectHashBySessionRef.current.get(targetSid) || viewedProjectHashRef.current;
      if (hash) updateSessionCacheMeta(hash, targetSid, { preferredModel: name });
    }
    const previous = provider;
    const prevCacheState = { ...tokenCacheRef.current };
    const prevTokens = tokensRef.current ? { ...tokensRef.current } : null;
    const prevAuth = tokensAuthoritativeRef.current;
    const prevSnap = targetSid ? tokenUsageCacheRef.current.get(targetSid) : undefined;
    const prevBase = targetSid ? tokenBaselineCacheRef.current.get(targetSid) : undefined;
    const switchedProvider = Boolean(name && name !== previous);
    const restoreProviderTelemetry = () => {
      if (!switchedProvider) return;
      tokenCacheRef.current = prevCacheState;
      if (prevTokens) commitTokenUsage(prevTokens, prevCacheState, prevAuth);
      if (targetSid) {
        if (prevSnap) tokenUsageCacheRef.current.set(targetSid, prevSnap);
        if (prevBase) tokenBaselineCacheRef.current.set(targetSid, prevBase);
      }
    };
    setProvider(name);
    if (switchedProvider) resetProviderCacheTelemetry(targetSid);
    if (!targetSid) {
      // New-session landing page keeps model selection local until Send promotes
      // it to the global default via `POST /chat`.
      return;
    }
    void postLiveProvider(name, targetSid).then((res) => {
      if (res.ok) {
        if (res.queued) {
          showToast(t('cmd.model.queued'), 'info');
        }
        if (typeof window !== 'undefined') {
          window.dispatchEvent(new CustomEvent('jeikcode:reload-models'));
        }
        return;
      }
      if (res.activeTurn) {
        showToast(t('cmd.model.deferred'), 'warning');
        return;
      }
      setProvider(previous);
      restoreProviderTelemetry();
      providerPinnedRef.current = false;
      if (previous) {
        providerCacheRef.current.set(providerCacheKey(sessionId), previous);
      } else {
        providerCacheRef.current.delete(providerCacheKey(sessionId));
      }
      showToast(res.error ?? t('cmd.model.syncBusy'), 'error');
    }).catch((error) => {
      setProvider(previous);
      restoreProviderTelemetry();
      providerPinnedRef.current = false;
      if (previous) {
        providerCacheRef.current.set(providerCacheKey(sessionId), previous);
      } else {
        providerCacheRef.current.delete(providerCacheKey(sessionId));
      }
      setHistoryHint(t('chat.connError', { msg: String(error) }));
    });
  }

  const slashHandlers: SlashHandlers = useMemo(
    () => ({
      // setMode: 委托给 switchMode；notice 用后端确认的模式（非请求的模式）。
      setMode: (m) => {
        switchMode(m, (confirmed) => showToast(t('cmd.mode.done', { mode: confirmed }), 'info'));
      },
      // openModelPicker: 通过递增信号直接就地展开输入框上方的模型选择器。
      openModelPicker: () => { setModelPickerOpenSignal((n) => n + 1); },
      // setProvider: 委托给 switchProvider（实时同步 + 本地状态）。
      setProvider: (name) => {
        switchProvider(name);
      },
      // changeDir: 直接调 api.ts 的 changeDir（POST /cd），并把新目录上报给 App。
      changeDir: async (path) => {
        const res = await changeDir(path);
        if (res.success) {
          const cleanDir = stripExtendedPathPrefix(res.current_dir);
          onCwdChanged?.(cleanDir);
          pushCommandNotice(t('cmd.cd.done', { dir: cleanDir }));
        } else {
          pushCommandNotice(res.message);
        }
      },
      // openSessionSidebar: 侧栏开关状态在 App，Chat 无此 prop。
      openSessionSidebar: () => { onOpenSidebar?.(); },
      openNewSession: () => { onNewSession?.(); },
      clearScreen: () => { pushCommandNotice(t('cmd.clear.desc')); },
      // reloadConfig: POST /config/reload（服务端同时重挂 MCP / skills）。
      reloadConfig: async () => {
        await postConfigReload();
        // Commands/skills may have changed on disk; refetch on the next palette open.
        setSlashSkills(null);
        setSlashUserCommands(null);
        pushCommandNotice(t('cmd.reload.done'));
      },
      mcpCommand: async (arg) => {
        const sub = arg.trim().toLowerCase();
        const tt = t as (k: string, p?: Record<string, string | number>) => string;
        const targetWd = effectiveWorkingDir || cwd || undefined;
        try {
          if (sub === 'reload' || sub === 'refresh') {
            await postMcpReload(targetWd);
            const status = await getMcpStatus(targetWd);
            pushCommandNotice(`${t('cmd.mcp.reload.done')}\n${formatMcpStatusText(status.servers, status.blocked, tt)}`);
            return;
          }
          if (sub === 'trust') {
            const result = await postLiveMcpTrust(targetWd);
            if (result.ok) {
              try { await postMcpReload(targetWd); } catch { /* older daemon */ }
              const status = await getMcpStatus(targetWd);
              pushCommandNotice(`${t('cmd.mcp.trust.ok')}\n${formatMcpStatusText(status.servers, status.blocked, tt)}`);
            } else {
              pushCommandNotice(t('cmd.mcp.trust.failed', { error: result.error ?? 'trust failed' }));
            }
            return;
          }
          const status = await getMcpStatus(targetWd);
          pushCommandNotice(formatMcpStatusText(status.servers, status.blocked, tt));
        } catch (e) {
          pushCommandNotice(t('cmd.mcp.reload.failed', { error: e instanceof Error ? e.message : String(e) }));
        }
      },
      openSlashSkillsMenu: () => {
        // Open a pure SKILLS browser (not the full '/' command list — that's what
        // made running /skills look like it "reset to /"). Input stays '/', but the
        // menu shows only skills; typing anything drops back to normal filtering.
        // Trigger the skills fetch if it hasn't been loaded yet.
        setInput('/');
        setSlashQuery('');
        setSlashIndex(0);
        setSlashSkillsOnly(true);
        if (slashSkills === null && !slashLoading) {
          setSlashLoading(true);
          getSkills(effectiveWorkingDir || undefined)
            .then(setSlashSkills)
            .catch(() => setSlashSkills([]))
            .finally(() => setSlashLoading(false));
        }
        setSlashOpen(true);
        requestAnimationFrame(() => {
          const ta = textareaRef.current;
          if (!ta) return;
          ta.focus();
          ta.setSelectionRange(1, 1);
          resizeComposer(ta);
        });
      },
      notice: (text) => pushCommandNotice(text),
      submitPrompt: (text) => {
        if (busyRef.current) {
          setQueued((q) => [
            ...q,
            {
              id: randomUUID(),
              text,
              approvalMode: modeState.confirmedMode,
              kind: 'queue' as const,
            },
          ]);
          return;
        }
        return deliver(text, [], modeState.confirmedMode).then(() => undefined);
      },
      execServerCommand: async (command, arg) => {
        const SESSION_MUTATING = new Set(['undo', 'compact']);
        if (SESSION_MUTATING.has(command)) {
          if (busyRef.current) { showToast(t('cmd.session.busy'), 'warning'); return; }
        }
        const isCompact = command === 'compact';
        // 命令受理期间的会话身份必须冻结：压缩/回溯期间切换会话不能让回执
        // 去重载另一个会话（也不能拿另一个项目的 project_hash 去拉历史）。
        const compactSid = sessionId ?? activeIdRef.current;
        const compactHash = activeSession?.project_hash;
        if (isCompact) {
          // 本地压缩意图先占一个更高的 revision：服务器尚未 admit 时的旧快照
          // （phase=null）不得把用户刚点下的压缩标记抹掉；真正的 start 事件
          // 会以同一/更高 revision 覆盖它。
          if (compactSid) {
            runtimeRevisionBySessionRef.current.set(
              compactSid,
              (runtimeRevisionBySessionRef.current.get(compactSid) ?? 0) + 1,
            );
          }
          setSessionCompacting(compactSid, true, Date.now());
          setBusyAndClock(true, Date.now());
          busyRef.current = true;
          if (compactSid) {
            localTurnSessionsRef.current.add(compactSid);
            onTurnRunningChange?.(compactSid, true);
          }
        }
        try {
          let res: CommandResult;
          try {
            res = await postCommand({
              command,
              arg,
              session_id: compactSid ?? undefined,
              working_dir: effectiveWorkingDir ?? undefined,
              project_hash: compactHash ?? undefined,
              provider: provider ?? undefined,
            });
          } catch (e) {
            if (isCompact) setSessionCompacting(compactSid, false);
            if (isCompact) retireCompactPendingNotice();
            pushCommandNotice(t('chat.connError', { msg: e instanceof Error ? e.message : String(e) }));
            return;
          }
          if (res.kind === 'error') {
            if (isCompact) setSessionCompacting(compactSid, false);
            if (isCompact) retireCompactPendingNotice();
            pushCommandNotice(res.message);
            return;
          }
          if (res.kind === 'undo') {
            if (res.undone > 0 && compactSid) await reloadSessionTranscript(compactSid, compactHash);
            pushCommandNotice(res.undone > 0 ? t('cmd.undo.done', { n: res.undone }) : t('cmd.undo.none'));
            return;
          }
          if (res.kind === 'remember') { pushCommandNotice(t('cmd.remember.done', { scope: res.scope })); return; }
          if (res.kind === 'forget') { pushCommandNotice(t('cmd.forget.done', { n: res.removed.length })); return; }
          if (res.kind === 'memory') {
            const lines = [...res.global.map((e) => `[global] ${e}`), ...res.project.map((e) => `[project] ${e}`)];
            pushCommandNotice(lines.length ? `${t('cmd.memory.header')}\n${lines.join('\n')}` : t('cmd.memory.empty'));
            return;
          }
          if (res.kind === 'compact') {
            setSessionCompacting(compactSid, false);
            retireCompactPendingNotice();
            if (res.applied) {
              if (compactSid) await reloadSessionTranscript(compactSid, compactHash);
              const alreadyHasNotice = hasRecentCompactionNotice(messagesRef.current);
              if (!alreadyHasNotice) {
                const eventId = `compact:local:${randomUUID()}`;
                setMessages({
                  type: 'system_notice',
                  eventId,
                  partId: `${eventId}:1:notice`,
                  kind: 'compaction',
                  severity: 'info',
                  status: 'settled',
                  revision: 1,
                  text: t('cmd.compact.done', { n: res.removed_messages, before: res.before_tokens, after: res.after_tokens }),
                });
                const currentSid = sessionId ?? activeIdRef.current;
                if (currentSid) {
                  cacheActiveCanvasPreservingOlder(currentSid);
                  scheduleCanvasCacheSave();
                }
              }
              const compactedCacheState = resetTokenCacheState(res.after_tokens);
              const prevCompactedTokens = tokensRef.current;
              commitTokenUsage({
                ...(prevCompactedTokens ?? {
                  prompt: 0, completion: 0, total: 0, cached: 0, cached_estimated: false, reasoning: 0,
                }),
                prompt: res.after_tokens,
                completion: 0,
                total: res.after_tokens,
                cached: 0,
                cached_estimated: false,
                round_reasoning: 0,
                round_tool: 0,
                round_body: 0,
              }, compactedCacheState, false);
              // 压缩后的占用必须成为本会话的当前事实：内存快照 + 缓存都要落，
              // 否则刷新/切走再回来会被压缩前的旧 usage 覆盖。
              if (compactSid) {
                const compactCacheState = { lastPrompt: res.after_tokens, providerReportsCache: false };
                tokenUsageCacheRef.current.set(compactSid, {
                  tokens: {
                    ...(prevCompactedTokens ?? {
                      prompt: 0, completion: 0, total: 0, cached: 0, cached_estimated: false, reasoning: 0,
                    }),
                    prompt: res.after_tokens,
                    completion: 0,
                    total: res.after_tokens,
                    cached: 0,
                    cached_estimated: false,
                    round_reasoning: 0,
                    round_tool: 0,
                    round_body: 0,
                  },
                  cacheState: compactCacheState,
                  authoritative: false,
                  compacted: true,
                });
                tokenCacheRef.current = { ...compactCacheState };
                rememberContextBreakdown(compactSid, null);
                scheduleCanvasCacheSave();
              }
            } else {
              pushCommandNotice(t('cmd.compact.none'), { forceTail: true });
            }
            return;
          }
          if (res.kind === 'context') {
            pushCommandNotice(
              t('cmd.context.body', {
                used: res.used_tokens, msgs: res.total_messages,
                pct: Math.round(res.utilization * 100),
                window: res.ctx_window, name: res.ctx_name,
              })
            );
            commitTokenUsage({ prompt: res.used_tokens, completion: 0, total: res.used_tokens, cached: 0, cached_estimated: false }, resetTokenCacheState(res.used_tokens), false);
            return;
          }
          if (res.kind === 'whoami') {
            pushCommandNotice(res.logged_in
              ? t('cmd.whoami.body', { name: res.name ?? res.username ?? '', user: res.username ?? '', email: res.email ?? '—' })
              : t('cmd.whoami.none'));
            return;
          }
          if (res.kind === 'status') {
            pushCommandNotice(res.text);
            return;
          }
          if (res.kind === 'config') { pushCommandNotice(t('cmd.config.body', { path: res.path, provider: res.provider || '—' })); return; }
          if (res.kind === 'diff') { pushCommandNotice(res.stat.trim() ? res.stat : t('cmd.diff.clean')); return; }
          if (res.kind === 'cost') { pushCommandNotice(t('cmd.cost.body', { tokens: res.total_tokens, turns: res.turn_count })); return; }
          if (res.kind === 'todo') {
            if (!res.items.length) { pushCommandNotice(t('cmd.todo.empty')); return; }
            const mark = (s: string) => (s === 'completed' ? '[√]' : s === 'in_progress' ? '[~]' : '[ ]');
            pushCommandNotice(`${t('cmd.todo.header')}\n${res.items.map((i) => `${mark(i.status)} ${i.content}`).join('\n')}`);
            return;
          }
        } finally {
          if (isCompact) {
            setSessionCompacting(compactSid, false);
            retireCompactPendingNotice();
            // 手动压缩不是模型回答回合，不能把压缩耗时盖到上一条 assistant 的 elapsedMs 上。
            setBusyAndClock(false, undefined, { stamp: false });
            busyRef.current = false;
            if (compactSid) {
              localTurnSessionsRef.current.delete(compactSid);
              onTurnRunningChange?.(compactSid, false);
            }
          }
        }
      },
      initProject: () => {
        setConfirmModal({
          open: true,
          title: t('confirm.initTitle'),
          body: t('confirm.initBody'),
          danger: false,
          confirmLabel: t('confirm.confirmedBtn'),
          cancelLabel: t('common.cancel'),
          onConfirm: async () => {
            setRightPanelCollapsed(false);
            setRightPanelTab('terminal');
            dispatchOrQueueTerminalCommand('jeikcode init --force');
          },
        });
      },
      t,
    }),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [t, modeState, onCwdChanged, slashSkills, slashLoading, sessionId, cwd, activeSession, provider, messages.length],
  );

  // Append a non-fatal advisory as its OWN notice part (never merged into a text run,
  // never styled as an error). Mirrors appendToLastAssistant's last-assistant guard.
  function pushNoticeToLastAssistant(
    text: string,
    messageId?: string,
    meta?: {
      eventId?: string;
      severity?: 'info' | 'warning' | 'error';
      status?: 'active' | 'settled';
      noticeKind?: 'retry' | 'timeout' | 'rate_limit' | 'compaction' | 'truncation' | 'command' | 'error' | 'warning';
    },
  ) {
    const noticeId = meta?.eventId ?? (messageId ? `notice-${messageId}` : `notice-${randomUUID()}`);
    setMessages({
      type: 'notice',
      text,
      targetId: messageId,
      id: noticeId,
      eventId: meta?.eventId,
      severity: meta?.severity,
      status: meta?.status,
      noticeKind: meta?.noticeKind,
    });
    const currentSid = sessionId ?? activeIdRef.current;
    if (currentSid) {
      cacheActiveCanvasPreservingOlder(currentSid);
    }
  }

  function pushRateLimitedToLastAssistant(text: string, targetId?: string, eventId?: string) {
    // `targetId` is the assistant round this card belongs to; `id` is the card's
    // own row identity. The old code reused the target id as the new row id,
    // which guaranteed no anchor match and always appended a tail row.
    const rlId = eventId || (targetId ? `rl-${targetId}` : `rl-${randomUUID()}`);
    setMessages({ type: 'rate_limited', text, targetId, id: rlId, ...(eventId ? { eventId } : {}) });
    const currentSid = sessionId ?? activeIdRef.current;
    if (currentSid) cacheActiveCanvasPreservingOlder(currentSid);
  }

  function flushPendingAnchoredNoticesFor(sid?: string) {
    const keys = [sid, activeIdRef.current, sessionId, '__active__'].filter(
      (k, idx, arr): k is string => Boolean(k) && arr.indexOf(k) === idx,
    );
    let dispatched = false;
    for (const key of keys) {
      const queue = pendingAnchoredNoticesRef.current.get(key);
      if (!queue || queue.length === 0) continue;
      const { ready, remaining } = drainPendingAnchoredNotices(queue, messagesRef.current);
      if (ready.length === 0) continue;
      if (remaining.length > 0) pendingAnchoredNoticesRef.current.set(key, remaining);
      else pendingAnchoredNoticesRef.current.delete(key);
      for (const action of ready) {
        setMessages(action);
      }
      dispatched = true;
    }
    if (dispatched) {
      const cacheSid = sessionId ?? activeIdRef.current;
      if (cacheSid) {
        cacheActiveCanvasPreservingOlder(cacheSid);
        scheduleCanvasCacheSave();
      }
    }
  }

  function applyLiveSystemNotice(event: Extract<SSEEvent, { type: 'system_notice' }>) {
    const noticeSid = event.session_id ?? activeIdRef.current ?? sessionId;
    const rows = messagesRef.current;
    const alreadyExists = rows.some(
      (r) =>
        r.role === 'system' &&
        (r.id === event.event_id ||
          (r.parts ?? []).some((p) => p.kind === 'notice' && p.eventId === event.event_id)),
    );
    if (!alreadyExists && !hasNoticeAnchorInRows(rows, event.anchor_message_id)) {
      const key = noticeSid ?? '__active__';
      const prevQueue = pendingAnchoredNoticesRef.current.get(key) ?? [];
      pendingAnchoredNoticesRef.current.set(key, enqueuePendingAnchoredNotice(prevQueue, event));
      return;
    }
    setMessages(systemNoticeActionFromWire(event));
    if (noticeSid) {
      cacheActiveCanvasPreservingOlder(noticeSid);
      scheduleCanvasCacheSave();
    }
  }

  function applyBackgroundSystemNotice(
    targetSid: string,
    event: Extract<SSEEvent, { type: 'system_notice' }>,
  ) {
    const msgs = messageCacheRef.current.get(targetSid);
    const alreadyExists = !!msgs?.some(
      (r) =>
        r.role === 'system' &&
        (r.id === event.event_id ||
          (r.parts ?? []).some((p) => p.kind === 'notice' && p.eventId === event.event_id)),
    );
    if (msgs && (alreadyExists || hasNoticeAnchorInRows(msgs, event.anchor_message_id))) {
      const updated = reduceCanvasEvent(msgs, systemNoticeActionFromWire(event));
      if (updated !== msgs) messageCacheRef.current.set(targetSid, updated);
      return;
    }
    const prevQueue = pendingAnchoredNoticesRef.current.get(targetSid) ?? [];
    pendingAnchoredNoticesRef.current.set(
      targetSid,
      enqueuePendingAnchoredNotice(prevQueue, event),
    );
  }

  // 每当画布消息集更新（例如 user_identified 到达、文本落地或向上加载旧页 `older`），
  // 立即尝试释放等待锚点的 system_notice 队列。
  useEffect(() => {
    flushPendingAnchoredNoticesFor(activeIdRef.current ?? sessionId ?? undefined);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [messages, sessionId]);

  function updateToolInLastAssistant(
    id: string,
    update: Partial<ToolRow>,
    /** Optional second pass: derive extra fields from the CURRENT row (e.g. settle
     *  subtask rows from the authoritative tool output). Return undefined for no-op. */
    derive?: (tool: ToolRow) => Partial<ToolRow> | undefined,
  ) {
    setMessages({ type: 'tool_update', id, update, derive });
  }

  function finalizePendingToolsOnCanvas() {
    const follow = timelineFollowRef.current;
    follow?.beginSwap();
    setMessages({ type: 'finalize_tools' });
    follow?.endSwap();
  }

  function closeOpenArtifactFence() {
    if (!artifactOpenRef.current) return;
    artifactOpenRef.current = false;
    const fenceLen = artifactFenceLenRef.current || 3;
    const marker = '`'.repeat(fenceLen);
    appendToLastAssistant('\n' + marker + '\n', { skipReplayDedup: true });
    artifactFenceLenRef.current = 3;
    if (activeIdRef.current) artifactOpenBySessionRef.current.delete(activeIdRef.current);
  }

  function addToolToLastAssistant(
    tool: ToolRow,
    messageId?: string,
    recordSeq?: number,
    beforeMessageId?: string,
  ) {
    setMessages({ type: 'tool_start', tool, messageId, recordSeq, beforeMessageId });
  }

  /**
   * 对标 opencode 多会话后台推送体系：
   * 当用户切到其他会话时，本会话的流式读者在后台持续存活并接收事件，
   * 实时将事件（text, reasoning, tool_start, tool_output, tool_result, done）沉淀进对应会话的缓存字典中。
   * 彻底实现：后台任务完成后切回会话，最后一条正文与工具结果 0ms 纯内存即现，无需刷新，绝不丢失！
   */
  function applyEventToSessionCache(targetSid: string, event: SSEEvent) {
    event = unwrapMcpDisplayEvent(event);
    if (event.type === 'steered') {
      foldSteeredInputs(
        event.inputs ?? [],
        event.client_input_ids,
        targetSid,
        (event as any).timestamps,
        {
          seq: (event as { seq?: number }).seq,
          ...(anchorForSteer(event) ? { replay: true, anchor: anchorForSteer(event) } : {}),
        },
      );
      return;
    }
    if (event.type === 'context_compacted') {
      // No usage event follows a compaction: refresh the background session's
      // cached context meter immediately so switching back never shows the
      // pre-compaction number. Also clear the stream cursor because message indices compacted.
      clearStreamCursor(targetSid);
      setSessionCompacting(targetSid, false);
      const prompt = Math.max(0, event.tokens);
      const prevSnap = tokenUsageCacheRef.current.get(targetSid);
      tokenUsageCacheRef.current.set(targetSid, {
        tokens: {
          ...(prevSnap?.tokens ?? {}),
          prompt,
          completion: 0,
          total: prompt,
          cached: 0,
          cached_estimated: false,
          round_reasoning: 0,
          round_tool: 0,
          round_body: 0,
        },
        cacheState: {
          lastPrompt: prompt,
          providerReportsCache: false,
        },
        authoritative: false,
        compacted: true,
      });
      rememberContextBreakdown(targetSid, null);
      return;
    }
    if (event.type === 'state') {
      // 权威运行状态：重连即可收敛，无需任何业务轮询（本地刚点发送的交接窗口除外）。
      if (
        event.running === false &&
        !hasRunningLocalSend(targetSid) &&
        !isSessionTurnHandoverProtected(targetSid)
      ) {
        settleSessionRunningState(targetSid);
      }
      return;
    }
    if (event.type === 'system_notice') {
      applyBackgroundSystemNotice(targetSid, event);
      return;
    }
    // 后台冷会话或刚清空缓存的会话切回前若收到实时流，允许从空画布开始累积尾窗（切回时再与磁盘尾部归并）。
    const msgs = messageCacheRef.current.get(targetSid) ?? [];
    if (event.type === 'display_notice') {
      messageCacheRef.current.set(
        targetSid,
        reduceCanvasEvent(msgs, {
          type: 'authoritative_notice',
          id: event.id,
          seq: event.display_seq,
          text: event.text,
          ts: event.created_at,
        }),
      );
      return;
    }
    if (event.type === 'user_identified') {
      turnUserAnchorBySessionRef.current.set(targetSid, event.message_id);
      const alreadyOnCache = msgs.some(
        (m) => m.role === 'user' && (m.id === event.message_id || m.clientInputId === event.message_id),
      );
      if (!alreadyOnCache && event.message_id) {
        const bgQueued = queuedBySessionRef.current.get(targetSid) ?? [];
        const matchedSteer = bgQueued.find(
          (item) =>
            item.clientInputId === event.message_id &&
            (item.kind === 'steer' || item.kind === 'steering'),
        );
        if (matchedSteer) {
          foldSteeredInputs(
            [{ text: matchedSteer.text, images: matchedSteer.images, message_id: event.message_id }],
            [matchedSteer.clientInputId ?? null],
            targetSid,
            [matchedSteer.createdAt],
          );
          return;
        }
      }
      messageCacheRef.current.set(targetSid, bindUserMessageIdentity(msgs, event.message_id));
      return;
    }
    if (event.type === 'text') {
      // 与前台 `handleEvent` 同一个 reducer：身份盖章 / 段合并 / 去重规则完全一致，
      // 否则切回会话时同一帧会得到与实时渲染不同的结果。
      messageCacheRef.current.set(targetSid, reduceCanvasEvent(msgs, {
        type: 'text',
        content: event.content,
        replay: (event as { replay?: boolean }).replay === true,
        messageId: event.message_id,
        partId: event.part_id,
        partRev: event.part_rev,
        recordSeq: (event as { seq?: number }).seq,
        beforeMessageId: (event as { insert_before_message_id?: string }).insert_before_message_id,
      }));
      return;
    }
    if (event.type === 'artifact_start') {
      if (event.id?.startsWith('file-')) {
        artifactOpenBySessionRef.current.delete(targetSid);
        return;
      }
      const lang = (event.language ?? '').trim();
      const fenceLen = typeof event.fence_len === 'number' && event.fence_len >= 3 ? event.fence_len : 3;
      const marker = '`'.repeat(fenceLen);
      const fence = (lang ? marker + lang : marker) + '\n';
      const lastMsg = msgs[msgs.length - 1];
      let prefix = '';
      if (lastMsg && lastMsg.role === 'assistant') {
        const lastPart = lastMsg.parts[lastMsg.parts.length - 1];
        if (lastPart && lastPart.kind === 'text' && lastPart.text && !lastPart.text.endsWith('\n')) {
          prefix = '\n';
        }
      }
      messageCacheRef.current.set(targetSid, paintCachedAssistantDelta(msgs, 'text', prefix + fence));
      artifactOpenBySessionRef.current.set(targetSid, fenceLen);
      return;
    }
    if (event.type === 'artifact_content') {
      if (event.id?.startsWith('file-')) return;
      messageCacheRef.current.set(targetSid, paintCachedAssistantDelta(msgs, 'text', event.content));
      return;
    }
    if (event.type === 'artifact_end') {
      if (event.id?.startsWith('file-')) {
        artifactOpenBySessionRef.current.delete(targetSid);
        return;
      }
      const fenceLen = artifactOpenBySessionRef.current.get(targetSid) || 3;
      const marker = '`'.repeat(fenceLen);
      messageCacheRef.current.set(targetSid, paintCachedAssistantDelta(msgs, 'text', '\n' + marker + '\n'));
      artifactOpenBySessionRef.current.delete(targetSid);
      return;
    }
    if (event.type === 'reasoning') {
      messageCacheRef.current.set(targetSid, reduceCanvasEvent(msgs, {
        type: 'reasoning',
        content: event.content,
        replay: (event as { replay?: boolean }).replay === true,
        messageId: event.message_id,
        partId: event.part_id,
        partRev: event.part_rev,
        recordSeq: (event as { seq?: number }).seq,
        beforeMessageId: (event as { insert_before_message_id?: string }).insert_before_message_id,
      }));
      return;
    }
    if (event.type === 'warning') {
      messageCacheRef.current.set(
        targetSid,
        paintAssistantNotice(msgs, t('chat.warning', { msg: event.message }), event.message_id)
      );
      return;
    }
    if (event.type === 'user') {
      if (event.internal === true) return;
      const echoedOperation = event.client_input_id ?? event.message_id ?? null;
      const userReplay = isReplayUserFrame(event);
      if (shouldDropStaleUserFrame(targetSid, echoedOperation, userReplay)) return;
      if (!userReplay || !isCancelledOperation(targetSid, echoedOperation)) {
        noteTurnOperation(targetSid, echoedOperation);
        beginTokenTurn(targetSid, echoedOperation ?? `remote:${Date.now()}`);
      }
      const userText = event.display_text ?? visibleUserText(event.content);
      const hasImages = Array.isArray(event.images) && event.images.length > 0;
      if (!userText && !hasImages) return;
      const created = event.created_at && event.created_at > 0 ? event.created_at : Date.now();
      const knownUserId = event.message_id ?? event.client_input_id;
      noteTurnOperation(targetSid, knownUserId);
      if (
        !shouldAcceptUserFrame({
          messages: msgs,
          knownUserId,
          isReplay: false,
        })
      ) {
        return;
      }
      // `/chat/watch` 续传会在头部重发本轮最初的 `opening_user`（如 16:45）。若后台缓存窗口已经
      // 包含更新的用户提问（如 16:56 的转向）或该提问在大纲里位于窗口偏移之上，绝不能把它当成
      // 新消息追加到缓存末尾（否则切回会话时 16:45 会倒挂在 16:56 下方）。
      const backgroundOutline = turnOutlineBySessionRef.current.get(targetSid) ?? [];
      const bgOffset = historyOffsetBySessionRef.current.get(targetSid) ?? 0;
      const outlineHit = [...backgroundOutline]
        .reverse()
        .find((turn) => outlineMatchesPrompt(turn, event.content, knownUserId));
      if (outlineHit && outlineHit.index < bgOffset) {
        return;
      }
      // 与前台 handleEvent 保持同一幂等契约：无关联 ID 的历史回放帧无法与磁盘行对账，禁止盲目追加。
      if (
        !shouldAcceptUserFrame({
          messages: msgs,
          knownUserId,
          isReplay: userReplay,
        })
      ) {
        return;
      }
      if (!userReplay) {
        // 后台会话的新用户提问也开启新 turn：重置本轮累积输出/计费，只保留历史上下文占用。
        const bgUserDelta = estimateTextTokens(userText);
        const bgPrev = tokenUsageCacheRef.current.get(targetSid);
        if (bgPrev) {
          tokenUsageCacheRef.current.set(targetSid, {
            ...bgPrev,
            tokens: {
              ...bgPrev.tokens,
              prompt: (bgPrev.tokens.prompt ?? 0) + bgUserDelta,
              total: (bgPrev.tokens.total ?? 0) + bgUserDelta,
              reasoning: 0,
              tool: 0,
              body: 0,
              turn_completion: 0,
              turn_billable: 0,
              round_reasoning: 0,
              round_tool: 0,
              round_body: 0,
              settled_request_id: null,
              turn_id: null,
            },
          });
        }
      }
      let nextIndex = outlineHit?.index ?? (historyTotalBySessionRef.current.get(targetSid) ?? 0);
      if (outlineHit == null) {
        for (const message of msgs) {
          if (message.sourceIndex != null) nextIndex = Math.max(nextIndex, message.sourceIndex + 1);
        }
      }
      const painted = paintUserMessage(msgs, event.content, created, () => ({
        role: 'user' as const,
        parts: [{ kind: 'text', text: userText }],
        ts: created,
        // 后台回声只画数组因果位次，绝不合成 sourceIndex：窗口总数/大纲下标
        // 都不是真实转录坐标，写进去会在切回时把这条提问插到在途工具轮之前。
        ...(isSteerUserMessage({ role: 'user', content: event.content }) ? { isSteer: true } : {}),
        // 新后端回声直接带落盘 id；后台缓存也必须带上，切回时才能按 id 收敛。
        ...(event.message_id ? { id: event.message_id } : {}),
      }), { clientInputId: knownUserId });
      messageCacheRef.current.set(
        targetSid,
        clearPendingInputFlag(painted, knownUserId),
      );
      // 后台会话的右栏也必须跟着画布走：否则切回来时导航缺最新提问。
      const backgroundOrdinal = backgroundOutline.length > 0
        ? Math.max(...backgroundOutline.map((item) => item.ordinal ?? 0)) + 1
        : 0;
      rememberTurnOutline(
        userText || (hasImages ? '[图片]' : ''),
        nextIndex,
        backgroundOrdinal,
        knownUserId,
        targetSid,
      );
      return;
    }
    // 服务端权威快照已明确“清单为空”时，回放旧 todo 帧绝不能把旧计划复活。
    // 只有 replay=false 的实时帧可以重新打开清单。
    const replayTodoFrame = (event as { replay?: boolean }).replay === true;
    const suppressTodoReplay =
      (event.type === 'tool_result' || event.type === 'tool_start') &&
      isTodoTool(event.name) &&
      replayTodoFrame &&
      !!targetSid &&
      todoBoardEmptyRef.current.has(targetSid);
    if (!suppressTodoReplay && event.type === 'tool_result' && isTodoTool(event.name)) {
      const fromOutput = parseTodosFromOutput(event.output);
      if (fromOutput !== null) {
        const doc = reduceLiveTodo(
          liveTodoDoc(targetSid),
          { type: 'result', callId: event.id, items: fromOutput },
        );
        writeLiveTodo(targetSid, doc, { bumpEpoch: !replayTodoFrame });
        if (!replayTodoFrame) noteLiveTodoDocument(targetSid, doc);
      }
    } else if (!suppressTodoReplay && event.type === 'tool_start' && isTodoTool(event.name)) {
      const argsStr = formatArgs(event.arguments);
      if (argsStr) {
        const appliedIds = appliedTodoIdsFor(targetSid);
        const curTodos = activeTodosBySessionRef.current.get(targetSid) ?? null;
        const nextTodos = foldLiveTodo({
          state: curTodos,
          remembered: curTodos,
          name: event.name,
          args: argsStr,
          callId: event.id,
          appliedIds,
        });
        // 后台会话的折叠同样要落盘幂等键（跨会话重放也不能把清单打回旧状态）。
        persistAppliedTodoIds();
        if (nextTodos && nextTodos.length > 0) {
          const doc = reduceLiveTodo(
            liveTodoDoc(targetSid),
            { type: 'preview', callId: event.id, items: nextTodos },
          );
          writeLiveTodo(targetSid, doc, { bumpEpoch: !replayTodoFrame });
          if (!replayTodoFrame) noteLiveTodoDocument(targetSid, doc);
        }
      }
    }

    // 与前台 `handleEvent` 共用同一套纯 reducer（`reduceCanvasEvent`）。
    // 这里曾手写第二份工具/正文合并逻辑，正是「两台端一边 3 个工具、一边 2 个工具」
    // 的直接来源：同样的事件在两份实现里得到不同的 parts 顺序与去重结果。
    let next: Message[] = msgs;

    switch (event.type) {
      case 'tool_batch':
        clearPreparingTools(targetSid);
        break;
      case 'model_request_started':
        clearPreparingTools(targetSid);
        break;
      case 'tool_call_streaming':
        if ((event as { replay?: boolean }).replay !== true) {
          upsertPreparingTool(targetSid, event);
        }
        break;
      case 'tool_start': {
        removePreparingToolOnStart(targetSid, event.id, event.name);
        const argsStr = formatArgs(event.arguments);
        const subtasks = event.name === 'task' ? subtasksFromTaskArgs(argsStr) ?? undefined : undefined;
        next = reduceCanvasEvent(next, {
          type: 'tool_start',
          tool: {
            id: event.id,
            name: event.name,
            args: argsStr,
            status: 'pending',
            ...(subtasks ? { subtasks } : {}),
          },
          messageId: event.message_id,
          recordSeq: (event as { seq?: number }).seq,
          beforeMessageId: (event as { insert_before_message_id?: string }).insert_before_message_id,
        });
        break;
      }
      case 'tool_output':
        if (!event.id) break;
        next = reduceCanvasEvent(next, {
          type: 'tool_output',
          id: event.id,
          chunk: event.chunk ?? '',
          replay: (event as { replay?: boolean }).replay === true,
        });
        break;
      case 'tool_finished':
        next = reduceCanvasEvent(next, {
          type: 'tool_finished',
          id: event.id,
          success: event.success,
          ...(event.output !== undefined ? { output: event.output } : {}),
        });
        break;
      case 'model_switch':
        next = reduceCanvasEvent(next, {
          type: 'model_switch',
          messageId: event.message_id,
          model: event.model,
          ...(event.reasoning_effort ? { effort: event.reasoning_effort } : {}),
        });
        break;
      case 'tool_timing': {
        // Observability only: attach the persisted anchors to the existing row.
        // A replayed `running` frame must never downgrade a settled row.
        const settled = event.status !== 'running';
        const nextStatus: ToolRow['status'] =
          event.status === 'running' ? 'pending' : event.status;
        next = reduceCanvasEvent(next, {
          type: 'tool_update',
          id: event.id,
          update: {
            status: nextStatus,
            started_at: event.started_at,
            ...(event.finished_at != null ? { finished_at: event.finished_at } : {}),
            ...(event.duration_ms != null ? { duration_ms: event.duration_ms } : {}),
            ...(event.switch_ms != null ? { switch_ms: event.switch_ms } : {}),
            ...(event.task_id ? { task_id: event.task_id } : {}),
            ...(event.background_kind ? { background_kind: event.background_kind } : {}),
          },
          derive: (tool) => {
            const terminal =
              tool.status === 'done' ||
              tool.status === 'error' ||
              tool.status === 'incomplete' ||
              tool.status === 'promoted' ||
              tool.status === 'detached';
            return !settled && terminal
              ? {
                  status: tool.status,
                  started_at: tool.started_at,
                  finished_at: tool.finished_at,
                  duration_ms: tool.duration_ms,
                  switch_ms: tool.switch_ms,
                  task_id: tool.task_id,
                  background_kind: tool.background_kind,
                }
              : undefined;
          },
        });
        if (
          (event.status === 'promoted' || event.status === 'detached') &&
          targetSid === (activeIdRef.current ?? sessionId)
        ) {
          void refreshSessionTasks(targetSid);
        }
        break;
      }
      case 'tool_progress':
        next = reduceCanvasEvent(next, { type: 'tool_progress', id: event.id, progress: event.progress });
        break;
      case 'tool_result':
        next = reduceCanvasEvent(next, {
          type: 'tool_result',
          id: event.id,
          name: event.name,
          arguments: event.arguments,
          output: event.output,
          success: event.success,
          durationMs: event.duration_ms,
          taskId: event.task_id,
          backgroundKind: event.background_kind,
        });
        if (event.background_kind && targetSid === (activeIdRef.current ?? sessionId)) {
          void refreshSessionTasks(targetSid);
        }
        break;
      case 'visible_system_event':
        next = reduceCanvasEvent(next, {
          type: 'visible_system_event',
          messageId: event.message_id,
          text: event.text,
          systemEvent: event.system_event,
          turnRootMessageId: event.turn_root_message_id,
          ts: event.created_at_ms,
        });
        if (targetSid === (activeIdRef.current ?? sessionId)) {
          void refreshSessionTasks(targetSid);
        }
        break;
      case 'tokens': {
        if (cancelledTokenSessionsRef.current.has(targetSid)) break;
        const prevSnap = tokenUsageCacheRef.current.get(targetSid);
        const resolved = resolveTokenCache(
          { prompt: event.prompt, cached: event.cached },
          prevSnap?.cacheState ?? createTokenCacheState(),
        );
        const nextTokens = settleTokenUsage(prevSnap?.tokens ?? null, event, resolved);
        recordAuthoritativeTokenBaseline(targetSid, nextTokens, resolved.nextState);
        break;
      }
      case 'context_breakdown': {
        rememberContextBreakdown(targetSid, contextBreakdownFromWire(event));
        break;
      }
      case 'done':
      case 'stopped':
      case 'error': {
        clearPreparingTools(targetSid);
        if (event.type !== 'done' || isCancelledChatStopReason(event.stop_reason)) {
          restoreTokenBaseline(targetSid);
        } else {
          completeTokenTurn(targetSid);
        }
        next = reduceCanvasEvent(next, { type: 'settle_active_notices' });
        const openFence = artifactOpenBySessionRef.current.get(targetSid);
        if (openFence) {
          artifactOpenBySessionRef.current.delete(targetSid);
          const marker = '`'.repeat(openFence);
          const msgsAfter = messageCacheRef.current.get(targetSid);
          if (msgsAfter && msgsAfter.length > 0) {
            messageCacheRef.current.set(
              targetSid,
              paintCachedAssistantDelta(msgsAfter, 'text', '\n' + marker + '\n')
            );
          }
        }
        backgroundRunningSessionsRef.current.delete(targetSid);
        localTurnSessionsRef.current.delete(targetSid);
        onTurnRunningChange?.(targetSid, false);
        const liveDoc = liveTodoDoc(targetSid);
        const settled = settleLiveTodo(liveDoc);
        if (settled.archive) {
          next = placeArchivedTodos(next, settled.archive, liveDoc?.revision ?? null);
          writeLiveTodo(targetSid, settled.next);
        }
        if (event.type === 'done' && event.elapsed_ms != null) {
          next = stampLastAssistantElapsed(next, event.elapsed_ms, event.server_ts, {
            overwrite: true,
            authoritative: true,
          });
        }
        if (next.length > 0) {
          messageCacheRef.current.set(targetSid, next);
        }
        const ph = projectHashBySessionRef.current.get(targetSid) || viewedProjectHashRef.current || activeSession?.project_hash || '';
        if (ph) {
          void syncSessionCacheFromDisk(ph, targetSid);
        }
        const folder = (effectiveWorkingDir ?? '').split(/[\\/]/).filter((p) => p.length > 0).pop() ?? '';
        const sessionName = activeSession?.name || folder || 'JeikCode';
        const previewText = event.type === 'error' ? (event.message || 'Error occurred') : 'Task completed';
        dispatchSystemNotification({
          title: sessionName,
          body: previewText,
          sessionId: targetSid,
          tag: `${targetSid}:done`,
          postSystemNotifyFn: postSystemNotify,
        });
        break;
      }
    }
    const pendingBgQueue = pendingAnchoredNoticesRef.current.get(targetSid);
    if (pendingBgQueue && pendingBgQueue.length > 0) {
      const drained = drainPendingAnchoredNotices(pendingBgQueue, next);
      if (drained.ready.length > 0) {
        if (drained.remaining.length > 0) pendingAnchoredNoticesRef.current.set(targetSid, drained.remaining);
        else pendingAnchoredNoticesRef.current.delete(targetSid);
        for (const act of drained.ready) {
          next = reduceCanvasEvent(next, act);
        }
      }
    }
    if (next !== msgs && (next.length > 0 || messageCacheRef.current.has(targetSid))) {
      messageCacheRef.current.set(targetSid, next);
    }
  }

  /**
   * 画布反哺缓存（防抖 800ms）。
   *
   * 断点续传只保证「不再重发已画过的帧」，它不负责把画布存下来：如果画布不落缓存，
   * 刷新后画布会退回旧缓存，而游标却已超前 —— 服务器就只补新帧，中间那段直接丢。
   * 所以每处理完一帧就排队一次缓存写入（L1 同步、L2 异步），回合收尾另有强制写入。
   */
  const canvasCacheTimerRef = useRef<number | null>(null);
  /**
   * Persist the UNION of the full L1 canvas and the visible window.
   *
   * A warm switch trims the DOM to its 48-message active window but keeps the
   * full history in `messageCacheRef`. Saving only `messagesRef` overwrote L2
   * with that window on every debounce/turn-end, so the next cold start lost
   * the earlier history all over again. Merge both views instead.
   */
  function canvasCachePayload(target: string): {
    messages: Message[];
    offset: number;
    total: number;
  } {
    const active = activeIdRef.current === target;
    const cached = messageCacheRef.current.get(target);
    // 压缩中的“正在压缩…”占位行是瞬态，绝不能落盘成历史。
    const pendingCompact = compactPendingNoteRef.current;
    const display = active
      ? (pendingCompact
          ? messagesRef.current.filter((m) => m !== pendingCompact)
          : messagesRef.current)
      : [];
    const messages = active
      ? (cached && cached.length > 0 ? unionOlderHistory(display, cached) : display)
      : (cached ?? []);
    return {
      messages,
      offset:
        historyOffsetBySessionRef.current.get(target) ??
        (active ? historyOffsetRef.current : 0),
      total:
        historyTotalBySessionRef.current.get(target) ??
        (active ? historyTotalRef.current : 0),
    };
  }

  function scheduleCanvasCacheSave() {
    if (canvasCacheTimerRef.current != null) return;
    canvasCacheTimerRef.current = window.setTimeout(() => {
      canvasCacheTimerRef.current = null;
      const target = activeIdRef.current ?? sessionId;
      if (!target) return;
      const hash =
        projectHashBySessionRef.current.get(target) ??
        activeSession?.project_hash ??
        viewedProjectHashRef.current ??
        '';
      if (!hash) return;
      const outline =
        turnOutlineRef.current.length > 0
          ? turnOutlineRef.current
          : turnOutlineBySessionRef.current.get(target) ?? [];
      const payload = canvasCachePayload(target);
      const tokenSnapshot = tokenUsageCacheRef.current.get(target);
      // 缓存必须按 target 会话取状态：禁止把当前视图的 todos 写进后台会话缓存。
      const cacheTodos =
        activeTodosBySessionRef.current.get(target) ??
        (target === activeIdRef.current ? activeTodosRef.current : null);
      commitCanvasCache(hash, target, {
        messages: payload.messages,
        todos: cacheTodos,
        todoRevision: todoStampBySessionRef.current.get(target)?.revision ?? 0,
        queue: queuedBySessionRef.current.get(target) ?? null,
        queueRevision: queueRevisionBySessionRef.current.get(target) ?? 0,
        turns: outline,
        tokenUsage: tokenSnapshot?.tokens ?? null,
        // 快照存在时总是显式写入布尔值：真实 usage 后为 false（清除压缩标记），
        // 刚压缩后为 true（刷新时优先于服务端压缩前的旧 usage）。
        ...(tokenSnapshot ? { compacted: tokenSnapshot.compacted === true } : {}),
        historyOffset: payload.offset,
        historyTotal: payload.total,
        revision: cacheRevisionBySessionRef.current.get(target),
        phase: busyRef.current ? 'live' : 'terminal',
        operationId: currentOperationBySessionRef.current.get(target) ?? null,
      });
    }, 800);
  }

  // 画布不是只由 SSE 推进：命令提示、压缩完成、停止提示都是本地提交。
  // 没有后续事件时旧的 event-driven 保存永远轮不到它们，刷新就会退回旧缓存。
  useEffect(() => {
    // Keep the debounced snapshot alive during streaming: a refresh mid-turn
    // has no display-log rows yet, so the local cache is the only source of the
    // already-rendered tail until the turn terminal writes the transcript.
    if (loading) return;
    scheduleCanvasCacheSave();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [messages, turnOutline, loading]);

  /**
   * 直播内容帧本身就是「服务端正在本会话执行」的证据：任何一次过早收尾把 busy
   * 清掉后，下一帧都会把它点亮回来。回放帧不参与（它们只补历史；否则用户刚按下
   * 停止，重连重放会立刻把红方块点亮回去）。
   */
  function noteRunningProofFrame(
    event: SSEEvent,
    opts?: { requireReplayDedup?: boolean },
  ) {
    const explicitReplay = (event as { replay?: boolean }).replay;
    const replay =
      explicitReplay === true ||
      (explicitReplay === undefined && opts?.requireReplayDedup === true);
    if (!isRunningProofFrame(event.type, replay)) return;
    if (busyRef.current) return;
    const sid =
      (event as { session_id?: string }).session_id ??
      activeIdRef.current ??
      sessionId ??
      null;
    // 只点亮当前视图：后台会话的运行态由 activity / 侧栏自己的通道维护。
    if (!sid || sid !== activeIdRef.current) return;
    if (event.type === 'user' || event.type === 'steered') {
      clearManualStopGuard(sid);
    }
    // 用户刚点过停止 / 刚结算完：2.5s 防抖窗口内不让残留旧帧把它弹回去。
    if (isSessionInManualStopGuard(sid)) return;
    if (isTerminalFromOtherTurn(event as { operation_id?: string; session_id?: string }, sid)) return;
    armRunningForSession(sid);
  }

  /** @param opts.observerOnly Reserved for pure third-party observers that must
   *  not own interactive modals. /chat/watch reattach after refresh MUST call
   *  without this flag so Build-mode permission_request is restored. */
  function handleEvent(
    event: SSEEvent,
    opts?: {
      observerOnly?: boolean;
      requireReplayDedup?: boolean;
      repeatUserAfterSettled?: boolean;
      steerAnchor?: TurnUserAnchor;
      targetSid?: string;
      /** Replayed previous-turn row: place it before this user message id. */
      insertBeforeMessageId?: string;
    },
  ) {
    event = unwrapMcpDisplayEvent(event);
    const eventSessionId =
      opts?.targetSid ??
      ('session_id' in event ? event.session_id : undefined) ??
      activeIdRef.current ??
      sessionId;
    forwardModelPerfEvent(eventSessionId, event);
    if (opts?.targetSid && activeIdRef.current !== opts.targetSid) {
      applyEventToSessionCache(
        opts.targetSid,
        opts.insertBeforeMessageId
          ? ({ ...event, insert_before_message_id: opts.insertBeforeMessageId } as unknown as SSEEvent)
          : event,
      );
      return;
    }
    const observerOnly = opts?.observerOnly === true;
    const requireReplayDedup = opts?.requireReplayDedup === true;
    const replayFrame = isReplayUserFrame(event as SSEEvent & { replay?: boolean; seq?: number });
    if (event.type !== 'text') {
      flushPendingText();
    }
    noteRunningProofFrame(event, opts);
    switch (event.type) {
      case 'runtime_info': {
        const rtSid = eventSessionId ?? activeIdRef.current ?? sessionId;
        if (!event.provider) break;
        if (rtSid) {
          const rtKey = providerCacheKey(rtSid);
          if (!replayFrame || !providerCacheRef.current.has(rtKey)) {
            providerCacheRef.current.set(rtKey, event.provider);
            if (activeIdRef.current === rtSid) {
              setProvider(event.provider);
              providerPinnedRef.current = true;
            }
          }
        } else if (
          !observerOnly &&
          !replayFrame &&
          (abortRef.current !== null || activeStreamRequestIdRef.current !== null)
        ) {
          // Only let an unaddressed `runtime_info` update the new-chat draft
          // when this tab owns an active local `/chat` turn before
          // `session_assigned` arrives; background/replay frames without a
          // session id must never overwrite or pin `'__new__'`.
          providerCacheRef.current.set(NEW_SESSION_PROVIDER_KEY, event.provider);
          setProvider(event.provider);
          providerPinnedRef.current = true;
        }
        break;
      }
      case 'session_assigned':
        // Bind a brand-new `/chat` conversation before model/provider work can
        // fail or the SSE transport can disappear. Mark the current canvas as
        // already loaded so the App state update cannot replace the optimistic
        // first turn with an empty history fetch.
        // Watch replay also emits this event. Only the tab that already owns
        // POST /chat may claim the turn; an observer or a refresh must keep
        // receiving the rest of the replay.
        {
          const previousId = activeIdRef.current;
          const claim = sessionAssignedClaimsLocalTurn({
            ownsOpenStream:
              abortRef.current !== null || activeStreamRequestIdRef.current !== null,
            previousIdIsLocalTurn: !!(
              previousId && localTurnSessionsRef.current.has(previousId)
            ),
          });
          if (claim) localTurnSessionsRef.current.add(event.session_id);
          // 后台 watcher 的 replay 同样会带 session_assigned。只有事件会话就是当前视图
          // （落地页尚无视图且 App 也没有选中别的会话才算）时才允许认领画布/session id；
          // 用户已切到别的会话时认领会把视图拽回、并把该会话的画布搬进另一个会话的缓存。
          const viewingThisSession =
            previousId === event.session_id ||
            (!previousId && (!sessionId || sessionId === event.session_id));
          if (viewingThisSession) {
            if (previousId && previousId !== event.session_id && messageCacheRef.current.has(previousId)) {
              const cached = messageCacheRef.current.get(previousId);
              if (cached) messageCacheRef.current.set(event.session_id, cached);
            }
            activeIdRef.current = event.session_id;
            loadedForRef.current = event.session_id;
            onSessionId(event.session_id);
          } else {
            onSessionId(event.session_id, { claimView: false });
          }
        }
        break;
      case 'command_output':
        pushCommandNotice(event.text);
        break;
      case 'session_renamed':
        if (!activeIdRef.current || event.session_id === activeIdRef.current) {
          onSessionRenamed?.(event.name);
        }
        break;

      case 'user': {
        // Fan-out / `/chat/watch` admitted-user event. Own `/chat` turns also
        // receive this on the primary SSE after we added fanout — must not
        // re-append or drop the optimistic empty assistant (that made text /
        // reasoning appends no-op while sticky todos still updated).
        if (event.internal === true) break;
        // Server text first; `visibleUserText` only parses protocol strings for
        // legacy daemons that do not send `display_text`.
        const userText = event.display_text ?? visibleUserText(event.content);
        const echoedSid = event.session_id ?? sessionId ?? activeIdRef.current ?? null;
        const echoedOperation = event.client_input_id ?? event.message_id ?? null;
        // requireReplayDedup 只约束画面幂等；首次连接期间的实时回声仍必须推进指标。
        const userReplay = isReplayUserFrame(event);
        // 仅丢弃已取消操作或重连回放的旧回合；异地实时发出的新回合 user 必须立即接管。
        if (shouldDropStaleUserFrame(echoedSid, echoedOperation, userReplay)) break;
        // The user echo carries the client correlation id (= persisted message
        // id). Bind it so a terminal from this turn is accepted by id.
        noteTurnOperation(echoedSid, echoedOperation);
        if (
          echoedSid
          && cancelledTokenSessionsRef.current.has(echoedSid)
          && (!echoedOperation || isCancelledOperation(echoedSid, echoedOperation))
        ) break;
        const hasImages = Array.isArray(event.images) && event.images.length > 0;
        // 关键防呆拦截：若既无可见文本也无图片附件，绝不能画空气泡！
        if (!userText && !hasImages) {
          break;
        }
        // 优先按服务端回传的客户端关联键精确认领（`/chat` 的 `request_id`）；
        // 无 id（legacy / 第三方端）才退化为文本比对。
        const echoIdx = findPendingSelfEchoIndex(pendingSelfEchoRef.current, event);
        if (echoIdx >= 0) {
          pendingSelfEchoRef.current.splice(echoIdx, 1);
          // 服务端确认本次投递：清除本地取消保护，后续终态/usage 才能正常结算。
          if (!userReplay && echoedSid) beginTokenTurn(echoedSid, echoedOperation ?? echoedSid);
          // 乐观气泡此刻才拿到服务端身份：把关联键盖到那一行上。否则断线重连时回放的
          // 同一条提问会因“行上没有身份”被当成新消息再画一份。
          if (event.client_input_id || event.message_id) {
            setMessages({
              type: 'bind_user',
              clientInputId: event.client_input_id,
              messageId: event.message_id,
            });
            const echoSid = sessionId ?? activeIdRef.current;
            if (echoSid) cacheActiveCanvasPreservingOlder(echoSid);
          }
          break;
        }
        // 身份优先：同一条提问已经在画布上（编辑后的行 / 回放 / 跨端回声）绝不能再画第二份。
        // 编辑会保留原 id 改写正文，而重连回放帧可能仍携带**旧正文**；只按
        // `client_input_id` 判重时，缺该字段的回放帧会把旧提问叠加到编辑后的行下面。
        const knownUserId = event.message_id ?? event.client_input_id;
        if (
          !shouldAcceptUserFrame({
            messages: messagesRef.current,
            knownUserId,
            isReplay: false,
          })
        ) {
          // 乐观气泡或去重回声仍证明服务端已受理当前操作；此前被取消的 guard 必须解除。
          if (!userReplay && echoedSid) beginTokenTurn(echoedSid, knownUserId!);
          break;
        }
        const userTs =
          event.created_at && Number.isFinite(event.created_at) && event.created_at > 0
            ? event.created_at
            : serverNowMs();
        const incomingIsSteer = isSteerUserMessage({ role: 'user', content: event.content });
        const clockOp = echoedOperation ?? knownUserId;
        const isNewClockTurn =
          Boolean(echoedSid && clockOp) &&
          turnClockOperationBySessionRef.current.get(echoedSid!) !== clockOp;
        if (echoedSid && clockOp && !incomingIsSteer) {
          turnClockOperationBySessionRef.current.set(echoedSid, clockOp);
        }
        adoptTurnUserTs(
          userTs,
          !incomingIsSteer &&
            (isNewClockTurn || (event.created_at != null && event.created_at > 0)),
        );
        // 长回合切回/重连时，`/chat/watch` 会在回放头部补发本轮开场提问 `opening_user`（如 16:45）。
        // 若该提问已经退到当前 48 行尾窗折叠线之上（`outlineHit.index < historyOffsetRef.current`），
        // 绝不能把它当成新消息再次贴到画布最底部重走一遍发送流程！
        const targetSidForUser = event.session_id ?? sessionId ?? activeIdRef.current ?? '';
        const activeOutline =
          (targetSidForUser ? turnOutlineBySessionRef.current.get(targetSidForUser) : undefined) ??
          turnOutlineRef.current;
        const outlineHit = [...activeOutline]
          .reverse()
          .find((turn) => outlineMatchesPrompt(turn, event.content, knownUserId));
        if (outlineHit && outlineHit.index < historyOffsetRef.current) {
          break;
        }
        // 回放只恢复画面；指标必须来自本轮实时帧或磁盘权威投影。
        // Legacy no-id replay frames cannot be correlated with the disk canvas,
        // so keep deferring to disk. Id-bearing frames that reached here were
        // not on the canvas (e.g. a fast in-flight prompt not persisted yet) and
        // must be painted instead of silently swallowed.
        if (
          !shouldAcceptUserFrame({
            messages: messagesRef.current,
            knownUserId,
            isReplay: userReplay,
          })
        ) {
          break;
        }
        if (!userReplay) {
          const userDelta = estimateTextTokens(userText);
          lastUserTokensRef.current = userDelta;
          beginTokenTurn(targetSidForUser, knownUserId ?? event.client_input_id ?? `remote:${userTs}`);
          const prevUserTokens = tokensRef.current;
          if (prevUserTokens || userDelta > 0) {
            applyLocalTokenDelta({
              prompt: (prevUserTokens?.prompt ?? 0) + userDelta,
              completion: prevUserTokens?.completion ?? 0,
              total: (prevUserTokens?.total ?? 0) + userDelta,
              reasoning: 0,
              tool: 0,
              body: 0,
              turn_completion: 0,
              turn_billable: 0,
              round_reasoning: 0,
              round_tool: 0,
              round_body: 0,
              settled_request_id: null,
              turn_id: null,
            });
          }
          const turnIndex = nextTurnNavIndex();
          rememberTurnOutline(
            userText,
            turnIndex,
            nextOutlineOrdinal(),
            event.message_id ?? event.client_input_id,
          );
        }
        setMessages({
          type: 'user',
          text: userText,
          ts: userTs,
          row: {
            images: event.images && event.images.length > 0 ? event.images : undefined,
            ts: userTs,
            ...(incomingIsSteer ? { isSteer: true } : {}),
            ...(event.message_id ? { id: event.message_id } : {}),
            ...(event.editable === false ? { readOnly: true } : {}),
          },
          clientInputId: event.client_input_id,
          repeatAfterSettled: opts?.repeatUserAfterSettled ?? false,
          replay: userReplay || requireReplayDedup,
          promoteId: event.message_id ?? event.client_input_id,
        });
        break;
      }

      case 'steered': {
        foldSteeredInputs(
          event.inputs ?? [],
          event.client_input_ids,
          undefined,
          (event as any).timestamps,
          {
            // 带 replay 标志的才是回放帧；只有未声明 explicit_replay 的旧 daemon
            // 才用 seq 兜底。新 daemon 的 live 帧同样带 seq，不能推断。
            replay: (event as { replay?: boolean }).replay === true
              || (!serverCapsRef.current.includes('explicit_replay')
                && (event as { replay?: boolean }).replay === undefined
                && typeof (event as { seq?: number }).seq === 'number'),
            anchor: anchorForSteer(event) ?? opts?.steerAnchor,
            seq: (event as { seq?: number }).seq,
          },
        );
        break;
      }

      case 'user_identified': {
        // 轮末残留 steer 经内核 drain_pending 作为新回合自然发出时，内核不发 Steered，
        // 仅发 UserMessage -> user_identified。若画布尚无该气泡而队列中挂着同 id 转向卡，
        // 必须在此立即就地升级为用户气泡并记入大纲，否则会出现“大纲有、气泡消失、新轮合入旧轮”。
        if (event.message_id) {
          const alreadyOnCanvas = messagesRef.current.some(
            (m) => m.role === 'user' && (m.id === event.message_id || m.clientInputId === event.message_id),
          );
          if (!alreadyOnCanvas) {
            const matchedSteer = queuedRef.current.find(
              (item) => item.clientInputId === event.message_id,
            );
            if (matchedSteer) {
              foldSteeredInputs(
                [{ text: matchedSteer.text, images: matchedSteer.images, message_id: event.message_id }],
                [matchedSteer.clientInputId ?? null],
                activeIdRef.current ?? sessionId ?? undefined,
                [matchedSteer.createdAt],
              );
            }
          }
        }
        // 身份回传：把乐观用户气泡绑定到落盘消息 id（刷新/切换/回放时按 id 收敛，
        // 不再回退文本启发）。受唯一性守卫保护，幂等。
        setMessages({
          type: 'bind_user',
          messageId: event.message_id,
          clearPendingId: event.message_id,
        });
        // 回放里被折叠线切掉的提问没有下标：用右栏大纲（磁盘显示空间）的同名条目补上。
        // 显示下标只能来自大纲：内核快照下标（wire 不再下发）与它是两套坐标，压缩前缀、
        // 过滤掉的 system-reminder、presentation 行都会让两者相差几十到几百，混用会让
        // 新提问的页码/跳转/改写定位整体错位。大纲还没有这一轮时保留发送时的
        // 显示空间猜测值，等下一次权威大纲到达再收敛。
        let outlineIndex: number | undefined;
        if (turnOutlineRef.current.length > 0) {
          const row = messagesRef.current.find((m) => m.role === 'user' && m.id === event.message_id);
          const rowText = visibleUserText(
            row?.parts.filter((p) => p.kind === 'text').map((p) => p.text || '').join('') ?? '',
          );
          if (rowText || event.message_id) {
            outlineIndex = authoritativeOutlineIndex(
              turnOutlineRef.current,
              rowText,
              event.message_id,
            );
          }
        }
        setMessages({
          type: 'stamp_user_source',
          messageId: event.message_id,
          sourceIndex: outlineIndex,
          allowMove: true,
        });
        if (activeIdRef.current) {
          turnUserAnchorBySessionRef.current.set(activeIdRef.current, event.message_id);
        }
        const identifiedSid = sessionId ?? activeIdRef.current;
        if (identifiedSid) cacheActiveCanvasPreservingOlder(identifiedSid);
        break;
      }

      case 'text': {
        prunePreparingToolsForMessage(
          eventSessionId ?? activeIdRef.current ?? sessionId,
          event.message_id,
        );
        appendToLastAssistant(
          event.content,
          { requireReplayDedup },
          {
            messageId: event.message_id,
            partId: event.part_id,
            partRev: event.part_rev,
            seq: (event as { seq?: number }).seq,
            beforeMessageId: opts?.insertBeforeMessageId,
          },
          opts?.targetSid,
        );
        if (!replayFrame && !cancelledTokenSessionsRef.current.has(eventSessionId ?? '')) {
          const textDelta = estimateTextTokens(event.content);
          if (textDelta > 0) {
            const prev = tokensRef.current;
            applyLocalTokenDelta({
              prompt: prev?.prompt ?? 0,
              completion: (prev?.completion ?? 0) + textDelta,
              total: (prev?.total ?? 0) + textDelta,
              body: (prev?.body ?? 0) + textDelta,
              round_body: (prev?.round_body ?? 0) + textDelta,
              turn_completion: (prev?.turn_completion ?? 0) + textDelta,
              turn_billable: (prev?.turn_billable ?? 0) + textDelta,
            });
          }
        }
        break;
      }

      case 'reasoning': {
        prunePreparingToolsForMessage(
          eventSessionId ?? activeIdRef.current ?? sessionId,
          event.message_id,
        );
        // Thinking / chain-of-thought stream — collapsible block in the UI.
        setMessages({
          type: 'reasoning',
          content: event.content,
          replay: requireReplayDedup,
          messageId: event.message_id,
          partId: event.part_id,
          partRev: event.part_rev,
          recordSeq: (event as { seq?: number }).seq,
          beforeMessageId: opts?.insertBeforeMessageId,
        });
        if (!replayFrame && !cancelledTokenSessionsRef.current.has(eventSessionId ?? '')) {
          const rDelta = estimateTextTokens(event.content);
          if (rDelta > 0) {
            const prev = tokensRef.current;
            applyLocalTokenDelta({
              prompt: prev?.prompt ?? 0,
              completion: (prev?.completion ?? 0) + rDelta,
              total: (prev?.total ?? 0) + rDelta,
              reasoning: (prev?.reasoning ?? 0) + rDelta,
              round_reasoning: (prev?.round_reasoning ?? 0) + rDelta,
              turn_completion: (prev?.turn_completion ?? 0) + rDelta,
              turn_billable: (prev?.turn_billable ?? 0) + rDelta,
            });
          }
        }
        break;
      }

      case 'tool_batch':
        clearPreparingTools(eventSessionId ?? activeIdRef.current ?? sessionId);
        break;

      case 'tool_call_streaming':
        if (!replayFrame) {
          upsertPreparingTool(eventSessionId ?? activeIdRef.current ?? sessionId, event);
        }
        break;

      case 'tool_start': {
        removePreparingToolOnStart(
          eventSessionId ?? activeIdRef.current ?? sessionId,
          event.id,
          event.name,
        );
        const argsStr = formatArgs(event.arguments);
        if (!replayFrame && !cancelledTokenSessionsRef.current.has(eventSessionId ?? '')) {
          const toolDelta = estimateTextTokens(argsStr);
          if (toolDelta > 0) {
            const prev = tokensRef.current;
            applyLocalTokenDelta({
              prompt: prev?.prompt ?? 0,
              completion: (prev?.completion ?? 0) + toolDelta,
              total: (prev?.total ?? 0) + toolDelta,
              tool: (prev?.tool ?? 0) + toolDelta,
              round_tool: (prev?.round_tool ?? 0) + toolDelta,
              turn_completion: (prev?.turn_completion ?? 0) + toolDelta,
              turn_billable: (prev?.turn_billable ?? 0) + toolDelta,
            });
          }
        }
        const subtasks =
          event.name === 'task' ? subtasksFromTaskArgs(argsStr) ?? undefined : undefined;
        addToolToLastAssistant({
          id: event.id,
          name: event.name,
          args: argsStr,
          status: 'pending',
          ...(subtasks ? { subtasks } : {}),
        }, event.message_id, (event as { seq?: number }).seq, opts?.insertBeforeMessageId);
        if (isTodoTool(event.name)) {
          const replayTodoFrame = (event as { replay?: boolean }).replay === true;
          if (replayTodoFrame && activeIdRef.current && todoBoardEmptyRef.current.has(activeIdRef.current)) {
            break;
          }
          const appliedIds = appliedTodoIdsFor(activeIdRef.current);
          setActiveTodos((cur) => {
            const next = foldLiveTodo({
              state: cur,
              remembered: activeTodosRef.current,
              name: event.name,
              args: argsStr,
              callId: event.id,
              appliedIds,
            });
            // 折叠消费了 callId → 立即落盘，刷新后仍能挡住同一帧的重放。
            persistAppliedTodoIds();
            const sid = activeIdRef.current;
            const doc = reduceLiveTodo(
              liveTodoDoc(sid),
              next && next.length > 0
                ? { type: 'preview', callId: event.id, items: next }
                : { type: 'clear' },
            );
            if (sid) {
              if (!replayTodoFrame) bumpTodoLiveEpoch(sid);
              if (doc) todoLiveBySessionRef.current.set(sid, doc);
              else todoLiveBySessionRef.current.delete(sid);
              if (doc) activeTodosBySessionRef.current.set(sid, doc.items);
              else activeTodosBySessionRef.current.delete(sid);
              if (!replayTodoFrame) noteLiveTodoDocument(sid, doc);
            }
            activeTodosRef.current = doc?.items ?? null;
            return doc?.items ?? null;
          });
        }
        break;
      }

      case 'tool_output': {
        if (!event.id) break;
        const structuredReplay = (event as { replay?: boolean }).replay === true;
        setMessages({
          type: 'tool_output',
          id: event.id,
          chunk: event.chunk ?? '',
          replay: structuredReplay,
        });
        break;
      }

      case 'tool_progress':
        setMessages({ type: 'tool_progress', id: event.id, progress: event.progress });
        break;

      case 'tool_timing': {
        const settled = event.status !== 'running';
        const nextStatus: ToolRow['status'] =
          event.status === 'running' ? 'pending' : event.status;
        updateToolInLastAssistant(
          event.id,
          {
            status: nextStatus,
            started_at: event.started_at,
            ...(event.finished_at != null ? { finished_at: event.finished_at } : {}),
            ...(event.duration_ms != null ? { duration_ms: event.duration_ms } : {}),
            ...(event.switch_ms != null ? { switch_ms: event.switch_ms } : {}),
            ...(event.task_id ? { task_id: event.task_id } : {}),
            ...(event.background_kind ? { background_kind: event.background_kind } : {}),
          },
          (tool) => {
            const terminal =
              tool.status === 'done' ||
              tool.status === 'error' ||
              tool.status === 'incomplete' ||
              tool.status === 'promoted' ||
              tool.status === 'detached';
            return !settled && terminal
              ? {
                  status: tool.status,
                  started_at: tool.started_at,
                  finished_at: tool.finished_at,
                  duration_ms: tool.duration_ms,
                  switch_ms: tool.switch_ms,
                  task_id: tool.task_id,
                  background_kind: tool.background_kind,
                }
              : undefined;
          },
        );
        if (event.status === 'promoted' || event.status === 'detached') {
          void refreshSessionTasks(activeIdRef.current ?? sessionId);
        }
        break;
      }

      case 'tool_finished': {
        // 执行已返回 → 立即落定状态并展示本次结果预览，使并行批次里先结束的工具
        // 能独立展开输出/diff；权威 `tool_result` 仍按整批发射顺序到达并最终覆盖。
        updateToolInLastAssistant(
          event.id,
          event.output !== undefined ? { output: event.output } : {},
          (tool) => settleToolRow(tool, event.success),
        );
        break;
      }

      case 'model_request_started': {
        clearPreparingTools(eventSessionId ?? activeIdRef.current ?? sessionId);
        // 新一轮模型请求开始：只重置「当前小轮」的流式输出估算，避免上一轮流式桶
        // 与当前轮 authoritative completion 错位；本轮累积输出/计费保持不变。
        if (!replayFrame) {
          const prev = tokensRef.current;
          if (prev && !cancelledTokenSessionsRef.current.has(eventSessionId ?? '')) {
            applyLocalTokenDelta({
              prompt: prev.prompt,
              completion: 0,
              total: prev.prompt,
              round_reasoning: 0,
              round_tool: 0,
              round_body: 0,
            });
          }
        }
        break;
      }

      case 'model_switch': {
        if (!replayFrame) {
          resetProviderCacheTelemetry(eventSessionId ?? activeIdRef.current ?? sessionId ?? null);
        }
        setMessages({
          type: 'model_switch',
          messageId: event.message_id,
          model: event.model,
          ...(event.reasoning_effort ? { effort: event.reasoning_effort } : {}),
        });
        break;
      }

      case 'tool_result': {
        setMessages({
          type: 'tool_result',
          id: event.id,
          name: event.name,
          arguments: event.arguments,
          output: event.output,
          success: event.success,
          durationMs: event.duration_ms,
          taskId: event.task_id,
          backgroundKind: event.background_kind,
        });
        if (event.background_kind) {
          void refreshSessionTasks(activeIdRef.current ?? sessionId);
        }
        if (isTodoTool(event.name)) {
          const replayTodoFrame = (event as { replay?: boolean }).replay === true;
          const todoSid = activeIdRef.current;
          if (replayTodoFrame && todoSid && todoBoardEmptyRef.current.has(todoSid)) break;
          const authoritativeFromOutput = parseTodosFromOutput(event.output);
          if (authoritativeFromOutput !== null) {
            const doc = reduceLiveTodo(liveTodoDoc(todoSid), {
              type: 'result',
              callId: event.id,
              items: authoritativeFromOutput,
            });
            writeLiveTodo(todoSid, doc, { bumpEpoch: !replayTodoFrame });
            if (!replayTodoFrame) noteLiveTodoDocument(todoSid, doc);
          } else {
            // 兜底回退：若输出中没有标准清单格式，再使用本地折叠
            let foundToolPart: ToolRow | undefined;
            for (let i = messagesRef.current.length - 1; i >= 0; i--) {
              const m = messagesRef.current[i];
              if (m.role === 'assistant' && m.parts) {
                const tp = m.parts.find((p) => p.kind === 'tool' && 'tool' in p && p.tool?.id === event.id);
                if (tp && 'tool' in tp && tp.tool) {
                  foundToolPart = tp.tool;
                  break;
                }
              }
            }
            if (foundToolPart?.args) {
              const toolArgs = foundToolPart.args;
              const appliedIds = appliedTodoIdsFor(activeIdRef.current);
              setActiveTodos((cur) => {
                const next = foldLiveTodo({
                  state: cur,
                  remembered: activeTodosRef.current,
                  name: event.name,
                  args: toolArgs,
                  callId: event.id,
                  appliedIds,
                });
                // 折叠消费了 callId → 立即落盘，刷新后仍能挡住同一帧的重放。
                persistAppliedTodoIds();
                const sid = activeIdRef.current;
                const doc = reduceLiveTodo(
                  liveTodoDoc(sid),
                  next && next.length > 0
                    ? { type: 'result', callId: event.id, items: next }
                    : { type: 'clear' },
                );
                if (sid) {
                  if (!replayTodoFrame) bumpTodoLiveEpoch(sid);
                  if (doc) todoLiveBySessionRef.current.set(sid, doc);
                  else todoLiveBySessionRef.current.delete(sid);
                  if (doc) activeTodosBySessionRef.current.set(sid, doc.items);
                  else activeTodosBySessionRef.current.delete(sid);
                  if (!replayTodoFrame) noteLiveTodoDocument(sid, doc);
                }
                activeTodosRef.current = doc?.items ?? null;
                return doc?.items ?? null;
              });
            }
          }
        }
        // 改文件或跑 shell（含 git add / commit）结束后立刻刷新 Git 面板与资源管理器，
        // 不等整轮对话结束。连续工具合并成一次请求。
        if (toolTouchesWorktree(event.name)) {
          scheduleGitRefresh();
          try {
            window.dispatchEvent(new CustomEvent('jeikcode:worktree_touch'));
          } catch {}
        }
        // 工具已执行完 → 其审批必已解决，清掉 /chat 残留的同 call_id 审批卡片。
        onPermissionResolved?.(event.id);
        if (toolResultClearsUserInput(event.name)) {
          setUserInputReq(null);
        }
        // Tool output is folded into the next provider usage event. Do not bump
        // prompt locally — that inflates the footer and poisons session snapshots.
        break;
      }

      case 'tokens': {
        if (replayFrame) break;
        if (cancelledTokenSessionsRef.current.has(eventSessionId ?? '')) break;
        const targetSid = eventSessionId ?? activeIdRef.current;
        const resolved = resolveTokenCache(
          { prompt: event.prompt, cached: event.cached },
          tokenCacheRef.current,
        );
        const nextTokens = settleTokenUsage(tokensRef.current, event, resolved);
        commitTokenUsage(nextTokens, resolved.nextState, true);
        if (targetSid) {
          recordAuthoritativeTokenBaseline(targetSid, nextTokens, resolved.nextState);
        }
        break;
      }

      case 'context_breakdown': {
        if (replayFrame) break;
        const sid = eventSessionId ?? activeIdRef.current ?? sessionId;
        rememberContextBreakdown(sid, contextBreakdownFromWire(event));
        break;
      }

      case 'permission_request':
        // Always mark the tool row; restore the modal unless a pure observer
        // explicitly opts out (reattach/watch must NOT pass observerOnly — that
        // previously deadlocked Build turns after refresh).
        if (
          nativeModeRef.current === 'bypass'
          || modeState.confirmedMode === 'bypass'
          || transcriptToolCallIsResolved(messagesRef.current, event.call_id)
        ) {
          break;
        }
        updateToolInLastAssistant(event.call_id, {
          status: 'waiting_approval',
        });
        if (!observerOnly) {
          onPermission(event as PermissionRequestEvent);
        }
        // 只在需要人工审批（Build / Accept Edits / Plan）且窗口不在前台时弹系统通知。
        // Auto 下每次 MCP / 工具执行的审批请求都不能响；前台看着时也不响。
        if (
          !observerOnly &&
          showPermissionNotice(modeState.confirmedMode) &&
          isWindowAway()
        ) {
          const folder = (effectiveWorkingDir ?? '').split(/[\\/]/).filter((part) => part.length > 0).pop() ?? '';
          const sessionName = activeSession?.name || folder || 'JeikCode';
          const sid = (event as any).session_id || activeIdRef.current;
          dispatchSystemNotification({
            title: t('notify.review.title'),
            body: t('notify.review.body', { session: sessionName, detail: event.tool_name }),
            sessionId: sid,
            tag: `${sid}:review:${event.call_id}`,
            approvalId: event.approval_id,
            postSystemNotifyFn: postSystemNotify,
          });
        }
        break;

      case 'user_input_request':
        if (observerOnly) break;
        setUserInputReq(event);
        {
          const folder = (effectiveWorkingDir ?? '').split(/[\\/]/).filter((part) => part.length > 0).pop() ?? '';
          const sessionName = activeSession?.name || folder || 'JeikCode';
          const sid = (event as any).session_id || activeIdRef.current;
          const detail = (event as any).question || (event as any).header || 'Input requested';
          dispatchSystemNotification({
            title: t('notify.ask.title'),
            body: t('notify.ask.body', { session: sessionName, detail }),
            sessionId: sid,
            tag: `${sid}:ask:${(event as any).request_id}`,
            postSystemNotifyFn: postSystemNotify,
          });
        }
        break;

      case 'done': {
        const doneSid = event.session_id || activeIdRef.current || sessionId;
        // A terminal stamped for a displaced turn must never settle the turn
        // that replaced it. Legacy daemons send no id; their behaviour is kept.
        if (isTerminalFromOtherTurn(event, doneSid)) break;
        clearPreparingTools(doneSid);
        const isProgrammaticDone = isStaleProgrammaticStopFrame(
          programmaticStopMarkRef.current,
          {
            type: 'done',
            stop_reason: event.stop_reason,
            operation_id: event.operation_id,
          },
          doneSid,
          Date.now(),
        );
        // 迟到的旧终态不能把新回合的半成品 Token 覆盖掉。
        if (isProgrammaticDone) break;
        const terminal = classifyChatDone({
          stopReason: event.stop_reason,
          message: event.message,
        });
        if (terminal.kind === 'cancelled') restoreTokenBaseline(doneSid);
        stampAuthoritativeTurnElapsed(doneSid, event.elapsed_ms, event.server_ts);

        // 标记这是本 Chat 自己产生的会话 id，避免下面的 useEffect 误把当前对话清空，
        // 并标记其历史「已就位」（就是当前画布），防止 project_hash 回填后重新加载覆盖。
        if (event.session_id) {
          activeIdRef.current = event.session_id;
          loadedForRef.current = event.session_id;
          onSessionId(event.session_id);
        }
        if (!cancelledTokenSessionsRef.current.has(doneSid ?? '') && event.tokens) {
          if (typeof event.tokens === 'number' && event.tokens > 0) {
            const prev = tokensRef.current;
            if (prev) {
              commitTokenUsage({
                ...prev,
                total: Math.max(prev.total ?? 0, event.tokens),
              }, undefined, false);
            } else {
              commitTokenUsage({
                prompt: 0,
                completion: event.tokens,
                total: event.tokens,
                cached: 0,
                reasoning: 0,
                turn_completion: event.tokens,
                turn_billable: event.tokens,
              }, undefined, false);
            }
          } else if (typeof event.tokens === 'object') {
            const tok = event.tokens as any;
            if (typeof tok.total === 'number' && tok.total > 0) {
              const prompt = tok.prompt ?? tok.input ?? 0;
              applyAuthoritativeTokenUsage({
                prompt,
                completion: tok.completion ?? tok.output ?? 0,
                total: tok.total,
                cached: tok.cached ?? tok.cached_input,
                reasoning: typeof tok.reasoning === 'number' ? tok.reasoning : undefined,
              });
            }
          }
        }
        if (!isProgrammaticDone && terminal.kind !== 'cancelled') completeTokenTurn(doneSid);
        // A terminal may only end the *current* loop. If a steer was folded into
        // this turn (or a queue card is waiting), the kernel/live drain starts the
        // next loop immediately; clearing busy here makes the send button flash
        // back to play while a tool is still running. Keep the stop state and
        // verify `/chat/active` shortly after.
        const foldedLedger = event.session_id
          ? (foldedSteersBySessionRef.current.get(event.session_id) ?? [])
          : [];
        const continuationSid = event.session_id || doneSid;
        const hasContinuation =
          queuedRef.current.length > 0 ||
          (continuationSid
            ? (queuedBySessionRef.current.get(continuationSid)?.length ?? 0) > 0
            : false) ||
          (continuationSid
            ? (pendingSteersBySessionRef.current.get(continuationSid)?.length ?? 0) > 0
            : false) ||
          foldedLedger.length > 0;
        if (terminal.discardQueued) {
          setMessages({ type: 'settle_active_notices' });
          // 异常终端 / 被取消：停止自动 drain。
          // 只有真正异常的终态（预算耗尽 / 循环保护 / provider 失败 / 超时）才弹黄色
          // 未完成提示；`cancelled` / 用户主动停止（停止按钮、立即发送交接、撞上回合
          // 边界的转向），属预期收尾，绝不能再冒充“回合未完成”。
          blockQueueDrainRef.current = true;
          const isManualStopped = isSessionInManualStopGuard(continuationSid || event.session_id || '');
          if (terminal.kind === 'incomplete' && !isManualStopped && event.stop_reason !== 'cancelled') {
            // Anchor to the terminal's own assistant/user row; a late done from
            // the previous turn must not land on the next turn's answer tail.
            const noticeAnchor =
              event.message_id ??
              (doneSid ? turnUserAnchorBySessionRef.current.get(doneSid) : undefined);
            // 按后端下发的精确 `explained_by_event_id`、严格锚点与结构化终态字段去重，
            // 不再依赖文本子串或 `eventId` 前缀启发式。
            const alreadyExplained = isTerminalNoticeAlreadyExplained(messagesRef.current, {
              stopReason: event.stop_reason,
              explainedByEventId: event.explained_by_event_id,
              noticeAnchor,
            });
            if (!alreadyExplained) {
              pushNoticeToLastAssistant(
                t('chat.incomplete', { msg: terminal.detail }),
                noticeAnchor,
              );
            }
          }
          transitionChatRecovery({ type: 'authoritative_terminal' });
          const doneClearSid = event.session_id || doneSid;
          if (doneClearSid) {
            localTurnSessionsRef.current.delete(doneClearSid);
            backgroundRunningSessionsRef.current.delete(doneClearSid);
            onTurnRunningChange?.(doneClearSid, false);
            turnStartedAtBySessionRef.current.delete(doneClearSid);
            bumpConfirmIdleEpoch(doneClearSid);
          }
          setSessionCompacting(doneClearSid, false);
          setSessionSleeping(doneClearSid, false);
          if (!doneClearSid || doneClearSid === activeIdRef.current) {
            setBusyAndClock(false);
            busyRef.current = false;
          }
          markTurnTerminal(doneClearSid);
          if (doneClearSid) {
            markSessionTerminalSettled(doneClearSid);
          }
          // A failed/hung next turn must not leave the previous tail skipped
          // forever. User cancellation is excluded because the rollback path
          // intentionally keeps the truncated canvas.
          if (event.session_id && event.stop_reason !== 'cancelled') {
            const reconcileHash =
              projectHashBySessionRef.current.get(event.session_id) ||
              (event.session_id === activeIdRef.current ? activeSession?.project_hash : undefined) ||
              '';
            scheduleDeferredReconcile(reconcileHash, event.session_id, 500);
          }
        } else {
          setMessages({ type: 'settle_active_notices' });
          // ── 正常交互完成 (Normal Turn Completion) ──
          // 无论是否存在任何标记，只要是正常完成，100% 绝对无条件终结计时器并收尾待办，
          // 彻底阻断任何“误判结束为假运行计时器一直叠加”的可能！
          programmaticStopMarkRef.current = null;
          persistProgrammaticStopMark(null);
          transitionChatRecovery({ type: 'authoritative_terminal' });
          // Busy is owned by the daemon, not by local queue/steer bookkeeping.
          // A `done` for an intermediate round can arrive while the agent loop
          // is still running; keep the stop button until `/chat/active` confirms
          // the session is actually idle.
          const settleSid = event.session_id || doneSid;
          const settleEpoch = bumpConfirmIdleEpoch(settleSid);
          const completedOpId = (event as { operation_id?: string }).operation_id;
          const expectedOpId = settleSid
            ? currentOperationBySessionRef.current.get(settleSid)
            : undefined;
          const settleHash =
            projectHashBySessionRef.current.get(settleSid || '') ||
            (settleSid === activeIdRef.current ? activeSession?.project_hash : undefined) ||
            (settleSid === activeIdRef.current ? viewedProjectHashRef.current : undefined) ||
            '';
          const isSameSessionSuperseded = () =>
            Boolean(settleSid) && currentConfirmIdleEpoch(settleSid) !== settleEpoch;
          const finishTerminal = () => {
            // 仅当同一会话已经开启新回合（confirmIdleEpoch 变化）时放弃收尾；
            // 若只是用户切去了别的会话（sessionGenerationRef 变化），仍必须把该会话的运行态
            // 清理干净，否则切回该已完成会话时会误判 `destRunning === true` 残留假 busy。
            if (isSameSessionSuperseded()) return;
            if (settleSid) {
              localTurnSessionsRef.current.delete(settleSid);
              backgroundRunningSessionsRef.current.delete(settleSid);
              onTurnRunningChange?.(settleSid, false);
              turnStartedAtBySessionRef.current.delete(settleSid);
            }
            setSessionCompacting(settleSid, false);
            setSessionSleeping(settleSid, false);
            if (!settleSid || settleSid === activeIdRef.current) {
              setBusyAndClock(false);
              busyRef.current = false;
            }
            markTurnTerminal(settleSid);
            if (settleSid) {
              markSessionTerminalSettled(settleSid);
              settleToIdleWatch(settleHash, settleSid, sessionGenerationRef.current);
            }
          };
          if (!settleSid) {
            finishTerminal();
          } else {
            // 服务端权威口径：`/chat/runtime` 同时覆盖 /chat 占用、live 回合与
            // `/loop`·`/goal` 控制器。只看 `/chat/active` 会在 loop 的 wakeup
            // 间隙误判空闲，把运行态熄灭（只能刷新恢复）。
            const ensureLiveWatcherOnContinuation = () => {
              if (isSameSessionSuperseded() || isSessionInManualStopGuard(settleSid)) return;
              const w = sessionWatchersRef.current.get(settleSid);
              const wAlive = !!w && !w.signal.aborted;
              const hasFgPost =
                activeIdRef.current === settleSid &&
                (abortRef.current !== null || activeStreamRequestIdRef.current !== null);
              if (!wAlive && !hasFgPost && settleHash) {
                startDetachedHistoryPoll(settleHash, settleSid, sessionGenerationRef.current, {
                  background: activeIdRef.current !== settleSid,
                });
              }
            };
            const shutdownRetryDelaysMs = [150, 300, 600, 1000, 1500, 2000];
            const confirmIdle = (retryIdx: number) => {
              if (isSameSessionSuperseded()) return;
              const attemptsLeft = shutdownRetryDelaysMs.length - retryIdx;
              const delayMs = shutdownRetryDelaysMs[retryIdx] ?? 2000;
              void getChatRuntime(settleSid)
                .then((runtime) => {
                  if (isSameSessionSuperseded()) return;
                  const action = resolveDoneConfirmation({
                    runtime,
                    completedOperationId: completedOpId,
                    expectedOperationId: expectedOpId,
                    attemptsLeft,
                    inManualStopGuard: isSessionInManualStopGuard(settleSid),
                  });
                  if (action === 'finish') {
                    finishTerminal();
                    return;
                  }
                  if (action === 'wait_controller') {
                    // /loop 或 /goal 处于轮次间隔等待期：收掉旧回合的运行中标记并清空前台 busy，
                    // 保持被动 idleWatch，避免残留假 busy 导致按 Esc 误撤回已完成的轮次。
                    localTurnSessionsRef.current.delete(settleSid);
                    backgroundRunningSessionsRef.current.delete(settleSid);
                    onTurnRunningChange?.(settleSid, false);
                    setSessionCompacting(settleSid, false);
                    setSessionSleeping(settleSid, false);
                    if (settleSid === activeIdRef.current) {
                      setBusyAndClock(false);
                      busyRef.current = false;
                    }
                    markTurnTerminal(settleSid);
                    markSessionTerminalSettled(settleSid);
                    if (settleHash && settleSid === activeIdRef.current) {
                      startIdleWatch(settleHash, settleSid, sessionGenerationRef.current);
                    }
                    return;
                  }
                  if (action === 'reattach_new_turn') {
                    ensureLiveWatcherOnContinuation();
                    return;
                  }
                  window.setTimeout(() => confirmIdle(retryIdx + 1), delayMs);
                })
                .catch(() => {
                  // 旧 daemon 没有 /chat/runtime：退回 /chat/active 的既有口径。
                  void getActiveChatSessions()
                    .then((actives) => {
                      if (isSameSessionSuperseded()) return;
                      if (actives.includes(settleSid) && !isSessionInManualStopGuard(settleSid)) {
                        if (attemptsLeft > 0) {
                          window.setTimeout(() => confirmIdle(retryIdx + 1), delayMs);
                          return;
                        }
                      }
                      finishTerminal();
                    })
                    .catch(() => {
                      if (!isSameSessionSuperseded()) finishTerminal();
                    });
                });
            };
            confirmIdle(0);
          }

          // 未被回合内并入的转向消息，还原为普通排队消息，回合结束后由 drain 自动发送；
          // 但已并入正文（文本/图片命中画布）的卡片必须直接销毁，绝不复活成 queue。
          // 画布不是唯一依据：刷新/缓存落后会把已并入的气泡弄丢，此时要以内核回执账本为准，
          // 否则同一条转向会被当成未发送再跑一轮（重复回答）。
          const matchesFoldedSteer = (item: QueuedMessage): boolean =>
            foldedLedger.some(
              (folded) =>
                !!item.clientInputId &&
                !!folded.clientInputId &&
                item.clientInputId === folded.clientInputId,
            );
          setQueued((q) => q.filter((item) => {
              if (item.kind !== 'steer' && item.kind !== 'steering') return true;
              if (matchesFoldedSteer(item)) return false;
              const merged = messagesRef.current.some((m) => {
                if (m.role !== 'user') return false;
                // Identity first: a card with a correlation id never falls back
                // to text (same-text prompts are legitimate distinct sends).
                if (item.clientInputId) {
                  return m.id === item.clientInputId || m.clientInputId === item.clientInputId;
                }
                if (item.images && item.images.length > 0 && sameImageSet(m.images, item.images)) return true;
                const clean = visibleUserText(item.text).trim();
                return !!clean && m.parts.some((p) => p.kind === 'text' && userTextsMatch(p.text, clean));
              });
              return !merged;
            }));
          // 「自然发出」：上一轮结束后内核会把这个转向从缓冲落成新一轮（用户气泡由
          // `user` 回显画出）。此刻若立刻改回 queue 再 drain，就是本端用一次 POST
          // 抢占/重启那一轮 —— 表现就是同一条回答被跑两遍。延迟一拍再判定：
          // 期间会话重新跑起来或气泡出现 → 卡片销毁；真的没被消费 → 才降级排队。
          const drainSid = event.session_id || doneSid;
          if (drainSid) {
            window.setTimeout(() => resolveLingeringSteerCards(drainSid), STEER_NATURAL_DRAIN_GRACE_MS);
          }
          if (event.session_id) {
            flushDeferredSteers(event.session_id);
            foldedSteersBySessionRef.current.delete(event.session_id);
          }
        }

        closeOpenArtifactFence();
        finalizePendingToolsOnCanvas();
        commitActiveTodosIntoLastAssistant();
        const donePh = activeSession?.project_hash || (doneSid ? projectHashBySessionRef.current.get(doneSid) : '') || '';
        if (doneSid && donePh) {
          const currentOutline = turnOutlineRef.current.length > 0 ? turnOutlineRef.current : (turnOutlineBySessionRef.current.get(doneSid) ?? []);
          commitCanvasCache(donePh, doneSid, {
            messages: unionOlderHistory(messagesRef.current, messageCacheRef.current.get(doneSid)),
            todos: activeTodosRef.current,
            turns: currentOutline,
            tokenUsage: cachedTokenUsageFor(doneSid),
          });
        }
        onPermissionResolved?.(null); // 回合结束：兜底清掉任何残留审批卡片
        setUserInputReq(null);

        // 前台正看着这个会话时不发。最小化或窗口不在前台时，即使还选中它也发。
        // 标签与通知坞的完成边一致，守护进程 8 秒内只弹一条。
        // 只有真正的完成才通知：手动停止 / steer / 立即发送导致的 stopped 一律不响。
        const doneKind = terminalKindFromDone((event as { stop_reason?: string }).stop_reason);
        // 只有真正的回合结束才进入通知判定：
        // - programmatic stop（立即发送/停止）不算；
        // - stopped / cancelled 不算；
        // - 本会话还有排队或待发转向 → 紧接着会有下一轮，不算最终结束。
        const notifySid = event.session_id || doneSid;
        if (!isProgrammaticDone && doneKind !== 'stopped' && !hasContinuation && notifySid) {
          window.dispatchEvent(
            new CustomEvent('jeikcode:terminal', {
              detail: { sessionId: notifySid, kind: doneKind },
            }),
          );
        }
        break;
      }

      case 'state': {
        // 连接建立时的权威运行状态：已空闲就收尾，不靠轮询/焦点（保留本地刚刚发起的发送窗口）。
        const stateSid =
          (event as { session_id?: string }).session_id || activeIdRef.current || sessionId;
        if (
          event.running === false &&
          stateSid &&
          !hasRunningLocalSend(stateSid) &&
          !isSessionTurnHandoverProtected(stateSid)
        ) {
          settleSessionRunningState(stateSid);
          if (stateSid === activeIdRef.current) {
            setBusyAndClock(false);
            busyRef.current = false;
            onTurnRunningChange?.(stateSid, false);
          }
          const stateHash =
            projectHashBySessionRef.current.get(stateSid) ||
            (stateSid === activeIdRef.current
              ? viewedProjectHashRef.current || activeSession?.project_hash
              : undefined) ||
            '';
          if (stateHash) {
            settleToIdleWatch(stateHash, stateSid, sessionGenerationRef.current);
            void syncSessionCacheFromDisk(stateHash, stateSid);
          }
        }
        break;
      }

      case 'queue_updated': {
        // 本会话待发卡片的权威全量：创建 / 点转向 / 取消 / 被内核消费都在内。
        const revision = (event as { revision?: number }).revision;
        if (typeof revision === 'number') {
          const known = queueRevisionBySessionRef.current.get(event.session_id) ?? 0;
          if (!shouldApplyRevision(known, revision)) break;
          queueRevisionBySessionRef.current.set(event.session_id, revision);
        }
        applyServerQueue(event.session_id, event.items);
        break;
      }

      case 'steer_pending': {
        // Another view admitted a steer (registry `/chat/watch` replay/live).
        // Mirror it as a pending steer card; the authoritative queue snapshot
        // will reconcile/retire it at fold time.
        const steerEvent = event as SSEEvent & {
          session_id?: string;
          text?: string;
          display_text?: string | null;
          client_input_id?: string | null;
        };
        const targetSid = steerEvent.session_id ?? sessionId ?? activeIdRef.current ?? null;
        const cid = steerEvent.client_input_id ?? null;
        if (!targetSid || !cid) break;
        const text = steerEvent.display_text ?? steerEvent.text ?? '';
        if (!text.trim()) break;
        const existing =
          activeIdRef.current === targetSid
            ? queuedRef.current
            : (queuedBySessionRef.current.get(targetSid) ?? []);
        if (existing.some((item) => item.clientInputId === cid)) break;
        const card: QueuedMessage = {
          id: cid,
          text,
          kind: 'steer',
          clientInputId: cid,
          approvalMode: modeState.confirmedMode,
          createdAt: Date.now(),
        };
        if (activeIdRef.current === targetSid && steerCardAlreadyFolded(card, targetSid, messagesRef.current)) break;
        updateQueuedForSession(targetSid, (items) =>
          items.some((item) => item.clientInputId === cid) ? items : [...items, card],
        );
        break;
      }

      case 'steer_cancelled': {
        const steerEvent = event as SSEEvent & { session_id?: string; client_input_id?: string | null };
        const targetSid = steerEvent.session_id ?? sessionId ?? activeIdRef.current ?? null;
        const cid = steerEvent.client_input_id ?? null;
        if (!targetSid || !cid) break;
        updateQueuedForSession(targetSid, (items) =>
          items.filter((item) => item.clientInputId !== cid),
        );
        break;
      }

      case 'session_status': {
        const targetSid = event.session_id ?? activeIdRef.current ?? sessionId;
        const status = (event as { status?: string }).status;
        if (status === 'compacting') {
          setSessionCompacting(targetSid, true);
          setSessionSleeping(targetSid, false);
        } else if (status === 'sleeping') {
          setSessionCompacting(targetSid, false);
          setSessionSleeping(targetSid, true);
        } else {
          // 有序回放里的末态就是当前阶段：sleeping 之后的 running 必须解除休眠。
          if (status === 'running' || replayFrame) {
            setSessionSleeping(targetSid, false);
            if (replayFrame) setSessionCompacting(targetSid, false);
          }
          if (
            !replayFrame &&
            (!targetSid || !runtimeAuthoritativeBySessionRef.current.has(targetSid))
          ) {
            // 旧协议没有 revision：只接受非回放帧结束阶段，避免重连回放里
            // 上一轮的 `idle/running` 把当前压缩标记误清。新协议的阶段由
            // `runtime_activity` 单独负责，这里不再参与。
            settleLostTurnTelemetry(targetSid);
            setSessionCompacting(targetSid, false);
            setSessionSleeping(targetSid, false);
          }
        }
        break;
      }

      case 'stopped': {
        const stoppedSid = event.session_id ?? activeIdRef.current ?? sessionId;
        if (isTerminalFromOtherTurn(event, stoppedSid)) break;
        clearPreparingTools(stoppedSid);
        const isProgrammaticStopped = consumesProgrammaticStopMark(
          programmaticStopMarkRef.current,
          stoppedSid,
          Date.now(),
          event.operation_id,
        );
        if (!isProgrammaticStopped) restoreTokenBaseline(stoppedSid);

        if (isProgrammaticStopped) {
          // 程序化停止（排队卡「立即发送」）：本次 stopped 是本端为换发新消息而主动触发的，
          // 其余排队卡片与已投递的转向必须原地保留。新消息紧随其后作为新回合投递，
          // 绝不能关闭 busy 状态（保持红色正方形可停止按钮），绝不弹任何已停止黄色通知！
        } else {
          transitionChatRecovery({ type: 'authoritative_terminal' });
          setSessionCompacting(stoppedSid, false);
          setSessionSleeping(stoppedSid, false);
          const stoppedClearSid = stoppedSid || activeIdRef.current;
          if (stoppedClearSid) {
            backgroundRunningSessionsRef.current.delete(stoppedClearSid);
            localTurnSessionsRef.current.delete(stoppedClearSid);
            onTurnRunningChange?.(stoppedClearSid, false);
            turnStartedAtBySessionRef.current.delete(stoppedClearSid);
            bumpConfirmIdleEpoch(stoppedClearSid);
          }
          if (activeIdRef.current && activeIdRef.current !== stoppedClearSid) {
            backgroundRunningSessionsRef.current.delete(activeIdRef.current);
            localTurnSessionsRef.current.delete(activeIdRef.current);
            onTurnRunningChange?.(activeIdRef.current, false);
            turnStartedAtBySessionRef.current.delete(activeIdRef.current);
            bumpConfirmIdleEpoch(activeIdRef.current);
          }
          setBusyAndClock(false);
          markTurnTerminal(stoppedSid);
          void restoreQueuedToComposer(); // 用户主动停止：排队内容回到输入框，而不是丢掉
        }
        // Cancelled/stopped turns preserve their partial context in the
        // daemon (WebUI turns force keep_interrupted_context), so the folded
        // steers are durable. Keep the ledger; `done` clears it when the next
        // turn settles, and `handleSendImmediately` resolves by id.
        if (!isProgrammaticStopped) {
          setMessages({ type: 'settle_active_notices' });
        }
        closeOpenArtifactFence();
        finalizePendingToolsOnCanvas();
        commitActiveTodosIntoLastAssistant();
        onPermissionResolved?.(null);
        setUserInputReq(null);
        break;
      }

      case 'error':
        if (isTerminalFromOtherTurn(event, activeIdRef.current ?? sessionId)) break;
        clearPreparingTools(activeIdRef.current ?? sessionId);
        closeOpenArtifactFence();
        // 压缩失败也走 Error：临时“正在压缩…”行同样要撤回；同时将遗留 active 通知收敛为 settled。
        retireCompactPendingNotice();
        setMessages({ type: 'settle_active_notices' });
        {
          const errorText = t('chat.error', { msg: event.message });
          const anchor =
            event.message_id ??
            (activeIdRef.current
              ? turnUserAnchorBySessionRef.current.get(activeIdRef.current)
              : undefined);
          const alreadySettledError = isErrorNoticeAlreadyRenderedForCurrentTurn(
            messagesRef.current,
            { eventId: event.event_id, anchor },
          );
          if (!alreadySettledError) {
            const anchorIsUser =
              !!anchor && messagesRef.current.some((m) => m.role === 'user' && m.id === anchor);
            if (anchorIsUser) {
              // A provider failure before the first assistant boundary: keep the
              // notice under its own prompt instead of the newest answer.
              pushNoticeToLastAssistant(errorText, anchor, {
                eventId: event.event_id,
                severity: 'error',
                status: 'settled',
                noticeKind: 'error',
              });
            } else {
              appendToLastAssistant(
                '\n\n' + errorText,
                undefined,
                { messageId: anchor },
              );
            }
          }
        }
        transitionChatRecovery({ type: 'authoritative_terminal' });
        const errClearSid = (event as { session_id?: string }).session_id || activeIdRef.current;
        if (errClearSid) {
          completeTokenTurn(errClearSid);
          backgroundRunningSessionsRef.current.delete(errClearSid);
          localTurnSessionsRef.current.delete(errClearSid);
          onTurnRunningChange?.(errClearSid, false);
          turnStartedAtBySessionRef.current.delete(errClearSid);
          bumpConfirmIdleEpoch(errClearSid);
        }
        if (activeIdRef.current && activeIdRef.current !== errClearSid) {
          backgroundRunningSessionsRef.current.delete(activeIdRef.current);
          localTurnSessionsRef.current.delete(activeIdRef.current);
          onTurnRunningChange?.(activeIdRef.current, false);
          turnStartedAtBySessionRef.current.delete(activeIdRef.current);
          bumpConfirmIdleEpoch(activeIdRef.current);
        }
        setBusyAndClock(false);
        markTurnTerminal(activeIdRef.current ?? sessionId);
        if (activeIdRef.current) {
          flushDeferredSteers(activeIdRef.current);
          foldedSteersBySessionRef.current.delete(activeIdRef.current);
        }
        // Recover the previous tail after the failed turn settles. The timer
        // re-checks busy/local-turn, so it cannot clobber a surviving new turn.
        {
          const errorSid = activeIdRef.current || sessionId;
          const reconcileHash =
            activeSession?.project_hash ||
            (errorSid ? projectHashBySessionRef.current.get(errorSid) : undefined) ||
            '';
          if (errorSid) scheduleDeferredReconcile(reconcileHash, errorSid, 500);
        }
        finalizePendingToolsOnCanvas();
        commitActiveTodosIntoLastAssistant();
        blockQueueDrainRef.current = true; // 出错时暂停自动 drain，但保留排队消息不丢失
        onPermissionResolved?.(null);
        setUserInputReq(null);
        break;

      case 'warning': {
        // 兼容旧版未迁移为 system_notice 的服务端 /live 压缩通知（仅凭结构化 `tokens_after` 判断，
        // 不再用跨语言文本匹配去猜）。
        if (typeof event.tokens_after === 'number') {
          if (!hasRecentCompactionNotice(messagesRef.current)) {
            const eventId = `compact:legacy:${randomUUID()}`;
            applyLiveSystemNotice({
              type: 'system_notice',
              session_id: (event as { session_id?: string }).session_id,
              event_id: eventId,
              part_id: `${eventId}:1:notice`,
              kind: 'compaction',
              severity: 'info',
              status: 'settled',
              revision: 1,
              text: event.message,
              anchor_message_id: event.message_id,
            });
          }
          // 真正标记已上屏，临时的“正在压缩…”行不再需要。
          retireCompactPendingNotice();
          if (!replayFrame) {
            applyCompactedTokenSnapshot(activeIdRef.current, event.tokens_after);
            setSessionCompacting(
              (event as { session_id?: string }).session_id ?? activeIdRef.current,
              false,
            );
          }
        } else {
          // 非致命提示：渲染成淡色 notice 行 —— 不染红、不并进
          // 回复文本、不结束回合（任务继续）。对齐 TUI 的黄色 "!" 提示。
          pushNoticeToLastAssistant(t('chat.warning', { msg: event.message }), event.message_id);
        }
        break;
      }

      case 'context_compacted': {
        // 回放帧由 applyReplayTelemetry 统一归约，不能在中途清游标/改写当前值。
        if (replayFrame) break;
        // Compaction changed the context WITHOUT a usage frame: update the target
        // session's meter immediately, clear stale stream cursor, and persist snapshot.
        const compactSid = event.session_id || activeIdRef.current || sessionId;
        retireCompactPendingNotice();
        if (compactSid) {
          clearStreamCursor(compactSid);
          applyCompactedTokenSnapshot(compactSid, event.tokens);
          setSessionCompacting(compactSid, false);
          if (activeIdRef.current === compactSid) saveTokenSnapshot(compactSid);
          scheduleCanvasCacheSave();
        }
        break;
      }

      case 'display_notice': {
        // 已落盘的显示通知（如手动压缩边界）：按显示日志分配的权威 `display_seq`
        // 摆成一条独立 system 行，并按 `id` 与后续磁盘重拉幂等合并。
        retireCompactPendingNotice();
        setMessages({
          type: 'authoritative_notice',
          id: event.id,
          seq: event.display_seq,
          text: event.text,
          ts: event.created_at,
        });
        const noticeSid = event.session_id ?? activeIdRef.current ?? sessionId;
        if (noticeSid) {
          cacheActiveCanvasPreservingOlder(noticeSid);
          scheduleCanvasCacheSave();
        }
        break;
      }

      case 'system_notice': {
        if (event.kind === 'compaction' && event.status === 'settled') {
          retireCompactPendingNotice();
        }
        applyLiveSystemNotice(event);
        break;
      }

      case 'visible_system_event': {
        const beforeMessageIds = pendingSelfEchoRef.current.map((item) => item.id).filter(Boolean);
        setMessages({
          type: 'visible_system_event',
          messageId: event.message_id,
          text: event.text,
          systemEvent: event.system_event,
          turnRootMessageId: event.turn_root_message_id,
          ts: event.created_at_ms,
          ...(beforeMessageIds.length > 0 ? { beforeMessageIds } : {}),
        });
        const evSid = activeIdRef.current ?? sessionId;
        if (evSid) {
          cacheActiveCanvasPreservingOlder(evSid);
          scheduleCanvasCacheSave();
          void refreshSessionTasks(evSid);
        }
        break;
      }

      case 'persistence_warning':
        setPersistenceWarning(event.message);
        break;

      case 'rate_limited': {
        // 限流暂停：渲染成暗色中性卡片，非红色 error 样式；保留已完成内容，不结束回合。
        // auto_resuming=true → WaitAndRetry (kernel will sleep then retry)
        // A provider quota verdict carries window data (reset time and/or a
        // window label); a generic 429 carries neither. Only claim
        // "window exhausted" when those fields are present.
        const time = event.reset_at_display;
        const hasQuotaWindow = !!time || !!event.reset_label;
        const secs = event.secs_until_reset;
        // Bare compact h/m/s (locale-neutral), then wrap in a localized suffix so the
        // English notice doesn't leak a Chinese "（还有 …）" fragment.
        const durRaw = secs == null ? '' :
          secs >= 3600 ? `${Math.floor(secs / 3600)}h${Math.floor((secs % 3600) / 60)}m` :
          secs >= 60 ? `${Math.floor(secs / 60)}m` : `${secs}s`;
        const dur = durRaw ? t('chat.rateLimited.remaining', { dur: durRaw }) : '';
        let text: string;
        if (event.auto_resuming) {
          text = t('chat.rateLimited.waiting', { secs: String(event.secs_until_reset ?? 0) });
        } else if (!hasQuotaWindow) {
          // Generic 429: surface the provider's own reason when present.
          const reason = event.server_message?.trim() ? `：${event.server_message.trim()}` : '';
          text = `${t('chat.rateLimited.generic')}${reason}${dur} · ${t('chat.rateLimited.hint')}`;
        } else if (time) {
          text = `${t('chat.rateLimited.paused', { time })} · ${t('chat.rateLimited.hint')}`;
        } else {
          text = `${t('chat.rateLimited.pausedNoTime')}${dur} · ${t('chat.rateLimited.hint')}`;
        }
        pushRateLimitedToLastAssistant(text, event.message_id, event.event_id);
        break;
      }

      // Artifact events: the daemon's ArtifactDetector strips fenced code blocks
      // (and HTML/SVG) from TextDelta and emits them as separate artifact_* events.
      // Without handling these, the code content is silently lost in the WebUI.
      case 'artifact_start': {
        if (event.id?.startsWith('file-')) {
          artifactOpenRef.current = false;
          break;
        }
        const lang = (event.language ?? '').trim();
        const fenceLen = typeof event.fence_len === 'number' && event.fence_len >= 3
          ? event.fence_len
          : 3;
        const marker = '`'.repeat(fenceLen);
        const fence = (lang ? marker + lang : marker) + '\n';
        // 关键防御：确保代码块开启围栏始终独立成行，杜绝与前置文本粘连导致代码块被炸开为正文
        const curMessages = messagesRef.current;
        const lastMsg = curMessages[curMessages.length - 1];
        let prefix = '';
        if (lastMsg && lastMsg.role === 'assistant') {
          const lastPart = lastMsg.parts[lastMsg.parts.length - 1];
          if (lastPart && lastPart.kind === 'text' && lastPart.text && !lastPart.text.endsWith('\n')) {
            prefix = '\n';
          }
        }
        appendToLastAssistant(prefix + fence, {
          skipReplayDedup: true,
        });
        artifactOpenRef.current = true;
        artifactFenceLenRef.current = fenceLen;
        if (activeIdRef.current) artifactOpenBySessionRef.current.set(activeIdRef.current, fenceLen);
        break;
      }
      case 'artifact_content': {
        if (event.id?.startsWith('file-')) break;
        appendToLastAssistant(event.content, { skipReplayDedup: true });
        break;
      }
      case 'artifact_end': {
        if (event.id?.startsWith('file-')) {
          artifactOpenRef.current = false;
          break;
        }
        if (artifactOpenRef.current) {
          const fenceLen = artifactFenceLenRef.current || 3;
          const marker = '`'.repeat(fenceLen);
          appendToLastAssistant('\n' + marker + '\n', { skipReplayDedup: true });
        }
        artifactOpenRef.current = false;
        artifactFenceLenRef.current = 3;
        if (activeIdRef.current) artifactOpenBySessionRef.current.delete(activeIdRef.current);
        break;
      }
      case 'session_mutation': {
        const mutation = event as SessionMutationEvent;
        // 会话变更改写了权威转录：本会话的续传游标立即作废（两条流都作废），
        // 否则带旧游标重连会把变更前发出的旧帧补回来 —— 已删内容会复活。
        clearStreamCursor(mutation.session_id);
        // 删除/回溯物理改写了转录尾部：后端已按剩余转录重推 todo 板，
        // 前端拉回权威清单 —— 更早轮次建立/修改过的项不能被误杀。
        // （patch 是原地改文本，不动清单）
        if (
          mutation.action === 'delete' ||
          mutation.action === 'truncate' ||
          (mutation.action === 'patch' && mutation.truncate_after)
        ) {
          resyncTodosAfterMutation(mutation.session_id);
        }
        if (
          mutation.action === 'truncate' ||
          (mutation.action === 'patch' && mutation.truncate_after)
        ) {
          clearFutureInputsAfterRewrite(mutation.session_id);
        }
        // Mutation events carry the persisted message id. Prefer it over the
        // numeric source_index: the event's source_index is a KERNEL snapshot
        // index, while the canvas stores a DISPLAY-list index (compacted prefix
        // / filtered system rows make them diverge). Fail closed when an id is
        // present but missing instead of editing/deleting a neighbouring row.
        const mutationRowIndex = (rows: Message[]): number => {
          if (mutation.message_id) {
            return rows.findIndex((m) => m.id === mutation.message_id);
          }
          return mutation.source_index != null
            ? rows.findIndex((m) => m.sourceIndex === mutation.source_index)
            : -1;
        };
        const truncateRowIndex = (rows: Message[]): number => {
          if (mutation.target_message_id) {
            // The originating tab has already optimistically truncated; if the
            // row is gone, do not fall back to the snapshot index and cut extra.
            return rows.findIndex((m) => m.id === mutation.target_message_id);
          }
          return mutation.target_index != null
            ? rows.findIndex((m) => (m.sourceIndex ?? 0) >= mutation.target_index!)
            : -1;
        };
        const mutationMatches = (m: Message): boolean =>
          mutation.message_id
            ? m.id === mutation.message_id
            : mutation.source_index != null && m.sourceIndex === mutation.source_index;
        const truncateMatches = (m: Message): boolean =>
          mutation.target_message_id
            ? m.id === mutation.target_message_id
            : mutation.target_index != null && (m.sourceIndex ?? 0) >= mutation.target_index!;
        let mutatedDisplayIndex: number | undefined;
        // Update cached session in memory if exists
        const cached = messageCacheRef.current.get(mutation.session_id);
        let updatedCached: Message[] | undefined = undefined;
        if (cached) {
          const nextCached = cached.slice();
          if (mutation.action === 'patch') {
            const idx = mutationRowIndex(nextCached);
            if (idx !== -1) {
              nextCached[idx] = {
                ...nextCached[idx],
                parts: [{ kind: 'text', text: mutation.text ?? '' }],
                images: mutation.images,
              };
              if (mutation.truncate_after) {
                // Rewrite removes every later message from the context/canvas.
                mutatedDisplayIndex = nextCached[idx]?.sourceIndex;
                const truncated = nextCached.slice(0, idx + 1);
                messageCacheRef.current.set(mutation.session_id, truncated);
                updatedCached = truncated;
              } else {
                messageCacheRef.current.set(mutation.session_id, nextCached);
                updatedCached = nextCached;
              }
            }
          } else if (mutation.action === 'delete') {
            const idx = mutationRowIndex(nextCached);
            if (idx !== -1) {
              mutatedDisplayIndex = nextCached[idx]?.sourceIndex;
              if (mutation.delete_turn) {
                let end = idx + 1;
                while (end < nextCached.length && nextCached[end]?.role !== 'user') {
                  end += 1;
                }
                nextCached.splice(idx, end - idx);
              } else {
                nextCached.splice(idx, 1);
              }
              messageCacheRef.current.set(mutation.session_id, nextCached);
              updatedCached = nextCached;
            }
          } else if (mutation.action === 'truncate') {
            const idx = truncateRowIndex(nextCached);
            if (idx !== -1) {
              mutatedDisplayIndex = nextCached[idx]?.sourceIndex;
              const nextTruncated = nextCached.slice(0, idx);
              messageCacheRef.current.set(mutation.session_id, nextTruncated);
              updatedCached = nextTruncated;
            }
          }
        }

        // Resolve the DISPLAY-space index synchronously for the outline prune:
        // a setMessages updater runs later, so it cannot feed the code below.
        if (
          mutatedDisplayIndex == null &&
          mutation.session_id === activeIdRef.current
        ) {
          const activeRows = messagesRef.current;
          const activeIdx = mutation.action === 'truncate'
            ? truncateRowIndex(activeRows)
            : mutationRowIndex(activeRows);
          if (activeIdx >= 0) {
            mutatedDisplayIndex = activeRows[activeIdx]?.sourceIndex;
          }
        }

        // If this mutation belongs to the currently active session on screen:
        if (mutation.session_id === activeIdRef.current) {
          if (mutation.action === 'patch') {
            const patchIdx = mutationRowIndex(messagesRef.current);
            if (patchIdx >= 0) mutatedDisplayIndex ??= messagesRef.current[patchIdx]?.sourceIndex;
            setMessages({
              type: 'replace_match',
              match: mutationMatches,
              update: (row) => ({
                ...row,
                parts: [{ kind: 'text', text: mutation.text ?? '' }],
                images: mutation.images,
              }),
            });
            if (mutation.truncate_after) {
              setMessages({ type: 'truncate_match', match: mutationMatches, inclusive: true });
            }
            if (mutation.truncate_after && mutatedDisplayIndex != null) {
              const editedLabel = compactTurnNavText(
                stripSteerEnvelopeForDisplay(
                  stripInjectedRemindersForDisplay(mutation.text ?? ''),
                ),
              );
              const filteredTurns = turnOutlineRef.current
                .filter((turn) => turn.index <= mutatedDisplayIndex!)
                .map((turn) =>
                  turn.index === mutatedDisplayIndex ? { ...turn, label: editedLabel } : turn,
                );
              turnOutlineRef.current = filteredTurns;
              turnOutlineBySessionRef.current.set(mutation.session_id, filteredTurns);
              setTurnOutline(filteredTurns);
            }
          } else if (mutation.action === 'delete') {
            const deleteIdx = mutationRowIndex(messagesRef.current);
            if (deleteIdx !== -1) {
              mutatedDisplayIndex ??= messagesRef.current[deleteIdx]?.sourceIndex;
              if (mutation.delete_turn) {
                let end = deleteIdx + 1;
                while (end < messagesRef.current.length && messagesRef.current[end]?.role !== 'user') {
                  end += 1;
                }
                const removed = new Set(messagesRef.current.slice(deleteIdx, end));
                setMessages({ type: 'removeWhere', predicate: (row) => removed.has(row) });
              } else {
                const removed = messagesRef.current[deleteIdx];
                setMessages({ type: 'removeWhere', predicate: (row) => row === removed });
              }
            }
            // A missing display index means this tab already applied the
            // mutation optimistically (or has no such row); never fall back to
            // the kernel snapshot index and prune the wrong outline entries.
            const deletedOutlineIndex = mutatedDisplayIndex;
            if (mutation.delete_turn && deletedOutlineIndex != null) {
              const filteredTurns = turnOutlineRef.current.filter((t) => t.index !== deletedOutlineIndex);
              turnOutlineRef.current = filteredTurns;
              turnOutlineBySessionRef.current.set(mutation.session_id, filteredTurns);
              setTurnOutline(filteredTurns);
            }
          } else if (mutation.action === 'truncate') {
            const cutIdx = truncateRowIndex(messagesRef.current);
            if (cutIdx !== -1) mutatedDisplayIndex ??= messagesRef.current[cutIdx]?.sourceIndex;
            // 守卫：如果本端正在执行该会话的新回合，绝不能被旧回溯的残余 SSE 广播抹杀新回合画布！
            if (activeIdRef.current === mutation.session_id && (busyRef.current || hasRunningLocalSend(mutation.session_id))) {
              // 新一轮已经在投递/运行中，跳过破坏性截断
            } else {
              setMessages({ type: 'truncate_match', match: truncateMatches });
            }
            const truncatedOutlineIndex = mutatedDisplayIndex;
            if (truncatedOutlineIndex != null) {
              const filteredTurns = turnOutlineRef.current.filter((t) => t.index < truncatedOutlineIndex);
              turnOutlineRef.current = filteredTurns;
              turnOutlineBySessionRef.current.set(mutation.session_id, filteredTurns);
              setTurnOutline(filteredTurns);
            }
          }
        }

        // 非当前视图的会话同样要修剪大纲：否则下次热切回时会带着指向已删行 /
        // 已截断之后的大纲条目，点击这些条目自然无法命中锚点（跳转落空）。
        if (mutation.session_id !== activeIdRef.current) {
          const cachedOutline = turnOutlineBySessionRef.current.get(mutation.session_id);
          if (cachedOutline) {
            const deleteIndex = mutatedDisplayIndex;
            const truncateIndex = mutatedDisplayIndex;
            const patchTruncateIndex = mutatedDisplayIndex;
            const editedLabel =
              mutation.action === 'patch' && mutation.truncate_after
                ? compactTurnNavText(
                    stripSteerEnvelopeForDisplay(
                      stripInjectedRemindersForDisplay(mutation.text ?? ''),
                    ),
                  )
                : '';
            const pruned =
              mutation.action === 'delete' && deleteIndex != null
                ? cachedOutline.filter((t) => t.index !== deleteIndex)
                : mutation.action === 'truncate' && truncateIndex != null
                  ? cachedOutline.filter((t) => t.index < truncateIndex)
                  : mutation.action === 'patch' &&
                      mutation.truncate_after &&
                      patchTruncateIndex != null
                    ? cachedOutline
                        .filter((t) => t.index <= patchTruncateIndex)
                        .map((t) =>
                          t.index === patchTruncateIndex
                            ? { ...t, label: editedLabel }
                            : t,
                        )
                    : cachedOutline;
            if (pruned !== cachedOutline) {
              turnOutlineBySessionRef.current.set(mutation.session_id, pruned);
            }
          }
        }

        // 同步持久化写入 IndexedDB (确保异地/后台实例及离线存储实时一致)
        if (updatedCached) {
          const ph =
            activeSession?.project_hash ||
            projectHashBySessionRef.current.get(mutation.session_id) ||
            viewedProjectHashRef.current ||
            '';
          if (ph) {
            const currentOutline =
              mutation.session_id === activeIdRef.current
                ? turnOutlineRef.current
                : turnOutlineBySessionRef.current.get(mutation.session_id) ?? [];
            commitCanvasCache(ph, mutation.session_id, {
              messages: updatedCached,
              // 待办是**视图级实时状态**：只有变更发生在当前会话时才能写；
              // 后台会话不传 = 保留它自己缓存里的清单，绝不串台。
              todos: mutation.session_id === activeIdRef.current ? activeTodosRef.current : undefined,
              turns: currentOutline,
              tokenUsage: cachedTokenUsageFor(mutation.session_id),
              revision: mutation.revision,
            });
            // This tab already applied the mutation and wrote the cache at this
            // revision. The global `session_mutated` signal is now idempotent —
            // it must not trigger a redundant full refetch.
            cacheRevisionBySessionRef.current.set(mutation.session_id, mutation.revision);
          }
        }
        break;
      }

      default:
        // Ignore tool_batch, etc.
        break;
    }
    // 反哺缓存：断点续传的游标只负责「新帧」，画布本身必须同步落进 L1/L2 缓存 ——
    // 否则刷新后「画布来自旧缓存 + 游标已超前」会把中间那段内容整段跳过（丢帧）。
    // 流式期间不落盘（W5）：终态/空闲时由 messages effect 统一提交。
    if (!busyRef.current) scheduleCanvasCacheSave();
  }

  // 实际投递一条消息（同步 / 常规两条路径）；busy 由各自的事件流复位。
  async function deliver(
    text: string,
    images: ImageData[],
    approvalMode: ApprovalMode = modeState.confirmedMode,
    onAccepted?: (acceptedSessionId?: string) => void,
    overrideProvider?: string,
    opts?: {
      alreadyOnCanvas?: boolean;
      preserveCanvasOnBusy?: boolean;
      jumpToBottom?: boolean;
      /** Reuse the identity already painted on the optimistic user row. */
      requestId?: string;
      contextReferences?: import('../api').ContextReference[];
    },
  ): Promise<'ok' | 'busy' | 'error'> {
    // A new send must see the painted streaming tail before it changes the canvas.
    flushPendingText();
    if (!chatRecoveryPolicy(chatRecoveryRef.current).allowSend) {
      // 输入态反馈是瞬时的，不能落成画布系统消息（否则会永久粘在最新回答下面）。
      showToast(
        chatRecoveryRef.current === 'detached_active'
          ? t('chat.detachedSendBlocked')
          : t('chat.recoveryBlocked'),
        'warning',
      );
      return 'error';
    }
    // 画到上一条消息尾部只发生在正式 stop 且全部勾完之后，不在发送下一条时提前归档。
    if (sessionId) idleWatchFlashDisconnectsRef.current.delete(sessionId);
    // Actually sending a message re-engages auto-follow when the user asked for
    // it. Queue cards drained in the background must NOT yank a reader who is
    // scrolled up; the explicit jump fires only for real sends.
    if (opts?.jumpToBottom !== false) timelineFollow.jump();

    // 后台静默检测 Git 仓库支持情况（更新 hasGitRepos 标识，严格保留用户当前选择的右侧面板游标/Tab，禁止重置）
    if (effectiveWorkingDir) {
      fetchGitRepos(effectiveWorkingDir)
        .then((res) => {
          const hasGit = Array.isArray(res.repos) && res.repos.length > 0;
          hasGitReposRef.current = hasGit;
          setHasGitRepos(hasGit);
        })
        .catch(() => {
          hasGitReposRef.current = false;
          setHasGitRepos(false);
        });
    }
    // 本会话首条消息：用消息前 10 字做临时标题，立刻通知 App 乐观插入侧栏，
    // 让会话「一发送就出现在左侧」。回合 done 后列表刷新会换成后端自动命名。
    if (!optimisticFiredRef.current && messages.length === 0) {
      optimisticFiredRef.current = true;
      const title = text.split('\n')[0]?.trim() ?? '';
      if (title) onOptimisticSession?.(title);
    }

    const turnOwnerSid = activeIdRef.current ?? sessionId;
    if (turnOwnerSid) {
      clearManualStopGuard(turnOwnerSid);
      stopDetachedHistoryPoll(turnOwnerSid);
    } else {
      stopDetachedHistoryPoll();
    }
    stopIdleWatch();
    // 新回合已进入投递：程序化停止（立即发送）的抑制标记到此为止，绝不能影响后续真实的用户停止。
    // 立即发送要等 stopped 先吃掉标记；这里提前清掉会让终态把其余排队卡片回吐到输入框。
    if (!opts?.alreadyOnCanvas) {
      programmaticStopMarkRef.current = null;
      persistProgrammaticStopMark(null);
    }
    const now = serverNowMs();
    // 乐观气泡的身份：`POST /chat` 的 `request_id` 就是后端落盘的消息 id。
    // 在画之前就铸造，画布从第一帧起就能按 id 判重（不必等回声/身份帧）。
    // Not crypto.randomUUID(): unavailable on http://LAN-IP (non-secure context).
    const requestId = opts?.requestId ?? randomUUID();
    const rollbackOwnerPerf = modelPerfStore.beginTurn(turnOwnerSid);
    beginTokenTurn(turnOwnerSid, requestId);
    const userDelta = estimateTextTokens(text);
    lastUserTokensRef.current = userDelta;
    const prevUserTokens = tokensRef.current;
    if (prevUserTokens || userDelta > 0) {
      applyLocalTokenDelta({
        prompt: (prevUserTokens?.prompt ?? 0) + userDelta,
        completion: prevUserTokens?.completion ?? 0,
        total: (prevUserTokens?.total ?? 0) + userDelta,
        reasoning: 0,
        tool: 0,
        body: 0,
        turn_completion: 0,
        turn_billable: 0,
        round_reasoning: 0,
        round_tool: 0,
        round_body: 0,
        settled_request_id: null,
        turn_id: null,
      });
    }
    const prevOperationId = turnOwnerSid
      ? currentOperationBySessionRef.current.get(turnOwnerSid)
      : undefined;
    let requestAccepted = false;
    bumpConfirmIdleEpoch(turnOwnerSid);
    // Bind this turn's terminal frames to the request id the daemon echoes.
    noteTurnOperation(turnOwnerSid, requestId);
    // Idempotent on purpose: a mid-turn steer / send-now is a direction change and
    // keeps the continuous work timer. A real terminal clears the epoch first, so a
    // genuinely new turn still starts a fresh clock here.
    setBusyAndClock(true, now);
    busyRef.current = true;
    // 新回合开始投递：进入“已投递、尚未吐帧”的窗口，用于识别上一回合的缓存终态。
    armTurn(turnOwnerSid);
    if (turnOwnerSid) {
      localTurnSessionsRef.current.add(turnOwnerSid);
      onTurnRunningChange?.(turnOwnerSid, true);
    }
    // 关键根因修复：发送消息时保留当前未完成的清单，绝不无脑清空成 null，彻底消灭发送时的闪烁！

    // Push the user row only. Working is rendered from `busy`; the first
    // streamed frame opens the assistant record.
    // 立即发送在点击时已经画过用户气泡：这里只补一个空的 assistant，避免再叠一条。
    const turnIndex = nextTurnNavIndex();
    const cleanText = visibleUserText(text).trim();
    // Identity first. A send-now bubble already carries the requestId; matching by
    // text alone can claim the PREVIOUS turn's same-text prompt after a disk
    // reconcile dropped the optimistic row (hidden bubble + duplicate answer).
    const paintedRow = opts?.alreadyOnCanvas === true
      ? findPaintedUserRow(messagesRef.current, opts?.requestId, cleanText, images)
      : undefined;
    const paintedAlready = !!paintedRow;
    if (!paintedAlready) rememberTurnOutline(cleanText || (images.length > 0 ? '[图片]' : ''), turnIndex, nextOutlineOrdinal(), requestId);
    if (!paintedAlready) {
      setMessages({
        type: 'optimistic_user',
        requestId,
        row: {
          role: 'user',
          parts: [{ kind: 'text', text: cleanText }],
          images: images.length ? images : undefined,
          ts: now,
          id: requestId,
        },
      });
    }
    if (paintedAlready && !opts?.requestId) {
      // Legacy caller (no pre-minted identity): stamp the painted row with this
      // POST's request_id. New send-now calls already painted the id, so this
      // text-based fallback must never repurpose a DIFFERENT same-text row.
      const lastUser = [...messagesRef.current].reverse().find((row) => row.role === 'user');
      const matches = lastUser
        ? cleanText
          ? lastUser.parts.some((part) => part.kind === 'text' && userTextsMatch(part.text || '', cleanText))
          : images.length > 0 && sameImageSet(lastUser.images, images)
        : false;
      if (matches && lastUser) {
        setMessages({ type: 'stamp_user_identity', requestId, match: (row) => row === lastUser });
      }
    }
    // 仅更新内存态缓存，不在 POST /chat 尚未受理之前提前写入 IndexedDB；
    // 真正持久化推迟到服务端 202 受理后再落盘，防止失败/409 后刷新产生幽灵用户气泡。
    const targetSid = sessionId ?? activeIdRef.current;
    const next = unionOlderHistory(messagesRef.current, messageCacheRef.current.get(targetSid ?? ''));
    if (targetSid) {
      messageCacheRef.current.set(targetSid, next);
    }

    const controller = new AbortController();
    abortRef.current = controller;
    requestIdRef.current = requestId;
    activeStreamRequestIdRef.current = requestId;
    const requestGeneration = sessionGenerationRef.current;
    if (turnOwnerSid) {
      localActiveStreamsBySessionRef.current.set(turnOwnerSid, {
        abortController: controller,
        requestId,
      });
    }
    // Fan-out / primary SSE User echo: register optimistic text so handleEvent
    // does not append a second user bubble.
    pendingSelfEchoRef.current.push({ id: requestId, text });
    let boundSessionId = sessionId ?? activeIdRef.current;
    let rollbackBoundPerf: (() => void) | undefined;
    let keepStopAlias = false;
    let deliveryOutcome: 'ok' | 'busy' | 'error' = 'ok';

    /** A claimed queue card must not disappear when admission fails. Release the
     *  tombstone, restore the card, and let the paused drain retry it. */
    const restoreClaimedQueueCard = async (sid?: string | null) => {
      const claimId = opts?.requestId;
      const restored: QueuedMessage = {
        id: randomUUID(),
        text,
        contextReferences: opts?.contextReferences,
        images,
        approvalMode,
        kind: 'queue',
        // 沿用本次 POST 的 request_id：乐观气泡 → 队列卡片 → 最终提问必须是同一个身份，
        // 否则 drain 只能按文本判定“是否已投递”，旧缓存里的同名行会把卡片静默吃掉。
        clientInputId: claimId ?? requestId,
        createdAt: Date.now(),
      };
      // Restore the server card atomically with the tombstone removal; a plain
      // release would leave a window where another tab could claim it again.
      if (sid && claimId) {
        await releaseChatQueue(sid, claimId, serializeQueuedCard(restored) as QueuedMessageApiItem);
      }
      setQueued((prev) => {
        if (prev.some((q) => (claimId ? q.clientInputId === claimId : q.text === text))) {
          return prev;
        }
        return [...prev, restored];
      });
    };

    try {
      const targetProvider = overrideProvider || provider || undefined;
      const rawDraftRequestOverrides = !turnOwnerSid
        ? { ...draftRequestOverridesRef.current }
        : null;
      const draftRequestSeed = rawDraftRequestOverrides
        ? buildChatPromptSessionRequestSeed(rawDraftRequestOverrides)
        : undefined;
      // 落地页尚无 session id：思考强度/预算随首条消息带给后端，落盘为新会话 meta。
      const draftEffortSeed = !turnOwnerSid
        ? buildChatPromptEffortSeed(sessionEffort, sessionBudget)
        : undefined;
      const body = {
        message: text,
        ...(opts?.contextReferences?.length ? { context_references: opts.contextReferences } : {}),
        ...(turnOwnerSid ? { session_id: turnOwnerSid } : {}),
        request_id: requestId,
        ...(effectiveWorkingDir ? { working_dir: effectiveWorkingDir } : {}),
        ...(targetProvider ? { provider: targetProvider } : {}),
        ...(images.length ? { images } : {}),
        approval_mode: approvalMode,
        ...(draftRequestSeed ? { session_request_params: draftRequestSeed } : {}),
        ...(draftEffortSeed?.reasoning_effort
          ? { reasoning_effort: draftEffortSeed.reasoning_effort }
          : {}),
        ...(draftEffortSeed?.thinking_budget
          ? { thinking_budget: draftEffortSeed.thinking_budget }
          : {}),
      };

      const ack = await postChatPrompt(body, controller.signal);
      const effectiveSid = ack.session_id || boundSessionId || turnOwnerSid;
      if (!turnOwnerSid && effectiveSid) {
        // 首条消息已受理：清掉落地页临时模型草稿，并把实际提交的模型绑定到新会话缓存。
        providerCacheRef.current.delete(NEW_SESSION_PROVIDER_KEY);
        if (targetProvider) {
          providerCacheRef.current.set(effectiveSid, targetProvider);
          if (activeIdRef.current == null || activeIdRef.current === effectiveSid) {
            providerPinnedRef.current = true;
          }
        }
      }
      if (!turnOwnerSid && effectiveSid && rawDraftRequestOverrides) {
        const seededParams = buildDraftSessionRequestParamsMap(
          rawDraftRequestOverrides,
          modelCatalogRef.current,
        );
        if (Object.keys(seededParams).length > 0) {
          sessionRequestParamsBySessionRef.current.set(effectiveSid, seededParams);
          if (activeIdRef.current == null || activeIdRef.current === effectiveSid) {
            setSessionRequestParams(seededParams);
          }
        }
        draftRequestOverridesRef.current = {};
      }
      if (!turnOwnerSid && effectiveSid && sessionEffort != null) {
        // 首轮提交已把草稿强度写入新会话 meta；同步写入会话缓存，避免视图快照到达前回退为 Default。
        const budget = sessionBudget ?? undefined;
        effortCacheRef.current.set(effectiveSid, { effort: sessionEffort, budget });
        const hash =
          activeSession?.project_hash ||
          projectHashBySessionRef.current.get(effectiveSid) ||
          viewedProjectHashRef.current;
        if (hash) {
          updateSessionCacheMeta(hash, effectiveSid, {
            reasoningEffort: sessionEffort,
            thinkingBudget: budget ?? null,
          });
        }
      }
      if (effectiveSid && effectiveSid !== turnOwnerSid) {
        rollbackBoundPerf = modelPerfStore.beginTurn(effectiveSid);
        beginTokenTurn(effectiveSid, requestId);
      }
      // 认领画布/视图只在「这条 turn 仍属于当前视图」时成立：落地页（activeIdRef 为空）
      // 或仍停在这条 turn 所属会话。用户在 POST 飞行期间切走后，绝不能把 activeIdRef /
      // onSessionId 抢回来（视图被拽回 + 画布冻结），更不能把目的会话的画布写进这条 turn
      // 的缓存（跨会话污染）。此时按后台回合处理：只对齐侧栏、订阅推流写缓存。
      const stillViewingTurn =
        !activeIdRef.current ||
        activeIdRef.current === turnOwnerSid ||
        activeIdRef.current === effectiveSid;
      if (effectiveSid) {
        boundSessionId = effectiveSid;
        localTurnSessionsRef.current.add(effectiveSid);
        if (!globalModeRef.current) {
          modeCacheRef.current.set(effectiveSid, approvalMode);
          const hash =
            activeSession?.project_hash ||
            projectHashBySessionRef.current.get(effectiveSid) ||
            viewedProjectHashRef.current;
          if (hash) updateSessionCacheMeta(hash, effectiveSid, { approvalMode });
        }
        if (stillViewingTurn) {
          activeIdRef.current = effectiveSid;
          loadedForRef.current = effectiveSid;
          cacheActiveCanvasPreservingOlder(effectiveSid);
          // 新会话首发：屏幕上已经画好了乐观提问，画布就是就绪态。
          // 必须在这里落定 canvasReady 并冲刷预挂载队列 —— 否则后续推流帧会一直
          // 压在 preMountStreamBuffer 里，直到终态磁盘对账才一次性倒出，表现就是
          // “非流式：Working 转到底，结束时中间过程与正文啪地全部出现”。模型响应
          // 越快、回放帧越集中，这个现象越明显（新会话窗口首条消息最常见）。
          canvasReadySessionIdRef.current = effectiveSid;
          requestAccepted = true;
          const acceptedPh =
            activeSession?.project_hash ||
            projectHashBySessionRef.current.get(effectiveSid) ||
            viewedProjectHashRef.current ||
            '';
          if (acceptedPh) {
            const currentOutline = turnOutlineRef.current.length > 0 ? turnOutlineRef.current : (turnOutlineBySessionRef.current.get(effectiveSid) ?? []);
            commitCanvasCache(acceptedPh, effectiveSid, {
              messages: unionOlderHistory(messagesRef.current, messageCacheRef.current.get(effectiveSid)),
              todos: activeTodosRef.current,
              turns: currentOutline,
              tokenUsage: cachedTokenUsageFor(effectiveSid),
            });
          }
          flushPreMountStreamBuffer(effectiveSid);
          bumpConfirmIdleEpoch(effectiveSid);
          // 新会话首发时 turnOwnerSid 还是 null，这里补上“已投递未吐帧”的窗口标记；
          // 已有会话在发送起点已 armTurn，若帧已到达切勿覆盖并清空 turnFrameSeenRef。
          if (!turnArmedAtRef.current.has(effectiveSid)) {
            armTurn(effectiveSid);
          }
        } else {
          // 用户在 POST 飞行期间切走了视图：必须把该会话纳入后台运行集合并挂起完成看门狗，
          // 否则 `startDetachedHistoryPoll` 的循环条件会立刻退出，导致后台丢流。
          backgroundRunningSessionsRef.current.add(effectiveSid);
          ensureBackgroundFinishWatch();
          if (!messageCacheRef.current.has(effectiveSid)) {
            // 切走后缓存可能还是空的（落地页首发后立刻切走，切换块因 prevId 为空未落盘）。
            // 用带完整 `id` / `clientInputId` 的乐观提问补起点，避免后续推流帧丢弃或对账重复。
            messageCacheRef.current.set(effectiveSid, [
              {
                role: 'user' as const,
                id: requestId,
                clientInputId: requestId,
                parts: [{ kind: 'text' as const, text }],
                images: images.length ? images : undefined,
                ts: now,
                // 右栏锚点身份 = 绝对下标；新会话的首条提问下标为 0。
                sourceIndex: historyTotalBySessionRef.current.get(effectiveSid) ?? 0,
              },
              { role: 'assistant' as const, parts: [] },
            ]);
          }
        }
        onSessionId(effectiveSid, { claimView: stillViewingTurn });
        onTurnRunningChange?.(effectiveSid, true);
      }
      // Every successfully accepted prompt belongs in this session's history,
      // not only a new session's first send. The recorder resolves a session-
      // scoped bucket, so existing sessions and newly assigned ids both work.
      if (boundSessionId) onAccepted?.(boundSessionId);
      // 单事件总线架构：提问由后端承认（202 Accepted）并自动发布至广播总线，
      // 前端统一由 watchChatSession 接收全量实时事件与回放，彻底杜绝双流竞态。
      const currentProjectHash =
        (effectiveSid ? projectHashBySessionRef.current.get(effectiveSid) : undefined) ||
        (effectiveSid && activeSession?.id === effectiveSid ? activeSession.project_hash : undefined) ||
        (stillViewingTurn ? viewedProjectHashRef.current : undefined) ||
        '';
      if (effectiveSid) {
        startDetachedHistoryPoll(currentProjectHash, effectiveSid, sessionGenerationRef.current, {
          background: !stillViewingTurn,
        });
      }
    } catch (err: unknown) {
      const stillCurrent =
        !controller.signal.aborted &&
        (!boundSessionId || !activeIdRef.current || activeIdRef.current === boundSessionId) &&
        (activeStreamRequestIdRef.current === requestId ||
          requestIdRef.current === requestId ||
          (boundSessionId && requestIdRef.current === boundSessionId) ||
          isCurrentChatStream(
            requestId,
            requestGeneration,
            requestIdRef.current,
            sessionGenerationRef.current,
            controller.signal.aborted,
          ));
      const aborted = err instanceof Error && err.name === 'AbortError';
      const msg = err instanceof Error ? err.message : String(err);
      const isConflict =
        (err as any)?.status === 409 ||
        (err as any)?.code === 'session_busy' ||
        msg.includes('409') ||
        msg.includes('Conflict') ||
        msg.includes('session_busy') ||
        msg.includes('already has an active chat operation');
      deliveryOutcome = isConflict ? 'busy' : 'error';
      if (!aborted && stillCurrent && isConflict && opts?.preserveCanvasOnBusy) {
        // 气泡已经在画布上。撤回再退回队列会让它消失，直到刷新才从磁盘回来。
        keepStopAlias = true;
        rollbackTokenTurn(turnOwnerSid, requestId, rollbackOwnerPerf);
        blockQueueDrainRef.current = true;
        setBusyAndClock(true);
        busyRef.current = true;
        if (turnOwnerSid) {
          backgroundRunningSessionsRef.current.add(turnOwnerSid);
          onTurnRunningChange?.(turnOwnerSid, true);
        }
        return 'busy';
      }
      if (!aborted && stillCurrent) {
        keepStopAlias = true;
        transitionChatRecovery({ type: 'transport_lost' });
        if (isConflict) {
          // 409 Conflict：目标会话当前正在运行其他轮次，绝不能作为连接错误打在助手气泡里！
          // 撤回乐观追加的空 assistant 和 user 气泡，并把未成功发送的消息退回排队队列，保证用户输入不丢失且绝不产生幽灵双份！
          const optimisticRows = messagesRef.current;
          const removeRows = new Set<Message>();
          const tail = optimisticRows[optimisticRows.length - 1];
          if (tail?.role === 'assistant' && (!tail.parts || tail.parts.length === 0)) {
            removeRows.add(tail);
          }
          const userTail = optimisticRows[optimisticRows.length - 1 - (tail && removeRows.has(tail) ? 1 : 0)];
          if (userTail?.role === 'user') {
            const cleanLast = userTail.parts?.filter((p) => p.kind === 'text').map((p) => p.text || '').join('') ?? '';
            if (cleanLast.trim() === text.trim()) removeRows.add(userTail);
          }
          setMessages({ type: 'removeWhere', predicate: (row) => removeRows.has(row) });
          const currentSid = boundSessionId || turnOwnerSid || activeIdRef.current;
          const next = unionOlderHistory(messagesRef.current, messageCacheRef.current.get(currentSid ?? ''));
          if (currentSid) {
            messageCacheRef.current.set(currentSid, next);
            const ph = activeSession?.project_hash || projectHashBySessionRef.current.get(currentSid) || '';
            if (ph) {
              const currentOutline = turnOutlineRef.current.length > 0 ? turnOutlineRef.current : (turnOutlineBySessionRef.current.get(currentSid) ?? []);
              commitCanvasCache(ph, currentSid, {
                messages: next,
                todos: activeTodosRef.current,
                turns: currentOutline,
                tokenUsage: cachedTokenUsageFor(currentSid),
              });
            }
          }
          await restoreClaimedQueueCard(boundSessionId || turnOwnerSid || activeIdRef.current);
          // The card itself is the feedback. Do not append a system notice for
          // an automatic drain / refreshed send that raced a still-running turn;
          // that notice was pure noise (and duplicated the card's 排队中 label).
        } else {
          appendToLastAssistant('\n\n' + t('chat.connError', { msg }));
          if (opts?.requestId) {
            await restoreClaimedQueueCard(boundSessionId || turnOwnerSid || activeIdRef.current);
          }
        }
      }
      if (stillCurrent) {
        const errorSid = boundSessionId || turnOwnerSid || activeIdRef.current;
        rollbackTokenTurn(errorSid, requestId, rollbackBoundPerf ?? rollbackOwnerPerf);
        if (errorSid) {
          // A 409 means the backend turn is STILL RUNNING: keep its live watcher
          // (or attach one below). Aborting it here was why a refreshed page
          // queued a card, never saw the terminal, and needed a second refresh.
          if (!isConflict) {
            sessionWatchersRef.current.get(errorSid)?.abort();
            sessionWatchersRef.current.delete(errorSid);
          }
          // The POST that 409'd did NOT start a local turn. Its local marker is
          // stale; `settleToIdleWatch` guards on this set and would otherwise
          // ignore the watcher's terminal, freezing the restored card.
          localTurnSessionsRef.current.delete(errorSid);
          localActiveStreamsBySessionRef.current.delete(errorSid);
          pendingSelfEchoBySessionRef.current.delete(errorSid);
          if (!requestAccepted && currentOperationBySessionRef.current.get(errorSid) === requestId) {
            if (prevOperationId) currentOperationBySessionRef.current.set(errorSid, prevOperationId);
            else currentOperationBySessionRef.current.delete(errorSid);
          }
          // 409 说明服务端另有运行中的回合，同步其权威 turn_id，防止旧 requestId 吞掉真正的终态。
          void getChatRuntime(errorSid)
            .then((runtime) => {
              if (runtime?.turn_id && serverRuntimeRunning(runtime)) {
                noteTurnOperation(errorSid, runtime.turn_id);
              }
            })
            .catch(() => {});
        }
        pendingSelfEchoRef.current = pendingSelfEchoRef.current.filter((p) => p.id !== requestId);
        if (isConflict) {
          // 会话仍处于活跃执行中，维持 busy 状态与看门狗，安全挂起自动 drain。
          // After a refresh there may be no watcher yet: attach one so the
          // running turn's terminal wakes the drain without another refresh.
          if (errorSid && !sessionWatchersRef.current.has(errorSid)) {
            const ph =
              activeSession?.project_hash ||
              projectHashBySessionRef.current.get(errorSid) ||
              viewedProjectHashRef.current ||
              '';
            startDetachedHistoryPoll(ph, errorSid, sessionGenerationRef.current);
          }
          setBusyAndClock(true);
          busyRef.current = true;
          if (turnOwnerSid) {
            // Do NOT mark a current-view conflict as a background-running session.
            // `settleToIdleWatch` guards on that set and would ignore the watcher's
            // terminal, leaving the restored queue card stuck until a refresh.
            onTurnRunningChange?.(turnOwnerSid, true);
          }
        } else {
          disarmTurn(turnOwnerSid);
          setBusyAndClock(false);
          if (turnOwnerSid) {
            localTurnSessionsRef.current.delete(turnOwnerSid);
            onTurnRunningChange?.(turnOwnerSid, false);
          }
        }
        blockQueueDrainRef.current = true; // 连接错误或并发冲突：暂停自动 drain，但坚决保留排队与转向消息不丢失
        // 中止/连接错误时流被掐断，不会再有 done/stopped 事件 → 兜底清掉审批卡片，
        // 否则点「停止」时若正挂着审批卡片，它会一直残留。
        onPermissionResolved?.(null);
      }
    } finally {
      if (deliveryOutcome !== 'ok') {
        // 停止路径已经同步恢复过；幂等重放不会碰到随后建立的新回合。
        rollbackTokenTurn(boundSessionId || turnOwnerSid, requestId, rollbackBoundPerf ?? rollbackOwnerPerf);
      }
      if (abortRef.current === controller) abortRef.current = null;
      if (activeStreamRequestIdRef.current === requestId) activeStreamRequestIdRef.current = null;
      if (turnOwnerSid && localActiveStreamsBySessionRef.current.get(turnOwnerSid)?.abortController === controller) {
        localActiveStreamsBySessionRef.current.delete(turnOwnerSid);
      }
      if (
        requestIdRef.current === requestId &&
        sessionGenerationRef.current === requestGeneration &&
        !keepStopAlias
      ) requestIdRef.current = null;
    }
    return deliveryOutcome;
  }

  /**
   * 发送一条消息。
   *
   * `options.asSteerCard`（Ctrl/Cmd+Enter）：在回合执行中不直接发送，而是落成
   * 待发卡片并立即执行「转向」，让插话无需鼠标介入。
   */
  async function sendMessage(explicitText?: string | Event, options?: { asSteerCard?: boolean }) {
    const rawText = typeof explicitText === 'string' ? explicitText : input;
    const currentTargetSid = sessionId ?? activeIdRef.current;
    if (currentTargetSid) {
      clearManualStopGuard(currentTargetSid);
    }
    const referenceLabels = typeof explicitText === 'string' ? [] : hashReferences.filter((ref) => hasReferenceLabel(rawText, ref.label));
    const references = referenceLabels.map(({ project_hash, session_id }) => ({ project_hash, ...(session_id ? { session_id } : {}) }));
    const originalInput = rawText;
    const submittedContext = historyContext;
    const recordAcceptedInput = (acceptedSessionId?: string) => inputHistoryRef.current.record(
      !sessionId && acceptedSessionId ? inputHistoryKey(historyProject, acceptedSessionId) : submittedContext,
      originalInput,
    );
    const text = rawText.trim();
    const attach = pendingAttach;
    const sendSession = activeIdRef.current ?? sessionId;
    const images = pendingImageData(attach);
    const pathOrFileItems = attach.filter(
      (item): item is PendingFile | PendingLocalPath => item.kind === 'file' || item.kind === 'path',
    );
    const uploadableCount = pathOrFileItems.filter(
      (item) => item.kind === 'file' || (item.kind === 'path' && item.mode === 'stage'),
    ).length;
    if (modeState.pendingMode) return;
    if (uploading) return;
    if (!text && attach.length === 0) return;

    // 斜杠命令拦截：命中已知命令则执行且不作为聊天发送。带附件时不拦截。
    if (attach.length === 0) {
      const parsed = parseSlashCommand(text);
      if (parsed && slashCommandMap.has(parsed.name)) {
        setInput('');
        setPendingAttach([]);
        clearComposerDraft(activeIdRef.current || sessionId, composerDraftScope);
        collapseComposer(textareaRef.current);
        setSlashOpen(false);
        setHistoryHint(null);
        // 命令执行后桌面端回到主输入框保持连打；移动端收起软键盘，避免先落再弹。
        settleComposerFocusAfterSend(true);
        try {
          const result = await dispatchSlashCommand(text, slashCommandMap, slashHandlers);
          if (result.handled) recordAcceptedInput();
        } catch (e) {
          pushCommandNotice(t('chat.connError', { msg: e instanceof Error ? e.message : String(e) }));
        }
        return;
      }
    }

    if (!chatRecoveryPolicy(chatRecoveryRef.current).allowSend) {
      showToast(
        chatRecoveryRef.current === 'detached_active'
          ? t('chat.detachedSendBlocked')
          : t('chat.recoveryBlocked'),
        'warning',
      );
      return;
    }

    let messageText = text;
    if (uploadableCount > 0) {
      if (!effectiveWorkingDir) {
        setAttachError(t('attach.noCwd'));
        return;
      }
      setAttachError(null);
      setInput('');
      setHashReferences([]);
      setPendingAttach([]);
      clearComposerDraft(activeIdRef.current || sessionId, composerDraftScope);
      collapseComposer(textareaRef.current);
      // 桌面端立即发送（非排队）时把焦点还给输入框；移动端发送后稳稳收起软键盘。
      settleComposerFocusAfterSend(!busy && !isCompacting);
      setUploading(true);
      try {
        const resolvedPaths: string[] = [];
        let doneCount = 0;
        for (const item of pathOrFileItems) {
          if (item.kind === 'path' && item.mode === 'reference') {
            resolvedPaths.push(item.path);
            continue;
          }
          if (item.kind === 'file') {
            const [uploadedPath] = await uploadSessionFiles(
              effectiveWorkingDir,
              [item.file],
              (info) => setUploadProgress({
                current: doneCount + 1,
                total: uploadableCount,
                fileName: info.fileName,
                percent: info.percent,
              }),
            );
            resolvedPaths.push(uploadedPath);
            doneCount += 1;
            continue;
          }
          setUploadProgress({
            current: doneCount + 1,
            total: uploadableCount,
            fileName: item.name,
            percent: 0,
          });
          try {
            const stagedPath = await stageLocalSessionFile(effectiveWorkingDir, item.path);
            resolvedPaths.push(stagedPath);
          } catch (stageErr) {
            // macOS TCC fallback: if the daemon lacks read permission for a Finder-dropped file,
            // try reading via the allowlisted desktop IPC command and uploading over HTTP.
            if ((stageErr as { code?: string })?.code === 'permission_denied') {
              let fallbackFile: File | null = null;
              try {
                fallbackFile = await readDesktopDroppedFile(item.path);
              } catch (ipcErr) {
                const ipcCode = (ipcErr as { code?: string; limitMb?: string })?.code;
                if (ipcCode === 'too_large') {
                  throw new Error(t('attach.desktopReadTooLarge', {
                    name: item.name,
                    mb: (ipcErr as { limitMb?: string })?.limitMb || '64',
                  }));
                }
                if (ipcCode === 'permission_denied') {
                  throw new Error(t('attach.pathPermissionDenied', { name: item.name }));
                }
                throw ipcErr;
              }
              if (!fallbackFile) {
                throw new Error(t('attach.pathPermissionDenied', { name: item.name }));
              }
              const [uploadedPath] = await uploadSessionFiles(
                effectiveWorkingDir,
                [fallbackFile],
                (info) => setUploadProgress({
                  current: doneCount + 1,
                  total: uploadableCount,
                  fileName: info.fileName,
                  percent: info.percent,
                }),
              );
              resolvedPaths.push(uploadedPath);
            } else {
              throw stageErr;
            }
          }
          doneCount += 1;
        }
        messageText = formatUserMessageWithAttachments(text, resolvedPaths);
      } catch (error) {
        if ((activeIdRef.current ?? sessionId) !== sendSession) {
          saveComposerDraft(sendSession, { text, references: referenceLabels, images }, composerDraftScope);
          setUploading(false);
          setUploadProgress(null);
          return;
        }
        setHashReferences((current) => mergeHashReferences(referenceLabels, current));
        setPendingAttach((current) => {
          if (current.length === 0) return attach;
          const seen = new Set(current.map((item) => item.id));
          return [...attach.filter((item) => !seen.has(item.id)), ...current];
        });
        setInput((current) => current.trim() ? current : text);
        setAttachError(t('attach.uploadFailed', { msg: error instanceof Error ? error.message : String(error) }));
        setUploading(false);
        setUploadProgress(null);
        return;
      }
      setUploading(false);
      setUploadProgress(null);
      if ((activeIdRef.current ?? sessionId) !== sendSession) {
        saveComposerDraft(sendSession, { text: messageText, references: referenceLabels, images }, composerDraftScope);
        return;
      }
    } else {
      if (pathOrFileItems.length > 0) {
        messageText = formatUserMessageWithAttachments(
          text,
          pathOrFileItems.map((item) => (item.kind === 'path' ? item.path : item.name)),
        );
      }
      // 清空输入框（无论立即发送还是排队）。有文件时已在上传开始时清过，避免覆盖用户新输入。
      setInput('');
      setPendingAttach([]);
      clearComposerDraft(activeIdRef.current || sessionId, composerDraftScope);
      collapseComposer(textareaRef.current);
      // 桌面端立即发送（非排队）时把焦点还给输入框；移动端发送后稳稳收起软键盘。
      settleComposerFocusAfterSend(!busy && !isCompacting);
    }
    if (uploadableCount === 0) setHashReferences([]);
    setHistoryHint(null);

    if (busy || isCompacting) {
      const card: QueuedMessage = {
        id: randomUUID(),
        text: messageText,
        contextReferences: references,
        referenceLabels,
        images: images.length ? images : undefined,
        approvalMode: modeState.confirmedMode,
        kind: 'queue',
        // Stable identity: the atomic queue-claim key AND the eventual prompt id.
        clientInputId: randomUUID(),
        createdAt: Date.now(),
      };
      setQueued((q) => [...q, card]);
      recordAcceptedInput(); // Accepted into this session's next-turn queue.
      if (options?.asSteerCard) {
        // Ctrl+Enter：卡片落地的瞬间就替用户点下「转向」，无需再动鼠标。
        setFocusCardId(null);
        void handleSteerQueuedMessage(card);
        return;
      }
      // 普通回车：把键盘焦点交给卡片按钮，方向键切换动作、回车即点击。
      setFocusCardId(queueCardSyncKey(card));
      return;
    }

    // 立即发送：若刚点击过「停止」且后端 /chat/stop 尚在飞行中，必须先等释放结果，
    // 否则 POST /chat 会与 /chat/stop 并发撞上 409 并退回排队卡；若停止失败或超时，把文本无损退回输入框。
    const stopKey = activeIdRef.current || sessionId;
    const pendingStop =
      (stopKey ? stopInFlightPromiseRef.current.get(stopKey) : undefined) ??
      (requestIdRef.current ? stopInFlightPromiseRef.current.get(requestIdRef.current) : undefined);
    if (pendingStop) {
      const stopOutcome = await pendingStop.catch(
        (): StopTurnOutcome => ({ stopped: false, stillRunning: false }),
      );
      const nowSid = activeIdRef.current || sessionId;
      const switchedSession = Boolean(stopKey && nowSid && stopKey !== nowSid);
      if (!stopOutcome.stopped || busyRef.current || switchedSession) {
        if (!switchedSession) {
          setInput((current) => (current ? `${messageText}\n${current}` : messageText));
          if (images.length > 0) {
            setPendingAttach((current) => [...current, ...imagesToPending(images)]);
          }
          if (referenceLabels.length > 0) {
            setHashReferences((current) => mergeHashReferences(referenceLabels, current));
          }
        } else if (stopKey) {
          saveComposerDraft(stopKey, {
            text: messageText,
            references: referenceLabels,
            images,
          }, composerDraftScope);
        }
        return;
      }
    }
    focusComposerSoon();
    const userDelta = estimateTextTokens(messageText);
    lastUserTokensRef.current = userDelta;
    await deliver(messageText, images, modeState.confirmedMode, recordAcceptedInput, undefined, { contextReferences: references });
  }

  // 当前回合结束(done)后，依次发送仍在排队的消息。已转向的消息由内核在下一步并入本轮，不再另开一回合。
  useEffect(() => {
    if (blockQueueDrainRef.current) {
      blockQueueDrainRef.current = false;
      return;
    }
    const currentSid = activeIdRef.current || sessionId;
    // 视图切换尚未落定时不要 drain：否则会把旧会话的排队卡按当前输入发出去。
    if (sessionId && currentSid && sessionId !== currentSid) return;
    const isSessionLoading = loading || (currentSid != null && loadedForRef.current !== currentSid);
    const isSessionRunning =
      busy ||
      isCompacting ||
      (currentSid != null && (
        backgroundRunningSessionsRef.current.has(currentSid) ||
        localTurnSessionsRef.current.has(currentSid) ||
        compactingSessionsRef.current.has(currentSid)
      ));
    // Hydration restores local cards before the server runtime snapshot lands.
    // Draining in that window can claim a card while the turn is actually busy,
    // then lose it when the page refreshes again. Only an authoritative runtime
    // snapshot may open the drain gate.
    const runtimeAuthoritative = !!currentSid
      && runtimeAuthoritativeBySessionRef.current.has(currentSid);
    if (
      isSessionRunning ||
      !runtimeAuthoritative ||
      stopRestoringQueueRef.current ||
      queued.length === 0 ||
      modeState.pendingMode ||
      isSessionLoading ||
      !chatRecoveryPolicy(chatRecoveryRef.current).allowQueueDrain
    ) return;

    // 身份优先：不仅检查当前 messages，还检查 messageCacheRef 中的完整缓存。
    // A historical same-text prompt is NOT this card; legacy no-id cards only
    // match a row created at/after the card.
    const allKnownMessages = [
      ...messages,
      ...(currentSid ? (messageCacheRef.current.get(currentSid) ?? []) : []),
    ];
    const itemOnCanvas = (item: QueuedMessage) => queueCardAlreadyOnCanvas(allKnownMessages, item);

    const alreadyDelivered = queued.filter((item) => !item.forceSend && itemOnCanvas(item));
    if (alreadyDelivered.length > 0) {
      setQueued((current) => current.filter((item) => item.forceSend || !itemOnCanvas(item)));
      return;
    }

    const next = queuedRef.current.find((item) => item.kind === 'queue' && item.forceSend)
      ?? queuedRef.current.find((item) => item.kind === 'queue');
    if (!next) return;
    if (!next.forceSend && itemOnCanvas(next)) {
      setQueued((current) => current.filter((item) => item.id !== next.id));
      return;
    }
    void dispatchQueuedCard(next);
    // deliver 为组件内函数声明，闭包始终取最新渲染值；仅以 busy/queued 触发。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [busy, isCompacting, queued, messages, loading, modeState.pendingMode, chatRecovery, runtimeAuthorityEpoch]);

  /** Stop / 外部停止：把还没发出去的队列（含尚未确认的转向）整段还回输入框。 */
  async function restoreQueuedToComposer() {
    const items = queuedRef.current;
    if (items.length === 0) return;
    blockQueueDrainRef.current = true;
    const steerItems = items.filter((item) => item.kind === 'steer' || item.kind === 'steering');
    if (steerItems.length > 0) {
      const targetSid = sessionId ?? activeIdRef.current ?? requestIdRef.current;
      if (targetSid) {
        // Await the id-precise cancellations before restoring the text. Firing
        // them in the background let a fast re-send be matched and removed by
        // the still-pending cancel (the "steer gets swallowed" bug).
        await Promise.all(steerItems.map((item) => cancelChatSteer(
          targetSid,
          item.clientInputId ? undefined : item.text,
          item.clientInputId,
        ).catch(() => undefined)));
      }
    }
    setQueued([]);
    setInput((current) => mergeQueuedIntoDraft(items, current, []).text);
    setHashReferences((current) =>
      mergeHashReferences(
        items.flatMap((item) => item.referenceLabels ?? []),
        current,
      ),
    );
    const queuedImages = items.flatMap((item) => item.images ?? []);
    if (queuedImages.length > 0) {
      setPendingAttach((current) => [
        ...current,
        ...imagesToPending(queuedImages),
      ]);
    }
    setTimeout(() => {
      if (textareaRef.current) {
        textareaRef.current.focus();
        resizeComposer(textareaRef.current, 240);
      }
    }, 0);
  }

  /** 用户点击排队消息上的 × 撤回：从队列移除并完整回填文字与全部图片到输入框，避免输入前功尽弃。 */
  async function handleCancelQueuedMessage(q: QueuedMessage) {
    localUnsyncedQueueIdsRef.current.delete(queueCardSyncKey(q));
    if (q.clientInputId) localUnsyncedQueueIdsRef.current.delete(q.clientInputId);
    localUnsyncedQueueIdsRef.current.delete(String(q.id));
    // 关键防线：如果该消息已经作为转向投递给了后端（kind === 'steer' 或 'steering'），
    // 必须立即通知后端撤回内核缓冲区中的该转向，防止下一小步或下一轮被执行！
    if (q.kind === 'steer' || q.kind === 'steering') {
      const targetSid = sessionId ?? activeIdRef.current ?? requestIdRef.current;
      if (targetSid) {
        // Identity first. The old text-only cancel used substring matching and
        // could remove the user's next re-send of the same prompt.
        await cancelChatSteer(
          targetSid,
          q.clientInputId ? undefined : q.text,
          q.clientInputId,
        ).catch(() => undefined);
      }
    }

    const cancelKey = queueCardSyncKey(q);
    setQueued((arr) => arr.filter((item) => queueCardSyncKey(item) !== cancelKey));
    const targetSid = sessionId ?? activeIdRef.current ?? requestIdRef.current;
    forgetCancelledSteerOutline(targetSid, q);
    if (targetSid) {
      const currentList = queuedBySessionRef.current.get(targetSid) ?? [];
      const updatedList = currentList.filter((item) => queueCardSyncKey(item) !== cancelKey);
      if (updatedList.length > 0) {
        queuedBySessionRef.current.set(targetSid, updatedList);
      } else {
        queuedBySessionRef.current.delete(targetSid);
      }
      saveQueuedToStorage(queuedBySessionRef.current);
      void saveChatQueue(
        targetSid,
        updatedList.map(serializeQueuedCard) as QueuedMessageApiItem[],
        queueRevisionBySessionRef.current.get(targetSid),
      )
        .then((result) => {
          queueRevisionBySessionRef.current.set(targetSid, result.revision);
          if (result.conflict) refreshQueuedFromServer(targetSid);
        })
        .catch(() => {});
    }

    if (q.referenceLabels?.length) {
      setHashReferences((current) => mergeHashReferences(q.referenceLabels!, current));
    }
    if (q.text) {
      setInput((current) => (current.trim() ? `${q.text}\n${current}` : q.text));
    }

    if (q.images && q.images.length > 0) {
      const restoredImages: PendingAttach[] = q.images.map((img, idx) => ({
        id: `restored-${Date.now()}-${idx}-${Math.random().toString(36).slice(2, 6)}`,
        kind: 'image' as const,
        image: img,
      }));
      setPendingAttach((current) => [...current, ...restoredImages]);
    }

    setTimeout(() => {
      if (textareaRef.current) {
        textareaRef.current.focus();
        resizeComposer(textareaRef.current, 240);
      }
    }, 0);
  }

  /**
   * Steer a queued follow-up into the running turn.
   * The daemon does not cancel the in-flight model call or tool batch; the kernel
   * folds the text (plus a short course-correction note) in at the next step.
   */
  function serializeSteerSubmission(sid: string, task: () => Promise<void>): Promise<void> {
    const previous = steerSubmitChainRef.current.get(sid) ?? Promise.resolve();
    const next = previous.then(task, task);
    steerSubmitChainRef.current.set(sid, next.then(() => undefined, () => undefined));
    return next;
  }

  async function handleSteerQueuedMessage(
    q: QueuedMessage,
    opts?: { silentFailure?: boolean; urgent?: boolean },
  ): Promise<boolean> {
    if (q.kind !== 'queue') return false;
    // 与 `setQueued` 保持一致优先读 `activeIdRef.current`，避免切换会话瞬态把转向发往旧 sessionId。
    const sid = activeIdRef.current ?? sessionId ?? requestIdRef.current;
    if (sid) {
      recordUserSteer(sid);
    }
    if (!sid) {
      if (!opts?.silentFailure) pushCommandNotice(t('chat.steerFailed', { msg: 'no session' }));
      return false;
    }
    const targetSid = sid;
    // 客户端关联键：随卡片持久化，刷新后与内核回传的 client_input_ids 对账。
    const clientInputId = q.clientInputId ?? randomUUID();
    const updateTargetQueued = (
      updater: (item: QueuedMessage) => QueuedMessage,
      opts?: { localOnly?: boolean },
    ) => {
      const targetKey = queueCardSyncKey(q);
      const applyTo = (items: QueuedMessage[]) =>
        items.map((item) => (queueCardSyncKey(item) === targetKey ? updater(item) : item));
      if (opts?.localOnly) {
        // `steering` 只是 `postChatSteer` 飞行几十毫秒的本端过渡态，只改本地响应式状态，
        // 不触发 `saveChatQueue` 网络请求，彻底消除与落定后 `kind: 'steer'` 的并发 POST 乱序竞态。
        if (activeIdRef.current === targetSid || queuedRef.current.some((item) => queueCardSyncKey(item) === targetKey)) {
          const next = applyTo(queuedRef.current);
          queuedRef.current = next;
          if (targetSid) {
            if (next.length > 0) queuedBySessionRef.current.set(targetSid, [...next]);
            else queuedBySessionRef.current.delete(targetSid);
            saveQueuedToStorage(queuedBySessionRef.current);
          }
          setQueuedState(next);
          return;
        }
        const next = applyTo(queuedBySessionRef.current.get(targetSid) ?? []);
        if (next.length > 0) queuedBySessionRef.current.set(targetSid, [...next]);
        else queuedBySessionRef.current.delete(targetSid);
        saveQueuedToStorage(queuedBySessionRef.current);
        return;
      }
      // 卡片就在当前视图里时走响应式更新：新建会话的 request id 别名尚未绑定
      // session id，此刻 activeIdRef 仍为空，卡片状态不能只写进后台持久化副本。
      if (activeIdRef.current === targetSid || queuedRef.current.some((item) => queueCardSyncKey(item) === targetKey)) {
        setQueued(applyTo);
        return;
      }
      // 定向更新目标会话队列：前台/后台两态与 localStorage、后端 `/chat/queue` 三处同步。
      persistSessionQueue(targetSid, applyTo(queuedBySessionRef.current.get(targetSid) ?? []));
    };

    updateTargetQueued((item) => ({ ...item, kind: 'steering' as const, clientInputId }), {
      localOnly: true,
    });
    localUnsyncedQueueIdsRef.current.add(clientInputId);
    localUnsyncedQueueIdsRef.current.add(String(q.id));
    try {
      // Persist the intent first so a reload cannot strand a click that never
      // reached the daemon. A failed queue write still allows the POST below,
      // whose server fallback also records the steering card.
      await serializeSteerSubmission(targetSid, async () => {
        await admitChatSteer(
          targetSid,
          q.text,
          q.images,
          clientInputId,
          q.createdAt ?? Date.now(),
          q.approvalMode,
          q.contextReferences,
          q.referenceLabels,
        );
        // Admission made the server queue authoritative; never echo this card
        // back through /chat/queue from the generic unsynced reconciler.
        localUnsyncedQueueIdsRef.current.delete(clientInputId);
        localUnsyncedQueueIdsRef.current.delete(String(q.id));
        await postChatSteer(
          targetSid,
          q.text,
          q.images,
          clientInputId,
          q.createdAt ?? Date.now(),
          q.approvalMode,
          q.contextReferences,
          q.referenceLabels,
          opts?.urgent,
        );
      });
      // 成功投递后，卡片保留并更新为 'steer' 状态（展示「转向已排队 · 等待当前步骤完成」与取消按钮）！
      // 状态转换只做本地展示；服务端 /chat/steer 已原子更新队列，避免并发整表写回。
      updateTargetQueued((item) => ({ ...item, kind: 'steer' as const }), { localOnly: true });
      // Keep the pending rail row alive immediately; waiting for the next
      // detail poll made the title flash/disappear while the model was thinking.
      if (!turnOutlineRef.current.some((turn) => turn.id === clientInputId)) {
        rememberTurnOutline(
          q.text || (q.images?.length ? '[图片]' : ''),
          nextTurnNavIndex(),
          nextOutlineOrdinal(),
          clientInputId,
          targetSid,
        );
      }
      // 服务端已把转向收进运行中的回合 —— 这是「会话仍在干活」的权威证据，
      // 立即点亮运行态，避免上一轮终态把按钮误切回发送箭头。
      armRunningForSession(targetSid);
      return true;
    } catch (error) {
      // A reload/network abort may leave the server-owned `steering` record
      // intact. Never overwrite it with a stale whole-list write here; the
      // daemon already demotes genuine rejections and broadcasts the new queue.
      updateTargetQueued(
        (item) => (item.kind === 'steering' ? { ...item, kind: 'queue' as const } : item),
        { localOnly: true },
      );
      forgetCancelledSteerOutline(targetSid, { ...q, clientInputId });
      if (!opts?.silentFailure) {
        pushCommandNotice(t('chat.steerFailed', { msg: error instanceof Error ? error.message : String(error) }));
      }
      return false;
    } finally {
      localUnsyncedQueueIdsRef.current.delete(clientInputId);
      localUnsyncedQueueIdsRef.current.delete(String(q.id));
    }
  }

  /**
   * 停止运行中的回合：WebUI「停止」按钮与排队卡「立即发送」共用的唯一停止通道。
   *
   * 别名策略见 `runningTurnStopAliases`：本端回合被 /chat admit（202 已受理）之后 requestIdRef
   * 即被清空，会话 id 才是长期有效的停止别名，只认 request id 会让停止被整体跳过。
   * 后端 /chat/stop 经由 stop_and_wait 同步等待上一回合完全退出注册表，await 返回即代表槽位已释放，
   * 调用方可以 0 延迟发起新的投递（绝不 409 抢跑）。
   */
  async function stopRunningTurnWithStatus(
    currentSid: string | null,
    requestAlias: string | null,
  ): Promise<StopTurnOutcome> {
    const stopPromises = runningTurnStopAliases({
      requestAlias,
      sessionId: currentSid,
    }).map((alias) =>
      stopChat(alias).then(
        (result) => classifyStopAliasOutcome({ ok: true, result }),
        (error) => classifyStopAliasOutcome({ ok: false, error }),
      ),
    );
    if (stopPromises.length === 0) {
      return { stopped: true, stillRunning: false };
    }
    const outcomes = await Promise.all(stopPromises);
    return summarizeStopAliasOutcomes(outcomes);
  }

  async function stopRunningTurn(currentSid: string | null, requestAlias: string | null): Promise<boolean> {
    return (await stopRunningTurnWithStatus(currentSid, requestAlias)).stopped;
  }

  /**
   * 队列卡片的唯一投递出口：出队（内存 / localStorage / 后端三处同步）后立刻作为新回合发出。
   * 卡片随消息真正成为正文而自然销毁——drain 自动发送与「立即发送」共用此通道。
   */
  async function dispatchQueuedCard(item: QueuedMessage) {
    const itemKey = queueCardSyncKey(item);
    // 以 ref 为准做去重：两个投递入口可能在同一批渲染里竞争同一张卡片。
    if (!queuedRef.current.some((entry) => queueCardSyncKey(entry) === itemKey)) return;
    const sid = activeIdRef.current ?? sessionId;
    // Stable identity: claim key == eventual prompt id. Legacy cards fall back
    // to their local id so two tabs still share one key.
    const claimId = item.clientInputId ?? String(item.id);
    setQueued((current) => current.filter((entry) => queueCardSyncKey(entry) !== itemKey));

    if (sid) {
      let claimed: boolean | null;
      try {
        claimed = await claimChatQueue(
          sid,
          claimId,
          serializeQueuedCard({ ...item, clientInputId: claimId }) as QueuedMessageApiItem,
        );
      } catch {
        claimed = null;
      }
      if (claimed === false) {
        // Another tab already owns this card; drop the stale local copy.
        setQueued((current) => current.filter((entry) => queueCardSyncKey(entry) !== itemKey));
        return;
      }
      if (claimed === null) {
        // Transport error: restore and pause the drain rather than risk a
        // duplicate delivery on the next pass.
        blockQueueDrainRef.current = true;
        setQueued((current) => (
          current.some((entry) => queueCardSyncKey(entry) === itemKey) ? current : [item, ...current]
        ));
        return;
      }
    }

    if (sid && activeIdRef.current !== sid) {
      await releaseChatQueue(sid, claimId, serializeQueuedCard(item) as QueuedMessageApiItem);
      updateQueuedForSession(sid, (items) => items.some((entry) => queueCardSyncKey(entry) === itemKey) ? items : [item, ...items]);
      return;
    }
    const opts = {
      ...(item.forceSend
        ? { alreadyOnCanvas: true, preserveCanvasOnBusy: true as const }
        : {}),
      jumpToBottom: false as const,
      requestId: claimId,
      contextReferences: item.contextReferences,
    };
    const outcome = await deliver(
      item.text,
      item.images ?? [],
      item.approvalMode ?? modeState.confirmedMode,
      undefined,
      undefined,
      opts,
    );
    if (outcome === 'ok') return;
    // `deliver` already requeues a 409 card; only restore when no copy exists.
    if (queuedRef.current.some((entry) => queueCardSyncKey(entry) === claimId)) return;
    if (sid) {
      await releaseChatQueue(
        sid,
        claimId,
        serializeQueuedCard({
          ...item,
          kind: 'queue',
          forceSend: true,
          clientInputId: claimId,
        }) as QueuedMessageApiItem,
      );
    }
    blockQueueDrainRef.current = true;
    setQueued((current) => (
      current.some((entry) => queueCardSyncKey(entry) === claimId)
        ? current
        : [{ ...item, kind: 'queue', forceSend: true, clientInputId: claimId }, ...current]
    ));
  }

  /** 立即发送：点击当下就把卡片画成用户气泡，不等停止和投递的网络往返。 */
  function paintSendNowUserBubble(
    text: string,
    images: ImageData[],
    isSteer = false,
    requestId?: string,
  ) {
    const clean = visibleUserText(text).trim();
    // Identity is authoritative for send-now. A repeated identical message is a
    // real second prompt; only the SAME request id means "already painted".
    if (requestId) {
      if (messagesRef.current.some((m) => m.role === 'user' && (
        m.id === requestId || m.clientInputId === requestId
      ))) {
        return;
      }
    } else {
      // Legacy/text fallback: there is no identity to compare.
      if (clean && messagesRef.current.some((m) => (
        m.role === 'user'
        && m.parts.some((p) => p.kind === 'text' && userTextsMatch(p.text || '', clean))
      ))) {
        return;
      }
      if (!clean && images.length > 0 && messagesRef.current.some((m) => (
        m.role === 'user' && sameImageSet(m.images, images)
      ))) {
        return;
      }
    }
    const now = serverNowMs();
    const turnIndex = nextTurnNavIndex();
    rememberTurnOutline(clean || (images.length > 0 ? '[图片]' : ''), turnIndex, nextOutlineOrdinal(), requestId);
    const cur = messagesRef.current;
    const tail = cur[cur.length - 1];
    const base =
      tail && tail.role === 'assistant' && (!tail.parts || tail.parts.length === 0)
        ? cur.slice(0, -1)
        : cur;
    const next: Message[] = [
      ...base,
      {
        role: 'user',
        parts: [{ kind: 'text', text: clean }],
        images: images.length ? images : undefined,
        ts: now,
        isSteer: isSteer || isSteerUserMessage({ content: text }) ? true : undefined,
        // Mint the persisted identity BEFORE painting. The stop/disk reconcile can
        // run before the POST returns; without this id the optimistic row looks
        // like a duplicate of the previous same-text prompt and gets removed.
        ...(requestId ? { id: requestId, clientInputId: requestId } : {}),
      },
    ];
    setMessages({ type: 'replace', rows: next });
    const normalizedNext = messagesRef.current;
    const sid = activeIdRef.current ?? sessionId;
    if (sid) {
      // 折叠渲染时窗口只是片段：补回缓存里更早的历史，不能把全量缓存截断成窗口。
      messageCacheRef.current.set(sid, unionOlderHistory(normalizedNext, messageCacheRef.current.get(sid)));
    }
    timelineFollow.jump();
  }

  /** 只有转向卡才需要按折叠身份回收；普通排队卡不参与转向回收。 */
  function isSteerCardLike(item: { kind?: string; text?: string }): boolean {
    return item.kind === 'steer'
      || item.kind === 'steering'
      || (!!item.text && isSteerUserMessage({ content: item.text }));
  }

  /** 这张待发/转向卡是否已经被内核并入本轮（画布气泡、会话大纲或内核回执账本命中）。 */
  function queuedCardOnCanvas(
    messages: Message[],
    item: QueuedMessage,
    sid: string | null = activeIdRef.current ?? sessionId ?? null,
  ): boolean {
    const cid = item.clientInputId;
    if (cid) {
      const outline = (sid ? turnOutlineBySessionRef.current.get(sid) : undefined) ?? turnOutlineRef.current;
      if (queueCardPresentInOutline(outline, cid)) return true;
    }
    return queueCardAlreadyOnCanvas(messages, item);
  }

  /** 当权威转录与大纲水合完成后，淘汰本地队列中实际已落盘/已并入的陈旧卡片。 */
  function pruneDeliveredQueuedCards(sid: string, messages: Message[]) {
    if (!sid) return;
    const isCurrentView = activeIdRef.current === sid;
    const currentList = isCurrentView ? queuedRef.current : (queuedBySessionRef.current.get(sid) ?? []);
    if (currentList.length === 0) return;
    const filtered = currentList.filter(
      (item) => !queuedCardOnCanvas(messages, item, sid) && !steerCardAlreadyFolded(item, sid, messages),
    );
    if (filtered.length !== currentList.length) {
      updateQueuedForSession(sid, () => filtered);
    }
  }

  function steerCardAlreadyFolded(
    q: QueuedMessage,
    sid: string | null,
    known: Message[] = messagesRef.current,
  ): boolean {
    if (!isSteerCardLike(q)) return false;
    const folded = sid ? (foldedSteersBySessionRef.current.get(sid) ?? []) : [];
    const onCanvas = queueCardAlreadyOnCanvas(known, q);
    const alreadyFolded = folded.some((entry) =>
      q.clientInputId
        ? entry.clientInputId === q.clientInputId
        : entry.text.trim() === q.text.trim(),
    );
    if (onCanvas || alreadyFolded) return true;
    // TUI-originated steers may reach the web queue without the web client id;
    // if a persisted steer bubble already carries the same visible text, never
    // resurrect a duplicate steer card at the tail on refresh.
    return known.some((m) => {
      if (m.role !== 'user' || m.isSteer !== true) return false;
      const rowText = (m.parts ?? [])
        .map((part) => (part.kind === 'text' ? part.text || '' : ''))
        .join('');
      return userTextsMatch(visibleUserText(rowText), visibleUserText(q.text));
    });
  }

  /** 只回收卡片（内存 / localStorage / 后端三处），不碰输入框。 */
  function retireQueuedCard(q: QueuedMessage, sid: string | null) {
    const key = queueCardSyncKey(q);
    if (queuedRef.current.some((item) => queueCardSyncKey(item) === key)) {
      setQueued((items) => items.filter((item) => queueCardSyncKey(item) !== key));
    } else if (sid) {
      updateQueuedForSession(sid, (items) => items.filter((item) => queueCardSyncKey(item) !== key));
    }
  }

  /** 等待正在投递的转向卡落定（steering → steer / queue），返回最新卡片。 */
  async function waitForSteerCardSettled(
    cardKey: string,
    timeoutMs = 8000,
  ): Promise<QueuedMessage | null> {
    const deadline = Date.now() + timeoutMs;
    for (;;) {
      const current = queuedRef.current.find((item) => queueCardSyncKey(item) === cardKey) ?? null;
      if (!current) return null;
      if (current.kind !== 'steering' || Date.now() >= deadline) return current;
      await new Promise((resolve) => window.setTimeout(resolve, 80));
    }
  }

  /**
   * 立即发送 = 卡片立刻变成用户气泡，停掉当前回合，再把这条消息作为新回合发出。
   * 右下角「已停止」通知仍被抑制。槽位一时没松开就短重试；气泡不再等到刷新才出现。
   */
  async function handleSendImmediately(q: QueuedMessage) {
    const viewSid = activeIdRef.current ?? sessionId ?? null;
    const currentSid = viewSid;
    const isSteerCard =
      q.kind === 'steer' || q.kind === 'steering' || isSteerUserMessage({ content: q.text });
    // Capture this BEFORE we set busy below: a running turn means the user is
    // changing direction (keep the continuous timer); an already-stopped turn
    // means the previous task completed (start a fresh clock).
    const wasRunning =
      busyRef.current ||
      (!!currentSid && (
        localTurnSessionsRef.current.has(currentSid) ||
        backgroundRunningSessionsRef.current.has(currentSid)
      ));

    // The queue drain may already have delivered this card as the next turn while
    // the stale card stayed visible (or came back from the server queue). Do not
    // stop the running turn and send the SAME text a second time. A matching user
    // row created AFTER the card was queued is the proof.
    if (!isSteerCard && !q.forceSend) {
      const latestUser = [...messagesRef.current].reverse().find((m) => m.role === 'user');
      const latestText = latestUser?.parts
        ?.filter((part) => part.kind === 'text')
        .map((part) => part.text || '')
        .join('') ?? '';
      if (queueCardAlreadyDelivered({
        running: wasRunning,
        latestUserTs: latestUser?.ts,
        cardCreatedAt: q.createdAt,
        sameIdentity: !!q.clientInputId && latestUser?.id === q.clientInputId,
        sameText: !q.clientInputId && userTextsMatch(visibleUserText(latestText), visibleUserText(q.text)),
      })) {
        setQueued((items) => items.filter((item) => queueCardSyncKey(item) !== queueCardSyncKey(q)));
        if (!currentSid) return;
        updateQueuedForSession(currentSid, (items) => items.filter((item) => queueCardSyncKey(item) !== queueCardSyncKey(q)));
        return;
      }
    }

    // 「立即发送」对转向卡的服务端裁决（唯一决策点）：
    // - folded：已经并入正文 → 只回收卡片，绝不重复投递；
    // - queue：还没投递过 → 先问 /chat/steer，服务端受理就并入当前回合；
    //   只有它明确拒绝（没有可转向的回合）才回退「停止 + 新回合投递」；
    // - steer / steering：内核缓冲区里已经排着这条转向。send-now 的语义是
    //   「别等下一步，现在发」，因此必须先撤销那条排队转向，否则同一条指令
    //   会执行两次（转向一次 + 新回合一次）。
    if (isSteerCard) {
      let effectiveKind = q.kind;
      if (effectiveKind === 'steering') {
        const settled = await waitForSteerCardSettled(queueCardSyncKey(q));
        if (!settled) return; // 卡片已被消费 / 撤掉
        effectiveKind = settled.kind;
      }
      const action = resolveSendNowSteerAction({
        kind: effectiveKind,
        folded: steerCardAlreadyFolded(q, currentSid),
      });
      if (action === 'retire') {
        retireQueuedCard(q, currentSid);
        return;
      }
    }

    // 优先尝试运行中「紧急转向」（UrgentSteer）：不调用 /chat/stop 杀回合，也不掐断 Compat API 连接；
    // 内核就地取消当前生成、无感提升未满 20s 的前台命令并逐字保留上下文直接注入。
    if (currentSid && wasRunning) {
      const urgentSteered = await handleSteerQueuedMessage(
        { ...q, kind: 'queue' },
        { silentFailure: true, urgent: true },
      );
      if (urgentSteered) return;
      if (isSteerCard && steerCardAlreadyFolded(q, currentSid)) {
        retireQueuedCard(q, currentSid);
        return;
      }
    }

    if (isSteerCard) {
      const sid = sessionId ?? activeIdRef.current ?? requestIdRef.current;
      if (sid) {
        await cancelChatSteer(
          sid,
          q.clientInputId ? undefined : q.text,
          q.clientInputId,
        ).catch(() => undefined);
      }
      // 撤销与内核 fold 可能赛跑：若这条转向在这期间已经并入正文，只回收卡片。
      if (steerCardAlreadyFolded(q, currentSid)) {
        retireQueuedCard(q, currentSid);
        return;
      }
    }

    // Claim the card BEFORE stopping the running turn. If another tab already
    // owns it, this tab must not stop the turn or send a duplicate.
    const claimId = q.clientInputId ?? String(q.id);
    if (currentSid) {
      let claimed: boolean;
      try {
        claimed = await claimChatQueue(
          currentSid,
          claimId,
          serializeQueuedCard({ ...q, clientInputId: claimId }) as QueuedMessageApiItem,
        );
      } catch {
        // Transport error: keep the card and the running turn untouched.
        return;
      }
      if (!claimed) {
        if (queuedRef.current.some((item) => queueCardSyncKey(item) === queueCardSyncKey(q))) {
          setQueued((items) => items.filter((item) => queueCardSyncKey(item) !== queueCardSyncKey(q)));
        } else {
          updateQueuedForSession(currentSid, (items) => items.filter((item) => queueCardSyncKey(item) !== queueCardSyncKey(q)));
        }
        return;
      }
    }

    if (currentSid && activeIdRef.current !== currentSid) {
      await releaseChatQueue(currentSid, claimId, serializeQueuedCard(q) as QueuedMessageApiItem).catch(() => {});
      updateQueuedForSession(currentSid, (items) => items.some((item) => queueCardSyncKey(item) === queueCardSyncKey(q)) ? items : [q, ...items]);
      return;
    }
    const targetIds = [currentSid, sessionId, activeIdRef.current, requestIdRef.current].filter(Boolean) as string[];
    for (const sid of targetIds) {
      clearManualStopGuard(sid);
      recordUserManualStop(sid);
      recordUserSteer(sid);
    }

    if (queuedRef.current.some((item) => queueCardSyncKey(item) === queueCardSyncKey(q))) {
      setQueued((items) => items.filter((item) => queueCardSyncKey(item) !== queueCardSyncKey(q)));
    } else if (currentSid) {
      updateQueuedForSession(currentSid, (items) => items.filter((item) => queueCardSyncKey(item) !== queueCardSyncKey(q)));
    }

    // 1. 「立即发送」会把当前 turn 换掉。标记必须绑定旧 operation id：
    // 新 daemon 的 done/stopped 都带 operation_id，只有旧回合的终态能被吞掉；
    // 新回合的终态即使在同一 session 也会因 operation_id 不同而正常收尾。
    if (viewSid) {
      const knownOperationId = currentOperationBySessionRef.current.get(viewSid);
      const supportsTerminalOperationId =
        !!knownOperationId || serverCapsRef.current.includes('terminal_operation_id');
      const displacedOperationId = supportsTerminalOperationId
        ? (knownOperationId ?? requestIdRef.current ?? undefined)
        : undefined;
      const mark = {
        sessionId: viewSid,
        expiresAt:
          Date.now() +
          (displacedOperationId
            ? DISPLACED_TERMINAL_MARK_TTL_MS
            : PROGRAMMATIC_STOP_MARK_TTL_MS),
        ...(displacedOperationId ? { operationId: displacedOperationId } : {}),
      };
      programmaticStopMarkRef.current = mark;
      persistProgrammaticStopMark(mark);
    } else {
      programmaticStopMarkRef.current = null;
      persistProgrammaticStopMark(null);
    }

    const sendNowEpoch = beginSendNowHandover(currentSid);

    // 2. 关键：立即发送时保持/确立全局运行中（busy）状态，发送按钮立即呈现红色可停止方块。
    //    回合仍在跑 = 中途改变方向，保留连续工作计时器；
    //    回合已经 stop = 上一任务完成，新回合从此刻重新计时。
    setBusyAndClock(true, wasRunning ? undefined : serverNowMs());
    busyRef.current = true;
    if (currentSid) {
      localTurnSessionsRef.current.add(currentSid);
      onTurnRunningChange?.(currentSid, true);
    }

    // 3. 内核排队的转向已在上面按 identity 撤销（见 steer 分支）。
    //    这里不再用纯文本二次撤销：文本匹配可能误删同样内容的另一条转向。

    // A standalone new turn carries the user's plain text. The steer envelope
    // is a mid-turn instruction marker; it must not be replayed as a new turn.
    const text = q.text;
    const images = q.images ?? [];
    const mode = q.approvalMode ?? modeState.confirmedMode;

    // 4. 0ms 瞬间在画布绘制新用户气泡（带上 isSteer 标记，确保计时器向后穿透继承）。
    //    在落笔前先冲刷未上屏的文本缓冲并断开旧回合的观察流，防止 `stopRunningTurn`
    //    等待期间旧回合的残余尾流写到新用户气泡上方或下方。
    flushPendingText();
    cancelTurnTelemetry(currentSid);
    if (currentSid) {
      sessionWatchersRef.current.get(currentSid)?.abort();
      sessionWatchersRef.current.delete(currentSid);
    }
    const requestId = claimId;
    paintSendNowUserBubble(text, images, isSteerCard, requestId);

    let deliveredNewTurn = false;
    try {
      // 5. 停掉旧回合（回退路径），并确保旧回合的挂起工具/代码块在当前画布上干净收尾
      const firstReleased = await stopRunningTurn(currentSid, requestIdRef.current);
      if (!isSendNowEpochAlive(currentSid, sendNowEpoch)) return;
      closeOpenArtifactFence();
      finalizePendingToolsOnCanvas();
      // 旧回合已被停止并由新回合接管：同步撤掉挂在旧 request_id 上的提问与审批弹窗，
      // 防止失去后台路由的弹窗残留死锁，并让等待暂停中的连续计时器恢复计时。
      setUserInputReq(null);
      onPermissionResolved?.(null);

      // 6. 投递新回合（仅在 stopRunningTurn 明确释放后才发送 POST /chat）
      for (let attempt = 0; attempt < 5; attempt++) {
        if (!isSendNowEpochAlive(currentSid, sendNowEpoch)) return;
        const released = attempt === 0
          ? firstReleased
          : await stopRunningTurn(currentSid, requestIdRef.current);
        if (!isSendNowEpochAlive(currentSid, sendNowEpoch)) return;
        if (!released) {
          if (attempt < 4) {
            await new Promise((resolve) => window.setTimeout(resolve, 250));
          }
          continue;
        }
        const outcome = await deliver(text, images, mode, undefined, undefined, {
          alreadyOnCanvas: true,
          preserveCanvasOnBusy: true,
          requestId,
          contextReferences: q.contextReferences,
        });
        if (outcome === 'ok') {
          deliveredNewTurn = true;
          setBusyAndClock(true);
          busyRef.current = true;
          return;
        }
        if (outcome === 'error') {
          return;
        }
        await new Promise((resolve) => window.setTimeout(resolve, 200));
      }
      if (!isSendNowEpochAlive(currentSid, sendNowEpoch)) return;
      // 多次重试仍未获得槽位时，撤回尚未被服务端受理的乐观用户气泡，避免页面残留幽灵气泡。
      setMessages({
        type: 'removeWhere',
        predicate: (row) =>
          row.role === 'user' && (row.id === requestId || row.clientInputId === requestId),
      });
      if (currentSid) {
        cacheActiveCanvasPreservingOlder(currentSid);
      }
      const card: QueuedMessage = { ...q, kind: 'queue', forceSend: true, clientInputId: requestId };
      if (currentSid) {
        await releaseChatQueue(
          currentSid,
          requestId,
          serializeQueuedCard(card) as QueuedMessageApiItem,
        );
      }
      // 复位 blockQueueDrainRef：一旦仍在收尾的旧回合最终结束，允许 drain 立即自动发出该 forceSend 卡，绝不死锁。
      blockQueueDrainRef.current = false;
      setQueued((current) => (
        current.some((entry) => queueCardSyncKey(entry) === requestId)
          ? current
          : [...current, card]
      ));
    } finally {
      endSendNowHandover(currentSid);
      if (currentSid && isSendNowEpochAlive(currentSid, sendNowEpoch)) {
        if (!deliveredNewTurn) {
          // 未能成功启动新回合（例如 5 次 409 后退回 forceSend 卡，而最后一次等待窗口内旧回合已结束）：
          // 立即复核运行态，若服务端已空闲则立刻复位 busy 并唤醒自动 drain。
          scheduleTrailingHandoverIdleVerify(currentSid, 0);
        } else if (suppressedIdleBySessionRef.current.has(currentSid)) {
          // 交接期间曾压住过一次权威 idle：安排一次尾随复核，防止新回合首帧前异常秒退导致按钮常亮。
          scheduleTrailingHandoverIdleVerify(currentSid, 250);
        }
      }
    }
  }

  function handleBubbleDraftChange(
    sourceIndex: number,
    text: string,
    images: ImageData[],
    selectedModel?: string,
  ) {
    if (
      bubbleEditDraft &&
      bubbleEditDraft.sourceIndex === sourceIndex &&
      bubbleEditDraft.text === text &&
      bubbleEditDraft.selectedModel === selectedModel &&
      (bubbleEditDraft.images?.length ?? 0) === (images?.length ?? 0)
    ) {
      return;
    }
    const draft: BubbleEditDraft = {
      sourceIndex,
      text,
      images,
      selectedModel,
    };
    setBubbleEditDraft(draft);
    const sid = activeIdRef.current || sessionId || activeSession?.id;
    if (sid) {
      saveBubbleEditDraft(sid, draft);
    }
  }

  /** A mutation whose target was drained by compaction: say so instead of a raw 404. */
  function mutationTargetCompacted(error: unknown): boolean {
    const message = error instanceof Error ? error.message : String(error);
    // 只认**明确的压缩/已不存在的语义**，绝不再把普通的未找到当成“已被压缩”。
    return /compacted|drained|out of context|已被压缩/i.test(message) && !/not found|未找到/i.test(message);
  }

  /**
   * Edit/rewind removes every message after the edited prompt. Queued cards and
   * un-folded steers are future context too: drop them from memory, localStorage
   * and the daemon queue so a later drain cannot resurrect a removed branch.
   */
  /** A destructive rewind (edit+truncate / rollback / delete) invalidates every
   *  local projection that can contain the removed future branch. The server\n   *  transcript is already correct (cold start proves it); never re-commit the
   *  pre-rewind canvas under the new revision, because that marks the stale
   *  cache as authoritative and makes `session_mutated` skip the disk sync. */
  function invalidateRewindClientState(sid: string, hash?: string) {
    messageCacheRef.current.delete(sid);
    turnOutlineBySessionRef.current.delete(sid);
    historyOffsetBySessionRef.current.delete(sid);
    historyTotalBySessionRef.current.delete(sid);
    hasOlderBySessionRef.current.delete(sid);
    cacheRevisionBySessionRef.current.delete(sid);
    clearStreamCursor(sid);
    pendingSteersBySessionRef.current.delete(sid);
    foldedSteersBySessionRef.current.delete(sid);
    deferredSteersBySessionRef.current.delete(sid);
    setStoredSteers(sid, []);
    if (activeIdRef.current === sid) {
      turnOutlineRef.current = [];
      setTurnOutline([]);
      setPendingSteers([]);
      setQueued([]);
    }
    if (hash) void deleteSessionCache(hash, sid);
  }

  function clearFutureInputsAfterRewrite(sid: string) {
    const queuedForSession = queuedBySessionRef.current.get(sid) ?? [];
    if (
      queuedForSession.length > 0 ||
      (activeIdRef.current === sid && queuedRef.current.length > 0)
    ) {
      persistSessionQueue(sid, []);
      if (activeIdRef.current === sid) setQueued([]);
    }
    pendingSteersBySessionRef.current.delete(sid);
    foldedSteersBySessionRef.current.delete(sid);
    deferredSteersBySessionRef.current.delete(sid);
    setStoredSteers(sid, []);
    if (activeIdRef.current === sid) setPendingSteers([]);
  }

  async function handleSaveRewrite(
    sourceIndex: number,
    newText: string,
    newImages: ImageData[],
    messageId?: string,
  ) {
    if (busyRef.current) {
      showToast(t('cmd.session.busy'), 'error');
      return;
    }
    const sid = activeIdRef.current || sessionId || activeSession?.id;
    const effectiveHash =
      projectHashBySessionRef.current.get(sid || '') ||
      viewedProjectHashRef.current ||
      activeSession?.project_hash ||
      '';
    if (!sid || !effectiveHash) return;

    const targetMsg = messagesRef.current.find((m) =>
      messageId
        ? m.role === 'user' && (m.id === messageId || m.clientInputId === messageId)
        : m.sourceIndex === sourceIndex,
    );
    const targetIndex = targetMsg?.sourceIndex ?? sourceIndex;
    const expectedText = targetMsg ? messageText(targetMsg) : undefined;

    setConfirmModal({
      open: true,
      title: t('confirm.rewriteTitle'),
      body: t('confirm.rewriteDesc'),
      danger: false,
      confirmLabel: t('confirm.confirmBtn'),
      cancelLabel: t('common.cancel'),
      onConfirm: async () => {
        // 若刚点击过「停止」，先等待后端停止彻底落盘再发改写请求，避免早停与改写竞态。
        const pendingStop = stopInFlightPromiseRef.current.get(sid);
        if (pendingStop) {
          await pendingStop.catch(() => {});
        }
        try {
          await patchSessionMessage(effectiveHash, sid, targetIndex, {
            text: newText,
            images: newImages,
            expected_text: expectedText,
            expected_message_id: targetMsg?.id ?? messageId,
            expected_role: 'user',
            // Edit = rewrite: the edited prompt becomes the tail of the model
            // context; every later message is removed by the daemon atomically.
            truncate_after: true,
          });
          // 乐观更新：画布与内存缓存同步截断到被编辑的提问（含）。
          const targetMatches = (m: Message): boolean =>
            targetMsg?.id
              ? m.id === targetMsg.id || m.clientInputId === targetMsg.id
              : m.sourceIndex === targetIndex;
          setMessages({
            type: 'replace_match',
            match: targetMatches,
            update: (row) => ({
              ...row,
              parts: [{ kind: 'text', text: newText }],
              images: newImages.length ? newImages : undefined,
            }),
          });
          setMessages({ type: 'truncate_match', match: targetMatches, inclusive: true });
          // Outline converges by identity: keep the edited turn and everything
          // before it, refresh its label, drop every later anchor.
          const editedLabel = compactTurnNavText(
            stripSteerEnvelopeForDisplay(stripInjectedRemindersForDisplay(newText)),
          );
          const baseOutline =
            turnOutlineRef.current.length > 0
              ? turnOutlineRef.current
              : (turnOutlineBySessionRef.current.get(sid) ?? []);
          const nextOutline = baseOutline
            .filter((turn) => turn.index <= sourceIndex)
            .map((turn) =>
              turn.index === sourceIndex || (targetMsg?.id && turn.id === targetMsg.id)
                ? { ...turn, label: editedLabel }
                : turn,
            );
          // The server transcript is the only truth after a rewind. Drop the
          // stale L1/L2 cache and revision gate so the `session_mutated` event
          // still performs the cold-start disk sync (the异地冷启动 path).
          invalidateRewindClientState(sid, effectiveHash);
          turnOutlineRef.current = nextOutline;
          turnOutlineBySessionRef.current.set(sid, nextOutline);
          setTurnOutline(nextOutline);
          clearFutureInputsAfterRewrite(sid);
          setEditingSourceIndex(null);
          setBubbleEditDraft(null);
          clearBubbleEditDraft(sid);
        } catch (e) {
          showToast(
            mutationTargetCompacted(e)
              ? t('chat.messageCompacted')
              : t('common.error') + ': ' + (e instanceof Error ? e.message : String(e)),
            'error',
          );
        }
      },
    });
  }

  function handleRollbackSubmit(
    sourceIndex: number,
    newText: string,
    newImages: ImageData[],
    tempModel?: string,
    messageId?: string,
  ) {
    if (busyRef.current) {
      showToast(t('cmd.session.busy'), 'error');
      return;
    }
    const sid = activeIdRef.current || sessionId || activeSession?.id;
    const effectiveHash =
      projectHashBySessionRef.current.get(sid || '') ||
      viewedProjectHashRef.current ||
      activeSession?.project_hash ||
      'default';
    if (!sid) return;

    const targetMsg = messagesRef.current.find((m) =>
      messageId
        ? m.role === 'user' && (m.id === messageId || m.clientInputId === messageId)
        : m.sourceIndex === sourceIndex,
    );
    const targetIndex = targetMsg?.sourceIndex ?? sourceIndex;
    const expectedText = targetMsg ? messageText(targetMsg) : undefined;

    setConfirmModal({
      open: true,
      title: t('confirm.rollbackTitle'),
      body: t('confirm.rollbackDesc'),
      danger: true,
      confirmLabel: t('confirm.confirmBtn'),
      cancelLabel: t('common.cancel'),
      onConfirm: async () => {
        // 若用户在发消息 2–3s 后点击「停止」并紧接着编辑提交，先等待后端 stop 完成释放与落盘，
        // 避免 truncate 与正在收尾的旧回合并发交错。
        const pendingStop = stopInFlightPromiseRef.current.get(sid);
        if (pendingStop) {
          await pendingStop.catch(() => {});
        }
        try {
          const result = await truncateSession(effectiveHash, sid, {
            target_index: targetIndex,
            target_message_id: targetMsg?.id ?? messageId,
            expected_text: expectedText,
            expected_role: 'user',
            inclusive: false,
          });
          if (result.notFound) {
            showToast(t('chat.messageCompacted'), 'error');
            return;
          }
        } catch (e) {
          showToast(
            mutationTargetCompacted(e)
              ? t('chat.messageCompacted')
              : t('common.error') + ': ' + (e instanceof Error ? e.message : String(e)),
            'error',
          );
          return;
        }
        // 回溯删掉了后续 agent 消息：清单回退到这些动作发生之前（不是全清）。
        resyncTodosAfterMutation(sid);
        clearFutureInputsAfterRewrite(sid);
        clearStreamCursor(sid);
        // 每次回溯重发必须铸造全新 `requestId`，绝不复用已被 `truncate(inclusive=false)` 删掉的旧 id：
        // 1. 避免后端 `display.jsonl` 的 `admitted_prompt_ids` 幂等去重把新提问吞掉；
        // 2. 让前端对账明确区分被删旧行与新重发提问，防止 `SessionMutated` 拉盘抹掉用户气泡。
        const nextRequestId = randomUUID();
        // 乐观截断：画布与内存缓存同步截断！
        const targetMatches = (m: Message): boolean =>
          targetMsg?.id
            ? m.id === targetMsg.id || m.clientInputId === targetMsg.id
            : m.sourceIndex === targetIndex;
        // 原地改写该提问正文并赋予全新身份（inclusive: true），绝不将首问截断成空数组 [] 导致落地页闪烁！
        setMessages({
          type: 'replace_match',
          match: targetMatches,
          update: (row) => ({
            ...row,
            id: nextRequestId,
            clientInputId: nextRequestId,
            parts: [{ kind: 'text', text: newText }],
            images: newImages.length ? newImages : undefined,
          }),
        });
        const newTargetMatches = (m: Message): boolean =>
          m.id === nextRequestId || m.clientInputId === nextRequestId || m.sourceIndex === targetIndex;
        setMessages({ type: 'truncate_match', match: newTargetMatches, inclusive: true });
        const editedLabel = compactTurnNavText(
          stripSteerEnvelopeForDisplay(stripInjectedRemindersForDisplay(newText)),
        );
        const baseOutline = turnOutlineRef.current.length > 0
          ? turnOutlineRef.current
          : (turnOutlineBySessionRef.current.get(sid) ?? []);
        const filteredTurns = baseOutline
          .filter((t) => t.index <= sourceIndex)
          .map((t) =>
            t.index === sourceIndex || (targetMsg?.id && t.id === targetMsg.id)
              ? { ...t, id: nextRequestId, label: editedLabel }
              : t,
          );
        // The rollback is destructive: never re-commit the pre-rollback canvas
        // under the new revision. A cold reader is correct; force this tab to
        // reconcile with disk instead of marking the stale cache authoritative.
        invalidateRewindClientState(sid, effectiveHash);
        turnOutlineRef.current = filteredTurns;
        turnOutlineBySessionRef.current.set(sid, filteredTurns);
        setTurnOutline(filteredTurns);
        setEditingSourceIndex(null);
        setBubbleEditDraft(null);
        clearBubbleEditDraft(sid);
        // 提问已在画布上就绪，直接向后端发送新一轮（携带全新身份 `nextRequestId`）
        window.setTimeout(() => {
          void deliver(newText, newImages, modeState.confirmedMode, undefined, tempModel, {
            alreadyOnCanvas: true,
            requestId: nextRequestId,
          });
        }, 50);
      },
    });
  }

  function handleDeleteUserMessage(sourceIndex: number, expectedText?: string, messageId?: string) {
    if (busyRef.current) {
      showToast(t('cmd.session.busy'), 'error');
      return;
    }
    const sid = activeIdRef.current || sessionId || activeSession?.id;
    const effectiveHash =
      projectHashBySessionRef.current.get(sid || '') ||
      viewedProjectHashRef.current ||
      activeSession?.project_hash ||
      '';
    if (!sid || !effectiveHash) return;

    const targetMsg = messagesRef.current.find((m) =>
      messageId
        ? m.role === 'user' && (m.id === messageId || m.clientInputId === messageId)
        : m.sourceIndex === sourceIndex,
    );
    const targetIndex = targetMsg?.sourceIndex ?? sourceIndex;
    const expected = expectedText || (targetMsg ? messageText(targetMsg) : undefined);

    setConfirmModal({
      open: true,
      title: t('confirm.deleteTurnTitle'),
      body: t('confirm.deleteTurnDesc'),
      danger: true,
      confirmLabel: t('confirm.confirmBtn'),
      cancelLabel: t('common.cancel'),
      onConfirm: async () => {
        const pendingStop = stopInFlightPromiseRef.current.get(sid);
        if (pendingStop) {
          await pendingStop.catch(() => {});
        }
        let missing = false;
        try {
          // Deleting a USER message is branch deletion: the prompt and every
          // later turn are removed. Use the same truncate path as edit/rollback
          // so snapshot, display, input log, partial and client cache converge.
          const result = await truncateSession(effectiveHash, sid, {
            target_index: targetIndex,
            target_message_id: targetMsg?.id ?? messageId,
            expected_text: expected,
            expected_role: 'user',
            inclusive: false,
          });
          missing = result.notFound === true;
          if (!missing) {
            resyncTodosAfterMutation(sid);
          }
        } catch (err) {
          missing = mutationTargetCompacted(err);
          console.warn('[Chat] Failed to delete session turn on backend:', err);
        }
        if (missing) {
          showToast(t('chat.messageCompacted'), 'error');
          return;
        }
        const targetMatches = (m: Message): boolean =>
          messageId
            ? m.id === messageId || m.clientInputId === messageId
            : m.sourceIndex === targetIndex;
        const targetDisplayIndex = targetMsg?.sourceIndex ?? sourceIndex;
        setMessages({ type: 'truncate_match', match: targetMatches, inclusive: false });
        const baseOutline = turnOutlineRef.current.length > 0
          ? turnOutlineRef.current
          : (turnOutlineBySessionRef.current.get(sid) ?? []);
        const currentOutline = baseOutline.filter((t) => t.index < targetDisplayIndex);
        clearFutureInputsAfterRewrite(sid);
        // A branch delete is destructive: drop stale cache/outline/revision and
        // let the session_mutated disk sync reconstruct the survivor prefix.
        invalidateRewindClientState(sid, effectiveHash);
        turnOutlineRef.current = currentOutline;
        turnOutlineBySessionRef.current.set(sid, currentOutline);
        setTurnOutline(currentOutline);
        if (editingSourceIndex === sourceIndex) {
          setEditingSourceIndex(null);
          setBubbleEditDraft(null);
          clearBubbleEditDraft(sid);
        }
      },
    });
  }

  function handleRegenerateAssistant(sourceIndex: number, assistantOrigIdx: number, assistantMessageId?: string) {
    if (busyRef.current) {
      showToast(t('cmd.session.busy'), 'error');
      return;
    }
    const sid = activeIdRef.current || sessionId || activeSession?.id;
    const effectiveHash =
      projectHashBySessionRef.current.get(sid || '') ||
      viewedProjectHashRef.current ||
      activeSession?.project_hash ||
      '';
    if (!sid || !effectiveHash) return;

    const assistantMsg = assistantMessageId
      ? messagesRef.current.find((m) => m.id === assistantMessageId)
      : messagesRef.current[assistantOrigIdx];
    const assistantIdx = assistantMsg ? messagesRef.current.indexOf(assistantMsg) : assistantOrigIdx;
    // Find preceding user message
    let userMsgIdx = -1;
    for (let i = assistantIdx - 1; i >= 0; i--) {
      if (messagesRef.current[i]?.role === 'user') {
        userMsgIdx = i;
        break;
      }
    }
    if (userMsgIdx === -1) return;
    const userMsg = messagesRef.current[userMsgIdx]!;
    const userText = messageText(userMsg);
    const userImages = userMsg.images ?? [];
    const userSourceIndex = userMsg.sourceIndex ?? userMsgIdx;

    setConfirmModal({
      open: true,
      title: t('confirm.rollbackTitle'),
      body: t('confirm.rollbackDesc'),
      danger: false,
      confirmLabel: t('confirm.confirmBtn'),
      cancelLabel: t('common.cancel'),
      onConfirm: async () => {
        const pendingStop = stopInFlightPromiseRef.current.get(sid);
        if (pendingStop) {
          await pendingStop.catch(() => {});
        }
        let mutationRevision: number | undefined;
        try {
          const result = await truncateSession(effectiveHash, sid, {
            target_index: userSourceIndex,
            target_message_id: userMsg.id,
            expected_text: userText,
            expected_role: 'user',
            inclusive: false,
          });
          if (result.notFound) {
            showToast(t('chat.messageCompacted'), 'error');
            return;
          }
          mutationRevision = result.revision;
        } catch (e) {
          showToast(
            mutationTargetCompacted(e)
              ? t('chat.messageCompacted')
              : t('common.error') + ': ' + (e instanceof Error ? e.message : String(e)),
            'error',
          );
          return;
        }
        // 重新生成 = 回溯这一轮：清单回退到这些动作发生之前（不是全清）。
        resyncTodosAfterMutation(sid);
        clearFutureInputsAfterRewrite(sid);
        clearStreamCursor(sid);
        let nextMessages: Message[] = messagesRef.current;
        const userMatches = (m: Message): boolean =>
          (!!userMsg.id && m.id === userMsg.id) || m.sourceIndex === userSourceIndex;
        setMessages({ type: 'truncate_match', match: userMatches });
        nextMessages = messagesRef.current;
        const fullAfterTruncate = unionAfterTruncate(sid, nextMessages, userSourceIndex);
        messageCacheRef.current.set(sid, fullAfterTruncate);
        // 权威反向灌入缓存
        const baseOutline = turnOutlineRef.current.length > 0
          ? turnOutlineRef.current
          : (turnOutlineBySessionRef.current.get(sid) ?? []);
        const userTurnIndex = userMsg.id
          ? baseOutline.find((turn) => turn.id && turn.id === userMsg.id)?.index
          : undefined;
        const cutTurnIndex = userTurnIndex ?? sourceIndex;
        const filteredTurns = baseOutline.filter((t) => t.index < cutTurnIndex);
        turnOutlineRef.current = filteredTurns;
        turnOutlineBySessionRef.current.set(sid, filteredTurns);
        setTurnOutline(filteredTurns);
        commitCanvasCache(effectiveHash, sid, {
          messages: fullAfterTruncate,
          todos: activeTodosRef.current,
          turns: filteredTurns,
          tokenUsage: cachedTokenUsageFor(sid),
          ...(mutationRevision !== undefined ? { revision: mutationRevision } : {}),
        });
        if (mutationRevision !== undefined) {
          cacheRevisionBySessionRef.current.set(sid, mutationRevision);
        }
        window.setTimeout(() => {
          void deliver(userText, userImages, modeState.confirmedMode);
        }, 100);
      },
    });
  }

  function openForkForUserMessage(anchorEl: HTMLElement, sourceIndex: number, expectedText?: string, messageId?: string) {
    if (busyRef.current) {
      showToast(t('cmd.session.busy'), 'error');
      return;
    }
    const targetMsg = messagesRef.current.find((m) =>
      messageId
        ? m.role === 'user' && (m.id === messageId || m.clientInputId === messageId)
        : m.sourceIndex === sourceIndex,
    );
    const targetIndex = targetMsg?.sourceIndex ?? sourceIndex;
    const expected = expectedText || (targetMsg ? messageText(targetMsg) : undefined);
    setForkTarget({
      anchorEl,
      sourceIndex: targetIndex,
      messageId: targetMsg?.id ?? messageId,
      expectedText: expected,
      expectedRole: 'user',
    });
  }

  function openForkForAssistantMessage(anchorEl: HTMLElement, sourceIndex: number, origIdx: number, messageId?: string) {
    if (busyRef.current) {
      showToast(t('cmd.session.busy'), 'error');
      return;
    }
    const targetMsg = messageId
      ? messagesRef.current.find((m) => m.id === messageId)
      : messagesRef.current[origIdx];
    const targetIdx = targetMsg ? messagesRef.current.indexOf(targetMsg) : origIdx;
    const mainText = targetMsg?.parts.filter((p) => p.kind === 'text').map((p) => p.text).join('\n').trim();
    const expected = mainText || (targetMsg ? messageText(targetMsg).trim() : undefined);
    let userSourceIndex: number | undefined;
    for (let i = targetIdx - 1; i >= 0; i--) {
      if (messagesRef.current[i]?.role === 'user') {
        userSourceIndex = messagesRef.current[i]?.sourceIndex;
        break;
      }
    }
    const resolvedIndex = targetMsg?.sourceIndex ?? (userSourceIndex != null ? userSourceIndex + 1 : sourceIndex);
    setForkTarget({
      anchorEl,
      sourceIndex: resolvedIndex,
      messageId: targetMsg?.id ?? messageId,
      expectedText: expected,
      expectedRole: 'assistant',
    });
  }

  async function handleForkSubmit(opts: { mode: ForkActionMode; workingDir: string; title: string }) {
    if (!forkTarget || forkSubmitting) return;
    const sid = activeIdRef.current || sessionId || activeSession?.id;
    const effectiveHash =
      projectHashBySessionRef.current.get(sid || '') ||
      viewedProjectHashRef.current ||
      activeSession?.project_hash ||
      '';
    if (!sid || !effectiveHash) return;
    setForkSubmitting(true);
    try {
      await executeForkSession({
        sourceProjectHash: effectiveHash,
        sourceSessionId: sid,
        mode: opts.mode,
        workingDir: opts.workingDir || effectiveWorkingDir || cwd,
        title: opts.title,
        targetIndex: forkTarget.sourceIndex,
        targetMessageId: forkTarget.messageId,
        expectedText: forkTarget.expectedText,
        expectedRole: forkTarget.expectedRole,
        inclusive: true,
        t,
        onAfterFork: () => {
          setForkTarget(null);
          onTurnDone?.();
        },
        onSelectSession,
      });
    } finally {
      setForkSubmitting(false);
    }
  }

  function handleDeleteAssistantMessage(sourceIndex: number, origIdx: number, messageId?: string) {
    if (busyRef.current) {
      showToast(t('cmd.session.busy'), 'error');
      return;
    }
    const sid = activeIdRef.current || sessionId || activeSession?.id;
    const effectiveHash =
      projectHashBySessionRef.current.get(sid || '') ||
      viewedProjectHashRef.current ||
      activeSession?.project_hash ||
      '';
    if (!sid || !effectiveHash) return;

    const targetMsg = messageId
      ? messagesRef.current.find((m) => m.id === messageId)
      : messagesRef.current[origIdx];
    const targetIdx = targetMsg ? messagesRef.current.indexOf(targetMsg) : origIdx;
    // 优先提取助手正文文本进行精准对齐，兜底采用全文（包含思考过程）
    const mainText = targetMsg?.parts.filter((p) => p.kind === 'text').map((p) => p.text).join('\n').trim();
    const expected = mainText || (targetMsg ? messageText(targetMsg).trim() : undefined);

    // 向上寻找前置 user 消息以确定该轮次助手的起点坐标
    let userSourceIndex: number | undefined;
    for (let i = targetIdx - 1; i >= 0; i--) {
      if (messagesRef.current[i]?.role === 'user') {
        userSourceIndex = messagesRef.current[i]?.sourceIndex;
        break;
      }
    }
    const resolvedIndex = targetMsg?.sourceIndex ?? (userSourceIndex != null ? userSourceIndex + 1 : sourceIndex);

    setConfirmModal({
      open: true,
      title: t('confirm.deleteTitle'),
      body: t('confirm.deleteDesc'),
      danger: true,
      confirmLabel: t('confirm.confirmBtn'),
      cancelLabel: t('common.cancel'),
      onConfirm: async () => {
        const pendingStop = stopInFlightPromiseRef.current.get(sid);
        if (pendingStop) {
          await pendingStop.catch(() => {});
        }
        let missing = false;
        try {
          const result = await deleteSessionMessage(effectiveHash, sid, resolvedIndex, {
            delete_turn: false,
            expected_text: expected,
            expected_message_id: targetMsg?.id,
            expected_role: 'assistant',
          });
          missing = result.notFound === true;
          if (!missing) {
            // 删除 agent 轮次消息：清单回退到这些动作发生之前（不是全清）。
            resyncTodosAfterMutation(sid);
          }
        } catch (err) {
          missing = mutationTargetCompacted(err);
          console.warn('[Chat] Failed to delete assistant message on backend:', err);
        }
        if (missing) {
          showToast(t('chat.messageCompacted'), 'error');
          return;
        }
        const rows = messagesRef.current;
        const targetMatches = (m: Message): boolean =>
          (!!targetMsg?.id && m.id === targetMsg.id) ||
          (targetMsg?.sourceIndex != null && m.sourceIndex === targetMsg.sourceIndex);
        const targetIdx = rows.findIndex(targetMatches);
        if (targetIdx >= 0) {
          // The server deletes the whole assistant/tool run between this user
          // prompt and the next user prompt. Mirror exactly that range.
          let start = targetIdx;
          while (start > 0 && rows[start - 1]?.role !== 'user') start -= 1;
          let end = targetIdx + 1;
          while (end < rows.length && rows[end]?.role !== 'user') end += 1;
          setMessages({ type: 'replace', rows: [...rows.slice(0, start), ...rows.slice(end)] });
        }
        // Deleting a model run keeps every user prompt/outline title. Invalidate
        // the stale cache/revision so the mutation handler pulls the survivor
        // from disk instead of re-committing the pre-delete canvas.
        messageCacheRef.current.delete(sid);
        cacheRevisionBySessionRef.current.delete(sid);
        clearStreamCursor(sid);
        if (effectiveHash) void deleteSessionCache(effectiveHash, sid);
      },
    });
  }

  /** 撤销 Esc 双击停止的待确认态与提示计时器。 */
  function disarmEscStop() {
    const hadArmed = escStopArmedRef.current != null;
    escStopArmedRef.current = null;
    if (escStopArmedTimerRef.current != null) {
      window.clearTimeout(escStopArmedTimerRef.current);
      escStopArmedTimerRef.current = null;
    }
    if (hadArmed) setEscStopArmed(false);
  }

  /** 第一次 Esc：进入“再按一次停止”待确认态并弹出提示，不中断当前回合。 */
  function armEscStop() {
    disarmEscStop();
    escStopArmedRef.current = { sid: activeIdRef.current ?? sessionId ?? null, at: Date.now() };
    setEscStopArmed(true);
    escStopArmedTimerRef.current = window.setTimeout(() => {
      escStopArmedRef.current = null;
      escStopArmedTimerRef.current = null;
      setEscStopArmed(false);
    }, ESC_STOP_CONFIRM_WINDOW_MS);
    showToast(t('chat.escStopHint'), 'info', { replaceKey: 'esc-stop-confirm' });
  }

  /**
   * 输入框内与全局键盘共用的 Esc 判定与执行，避免两处行为漂移。
   * 返回 true 表示该按键已消费。
   */
  function handleComposerEscape(e: KeyboardEvent): boolean {
    if (e.key !== 'Escape' || e.defaultPrevented) return false;
    // 长按 Esc 的连发事件绝不能绕过第二次确认直接停止。
    if (e.repeat) return true;
    const currentSid = activeIdRef.current ?? sessionId ?? null;
    const armedAt =
      escStopArmedRef.current && escStopArmedRef.current.sid === currentSid
        ? escStopArmedRef.current.at
        : null;
    const escapeAction = resolveComposerEscapeAction({
      defaultPrevented: e.defaultPrevented,
      pendingCardCount: queuedRef.current.length,
      busy: busyRef.current || busy || isCompactingRef.current,
      undoEnabled: escUndoEnabledRef.current,
      steerCardPresent: lastUserMessageIsSteer(messagesRef.current),
      modelOutputSinceLastUser: hasModelOutputSinceLastUser(messagesRef.current),
      armedAt,
      now: Date.now(),
    });
    if (escapeAction === 'cancel-card') {
      const tail = tailQueuedCard(queuedRef.current);
      if (!tail) return false;
      e.preventDefault();
      disarmEscStop();
      handleCancelQueuedMessage(tail);
      return true;
    }
    if (escapeAction === 'arm-stop') {
      e.preventDefault();
      armEscStop();
      return true;
    }
    if (escapeAction === 'stop') {
      e.preventDefault();
      disarmEscStop();
      // 语义等价于点击红色停止按钮；停止后把焦点交还输入框，便于立刻继续输入。
      focusComposerSoon();
      void handleStop();
      return true;
    }
    if (escapeAction === 'stop-and-restore') {
      e.preventDefault();
      disarmEscStop();
      void handleStopAndRestoreLastUserMessage();
      return true;
    }
    disarmEscStop();
    return false;
  }

  function handleKeyDown(e: KeyboardEvent) {
    if (e.defaultPrevented || e.isComposing || e.keyCode === 229) return;

    if (hashOpen) {
      const rows = hashRows();
      if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
        e.preventDefault();
        setHashIndex((i) => Math.max(0, Math.min(rows.length - 1, i + (e.key === 'ArrowDown' ? 1 : -1))));
        return;
      }
      if ((e.key === 'Enter' || e.key === 'Tab') && !e.shiftKey && !e.ctrlKey && !e.metaKey && !e.altKey) {
        e.preventDefault();
        if (rows[hashIndex]) chooseHashRow(rows[hashIndex]);
        return;
      }
      if (e.key === 'Escape') {
        e.preventDefault();
        if (hashProject) {
          chooseHashRow({ kind: 'project', project: hashProject });
        } else {
          hashRequestRef.current++;
          setHashOpen(false);
          setHashLoading(false);
        }
        return;
      }
    }

    // 回车语义统一由 composerShortcuts 判定：Ctrl/Cmd+Enter 落成待发卡片并立即
    // 转向；Shift+Enter 换行；触屏软键盘的回车是真实换行；其余为发送。
    const enterAction = resolveComposerEnterAction({
      key: e.key,
      defaultPrevented: e.defaultPrevented,
      isComposing: e.isComposing,
      keyCode: e.keyCode,
      altKey: e.altKey,
      ctrlKey: e.ctrlKey,
      metaKey: e.metaKey,
      shiftKey: e.shiftKey,
      mobile: isMobileComposer(),
    });

    // 斜杠菜单导航（使用与渲染层一致的合并列表：本地命令 + 远程技能）
    if (slashOpen) {
      const mergedItems = buildSlashMenuItems(FRONTEND_COMMANDS, slashSkills ?? [], slashUserCommands ?? [], slashQuery, t as (k: string) => string, slashSkillsOnly);
      if (e.key === 'ArrowDown') {
        e.preventDefault();
        setSlashIndex((i) => Math.min(i + 1, mergedItems.length - 1));
        return;
      }
      if (e.key === 'ArrowUp') {
        e.preventDefault();
        setSlashIndex((i) => Math.max(i - 1, 0));
        return;
      }
      if (e.key === 'Enter' && mergedItems.length > 0) {
        e.preventDefault();
        const selected = mergedItems[slashIndex];
        const cmdDef = selected.kind === 'command' ? FRONTEND_COMMANDS.find((c) => c.name === selected.name) : undefined;
        // 如果是无必选参数的命令（如 /init, /plan, /build, /new, /clear 等），按下回车直接执行
        if (selected.kind === 'command' && cmdDef && !cmdDef.argHint) {
          setSlashOpen(false);
          setInput('');
          void sendMessage(`/${selected.name}`);
          return;
        }
        insertSkill(selected.name);
        return;
      }
      if (e.key === 'Escape') {
        setSlashOpen(false);
        return;
      }
    }

    // @ 菜单导航
    if (atOpen) {
      if (e.key === 'ArrowDown') {
        e.preventDefault();
        setAtIndex((i) => Math.min(i + 1, atRows.length - 1));
        return;
      }
      if (e.key === 'ArrowUp') {
        e.preventDefault();
        setAtIndex((i) => Math.max(i - 1, 0));
        return;
      }
      // Enter/Tab：目录→进入，文件→选定。Tab 便于逐级深入。
      if ((e.key === 'Enter' || e.key === 'Tab') && atRows.length > 0) {
        e.preventDefault();
        chooseAtRow(atRows[Math.min(atIndex, atRows.length - 1)]);
        return;
      }
      if (e.key === 'Escape') {
        setAtOpen(false);
        return;
      }
    }

    if (canNavigateInputHistory({
      key: e.key, defaultPrevented: e.defaultPrevented, isComposing: e.isComposing,
      keyCode: e.keyCode, altKey: e.altKey, ctrlKey: e.ctrlKey, metaKey: e.metaKey,
      shiftKey: e.shiftKey, currentTarget: textareaRef.current,
    })) {
      inputHistoryRef.current.switchContext(historyContext);
      const direction = e.key === 'ArrowUp' ? 'up' : 'down';
      const next = inputHistoryRef.current.navigate(direction, input);
      if (next !== null) {
        e.preventDefault();
        // Recall always selects the whole entry. Consecutive Up/Down therefore
        // still satisfies the empty-or-fully-selected contract; clicking into
        // the text collapses the selection and restores native caret movement.
        if (next === input) {
          textareaRef.current?.setSelectionRange(0, next.length);
        } else {
          pendingHistoryCaretRef.current = { context: historyContext, value: next, start: 0, end: next.length };
          setInput(next);
        }
        return;
      }
    }

    if (enterAction === 'steer-card') {
      // Ctrl/Cmd+Enter：落成待发卡片并立即自动转向，无需再点一次「转向」。
      e.preventDefault();
      setSlashOpen(false);
      setAtOpen(false);
      void sendMessage(undefined, { asSteerCard: true });
      return;
    }
    if (enterAction === 'send') {
      e.preventDefault();
      sendMessage();
      return;
    }
    if (e.key === 'Escape') {
      if (handleComposerEscape(e)) return;
    }
  }

  /**
   * 桌面端发送后把键盘焦点还给主输入框，保证可以连续输入；
   * 移动端主动跳过抢焦点，避免软键盘在失焦/切页后先落下去又被顶上来。
   * 弹窗/确认框已打开时不抢焦点；排队/转向卡片的聚焦逻辑完全不受影响。
   */
  function focusComposerSoon() {
    if (isMobileComposer()) return;
    requestAnimationFrame(() => {
      const ta = textareaRef.current;
      if (!ta) return;
      if (document.querySelector('.modal-overlay, .confirm-modal-overlay')) return;
      ta.focus({ preventScroll: true });
    });
  }

  /**
   * 发送后的输入框焦点收尾：移动端主动 blur 一次性稳稳收起软键盘，
   * 桌面端按需把焦点还给主输入框。
   */
  function settleComposerFocusAfterSend(keepFocusOnDesktop: boolean) {
    if (isMobileComposer()) {
      setComposerFocused(false);
      const ta = textareaRef.current;
      if (ta && document.activeElement === ta) ta.blur();
      return;
    }
    if (keepFocusOnDesktop) focusComposerSoon();
  }

  /**
   * 把键盘焦点交回输入框；带字符时把该字符一并送回输入框，
   * 避免卡片按钮抢走焦点后用户敲的字被吞掉。
   */
  function returnFocusToComposer(typedChar?: string) {
    const ta = textareaRef.current;
    if (!ta) return;
    ta.focus();
    if (!typedChar) return;
    try {
      // insertText 会派发 input 事件，输入框的 onInput 随即把字符并入草稿。
      document.execCommand('insertText', false, typedChar);
    } catch {
      // 少数环境禁用 execCommand：至少保证焦点已经回到输入框。
    }
  }

  /** 把焦点送进指定待发卡片的动作区（方向键可达）。 */
  function focusQueuedCardActions(cardId: string) {
    const container = document.querySelector(`[data-queued-card-actions="${CSS.escape(cardId)}"]`);
    if (!container) return;
    const button = container.querySelector<HTMLButtonElement>('button[data-action]:not(:disabled)');
    button?.focus();
  }

  // 输入框为空时，方向键直接进入最新待发卡片的动作区；
  // 草稿非空时左右键仍然只负责移动光标。
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'ArrowLeft' && e.key !== 'ArrowRight') return;
      if (e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
      const ta = textareaRef.current;
      if (!ta || document.activeElement !== ta) return;
      if (ta.value.length > 0) return;
      const target = tailQueuedCard(queuedRef.current);
      if (!target) return;
      e.preventDefault();
      focusQueuedCardActions(queueCardSyncKey(target));
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);

  async function handleStop(options?: { skipDiskCatchUp?: boolean } | unknown) {
    const skipCatchUp = Boolean(options && typeof options === 'object' && 'skipDiskCatchUp' in options && (options as { skipDiskCatchUp?: boolean }).skipDiskCatchUp);
    const currentSid = sessionId ?? activeIdRef.current;
    const requestAlias = requestIdRef.current;
    // 任何停止路径都视为已完成 Esc 双击确认，立即撤销待确认态。
    disarmEscStop();
    // 停止流程里有 await（排队回填 / 停止 RPC）。用户完全可以在那个窗口里发出下一条
    // 消息并建立新的 POST 流与观察流；若在 await 之后再读 abortRef / sessionWatchers
    // 再 abort，被掐死的就是**新回合**：服务端已经 admit，客户端却没有订阅，
    // 表现就是「只显示 Working、模型输出不渲染、过一会儿才一次性出现」。
    // 因此所有“掐流”动作必须在第一个 await 之前完成，且只针对这里捕获到的旧句柄。
    const streamAtStop = abortRef.current;
    const requestIdAtStop = activeStreamRequestIdRef.current;
    // 停止前先判断“这是不是本端自己的回合”：本端持有发送流时，停下去后时间线
    // 立刻收尾、按钮复位，再追加一条“已请求停止”只会变成尾部噪音（而且对账会
    // 把它留成历史行）。只有停的是 TUI/其他标签页拥有的回合才需要文字回执。
    const localStreamEntry = currentSid
      ? localActiveStreamsBySessionRef.current.get(currentSid)
      : undefined;
    const ownStream =
      abortRef.current !== null ||
      (!!localStreamEntry && localStreamEntry.watchOnly !== true);
    /**
     * await 期间用户可能已经发出了新回合。它的运行态（busy / localTurnSessions /
     * 观察流）是新一轮的唯一真相，绝不能被本次停止的收尾阶段抹掉。
     * 判定只看身份：同会话的流条目被换成了另一个对象，就说明新回合已经接管。
     */
    const stopWasSuperseded = (): boolean => {
      if (!currentSid) return false;
      const nowStream = localActiveStreamsBySessionRef.current.get(currentSid);
      if (
        nowStream !== undefined &&
        nowStream !== localStreamEntry &&
        ownsRunningLocalSend(nowStream)
      ) {
        return true;
      }
      return localTurnSessionsRef.current.has(currentSid);
    };
    // 必须在 abort 前同步恢复；否则 stopped/done 永远到不了 store，waiting ticker 会一直涨。
    cancelTurnTelemetry(currentSid);
    if (requestAlias && requestAlias !== currentSid) cancelTurnTelemetry(requestAlias);
    // 用户主动停止：按会话精准递增代数并复位抑制标记与交接保护，绝不误取消其他会话的立即发送。
    bumpSessionSendNowEpoch(sendNowEpochBySessionRef.current, currentSid);
    if (requestAlias && requestAlias !== currentSid) {
      bumpSessionSendNowEpoch(sendNowEpochBySessionRef.current, requestAlias);
    }
    programmaticStopMarkRef.current = null;
    persistProgrammaticStopMark(null);
    if (currentSid) {
      setSessionCompacting(currentSid, false);
      suppressedIdleBySessionRef.current.delete(currentSid);
      clearTrailingHandoverIdleVerify(currentSid);
      endSendNowHandover(currentSid);
      disarmTurn(currentSid);
      markSessionManuallyStopped(currentSid);
      sessionWatchersRef.current.get(currentSid)?.abort();
      sessionWatchersRef.current.delete(currentSid);
      localActiveStreamsBySessionRef.current.delete(currentSid);
      localTurnSessionsRef.current.delete(currentSid);
      backgroundRunningSessionsRef.current.delete(currentSid);
      onTurnRunningChange?.(currentSid, false);
    }
    if (requestAlias && requestAlias !== currentSid) {
      setSessionCompacting(requestAlias, false);
      suppressedIdleBySessionRef.current.delete(requestAlias);
      clearTrailingHandoverIdleVerify(requestAlias);
      endSendNowHandover(requestAlias);
      disarmTurn(requestAlias);
      markSessionManuallyStopped(requestAlias);
      localActiveStreamsBySessionRef.current.delete(requestAlias);
      localTurnSessionsRef.current.delete(requestAlias);
      backgroundRunningSessionsRef.current.delete(requestAlias);
      onTurnRunningChange?.(requestAlias, false);
    }
    // 掐流动作放在第一个 await 之前：此刻仍属旧回合，新回合不可能已经建好观察流。
    bumpConfirmIdleEpoch(currentSid);
    bumpConfirmIdleEpoch(requestAlias);
    stopDetachedHistoryPoll(currentSid ?? undefined);
    stopIdleWatch();
    // 只掐断停止时捕获的那条旧流；新回合（如果用户已经发了）的句柄绝不能碰。
    localStreamEntry?.abortController.abort();
    streamAtStop?.abort();
    if (abortRef.current === streamAtStop) abortRef.current = null;
    if (activeStreamRequestIdRef.current === requestIdAtStop) activeStreamRequestIdRef.current = null;
    if (requestIdRef.current === requestAlias) requestIdRef.current = null;

    // 乐观立即复位界面状态：红色停止方块立刻变回白蓝色发送箭头，提供确定的即时反馈
    // 若新回合已经接管，保留它自己的运行态。
    if (!stopWasSuperseded()) {
      setBusyAndClock(false);
      busyRef.current = false;
    }
    transitionChatRecovery({ type: 'stop_succeeded' });
    stopRestoringQueueRef.current = true;
    try {
      await restoreQueuedToComposer();
    } finally {
      stopRestoringQueueRef.current = false;
    }
    onPermissionResolved?.(null);
    setUserInputReq(null);
    let stopOutcome: StopTurnOutcome = { stopped: false, stillRunning: false };
    const stopTask = (async (): Promise<StopTurnOutcome> => {
      const outcome = await stopRunningTurnWithStatus(currentSid, requestAlias);
      stopOutcome = outcome;
      if (outcome.stopped) {
        if (!ownStream && (currentSid || requestAlias)) {
          // 停止确认只是输入态反馈，展示成 toast；绝不能写进转录流、粘在回答下面。
          showToast(t('chat.detachedStopped'), 'info');
        }
        return outcome;
      }
      const errDetail = outcome.error || 'turn is still running';
      const errMsg = t('chat.cancelFailed', { error: errDetail });
      showToast(errMsg, 'error');
      pushNoticeToLastAssistant(errMsg);
      if (outcome.stillRunning && currentSid && !stopWasSuperseded()) {
        // 后端明确返回仍在运行（released: false）：撤回乐观闲置态并续接观察流，防止按钮与侧栏转圈撕裂。
        clearManualStopGuard(currentSid);
        if (requestAlias && requestAlias !== currentSid) {
          clearManualStopGuard(requestAlias);
        }
        setBusyAndClock(true);
        busyRef.current = true;
        onTurnRunningChange?.(currentSid, true);
        const ph =
          activeSession?.project_hash ||
          viewedProjectHashRef.current ||
          projectHashBySessionRef.current.get(currentSid) ||
          '';
        const activeWatcher = sessionWatchersRef.current.get(currentSid);
        if (!activeWatcher || activeWatcher.signal.aborted) {
          startDetachedHistoryPoll(ph, currentSid, sessionGenerationRef.current);
        }
      }
      return outcome;
    })();
    if (currentSid) stopInFlightPromiseRef.current.set(currentSid, stopTask);
    if (requestAlias && requestAlias !== currentSid) {
      stopInFlightPromiseRef.current.set(requestAlias, stopTask);
    }

    try {
      await stopTask;
    } finally {
      if (currentSid && stopInFlightPromiseRef.current.get(currentSid) === stopTask) {
        stopInFlightPromiseRef.current.delete(currentSid);
      }
      if (
        requestAlias &&
        requestAlias !== currentSid &&
        stopInFlightPromiseRef.current.get(requestAlias) === stopTask
      ) {
        stopInFlightPromiseRef.current.delete(requestAlias);
      }
      const superseded = stopWasSuperseded();
      const confirmedStopped = stopOutcome.stopped;
      if (confirmedStopped) {
        finalizePendingToolsOnCanvas();
        // 强制确保终态归位，防止任何意外残留状态；但新回合已经接管时不能抹掉它的运行态。
        if (!superseded) {
          setBusyAndClock(false);
          busyRef.current = false;
          transitionChatRecovery({ type: 'stop_succeeded' });
          if (currentSid) {
            markSessionManuallyStopped(currentSid);
            turnStartedAtBySessionRef.current.delete(currentSid);
          }
          if (requestAlias) {
            markSessionManuallyStopped(requestAlias);
            turnStartedAtBySessionRef.current.delete(requestAlias);
          }
        }
        if (currentSid && !superseded) {
          backgroundRunningSessionsRef.current.delete(currentSid);
          localTurnSessionsRef.current.delete(currentSid);
          onTurnRunningChange?.(currentSid, false);
        }
        if (requestAlias && (!superseded || requestAlias !== currentSid)) {
          backgroundRunningSessionsRef.current.delete(requestAlias);
          localTurnSessionsRef.current.delete(requestAlias);
          onTurnRunningChange?.(requestAlias, false);
        }
      } else if (!stopOutcome.stillRunning && !superseded) {
        // 停止请求超时或网络失败（无法确认后端释放）：保留错误提示，不强行标记为已确认手动停止。
        finalizePendingToolsOnCanvas();
        setBusyAndClock(false);
        busyRef.current = false;
      }
      const projectHash =
        activeSession?.project_hash ||
        viewedProjectHashRef.current ||
        (currentSid ? projectHashBySessionRef.current.get(currentSid) : undefined) ||
        '';
      const loadGeneration = sessionGenerationRef.current;
      if (confirmedStopped && projectHash && currentSid && !skipCatchUp && !superseded) {
        startIdleWatch(projectHash, currentSid, loadGeneration);
        // 停止通道已 await 后端真实释放（快照已落盘）：立刻磁盘对账一次，
        // 把被 abort 掉的那条流可能丢掉的最后一段正文补回画布（无需刷新/失焦）。
        settleDiskCatchUp(projectHash, currentSid);
      }
    }
  }

  /**
   * 纯播放状态下按 Esc 取消：停止当前回合，并将本轮用户消息（正文/转向消息及附件）无损回落到输入框。
   * 安全不变量：绝不撤回已经完成的整轮对话（先验画布完成态 + 后端 `/chat/runtime` 权威核验）。
   */
  async function handleStopAndRestoreLastUserMessage() {
    const currentMsgs = messagesRef.current;
    let lastUserIdx = -1;
    for (let i = currentMsgs.length - 1; i >= 0; i--) {
      if (currentMsgs[i].role === 'user') {
        lastUserIdx = i;
        break;
      }
    }
    if (lastUserIdx < 0) {
      void handleStop();
      return;
    }

    const sid = activeIdRef.current || sessionId || activeSession?.id;
    // 防误撤回第一道防线：若最后一轮已出现带完成耗时的助手回复，直接停止而不删历史。
    if (!canEscapeRestoreLastTurn(currentMsgs)) {
      await handleStop();
      return;
    }
    // 防误撤回第二道防线：若本端无在途 POST 且未在交接保护期，先向服务端核实回合确在运行；
    // 若服务端已空闲（仅残留假 busy），只收尾状态，绝不截断已完成的对话。
    if (sid && !hasRunningLocalSend(sid) && !isSessionTurnHandoverProtected(sid)) {
      const stillRunning = await getChatRuntime(sid)
        .then((runtime) => serverRuntimeRunning(runtime))
        .catch(() => true);
      if (!canEscapeRestoreLastTurn(messagesRef.current, { serverRunning: stillRunning })) {
        settleSessionRunningState(sid);
        if (activeIdRef.current === sid) {
          setBusyAndClock(false);
          busyRef.current = false;
        }
        return;
      }
    }

    const lastUserMsg = currentMsgs[lastUserIdx];
    const userText = stripSteerEnvelopeForDisplay(messageText(lastUserMsg));
    const userImages = lastUserMsg.images ?? [];
    const sourceIndex = lastUserMsg.sourceIndex ?? lastUserIdx;

    // 1. 停止当前正在发送/播放的消息（跳过自动磁盘补回，防止刚撤回的消息被重新读出）
    await handleStop({ skipDiskCatchUp: true });

    // 2. 从画布与缓存中移除未完成的这轮
    const rolledBackMsgs = messagesRef.current.slice(0, lastUserIdx);
    messagesRef.current = rolledBackMsgs;
    setMessages({ type: 'replace', rows: rolledBackMsgs });

    const effectiveHash =
      projectHashBySessionRef.current.get(sid || '') ||
      (activeSession?.id === sid ? activeSession?.project_hash : undefined) ||
      viewedProjectHashRef.current ||
      '';
    if (sid && effectiveHash) {
      // 回落到输入框 = 物理回退这一轮：清单回退到这些动作发生之前（不是全清）。
      resyncTodosAfterMutation(sid);
      messageCacheRef.current.set(sid, unionAfterTruncate(sid, rolledBackMsgs, sourceIndex));
      const filteredOutline = turnOutlineRef.current.filter(
        (t) => t.index !== sourceIndex && t.index < sourceIndex,
      );
      turnOutlineRef.current = filteredOutline;
      turnOutlineBySessionRef.current.set(sid, filteredOutline);
      setTurnOutline(filteredOutline);
      // 不在这里写缓存：回溯是服务端 mutation，本地乐观截断只影响当前画布。
      // 服务端会广播 `session_mutated{revision}`，届时按 revision 重新水合；
      // 失败时缓存仍是变更前的权威快照（刷新即可恢复真相）。
      void truncateSession(effectiveHash, sid, {
        target_index: sourceIndex,
        target_message_id: lastUserMsg.id,
        inclusive: false,
      }).catch(() => {});
    }

    // 3. 消息无损回落到输入框
    if (userText) {
      setInput((current) => (current.trim() ? `${userText}\n${current}` : userText));
    }
    if (userImages.length > 0) {
      setPendingAttach((current) => [...current, ...imagesToPending(userImages)]);
    }
    setTimeout(() => {
      if (textareaRef.current) {
        textareaRef.current.focus();
        resizeComposer(textareaRef.current, 240);
      }
    }, 0);
  }

  // 从光标前的 / 替换为选中的技能名。
  function insertSkill(name: string) {
    const ta = textareaRef.current;
    if (!ta) return;
    const pos = ta.selectionStart ?? ta.value.length;
    const before = ta.value.slice(0, pos);
    const after = ta.value.slice(pos);
    const slashIdx = before.lastIndexOf('/');
    const next = before.slice(0, slashIdx) + `/${name} ` + after;
    setInput(next);
    setSlashOpen(false);
    requestAnimationFrame(() => {
      ta.focus();
      const newPos = slashIdx + name.length + 2;
      ta.setSelectionRange(newPos, newPos);
      resizeComposer(ta);
    });
  }

  // 把当前 @ 段替换为相对路径 rel，不自动追加空格，目录可继续下钻补全。
  function setAtMention(rel: string, isDir: boolean) {
    const ta = textareaRef.current;
    if (!ta) return;
    const pos = ta.selectionStart ?? ta.value.length;
    const range = detectAtMentionRange(ta.value, pos);
    if (!range) return;
    const next = applyAtMentionSelection(ta.value, range, rel, isDir);
    setInput(next.text);
    setAtOpen(next.keepOpen);
    setAtQuery(next.query);
    if (next.keepOpen) setAtItems([]);
    setAtIndex(0);
    requestAnimationFrame(() => {
      ta.focus();
      ta.setSelectionRange(next.cursor, next.cursor);
      resizeComposer(ta);
    });
  }

  // 选择 @ 菜单某一行：「..」仍用于返回上级；目录/文件都插入完整相对路径。
  function chooseAtRow(row: { name: string; is_dir: boolean; up?: boolean }) {
    if (row.up) {
      const trimmed = atDirPart.replace(/\/+$/, '');
      const idx = trimmed.lastIndexOf('/');
      const parent = idx >= 0 ? trimmed.slice(0, idx + 1) : '';
      const ta = textareaRef.current;
      if (!ta) return;
      const range = detectAtMentionRange(ta.value, ta.selectionStart ?? ta.value.length);
      if (!range) return;
      const nextText = ta.value.slice(0, range.start) + `@${parent}` + ta.value.slice(range.end);
      setInput(nextText);
      setAtQuery(parent);
      setAtIndex(0);
      requestAnimationFrame(() => {
        ta.focus();
        const cursor = range.start + 1 + parent.length;
        ta.setSelectionRange(cursor, cursor);
      });
    } else {
      setAtMention(atDirPart + row.name + (row.is_dir ? '/' : ''), row.is_dir);
    }
  }

  // & 引用的提交格式使用稳定 ID，而不是可变的项目或会话名称。
  type HashRow = { kind: 'browse' | 'project' | 'session'; project: ProjectInfo; session?: SessionMetaWithProject };
  function activeHashRange(text = input, cursor = textareaRef.current?.selectionStart ?? text.length) {
    return detectHashReferenceRange(text, cursor, hashProject?.name ?? null, hashReferences);
  }
  function hashRows(): HashRow[] {
    const query = (activeHashRange()?.query ?? '').toLocaleLowerCase();
    if (!hashProject) {
      return projects
        .filter((p) => p.name.toLocaleLowerCase().includes(query) || p.hash.toLocaleLowerCase().includes(query))
        .map((project) => ({ kind: 'browse', project }));
    }
    return [
      { kind: 'project' as const, project: hashProject },
      ...hashSessions
        .filter((s) => s.name.toLocaleLowerCase().includes(query) || s.id.toLocaleLowerCase().includes(query))
        .map((session) => ({ kind: 'session' as const, project: hashProject, session })),
    ];
  }
  function chooseHashRow(row: HashRow) {
    const ta = textareaRef.current;
    const cursor = ta?.selectionStart ?? input.length;
    const range = activeHashRange(input, cursor) ?? { start: cursor, end: cursor, query: '' };
    if (row.kind === 'browse') {
      const next = replaceHashReferenceRange(input, range, `&${row.project.name}/`);
      setHashProject(row.project);
      setHashSessions([]);
      setHashLoading(true);
      setHashIndex(0);
      setInput(next.text);
      const request = ++hashRequestRef.current;
      listProjectSessions(row.project.hash).then((sessions) => {
        if (hashRequestRef.current === request) setHashSessions(sessions);
      }).catch((error) => {
        if (hashRequestRef.current === request) { setHashSessions([]); showToast(String(error), 'warning'); }
      }).finally(() => {
        if (hashRequestRef.current === request) setHashLoading(false);
      });
      requestAnimationFrame(() => {
        if (textareaRef.current) {
          textareaRef.current.focus();
          textareaRef.current.setSelectionRange(next.cursor, next.cursor);
          resizeComposer(textareaRef.current);
        }
      });
      return;
    }
    const label = row.kind === 'session' ? `&${row.project.name}/${row.session!.name}` : `&${row.project.name}`;
    const refItem = { label, project_hash: row.project.hash, ...(row.session ? { session_id: row.session.id } : {}) };
    setHashReferences((prev) => upsertHashReference(prev, refItem));
    hashRequestRef.current++;
    setHashLoading(false);
    const next = replaceHashReferenceRange(input, range, label + ' ');
    setInput(next.text);
    setHashOpen(false);
    setHashProject(null);
    requestAnimationFrame(() => {
      if (textareaRef.current) {
        textareaRef.current.focus();
        textareaRef.current.setSelectionRange(next.cursor, next.cursor);
        resizeComposer(textareaRef.current);
      }
    });
  }

  // Auto-resize textarea + slash-command + @-mention detection
  function handleInput(e: Event) {
    const ta = e.target as HTMLTextAreaElement;
    const val = ta.value;
    inputHistoryRef.current.edit(val);
    pendingHistoryCaretRef.current = null;
    setInput(val);
    const remainingRefs = hashReferences.filter((ref) => hasReferenceLabel(val, ref.label));
    setHashReferences(remainingRefs);
    resizeComposer(ta);

    const pos = ta.selectionStart ?? val.length;
    const before = val.slice(0, pos);

    const hashRange = detectHashReferenceRange(val, pos, hashProject?.name ?? null, remainingRefs);
    if (hashRange) {
      setHashOpen(true);
      setHashIndex(0);
      setSlashOpen(false);
      setAtOpen(false);
      return;
    }
    hashRequestRef.current++;
    setHashLoading(false);
    setHashOpen(false);
    setHashProject(null);

    // 检测光标前是否有 /（行首 或 空格后）
    const slashIdx = before.lastIndexOf('/');
    if (slashIdx >= 0 && (slashIdx === 0 || before[slashIdx - 1] === ' ')) {
      const query = before.slice(slashIdx + 1);
      if (!query.includes(' ') && query.length <= 30) {
        if (slashSkills === null && !slashLoading) {
          setSlashLoading(true);
          getSkills(effectiveWorkingDir || undefined)
            .then(setSlashSkills)
            .catch(() => setSlashSkills([]))
            .finally(() => setSlashLoading(false));
        }
        if (slashUserCommands === null && !slashCommandsLoading) {
          setSlashCommandsLoading(true);
          getCommands(effectiveWorkingDir || undefined)
            .then(setSlashUserCommands)
            .catch(() => setSlashUserCommands([]))
            .finally(() => setSlashCommandsLoading(false));
        }
        setAtOpen(false);
        setSlashQuery(query);
        setSlashIndex(0);
        setSlashOpen(true);
        // Any real keystroke exits the pure-skills browser → normal mixed filtering.
        setSlashSkillsOnly(false);
        return;
      }
    }

    // 检测光标前是否有 @（行首 或 空格后）。@ 后文本可含 "/" 以进入子目录；
    // 实际列目录/过滤由派生的 atTargetDir + useEffect 处理（见上）。
    const atRange = detectAtMentionRange(val, pos);
    if (atRange) {
      const query = atRange.token;
      if (query.length <= 120) {
        setSlashOpen(false);
        setAtQuery(query);
        setAtIndex(0);
        setAtOpen(true);
        return;
      }
    }

    setSlashOpen(false);
    setAtOpen(false);
  }

  // 在 textarea 光标处插入文本（skill 命令 / 文件路径），并复位高度、聚焦。
  // 若 `replaceSkill` 为 true，先清空输入框再插入，避免反复选择技能时累加。
  function insertAtCursor(text: string, replaceSkill = false) {
    const ta = textareaRef.current;
    if (replaceSkill) {
      setInput(text);
    } else if (!ta) {
      setInput((v) => v + text);
    } else {
      const start = ta.selectionStart ?? ta.value.length;
      const end = ta.selectionEnd ?? ta.value.length;
      setInput(ta.value.slice(0, start) + text + ta.value.slice(end));
    }
    requestAnimationFrame(() => {
      const el = textareaRef.current;
      if (!el) return;
      el.focus();
      const pos = replaceSkill ? text.length : (ta?.selectionStart ?? el.value.length) + text.length;
      el.setSelectionRange(pos, pos);
      resizeComposer(el);
    });
  }

  // 追加本地附件（粘贴 / 拖拽 / 文件选择）：图片立刻转成预览用 base64，
  // 其它文件只挂在输入框里，等用户点发送才写入 .jeikcode_store。
  async function addLocalFiles(files: File[] | FileList) {
    const arr = Array.from(files);
    if (arr.length === 0) return;
    // 部分 webview / 剪贴板给出的 HEIC 既无 MIME 也无图片扩展名，只能按字节判定
    const undecided = arr.filter((f) => !isImageFile(f) && !normalizeMimeType(f.type));
    const heifBlobs = new Set(
      (await Promise.all(undecided.map(async (f) => ((await looksLikeHeif(f)) ? f : null)))).filter(
        (f): f is File => f !== null,
      ),
    );
    const isImageAttachment = (f: File) => isImageFile(f) || heifBlobs.has(f);
    const imageFiles = arr.filter(isImageAttachment);
    const otherFiles = arr.filter((f) => !isImageAttachment(f));
    const oversizedImages = imageFiles.filter((f) => f.size > MAX_IMAGE_BYTES);
    const allowedImages = imageFiles.filter((f) => f.size <= MAX_IMAGE_BYTES);
    const existingImages = pendingAttach
      .filter((item): item is PendingImage => item.kind === 'image')
      .map((item) => item.image);
    const availableSlots = Math.max(0, maxSingleRequestImages - existingImages.length);
    const countExceededOnInput = allowedImages.length > availableSlots;
    const imagesToProcess = allowedImages.slice(0, availableSlots);
    const budget = adaptiveImageBudget(
      imageBase64Bytes(existingImages),
      existingImages.length,
      imagesToProcess.length,
      MAX_TOTAL_IMAGE_BASE64_BYTES,
      maxSingleRequestImages,
    );
    const parsedResults = await Promise.all(
      imagesToProcess.map(async (file) => ({
        file,
        image: await fileToImageData(file, budget, { compressionMode: imageCompressionMode }),
      })),
    );
    // 浏览器解不开的格式（如 Windows Chrome 上的 HEIC/TIFF）会被丢弃：必须明确告知用户，
    // 否则表现为“上传了但什么都没发生”；也绝不能把原始字节错标 MIME 发给模型（那是坏图）。
    const undecodable = parsedResults.filter((r) => !r.image).map((r) => r.file);
    const parsed = parsedResults.map((r) => r.image).filter((x): x is ImageData => x !== null);
    const { accepted: nextImages, skippedCountLimit, skippedByteBudget } = appendImagesWithinBudget(
      existingImages,
      parsed,
      maxSingleRequestImages,
      MAX_TOTAL_IMAGE_BASE64_BYTES,
    );
    if (oversizedImages.length > 0) {
      setAttachError(t('attach.tooLarge', { mb: String(MAX_IMAGE_MB) }));
    } else if (undecodable.length > 0) {
      setAttachError(t('attach.undecodable', { name: undecodable[0].name }));
    } else if (skippedByteBudget > 0) {
      setAttachError(t('attach.totalTooLarge', { mb: String(MAX_TOTAL_IMAGE_MB) }));
    } else if (countExceededOnInput || skippedCountLimit > 0) {
      setAttachError(t('attach.maxImages', { limit: String(maxSingleRequestImages) }));
    } else {
      setAttachError(null);
    }
    const added: PendingAttach[] = [
      ...nextImages.map((image) => ({ id: randomUUID(), kind: 'image' as const, image })),
      ...otherFiles.map((file) => ({
        id: randomUUID(),
        kind: 'file' as const,
        name: file.name || 'upload.bin',
        size: file.size,
        file,
      })),
    ];
    if (added.length) setPendingAttach((prev) => [...prev, ...added]);
  }

  function removePendingAttach(id: string) {
    setPendingAttach((prev) => prev.filter((item) => item.id !== id));
  }

  // 粘贴图文/文件：QQ/Telegram 风格 — 图片进缩略图，其它文件进附件图标，文字进输入框。
  // HTTP `--host`（局域网/公网 IP）下复制走 text/html data-URL，这里一并还原成文件。
  function handlePaste(e: ClipboardEvent) {
    const dt = e.clipboardData;
    if (!dt) return;
    const files = collectClipboardFiles(dt);
    if (files.length === 0) return;
    e.preventDefault();
    void addLocalFiles(files);
    const pastedText = dt.getData('text/plain');
    if (pastedText) insertAtCursor(pastedText);
  }

  // 输入框文字全选复制时，自动协同打包全部多媒体附件与文本，下次粘贴无缝还原多图+文本
  function handleInputCopy(e: ClipboardEvent) {
    const ta = textareaRef.current || (e.target as HTMLTextAreaElement);
    if (!ta) return;
    const start = ta.selectionStart ?? 0;
    const end = ta.selectionEnd ?? 0;
    const val = ta.value ?? '';
    const isAllSelected = (val.length > 0 && start === 0 && end >= val.length) || (val.length === 0);

    const attachedImages = pendingImageData(pendingAttach);
    if (isAllSelected && attachedImages.length > 0) {
      e.preventDefault();
      const dataUrls = attachedImages.map((img) => `data:${img.media_type};base64,${img.data}`);
      const html = buildCopyHtml(dataUrls, val);
      if (e.clipboardData) {
        e.clipboardData.setData('text/plain', val);
        e.clipboardData.setData('text/html', html);
      }
      void copyTextAndImages(val, attachedImages);
      showToast(t('copy.copiedWithMedia'), 'info');
    }
  }

  function handleDragOver(e: DragEvent) {
    if (![...Array.from(e.dataTransfer?.types ?? [])].includes('Files')) return;
    e.preventDefault();
    if (e.dataTransfer) e.dataTransfer.dropEffect = 'copy';
    setDragOver(true);
  }

  function handleDragLeave(e: DragEvent) {
    const next = e.relatedTarget as Node | null;
    if (next && (e.currentTarget as HTMLElement).contains(next)) return;
    setDragOver(false);
  }

  function normalizeAttachPathKey(raw: string): string {
    const clean = stripExtendedPathPrefix(raw).replace(/\\/g, '/').replace(/\/+$/, '');
    return /^[A-Za-z]:\//.test(clean) ? clean.toLowerCase() : clean;
  }

  async function attachVerifiedFolder(rawPath: string) {
    try {
      const res = await checkFsPath(rawPath);
      if (!res.ok) {
        if (res.code === 'permission_denied') {
          setAttachError(t('attach.pathPermissionDenied', { name: res.name || rawPath }));
        } else if (res.code === 'not_found') {
          setAttachError(t('attach.pathNotFound', { path: rawPath }));
        } else {
          setAttachError(t('attach.pathCheckFailed', { msg: res.message || rawPath }));
        }
        return;
      }
      const nextPath = res.path || stripExtendedPathPrefix(rawPath);
      const nextKey = normalizeAttachPathKey(nextPath);
      setAttachError(null);
      setPendingAttach((prev) => {
        if (prev.some((item) => item.kind === 'path' && normalizeAttachPathKey(item.path) === nextKey)) {
          return prev;
        }
        return [
          ...prev,
          {
            id: randomUUID(),
            kind: 'path' as const,
            name: res.name || nextPath,
            path: nextPath,
            isDir: true,
            mode: 'reference' as const,
          },
        ];
      });
    } catch (error) {
      setAttachError(t('attach.pathCheckFailed', { msg: error instanceof Error ? error.message : String(error) }));
    }
  }

  function handleDrop(e: DragEvent) {
    e.preventDefault();
    e.stopPropagation();
    setDragOver(false);
    const { files, skippedDirectories } = partitionDroppedDataTransfer(e.dataTransfer);
    if (files.length) {
      void addLocalFiles(files).then(() => {
        if (skippedDirectories > 0) setAttachError(t('attach.dropFolderBrowserHint'));
      });
    } else if (skippedDirectories > 0) {
      setAttachError(t('attach.dropFolderBrowserHint'));
    }
  }

  const addLocalFilesRef = useRef(addLocalFiles);
  addLocalFilesRef.current = addLocalFiles;
  const attachVerifiedFolderRef = useRef(attachVerifiedFolder);
  attachVerifiedFolderRef.current = attachVerifiedFolder;
  const attachTRef = useRef(t);
  attachTRef.current = t;

  useEffect(() => {
    const onDesktopDrop = (ev: Event) => {
      const detail = (ev as CustomEvent<{
        x?: number;
        y?: number;
        items?: Array<{
          path: string;
          name: string;
          isDir: boolean;
          size?: number;
          permissionDenied?: boolean;
        }>;
      }>).detail;
      const items = detail?.items;
      if (!Array.isArray(items) || items.length === 0) return;
      const isLocal = isLoopbackHost(window.location.hostname);
      const hit =
        typeof detail.x === 'number' && typeof detail.y === 'number'
          ? document.elementFromPoint(detail.x, detail.y)
          : null;
      // Right-panel / editor drop preserves opening non-directory files in preview.
      if (
        isLocal
        && hit?.closest('.right-panel, .preview-panel, .code-editor-tab, .file-explorer')
        && items.every((it) => !it.isDir)
      ) {
        for (const it of items) {
          window.dispatchEvent(new CustomEvent('jeikcode:switch_right_tab', { detail: 'preview' }));
          window.dispatchEvent(new CustomEvent('jeikcode:preview:open_file', { detail: { filePath: it.path } }));
          window.dispatchEvent(new CustomEvent('jeikcode:open_file', { detail: { path: it.path } }));
        }
        return;
      }

      const tr = attachTRef.current;
      void (async () => {
        for (const it of items) {
          if (it.isDir) {
            if (!isLocal) {
              setAttachError(tr('attach.remoteFolderDropUnsupported'));
              continue;
            }
            await attachVerifiedFolderRef.current(it.path);
            continue;
          }
          if (isImageFileName(it.name) || !isLocal || it.permissionDenied) {
            try {
              const file = await readDesktopDroppedFile(it.path);
              if (file) {
                await addLocalFilesRef.current([file]);
              } else if (it.permissionDenied) {
                setAttachError(tr('attach.pathPermissionDenied', { name: it.name }));
              }
            } catch (err) {
              const code = (err as { code?: string; limitMb?: string })?.code;
              if (code === 'permission_denied') {
                setAttachError(tr('attach.pathPermissionDenied', { name: it.name }));
              } else if (code === 'too_large') {
                setAttachError(
                  isImageFileName(it.name)
                    ? tr('attach.tooLarge', { mb: String(MAX_IMAGE_MB) })
                    : tr('attach.desktopReadTooLarge', {
                        name: it.name,
                        mb: (err as { limitMb?: string })?.limitMb || '64',
                      }),
                );
              } else {
                setAttachError(tr('attach.pathCheckFailed', { msg: err instanceof Error ? err.message : String(err) }));
              }
            }
            continue;
          }
          const nextPath = stripExtendedPathPrefix(it.path);
          const nextKey = normalizeAttachPathKey(nextPath);
          setAttachError(null);
          setPendingAttach((prev) => {
            if (prev.some((entry) => entry.kind === 'path' && normalizeAttachPathKey(entry.path) === nextKey)) {
              return prev;
            }
            return [
              ...prev,
              {
                id: randomUUID(),
                kind: 'path' as const,
                name: it.name || 'upload.bin',
                path: nextPath,
                isDir: false,
                mode: 'stage' as const,
                size: it.size,
              },
            ];
          });
        }
      })();
    };
    window.addEventListener('jeikcode:desktop:drop_paths', onDesktopDrop);
    return () => window.removeEventListener('jeikcode:desktop:drop_paths', onDesktopDrop);
  }, []);

  const lastIdx = messages.length - 1;

  // 会话内搜索: Cmd/Ctrl+F 呼出浮动搜索框,Esc/× 关闭;输入关键词改变字符背景并高亮,
  // Enter/Shift+Enter(或 ↑/↓)在匹配消息间跳转并滚动定位(反查定位)。关闭态
  // 完全不占布局空间,不挤压消息区。仅前端,不动后端。
  const [search, setSearch] = useState('');
  const [searchOpen, setSearchOpen] = useState(false);
  const searchInputRef = useRef<HTMLInputElement | null>(null);
  const searchTrim = search.trim().toLowerCase();
  // 不过滤时间线，而是展示完整消息流
  const visibleMessages = useMemo(
    () => projectCanvas(messages).map((m, origIdx) => ({ msg: m, origIdx })),
    [messages],
  );
  const lastVisibleIdx = visibleMessages.length - 1;
  // 全量内容搜索：涵盖用户提问、深度思考、正文文本、工具输入输出、通知错误等纯对话内所有元素
  // 工具行与渲染层共用 `lib/canvasSearch` 的提取口径，计数与高亮才不会分裂。
  function messageSearchableFullText(m: Message): string {
    return searchableMessageText(m);
  }

  // 计算匹配的原始消息索引列表
  const matchPositions = useMemo(() => {
    if (!searchOpen || !searchTrim) return [];
    const positions: number[] = [];
    messages.forEach((m, idx) => {
      if (messageSearchableFullText(m).includes(searchTrim)) {
        positions.push(idx);
      }
    });
    return positions;
  }, [messages, searchTrim, searchOpen]);
  // 匹配消息 origIdx → DOM 节点,供 ↑/↓/Enter 滚动定位。每次渲染重填。
  const matchRefs = useRef<Record<number, HTMLElement | null>>({});
  const [matchIdx, setMatchIdxState] = useState(0);
  // P3 修复: 用 ref 镜像 matchIdx,让事件处理器在快速连击时永远读到最新值
  const matchIdxRef = useRef(0);
  const setMatchIdx = (v: number) => { matchIdxRef.current = v; setMatchIdxState(v); };
  const closeSearch = () => { setSearch(''); setMatchIdx(0); setSearchOpen(false); };
  // 搜索导航 helper: 对标浏览器原生体验的精准容器居中平滑滚动与思考自动展开
  const navMatch = (delta: number) => {
    const n = matchPositions.length;
    if (n === 0) return;
    const newIdx = (matchIdxRef.current + delta + n) % n;
    setMatchIdx(newIdx);
    const targetOrigIdx = matchPositions[newIdx];
    const node = matchRefs.current[targetOrigIdx];
    const container = scrollRef.current;
    if (node && container) {
      timelineFollow.pause();

      // 如果当前消息包含思考过程且命中了思考内容，自动展开思考块
      const reasoningBtn = node.querySelector<HTMLButtonElement>('.reasoning-toggle');
      if (reasoningBtn && reasoningBtn.getAttribute('aria-expanded') === 'false') {
        const targetMsg = messages[targetOrigIdx];
        if (targetMsg?.parts.some((p) => p.kind === 'reasoning' && p.text.toLowerCase().includes(searchTrim))) {
          reasoningBtn.click();
        }
      }

      // 精准聚焦定位：优先把命中行中的具体高亮标记 (<mark>) 或展开工具行直接居中！
      // 避免当整条 assistant 回复很长时，只把消息气泡顶部居中，而下方的具体关键词行停留在视口之外。
      requestAnimationFrame(() => {
        const activeMark = node.querySelector<HTMLElement>('.msg-search-highlight');
        const scrollTarget = activeMark || node;
        const containerRect = container.getBoundingClientRect();
        const targetRect = scrollTarget.getBoundingClientRect();
        const targetTop =
          container.scrollTop +
          (targetRect.top - containerRect.top) -
          (container.clientHeight / 2 - targetRect.height / 2);
        container.scrollTo({ top: Math.max(0, targetTop), behavior: 'smooth' });

        // 如果命中的关键词在带有内部滚动条的工具输出 pre 框内，同步将 pre 内部滚动到该标记
        const preParent = activeMark?.closest<HTMLPreElement>('.tool-terminal-out, pre');
        if (preParent && activeMark) {
          const preRect = preParent.getBoundingClientRect();
          const markPreTop =
            preParent.scrollTop +
            (targetRect.top - preRect.top) -
            (preParent.clientHeight / 2 - targetRect.height / 2);
          preParent.scrollTo({ top: Math.max(0, markPreTop), behavior: 'smooth' });
        }
      });
    }
  };

  // 从全局穿透搜索点击跳转进指定会话：打开主会话 Ctrl+F、填充搜索词、自动展开命中部件并居中滚动到对应 <mark>。
  const armedSearchJumpRef = useRef<PendingChatSearchJump | null>(null);
  const lastConsumedJumpSeqRef = useRef<number>(0);

  useEffect(() => {
    if (!sessionId) {
      armedSearchJumpRef.current = null;
      setSearch('');
      setMatchIdx(0);
      setSearchOpen(false);
      return;
    }
    if (!pendingChatSearch || pendingChatSearch.sessionId !== sessionId) {
      setSearch('');
      setMatchIdx(0);
      setSearchOpen(false);
    }
  }, [sessionId]);

  useEffect(() => {
    if (!pendingChatSearch) return;
    if (pendingChatSearch.seq === lastConsumedJumpSeqRef.current) return;
    if (!pendingChatSearch.openCtrlF || !pendingChatSearch.query.trim()) return;
    if (sessionId !== pendingChatSearch.sessionId) return;
    armedSearchJumpRef.current = pendingChatSearch;
    setSearch(pendingChatSearch.query);
    setMatchIdx(0);
    setSearchOpen(true);
  }, [pendingChatSearch, sessionId]);

  useEffect(() => {
    const jump = armedSearchJumpRef.current;
    if (!jump) return;
    if (jump.seq === lastConsumedJumpSeqRef.current) return;
    if (sessionId !== jump.sessionId || loading || messages.length === 0) return;
    if (!searchOpen || searchTrim !== jump.query.trim().toLowerCase()) return;

    if (matchPositions.length === 0) {
      lastConsumedJumpSeqRef.current = jump.seq;
      armedSearchJumpRef.current = null;
      onConsumePendingChatSearch?.();
      requestAnimationFrame(() => searchInputRef.current?.focus({ preventScroll: true }));
      return;
    }

    let targetPosIdx = 0;
    let matchedById = false;
    if (jump.messageId) {
      const byId = matchPositions.findIndex((origIdx) => messages[origIdx]?.id === jump.messageId);
      if (byId >= 0) {
        targetPosIdx = byId;
        matchedById = true;
      }
    }
    if (!matchedById && (jump.partKind || jump.messageIndex != null)) {
      const matchesPartKind = (origIdx: number): boolean => {
        const msg = messages[origIdx];
        if (!msg || !jump.partKind) return false;
        switch (jump.partKind) {
          case 'user':
            return msg.role === 'user' && msg.parts.some((p) => p.kind === 'text' && textMatchesSearch(p.text, searchTrim));
          case 'text':
            return msg.role === 'assistant' && msg.parts.some((p) => p.kind === 'text' && textMatchesSearch(p.text, searchTrim));
          case 'reasoning':
            return msg.parts.some((p) => p.kind === 'reasoning' && textMatchesSearch(p.text, searchTrim));
          case 'tool_name':
          case 'tool_args':
          case 'tool_output':
          case 'tool_subtask':
            return msg.parts.some((p) => p.kind === 'tool' && toolMatchesSearch(p.tool, searchTrim));
          case 'notice':
            return msg.parts.some((p) => (p.kind === 'notice' || p.kind === 'rate_limited') && textMatchesSearch(p.text, searchTrim));
        }
      };
      let bestScore = Number.POSITIVE_INFINITY;
      matchPositions.forEach((origIdx, posIdx) => {
        const kindBonus = matchesPartKind(origIdx) ? 0 : 10000;
        const dist = jump.messageIndex != null ? Math.abs(origIdx - jump.messageIndex) : posIdx;
        const score = kindBonus + dist;
        if (score < bestScore) {
          bestScore = score;
          targetPosIdx = posIdx;
        }
      });
    }

    lastConsumedJumpSeqRef.current = jump.seq;
    armedSearchJumpRef.current = null;
    setMatchIdx(targetPosIdx);
    onConsumePendingChatSearch?.();

    const targetOrigIdx = matchPositions[targetPosIdx];
    const scrollToTarget = () => {
      const node = matchRefs.current[targetOrigIdx];
      const container = scrollRef.current;
      if (!node || !container) {
        searchInputRef.current?.focus({ preventScroll: true });
        return;
      }
      timelineFollow.pause();
      const reasoningBtn = node.querySelector<HTMLButtonElement>('.reasoning-toggle');
      if (reasoningBtn && reasoningBtn.getAttribute('aria-expanded') === 'false') {
        const targetMsg = messages[targetOrigIdx];
        if (targetMsg?.parts.some((p) => p.kind === 'reasoning' && p.text.toLowerCase().includes(searchTrim))) {
          reasoningBtn.click();
        }
      }
      let activeMark: HTMLElement | null = null;
      if (jump.partKind === 'reasoning') {
        activeMark = node.querySelector<HTMLElement>('.reasoning-body .msg-search-highlight');
      } else if (jump.partKind?.startsWith('tool_')) {
        activeMark = node.querySelector<HTMLElement>(
          '.tool-body .msg-search-highlight, .tool-cli .msg-search-highlight, .subtask-panel .msg-search-highlight',
        );
      }
      if (!activeMark) {
        activeMark = node.querySelector<HTMLElement>('.msg-search-highlight');
      }
      const scrollTarget = activeMark || node;
      const containerRect = container.getBoundingClientRect();
      const targetRect = scrollTarget.getBoundingClientRect();
      const targetTop =
        container.scrollTop +
        (targetRect.top - containerRect.top) -
        (container.clientHeight / 2 - targetRect.height / 2);
      container.scrollTo({ top: Math.max(0, targetTop), behavior: 'smooth' });

      const innerScroll = activeMark?.closest<HTMLElement>('.tool-terminal-out, pre, .reasoning-body, .process-group-body');
      if (innerScroll && activeMark) {
        const innerRect = innerScroll.getBoundingClientRect();
        const innerTop =
          innerScroll.scrollTop +
          (targetRect.top - innerRect.top) -
          (innerScroll.clientHeight / 2 - targetRect.height / 2);
        innerScroll.scrollTo({ top: Math.max(0, innerTop), behavior: 'smooth' });
      }
      searchInputRef.current?.focus({ preventScroll: true });
    };

    // 双帧等待：让 ProcessGroupCard / ReasoningBlock / ToolRowView 的 searchHit useEffect 完成展开挂载
    requestAnimationFrame(() => {
      requestAnimationFrame(scrollToTarget);
    });
  }, [sessionId, loading, messages, searchOpen, searchTrim, matchPositions]);

  // Cmd/Ctrl+F 打开搜索并聚焦;Esc 关闭。绑定在 window 层级,焦点在输入框/按钮/
  // 消息气泡时都生效;阻止浏览器默认查找以免误触原生 UI。
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const mod = e.metaKey || e.ctrlKey;
      if (mod && e.key.toLowerCase() === 'f') {
        if (activeMainTabId !== 'chat') return;
        const target = e.target as HTMLElement | null;
        if (target && target.closest('.code-editor-root, .file-explorer-root, .terminal-panel-root, .xterm')) return;
        if (messages.length === 0) return;
        e.preventDefault();
        setSearchOpen(true);
        // 下一帧再聚焦,等 input 挂载。
        requestAnimationFrame(() => searchInputRef.current?.focus());
      } else if (e.key === 'Escape') {
        if (searchOpen) {
          e.preventDefault();
          closeSearch();
          return;
        }
        if (confirmModal.open || editingSourceIndex != null) return;
        const target = e.target as HTMLElement | null;
        if (target && (target.tagName === 'INPUT' || target.tagName === 'TEXTAREA')) return;
        if (activeMainTabId !== 'chat') return;

        if (handleComposerEscape(e)) return;
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [searchOpen, messages.length, activeMainTabId]);

  // 落地态：对话为空就用 claude.ai 风格的居中落地页（无论是否已有 session id —
  // 新建会话、空的同步会话、空的历史会话都适用）。
  // 抑制条件：正在运行（isExecuting，绝对不允许把跑中的会话切成空白落地页）、正在拉历史（loading）、
  // restoring（刷新还原中）、已有 historyHint（无法加载、提示去 TUI/磁盘续聊）。
  const isExecuting = busy || busyRef.current || (activeIdRef.current ? (
    localTurnSessionsRef.current.has(activeIdRef.current) ||
    backgroundRunningSessionsRef.current.has(activeIdRef.current)
  ) : false);
  const isWelcomeSession =
    messages.length === 0 && !isExecuting && !historyHint && !restoring && !loading;
  isWelcomeSessionRef.current = isWelcomeSession;
  const landing = isWelcomeSession && activeMainTabId === 'chat';

  // 上报落地态给 App（决定是否显示会话标题头）。
  useEffect(() => {
    onLanding?.(landing);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [landing]);

  // 刷新/恢复完成后把首帧焦点交还对话输入框。终端面板只在用户主动打开时聚焦；
  // 这里做最后兜底：只要焦点还停在 body，就在首屏稳定后聚焦输入框。
  // 只执行一次，之后用户切会话/点终端都不再被本 effect 抢焦点。
  const initialComposerFocusPendingRef = useRef(true);
  useEffect(() => {
    if (!initialComposerFocusPendingRef.current || restoring || activeMainTabId !== 'chat') return;
    let cancelled = false;
    let attempts = 0;
    let raf = 0;
    const tryFocus = () => {
      if (cancelled || !initialComposerFocusPendingRef.current) return;
      const ta = textareaRef.current;
      if (!ta) {
        // 落地页与常规页会择一挂载同一个 inputBox：给首屏切换几帧时间。
        if (attempts++ < 12) raf = requestAnimationFrame(tryFocus);
        return;
      }
      const activeEl = document.activeElement;
      if (activeEl && activeEl !== document.body && activeEl !== document.documentElement) {
        // 用户/其它面板（例如终端）已经明确拿住焦点，绝不抢。
        initialComposerFocusPendingRef.current = false;
        return;
      }
      initialComposerFocusPendingRef.current = false;
      ta.focus({ preventScroll: true });
    };
    raf = requestAnimationFrame(tryFocus);
    return () => {
      cancelled = true;
      cancelAnimationFrame(raf);
    };
  }, [restoring, landing, sessionId, messages.length, activeMainTabId]);

  // 侧栏「技能」菜单选中 → 把 `/name ` 插入输入框（按 seq 去重，避免重复插入）。
  // replaceSkill=true 会先清除已有的技能前缀，避免反复选择时累加。
  const lastSkillSeqRef = useRef<number | null>(null);
  useEffect(() => {
    if (!skillInsert) return;
    if (lastSkillSeqRef.current === skillInsert.seq) return;
    lastSkillSeqRef.current = skillInsert.seq;
    insertAtCursor(`/${skillInsert.name} `, true);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [skillInsert]);

  // 落地页副标题：项目名 + 缩写路径（剥掉 Windows `\\?\` 扩展前缀）。
  const projName = pathBasename(effectiveWorkingDir);
  const projPath = displayPath(effectiveWorkingDir);

  // 输入框只渲染一份，按落地/常规两处择一挂载（避免两个 textarea 抢同一 ref）。
  // 用函数返回新 VNode：两个分支切换时绝不能复用同一个 VNode 实例，
  // 否则 Preact 可能把旧 DOM 节点搬到新父节点，造成输入区透明/内容重叠。
  const hasContextRing =
    Boolean(tokens) ||
    (contextLimit != null && Number.isFinite(contextLimit) && contextLimit > 0);
  const showDualTurnControls =
    (busy || isCompacting || recoveryPolicy.allowStop) &&
    recoveryPolicy.allowSend &&
    Boolean(input.trim() || pendingAttach.length > 0);
  const compactSingleLineCapacity = estimateCompactSingleLineCapacity({
    boxWidth:
      composerBoxWidth ||
      (typeof window !== 'undefined' ? Math.max(0, window.innerWidth - 18) : 0),
    hasContextRing,
    turnControlCount: showDualTurnControls ? 2 : 1,
  });
  const draftExceedsSingleLine = doesDraftExceedSingleLine(
    input,
    compactSingleLineCapacity,
    textareaRef.current
      ? (sample) => measureElementTextWidth(textareaRef.current!, sample)
      : undefined,
  );
  const isMobileComposerCompact = shouldMobileComposerBeCompact({
    usesSoftKeyboard: isTouchSoftKeyboardDevice(),
    softKeyboardOpen,
    composerFocused,
    draftExceedsSingleLine,
    hasAttachments: pendingAttach.length > 0,
    uploading,
    dragOver,
    hasAttachError: Boolean(attachError),
    hasInlineMenuOpen: slashOpen || atOpen || hashOpen || modeMenuOpen,
  });

  useLayoutEffect(() => {
    const box = inputBoxRef.current;
    if (!box) return;
    const syncWidth = () => {
      const next = box.clientWidth;
      if (next > 0) {
        setComposerBoxWidth((prev) => (Math.abs(prev - next) >= 1 ? next : prev));
      }
    };
    syncWidth();
    if (typeof ResizeObserver === 'function') {
      const observer = new ResizeObserver(syncWidth);
      observer.observe(box);
      return () => observer.disconnect();
    }
    window.addEventListener('resize', syncWidth);
    return () => window.removeEventListener('resize', syncWidth);
  }, [landing, activeMainTabId]);

  // 移动端单行胶囊 ↔ 多行卡片切换时同步 textarea 滚动与高度，
  // 避免短草稿缩回胶囊时偏移不可见或展开后停在旧高度。
  useLayoutEffect(() => {
    const ta = textareaRef.current;
    if (!ta) return;
    if (isMobileComposerCompact) {
      ta.scrollTop = 0;
      ta.scrollLeft = 0;
      return;
    }
    if (input) resizeComposer(ta);
    else collapseComposer(ta);
  }, [isMobileComposerCompact]);

  const renderInputBox = () => (
    <div
      ref={inputBoxRef}
      class={'input-box' + (dragOver ? ' drag-over' : '') + (isMobileComposerCompact ? ' is-mobile-compact' : '')}
      onFocusCapture={(e) => {
        const target = e.target;
        if (
          target instanceof Element &&
          target.closest('.btn-native-upload, .btn-stop, .btn-send, .composer-compact-tokens')
        ) {
          return;
        }
        setComposerFocused(true);
      }}
      onBlurCapture={(e) => {
        const next = e.relatedTarget as Node | null;
        if (next && e.currentTarget.contains(next)) return;
        setComposerFocused(false);
      }}
      onDragEnter={handleDragOver}
      onDragOver={handleDragOver}
      onDragLeave={handleDragLeave}
      onDrop={handleDrop}
    >
      {dragOver && (
        <div class="input-drop-hint" aria-hidden="true">{t('attach.dropHint')}</div>
      )}
      {uploading && uploadProgress && (
        <div class="input-upload-progress" role="status">
          <div class="input-upload-progress-label">
            {t('attach.uploading', {
              name: uploadProgress.fileName,
              current: String(uploadProgress.current),
              total: String(uploadProgress.total),
              percent: String(uploadProgress.percent),
            })}
          </div>
          <div class="input-upload-progress-track">
            <div
              class="input-upload-progress-fill"
              style={{ width: `${uploadProgress.percent}%` }}
            />
          </div>
        </div>
      )}
      {attachError && (
        <div class="input-attach-error" role="alert">
          <span>{attachError}</span>
          <button
            class="input-attach-error-close"
            onClick={() => setAttachError(null)}
            aria-label={t('attach.dismissError')}
          >
            ×
          </button>
        </div>
      )}
      <AttachmentTray attach={pendingAttach} onRemove={removePendingAttach} />
      {hashOpen && (
        <div class="at-popover">
          {hashLoading && <div class="at-loading">{t('atMention.loading')}</div>}
          {hashRows().map((row, i) => (
            <button type="button" key={row.kind + ':' + row.project.hash + ':' + (row.session?.id || '')}
              class={'at-row' + (i === hashIndex ? ' active' : '')}
              title={row.session?.name || row.project.name}
              onMouseEnter={() => setHashIndex(i)}
              onMouseDown={(e) => { e.preventDefault(); e.stopPropagation(); chooseHashRow(row); }}>
              <span class="at-icon">{row.kind === 'session' ? '·' : '&'}</span>
              <span class="at-name">{row.session?.name || row.project.name}</span>
            </button>
          ))}
        </div>
      )}
      {atOpen && (
        <AtMentionMenu
          rows={atRows}
          loading={atLoading}
          index={atIndex}
          dirPart={atDirPart}
          menuRef={atRef}
          onHover={setAtIndex}
          onChoose={chooseAtRow}
        />
      )}
      {slashOpen && (
        <SlashMenu
          skills={slashSkills ?? []}
          userCommands={slashUserCommands ?? []}
          query={slashQuery}
          skillsOnly={slashSkillsOnly}
          index={slashIndex}
          onHover={setSlashIndex}
          onSelect={insertSkill}
        />
      )}
      {/* 文本输入框主体：靠左对齐，单行起步随输入多行自适应 */}
      <textarea
        ref={textareaRef}
        class="message-input"
        dir="auto"
        rows={1}
        placeholder={t('chat.inputPlaceholder')}
        value={input}
        onInput={handleInput}
        onKeyDown={handleKeyDown}
        onPaste={handlePaste}
        onCopy={handleInputCopy}
      />

      {/* 底部功能栏：左侧上传附件，右侧紧凑元数据 + 模式选择 + 发送控制 */}
      <div class="input-footer">
        <div class="input-footer-primary">
          <input
            ref={nativeFileInputRef}
            type="file"
            multiple
            style={{ display: 'none' }}
            onChange={(e) => {
              const input = e.target as HTMLInputElement;
              if (input.files && input.files.length) {
                void addLocalFiles(input.files);
              }
              input.value = '';
            }}
          />
          <button
            type="button"
            class="btn-native-upload"
            onClick={() => nativeFileInputRef.current?.click()}
            title={t('chat.attachFiles')}
            aria-label={t('chat.attachFiles')}
          >
            <svg
              width="17"
              height="17"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              stroke-width="2"
              stroke-linecap="round"
              stroke-linejoin="round"
              aria-hidden="true"
            >
              <path d="m21.44 11.05-9.19 9.19a6 6 0 0 1-8.49-8.49l8.57-8.57A4 4 0 1 1 18 8.84l-8.59 8.57a2 2 0 0 1-2.83-2.83l8.49-8.48" />
            </svg>
          </button>
          <button
            type="button"
            class="btn-native-upload btn-attach-folder"
            onClick={() => {
              void pickDirectoryWithFallback({
                isLoopback: isLoopbackHost(window.location.hostname),
                inFlightRef: attachFolderPickInFlightRef,
                onPicked: (picked) => void attachVerifiedFolder(picked),
                onFallback: () => setAttachFolderPickerOpen(true),
              });
            }}
            title={t('chat.attachFolder')}
            aria-label={t('chat.attachFolder')}
          >
            <svg
              width="17"
              height="17"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              stroke-width="2"
              stroke-linecap="round"
              stroke-linejoin="round"
              aria-hidden="true"
            >
              <path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z" />
            </svg>
          </button>
          {attachFolderPickerOpen && typeof document !== 'undefined' && createPortal(
            <CwdPicker
              current={effectiveWorkingDir || '~'}
              title={t('attach.pickFolderTitle')}
              subtitle={t('attach.pickFolderSubtitle')}
              skipChangeDir
              includeHidden
              onPick={(picked) => {
                setAttachFolderPickerOpen(false);
                void attachVerifiedFolder(picked);
              }}
              onClose={() => setAttachFolderPickerOpen(false)}
            />,
            document.body,
          )}
          <ModelSelector
            value={provider}
            onChange={(p) => switchProvider(p)}
            onDefaultChange={followDefaultProvider}
            sessionId={sessionId ?? activeIdRef.current}
            sessionEffort={sessionEffort}
            sessionBudget={sessionBudget}
            localDraftEffort={!sessionId && !activeIdRef.current}
            sessionRequestParams={sessionRequestParams}
            onSessionRequestParamsChange={changeSessionRequestParams}
            onEffortChange={(effort, budget) =>
              rememberSessionEffort(sessionId ?? activeIdRef.current, effort, budget)
            }
            direction="up"
            variant="composer"
            openSignal={modelPickerOpenSignal}
            onCloseReturnFocus={() => {
              if (!isMobileComposer()) focusComposerSoon();
            }}
            onOpenModelConfig={onOpenModelConfig}
          />
        </div>

        <div class="input-footer-actions">
          <div class="composer-meta-group">
            {(activeIdRef.current ?? sessionId) && (
              <span class="composer-model-perf">
                <ModelPerfBadge sessionId={activeIdRef.current ?? sessionId} />
              </span>
            )}
            {(() => {
                const meter = buildComposerContextMeter(tokens, contextLimit, formatTokenMetric);
                const {
                  hasData,
                  hasUsage,
                  prompt,
                  completion,
                  cached,
                  isEstimated,
                  reasoning,
                  tool,
                  body,
                  turnOutput,
                  turnBillable,
                  turnBucketsKnown,
                  total,
                  limit: effectiveLimit,
                  pctOfLimit,
                  rawPctOfLimit,
                  overLimit,
                  pillLabel,
                  ring,
                  ringCenterLabel,
                } = meter;
                const displayPct = rawPctOfLimit ?? pctOfLimit ?? 0;
                const displayedRingLabel = overLimit && cached <= 0 ? '!' : ringCenterLabel;
                const stepPct = formatCacheHitRate(cached, prompt, isEstimated);
                const ringCircumference = 2 * Math.PI * 9;
                const ringUsedDash = ring.usedRatio != null ? ring.usedRatio * ringCircumference : 0;
                const ringCachedDash = ring.usedRatio != null ? ring.usedRatio * ring.cachedRatio * ringCircumference : 0;
                const billable = turnBillable;

                const promptStr = prompt.toLocaleString();
                const turnOutputStr = turnOutput.toLocaleString();
                const cachedStr = cached.toLocaleString();
                const reasoningStr = reasoning.toLocaleString();
                const toolStr = tool.toLocaleString();
                const bodyStr = body.toLocaleString();
                const totalStr = total.toLocaleString();
                const limitStr = effectiveLimit ? effectiveLimit.toLocaleString() : null;
                const billableStr = billable.toLocaleString();
                const breakdownTotal = contextBreakdown?.prompt ?? 0;
                const breakdownRows = contextBreakdown && breakdownTotal > 0
                  ? [
                      { key: 'system', color: '#6b7280', label: t('tokens.breakdownSystemPrompt'), value: contextBreakdown.systemPrompt },
                      { key: 'userPrompt', color: '#8b5cf6', label: t('tokens.breakdownUserPrompt'), value: contextBreakdown.userPrompt },
                      ...(contextBreakdown.skillsPrompt > 0
                        ? [{ key: 'skillsPrompt', color: '#ec4899', label: t('tokens.breakdownSkillsPrompt'), value: contextBreakdown.skillsPrompt }]
                        : []),
                      ...(contextBreakdown.mcpPrompt > 0
                        ? [{ key: 'mcpPrompt', color: '#14b8a6', label: t('tokens.breakdownMcpPrompt'), value: contextBreakdown.mcpPrompt }]
                        : []),
                      { key: 'toolDefs', color: '#0ea5e9', label: t('tokens.breakdownToolDefs'), value: contextBreakdown.toolDefs },
                      { key: 'userRequest', color: '#f59e0b', label: t('tokens.breakdownUserRequest'), value: contextBreakdown.userRequest },
                      { key: 'modelOutput', color: '#10a37f', label: t('tokens.breakdownModelOutput'), value: contextBreakdown.modelOutput },
                      { key: 'toolResult', color: '#3b82f6', label: t('tokens.breakdownToolResult'), value: contextBreakdown.toolResult },
                      { key: 'coldOther', color: '#a8a29e', label: t('tokens.breakdownColdOther'), value: contextBreakdown.coldSummary + contextBreakdown.other },
                    ]
                  : [];
                const breakdownPct = (value: number) => {
                  if (breakdownTotal <= 0) return '0';
                  const pct = (value / breakdownTotal) * 100;
                  if (pct <= 0) return '0';
                  return pct < 10 ? pct.toFixed(1) : String(Math.round(pct));
                };

                const tooltipLines: string[] = [
                  t('tokens.tooltipTitle'),
                  '──────────────────────────────',
                  `${t('tokens.inputLabel')}: ${promptStr}`,
                ];
                if (cached > 0) {
                  tooltipLines.push(
                    `${t('tokens.onlineCacheHit')}: ${cachedStr} (${stepPct})`,
                    isEstimated ? t('tokens.cacheEstimatedHint') : t('tokens.cacheHitHint'),
                  );
                }
                if (reasoning > 0) {
                  tooltipLines.push(t('tokens.reasoningTooltip', { n: reasoningStr }));
                }
                tooltipLines.push(
                  `${t('tokens.outputLabel')}: ${turnOutputStr}`,
                  t('tokens.totalTooltip', { total: totalStr }),
                );
                if (effectiveLimit) {
                  tooltipLines.push(
                    t('tokens.totalLimitTooltip', {
                      total: totalStr,
                      limit: limitStr ?? '',
                      pct: displayPct,
                    }),
                  );
                }
                tooltipLines.push(`${t('tokens.billableTokens')}: ${billableStr}`);

                return (
                  <div class={'composer-tokens-anchor' + (hasData ? '' : ' is-empty')}>
                    <button
                      ref={tokenTriggerRef}
                      type="button"
                      class={'footer-tokens composer-compact-tokens' + (showTokenDetails ? ' is-active' : '')}
                      disabled={!hasData}
                      title={hasData ? tooltipLines.join('\n') : undefined}
                      aria-label={t('tokens.popoverTitle')}
                      aria-haspopup="dialog"
                      aria-expanded={showTokenDetails}
                      onClick={(e) => {
                        e.stopPropagation();
                        setShowTokenDetails((v) => !v);
                      }}
                    >
                      <span
                        class={
                          'context-ring' +
                          (overLimit ? ' is-over-limit' : '') +
                          (isEstimated && cached > 0 ? ' is-estimated' : '')
                        }
                        aria-hidden="true"
                      >
                        <svg class="context-ring-svg" viewBox="0 0 24 24" width="24" height="24">
                          <circle class="context-ring-track" cx="12" cy="12" r="9" />
                          {ring.usedRatio != null && ringUsedDash > 0 ? (
                            <circle
                              class="context-ring-used"
                              cx="12"
                              cy="12"
                              r="9"
                              stroke-dasharray={`${ringUsedDash} ${ringCircumference}`}
                            />
                          ) : null}
                          {ringCachedDash > 0 ? (
                            <circle
                              class="context-ring-cachedArc"
                              cx="12"
                              cy="12"
                              r="9"
                              stroke-dasharray={`${ringCachedDash} ${ringCircumference}`}
                            />
                          ) : null}
                        </svg>
                        <span class={'context-ring-center' + (displayedRingLabel.length >= 3 ? ' is-compact' : '')}>{displayedRingLabel}</span>
                      </span>
                      <span class={'token-pill token-total' + (overLimit ? ' is-over-limit' : '')}>
                        <span>{pillLabel}</span>
                      </span>
                    </button>

                    {showTokenDetails && hasData && typeof document !== 'undefined' && createPortal(
                      <div
                        class="token-details-popover"
                        ref={tokenPopoverRef}
                        role="dialog"
                        aria-label={t('tokens.popoverTitle')}
                        style={tokenPopoverPos ?? { position: 'fixed', visibility: 'hidden' }}
                        onClick={(e) => e.stopPropagation()}
                      >
                        <div class="token-popover-header">
                          <div class="token-popover-title">
                            <span>{t('tokens.popoverTitle')}</span>
                          </div>
                          <div class="token-popover-header-actions">
                            {onOpenContextConfig && (
                              <button
                                type="button"
                                class="model-header-config-btn token-popover-config-btn"
                                onMouseDown={(e) => e.stopPropagation()}
                                onClick={(e) => {
                                  e.preventDefault();
                                  e.stopPropagation();
                                  setShowTokenDetails(false);
                                  onOpenContextConfig();
                                }}
                                title={t('settings.tabContext')}
                                aria-label={t('settings.tabContext')}
                              >
                                <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                                  <circle cx="12" cy="12" r="3" />
                                  <path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l-.06-.06A1.65 1.65 0 0 0 4.68 15a1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06A1.65 1.65 0 0 0 9 4.68a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06A1.65 1.65 0 0 0 19.4 9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z" />
                                </svg>
                                <span>{t('settings.menuCompaction')}</span>
                              </button>
                            )}
                            <button
                              type="button"
                              class="token-popover-close"
                              onClick={(e) => {
                                e.stopPropagation();
                                setShowTokenDetails(false);
                              }}
                              title={t('tokens.close')}
                              aria-label={t('tokens.close')}
                            >
                              ✕
                            </button>
                          </div>
                        </div>

                        {effectiveLimit && (
                          <div class={'token-popover-progress-box' + (overLimit ? ' is-over-limit' : '')}>
                            <div class="token-popover-progress-labels">
                              <span class="token-popover-progress-title">
                                {t('tokens.contextProgressTitle')}
                              </span>
                              <span class="token-popover-progress-val">
                                {totalStr} / {limitStr}
                              </span>
                            </div>
                            <div class="token-popover-progress-track">
                              <div
                                class="token-popover-progress-fill"
                                style={{
                                  width: pctOfLimit && pctOfLimit > 0
                                    ? `${Math.min(100, Math.max(2, pctOfLimit))}%`
                                    : '0%',
                                  backgroundColor:
                                    overLimit || (pctOfLimit ?? 0) > 85
                                      ? '#ef4444'
                                      : (pctOfLimit ?? 0) > 65
                                      ? '#f59e0b'
                                      : 'var(--app-brand-accent, #10a37f)',
                                }}
                              />
                              <span class="token-popover-progress-pct">{displayPct}%</span>
                            </div>
                          </div>
                        )}

                        <div class="token-popover-grid">
                          <div class="token-popover-row">
                            <div class="token-popover-row-left">
                              <span class="token-row-label">{t('tokens.inputLabel')}</span>
                            </div>
                            <span class="token-popover-row-val">{promptStr}</span>
                          </div>

                          {breakdownRows.length > 0 && (
                            <div class="token-popover-breakdown">
                              <div class="token-breakdown-bar" aria-hidden="true">
                                {breakdownRows.filter((row) => row.value > 0).map((row) => (
                                  <span
                                    key={row.key}
                                    class="token-breakdown-seg"
                                    style={{
                                      width: `${(row.value / breakdownTotal) * 100}%`,
                                      backgroundColor: row.color,
                                    }}
                                  />
                                ))}
                              </div>
                              <div class="token-breakdown-list">
                                {breakdownRows.map((row) => (
                                  <div class="token-breakdown-row" key={row.key}>
                                    <span class="token-breakdown-dot" style={{ backgroundColor: row.color }} />
                                    <span class="token-breakdown-label">{row.label}</span>
                                    <span class="token-breakdown-val">{row.value.toLocaleString()}</span>
                                    <span class="token-breakdown-pct">{breakdownPct(row.value)}%</span>
                                  </div>
                                ))}
                              </div>
                            </div>
                          )}

                          <div class="token-popover-row">
                            <div class="token-popover-row-left">
                              <span class="token-row-label">{t('tokens.outputLabel')}</span>
                            </div>
                            <div class="token-popover-row-val-group">
                              <span class="token-popover-row-val">{turnOutputStr}</span>
                              {turnOutput > 0 && turnBucketsKnown && (
                                <span class="token-popover-row-sub">
                                  {t('tokens.toolBodyReasoning', { tool: toolStr, body: bodyStr, reasoning: reasoningStr })}
                                </span>
                              )}
                            </div>
                          </div>

                          {cached > 0 && (
                            <div
                              class="token-popover-row is-cached"
                              title={isEstimated ? t('tokens.cacheEstimatedHint') : t('tokens.cacheHitHint')}
                            >
                              <div class="token-popover-row-left">
                                <span class="token-row-label">{t('tokens.onlineCacheHit')}</span>
                              </div>
                              <span
                                class={'token-popover-row-val token-cache-val' + (isEstimated ? ' is-estimated' : ' is-hit')}
                              >
                                <span>{cachedStr}</span>
                                <span class="token-cache-sep" aria-hidden="true" />
                                <span>{stepPct}</span>
                              </span>
                            </div>
                          )}

                          <div class="token-popover-row is-billable">
                            <div class="token-popover-row-left">
                              <span class="token-row-label">{t('tokens.billableTokens')}</span>
                            </div>
                            <span class="token-popover-row-val">{billableStr}</span>
                          </div>
                        </div>

                        {sessionId && (
                          <button
                            type="button"
                            class="token-popover-compact"
                            disabled={busy || isCompacting || !hasUsage}
                            title={busy ? t('cmd.session.busy') : t('tokens.compactAction')}
                            onClick={(e) => {
                              e.stopPropagation();
                              // 压缩会整段替换转录并重排输入区：先收起带 backdrop-filter
                              // 的浮层，避免 WebView2 残留合成层遮住输入区/造成重叠。
                              setShowTokenDetails(false);
                              // Same path as the `/compact` slash command: the HIGH-QUALITY
                              // compaction (recent window kept verbatim + anchored LLM
                              // summary + verbatim artifact archive), not the cheap stub.
                              void slashHandlers.execServerCommand('compact', '');
                            }}
                          >
                            <span>{t('tokens.compactAction')}</span>
                          </button>
                        )}
                      </div>,
                      document.body,
                    )}
                  </div>
                );
            })()}
          </div>

          <ModeSelector
            value={modeState.displayMode}
            disabled={Boolean(modeState.pendingMode)}
            globalEnabled={globalModeEnabled}
            onToggleGlobal={toggleGlobalMode}
            onOpenModeSettings={onOpenModeSettings}
            onOpenChange={setModeMenuOpen}
            onChange={(m) => switchMode(m)}
          />
          <div class="input-turn-controls">
            {busy || isCompacting || recoveryPolicy.allowStop ? (
              <>
                {recoveryPolicy.allowSend && (input.trim() || pendingAttach.length > 0) && (
                  <button
                    class="btn-send"
                    onClick={sendMessage}
                    disabled={Boolean(modeState.pendingMode) || uploading}
                    title={`${t('chat.queue')} · ${t('chat.steerCardShortcut')}`}
                    aria-label={t('chat.queue')}
                  >
                    ↑
                  </button>
                )}
                <button class={'btn-stop' + (escStopArmed ? ' esc-stop-armed' : '')} onClick={() => void handleStop()} title={t('chat.stop')} aria-label={t('chat.stop')}>
                  <span class="stop-square" />
                </button>
              </>
            ) : (
              <button
                class="btn-send"
                onClick={sendMessage}
                disabled={!recoveryPolicy.allowSend || Boolean(modeState.pendingMode) || uploading || (!input.trim() && pendingAttach.length === 0)}
                title={recoveryPolicy.allowSend ? t('chat.send') : t('chat.recoveryBlocked')}
                aria-label={recoveryPolicy.allowSend ? t('chat.send') : t('chat.recoveryBlocked')}
              >
                ↑
              </button>
            )}
          </div>
        </div>
      </div>
    </div>
  );

  // 落地页快捷提示胶囊：点击把文本填入输入框并聚焦（不自动发送，便于二次编辑）。
  const quickChips: { label: string; insert: string }[] = [
    { label: t('chat.chipReview'), insert: '/review ' },
    { label: t('chat.chipExplain'), insert: t('chat.chipExplain') },
    { label: t('chat.chipTest'), insert: t('chat.chipTest') },
  ];
  function fillInput(text: string) {
    setInput(text);
    requestAnimationFrame(() => {
      const ta = textareaRef.current;
      if (!ta) return;
      ta.focus();
      const pos = text.length;
      ta.setSelectionRange(pos, pos);
      resizeComposer(ta);
    });
  }

  if (landing) {
    return (
      <>
        <div
          ref={stageRef}
          class={'chat-stage' + (isRightPanelVisible ? ' has-right-panel' : '') + (!isRightPanelVisible ? ' has-rail' : '')}
          onDragOver={handleMainStageDragOver as any}
          onDrop={handleMainStageDrop as any}
        >
          <div class="chat-main-column">
            <div class="chat-landing">
              <div class="landing-inner">
                <div class="landing-brand">
                  <span class="landing-brand-name">JeikCode</span>
                </div>
                <div class="landing-tagline">{t('chat.greeting')}</div>
                {cwd && (
                  <div class="landing-cwd" title={cwd}>
                    <span class="landing-cwd-label">
                      {t('chat.sessionCwd', { path: '' }).trim()}
                    </span>
                    <span class="landing-cwd-path">{cwd}</span>
                  </div>
                )}
                <div class="landing-input">
                  {renderInputBox()}
                </div>
                <div class="landing-chips">
                  {quickChips.map((c) => (
                    <button key={c.label} class="landing-chip" onClick={() => fillInput(c.insert)}>
                      {c.label}
                    </button>
                  ))}
                </div>
              </div>
            </div>
          </div>

          {/* 右侧检查器：面板 + 折叠浮动条（两个画布共用同一实现，禁止再内联复制） */}
          <RightInspector
            tab={rightPanelTab}
            onTabChange={setRightPanelTab}
            onSelectTab={(next) => {
              setRightPanelTab(next);
              setRightPanelCollapsed(false);
            }}
            collapsed={rightPanelCollapsed}
            onCollapse={() => setRightPanelCollapsed(true)}
            modelPerfSessionId={activeIdRef.current ?? sessionId}
            counts={{
              questions: turnNavItems.length,
              git: gitChangedCount,
              terminal: terminalCount,
              preview: previewCount,
            }}
                        onResizeStart={handleResizerPointerDown}
            turnNav={{
              items: turnNavItems,
              filtered: filteredTurnNavItems,
              activeId: activeTurnId,
              query: turnNavQuery,
              onQueryChange: setTurnNavQuery,
              onJump: jumpToTurn,
            }}
            git={{
              cwd: effectiveWorkingDir,
              sessionId: activeSession?.id || sessionId || undefined,
              refreshTrigger: gitRefreshTrigger,
              onBranchChanged: () => {
                setGitRefreshTrigger((n) => n + 1);
                onCwdChanged?.(effectiveWorkingDir || '');
              },
              onOpenFileDiff: handleOpenFileDiff,
              onOpenWorkingDiff: handleOpenWorkingDiff,
            }}
            workingDir={effectiveWorkingDir || cwd}
            onTerminalCountChange={setTerminalCount}
            onPreviewCountChange={setPreviewCount}
            eyeDragOver={eyeDragOver}
            onEyeDragOver={handleEyeDragOver}
            onEyeDragLeave={handleEyeDragLeave}
            onEyeDrop={handleEyeDrop}
            rail={{
              top: widgetPos.top,
              edge: widgetPos.edge,
              offset: widgetPos.offset,
              onDragStart: handleWidgetMouseDown,
            }}
          />
        </div>

        {globalPreviewImage && (
          <ImageLightbox
            src={globalPreviewImage}
            images={previewGallery}
            onNavigate={setGlobalPreviewImage}
            onClose={() => {
              setGlobalPreviewImage(null);
              setPreviewGallery([]);
            }}
          />
        )}
      {confirmModal.open && (
          <ConfirmDialog
            title={confirmModal.title}
            body={confirmModal.body}
            confirmLabel={confirmModal.confirmLabel ?? t('confirm.confirmBtn')}
            cancelLabel={confirmModal.cancelLabel ?? t('common.cancel')}
            danger={confirmModal.danger ?? true}
            icon={confirmModal.icon}
            onConfirm={confirmModal.onConfirm}
            onClose={() => setConfirmModal((prev) => ({ ...prev, open: false }))}
          />
        )}
      </>
    );
  }

  // The live document is cleared by terminal settlement. Do not hide a fully
  // completed list earlier: the model may still be running and can update it.
  const panelItems = liveTodoPanelItems(activeTodos);
  const stickyTodoPanel = panelItems
    ? <SessionTodoPanel items={panelItems} />
    : null;
  const showTodoDock = stickyTodoPanel !== null;
  const showTaskDock = sessionTasks.length > 0;
  const stickyBottomDock =
    showTodoDock || showTaskDock ? (
      <div class={'chat-bottom-dock' + (showTodoDock && showTaskDock ? ' has-both' : '')}>
        {stickyTodoPanel}
        {showTaskDock && (
          <RunningTasksPanel
            tasks={sessionTasks}
            configuredMaxTimeoutSecs={configuredMaxTimeoutSecs}
            nextPulseAtMs={nextPulseAtMs}
            pulseIntervalSecs={pulseIntervalSecs}
            killingIds={killingTaskIds}
            highlightedTaskId={highlightedTaskId}
            locateVersion={dockLocateVersion}
            onOpenLog={(task) =>
              taskActionsValue.openTaskLog({
                taskId: task.task_id,
                sessionId: sessionId ?? activeIdRef.current ?? undefined,
                command: task.command,
                kind: task.kind,
                logPath: task.log_path,
                pty: task.pty,
                inputOwner: task.input_owner,
              })
            }
            onKill={(taskId) => void handleKillSessionTask(taskId)}
          />
        )}
      </div>
    ) : null;

  // 「向上展开」只有在真能翻页时才渲染：可见性与动作共用 `canLoadOlder`，
  // 绝不再出现「到顶了还显示还有 N 条、点下去没反应」的幽灵卡片。
  const canPageOlder = canLoadOlder({
    hasOlder,
    offset: historyOffsetRef.current,
    headSeq: oldestAuthenticServerSeq(messages),
  });

  // 按轮次一次性缓存复制正文映射与最后助手位置索引（O(N) 一次扫描），避免流式分片或状态变化时重复全量拼接
  const messageFullTextCacheRef = useRef(new WeakMap<Message, string>());
  const { turnLastTexts, turnAllTexts, lastInTurnSet, lastNonSystemIdx } = useMemo(() => {
    const lastTexts = new Map<number, string>();
    const allTexts = new Map<number, string>();
    const fullTextCache = messageFullTextCacheRef.current;
    const getCachedFullText = (m: Message): string => {
      let cached = fullTextCache.get(m);
      if (cached === undefined) {
        cached = messageFullText(m);
        fullTextCache.set(m, cached);
      }
      return cached;
    };

    const flushTurn = (
      from: number,
      to: number,
      textParts: string[],
      turnMsgs: Message[],
      lastToolName: string | null,
    ) => {
      // 只有整轮完全没有正文 text 时才回退到 messageFullText（且按不可变 Message 对象 WeakMap 缓存），
      // 避免每个流式字符都对所有历史工具调用做双遍 JSON.parse/stringify 导致主线程卡死。
      const targetList =
        textParts.length > 0
          ? textParts
          : turnMsgs.map(getCachedFullText).filter(Boolean);
      let lastText = targetList.length > 0 ? targetList[targetList.length - 1] : '';
      if (targetList.length >= 2 && lastToolName && isTodoTool(lastToolName)) {
        const post = targetList[targetList.length - 1];
        const pre = targetList[targetList.length - 2];
        const isAsymmetric =
          pre.trim().length > post.trim().length &&
          (pre.trim().length >= 150 || pre.trim().length >= post.trim().length * 2);
        if (isAsymmetric) lastText = pre;
      }
      const allText = targetList.join('\n\n');
      for (let j = from; j < to; j++) {
        lastTexts.set(j, lastText);
        allTexts.set(j, allText);
      }
    };

    let start = -1;
    let textParts: string[] = [];
    let turnMsgs: Message[] = [];
    let lastToolName: string | null = null;
    for (let i = 0; i < messages.length; i++) {
      if (messages[i].role === 'assistant') {
        if (start < 0) start = i;
        turnMsgs.push(messages[i]);
        for (const p of messages[i].parts) {
          if (p.kind === 'text' && p.text.trim()) {
            textParts.push(p.text);
          } else if (p.kind === 'tool' && p.tool?.name) {
            lastToolName = p.tool.name;
          }
        }
      } else if (messages[i].role === 'user' && !messages[i].systemEvent) {
        if (start >= 0) {
          flushTurn(start, i, textParts, turnMsgs, lastToolName);
          start = -1;
          textParts = [];
          turnMsgs = [];
          lastToolName = null;
        }
      }
    }
    if (start >= 0) {
      flushTurn(start, messages.length, textParts, turnMsgs, lastToolName);
    }

    const { lastInTurnSet: lastInTurn, lastNonSystemIdx } = collectTurnAssistantEnds(messages);

    return {
      turnLastTexts: lastTexts,
      turnAllTexts: allTexts,
      lastInTurnSet: lastInTurn,
      lastNonSystemIdx,
    };
  }, [messages]);

  const projectedTimeline = useMemo(
    () =>
      processDisplayMode === 'key_details'
        ? projectTimelineForKeyDetails(visibleMessages, {
            busy,
            lastNonSystemIdx,
            searchTrim: searchOpen ? searchTrim : '',
          })
        : null,
    [processDisplayMode, visibleMessages, busy, lastNonSystemIdx, searchOpen, searchTrim],
  );

  return (
    <TaskActionsContext.Provider value={taskActionsValue}>
      <>
      <div
        ref={stageRef}
        class={'chat-stage' + (isRightPanelVisible ? ' has-right-panel' : '') + (!isRightPanelVisible ? ' has-rail' : '') + (activeMainTabId !== 'chat' ? ' is-editor-mode' : '')}
        onDragOver={handleMainStageDragOver as any}
        onDrop={handleMainStageDrop as any}
      >
      {/* Main chat / editor stage column */}
      <div class="chat-main-column">
        {/* Message timeline */}
        <div
          class={'messages-container' + (busy ? ' is-busy' : '') + (searchOpen ? ' is-search-open' : '')}
          tabIndex={-1}
          ref={attachTimeline}
          style={activeMainTabId !== 'chat' ? { display: 'none' } : undefined}
          onScroll={syncTurnNavFromScroll}
        >
        <div class="timeline-inner">
        {messages.length === 0 && !historyHint && !restoring && (loading || isExecuting) && (
          <div class="messages-empty messages-loading" role="status" aria-live="polite">
            <span class="codex-shimmer-status">{t('chat.loadingOlder')}</span>
          </div>
        )}

        {messages.length === 0 && historyHint && (
          <div class="messages-empty">
            <div>
              {historyHint}
              <div class="sub">{t('chat.continueHint')}</div>
            </div>
          </div>
        )}

        {messages.length > 0 && historyHint && (
          <div class="history-banner" role="status">
            {historyHint}
          </div>
        )}

        {hasOlder && canPageOlder && (() => {
          // 只报「还没上画布的提问数」；已到顶时计数归零，绝不出现“还有 3 个”却点不动。
          const remaining = Math.max(0,
            turnOutline.length > 0
              ? unloadedTurnCount
              : visibleOlderRemainingCount(
                  historyOffsetRef.current,
                  turnOutlineRef.current[0]?.index,
                ),
          );
          return (
            <div class="history-load-older">
              <button
                type="button"
                class="history-load-older-btn"
                disabled={loadingOlder}
                onClick={() => void loadOlderMessages()}
              >
                {loadingOlder
                  ? t('chat.loadingOlder')
                  : remaining > 0
                    ? t('chat.loadOlder', { n: String(remaining) })
                    : t('chat.loadOlderNoCount')}
              </button>
            </div>
          );
        })()}

        {(() => {
          const currentSidForRow = sessionId ?? activeIdRef.current ?? '';
          const isCompactingRow =
            isCompacting || (!!currentSidForRow && compactingSessionsRef.current.has(currentSidForRow));
          const isSleepingRow =
            isSleeping || (!!currentSidForRow && sleepingSessionsRef.current.has(currentSidForRow));

          const renderUserEntry = (msg: Message, origIdx: number) => {
            const setMatchRef = (el: HTMLElement | null) => { matchRefs.current[origIdx] = el; };
            const isActiveSearchMatch = searchOpen && searchTrim ? (origIdx === matchPositions[matchIdx]) : false;
            if (msg.systemEvent) {
              return (
                <SystemEventCard
                  key={msg.id ?? origIdx}
                  msg={msg}
                  sessionId={currentSidForRow || undefined}
                  search={search}
                  isActiveSearchMatch={isActiveSearchMatch}
                  cardRef={setMatchRef}
                />
              );
            }
            const timeLabel = formatMsgTime(msg.ts, t);
            const timeFull = formatMsgTimeFull(msg.ts);
            const turnIndex = msg.sourceIndex ?? historyOffsetRef.current + origIdx;
            const anchorId = turnNavId(msg.id ?? msg.clientInputId, turnIndex);
            const readOnlyBubble = msg.readOnly === true || busy;
            const isEditing = !readOnlyBubble && editingSourceIndex === turnIndex;
            const hasActiveDraft = isEditing && bubbleEditDraft?.sourceIndex === turnIndex;
            return (
              <UserMessageView
                key={anchorId ?? turnIndex}
                msg={msg}
                anchorId={anchorId}
                turnNavIdx={turnIndex}
                searchRef={setMatchRef}
                timeLabel={timeLabel}
                timeFull={timeFull}
                search={search}
                isActiveSearchMatch={isActiveSearchMatch}
                isEditing={isEditing}
                escCancelEdit={escUndoEnabled}
                draftText={hasActiveDraft ? bubbleEditDraft.text : undefined}
                draftImages={hasActiveDraft ? bubbleEditDraft.images : undefined}
                draftModel={hasActiveDraft ? bubbleEditDraft.selectedModel : undefined}
                onDraftChange={(draftText, draftImages, draftModel) => {
                  handleBubbleDraftChange(turnIndex, draftText, draftImages, draftModel);
                }}
                onStartEdit={readOnlyBubble ? undefined : () => {
                  const initDraft: BubbleEditDraft = {
                    sourceIndex: turnIndex,
                    messageId: msg.id,
                    text: messageText(msg),
                    images: msg.images || [],
                    selectedModel: provider || defaultProviderName() || undefined,
                  };
                  setEditingSourceIndex(turnIndex);
                  setBubbleEditDraft(initDraft);
                  const sid = activeIdRef.current || sessionId || activeSession?.id;
                  if (sid) saveBubbleEditDraft(sid, initDraft);
                }}
                onCancelEdit={() => {
                  setEditingSourceIndex(null);
                  setBubbleEditDraft(null);
                  const sid = activeIdRef.current || sessionId || activeSession?.id;
                  if (sid) clearBubbleEditDraft(sid);
                }}
                onSaveRewrite={readOnlyBubble ? undefined : (newText, newImages) => void handleSaveRewrite(turnIndex, newText, newImages, msg.id)}
                onRollbackSubmit={readOnlyBubble ? undefined : (newText, newImages, tempModel) => void handleRollbackSubmit(turnIndex, newText, newImages, tempModel, msg.id)}
                onFork={!busy && Boolean(msg.id) ? (el) => openForkForUserMessage(el, turnIndex, messageText(msg), msg.id) : undefined}
                onDelete={readOnlyBubble ? undefined : () => void handleDeleteUserMessage(turnIndex, messageText(msg), msg.id)}
                models={modelCatalog}
                currentModel={provider || defaultProviderName() || ''}
                disabled={busy}
                cwd={effectiveWorkingDir || cwd}
              />
            );
          };

          const renderSystemEntry = (msg: Message, origIdx: number) => {
            const setMatchRef = (el: HTMLElement | null) => { matchRefs.current[origIdx] = el; };
            const isActiveSearchMatch = searchOpen && searchTrim ? (origIdx === matchPositions[matchIdx]) : false;
            const noticePart = msg.parts.find(
              (p): p is Extract<MsgPart, { kind: 'notice' }> => p.kind === 'notice',
            );
            const fullText = msg.parts.map((p) => (p.kind === 'notice' ? p.text : '')).join('');
            const isCompactMarker =
              noticePart?.noticeKind === 'compaction' ||
              (typeof msg.id === 'string' && msg.id.startsWith('compact:'));
            if (isCompactMarker) {
              return (
                <div
                  key={msg.id ?? origIdx}
                  id={msg.id}
                  ref={setMatchRef}
                  role="note"
                  class={
                    'compaction-marker-row' +
                    (isActiveSearchMatch ? ' is-active-search-match' : '')
                  }
                >
                  <span class="compaction-marker-line" aria-hidden="true" />
                  <span class="compaction-marker-text">{highlightText(fullText, search)}</span>
                  <span class="compaction-marker-line" aria-hidden="true" />
                </div>
              );
            }
            return (
              <NoticeCard
                key={msg.id ?? origIdx}
                text={fullText}
                kind={noticePart?.noticeKind}
                severity={noticePart?.severity}
                status={noticePart?.status}
                search={search}
                className={`command-output ${isActiveSearchMatch ? 'is-active-search-match' : ''}`}
                searchRef={setMatchRef}
              />
            );
          };

          const renderStandaloneAssistant = (msg: Message, origIdx: number, isLast: boolean) => {
            const setMatchRef = (el: HTMLElement | null) => { matchRefs.current[origIdx] = el; };
            const timeLabel = formatMsgTime(msg.ts, t);
            const timeFull = formatMsgTimeFull(msg.ts);
            const isActiveSearchMatch = searchOpen && searchTrim ? (origIdx === matchPositions[matchIdx]) : false;
            const isLastInTurn = lastInTurnSet.has(origIdx);
            const userTs = precedingUserTs(messages, origIdx);
            const liveAnchor =
              isLastInTurn && busy && isLast
                ? resolveLiveElapsedAnchor({
                    compacting: isCompactingRow,
                    compactionStartedAt,
                    turnStartedAt,
                    userTs,
                  })
                : undefined;
            const doneTotal = resolveDoneTurnElapsedMs({
              isLastInTurn,
              isTailNonSystem: origIdx === lastNonSystemIdx,
              busy,
              userTs,
              endTs: msg.ts,
              elapsedMs: msg.elapsedMs,
              elapsedAuthoritative: msg.elapsedAuthoritative,
            });
            return (
              <AssistantMessageView
                key={msg.id ?? origIdx}
                msg={msg}
                isLast={isLast}
                busy={busy}
                lastIdx={lastIdx}
                isLastInTurn={isLastInTurn}
                turnLastText={turnLastTexts.get(origIdx) ?? ''}
                turnAllText={turnAllTexts.get(origIdx) ?? ''}
                searchRef={setMatchRef}
                timeLabel={isLastInTurn ? timeLabel : undefined}
                timeFull={isLastInTurn ? timeFull : undefined}
                liveAnchorMs={liveAnchor}
                livePausedAtMs={turnTimerPause.pausedSinceMs}
                livePausedOffsetMs={turnTimerPause.accumulatedPausedMs}
                turnTotalMs={doneTotal}
                isCompacting={isCompactingRow}
                isSleeping={isSleepingRow}
                search={search}
                isActiveSearchMatch={isActiveSearchMatch}
                onRegenerate={msg.readOnly !== true && isLastInTurn && !busy ? () => void handleRegenerateAssistant(msg.sourceIndex ?? origIdx, origIdx, msg.id) : undefined}
                onFork={isLastInTurn && !busy && Boolean(msg.id) ? (el: HTMLElement) => openForkForAssistantMessage(el, msg.sourceIndex ?? origIdx, origIdx, msg.id) : undefined}
                onDelete={msg.readOnly !== true && isLastInTurn && !busy ? () => void handleDeleteAssistantMessage(msg.sourceIndex ?? origIdx, origIdx, msg.id) : undefined}
                cwd={effectiveWorkingDir || cwd}
              />
            );
          };

          if (projectedTimeline) {
            const lastProjIdx = projectedTimeline.length - 1;
            return projectedTimeline.map((item, idx) => {
              if (item.kind === 'user') return renderUserEntry(item.entry.msg, item.entry.origIdx);
              if (item.kind === 'system_event') return renderUserEntry(item.entry.msg, item.entry.origIdx);
              if (item.kind === 'system') return renderSystemEntry(item.entry.msg, item.entry.origIdx);
              if (item.kind === 'assistant_standalone') {
                return renderStandaloneAssistant(item.entry.msg, item.entry.origIdx, idx === lastProjIdx);
              }
              const footerMsg = item.footerEntry.msg;
              const footerOrigIdx = item.footerEntry.origIdx;
              const isLastInTurn = lastInTurnSet.has(footerOrigIdx);
              const userTs = precedingUserTs(messages, footerOrigIdx);
              const timeLabel = formatMsgTime(footerMsg.ts, t);
              const timeFull = formatMsgTimeFull(footerMsg.ts);
              const liveAnchor =
                isLastInTurn && item.isLive && busy
                  ? resolveLiveElapsedAnchor({
                      compacting: isCompactingRow,
                      compactionStartedAt,
                      turnStartedAt,
                      userTs,
                    })
                  : undefined;
              const doneTotal = resolveDoneTurnElapsedMs({
                isLastInTurn,
                isTailNonSystem: footerOrigIdx === lastNonSystemIdx,
                busy,
                userTs,
                endTs: footerMsg.ts,
                elapsedMs: footerMsg.elapsedMs,
                elapsedAuthoritative: footerMsg.elapsedAuthoritative,
              });
              return (
                <TurnKeyDetailsView
                  key={item.key}
                  segment={item}
                  isLastVisibleTurn={idx === lastProjIdx}
                  isLastInTurn={isLastInTurn}
                  busy={busy}
                  timeLabel={isLastInTurn ? timeLabel : undefined}
                  timeFull={isLastInTurn ? timeFull : undefined}
                  liveAnchorMs={liveAnchor}
                  livePausedAtMs={turnTimerPause.pausedSinceMs}
                  livePausedOffsetMs={turnTimerPause.accumulatedPausedMs}
                  turnTotalMs={doneTotal}
                  turnLastText={turnLastTexts.get(footerOrigIdx) ?? ''}
                  turnAllText={turnAllTexts.get(footerOrigIdx) ?? ''}
                  isCompacting={isCompactingRow}
                  isSleeping={isSleepingRow}
                  search={search}
                  sessionId={currentSidForRow || undefined}
                  onRegisterMatchRef={(origIdx, el) => {
                    matchRefs.current[origIdx] = el;
                  }}
                  onRegenerate={
                    footerMsg.readOnly !== true && isLastInTurn && !busy
                      ? () => void handleRegenerateAssistant(footerMsg.sourceIndex ?? footerOrigIdx, footerOrigIdx, footerMsg.id)
                      : undefined
                  }
                  onFork={
                    isLastInTurn && !busy && Boolean(footerMsg.id)
                      ? (el) => openForkForAssistantMessage(el, footerMsg.sourceIndex ?? footerOrigIdx, footerOrigIdx, footerMsg.id)
                      : undefined
                  }
                  onDelete={
                    footerMsg.readOnly !== true && isLastInTurn && !busy
                      ? () => void handleDeleteAssistantMessage(footerMsg.sourceIndex ?? footerOrigIdx, footerOrigIdx, footerMsg.id)
                      : undefined
                  }
                  cwd={effectiveWorkingDir || cwd}
                />
              );
            });
          }

          return visibleMessages.map(({ msg, origIdx }, idx) => {
            if (msg.role === 'user') return renderUserEntry(msg, origIdx);
            if (msg.role === 'system') return renderSystemEntry(msg, origIdx);
            return renderStandaloneAssistant(msg, origIdx, idx === lastVisibleIdx);
          });
        })()}

        {/* Working / Compacting is transient UI, not a canvas record: the standalone
            row is only the fallback for the case where the streaming assistant bubble
            cannot carry the marker itself. Rendering both produced two
            "Compacting..." lines. */}
        {(() => {
          const currentSid = sessionId ?? activeIdRef.current ?? '';
          const isCompactingCurrent =
            isCompacting || (!!currentSid && compactingSessionsRef.current.has(currentSid));
          const isSleepingCurrent =
            isSleeping || (!!currentSid && sleepingSessionsRef.current.has(currentSid));
          // 压缩/休眠标记优先由「最后一行」的 live 助手块承担；若末尾为用户消息或独立系统通知，
          // 则由独立 StatusRow 兜底，保证全画面始终最多只有一行状态提示。
          let lastVisibleRole: 'user' | 'assistant' | 'system' | undefined;
          if (projectedTimeline && projectedTimeline.length > 0) {
            const lastProj = projectedTimeline[projectedTimeline.length - 1]!;
            if (lastProj.kind === 'assistant_turn') {
              lastVisibleRole = lastProj.isLive ? 'assistant' : 'system';
            } else if (lastProj.kind === 'assistant_standalone') {
              lastVisibleRole = 'assistant';
            } else if (lastProj.kind === 'system') {
              lastVisibleRole = 'system';
            } else {
              lastVisibleRole = 'user';
            }
          } else {
            lastVisibleRole = visibleMessages[visibleMessages.length - 1]?.msg.role;
          }
          let lastRole: 'user' | 'assistant' | 'system' | undefined;
          for (let i = visibleMessages.length - 1; i >= 0; i--) {
            const entry = visibleMessages[i]!.msg;
            if (entry.role !== 'system' && !(entry.role === 'user' && entry.systemEvent)) {
              lastRole = entry.role;
              break;
            }
          }
          const mode = standaloneStatusMode({
            compacting: isCompactingCurrent,
            sleeping: isSleepingCurrent,
            busy,
            lastVisibleRole,
            lastRole,
          });
          const preparingNode =
            busy && preparingTools.length > 0 ? (
              <div class="tool-preparing-list" role="status" aria-live="polite">
                {preparingTools.map((item) => (
                  <div
                    key={`prep-${item.messageId ?? 'live'}-${item.index}`}
                    class="tool-preparing-row"
                  >
                    <span class="tool-preparing-dot" aria-hidden="true" />
                    {item.name ? (
                      <>
                        <span class="tool-preparing-label">{t('chat.preparingTool')}</span>
                        <span class="tool-preparing-name">{frontendToolAlias(item.name)}</span>
                      </>
                    ) : (
                      <span class="tool-preparing-label">{t('chat.preparingToolGeneric')}</span>
                    )}
                    {item.hint && (
                      <span class="tool-preparing-hint" title={item.hint}>
                        {item.hint}
                      </span>
                    )}
                    {(item.argChars > 1 || Boolean(item.hint)) && (
                      <span class="tool-preparing-size">
                        {t('chat.preparingToolChars', {
                          count: formatPreparingChars(item.argChars),
                        })}
                      </span>
                    )}
                  </div>
                ))}
              </div>
            ) : null;
          if (!mode) return preparingNode;
          const lastUserTs = rootTurnUserTs(messages, messages.length);
          const statusAnchor = busy
            ? resolveLiveElapsedAnchor({
                compacting: isCompactingCurrent,
                compactionStartedAt,
                turnStartedAt,
                userTs: lastUserTs,
              })
            : undefined;
          return (
            <>
              {preparingNode}
              <StatusRow
                mode={mode}
                liveAnchorMs={statusAnchor}
                livePausedAtMs={turnTimerPause.pausedSinceMs}
                livePausedOffsetMs={turnTimerPause.accumulatedPausedMs}
              />
            </>
          );
        })()}

        {/* 排队中的消息：执行中输入、待当前回合结束后自动发送，卡片下方提供立即发送、转向、取消按钮。 */}
        {queued.map((q) => (
          <QueuedMessageCard
            key={`q-${queueCardSyncKey(q)}`}
            q={q}
            focusCardId={focusCardId}
            onAutoFocusDone={() => setFocusCardId(null)}
            onSteer={() => void handleSteerQueuedMessage(q)}
            onSendNow={() => void handleSendImmediately(q)}
            onCancel={() => handleCancelQueuedMessage(q)}
            onReturnToComposer={(typedChar) => returnFocusToComposer(typedChar)}
            escUndoEnabled={escUndoEnabled}
          />
        ))}

        {pendingSteers.some((item) => item.confirmed) && (
          <div class="steer-pending-status" role="status">
            {t('chat.steerPending', {
              count: pendingSteers.filter((item) => item.confirmed).length,
            })}
          </div>
        )}

        <div ref={bottomRef} />
        </div>
      </div>

      {/* Jump-to-bottom: anchored inside the chat column (never over the
          inspector panel or the composer) and only on the chat tab. */}
      {showJumpBtn && activeMainTabId === 'chat' && (
        <JumpToBottomButton
          visible={showJumpBtn}
          busy={busy}
          onClick={() => scrollToBottom('smooth')}
        />
      )}

      <MainTabStage
        tabs={diffTabs}
        activeTabId={activeMainTabId}
        cwd={cwd}
        onCloseTab={handleCloseDiffTab}
      />
      </div>

      {/* 右侧检查器：面板 + 折叠浮动条（两个画布共用同一实现，禁止再内联复制） */}
      <RightInspector
        tab={rightPanelTab}
        onTabChange={setRightPanelTab}
        onSelectTab={(next) => {
          setRightPanelTab(next);
          setRightPanelCollapsed(false);
        }}
        collapsed={rightPanelCollapsed}
        onCollapse={() => setRightPanelCollapsed(true)}
            modelPerfSessionId={activeIdRef.current ?? sessionId}
        counts={{
          questions: turnNavItems.length,
          git: gitChangedCount,
          terminal: terminalCount,
          preview: previewCount,
        }}
                onResizeStart={handleResizerPointerDown}
        turnNav={{
          items: turnNavItems,
          filtered: filteredTurnNavItems,
          activeId: activeTurnId,
          query: turnNavQuery,
          onQueryChange: setTurnNavQuery,
          onJump: jumpToTurn,
        }}
        git={{
          cwd: effectiveWorkingDir,
          sessionId: activeSession?.id || sessionId || undefined,
          refreshTrigger: gitRefreshTrigger,
          onBranchChanged: () => {
            setGitRefreshTrigger((n) => n + 1);
            onCwdChanged?.(effectiveWorkingDir || '');
          },
          onOpenFileDiff: handleOpenFileDiff,
          onOpenWorkingDiff: handleOpenWorkingDiff,
        }}
        workingDir={effectiveWorkingDir || cwd}
        onTerminalCountChange={setTerminalCount}
        onPreviewCountChange={setPreviewCount}
        eyeDragOver={eyeDragOver}
        onEyeDragOver={handleEyeDragOver}
        onEyeDragLeave={handleEyeDragLeave}
        onEyeDrop={handleEyeDrop}
        rail={{
          top: widgetPos.top,
          edge: widgetPos.edge,
          offset: widgetPos.offset,
          onDragStart: handleWidgetMouseDown,
        }}
      />

      {/* 浮动搜索框:默认隐藏,Cmd/Ctrl+F 呼出,Esc/× 关闭。仿浏览器 Find-in-page 样式:
          长条胶囊、无图标、右侧依次 ↑ ↓ ×。position:absolute 钉在容器右上角,不占布局空间。
          Enter/↓ 下一条,Shift+Enter/↑ 上一条;零匹配时计数显示提示,导航按钮隐藏。 */}
      {searchOpen && messages.length > 0 && (
        <div class="msg-search-float" role="search" aria-label={t('chat.searchPlaceholder')}>
          <input
            class="msg-search-input"
            dir="auto"
            // type="text" 而非 "search"——后者在 Firefox 仍显示默认清除按钮,
            // 与自定义 × 重复。type="text" 全浏览器一致,清除仅走自定义路径。
            type="text"
            ref={searchInputRef}
            value={search}
            placeholder={t('chat.searchPlaceholder')}
            onInput={(e) => { setSearch((e.target as HTMLInputElement).value); setMatchIdx(0); }}
            onKeyDown={(e) => {
              // Enter/↓ = 下一条;Shift+Enter/↑ = 上一条。输入框内 ↑/↓ 不移动光标
              // (单行输入无光标位置歧义),直接在匹配间跳转。
              if (e.key === 'Enter') {
                if (searchTrim && matchPositions.length > 0) {
                  e.preventDefault();
                  navMatch(e.shiftKey ? -1 : 1);
                }
              } else if (e.key === 'ArrowDown' && searchTrim && matchPositions.length > 0) {
                e.preventDefault();
                navMatch(1);
              } else if (e.key === 'ArrowUp' && searchTrim && matchPositions.length > 0) {
                e.preventDefault();
                navMatch(-1);
              }
            }}
            aria-label={t('chat.searchPlaceholder')}
          />
          <span class="msg-search-count">
            {searchTrim
              ? (matchPositions.length > 0
                  ? `${matchIdx + 1}/${matchPositions.length}`
                  : t('chat.searchNoMatch'))
              : ''}
          </span>
          <button
            class="msg-search-nav"
            onClick={() => navMatch(-1)}
            title={t('chat.searchPrev')}
            aria-label={t('chat.searchPrev')}
            type="button"
            disabled={!searchTrim || matchPositions.length === 0}
          >
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <line x1="12" y1="19" x2="12" y2="5" />
              <polyline points="5 12 12 5 19 12" />
            </svg>
          </button>
          <button
            class="msg-search-nav"
            onClick={() => navMatch(1)}
            title={t('chat.searchNext')}
            aria-label={t('chat.searchNext')}
            type="button"
            disabled={!searchTrim || matchPositions.length === 0}
          >
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <line x1="12" y1="5" x2="12" y2="19" />
              <polyline points="19 12 12 19 5 12" />
            </svg>
          </button>
          <button
            class="msg-search-close"
            onClick={closeSearch}
            title={t('chat.searchClose')}
            aria-label={t('chat.searchClose')}
            type="button"
          >
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <line x1="18" y1="6" x2="6" y2="18" />
              <line x1="6" y1="6" x2="18" y2="18" />
            </svg>
          </button>
        </div>
      )}

      {/* Floating input */}
      {persistenceWarning && (
        <div class="persistence-warning" role="status">
          <AlertTriangle size={14} strokeWidth={1.9} class="persistence-warning-icon" aria-hidden="true" />
          <span>{persistenceWarning}</span>
          <button
            type="button"
            class="persistence-warning-dismiss"
            aria-label={t('common.dismiss')}
            onClick={() => setPersistenceWarning(null)}
          >
            ×
          </button>
        </div>
      )}
      {historyHint && (
        <div class="persistence-warning history-hint-warning" role="status">
          <AlertTriangle size={14} strokeWidth={1.9} class="persistence-warning-icon" aria-hidden="true" />
          <span>{historyHint}</span>
          <button
            type="button"
            class="persistence-warning-dismiss"
            aria-label={t('common.dismiss')}
            onClick={() => setHistoryHint(null)}
          >
            ×
          </button>
        </div>
      )}
      {activeMainTabId === 'chat' && (
        <div class="input-container">
          <div class="input-wrap">
            {stickyBottomDock}
            {renderInputBox()}
          </div>
        </div>
      )}
      </div>
      {globalPreviewImage && (
        <ImageLightbox
          src={globalPreviewImage}
          images={previewGallery}
          onNavigate={setGlobalPreviewImage}
          onClose={() => {
            setGlobalPreviewImage(null);
            setPreviewGallery([]);
          }}
        />
      )}
      {forkTarget && (
        <ForkSessionPopover
          anchorEl={forkTarget.anchorEl}
          direction={forkTarget.expectedRole === 'user' ? 'left' : 'right'}
          projects={projects}
          currentCwd={effectiveWorkingDir || cwd}
          defaultTitle={activeSession?.name || t('sidebar.newChat')}
          submitting={forkSubmitting}
          onClose={() => {
            if (!forkSubmitting) setForkTarget(null);
          }}
          onSubmit={(opts) => void handleForkSubmit(opts)}
        />
      )}
      {confirmModal.open && (
        <ConfirmDialog
          title={confirmModal.title}
          body={confirmModal.body}
          confirmLabel={confirmModal.confirmLabel ?? t('confirm.confirmBtn')}
          cancelLabel={confirmModal.cancelLabel ?? t('common.cancel')}
          danger={confirmModal.danger ?? true}
          icon={confirmModal.icon}
          onConfirm={confirmModal.onConfirm}
          onClose={() => setConfirmModal((prev) => ({ ...prev, open: false }))}
        />
      )}
    </>
    </TaskActionsContext.Provider>
  );
}
