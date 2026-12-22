import { useEffect, useMemo, useRef, useState } from 'preact/hooks';
import { ScrollText } from 'lucide-react';
import { useT } from '../../settings';
import { textMatchesSearch, toolMatchesSearch } from '../../lib/canvasSearch';
import { copyTextToClipboard } from '../../lib/clipboard';
import {
  compactToolDisplay,
  isShortToolDescription,
  computeToolDiffStats,
  formatToolDetail,
  formatToolPayload,
  isViewOnlyShellDiff,
  isWritingTool,
  jsonArgString,
  jsonShellCommand,
  jsonShellModeParams,
  jsonShellSummary,
  prettyToolText,
  resolveToolDiffPreview,
  toolCategory,
  toolGlyph,
  type DiffPreviewLine,
} from '../../lib/toolDisplay';
import { subtaskCounts, type SubtaskItem } from '../../lib/subtasks';
import { serverNowMs } from '../../lib/serverClock';
import { formatToolTiming, resolveToolCostMs } from '../../lib/toolTiming';
import type { ToolRow } from '../../lib/toolRows';
import { showToast } from '../Toast';
import { highlightText } from './highlight';
import { DiffStatBadge, ToolStatusIcon } from './ToolBits';
import { useTaskActions } from './taskActionsContext';

export function ToolGroupSummaryBar({
  tools,
  onExpandAll,
  onCollapseAll,
}: {
  tools: ToolRow[];
  onExpandAll: () => void;
  onCollapseAll: () => void;
}) {
  const t = useT();
  if (tools.length <= 1) return null;

  const doneCount = tools.filter((tool) => tool.status === 'done').length;
  // incomplete = 结果未知（工具被中断 / 结果帧丢失），既不是成功也不是失败。
  const errorCount = tools.filter((tool) => tool.status === 'error').length;
  const incompleteCount = tools.filter((tool) => tool.status === 'incomplete').length;
  const runningCount = tools.filter((tool) => tool.status === 'pending' || tool.status === 'waiting_approval').length;

  // 关键过滤：只有真正执行了写/编辑/全局替换类工具或命令时，才计入“修改文件数”；git diff 等只读检查绝不计入已修改文件数！
  const writingTools = tools.filter((tool) => isWritingTool(tool.name, tool.args));
  const hasWritingTools = writingTools.length > 0;
  const allDiffStats = writingTools.map((tool) =>
    computeToolDiffStats(tool.name, tool.output, tool.args, tool.status),
  );
  const totalAdditions = allDiffStats.reduce((sum, s) => sum + (s?.additions ?? 0), 0);
  const totalDeletions = allDiffStats.reduce((sum, s) => sum + (s?.deletions ?? 0), 0);
  const hasDiffStats = totalAdditions > 0 || totalDeletions > 0;

  return (
    <div class="tool-group-header">
      <span class="tool-group-summary">
        <span>
          {hasWritingTools && writingTools.length === tools.length
            ? t('tool.filesChanged', { count: String(writingTools.length) })
            : t('tool.groupSummary', {
                total: String(tools.length),
                done: String(doneCount),
              })}
        </span>
        {hasDiffStats && (
          <DiffStatBadge additions={totalAdditions} deletions={totalDeletions} />
        )}
        {runningCount > 0 && (
          <span class="tool-group-badge running">
            {runningCount} {t('tool.running')}
          </span>
        )}
        {errorCount > 0 && (
          <span
            class="tool-group-badge error"
            title={t('tool.failed')}
            aria-label={t('tool.failed')}
          >
            {errorCount}
          </span>
        )}
        {incompleteCount > 0 && (
          <span
            class="tool-group-badge warning"
            title={`${incompleteCount} ${t('tool.incomplete')}`}
            aria-label={`${incompleteCount} ${t('tool.incomplete')}`}
          >
            {incompleteCount}
          </span>
        )}
      </span>
      <div class="tool-group-actions">
        <button type="button" class="tool-group-btn" onClick={onExpandAll}>
          {t('tool.expandAll')}
        </button>
        <span class="tool-group-sep">·</span>
        <button type="button" class="tool-group-btn" onClick={onCollapseAll}>
          {t('tool.collapseAll')}
        </button>
      </div>
    </div>
  );
}

