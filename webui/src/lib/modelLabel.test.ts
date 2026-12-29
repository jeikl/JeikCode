import assert from 'node:assert/strict';
import test from 'node:test';
import { modelAliasLabel, modelSelectionLabel, modelSourceLabel, providerDisplayName } from './modelLabel.ts';

test('labels ignore legacy display_name and use the wire model id', () => {
  assert.equal(
    modelAliasLabel({ provider: 'legacy-selection', model: 'gemini-3.8-flash', display_name: 'old-alias' }),
    'gemini-3.8-flash',
  );
  assert.equal(
    modelAliasLabel({ provider: 'newapi-2/gpt-4o', model: 'gpt-4o', display_name: 'old-alias' }),
    'gpt-4o',
  );
  assert.equal(
    providerDisplayName({ name: 'newapi/gpt-4o', model: 'gpt-4o', display_name: 'old-alias' }),
    'gpt-4o',
  );
  assert.equal(providerDisplayName({ name: 'legacy-alias', model: '' }), 'legacy-alias');
});

test('composer label shows the provider selection id when enabled', () => {
  const model = { provider: 'liulanggu/gpt-6.2-sol', model: 'gpt-6.2-sol' };
  assert.equal(modelSelectionLabel(model, false), 'gpt-6.2-sol');
  assert.equal(modelSelectionLabel(model, true), 'liulanggu/gpt-6.2-sol');
});

test('composer label falls back to the wire model when the provider id is empty', () => {
  assert.equal(modelSelectionLabel({ provider: '', model: 'gpt-6.2-sol' }, true), 'gpt-6.2-sol');
});

test('source is account/modelId', () => {
  assert.equal(
    modelSourceLabel({
      account: 'maxmd',
      model: 'deepseek-v4-flash-0731',
      provider_type: 'openai',
    }),
    'maxmd/deepseek-v4-flash-0731',
  );
});

test('source falls back to provider_type/modelId without account', () => {
  assert.equal(
    modelSourceLabel({
      model: 'MiniMax-M3',
      provider_type: 'openai',
    }),
    'openai/MiniMax-M3',
  );
});
