export const PROMPT_NAME_MAX_LEN = 64;
const ILLEGAL_FILENAME_CHARS_RE = /[<>:"/\\|?*\x00-\x1f]/;

/** Validates a user-supplied custom prompt block label before it becomes `<Label>.md`. */
export function validatePromptBlockName(raw: string): string | null {
  const trimmed = raw.trim();
  if (!trimmed) {
    return 'Prompt block name cannot be empty.';
  }
  if (trimmed.length > PROMPT_NAME_MAX_LEN) {
    return `Prompt block name must be at most ${PROMPT_NAME_MAX_LEN} characters.`;
  }
  if (trimmed === '.' || trimmed === '..' || trimmed.includes('..')) {
    return 'Prompt block name cannot contain "..".';
  }
  if (ILLEGAL_FILENAME_CHARS_RE.test(trimmed)) {
    return 'Prompt block name contains illegal filename characters (< > : " / \\ | ? * or control chars).';
  }
  return null;
}

export interface PromptsChangedEventLike {
  type: string;
  scope?: string;
  working_dir?: string;
}

export interface ActivePromptsWatcherOptions {
  isVisible: () => boolean;
  getBaselineStamp: () => string;
  fetchStamp: () => Promise<string>;
  matchesEvent: (event: PromptsChangedEventLike) => boolean;
  onDiskStampChanged: (nextStamp: string) => void | Promise<void>;
  subscribeGlobalEvent: (listener: (event: PromptsChangedEventLike) => void) => () => void;
  subscribeVisibility?: (listener: () => void) => () => void;
  setTimer?: (fn: () => void, ms: number) => ReturnType<typeof setTimeout>;
  clearTimer?: (id: ReturnType<typeof setTimeout>) => void;
  baseIntervalMs?: number;
  maxIntervalMs?: number;
}

/**
 * Active-tab disk & SSE sync coordinator for the Prompts Settings pane.
 * Subscribes to `prompts_changed` events and adaptive `/api/prompts/stamp` polling
 * only while mounted and visible; pauses when hidden and tears down on stop().
 */
export function createActivePromptsWatcher(opts: ActivePromptsWatcherOptions): {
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
