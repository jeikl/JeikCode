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
      case 'model_request_started':
        if (!replay) this.reset(sessionId, 'waiting', true);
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
    if (metrics.ttftMs != null) state.snapshot.ttftMs = metrics.ttftMs;
    if (metrics.tps != null) state.snapshot.tps = metrics.tps;
    state.snapshot.phase = 'done';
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
      };
      this.states.set(sessionId, state);
    }
    return state;
  }

  private reset(sessionId: string, phase: ModelPerfPhase, preserveTps = false): void {
    const now = this.now();
    const state = this.ensureState(sessionId);
    state.snapshot = {
      ttftMs: null,
      // 同一轮次内发起下一次工具/模型请求时保留上一段 TPS，避免轮次切换闪成 “—”；
      // 新的用户提问或切换模型则清空，防止旧回合数值泄漏到不可测的短回复上。
      tps: phase === 'waiting' && preserveTps ? state.snapshot.tps : null,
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
    if (event.ttft_ms != null) state.snapshot.ttftMs = event.ttft_ms;
    if (event.output_tps != null) state.snapshot.tps = event.output_tps;
    state.snapshot.phase = 'done';
    state.startedAt = null;
    state.waitingMs = null;
    this.maybeStopTicker();
    this.notify(sessionId, state);
  }

  private finish(sessionId: string): void {
    const state = this.ensureState(sessionId);
    state.snapshot.phase = 'done';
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

export const modelPerfStore = new ModelPerfStore();
