/**
 * Turn live-timer pause/resume helpers for interactive wait states
 * (user-input prompt cards and tool permission approval cards).
 */

export interface TurnTimerPauseState {
  /** Server-clock epoch (ms) when the current interactive pause began, or `null` if running. */
  pausedSinceMs: number | null;
  /** Total elapsed wait time (ms) accumulated from earlier completed pauses in this turn. */
  accumulatedPausedMs: number;
}

export function emptyTurnTimerPause(): TurnTimerPauseState {
  return { pausedSinceMs: null, accumulatedPausedMs: 0 };
}

/**
 * Transition turn pause state when entering or leaving an interactive user-wait
 * state. Returns the original reference unchanged if no transition occurred.
 */
export function syncTurnTimerPause(
  state: TurnTimerPauseState,
  waiting: boolean,
  nowMs: number,
): TurnTimerPauseState {
  if (waiting) {
    if (state.pausedSinceMs != null) return state;
    return {
      pausedSinceMs: nowMs,
      accumulatedPausedMs: state.accumulatedPausedMs,
    };
  }
  if (state.pausedSinceMs == null) return state;
  const delta = Math.max(0, nowMs - state.pausedSinceMs);
  return {
    pausedSinceMs: null,
    accumulatedPausedMs: state.accumulatedPausedMs + delta,
  };
}

/** Total accumulated + active paused duration (ms) at `nowMs`. */
export function effectiveTurnPausedMs(state: TurnTimerPauseState, nowMs: number): number {
  const activeDelta = state.pausedSinceMs != null ? Math.max(0, nowMs - state.pausedSinceMs) : 0;
  return state.accumulatedPausedMs + activeDelta;
}

/**
 * Compute live active turn elapsed time (ms), freezing at `pausedAtMs` while waiting
 * and subtracting prior `pausedOffsetMs`.
 */
export function computeLiveTurnElapsedMs(input: {
  anchorMs: number;
  nowMs: number;
  pausedAtMs?: number | null;
  pausedOffsetMs?: number;
}): number {
  const clockMs = input.pausedAtMs != null ? input.pausedAtMs : input.nowMs;
  const pausedOffset = Math.max(0, input.pausedOffsetMs ?? 0);
  return Math.max(0, clockMs - input.anchorMs - pausedOffset);
}
