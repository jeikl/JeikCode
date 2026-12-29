import { memo } from 'preact/compat';
import { useEffect, useMemo, useState } from 'preact/hooks';
import type { VNode } from 'preact';
import type { MsgKey } from '../../i18n';
import { useT } from '../../settings';
import { formatTurnElapsed } from '../../lib/turnTimer';
import type { TodoItem } from '../../lib/todos';
import type { ToolRow } from '../../lib/toolRows';
import { copyTextToClipboard } from '../../lib/clipboard';
import { resolveInlineStatusMode } from '../../lib/compactionPhase';
import { showToast } from '../Toast';
import { Markdown } from '../Markdown';
import { ReasoningBlock } from './ReasoningBlock';
import { SessionTodoPanel } from './SessionTodoPanel';
import { ToolGroupView } from './ToolViews';
import { NoticeCard } from './NoticeCard';
import { ElapsedBadge } from './ElapsedBadge';
import { LiveElapsedText } from './LiveElapsedText';
import { statusLabelForMode } from './StatusRow';
import { highlightText } from './highlight';
import { textMatchesSearch, toolMatchesSearch } from '../../lib/canvasSearch';
import { Activity, ChevronRight } from 'lucide-react';
import { messageHasTools, messageText } from './messageText';
import type { CanvasRecord as Message } from '../../lib/canvas/records';
import type { MsgPart } from '../../lib/toolRows';

function formatSwitchEffort(
  effort: string | null | undefined,
  t: (key: MsgKey) => string,
): string {
  if (!effort) return '';
  const trimmed = effort.trim();
  if (!trimmed) return '';
  const key = `effort.${trimmed.toLowerCase()}` as MsgKey;
  try {
    const translated = t(key);
    if (translated && translated !== key) return translated;
  } catch {}
  return trimmed;
}

/** Modern display-only chip: this assistant round runs on a model/effort that was
 *  switched in at the round boundary. Never part of the model context. */
export function ModelSwitchBadge({ model, effort }: { model: string; effort?: string | null }) {
  const t = useT();
  const effortText = formatSwitchEffort(effort, t);
  const label = effortText
    ? `${t('chat.modelSwitch')} ${model} · ${effortText}`
    : `${t('chat.modelSwitch')} ${model}`;
  return (
    <div
      class="model-switch-badge notranslate"
      translate={false}
      role="note"
      title={label}
      aria-label={label}
    >
      <span class="model-switch-line" aria-hidden="true" />
      <span class="model-switch-center">
        <svg
          class="model-switch-icon"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          stroke-width="1.9"
          stroke-linecap="round"
          stroke-linejoin="round"
          aria-hidden="true"
        >
          <path d="M4 7h11l-3-3" />
          <path d="M20 17H9l3 3" />
        </svg>
        <span class="model-switch-label">{t('chat.modelSwitch')}</span>
        <code class="model-switch-model">{model}</code>
        {effortText && (
          <>
            <span class="model-switch-sep" aria-hidden="true">·</span>
            <span class="model-switch-effort">{effortText}</span>
          </>
        )}
      </span>
      <span class="model-switch-line" aria-hidden="true" />
    </div>
  );
}

function assistantMessagePropsEqual(prev: any, next: any): boolean {
  return prev.msg === next.msg
    && prev.isLast === next.isLast
    && prev.busy === next.busy
    && prev.isLastInTurn === next.isLastInTurn
    && prev.isCompacting === next.isCompacting
    && prev.isSleeping === next.isSleeping
    && prev.isActiveSearchMatch === next.isActiveSearchMatch
    && prev.timeLabel === next.timeLabel
    && prev.timeFull === next.timeFull
    && prev.liveAnchorMs === next.liveAnchorMs
    && prev.livePausedAtMs === next.livePausedAtMs
    && prev.livePausedOffsetMs === next.livePausedOffsetMs
    && prev.liveElapsedMs === next.liveElapsedMs
    && prev.turnTotalMs === next.turnTotalMs
    && prev.search === next.search
    && prev.turnLastText === next.turnLastText
    && prev.turnAllText === next.turnAllText
    && prev.cwd === next.cwd;
}

