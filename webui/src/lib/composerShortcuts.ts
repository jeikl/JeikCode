/**
 * Composer keyboard contract.
 *
 * Enter keeps its historical meaning: send (desktop) / real newline (Shift or
 * touch keyboard). Ctrl+Enter (Cmd+Enter on macOS) is the explicit
 * "queue as a pending card and steer it" shortcut: the draft never leaves the
 * composer as a normal send, it becomes a queued card whose steer action is
 * triggered right away.
 *
 * The pending card's own action buttons form a roving-focus group: Left/Right
 * move between them, Enter activates the focused one (native button behavior).
 */

export type ComposerEnterAction = 'steer-card' | 'send' | 'newline' | 'ignore';

export interface ComposerEnterEvent {
  key: string;
  defaultPrevented?: boolean;
  isComposing?: boolean;
  keyCode?: number;
  altKey?: boolean;
  ctrlKey?: boolean;
  metaKey?: boolean;
  shiftKey?: boolean;
  /** Touch keyboards emit a real newline; auto-send must never fire there. */
  mobile?: boolean;
}

/**
 * Decide what a composer Enter means.
 *
 * - Shift+Enter → newline (never intercepted)
 * - Ctrl/Cmd+Enter → 'steer-card' (works on touch keyboards too: the modifier
 *   is a deliberate act, unlike a bare Enter)
 * - Enter on a touch keyboard → newline
 * - Enter elsewhere → 'send'
 */
export function resolveComposerEnterAction(event: ComposerEnterEvent): ComposerEnterAction {
  if (event.key !== 'Enter') return 'ignore';
  if (event.defaultPrevented || event.isComposing || event.keyCode === 229) return 'ignore';
  if (event.shiftKey) return 'newline';
  if (event.ctrlKey || event.metaKey) return 'steer-card';
  if (event.mobile) return 'newline';
  return 'send';
}

/** Arrow navigation inside the pending card's action group. */
export type QueuedCardArrowAction = 'prev' | 'next' | 'first' | 'last' | 'none';

export interface QueuedCardArrowEvent {
  key: string;
  defaultPrevented?: boolean;
  isComposing?: boolean;
  altKey?: boolean;
  ctrlKey?: boolean;
  metaKey?: boolean;
}

/**
 * Map a keydown inside the card action group to a focus movement.
 * Modifier combinations stay native (browser zoom, devtools, ...).
 */
export function resolveQueuedCardArrowAction(
  event: QueuedCardArrowEvent,
): QueuedCardArrowAction {
  if (event.defaultPrevented || event.isComposing) return 'none';
  if (event.ctrlKey || event.metaKey || event.altKey) return 'none';
  if (event.key === 'ArrowLeft') return 'prev';
  if (event.key === 'ArrowRight') return 'next';
  if (event.key === 'Home') return 'first';
  if (event.key === 'End') return 'last';
  return 'none';
}

/**
 * Pick the next focused action.
 *
 * `enabled` lists the action keys that can take focus, in canonical order.
 * Movement wraps around so a keyboard user never gets stuck at an edge.
 */
export function nextActionIndex<T extends string>(
  current: T | null,
  enabled: T[],
  direction: 'prev' | 'next' | 'first' | 'last',
): T | null {
  if (enabled.length === 0) return null;
  if (direction === 'first') return enabled[0];
  if (direction === 'last') return enabled[enabled.length - 1];
  const position = current ? enabled.indexOf(current) : -1;
  if (position < 0) return direction === 'next' ? enabled[0] : enabled[enabled.length - 1];
  const offset = direction === 'next' ? 1 : -1;
  const next = (position + offset + enabled.length) % enabled.length;
  return enabled[next];
}

/**
 * Fallback when the focused action disappears (a steer turns the card into a
 * "steering" card and drops the steer button): keep the keyboard focus inside
 * the card by moving to the next action in canonical order.
 */
export function fallbackActionKey<T extends string>(
  missing: T | null,
  enabled: T[],
  order: readonly T[],
): T | null {
  if (enabled.length === 0) return null;
  if (missing) {
    const index = order.indexOf(missing);
    if (index >= 0) {
      for (let i = index + 1; i < order.length; i += 1) {
        if (enabled.includes(order[i])) return order[i];
      }
      for (let i = index - 1; i >= 0; i -= 1) {
        if (enabled.includes(order[i])) return order[i];
      }
    }
  }
  return enabled[0];
}

/**
 * True when a keydown on a focused action button should be handed back to the
 * composer: the user started typing again and must not lose the character.
 */
export function isComposerTypedKey(event: {
  key: string;
  altKey?: boolean;
  ctrlKey?: boolean;
  metaKey?: boolean;
}): boolean {
  if (event.altKey || event.ctrlKey || event.metaKey) return false;
  if (event.key.length !== 1) return false;
  // Space is the native button activation; keep it.
  return event.key !== ' ';
}

export type ComposerEscapeAction = 'cancel-card' | 'stop-and-restore' | 'arm-stop' | 'stop' | 'none';

/** 双击 Esc 停止的确认窗口，与 TUI 端 DOUBLE_ESC_UNDO_WINDOW 保持一致。 */
export const ESC_STOP_CONFIRM_WINDOW_MS = 2000;