export function ToolGroupView({
  tools,
  search,
  showHeader = true,
  forceExpanded: externalExpanded,
  forceVersion: externalVersion,
}: {
  tools: ToolRow[];
  search: string;
  showHeader?: boolean;
  forceExpanded?: boolean | null;
  forceVersion?: number;
}) {
  const [batchExpanded, setBatchExpanded] = useState<boolean | null>(null);
  const [batchVersion, setBatchVersion] = useState(0);
  const activeExpanded = externalExpanded !== undefined ? externalExpanded : batchExpanded;
  const activeVersion = externalVersion !== undefined ? externalVersion : batchVersion;

  return (
    <div class="tool-list">
      {showHeader && (
        <ToolGroupSummaryBar
          tools={tools}
          onExpandAll={() => {
            setBatchExpanded(true);
            setBatchVersion((v) => v + 1);
          }}
          onCollapseAll={() => {
            setBatchExpanded(false);
            setBatchVersion((v) => v + 1);
          }}
        />
      )}
      {tools.map((tool) => (
        <ToolRowView
          key={tool.id}
          tool={tool}
          search={search}
          forceExpanded={activeExpanded}
          forceVersion={activeVersion}
        />
      ))}
    </div>
  );
}

/**
 * 收起态只保留「耗时 + 状态」：完成 `1.3s ✓`，失败 `1.3s ×`，运行中计时器 + 转圈。
 * `switch` 延迟不占主行，展开后在 tool-detail-meta 中展示，避免主行被参数挤爆。
 *
 * The ticker lives in this leaf component so a running tool re-renders only its
 * own badge, never the chat timeline. `cost` uses the server clock offset so a
 * skewed browser/device still matches every other instance and the on-disk log.
 */
function formatToolSeconds(ms: number | null | undefined): string {
  if (ms == null || !Number.isFinite(ms)) return '—';
  const s = Math.max(0, ms) / 1000;
  if (s < 10) return `${s.toFixed(1)}s`;
  if (s < 60) return `${Math.round(s)}s`;
  const m = Math.floor(s / 60);
  return `${m}m ${Math.round(s % 60)}s`;
}

function isWaitingUserInputTool(tool: ToolRow): boolean {
  if (tool.status !== 'pending') return false;
  const lower = tool.name.toLowerCase();
  return lower === 'request_user_input' || lower === 'ask_user_question';
}

export function ToolStatusTime({ tool }: { tool: ToolRow }) {
  const t = useT();
  const waitingInteractive = tool.status === 'waiting_approval' || isWaitingUserInputTool(tool);
  const running =
    !waitingInteractive && tool.status === 'pending' && tool.duration_ms == null && tool.started_at != null;
  const [nowMs, setNowMs] = useState(() => serverNowMs());

  useEffect(() => {
    if (!running) return;
    setNowMs(serverNowMs());
    const id = window.setInterval(() => setNowMs(serverNowMs()), 500);
    return () => window.clearInterval(id);
  }, [running, tool.started_at]);

  const costMs = resolveToolCostMs(tool, nowMs);
  const switchMs = tool.switch_ms;
  const isBgHandled =
    tool.status === 'promoted' || tool.status === 'detached' || tool.status === 'handoff';
  const showCost = costMs != null || isBgHandled || (tool.started_at != null && tool.status !== 'pending');
  if (!running && !waitingInteractive && !showCost) return null;

  // 运行中保持提示文本稳定，避免 500ms 刷新 `title` 导致原生悬浮提示反复闪烁消失。
  const statusTip =
    tool.status === 'promoted'
      ? t('tool.statusPromoted')
      : tool.status === 'detached'
        ? t('tool.statusDetached')
        : tool.status === 'handoff'
          ? t('tool.statusHandoff')
          : running
          ? t('tool.running')
          : costMs == null
            ? '—'
            : formatToolTiming(costMs);
  const title = t('tool.metricsTip', {
    switch: switchMs == null ? '—' : formatToolTiming(switchMs),
    cost: statusTip,
  });
  const settledSeconds = formatToolSeconds(costMs);
  const cls =
    tool.status === 'done'
      ? 'success'
      : tool.status === 'error'
        ? 'error'
        : tool.status === 'incomplete'
          ? 'warning'
          : tool.status === 'promoted'
            ? 'promoted'
            : tool.status === 'detached'
              ? 'detached'
              : tool.status === 'handoff'
                ? 'handoff'
                : running || tool.status === 'pending'
                ? 'live'
                : 'muted';

  return (
    <span class={'tool-status-time ' + cls} title={title} aria-label={title}>
      {running || waitingInteractive ? (
        <ToolStatusIcon cls="pending" />
      ) : null}
      {tool.status === 'done' && <span class="tool-status-mark" aria-hidden="true">✓</span>}
      {tool.status === 'error' && <span class="tool-status-mark" aria-hidden="true">×</span>}
      {tool.status === 'incomplete' && <span class="tool-status-mark" aria-hidden="true">!</span>}
      {tool.status === 'promoted' && <span class="task-kind-dot kind-promoted" aria-hidden="true" />}
      {tool.status === 'detached' && <span class="task-kind-dot kind-detached" aria-hidden="true" />}
      {tool.status === 'handoff' && <span class="task-kind-dot kind-handoff" aria-hidden="true" />}
      <span class="tool-status-time-value">
        {waitingInteractive
          ? t('tool.waiting')
          : isBgHandled && costMs == null
            ? tool.status === 'detached'
              ? t('tool.statusDetached')
              : tool.status === 'handoff'
                ? t('tool.statusHandoff')
                : t('tool.statusPromoted')
            : settledSeconds}
      </span>
    </span>
  );
}