/** Render an assistant message's ordered parts in chronological order: each
 *  text run becomes Markdown; runs of consecutive tool calls share one
 *  `.tool-list` container. This is what preserves the text→tool→text→tool
 *  interleaving (matching the TUI) instead of grouping all tools at the head. */
export const AssistantMessageView = memo(function AssistantMessageView({
  msg,
  isLast,
  busy,
  lastIdx: _lastIdx,
  isLastInTurn,
  turnLastText,
  turnAllText,
  searchRef,
  timeLabel,
  timeFull,
  liveAnchorMs,
  livePausedAtMs,
  livePausedOffsetMs,
  liveElapsedMs,
  turnTotalMs,
  isCompacting,
  isSleeping,
  search,
  isActiveSearchMatch,
  onRegenerate,
  onFork,
  onDelete,
  cwd,
}: {
  msg: Message;
  isLast: boolean;
  busy: boolean;
  lastIdx: number;
  isLastInTurn: boolean;
  turnLastText: string;
  turnAllText: string;
  searchRef?: (el: HTMLElement | null) => void;
  timeLabel?: string;
  timeFull?: string;
  liveAnchorMs?: number;
  livePausedAtMs?: number | null;
  livePausedOffsetMs?: number;
  liveElapsedMs?: number;
  /** User-bubble → this final answer. Only set on the last assistant of the turn. */
  turnTotalMs?: number;
  isCompacting?: boolean;
  isSleeping?: boolean;
  search: string;
  isActiveSearchMatch: boolean;
  onRegenerate?: () => void;
  onFork?: (anchorEl: HTMLElement) => void;
  onDelete?: () => void;
  cwd?: string;
}) {
  const t = useT();
  const text = messageText(msg);
  const trimmed = text.trim();
  const isError =
    !messageHasTools(msg) &&
    !msg.parts.some((p) => p.kind === 'reasoning') &&
    (trimmed.startsWith('[错误:') ||
      trimmed.startsWith('[连接错误:') ||
      trimmed.startsWith('[Error:') ||
      trimmed.startsWith('[Connection error:'));
  const streaming = isLast && busy;
  // 终条且简短（无工具、单行）时，去掉多余 of "时间线末端"橙点，只留一个起始点。
  const terse =
    isLast && !streaming && !messageHasTools(msg) && !text.includes('\n');
  const dotClass = isError ? 'dot-error' : 'dot-brand';
  const cls =
    'timeline-message ' +
    dotClass +
    (streaming ? ' dot-blink' : '') +
    (isLast ? ' is-last' : '') +
    (terse ? ' is-terse' : '') +
    (isActiveSearchMatch ? ' is-active-search-match' : '');
  // 本轮还在跑：画布上**所有**本轮助手行都不能被离屏优化跳过绘制。
  // 旧实现只护 `is-last`：模型在代码块闭合后继续说话时会新开一行，前一行
  // 立刻失去 is-last → `content-visibility` 回到 auto → 代码框被跳过绘制，
  // 表现就是“闭合那一瞬代码块消失，stop 后才又出现”。
  // `is-last-in-turn` 比 `is-last` 更贴近“这一轮还在输出”的语义。
  const liveCls = busy && isLastInTurn ? ' is-live' : '';

  // Copy buttons: only shown on the last assistant message in a turn.
  // 1. 复制最后正文回答 (Copy final response)
  // 2. 复制所有正文 (Copy all responses)
  const copyBtn = useTurnFooterActions({
    visible: isLastInTurn && !isError && !streaming,
    turnLastText,
    turnAllText,
    onRegenerate,
    onFork,
    onDelete,
  });

  const hasContent = msg.parts.some(
    (p) => (p.kind === 'text' && p.text.trim().length > 0) || p.kind === 'tool' || p.kind === 'reasoning',
  );
  const inlineStatus = resolveInlineStatusMode({
    streaming,
    hasContent,
    isTailVisible: isLast,
    compacting: isCompacting,
    sleeping: isSleeping,
  });

  const showDoneTime = isLastInTurn && timeLabel && !streaming && !isError;
  const showDoneFallbackTime =
    isLastInTurn && !timeLabel && !streaming && turnTotalMs != null && !isError;
  const showLiveTime =
    isLastInTurn && streaming && (liveAnchorMs != null || liveElapsedMs != null);
  const hasFooterRow = Boolean(
    showDoneTime || showDoneFallbackTime || showLiveTime || msg.readOnly === true || copyBtn,
  );

  return (
    <div class={cls + liveCls} ref={searchRef}>
      {msg.switchTo ? <ModelSwitchBadge model={msg.switchTo} effort={msg.switchEffort} /> : null}
      {/* Error turns are pure injected text — render flat. */}
      {isError ? (
        <div class="error-message-content" dir="auto">
          {highlightText(text, search)}
          {inlineStatus && (
            <span class="codex-shimmer-status" aria-live="polite">
              {statusLabelForMode(t, inlineStatus)}
            </span>
          )}
        </div>
      ) : (
        <>
          {/* Segments in chronological order: text→tool→text→tool,
              matching the TUI. Consecutive tools share one tool-list. */}
          {renderAssistantParts(msg.parts, search, cwd)}
          {inlineStatus && (
            <span
              class="codex-shimmer-status"
              aria-live="polite"
              style={hasContent ? { display: 'block', marginTop: '6px' } : undefined}
            >
              {statusLabelForMode(t, inlineStatus)}
            </span>
          )}
        </>
      )}
      {hasFooterRow && (
        <AssistantTurnFooter
          showDoneTime={Boolean(showDoneTime)}
          showDoneFallbackTime={Boolean(showDoneFallbackTime)}
          showLiveTime={Boolean(showLiveTime)}
          timeLabel={timeLabel}
          timeFull={timeFull}
          turnTotalMs={turnTotalMs}
          liveAnchorMs={liveAnchorMs}
          livePausedAtMs={livePausedAtMs}
          livePausedOffsetMs={livePausedOffsetMs}
          liveElapsedMs={liveElapsedMs}
          readOnly={msg.readOnly === true}
          readOnlyReason={msg.readOnlyReason}
          copyBtn={copyBtn}
        />
      )}
    </div>
  );
}, assistantMessagePropsEqual);

