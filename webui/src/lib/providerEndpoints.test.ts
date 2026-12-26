import assert from 'node:assert/strict';
import test from 'node:test';
import type { AccountInfo, EndpointInfo } from '../api.ts';
import {
  buildProviderEndpointChoices,
  collectAccountProtocols,
  computeDuplicateModelBadges,
  formatProtocolShortLabel,
  mergeUpstreamModelCandidates,
  providerModelSelectionId,
  resolveModelProtocol,
  resolveProviderEndpointValue,
} from './providerEndpoints.ts';

const account: AccountInfo = {
  id: 'relay',
  provider: 'custom',
  type: 'chat-completions',
  base_url: 'https://account.example/v1',
  default_endpoint: 'relay-b',
  has_api_key: true,
};

const endpoints: EndpointInfo[] = [
  { id: 'relay-a', account: 'relay', protocol: 'chat-completions', base_url: 'https://a.example/v1' },
  { id: 'relay-b', account: 'relay', protocol: 'responses', base_url: 'https://b.example/v1' },
  { id: 'other', account: 'other', protocol: 'chat-completions', base_url: 'https://other.example/v1' },
];

test('model endpoint choices expose Base URLs and auto-pick a sole URL', () => {
  const choices = buildProviderEndpointChoices(account, [endpoints[0]!]);
  assert.deepEqual(choices, [{
    value: 'relay-a',
    label: 'https://a.example/v1',
    protocol: 'chat-completions',
  }]);
  assert.equal(resolveProviderEndpointValue(choices, ''), 'relay-a');
});

test('multiple protocol+URL pairs stay distinct and default to the first endpoint', () => {
  const choices = buildProviderEndpointChoices(account, endpoints);
  assert.deepEqual(choices.map((choice) => choice.label), [
    'https://a.example/v1',
    'https://b.example/v1',
  ]);
  assert.equal(resolveProviderEndpointValue(choices, 'relay-a'), 'relay-a');
  assert.equal(resolveProviderEndpointValue(choices, ''), 'relay-a');
});

test('the same URL under different protocols remains two endpoint choices', () => {
  const choices = buildProviderEndpointChoices(account, [
    endpoints[0]!,
    { ...endpoints[0]!, id: 'relay-a-responses', protocol: 'responses' },
  ]);
  assert.equal(choices.length, 2);
  assert.equal(choices[0]!.value, 'relay-a');
  assert.equal(choices[1]!.value, 'relay-a-responses');
  assert.equal(resolveProviderEndpointValue(choices, 'relay-a-responses'), 'relay-a-responses');
});

test('legacy accounts without explicit endpoints use their account Base URL', () => {
  const choices = buildProviderEndpointChoices(account, []);
  assert.deepEqual(choices, [{
    value: '',
    label: 'https://account.example/v1',
    protocol: 'chat-completions',
  }]);
  assert.equal(resolveProviderEndpointValue(choices, ''), '');
});

test('all-endpoint refresh prefers the recommended route and keeps alternates', () => {
  const merged = mergeUpstreamModelCandidates([
    { endpoint: endpoints[0]!, models: [{ id: 'shared' }, { id: 'chat-only' }] },
    { endpoint: endpoints[1]!, models: [{ id: 'shared', recommended_endpoint: true }, { id: 'responses-only' }] },
  ]);
  assert.deepEqual(merged.map((model) => model.id), ['shared', 'chat-only', 'responses-only']);
  assert.equal(merged[0]!.endpoint, 'relay-b');
  assert.equal(merged[0]!.protocol, 'responses');
  assert.equal(merged[0]!.recommended_endpoint, true);
  assert.deepEqual(merged[0]!.endpoint_candidates.map((entry) => entry.endpoint), ['relay-a', 'relay-b']);
});

test('accounts without any URL expose no endpoint choices', () => {
  const choices = buildProviderEndpointChoices({ ...account, base_url: '' }, []);
  assert.deepEqual(choices, []);
  assert.equal(resolveProviderEndpointValue(choices, 'stale'), '');
});

test('new model selection ids are account/model id', () => {
  assert.equal(providerModelSelectionId('relay', 'gpt-4o'), 'relay/gpt-4o');
});

test('collectAccountProtocols deduplicates protocols in endpoint order with account fallback', () => {
  assert.deepEqual(
    collectAccountProtocols(account, [
      endpoints[0]!,
      { ...endpoints[0]!, id: 'relay-a2', base_url: 'https://a2.example/v1' },
      endpoints[1]!,
    ]),
    ['chat-completions', 'responses'],
  );
  assert.deepEqual(collectAccountProtocols(account, []), ['chat-completions']);
  assert.deepEqual(collectAccountProtocols(undefined, endpoints), []);
});

test('resolveModelProtocol prefers bound endpoint protocol over provider type', () => {
  assert.equal(
    resolveModelProtocol({ type: 'chat-completions', endpoint: 'relay-b' }, endpoints),
    'responses',
  );
  assert.equal(
    resolveModelProtocol({ type: 'anthropic', endpoint: undefined }, endpoints),
    'anthropic',
  );
});

test('formatProtocolShortLabel returns crisp labels for standard protocols', () => {
  assert.equal(formatProtocolShortLabel('chat-completions'), 'Chat Completions');
  assert.equal(formatProtocolShortLabel('responses'), 'Responses');
  assert.equal(formatProtocolShortLabel('anthropic'), 'Anthropic');
  assert.equal(formatProtocolShortLabel('gemini'), 'Gemini');
});

test('computeDuplicateModelBadges numbers duplicated models by suffix and skips unique entries', () => {
  const badges = computeDuplicateModelBadges([
    { name: 'openai-default/gpt-4o', model: 'gpt-4o', account: 'openai-default' },
    { name: 'openai-default/gpt-4o-2', model: 'gpt-4o', account: 'openai-default' },
    { name: 'openai-default/gpt-4o-4', model: 'gpt-4o', account: 'openai-default' },
    { name: 'openai-default/o3-mini', model: 'o3-mini', account: 'openai-default' },
  ]);
  assert.equal(badges.get('openai-default/gpt-4o'), 1);
  assert.equal(badges.get('openai-default/gpt-4o-2'), 2);
  assert.equal(badges.get('openai-default/gpt-4o-4'), 4);
  assert.equal(badges.has('openai-default/o3-mini'), false);
});