export function ToolRowView({
  tool,
  search,
  forceExpanded = null,
  forceVersion = 0,
}: {  tool: ToolRow;
  search: string;
  forceExpanded?: boolean | null;
  forceVersion?: number;
}) {
  const t = useT();
  const taskActions = useTaskActions();
  const userCollapsedRef = useRef(false);
  const userManuallyExpandedRef = useRef(false);
  const outputRef = useRef<HTMLPreElement>(null);
  /** 输出窗自己也有滚动条：用户上滑阅读时必须停止自动贴底，否则每个 chunk
   *  都会把他弹回底部，和外层时间线一起形成逐帧抖动。 */
  const outputFollowRef = useRef(true);
  const hasSubtasks = !!(tool.subtasks && tool.subtasks.length > 0);
  const category = toolCategory(tool.name);
  const glyph = toolGlyph(tool.name);
  // 折叠行右侧只给真正写入文件的工具（edit/write 及写类 bash 命令）显示 +N -M；
  // 只读 shell diff（如 git diff/log）仅在展开后的差异面板里展示，不占折叠行。
  const shouldComputeDiff = isWritingTool(tool.name, tool.args);
  const diffStats = shouldComputeDiff
    ? computeToolDiffStats(tool.name, tool.output, tool.args, tool.status)
    : null;

  // Default: collapsed! Only auto-expand if status is error/incomplete so problems are immediately visible.
  const [expanded, setExpanded] = useState(
    () => tool.status === 'error' || tool.status === 'incomplete',
  );

  // 搜索必须能“找到”命中：折叠行里的参数/输出/进度默认不在 DOM 上，
  // 只统计不展示就是用户说的“有些根本找不到”。命中即展开（同 Chrome 对
  // <details> 的行为）。
  const searchHit = toolMatchesSearch(tool, search);
  useEffect(() => {
    if (searchHit) setExpanded(true);
  }, [searchHit, search]);

  // Batch expand/collapse support from parent ToolGroupView
  const prevBatchVersionRef = useRef(forceVersion);
  useEffect(() => {
    if (forceVersion !== prevBatchVersionRef.current) {
      prevBatchVersionRef.current = forceVersion;
      if (forceExpanded !== null) {
        setExpanded(forceExpanded);
        userCollapsedRef.current = !forceExpanded;
        userManuallyExpandedRef.current = forceExpanded;
      }
    }
  }, [forceExpanded, forceVersion]);

  // When a tool transitions to error/incomplete during live execution,
  // auto-expand it to alert the user (unless they explicitly collapsed it).
  useEffect(() => {
    if (userCollapsedRef.current) return;
    if (tool.status === 'error' || tool.status === 'incomplete') {
      setExpanded(true);
    }
  }, [tool.status]);

  useEffect(() => {
    const el = outputRef.current;
    if (!el) return;
    const onScroll = () => {
      outputFollowRef.current =
        el.scrollHeight - el.scrollTop - el.clientHeight <= 48;
    };
    el.addEventListener('scroll', onScroll, { passive: true });
    return () => el.removeEventListener('scroll', onScroll);
  }, [expanded]);

  useEffect(() => {
    if (!expanded || !tool.output || !outputRef.current) return;
    if (!outputFollowRef.current) return;
    outputRef.current.scrollTop = outputRef.current.scrollHeight;
  }, [expanded, tool.output]);

  const hasDetail = hasSubtasks ? false : !!(tool.args || tool.output);
  const showFlatProgress =
    tool.status === 'pending' && !!tool.progress && !hasSubtasks;

  const counts = hasSubtasks ? subtaskCounts(tool.subtasks!) : null;
  const headerDetail = counts
    ? t('subtask.summary', {
        done: String(counts.completed),
        total: String(counts.total),
        running: String(counts.running),
        pending: String(counts.pending),
        failed: String(counts.failed),
      })
    : formatToolDetail(tool.name, tool.args);
  const isRunning = tool.status === 'pending' && tool.duration_ms == null;
  const compactDisplay = compactToolDisplay(tool.name, tool.args, {
    subtaskCount: counts?.total,
    firstSubtaskDescription:
      tool.subtasks?.[0]?.description || tool.subtasks?.[0]?.label,
    running: isRunning,
  });

  const bgToneClass =
    tool.status === 'promoted'
      ? ' is-bg-promoted'
      : tool.status === 'detached'
        ? ' is-bg-detached'
        : tool.status === 'handoff'
          ? ' is-bg-handoff'
          : '';

  return (
    <div class={'tool-body kind-' + category + bgToneClass + ' notranslate'} translate={false}>
      <div
        class="tool-header notranslate"
        translate={false}
        onClick={() => {
          if (
            tool.task_id &&
            (tool.status === 'promoted' || tool.status === 'detached' || tool.status === 'handoff')
          ) {
            taskActions?.locateTaskInDock(tool.task_id);
          }
          if (!hasDetail) return;
          setExpanded((e) => {
            const next = !e;
            userCollapsedRef.current = !next;
            userManuallyExpandedRef.current = next;
            return next;
          });
        }}
      >
        <span class="tool-glyph" aria-hidden="true">{glyph}</span>
        <span
          class={
            'tool-name notranslate' +
            ((compactDisplay.isShort ?? isShortToolDescription(compactDisplay.description))
              ? ' is-short'
              : '')
          }
          translate={false}
          title={tool.name}
        >
          {compactDisplay.description.map((part, i) => (
            <span key={i} class={'tool-tone-' + part.tone}>
              {highlightText(part.text, search)}
            </span>
          ))}
        </span>
        {compactDisplay.params.length > 0 && (
          <span class="tool-key-param notranslate" translate={false} title={headerDetail}>
            {compactDisplay.params.map((part, i) => (
              <span key={i} class={'tool-tone-' + part.tone}>
                {highlightText(part.text, search)}
              </span>
            ))}
          </span>
        )}
        {diffStats && (
          <DiffStatBadge additions={diffStats.additions} deletions={diffStats.deletions} />
        )}
        <ToolStatusTime tool={tool} />
        {hasDetail && (
          <span class={'tool-chevron' + (expanded ? ' expanded' : '')}>▾</span>
        )}
      </div>
      {hasSubtasks && <SubtaskPanel items={tool.subtasks!} search={search} />}
      {showFlatProgress && (
        <div class="tool-progress" title={tool.progress}>{highlightText(tool.progress || '', search)}</div>
      )}
      {expanded && hasDetail && (
        <>
          <div class="tool-detail-meta">
            <span>{t('tool.switch')}: {tool.switch_ms == null ? '—' : formatToolTiming(tool.switch_ms)}</span>
            <span>{t('tool.cost')}: {formatToolTiming(resolveToolCostMs(tool, serverNowMs()))}</span>
            {tool.task_id && taskActions && (
              <button
                type="button"
                class="tool-detail-log-btn is-icon"
                title={t('tasks.viewLog')}
                aria-label={t('tasks.viewLog')}
                onClick={(e) => {
                  e.stopPropagation();
                  const rawCommand = tool.args ? jsonShellCommand(tool.args).trim() || undefined : undefined;
                  taskActions.openTaskLog({
                    taskId: tool.task_id!,
                    command: rawCommand ?? (compactDisplay.params.map((p) => p.text).join('') || undefined),
                    kind: tool.background_kind,
                  });
                }}
              >
                <ScrollText size={12} />
              </button>
            )}
          </div>
          <ToolExpandedBody tool={tool} outputRef={outputRef} search={search} />
        </>
      )}
    </div>
  );
}