export function AssistantTurnFooter({
  showDoneTime,
  showDoneFallbackTime,
  showLiveTime,
  timeLabel,
  timeFull,
  turnTotalMs,
  liveAnchorMs,
  livePausedAtMs,
  livePausedOffsetMs,
  liveElapsedMs,
  readOnly,
  readOnlyReason,
  copyBtn,
}: {
  showDoneTime: boolean;
  showDoneFallbackTime: boolean;
  showLiveTime: boolean;
  timeLabel?: string;
  timeFull?: string;
  turnTotalMs?: number;
  liveAnchorMs?: number;
  livePausedAtMs?: number | null;
  livePausedOffsetMs?: number;
  liveElapsedMs?: number;
  readOnly?: boolean;
  readOnlyReason?: 'archive' | 'display_only';
  copyBtn?: VNode | null;
}) {
  const t = useT();
  const visible = Boolean(showDoneTime || showDoneFallbackTime || showLiveTime || readOnly || copyBtn);
  if (!visible) return null;
  return (
    <div class="msg-footer-row assistant-footer-row">
      {/* 只在本轮最后一条助手消息上显示时刻和用时。中间的工具/思考/分段正文不渲染空脚栏，避免工具块下方留白过大。 */}
      {showDoneTime && (
        <span class="msg-time" title={timeFull}>
          <span class="msg-clock">{timeLabel}</span>
          {turnTotalMs != null && (
            <ElapsedBadge
              ms={turnTotalMs}
              label={t('chat.turnElapsedDone', { time: formatTurnElapsed(turnTotalMs) })}
            />
          )}
        </span>
      )}
      {showDoneFallbackTime && (
        <span class="msg-time">
          <ElapsedBadge
            ms={turnTotalMs!}
            label={t('chat.turnElapsedDone', { time: formatTurnElapsed(turnTotalMs!) })}
          />
        </span>
      )}
      {showLiveTime && (
        liveAnchorMs != null ? (
          <LiveElapsedText
            anchorMs={liveAnchorMs}
            pausedAtMs={livePausedAtMs}
            pausedOffsetMs={livePausedOffsetMs}
          />
        ) : (
          <span class="msg-time is-live">
            <ElapsedBadge
              ms={liveElapsedMs!}
              live
              label={t('chat.turnElapsedLive', { time: formatTurnElapsed(liveElapsedMs!) })}
            />
          </span>
        )
      )}
      {readOnly === true && (
        <span
          class="msg-readonly-badge"
          title={readOnlyReason === 'display_only' ? t('chat.readOnlyDisplayOnlyHint') : t('chat.readOnlyArchiveHint')}
        >
          {readOnlyReason === 'display_only' ? t('chat.readOnlyDisplayOnly') : t('chat.readOnlyArchive')}
        </span>
      )}
      {copyBtn}
    </div>
  );
}

