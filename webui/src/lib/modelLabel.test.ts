import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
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

test('composer provider toggle shows the right-side badge without prefixing the model name', () => {
  const selectorSrc = readFileSync(join(process.cwd(), 'src/components/ModelSelector.tsx'), 'utf8');
  assert.match(selectorSrc, /const showProviderBadge = isComposer && showProviderInModelLabel;/);
  assert.match(selectorSrc, /showProviderBadge \? ' is-show-provider' : ''/);
  assert.match(selectorSrc, /<span class="model-capsule-name">\{modelAliasLabel\(current\)\}<\/span>/);

  const css = readFileSync(join(process.cwd(), 'src/styles/app.css'), 'utf8');
  assert.match(
    css,
    /\.input-footer-primary\s+\.composer-model-controls\s+\.model-capsule-trigger\.is-show-provider\s+\.model-capsule-provider-badge/,
  );
  assert.match(
    css,
    /\.top-nav-model-slot\s+\.model-capsule-trigger\.is-show-provider\s+\.model-capsule-provider-badge/,
  );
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