export function CopyableCodeBlock({
  text,
  lang,
  live,
  outputRef,
  search,
}: {
  text: string;
  lang?: string;
  live?: boolean;
  outputRef?: { current: HTMLPreElement | null };
  /** 会话内搜索关键词：工具的输入/输出也必须能高亮与定位。 */
  search?: string;
}) {
  const t = useT();
  const [copied, setCopied] = useState(false);
  if (!text) return null;
  return (
    <div class="code-block-wrapper tool-code-block">
      <pre ref={outputRef} class={live ? 'is-live' : undefined}>
        <code class={lang ? `language-${lang}` : undefined}>{highlightText(text, search ?? '')}</code>
      </pre>
      <button
        type="button"
        class="copy-button"
        onClick={(e) => {
          e.stopPropagation();
          void copyTextToClipboard(text).then((ok) => {
            if (!ok) {
              showToast(t('copy.failed'), 'error');
              return;
            }
            setCopied(true);
            window.setTimeout(() => setCopied(false), 1200);
          });
        }}
      >
        {copied ? t('copy.copied') : t('copy.copy')}
      </button>
    </div>
  );
}

export function DiffBody({
  lines,
  raw,
  variant = 'applied',
  caption,
  search,
}: {
  lines: DiffPreviewLine[];
  raw?: string;
  variant?: 'applied' | 'planned';
  caption?: string;
  search?: string;
}) {
  const t = useT();
  const [copied, setCopied] = useState(false);
  return (
    <div class={'code-block-wrapper tool-code-block tool-diff-block is-' + variant}>
      {caption ? <div class="tool-diff-caption">{caption}</div> : null}
      <pre class="tool-diff-body">
        {lines.map((line, i) => {
          if (line.kind === 'meta') {
            return (
              <span key={i} class="diff-line diff-meta">
                <span class="diff-ln" />
                <span class="diff-content">
                  <span class="diff-code">{highlightText(line.text || ' ', search ?? '')}</span>
                </span>
              </span>
            );
          }
          const ln = line.kind === 'del' ? line.oldLine : (line.newLine ?? line.oldLine);
          const sign = line.kind === 'add' ? '+' : line.kind === 'del' ? '-' : ' ';
          const body = line.text.replace(/^[-+ ]/, '');
          return (
            <span key={i} class={'diff-line diff-' + line.kind}>
              <span class="diff-ln">{ln != null ? ln : ''}</span>
              <span class="diff-content">
                <span class="diff-sign">{sign}</span>
                <span class="diff-code">{highlightText(body || ' ', search ?? '')}</span>
              </span>
            </span>
          );
        })}
      </pre>
      {raw ? (
        <button
          type="button"
          class="copy-button"
          onClick={(e) => {
            e.stopPropagation();
            void copyTextToClipboard(raw).then((ok) => {
              if (!ok) {
                showToast(t('copy.failed'), 'error');
                return;
              }
              setCopied(true);
              window.setTimeout(() => setCopied(false), 1200);
            });
          }}
        >
          {copied ? t('copy.copied') : t('copy.copy')}
        </button>
      ) : null}
    </div>
  );
}

