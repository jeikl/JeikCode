import assert from 'node:assert/strict';
import test from 'node:test';

import { buildPerfSnapshot, normalizePerfRouteLabel, registerPerfCacheStats } from './perfMonitor.ts';

test('normalizePerfRouteLabel strips query tokens and collapses IDs', () => {
  assert.equal(
    normalizePerfRouteLabel('http://127.0.0.1:13457/sessions/3b8238cf-4774-4d04-b3dd-4c4675470e8a/display?token=secret&tail=48'),
    '/sessions/:id/display',
  );
  assert.equal(
    normalizePerfRouteLabel('/api/tasks/123456/logs?access_token=abc'),
    '/api/tasks/:id/logs',
  );
  assert.equal(normalizePerfRouteLabel('/health?token=xyz'), '/health');
  assert.equal(normalizePerfRouteLabel('/'), '/');
});

test('buildPerfSnapshot collects registered cache stats and new fields without DOM', () => {
  const dispose = registerPerfCacheStats('unit_test_cache', () => ({ entries: 3, bytes: 42 }));
  try {
    const snap = buildPerfSnapshot('unit');
    assert.equal(snap.reason, 'unit');
    assert.deepEqual(snap.caches.unit_test_cache, { entries: 3, bytes: 42 });
    assert.equal(typeof snap.fetch.total_aborted, 'number');
    assert.equal(Array.isArray(snap.spans), true);
    assert.equal(Array.isArray(snap.dom.active_animation_names), true);
    assert.equal(typeof snap.dom.sidebar_nodes, 'number');
    assert.equal(typeof snap.dom.right_panel_nodes, 'number');
  } finally {
    dispose();
  }
});
