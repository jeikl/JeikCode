import assert from 'node:assert/strict';
import test from 'node:test';
import { readFileSync } from 'node:fs';
import vm from 'node:vm';
import ts from 'typescript';

function loadPromptsSync() {
  const source = readFileSync(new URL('./promptsSync.ts', import.meta.url), 'utf8');
  const code = ts.transpileModule(source, {
    compilerOptions: {
      module: ts.ModuleKind.CommonJS,
      target: ts.ScriptTarget.ES2022,
    },
  }).outputText;
  const exports = {};
  vm.runInNewContext(code, {
    exports,
    setTimeout,
    clearTimeout,
  });
  return exports;
}

const { validatePromptBlockName, createActivePromptsWatcher } = loadPromptsSync();

test('validatePromptBlockName accepts safe names and rejects illegal filename chars', () => {
  assert.equal(validatePromptBlockName('System Rules'), null);
  assert.equal(validatePromptBlockName('中文规则_v2'), null);
  assert.notEqual(validatePromptBlockName('   '), null);
  assert.notEqual(validatePromptBlockName('bad/name'), null);
  assert.notEqual(validatePromptBlockName('bad\\name'), null);
  assert.notEqual(validatePromptBlockName('bad:name'), null);
  assert.notEqual(validatePromptBlockName('bad*name'), null);
  assert.notEqual(validatePromptBlockName('..'), null);
  assert.notEqual(validatePromptBlockName('a'.repeat(65)), null);
});

test('createActivePromptsWatcher tears down timers/listeners on stop and pauses when hidden', async () => {
  let visible = true;
  let baseline = 'stamp-1';
  let diskStamp = 'stamp-1';
  const sseListeners = new Set();
  const visListeners = new Set();
  const scheduled = new Map();
  let nextTimerId = 1;
  const changedEvents = [];

  const watcher = createActivePromptsWatcher({
    isVisible: () => visible,
    getBaselineStamp: () => baseline,
    fetchStamp: async () => diskStamp,
    matchesEvent: (ev) => ev.type === 'prompts_changed',
    onDiskStampChanged: (next) => {
      changedEvents.push(next);
      baseline = next;
    },
    subscribeGlobalEvent: (cb) => {
      sseListeners.add(cb);
      return () => sseListeners.delete(cb);
    },
    subscribeVisibility: (cb) => {
      visListeners.add(cb);
      return () => visListeners.delete(cb);
    },
    setTimer: (fn) => {
      const id = nextTimerId++;
      scheduled.set(id, fn);
      return id;
    },
    clearTimer: (id) => {
      scheduled.delete(id);
    },
  });

  assert.equal(sseListeners.size, 1);
  assert.equal(visListeners.size, 1);
  assert.equal(scheduled.size, 1);

  // Hiding pauses pending poll timers
  visible = false;
  for (const cb of visListeners) cb();
  assert.equal(scheduled.size, 0);

  // Returning visible immediately checks and reschedules
  diskStamp = 'stamp-2';
  visible = true;
  for (const cb of visListeners) cb();
  await new Promise((r) => setTimeout(r, 15));
  assert.deepEqual(changedEvents, ['stamp-2']);
  assert.equal(scheduled.size, 1);

  // SSE event triggers immediate check
  diskStamp = 'stamp-3';
  for (const cb of sseListeners) cb({ type: 'prompts_changed' });
  await new Promise((r) => setTimeout(r, 15));
  assert.deepEqual(changedEvents, ['stamp-2', 'stamp-3']);

  // Stop cleans up all timers and listeners cleanly
  watcher.stop();
  assert.equal(sseListeners.size, 0);
  assert.equal(visListeners.size, 0);
  assert.equal(scheduled.size, 0);
});
