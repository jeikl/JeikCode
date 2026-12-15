/** Live turn elapsed-time helpers for the WebUI chat timeline. */

function pad2(n: number): string {
  return n < 10 ? '0' + n : '' + n;
}

/**
 * Format a duration for the in-turn stopwatch.
 * Seconds stay in seconds until 60, then the unit rolls to m:ss (and h:mm:ss).
 */
export function formatTurnElapsed(ms: number): string {
  const totalSec = Math.max(0, Math.floor(ms / 1000));
  const h = Math.floor(totalSec / 3600);
  const m = Math.floor((totalSec % 3600) / 60);
  const s = totalSec % 60;
  if (h > 0) return `${h}:${pad2(m)}:${pad2(s)}`;
  if (m > 0) return `${m}:${pad2(s)}`;
  return `${s}s`;
}

/** Resume the live stopwatch from the current user-bubble timestamp.
 *  Falls back to `now` when the send time is missing or in the future so a
 *  refresh during an in-flight turn does not restart at 0s when history has
 *  the original `created_at`. */
export function resumeTurnClockEpoch(now: number, lastUserTs?: number): number {
  if (lastUserTs == null || !Number.isFinite(lastUserTs) || lastUserTs <= 0) return now;
  if (lastUserTs > now) return now;
  return lastUserTs;
}

/** Wall-clock from the user bubble to `endTs` (final answer or now). */
export function turnDurationMs(userTs?: number, endTs?: number): number | undefined {
  if (userTs == null || endTs == null) return undefined;
  if (!Number.isFinite(userTs) || !Number.isFinite(endTs)) return undefined;
  if (endTs < userTs) return undefined;
  return endTs - userTs;
}

/** Done-turn "用时": prefer user-bubble → final answer, else the stamped
 *  full-turn elapsed (never a lone last-round kernel duration when a span exists). */
export function turnTotalElapsedMs(
  userTs?: number,
  endTs?: number,
  elapsedMs?: number,
): number | undefined {
  const fromUser = turnDurationMs(userTs, endTs);
  if (fromUser && fromUser > 0) {
    if (elapsedMs != null && Number.isFinite(elapsedMs) && elapsedMs > fromUser) {
      return elapsedMs;
    }
    return fromUser;
  }
  return elapsedMs;
}

/**
 * 扫描消息序列，找出每个回合的最后一条助手消息下标（跳过末尾 system 通知），
 * 同时返回整条时间线上最后一条非 system 消息的下标，用于区分历史已结束回合与当前活跃尾部回合。
 */
export function collectTurnAssistantEnds(
  msgs: ReadonlyArray<{ role: string; systemEvent?: unknown }>,
): { lastInTurnSet: Set<number>; lastNonSystemIdx: number } {
  const lastInTurnSet = new Set<number>();
  let seenNonSystemAfter: string | undefined = undefined;
  let lastNonSystemIdx = -1;
  for (let k = msgs.length - 1; k >= 0; k--) {
    const m = msgs[k]!;
    const role = m.role;
    if (role === 'assistant') {
      if (seenNonSystemAfter === undefined || seenNonSystemAfter === 'user') {
        lastInTurnSet.add(k);
      }
    }
    // 强类型系统事件卡借用 user 槽位存储，与 system 通知同属中性旁路行，既不截断本场任务也不抢占尾行位置。
    if (role !== 'system' && !(role === 'user' && m.systemEvent != null)) {
      if (lastNonSystemIdx < 0) lastNonSystemIdx = k;
      seenNonSystemAfter = role;
    }
  }
  return { lastInTurnSet, lastNonSystemIdx };
}

/**
 * 解析单条助手消息的完成态总耗时：
 * 只有当前正在执行中的尾部非 system 行（`busy && isTailNonSystem`）才隐藏完成态耗时，
 * 已经结束的历史回合在发起新回合期间必须保留原有耗时展示。
 */
export function resolveDoneTurnElapsedMs(input: {
  isLastInTurn: boolean;
  isTailNonSystem: boolean;
  busy: boolean;
  userTs?: number;
  endTs?: number;
  elapsedMs?: number;
  elapsedAuthoritative?: boolean;
}): number | undefined {
  const { isLastInTurn, isTailNonSystem, busy, userTs, endTs, elapsedMs, elapsedAuthoritative } = input;
  if (!isLastInTurn) return undefined;
  if (busy && isTailNonSystem) return undefined;
  if (
    elapsedAuthoritative === true &&
    elapsedMs != null &&
    Number.isFinite(elapsedMs) &&
    elapsedMs >= 0
  ) {
    return elapsedMs;
  }
  return turnTotalElapsedMs(userTs, endTs, elapsedMs);
}

/** Stamp `elapsedMs` (and optional completion time) onto the latest assistant
 *  message that does not already have a duration (or overwrite with cumulative duration when `opts.overwrite` is true). */
export function stampLastAssistantElapsed<
  T extends { role: string; elapsedMs?: number; elapsedAuthoritative?: boolean; ts?: number },
>(
  msgs: T[],
  elapsedMs: number,
  finishedAt?: number,
  opts?: { overwrite?: boolean; authoritative?: boolean },
): T[] {
  for (let i = msgs.length - 1; i >= 0; i--) {
    if (msgs[i]!.role !== 'assistant') continue;
    const prevElapsed = msgs[i]!.elapsedMs;
    if (prevElapsed != null && !opts?.overwrite) return msgs;
    const next = msgs.slice();
    const nextElapsed = opts?.authoritative
      ? elapsedMs
      : prevElapsed != null
        ? Math.max(prevElapsed, elapsedMs)
        : elapsedMs;
    next[i] = {
      ...msgs[i]!,
      elapsedMs: nextElapsed,
      ...(opts?.authoritative ? { elapsedAuthoritative: true } : {}),
      ts: finishedAt ?? Date.now(),
    };
    return next;
  }
  return msgs;
}