export interface EscapeTranscriptRow {
  role: string;
  isSteer?: boolean;
  parts?: ReadonlyArray<{ kind?: string; text?: string }>;
}

/** 本轮最后一条用户消息是否为转向卡（已转向 / 未转向 / 转向中均算存在 steer 卡）。 */
export function lastUserMessageIsSteer(rows: ReadonlyArray<EscapeTranscriptRow>): boolean {
  for (let i = rows.length - 1; i >= 0; i -= 1) {
    if (rows[i]?.role === 'user') return rows[i]?.isSteer === true;
  }
  return false;
}

/** 本轮最后一条用户消息之后，模型是否已有输出（思考 / 正文 / 工具调用）。 */
export function hasModelOutputSinceLastUser(rows: ReadonlyArray<EscapeTranscriptRow>): boolean {
  let lastUserIdx = -1;
  for (let i = rows.length - 1; i >= 0; i -= 1) {
    if (rows[i]?.role === 'user') {
      lastUserIdx = i;
      break;
    }
  }
  if (lastUserIdx < 0) return false;
  for (let i = lastUserIdx + 1; i < rows.length; i += 1) {
    const row = rows[i];
    if (row?.role !== 'assistant' || !row.parts) continue;
    for (const part of row.parts) {
      if (part.kind === 'tool') return true;
      if ((part.kind === 'text' || part.kind === 'reasoning') && (part.text ?? '').trim().length > 0) {
        return true;
      }
    }
  }
  return false;
}

/** 首次按 Esc 的武装时间戳是否仍在双击确认窗口内。 */
export function isEscapeStopArmed(armedAt: number | null | undefined, now: number): boolean {
  if (typeof armedAt !== 'number') return false;
  const elapsed = now - armedAt;
  return elapsed >= 0 && elapsed <= ESC_STOP_CONFIRM_WINDOW_MS;
}

/**
 * Esc inside the composer:
 * 0. If the user disabled ESC undo, do nothing (no card cancel, no stop/restore).
 * 1. If there is a pending card in the queue, cancel the tail card.
 * 2. If no card is in the queue and the session is running (playing):
 *    - When the turn has no steer card and the model has already produced output
 *      (reasoning / text / tool), Esc means STOP: the first press arms a hint
 *      and the second press within the window stops the turn (same as clicking
 *      the red stop button) instead of restoring the last user message.
 *    - Otherwise stop and restore the last message.
 * 3. Otherwise, do nothing.
 */
export function resolveComposerEscapeAction(input: {
  defaultPrevented?: boolean;
  pendingCardCount: number;
  busy?: boolean;
  /** User preference; omitted/true keeps the historical ESC undo behavior. */
  undoEnabled?: boolean;
  /** 本轮存在 steer 卡（最后一条用户消息是转向卡）。 */
  steerCardPresent?: boolean;
  /** 本轮最后一条用户消息之后模型已有输出（思考 / 正文 / 工具）。 */
  modelOutputSinceLastUser?: boolean;
  /** 首次按 Esc 武装停止的时间戳；窗口内第二次 Esc 返回 'stop'。 */
  armedAt?: number | null;
  /** 测试注入的当前时间戳。 */
  now?: number;
}): ComposerEscapeAction {
  if (input.defaultPrevented) return 'none';
  if (input.undoEnabled === false) return 'none';
  if (input.pendingCardCount > 0) return 'cancel-card';
  if (input.busy) {
    if (input.modelOutputSinceLastUser && !input.steerCardPresent) {
      const now = input.now ?? Date.now();
      return isEscapeStopArmed(input.armedAt, now) ? 'stop' : 'arm-stop';
    }
    return 'stop-and-restore';
  }
  return 'none';
}

/**
 * Esc 停止并回退最后一轮提问的安全守卫：
 * 绝不允许把已经完成的整轮回答连同提问一起抹掉并塞回输入框。
 *
 * 拒绝回退的条件：
 * 1. 服务端权威已明确返回空闲（`serverRunning === false`）；
 * 2. 最后一条用户提问之后已经存在已结算的助手回复（带 `elapsedMs` 完成耗时徽标）。
 */
export function canEscapeRestoreLastTurn(
  messages: ReadonlyArray<{ role: string; elapsedMs?: number }>,
  opts?: { serverRunning?: boolean },
): boolean {
  if (opts?.serverRunning === false) return false;
  let lastUserIdx = -1;
  for (let i = messages.length - 1; i >= 0; i -= 1) {
    if (messages[i]?.role === 'user') {
      lastUserIdx = i;
      break;
    }
  }
  if (lastUserIdx < 0) return false;
  for (let i = lastUserIdx + 1; i < messages.length; i += 1) {
    const row = messages[i];
    if (row?.role === 'assistant' && typeof row.elapsedMs === 'number' && row.elapsedMs >= 0) {
      return false;
    }
  }
  return true;
}

/**
 * The card Esc acts on: the most recently queued one (queue tail).
 */
export function tailQueuedCard<T>(cards: T[]): T | null {
  return cards.length > 0 ? cards[cards.length - 1] : null;
}

/** True on touch-first viewports: the soft keyboard's Enter is a real newline. */
export function isMobileComposer(): boolean {
  if (typeof window === 'undefined') return false;
  return window.innerWidth <= 768 || ('ontouchstart' in window && window.innerWidth <= 1024);
}