export function formatTerminalOutput(raw?: string): string {
  if (!raw) return '';
  let text = raw.replace(/\r\n/g, '\n').replace(/\r/g, '\n');
  if (text.includes('#< CLIXML')) {
    const lines = text.split('\n');
    const filtered: string[] = [];
    let inError = false;
    let errorBuf = '';
    for (const line of lines) {
      if (line.startsWith('#< CLIXML')) continue;
      if (line.includes('<S S="Error">')) {
        inError = true;
        const start = line.indexOf('<S S="Error">') + '<S S="Error">'.length;
        const remainder = line.slice(start);
        const end = remainder.indexOf('</S>');
        if (end !== -1) {
          errorBuf += remainder.slice(0, end);
          inError = false;
        } else {
          errorBuf += remainder;
        }
        continue;
      }
      if (inError) {
        const end = line.indexOf('</S>');
        if (end !== -1) {
          errorBuf += line.slice(0, end);
          inError = false;
        } else {
          errorBuf += line;
        }
        continue;
      }
      if (line.trim().startsWith('<') && line.trim().endsWith('>')) continue;
      if (line.trim()) filtered.push(line);
    }
    if (errorBuf) {
      const cleaned = errorBuf
        .replace(/_x000D__x000A_/g, '\n')
        .replace(/_x000D_/g, '\n')
        .replace(/_x000A_/g, '\n')
        .replace(/_x0020_/g, ' ')
        .replace(/&lt;/g, '<')
        .replace(/&gt;/g, '>')
        .replace(/&amp;/g, '&')
        .trim();
      if (cleaned) filtered.push(cleaned);
    }
    text = filtered.join('\n');
  }
  return text;
}

