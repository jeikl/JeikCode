export const PROMPT_NAME_MAX_LEN = 64;
const ILLEGAL_FILENAME_CHARS_RE = /[<>:"/\\|?*\x00-\x1f]/;
const WINDOWS_RESERVED_STEMS = new Set([
  'CON',
  'PRN',
  'AUX',
  'NUL',
  'COM1',
  'COM2',
  'COM3',
  'COM4',
  'COM5',
  'COM6',
  'COM7',
  'COM8',
  'COM9',
  'LPT1',
  'LPT2',
  'LPT3',
  'LPT4',
  'LPT5',
  'LPT6',
  'LPT7',
  'LPT8',
  'LPT9',
]);

export type PromptBlockNameIssue =
  | 'emptyOrDot'
  | 'tooLong'
  | 'trailingOrDoubleDot'
  | 'reservedWindows'
  | 'illegalChars';

/** Returns a structured validation issue key for a custom prompt block label (aligned with Rust backend). */
export function validatePromptBlockNameIssue(raw: string): PromptBlockNameIssue | null {
  const trimmed = raw.trim();
  if (!trimmed || trimmed === '.' || trimmed === '..') {
    return 'emptyOrDot';
  }
  if (trimmed.length > PROMPT_NAME_MAX_LEN) {
    return 'tooLong';
  }
  if (trimmed.endsWith('.') || trimmed.includes('..')) {
    return 'trailingOrDoubleDot';
  }
  const stem = trimmed.split('.')[0]!.trim().toUpperCase();
  if (WINDOWS_RESERVED_STEMS.has(stem)) {
    return 'reservedWindows';
  }
  if (ILLEGAL_FILENAME_CHARS_RE.test(trimmed)) {
    return 'illegalChars';
  }
  return null;
}

const PROMPT_NAME_ISSUE_MESSAGES: Record<PromptBlockNameIssue, string> = {
  emptyOrDot: "Prompt block name cannot be empty, '.', or '..'.",
  tooLong: `Prompt block name must be at most ${PROMPT_NAME_MAX_LEN} characters.`,
  trailingOrDoubleDot: "Prompt block name cannot end with '.' or contain '..'.",
  reservedWindows: 'Prompt block name cannot be a Windows reserved device name.',
  illegalChars: 'Prompt block name contains illegal filename characters (< > : " / \\ | ? * or control chars).',
};

/** Validates a user-supplied custom prompt block label before it becomes `<Label>.md` (aligned with Rust backend). */
export function validatePromptBlockName(raw: string): string | null {
  const issue = validatePromptBlockNameIssue(raw);
  return issue ? PROMPT_NAME_ISSUE_MESSAGES[issue] : null;
}

/** Checks case-insensitive duplicate prompt block labels (matching Rust `save_prompts_config_in`). */
export function findDuplicatePromptLabel(labels: ReadonlyArray<string>): string | null {
  const seen = new Set<string>();
  for (const raw of labels) {
    const clean = raw.trim();
    const key = clean.toLowerCase();
    if (!key) continue;
    if (seen.has(key)) return clean;
    seen.add(key);
  }
  return null;
}

export interface EditorHistorySnapshot {
  value: string;
  selStart: number;
  selEnd: number;
}

export interface EditorUndoState {
  stack: EditorHistorySnapshot[];
  index: number;
}

const MAX_EDITOR_HISTORY = 150;

export function createEditorUndoState(initialValue: string): EditorUndoState {
  return {
    stack: [{ value: initialValue, selStart: 0, selEnd: 0 }],
    index: 0,
  };
}

export function pushEditorUndoState(
  state: EditorUndoState,
  value: string,
  selStart: number,
  selEnd: number,
): EditorUndoState {
  const cur = state.stack[state.index];
  if (cur && cur.value === value) return state;
  const trimmed = state.stack.slice(0, state.index + 1);
  trimmed.push({ value, selStart, selEnd });
  const over = trimmed.length - MAX_EDITOR_HISTORY;
  const nextStack = over > 0 ? trimmed.slice(over) : trimmed;
  return {
    stack: nextStack,
    index: nextStack.length - 1,
  };
}

export function stepEditorUndoState(
  state: EditorUndoState,
  delta: -1 | 1,
): { nextState: EditorUndoState; entry: EditorHistorySnapshot | null } {
  const nextIndex = state.index + delta;
  if (nextIndex < 0 || nextIndex >= state.stack.length) {
    return { nextState: state, entry: null };
  }
  return {
    nextState: { stack: state.stack, index: nextIndex },
    entry: state.stack[nextIndex] || null,
  };
}

export interface PromptsChangedEventLike {
  type: string;
  scope?: string;
  working_dir?: string | null;
}

export interface ActiveStampWatcherOptions<TEvent extends { type: string } = PromptsChangedEventLike> {
  isVisible: () => boolean;
  getBaselineStamp: () => string;
  fetchStamp: () => Promise<string>;
  matchesEvent: (event: TEvent) => boolean;
  onDiskStampChanged: (nextStamp: string) => void | Promise<void>;
  subscribeGlobalEvent: (listener: (event: TEvent) => void) => () => void;
  subscribeVisibility?: (listener: () => void) => () => void;
  setTimer?: (fn: () => void, ms: number) => ReturnType<typeof setTimeout>;
  clearTimer?: (id: ReturnType<typeof setTimeout>) => void;
  baseIntervalMs?: number;
  maxIntervalMs?: number;
}

export type ActivePromptsWatcherOptions = ActiveStampWatcherOptions<PromptsChangedEventLike>;

/**
 * 统一的激活页签磁盘指纹与 SSE/WS 协调器（供 Prompts、MCP、Skills 复用）：
 * 仅在组件挂载且页面可见时启用自适应退避轮询，隐藏时自动暂停，卸载时彻底释放监听与定时器。
 */
export function createActiveStampWatcher<TEvent extends { type: string } = PromptsChangedEventLike>(
  opts: ActiveStampWatcherOptions<TEvent>,
): {
  stop: () => void;
  checkNow: () => Promise<void>;
} {
  const baseMs = opts.baseIntervalMs ?? 2500;
  const maxMs = opts.maxIntervalMs ?? 12000;
  const setTimer = opts.setTimer ?? ((fn, ms) => globalThis.setTimeout(fn, ms));
  const clearTimer = opts.clearTimer ?? ((id) => globalThis.clearTimeout(id));

  let stopped = false;
  let inFlight = false;
  let currentIntervalMs = baseMs;
  let timerId: ReturnType<typeof setTimeout> | null = null;

  const cancelScheduled = () => {
    if (timerId !== null) {
      clearTimer(timerId);
      timerId = null;
    }
  };

  const scheduleNext = () => {
    cancelScheduled();
    if (stopped || !opts.isVisible()) return;
    timerId = setTimer(() => {
      timerId = null;
      void pollOnce();
    }, currentIntervalMs);
  };

  const pollOnce = async () => {
    if (stopped || inFlight || !opts.isVisible()) return;
    inFlight = true;
    try {
      const nextStamp = await opts.fetchStamp();
      if (stopped) return;
      const baseline = opts.getBaselineStamp();
      if (nextStamp && baseline && nextStamp !== baseline) {
        currentIntervalMs = baseMs;
        await opts.onDiskStampChanged(nextStamp);
      } else {
        currentIntervalMs = Math.min(maxMs, Math.round(currentIntervalMs * 1.5));
      }
    } catch {
      currentIntervalMs = Math.min(maxMs, Math.round(currentIntervalMs * 1.5));
    } finally {
      inFlight = false;
      scheduleNext();
    }
  };

  const unsubSse = opts.subscribeGlobalEvent((event) => {
    if (stopped || !opts.isVisible()) return;
    if (!opts.matchesEvent(event)) return;
    currentIntervalMs = baseMs;
    void pollOnce();
  });

  const unsubVis = opts.subscribeVisibility
    ? opts.subscribeVisibility(() => {
        if (stopped) return;
        if (opts.isVisible()) {
          currentIntervalMs = baseMs;
          void pollOnce();
        } else {
          cancelScheduled();
        }
      })
    : typeof document !== 'undefined'
      ? (() => {
          const handler = () => {
            if (stopped) return;
            if (opts.isVisible()) {
              currentIntervalMs = baseMs;
              void pollOnce();
            } else {
              cancelScheduled();
            }
          };
          document.addEventListener('visibilitychange', handler);
          return () => document.removeEventListener('visibilitychange', handler);
        })()
      : () => {};

  if (opts.isVisible()) {
    scheduleNext();
  }

  return {
    stop() {
      stopped = true;
      cancelScheduled();
      unsubSse();
      unsubVis();
    },
    checkNow: pollOnce,
  };
}

/** Kept as a compatibility alias for Prompts tests/callers. */
export function createActivePromptsWatcher(opts: ActivePromptsWatcherOptions) {
  return createActiveStampWatcher(opts);
}
