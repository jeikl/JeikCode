// Session sidebar (Claude-Code-inspired: brand + collapse at top, CC-style
// new-conversation row, live-filtered session list, settings at the bottom;
// collapses to an icon rail).

import { useEffect, useLayoutEffect, useRef, useState, useCallback, useMemo } from 'preact/hooks';
import { createPortal } from 'preact/compat';
import { useBackdropDismiss } from '../lib/backdropDismiss';
import { listSessions, listProjectSessions, searchSessionsDeep, getCapabilities, toggleCapability, deleteMcpServer, deleteSkillFile, getConfig, getDesktopSettings, getMcpStatus, postMcpReload, postLiveMcpTrust, getSession, getBootstrap, invalidateBootstrapCache, getProjects, getSidebarProjects, hideSidebarProject, purgeSidebarProject, showSidebarProject, revealSidebarProject, pinSidebarProject, pinSidebarSession, reorderSidebarPins, updateSidebarLockedSlots, resolveSession, getActiveChatSessions, getHealth, pickDirectoryWithFallback, revealInFileExplorer, listSchedules, CapabilityItem, CapKind, CapScope, McpStatusInfo, SessionMetaWithProject, SessionSearchHit, SearchContentMatch, SearchContentPartKind, ProjectInfo, SidebarProjects } from '../api';
import { mergeSessionRow, onGlobalEvent, removeSessionRows } from '../lib/globalEvents';
import { deleteSessionCache } from '../lib/sessionCache';
import { bakedAppVersion, formatAppVersionLabel, normalizeAppVersion } from '../lib/appVersion';
import { useT, useSettings, SettingsSection, Theme } from '../settings';
import { MsgKey, Lang, languageOptions } from '../i18n';
import { RenameDialog, DeleteDialog } from './SessionDialogs';
import { ConfirmDialog } from './ConfirmDialog';
import { GitWebhookDialog } from './GitWebhookDialog';
import { DateTimePickerField } from './DateTimePickerField';
import {
  SearchStatusFilter,
  SearchTimeField,
  SearchFilterState,
  countActiveSearchFilters,
  formatDateTimeParts,
  getSessionFilterTimestampMs,
  hasActiveSearchFilters,
  matchesSearchFilters,
  parseFlexibleDateTime,
} from '../lib/searchFilter';
import { ScheduleDialog } from './ScheduleDialog';
import { showToast } from './Toast';
import { CwdPicker } from './CwdPicker';
import { foldProjectSessions, mergeOptimisticSession, mergeOptimisticSessions, mergeProjectSessions, sessionIdRange, uniqueSessionsById } from '../lib/sessionList';
import {
  loadLockedProjectSlots,
  loadLockedSessionSlots,
  loadSidebarMemory,
  loadSidebarSnapshot,
  saveExpandedProjects,
  saveLockedProjectSlots,
  saveLockedSessionSlots,
  saveManuallyCollapsedProjects,
  saveSidebarSnapshot,
  type SidebarMemory,
  type SidebarSnapshot,
} from '../lib/navState';
import { mcpAutoTrustSignature, mcpEnableNeedsTrust } from '../lib/mcpTrust';
import {
  capabilityPendingKey,
  effectiveProjectDisabled,
  isCapabilityRefreshCurrent,
  normalizeCapabilityDir,
  withPendingCapabilityOverrides,
  type PendingCapabilityToggle,
} from '../lib/capabilityState';
import {
  capabilityIdRange,
  filterCapabilities,
  runCapabilityBatchStreaming,
  sortCapabilities,
} from '../lib/capabilityBatch';
import { ensurePreviewOpenQueue } from '../lib/previewStorage';
import { sessionMessagesToMarkdownLines } from '../lib/historyMessages';
import { collapseHomePath as collapseHomePathShared, displayPath, isLoopbackHost, stripExtendedPathPrefix } from '../lib/displayPath';
import { FileExplorer } from './FileExplorer';
import { getPageZoom } from '../lib/pageZoom';
import { anchoredMenuCoords, menuPointFromEvent, type AnchoredMenuPos } from '../lib/menuPosition';
import { shouldDismissPopoverOnScroll } from '../lib/scrollDismiss';
import { ForkSessionPopover, executeForkSession } from './chat/ForkSessionPopover';
import { highlightText } from './chat/highlight';
import type { PendingChatSearchJump } from '../lib/canvasSearch';
import { copyTextToClipboard } from '../lib/clipboard';
import {
  applyLockedSlotOrder,
  computeVisibleProjectActions,
  computeVisibleSessionActions,
  lockUnpinnedSlotInPlace,
  reorderPinnedTimestampMap,
  reorderUnpinnedWithSlotLock,
  sortProjectsWithPins,
  sortSessionsWithPins,
  type DropPosition,
  type ProjectOuterAction,
  type SessionOuterAction,
} from '../lib/sidebarActions';

/** 会话右键菜单的估算尺寸（用于防漂移翻转/夹取），与 CSS 宽度保持一致。 */
const SESSION_CONTEXT_MENU_WIDTH = 200;
const SESSION_CONTEXT_MENU_HEIGHT = 256;

/** 会话菜单锚点：三点按钮向右侧展开，右键用光标坐标。 */
type SessionMenuPos =
  | { kind: 'anchor'; top?: number; bottom?: number; left: number }
  | { kind: 'point'; top: number; left: number };

interface SidebarProps {
  activeSessionId: string | null;
  /** 当前会话所属项目桶。刷新恢复时它可能先于会话列表就绪，
   *  用它立即展开正确的项目分组，避免空闲会话的分组一直保持折叠。 */
  activeProjectHash?: string;
  onSelect: (session: SessionMetaWithProject, searchJump?: Omit<PendingChatSearchJump, 'seq'>) => void;
  onNew: (targetDir?: string, projectHash?: string) => void;
  /** Open a specific settings dialog (theme / language / model). */
  onOpenSettings: (section: SettingsSection) => void;
  /** 通知中心是否有未读新公告（绿点） */
  notificationUnread?: boolean;
  /** 打开通知中心公告弹窗 */
  onOpenNotifications?: () => void;
  /** Mobile drawer open state */
  open?: boolean;
  /** Close the mobile drawer */
  onCloseDrawer?: () => void;
  /** Desktop collapsed (icon rail) state */
  collapsed?: boolean;
  /** Toggle the desktop collapsed/expanded state */
  onToggleCollapse?: () => void;
  /** Bump to force a session-list reload (e.g. after a new session is created) */
  reloadKey?: number;
  /** 乐观会话：首条消息发出瞬间即时插入列表（后端空会话不入列表）。
   *  一旦后端列表出现同 id 的真实会话，即被其覆盖（按 id 去重，真实条目优先）。 */
  optimisticSession?: SessionMetaWithProject | null;
  /** 多个正在进行中的乐观会话（例如用户在会话A发消息后切走并继续新建会话B）。 */
  optimisticSessions?: SessionMetaWithProject[] | Record<string, SessionMetaWithProject> | null;
  /** 列表（重新）加载后回传当前会话的真实元数据，供顶部标题头同步自动命名后的标题。 */
  onActiveSessionMeta?: (session: SessionMetaWithProject) => void;
  /** Current working directory, for display + as the fallback session scope. */
  cwd?: string;
  /** Physical session-bucket hash of the current project. When set, the list is
   *  scoped to sessions in THIS bucket (robust against `working_dir` restamping);
   *  sessions lacking a hash fall back to matching `cwd`. Empty = scope by cwd. */
  projectHash?: string;
  /** Called after a session is renamed (id + new name). */
  onSessionRenamed?: (id: string, name: string) => void;
  /** Called after a session is deleted. */
  onSessionDeleted?: (id: string) => void;
  /** Called immediately when a project purge clears all sessions in that project. */
  onProjectPurged?: (projectHash: string, deletedSessionIds: string[]) => void;
  /** Pick a skill from the sidebar Skills menu → insert `/name ` into the chat input. */
  onPickSkill?: (name: string) => void;
  /** Open the working-directory picker (to switch to / start a project in any dir). */
  onOpenCwd?: () => void;
  /** Switch INTO another project (by its working dir): change cwd + land on a new
   *  conversation there + reflect it in the URL (survives refresh). */
  onSwitchProject?: (workingDir: string, projectHash?: string) => void;
  /** Live / `--host` 正在跑的 session，立刻转圈，不必等 5s 的 /chat/active。 */
  extraRunningIds?: string[];
  /** 刚真正完成（内核权威终态 completed）、还没被点开看过的 session：圈圈换成绿色对勾。 */
  completedIds?: string[];
  /** 从资源管理器打开文件 */
  onOpenFile?: (filePath: string) => void;
  activeFilePath?: string | null;
  /** 同步左侧可见工作区列表供系统设置弹窗复用 */
  onProjectsChange?: (projects: ProjectInfo[]) => void;
}

type Translate = (key: MsgKey, params?: Record<string, string | number>) => string;

/** 把时间戳格式化为 YYYY-MM-DD（本地时区），用作日期分组键。 */
function dateKey(ts: number): string {
  const ms = ts < 1e12 ? ts * 1000 : ts;
  const d = new Date(ms);
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
}

/** 友好日期分组标题：今天 / 昨天 / 本年内 MM-DD / 跨年 YYYY-MM-DD。 */
function friendlyDateLabel(key: string, t: Translate): string {
  const today = dateKey(Date.now());
  if (key === today) return t('sidebar.dateToday');
  const yMs = Date.now() - 86400000;
  if (key === dateKey(yMs)) return t('sidebar.dateYesterday');
  const [y, m, d] = key.split('-');
  const sameYear = String(new Date().getFullYear()) === y;
  return sameYear ? `${m}-${d}` : key;
}

