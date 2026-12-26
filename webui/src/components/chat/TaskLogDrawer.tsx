import { useEffect, useRef, useState } from 'preact/hooks';
import { Check, Copy, Eye, EyeOff, ScrollText, X } from 'lucide-react';
import {
  canUseStreamMux,
  getSessionTaskLog,
  isMuxFallbackActive,
  sendSessionTaskInput,
  setSessionTaskInputOwner,
  subscribeSessionTaskLog,
  TaskInputConflictError,
  TaskLogCleanedError,
  type TaskLogResponse,
} from '../../api';
import { copyTextToClipboard } from '../../lib/clipboard';
import { tokenizeLogLine } from '../../lib/logLinks';
import { looksSensitivePtyInput } from '../../lib/ptySensitive';
import { createTimelineFollow } from '../../lib/timelineFollow';
import { useT } from '../../settings';
import { showToast } from '../Toast';
import { JumpToBottomButton } from './JumpToBottomButton';
import type { OpenTaskLogPayload } from './taskActionsContext';

/** 去掉子进程日志里的 ANSI 转义序列（颜色/光标控制），避免在纯文本日志视图中露出 `[2m` 等残片。 */
function cleanTaskLogLine(raw: string): string {
  return raw
    .replace(/\u001b\][^\u0007]*(?:\u0007|\u001b\\)/g, '')
    .replace(/\u001b\[[0-9;?]*[ -/]*[@-~]/g, '')
    .replace(/\u001b[@-_]/g, '')
    .replace(/\r/g, '');
}

/**
 * 零模型 Token 消耗的任务日志视图（内嵌右侧预览区标签页 / 可选独立抽屉复用）：
 * 优先复用 `/stream/ws` 按 `(session_id, task_id)` 实时接收服务端事件驱动推送（零空轮询）；
 * 仅在 WS 不可用或旧版 daemon 未响应时做一次性 `GET /tasks/:id/log` 快照兜底。
 */