export function ToolTerminalBody({
  tool,
  outputRef,
  hideOutput = false,
  search,
}: {
  tool: ToolRow;
  outputRef: { current: HTMLPreElement | null };
  hideOutput?: boolean;
  search?: string;
}) {
  const t = useT();
  const live = tool.status === 'pending';
  const cmd = jsonShellCommand(tool.args) || tool.args;
  const summary = jsonShellSummary(tool.args).trim();
  const modeParams = jsonShellModeParams(tool.args);
  const [copied, setCopied] = useState(false);
  const terminalOut = useMemo(() => formatTerminalOutput(tool.output), [tool.output]);

  const handleCopy = (e: MouseEvent) => {
    e.stopPropagation();
    const contentToCopy = terminalOut || cmd || '';
    if (!contentToCopy) return;
    void copyTextToClipboard(contentToCopy).then((ok) => {
      if (!ok) {
        showToast(t('copy.failed'), 'error');
        return;
      }
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1200);
    });
  };

  return (
    <div class={'tool-terminal' + (live ? ' is-live' : '')}>
      {(summary || modeParams.length > 0) && (
        <div class="tool-terminal-cmd-row">
          {summary && (
            <div class="tool-terminal-cmd">{highlightText(summary, search ?? '')}</div>
          )}
          {modeParams.length > 0 && (
            <span class="tool-terminal-params notranslate" translate={false}>
              {modeParams.map((param, index) => (
                <span key={index} class="tool-tone-meta">
                  {index > 0 ? ' ' : ''}
                  {highlightText(param, search ?? '')}
                </span>
              ))}
            </span>
          )}
        </div>
      )}
      {cmd && <div class="tool-terminal-cmd">$ {highlightText(cmd, search ?? '')}</div>}
      {terminalOut && !hideOutput ? (
        <div class="code-block-wrapper tool-code-block">
          <pre ref={outputRef} class={'tool-terminal-out' + (live ? ' is-live' : '')}>
            <code>{highlightText(terminalOut, search ?? '')}</code>
          </pre>
          <button
            type="button"
            class="copy-button"
            onClick={handleCopy}
            title={copied ? t('copy.copied') : t('copy.copy')}
            aria-label={copied ? t('copy.copied') : t('copy.copy')}
          >
            {copied ? t('copy.copied') : t('copy.copy')}
          </button>
        </div>
      ) : live ? (
        <div class="tool-terminal-out is-empty is-live"></div>
      ) : null}
    </div>
  );
}

