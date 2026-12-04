import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  SYSTEM_SETTINGS_UI_STATE_KEY,
  loadSettingsUiState,
  patchSettingsUiState,
  settingsScopeKey,
} from './settingsUiState.ts';

function installMemoryStorage() {
  const map = new Map<string, string>();
  (globalThis as any).localStorage = {
    getItem: (k: string) => map.get(k) ?? null,
    setItem: (k: string, v: string) => {
      map.set(k, String(v));
    },
    removeItem: (k: string) => {
      map.delete(k);
    },
    clear: () => {
      map.clear();
    },
  };
  return map;
}

test('settingsScopeKey normalizes Windows slashes and case', () => {
  assert.equal(settingsScopeKey('global', 'E:/code/jeikcode'), 'global');
  assert.equal(
    settingsScopeKey('workspace', 'E:\\Code\\JeikCode\\'),
    'workspace:e:/code/jeikcode',
  );
});

test('patchSettingsUiState merges nested tabs and scope maps without clobbering siblings', () => {
  const store = installMemoryStorage();
  try {
    patchSettingsUiState({
      activeTab: 'prompts',
      prompts: {
        scope: 'workspace',
        selectedCwd: 'E:/code/jeikcode',
        expandedIdsByScope: { 'workspace:e:/code/jeikcode': ['custom-1'] },
      },
    });
    patchSettingsUiState({
      mcpSkills: {
        subKind: 'skills',
        scope: 'global',
        skillsMode: 'json',
        expandedMcpByScope: { global: ['web-search'] },
      },
      prompts: {
        expandedIdsByScope: { global: ['sys-2'] },
      },
    });

    const loaded = loadSettingsUiState();
    assert.equal(loaded.activeTab, 'prompts');
    assert.equal(loaded.mcpSkills?.subKind, 'skills');
    assert.equal(loaded.mcpSkills?.skillsMode, 'json');
    assert.deepEqual(loaded.prompts?.expandedIdsByScope, {
      'workspace:e:/code/jeikcode': ['custom-1'],
      global: ['sys-2'],
    });
    assert.ok(store.has(SYSTEM_SETTINGS_UI_STATE_KEY));
  } finally {
    delete (globalThis as any).localStorage;
  }
});