export function TaskLogPanelView({
  task,
  embedded = true,
  active: _active = true,
  reloadToken = 0,
  onClose,
}: {
  task: OpenTaskLogPayload;
  embedded?: boolean;
  active?: boolean;
  reloadToken?: number;
  onClose?: () => void;
}) {
  const t = useT();
  const [lines, setLines] = useState<string[]>([]);
  const [trailingLine, setTrailingLine] = useState<string | null>(null);
  const [totalLines, setTotalLines] = useState(0);
  const [logPath, setLogPath] = useState('');
  const [running, setRunning] = useState(false);
  const [statusLoaded, setStatusLoaded] = useState(false);
  const [loading, setLoading] = useState(false);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [showJumpBtn, setShowJumpBtn] = useState(false);
  const [copied, setCopied] = useState(false);
  const [copyingAll, setCopyingAll] = useState(false);
  const [cmdCopied, setCmdCopied] = useState(false);
  const [userInput, setUserInput] = useState('');
  const [maskOverride, setMaskOverride] = useState<boolean | null>(null);
  const [inputSending, setInputSending] = useState(false);
  const [returningToAgent, setReturningToAgent] = useState(false);
  const [inputError, setInputError] = useState<string | null>(null);
  const [inputOwner, setInputOwner] = useState<'agent' | 'user'>(
    task.inputOwner ?? (task.kind === 'user_handoff' ? 'user' : 'agent'),
  );
  const canSendUserInput =
    task.pty === true && inputOwner === 'user' && (running || !statusLoaded);
  const lockedByAgent = task.pty === true && running && inputOwner === 'agent';
  const outputTailForMask = (
    trailingLine !== null ? [...lines, trailingLine] : lines
  )
    .slice(-8)
    .join('\n');
  const autoSensitive =
    canSendUserInput && looksSensitivePtyInput(userInput, outputTailForMask);
  const effectiveMasked = maskOverride ?? autoSensitive;
  const hasNewline = userInput.includes('\n');
  const renderAsPassword = effectiveMasked && !hasNewline;
  const ownerEpochRef = useRef<number | undefined>(undefined);

  const nextLineRef = useRef(0);
  const runningRef = useRef(false);
  const linesRef = useRef<string[]>([]);
  const trailingLineRef = useRef<string | null>(null);
  const totalLinesRef = useRef(0);
  const scrollerRef = useRef<HTMLPreElement | null>(null);
  const inputRef = useRef<HTMLTextAreaElement | HTMLInputElement | null>(null);
  const restoreFocusRef = useRef(false);
  const pendingSelectionRef = useRef<{ start: number; end: number } | null>(null);
  const atBottomRef = useRef(true);
  const followRef = useRef<ReturnType<typeof createTimelineFollow> | null>(null);
  const pointerSelectingRef = useRef(false);
  const pointerDownPosRef = useRef<{ x: number; y: number } | null>(null);
  const dragSelectingRef = useRef(false);

  linesRef.current = lines;
  trailingLineRef.current = trailingLine;
  totalLinesRef.current = totalLines;

  useEffect(() => {
    const el = inputRef.current;
    if (!el || !(el instanceof HTMLTextAreaElement)) return;
    el.style.height = 'auto';
    el.style.height = `${Math.min(Math.max(el.scrollHeight, 36), 120)}px`;
  }, [userInput, canSendUserInput, renderAsPassword]);

  useEffect(() => {
    if (!canSendUserInput || !restoreFocusRef.current) return;
    restoreFocusRef.current = false;
    const el = inputRef.current;
    if (!el) return;
    if (document.activeElement !== el) {
      el.focus();
      const pending = pendingSelectionRef.current;
      pendingSelectionRef.current = null;
      const len = el.value.length;
      const start = pending ? Math.min(pending.start, len) : len;
      const end = pending ? Math.min(pending.end, len) : len;
      try {
        el.setSelectionRange(start, end);
      } catch {}
    }
  }, [renderAsPassword, canSendUserInput]);

  useEffect(() => {
    if (inputOwner === 'user' && running && task.pty === true) {
      const focusTimer = window.setTimeout(() => inputRef.current?.focus(), 0);
      return () => window.clearTimeout(focusTimer);
    }
  }, [inputOwner, running, task.pty]);

  const submitUserInput = () => {
    const text = userInput;
    if (!text.trim() || inputSending || returningToAgent || !running) return;
    setInputSending(true);
    setInputError(null);
    void sendSessionTaskInput(
      task.taskId,
      text.endsWith('\n') ? text : `${text}\n`,
      { expectedOwnerEpoch: ownerEpochRef.current, sessionId: task.sessionId },
    )
      .then((res) => {
        if (typeof res.owner_epoch === 'number') {
          ownerEpochRef.current = res.owner_epoch;
        }
        setUserInput('');
        setMaskOverride(null);
        window.setTimeout(() => inputRef.current?.focus(), 0);
      })
      .catch((err) => {
        if (err instanceof TaskInputConflictError) {
          if (typeof err.currentEpoch === 'number') {
            ownerEpochRef.current = err.currentEpoch;
          }
          if (err.currentOwner === 'agent' || err.currentOwner === 'user') {
            setInputOwner(err.currentOwner);
          } else {
            setInputOwner('agent');
          }
          setInputError(
            err.code === 'owner_changed'
              ? t('tasks.ptyOwnerChanged')
              : t('tasks.ptyInputLocked'),
          );
          return;
        }
        const message = err instanceof Error ? err.message : '';
        setInputError(
          message.includes('input_locked_by_agent')
            ? t('tasks.ptyInputLocked')
            : message.includes('owner_changed')
              ? t('tasks.ptyOwnerChanged')
              : message || t('tasks.ptySendFailed'),
        );
      })
      .finally(() => {
        setInputSending(false);
      });
  };

  const returnToAgent = () => {
    if (returningToAgent || inputSending || !running || inputOwner !== 'user') return;
    setReturningToAgent(true);
    setInputError(null);
    void setSessionTaskInputOwner(task.taskId, 'agent', task.sessionId)
      .then(() => {
        setInputOwner('agent');
      })
      .catch((err) => {
        const message = err instanceof Error ? err.message : '';
        setInputError(message || t('tasks.ptySendFailed'));
      })
      .finally(() => {
        setReturningToAgent(false);
      });
  };

  const hasSelectionInsideScroller = () => {
    const el = scrollerRef.current;
    const sel = window.getSelection();
    if (!el || !sel || sel.rangeCount === 0 || sel.isCollapsed) return false;
    const anchor = sel.anchorNode;
    const focus = sel.focusNode;
    return (anchor != null && el.contains(anchor)) || (focus != null && el.contains(focus));
  };

  const openLogLink = (e: MouseEvent, url: string) => {
    if (e.button !== 0) return;
    const dragged = dragSelectingRef.current;
    dragSelectingRef.current = false;
    const selected = window.getSelection()?.toString().trim().length ?? 0;
    if (dragged || selected > 0 || hasSelectionInsideScroller()) {
      e.preventDefault();
      return;
    }
    e.preventDefault();
    e.stopPropagation();
    try {
      window.open(url, '_blank', 'noopener,noreferrer');
    } catch {}
  };

  useEffect(() => {
    if (embedded || !onClose) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [embedded, onClose]);

  useEffect(() => {
    const follow = createTimelineFollow(atBottomRef, setShowJumpBtn);
    followRef.current = follow;
    follow.attach(scrollerRef.current);
    return () => {
      follow.dispose();
      followRef.current = null;
    };
  }, []);

  useEffect(() => {
    const releaseSelection = () => {
      pointerSelectingRef.current = false;
      pointerDownPosRef.current = null;
      const el = scrollerRef.current;
      if (!el || hasSelectionInsideScroller()) return;
      const atBottom = el.scrollHeight - el.scrollTop - el.clientHeight <= 4;
      if (atBottom) followRef.current?.jump({ smooth: false });
    };
    window.addEventListener('pointerup', releaseSelection);
    window.addEventListener('pointercancel', releaseSelection);
    window.addEventListener('blur', releaseSelection);
    return () => {
      window.removeEventListener('pointerup', releaseSelection);
      window.removeEventListener('pointercancel', releaseSelection);
      window.removeEventListener('blur', releaseSelection);
    };
  }, []);

  useEffect(() => {
    let cancelled = false;
    let reconnectTimer: number | null = null;
    let fallbackTimer: number | null = null;
    let unsubscribeWs: (() => void) | null = null;
    let receivedInitialFrame = false;
    const abort = new AbortController();

    setLines([]);
    setTrailingLine(null);
    setTotalLines(0);
    setLogPath(task.logPath ?? '');
    setRunning(false);
    setStatusLoaded(false);
    setLoading(true);
    setErrorMsg(null);
    setCopied(false);
    setCopyingAll(false);
    setCmdCopied(false);
    setUserInput('');
    setMaskOverride(null);
    setInputSending(false);
    setInputError(null);
    setInputOwner(task.inputOwner ?? (task.kind === 'user_handoff' ? 'user' : 'agent'));
    ownerEpochRef.current = undefined;
    atBottomRef.current = true;
    followRef.current?.reset();
    nextLineRef.current = 0;
    runningRef.current = false;

    const applyPage = (res: TaskLogResponse, isInitial: boolean) => {
      receivedInitialFrame = true;
      if (fallbackTimer != null) {
        window.clearTimeout(fallbackTimer);
        fallbackTimer = null;
      }
      setLoading((prev) => (prev ? false : prev));
      setStatusLoaded(true);
      setErrorMsg((prev) => (prev !== null ? null : prev));
      if (res.log_path) {
        setLogPath((prev) => (prev !== res.log_path ? res.log_path! : prev));
      }
      setTotalLines((prev) => (prev !== res.total_lines ? res.total_lines : prev));
      setRunning((prev) => (prev !== res.running ? res.running : prev));
      if (res.input_owner === 'agent' || res.input_owner === 'user') {
        setInputOwner((prev) => (prev !== res.input_owner ? res.input_owner! : prev));
      }
      if (typeof res.owner_epoch === 'number') {
        ownerEpochRef.current = res.owner_epoch;
      }
      runningRef.current = res.running;
      if (res.lines.length > 0) {
        const cleanedLines = res.lines.map(cleanTaskLogLine);
        // 仅真正选中文本时暂停自动贴底；普通点击/聚焦不应永久打断追尾。
        if (hasSelectionInsideScroller()) {
          followRef.current?.pause();
        }
        setLines((prev) => (isInitial ? cleanedLines : [...prev, ...cleanedLines]));
      }
      if (res.trailing_line !== undefined) {
        const nextTrailing =
          res.trailing_line !== null ? cleanTaskLogLine(res.trailing_line) : null;
        if (nextTrailing !== trailingLineRef.current && hasSelectionInsideScroller()) {
          followRef.current?.pause();
        }
        setTrailingLine((prev) => (prev !== nextTrailing ? nextTrailing : prev));
      }
      nextLineRef.current = Math.max(nextLineRef.current, res.next_after_line);
    };

    // 单次 HTTP 快照兜底（仅 WS 不可用或旧版 daemon 未响应首帧时执行一次，不再轮询）。
    const fetchOneShotSnapshot = async () => {
      let cursor = nextLineRef.current;
      let isInitial = !receivedInitialFrame;
      try {
        for (let step = 0; step < 50 && !cancelled; step += 1) {
          const res = await getSessionTaskLog(task.taskId, {
            afterLine: cursor,
            limit: 400,
            sessionId: task.sessionId,
            signal: abort.signal,
            timeoutMs: 15_000,
          });
          if (cancelled) return;
          applyPage(res, isInitial);
          isInitial = false;
          const prevCursor = cursor;
          cursor = Math.max(cursor, res.next_after_line);
          const completeTotal = res.total_lines - (res.trailing_line ? 1 : 0);
          if (res.lines.length === 0 || cursor <= prevCursor || cursor >= completeTotal) {
            break;
          }
        }
      } catch (err) {
        if (cancelled || (err instanceof DOMException && err.name === 'AbortError')) return;
        setLoading(false);
        setStatusLoaded(true);
        if (err instanceof TaskLogCleanedError) {
          if (err.logPath) setLogPath(err.logPath);
          setErrorMsg(t('tasks.drawerLogCleaned'));
          return;
        }
        setErrorMsg(err instanceof Error && err.message ? err.message : t('tasks.drawerError'));
      }
    };

    const startWsSubscription = () => {
      if (cancelled) return;
      if (!task.sessionId || !canUseStreamMux() || isMuxFallbackActive()) {
        void fetchOneShotSnapshot();
        return;
      }
      if (!receivedInitialFrame && fallbackTimer == null) {
        // 兼容旧版 daemon（可能忽略 subscribe_task_log）：超时未收首帧时单次拉取快照。
        fallbackTimer = window.setTimeout(() => {
          fallbackTimer = null;
          if (!cancelled && !receivedInitialFrame) {
            void fetchOneShotSnapshot();
          }
        }, 1200);
      }
      unsubscribeWs = subscribeSessionTaskLog({
        sessionId: task.sessionId,
        taskId: task.taskId,
        afterLine: nextLineRef.current,
        onFrame: (frame) => {
          if (cancelled) return;
          if (frame.code === 'log_cleaned') {
            if (fallbackTimer != null) {
              window.clearTimeout(fallbackTimer);
              fallbackTimer = null;
            }
            setLoading(false);
            setStatusLoaded(true);
            setRunning(false);
            runningRef.current = false;
            if (frame.log_path) setLogPath(frame.log_path);
            setErrorMsg(t('tasks.drawerLogCleaned'));
            return;
          }
          if (frame.code === 'task_not_found') {
            if (fallbackTimer != null) {
              window.clearTimeout(fallbackTimer);
              fallbackTimer = null;
            }
            setLoading(false);
            setStatusLoaded(true);
            setRunning(false);
            runningRef.current = false;
            setErrorMsg(t('tasks.drawerError'));
            return;
          }
          if (frame.data) {
            const wasInitial = !receivedInitialFrame;
            applyPage(frame.data, wasInitial);
          }
          if (frame.ended && !receivedInitialFrame) {
            if (fallbackTimer != null) {
              window.clearTimeout(fallbackTimer);
              fallbackTimer = null;
            }
            setLoading(false);
            setStatusLoaded(true);
          }
        },
        onDrop: (err) => {
          if (cancelled) return;
          unsubscribeWs = null;
          if (err && err.name === 'MuxUnavailableError') {
            void fetchOneShotSnapshot();
            return;
          }
          // 连接瞬断时仅在任务仍在运行时自动重订推送，绝不退回高频轮询。
          if (!receivedInitialFrame || runningRef.current) {
            reconnectTimer = window.setTimeout(() => {
              reconnectTimer = null;
              if (!cancelled) startWsSubscription();
            }, 1000);
          }
        },
      });
    };

    startWsSubscription();

    return () => {
      cancelled = true;
      abort.abort();
      if (reconnectTimer != null) window.clearTimeout(reconnectTimer);
      if (fallbackTimer != null) window.clearTimeout(fallbackTimer);
      if (unsubscribeWs) {
        unsubscribeWs();
        unsubscribeWs = null;
      }
    };
  }, [task.taskId, task.sessionId, reloadToken]);

  useEffect(() => {
    if (pointerSelectingRef.current || hasSelectionInsideScroller()) return;
    followRef.current?.changed();
  }, [lines, trailingLine, loading, errorMsg]);

  const kindClass =
    task.pty === true
      ? 'agent-pty'
      : task.kind === 'detached_service'
        ? 'detached'
        : task.kind === 'user_handoff'
          ? 'handoff'
          : 'promoted';
  const effectiveOwner: 'agent' | 'user' =
    task.kind === 'user_handoff'
      ? 'user'
      : task.pty === true
        ? inputOwner
        : task.owner === 'user'
          ? 'user'
          : 'agent';
  const ownerLabel = t(
    effectiveOwner === 'user' ? 'systemEvent.owner.user' : 'systemEvent.owner.agent',
  );
  const kindLabel = t(
    kindClass === 'agent-pty'
      ? effectiveOwner === 'user'
        ? 'systemEvent.owner.user'
        : 'systemEvent.owner.agent'
      : kindClass === 'detached'
        ? 'systemEvent.kind.detachedService'
        : kindClass === 'handoff'
          ? 'systemEvent.kind.userHandoff'
          : 'systemEvent.kind.promotedForeground',
  );

  const handleCopyAllLogs = () => {
    if (copyingAll) return;
    const loadedLines = linesRef.current;
    const currentTrailing = trailingLineRef.current;
    const loadedAll =
      currentTrailing !== null ? [...loadedLines, currentTrailing] : loadedLines;
    const completeTotal = Math.max(
      totalLinesRef.current - (currentTrailing !== null ? 1 : 0),
      loadedLines.length,
    );
    if (nextLineRef.current >= completeTotal && loadedAll.length > 0) {
      void copyTextToClipboard(loadedAll.join('\n')).then((ok) => {
        if (!ok) {
          showToast(t('copy.failed'), 'error');
          return;
        }
        setCopied(true);
        window.setTimeout(() => setCopied(false), 1200);
      });
      return;
    }

    setCopyingAll(true);
    void (async () => {
      try {
        const collected = [...loadedLines];
        let cursor = nextLineRef.current;
        let expectedTotal = completeTotal;
        let finalTrailing: string | null = currentTrailing;
        for (let step = 0; step < 50 && (step === 0 || cursor < expectedTotal); step += 1) {
          const page = await getSessionTaskLog(task.taskId, {
            afterLine: cursor,
            limit: 2000,
            sessionId: task.sessionId,
          });
          if (page.trailing_line !== undefined) {
            finalTrailing =
              page.trailing_line !== null ? cleanTaskLogLine(page.trailing_line) : null;
          }
          const pageCompleteTotal =
            page.total_lines - (page.trailing_line ? 1 : 0);
          expectedTotal = Math.max(expectedTotal, pageCompleteTotal);
          if (page.lines.length === 0 || page.next_after_line <= cursor) break;
          collected.push(...page.lines.map(cleanTaskLogLine));
          cursor = page.next_after_line;
          if (cursor >= expectedTotal) break;
        }
        if (finalTrailing !== null) {
          collected.push(finalTrailing);
        }
        const ok = await copyTextToClipboard(collected.join('\n'));
        if (!ok) {
          showToast(t('copy.failed'), 'error');
          return;
        }
        setCopied(true);
        window.setTimeout(() => setCopied(false), 1200);
      } catch {
        showToast(t('copy.failed'), 'error');
      } finally {
        setCopyingAll(false);
      }
    })();
  };

  const handleCopyCommand = () => {
    const cmdText = task.command?.trim();
    if (!cmdText) return;
    void copyTextToClipboard(cmdText).then((ok) => {
      if (!ok) {
        showToast(t('copy.failed'), 'error');
        return;
      }
      setCmdCopied(true);
      window.setTimeout(() => setCmdCopied(false), 1200);
    });
  };

  const handleUserInputKeyDown = (e: KeyboardEvent) => {
    if (e.key === 'Enter' && !e.isComposing) {
      if (e.ctrlKey || e.metaKey) {
        e.preventDefault();
        returnToAgent();
        return;
      }
      if (!e.shiftKey) {
        e.preventDefault();
        submitUserInput();
      }
    }
  };

  const handleToggleMask = () => {
    const el = inputRef.current;
    if (el) {
      pendingSelectionRef.current = {
        start: el.selectionStart ?? el.value.length,
        end: el.selectionEnd ?? el.value.length,
      };
      restoreFocusRef.current = document.activeElement === el;
    }
    setMaskOverride(!renderAsPassword);
  };

  const handleUserInputChange = (el: HTMLTextAreaElement | HTMLInputElement) => {
    const nextValue = el.value;
    pendingSelectionRef.current = {
      start: el.selectionStart ?? nextValue.length,
      end: el.selectionEnd ?? nextValue.length,
    };
    const nextAuto = looksSensitivePtyInput(nextValue, outputTailForMask);
    const nextRenderAsPassword =
      (maskOverride ?? nextAuto) && !nextValue.includes('\n');
    if (nextRenderAsPassword !== renderAsPassword && document.activeElement === el) {
      restoreFocusRef.current = true;
    }
    setUserInput(nextValue);
  };

  const renderLogLine = (line: string, key: string | number, prefixNewline: boolean) => (
    <span class="task-log-line" key={key}>
      {prefixNewline ? '\n' : ''}
      {tokenizeLogLine(line).map((segment, segIdx) =>
        segment.kind === 'link' ? (
          <a
            key={segIdx}
            class="task-log-link"
            href={segment.url}
            target="_blank"
            rel="noopener noreferrer"
            draggable={false}
            title={`${segment.url} (${t('preview.clickToOpenExternal')})`}
            onClick={(e) => openLogLink(e, segment.url)}
          >
            {segment.text}
          </a>
        ) : (
          segment.text
        ),
      )}
    </span>
  );

  const innerContent = (
    <div
      class={embedded ? 'task-log-panel-view' : 'task-log-drawer'}
      onClick={embedded ? undefined : (e) => e.stopPropagation()}
      dir="auto"
    >
      <div class={'task-log-drawer-header' + (embedded ? ' is-embedded' : '')}>
        <div class="task-log-drawer-title-row">
          {!embedded && (
            <>
              <span class="task-log-drawer-icon" aria-hidden="true">
                <ScrollText size={16} />
              </span>
              <span class="task-log-drawer-title">{t('tasks.drawerTitle')}</span>
            </>
          )}
          <span class={'task-log-drawer-badge kind-' + kindClass}>
            <span
              class={'task-kind-dot kind-' + kindClass}
              aria-hidden="true"
            />
            <span class="notranslate" translate={false}>{task.taskId}</span>
          </span>
          <span class={'task-log-drawer-kind kind-' + kindClass}>{kindLabel}</span>

          <span
            class={
              'task-log-drawer-state' +
              (running ? ' is-live' : statusLoaded ? ' is-exited' : '')
            }
          >
            {!statusLoaded
              ? t('tasks.drawerLoading')
              : running
                ? t('tasks.drawerLive')
                : t('tasks.drawerExited')}
          </span>
          <span class="task-log-drawer-lines-count">
            {t('tasks.drawerLinesCount', {
              count: String(totalLines || lines.length + (trailingLine !== null ? 1 : 0)),
            })}
          </span>
        </div>
        <div class="task-log-drawer-actions">
          <button
            type="button"
            class={'task-log-drawer-btn is-icon' + (copied ? ' is-copied' : '')}
            disabled={copyingAll || (lines.length === 0 && trailingLine === null && totalLines === 0)}
            title={copied ? t('tasks.drawerCopied') : t('tasks.drawerCopy')}
            aria-label={copied ? t('tasks.drawerCopied') : t('tasks.drawerCopy')}
            onClick={handleCopyAllLogs}
          >
            {copied ? <Check size={13} /> : <Copy size={13} />}
          </button>
          {!embedded && onClose && (
            <button
              type="button"
              class="task-log-drawer-close"
              onClick={onClose}
              aria-label={t('tasks.drawerClose')}
              title={t('tasks.drawerClose')}
            >
              <X size={16} />
            </button>
          )}
        </div>
      </div>
      {(task.command || logPath) && (
        <div class="task-log-drawer-meta notranslate" translate={false} dir="auto">
          {task.command && (
            <div class="task-log-drawer-cmd-row">
              <div class="task-log-drawer-cmd-scroll" tabIndex={0}>
                <div class="task-log-drawer-cmd">{task.command}</div>
              </div>
              <button
                type="button"
                class={'task-log-drawer-cmd-copy' + (cmdCopied ? ' is-copied' : '')}
                title={cmdCopied ? t('tasks.drawerCopied') : t('systemEvent.copyCommand')}
                aria-label={cmdCopied ? t('tasks.drawerCopied') : t('systemEvent.copyCommand')}
                onClick={handleCopyCommand}
              >
                {cmdCopied ? <Check size={12} /> : <Copy size={12} />}
              </button>
            </div>
          )}
          {logPath && <div class="task-log-drawer-path">{logPath}</div>}
        </div>
      )}
      <div class="task-log-body-wrap">
        <pre
          ref={scrollerRef}
          class="task-log-drawer-body notranslate"
          translate={false}
          dir="auto"
          onPointerDown={(e) => {
            if (e.button === 0) {
              pointerSelectingRef.current = true;
              pointerDownPosRef.current = { x: e.clientX, y: e.clientY };
              dragSelectingRef.current = false;
            }
          }}
          onPointerMove={(e) => {
            const down = pointerDownPosRef.current;
            if (
              down &&
              (e.buttons & 1) !== 0 &&
              (Math.abs(e.clientX - down.x) > 4 || Math.abs(e.clientY - down.y) > 4)
            ) {
              dragSelectingRef.current = true;
            }
          }}
        >
          {loading ? (
            <span class="task-log-drawer-placeholder">{t('tasks.drawerLoading')}</span>
          ) : errorMsg ? (
            <span class="task-log-drawer-error">{errorMsg}</span>
          ) : lines.length === 0 && trailingLine === null ? (
            <span class="task-log-drawer-placeholder">{t('tasks.drawerEmpty')}</span>
          ) : (
            <>
              {lines.map((line, idx) => renderLogLine(line, idx, idx > 0))}
              {trailingLine !== null &&
                renderLogLine(trailingLine, 'trailing', lines.length > 0)}
            </>
          )}
        </pre>
        <JumpToBottomButton
          visible={showJumpBtn}
          busy={running}
          onClick={() => {
            window.getSelection()?.removeAllRanges();
            pointerSelectingRef.current = false;
            followRef.current?.jump({ smooth: true });
          }}
        />
      </div>
      {lockedByAgent && (
        <div class="task-log-input-locked">
          <span
            class="task-log-input-owner-bubble is-locked"
            aria-label={t('tasks.ptyAiControl')}
            title={t('tasks.ptyAiControl')}
          >
            <span class="task-log-input-owner-dot" aria-hidden="true" />
            <span class="task-log-input-owner-text">{t('tasks.ptyAiControl')}</span>
          </span>
          {inputError && <div class="task-log-input-error">{inputError}</div>}
        </div>
      )}
      {canSendUserInput && (
        <form
          class="task-log-input-bar"
          onSubmit={(e) => {
            e.preventDefault();
            submitUserInput();
          }}
        >
          <div class="task-log-input-hint">{t('tasks.ptyInputHint')}</div>
          <div class="task-log-input-field-wrap">
            {renderAsPassword ? (
              <input
                ref={(el) => {
                  inputRef.current = el;
                }}
                type="password"
                class="task-log-input-field has-mask-toggle notranslate"
                translate={false}
                dir="auto"
                autoComplete="new-password"
                spellcheck={false}
                value={userInput}
                disabled={inputSending || returningToAgent || !running}
                placeholder={t('tasks.ptyInputPlaceholder')}
                aria-label={t('tasks.ptyInputPlaceholder')}
                onInput={(e) =>
                  handleUserInputChange(e.currentTarget as HTMLInputElement)
                }
                onKeyDown={handleUserInputKeyDown}
              />
            ) : (
              <textarea
                ref={(el) => {
                  inputRef.current = el;
                }}
                rows={1}
                class={
                  'task-log-input-field notranslate' +
                  (!hasNewline ? ' has-mask-toggle' : '')
                }
                translate={false}
                dir="auto"
                autoComplete="off"
                spellcheck={false}
                value={userInput}
                disabled={inputSending || returningToAgent || !running}
                placeholder={t('tasks.ptyInputPlaceholder')}
                aria-label={t('tasks.ptyInputPlaceholder')}
                onInput={(e) =>
                  handleUserInputChange(e.currentTarget as HTMLTextAreaElement)
                }
                onKeyDown={handleUserInputKeyDown}
              />
            )}
            {!hasNewline && (
              <button
                type="button"
                class="task-log-input-mask-toggle"
                disabled={inputSending || returningToAgent || !running}
                aria-pressed={renderAsPassword}
                aria-label={
                  renderAsPassword
                    ? t('tasks.ptyShowInput')
                    : t('tasks.ptyHideInput')
                }
                title={
                  renderAsPassword
                    ? t('tasks.ptyShowInput')
                    : t('tasks.ptyHideInput')
                }
                onMouseDown={(e) => e.preventDefault()}
                onClick={handleToggleMask}
              >
                {renderAsPassword ? <Eye size={14} /> : <EyeOff size={14} />}
              </button>
            )}
          </div>
          <button
            type="submit"
            class="task-log-input-send"
            disabled={inputSending || returningToAgent || !running || !userInput.trim()}
          >
            {inputSending ? t('tasks.ptySending') : t('tasks.ptySend')}
          </button>
          <button
            type="button"
            class="task-log-input-return"
            disabled={inputSending || returningToAgent || !running}
            onClick={returnToAgent}
          >
            {returningToAgent ? t('tasks.ptyReturning') : t('tasks.ptyReturnToAgent')}
          </button>
          {inputError && <div class="task-log-input-error">{inputError}</div>}
        </form>
      )}
    </div>
  );

  if (embedded) return innerContent;

  return (
    <div
      class="task-log-drawer-backdrop"
      role="dialog"
      aria-modal="true"
      aria-label={t('tasks.drawerTitle')}
      onClick={onClose}
    >
      {innerContent}
    </div>
  );
}

export function TaskLogDrawer({
  task,
  onClose,
}: {
  task: OpenTaskLogPayload | null;
  onClose: () => void;
}) {
  if (!task) return null;
  return <TaskLogPanelView task={task} embedded={false} onClose={onClose} />;
}
