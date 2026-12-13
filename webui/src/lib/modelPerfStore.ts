import type { SSEEvent } from '../api';
import { isCancelledChatStopReason } from './chatTerminal.ts';

const TICK_MS = 100;

export type ModelPerfPhase = 'idle' | 'waiting' | 'streaming' | 'done';

export interface ModelPerfSnapshot {
  ttftMs: number | null;
  tps: number | null;
  phase: ModelPerfPhase;
}

export const EMPTY_MODEL_PERF: ModelPerfSnapshot = {
  ttftMs: null,
  tps: null,
  phase: 'idle',
};

interface ModelPerfState {
  snapshot: ModelPerfSnapshot;
  startedAt: number | null;
  waitingMs: number | null;
  /** 同一个用户回合内，上一次模型请求的指标；仅用于工具轮等待期展示。 */
  fallback: ModelPerfSnapshot | null;
  /** 上一个正常完成用户回合的指标；新回合取消时恢复它。 */
  completed: ModelPerfSnapshot | null;
  /** 当前用户回合是否已开始；工具轮不能把半成品提升为 completed。 */
  turnActive: boolean;
  /** 本地已取消：忽略终态前迟到的半成品性能帧，直到新回合。 */
  cancelled: boolean;
  /** 每次输入事件递增（不含本地 ticker）；投递失败只回滚未被新帧推进的状态。 */
  inputRevision: number;
}

type Listener = (snapshot: ModelPerfSnapshot) => void;

function defaultNow(): number {
  return globalThis.performance?.now?.() ?? Date.now();
}

function measuredPerf(snapshot: ModelPerfSnapshot): ModelPerfSnapshot | null {
  const hasTtft = snapshot.ttftMs != null && Number.isFinite(snapshot.ttftMs) && snapshot.ttftMs > 0;
  const hasTps = snapshot.tps != null && Number.isFinite(snapshot.tps);
  return hasTtft || hasTps ? { ...snapshot, phase: 'done' } : null;
}

/** 后端广播驱动：TTFT 等待期本地计时，TPS 只接受后端统一计算结果。 */
export class ModelPerfStore {
  private states = new Map<string, ModelPerfState>();
  private listeners = new Map<string, Set<Listener>>();
  private ticker: ReturnType<typeof setInterval> | null = null;

  private now: () => number;

  constructor(now: () => number = defaultNow) {
    this.now = now;
  }

  getSnapshot(sessionId: string | null | undefined): ModelPerfSnapshot {
    if (!sessionId) return EMPTY_MODEL_PERF;
    return this.states.get(sessionId)?.snapshot ?? EMPTY_MODEL_PERF;
  }

  subscribe(sessionId: string | null | undefined, listener: Listener): () => void {
    if (!sessionId) return () => {};
    let set = this.listeners.get(sessionId);
    if (!set) {
      set = new Set();
      this.listeners.set(sessionId, set);
    }
    set.add(listener);
    listener(this.getSnapshot(sessionId));
    return () => {
      set?.delete(listener);
      if (set?.size === 0) this.listeners.delete(sessionId);
    };
  }

  handleEvent(
    sessionId: string | null | undefined,
    event: SSEEvent,
    opts?: { replay?: boolean },
  ): void {
    if (!sessionId) return;
    const state = this.ensureState(sessionId);
    const replay = opts?.replay === true;
    switch (event.type) {
      case 'user':
        if (!replay && event.internal !== true) {
          state.inputRevision += 1;
          this.reset(sessionId, 'waiting', false);
        }
        return;
      case 'steered':
        // 实时转向折叠进当前回合时立即从 0 开始刷新本步 TTFT 等待计时（保留上一段 TPS）。
        if (!replay) {
          state.inputRevision += 1;
          this.reset(sessionId, 'waiting', true);
        }
        return;
      case 'model_request_started':
        // 回放中也允许推进当前仍在等待首字的请求，避免断线重连后先卡在 “—” 再直接跳变；
        // 若请求已出字或结束，同批后续回放帧会在同一事件循环内立即收敛成最终态。
        if (state.cancelled) return;
        state.inputRevision += 1;
        this.reset(sessionId, 'waiting', true);
        return;
      case 'model_first_token':
        if (state.cancelled) return;
        state.inputRevision += 1;
        this.firstToken(sessionId, event.ttft_ms);
        return;
      case 'model_perf_update':
        if (state.cancelled) return;
        state.inputRevision += 1;
        this.updateTps(sessionId, event.ttft_ms, event.tps);
        return;
      case 'tokens':
        if (state.cancelled) return;
        state.inputRevision += 1;
        this.finishWithUsage(sessionId, event);
        return;
      case 'model_switch':
        state.inputRevision += 1;
        this.reset(sessionId, 'idle', false);
        return;
      case 'done':
        state.inputRevision += 1;
        this.finish(sessionId, isCancelledChatStopReason(event.stop_reason));
        return;
      case 'stopped':
        // daemon 的 legacy stopped 只随 cancelled 终态发出；不能把半成品提升为基线。
        state.inputRevision += 1;
        this.finish(sessionId, true);
        return;
      case 'error':
        // 失败回合与取消一样不能成为下一次取消时的有效基线。
        state.inputRevision += 1;
        this.finish(sessionId, true);
        return;
      default:
        return;
    }
  }

