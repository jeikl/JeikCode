import assert from 'node:assert/strict';
import test from 'node:test';
import {
  PROVIDER_TYPE_OPTIONS,
  normalizeGeminiBaseUrl,
  normalizeProviderType,
  protocolTag,
  toPresetProviderId,
} from './providerProtocol.ts';

test('normalizeGeminiBaseUrl replaces /v1 and completes host-only URLs with /v1beta', () => {
  assert.equal(normalizeGeminiBaseUrl(''), '');
  assert.equal(normalizeGeminiBaseUrl('   '), '');
  assert.equal(
    normalizeGeminiBaseUrl('http://127.0.0.1:3425/v1'),
    'http://127.0.0.1:3425/v1beta',
  );
  assert.equal(
    normalizeGeminiBaseUrl('http://127.0.0.1:3425/v1/'),
    'http://127.0.0.1:3425/v1beta',
  );
  assert.equal(
    normalizeGeminiBaseUrl('http://127.0.0.1:3425'),
    'http://127.0.0.1:3425/v1beta',
  );
  assert.equal(
    normalizeGeminiBaseUrl('http://127.0.0.1:3425/'),
    'http://127.0.0.1:3425/v1beta',
  );
  assert.equal(
    normalizeGeminiBaseUrl('https://proxy.example.com/custom'),
    'https://proxy.example.com/custom/v1beta',
  );
  assert.equal(
    normalizeGeminiBaseUrl('https://generativelanguage.googleapis.com/v1beta/'),
    'https://generativelanguage.googleapis.com/v1beta',
  );
  assert.equal(
    normalizeGeminiBaseUrl('http://127.0.0.1:3425/v3'),
    'http://127.0.0.1:3425/v3',
  );
  assert.equal(
    normalizeGeminiBaseUrl('http://127.0.0.1:3425/v3/'),
    'http://127.0.0.1:3425/v3',
  );
  assert.equal(
    normalizeGeminiBaseUrl('https://generativelanguage.googleapis.com/v1alpha'),
    'https://generativelanguage.googleapis.com/v1alpha',
  );
  assert.equal(
    normalizeGeminiBaseUrl('http://localhost:8080/v10'),
    'http://localhost:8080/v10',
  );
  assert.equal(
    normalizeGeminiBaseUrl('https://v2.example.com'),
    'https://v2.example.com/v1beta',
  );
  assert.equal(
    normalizeGeminiBaseUrl('https://proxy.example.com/v2ray'),
    'https://proxy.example.com/v2ray/v1beta',
  );
});

test('PROVIDER_TYPE_OPTIONS only lists the four protocols without parentheses', () => {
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

  // 内置厂商预设（如 deepseek）保持原值。
  assert.equal(normalizeProviderType('deepseek'), 'deepseek');
  assert.equal(toPresetProviderId('deepseek'), 'deepseek');
});

test('protocolTag assigns distinct tones to all four standard protocols', () => {
  const tones = new Set([
    protocolTag('chat-completions')?.tone,
    protocolTag('responses')?.tone,
    protocolTag('anthropic')?.tone,
    protocolTag('gemini')?.tone,
  ]);
  assert.equal(tones.size, 4);
  assert.equal(protocolTag('chat-completions')?.tone, 'green');
  assert.equal(protocolTag('responses')?.tone, 'green-deep');
});
