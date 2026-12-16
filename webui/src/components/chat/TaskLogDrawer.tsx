import { useEffect, useRef, useState } from 'preact/hooks';
import { Check, Copy, ScrollText, X } from 'lucide-react';
import { getSessionTaskLog } from '../../api';
import { copyTextToClipboard } from '../../lib/clipboard';
import { createTimelineFollow } from '../../lib/timelineFollow';
import { useT } from '../../settings';
import { showToast } from '../Toast';
import { JumpToBottomButton } from './JumpToBottomButton';
import type { OpenTaskLogPayload } from './taskActionsContext';

/**
 * 零模型 Token 消耗的任务日志视图（内嵌右侧预览区标签页 / 可选独立抽屉复用）：
 * 通过 `GET /tasks/:id/log?after_line=...` 增量分页轮询，默认贴底自动追尾；上滑自动暂停，回到底部或点按钮恢复。
 */
export function TaskLogPanelView({
  task,
  embedded = true,
  active = true,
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
  const [totalLines, setTotalLines] = useState(0);
  const [logPath, setLogPath] = useState('');
  const [running, setRunning] = useState(false);
  const [loading, setLoading] = useState(false);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [showJumpBtn, setShowJumpBtn] = useState(false);
  const [copied, setCopied] = useState(false);

  const nextLineRef = useRef(0);
  const runningRef = useRef(false);
  const scrollerRef = useRef<HTMLPreElement | null>(null);
  const atBottomRef = useRef(true);
  const followRef = useRef<ReturnType<typeof createTimelineFollow> | null>(null);
  const pointerSelectingRef = useRef(false);

  const hasSelectionInsideScroller = () => {
    const el = scrollerRef.current;
    const sel = window.getSelection();
    if (!el || !sel || sel.rangeCount === 0 || sel.isCollapsed) return false;
    const anchor = sel.anchorNode;
    const focus = sel.focusNode;
    return (anchor != null && el.contains(anchor)) || (focus != null && el.contains(focus));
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
    let pollTimer: number | null = null;
    const abort = new AbortController();

    setLines([]);
    setTotalLines(0);
    setLogPath(task.logPath ?? '');
    setRunning(false);
    setLoading(true);
    setErrorMsg(null);
    atBottomRef.current = true;
    followRef.current?.reset();
    nextLineRef.current = 0;
    runningRef.current = false;

    const fetchChunk = async (isInitial: boolean) => {
      try {
        const res = await getSessionTaskLog(task.taskId, {
          afterLine: nextLineRef.current,
          limit: 400,
          sessionId: task.sessionId,
          signal: abort.signal,
        });
        if (cancelled) return;
        setLoading((prev) => (prev ? false : prev));
        setErrorMsg((prev) => (prev !== null ? null : prev));
        if (res.log_path) {
          setLogPath((prev) => (prev !== res.log_path ? res.log_path! : prev));
        }
        setTotalLines((prev) => (prev !== res.total_lines ? res.total_lines : prev));
        setRunning((prev) => (prev !== res.running ? res.running : prev));
        runningRef.current = res.running;
        if (res.lines.length > 0) {
          // 用户在选中复制日志期间暂停自动贴底，避免流式新行拉扯视口与选区。
          if (pointerSelectingRef.current || hasSelectionInsideScroller()) {
            followRef.current?.pause();
          }
          setLines((prev) => (isInitial ? res.lines : [...prev, ...res.lines]));
        }
        nextLineRef.current = Math.max(nextLineRef.current, res.next_after_line);
        if (res.running && active) {
          pollTimer = window.setTimeout(() => {
            if (!cancelled) void fetchChunk(false);
          }, 1500);
        }
      } catch (err) {
        if (cancelled || (err instanceof DOMException && err.name === 'AbortError')) return;
        setLoading(false);
        setErrorMsg(err instanceof Error && err.message ? err.message : t('tasks.drawerError'));
      }
    };

    void fetchChunk(true);

    return () => {
      cancelled = true;
      abort.abort();
      if (pollTimer != null) window.clearTimeout(pollTimer);
    };
  }, [task.taskId, task.sessionId, reloadToken, active]);

  useEffect(() => {
    if (pointerSelectingRef.current || hasSelectionInsideScroller()) return;
    followRef.current?.changed();
  }, [lines, loading, errorMsg]);

  const isDetached = task.kind === 'detached_service';
  const fullText = lines.join('\n');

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
          <span
            class={'task-log-drawer-badge kind-' + (isDetached ? 'detached' : 'promoted')}
          >
            <span
              class={'task-kind-dot kind-' + (isDetached ? 'detached' : 'promoted')}
              aria-hidden="true"
            />
            <span class="notranslate" translate={false}>{task.taskId}</span>
          </span>
          <span class={'task-log-drawer-state' + (running ? ' is-live' : ' is-exited')}>
            {running ? t('tasks.drawerLive') : t('tasks.drawerExited')}
          </span>
          <span class="task-log-drawer-lines-count">
            {t('tasks.drawerLinesCount', { count: String(totalLines || lines.length) })}
          </span>
        </div>
        <div class="task-log-drawer-actions">
          <button
            type="button"
            class={'task-log-drawer-btn is-icon' + (copied ? ' is-copied' : '')}
            disabled={lines.length === 0}
            title={copied ? t('tasks.drawerCopied') : t('tasks.drawerCopy')}
            aria-label={copied ? t('tasks.drawerCopied') : t('tasks.drawerCopy')}
            onClick={() => {
              void copyTextToClipboard(fullText).then((ok) => {
                if (!ok) {
                  showToast(t('copy.failed'), 'error');
                  return;
                }
                setCopied(true);
                window.setTimeout(() => setCopied(false), 1200);
              });
            }}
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
          {task.command && <div class="task-log-drawer-cmd">{task.command}</div>}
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
            if (e.button === 0) pointerSelectingRef.current = true;
          }}
        >
          {loading ? (
            <span class="task-log-drawer-placeholder">{t('tasks.drawerLoading')}</span>
          ) : errorMsg ? (
            <span class="task-log-drawer-error">{errorMsg}</span>
          ) : lines.length === 0 ? (
            <span class="task-log-drawer-placeholder">{t('tasks.drawerEmpty')}</span>
          ) : (
            lines.map((line, idx) => (
              <span class="task-log-line" key={idx}>
                {idx > 0 ? '\n' : ''}
                {line}
              </span>
            ))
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