  hydrate(
    sessionId: string | null | undefined,
    metrics: { ttftMs?: number | null; tps?: number | null },
    opts?: { ignoreEmpty?: boolean },
  ): void {
    if (!sessionId) return;
    const state = this.ensureState(sessionId);
    state.inputRevision += 1;
    // 活跃等待/流式阶段只采信实时事件，不被晚到的 IndexedDB 或磁盘旧快照打回已完成状态。
    if (state.snapshot.phase === 'waiting' || state.snapshot.phase === 'streaming') return;
    if (metrics.ttftMs == null && metrics.tps == null) {
      // Token 权威值不一定携带性能字段；没有明确空基线时不凭空清除历史性能。
      if (opts?.ignoreEmpty === true) return;
      // 权威空值不是「没有更新」：回溯/首轮取消后必须连同 completed 基线一起清除。
      state.snapshot = { ...EMPTY_MODEL_PERF, phase: 'done' };
      state.startedAt = null;
      state.waitingMs = null;
      state.fallback = null;
      state.completed = null;
      state.turnActive = false;
      state.cancelled = true;
      this.maybeStopTicker();
      this.notify(sessionId, state);
      return;
    }
    if (metrics.ttftMs != null) state.snapshot.ttftMs = metrics.ttftMs;
    if (metrics.tps != null) state.snapshot.tps = metrics.tps;
    state.snapshot.phase = 'done';
    state.fallback = null;
    state.turnActive = false;
    const measured = measuredPerf(state.snapshot);
    if (measured) state.completed = measured;
    state.startedAt = null;
    state.waitingMs = null;
    this.maybeStopTicker();
    this.notify(sessionId, state);
  }

  /** 新用户回合开始：清掉取消保护并重新等待首字，保留上一个完成基线。
   * 返回幂等回滚：仅当本次 begin 之后没有新帧推进时，恢复投递前的完整状态。 */
  beginTurn(sessionId: string | null | undefined): () => void {
    if (!sessionId) return () => {};
    const state = this.ensureState(sessionId);
    const checkpoint: ModelPerfState = {
      ...state,
      snapshot: { ...state.snapshot },
    };
    state.inputRevision += 1;
    this.reset(sessionId, 'waiting', false);
    return () => {
      const current = this.ensureState(sessionId);
      if (current.inputRevision !== checkpoint.inputRevision + 1) return;
      Object.assign(current, checkpoint);
      if (current.snapshot.phase === 'waiting') this.ensureTicker();
      else this.maybeStopTicker();
      this.notify(sessionId, current);
    };
  }

  /** 用户停止/回退：立即停表并恢复上一个有效指标；无基线时显示 —。 */
  cancel(sessionId: string | null | undefined): void {
    if (!sessionId) return;
    this.ensureState(sessionId).inputRevision += 1;
    this.finish(sessionId, true);
  }

  /** 权威新回合或重连对齐时解除上一个取消回合遗留的拦截锁，避免后续回放性能帧被吞。 */
  unlockCancelled(sessionId: string | null | undefined): void {
    if (!sessionId) return;
    const state = this.states.get(sessionId);
    if (!state || !state.cancelled) return;
    state.cancelled = false;
  }

