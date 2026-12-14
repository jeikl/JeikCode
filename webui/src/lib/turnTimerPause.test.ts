import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  computeLiveTurnElapsedMs,
  effectiveTurnPausedMs,
  emptyTurnTimerPause,
  syncTurnTimerPause,
} from './turnTimerPause.ts';

test('pausing freezes elapsed time at pausedSinceMs - anchorMs', () => {
  const anchorMs = 10_000;
  let state = emptyTurnTimerPause();
  state = syncTurnTimerPause(state, true, 15_000);
  assert.equal(state.pausedSinceMs, 15_000);
  assert.equal(state.accumulatedPausedMs, 0);

  // Wall clock advances to 45s, but displayed elapsed stays frozen at 5s.
  assert.equal(
    computeLiveTurnElapsedMs({
      anchorMs,
      nowMs: 45_000,
      pausedAtMs: state.pausedSinceMs,
      pausedOffsetMs: state.accumulatedPausedMs,
    }),
    5_000,
  );
  // Idempotent when still waiting: preserves exact object reference.
  assert.equal(syncTurnTimerPause(state, true, 45_000), state);
});

test('resuming folds wait duration into accumulatedPausedMs so timer continues smoothly', () => {
  const anchorMs = 10_000;
  let state = emptyTurnTimerPause();
  state = syncTurnTimerPause(state, true, 15_000);
  state = syncTurnTimerPause(state, false, 45_000);

  assert.equal(state.pausedSinceMs, null);
  assert.equal(state.accumulatedPausedMs, 30_000);

  // Immediately after resume (45s) elapsed is still 5s; 3s later (48s) elapsed is 8s.
  assert.equal(
    computeLiveTurnElapsedMs({
      anchorMs,
      nowMs: 45_000,
      pausedAtMs: state.pausedSinceMs,
      pausedOffsetMs: state.accumulatedPausedMs,
    }),
    5_000,
  );
  assert.equal(
    computeLiveTurnElapsedMs({
      anchorMs,
      nowMs: 48_000,
      pausedAtMs: state.pausedSinceMs,
      pausedOffsetMs: state.accumulatedPausedMs,
    }),
    8_000,
  );
});

test('multiple pause/resume cycles accumulate wait durations accurately', () => {
  const anchorMs = 1_000;
  let state = emptyTurnTimerPause();
  state = syncTurnTimerPause(state, true, 6_000); // 5s active
  state = syncTurnTimerPause(state, false, 16_000); // 10s paused
  state = syncTurnTimerPause(state, true, 20_000); // +4s active (total 9s)
  assert.equal(effectiveTurnPausedMs(state, 25_000), 15_000);
  assert.equal(
    computeLiveTurnElapsedMs({
      anchorMs,
      nowMs: 99_000,
      pausedAtMs: state.pausedSinceMs,
      pausedOffsetMs: state.accumulatedPausedMs,
    }),
    9_000,
  );
  state = syncTurnTimerPause(state, false, 25_000); // +5s paused (total 15s)
  assert.equal(state.accumulatedPausedMs, 15_000);
  assert.equal(
    computeLiveTurnElapsedMs({
      anchorMs,
      nowMs: 28_000,
      pausedAtMs: state.pausedSinceMs,
      pausedOffsetMs: state.accumulatedPausedMs,
    }),
    12_000,
  );
});

test('clock skew never produces negative pause offsets', () => {
  let state = emptyTurnTimerPause();
  state = syncTurnTimerPause(state, true, 20_000);
  assert.equal(effectiveTurnPausedMs(state, 18_000), 0);
  state = syncTurnTimerPause(state, false, 18_000);
  assert.equal(state.accumulatedPausedMs, 0);
});
