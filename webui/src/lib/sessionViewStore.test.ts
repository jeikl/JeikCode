import test from 'node:test';
import assert from 'node:assert/strict';
import { SessionViewStore, type SessionViewSnapshot, type SessionViewDelta } from './sessionViewStore.ts';

function snapshot(sessionId: string, bootId: string, rev: number): SessionViewSnapshot {
  return {
    session_id: sessionId,
    boot_id: bootId,
    rev,
    activity: { revision: rev, value: { running: rev > 0, status: rev > 0 ? 'running' : 'idle', updated_at: 0 } },
    todos: {
      revision: rev,
      value: {
        items: [{ id: 't1', content: 'work', status: 'in_progress' }],
        revision: rev,
      },
    },
    tasks: {
      revision: rev,
      value: {
        items: [
          {
            task_id: 'job-1',
            kind: 'promoted_foreground',
            pid: 1,
            command: 'sleep 1',
            uptime_secs: 0,
            log_path: '',
            hard_limit_secs: 60,
            started_at_ms: 1000,
          },
        ],
        configured_max_timeout_secs: 60,
        next_pulse_at_ms: 2000,
        pulse_interval_secs: 10,
      },
    },
    steers: { revision: rev, value: { queue: [], queue_revision: rev, pending: [] } },
    config: {
      revision: rev,
      value: {
        provider: 'provider-a',
        model: 'model-a',
        reasoning_effort: 'high',
        thinking_budget: 4096,
        approval_mode: 'build',
        global_mode: false,
      },
    },
    interactive: { revision: 0, value: { pending: [] } },
    usage: { revision: 0, value: null },
  };
}

test('snapshot/delta ordering rejects stale revisions and accepts newer ones', () => {
  const store = new SessionViewStore();
  const first = store.applySnapshot(snapshot('s1', 'boot-a', 3));
  assert.equal(first.accepted, true);
  assert.equal(first.epochChanged, false);

  // Older or equal snapshot is rejected.
  assert.equal(store.applySnapshot(snapshot('s1', 'boot-a', 2)).accepted, false);
  assert.equal(store.applySnapshot(snapshot('s1', 'boot-a', 3)).accepted, false);

  const delta: SessionViewDelta = {
    session_id: 's1',
    boot_id: 'boot-a',
    rev: 4,
    section: 'todos',
    section_revision: 4,
    value: { items: [{ id: 't1', content: 'work', status: 'completed' }], revision: 4 },
  };
  const applied = store.applyDelta(delta);
  assert.equal(applied.accepted, true);
  assert.equal(applied.gap, false);
  const doc = store.get('s1');
  assert.equal(doc?.rev, 4);
  assert.equal(doc?.todos.revision, 4);
  assert.equal(doc?.todos.value.items[0]?.status, 'completed');

  // Duplicate delta is ignored.
  assert.equal(store.applyDelta(delta).accepted, false);

  // A delta from a different boot epoch is rejected and asks for resync.
  const stale = store.applyDelta({ ...delta, rev: 5, boot_id: 'boot-old' });
  assert.equal(stale.accepted, false);
  assert.equal(stale.gap, true);
});

test('new boot epoch replaces the old snapshot and resets revisions', () => {
  const store = new SessionViewStore();
  store.applySnapshot(snapshot('s1', 'boot-a', 9));
  const reset = store.applySnapshot(snapshot('s1', 'boot-b', 1));
  assert.equal(reset.accepted, true);
  assert.equal(reset.epochChanged, true);
  assert.equal(store.bootIdFor('s1'), 'boot-b');
  assert.equal(store.get('s1')?.rev, 1);
  // Delta from the previous boot must not apply.
  const staleDelta = store.applyDelta({
    session_id: 's1',
    boot_id: 'boot-a',
    rev: 10,
    section: 'todos',
    section_revision: 10,
    value: { items: [], revision: 10 },
  });
  assert.equal(staleDelta.accepted, false);
  assert.equal(staleDelta.gap, true);
});

test('revision gaps are reported while still applying the newer section value', () => {
  const store = new SessionViewStore();
  store.applySnapshot(snapshot('s1', 'boot-a', 1));
  const result = store.applyDelta({
    session_id: 's1',
    boot_id: 'boot-a',
    rev: 5,
    section: 'tasks',
    section_revision: 2,
    value: {
      items: [],
      configured_max_timeout_secs: 60,
      next_pulse_at_ms: null,
      pulse_interval_secs: null,
    },
  });
  assert.equal(result.accepted, true);
  assert.equal(result.gap, true);
  assert.equal(store.get('s1')?.tasks.value.items.length, 0);
});

test('config and interactive sections ride the same revisioned stream', () => {
  const store = new SessionViewStore();
  store.applySnapshot(snapshot('s1', 'boot-a', 1));
  const cfg = store.applyDelta({
    session_id: 's1',
    boot_id: 'boot-a',
    rev: 2,
    section: 'config',
    section_revision: 2,
    value: {
      provider: 'p2',
      model: 'm2',
      reasoning_effort: 'low',
      thinking_budget: 2048,
      approval_mode: 'plan',
      global_mode: true,
    },
  });
  assert.equal(cfg.accepted, true);
  assert.equal(store.get('s1')?.config.value.model, 'm2');
  const interactive = store.applyDelta({
    session_id: 's1',
    boot_id: 'boot-a',
    rev: 3,
    section: 'interactive',
    section_revision: 1,
    value: {
      pending: [
        {
          kind: 'permission_request',
          request_id: 'ap-1',
          payload: { type: 'permission_request', call_id: 'c1', tool_name: 'run_command' },
        },
      ],
    },
  });
  assert.equal(interactive.accepted, true);
  assert.equal(store.get('s1')?.interactive.value.pending.length, 1);
});

test('listeners are notified per session and unsubscribe cleanly', () => {
  const store = new SessionViewStore();
  let a = 0;
  let b = 0;
  const offA = store.subscribe('s1', () => {
    a += 1;
  });
  const offB = store.subscribe('s2', () => {
    b += 1;
  });
  store.applySnapshot(snapshot('s1', 'boot-a', 1));
  assert.equal(a, 1);
  assert.equal(b, 0);
  offA();
  store.applySnapshot(snapshot('s1', 'boot-a', 2));
  assert.equal(a, 1);
  offB();
});