export function ToolExpandedBody({
  tool,
  outputRef,
  search,
}: {
  tool: ToolRow;
  outputRef: { current: HTMLPreElement | null };
  search: string;
}) {
  const t = useT();
  const live = tool.status === 'pending';
  const category = toolCategory(tool.name);
  // 参数区默认收拢为一行，输出/diff 直接展示；搜索命中参数时自动展开。
  const [paramsOpen, setParamsOpen] = useState(false);
  useEffect(() => {
    if (search && tool.args && textMatchesSearch(tool.args, search)) setParamsOpen(true);
  }, [search, tool.args]);

  // 1. Bash / terminal tool: render a unified terminal console ($ command + output).
  //    A read-only `git diff` reuses the edit red/green panel for display only.
  if (category === 'terminal') {
    const shellDiff = isViewOnlyShellDiff(tool.name, tool.output, tool.args)
      ? resolveToolDiffPreview(tool.name, tool.output, tool.args)
      : null;
    if (shellDiff) {
      return (
        <div class="tool-terminal-diff">
          <ToolTerminalBody tool={tool} outputRef={outputRef} hideOutput search={search} />
          <DiffBody
            lines={shellDiff.lines}
            raw={shellDiff.raw}
            variant="applied"
            caption={t('tool.diffView')}
            search={search}
          />
        </div>
      );
    }
    return <ToolTerminalBody tool={tool} outputRef={outputRef} search={search} />;
  }

  const argsPretty = tool.args ? prettyToolText(tool.args) : null;
  const outputPretty = tool.output ? prettyToolText(tool.output) : null;
  const diffPreview = resolveToolDiffPreview(tool.name, tool.output, tool.args, tool.status);
  const isDone = tool.status === 'done';
  const diffIsPlanned = !isDone && diffPreview?.source === 'args';
  const isDiagnostic = !isDone && diffPreview?.source === 'diagnostic';
  const isFailed = tool.status === 'error';
  const diffCaption = isDiagnostic
    ? t('tool.diffDiagnostic')
    : isFailed
    ? t('tool.diffFailed')
    : diffIsPlanned
    ? t('tool.diffPlanned')
    : t('tool.diffApplied');

  const argsPreview = compactToolDisplay(tool.name, tool.args || '')
    .params.map((p) => p.text)
    .join('')
    .trim();

  return (
    <div class={'tool-cli' + (live ? ' is-live' : '')}>
      {argsPretty && argsPretty.text && (
        <div class="tool-params">
          <button
            type="button"
            class="tool-params-toggle"
            aria-expanded={paramsOpen}
            onClick={() => setParamsOpen((v) => !v)}
          >
            <span
              class={'tool-params-chevron' + (paramsOpen ? ' expanded' : '')}
              aria-hidden="true"
            >
              ▸
            </span>
            <span class="tool-params-label">{t('tool.args')}</span>
            {!paramsOpen && argsPreview && (
              <span class="tool-params-preview" title={argsPreview}>
                {argsPreview}
              </span>
            )}
          </button>
          {paramsOpen && (
            <div class="tool-params-body">
              <CopyableCodeBlock text={argsPretty.text} lang={argsPretty.lang} search={search} />
            </div>
          )}
        </div>
      )}
      {(tool.output || diffPreview) && (
        <>
          {diffPreview ? (
            <>
              {(diffIsPlanned || isDiagnostic || isFailed) && tool.output?.trim() ? (
                <pre class="tool-edit-error">{highlightText(tool.output.trim(), search)}</pre>
              ) : null}
              <DiffBody
                lines={diffPreview.lines}
                raw={diffPreview.raw}
                variant={diffIsPlanned || isDiagnostic || isFailed ? 'planned' : 'applied'}
                caption={diffCaption}
                search={search}
              />
            </>
          ) : tool.output ? (
            <CopyableCodeBlock
              text={outputPretty?.text || tool.output}
              lang={outputPretty?.lang}
              live={live}
              outputRef={outputRef}
              search={search}
            />
          ) : null}
        </>
      )}
    </div>
  );
}

/** Parallel sub-agent rows — TUI `SubtaskProgress` panel parity. */
export function SubtaskPanel({ items, search = '' }: { items: SubtaskItem[]; search?: string }) {
  const t = useT();
  const { completed, running, pending, failed, total } = subtaskCounts(items);
  // Prefer showing active/failed rows; completed ones stay visible so the
  // panel still reads as a full fan-out (unlike TUI footer which hides done).
  return (
    <div class="subtask-panel">
      <div class="subtask-panel-header">
        {t('subtask.summary', {
          done: String(completed),
          total: String(total),
          running: String(running),
          pending: String(pending),
          failed: String(failed),
        })}
      </div>
      <div class="subtask-list">
        {items.map((item) => (
          <div class={'subtask-row status-' + item.status} key={item.label}>
            <span class="subtask-status-dot" aria-hidden="true">
              {item.status === 'completed'
                ? '✓'
                : item.status === 'failed'
                  ? '✗'
                  : item.status === 'running'
                    ? '●'
                    : '○'}
            </span>
            <span class="subtask-label">{highlightText(item.label, search)}</span>
            {item.model && <span class="subtask-model">{item.model}</span>}
            <span class="subtask-desc" title={item.description || item.activity}>
              {highlightText(item.activity || item.description || '—', search)}
            </span>
            {item.outputTokens > 0 && (
              <span class="subtask-tokens">↑ {item.outputTokens}</span>
            )}
          </div>
        ))}
      </div>
    </div>
  );
}
