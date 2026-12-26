import assert from 'node:assert/strict';
import test from 'node:test';
import { modelAliasLabel, modelSourceLabel, providerDisplayName } from './modelLabel.ts';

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