/** Shared turn copy/regenerate/delete buttons reused by full and key-details renderers. */
export function useTurnFooterActions({
  visible,
  turnLastText,
  turnAllText,
  onRegenerate,
  onFork,
  onDelete,
}: {
  visible: boolean;
  turnLastText: string;
  turnAllText: string;
  onRegenerate?: () => void;
  onFork?: (anchorEl: HTMLElement) => void;
  onDelete?: () => void;
}): VNode | null {
  const t = useT();
  const [copiedLast, setCopiedLast] = useState(false);
  const [copiedAll, setCopiedAll] = useState(false);

  if (!visible || (!turnLastText && !turnAllText && !onRegenerate && !onFork && !onDelete)) {
    return null;
  }

  function handleCopyLast() {
    const target = turnLastText || turnAllText;
    if (!target) return;
    void copyTextToClipboard(target).then((ok) => {
      if (ok) {
        setCopiedLast(true);
        setTimeout(() => setCopiedLast(false), 2000);
      } else {
        showToast(t('copy.failed'), 'error');
      }
    });
  }

  function handleCopyAll() {
    const target = turnAllText || turnLastText;
    if (!target) return;
    void copyTextToClipboard(target).then((ok) => {
      if (ok) {
        setCopiedAll(true);
        setTimeout(() => setCopiedAll(false), 2000);
      } else {
        showToast(t('copy.failed'), 'error');
      }
    });
  }

  return (
    <div class="msg-actions msg-actions-left assistant-footer-actions">
      {(turnLastText || turnAllText) && (
        <>
          <button
            class={'msg-copy-btn' + (copiedLast ? ' copied' : '')}
            onClick={handleCopyLast}
            title={copiedLast ? t('copy.copiedLast') : t('copy.copyLast')}
            aria-label={copiedLast ? t('copy.copiedLast') : t('copy.copyLast')}
          >
            {copiedLast ? (
              <svg width="14" height="14" viewBox="0 0 16 16" fill="none" aria-hidden="true">
                <path d="M3.5 8.5 6.5 11.5 12.5 4.5" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" />
              </svg>
            ) : (
              <svg width="14" height="14" viewBox="0 0 16 16" fill="none" aria-hidden="true">
                <rect x="5" y="5" width="8.5" height="8.5" rx="1.5" stroke="currentColor" stroke-width="1.2" />
                <path d="M2.5 10.5V3.5A1.5 1.5 0 0 1 4 2h7" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" />
              </svg>
            )}
          </button>
          <button
            class={'msg-copy-btn' + (copiedAll ? ' copied' : '')}
            onClick={handleCopyAll}
            title={copiedAll ? t('copy.copiedAll') : t('copy.copyAll')}
            aria-label={copiedAll ? t('copy.copiedAll') : t('copy.copyAll')}
          >
            {copiedAll ? (
              <svg width="14" height="14" viewBox="0 0 16 16" fill="none" aria-hidden="true">
                <path d="M3.5 8.5 6.5 11.5 12.5 4.5" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" />
              </svg>
            ) : (
              <svg width="14" height="14" viewBox="0 0 16 16" fill="none" aria-hidden="true">
                <rect x="4.5" y="4.5" width="9" height="9" rx="1.5" stroke="currentColor" stroke-width="1.2" />
                <path d="M2.5 10.5V3A1.5 1.5 0 0 1 4 1.5h6.5" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" />
                <path d="M7 7.5h4M7 9.5h4M7 11.5h2.5" stroke="currentColor" stroke-width="1.1" stroke-linecap="round" />
              </svg>
            )}
          </button>
        </>
      )}
      {onRegenerate && (
        <button
          type="button"
          class="msg-action-btn btn-regenerate"
          onClick={onRegenerate}
          title={t('chat.regenerate')}
          aria-label={t('chat.regenerate')}
        >
          <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
            <polyline points="1 4 1 10 7 10" />
            <path d="M3.51 15a9 9 0 1 0 2.13-9.36L1 10" />
          </svg>
        </button>
      )}
      {onFork && (
        <button
          type="button"
          class="msg-action-btn btn-fork"
          onClick={(e) => onFork(e.currentTarget)}
          title={t('chat.forkSession')}
          aria-label={t('chat.forkSession')}
        >
          <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
            <path d="M12 15a3 3 0 1 0 0 6 3 3 0 1 0 0-6zM6 3a3 3 0 1 0 0 6 3 3 0 1 0 0-6zM18 3a3 3 0 1 0 0 6 3 3 0 1 0 0-6zM18 9v2c0 .6-.4 1-1 1H7c-.6 0-1-.4-1-1V9M12 12v3" />
          </svg>
        </button>
      )}
      {onDelete && (
        <button
          type="button"
          class="msg-action-btn btn-delete"
          onClick={onDelete}
          title={t('chat.deleteMessage')}
          aria-label={t('chat.deleteMessage')}
        >
          <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
            <polyline points="3 6 5 6 21 6" />
            <path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6m3 0V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2" />
          </svg>
        </button>
      )}
    </div>
  );
}

