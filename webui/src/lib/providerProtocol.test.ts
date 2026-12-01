import assert from 'node:assert/strict';
import test from 'node:test';
import {
  PROVIDER_TYPE_OPTIONS,
  normalizeProviderType,
  protocolTag,
  toPresetProviderId,
} from './providerProtocol.ts';

test('PROVIDER_TYPE_OPTIONS only lists the four protocols without parentheses or ollama', () => {
  assert.deepEqual(PROVIDER_TYPE_OPTIONS, [
    { value: 'chat-completions', label: 'OpenAI Chat Completions' },
    { value: 'responses', label: 'OpenAI Responses' },
    { value: 'anthropic', label: 'Anthropic Messages' },
    { value: 'gemini', label: 'Gemini' },
  ]);
});

test('normalizeProviderType and toPresetProviderId accept case-insensitive and legacy aliases', () => {
  for (const alias of [
    undefined,
    '',
    'chat-completions',
    'CHAT-COMPLETIONS',
    'chat',
    'Chat',
    'openai',
    'OpenAI-Compatible',
    'openai-compat',
  ]) {
    assert.equal(normalizeProviderType(alias), 'chat-completions', `alias=${String(alias)}`);
    assert.equal(toPresetProviderId(alias), 'chat-completions', `persist=${String(alias)}`);
  }

  for (const alias of ['responses', 'RESPONSES', 'responses-compatible', 'OpenAI-Responses']) {
    assert.equal(normalizeProviderType(alias), 'responses', `alias=${alias}`);
    assert.equal(toPresetProviderId(alias), 'responses', `persist=${alias}`);
  }

  for (const alias of ['anthropic', 'Anthropic', 'anthropic-compatible', 'CLAUDE']) {
    assert.equal(normalizeProviderType(alias), 'anthropic', `alias=${alias}`);
    assert.equal(toPresetProviderId(alias), 'anthropic', `persist=${alias}`);
  }

  for (const alias of ['gemini', 'GEMINI', 'gemini-compatible', 'Google-Gemini']) {
    assert.equal(normalizeProviderType(alias), 'gemini', `alias=${alias}`);
    assert.equal(toPresetProviderId(alias), 'gemini', `persist=${alias}`);
  }

  // 历史内置厂商预设（如 deepseek / ollama）保持兼容与原值。
  assert.equal(normalizeProviderType('deepseek'), 'deepseek');
  assert.equal(toPresetProviderId('deepseek'), 'deepseek');
  assert.equal(normalizeProviderType('ollama'), 'ollama');
  assert.equal(protocolTag('ollama'), null);
});
