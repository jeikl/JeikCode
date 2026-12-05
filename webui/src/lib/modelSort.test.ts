import assert from 'node:assert/strict';
import { test } from 'node:test';
import { sortModelsForDisplay, sortProviderGroups } from './modelSort.ts';

test('sortProviderGroups prioritizes selected provider, then recent active, then recent created', () => {
  const groups = [
    {
      account: { id: 'alpha', last_used_at: null, created_at: 100 },
      models: [{ name: 'alpha/m1', is_default: false, last_used_at: null, created_at: 100 }],
    },
    {
      account: { id: 'zeta-new', last_used_at: null, created_at: 500 },
      models: [{ name: 'zeta-new/m1', is_default: false, last_used_at: null, created_at: 500 }],
    },
    {
      account: { id: 'beta-active', last_used_at: 300, created_at: 10 },
      models: [{ name: 'beta-active/m1', is_default: false, last_used_at: 300, created_at: 10 }],
    },
    {
      account: { id: 'gamma-selected', last_used_at: 50, created_at: 50 },
      models: [{ name: 'gamma-selected/m1', is_default: true, last_used_at: 50, created_at: 50 }],
    },
  ];

  const sorted = sortProviderGroups(groups, (m) => m.name);
  assert.deepEqual(
    sorted.map((g) => g.account.id),
    ['gamma-selected', 'beta-active', 'zeta-new', 'alpha'],
  );

  // When a session overrides the active model, that model's provider comes first,
  // followed by the rest ordered by last_used_at desc -> created_at desc.
  const overridden = sortProviderGroups(groups, (m) => m.name, 'alpha/m1');
  assert.deepEqual(
    overridden.map((g) => g.account.id),
    ['alpha', 'beta-active', 'gamma-selected', 'zeta-new'],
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
      account: { id: 'used-earlier', created_at: 5, last_used_at: 200 },
      models: [{ name: 'used-earlier/m1', is_default: false, created_at: 5, last_used_at: 200 }],
    },
  ];

  const sorted = sortProviderGroups(groups, (m) => m.name);
  assert.deepEqual(
    sorted.map((g) => g.account.id),
    ['used-earlier', 'idle-with-new-model', 'idle-old'],
  );
});

test('sortModelsForDisplay orders selected first, then recently used, then recently added', () => {
  const models = [
    { name: 'm-a', is_default: false, last_used_at: null, created_at: 100 },
    { name: 'm-new', is_default: false, last_used_at: null, created_at: 500 },
    { name: 'm-used', is_default: false, last_used_at: 300, created_at: 50 },
    { name: 'm-default', is_default: true, last_used_at: 10, created_at: 10 },
  ];

  const sorted = sortModelsForDisplay(models, (m) => m.name, (m) => m.name);
  assert.deepEqual(
    sorted.map((m) => m.name),
    ['m-default', 'm-used', 'm-new', 'm-a'],
  );
});