function isWaitPart(part: MsgPart): boolean {
  return part.kind === 'tool' && part.tool.name.trim().toLowerCase() === 'wait';
}

function isFullWaitGroupMember(part: MsgPart): boolean {
  return isWaitPart(part) || part.kind === 'reasoning';
}

function FullWaitGroupParts({
  parts,
  search,
}: {
  parts: MsgPart[];
  search: string;
}) {
  const t = useT();
  const waitCount = parts.filter(isWaitPart).length;
  const searchTrim = search.trim().toLowerCase();
  const searchHit = useMemo(
    () =>
      Boolean(
        searchTrim &&
          parts.some((part) =>
            part.kind === 'reasoning'
              ? textMatchesSearch(part.text, searchTrim)
              : part.kind === 'tool'
                ? toolMatchesSearch(part.tool, searchTrim)
                : false,
          ),
      ),
    [parts, searchTrim],
  );
  const [open, setOpen] = useState(false);
  useEffect(() => {
    if (searchHit) setOpen(true);
  }, [searchHit]);
  return (
    <div class={'wait-group-block' + (open ? ' is-open' : '')}>
      <button
        type="button"
        class="process-group-toggle wait-group-toggle"
        aria-expanded={open}
        aria-label={open ? t('process.collapseGroup') : t('process.expandGroup')}
        onClick={() => setOpen((v) => !v)}
      >
        <span class="process-group-icon" aria-hidden="true">
          <Activity size={13.5} strokeWidth={1.9} />
        </span>
        <span class="process-group-headline">
          <span class="wait-group-label notranslate" translate={false}>
            wait ×{waitCount}
          </span>
          <span class={'process-group-chevron' + (open ? ' expanded' : '')} aria-hidden="true">
            <ChevronRight size={13.5} strokeWidth={1.9} />
          </span>
        </span>
      </button>
      {open && (
        <div class="wait-group-body process-group-body">
          {parts.map((part, idx) => {
            if (part.kind === 'reasoning') {
              return (
                <ReasoningBlock
                  key={`wgr-${idx}`}
                  text={part.text}
                  search={search}
                  forceExpanded={true}
                />
              );
            }
            if (part.kind === 'tool') {
              return (
                <ToolGroupView
                  key={part.tool.id || `wgt-${idx}`}
                  tools={[part.tool]}
                  search={search}
                />
              );
            }
            return null;
          })}
        </div>
      )}
    </div>
  );
}