  /** 权威空基线（例如首轮取消、回溯到空会话）：清除旧性能值。 */
  clear(sessionId: string | null | undefined): void {
    if (!sessionId) return;
    const state = this.ensureState(sessionId);
    state.inputRevision += 1;
    state.snapshot = { ...EMPTY_MODEL_PERF };
    state.startedAt = null;
    state.waitingMs = null;
    state.fallback = null;
    state.completed = null;
    state.turnActive = false;
    state.cancelled = false;
    this.maybeStopTicker();
    this.notify(sessionId, state);
  }

  /** 终态丢失或观察流关闭：绝不让 waiting ticker 永久运行；已测得的流式指标原样冻结。 */
  settle(sessionId: string | null | undefined): void {
    if (!sessionId) return;
    const state = this.ensureState(sessionId);
    state.inputRevision += 1;
    if (state.snapshot.phase === 'waiting') {
      this.finish(sessionId, true);
      return;
    }
    state.snapshot.phase = 'done';
    state.turnActive = false;
    state.cancelled = true;
    state.startedAt = null;
    state.waitingMs = null;
    this.maybeStopTicker();
    this.notify(sessionId, state);
  }

  dispose(): void {
    if (this.ticker) clearInterval(this.ticker);
    this.ticker = null;
    this.states.clear();
    this.listeners.clear();
  }

  private ensureState(sessionId: string): ModelPerfState {
    let state = this.states.get(sessionId);
    if (!state) {
      state = {
        snapshot: { ...EMPTY_MODEL_PERF },
        startedAt: null,
        waitingMs: null,
        fallback: null,
        completed: null,
        turnActive: false,
        cancelled: false,
        inputRevision: 0,
      };
      this.states.set(sessionId, state);
    }
    return state;
  }

  private reset(sessionId: string, phase: ModelPerfPhase, preserveTps = false): void {
    const now = this.now();
    const state = this.ensureState(sessionId);
    const preserveRoundContext = phase === 'waiting' && preserveTps;
    state.fallback = preserveRoundContext
      ? (state.snapshot.phase === 'waiting' ? state.fallback : measuredPerf(state.snapshot))
      : null;
    if (phase === 'idle') {
      state.completed = null;
      state.turnActive = false;
    } else if (preserveRoundContext) {
      state.turnActive = true;
    } else {
      // 新用户回合：completed 保持为上一个正常完成回合，绝不在此读取半成品。
      state.turnActive = true;
    }
    state.cancelled = false;
    state.snapshot = {
      // 等待态立即置为 0 从零顺滑计时，避免首个 100ms 周期前先闪出 “—”。
      ttftMs: phase === 'waiting' ? 0 : null,
      // 同一轮次内发起下一次工具/模型请求时保留上一段 TPS，避免轮次切换闪成 “—”；
      // 新的用户提问或切换模型则清空，防止旧回合数值泄漏到不可测的短回复上。
      tps: preserveRoundContext ? state.snapshot.tps : null,
      phase,
    };
    state.startedAt = phase === 'waiting' ? now : null;
    state.waitingMs = phase === 'waiting' ? 0 : null;
    this.notify(sessionId, state);
    if (phase === 'waiting') this.ensureTicker();
    else this.maybeStopTicker();
  }

  private firstToken(sessionId: string, ttftMs: number): void {
    const state = this.ensureState(sessionId);
    if (state.cancelled) return;
    state.snapshot.ttftMs = Number.isFinite(ttftMs) ? Math.max(0, ttftMs) : null;
    state.snapshot.phase = 'streaming';
    state.startedAt = null;
    state.waitingMs = null;
    this.maybeStopTicker();
    this.notify(sessionId, state);
  }

  private updateTps(sessionId: string, ttftMs: number, tps: number): void {
    const state = this.ensureState(sessionId);
    if (state.cancelled) return;
    state.snapshot.ttftMs = Number.isFinite(ttftMs) ? Math.max(0, ttftMs) : state.snapshot.ttftMs;
    if (Number.isFinite(tps)) state.snapshot.tps = Math.max(0, tps);
    state.snapshot.phase = 'streaming';
    state.startedAt = null;
    state.waitingMs = null;
    this.maybeStopTicker();
    this.notify(sessionId, state);
  }

