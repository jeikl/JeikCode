import type { SSEEvent } from '../api';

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
  fallbackTtftMs: number | null;
}

type Listener = (snapshot: ModelPerfSnapshot) => void;

function defaultNow(): number {
  return globalThis.performance?.now?.() ?? Date.now();
}

/** 后端广播驱动：TTFT 等待期本地计时，TPS 只接受后端统一计算结果。 */
class ModelPerfStore {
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
    const replay = opts?.replay === true;
    switch (event.type) {
      case 'user':
        if (!replay && event.internal !== true) this.reset(sessionId, 'waiting', false);
        return;
      case 'steered':
        // 实时转向折叠进当前回合时立即从 0 开始刷新本步 TTFT 等待计时（保留上一段 TPS）。
        if (!replay) this.reset(sessionId, 'waiting', true);
        return;
      case 'model_request_started':
        // 回放中也允许推进当前仍在等待首字的请求，避免断线重连后先卡在 “—” 再直接跳变；
        // 若请求已出字或结束，同批后续回放帧会在同一事件循环内立即收敛成最终态。
        this.reset(sessionId, 'waiting', true);
        return;
      case 'model_first_token':
        this.firstToken(sessionId, event.ttft_ms);
        return;
      case 'model_perf_update':
        this.updateTps(sessionId, event.ttft_ms, event.tps);
        return;
      case 'tokens':
        this.finishWithUsage(sessionId, event);
        return;
      case 'model_switch':
        this.reset(sessionId, 'idle', false);
        return;
      case 'done':
      case 'stopped':
      case 'error':
        this.finish(sessionId);
        return;
      default:
        return;
    }
  }

  hydrate(sessionId: string | null | undefined, metrics: { ttftMs?: number | null; tps?: number | null }): void {
    if (!sessionId || (metrics.ttftMs == null && metrics.tps == null)) return;
    const state = this.ensureState(sessionId);
    // 活跃等待/流式阶段只采信实时事件，不被晚到的 IndexedDB 或磁盘旧快照打回已完成状态。
    if (state.snapshot.phase === 'waiting' || state.snapshot.phase === 'streaming') return;
    if (metrics.ttftMs != null) state.snapshot.ttftMs = metrics.ttftMs;
    if (metrics.tps != null) state.snapshot.tps = metrics.tps;
    state.snapshot.phase = 'done';
    state.fallbackTtftMs = null;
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
        fallbackTtftMs: null,
      };
      this.states.set(sessionId, state);
    }
    return state;
  }

  private reset(sessionId: string, phase: ModelPerfPhase, preserveTps = false): void {
    const now = this.now();
    const state = this.ensureState(sessionId);
    const preserveRoundContext = phase === 'waiting' && preserveTps;
    state.fallbackTtftMs = preserveRoundContext
      ? (state.snapshot.phase === 'waiting' ? state.fallbackTtftMs : state.snapshot.ttftMs)
      : null;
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
    state.snapshot.ttftMs = Number.isFinite(ttftMs) ? Math.max(0, ttftMs) : null;
    state.snapshot.phase = 'streaming';
    state.fallbackTtftMs = null;
    state.startedAt = null;
    state.waitingMs = null;
    this.maybeStopTicker();
    this.notify(sessionId, state);
  }

  private updateTps(sessionId: string, ttftMs: number, tps: number): void {
    const state = this.ensureState(sessionId);
    state.snapshot.ttftMs = Number.isFinite(ttftMs) ? Math.max(0, ttftMs) : state.snapshot.ttftMs;
    if (Number.isFinite(tps)) state.snapshot.tps = Math.max(0, tps);
    state.snapshot.phase = 'streaming';
    state.fallbackTtftMs = null;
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
    if (event.ttft_ms != null && Number.isFinite(event.ttft_ms)) {
      state.snapshot.ttftMs = Math.max(0, event.ttft_ms);
    } else if (state.snapshot.phase === 'waiting') {
      state.snapshot.ttftMs = state.fallbackTtftMs;
    }
    if (event.output_tps != null && Number.isFinite(event.output_tps)) {
      state.snapshot.tps = Math.max(0, event.output_tps);
    }
    state.snapshot.phase = 'done';
    state.fallbackTtftMs = null;
    state.startedAt = null;
    state.waitingMs = null;
    this.maybeStopTicker();
    this.notify(sessionId, state);
  }

  private finish(sessionId: string): void {
    const state = this.ensureState(sessionId);
    if (state.snapshot.phase === 'waiting') {
      state.snapshot.ttftMs = state.fallbackTtftMs;
    }
    state.snapshot.phase = 'done';
    state.fallbackTtftMs = null;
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