/**
 * 为中途「立即发送」或跨轮延续的 Steer 卡片附加转向标记，确保后端落盘与刷新后仍能识别为 Steer 延续。
 */
export function composeSteerWireText(text: string): string {
  const trimmed = text.trim();
  if (trimmed.includes('[jeikcode-steer]') || /<user-query>[\s\S]*?<\/user-query>/i.test(trimmed)) {
    return text;
  }
  return trimmed ? `${trimmed}\n\n[jeikcode-steer]` : '[jeikcode-steer]';
}

/**
 * 判断一条用户消息是否为中途转向注入（Steer）消息。
 * 判定依据（任一满足即可）：
 * 1. 显式标记 isSteer === true 或带有 pendingSteerId 关联；
 * 2. 文本中包含标准转向标记 [jeikcode-steer] 或包裹在 <user-query> ... </user-query> 转向信封中。
 */
export function isSteerUserMessage(msg: {
  role?: string;
  isSteer?: boolean;
  pendingSteerId?: string;
  parts?: Array<{ kind?: string; text?: string }>;
  content?: string;
}): boolean {
  if (msg.role && msg.role !== 'user') return false;
  if (msg.isSteer === true || Boolean(msg.pendingSteerId)) return true;

  const rawText =
    msg.content ??
    msg.parts
      ?.filter((p) => p.kind === 'text')
      .map((p) => p.text)
      .join('\n') ??
    '';

  if (!rawText) return false;
  return rawText.includes('[jeikcode-steer]') || /<user-query>[\s\S]*?<\/user-query>/i.test(rawText);
}

/**
 * 寻找当前 Assistant 消息所属轮次的真正根用户提问时间戳（Root Turn User Timestamp）。
 * 遇到中途插入的 Steer 转向消息时自动向上穿透，直到找到发起该整趟任务的最初用户提问。
 * 如果没有更早的非 Steer 用户提问，则回退使用找到的最早用户提问。
 */
export function rootTurnUserTs<
  T extends {
    role: string;
    id?: string;
    ts?: number;
    /** Persisted kernel turn id (display/session detail). */
    turnId?: number;
    /** 只读根用户提问消息 UUID 外键：系统事件卡唤醒多轮后据此直接穿透回最初用户提问。 */
    turnRootMessageId?: string;
    /** 结构化系统事件标记：为真时代表该 user 槽位属于中性事件卡，不参与根计时锚点竞争。 */
    systemEvent?: unknown;
    isSteer?: boolean;
    pendingSteerId?: string;
    parts?: Array<{ kind?: string; text?: string }>;
    content?: string;
  },
>(
  msgs: T[],
  idx: number,
  opts?: {
    /**
     * `true` (default): mid-turn steers continue the SAME continuous work timer.
     * `false`: after a real turn terminal, the next user row is a NEW root even
     * when it is a steer — the previous task completed, so the timer must reset.
     */
    penetrateSteers?: boolean;
  },
): number | undefined {
  const penetrate = opts?.penetrateSteers !== false;
  const userIndices: number[] = [];
  for (let i = 0; i < idx && i < msgs.length; i++) {
    const m = msgs[i]!;
    if (m.role === 'user' && m.systemEvent == null) {
      userIndices.push(i);
    }
  }
  const explicitRootId = msgs[idx]?.turnRootMessageId;
  if (explicitRootId) {
    for (let k = userIndices.length - 1; k >= 0; k--) {
      const m = msgs[userIndices[k]!]!;
      if (m.id === explicitRootId && m.ts != null) {
        return m.ts;
      }
    }
  }
  let fallbackTs: number | undefined = undefined;
  let afterTurnId: number | undefined = msgs[idx]?.turnId;
  for (let k = userIndices.length - 1; k >= 0; k--) {
    const uIdx = userIndices[k]!;
    const m = msgs[uIdx]!;
    if (fallbackTs === undefined && m.ts != null) {
      fallbackTs = m.ts;
    }
    if (!penetrate || !isSteerUserMessage(m)) {
      return m.ts ?? fallbackTs;
    }
    // Durable boundary (survives refresh): a steer row whose persisted turn id
    // differs from the user row BELOW it belongs to a NEW turn — the previous
    // task stopped, so do not penetrate to the old root. A mid-turn steer shares
    // the turn id with the turn's root and continues the continuous timer.
    const prevIdx = k > 0 ? userIndices[k - 1]! : undefined;
    const below = prevIdx !== undefined ? msgs[prevIdx] : undefined;
    if (m.turnId != null && below?.turnId != null && m.turnId !== below.turnId) {
      return m.ts ?? fallbackTs;
    }
    const targetTurnId = m.turnId ?? afterTurnId;
    if (prevIdx !== undefined && targetTurnId != null) {
      for (let p = uIdx - 1; p > prevIdx; p--) {
        const between = msgs[p];
        if (between?.role === 'assistant' && between.turnId != null) {
          if (between.turnId !== targetTurnId) {
            return m.ts ?? fallbackTs;
          }
          afterTurnId = between.turnId;
        }
      }
    }
    if (m.turnId != null) {
      afterTurnId = m.turnId;
    }
  }
  return fallbackTs;
}


