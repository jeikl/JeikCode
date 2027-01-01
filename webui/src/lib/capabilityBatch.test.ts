import assert from 'node:assert/strict';
import test from 'node:test';
import {
  capabilityIdRange,
  diffDeletedNames,
  filterCapabilities,
  runCapabilityBatchStreaming,
  sortCapabilities,
} from './capabilityBatch.ts';

test('sortCapabilities puts newest timestamps first and falls back alphabetically', () => {
  const sorted = sortCapabilities([
    { name: 'zebra', updated_at: undefined },
    { name: 'alpha', updated_at: 100 },
    { name: 'Beta', updated_at: undefined },
    { name: 'gamma', updated_at: 300 },
    { name: 'delta', addedAt: 200 },
    { name: 'a-first', updated_at: undefined },
  ]);
  assert.deepEqual(
    sorted.map((x) => x.name),
    ['gamma', 'delta', 'alpha', 'a-first', 'Beta', 'zebra'],
  );
});

test('filterCapabilities matches name, description, transport, command, url, and error', () => {
  const items = [
    { name: 'rea', description: 'Reverse engineering', command: 'npx' },
    { name: 'browser', description: 'Chrome CDP', url: 'https://example.test/mcp', error: 'timeout' },
  ];
  assert.deepEqual(filterCapabilities(items, '').map((x) => x.name), ['rea', 'browser']);
  assert.deepEqual(filterCapabilities(items, 'reverse').map((x) => x.name), ['rea']);
  assert.deepEqual(filterCapabilities(items, 'timeout').map((x) => x.name), ['browser']);
  assert.deepEqual(filterCapabilities(items, 'example.test').map((x) => x.name), ['browser']);
  assert.deepEqual(filterCapabilities(items, 'nonexistent'), []);
});

test('capabilityIdRange returns inclusive visible slice regardless of direction', () => {
  const order = ['a', 'b', 'c', 'd'];
  assert.deepEqual(capabilityIdRange(order, 'b', 'd'), ['b', 'c', 'd']);
  assert.deepEqual(capabilityIdRange(order, 'd', 'b'), ['b', 'c', 'd']);
  assert.deepEqual(capabilityIdRange(order, null, 'c'), ['c']);
  assert.deepEqual(capabilityIdRange(order, 'missing', 'c'), ['c']);
  assert.deepEqual(capabilityIdRange(order, 'a', 'missing'), []);
});

test('runCapabilityBatchStreaming emits completions progressively and tolerates failures', async () => {
  const events: string[] = [];
  const res = await runCapabilityBatchStreaming(
    ['slow', 'fast', 'boom', 'ok'],
    async (item) => {
      if (item === 'slow') await new Promise((r) => setTimeout(r, 30));
      if (item === 'fast') await new Promise((r) => setTimeout(r, 5));
      if (item === 'boom') throw new Error('nope');
    },
    (item) => events.push(item),
    3,
  );
  assert.equal(events.includes('fast'), true);
  assert.equal(events.includes('ok'), true);
  assert.equal(events[events.length - 1], 'slow');
  assert.ok(events.indexOf('fast') < events.indexOf('slow'));
  assert.deepEqual(new Set(res.succeeded), new Set(['slow', 'fast', 'ok']));
  assert.equal(res.failed.length, 1);
  assert.equal(res.failed[0]!.item, 'boom');
});

test('diffDeletedNames returns unique names removed from baseline', () => {
  assert.deepEqual(
    diffDeletedNames(['a', 'b', 'c', 'b'], ['a', 'd']),
    ['b', 'c'],
  );
  assert.deepEqual(diffDeletedNames(['a', 'b'], ['b', 'a']), []);
});
