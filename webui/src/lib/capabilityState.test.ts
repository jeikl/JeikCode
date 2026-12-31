import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  capabilityPendingKey,
  effectiveProjectDisabled,
  hasConnectingMcpServer,
  isCapabilityRefreshCurrent,
  isSkillDisabledId,
  normalizeCapabilityDir,
  toggleSkillDisabledList,
  toMcpStatusMap,
  withPendingCapabilityOverrides,
  type PendingCapabilityToggle,
} from './capabilityState.ts';
import type { CapabilityItem } from '../api';

function item(overrides: Partial<CapabilityItem> = {}): CapabilityItem {
  return {
    kind: 'skill',
    id: 'find-skills',
    name: 'find-skills',
    description: '',
    global_disabled: false,
    project_disabled: false,
    effective_disabled: false,
    ...overrides,
  };
}

test('no pending intent returns the same snapshot', () => {
  const items = [item()];
  assert.equal(withPendingCapabilityOverrides(items, []), items);
});

test('project intent keeps the optimistic off state after a stale snapshot', () => {
  const pending: PendingCapabilityToggle[] = [
    { kind: 'skill', id: 'find-skills', scope: 'project', disabled: true },
  ];
  const [row] = withPendingCapabilityOverrides([item()], pending);
  assert.equal(row.project_disabled, true);
  assert.equal(row.project_override, true);
  assert.equal(row.global_disabled, false);
  assert.equal(row.effective_disabled, true);
});

test('global intent applies to the global scope when project inherits', () => {
  const pending: PendingCapabilityToggle[] = [
    { kind: 'mcp', id: 'brave-search', scope: 'global', disabled: true },
  ];
  const [row] = withPendingCapabilityOverrides(
    [item({ kind: 'mcp', id: 'brave-search' })],
    pending,
  );
  assert.equal(row.global_disabled, true);
  assert.equal(row.project_override, null);
  assert.equal(row.effective_disabled, true);
  assert.equal(effectiveProjectDisabled(row), true);
});

test('project enable overrides global disable', () => {
  const pending: PendingCapabilityToggle[] = [
    { kind: 'mcp', id: 'chrome-devtools', scope: 'project', disabled: false },
  ];
  const [row] = withPendingCapabilityOverrides(
    [item({ kind: 'mcp', id: 'chrome-devtools', global_disabled: true, effective_disabled: true })],
    pending,
  );
  assert.equal(row.global_disabled, true);
  assert.equal(row.project_disabled, false);
  assert.equal(row.project_override, false);
  assert.equal(row.effective_disabled, false);
  assert.equal(effectiveProjectDisabled(row), false);
});

test('global and project intents compose with project precedence', () => {
  const pending: PendingCapabilityToggle[] = [
    { kind: 'skill', id: 'find-skills', scope: 'project', disabled: true },
    { kind: 'skill', id: 'find-skills', scope: 'global', disabled: false },
  ];
  const [row] = withPendingCapabilityOverrides(
    [item({ global_disabled: true, project_disabled: true, project_override: true, effective_disabled: true })],
    pending,
  );
  assert.equal(row.global_disabled, false);
  assert.equal(row.project_disabled, true);
  assert.equal(row.project_override, true);
  assert.equal(row.effective_disabled, true);
});

test('unrelated rows are returned untouched', () => {
  const other = item({ id: 'other-skill' });
  const result = withPendingCapabilityOverrides(
    [other],
    [{ kind: 'skill', id: 'find-skills', scope: 'project', disabled: true }],
  );
  assert.equal(result[0], other);
});

test('only the newest request for the visible project may apply', () => {
  assert.equal(isCapabilityRefreshCurrent(2, 2, 'a|b', 'a|b'), true);
  assert.equal(isCapabilityRefreshCurrent(1, 2, 'a|b', 'a|b'), false);
  assert.equal(isCapabilityRefreshCurrent(2, 2, 'a|b', 'other|b'), false);
});

test('pending keys are stable per kind/id/scope', () => {
  assert.equal(capabilityPendingKey('skill', 'x', 'project'), 'skill:x:project');
  assert.notEqual(
    capabilityPendingKey('skill', 'x', 'project'),
    capabilityPendingKey('skill', 'x', 'global'),
  );
});

test('directory comparison tolerates slashes, trailing slash, and case', () => {
  assert.equal(normalizeCapabilityDir('E:\\code\\JeikCode\\'), normalizeCapabilityDir('e:/code/jeikcode'));
});

test('hasConnectingMcpServer detects enabled connecting servers and ignores disabled ones', () => {
  assert.equal(
    hasConnectingMcpServer(
      [
        { name: 'ddg-search', disabled: false },
        { name: 'brave-search', disabled: false },
      ],
      {
        'ddg-search': { status: 'connecting' },
        'brave-search': { status: 'connected', tool_count: 3 },
      },
    ),
    true,
  );
  assert.equal(
    hasConnectingMcpServer(
      [
        { name: 'ddg-search', disabled: true },
        { name: 'brave-search', disabled: false },
      ],
      {
        'ddg-search': { status: 'connecting' },
        'brave-search': { status: 'connected', tool_count: 3 },
      },
    ),
    false,
  );
  assert.equal(hasConnectingMcpServer([{ name: 'ddg-search' }], undefined), false);
});

test('toMcpStatusMap maps /mcp/status rows cleanly by server name', () => {
  const mapped = toMcpStatusMap({
    trusted: true,
    blocked: [],
    servers: [
      { name: 'ddg-search', status: 'connected', tool_count: 2 },
      { name: 'broken', status: 'error', error: 'timeout' },
    ],
  });
  assert.deepEqual(mapped['ddg-search'], { status: 'connected', tool_count: 2 });
  assert.deepEqual(mapped['broken'], { status: 'error', error: 'timeout' });
});

test('isSkillDisabledId and toggleSkillDisabledList align with Rust legacy bare-name rules', () => {
  assert.equal(isSkillDisabledId(['foo'], 'skills:foo'), true);
  assert.equal(isSkillDisabledId(['skills:foo'], 'foo'), true);
  assert.equal(isSkillDisabledId(['bar'], 'myplugin:bar'), false);
  assert.deepEqual(toggleSkillDisabledList(['foo'], 'skills:foo'), []);
  assert.deepEqual(toggleSkillDisabledList([], 'skills:foo'), ['skills:foo']);
});

test('normalizeCapabilityDir strips Windows verbatim prefix before comparing', () => {
  assert.equal(
    normalizeCapabilityDir('\\\\?\\E:\\code\\jeikcode\\'),
    normalizeCapabilityDir('e:/code/jeikcode'),
  );
});