/** 把 unix 时间戳（秒或毫秒）格式化为相对时间。 */
function formatTime(ts: number, t: Translate): string {
  if (!ts) return '';
  const ms = ts < 1e12 ? ts * 1000 : ts;
  const now = Date.now();
  const diff = now - ms;
  const MIN = 60000, HOUR = 3600000, DAY = 86400000;
  if (diff < MIN) return t('time.justNow');
  if (diff < HOUR) return t('time.minutesAgo', { n: Math.floor(diff / MIN) });
  if (diff < DAY) return t('time.hoursAgo', { n: Math.floor(diff / HOUR) });
  if (diff < 2 * DAY) return t('time.yesterday');
  const d = new Date(ms);
  const pad = (n: number) => String(n).padStart(2, '0');
  const sameYear = d.getFullYear() === new Date(now).getFullYear();
  const md = `${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
  return sameYear ? md : `${d.getFullYear()}-${md}`;
}

function shortDir(p: string): string {
  return displayPath(p);
}

/** Inline panel-collapse glyph (monochrome, uses currentColor). */
function PanelIcon() {
  return (
    <svg width="16" height="16" viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <rect x="1.5" y="2.5" width="13" height="11" rx="1.5" stroke="currentColor" stroke-width="1.2" />
      <line x1="6" y1="2.5" x2="6" y2="13.5" stroke="currentColor" stroke-width="1.2" />
    </svg>
  );
}

/** Cloud glyph for returning to the most recent AI conversation. */
function CloudIcon() {
  return (
    <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d="M17.5 19H9a7 7 0 1 1 6.71-9h1.79a4.5 4.5 0 1 1 0 9Z" />
    </svg>
  );
}

/** Folder glyph for opening/switching to the file explorer state. */
function FolderRailIcon() {
  return (
    <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 8 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z" />
    </svg>
  );
}

/** Stacked blocks glyph for the Skills action (no sparkle). */
function SkillIcon() {
  return (
    <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <rect x="2" y="2" width="5" height="5" rx="1" />
      <rect x="9" y="2" width="5" height="5" rx="1" />
      <rect x="2" y="9" width="5" height="5" rx="1" />
      <rect x="9" y="9" width="5" height="5" rx="1" />
    </svg>
  );
}

/** Chevron-down glyph (for the Skills action's caret). */
function ChevronDownIcon() {
  return (
    <svg width="12" height="12" viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <path d="M4 6l4 4 4-4" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" />
    </svg>
  );
}

/** Collapse a home prefix to `~` for readability; also strips Windows `\\?\`. */
function collapseHomePath(p: string): string {
  return collapseHomePathShared(p);
}

/** Chat bubble glyph for session items to visually distinguish child conversation nodes. */
function ChatBubbleIcon() {
  return (
    <svg width="13" height="13" viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <path
        d="M2.5 4.5A2 2 0 0 1 4.5 2.5h7a2 2 0 0 1 2 2v5a2 2 0 0 1-2 2h-4.5L4 14v-2.5h-.5a2 2 0 0 1-2-2v-5z"
        stroke="currentColor"
        stroke-width="1.25"
        stroke-linecap="round"
        stroke-linejoin="round"
      />
    </svg>
  );
}

/** Folder glyph for the project selector. */
function FolderIcon() {
  return (
    <svg width="15" height="15" viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <path d="M1.75 4c0-.55.45-1 1-1h3l1.5 1.5h5c.55 0 1 .45 1 1V12c0 .55-.45 1-1 1h-10c-.55 0-1-.45-1-1V4z" stroke="currentColor" stroke-width="1.2" stroke-linejoin="round" />
    </svg>
  );
}

function BellIcon() {
  return (
    <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d="M6 8a6 6 0 0 1 12 0c0 4 1.5 6 2 7H4c.5-1 2-3 2-7Z" />
      <path d="M10 20a2 2 0 0 0 4 0" />
    </svg>
  );
}

function PlusIcon({ size = 16 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <line x1="8" y1="3" x2="8" y2="13" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" />
      <line x1="3" y1="8" x2="13" y2="8" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" />
    </svg>
  );
}

/** Checkmark glyph for the active menu item. */
function CheckIcon() {
  return (
    <svg width="14" height="14" viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <path d="M3.5 8.5l3 3 6-7" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" />
    </svg>
  );
}

/**
 * 刚完成徽标：与运行圈圈同位置的绿色对勾（成功色跟随主题）。
 * 只用来标记「圈圈任务真正跑完」，点一下即进入会话并消失。
 */
function CompletedCheckIcon() {
  return (
    <svg viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <path
        d="M3.3 8.5l3 3 6.4-6.9"
        stroke="currentColor"
        stroke-width="2.2"
        stroke-linecap="round"
        stroke-linejoin="round"
      />
    </svg>
  );
}

/** Kebab (vertical three-dot) glyph for the per-session menu. */
function KebabIcon() {
  return (
    <svg width="16" height="16" viewBox="0 0 16 16" fill="currentColor" aria-hidden="true">
      <path d="M8 1.6a1.4 1.4 0 1 1 0 2.8 1.4 1.4 0 0 1 0-2.8zm0 5a1.4 1.4 0 1 1 0 2.8 1.4 1.4 0 0 1 0-2.8zm0 5a1.4 1.4 0 1 1 0 2.8 1.4 1.4 0 0 1 0-2.8z" />
    </svg>
  );
}

/** 自由拖拽手柄图标（对齐 PromptsSettingsPane 的竖向 6 点拖拽把手）。 */
function GripGlyph() {
  return (
    <svg width="12" height="12" viewBox="0 0 16 16" fill="currentColor" aria-hidden="true">
      <path d="M5.5 2.3a1.2 1.2 0 1 1 0 2.4 1.2 1.2 0 0 1 0-2.4zm5 0a1.2 1.2 0 1 1 0 2.4 1.2 1.2 0 0 1 0-2.4zm-5 4.5a1.2 1.2 0 1 1 0 2.4 1.2 1.2 0 0 1 0-2.4zm5 0a1.2 1.2 0 1 1 0 2.4 1.2 1.2 0 0 1 0-2.4zm-5 4.5a1.2 1.2 0 1 1 0 2.4 1.2 1.2 0 0 1 0-2.4zm5 0a1.2 1.2 0 1 1 0 2.4 1.2 1.2 0 0 1 0-2.4z" />
    </svg>
  );
}

function PencilIcon() {
  return (
    <svg width="15" height="15" viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <path d="M10.8 2.6l2.6 2.6-7.3 7.3-3 .7.7-3z" stroke="currentColor" stroke-width="1.2" stroke-linejoin="round" />
    </svg>
  );
}

function TrashIcon() {
  return (
    <svg width="15" height="15" viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <path d="M3 4.5h10M6.2 4.5V3h3.6v1.5M4.8 4.5l.6 8.5h5.2l.6-8.5" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round" />
    </svg>
  );
}

function ForkIcon() {
  return (
    <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d="M12 15a3 3 0 1 0 0 6 3 3 0 1 0 0-6zM6 3a3 3 0 1 0 0 6 3 3 0 1 0 0-6zM18 3a3 3 0 1 0 0 6 3 3 0 1 0 0-6zM18 9v2c0 .6-.4 1-1 1H7c-.6 0-1-.4-1-1V9M12 12v3" />
    </svg>
  );
}

/** Download / export glyph for the export-markdown menu item. */
function DownloadIcon() {
  return (
    <svg width="15" height="15" viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <path d="M8 2v8M4.5 7.5L8 10.5l3.5-3" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round" />
      <path d="M2.5 12.5h11" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" />
    </svg>
  );
}

function RefreshIcon() {
  return (
    <svg width="14" height="14" viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <path d="M13.2 8A5.2 5.2 0 1 1 11.4 3.7" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" />
      <path d="M11.2 1.8v2.6h2.6" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round" />
    </svg>
  );
}

/** Eye glyph for opening a skill's SKILL.md in the right-side PreviewPanel. */
function EyeIcon() {
  return (
    <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d="M1 12s4-8 11-8 11 8 11 8-4 8-11 8-11-8-11-8z" />
      <circle cx="12" cy="12" r="3" />
    </svg>
  );
}

/** Folder-open glyph for expanded project rows & Explorer reveals. */
function FolderOpenIcon() {
  return (
    <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z" />
    </svg>
  );
}

/** Open-folder indicator matching FolderIcon's 15px scale for expanded project headers. */
function ProjectFolderOpenIcon() {
  return (
    <svg width="15" height="15" viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <path d="M1.75 4c0-.55.45-1 1-1h2.9l1.35 1.35h4.75c.55 0 1 .45 1 1v.9H5.2c-.5 0-.95.32-1.1.8L2.6 12H2.5c-.41 0-.75-.34-.75-.75V4z" stroke="currentColor" stroke-width="1.15" stroke-linejoin="round" />
      <path d="M4.3 6.8h9.2c.5 0 .85.46.72.94l-1.25 4.45c-.1.36-.42.6-.79.6H2.7c-.48 0-.82-.46-.68-.92l1.35-4.38c.12-.41.5-.69.93-.69z" stroke="currentColor" stroke-width="1.15" stroke-linejoin="round" />
    </svg>
  );
}

/** Copy (two overlapping sheets) glyph for project & session copy buttons. */
function CopyGlyph({ size = 13 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <rect x="5.2" y="5.2" width="8.3" height="8.3" rx="1.4" stroke="currentColor" stroke-width="1.3" />
      <path d="M3.2 10.8H3a1.5 1.5 0 0 1-1.5-1.5V3A1.5 1.5 0 0 1 3 1.5h6.3A1.5 1.5 0 0 1 10.8 3v.2" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" />
    </svg>
  );
}

/** Hash / ID glyph for Copy Session ID menu rows. */
function HashIcon({ size = 14 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <path
        d="M6.2 2.5L4.8 13.5M11.2 2.5L9.8 13.5M2.6 5.8h10.8M2.2 10.2h10.8"
        stroke="currentColor"
        stroke-width="1.3"
        stroke-linecap="round"
      />
    </svg>
  );
}

/** 共用锚点弹出菜单关闭监听：处理外部点击、Escape 截断、外部滚动、窗口缩放及 zoom 变更。 */
function useAnchoredMenuDismiss(
  active: boolean,
  onClose: () => void,
  menuRef: { current: HTMLDivElement | null },
  anchorRef: { current: HTMLElement | null },
  triggerSelector: string,
) {
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;
  useEffect(() => {
    if (!active) return;
    const close = () => onCloseRef.current();
    const onDown = (e: MouseEvent) => {
      const el = e.target as HTMLElement;
      if (menuRef.current?.contains(el)) return;
      if (el.closest?.(triggerSelector)) return;
      close();
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return;
      e.stopPropagation();
      close();
    };
    const onScroll = (e: Event) => {
      if (shouldDismissPopoverOnScroll(e.target, anchorRef.current, menuRef.current)) {
        close();
      }
    };
    document.addEventListener('mousedown', onDown);
    document.addEventListener('keydown', onKey, true);
    window.addEventListener('resize', close);
    window.addEventListener('scroll', onScroll, true);
    window.addEventListener('jeikcode:zoom_change', close);
    return () => {
      document.removeEventListener('mousedown', onDown);
      document.removeEventListener('keydown', onKey, true);
      window.removeEventListener('resize', close);
      window.removeEventListener('scroll', onScroll, true);
      window.removeEventListener('jeikcode:zoom_change', close);
    };
  }, [active, triggerSelector]);
}

/** Pin glyph (pushpin) used both for pin action buttons and small pinned badges. */
function PinIcon({ filled = false, size = 13 }: { filled?: boolean; size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <path
        d="M9.8 2.2l4 4-1.3 1.3-.9-.4-2.5 2.5.4 2-1.1 1.1-2.5-2.5L2.5 13.6l-.1.1.1-.1 3.4-3.4-2.5-2.5 1.1-1.1 2 .4 2.5-2.5-.4-.9 1.2-1.4z"
        fill={filled ? 'currentColor' : 'none'}
        stroke="currentColor"
        stroke-width="1.2"
        stroke-linejoin="round"
        stroke-linecap="round"
      />
    </svg>
  );
}

/** Power button glyph (IEC 5009 power symbol: vertical line through broken circle) */
function PowerIcon() {
  return (
    <svg width="11" height="11" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d="M8 2.2v4.8" />
      <path d="M4 4.5a6 6 0 1 0 8 0" />
    </svg>
  );
}

/**
 * Two circular modern power switches (GLOBAL / PROJECT) for one capability row.
 * Green = powered ON / enabled, red = powered OFF / disabled.
 * Both scopes are toggled independently and the effective runtime state
 * is their union (disabled at either scope ⇒ disabled).
 */
function CapScopeToggles({
  item,
  busy,
  onToggle,
}: {
  item: CapabilityItem;
  busy: Set<string>;
  onToggle: (item: CapabilityItem, scope: CapScope, e: MouseEvent) => void;
}) {
  const t = useT();
  const toggleBtn = (scope: CapScope, label: string, disabled: boolean, baseTitle: string) => {
    const key = `${item.kind}:${item.id}:${scope}`;
    const statusText = disabled
      ? (scope === 'global' ? '全局：已禁用' : '项目：已禁用')
      : (scope === 'global' ? '全局：已启用' : '项目：已启用');
    const fullTitle = `${baseTitle} (${statusText})`;
    return (
      <div class="cap-scope-unit" title={fullTitle}>
        <span class="cap-scope-tag">{label}</span>
        <button
          type="button"
          class={'cap-power-btn ' + (disabled ? 'off' : 'on') + (busy.has(key) ? ' busy' : '')}
          title={fullTitle}
          aria-label={fullTitle}
          aria-pressed={!disabled}
          disabled={busy.has(key)}
          onMouseDown={(e) => {
            e.preventDefault();
            e.stopPropagation();
          }}
          onClick={(e) => onToggle(item, scope, e as unknown as MouseEvent)}
        >
          <PowerIcon />
        </button>
      </div>
    );
  };
  return (
    <div class="cap-toggles">
      {toggleBtn('global', t('cap.global'), item.global_disabled, t('cap.toggleGlobal'))}
      {/* When the active project IS the user's home dir, the project state file
          and the global one are the SAME file — two toggles would fight over
          one state (clicking one appeared to flip the other). Show only global. */}
      {!item.project_scope_shared &&
        toggleBtn('project', t('cap.project'), effectiveProjectDisabled(item), t('cap.toggleProject'))}
    </div>
  );
}

/** MCP / plug glyph (plug-connector for MCP servers). */
function McpIcon() {
  return (
    <svg width="16" height="16" viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <path d="M6.5 1.5v5a2.5 2.5 0 0 0 5 0v-5" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round" />
      <line x1="4" y1="9" x2="9" y2="9" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" />
      <path d="M4 9v4.5a1 1 0 0 0 1 1h3a1 1 0 0 0 1-1V9" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round" />
    </svg>
  );
}

/** Search (magnifying glass) glyph. */
function SearchIcon() {
  return (
    <svg width="16" height="16" viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <circle cx="6.8" cy="6.8" r="4.3" stroke="currentColor" stroke-width="1.3" />
      <line x1="10" y1="10" x2="14" y2="14" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" />
    </svg>
  );
}

/** Funnel filter glyph for search filter drawer toggle. */
function FilterIcon() {
  return (
    <svg width="15" height="15" viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <path
        d="M2.2 3.2H13.8L9.5 8.1V12.2L6.5 13.6V8.1L2.2 3.2Z"
        stroke="currentColor"
        stroke-width="1.25"
        stroke-linejoin="round"
      />
    </svg>
  );
}

/** Gear / settings glyph. */
function GearIcon() {
  return (
    <svg width="16" height="16" viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <path
        d="M7.1 1l-.5 2.2a4.8 4.8 0 0 0-1.8 1L2.8 3.2 1.4 5.6l1.7 1.4a4.8 4.8 0 0 0 0 2l-1.7 1.4 1.4 2.4 2-.6a4.8 4.8 0 0 0 1.8 1l.5 2.2h2.8l.5-2.2a4.8 4.8 0 0 0 1.8-1l2 .6 1.4-2.4-1.7-1.4a4.8 4.8 0 0 0 0-2l1.7-1.4-1.4-2.4-2 .6a4.8 4.8 0 0 0-1.8-1L9.9 1z"
        stroke="currentColor"
        stroke-width="1.2"
        stroke-linejoin="round"
      />
      <circle cx="8" cy="8" r="2" stroke="currentColor" stroke-width="1.2" />
    </svg>
  );
}

/** Theme glyph (half-filled circle = light/dark contrast). */
function ThemeGlyph() {
  return (
    <svg width="15" height="15" viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <circle cx="8" cy="8" r="5.5" stroke="currentColor" stroke-width="1.2" />
      <path d="M8 2.5a5.5 5.5 0 0 0 0 11z" fill="currentColor" />
    </svg>
  );
}

/** Language glyph (globe with meridians). */
function LangGlyph() {
  return (
    <svg width="15" height="15" viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <circle cx="8" cy="8" r="5.5" stroke="currentColor" stroke-width="1.2" />
      <path d="M2.6 8h10.8M8 2.5c2 2 2 9 0 11M8 2.5c-2 2-2 9 0 11" stroke="currentColor" stroke-width="1.2" />
    </svg>
  );
}

/** Settings gear glyph. */
function SettingsGlyph() {
  return (
    <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <circle cx="12" cy="12" r="3" />
      <path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 0 1 0 2.83 2 2 0 0 1-2.83 0l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 0 1-2 2 2 2 0 0 1-2-2v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 0 1-2.83 0 2 2 0 0 1 0-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 0 1-2-2 2 2 0 0 1 2-2h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 0 1 0-2.83 2 2 0 0 1 2.83 0l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 0 1 2-2 2 2 0 0 1 2 2v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 0 1 2.83 0 2 2 0 0 1 0 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 0 1 2 2 2 2 0 0 1-2 2h-.09a1.65 1.65 0 0 0-1.51 1z" />
    </svg>
  );
}

/** Clock glyph for Scheduled Tasks menu entry and project sub-group. */
function ClockIcon() {
  return (
    <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <circle cx="12" cy="12" r="9" />
      <polyline points="12 7 12 12 15.5 14" />
    </svg>
  );
}

/** Git 自动同步 glyph（分支 + 汇合弧线）。 */
function GitSyncGlyph() {
  return (
    <svg width="15" height="15" viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <circle cx="4.5" cy="3.6" r="1.7" stroke="currentColor" stroke-width="1.2" />
      <circle cx="4.5" cy="12.4" r="1.7" stroke="currentColor" stroke-width="1.2" />
      <circle cx="11.5" cy="8" r="1.7" stroke="currentColor" stroke-width="1.2" />
      <path d="M4.5 5.3v5.4" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" />
      <path d="M6 4.4c2.4.3 3.3 1.5 4 2.7" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" />
      <path d="M6 11.6c2.4-.3 3.3-1.5 4-2.7" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" />
    </svg>
  );
}

/** Official GitHub Octocat emblem (`badge` = theme-adaptive framed button, `glyph` = compact monochrome icon). */
function GithubLogo({ variant = 'glyph' }: { variant?: 'badge' | 'glyph' }) {
  const octocatPath =
    'M12 2C6.477 2 2 6.484 2 12.017c0 4.425 2.865 8.18 6.839 9.504.5.092.682-.217.682-.483 0-.237-.008-.868-.013-1.703-2.782.605-3.369-1.343-3.369-1.343-.454-1.158-1.11-1.466-1.11-1.466-.908-.62.069-.608.069-.608 1.003.07 1.53 1.032 1.53 1.032.892 1.53 2.341 1.088 2.91.832.092-.647.35-1.088.636-1.338-2.22-.253-4.555-1.113-4.555-4.951 0-1.093.39-1.988 1.029-2.688-.103-.253-.446-1.272.098-2.65 0 0 .84-.27 2.75 1.026A9.564 9.564 0 0112 6.844c.85.004 1.705.115 2.504.337 1.909-1.296 2.747-1.027 2.747-1.027.546 1.379.202 2.398.1 2.651.64.7 1.028 1.595 1.028 2.688 0 3.848-2.339 4.695-4.566 4.943.359.309.678.92.678 1.855 0 1.338-.012 2.419-.012 2.747 0 .268.18.58.688.482A10.019 10.019 0 0022 12.017C22 6.484 17.522 2 12 2z';
  if (variant === 'badge') {
    return (
      <svg
        class="gh-emblem-svg"
        width="24"
        height="24"
        viewBox="0 0 24 24"
        fill="none"
        aria-hidden="true"
      >
        <rect class="gh-emblem-plate" x="1" y="1" width="22" height="22" rx="7" />
        <rect class="gh-emblem-sheen" x="1.75" y="1.75" width="20.5" height="20.5" rx="6.25" />
        <g transform="translate(3.6 3.6) scale(0.7)">
          <path
            class="gh-emblem-mark"
            fill-rule="evenodd"
            clip-rule="evenodd"
            d={octocatPath}
          />
        </g>
      </svg>
    );
  }
  return (
    <svg width="15" height="15" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
      <path fill-rule="evenodd" clip-rule="evenodd" d={octocatPath} />
    </svg>
  );
}

export function Sidebar({
  activeSessionId,
  activeProjectHash,
  onSelect,
  onNew,
  onOpenSettings,
  notificationUnread,
  onOpenNotifications,
  open,
  onCloseDrawer,
  collapsed,
  onToggleCollapse,
  reloadKey,
  optimisticSession,
  optimisticSessions,
  onActiveSessionMeta,
  cwd,
  projectHash,
  onSessionRenamed,
  onSessionDeleted,
  onProjectPurged,
  onPickSkill,
  onOpenCwd,
  onSwitchProject,
  extraRunningIds,
  completedIds,
  onOpenFile,
  activeFilePath,
  onProjectsChange,
}: SidebarProps) {
  const [isMobile, setIsMobile] = useState(
    () => typeof window !== 'undefined' && window.matchMedia('(max-width: 768px)').matches,
  );
  useEffect(() => {
    const mq = window.matchMedia('(max-width: 768px)');
    const apply = () => setIsMobile(mq.matches);
    apply();
    mq.addEventListener('change', apply);
    return () => mq.removeEventListener('change', apply);
  }, []);
  const t = useT();
  const { theme, setTheme, lang, setLang, githubLogo, autoGitSync, setAutoGitSync } = useSettings();
  const SIDEBAR_TAB_STORAGE_KEY = 'jeikcode:sidebar_tab';
  // Sidebar View Tab: 'chats' (会话与项目) vs 'files' (资源管理器)，刷新自动记忆最后选择
  const [sidebarTab, setSidebarTabState] = useState<'chats' | 'files'>(() => {
    try {
      const saved = localStorage.getItem(SIDEBAR_TAB_STORAGE_KEY);
      if (saved === 'chats' || saved === 'files') return saved;
    } catch {}
    return 'chats';
  });
  const setSidebarTab = (tab: 'chats' | 'files') => {
    setSidebarTabState(tab);
    try {
      localStorage.setItem(SIDEBAR_TAB_STORAGE_KEY, tab);
    } catch {}
  };
  const [appVersion, setAppVersion] = useState(bakedAppVersion());
  // 首屏快照：列表/项目/选中行直接画上次那一份，随后服务端数据就地校准。
  const initialSidebarSnapshotRef = useRef<SidebarSnapshot | null | undefined>(undefined);
  if (initialSidebarSnapshotRef.current === undefined) {
    initialSidebarSnapshotRef.current = loadSidebarSnapshot();
  }
  const initialSidebarSnapshot = initialSidebarSnapshotRef.current;
  // 旧版快照没有 scrollTop：那种情况沿用“居中选中行”行为；
  // 新版快照则原地恢复滚动位置，避免刷新时列表再跳一次。
  const restoredScrollTopRef = useRef<number | null>(
    typeof initialSidebarSnapshot?.scrollTop === 'number' ? initialSidebarSnapshot.scrollTop : null,
  );
  const [sessions, setSessions] = useState<SessionMetaWithProject[]>(
    () => initialSidebarSnapshot?.sessions ?? [],
  );
  const [loading, setLoading] = useState(() => !initialSidebarSnapshot);
  // 相对时间自走：仅可见时每 30s 触发一次重渲染。时间戳本身仍由后端
  // `session_upsert` 驱动；这里只解决长时间无事件时“1 分钟前”被冻住的问题。
  const [, setClockTick] = useState(0);
  useEffect(() => {
    const id = window.setInterval(() => {
      if (!document.hidden) setClockTick((n) => n + 1);
    }, 30_000);
    return () => window.clearInterval(id);
  }, []);
  // 活跃（正在运行 turn）的会话 id，来自 GET /chat/active；由全局事件流增量驱动更新，
  // 让「哪个会话正在执行」实时显示在侧栏行右侧的圈圈里。
  const [activeIds, setActiveIds] = useState<string[]>([]);
  const sessionListBodyRef = useRef<HTMLDivElement | null>(null);
  const activeSessionItemRef = useRef<HTMLDivElement | null>(null);
  // Selection is an explicit navigation intent, unlike a background reload.
  // Keep it pending across a cross-project fetch until the destination row
  // actually exists; ordinary reloads must not steal the user's scroll.
  const pendingCenterSessionIdRef = useRef<string | null>(
    restoredScrollTopRef.current != null ? null : activeSessionId,
  );
  // 首帧若已有保存的滚动位置，就不要再居中选中行（否则会把恢复的位置顶掉）。
  const initialScrollWasRestoredRef = useRef(restoredScrollTopRef.current != null);
  const previousActiveSessionIdRef = useRef<string | null>(activeSessionId);
  // Project sessions accordion
  const [projects, setProjects] = useState<ProjectInfo[]>(() => initialSidebarSnapshot?.projects ?? []);
  const [projectSessionsMap, setProjectSessionsMap] = useState<Record<string, SessionMetaWithProject[]>>(
    () => initialSidebarSnapshot?.projectSessions ?? {},
  );

  const allOptimistic = useMemo<SessionMetaWithProject[]>(() => {
    const list: SessionMetaWithProject[] = [];
    if (optimisticSessions) {
      if (Array.isArray(optimisticSessions)) {
        list.push(...optimisticSessions);
      } else {
        list.push(...Object.values(optimisticSessions));
      }
    }
    if (optimisticSession && !list.some((s) => s.id === optimisticSession.id)) {
      list.push(optimisticSession);
    }
    return list;
  }, [optimisticSessions, optimisticSession]);
  // 同一浏览器刷新必须原样恢复上次展开的分组；只有跨设备/无痕冷启动
  // （localStorage 为空）才退回 daemon 的默认展开行为。
  const initialSidebarMemoryRef = useRef<SidebarMemory | null>(null);
  if (!initialSidebarMemoryRef.current) initialSidebarMemoryRef.current = loadSidebarMemory();
  const initialSidebarMemory = initialSidebarMemoryRef.current;
  const [expandedProjects, setExpandedProjects] = useState<Set<string>>(
    () => new Set(initialSidebarMemory.expanded),
  );
  // 「展开更多」只属于当前页面内的展开动作：不写入 localStorage。
  // 旧实现把它当作跨刷新记忆，导致用户点过一次后每次打开都是全量列表、
  // 而「收起」入口被顶到长列表底部，看起来就像折叠功能消失了。
  const [showAllProjects, setShowAllProjects] = useState<Set<string>>(() => new Set());
  // 展开长项目列表时分批渐进渲染（每档 +60 条），避免数百会话一次性阻塞主线程
  const SIDEBAR_EXPAND_STEP = 60;
  const [expandedRenderCap, setExpandedRenderCap] = useState<Record<string, number>>({});
  const [hiddenProjectHashes, setHiddenProjectHashes] = useState<Set<string>>(
    () => new Set(initialSidebarSnapshot?.hidden ?? []),
  );
  const [pinnedProjects, setPinnedProjects] = useState<ProjectInfo[]>(
    () => initialSidebarSnapshot?.pinned ?? [],
  );
  // 独立于「添加工作区」的顶部置顶时间戳映射：project 与 session 各自独立持久化。
  const [pinnedProjectsMap, setPinnedProjectsMap] = useState<Record<string, number>>(
    () => initialSidebarSnapshot?.pinnedProjectsMap ?? {},
  );
  const [pinnedSessionsMap, setPinnedSessionsMap] = useState<Record<string, number>>(
    () => initialSidebarSnapshot?.pinnedSessionsMap ?? {},
  );
  // 自由拖拽排序后的槽位锁定表：存在映射即表示该条目已手动移动锁定，手柄变蓝；双击解锁后移除即回到自然 MRU 位置。
  const [lockedProjectSlots, setLockedProjectSlots] = useState<Record<string, number>>(
    () => loadLockedProjectSlots(),
  );
  const [lockedSessionSlots, setLockedSessionSlots] = useState<Record<string, number>>(
    () => loadLockedSessionSlots(),
  );
  const lockedProjectSlotsRef = useRef(lockedProjectSlots);
  lockedProjectSlotsRef.current = lockedProjectSlots;
  const lockedSessionSlotsRef = useRef(lockedSessionSlots);
  lockedSessionSlotsRef.current = lockedSessionSlots;
  const pendingLockProjectsInFlightRef = useRef(0);
  const pendingLockSessionsInFlightRef = useRef(0);
  const applyLockedProjectsUpdate = useCallback(
    (updater: (prev: Record<string, number>) => Record<string, number>) => {
      const prev = lockedProjectSlotsRef.current;
      const next = updater(prev);
      if (next === prev) return;
      lockedProjectSlotsRef.current = next;
      setLockedProjectSlots(next);
      pendingLockProjectsInFlightRef.current += 1;
      void updateSidebarLockedSlots({ locked_projects: next })
        .catch(() => {})
        .finally(() => {
          pendingLockProjectsInFlightRef.current = Math.max(
            0,
            pendingLockProjectsInFlightRef.current - 1,
          );
        });
    },
    [],
  );
  const applyLockedSessionsUpdate = useCallback(
    (updater: (prev: Record<string, number>) => Record<string, number>) => {
      const prev = lockedSessionSlotsRef.current;
      const next = updater(prev);
      if (next === prev) return;
      lockedSessionSlotsRef.current = next;
      setLockedSessionSlots(next);
      pendingLockSessionsInFlightRef.current += 1;
      void updateSidebarLockedSlots({ locked_sessions: next })
        .catch(() => {})
        .finally(() => {
          pendingLockSessionsInFlightRef.current = Math.max(
            0,
            pendingLockSessionsInFlightRef.current - 1,
          );
        });
    },
    [],
  );
  type SidebarDragPayload =
    | { kind: 'project'; id: string; zone: 'pinned' | 'unpinned' }
    | { kind: 'session'; id: string; scopeKey: string; zone: 'pinned' | 'unpinned' };
  const [sidebarDrag, setSidebarDrag] = useState<SidebarDragPayload | null>(null);
  const sidebarDragRef = useRef<SidebarDragPayload | null>(null);
  const [sidebarDropTarget, setSidebarDropTarget] = useState<{
    kind: 'project' | 'session';
    scopeKey?: string;
    zone: 'pinned' | 'unpinned';
    id: string;
    position: DropPosition;
  } | null>(null);
  useEffect(() => {
    saveLockedProjectSlots(lockedProjectSlots);
  }, [lockedProjectSlots]);
  useEffect(() => {
    saveLockedSessionSlots(lockedSessionSlots);
  }, [lockedSessionSlots]);
  const justDraggedAtRef = useRef<number>(0);
  const pendingClickLockRef = useRef<string | null>(null);

  const handleSlotHandleClick = (
    e: MouseEvent,
    opts: {
      id: string;
      isLocked: boolean;
      unpinnedIds: string[];
      setLockedSlots: (updater: (prev: Record<string, number>) => Record<string, number>) => void;
    },
  ) => {
    e.stopPropagation();
    if (Date.now() - justDraggedAtRef.current < 250) return;
    if (e.detail >= 2) return;
    if (opts.isLocked) return;
    if (!opts.unpinnedIds.includes(opts.id)) return;
    pendingClickLockRef.current = opts.id;
    opts.setLockedSlots((prev) => {
      const { nextLockedSlots, lockedNow } = lockUnpinnedSlotInPlace(
        opts.unpinnedIds,
        prev,
        opts.id,
      );
      return lockedNow ? nextLockedSlots : prev;
    });
    showToast(t('sidebar.slotLockedToast'), 'info', {
      replaceKey: 'sidebar-order',
    });
  };

  const handleSlotHandleDblClick = (
    e: MouseEvent,
    opts: {
      id: string;
      isLocked: boolean;
      setLockedSlots: (updater: (prev: Record<string, number>) => Record<string, number>) => void;
    },
  ) => {
    e.stopPropagation();
    const hadPendingClickLock = pendingClickLockRef.current === opts.id;
    pendingClickLockRef.current = null;
    if (!opts.isLocked && !hadPendingClickLock) return;
    opts.setLockedSlots((prev) => {
      if (!(opts.id in prev)) return prev;
      const next = { ...prev };
      delete next[opts.id];
      return next;
    });
    showToast(t('sidebar.slotUnlockedToast'), 'info', {
      replaceKey: 'sidebar-order',
    });
  };

  const handlePinBadgeClick = (e: MouseEvent) => {
    e.stopPropagation();
  };

  const handlePinBadgeDblClick = (e: MouseEvent, onUnpin: () => Promise<void>) => {
    e.stopPropagation();
    showToast(t('sidebar.unpinnedToast'), 'info', {
      replaceKey: 'sidebar-order',
    });
    void onUnpin();
  };
  const pendingPinProjectsRef = useRef<Map<string, boolean>>(new Map());
  const pendingPinSessionsRef = useRef<Map<string, boolean>>(new Map());
  const [copiedFlashKey, setCopiedFlashKey] = useState<string | null>(null);
  const copiedFlashTimerRef = useRef<number | null>(null);
  const [removeProjectTarget, setRemoveProjectTarget] = useState<ProjectInfo | null>(null);
  const [gitWebhookProject, setGitWebhookProject] = useState<ProjectInfo | null>(null);
  const [scheduleDialogOpen, setScheduleDialogOpen] = useState(false);
  const [activeScheduleCount, setActiveScheduleCount] = useState(0);
  const [collapsedScheduleGroups, setCollapsedScheduleGroups] = useState<Set<string>>(() => new Set());
  const [webPickerOpen, setWebPickerOpen] = useState(false);
  const [pickingNativeDir, setPickingNativeDir] = useState(false);
  const nativePickPendingRef = useRef(false);
  const pendingHideRef = useRef<Set<string>>(new Set());
  const pendingRevealRef = useRef<Set<string>>(new Set());
  const revealingRef = useRef<Set<string>>(new Set());
  const prevHiddenRef = useRef<Set<string>>(new Set());
  // 记录用户主动手动折叠的项目（防止忙碌自动展开强制覆盖用户意图）。
  // 这个意图同样要跨刷新保留：刷新后自动展开不得把用户刚折叠的分组重新打开。
  const manuallyCollapsedProjectsRef = useRef<Set<string>>(
    new Set(initialSidebarMemory.collapsed),
  );
  // 记录冷启动时因保底而自动展开的项目 hash（用于后续发现真正忙碌项目时自动收起）
  const initialAutoExpandedHashRef = useRef<string | null>(null);
  const projectSessionsMapRef = useRef(projectSessionsMap);
  projectSessionsMapRef.current = projectSessionsMap;
  const sessionsRef = useRef(sessions);
  sessionsRef.current = sessions;
  const hiddenProjectHashesRef = useRef(hiddenProjectHashes);
  hiddenProjectHashesRef.current = hiddenProjectHashes;
  const lastActiveSessionIdRef = useRef<string | null>(null);
  // 当前会话所属项目在数据就绪前的待展开目标（列表晚到时继续重试）。
  const pendingAutoExpandSessionRef = useRef<{ id: string; projectHash?: string } | null>(null);
  const expandedProjectsRef = useRef(expandedProjects);
  expandedProjectsRef.current = expandedProjects;
  const projectHashRef = useRef(projectHash);
  projectHashRef.current = projectHash;
  // 首次恢复用瞬时定位，之后的用户切换才使用平滑滚动，避免刷新时列表来回滚动。
  const initialCenterDoneRef = useRef(false);
  const [query, setQuery] = useState('');
  // Capability menu (unified MCP server + skills list): fetched lazily; the count
  // badges show once loaded.
  const [capabilities, setCapabilities] = useState<CapabilityItem[] | null>(null);
  const [capsLoading, setCapsLoading] = useState(false);
  const [capsBusy, setCapsBusy] = useState<Set<string>>(new Set());
  const [capsError, setCapsError] = useState<string | null>(null);
  // Capability refresh is async and may race with an optimistic toggle (menu-open
  // fetch, capabilities_changed broadcast, post-toggle reconcile). Only the newest
  // response may land, and in-flight toggles stay overlaid until confirmed.
  const capRequestSeqRef = useRef(0);
  const capPendingRef = useRef(new Map<string, PendingCapabilityToggle>());
  const capsBusyRef = useRef<Set<string>>(new Set());
  const [skillsMenuOpen, setSkillsMenuOpen] = useState(false);
  const [skillsMenuPos, setSkillsMenuPos] = useState<{ top: number; left: number; width: number } | null>(null);
  const skillsMenuRef = useRef<HTMLDivElement | null>(null);
  const skillsBtnRef = useRef<HTMLButtonElement | null>(null);
  const [skillsSearch, setSkillsSearch] = useState('');
  const [mcpSearch, setMcpSearch] = useState('');
  const [skillsRefreshing, setSkillsRefreshing] = useState(false);
  const [skillsRefreshed, setSkillsRefreshed] = useState(false);
  const skillsRefreshedTimerRef = useRef<number | null>(null);
  const [selectedCapKind, setSelectedCapKind] = useState<CapKind | null>(null);
  const [selectedCapIds, setSelectedCapIds] = useState<Set<string>>(new Set());
  const [capSelectMode, setCapSelectMode] = useState<CapKind | null>(null);
  const capSelectionAnchorRef = useRef<string | null>(null);
  const [capContextMenu, setCapContextMenu] = useState<{
    kind: CapKind;
    top: number;
    left: number;
    targets: CapabilityItem[];
  } | null>(null);
  const capContextMenuRef = useRef<HTMLDivElement | null>(null);
  const [capPendingDelete, setCapPendingDelete] = useState<{
    kind: CapKind;
    items: CapabilityItem[];
  } | null>(null);
  // MCP menu: the rows come from `capabilities`; `/mcp/status` is consumed only to
  // auto-confirm an untrusted project (no prompt is rendered).
  const [mcpReloading, setMcpReloading] = useState(false);

  // 侧栏可拖拽宽度状态与本地持久化
  const [sidebarWidth, setSidebarWidth] = useState<number>(() => {
    try {
      const saved = localStorage.getItem('jeikcode:sidebar-width');
      if (saved) {
        const parsed = parseInt(saved, 10);
        if (parsed >= 220 && parsed <= 600) return parsed;
      }
    } catch {}
    return 280;
  });
  const sidebarWidthRef = useRef(sidebarWidth);
  sidebarWidthRef.current = sidebarWidth;

  const handleResizerMouseDown = (e: MouseEvent) => {
    e.preventDefault();
    const startX = e.clientX;
    const startWidth = sidebarWidthRef.current;

    const handleMouseMove = (moveEvent: MouseEvent) => {
      const newWidth = Math.max(220, Math.min(600, startWidth + (moveEvent.clientX - startX)));
      setSidebarWidth(newWidth);
    };

    const handleMouseUp = () => {
      document.body.style.userSelect = '';
      window.removeEventListener('mousemove', handleMouseMove);
      window.removeEventListener('mouseup', handleMouseUp);
      try {
        localStorage.setItem('jeikcode:sidebar-width', String(sidebarWidthRef.current));
      } catch {}
    };

    document.body.style.userSelect = 'none';
    window.addEventListener('mousemove', handleMouseMove);
    window.addEventListener('mouseup', handleMouseUp);
  };
  const [mcpReloaded, setMcpReloaded] = useState(false);
  const mcpReloadedTimerRef = useRef<number | null>(null);
  // Bounds the connecting-state poll loop (see the poll effect below).
  const mcpPollAttemptsRef = useRef(0);
  const [mcpMenuOpen, setMcpMenuOpen] = useState(false);
  const [mcpMenuPos, setMcpMenuPos] = useState<{ top: number; left: number; width: number } | null>(null);
  const mcpMenuRef = useRef<HTMLDivElement | null>(null);
  const mcpBtnRef = useRef<HTMLButtonElement | null>(null);
  // 项目信任自动确认：签名 = 当前项目 + 被拦截 server 集合。同一次拦截只尝试一次，
  // 失败不循环重试；手动刷新（↻）与项目切换会重置签名，允许再次尝试。
  const mcpAutoTrustSigRef = useRef<string | null>(null);
  // 上次已拉取过能力表的项目身份（cwd|projectHash），用于项目切换后补拉一次。
  const capProjectKeyRef = useRef('');

  // Per-session kebab menu: which session, where to anchor, and which outer actions overflowed.
  const [menuFor, setMenuFor] = useState<string | null>(null);
  const [menuPos, setMenuPos] = useState<SessionMenuPos | null>(null);
  const [menuTargets, setMenuTargets] = useState<SessionMetaWithProject[]>([]);
  const [menuOverflow, setMenuOverflow] = useState<SessionOuterAction[]>([]);
  const [menuOpenedFrom, setMenuOpenedFrom] = useState<'kebab' | 'context'>('kebab');

  // Project kebab menu (always houses GitHub review + any overflowed actions).
  const [projectMenu, setProjectMenu] = useState<{
    project: ProjectInfo;
    overflow: ProjectOuterAction[];
    pos: AnchoredMenuPos;
  } | null>(null);
  const projectMenuRef = useRef<HTMLDivElement | null>(null);
  const projectMenuAnchorRef = useRef<HTMLElement | null>(null);

  // Project Copy dropdown menu (Copy project name / Copy project path).
  const [projectCopyMenu, setProjectCopyMenu] = useState<{
    project: ProjectInfo;
    pos: AnchoredMenuPos;
  } | null>(null);
  const projectCopyMenuRef = useRef<HTMLDivElement | null>(null);
  const projectCopyAnchorRef = useRef<HTMLElement | null>(null);

  // 会话复制下拉菜单（复制会话名称 / 复制 Session ID / 复制会话路径）。
  const [sessionCopyMenu, setSessionCopyMenu] = useState<{
    session: SessionMetaWithProject;
    pos: AnchoredMenuPos;
  } | null>(null);
  const sessionCopyMenuRef = useRef<HTMLDivElement | null>(null);
  const sessionCopyAnchorRef = useRef<HTMLElement | null>(null);

  // Observed .session-list-body width for responsive outer-icon vs three-dot overflow.
  const [rowContainerWidth, setRowContainerWidth] = useState<number>(() => {
    const mobile = typeof window !== 'undefined' && window.matchMedia('(max-width: 768px)').matches;
    const base = mobile && typeof window !== 'undefined'
      ? Math.min(320, Math.round(window.innerWidth * 0.86))
      : sidebarWidth;
    return Math.max(160, base - 20);
  });
  // Session search: a centered modal dialog (same .modal-overlay/.modal-card
  // family as the rename/delete dialogs), closes on backdrop click / Escape.
  const [searchOpen, setSearchOpen] = useState(false);
  const [searchQuery, setSearchQuery] = useState('');
  // Cross-project search results (deep title + content part penetration across ALL projects).
  const [searchResults, setSearchResults] = useState<SessionSearchHit[]>([]);
  const [searchBusy, setSearchBusy] = useState(false);
  const [modalAllProjects, setModalAllProjects] = useState<ProjectInfo[]>([]);
  const [modalProjectSessions, setModalProjectSessions] = useState<Record<string, SessionMetaWithProject[]>>({});
  const [modalCatalogLoading, setModalCatalogLoading] = useState(false);
  const [searchCollapsedProjects, setSearchCollapsedProjects] = useState<Set<string>>(() => new Set());
  const [searchCollapsedSchedules, setSearchCollapsedSchedules] = useState<Set<string>>(() => new Set());
  const [expandedSearchHitSessions, setExpandedSearchHitSessions] = useState<Set<string>>(() => new Set());
  const [searchFilterOpen, setSearchFilterOpen] = useState(true);
  const [searchStatusFilter, setSearchStatusFilter] = useState<SearchStatusFilter>('all');
  const [searchTimeField, setSearchTimeField] = useState<SearchTimeField>('last_active');
  const [searchStartText, setSearchStartText] = useState('');
  const [searchEndText, setSearchEndText] = useState('');
  const [openDatePickerEdge, setOpenDatePickerEdge] = useState<'start' | 'end' | null>(null);
  const [searchServerSynced, setSearchServerSynced] = useState(false);
  const searchInputRef = useRef<HTMLInputElement | null>(null);
  // 遮罩空白处点击关闭：若时间选择器弹层正在展开，先关闭时间弹层；避免拖拽划词误关弹窗。
  const searchBackdropDismiss = useBackdropDismiss(() => {
    if (openDatePickerEdge !== null) {
      setOpenDatePickerEdge(null);
      return;
    }
    setSearchOpen(false);
  });
  const [renameTarget, setRenameTarget] = useState<SessionMetaWithProject | null>(null);
  const [forkTarget, setForkTarget] = useState<{
    session: SessionMetaWithProject;
    anchorEl: HTMLElement | null;
  } | null>(null);
  const [forkSubmitting, setForkSubmitting] = useState(false);
  const [deleteTargets, setDeleteTargets] = useState<SessionMetaWithProject[] | null>(null);
  const [selectMode, setSelectMode] = useState(false);
  const [selectedIds, setSelectedIds] = useState<Set<string>>(new Set());
  // Shift 连续多选的锚点：最近一次 Ctrl/普通点击的行。
  const selectionAnchorRef = useRef<string | null>(null);
  const [pendingDeleteCount, setPendingDeleteCount] = useState(0);
  const [deleteError, setDeleteError] = useState<string | null>(null);
  // Settings menu (3 entries → each opens its own dialog), fixed-anchored above the button.
  const [settingsMenuOpen, setSettingsMenuOpen] = useState(false);
  const [settingsSub, setSettingsSub] = useState<'theme' | 'language' | null>(null);
  const [settingsMenuPos, setSettingsMenuPos] = useState<{ left: number; bottom: number } | null>(null);
  const itemMenuRef = useRef<HTMLDivElement | null>(null);
  const menuAnchorRef = useRef<HTMLElement | null>(null);
  const settingsMenuRef = useRef<HTMLDivElement | null>(null);
  const settingsAnchorRef = useRef<HTMLElement | null>(null);

  // Guards against out-of-order load responses: switching project sets
  // projectHash '' → bucket, firing two loads (the capped fallback, then the
  // per-project fetch). The fallback reads every project and is SLOWER, so
  // without this it can land last and clobber the correct per-project list with
  // the capped one. Only the newest load's response is applied.
  const loadEpochRef = useRef(0);
  function loadSessions(silent = false) {
    const epoch = ++loadEpochRef.current;
    if (!silent) setLoading(true);
    // 加载全局会话
    listSessions()
      .then((list) => {
        if (epoch !== loadEpochRef.current) return;
        setSessions(list);
        if (activeSessionId) {
          const found = list.find((s) => s.id === activeSessionId);
          if (found) onActiveSessionMeta?.(found);
        }
      })
      .catch(() => {
        if (epoch === loadEpochRef.current) setSessions([]);
      })
      .finally(() => {
        if (epoch === loadEpochRef.current) setLoading(false);
      });
  }

  const coldBootAppliedRef = useRef(false);

  // 刷新指定项目或所有展开项目的会话列表缓存（读取 ref，不再因折叠展开或切项目改动回调身份触发全刷）
  const refreshProjectSessions = useCallback((targetHashes?: string[]) => {
    const hashes = new Set<string>(targetHashes ?? []);
    if (projectHashRef.current) hashes.add(projectHashRef.current);
    expandedProjectsRef.current.forEach((h) => hashes.add(h));

    hashes.forEach((hash) => {
      listProjectSessions(hash)
        .then((list) => {
          setProjectSessionsMap((m) => ({ ...m, [hash]: list }));
        })
        .catch(() => {});
    });
  }, []);

  const applySidebarView = useCallback((view: SidebarProjects) => {
    const hidden = new Set(view.hidden);
    for (const hash of pendingHideRef.current) {
      if (hidden.has(hash)) pendingHideRef.current.delete(hash);
      else hidden.add(hash);
    }
    for (const hash of pendingRevealRef.current) {
      if (!hidden.has(hash)) pendingRevealRef.current.delete(hash);
      else hidden.delete(hash);
    }
    setHiddenProjectHashes(hidden);
    setPinnedProjects(view.pinned ?? []);

    const nextPinnedProjects: Record<string, number> = { ...(view.pinned_projects ?? {}) };
    for (const [hash, wantPinned] of pendingPinProjectsRef.current.entries()) {
      const serverPinned = Boolean(nextPinnedProjects[hash]);
      if (serverPinned === wantPinned) {
        pendingPinProjectsRef.current.delete(hash);
      } else if (wantPinned) {
        nextPinnedProjects[hash] = Date.now();
      } else {
        delete nextPinnedProjects[hash];
      }
    }
    setPinnedProjectsMap(nextPinnedProjects);

    const nextPinnedSessions: Record<string, number> = { ...(view.pinned_sessions ?? {}) };
    for (const [sessionId, wantPinned] of pendingPinSessionsRef.current.entries()) {
      const serverPinned = Boolean(nextPinnedSessions[sessionId]);
      if (serverPinned === wantPinned) {
        pendingPinSessionsRef.current.delete(sessionId);
      } else if (wantPinned) {
        nextPinnedSessions[sessionId] = Date.now();
      } else {
        delete nextPinnedSessions[sessionId];
      }
    }
    setPinnedSessionsMap(nextPinnedSessions);

    if (
      view.locked_projects !== undefined &&
      pendingLockProjectsInFlightRef.current === 0
    ) {
      lockedProjectSlotsRef.current = view.locked_projects;
      setLockedProjectSlots(view.locked_projects);
    }
    if (
      view.locked_sessions !== undefined &&
      pendingLockSessionsInFlightRef.current === 0
    ) {
      lockedSessionSlotsRef.current = view.locked_sessions;
      setLockedSessionSlots(view.locked_sessions);
    }
  }, []);

  const loadSidebar = useCallback(() => {
    getSidebarProjects().then(applySidebarView).catch(() => {});
  }, [applySidebarView]);

  // ── 纯事件驱动侧栏刷新机制 ──
  // 首次冷启动通过 `/api/bootstrap` 一次性喂入 health/projects/sessions/sidebar/active_chat_ids，
  // 后续 reloadKey 变更或切回前台再按需单独校验。
  useEffect(() => {
    const refresh = () => {
      if (document.hidden) return;
      if (!coldBootAppliedRef.current) {
        coldBootAppliedRef.current = true;
        getBootstrap()
          .then((boot) => {
            if (Array.isArray(boot.sessions)) {
              setSessions(boot.sessions);
              if (activeSessionId) {
                const found = boot.sessions.find((s) => s.id === activeSessionId);
                if (found) onActiveSessionMeta?.(found);
              }
              setLoading(false);
            }
            if (Array.isArray(boot.projects)) setProjects(boot.projects);
            if (boot.sidebar) applySidebarView(boot.sidebar);
            if (Array.isArray(boot.active_chat_ids)) setActiveIds(boot.active_chat_ids);
            if (boot.health?.version) {
              const running = normalizeAppVersion(boot.health.version);
              if (running) setAppVersion(running);
            }
            refreshProjectSessions();
          })
          .catch(() => {
            loadSessions(true);
            refreshProjectSessions();
            loadSidebar();
            getActiveChatSessions().then(setActiveIds).catch(() => {});
            getProjects().then(setProjects).catch(() => setProjects([]));
            getHealth()
              .then((info) => {
                const running = normalizeAppVersion(info.version);
                if (running) setAppVersion(running);
              })
              .catch(() => {});
          });
        return;
      }
      invalidateBootstrapCache();
      loadSessions(true);
      refreshProjectSessions();
      loadSidebar();
      getActiveChatSessions()
        .then(setActiveIds)
        .catch(() => {});
    };

    const onVisibility = () => {
      if (!document.hidden) refresh();
    };
    document.addEventListener('visibilitychange', onVisibility);

    refresh();

    return () => {
      document.removeEventListener('visibilitychange', onVisibility);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [reloadKey, refreshProjectSessions, loadSidebar, applySidebarView]);

  // ── 跨实例增量订阅（无轮询、无整表重拉）──
  // 服务端只推“变了什么”（带 payload），这里按 id 就地 upsert/删行并同步失效缓存；
  // 刷新后仍以同一份本地缓存恢复，与后端保持最终一致。
  const refreshCapabilitiesRef = useRef<() => void>(() => {});
  const capSyncCountRef = useRef(0);
  // The global-event subscription is not re-created on cwd changes; keep the
  // filter reading the latest project instead of the mount-time value.
  const cwdForCapabilitiesRef = useRef(cwd);
  cwdForCapabilitiesRef.current = cwd;
  useEffect(() => {
    return onGlobalEvent((event) => {
      if (event.type === 'sync') {
        if (++capSyncCountRef.current > 1) {
          refreshCapabilitiesRef.current();
        }
        loadSidebar();
        return;
      }
      if (event.type === 'config_reloaded') {
        refreshCapabilitiesRef.current();
        return;
      }
      if (event.type === 'capabilities_changed') {
        // MCP / 技能开关是持久化系统设置：远端实例改动后立即重拉面板，
        // 而不是等用户手动展开或整页刷新才看到新状态。只刷新当前项目，
        // 避免别的项目的广播把本项目的在途 toggle 冲掉。
        const eventDir = event.working_dir;
        const currentCwd = cwdForCapabilitiesRef.current;
        if (eventDir && currentCwd) {
          if (normalizeCapabilityDir(eventDir) !== normalizeCapabilityDir(currentCwd)) return;
        }
        refreshCapabilitiesRef.current();
        return;
      }
      if (event.type === 'session_upsert') {
        const row = event.session;
        setSessions((cur) => mergeSessionRow(cur, row));
        setProjectSessionsMap((prev) => {
          const list = prev[row.project_hash];
          if (!list) return prev; // 未展开/未加载的项目不凭空造列表
          return { ...prev, [row.project_hash]: mergeSessionRow(list, row) };
        });
        // 若新会话激活了一个尚不在侧栏项目列表里的工作区，增量拉取一次项目列表使其即时归档展示
        if (row.project_hash) {
          setProjects((prev) => {
            if (!prev.some((p) => p.hash === row.project_hash)) {
              getProjects().then(setProjects).catch(() => {});
            }
            return prev;
          });
        }
        return;
      }
      if (event.type === 'session_mode') {
        if (!event.session_id) return;
        setSessions((cur) =>
          cur.map((s) => (s.id === event.session_id ? { ...s, approval_mode: event.mode } : s))
        );
        setProjectSessionsMap((prev) => {
          let changed = false;
          const next: typeof prev = {};
          for (const [hash, list] of Object.entries(prev)) {
            const updated = list.map((s) =>
              s.id === event.session_id ? { ...s, approval_mode: event.mode } : s
            );
            if (updated !== list) changed = true;
            next[hash] = updated;
          }
          return changed ? next : prev;
        });
        return;
      }
      if (event.type === 'model_config') {
        if (!event.session_id) return;
        const applyModelPatch = (s: SessionMetaWithProject): SessionMetaWithProject => {
          if (s.id !== event.session_id) return s;
          return {
            ...s,
            ...(event.provider && !event.request_params_only ? { preferred_model: event.provider } : {}),
            ...(event.effort
              ? {
                  reasoning_effort: event.effort.reasoning_effort ?? null,
                  thinking_budget: event.effort.thinking_budget ?? null,
                }
              : {}),
          };
        };
        setSessions((cur) => cur.map(applyModelPatch));
        setProjectSessionsMap((prev) => {
          let changed = false;
          const next: typeof prev = {};
          for (const [hash, list] of Object.entries(prev)) {
            let listChanged = false;
            const updated = list.map((s) => {
              const patched = applyModelPatch(s);
              if (patched !== s) listChanged = true;
              return patched;
            });
            if (listChanged) changed = true;
            next[hash] = updated;
          }
          return changed ? next : prev;
        });
        return;
      }
      if (event.type === 'session_deleted') {
        const existedLocally =
          sessionsRef.current.some((s) => s.id === event.session_id) ||
          Object.values(projectSessionsMapRef.current).some((list) =>
            list.some((s) => s.id === event.session_id),
          );
        const removed = new Set([event.session_id]);
        setSessions((cur) => removeSessionRows(cur, removed));
        setProjectSessionsMap((prev) => {
          let changed = false;
          const next: typeof prev = {};
          for (const [hash, list] of Object.entries(prev)) {
            const filtered = removeSessionRows(list, removed);
            if (filtered !== list) changed = true;
            next[hash] = filtered;
          }
          return changed ? next : prev;
        });
        if (existedLocally) {
          setProjects((prev) =>
            prev.map((proj) =>
              proj.hash === event.project_hash
                ? { ...proj, session_count: Math.max(0, proj.session_count - 1) }
                : proj
            )
          );
        }
        setSelectedIds((cur) => {
          if (!cur.has(event.session_id)) return cur;
          const next = new Set(cur);
          next.delete(event.session_id);
          return next;
        });
        setActiveIds((cur) =>
          cur.includes(event.session_id)
            ? cur.filter((id) => id !== event.session_id)
            : cur,
        );
        // 缓存必须同步失效，否则幽灵会话会在下一次读取时复活。
        void deleteSessionCache(event.project_hash, event.session_id);
        setLockedSessionSlots((prev) => {
          if (!(event.session_id in prev)) return prev;
          const next = { ...prev };
          delete next[event.session_id];
          return next;
        });
        return;
      }
      if (event.type === 'project_purged') {
        const removedIds = new Set(event.deleted_session_ids || []);
        setLockedProjectSlots((prev) => {
          if (!(event.project_hash in prev)) return prev;
          const next = { ...prev };
          delete next[event.project_hash];
          return next;
        });
        setLockedSessionSlots((prev) => {
          let changed = false;
          const next = { ...prev };
          for (const sid of removedIds) {
            if (sid in next) {
              delete next[sid];
              changed = true;
            }
          }
          return changed ? next : prev;
        });
        setHiddenProjectHashes((prev) => {
          const next = new Set(prev);
          next.add(event.project_hash);
          return next;
        });
        setSessions((cur) => removeSessionRows(cur, removedIds));
        setProjectSessionsMap((prev) => {
          if (!prev[event.project_hash]) return prev;
          const next = { ...prev };
          next[event.project_hash] = [];
          return next;
        });
        setModalProjectSessions((prev) => {
          if (!prev[event.project_hash]) return prev;
          const next = { ...prev };
          next[event.project_hash] = [];
          return next;
        });
        setProjects((prev) =>
          prev.map((proj) =>
            proj.hash === event.project_hash ? { ...proj, session_count: 0 } : proj,
          ),
        );
        setSelectedIds((cur) => {
          const next = new Set(cur);
          let changed = false;
          for (const sid of removedIds) {
            if (next.delete(sid)) changed = true;
          }
          return changed ? next : cur;
        });
        setActiveIds((cur) => cur.filter((id) => !removedIds.has(id)));
        for (const sid of removedIds) {
          void deleteSessionCache(event.project_hash, sid);
        }
        return;
      }
      if (event.type === 'runtime_activity') {
        setActiveIds((cur) => {
          const has = cur.includes(event.session_id);
          if (event.running && !has) return [...cur, event.session_id];
          if (!event.running && has) return cur.filter((id) => id !== event.session_id);
          return cur;
        });
        return;
      }
      if (event.type === 'activity') {
        setActiveIds((cur) => {
          const has = cur.includes(event.session_id);
          if (event.running && !has) return [...cur, event.session_id];
          if (!event.running && has) return cur.filter((id) => id !== event.session_id);
          return cur;
        });
        return;
      }
      if (event.type === 'sidebar_projects') {
        applySidebarView({
          hidden: Array.isArray(event.hidden) ? event.hidden : [],
          pinned: event.pinned ?? [],
          pinned_projects: event.pinned_projects ?? {},
          pinned_sessions: event.pinned_sessions ?? {},
          ...(event.locked_projects !== undefined ? { locked_projects: event.locked_projects } : {}),
          ...(event.locked_sessions !== undefined ? { locked_sessions: event.locked_sessions } : {}),
        });
      }
    });
  }, [applySidebarView, loadSidebar]);

  useEffect(() => {
    if (activeSessionId !== previousActiveSessionIdRef.current) {
      pendingCenterSessionIdRef.current = activeSessionId;
      previousActiveSessionIdRef.current = activeSessionId;
    }
  }, [activeSessionId]);

  // 首帧恢复上次的列表滚动位置（在浏览器绘制前完成，避免先看到顶部再跳）。
  useLayoutEffect(() => {
    const top = restoredScrollTopRef.current;
    if (top == null) return;
    const container = sessionListBodyRef.current;
    if (!container) return;
    container.scrollTop = Math.max(0, Math.min(top, container.scrollHeight - container.clientHeight));
    restoredScrollTopRef.current = null; // 只恢复一次，后续网络更新不再拉回旧位置
    pendingCenterSessionIdRef.current = null;
  }, [sidebarTab, collapsed, sessions.length, projectSessionsMap, expandedProjects, projects]);

  // 展开状态属于「本浏览器上次看到的样子」，刷新后原样恢复；跨设备冷启动
  // 没有本地记忆，才由下方的活跃/忙碌自动展开兜底决定。
  useEffect(() => {
    saveExpandedProjects(expandedProjects);
  }, [expandedProjects]);

  // 每次侧栏真实渲染后把这一屏存成快照；刷新首帧先还原它，
  // 服务端数据到达后再按 id 就地合并，绝不再经历“空列表 → 重排 → 选中”。
  const sidebarSnapshotRef = useRef<SidebarSnapshot | null>(null);
  sidebarSnapshotRef.current = {
    projects,
    pinned: pinnedProjects,
    sessions,
    projectSessions: projectSessionsMap,
    hidden: [...hiddenProjectHashes],
    pinnedProjectsMap,
    pinnedSessionsMap,
  };
  useEffect(() => {
    const timer = window.setTimeout(() => {
      const snapshot = sidebarSnapshotRef.current;
      if (snapshot) {
        saveSidebarSnapshot({
          ...snapshot,
          scrollTop: sessionListBodyRef.current?.scrollTop ?? snapshot.scrollTop ?? 0,
        });
      }
    }, 250);
    return () => window.clearTimeout(timer);
  }, [projects, pinnedProjects, sessions, projectSessionsMap, hiddenProjectHashes, pinnedProjectsMap, pinnedSessionsMap]);

  // 刷新/关闭页面前同步落盘，避免刚好赶在 250ms 防抖窗口内丢掉最后一次状态。
  useEffect(() => {
    const flush = () => {
      const snapshot = sidebarSnapshotRef.current;
      if (!snapshot) return;
      saveSidebarSnapshot({
        ...snapshot,
        scrollTop: sessionListBodyRef.current?.scrollTop ?? snapshot.scrollTop ?? 0,
      });
    };
    const onVisibility = () => {
      if (document.visibilityState === 'hidden') flush();
    };
    window.addEventListener('pagehide', flush);
    window.addEventListener('beforeunload', flush);
    document.addEventListener('visibilitychange', onVisibility);
    return () => {
      window.removeEventListener('pagehide', flush);
      window.removeEventListener('beforeunload', flush);
      document.removeEventListener('visibilitychange', onVisibility);
    };
  }, []);

  useEffect(() => {
    const pendingId = pendingCenterSessionIdRef.current;
    if (loading || collapsed || !pendingId || pendingId !== activeSessionId) return;
    const container = sessionListBodyRef.current;
    const item = activeSessionItemRef.current;
    if (!container || !item || !container.contains(item)) return;
    item.scrollIntoView({
      behavior: initialCenterDoneRef.current ? 'smooth' : 'auto',
      block: 'center',
      inline: 'nearest',
    });
    initialCenterDoneRef.current = true;
    pendingCenterSessionIdRef.current = null;
  }, [activeSessionId, activeProjectHash, collapsed, loading, sessions, projectSessionsMap, expandedProjects, projectHash]);

  useEffect(() => {
    if (reloadKey === 0) return;
    getProjects()
      .then(setProjects)
      .catch(() => setProjects([]));
  }, [reloadKey]);

  useEffect(() => {
    if (!projectHash) return;
    // 静默预加载当前项目的会话列表缓存，不强行默认自动展开空闲项目
    if (!projectSessionsMapRef.current[projectHash]) {
      listProjectSessions(projectHash)
        .then((list) => {
          setProjectSessionsMap((m) => ({ ...m, [projectHash]: list }));
        })
        .catch(() => {});
    }
  }, [projectHash]);

  // 当前会话所属项目必须在会话数据就绪后自动展开。刷新时 activeSessionId 往往
  // 先于 /sessions 与 /projects/:hash/sessions 到达；旧实现只跑一次、拿不到 hash
  // 就永久放弃，于是空闲会话的分组一直折叠（忙碌会话只是被忙碌兜底碰巧展开）。
  // 这里保留待展开目标，等列表/元数据任一到达后再完成一次，不重复覆盖用户操作。
  useEffect(() => {
    if (!activeSessionId) {
      pendingAutoExpandSessionRef.current = null;
      lastActiveSessionIdRef.current = null;
      return;
    }
    if (lastActiveSessionIdRef.current !== activeSessionId) {
      const isInitialSelection = lastActiveSessionIdRef.current === null;
      lastActiveSessionIdRef.current = activeSessionId;
      pendingAutoExpandSessionRef.current = { id: activeSessionId, projectHash: activeProjectHash };
      if (!(isInitialSelection && initialScrollWasRestoredRef.current)) {
        pendingCenterSessionIdRef.current = activeSessionId;
      }
    }
    const pending = pendingAutoExpandSessionRef.current;
    if (!pending || pending.id !== activeSessionId) return;
    if (!pending.projectHash && activeProjectHash) pending.projectHash = activeProjectHash;

    let targetHash = pending.projectHash;
    if (!targetHash) {
      for (const s of sessionsRef.current) {
        if (s.id === activeSessionId && s.project_hash) {
          targetHash = s.project_hash;
          break;
        }
      }
    }
    if (!targetHash) {
      for (const [pHash, pList] of Object.entries(projectSessionsMapRef.current)) {
        if (pList.some((s) => s.id === activeSessionId)) {
          targetHash = pHash;
          break;
        }
      }
    }
    if (!targetHash) return; // 列表尚未就绪：等 sessions / projectSessionsMap 变化后重试。
    pendingAutoExpandSessionRef.current = null;
    if (!manuallyCollapsedProjectsRef.current.has(targetHash)) {
      openProjectInSidebar(targetHash);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [activeSessionId, activeProjectHash, sessions, projectSessionsMap, projects, allOptimistic]);

  // 当有乐观会话产生时，自动展开其归属的项目文件夹，确保新会话立即呈现在视线中
  useEffect(() => {
    for (const opt of allOptimistic) {
      if (opt.project_hash) {
        setExpandedProjects((prev) => {
          if (prev.has(opt.project_hash!)) return prev;
          const next = new Set(prev);
          next.add(opt.project_hash!);
          return next;
        });
      }
    }
  }, [allOptimistic]);

  function toggleProjectExpand(hash: string) {
    initialAutoExpandedHashRef.current = null;
    const next = new Set(expandedProjectsRef.current);
    if (next.has(hash)) {
      next.delete(hash);
      manuallyCollapsedProjectsRef.current.add(hash);
      // 手动收起分组时丢弃该分组的「展开更多」瞬态，
      // 下次重新展开回到稳定的 5 条 + 展开更多。
      setShowAllProjects((prev) => {
        if (!prev.has(hash)) return prev;
        const rest = new Set(prev);
        rest.delete(hash);
        return rest;
      });
    } else {
      next.add(hash);
      manuallyCollapsedProjectsRef.current.delete(hash);
      if (!projectSessionsMapRef.current[hash]) {
        listProjectSessions(hash)
          .then((list) => {
            setProjectSessionsMap((m) => ({ ...m, [hash]: list }));
          })
          .catch(() => {});
      }
    }
    expandedProjectsRef.current = next;
    setExpandedProjects(next);
    // 同步落盘：折叠/展开与外层的展开记忆必须一起更新，
    // 否则紧接着的刷新可能读到「既展开又手动折叠」的冲突快照。
    saveExpandedProjects(next);
    saveManuallyCollapsedProjects(manuallyCollapsedProjectsRef.current);
  }

  function toggleShowAll(hash: string) {
    setShowAllProjects((prev) => {
      const next = new Set(prev);
      if (next.has(hash)) {
        next.delete(hash);
        setExpandedRenderCap((caps) => {
          if (!(hash in caps)) return caps;
          const copy = { ...caps };
          delete copy[hash];
          return copy;
        });
      } else {
        next.add(hash);
        setExpandedRenderCap((caps) => ({ ...caps, [hash]: SIDEBAR_EXPAND_STEP }));
        if (!projectSessionsMap[hash]) {
          listProjectSessions(hash)
            .then((list) => {
              setProjectSessionsMap((m) => ({ ...m, [hash]: list }));
            })
            .catch(() => {});
        }
      }
      return next;
    });
  }

  function showMoreWindow(hash: string) {
    setExpandedRenderCap((caps) => ({
      ...caps,
      [hash]: (caps[hash] ?? SIDEBAR_EXPAND_STEP) + SIDEBAR_EXPAND_STEP,
    }));
  }

  function openProjectInSidebar(hash: string) {
    if (!hash || manuallyCollapsedProjectsRef.current.has(hash)) return;
    if (!expandedProjectsRef.current.has(hash)) {
      const next = new Set(expandedProjectsRef.current);
      next.add(hash);
      expandedProjectsRef.current = next;
      setExpandedProjects(next);
      saveExpandedProjects(next);
    }
    if (projectSessionsMapRef.current[hash]) return;
    listProjectSessions(hash)
      .then((list) => {
        setProjectSessionsMap((m) => ({ ...m, [hash]: list }));
      })
      .catch(() => {});
  }

  /** 若目标项目此前处于隐藏状态则立即取消隐藏并向服务端确认，防止复制/移动后在侧栏找不到。 */
  const unhideProjectHash = useCallback(
    (hash: string) => {
      if (!hash || !hiddenProjectHashesRef.current.has(hash)) return;
      if (revealingRef.current.has(hash)) return;
      revealingRef.current.add(hash);
      pendingRevealRef.current.add(hash);
      pendingHideRef.current.delete(hash);
      setHiddenProjectHashes((prev) => {
        if (!prev.has(hash)) return prev;
        const next = new Set(prev);
        next.delete(hash);
        return next;
      });
      revealSidebarProject(hash)
        .then((view) => {
          pendingRevealRef.current.delete(hash);
          applySidebarView(view);
        })
        .catch(() => {})
        .finally(() => revealingRef.current.delete(hash));
    },
    [applySidebarView],
  );

  async function adoptProjectDirectory(path: string) {
    const clean = stripExtendedPathPrefix(path);
    let dir = clean;
    let hash: string | undefined;
    try {
      const info = await showSidebarProject(clean);
      dir = stripExtendedPathPrefix(info.working_dir || clean);
      hash = info.hash;
      pendingRevealRef.current.add(info.hash);
      pendingHideRef.current.delete(info.hash);
      setHiddenProjectHashes((prev) => {
        if (!prev.has(info.hash)) return prev;
        const next = new Set(prev);
        next.delete(info.hash);
        return next;
      });
      setPinnedProjects((prev) => (prev.some((p) => p.hash === info.hash) ? prev : [...prev, info]));
      openProjectInSidebar(info.hash);
      getProjects().then(setProjects).catch(() => {});
    } catch (err) {
      console.warn('show project failed:', err);
    }
    onSwitchProject?.(dir, hash);
  }

  async function handleOpenNativeDirectory() {
    // 远端浏览器不调用 /fs/pick_dir（避免在服务端宿主机弹原生框）
    if (nativePickPendingRef.current) return;
    setPickingNativeDir(true);
    try {
      await pickDirectoryWithFallback({
        isLoopback: isLoopbackHost(window.location.hostname),
        inFlightRef: nativePickPendingRef,
        onPicked: (path) => adoptProjectDirectory(path),
        onFallback: () => setWebPickerOpen(true),
      });
    } finally {
      setPickingNativeDir(false);
    }
  }

  useEffect(() => {
    try {
      const raw = localStorage.getItem('jeikcode:hidden-project-hashes');
      if (!raw) return;
      localStorage.removeItem('jeikcode:hidden-project-hashes');
      const arr = JSON.parse(raw);
      if (!Array.isArray(arr)) return;
      for (const hash of arr) {
        if (typeof hash !== 'string' || !hash) continue;
        pendingHideRef.current.add(hash);
        void hideSidebarProject(hash).catch(() => {});
      }
    } catch {
      /* ignore a corrupt local cache */
    }
  }, []);

  useEffect(() => {
    loadSidebar();
    const onRefresh = () => loadSidebar();
    window.addEventListener('jeikcode:sidebar_projects', onRefresh);
    let channel: BroadcastChannel | null = null;
    try {
      channel = new BroadcastChannel('jeikcode_sidebar_projects');
      channel.onmessage = () => loadSidebar();
    } catch {
      /* BroadcastChannel unavailable */
    }
    return () => {
      window.removeEventListener('jeikcode:sidebar_projects', onRefresh);
      channel?.close();
    };
  }, [loadSidebar]);

  useEffect(() => {
    const prev = prevHiddenRef.current;
    const reappeared: string[] = [];
    for (const hash of prev) {
      if (!hiddenProjectHashes.has(hash)) reappeared.push(hash);
    }
    prevHiddenRef.current = hiddenProjectHashes;
    for (const hash of reappeared) openProjectInSidebar(hash);
  }, [hiddenProjectHashes]);

  useEffect(() => {
    let cancelled = false;
    const running = new Set(extraRunningIds !== undefined ? extraRunningIds : activeIds);
    const known = new Map<string, string>();
    const knownRows = new Map<string, SessionMetaWithProject>();
    const take = (session: SessionMetaWithProject) => {
      if (!session.id) return;
      // 与 known 的覆盖顺序保持一致：乐观条目 > 项目桶 > 全局列表。
      if (session.project_hash) {
        known.set(session.id, session.project_hash);
        knownRows.set(session.id, session);
      } else if (!knownRows.has(session.id)) {
        knownRows.set(session.id, session);
      }
    };
    for (const session of sessionsRef.current) take(session);
    for (const list of Object.values(projectSessionsMapRef.current)) {
      for (const session of list) take(session);
    }
    for (const session of allOptimistic) take(session);

    // 收集所有包含忙碌会话或乐观会话的项目 hash
    const busyHashes = new Set<string>();
    for (const id of running) {
      const hash = known.get(id);
      if (hash) busyHashes.add(hash);
    }
    for (const session of allOptimistic) {
      if (session.project_hash) {
        busyHashes.add(session.project_hash);
      }
    }

    const missing = [...running].filter((id) => !known.has(id));
    void (async () => {
      for (const id of missing) {
        try {
          const found = await resolveSession(id);
          if (cancelled || !found?.project_hash) continue;
          busyHashes.add(found.project_hash);
          knownRows.set(found.id, found);
        } catch {
          /* the next poll retries */
        }
      }
      if (cancelled) return;

      // 运行中的会话必须落在自己的项目桶里：展开分组时才能看到所有蓝圈会话。
      // 项目桶可能是旧快照 / 只包含已落盘历史，而全局 /sessions 只保留最近 50 条，
      // 因此这里把当前已知的运行行按 id 补进对应桶（不改动已有行，避免刷新时重排）。
      const runningRows = [...running]
        .map((id) => knownRows.get(id))
        .filter((row): row is SessionMetaWithProject => !!row?.project_hash);
      if (runningRows.length > 0) {
        setProjectSessionsMap((prev) => {
          let changed = false;
          const next = { ...prev };
          for (const row of runningRows) {
            const hash = row.project_hash!;
            const list = next[hash] ?? [];
            if (list.some((session) => session.id === row.id)) continue;
            next[hash] = [row, ...list];
            changed = true;
          }
          return changed ? next : prev;
        });
      }

      // 1. 如果有包含忙碌会话的项目被隐藏（hidden），自动解除隐藏
      for (const hash of busyHashes) {
        unhideProjectHash(hash);
      }

      // 2. 自动展开所有包含忙碌会话的项目（支持展开多个）
      if (busyHashes.size > 0) {
        for (const hash of busyHashes) {
          if (!manuallyCollapsedProjectsRef.current.has(hash)) {
            openProjectInSidebar(hash);
          }
        }
      }
    })();

    return () => {
      cancelled = true;
    };
  }, [activeIds, extraRunningIds, allOptimistic, hiddenProjectHashes, applySidebarView]);

  // Measure .session-list-body clientWidth so project & session rows dynamically move
  // overflowing action buttons into three dots (⋮) when space gets tight (small phones / narrow drawer).
  useEffect(() => {
    const el = sessionListBodyRef.current;
    if (!el) return;
    let rafId: number | null = null;
    const syncWidth = () => {
      const w = el.clientWidth;
      if (w > 0) {
        setRowContainerWidth((prev) => (Math.abs(prev - w) < 1 ? prev : w));
      }
    };
    syncWidth();
    if (typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(() => {
      if (rafId !== null) window.cancelAnimationFrame(rafId);
      rafId = window.requestAnimationFrame(() => {
        rafId = null;
        syncWidth();
      });
    });
    observer.observe(el);
    return () => {
      if (rafId !== null) window.cancelAnimationFrame(rafId);
      observer.disconnect();
    };
  }, [collapsed, open, isMobile, sidebarTab]);

  useEffect(() => {
    return () => {
      if (copiedFlashTimerRef.current !== null) {
        window.clearTimeout(copiedFlashTimerRef.current);
      }
    };
  }, []);

  function flashCopiedKey(key: string) {
    setCopiedFlashKey(key);
    if (copiedFlashTimerRef.current !== null) {
      window.clearTimeout(copiedFlashTimerRef.current);
    }
    copiedFlashTimerRef.current = window.setTimeout(() => {
      setCopiedFlashKey(null);
      copiedFlashTimerRef.current = null;
    }, 1400);
  }

  async function handleCopyText(text: string, flashKey: string, successKey: MsgKey) {
    const value = text.trim();
    if (!value) return;
    const ok = await copyTextToClipboard(value);
    if (ok) {
      flashCopiedKey(flashKey);
      showToast(t(successKey), 'success');
    } else {
      showToast(t('copy.failed'), 'error');
    }
  }

  function anchorPopoverPos(el: HTMLElement, estHeight: number, estWidth = 180): AnchoredMenuPos {
    return anchoredMenuCoords(el.getBoundingClientRect(), estWidth, estHeight, {
      zoom: getPageZoom() || 1.0,
      margin: 8,
    });
  }

  /**
   * 实测修正：不同语言文案宽度差异较大，挂入 DOM 后若实际右边缘超出视口则再向左微调，
   * 既保证窄侧栏时默认向右侧展开、又不至于在小屏手机上溢出右边界。
   */
  useLayoutEffect(() => {
    const menus: Array<HTMLDivElement | null> = [
      menuFor ? itemMenuRef.current : null,
      projectMenu ? projectMenuRef.current : null,
      projectCopyMenu ? projectCopyMenuRef.current : null,
      sessionCopyMenu ? sessionCopyMenuRef.current : null,
    ];
    const zoom = getPageZoom() || 1.0;
    const vw = window.innerWidth / zoom;
    const margin = 8;
    for (const el of menus) {
      if (!el) continue;
      const rect = el.getBoundingClientRect();
      const rightEdge = rect.right / zoom;
      if (rightEdge > vw - margin) {
        const width = rect.width / zoom;
        const clampedLeft = Math.max(margin, Math.round(vw - width - margin));
        el.style.left = `${clampedLeft}px`;
      }
    }
  }, [menuFor, menuPos, projectMenu, projectCopyMenu, sessionCopyMenu]);

  async function handleToggleProjectPin(project: ProjectInfo) {
    const nextPinned = !pinnedProjectsMap[project.hash];
    if (nextPinned) {
      setLockedProjectSlots((prev) => {
        if (!(project.hash in prev)) return prev;
        const next = { ...prev };
        delete next[project.hash];
        return next;
      });
    }
    pendingPinProjectsRef.current.set(project.hash, nextPinned);
    setPinnedProjectsMap((prev) => {
      const next = { ...prev };
      if (nextPinned) next[project.hash] = Date.now();
      else delete next[project.hash];
      return next;
    });
    try {
      const view = await pinSidebarProject(project.hash, nextPinned);
      pendingPinProjectsRef.current.delete(project.hash);
      applySidebarView(view);
    } catch {
      pendingPinProjectsRef.current.delete(project.hash);
      loadSidebar();
    }
  }

  async function handleToggleSessionPin(session: SessionMetaWithProject) {
    if (session.id.startsWith('optimistic-')) return;
    const nextPinned = !pinnedSessionsMap[session.id];
    if (nextPinned) {
      setLockedSessionSlots((prev) => {
        if (!(session.id in prev)) return prev;
        const next = { ...prev };
        delete next[session.id];
        return next;
      });
    }
    pendingPinSessionsRef.current.set(session.id, nextPinned);
    setPinnedSessionsMap((prev) => {
      const next = { ...prev };
      if (nextPinned) next[session.id] = Date.now();
      else delete next[session.id];
      return next;
    });
    try {
      const view = await pinSidebarSession(session.id, nextPinned);
      pendingPinSessionsRef.current.delete(session.id);
      applySidebarView(view);
    } catch {
      pendingPinSessionsRef.current.delete(session.id);
      loadSidebar();
    }
  }

  function openProjectMenu(e: MouseEvent, p: ProjectInfo, overflow: ProjectOuterAction[]) {
    e.preventDefault();
    e.stopPropagation();
    if (projectMenu?.project.hash === p.hash) {
      setProjectMenu(null);
      return;
    }
    setMenuFor(null);
    setProjectCopyMenu(null);
    setSessionCopyMenu(null);
    const el = e.currentTarget as HTMLElement;
    projectMenuAnchorRef.current = el;
    // 固定 2 项（置顶/取消置顶 + GitHub 自动化审查）+ 窄栏溢出动作（其中 copy 展开为 2 行）
    const rowCount =
      2 +
      overflow.length +
      (overflow.includes('copy') ? 1 : 0);
    const estHeight = Math.max(108, rowCount * 38 + 16);
    setProjectMenu({
      project: p,
      overflow,
      pos: anchorPopoverPos(el, estHeight),
    });
  }

  function openProjectCopyMenu(e: MouseEvent, p: ProjectInfo) {
    e.preventDefault();
    e.stopPropagation();
    if (projectCopyMenu?.project.hash === p.hash) {
      setProjectCopyMenu(null);
      return;
    }
    setMenuFor(null);
    setProjectMenu(null);
    setSessionCopyMenu(null);
    const el = e.currentTarget as HTMLElement;
    projectCopyAnchorRef.current = el;
    setProjectCopyMenu({
      project: p,
      pos: anchorPopoverPos(el, 96),
    });
  }

  function openSessionCopyMenu(e: MouseEvent, s: SessionMetaWithProject) {
    e.preventDefault();
    e.stopPropagation();
    if (sessionCopyMenu?.session.id === s.id) {
      setSessionCopyMenu(null);
      return;
    }
    setMenuFor(null);
    setProjectMenu(null);
    setProjectCopyMenu(null);
    const el = e.currentTarget as HTMLElement;
    sessionCopyAnchorRef.current = el;
    const isOptimistic = s.id.startsWith('optimistic-');
    const hasPath = Boolean(stripExtendedPathPrefix(s.working_dir || '').trim());
    const rowCount = 1 + (isOptimistic ? 0 : 1) + (hasPath ? 1 : 0);
    setSessionCopyMenu({
      session: s,
      pos: anchorPopoverPos(el, Math.max(96, rowCount * 38 + 16)),
    });
  }

  useAnchoredMenuDismiss(
    Boolean(projectMenu),
    () => setProjectMenu(null),
    projectMenuRef,
    projectMenuAnchorRef,
    '.project-group-kebab',
  );

  useAnchoredMenuDismiss(
    Boolean(projectCopyMenu),
    () => setProjectCopyMenu(null),
    projectCopyMenuRef,
    projectCopyAnchorRef,
    '.project-group-copy-btn',
  );

  useAnchoredMenuDismiss(
    Boolean(sessionCopyMenu),
    () => setSessionCopyMenu(null),
    sessionCopyMenuRef,
    sessionCopyAnchorRef,
    '.session-item-copy-btn',
  );

  // The kebab menu is fixed-positioned (so the list's overflow can't clip it);
  // close it on outside click, scroll, or resize since it won't track anchors.
  useEffect(() => {
    if (!menuFor) return;
    const close = () => setMenuFor(null);
    const onDown = (e: MouseEvent) => {
      const el = e.target as HTMLElement;
      if (itemMenuRef.current?.contains(el)) return;
      // Clicks on a kebab button are handled by its own toggle.
      if (el.closest?.('.session-item-kebab')) return;
      close();
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return;
      // 捕获阶段截断：菜单打开时 Escape 只负责关闭菜单，
      // 不让主输入框的 Escape 动作（停止/回填）同时触发。
      e.stopPropagation();
      close();
    };
    const onScroll = (e: Event) => {
      if (shouldDismissPopoverOnScroll(e.target, menuAnchorRef.current, itemMenuRef.current)) {
        close();
      }
    };
    document.addEventListener('mousedown', onDown);
    document.addEventListener('keydown', onKey, true);
    window.addEventListener('resize', close);
    window.addEventListener('scroll', onScroll, true);
    // 页面缩放会整体改变 fixed 坐标的视觉比例；菜单打开期间若缩放，
    // 直接关闭而不是让锚点漂移（与资源管理器右键菜单同样的防漂移策略）。
    window.addEventListener('jeikcode:zoom_change', close);
    return () => {
      document.removeEventListener('mousedown', onDown);
      document.removeEventListener('keydown', onKey, true);
      window.removeEventListener('resize', close);
      window.removeEventListener('scroll', onScroll, true);
      window.removeEventListener('jeikcode:zoom_change', close);
    };
  }, [menuFor]);

  function openItemMenu(
    e: MouseEvent,
    session: SessionMetaWithProject,
    overflow: SessionOuterAction[] = [],
  ) {
    e.preventDefault();
    e.stopPropagation();
    if (menuFor === session.id && menuOpenedFrom === 'kebab') {
      setMenuFor(null);
      return;
    }
    setProjectMenu(null);
    setProjectCopyMenu(null);
    setSessionCopyMenu(null);
    const el = e.currentTarget as HTMLElement;
    menuAnchorRef.current = el;
    const copyRows = overflow.includes('copy')
      ? 1 + (!session.id.startsWith('optimistic-') ? 1 : 0) + (stripExtendedPathPrefix(session.working_dir || '').trim() ? 1 : 0)
      : 0;
    const rowCount = 4 + copyRows + (overflow.includes('fork') ? 1 : 0);
    const MENU_EST_HEIGHT = Math.max(168, rowCount * 38 + 16);
    setMenuTargets([session]);
    setMenuOverflow(overflow);
    setMenuOpenedFrom('kebab');
    setMenuPos({ kind: 'anchor', ...anchorPopoverPos(el, MENU_EST_HEIGHT) });
    setMenuFor(session.id);
  }

  /**
   * 右键菜单与三点菜单共用同一套动作。
   *
   * 坐标先用 menuPointFromEvent 按页面缩放归一化并夹进视口；右键已选中的行时
   * 保留多选并把该行置于首位（重命名/导出作用于它，删除作用于全部选中）。
   */
  function openContextMenu(e: MouseEvent, session: SessionMetaWithProject) {
    e.preventDefault();
    e.stopPropagation();
    setProjectMenu(null);
    setProjectCopyMenu(null);
    setSessionCopyMenu(null);
    menuAnchorRef.current = e.currentTarget as HTMLElement;
    const point = menuPointFromEvent(
      e.clientX,
      e.clientY,
      SESSION_CONTEXT_MENU_WIDTH,
      SESSION_CONTEXT_MENU_HEIGHT,
    );
    let targets: SessionMetaWithProject[];
    if (selectedIds.has(session.id)) {
      const others = resolveSessionsByIds(selectedIds).filter((row) => row.id !== session.id);
      targets = [session, ...others];
    } else {
      // 与 Windows 资源管理器一致：右键未选中的行先把它变成唯一选中项。
      setSelectedIds(new Set([session.id]));
      selectionAnchorRef.current = session.id;
      targets = [session];
    }
    setMenuTargets(targets);
    setMenuOverflow([]);
    setMenuOpenedFrom('context');
    setMenuPos({ kind: 'point', top: point.top, left: point.left });
    setMenuFor(session.id);
  }

  /** 按 id 解析完整会话行：全局列表只有最近 50 条，项目桶负责补全历史。 */
  function resolveSessionsByIds(ids: Iterable<string>): SessionMetaWithProject[] {
    const wanted = new Set(ids);
    if (wanted.size === 0) return [];
    const byId = new Map<string, SessionMetaWithProject>();
    const put = (row: SessionMetaWithProject) => {
      if (row.id && !byId.has(row.id)) byId.set(row.id, row);
    };
    for (const row of mergeOptimisticSessions(allOptimistic, sessions)) put(row);
    for (const list of Object.values(projectSessionsMap)) {
      for (const row of list) put(row);
    }
    for (const row of allOptimistic) put(row);
    return [...wanted]
      .map((id) => byId.get(id))
      .filter((row): row is SessionMetaWithProject => !!row);
  }

  function handleRenamed(id: string, name: string) {
    loadSessions();
    setProjectSessionsMap((prev) => {
      const next = { ...prev };
      for (const hash of Object.keys(next)) {
        next[hash] = next[hash].map((s) => (s.id === id ? { ...s, name } : s));
      }
      return next;
    });
    onSessionRenamed?.(id, name);
  }

  function handleDeleted(ids: string[]) {
    // The DELETE response is authoritative for these rows. Removing them locally
    // avoids an O(N) catalog reload after every deletion, which made clearing a
    // large history progressively slow. Invalidate any older in-flight list
    // response so it cannot resurrect the deleted row; normal reload triggers
    // still reconcile the complete list later.
    loadEpochRef.current += 1;
    setLoading(false);
    const removed = new Set(ids);

    // 统计各项目被删除的会话数，用于精准同步扣减 project.session_count（始终读 ref，避免事件监听闭包陈旧）
    const deletedCountByProject: Record<string, number> = {};
    for (const id of ids) {
      let foundHash: string | undefined;
      for (const [hash, list] of Object.entries(projectSessionsMapRef.current)) {
        if (list.some((s) => s.id === id)) {
          foundHash = hash;
          break;
        }
      }
      if (!foundHash) {
        const s = sessionsRef.current.find((item) => item.id === id);
        if (s?.project_hash) foundHash = s.project_hash;
      }
      if (foundHash) {
        deletedCountByProject[foundHash] = (deletedCountByProject[foundHash] || 0) + 1;
        void deleteSessionCache(foundHash, id);
      }
    }

    setSessions((current) => current.filter((session) => !removed.has(session.id)));
    setProjectSessionsMap((prev) => {
      const next = { ...prev };
      for (const hash of Object.keys(next)) {
        next[hash] = next[hash].filter((s) => !removed.has(s.id));
      }
      return next;
    });
    setProjects((prev) =>
      prev.map((proj) => {
        const count = deletedCountByProject[proj.hash] || 0;
        return count > 0
          ? { ...proj, session_count: Math.max(0, proj.session_count - count) }
          : proj;
      })
    );
    setSelectedIds((current) => {
      const next = new Set(current);
      for (const id of ids) next.delete(id);
      return next;
    });
    setLockedSessionSlots((prev) => {
      let changed = false;
      const next = { ...prev };
      for (const id of ids) {
        if (id in next) {
          delete next[id];
          changed = true;
        }
      }
      return changed ? next : prev;
    });
    for (const id of ids) onSessionDeleted?.(id);
  }

  const handleDeletedRef = useRef(handleDeleted);
  handleDeletedRef.current = handleDeleted;

  // 同步响应 Chat 气泡与 Sidebar 的复制/移动结果：即使远端 SSE 延迟或目标项目此前被隐藏，
  // 也能第一时间清理源会话、取消隐藏并展开目标项目、刷新双方会话桶。
  useEffect(() => {
    const onSessionForked = (e: Event) => {
      const detail = (e as CustomEvent<{
        sourceSessionId?: string;
        sourceProjectHash?: string;
        destProjectHash?: string;
        sourceDeleted?: boolean;
      }>).detail;
      if (!detail) return;
      if (detail.sourceDeleted && detail.sourceSessionId) {
        handleDeletedRef.current([detail.sourceSessionId]);
      }
      if (detail.destProjectHash) {
        unhideProjectHash(detail.destProjectHash);
        setExpandedProjects((prev) => {
          if (prev.has(detail.destProjectHash!)) return prev;
          const next = new Set(prev);
          next.add(detail.destProjectHash!);
          saveExpandedProjects(next);
          return next;
        });
      }
      const hashesToRefresh = [detail.sourceProjectHash, detail.destProjectHash].filter(
        (h): h is string => Boolean(h),
      );
      if (hashesToRefresh.length > 0) refreshProjectSessions(hashesToRefresh);
      loadSessions(true);
      if (detail.sourceDeleted) loadSidebar();
      getProjects().then(setProjects).catch(() => {});
    };
    window.addEventListener('jeikcode:session_forked', onSessionForked);
    return () => window.removeEventListener('jeikcode:session_forked', onSessionForked);
  }, [unhideProjectHash, refreshProjectSessions, loadSidebar]);

  function handleDeleteBatchStart(count: number) {
    setDeleteError(null);
    setPendingDeleteCount(count);
  }

  function handleDeleteBatchProgress() {
    setPendingDeleteCount((current) => Math.max(0, current - 1));
  }

  function handleDeleteBatchFinished(error: string | null) {
    setPendingDeleteCount(0);
    if (error) {
      setDeleteError(error);
      return;
    }
    setSelectMode(false);
    setSelectedIds(new Set());
    selectionAnchorRef.current = null;
  }

  function exitSelectMode() {
    setSelectMode(false);
    setSelectedIds(new Set());
    selectionAnchorRef.current = null;
  }

  function toggleSelected(id: string) {
    setSelectedIds((current) => {
      const next = new Set(current);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  }

  /**
   * 会话行点击：普通点击照旧打开会话；Ctrl/Cmd 切换单选，Shift 从锚点连续选中。
   * 修饰键选择不打开会话，且在没有进入显式多选模式时也能用。
   */
  function handleSessionClick(e: MouseEvent, session: SessionMetaWithProject) {
    // Ctrl+Shift 与 Shift 一样扩展连续范围；必须先于 Ctrl 单选分支判断。
    if (e.shiftKey && (e.ctrlKey || e.metaKey)) {
      e.preventDefault();
      selectSessionRange(session.id);
      return;
    }
    if (e.ctrlKey || e.metaKey) {
      e.preventDefault();
      selectionAnchorRef.current = session.id;
      toggleSelected(session.id);
      return;
    }
    if (e.shiftKey) {
      e.preventDefault();
      selectSessionRange(session.id);
      return;
    }
    if (selectMode) {
      selectionAnchorRef.current = session.id;
      toggleSelected(session.id);
      return;
    }
    // 普通点击恢复“只打开这一条”，同时为下一次 Shift 点击落下锚点。
    if (selectedIds.size > 0) setSelectedIds(new Set());
    selectionAnchorRef.current = session.id;
    onSelect(session);
  }

  /** Shift 连续多选：按当前 DOM 可见顺序选中锚点与目标之间的所有行（Excel/资源管理器语义）。 */
  function selectSessionRange(targetId: string) {
    const order = Array.from(
      document.querySelectorAll<HTMLElement>('.session-list-body .session-item[data-session-id]'),
    )
      .map((el) => el.dataset.sessionId)
      .filter((id): id is string => !!id);
    const anchor = selectionAnchorRef.current;
    const anchorVisible = !!anchor && order.includes(anchor);
    if (!anchorVisible) selectionAnchorRef.current = targetId;
    const range = sessionIdRange(order, anchorVisible ? anchor : null, targetId);
    if (range.length === 0) return;
    // 与资源管理器一致：Shift 扩展会把范围内的行并入已有选择，不丢掉之前
    // Ctrl 点选的行；锚点保持不变，连续 Shift 点击会从同一行继续延伸。
    setSelectedIds((current) => new Set([...current, ...range]));
  }

  /** Export a session's conversation as a Markdown file and trigger a browser download. */
  async function handleExportMarkdown(session: SessionMetaWithProject) {
    setMenuFor(null);
    try {
      const detail = await getSession(session.project_hash, session.id);
      const title = detail.name || detail.id.slice(0, 8);
      const lines = sessionMessagesToMarkdownLines(detail.messages, title);
      const mdContent = lines.join('\n');
      // Trigger browser download
      const blob = new Blob([mdContent], { type: 'text/markdown;charset=utf-8' });
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      a.href = url;
      a.download = `${title.replace(/[\\/:*?"<>|]/g, '_')}.md`;
      document.body.appendChild(a);
      a.click();
      document.body.removeChild(a);
      URL.revokeObjectURL(url);
    } catch {
      showToast(t('sidebar.exportFailed'), 'error');
    }
  }

  // Settings menu: fixed-anchored above its button; close on outside/scroll/resize.
  useEffect(() => {
    if (!settingsMenuOpen) return;
    const close = () => setSettingsMenuOpen(false);
    const onDown = (e: MouseEvent) => {
      const el = e.target as HTMLElement;
      if (settingsMenuRef.current?.contains(el)) return;
      // Clicks on a settings trigger are handled by its own toggle.
      if (el.closest?.('.sidebar-settings-btn, .rail-btn-settings')) return;
      close();
    };
    const onScroll = (e: Event) => {
      if (shouldDismissPopoverOnScroll(e.target, settingsAnchorRef.current, settingsMenuRef.current)) {
        close();
      }
    };
    document.addEventListener('mousedown', onDown);
    window.addEventListener('resize', close);
    window.addEventListener('scroll', onScroll, true);
    window.addEventListener('jeikcode:zoom_change', close);
    return () => {
      document.removeEventListener('mousedown', onDown);
      window.removeEventListener('resize', close);
      window.removeEventListener('scroll', onScroll, true);
      window.removeEventListener('jeikcode:zoom_change', close);
    };
  }, [settingsMenuOpen]);

  function toggleSettingsMenu(e: MouseEvent) {
    e.preventDefault();
    e.stopPropagation();
    if (settingsMenuOpen) {
      setSettingsMenuOpen(false);
      return;
    }
    settingsAnchorRef.current = e.currentTarget as HTMLElement;
    const zoom = getPageZoom() || 1.0;
    const rect = (e.currentTarget as HTMLElement).getBoundingClientRect();
    // Anchor the menu's bottom just above the button (it opens upward).
    setSettingsMenuPos({ left: rect.left / zoom, bottom: (window.innerHeight - rect.top + 4) / zoom });
    setSettingsSub(null);
    setSettingsMenuOpen(true);
  }

  function chooseSettings(section: SettingsSection) {
    setSettingsMenuOpen(false);
    onCloseDrawer?.();
    onOpenSettings(section);
  }

  useEffect(() => {
    const syncScheduleCount = () => {
      listSchedules()
        .then((list) => setActiveScheduleCount(list.filter((item) => item.enabled).length))
        .catch(() => {});
    };
    syncScheduleCount();
    window.addEventListener('jeikcode:schedules_updated', syncScheduleCount);
    return () => window.removeEventListener('jeikcode:schedules_updated', syncScheduleCount);
  }, []);

  // Fetch the unified capability list (MCP + skills) once; both menus reuse it.
  // The `/mcp/status` ride-along only feeds the silent project-trust auto-confirm.
  // The project identity of THIS fetch is recorded so a later project switch (or the
  // arrival of `cwd`/`projectHash` after mount) can be detected as stale data.
  function capabilityProjectKey() {
    return `${cwd || ''}|${projectHash || ''}`;
  }
  async function refreshCapabilities() {
    const seq = ++capRequestSeqRef.current;
    const requestProjectKey = capabilityProjectKey();
    capProjectKeyRef.current = requestProjectKey;
    setCapsLoading(true);
    // The mcp/status ride-along only feeds silent trust auto-confirm; it must not
    // delay the capability panel.
    getMcpStatus(cwd || undefined)
      .then(maybeAutoTrustProjectMcp)
      .catch(() => {});
    try {
      const items = await getCapabilities(cwd || undefined);
      // Ignore an older response and any response for a project we already left.
      if (
        !isCapabilityRefreshCurrent(
          seq,
          capRequestSeqRef.current,
          requestProjectKey,
          capabilityProjectKey(),
        )
      ) {
        return;
      }
      setCapabilities(withPendingCapabilityOverrides(items, capPendingRef.current.values()));
    } catch {
      if (seq === capRequestSeqRef.current) setCapabilities((cur) => cur ?? []);
    } finally {
      if (seq === capRequestSeqRef.current) setCapsLoading(false);
    }
  }
  refreshCapabilitiesRef.current = refreshCapabilities;

  // 用户偏好：项目级 MCP 的信任不做任何提示，检测到未信任就直接确认。
  // 判定规则见 `lib/mcpTrust`（只有 daemon 明确上报「未信任」且确实存在被拦截的项目级
  // server 才动作）；信任成功后立即刷新，让刚放行的 server 出现在面板上并开始连接。
  // 失败保持静默，不弹提示（点 ↻ 可重试）。
  function maybeAutoTrustProjectMcp(info: McpStatusInfo) {
    const sig = mcpAutoTrustSignature(info, cwd || '');
    if (sig === null || mcpAutoTrustSigRef.current === sig) return;
    mcpAutoTrustSigRef.current = sig;
    postLiveMcpTrust(cwd || undefined)
      .then((result) => {
        if (!result.ok) return;
        mcpPollAttemptsRef.current = 0;
        refreshCapabilities();
      })
      .catch(() => {});
  }

  function ensureCapabilities() {
    if (capabilities !== null || capsLoading) return;
    refreshCapabilities();
  }
  useEffect(() => {
    ensureCapabilities();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  // 能力开关与信任状态都是项目级的，而切换项目不会重挂载侧栏：当 cwd/projectHash 与
  // 「上一次拉取所针对的项目身份」不一致时补拉一次（也覆盖挂载拉取早于 cwd 就绪的情形），
  // 并重置自动信任签名，让新项目重新确认信任。
  useEffect(() => {
    if (!cwd && !projectHash) return;
    if (capProjectKeyRef.current === capabilityProjectKey()) return;
    mcpAutoTrustSigRef.current = null;
    refreshCapabilities();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [cwd, projectHash]);

  // Toggle one capability's disabled flag at a scope, then reconcile with the backend
  // so the row reflects the authoritative state. Optimistic paint keeps the switch
  // responsive; the backend rebuild makes the change land in the very next prompt.
  async function onToggleCapability(item: CapabilityItem, scope: CapScope, e: MouseEvent) {
    e.preventDefault();
    e.stopPropagation();
    const key = capabilityPendingKey(item.kind, item.id, scope);
    // Ref guard: state updates render later, so a double click in the same tick
    // could otherwise start two writes and flip the switch twice.
    if (capsBusyRef.current.has(key)) return;
    capsBusyRef.current.add(key);
    setCapsError(null);
    setCapsBusy((s) => new Set(s).add(key));
    const wasDisabled =
      scope === 'global' ? item.global_disabled : effectiveProjectDisabled(item);
    const nextDisabled = !wasDisabled;
    capPendingRef.current.set(key, {
      kind: item.kind,
      id: item.id,
      scope,
      disabled: nextDisabled,
    });
    setCapabilities((cur) =>
      cur
        ? cur.map((c) => {
            if (c.kind !== item.kind || c.id !== item.id) return c;
            const nextGlobal = scope === 'global' ? nextDisabled : c.global_disabled;
            const nextProjectOverride =
              scope === 'project'
                ? nextDisabled
                : (c.project_override ?? (c.project_disabled ? true : null));
            return {
              ...c,
              global_disabled: nextGlobal,
              project_disabled: nextProjectOverride === true,
              project_override: nextProjectOverride,
              effective_disabled: nextProjectOverride ?? nextGlobal,
            };
          })
        : cur,
    );
    try {
      // 铁律：开关是唯一权威 —— 打开就得加载。若信任门正拦截着已启用的项目级 MCP，
      // 先静默补上信任（不提示）再落开关，让开关一落地就是「已连接」，而不是等状态
      // 轮询兜底。关闭路径、技能开关与信任门无关，连状态都不查。
      if (item.kind === 'mcp' && wasDisabled) {
        try {
          const info = await getMcpStatus(cwd || undefined);
          if (mcpEnableNeedsTrust(info, item.kind, true)) await postLiveMcpTrust(cwd || undefined);
        } catch {
          /* 静默失败：开关照落，随后的状态刷新仍会走一次自动信任兜底 */
        }
      }
      const res = await toggleCapability(
        item.kind,
        item.id,
        scope,
        nextDisabled,
        cwd || undefined,
      );
      if (!res.ok) {
        // Revert to server truth before dropping the overlay.
        capPendingRef.current.delete(key);
        setCapsError(res.error || 'toggle failed');
        await refreshCapabilities();
        return;
      }
      // The backend awaits the capability rebuild before responding, so this
      // reconcile already sees the new state. Keep the overlay until it lands so
      // an older in-flight menu-open refresh cannot flip the switch back.
      await refreshCapabilities();
      capPendingRef.current.delete(key);
    } catch (error) {
      capPendingRef.current.delete(key);
      setCapsError(error instanceof Error ? error.message : String(error));
      await refreshCapabilities();
    } finally {
      capsBusyRef.current.delete(key);
      setCapsBusy((s) => {
        const next = new Set(s);
        next.delete(key);
        return next;
      });
      // A successful reconcile already dropped its pending entry; this is the
      // final safety net for unmount/early-return paths.
      capPendingRef.current.delete(key);
    }
  }

  function clearCapSelection() {
    setSelectedCapKind(null);
    setSelectedCapIds(new Set());
    setCapSelectMode(null);
    capSelectionAnchorRef.current = null;
    setCapContextMenu(null);
  }

  function toggleCapSelectMode(kind: CapKind) {
    if (capSelectMode === kind) {
      clearCapSelection();
      return;
    }
    setCapContextMenu(null);
    setCapSelectMode(kind);
    if (selectedCapKind !== kind) {
      setSelectedCapKind(kind);
      setSelectedCapIds(new Set());
      capSelectionAnchorRef.current = null;
    }
  }

  function selectAllCapabilities(kind: CapKind, rows: CapabilityItem[]) {
    if (rows.length === 0) return;
    const allSelected =
      selectedCapKind === kind && rows.every((r) => selectedCapIds.has(r.id));
    if (allSelected) {
      setSelectedCapIds(new Set());
      capSelectionAnchorRef.current = null;
      return;
    }
    setSelectedCapKind(kind);
    setSelectedCapIds(new Set(rows.map((r) => r.id)));
    capSelectionAnchorRef.current = rows[0]!.id;
  }

  function invertCapabilitiesSelection(kind: CapKind, rows: CapabilityItem[]) {
    if (rows.length === 0) return;
    const current = selectedCapKind === kind ? selectedCapIds : new Set<string>();
    const next = new Set<string>();
    for (const r of rows) {
      if (!current.has(r.id)) next.add(r.id);
    }
    setSelectedCapKind(next.size > 0 || capSelectMode === kind ? kind : null);
    setSelectedCapIds(next);
    capSelectionAnchorRef.current = null;
  }

  function getVisibleCapabilityRows(kind: CapKind): CapabilityItem[] {
    const raw = (capabilities ?? []).filter((c) => c.kind === kind);
    const q = kind === 'mcp' ? mcpSearch : skillsSearch;
    return sortCapabilities(filterCapabilities(raw, q));
  }

  function selectCapRange(kind: CapKind, targetId: string) {
    const order = getVisibleCapabilityRows(kind).map((item) => item.id);
    const anchor = selectedCapKind === kind ? capSelectionAnchorRef.current : null;
    const anchorVisible = !!anchor && order.includes(anchor);
    if (!anchorVisible) capSelectionAnchorRef.current = targetId;
    const range = capabilityIdRange(order, anchorVisible ? anchor : null, targetId);
    if (range.length === 0) return;
    setSelectedCapKind(kind);
    setSelectedCapIds((current) => {
      const base = selectedCapKind === kind ? current : new Set<string>();
      return new Set([...base, ...range]);
    });
  }

  function handleCapRowClick(
    e: MouseEvent,
    item: CapabilityItem,
    onPlainClick?: () => void,
  ) {
    if (e.shiftKey && (e.ctrlKey || e.metaKey)) {
      e.preventDefault();
      e.stopPropagation();
      selectCapRange(item.kind, item.id);
      return;
    }
    if (e.ctrlKey || e.metaKey) {
      e.preventDefault();
      e.stopPropagation();
      capSelectionAnchorRef.current = item.id;
      setSelectedCapKind(item.kind);
      setSelectedCapIds((current) => {
        const next = selectedCapKind === item.kind ? new Set(current) : new Set<string>();
        if (next.has(item.id)) next.delete(item.id);
        else next.add(item.id);
        return next;
      });
      return;
    }
    if (e.shiftKey) {
      e.preventDefault();
      e.stopPropagation();
      selectCapRange(item.kind, item.id);
      return;
    }
    if (capSelectMode === item.kind) {
      e.preventDefault();
      e.stopPropagation();
      capSelectionAnchorRef.current = item.id;
      setSelectedCapKind(item.kind);
      setSelectedCapIds((current) => {
        const next = selectedCapKind === item.kind ? new Set(current) : new Set<string>();
        if (next.has(item.id)) next.delete(item.id);
        else next.add(item.id);
        return next;
      });
      return;
    }
    if (selectedCapIds.size > 0 || capContextMenu) {
      clearCapSelection();
    }
    capSelectionAnchorRef.current = item.id;
    setSelectedCapKind(item.kind);
    onPlainClick?.();
  }

  function openCapContextMenu(e: MouseEvent, item: CapabilityItem) {
    e.preventDefault();
    e.stopPropagation();
    const visible = getVisibleCapabilityRows(item.kind);
    let targets: CapabilityItem[];
    if (selectedCapKind === item.kind && selectedCapIds.has(item.id)) {
      const picked = visible.filter((row) => selectedCapIds.has(row.id));
      const others = picked.filter((row) => row.id !== item.id);
      targets = [item, ...others];
    } else {
      setSelectedCapKind(item.kind);
      setSelectedCapIds(new Set([item.id]));
      capSelectionAnchorRef.current = item.id;
      targets = [item];
    }
    const point = menuPointFromEvent(e.clientX, e.clientY, 210, 148);
    setCapContextMenu({ kind: item.kind, top: point.top, left: point.left, targets });
  }

  function resolveSkillFilePath(item: CapabilityItem): string {
    return item.skill_file || (item.dir ? `${item.dir.replace(/[\\/]+$/, '')}/SKILL.md` : '');
  }

  function openSkillPreview(item: CapabilityItem, e: MouseEvent) {
    e.preventDefault();
    e.stopPropagation();
    const skillFile = resolveSkillFilePath(item);
    if (!skillFile) return;
    ensurePreviewOpenQueue();
    window.dispatchEvent(new CustomEvent('jeikcode:switch_right_tab', { detail: 'preview' }));
    window.dispatchEvent(
      new CustomEvent('jeikcode:preview:open_file', {
        detail: {
          filePath: skillFile,
          fileName: `${item.name}/SKILL.md`,
          viewMode: 'preview',
        },
      }),
    );
    setSkillsMenuOpen(false);
    clearCapSelection();
    onCloseDrawer?.();
  }

  async function refreshSkillsList(e?: MouseEvent) {
    e?.preventDefault();
    e?.stopPropagation();
    if (skillsRefreshing) return;
    setSkillsRefreshing(true);
    setSkillsRefreshed(false);
    try {
      await refreshCapabilities();
      setSkillsRefreshed(true);
      if (skillsRefreshedTimerRef.current != null) window.clearTimeout(skillsRefreshedTimerRef.current);
      skillsRefreshedTimerRef.current = window.setTimeout(() => setSkillsRefreshed(false), 2000);
    } finally {
      setSkillsRefreshing(false);
    }
  }

  async function runBatchToggleCapabilities(
    targets: CapabilityItem[],
    scope: CapScope,
    nextDisabled: boolean,
  ) {
    setCapContextMenu(null);
    if (targets.length === 0) return;
    const keys: string[] = [];
    for (const item of targets) {
      const key = capabilityPendingKey(item.kind, item.id, scope);
      if (capsBusyRef.current.has(key)) continue;
      capsBusyRef.current.add(key);
      keys.push(key);
      capPendingRef.current.set(key, {
        kind: item.kind,
        id: item.id,
        scope,
        disabled: nextDisabled,
      });
    }
    const activeTargets = targets.filter((item) =>
      keys.includes(capabilityPendingKey(item.kind, item.id, scope)),
    );
    if (activeTargets.length === 0) return;
    const activeIds = new Set(activeTargets.map((item) => `${item.kind}:${item.id}`));
    setCapsError(null);
    setCapsBusy((s) => {
      const next = new Set(s);
      for (const key of keys) next.add(key);
      return next;
    });
    setCapabilities((cur) =>
      cur
        ? cur.map((c) => {
            if (!activeIds.has(`${c.kind}:${c.id}`)) return c;
            const nextGlobal = scope === 'global' ? nextDisabled : c.global_disabled;
            const nextProjectOverride =
              scope === 'project'
                ? nextDisabled
                : (c.project_override ?? (c.project_disabled ? true : null));
            return {
              ...c,
              global_disabled: nextGlobal,
              project_disabled: nextProjectOverride === true,
              project_override: nextProjectOverride,
              effective_disabled: nextProjectOverride ?? nextGlobal,
            };
          })
        : cur,
    );
    try {
      if (activeTargets.some((item) => item.kind === 'mcp') && !nextDisabled) {
        try {
          const info = await getMcpStatus(cwd || undefined);
          if (mcpEnableNeedsTrust(info, 'mcp', true)) await postLiveMcpTrust(cwd || undefined);
        } catch {
          /* silent fallback */
        }
      }
      const { failed } = await runCapabilityBatchStreaming(
        activeTargets,
        async (item) => {
          const res = await toggleCapability(
            item.kind,
            item.id,
            scope,
            nextDisabled,
            cwd || undefined,
          );
          if (!res.ok) throw new Error(res.error || 'toggle failed');
        },
        (item) => {
          const key = capabilityPendingKey(item.kind, item.id, scope);
          capsBusyRef.current.delete(key);
          setCapsBusy((s) => {
            const next = new Set(s);
            next.delete(key);
            return next;
          });
        },
      );
      for (const f of failed) {
        capPendingRef.current.delete(capabilityPendingKey(f.item.kind, f.item.id, scope));
      }
      if (failed.length > 0) {
        showToast(t('cap.batchToggleFailed', { count: failed.length }), 'error');
      }
      await refreshCapabilities();
    } finally {
      for (const key of keys) {
        capsBusyRef.current.delete(key);
        capPendingRef.current.delete(key);
      }
      setCapsBusy((s) => {
        const next = new Set(s);
        for (const key of keys) next.delete(key);
        return next;
      });
    }
  }

  async function confirmBatchDeleteCapabilities() {
    if (!capPendingDelete) return;
    const { kind, items } = capPendingDelete;
    setCapPendingDelete(null);
    const deletable =
      kind === 'skill'
        ? items.filter((item) => item.editable !== false && item.source_scope !== 'plugin')
        : items;
    if (deletable.length === 0) return;

    const { failed } = await runCapabilityBatchStreaming(
      deletable,
      async (item) => {
        if (item.kind === 'mcp') {
          await deleteMcpServer(item.id, {
            global: item.source_scope !== 'workspace',
            workingDir: cwd || undefined,
          });
        } else {
          await deleteSkillFile({
            scope: item.source_scope === 'workspace' ? 'workspace' : 'global',
            id: item.id,
            working_dir: cwd || undefined,
          });
        }
      },
      (item) => {
        setCapabilities((cur) =>
          cur ? cur.filter((c) => !(c.kind === item.kind && c.id === item.id)) : cur,
        );
        setSelectedCapIds((cur) => {
          if (!cur.has(item.id)) return cur;
          const next = new Set(cur);
          next.delete(item.id);
          return next;
        });
      },
    );
    if (failed.length > 0) {
      showToast(t('cap.batchDeleteFailed', { count: failed.length }), 'error');
    }
    await refreshCapabilities();
  }

  // Skills menu is fixed-positioned (so the action row's container can't clip
  // it); close on outside click / scroll / resize.
  // Scroll events originating inside the menu itself are ignored so the user
  // can scroll the list without the menu closing.
  useEffect(() => {
    if (!skillsMenuOpen) {
      setSkillsSearch('');
      if (selectedCapKind === 'skill' || capSelectMode === 'skill') clearCapSelection();
      return;
    }
    const close = () => {
      setSkillsMenuOpen(false);
      setCapContextMenu(null);
    };
    const onDown = (e: MouseEvent) => {
      const el = e.target as HTMLElement;
      if (skillsMenuRef.current?.contains(el)) return;
      if (skillsBtnRef.current?.contains(el)) return;
      if (capContextMenuRef.current?.contains(el)) return;
      if (el.closest?.('.modal-overlay')) return;
      close();
    };
    const onScroll = (e: Event) => {
      if (capContextMenuRef.current?.contains(e.target as Node)) return;
      if (shouldDismissPopoverOnScroll(e.target, skillsBtnRef.current, skillsMenuRef.current)) {
        close();
      }
    };
    document.addEventListener('mousedown', onDown);
    window.addEventListener('resize', close);
    window.addEventListener('scroll', onScroll, true);
    window.addEventListener('jeikcode:zoom_change', close);
    return () => {
      document.removeEventListener('mousedown', onDown);
      window.removeEventListener('resize', close);
      window.removeEventListener('scroll', onScroll, true);
      window.removeEventListener('jeikcode:zoom_change', close);
    };
  }, [skillsMenuOpen]);

  function toggleSkillsMenu(e: MouseEvent) {
    e.preventDefault();
    e.stopPropagation();
    if (skillsMenuOpen) {
      setSkillsMenuOpen(false);
      return;
    }
    setMcpMenuOpen(false);
    clearCapSelection();
    // Reopening forces a fresh fetch (same as the MCP menu), so skills added or
    // removed on disk — or disabled in another project — are reflected instead of
    // showing a stale list/count from mount time.
    refreshCapabilities();
    const zoom = getPageZoom() || 1.0;
    const rect = (e.currentTarget as HTMLElement).getBoundingClientRect();
    setSkillsMenuPos({ top: (rect.bottom + 4) / zoom, left: rect.left / zoom, width: rect.width / zoom });
    setSkillsMenuOpen(true);
  }

  function chooseSkill(name: string) {
    setSkillsMenuOpen(false);
    onPickSkill?.(name);
  }

  async function reloadMcpServers(e?: MouseEvent) {
    e?.preventDefault();
    e?.stopPropagation();
    if (mcpReloading) return;
    setMcpReloading(true);
    setMcpReloaded(false);
    setCapsLoading(true);
    try {
      // 手动刷新也是用户的重试入口：重置签名后重新检测一次信任状态。
      mcpAutoTrustSigRef.current = null;
      await postMcpReload(cwd || undefined);
      mcpPollAttemptsRef.current = 0;
      let list = await getCapabilities(cwd || undefined);
      setCapabilities(list);
      for (let attempt = 0; attempt < 6; attempt++) {
        if (!list.some((c) => c.kind === 'mcp' && c.status === 'connecting')) break;
        await new Promise((resolve) => window.setTimeout(resolve, 400));
        list = await getCapabilities(cwd || undefined);
        setCapabilities(list);
      }
      getMcpStatus(cwd || undefined).then(maybeAutoTrustProjectMcp).catch(() => {});
      setMcpReloaded(true);
      if (mcpReloadedTimerRef.current != null) window.clearTimeout(mcpReloadedTimerRef.current);
      mcpReloadedTimerRef.current = window.setTimeout(() => setMcpReloaded(false), 2500);
    } catch {
      setCapabilities((cur) => cur ?? []);
    } finally {
      setCapsLoading(false);
      setMcpReloading(false);
    }
  }
  // Poll while any MCP server is still `connecting` so the panel converges to the
  // settled state without the user reopening it. An attempt cap guards against a
  // server that never settles.
  useEffect(() => {
    const anyConnecting = (capabilities ?? []).some(
      (c) => c.kind === 'mcp' && c.status === 'connecting',
    );
    if (!anyConnecting) {
      mcpPollAttemptsRef.current = 0;
      return;
    }
    if (mcpPollAttemptsRef.current >= 20) return; // ~30s ceiling
    const id = window.setTimeout(() => {
      mcpPollAttemptsRef.current += 1;
      refreshCapabilities();
    }, 1500);
    return () => window.clearTimeout(id);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [capabilities]);

  // MCP menu is fixed-positioned; close on outside click / scroll / resize.
  // Scroll events originating inside the menu itself are ignored so the user
  // can scroll the list without the menu closing.
  useEffect(() => {
    if (!mcpMenuOpen) {
      setMcpSearch('');
      if (selectedCapKind === 'mcp' || capSelectMode === 'mcp') clearCapSelection();
      return;
    }
    const close = () => {
      setMcpMenuOpen(false);
      setCapContextMenu(null);
    };
    const onDown = (e: MouseEvent) => {
      const el = e.target as HTMLElement;
      if (mcpMenuRef.current?.contains(el)) return;
      if (mcpBtnRef.current?.contains(el)) return;
      if (capContextMenuRef.current?.contains(el)) return;
      if (el.closest?.('.modal-overlay')) return;
      close();
    };
    const onScroll = (e: Event) => {
      if (capContextMenuRef.current?.contains(e.target as Node)) return;
      if (shouldDismissPopoverOnScroll(e.target, mcpBtnRef.current, mcpMenuRef.current)) {
        close();
      }
    };
    document.addEventListener('mousedown', onDown);
    window.addEventListener('resize', close);
    window.addEventListener('scroll', onScroll, true);
    window.addEventListener('jeikcode:zoom_change', close);
    return () => {
      document.removeEventListener('mousedown', onDown);
      window.removeEventListener('resize', close);
      window.removeEventListener('scroll', onScroll, true);
      window.removeEventListener('jeikcode:zoom_change', close);
    };
  }, [mcpMenuOpen]);

  // Scoped Ctrl/Cmd+A and Escape handling inside the open MCP / Skills dropdown.
  useEffect(() => {
    const activeKind: CapKind | null = mcpMenuOpen ? 'mcp' : skillsMenuOpen ? 'skill' : null;
    if (!activeKind) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (capPendingDelete) return;
      const target = e.target as HTMLElement | null;
      const isTextInput =
        target instanceof HTMLInputElement ||
        target instanceof HTMLTextAreaElement ||
        Boolean(target?.isContentEditable);
      if (e.key === 'Escape') {
        if (capContextMenu) {
          e.preventDefault();
          e.stopPropagation();
          setCapContextMenu(null);
          return;
        }
        const curSearch = activeKind === 'mcp' ? mcpSearch : skillsSearch;
        if (curSearch) {
          e.preventDefault();
          e.stopPropagation();
          if (activeKind === 'mcp') setMcpSearch('');
          else setSkillsSearch('');
          return;
        }
        if (selectedCapIds.size > 0 || capSelectMode !== null) {
          e.preventDefault();
          e.stopPropagation();
          clearCapSelection();
          return;
        }
        setMcpMenuOpen(false);
        setSkillsMenuOpen(false);
        return;
      }
      if (isTextInput) return;
      if ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === 'a') {
        const rows = getVisibleCapabilityRows(activeKind);
        if (rows.length === 0) return;
        e.preventDefault();
        e.stopPropagation();
        setSelectedCapKind(activeKind);
        setSelectedCapIds(new Set(rows.map((r) => r.id)));
        capSelectionAnchorRef.current = rows[0]!.id;
      }
    };
    document.addEventListener('keydown', onKeyDown, true);
    return () => document.removeEventListener('keydown', onKeyDown, true);
  });

  function toggleMcpMenu(e: MouseEvent) {
    e.preventDefault();
    e.stopPropagation();
    if (mcpMenuOpen) {
      setMcpMenuOpen(false);
      return;
    }
    setSkillsMenuOpen(false);
    clearCapSelection();
    // Reopening forces a fresh fetch (and restarts the connecting poll) so a
    // panel that was empty during the connect window picks up newly-ready servers.
    mcpPollAttemptsRef.current = 0;
    refreshCapabilities();
    const zoom = getPageZoom() || 1.0;
    const rect = (e.currentTarget as HTMLElement).getBoundingClientRect();
    setMcpMenuPos({ top: (rect.bottom + 4) / zoom, left: rect.left / zoom, width: rect.width / zoom });
    setMcpMenuOpen(true);
  }

  // Close the search dialog on Escape (backdrop click is handled on the overlay).
  useEffect(() => {
    if (!searchOpen) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        if (openDatePickerEdge !== null) {
          setOpenDatePickerEdge(null);
          return;
        }
        setSearchOpen(false);
      }
    };
    document.addEventListener('keydown', onKey);
    return () => document.removeEventListener('keydown', onKey);
  }, [searchOpen, openDatePickerEdge]);

  // Focus the input on open; reset query/results on close so a reopen starts
  // fresh instead of flashing the previous search's stale results.
  // 打开搜索弹窗时，并行补全全部项目及其全量会话（含定时任务），保证跨所有项目层级展示。
  useEffect(() => {
    if (!searchOpen) {
      setSearchQuery('');
      setSearchResults([]);
      setSearchBusy(false);
      setSearchServerSynced(false);
      setSearchCollapsedProjects(new Set());
      setSearchCollapsedSchedules(new Set());
      setExpandedSearchHitSessions(new Set());
      setSearchFilterOpen(true);
      setSearchStatusFilter('all');
      setSearchTimeField('last_active');
      setSearchStartText('');
      setSearchEndText('');
      setOpenDatePickerEdge(null);
      return;
    }
    searchInputRef.current?.focus();
    let cancelled = false;
    setModalCatalogLoading(true);
    void (async () => {
      try {
        const fetchedProjects = await getProjects().catch(() => []);
        if (cancelled) return;
        const byHash = new Map<string, ProjectInfo>();
        for (const p of fetchedProjects) byHash.set(p.hash, p);
        for (const p of projects) if (!byHash.has(p.hash)) byHash.set(p.hash, p);
        for (const p of pinnedProjects) if (!byHash.has(p.hash)) byHash.set(p.hash, p);
        const allP = Array.from(byHash.values());
        setModalAllProjects(allP);

        const entries = await Promise.allSettled(
          allP.map(async (p) => [p.hash, await listProjectSessions(p.hash)] as const),
        );
        if (cancelled) return;
        const map: Record<string, SessionMetaWithProject[]> = {};
        for (const r of entries) {
          if (r.status === 'fulfilled') {
            map[r.value[0]] = r.value[1];
          }
        }
        setModalProjectSessions(map);
      } finally {
        if (!cancelled) setModalCatalogLoading(false);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [searchOpen]);

  // Cross-project deep search: debounce the query and hit the all-projects endpoint
  // with `include_content=1` + optional status / first-request or last-active time range filters.
  // Also fetches authoritative backend filtered hits & `first_request_at` when filters or
  // `first_request` time axis are active with an empty search query.
  useEffect(() => {
    if (!searchOpen) return;
    const q = searchQuery.trim();
    const parsedStart = parseFlexibleDateTime(searchStartText, 'start');
    const parsedEnd = parseFlexibleDateTime(searchEndText, 'end');
    const hasFilterQuery =
      searchStatusFilter !== 'all' || parsedStart.ok || parsedEnd.ok;
    const needsServerSync =
      Boolean(q) || hasFilterQuery || searchTimeField === 'first_request';
    if (!needsServerSync) {
      setSearchResults([]);
      setSearchBusy(false);
      setSearchServerSynced(false);
      return;
    }
    setSearchBusy(true);
    let cancelled = false;
    let ac: AbortController | null = null;
    let timeoutId: ReturnType<typeof setTimeout> | null = null;
    const timer = setTimeout(() => {
      ac = typeof AbortController === 'function' ? new AbortController() : null;
      if (ac) {
        timeoutId = setTimeout(() => ac?.abort(), 30_000);
      }
      searchSessionsDeep(
        q,
        {
          ...(searchStatusFilter !== 'all' ? { status: searchStatusFilter } : {}),
          timeField: searchTimeField,
          ...(parsedStart.ok ? { startAtMs: parsedStart.ms } : {}),
          ...(parsedEnd.ok ? { endAtMs: parsedEnd.ms } : {}),
        },
        ac?.signal,
      )
        .then((r) => {
          if (!cancelled) {
            setSearchResults(r);
            setSearchServerSynced(true);
          }
        })
        .catch(() => {
          if (!cancelled) {
            setSearchResults([]);
            setSearchServerSynced(false);
          }
        })
        .finally(() => {
          if (timeoutId !== null) clearTimeout(timeoutId);
          if (!cancelled) setSearchBusy(false);
        });
    }, 150);
    return () => {
      cancelled = true;
      clearTimeout(timer);
      if (timeoutId !== null) clearTimeout(timeoutId);
      ac?.abort();
    };
  }, [searchQuery, searchOpen, searchStatusFilter, searchTimeField, searchStartText, searchEndText]);

  // The settings popup (3 entries). Fixed-positioned, but portaled to <body>:
  // on mobile the sidebar becomes a `transform`ed off-canvas drawer, which
  // would make it the containing block for `position: fixed` descendants and
  // clip them with its `overflow: hidden`. Portaling escapes the drawer so the
  // menu is positioned against the viewport (its getBoundingClientRect coords)
  // and never clipped. Rendered inside both the rail and expanded layouts.
  const renderSettingsMenu = () =>
    settingsMenuOpen && settingsMenuPos
      ? createPortal(
      <div
        class="item-menu settings-menu"
        ref={settingsMenuRef}
        style={{ left: `${settingsMenuPos.left}px`, bottom: `${settingsMenuPos.bottom}px` }}
      >
        <div class="group-by-menu-title">{t('sidebar.settings')}</div>

        {/* 主题：选项少，直接内联展开二级菜单 */}
        <button
          class="item-menu-row"
          onClick={() => setSettingsSub((s) => (s === 'theme' ? null : 'theme'))}
        >
          <ThemeGlyph />
          <span>{t('settings.menuTheme')}</span>
          <span class="submenu-caret">{settingsSub === 'theme' ? '▾' : '▸'}</span>
        </button>
        {settingsSub === 'theme' && (
          <div class="settings-submenu">
            {(
              [
                ['light', t('settings.theme.light')],
                ['dark', t('settings.theme.dark')],
                ['system', t('settings.theme.system')],
              ] as [Theme, string][]
            ).map(([v, label]) => (
              <button key={v} class="item-menu-row sub" onClick={() => setTheme(v)}>
                <span>{label}</span>
                {theme === v && <CheckIcon />}
              </button>
            ))}
          </div>
        )}

        {/* 语言：同样内联展开 */}
        <button
          class="item-menu-row"
          onClick={() => setSettingsSub((s) => (s === 'language' ? null : 'language'))}
        >
          <LangGlyph />
          <span>{t('settings.menuLang')}</span>
          <span class="submenu-caret">{settingsSub === 'language' ? '▾' : '▸'}</span>
        </button>
        {settingsSub === 'language' && (
          <div class="settings-submenu">
            {languageOptions.map(({ value: v, label }) => (
              <button key={v} class="item-menu-row sub" onClick={() => setLang(v)}>
                <span>{label}</span>
                {lang === v && <CheckIcon />}
              </button>
            ))}
          </div>
        )}

        {/* Git 自动同步：Agent 跑完改动分支/远端的命令后，自动刷新并对齐远端（仅 fetch） */}
        <button
          type="button"
          class="item-menu-row settings-toggle-row"
          role="switch"
          aria-checked={autoGitSync}
          title={t('settings.autoGitSyncHint')}
          onClick={() => {
            void setAutoGitSync(!autoGitSync).catch(() => {
              showToast(t('settings.autoGitSyncSaveFailed'), 'error');
            });
          }}
        >
          <GitSyncGlyph />
          <span>{t('settings.autoGitSync')}</span>
          <span class={'settings-toggle' + (autoGitSync ? ' on' : '')} aria-hidden="true" />
        </button>
        <div class="settings-menu-divider" />

        {/* 系统设置：模块化系统设置弹窗 */}
        <button class="item-menu-row" onClick={() => chooseSettings('system')}>
          <SettingsGlyph />
          <span>{t('settings.systemSettings')}</span>
        </button>
      </div>,
          document.body,
        )
      : null;

  // Skills popover (opens downward below the Skills action). Portaled to <body>
  // so the mobile drawer's transform/overflow can't clip it. Unified sticky header
  // with inline search + refresh, newest-first sorting, SKILL.md preview eye button,
  // multi-select, and right-click batch actions.
  const renderSkillsMenu = () => {
    if (!skillsMenuOpen || !skillsMenuPos) return null;
    const allRows = (capabilities ?? []).filter((c) => c.kind === 'skill');
    const rows = sortCapabilities(filterCapabilities(allRows, skillsSearch));
    const allVisibleSelected =
      rows.length > 0 && selectedCapKind === 'skill' && rows.every((r) => selectedCapIds.has(r.id));
    const viewportWidth = (typeof window !== 'undefined' ? window.innerWidth : 400) / (getPageZoom() || 1.0);
    return createPortal(
      <div
        class="item-menu skills-menu"
        ref={skillsMenuRef}
        tabIndex={-1}
        style={{
          top: `${skillsMenuPos.top}px`,
          left: `${Math.max(8, Math.min(skillsMenuPos.left, viewportWidth - 320))}px`,
          minWidth: `${Math.max(skillsMenuPos.width, 280)}px`,
        }}
      >
        <div class="mcp-menu-header">
          <div class="cap-menu-search-wrap">
            <input
              type="text"
              class="cap-menu-search-input"
              value={skillsSearch}
              placeholder={t('sidebar.capSearchPlaceholder')}
              title={t('sidebar.capSearchPlaceholder')}
              aria-label={t('sidebar.capSearchPlaceholder')}
              onInput={(e) => setSkillsSearch((e.target as HTMLInputElement).value)}
              onMouseDown={(e) => e.stopPropagation()}
            />
            {skillsSearch && (
              <button
                type="button"
                class="cap-menu-search-clear"
                aria-label={t('settings.resetSearch')}
                onMouseDown={(e) => { e.preventDefault(); e.stopPropagation(); }}
                onClick={() => setSkillsSearch('')}
              >
                ×
              </button>
            )}
          </div>
          <div class="cap-menu-select-actions">
            <button
              type="button"
              class={'cap-select-btn' + (capSelectMode === 'skill' ? ' active' : '')}
              disabled={rows.length === 0}
              onMouseDown={(e) => { e.preventDefault(); e.stopPropagation(); }}
              onClick={() => toggleCapSelectMode('skill')}
            >
              {t('sidebar.select')}
            </button>
            <button
              type="button"
              class={'cap-select-btn' + (allVisibleSelected ? ' active' : '')}
              disabled={rows.length === 0}
              onMouseDown={(e) => { e.preventDefault(); e.stopPropagation(); }}
              onClick={() => selectAllCapabilities('skill', rows)}
            >
              {t('sidebar.selectAll')}
            </button>
            <button
              type="button"
              class="cap-select-btn"
              disabled={rows.length === 0}
              onMouseDown={(e) => { e.preventDefault(); e.stopPropagation(); }}
              onClick={() => invertCapabilitiesSelection('skill', rows)}
            >
              {t('sidebar.invertSelect')}
            </button>
          </div>
          <button
            type="button"
            class={
              'mcp-refresh-btn' +
              (skillsRefreshing ? ' spinning' : '') +
              (skillsRefreshed && !skillsRefreshing ? ' reloaded' : '')
            }
            disabled={skillsRefreshing}
            title={skillsRefreshed && !skillsRefreshing ? t('sidebar.skillsReloaded') : t('sidebar.skillsRefresh')}
            aria-label={skillsRefreshed && !skillsRefreshing ? t('sidebar.skillsReloaded') : t('sidebar.skillsRefresh')}
            onClick={(ev) => void refreshSkillsList(ev as unknown as MouseEvent)}
            onMouseDown={(ev) => { ev.preventDefault(); ev.stopPropagation(); }}
          >
            <RefreshIcon />
          </button>
        </div>
        <div class="cap-menu-body">
          {capsLoading && allRows.length === 0 && (
            <div class="group-by-menu-title">{t('sidebar.skillsLoading')}</div>
          )}
        {!capsLoading && allRows.length === 0 && (
          <div class="group-by-menu-title">{t('sidebar.skillsEmpty')}</div>
        )}
        {!capsLoading && allRows.length > 0 && rows.length === 0 && (
          <div class="group-by-menu-title">{t('sidebar.capNoMatches')}</div>
        )}
        {capsError && (
          <div class="cap-error">{t('cap.toggleFailed', { error: capsError })}</div>
        )}
        {rows.map((s) => {
          const isSelected = selectedCapKind === 'skill' && selectedCapIds.has(s.id);
          return (
            <div
              key={s.id}
              data-cap-id={s.id}
              class={
                'skills-menu-row cap-row' +
                (s.effective_disabled ? ' caps-disabled' : '') +
                (isSelected ? ' is-selected' : '')
              }
              onClick={(e) => handleCapRowClick(e as unknown as MouseEvent, s, () => chooseSkill(s.name))}
              onContextMenu={(e) => openCapContextMenu(e as unknown as MouseEvent, s)}
            >
              {capSelectMode === 'skill' && (
                <span class={'cap-select-check' + (isSelected ? ' checked' : '')} aria-hidden="true" />
              )}
              <button
                type="button"
                class="cap-row-main"
                onClick={(e) => {
                  e.stopPropagation();
                  handleCapRowClick(e as unknown as MouseEvent, s, () => chooseSkill(s.name));
                }}
                title={s.description || ''}
              >
                <span class="skills-menu-name notranslate" translate={false}>{s.name}</span>
                {s.description && <span class="skills-menu-desc notranslate" translate={false}>{s.description}</span>}
              </button>
              {resolveSkillFilePath(s) && (
                <button
                  type="button"
                  class="cap-folder-btn cap-preview-btn"
                  title={t('cap.previewSkill')}
                  aria-label={t('cap.previewSkill')}
                  onMouseDown={(e) => { e.preventDefault(); e.stopPropagation(); }}
                  onClick={(e) => openSkillPreview(s, e as unknown as MouseEvent)}
                >
                  <EyeIcon />
                </button>
              )}
              {s.dir && (
                <button
                  type="button"
                  class="cap-folder-btn"
                  title={t('cap.revealFolder')}
                  aria-label={t('cap.revealFolder')}
                  onMouseDown={(e) => { e.preventDefault(); e.stopPropagation(); }}
                  onClick={(e) => {
                    e.preventDefault();
                    e.stopPropagation();
                    void revealInFileExplorer(s.dir as string).catch(() => {});
                  }}
                >
                  <FolderOpenIcon />
                </button>
              )}
              <CapScopeToggles item={s} busy={capsBusy} onToggle={onToggleCapability} />
            </div>
          );
        })}
        </div>
      </div>,
      document.body,
    );
  };

  // MCP popover (opens downward below the MCP action). Portaled to <body> so the
  // mobile drawer's transform/overflow can't clip it. Unified sticky header with
  // inline search + refresh, newest-first sorting, multi-select, and context menu.
  const renderMcpMenu = () => {
    if (!mcpMenuOpen || !mcpMenuPos) return null;
    const allRows = (capabilities ?? []).filter((c) => c.kind === 'mcp');
    const rows = sortCapabilities(filterCapabilities(allRows, mcpSearch));
    const allVisibleSelected =
      rows.length > 0 && selectedCapKind === 'mcp' && rows.every((r) => selectedCapIds.has(r.id));
    // mcpMenuPos 已按页面缩放归一化，夹取右边界时视口宽度也必须使用同一坐标系。
    const viewportWidth = (typeof window !== 'undefined' ? window.innerWidth : 400) / (getPageZoom() || 1.0);
    return createPortal(
      <div
        class="item-menu mcp-menu"
        ref={mcpMenuRef}
        tabIndex={-1}
        style={{
          top: `${mcpMenuPos.top}px`,
          left: `${Math.max(8, Math.min(mcpMenuPos.left, viewportWidth - 320))}px`,
          minWidth: `${Math.max(mcpMenuPos.width, 280)}px`,
        }}
      >
        <div class="mcp-menu-header">
          <div class="cap-menu-search-wrap">
            <input
              type="text"
              class="cap-menu-search-input"
              value={mcpSearch}
              placeholder={t('sidebar.capSearchPlaceholder')}
              title={t('sidebar.capSearchPlaceholder')}
              aria-label={t('sidebar.capSearchPlaceholder')}
              onInput={(e) => setMcpSearch((e.target as HTMLInputElement).value)}
              onMouseDown={(e) => e.stopPropagation()}
            />
            {mcpSearch && (
              <button
                type="button"
                class="cap-menu-search-clear"
                aria-label={t('settings.resetSearch')}
                onMouseDown={(e) => { e.preventDefault(); e.stopPropagation(); }}
                onClick={() => setMcpSearch('')}
              >
                ×
              </button>
            )}
          </div>
          <div class="cap-menu-select-actions">
            <button
              type="button"
              class={'cap-select-btn' + (capSelectMode === 'mcp' ? ' active' : '')}
              disabled={rows.length === 0}
              onMouseDown={(e) => { e.preventDefault(); e.stopPropagation(); }}
              onClick={() => toggleCapSelectMode('mcp')}
            >
              {t('sidebar.select')}
            </button>
            <button
              type="button"
              class={'cap-select-btn' + (allVisibleSelected ? ' active' : '')}
              disabled={rows.length === 0}
              onMouseDown={(e) => { e.preventDefault(); e.stopPropagation(); }}
              onClick={() => selectAllCapabilities('mcp', rows)}
            >
              {t('sidebar.selectAll')}
            </button>
            <button
              type="button"
              class="cap-select-btn"
              disabled={rows.length === 0}
              onMouseDown={(e) => { e.preventDefault(); e.stopPropagation(); }}
              onClick={() => invertCapabilitiesSelection('mcp', rows)}
            >
              {t('sidebar.invertSelect')}
            </button>
          </div>
          <button
            type="button"
            class={
              'mcp-refresh-btn' +
              (mcpReloading ? ' spinning' : '') +
              (mcpReloaded && !mcpReloading ? ' reloaded' : '')
            }
            disabled={mcpReloading}
            title={
              mcpReloading
                ? t('sidebar.mcpReloading')
                : mcpReloaded
                  ? t('sidebar.mcpReloaded')
                  : t('sidebar.mcpRefresh')
            }
            aria-label={
              mcpReloading
                ? t('sidebar.mcpReloading')
                : mcpReloaded
                  ? t('sidebar.mcpReloaded')
                  : t('sidebar.mcpRefresh')
            }
            onClick={(ev) => void reloadMcpServers(ev as unknown as MouseEvent)}
            onMouseDown={(ev) => { ev.preventDefault(); ev.stopPropagation(); }}
          >
            <RefreshIcon />
          </button>
        </div>
        <div class="cap-menu-body">
          {capsLoading && allRows.length === 0 && (
            <div class="group-by-menu-title">{t('sidebar.mcpLoading')}</div>
          )}
        {!capsLoading && allRows.length === 0 && (
          <div class="group-by-menu-title">{t('sidebar.mcpEmpty')}</div>
        )}
        {!capsLoading && allRows.length > 0 && rows.length === 0 && (
          <div class="group-by-menu-title">{t('sidebar.capNoMatches')}</div>
        )}
        {capsError && (
          <div class="cap-error">{t('cap.toggleFailed', { error: capsError })}</div>
        )}
        {rows.map((s) => {
          const statusLabel =
            s.status === 'connected' ? t('sidebar.mcpConnected') :
            s.status === 'connecting' ? t('sidebar.mcpConnecting') :
            s.status === 'error' ? t('sidebar.mcpError') :
            t('sidebar.mcpDisconnected');
          const statusTooltip =
            s.status === 'connected' && s.tool_count != null
              ? `${statusLabel} · ${t('sidebar.mcpTools', { n: s.tool_count })}`
              : statusLabel;
          const statusClass = 'mcp-status-dot ' + (s.status || 'disconnected');
          const isSelected = selectedCapKind === 'mcp' && selectedCapIds.has(s.id);
          return (
            <div
              key={s.id}
              data-cap-id={s.id}
              class={
                'mcp-menu-row' +
                (s.effective_disabled ? ' caps-disabled' : '') +
                (isSelected ? ' is-selected' : '')
              }
              title={s.error || s.name}
              onClick={(e) => handleCapRowClick(e as unknown as MouseEvent, s)}
              onContextMenu={(e) => openCapContextMenu(e as unknown as MouseEvent, s)}
            >
              <div class="mcp-row-header">
                {capSelectMode === 'mcp' && (
                  <span class={'cap-select-check' + (isSelected ? ' checked' : '')} aria-hidden="true" />
                )}
                <div class="mcp-row-identity">
                  <span class="mcp-menu-name notranslate" translate={false} title={s.name}>
                    {s.name}
                  </span>
                  {!s.effective_disabled && (
                    <span class="mcp-inline-status" title={statusTooltip}>
                      <span class={statusClass} />
                      {s.status === 'connected' && s.tool_count != null && (
                        <span class="mcp-menu-tool-count">{s.tool_count}</span>
                      )}
                    </span>
                  )}
                </div>
                <div class="mcp-row-actions" onClick={(e) => e.stopPropagation()}>
                  <CapScopeToggles item={s} busy={capsBusy} onToggle={onToggleCapability} />
                </div>
              </div>

              {s.error && !s.effective_disabled && (
                <div class="mcp-row-error" title={s.error}>
                  <svg class="mcp-error-icon" width="12" height="12" viewBox="0 0 16 16" fill="currentColor" aria-hidden="true">
                    <path d="M8 1a7 7 0 1 0 7 7A7 7 0 0 0 8 1zm0 10.2a.9.9 0 1 1 .9-.9.9.9 0 0 1-.9.9zm.8-3.2H7.2V4.5h1.6z"/>
                  </svg>
                  <span class="mcp-error-text">{s.error}</span>
                </div>
              )}
            </div>
          );
        })}
        </div>
      </div>,
      document.body,
    );
  };

  const renderCapContextMenu = () => {
    if (!capContextMenu) return null;
    const { kind, top, left, targets } = capContextMenu;
    const hideProject =
      kind === 'skill' && targets.every((item) => item.project_scope_shared);
    const shouldDisableProject = targets.some((item) => !effectiveProjectDisabled(item));
    const shouldDisableGlobal = targets.some((item) => !item.global_disabled);
    const deletableTargets =
      kind === 'skill'
        ? targets.filter((item) => item.editable !== false && item.source_scope !== 'plugin')
        : targets;
    const deleteDisabled = deletableTargets.length === 0;
    return createPortal(
      <div
        class="item-menu cap-context-menu"
        ref={capContextMenuRef}
        style={{ top: `${top}px`, left: `${left}px`, minWidth: '192px' }}
        onMouseDown={(e) => e.stopPropagation()}
        onContextMenu={(e) => e.preventDefault()}
      >
        {!hideProject && (
          <button
            type="button"
            class="item-menu-row"
            onClick={() => void runBatchToggleCapabilities(targets, 'project', shouldDisableProject)}
          >
            <span>
              {shouldDisableProject ? t('cap.menuDisableProject') : t('cap.menuEnableProject')}
            </span>
          </button>
        )}
        <button
          type="button"
          class="item-menu-row"
          onClick={() => void runBatchToggleCapabilities(targets, 'global', shouldDisableGlobal)}
        >
          <span>
            {shouldDisableGlobal ? t('cap.menuDisableGlobal') : t('cap.menuEnableGlobal')}
          </span>
        </button>
        <div class="settings-menu-divider" />
        <button
          type="button"
          class="item-menu-row danger"
          disabled={deleteDisabled}
          title={deleteDisabled ? t('cap.menuDeletePluginHint') : undefined}
          onClick={() => {
            setCapContextMenu(null);
            setCapPendingDelete({ kind, items: deletableTargets });
          }}
        >
          <span>{t('cap.menuDelete')}</span>
        </button>
      </div>,
      document.body,
    );
  };

  // 乐观会话并入列表：仅当后端列表尚无对应条目时置顶插入。后端落盘后列表刷新带出
  // 真实会话，此处便不再插入，真实条目（含自动命名标题）自然取而代之。注意乐观条目
  // 与落盘条目的 id 可能不同（live 快照的会话 id ≠ /sessions 列出的 core .json id），
  // 故 mergeOptimisticSessions 在 id 不匹配时按「同目录 + 名字互为前缀」兜底去重，
  // 避免出现两条相同会话（刷新才消失）。
  const merged = mergeOptimisticSessions(allOptimistic, sessions);

  const allProjects = projects.slice();
  for (const pinned of pinnedProjects) {
    if (!allProjects.some((p) => p.hash === pinned.hash)) allProjects.push(pinned);
  }
  if (projectHash && !allProjects.some((p) => p.hash === projectHash) && !hiddenProjectHashes.has(projectHash)) {
    const cleanCwd = stripExtendedPathPrefix(cwd || '');
    allProjects.unshift({
      hash: projectHash,
      name: shortDir(cleanCwd),
      working_dir: cleanCwd,
      session_count: 0,
      created_at: Date.now(),
      last_updated: Date.now(),
    });
  }
  const sameProjectDir = (a?: string, b?: string) => {
    if (!a || !b) return false;
    const norm = (p: string) => stripExtendedPathPrefix(p).replace(/\\/g, '/').replace(/\/+$/, '').toLowerCase();
    return norm(a) === norm(b);
  };
  const projectActivity = (p: ProjectInfo) => {
    let ts = p.last_updated || p.created_at || 0;
    const bump = (s: { updated_at?: number; created_at?: number }) => {
      const raw = s.updated_at || s.created_at || 0;
      const norm = raw > 0 && raw < 1e11 ? raw * 1000 : raw;
      ts = Math.max(ts, norm);
    };
    for (const s of sessions) if (s.project_hash === p.hash) bump(s);
    for (const s of projectSessionsMap[p.hash] ?? []) bump(s);
    for (const s of allOptimistic) {
      if (s.project_hash === p.hash || sameProjectDir(s.working_dir, p.working_dir)) bump(s);
    }
    return ts;
  };
  const activeSet = new Set(extraRunningIds !== undefined ? extraRunningIds : activeIds);
  const completedSet = new Set(completedIds ?? []);
  const projectIsRunning = (p: ProjectInfo) => {
    const rows = [
      ...sessions.filter((s) => s.project_hash === p.hash),
      ...(projectSessionsMap[p.hash] ?? []),
      ...allOptimistic.filter(
        (s) => s.project_hash === p.hash || sameProjectDir(s.working_dir, p.working_dir),
      ),
    ];
    return rows.some((s) => activeSet.has(s.id));
  };
  const sortProjects = (list: ProjectInfo[]) => {
    const base = sortProjectsWithPins(
      list,
      pinnedProjectsMap,
      projectIsRunning,
      projectActivity,
    );
    const pinnedPart = base.filter((p) => Boolean(pinnedProjectsMap[p.hash]));
    const unpinnedPart = base.filter((p) => !pinnedProjectsMap[p.hash]);
    return [...pinnedPart, ...applyLockedSlotOrder(unpinnedPart, (p) => p.hash, lockedProjectSlots)];
  };
  const visibleProjects = sortProjects(allProjects.filter((p) => !hiddenProjectHashes.has(p.hash)));
  const visiblePinnedProjects = visibleProjects.filter((p) => Boolean(pinnedProjectsMap[p.hash]));
  const visibleUnpinnedProjects = visibleProjects.filter((p) => !pinnedProjectsMap[p.hash]);
  const visibleProjectsSig = visibleProjects
    .map((p) => `${p.hash}:${p.working_dir}:${p.name}`)
    .join('|');
  useEffect(() => {
    onProjectsChange?.(visibleProjects);
  }, [visibleProjectsSig]);

  // 项目桶（未截断）是分组的权威列表；全局 /sessions（最近 50 条）只用来补齐
  // 桶缓存尚未加载到的新会话。以桶为优先，刷新时不会因全局列表先到而改写
  // 已有行的元数据；旧桶缺失的蓝圈会话也能被补进来。
  // 排序仍由权威的 updated_at + 运行状态决定，不依赖拼接顺序。
  const rowsForProject = (p: ProjectInfo): SessionMetaWithProject[] => {
    const bucket = projectSessionsMap[p.hash] ?? [];
    const globalRows = sessions.filter((s) => s.project_hash === p.hash);
    return mergeProjectSessions(bucket, globalRows);
  };

  // 会话行归属去重：同一 id 只归一个项目分组。
  // 项目桶缓存过期或乐观条目同时命中两个分组时，同一条会话会被渲染两遍；
  // 完成徽标便一次亮两处、点一次消两处。运行中的行优先归到正在运行的分组，
  // 避免被过期桶抢走后从“展开全部”里消失。
  const projectOwnerById = new Map<string, string>();
  const runningOwnerIds = new Set<string>();
  for (const p of visibleProjects) {
    const rows = [
      ...rowsForProject(p),
      ...allOptimistic.filter(
        (opt) =>
          opt.project_hash === p.hash || sameProjectDir(opt.working_dir, p.working_dir),
      ),
    ];
    for (const row of rows) {
      if (!row.id) continue;
      const running = activeSet.has(row.id);
      if (!projectOwnerById.has(row.id)) {
        projectOwnerById.set(row.id, p.hash);
        if (running) runningOwnerIds.add(row.id);
      } else if (running && !runningOwnerIds.has(row.id)) {
        projectOwnerById.set(row.id, p.hash);
        runningOwnerIds.add(row.id);
      }
    }
  }

  const sortSessions = (list: SessionMetaWithProject[], ignoreActive = false) => {
    const base = sortSessionsWithPins(
      list,
      pinnedSessionsMap,
      ignoreActive ? new Set<string>() : activeSet,
    );
    const pinnedPart = base.filter((s) => !s.id.startsWith('optimistic-') && Boolean(pinnedSessionsMap[s.id]));
    const unpinnedPart = base.filter((s) => s.id.startsWith('optimistic-') || !pinnedSessionsMap[s.id]);
    return [...pinnedPart, ...applyLockedSlotOrder(unpinnedPart, (s) => s.id, lockedSessionSlots)];
  };

  const q = query.trim().toLowerCase();
  const searchFiltered = q
    ? merged.filter(
        (s) =>
          (s.name || '').toLowerCase().includes(q) ||
          s.id.toLowerCase().startsWith(q) ||
          stripExtendedPathPrefix(s.working_dir || '').toLowerCase().includes(q),
      )
    : [];

  const knownHashes = new Set(allProjects.map((p) => p.hash));
  const recentsList = sortSessions(
    merged.filter((s) => {
      if (s.project_hash && knownHashes.has(s.project_hash)) return false;
      // 已被某个项目分组认领的会话不再进“最近”，避免同一 id 出现两行。
      return !projectOwnerById.has(s.id);
    })
  );

  const filtered = q ? searchFiltered : merged;
  // 显式多选模式与 Ctrl/Shift 临时多选共用同一套选中状态与批量删除栏。
  const selectionActive = selectMode || selectedIds.size > 0;
  // 批量删除栏只在真正存在多选时出现：右键单行选中不改变列表高度，
  // 避免右键瞬间把被点的行挤走。
  const showBatchBar = selectMode || selectedIds.size > 1;

  /** 共用会话复制三连菜单项（顺序严格为：复制会话名称 → 复制 Session ID → 复制会话路径）。 */
  const renderSessionCopyRows = (s: SessionMetaWithProject, onClose: () => void) => {
    const label = s.name || s.id.slice(0, 8);
    const dir = stripExtendedPathPrefix(s.working_dir || '').trim();
    const isOptimistic = s.id.startsWith('optimistic-');
    return (
      <>
        <button
          type="button"
          class="item-menu-row"
          role="menuitem"
          onClick={() => {
            onClose();
            void handleCopyText(label, `session:${s.id}`, 'sidebar.copiedName');
          }}
        >
          <CopyGlyph size={15} />
          <span>{t('sidebar.copySessionName')}</span>
        </button>
        {!isOptimistic && (
          <button
            type="button"
            class="item-menu-row"
            role="menuitem"
            onClick={() => {
              onClose();
              void handleCopyText(s.id, `session:${s.id}`, 'sidebar.copiedId');
            }}
          >
            <HashIcon size={15} />
            <span>{t('sidebar.copySessionId')}</span>
          </button>
        )}
        {dir && (
          <button
            type="button"
            class="item-menu-row"
            role="menuitem"
            onClick={() => {
              onClose();
              void handleCopyText(dir, `session:${s.id}`, 'sidebar.copiedPath');
            }}
          >
            <FolderOpenIcon />
            <span>{t('sidebar.copySessionPath')}</span>
          </button>
        )}
      </>
    );
  };

  // 兜底：即使上游仍送来重复行，同一个会话也只画一个完成徽标。
  const completedRendered = new Set<string>();

  const renderItem = (
    s: SessionMetaWithProject,
    indented = true,
    scopeKey?: string,
    scopeList?: SessionMetaWithProject[],
  ) => {
    const active = s.id === activeSessionId;
    const running = activeSet.has(s.id);
    // 圈圈消失的同一瞬间换绿勾：运行中永远优先于完成徽标。
    const justCompleted = !running && completedSet.has(s.id) && !completedRendered.has(s.id);
    if (justCompleted) completedRendered.add(s.id);
    const selected = selectedIds.has(s.id);
    const label = s.name || s.id.slice(0, 8);
    const dir = shortDir(s.working_dir);
    const isOptimistic = s.id.startsWith('optimistic-');
    const isSessionPinned = !isOptimistic && Boolean(pinnedSessionsMap[s.id]);
    const isSessionLocked = !isOptimistic && !isSessionPinned && lockedSessionSlots[s.id] != null;
    const canReorderHere = Boolean(scopeKey && scopeList && !selectMode && !isOptimistic);
    const sessionZone: 'pinned' | 'unpinned' = isSessionPinned ? 'pinned' : 'unpinned';
    const isDraggingThis = sidebarDrag?.kind === 'session' && sidebarDrag.id === s.id;
    const isDropBefore =
      sidebarDropTarget?.kind === 'session' &&
      sidebarDropTarget.scopeKey === scopeKey &&
      sidebarDropTarget.id === s.id &&
      sidebarDropTarget.position === 'before';
    const isDropAfter =
      sidebarDropTarget?.kind === 'session' &&
      sidebarDropTarget.scopeKey === scopeKey &&
      sidebarDropTarget.id === s.id &&
      sidebarDropTarget.position === 'after';

    const startSessionDrag = (e: DragEvent) => {
      if (!canReorderHere || !scopeKey) return;
      e.stopPropagation();
      const payload: SidebarDragPayload = {
        kind: 'session',
        id: s.id,
        scopeKey,
        zone: sessionZone,
      };
      sidebarDragRef.current = payload;
      setSidebarDrag(payload);
      if (e.dataTransfer) {
        e.dataTransfer.effectAllowed = 'move';
        e.dataTransfer.setData('application/jeikcode-sidebar-item', JSON.stringify(payload));
        const rowEl = (e.currentTarget as HTMLElement).closest('.session-item');
        if (rowEl) e.dataTransfer.setDragImage(rowEl, 18, 16);
      }
    };
    const endSessionDrag = () => {
      justDraggedAtRef.current = Date.now();
      sidebarDragRef.current = null;
      setSidebarDrag(null);
      setSidebarDropTarget(null);
    };

    const sessionLayout = computeVisibleSessionActions({
      containerWidth: rowContainerWidth,
      canFork: !isOptimistic,
      isPinned: isSessionPinned,
      hasStatusIndicator: running || justCompleted,
      indented,
      selectMode,
    });
    const sessionCopyOpen = sessionCopyMenu?.session.id === s.id;
    const sessionCopied = copiedFlashKey === `session:${s.id}`;
    return (
      <div
        key={s.id}
        data-session-id={s.id}
        ref={active ? activeSessionItemRef : undefined}
        class={
          'session-item' +
          (active && !selectMode ? ' active' : '') +
          (running ? ' running' : '') +
          (menuFor === s.id || sessionCopyOpen ? ' menu-open' : '') +
          (selected ? ' selected' : '') +
          (selectionActive ? ' selecting' : '') +
          (isSessionPinned ? ' is-pinned' : '') +
          (isDraggingThis ? ' is-dragging-row' : '') +
          (isDropBefore ? ' is-drop-before' : '') +
          (isDropAfter ? ' is-drop-after' : '')
        }
        onContextMenu={(e) => openContextMenu(e as unknown as MouseEvent, s)}
        onDragOver={(e) => {
          const drag = sidebarDragRef.current;
          if (!canReorderHere || !scopeKey || !drag || drag.kind !== 'session') return;
          // 仅允许同一容器且同分区（置顶区 ↔ 置顶区 / 未置顶区 ↔ 未置顶区）重排；禁止跨会话/跨项目拖入
          if (drag.scopeKey !== scopeKey || drag.zone !== sessionZone || drag.id === s.id) return;
          e.preventDefault();
          if (e.dataTransfer) e.dataTransfer.dropEffect = 'move';
          const rect = (e.currentTarget as HTMLElement).getBoundingClientRect();
          const position: DropPosition = e.clientY < rect.top + rect.height / 2 ? 'before' : 'after';
          setSidebarDropTarget((prev) =>
            prev &&
            prev.kind === 'session' &&
            prev.scopeKey === scopeKey &&
            prev.id === s.id &&
            prev.position === position
              ? prev
              : { kind: 'session', scopeKey, zone: sessionZone, id: s.id, position },
          );
        }}
        onDragLeave={(e) => {
          if (
            sidebarDropTarget?.kind === 'session' &&
            sidebarDropTarget.id === s.id &&
            !(e.currentTarget as HTMLElement).contains(e.relatedTarget as Node | null)
          ) {
            setSidebarDropTarget(null);
          }
        }}
        onDrop={(e) => {
          const drag = sidebarDragRef.current;
          if (!canReorderHere || !scopeKey || !scopeList || !drag || drag.kind !== 'session') return;
          if (drag.scopeKey !== scopeKey || drag.zone !== sessionZone || drag.id === s.id) return;
          e.preventDefault();
          e.stopPropagation();
          const rect = (e.currentTarget as HTMLElement).getBoundingClientRect();
          const position: DropPosition = e.clientY < rect.top + rect.height / 2 ? 'before' : 'after';
          justDraggedAtRef.current = Date.now();
          sidebarDragRef.current = null;
          setSidebarDrag(null);
          setSidebarDropTarget(null);

          if (sessionZone === 'pinned') {
            const pinnedIds = scopeList
              .filter((row) => !row.id.startsWith('optimistic-') && Boolean(pinnedSessionsMap[row.id]))
              .map((row) => row.id);
            const { nextPinnedMap, moved } = reorderPinnedTimestampMap(
              pinnedIds,
              pinnedSessionsMap,
              drag.id,
              s.id,
              position,
            );
            if (!moved) return;
            setPinnedSessionsMap(nextPinnedMap);
            showToast(t('sidebar.pinnedReorderedToast'), 'info', {
              replaceKey: 'sidebar-order',
            });
            void reorderSidebarPins({ pinned_sessions: nextPinnedMap }).catch(() => {});
          } else {
            const unpinnedIds = scopeList
              .filter((row) => row.id.startsWith('optimistic-') || !pinnedSessionsMap[row.id])
              .map((row) => row.id);
            const { nextLockedSlots, moved } = reorderUnpinnedWithSlotLock(
              unpinnedIds,
              lockedSessionSlots,
              drag.id,
              s.id,
              position,
            );
            if (!moved) return;
            applyLockedSessionsUpdate(() => nextLockedSlots);
            showToast(t('sidebar.slotLockedToast'), 'info', {
              replaceKey: 'sidebar-order',
            });
          }
        }}
      >
        {selectMode && (
          <button
            type="button"
            class={'session-item-check' + (selected ? ' checked' : '')}
            role="checkbox"
            aria-checked={selected}
            aria-label={label}
            onClick={(e) => {
              e.stopPropagation();
              selectionAnchorRef.current = s.id;
              toggleSelected(s.id);
            }}
          />
        )}
        {canReorderHere && !isSessionPinned && (
          <button
            type="button"
            class={'sidebar-drag-handle in-session' + (isSessionLocked ? ' is-locked' : '')}
            draggable={true}
            title={isSessionLocked ? t('sidebar.dragHandleLockedHint') : t('sidebar.dragHandleHint')}
            aria-label={isSessionLocked ? t('sidebar.dragHandleLockedHint') : t('sidebar.dragHandleHint')}
            onClick={(e) => {
              const unpinnedIds = (scopeList ?? [])
                .filter((row) => row.id.startsWith('optimistic-') || !pinnedSessionsMap[row.id])
                .map((row) => row.id);
              handleSlotHandleClick(e as unknown as MouseEvent, {
                id: s.id,
                isLocked: isSessionLocked,
                unpinnedIds,
                setLockedSlots: applyLockedSessionsUpdate,
              });
            }}
            onDblClick={(e) =>
              handleSlotHandleDblClick(e as unknown as MouseEvent, {
                id: s.id,
                isLocked: isSessionLocked,
                setLockedSlots: applyLockedSessionsUpdate,
              })
            }
            onDragStart={(e) => startSessionDrag(e as unknown as DragEvent)}
            onDragEnd={endSessionDrag}
          >
            <GripGlyph />
          </button>
        )}
        <button
          class="session-item-main"
          onClick={(e) => handleSessionClick(e as unknown as MouseEvent, s)}
          title={dir}
        >
          <div class="session-item-header">
            <span
              class={'session-item-icon' + (canReorderHere && isSessionPinned ? ' is-pinned-draggable' : '')}
              aria-hidden="true"
              draggable={canReorderHere && isSessionPinned}
              onDragStart={(e) => {
                if (canReorderHere && isSessionPinned) startSessionDrag(e as unknown as DragEvent);
              }}
              onDragEnd={endSessionDrag}
            >
              <ChatBubbleIcon />
            </span>
            {isSessionPinned && (
              <span
                role="button"
                tabIndex={0}
                class={'sidebar-pin-badge' + (canReorderHere ? ' is-draggable' : '')}
                draggable={canReorderHere}
                title={canReorderHere ? t('sidebar.pinnedDragUnpinHint') : t('sidebar.pinnedBadge')}
                aria-label={canReorderHere ? t('sidebar.pinnedDragUnpinHint') : t('sidebar.pinnedBadge')}
                onClick={(e) => handlePinBadgeClick(e as unknown as MouseEvent)}
                onDblClick={(e) =>
                  handlePinBadgeDblClick(e as unknown as MouseEvent, () =>
                    handleToggleSessionPin(s),
                  )
                }
                onKeyDown={(e) => {
                  if (e.key === 'Enter' || e.key === ' ') {
                    e.preventDefault();
                    e.stopPropagation();
                    showToast(t('sidebar.unpinnedToast'), 'info', {
                      replaceKey: 'sidebar-order',
                    });
                    void handleToggleSessionPin(s);
                  }
                }}
                onDragStart={(e) => startSessionDrag(e as unknown as DragEvent)}
                onDragEnd={endSessionDrag}
              >
                <PinIcon filled size={11} />
              </span>
            )}
            <span class="session-item-name" dir="auto">{label}</span>
          </div>
          <span class="session-item-meta">
            {formatTime(s.updated_at || s.created_at, t)}
          </span>
        </button>
        {!selectMode && sessionLayout.visible.length > 0 && (
          <div class="session-item-actions-cluster" onClick={(e) => e.stopPropagation()}>
            {sessionLayout.visible.includes('copy') && (
              <button
                type="button"
                class={'session-item-action-btn session-item-copy-btn' + (sessionCopyOpen ? ' active' : '') + (sessionCopied ? ' is-copied' : '')}
                onClick={(e) => openSessionCopyMenu(e as unknown as MouseEvent, s)}
                title={t('sidebar.copySessionMenu')}
                aria-label={t('sidebar.copySessionMenu')}
                aria-haspopup="menu"
                aria-expanded={sessionCopyOpen}
              >
                {sessionCopied ? <CheckIcon /> : <CopyGlyph />}
              </button>
            )}
            {sessionLayout.visible.includes('fork') && (
              <button
                type="button"
                class="session-item-action-btn"
                onClick={(e) => {
                  e.stopPropagation();
                  const anchor = e.currentTarget as HTMLElement;
                  setMenuFor(null);
                  setProjectMenu(null);
                  setProjectCopyMenu(null);
                  setSessionCopyMenu(null);
                  if (isMobile && window.innerWidth <= 720) onCloseDrawer?.();
                  setForkTarget({ session: s, anchorEl: anchor });
                }}
                title={t('sidebar.forkSession')}
                aria-label={t('sidebar.forkSession')}
              >
                <ForkIcon />
              </button>
            )}
          </div>
        )}
        {running ? (
          <span
            class="session-item-running"
            title={t('sidebar.running')}
            aria-label={t('sidebar.running')}
          />
        ) : justCompleted ? (
          <button
            type="button"
            class="session-item-completed"
            title={t('sidebar.completed')}
            aria-label={t('sidebar.completed')}
            onClick={(e) => {
              e.stopPropagation();
              // 点勾 = 点进去：进入该会话的同时徽标自行熄灭。
              onSelect(s);
            }}
          >
            <CompletedCheckIcon />
          </button>
        ) : null}
        {!selectMode && (
          <button
            class="session-item-kebab"
            onClick={(e) => openItemMenu(e as unknown as MouseEvent, s, sessionLayout.overflow)}
            title={t('sidebar.itemMenu')}
            aria-label={t('sidebar.itemMenu')}
          >
            <KebabIcon />
          </button>
        )}
      </div>
    );
  };

  // 菜单动作的主行（重命名/导出）与批量删除目标。菜单可能由右键打开，
  // 主行来自 projectSessionsMap，不能再用 capped 的 filtered/sessions 反查。
  const menuPrimary = menuTargets[0] ?? null;

  // Rail (collapsed desktop): a narrow icon rail instead of hiding the sidebar.
  // 移动端用抽屉；isMobile 随 matchMedia 更新，避免窄屏仍渲染 220px 空 rail。
  if (collapsed && !open && !isMobile) {
    return (
      <aside class="session-list app-sidebar collapsed">
        <nav class="sidebar-rail">
          <button
            class="rail-btn"
            onClick={onToggleCollapse}
            title={t('sidebar.expand')}
            aria-label={t('sidebar.expand')}
          >
            <PanelIcon />
          </button>
          {/* 回到最近的一次 AI 会话 */}
          <button
            class={'rail-btn' + (sidebarTab === 'chats' ? ' active' : '')}
            onClick={() => {
              setSidebarTab('chats');
              window.dispatchEvent(new CustomEvent('jeikcode:switch_main_tab', { detail: 'chat' }));
              const recent = sessions.find((s) => s.id === activeSessionId) ?? sessions[0];
              if (recent) {
                onSelect(recent);
              }
              if (collapsed && onToggleCollapse) {
                onToggleCollapse();
              }
            }}
            title={t('sidebar.recentChat')}
            aria-label={t('sidebar.recentChat')}
          >
            <CloudIcon />
          </button>
          {/* 回到最近的一次资源管理器状态 */}
          <button
            class={'rail-btn' + (sidebarTab === 'files' ? ' active' : '')}
            onClick={() => {
              setSidebarTab('files');
              if (collapsed && onToggleCollapse) {
                onToggleCollapse();
              }
            }}
            title={t('sidebar.recentFiles')}
            aria-label={t('sidebar.recentFiles')}
          >
            <FolderRailIcon />
          </button>
          {onOpenNotifications && (
            <button
              type="button"
              class={'rail-btn sidebar-rail-notice' + (notificationUnread ? ' is-unread' : '')}
              onClick={() => {
                onOpenNotifications();
                onCloseDrawer?.();
              }}
              title={notificationUnread ? t('notifications.entryUnread') : t('notifications.entry')}
              aria-label={notificationUnread ? t('notifications.entryUnread') : t('notifications.entry')}
            >
              <BellIcon />
              {notificationUnread && <span class="sidebar-notice-dot" aria-hidden="true" />}
            </button>
          )}
        </nav>
        <div class="sidebar-rail-bottom">
          {githubLogo !== false && (
            <a
              class="sidebar-rail-btn sidebar-rail-github-btn"
              href="https://github.com/jeikl/JeikCode"
              target="_blank"
              rel="noopener noreferrer"
              title="GitHub: JeikCode"
              aria-label="GitHub Repository"
            >
              <GithubLogo variant="badge" />
            </a>
          )}
          <button
            type="button"
            class="sidebar-rail-btn"
            onMouseEnter={() => {
              void getConfig().catch(() => {});
              void getDesktopSettings().catch(() => {});
            }}
            onClick={() => {
              onCloseDrawer?.();
              onOpenSettings('system');
            }}
            title={t('settings.systemSettings')}
            aria-label={t('settings.systemSettings')}
          >
            <SettingsGlyph />
          </button>
        </div>
      </aside>
    );
  }

  const skillCount = (capabilities ?? []).filter((c) => c.kind === 'skill').length;
  const mcpCount = (capabilities ?? []).filter((c) => c.kind === 'mcp').length;

  return (
    <aside
      class={'session-list app-sidebar' + (open ? ' open' : '')}
      style={isMobile ? undefined : ({ '--sidebar-width': `${sidebarWidth}px`, width: 'var(--sidebar-width)' } as any)}
    >
      {/* 边缘拖拽把手，支持拉宽侧栏以防标题文字被按钮遮挡 */}
      <div
        class="sidebar-resizer"
        onMouseDown={handleResizerMouseDown as any}
        title={t('sidebar.dragToResize') || 'Drag to resize'}
      />
      <div class="sidebar-brand-row">
        <span class="sidebar-brand">
<span class="sidebar-brand-name">JeikCode</span>
          <span class="sidebar-brand-version">{formatAppVersionLabel(appVersion) || 'v?'}</span>
        </span>
        <span class="sidebar-brand-btns">
          {onOpenNotifications && (
            <button
              type="button"
              class={'sidebar-notice-btn' + (notificationUnread ? ' is-unread' : '')}
              onClick={() => {
                onOpenNotifications();
                onCloseDrawer?.();
              }}
              title={notificationUnread ? t('notifications.entryUnread') : t('notifications.entry')}
              aria-label={notificationUnread ? t('notifications.entryUnread') : t('notifications.entry')}
            >
              <BellIcon />
              {notificationUnread && <span class="sidebar-notice-dot" aria-hidden="true" />}
            </button>
          )}
          <button
            class="sidebar-collapse-btn"
            onClick={() => {
              if (open && onCloseDrawer) {
                onCloseDrawer();
              } else if (onToggleCollapse) {
                onToggleCollapse();
              }
            }}
            title={t('sidebar.collapse')}
            aria-label={t('sidebar.collapse')}
          >
            <PanelIcon />
          </button>
        </span>
      </div>

      {/* 顶部双子胶囊切页：对话与项目 vs 资源管理器 (解决多项目会话与文件树拥挤痛点) */}
      <div class="sidebar-segment-tabs">
        <button
          type="button"
          class={'sidebar-segment-btn' + (sidebarTab === 'chats' ? ' active' : '')}
          onClick={() => {
            setSidebarTab('chats');
            window.dispatchEvent(new CustomEvent('jeikcode:switch_main_tab', { detail: 'chat' }));
            const recent = sessions.find((s) => s.id === activeSessionId) ?? sessions[0];
            if (recent) {
              onSelect(recent);
            }
          }}
        >
          <ChatBubbleIcon />
          <span>{t('sidebar.chats') || '对话'}</span>
        </button>
        <button
          type="button"
          class={'sidebar-segment-btn' + (sidebarTab === 'files' ? ' active' : '')}
          onClick={() => setSidebarTab('files')}
        >
          <FolderIcon />
          <span>{t('sidebar.files') || '资源管理'}</span>
        </button>
      </div>

      {sidebarTab === 'files' ? (
        <FileExplorer cwd={cwd} onOpenFile={onOpenFile} activeFilePath={activeFilePath} />
      ) : (
        <>
          <div class="sidebar-actions">
            <button class="sidebar-action" onClick={() => { exitSelectMode(); onNew(); }}>
              <span class="sidebar-action-icon"><PlusIcon /></span>
              <span class="sidebar-action-label">{t('sidebar.newChat')}</span>
            </button>
            <button
              ref={skillsBtnRef}
              class={'sidebar-action' + (skillsMenuOpen ? ' open' : '')}
              onClick={(e) => toggleSkillsMenu(e as unknown as MouseEvent)}
              aria-haspopup="menu"
              aria-expanded={skillsMenuOpen}
            >
              <span class="sidebar-action-icon"><SkillIcon /></span>
              <span class="sidebar-action-label">{t('sidebar.skills')}</span>
              {skillCount > 0 && <span class="sidebar-action-badge">{skillCount}</span>}
              <span class="sidebar-action-caret"><ChevronDownIcon /></span>
            </button>
            <button
              ref={mcpBtnRef}
              class={'sidebar-action' + (mcpMenuOpen ? ' open' : '')}
              onClick={(e) => toggleMcpMenu(e as unknown as MouseEvent)}
              aria-haspopup="menu"
              aria-expanded={mcpMenuOpen}
            >
              <span class="sidebar-action-icon"><McpIcon /></span>
              <span class="sidebar-action-label">{t('sidebar.mcp')}</span>
              {mcpCount > 0 && <span class="sidebar-action-badge">{mcpCount}</span>}
              <span class="sidebar-action-caret"><ChevronDownIcon /></span>
            </button>
            <button
              type="button"
              class={'sidebar-action' + (scheduleDialogOpen ? ' open' : '')}
              onClick={() => setScheduleDialogOpen(true)}
            >
              <span class="sidebar-action-icon"><ClockIcon /></span>
              <span class="sidebar-action-label">{t('schedules.menuTitle')}</span>
              {activeScheduleCount > 0 && (
                <span class="sidebar-action-badge">{activeScheduleCount}</span>
              )}
            </button>
          </div>

          <div class="session-group-header">
        <span class="session-group-label">
          {selectionActive ? t('sidebar.selectedCount', { n: selectedIds.size }) : t('sidebar.recent')}
        </span>
        <span class="session-group-actions">
          {selectionActive ? (
            <>
              <button
                type="button"
                class="session-select-btn"
                onClick={() => {
                  const visible = filtered.map((s) => s.id);
                  const allSelected = visible.length > 0 && visible.every((id) => selectedIds.has(id));
                  setSelectedIds(allSelected ? new Set() : new Set(visible));
                  selectionAnchorRef.current = allSelected ? null : (visible[0] ?? null);
                }}
              >
                {t('sidebar.selectAll')}
              </button>
              <button
                type="button"
                class="session-select-btn"
                onClick={() => {
                  const visible = filtered.map((s) => s.id);
                  setSelectedIds((current) => {
                    const next = new Set(current);
                    for (const id of visible) {
                      if (next.has(id)) next.delete(id);
                      else next.add(id);
                    }
                    return next;
                  });
                  // 反选后选择集合不再连续，清掉锚点避免下一次 Shift 选中意外的范围。
                  selectionAnchorRef.current = null;
                }}
              >
                {t('sidebar.invertSelect')}
              </button>
              <button
                type="button"
                class="session-select-btn"
                onClick={exitSelectMode}
                disabled={pendingDeleteCount > 0}
              >
                {t('sidebar.selectDone')}
              </button>
            </>
          ) : (
            <button
              type="button"
              class="session-select-btn"
              onClick={() => {
                setMenuFor(null);
                selectionAnchorRef.current = null;
                setSelectMode(true);
              }}
              disabled={filtered.length === 0}
            >
              {t('sidebar.select')}
            </button>
          )}
        </span>
      </div>
      {showBatchBar && (
        <div class="session-select-delete-bar">
          {deleteError && (
            <div class="session-select-delete-error" role="alert">{deleteError}</div>
          )}
          {pendingDeleteCount > 0 && (
            <div class="session-select-delete-progress" aria-live="polite">
              {t('sidebar.deletingCount', { n: pendingDeleteCount })}
            </div>
          )}
          <button
            type="button"
            class="session-select-delete-btn"
            disabled={selectedIds.size === 0 || pendingDeleteCount > 0}
            onClick={() => {
              // 选中项可能来自尚未展开/超出全局 50 条的项目桶，按 id 从完整
              // 会话集合解析，避免批量删除悄悄漏行。
              const targets = resolveSessionsByIds(selectedIds);
              if (targets.length === 0) return;
              setDeleteError(null);
              setDeleteTargets(targets);
            }}
          >
            <TrashIcon />
            <span>
              {selectedIds.size > 0
                ? t('sidebar.deleteSelectedCount', { n: selectedIds.size })
                : t('sidebar.deleteSelected')}
            </span>
          </button>
        </div>
      )}

      <div class="session-list-body" ref={sessionListBodyRef} aria-busy={loading || pendingDeleteCount > 0}>
        {loading && allProjects.length === 0 && (
          <div class="session-empty">{t('sidebar.loading')}</div>
        )}
        {q ? (
          <div class="session-search-results">
            {searchFiltered.length === 0 && (
              <div class="session-empty">{t('sidebar.noMatch')}</div>
            )}
            {uniqueSessionsById(sortSessions(searchFiltered)).map((s) => renderItem(s, false))}
          </div>
        ) : (
          <>
            <div class="sidebar-section-header">
              <span class="sidebar-section-title">{t('sidebar.projects')}</span>
              <div style={{ display: 'flex', alignItems: 'center', gap: '2px' }}>
                <button
                  type="button"
                  class="sidebar-section-action-btn"
                  onClick={() => {
                    onCloseDrawer?.();
                    setSearchFilterOpen(true);
                    setSearchStatusFilter('all');
                    setSearchTimeField('last_active');
                    setSearchStartText('');
                    setSearchEndText('');
                    setOpenDatePickerEdge(null);
                    setSearchOpen(true);
                    setSearchQuery('');
                  }}
                  title={t('sidebar.search')}
                  aria-label={t('sidebar.search')}
                >
                  <SearchIcon />
                </button>
                <button
                  type="button"
                  class="sidebar-section-action-btn"
                  onClick={handleOpenNativeDirectory}
                  disabled={pickingNativeDir}
                  title={isLoopbackHost(window.location.hostname) ? t('sidebar.addProjectFolder') : t('sidebar.addProjectFolderRemote')}
                  aria-label={isLoopbackHost(window.location.hostname) ? t('sidebar.addProjectFolder') : t('sidebar.addProjectFolderRemote')}
                >
                  <PlusIcon />
                </button>
              </div>
            </div>

            {visibleProjects.map((p) => {
              const isExpanded = expandedProjects.has(p.hash);
              const isShowAll = showAllProjects.has(p.hash);

              // 过滤掉尚未发出第一条消息的空白会话（新建但未发送消息者不建会话、不入列表；首发即入列并持续展示）
              const isNonEmptySession = (s: SessionMetaWithProject) => {
                if (allOptimistic.some((opt) => opt.id === s.id)) return true;
                if (s.id === activeSessionId) return true;
                if (activeSet.has(s.id)) return true;
                return (s.message_count ?? 0) > 0;
              };

              const baseSessions = rowsForProject(p).filter(isNonEmptySession);
              const projectOptimistics = allOptimistic.filter(
                (opt) =>
                  opt.project_hash === p.hash ||
                  (opt.working_dir && p.working_dir &&
                    (opt.working_dir === p.working_dir ||
                     opt.working_dir.replace(/\\/g, '/').toLowerCase() === p.working_dir.replace(/\\/g, '/').toLowerCase()))
              );
              const pSessions = projectOptimistics.length > 0
                ? mergeOptimisticSessions(projectOptimistics, baseSessions)
                : baseSessions;
              const isScheduledSession = (s: SessionMetaWithProject) =>
                Boolean(s.is_scheduled || s.origin === 'scheduled');
              const toMs = (s: SessionMetaWithProject) => {
                const ts = s.updated_at || s.created_at || 0;
                return ts > 0 && ts < 1e11 ? ts * 1000 : ts;
              };
              const ownedAll = pSessions.filter((s) => projectOwnerById.get(s.id) === p.hash);
              // 定时任务栏：置顶不受活跃度影响，未置顶按时间降序并支持槽位锁定；普通会话保持运行优先 + 时间降序 + 槽位锁定
              const scheduledSessions = sortSessions(
                ownedAll.filter(isScheduledSession),
                true,
              );
              const normalSessions = sortSessions(ownedAll.filter((s) => !isScheduledSession(s)));
              const pinnedIdsInProject = Object.keys(pinnedSessionsMap);
              const lockedSessionIds = Object.keys(lockedSessionSlots);
              const folded = foldProjectSessions(normalSessions, {
                showAll: isShowAll,
                activeSessionId,
                // 折叠态永不隐藏正在运行、已置顶或手动锁定的会话。
                keepIds: new Set([...activeSet, ...pinnedIdsInProject, ...lockedSessionIds]),
              });
              const displayList = folded.visible;
              const schedRunning = scheduledSessions.some((s) => activeSet.has(s.id));
              const schedCompleted = !schedRunning && scheduledSessions.some((s) => completedSet.has(s.id));
              const isScheduleExpanded = !collapsedScheduleGroups.has(p.hash);
              const toggleScheduleGroup = () => {
                setCollapsedScheduleGroups((prev) => {
                  const next = new Set(prev);
                  if (next.has(p.hash)) next.delete(p.hash);
                  else next.add(p.hash);
                  return next;
                });
              };
              const isProjectPinned = Boolean(pinnedProjectsMap[p.hash]);
              const isProjectLocked = !isProjectPinned && lockedProjectSlots[p.hash] != null;
              const projectZone: 'pinned' | 'unpinned' = isProjectPinned ? 'pinned' : 'unpinned';
              const isDraggingProject = sidebarDrag?.kind === 'project' && sidebarDrag.id === p.hash;
              const isProjDropBefore =
                sidebarDropTarget?.kind === 'project' &&
                sidebarDropTarget.id === p.hash &&
                sidebarDropTarget.position === 'before';
              const isProjDropAfter =
                sidebarDropTarget?.kind === 'project' &&
                sidebarDropTarget.id === p.hash &&
                sidebarDropTarget.position === 'after';

              const startProjectDrag = (e: DragEvent) => {
                e.stopPropagation();
                const payload: SidebarDragPayload = {
                  kind: 'project',
                  id: p.hash,
                  zone: projectZone,
                };
                sidebarDragRef.current = payload;
                setSidebarDrag(payload);
                if (e.dataTransfer) {
                  e.dataTransfer.effectAllowed = 'move';
                  e.dataTransfer.setData('application/jeikcode-sidebar-item', JSON.stringify(payload));
                  const rowEl = (e.currentTarget as HTMLElement).closest('.project-group-header');
                  if (rowEl) e.dataTransfer.setDragImage(rowEl, 18, 16);
                }
              };
              const endProjectDrag = () => {
                justDraggedAtRef.current = Date.now();
                sidebarDragRef.current = null;
                setSidebarDrag(null);
                setSidebarDropTarget(null);
              };

              const projectLayout = computeVisibleProjectActions({
                containerWidth: rowContainerWidth,
                hasWorkingDir: Boolean(p.working_dir),
                isPinned: isProjectPinned,
              });
              const projectCopyOpen = projectCopyMenu?.project.hash === p.hash;
              const projectMenuOpen = projectMenu?.project.hash === p.hash;

              return (
                <div key={p.hash} class="project-group">
                  <div
                    class={
                      'project-group-header' +
                      (p.hash === projectHash ? ' active-project' : '') +
                      (isProjectPinned ? ' is-pinned' : '') +
                      (projectCopyOpen || projectMenuOpen ? ' menu-open' : '') +
                      (isDraggingProject ? ' is-dragging-row' : '') +
                      (isProjDropBefore ? ' is-drop-before' : '') +
                      (isProjDropAfter ? ' is-drop-after' : '')
                    }
                    onClick={() => toggleProjectExpand(p.hash)}
                    aria-expanded={isExpanded}
                    onDragOver={(e) => {
                      const drag = sidebarDragRef.current;
                      if (!drag || drag.kind !== 'project' || drag.zone !== projectZone || drag.id === p.hash) return;
                      e.preventDefault();
                      if (e.dataTransfer) e.dataTransfer.dropEffect = 'move';
                      const rect = (e.currentTarget as HTMLElement).getBoundingClientRect();
                      const position: DropPosition = e.clientY < rect.top + rect.height / 2 ? 'before' : 'after';
                      setSidebarDropTarget((prev) =>
                        prev && prev.kind === 'project' && prev.id === p.hash && prev.position === position
                          ? prev
                          : { kind: 'project', zone: projectZone, id: p.hash, position },
                      );
                    }}
                    onDragLeave={(e) => {
                      if (
                        sidebarDropTarget?.kind === 'project' &&
                        sidebarDropTarget.id === p.hash &&
                        !(e.currentTarget as HTMLElement).contains(e.relatedTarget as Node | null)
                      ) {
                        setSidebarDropTarget(null);
                      }
                    }}
                    onDrop={(e) => {
                      const drag = sidebarDragRef.current;
                      if (!drag || drag.kind !== 'project' || drag.zone !== projectZone || drag.id === p.hash) return;
                      e.preventDefault();
                      e.stopPropagation();
                      const rect = (e.currentTarget as HTMLElement).getBoundingClientRect();
                      const position: DropPosition = e.clientY < rect.top + rect.height / 2 ? 'before' : 'after';
                      justDraggedAtRef.current = Date.now();
                      sidebarDragRef.current = null;
                      setSidebarDrag(null);
                      setSidebarDropTarget(null);

                      if (projectZone === 'pinned') {
                        const { nextPinnedMap, moved } = reorderPinnedTimestampMap(
                          visiblePinnedProjects.map((x) => x.hash),
                          pinnedProjectsMap,
                          drag.id,
                          p.hash,
                          position,
                        );
                        if (!moved) return;
                        setPinnedProjectsMap(nextPinnedMap);
                        showToast(t('sidebar.pinnedReorderedToast'), 'info', {
                          replaceKey: 'sidebar-order',
                        });
                        void reorderSidebarPins({ pinned_projects: nextPinnedMap }).catch(() => {});
                      } else {
                        const { nextLockedSlots, moved } = reorderUnpinnedWithSlotLock(
                          visibleUnpinnedProjects.map((x) => x.hash),
                          lockedProjectSlots,
                          drag.id,
                          p.hash,
                          position,
                        );
                        if (!moved) return;
                        applyLockedProjectsUpdate(() => nextLockedSlots);
                        showToast(t('sidebar.slotLockedToast'), 'info', {
                          replaceKey: 'sidebar-order',
                        });
                      }
                    }}
                  >
                    {!isProjectPinned && (
                      <button
                        type="button"
                        class={'sidebar-drag-handle' + (isProjectLocked ? ' is-locked' : '')}
                        draggable={true}
                        title={isProjectLocked ? t('sidebar.dragHandleLockedHint') : t('sidebar.dragHandleHint')}
                        aria-label={isProjectLocked ? t('sidebar.dragHandleLockedHint') : t('sidebar.dragHandleHint')}
                        onClick={(e) =>
                          handleSlotHandleClick(e as unknown as MouseEvent, {
                            id: p.hash,
                            isLocked: isProjectLocked,
                            unpinnedIds: visibleUnpinnedProjects.map((x) => x.hash),
                            setLockedSlots: applyLockedProjectsUpdate,
                          })
                        }
                        onDblClick={(e) =>
                          handleSlotHandleDblClick(e as unknown as MouseEvent, {
                            id: p.hash,
                            isLocked: isProjectLocked,
                            setLockedSlots: applyLockedProjectsUpdate,
                          })
                        }
                        onDragStart={(e) => startProjectDrag(e as unknown as DragEvent)}
                        onDragEnd={endProjectDrag}
                      >
                        <GripGlyph />
                      </button>
                    )}
                    <span
                      class={'project-group-icon' + (isProjectPinned ? ' is-pinned-draggable' : '')}
                      aria-hidden="true"
                      draggable={isProjectPinned}
                      onDragStart={(e) => {
                        if (isProjectPinned) startProjectDrag(e as unknown as DragEvent);
                      }}
                      onDragEnd={endProjectDrag}
                    >
                      {isExpanded ? <ProjectFolderOpenIcon /> : <FolderIcon />}
                    </span>
                    {isProjectPinned && (
                      <span
                        role="button"
                        tabIndex={0}
                        class="sidebar-pin-badge is-draggable"
                        draggable={true}
                        title={t('sidebar.pinnedDragUnpinHint')}
                        aria-label={t('sidebar.pinnedDragUnpinHint')}
                        onClick={(e) => handlePinBadgeClick(e as unknown as MouseEvent)}
                        onDblClick={(e) =>
                          handlePinBadgeDblClick(e as unknown as MouseEvent, () =>
                            handleToggleProjectPin(p),
                          )
                        }
                        onKeyDown={(e) => {
                          if (e.key === 'Enter' || e.key === ' ') {
                            e.preventDefault();
                            e.stopPropagation();
                            showToast(t('sidebar.unpinnedToast'), 'info', {
                              replaceKey: 'sidebar-order',
                            });
                            void handleToggleProjectPin(p);
                          }
                        }}
                        onDragStart={(e) => startProjectDrag(e as unknown as DragEvent)}
                        onDragEnd={endProjectDrag}
                      >
                        <PinIcon filled size={11} />
                      </span>
                    )}
                    <span class="project-group-name" title={stripExtendedPathPrefix(p.working_dir || '')}>
                      {p.name || shortDir(p.working_dir)}
                    </span>

                    {projectLayout.visible.length > 0 && (
                      <div class="project-group-actions-cluster" onClick={(e) => e.stopPropagation()}>
                        {/* 在文件资源管理器打开项目目录 */}
                        {projectLayout.visible.includes('explorer') && p.working_dir && (
                          <button
                            type="button"
                            class="project-group-action-btn"
                            onClick={() =>
                              void revealInFileExplorer(stripExtendedPathPrefix(p.working_dir)).catch(() => {})
                            }
                            title={t('sidebar.revealInExplorer')}
                            aria-label={t('sidebar.revealInExplorer')}
                          >
                            <FolderOpenIcon />
                          </button>
                        )}

                        {/* 复制项目名 / 项目路径弹出菜单（原 GitHub 图标位） */}
                        {projectLayout.visible.includes('copy') && (
                          <button
                            type="button"
                            class={'project-group-action-btn project-group-copy-btn' + (projectCopyOpen ? ' active' : '')}
                            onClick={(e) => openProjectCopyMenu(e as unknown as MouseEvent, p)}
                            title={t('sidebar.copyProjectMenu')}
                            aria-label={t('sidebar.copyProjectMenu')}
                            aria-haspopup="menu"
                            aria-expanded={projectCopyOpen}
                          >
                            {copiedFlashKey === `project:${p.hash}` ? <CheckIcon /> : <CopyGlyph />}
                          </button>
                        )}

                        {/* 在当前项目发起新会话 */}
                        {projectLayout.visible.includes('new') && (
                          <button
                            type="button"
                            class="project-group-action-btn"
                            onClick={() => {
                              exitSelectMode();
                              onNew(stripExtendedPathPrefix(p.working_dir || ''), p.hash);
                            }}
                            title={t('sidebar.newChat')}
                            aria-label={t('sidebar.newChat')}
                          >
                            <PlusIcon size={16} />
                          </button>
                        )}
                      </div>
                    )}

                    <button
                      type="button"
                      class={'project-group-kebab' + (projectMenuOpen ? ' active' : '')}
                      onClick={(e) => openProjectMenu(e as unknown as MouseEvent, p, projectLayout.overflow)}
                      title={t('sidebar.itemMenu')}
                      aria-label={t('sidebar.itemMenu')}
                      aria-haspopup="menu"
                      aria-expanded={projectMenuOpen}
                    >
                      <KebabIcon />
                    </button>
                  </div>
                  {isExpanded && (() => {
                    const ownedSessions = displayList;
                    const cap = expandedRenderCap[p.hash] ?? SIDEBAR_EXPAND_STEP;
                    const hasMoreWindow = isShowAll && ownedSessions.length > cap;
                    const windowedSessions = hasMoreWindow ? ownedSessions.slice(0, cap) : ownedSessions;
                    return (
                      <div class="project-sessions-list">
                        {/* 有定时任务会话才出现聚合折叠菜单，没有则完全隐藏 */}
                        {scheduledSessions.length > 0 && (
                          <div class="schedule-subgroup">
                            <div
                              role="button"
                              tabIndex={0}
                              class="schedule-subgroup-header"
                              onClick={toggleScheduleGroup}
                              onKeyDown={(e) => {
                                if (e.key === 'Enter' || e.key === ' ') {
                                  e.preventDefault();
                                  toggleScheduleGroup();
                                }
                              }}
                              aria-expanded={isScheduleExpanded}
                            >
                              <span class="schedule-subgroup-icon"><ClockIcon /></span>
                              <span class="schedule-subgroup-title">{t('schedules.sidebarSubgroup')}</span>
                              <span class="schedule-subgroup-count">{scheduledSessions.length}</span>
                              {schedRunning ? (
                                <span
                                  class="session-item-running"
                                  title={t('schedules.running')}
                                  aria-label={t('schedules.running')}
                                />
                              ) : schedCompleted ? (
                                <span
                                  class="session-item-completed schedule-subgroup-completed"
                                  title={t('schedules.completed')}
                                  aria-label={t('schedules.completed')}
                                >
                                  <CompletedCheckIcon />
                                </span>
                              ) : null}
                              <span class="schedule-subgroup-caret">
                                {isScheduleExpanded ? '▾' : '▸'}
                              </span>
                            </div>
                            {isScheduleExpanded && (
                              <div class="schedule-subgroup-items">
                                {scheduledSessions.map((s) =>
                                  renderItem(s, true, `project:${p.hash}:schedule`, scheduledSessions),
                                )}
                              </div>
                            )}
                          </div>
                        )}
                        {windowedSessions.map((s) =>
                          renderItem(s, true, `project:${p.hash}:normal`, normalSessions),
                        )}
                        {hasMoreWindow && (
                          <button
                            type="button"
                            class="project-show-more-btn"
                            onClick={() => showMoreWindow(p.hash)}
                          >
                            <span>{t('sidebar.showMore')}</span>
                          </button>
                        )}
                        {folded.canToggle && (
                          <button
                            type="button"
                            class={'project-show-more-btn' + (isShowAll ? ' is-expanded' : '')}
                            onClick={() => toggleShowAll(p.hash)}
                          >
                            <span>{isShowAll ? t('sidebar.showLess') : t('sidebar.showMore')}</span>
                          </button>
                        )}
                        {ownedAll.length === 0 && (
                          <div class="session-empty" style={{ padding: '6px 12px', fontSize: '11.5px' }}>
                            {t('sidebar.empty')}
                          </div>
                        )}
                      </div>
                    );
                  })()}
                </div>
              );
            })}

            {recentsList.length > 0 && (
              <div class="sidebar-recents-section">
                <div class="sidebar-section-header">
                  <span class="sidebar-section-title">{t('sidebar.recents')}</span>
                </div>
                <div class="project-sessions-list" style={{ paddingLeft: 0 }}>
                  {uniqueSessionsById(recentsList.slice(0, 10)).map((s) =>
                    renderItem(s, false, 'recents', recentsList),
                  )}
                </div>
              </div>
            )}
          </>
        )}
      </div>
    </>
  )}

      <div class="sidebar-bottom">
        {githubLogo !== false && (
          <a
            class="sidebar-bottom-github-btn"
            href="https://github.com/jeikl/JeikCode"
            target="_blank"
            rel="noopener noreferrer"
            title="GitHub: JeikCode"
            aria-label="GitHub Repository"
          >
            <GithubLogo variant="badge" />
          </a>
        )}
        <span class="sidebar-bottom-spacer" />
        <button
          type="button"
          class="sidebar-icon-btn sidebar-settings-btn"
          onMouseEnter={() => {
            void getConfig().catch(() => {});
            void getDesktopSettings().catch(() => {});
          }}
          onClick={() => {
            onCloseDrawer?.();
            onOpenSettings('system');
          }}
          title={t('settings.systemSettings')}
          aria-label={t('settings.systemSettings')}
        >
          <SettingsGlyph />
        </button>
      </div>
      {renderSkillsMenu()}
      {renderMcpMenu()}
      {renderCapContextMenu()}
      {capPendingDelete && createPortal(
        <ConfirmDialog
          title={t('cap.menuDelete')}
          body={
            capPendingDelete.kind === 'skill'
              ? capPendingDelete.items.length === 1
                ? t('cap.deleteSkillConfirm', { name: capPendingDelete.items[0]!.name })
                : t('cap.deleteSkillBatchConfirm', { count: capPendingDelete.items.length })
              : capPendingDelete.items.length === 1
                ? t('cap.deleteMcpConfirm', { name: capPendingDelete.items[0]!.name })
                : t('cap.deleteMcpBatchConfirm', { count: capPendingDelete.items.length })
          }
          confirmLabel={t('cap.menuDelete')}
          cancelLabel={t('common.cancel')}
          danger={true}
          onConfirm={() => void confirmBatchDeleteCapabilities()}
          onClose={() => setCapPendingDelete(null)}
        />,
        document.body,
      )}

      {/* Session search dialog (centered modal: all projects -> scheduled subgroup & sessions + penetrating search) */}
      {searchOpen && createPortal(
        <div class="modal-overlay" {...searchBackdropDismiss}>
          <div class="modal-card search-modal-card" role="dialog" aria-modal="true" aria-label={t('sidebar.search')}>
            <div class="search-input-row">
              <SearchIcon />
              <input
                ref={searchInputRef}
                class="search-input"
                dir="auto"
                type="text"
                placeholder={t('sidebar.searchAllPlaceholder')}
                value={searchQuery}
                onInput={(e) => setSearchQuery((e.target as HTMLInputElement).value)}
                autofocus
              />
              {searchQuery && (
                <button
                  type="button"
                  class="search-clear-btn"
                  onClick={() => {
                    setSearchQuery('');
                    searchInputRef.current?.focus();
                  }}
                  title={t('common.cancel')}
                  aria-label={t('common.cancel')}
                >
                  ×
                </button>
              )}
              {(() => {
                const filterState: SearchFilterState = {
                  status: searchStatusFilter,
                  timeField: searchTimeField,
                  startText: searchStartText,
                  endText: searchEndText,
                };
                const filterCount = countActiveSearchFilters(filterState);
                return (
                  <button
                    type="button"
                    class={
                      'search-filter-toggle-btn' +
                      (searchFilterOpen ? ' is-open' : '') +
                      (filterCount > 0 ? ' has-active' : '')
                    }
                    onClick={() => {
                      setSearchFilterOpen((prev) => {
                        if (prev) setOpenDatePickerEdge(null);
                        return !prev;
                      });
                    }}
                    title={t('sidebar.searchFilterToggle')}
                    aria-label={t('sidebar.searchFilterToggle')}
                    aria-expanded={searchFilterOpen}
                  >
                    <FilterIcon />
                    {filterCount > 0 && <span class="search-filter-badge">{filterCount}</span>}
                  </button>
                );
              })()}
              <button
                type="button"
                class="ghost-btn modal-close"
                onClick={() => setSearchOpen(false)}
                title={t('preview.close')}
                aria-label={t('preview.close')}
              >
                ×
              </button>
            </div>
            {searchFilterOpen && (
              <div class="search-filter-panel">
                <div class="search-filter-controls-row">
                  <div class="search-filter-group">
                    <span class="search-filter-label">{t('sidebar.searchFilterStatus')}</span>
                    <div class="search-filter-pills" role="group" aria-label={t('sidebar.searchFilterStatus')}>
                      <button
                        type="button"
                        class={'search-filter-pill' + (searchStatusFilter === 'all' ? ' is-selected' : '')}
                        onClick={() => setSearchStatusFilter('all')}
                      >
                        {t('sidebar.searchFilterStatusAll')}
                      </button>
                      <button
                        type="button"
                        class={'search-filter-pill' + (searchStatusFilter === 'running' ? ' is-selected' : '')}
                        onClick={() => setSearchStatusFilter('running')}
                      >
                        {t('sidebar.searchFilterStatusRunning')}
                      </button>
                      <button
                        type="button"
                        class={'search-filter-pill' + (searchStatusFilter === 'idle' ? ' is-selected' : '')}
                        onClick={() => setSearchStatusFilter('idle')}
                      >
                        {t('sidebar.searchFilterStatusIdle')}
                      </button>
                    </div>
                  </div>

                  <div class="search-filter-group">
                    <span class="search-filter-label">{t('sidebar.searchFilterTimeField')}</span>
                    <div class="search-filter-pills" role="group" aria-label={t('sidebar.searchFilterTimeField')}>
                      <button
                        type="button"
                        class={'search-filter-pill' + (searchTimeField === 'first_request' ? ' is-selected' : '')}
                        onClick={() => setSearchTimeField('first_request')}
                      >
                        {t('sidebar.searchFilterTimeFirstRequest')}
                      </button>
                      <button
                        type="button"
                        class={'search-filter-pill' + (searchTimeField === 'last_active' ? ' is-selected' : '')}
                        onClick={() => setSearchTimeField('last_active')}
                      >
                        {t('sidebar.searchFilterTimeLastActive')}
                      </button>
                    </div>
                  </div>

                  {hasActiveSearchFilters({
                    status: searchStatusFilter,
                    timeField: searchTimeField,
                    startText: searchStartText,
                    endText: searchEndText,
                  }) && (
                    <button
                      type="button"
                      class="search-filter-reset-btn"
                      onClick={() => {
                        setSearchStatusFilter('all');
                        setSearchStartText('');
                        setSearchEndText('');
                        setOpenDatePickerEdge(null);
                      }}
                    >
                      {t('sidebar.searchFilterReset')}
                    </button>
                  )}
                </div>

                <div class="search-filter-range-row">
                  <span class="search-filter-label">{t('sidebar.searchFilterTimeRange')}</span>
                  <div class="search-filter-range-inputs">
                    <DateTimePickerField
                      value={searchStartText}
                      edge="start"
                      placeholder={t('sidebar.searchFilterStartPlaceholder')}
                      ariaLabel={t('sidebar.searchFilterStartPlaceholder')}
                      open={openDatePickerEdge === 'start'}
                      onOpenChange={(next) => setOpenDatePickerEdge(next ? 'start' : null)}
                      onChange={setSearchStartText}
                      t={t}
                    />
                    <span class="search-filter-range-sep" aria-hidden="true">—</span>
                    <DateTimePickerField
                      value={searchEndText}
                      edge="end"
                      placeholder={t('sidebar.searchFilterEndPlaceholder')}
                      ariaLabel={t('sidebar.searchFilterEndPlaceholder')}
                      open={openDatePickerEdge === 'end'}
                      onOpenChange={(next) => setOpenDatePickerEdge(next ? 'end' : null)}
                      onChange={setSearchEndText}
                      t={t}
                    />
                  </div>
                </div>
              </div>
            )}
            <div class="search-results">
              {(() => {
                const q = searchQuery.trim();
                const qLower = q.toLowerCase();
                const isScheduled = (s: SessionMetaWithProject) =>
                  Boolean(s.is_scheduled || s.origin === 'scheduled');
                const isNonEmptyModalSession = (s: SessionMetaWithProject) => {
                  if (allOptimistic.some((opt) => opt.id === s.id)) return true;
                  if (s.id === activeSessionId) return true;
                  if (activeSet.has(s.id)) return true;
                  return (s.message_count ?? 0) > 0;
                };
                const partBadgeLabel = (hit: SearchContentMatch): string => {
                  const tn = hit.tool_name ? ` · ${hit.tool_name}` : '';
                  switch (hit.part_kind) {
                    case 'user':
                      return t('sidebar.searchPartUser');
                    case 'text':
                      return t('sidebar.searchPartText');
                    case 'reasoning':
                      return t('sidebar.searchPartReasoning');
                    case 'tool_name':
                      return `${t('sidebar.searchPartTool')}${tn}`;
                    case 'tool_args':
                      return `${t('sidebar.searchPartToolArgs')}${tn}`;
                    case 'tool_output':
                      return `${t('sidebar.searchPartToolOutput')}${tn}`;
                    case 'tool_subtask':
                      return `${t('sidebar.searchPartSubtask')}${tn}`;
                    case 'notice':
                      return t('sidebar.searchPartNotice');
                  }
                };
                const renderHitSnippet = (snippet: string, start: number, len: number) => {
                  if (start < 0 || len <= 0 || start + len > snippet.length) {
                    return <span>{snippet}</span>;
                  }
                  return (
                    <>
                      <span>{snippet.slice(0, start)}</span>
                      <mark class="msg-search-highlight">{snippet.slice(start, start + len)}</mark>
                      <span>{snippet.slice(start + len)}</span>
                    </>
                  );
                };

                // 合并所有项目清单（包括隐藏项目与仅在会话中出现过的项目），确保在“全部项目”下浏览与检索。
                const projectByHash = new Map<string, ProjectInfo>();
                for (const p of modalAllProjects) projectByHash.set(p.hash, p);
                for (const p of allProjects) if (!projectByHash.has(p.hash)) projectByHash.set(p.hash, p);

                const openSessionFromSearch = (
                  s: SessionSearchHit,
                  jumpHit?: SearchContentMatch,
                ) => {
                  const hasContentHits = (s.match_count ?? 0) > 0 || (s.matches?.length ?? 0) > 0;
                  const targetHit = jumpHit ?? s.matches?.[0];
                  onSelect(
                    s,
                    q
                      ? {
                          sessionId: s.id,
                          query: q,
                          openCtrlF: Boolean(jumpHit || hasContentHits),
                          messageId: targetHit?.message_id,
                          messageIndex: targetHit?.message_index,
                          partKind: targetHit?.part_kind,
                        }
                      : undefined,
                  );
                  setSearchOpen(false);
                };

                const renderSearchSessionCard = (s: SessionSearchHit, indented: boolean) => {
                  const label = s.name || s.id.slice(0, 8);
                  const running = activeSet.has(s.id);
                  const justCompleted = !running && completedSet.has(s.id);
                  const isPinned = !s.id.startsWith('optimistic-') && Boolean(pinnedSessionsMap[s.id]);
                  const matches = s.matches ?? [];
                  const matchCount = s.match_count ?? matches.length;
                  const hitsExpanded = expandedSearchHitSessions.has(s.id);
                  const visibleMatches = hitsExpanded ? matches : matches.slice(0, 3);
                  const hiddenHitsCount = Math.max(0, matches.length - visibleMatches.length);
                  const totalOmitted = Math.max(hiddenHitsCount, matchCount - visibleMatches.length);

                  return (
                    <div key={s.id} class={'search-session-entry' + (indented ? ' is-indented' : '')}>
                      <button
                        type="button"
                        class={'search-result-item' + (s.id === activeSessionId ? ' active' : '')}
                        onClick={() => openSessionFromSearch(s)}
                      >
                        <span class="search-result-icon" aria-hidden="true">
                          <ChatBubbleIcon />
                        </span>
                        {isPinned && (
                          <span class="sidebar-pin-badge" title={t('sidebar.pinnedBadge')}>
                            <PinIcon filled size={11} />
                          </span>
                        )}
                        <span class="search-result-name" dir="auto">
                          {q ? highlightText(label, q) : label}
                        </span>
                        {q && s.title_match && (
                          <span class="search-hit-badge is-title">{t('sidebar.searchMatchTitle')}</span>
                        )}
                        {q && matchCount > 0 && (
                          <span class="search-hit-badge">
                            {t('sidebar.searchMatchCount', { n: matchCount })}
                          </span>
                        )}
                        {running ? (
                          <span class="session-item-running" title={t('sidebar.running')} />
                        ) : justCompleted ? (
                          <span class="session-item-completed" title={t('sidebar.completed')}>
                            <CompletedCheckIcon />
                          </span>
                        ) : null}
                        {(() => {
                          const rowTsMs = getSessionFilterTimestampMs(s, searchTimeField);
                          const exactTs = rowTsMs ? formatDateTimeParts(new Date(rowTsMs)) : '';
                          const showExactTime =
                            Boolean(searchStartText.trim() || searchEndText.trim()) ||
                            (searchFilterOpen && searchTimeField === 'first_request');
                          return (
                            <span class="search-result-time" title={exactTs}>
                              {showExactTime && exactTs ? exactTs : formatTime(rowTsMs, t)}
                            </span>
                          );
                        })()}
                      </button>

                      {q && visibleMatches.length > 0 && (
                        <div class="search-hit-matches">
                          {visibleMatches.map((hit, idx) => (
                            <button
                              key={`${s.id}:hit:${hit.message_index}:${hit.part_kind}:${idx}`}
                              type="button"
                              class="search-hit-row"
                              onClick={() => openSessionFromSearch(s, hit)}
                            >
                              <span class={'search-hit-part-badge kind-' + hit.part_kind}>
                                {partBadgeLabel(hit)}
                              </span>
                              <span class="search-hit-snippet" dir="auto">
                                {renderHitSnippet(hit.snippet, hit.match_start, hit.match_len)}
                              </span>
                            </button>
                          ))}
                          {matches.length > 3 && (
                            <button
                              type="button"
                              class="search-hit-more-btn"
                              onClick={() => {
                                setExpandedSearchHitSessions((prev) => {
                                  const next = new Set(prev);
                                  if (next.has(s.id)) next.delete(s.id);
                                  else next.add(s.id);
                                  return next;
                                });
                              }}
                            >
                              {hitsExpanded
                                ? t('sidebar.showLess')
                                : t('sidebar.searchShowMoreHits', { n: totalOmitted })}
                            </button>
                          )}
                        </div>
                      )}
                    </div>
                  );
                };

                const renderProjectHierarchy = (
                  groupKey: string,
                  title: string,
                  dir: string,
                  isHiddenProj: boolean,
                  isPinnedProj: boolean,
                  list: SessionSearchHit[],
                  isRecentFallback = false,
                ) => {
                  const collapsedProj = searchCollapsedProjects.has(groupKey);
                  const schedList = sortSessions(list.filter(isScheduled));
                  const normalList = sortSessions(list.filter((s) => !isScheduled(s)));
                  const schedCollapsed = searchCollapsedSchedules.has(groupKey);
                  const schedRunning = schedList.some((s) => activeSet.has(s.id));
                  const schedCompleted = !schedRunning && schedList.some((s) => completedSet.has(s.id));
                  const totalContentHits = list.reduce((sum, s) => sum + (s.match_count ?? 0), 0);

                  return (
                    <div key={groupKey} class="search-project-group">
                      <button
                        type="button"
                        class="search-project-header"
                        aria-expanded={!collapsedProj}
                        onClick={() => {
                          setSearchCollapsedProjects((prev) => {
                            const next = new Set(prev);
                            if (next.has(groupKey)) next.delete(groupKey);
                            else next.add(groupKey);
                            return next;
                          });
                        }}
                      >
                        <span class="search-project-caret" aria-hidden="true">
                          {collapsedProj ? '▸' : '▾'}
                        </span>
                        <span class="project-group-icon" aria-hidden="true">
                          {isRecentFallback
                            ? <ChatBubbleIcon />
                            : collapsedProj ? <FolderIcon /> : <ProjectFolderOpenIcon />}
                        </span>
                        {isPinnedProj && (
                          <span class="sidebar-pin-badge" title={t('sidebar.pinnedBadge')}>
                            <PinIcon filled size={11} />
                          </span>
                        )}
                        <span class="search-project-name" dir="auto">
                          {q ? highlightText(title, q) : title}
                        </span>
                        {dir && (
                          <span class="search-result-dir" title={dir}>
                            {shortDir(dir)}
                          </span>
                        )}
                        {isHiddenProj && (
                          <span class="search-project-hidden-pill">
                            {t('sidebar.searchHiddenProject')}
                          </span>
                        )}
                        <span class="search-project-count">
                          {list.length}
                          {q && totalContentHits > 0 ? ` · ${totalContentHits}` : ''}
                        </span>
                      </button>

                      {!collapsedProj && (
                        <div class="search-project-sessions">
                          {schedList.length > 0 && (
                            <div class="schedule-subgroup search-schedule-subgroup">
                              <div
                                role="button"
                                tabIndex={0}
                                class="schedule-subgroup-header"
                                aria-expanded={!schedCollapsed}
                                onClick={() => {
                                  setSearchCollapsedSchedules((prev) => {
                                    const next = new Set(prev);
                                    if (next.has(groupKey)) next.delete(groupKey);
                                    else next.add(groupKey);
                                    return next;
                                  });
                                }}
                                onKeyDown={(e) => {
                                  if (e.key === 'Enter' || e.key === ' ') {
                                    e.preventDefault();
                                    setSearchCollapsedSchedules((prev) => {
                                      const next = new Set(prev);
                                      if (next.has(groupKey)) next.delete(groupKey);
                                      else next.add(groupKey);
                                      return next;
                                    });
                                  }
                                }}
                              >
                                <span class="schedule-subgroup-icon"><ClockIcon /></span>
                                <span class="schedule-subgroup-title">{t('schedules.sidebarSubgroup')}</span>
                                <span class="schedule-subgroup-count">{schedList.length}</span>
                                {schedRunning ? (
                                  <span class="session-item-running" title={t('schedules.running')} />
                                ) : schedCompleted ? (
                                  <span class="session-item-completed schedule-subgroup-completed" title={t('schedules.completed')}>
                                    <CompletedCheckIcon />
                                  </span>
                                ) : null}
                                <span class="schedule-subgroup-caret">
                                  {schedCollapsed ? '▸' : '▾'}
                                </span>
                              </div>
                              {!schedCollapsed && (
                                <div class="schedule-subgroup-items">
                                  {schedList.map((s) => renderSearchSessionCard(s, true))}
                                </div>
                              )}
                            </div>
                          )}
                          {normalList.map((s) => renderSearchSessionCard(s, true))}
                        </div>
                      )}
                    </div>
                  );
                };

                const activeFilterState: SearchFilterState = {
                  status: searchStatusFilter,
                  timeField: searchTimeField,
                  startText: searchStartText,
                  endText: searchEndText,
                };
                const activeFilterCount = countActiveSearchFilters(activeFilterState);
                const hasFilters = activeFilterCount > 0;

                if (q) {
                  // 合并服务端穿透命中与本地尚未落盘的乐观会话，并统一按筛选条件过滤
                  const optimisticHits: SessionSearchHit[] = allOptimistic
                    .filter((opt) => (opt.name || '').toLowerCase().includes(qLower) || opt.id.toLowerCase().includes(qLower))
                    .map((opt) => ({ ...opt, title_match: true, match_count: 0, matches: [] }));
                  const combined = uniqueSessionsById([...searchResults, ...optimisticHits]).filter((s) =>
                    matchesSearchFilters(s, activeFilterState, activeSet),
                  );

                  if (searchBusy && combined.length === 0) {
                    return <div class="search-empty">{t('sidebar.searching')}</div>;
                  }
                  if (combined.length === 0) {
                    return <div class="search-empty">{t('sidebar.noMatch')}</div>;
                  }

                  const hitsByProj = new Map<string, SessionSearchHit[]>();
                  const ungrouped: SessionSearchHit[] = [];
                  for (const hit of combined) {
                    const hash = hit.project_hash;
                    if (hash) {
                      if (!projectByHash.has(hash)) {
                        const cleanDir = stripExtendedPathPrefix(hit.working_dir || '');
                        projectByHash.set(hash, {
                          hash,
                          name: shortDir(cleanDir) || hash.slice(0, 8),
                          working_dir: cleanDir,
                          session_count: 0,
                          created_at: hit.created_at || 0,
                          last_updated: hit.updated_at || hit.created_at || 0,
                        });
                      }
                      const arr = hitsByProj.get(hash) ?? [];
                      arr.push(hit);
                      hitsByProj.set(hash, arr);
                    } else {
                      ungrouped.push(hit);
                    }
                  }

                  const hitProjects = sortProjectsWithPins(
                    Array.from(hitsByProj.keys()).map((h) => projectByHash.get(h)!),
                    pinnedProjectsMap,
                    projectIsRunning,
                    projectActivity,
                  );
                  const totalHits = combined.reduce((sum, s) => sum + (s.match_count ?? 0), 0);

                  return (
                    <>
                      <div class="search-summary-bar">
                        <span>
                          {t('sidebar.searchSummaryHits', {
                            projects: hitProjects.length + (ungrouped.length > 0 ? 1 : 0),
                            sessions: combined.length,
                            hits: totalHits,
                          })}
                        </span>
                        {hasFilters && (
                          <span class="search-summary-filter-pill">
                            {t('sidebar.searchFilterSummaryActive', { n: activeFilterCount })}
                          </span>
                        )}
                        {searchBusy && <span class="search-summary-busy">{t('sidebar.searching')}</span>}
                      </div>
                      {hitProjects.map((p) =>
                        renderProjectHierarchy(
                          p.hash,
                          p.name || shortDir(p.working_dir),
                          stripExtendedPathPrefix(p.working_dir || ''),
                          hiddenProjectHashes.has(p.hash),
                          Boolean(pinnedProjectsMap[p.hash]),
                          hitsByProj.get(p.hash) ?? [],
                        ),
                      )}
                      {ungrouped.length > 0 &&
                        renderProjectHierarchy(
                          '__recents__',
                          t('sidebar.recents'),
                          '',
                          false,
                          false,
                          ungrouped,
                          true,
                        )}
                    </>
                  );
                }

                // 空搜索词：按“全部项目 -> 项目 / 定时任务 / 会话”层级完整展示（叠加后端/本地筛选与初次请求时间戳）
                const firstRequestById = new Map<string, number>();
                for (const sr of searchResults) {
                  if (typeof sr.first_request_at === 'number' && sr.first_request_at > 0) {
                    firstRequestById.set(sr.id, sr.first_request_at);
                  }
                }
                const enrichSessionMeta = (s: SessionMetaWithProject): SessionSearchHit => {
                  const enrichedTs = firstRequestById.get(s.id);
                  if (enrichedTs && enrichedTs > 0) {
                    return { ...s, first_request_at: enrichedTs };
                  }
                  return s;
                };

                const useServerFilteredEmptyQuery = hasFilters && searchServerSynced;
                const serverFilteredHits = useServerFilteredEmptyQuery
                  ? uniqueSessionsById([
                      ...searchResults,
                      ...allOptimistic.map((opt) => ({ ...opt })),
                    ]).filter((s) => matchesSearchFilters(s, activeFilterState, activeSet))
                  : [];

                const orderedModalProjects = sortProjectsWithPins(
                  Array.from(projectByHash.values()),
                  pinnedProjectsMap,
                  projectIsRunning,
                  projectActivity,
                );
                const knownModalHashes = new Set(orderedModalProjects.map((p) => p.hash));
                const projectGroups: Array<{ project: ProjectInfo; items: SessionSearchHit[] }> = [];
                if (useServerFilteredEmptyQuery) {
                  const hitsByProj = new Map<string, SessionSearchHit[]>();
                  for (const hit of serverFilteredHits) {
                    if (hit.project_hash) {
                      if (!projectByHash.has(hit.project_hash)) {
                        const cleanDir = stripExtendedPathPrefix(hit.working_dir || '');
                        projectByHash.set(hit.project_hash, {
                          hash: hit.project_hash,
                          name: shortDir(cleanDir) || hit.project_hash.slice(0, 8),
                          working_dir: cleanDir,
                          session_count: 0,
                          created_at: hit.created_at || 0,
                          last_updated: hit.updated_at || hit.created_at || 0,
                        });
                      }
                      const arr = hitsByProj.get(hit.project_hash) ?? [];
                      arr.push(hit);
                      hitsByProj.set(hit.project_hash, arr);
                    }
                  }
                  const filteredOrderedProjects = sortProjectsWithPins(
                    Array.from(hitsByProj.keys()).map((h) => projectByHash.get(h)!),
                    pinnedProjectsMap,
                    projectIsRunning,
                    projectActivity,
                  );
                  for (const p of filteredOrderedProjects) {
                    const items = hitsByProj.get(p.hash) ?? [];
                    if (items.length > 0) {
                      projectGroups.push({ project: p, items });
                    }
                  }
                } else {
                  for (const p of orderedModalProjects) {
                    const bucket = modalProjectSessions[p.hash] ?? projectSessionsMap[p.hash] ?? [];
                    const globalRows = sessions.filter((s) => s.project_hash === p.hash);
                    const projectOpts = allOptimistic.filter(
                      (opt) =>
                        opt.project_hash === p.hash ||
                        (opt.working_dir && p.working_dir && sameProjectDir(opt.working_dir, p.working_dir)),
                    );
                    const items = uniqueSessionsById(
                      mergeOptimisticSessions(projectOpts, mergeProjectSessions(bucket, globalRows))
                        .map(enrichSessionMeta)
                        .filter(isNonEmptyModalSession)
                        .filter((s) => matchesSearchFilters(s, activeFilterState, activeSet)),
                    );
                    if (items.length > 0 || (!hasFilters && !hiddenProjectHashes.has(p.hash))) {
                      projectGroups.push({ project: p, items });
                    }
                  }
                }
                const orphanSessions = useServerFilteredEmptyQuery
                  ? serverFilteredHits.filter((s) => !s.project_hash)
                  : uniqueSessionsById(
                      merged
                        .filter((s) => (!s.project_hash || !knownModalHashes.has(s.project_hash)) && isNonEmptyModalSession(s))
                        .map(enrichSessionMeta)
                        .filter((s) => matchesSearchFilters(s, activeFilterState, activeSet)),
                    );
                const totalSessions =
                  projectGroups.reduce((sum, g) => sum + g.items.length, 0) + orphanSessions.length;

                if ((modalCatalogLoading || (hasFilters && searchBusy)) && totalSessions === 0 && projectGroups.length === 0) {
                  return <div class="search-empty">{t('sidebar.loading')}</div>;
                }
                if (projectGroups.length === 0 && orphanSessions.length === 0) {
                  return <div class="search-empty">{hasFilters ? t('sidebar.noMatch') : t('sidebar.noRecords')}</div>;
                }

                return (
                  <>
                    <div class="search-summary-bar">
                      <span>
                        {t('sidebar.searchSummaryAll', {
                          projects: projectGroups.length + (orphanSessions.length > 0 ? 1 : 0),
                          sessions: totalSessions,
                        })}
                      </span>
                      {hasFilters && (
                        <span class="search-summary-filter-pill">
                          {t('sidebar.searchFilterSummaryActive', { n: activeFilterCount })}
                        </span>
                      )}
                      {(modalCatalogLoading || searchBusy) && <span class="search-summary-busy">{t('sidebar.loading')}</span>}
                    </div>
                    {projectGroups.map(({ project: p, items }) =>
                      renderProjectHierarchy(
                        p.hash,
                        p.name || shortDir(p.working_dir),
                        stripExtendedPathPrefix(p.working_dir || ''),
                        hiddenProjectHashes.has(p.hash),
                        Boolean(pinnedProjectsMap[p.hash]),
                        items,
                      ),
                    )}
                    {orphanSessions.length > 0 &&
                      renderProjectHierarchy(
                        '__recents__',
                        t('sidebar.recents'),
                        '',
                        false,
                        false,
                        orphanSessions,
                        true,
                      )}
                  </>
                );
              })()}
            </div>
          </div>
        </div>,
        document.body,
      )}

      {/* Per-session actions menu. Fixed + portaled to <body> so neither the
          scroll container nor the mobile drawer's transform/overflow clips it.
          Right-click menus use the same rows, positioned at the (zoom-normalized)
          cursor point by menuPointFromEvent. */}
      {menuFor && menuPrimary && menuPos && createPortal(
        <div
          class={'item-menu' + (menuPos.kind === 'point' ? ' session-context-menu' : '')}
          ref={itemMenuRef}
          style={
            menuPos.kind === 'point'
              ? { top: `${menuPos.top}px`, left: `${menuPos.left}px` }
              : {
                  top: menuPos.top != null ? `${menuPos.top}px` : undefined,
                  bottom: menuPos.bottom != null ? `${menuPos.bottom}px` : undefined,
                  left: `${menuPos.left}px`,
                }
          }
          onContextMenu={(e) => e.preventDefault()}
        >
          {(menuOpenedFrom === 'context' || menuOverflow.includes('copy')) &&
            renderSessionCopyRows(menuPrimary, () => setMenuFor(null))}
          {!menuPrimary.id.startsWith('optimistic-') &&
            (menuOpenedFrom === 'context' || menuOverflow.includes('fork')) && (
            <button
              class="item-menu-row"
              onClick={() => {
                const targetSession = menuPrimary;
                const rowKebab = sessionListBodyRef.current?.querySelector(
                  `[data-session-id="${targetSession.id}"] .session-item-kebab`,
                ) as HTMLElement | null;
                const anchor = rowKebab ?? menuAnchorRef.current;
                setMenuFor(null);
                if (isMobile && window.innerWidth <= 720) onCloseDrawer?.();
                setForkTarget({ session: targetSession, anchorEl: anchor });
              }}
            >
              <ForkIcon />
              <span>{t('sidebar.forkSession')}</span>
            </button>
          )}
          {!menuPrimary.id.startsWith('optimistic-') && (
            <button
              class="item-menu-row"
              onClick={() => {
                const targetSession = menuPrimary;
                setMenuFor(null);
                void handleToggleSessionPin(targetSession);
              }}
            >
              <PinIcon filled={Boolean(pinnedSessionsMap[menuPrimary.id])} size={15} />
              <span>{t(pinnedSessionsMap[menuPrimary.id] ? 'sidebar.unpinSession' : 'sidebar.pinSession')}</span>
            </button>
          )}
          <button
            class="item-menu-row"
            onClick={() => {
              setRenameTarget(menuPrimary);
              setMenuFor(null);
            }}
          >
            <PencilIcon />
            <span>{t('sidebar.rename')}</span>
          </button>
          <button
            class="item-menu-row"
            onClick={() => handleExportMarkdown(menuPrimary)}
          >
            <DownloadIcon />
            <span>{t('sidebar.exportMarkdown')}</span>
          </button>
          <button
            class="item-menu-row danger"
            onClick={() => {
              // 右键落在已选中的行上时 menuTargets 是整批选中项；
              // 三点按钮永远是单行。删除仍走 DeleteDialog 的确认流程。
              setDeleteTargets(menuTargets.length > 0 ? menuTargets : [menuPrimary]);
              setMenuFor(null);
            }}
          >
            <TrashIcon />
            <span>
              {menuTargets.length > 1
                ? t('sidebar.deleteSelectedCount', { n: menuTargets.length })
                : t('sidebar.delete')}
            </span>
          </button>
        </div>,
        document.body,
      )}

      {/* Project copy menu: Copy Project Name / Copy Project Path */}
      {projectCopyMenu && createPortal(
        <div
          class="item-menu project-copy-menu"
          ref={projectCopyMenuRef}
          role="menu"
          style={{
            top: projectCopyMenu.pos.top != null ? `${projectCopyMenu.pos.top}px` : undefined,
            bottom: projectCopyMenu.pos.bottom != null ? `${projectCopyMenu.pos.bottom}px` : undefined,
            left: `${projectCopyMenu.pos.left}px`,
          }}
          onContextMenu={(e) => e.preventDefault()}
        >
          <button
            type="button"
            class="item-menu-row"
            role="menuitem"
            onClick={() => {
              const p = projectCopyMenu.project;
              const name = p.name || shortDir(p.working_dir);
              setProjectCopyMenu(null);
              void handleCopyText(name, `project:${p.hash}`, 'sidebar.copiedName');
            }}
          >
            <CopyGlyph size={15} />
            <span>{t('sidebar.copyProjectName')}</span>
          </button>
          <button
            type="button"
            class="item-menu-row"
            role="menuitem"
            onClick={() => {
              const p = projectCopyMenu.project;
              const dir = stripExtendedPathPrefix(p.working_dir || '');
              setProjectCopyMenu(null);
              void handleCopyText(dir, `project:${p.hash}`, 'sidebar.copiedPath');
            }}
          >
            <FolderOpenIcon />
            <span>{t('sidebar.copyProjectPath')}</span>
          </button>
        </div>,
        document.body,
      )}

      {/* Session copy menu: Copy Session Name / Copy Session ID / Copy Session Path */}
      {sessionCopyMenu && createPortal(
        <div
          class="item-menu project-copy-menu session-copy-menu"
          ref={sessionCopyMenuRef}
          role="menu"
          style={{
            top: sessionCopyMenu.pos.top != null ? `${sessionCopyMenu.pos.top}px` : undefined,
            bottom: sessionCopyMenu.pos.bottom != null ? `${sessionCopyMenu.pos.bottom}px` : undefined,
            left: `${sessionCopyMenu.pos.left}px`,
          }}
          onContextMenu={(e) => e.preventDefault()}
        >
          {renderSessionCopyRows(sessionCopyMenu.session, () => setSessionCopyMenu(null))}
        </div>,
        document.body,
      )}

      {/* Project three-dot menu: Pin + GitHub review + any overflowed row actions */}
      {projectMenu && createPortal(
        <div
          class="item-menu project-kebab-menu"
          ref={projectMenuRef}
          role="menu"
          style={{
            top: projectMenu.pos.top != null ? `${projectMenu.pos.top}px` : undefined,
            bottom: projectMenu.pos.bottom != null ? `${projectMenu.pos.bottom}px` : undefined,
            left: `${projectMenu.pos.left}px`,
          }}
          onContextMenu={(e) => e.preventDefault()}
        >
          <button
            type="button"
            class="item-menu-row"
            role="menuitem"
            onClick={() => {
              const p = projectMenu.project;
              setProjectMenu(null);
              void handleToggleProjectPin(p);
            }}
          >
            <PinIcon filled={Boolean(pinnedProjectsMap[projectMenu.project.hash])} size={15} />
            <span>
              {t(pinnedProjectsMap[projectMenu.project.hash] ? 'sidebar.unpinProject' : 'sidebar.pinProject')}
            </span>
          </button>
          {projectMenu.overflow.includes('new') && (
            <button
              type="button"
              class="item-menu-row"
              role="menuitem"
              onClick={() => {
                const p = projectMenu.project;
                setProjectMenu(null);
                exitSelectMode();
                onNew(stripExtendedPathPrefix(p.working_dir || ''), p.hash);
              }}
            >
              <PlusIcon />
              <span>{t('sidebar.newChat')}</span>
            </button>
          )}
          {projectMenu.overflow.includes('explorer') && projectMenu.project.working_dir && (
            <button
              type="button"
              class="item-menu-row"
              role="menuitem"
              onClick={() => {
                const p = projectMenu.project;
                setProjectMenu(null);
                void revealInFileExplorer(stripExtendedPathPrefix(p.working_dir || '')).catch(() => {});
              }}
            >
              <FolderOpenIcon />
              <span>{t('sidebar.revealInExplorer')}</span>
            </button>
          )}
          {projectMenu.overflow.includes('copy') && (
            <>
              <button
                type="button"
                class="item-menu-row"
                role="menuitem"
                onClick={() => {
                  const p = projectMenu.project;
                  const name = p.name || shortDir(p.working_dir);
                  setProjectMenu(null);
                  void handleCopyText(name, `project:${p.hash}`, 'sidebar.copiedName');
                }}
              >
                <CopyGlyph size={15} />
                <span>{t('sidebar.copyProjectName')}</span>
              </button>
              <button
                type="button"
                class="item-menu-row"
                role="menuitem"
                onClick={() => {
                  const p = projectMenu.project;
                  const dir = stripExtendedPathPrefix(p.working_dir || '');
                  setProjectMenu(null);
                  void handleCopyText(dir, `project:${p.hash}`, 'sidebar.copiedPath');
                }}
              >
                <FolderOpenIcon />
                <span>{t('sidebar.copyProjectPath')}</span>
              </button>
            </>
          )}
          <button
            type="button"
            class="item-menu-row"
            role="menuitem"
            onClick={() => {
              const p = projectMenu.project;
              setProjectMenu(null);
              setGitWebhookProject(p);
            }}
          >
            <GithubLogo />
            <span>{t('gitWebhook.btnTitle')}</span>
          </button>
          <button
            type="button"
            class="item-menu-row danger"
            role="menuitem"
            onClick={() => {
              const p = projectMenu.project;
              setProjectMenu(null);
              setRemoveProjectTarget(p);
            }}
          >
            <TrashIcon />
            <span>{t('sidebar.removeProjectFromList')}</span>
          </button>
        </div>,
        document.body,
      )}

      {renameTarget && createPortal(
        <RenameDialog
          session={renameTarget}
          onClose={() => setRenameTarget(null)}
          onDone={(name) => handleRenamed(renameTarget.id, name)}
        />,
        document.body,
      )}
      {forkTarget && (
        <ForkSessionPopover
          anchorEl={forkTarget.anchorEl}
          direction="right"
          projects={allProjects}
          currentCwd={stripExtendedPathPrefix(forkTarget.session.working_dir || cwd || '')}
          defaultTitle={forkTarget.session.name || t('sidebar.newChat')}
          submitting={forkSubmitting}
          onClose={() => {
            if (!forkSubmitting) setForkTarget(null);
          }}
          onSubmit={async (opts) => {
            if (!forkTarget || forkSubmitting) return;
            setForkSubmitting(true);
            try {
              const target = forkTarget.session;
              await executeForkSession({
                sourceProjectHash: target.project_hash,
                sourceSessionId: target.id,
                mode: opts.mode,
                workingDir: stripExtendedPathPrefix(opts.workingDir || target.working_dir || cwd || ''),
                title: opts.title,
                excludeActiveReply: true,
                t,
                onAfterFork: (res) => {
                  setForkTarget(null);
                  if (res.project_hash) {
                    unhideProjectHash(res.project_hash);
                    setExpandedProjects((prev) => {
                      const next = new Set(prev);
                      next.add(res.project_hash);
                      saveExpandedProjects(next);
                      return next;
                    });
                  }
                },
                onSelectSession: (forkedRow) => {
                  onSelect(forkedRow);
                  if (isMobile) onCloseDrawer?.();
                },
              });
            } finally {
              setForkSubmitting(false);
            }
          }}
        />
      )}
      {gitWebhookProject && createPortal(
        <GitWebhookDialog
          project={gitWebhookProject}
          onClose={() => setGitWebhookProject(null)}
        />,
        document.body,
      )}
      {scheduleDialogOpen && createPortal(
        <ScheduleDialog
          projects={allProjects}
          currentCwd={cwd || ''}
          onClose={() => setScheduleDialogOpen(false)}
        />,
        document.body,
      )}
      {removeProjectTarget && createPortal(
        <ConfirmDialog
          title={t('sidebar.removeProjectTitle')}
          body={t('sidebar.removeProjectBody', {
            name: removeProjectTarget.name || shortDir(removeProjectTarget.working_dir),
          })}
          confirmLabel={t('sidebar.removeProjectConfirm')}
          confirmLabelChecked={t('sidebar.removeProjectPurgeConfirm')}
          cancelLabel={t('common.cancel')}
          defaultFocus="cancel"
          checkbox={{
            label: t('sidebar.purgeProjectSessionsLabel'),
            dangerWarning: t('sidebar.purgeProjectSessionsWarning'),
            defaultChecked: false,
          }}
          onClose={() => setRemoveProjectTarget(null)}
          onConfirm={async (_inputVal, purgeAll) => {
            const hash = removeProjectTarget.hash;
            // 自动停用该项目的 Git 联动并记住最后一次开启状态
            try {
              const raw = localStorage.getItem(`jeikcode_git_binding_${hash}`);
              if (raw) {
                const parsed = JSON.parse(raw);
                if (parsed.enabled) {
                  localStorage.setItem(`jeikcode_git_binding_${hash}`, JSON.stringify({
                    ...parsed,
                    enabled: false,
                    lastEnabledState: true,
                  }));
                }
              }
            } catch {}
            pendingHideRef.current.add(hash);
            pendingRevealRef.current.delete(hash);
            setHiddenProjectHashes((prev) => {
              const next = new Set(prev);
              next.add(hash);
              return next;
            });

            if (!purgeAll) {
              try {
                const view = await hideSidebarProject(hash);
                pendingHideRef.current.delete(hash);
                applySidebarView(view);
              } catch (err) {
                pendingHideRef.current.delete(hash);
                setHiddenProjectHashes((prev) => {
                  const next = new Set(prev);
                  next.delete(hash);
                  return next;
                });
                throw err;
              }
              return;
            }

            // 选中“清空项目内所有会话”：立即非阻塞清理本地状态与缓存，后端多线程异步强制停止前/后台任务与磁盘会话数据
            const knownIds = Array.from(
              new Set([
                ...sessions.filter((s) => s.project_hash === hash).map((s) => s.id),
                ...(projectSessionsMap[hash] ?? []).map((s) => s.id),
                ...allOptimistic.filter((s) => s.project_hash === hash).map((s) => s.id),
              ]),
            );
            const removedSet = new Set(knownIds);
            setSessions((cur) => removeSessionRows(cur, removedSet));
            setProjectSessionsMap((prev) => ({ ...prev, [hash]: [] }));
            setModalProjectSessions((prev) => ({ ...prev, [hash]: [] }));
            setProjects((prev) =>
              prev.map((proj) => (proj.hash === hash ? { ...proj, session_count: 0 } : proj)),
            );
            setActiveIds((cur) => cur.filter((id) => !removedSet.has(id)));
            setSelectedIds((cur) => {
              const next = new Set(cur);
              for (const sid of knownIds) next.delete(sid);
              return next;
            });
            for (const sid of knownIds) {
              void deleteSessionCache(hash, sid);
            }
            onProjectPurged?.(hash, knownIds);

            try {
              const res = await purgeSidebarProject(hash);
              pendingHideRef.current.delete(hash);
              applySidebarView(res.sidebar);
              showToast(
                t('sidebar.purgeStartedToast', {
                  sessions: res.queued_sessions,
                  tasks: res.stopped_chats + res.stopped_bg_tasks + res.stopped_fg_tasks,
                }),
                'success',
              );
            } catch (err) {
              pendingHideRef.current.delete(hash);
              setHiddenProjectHashes((prev) => {
                const next = new Set(prev);
                next.delete(hash);
                return next;
              });
              throw err;
            }
          }}
        />,
        document.body,
      )}
      {webPickerOpen && createPortal(
        <CwdPicker
          current={cwd || '~'}
          title={t('sidebar.addProjectFolderRemote')}
          onClose={() => setWebPickerOpen(false)}
          onPick={(path) => { void adoptProjectDirectory(path); }}
        />,
        document.body,
      )}
      {deleteTargets && deleteTargets.length > 0 && createPortal(
        <DeleteDialog
          sessions={deleteTargets}
          onClose={() => setDeleteTargets(null)}
          onDone={handleDeleted}
          onBatchStart={handleDeleteBatchStart}
          onBatchProgress={handleDeleteBatchProgress}
          onBatchFinished={handleDeleteBatchFinished}
        />,
        document.body,
      )}
    </aside>
  );
}
