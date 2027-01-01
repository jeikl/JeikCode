import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  sortModelsByLabel,
  sortModelsForDisplay,
  sortProviderGroups,
  sortProviderGroupsByAccountId,
} from './modelSort.ts';

test('sortProviderGroups prioritizes selected provider, then freshly added empty providers, then frequency, then recent active', () => {
  const groups = [
    {
      account: { id: 'alpha', last_used_at: null, created_at: 100, use_count: 0 },
      models: [{ name: 'alpha/m1', is_default: false, last_used_at: null, created_at: 100, use_count: 0 }],
    },
    {
      account: { id: 'fresh-empty-1', last_used_at: null, created_at: 500, use_count: 0 },
      models: [],
    },
    {
      account: { id: 'fresh-empty-2', last_used_at: null, created_at: 600, use_count: 0 },
      models: [],
    },
    {
      account: { id: 'frequent-older', last_used_at: 200, created_at: 10, use_count: 5 },
      models: [{ name: 'frequent-older/m1', is_default: false, last_used_at: 200, created_at: 10, use_count: 5 }],
    },
    {
      account: { id: 'recent-less-used', last_used_at: 300, created_at: 10, use_count: 2 },
      models: [{ name: 'recent-less-used/m1', is_default: false, last_used_at: 300, created_at: 10, use_count: 2 }],
    },
    {
      account: { id: 'gamma-selected', last_used_at: 50, created_at: 50, use_count: 1 },
      models: [{ name: 'gamma-selected/m1', is_default: true, last_used_at: 50, created_at: 50, use_count: 1 }],
    },
  ];

  const sorted = sortProviderGroups(groups, (m) => m.name);
  assert.deepEqual(
    sorted.map((g) => g.account.id),
    ['gamma-selected', 'fresh-empty-2', 'fresh-empty-1', 'frequent-older', 'recent-less-used', 'alpha'],
  );

  // When a session overrides the active model, that model's provider comes first,
  // followed by freshly added empty providers, then frequency desc -> recent used desc.
  const overridden = sortProviderGroups(groups, (m) => m.name, 'alpha/m1');
  assert.deepEqual(
    overridden.map((g) => g.account.id),
    ['alpha', 'fresh-empty-2', 'fresh-empty-1', 'frequent-older', 'recent-less-used', 'gamma-selected'],
  );
});

test('adding a newer model bumps an idle legacy provider above older idle ones without beating active ones', () => {
  const groups = [
    {
      account: { id: 'idle-old', created_at: null, last_used_at: null },
      models: [{ name: 'idle-old/m1', is_default: false }],
    },
    {
      account: { id: 'idle-with-new-model', created_at: 10, last_used_at: null },
      models: [
        { name: 'idle-with-new-model/m1', is_default: false, created_at: 10 },
        { name: 'idle-with-new-model/m2', is_default: false, created_at: 900 },
      ],
    },
    {
      account: { id: 'used-earlier', created_at: 5, last_used_at: 200, use_count: 3 },
      models: [{ name: 'used-earlier/m1', is_default: false, created_at: 5, last_used_at: 200, use_count: 3 }],
    },
  ];

  const sorted = sortProviderGroups(groups, (m) => m.name);
  assert.deepEqual(
    sorted.map((g) => g.account.id),
    ['idle-with-new-model', 'used-earlier', 'idle-old'],
  );
});

test('sortModelsForDisplay orders selected first, then freshly added, then frequency, then recently used', () => {
  const models = [
    { name: 'm-a', is_default: false, last_used_at: null, created_at: 100, use_count: 0 },
    { name: 'm-fresh', is_default: false, last_used_at: null, created_at: 500, use_count: 0 },
    { name: 'm-recent', is_default: false, last_used_at: 300, created_at: 50, use_count: 1 },
    { name: 'm-frequent', is_default: false, last_used_at: 200, created_at: 50, use_count: 4 },
    { name: 'm-default', is_default: true, last_used_at: 10, created_at: 10, use_count: 1 },
  ];

  const sorted = sortModelsForDisplay(models, (m) => m.name, (m) => m.name);
  assert.deepEqual(
    sorted.map((m) => m.name),
    ['m-default', 'm-fresh', 'm-frequent', 'm-recent', 'm-a'],
  );
});

test('sortProviderGroups falls back to last_used_at when historical use_count is zero', () => {
  const groups = [
    {
      account: { id: 'older-used', last_used_at: 100, created_at: 10, use_count: 0 },
      models: [{ name: 'older-used/m1', is_default: false, last_used_at: 100, created_at: 10, use_count: 0 }],
    },
    {
      account: { id: 'newer-used', last_used_at: 400, created_at: 10, use_count: 0 },
      models: [{ name: 'newer-used/m1', is_default: false, last_used_at: 400, created_at: 10, use_count: 0 }],
    },
    {
      account: { id: 'default-sel', last_used_at: 50, created_at: 50, use_count: 0 },
      models: [{ name: 'default-sel/m1', is_default: true, last_used_at: 50, created_at: 50, use_count: 0 }],
    },
  ];
  assert.deepEqual(
    sortProviderGroups(groups, (m) => m.name).map((g) => g.account.id),
    ['default-sel', 'newer-used', 'older-used'],
  );
});

test('management ordering ignores default flag and activity so groups never jump', () => {
  const groups = [
    {
      account: { id: 'zeta', last_used_at: 900, created_at: 10 },
      models: [
        { name: 'zeta/m1', label: 'Pro', is_default: true, last_used_at: 900, created_at: 10 },
        { name: 'zeta/m2', label: 'Flash', is_default: false, last_used_at: 100, created_at: 20 },
      ],
    },
    {
      account: { id: 'alpha', last_used_at: null, created_at: 500 },
      models: [
        { name: 'alpha/m1', label: 'Sonnet', is_default: false, last_used_at: null, created_at: 500 },
      ],
    },
  ];

  // Activating a model in another group must not reorder groups or models.
  const sorted = sortProviderGroupsByAccountId(groups);
  assert.deepEqual(
    sorted.map((g) => g.account.id),
    ['alpha', 'zeta'],
  );
  const withNewDefault = groups.map((g) => ({
    ...g,
    models: g.models.map((m) => ({ ...m, is_default: m.name === 'alpha/m1' })),
  }));
  assert.deepEqual(
    sortProviderGroupsByAccountId(withNewDefault).map((g) => g.account.id),
    ['alpha', 'zeta'],
  );
  assert.deepEqual(
    sortModelsByLabel(groups[0]!.models, (m) => m.name, (m) => m.label).map((m) => m.name),
    ['zeta/m2', 'zeta/m1'],
  );
});

test('stable ordering is case-insensitive, numeric-aware and deterministic on ties', () => {
  const models = [
    { name: 'b', label: 'gpt-10' },
    { name: 'a', label: 'GPT-2' },
    { name: 'c', label: 'gpt-2' },
  ];
  const sorted = sortModelsByLabel(models, (m) => m.name, (m) => m.label);
  // Numeric-aware: gpt-2 sorts before gpt-10; labels equal ignoring case fall back
  // to the config key so the order never depends on which one was activated.
  assert.equal(sorted[2]!.name, 'b');
  assert.deepEqual(
    sorted.slice(0, 2).map((m) => m.name).sort(),
    ['a', 'c'],
  );
  assert.deepEqual(
    sortModelsByLabel([...models].reverse(), (m) => m.name, (m) => m.label).map((m) => m.name),
    sorted.map((m) => m.name),
  );
});