function renderAssistantParts(parts: MsgPart[], search: string, cwd?: string): VNode[] {
  const out: VNode[] = [];
  let trailingTodos: { kind: 'todo_list'; items: TodoItem[] } | null = null;
  let i = 0;
  while (i < parts.length) {
    const p = parts[i];
    if (p.kind === 'todo_list') {
      trailingTodos = p;
      i++;
      continue;
    }
    if (isFullWaitGroupMember(p)) {
      const start = i;
      let waitCount = 0;
      const run: MsgPart[] = [];
      while (i < parts.length && isFullWaitGroupMember(parts[i]!)) {
        if (isWaitPart(parts[i]!)) waitCount++;
        run.push(parts[i]!);
        i++;
      }
      if (waitCount >= 2) {
        out.push(
          <FullWaitGroupParts key={`wg-${start}`} parts={run} search={search} />,
        );
        continue;
      }
      i = start;
    }
    if (p.kind === 'tool') {
      const groupKey = i;
      const tools: ToolRow[] = [];
      while (i < parts.length) {
        const q = parts[i];
        if (q.kind === 'todo_list') {
          trailingTodos = q;
          i++;
          continue;
        }
        if (q.kind !== 'tool') break;
        tools.push(q.tool);
        i++;
      }
      if (tools.length > 0) {
        out.push(
          <ToolGroupView key={`tg-${groupKey}`} tools={tools} search={search} />
        );
      }
    } else if (p.kind === 'reasoning') {
      out.push(<ReasoningBlock key={`rs-${i}`} text={p.text} search={search} />);
      i++;
    } else if (p.kind === 'notice') {
      out.push(
        <NoticeCard
          key={`nt-${i}`}
          text={p.text}
          kind={p.noticeKind}
          severity={p.severity}
          status={p.status}
          search={search}
        />,
      );
      i++;
    } else if (p.kind === 'rate_limited') {
      out.push(
        <div class="rate-limited-notice" key={`rl-${i}`}>
          {highlightText(p.text, search)}
        </div>,
      );
      i++;
    } else if (p.kind === 'text') {
      if (p.text) out.push(<Markdown key={`tx-${i}`} content={p.text} search={search} cwd={cwd} targetContext="chat" />);
      i++;
    } else {
      i++;
    }
  }

  // 待办清单是整轮任务的最终成果核对单，始终且必然沉淀在助手回复的最末尾（所有思考、工具卡片、最终文本的最下方）！
  if (trailingTodos && trailingTodos.items.length > 0) {
    out.push(
      <SessionTodoPanel key="td-trailing" items={trailingTodos.items} embedded />,
    );
  }

  return out;
}

/** Collapsible thinking / reasoning block (chain-of-thought stream). */