  private finishWithUsage(
    sessionId: string,
    event: Extract<SSEEvent, { type: 'tokens' }>,
  ): void {
    const state = this.ensureState(sessionId);
    if (state.cancelled) return;
    if (event.ttft_ms != null && Number.isFinite(event.ttft_ms)) {
      state.snapshot.ttftMs = Math.max(0, event.ttft_ms);
    } else if (state.snapshot.phase === 'waiting') {
      state.snapshot.ttftMs = (state.fallback ?? state.completed)?.ttftMs ?? null;
    }
    if (event.output_tps != null && Number.isFinite(event.output_tps)) {
      state.snapshot.tps = Math.max(0, event.output_tps);
    }
    state.snapshot.phase = 'done';
    state.fallback = null;
    // 只有不在用户回合中的兼容/重attach路径才能在这里建立基线；
    // 正常回合必须等权威 done，取消回合绝不能借此污染 completed。
    if (!state.turnActive) {
      const measured = measuredPerf(state.snapshot);
      if (measured) state.completed = measured;
    }
    state.startedAt = null;
    state.waitingMs = null;
    this.maybeStopTicker();
    this.notify(sessionId, state);
  }

  private finish(sessionId: string, cancelled: boolean): void {
    const state = this.ensureState(sessionId);
    if (cancelled) {
      state.snapshot = state.completed
        ? { ...state.completed, phase: 'done' }
        : { ...EMPTY_MODEL_PERF, phase: 'done' };
    } else {
      state.snapshot.phase = 'done';
      const measured = measuredPerf(state.snapshot);
      if (measured) state.completed = measured;
    }
    state.cancelled = cancelled;
    state.turnActive = false;
    state.fallback = null;
    state.startedAt = null;
    state.waitingMs = null;
    this.maybeStopTicker();
    this.notify(sessionId, state);
  }

  private tick = (): void => {
    const now = this.now();
    for (const [sessionId, state] of this.states) {
      if (state.snapshot.phase === 'waiting' && state.startedAt != null) {
        state.waitingMs = Math.max(0, now - state.startedAt);
        state.snapshot.ttftMs = state.waitingMs;
        this.notify(sessionId, state);
      }
    }
    this.maybeStopTicker();
  };

  private notify(sessionId: string, state: ModelPerfState): void {
    state.snapshot = { ...state.snapshot };
    this.listeners.get(sessionId)?.forEach((listener) => listener(state.snapshot));
  }

  private ensureTicker(): void {
    if (this.ticker) return;
    this.ticker = setInterval(this.tick, TICK_MS);
  }

  private maybeStopTicker(): void {
    const active = [...this.states.values()].some((state) => state.snapshot.phase === 'waiting');
    if (!active && this.ticker) {
      clearInterval(this.ticker);
      this.ticker = null;
    }
  }
}

export function isModelPerfReplayFrame(
  event: SSEEvent & { replay?: boolean; seq?: number },
): boolean {
  if (typeof event.replay === 'boolean') return event.replay;
  return typeof event.seq === 'number';
}

/**
 * 空闲待机 watch 尚未被正文/工具激活前，预先消费纯性能事件（并避免卡住终态结算），
 * 防止跳过开场 user 后丢掉 `model_request_started` / `model_first_token` 导致 TTFT 变 `--` 或跳变。
 */
export function consumePreActivationModelPerfEvent(
  sessionId: string | null | undefined,
  event: SSEEvent & { replay?: boolean; seq?: number },
): 'handled' | 'skip' | null {
  if (
    event.type === 'model_request_started' ||
    event.type === 'model_first_token' ||
    event.type === 'model_perf_update'
  ) {
    modelPerfStore.handleEvent(sessionId, event, { replay: isModelPerfReplayFrame(event) });
    return 'handled';
  }
  if (
    event.type === 'tokens' ||
    event.type === 'done' ||
    event.type === 'stopped' ||
    event.type === 'error'
  ) {
    const phase = modelPerfStore.getSnapshot(sessionId).phase;
    if (phase === 'waiting' || phase === 'streaming') {
      modelPerfStore.handleEvent(sessionId, event, { replay: isModelPerfReplayFrame(event) });
    }
    return 'skip';
  }
  return null;
}

export const modelPerfStore = new ModelPerfStore();
