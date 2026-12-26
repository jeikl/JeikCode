import assert from 'node:assert/strict';
import test from 'node:test';
import { MockProviderStore } from './mock-provider-store.ts';

test('builtin provider catalog imports every opencode entry and sorts digits last', () => {
  const catalog = new MockProviderStore().catalog();
  assert.ok(catalog.providers.length >= 337);
  assert.equal(new Set(catalog.providers.map((provider) => provider.id)).size, catalog.providers.length);
  assert.equal(catalog.providers[0]?.id, 'custom');
  assert.equal(catalog.providers[0]?.display_name, 'custom');
  assert.ok(!catalog.providers.some((provider) => provider.id !== 'custom' && provider.display_name === 'Custom provider'));
  const imported = catalog.providers.filter((provider) => provider.id !== 'custom');
  const firstDigit = imported.findIndex((provider) => /^\d/.test(provider.display_name));
  assert.ok(firstDigit > 0);
  assert.ok(imported.slice(firstDigit).every((provider) => /^\d/.test(provider.display_name)));
  const alphabeticNames = imported.slice(0, firstDigit).map((provider) => provider.display_name.toLowerCase());
  assert.deepEqual(alphabeticNames, [...alphabeticNames].sort((a, b) => a < b ? -1 : a > b ? 1 : 0));
  assert.ok(catalog.providers.some((provider) => provider.id === 'github-copilot'));
  assert.ok(catalog.providers.some((provider) => provider.id === 'minimax-cn' && provider.display_name === 'MiniMax (CN)'));
  assert.ok(catalog.providers.some((provider) => provider.id === 'minimax' && provider.display_name === 'MiniMax'));
  assert.ok(catalog.providers.some((provider) => provider.id === 'stepfun' && provider.display_name === 'StepFun (CN)'));
  assert.ok(catalog.providers.some((provider) => provider.id === 'stepfun-ai' && provider.display_name === 'StepFun'));
  const openkodo = catalog.providers.find((provider) => provider.id === 'openkodo');
  assert.deepEqual(openkodo?.default_endpoints?.map((endpoint) => endpoint.protocol), [
    'chat-completions', 'responses', 'anthropic',
  ]);
  const mimo = catalog.providers.find((provider) => provider.id === 'xiaomi');
  assert.equal(mimo?.display_name, 'MiMo');
  assert.equal(mimo?.default_anthropic_auth_mode, 'bearer');
});

test('setup creates one account with multiple Base URL endpoints', () => {
  const store = new MockProviderStore();
  const initialEndpoints = store.config().endpoints?.length ?? 0;
  const result = store.setup({
    account: { id: 'relay', provider: 'custom', protocol: 'chat-completions', api_key: 'sk-mock' },
    endpoints: [
      { id: 'relay-default', account: 'relay', protocol: 'chat-completions', base_url: 'https://a.example/v1' },
      { id: 'relay-responses', account: 'relay', protocol: 'responses', base_url: 'https://b.example/v1' },
    ],
  });

  assert.equal(result.account_id, 'relay');
  assert.deepEqual(result.endpoint_ids, ['relay-default', 'relay-responses']);
  const config = store.config();
  assert.equal(config.accounts?.filter((account) => account.id === 'relay').length, 1);
  assert.equal(config.endpoints?.length, initialEndpoints + 2);
  assert.deepEqual(
    config.endpoints?.filter((endpoint) => endpoint.account === 'relay').map((endpoint) => endpoint.base_url),
    ['https://a.example/v1', 'https://b.example/v1'],
  );
  assert.equal(config.accounts?.find((account) => account.id === 'relay')?.default_endpoint, 'relay-default');
});

test('model endpoint choices keep ids while endpoint updates refresh the visible URL', () => {
  const store = new MockProviderStore();
  store.setup({
    account: { id: 'relay', provider: 'custom', protocol: 'chat-completions' },
    endpoints: [
      { id: 'relay-default', account: 'relay', protocol: 'chat-completions', base_url: 'https://a.example/v1' },
      { id: 'relay-backup', account: 'relay', protocol: 'chat-completions', base_url: 'https://backup.example/v1' },
    ],
  });
  const model = store.createModel({
    name: 'relay/chat',
    type: 'chat-completions',
    model: 'chat',
    account: 'relay',
    endpoint: 'relay-default',
  });

  store.updateEndpoint('relay-default', {
    id: 'relay-default',
    account: 'relay',
    protocol: 'chat-completions',
    base_url: 'https://a2.example/v1',
  });

  const updated = store.config().providers.find((provider) => provider.name === model.name);
  assert.equal(updated?.endpoint, 'relay-default');
  assert.equal(updated?.base_url, 'https://a2.example/v1');
});

test('mock upstream catalogs differ by endpoint protocol and URL', () => {
  const store = new MockProviderStore();
  const chat = store.upstreamModels({ account: 'openai-default', endpoint: 'openai-default-default' });
  const responses = store.upstreamModels({ account: 'openai-default', endpoint: 'openai-default-responses' });
  assert.ok(chat.some((model) => model.id === 'gpt-4o-mini'));
  assert.ok(!chat.some((model) => model.id === 'gpt-4.1'));
  assert.ok(responses.some((model) => model.id === 'gpt-4.1'));
  assert.ok(chat.some((model) => model.id === 'shared-chat'));
  assert.ok(responses.some((model) => model.id === 'shared-chat'));

  store.setup({
    account: { id: 'relay', provider: 'custom', protocol: 'chat-completions' },
    endpoints: [
      { id: 'relay-a', account: 'relay', protocol: 'chat-completions', base_url: 'https://a.example/v1' },
      { id: 'relay-b', account: 'relay', protocol: 'chat-completions', base_url: 'https://b.example/v1' },
    ],
  });
  assert.ok(store.upstreamModels({ account: 'relay', endpoint: 'relay-a' }).some((model) => model.id === 'relay-a-only'));
  assert.ok(store.upstreamModels({ account: 'relay', endpoint: 'relay-b' }).some((model) => model.id === 'relay-b-only'));
});

test('referenced endpoints cannot be deleted in the preview store', () => {
  const store = new MockProviderStore();
  assert.throws(
    () => store.deleteEndpoint('openai-default-default'),
    /still referenced by a model/,
  );
});

test('renaming the default model and switching accounts keep mock references coherent', () => {
  const store = new MockProviderStore();
  const renamed = store.updateModel('gemini-2.5-pro', { name: 'gemini-primary' });
  assert.equal(store.config().default_provider, 'gemini-primary');
  assert.equal(renamed.is_default, true);

  store.updateModel('gemini-primary', { account: 'openai-default' });
  const moved = store.config().providers.find((provider) => provider.name === 'gemini-primary');
  assert.equal(moved?.account, 'openai-default');
  assert.equal(moved?.endpoint, undefined);
  assert.equal(moved?.base_url, 'https://api.openai.com/v1');
  assert.equal(moved?.type, 'chat-completions');
});

test('cloneAccount duplicates account, endpoints, and models 1:1 with -2 suffix', () => {
  const store = new MockProviderStore();
  const cloned = store.cloneAccount('openai-default');
  assert.equal(cloned.id, 'openai-default-2');
  assert.equal(cloned.has_api_key, true);

  const config = store.config();
  const clonedEndpoints = config.endpoints?.filter((endpoint) => endpoint.account === 'openai-default-2') ?? [];
  assert.equal(clonedEndpoints.length, 2);
  assert.equal(cloned.default_endpoint, 'openai-default-2-default');

  const sourceModels = config.providers.filter((provider) => provider.account === 'openai-default');
  const clonedModels = config.providers.filter((provider) => provider.account === 'openai-default-2');
  assert.equal(clonedModels.length, sourceModels.length);
  assert.ok(clonedModels.every((model) => !model.is_default));
  assert.ok(clonedModels.every((model) => clonedEndpoints.some((endpoint) => endpoint.id === model.endpoint)));

  const clonedAgain = store.cloneAccount('openai-default');
  assert.equal(clonedAgain.id, 'openai-default-3');
});

test('endpoint full_url keeps exact URL verbatim without Gemini normalization', () => {
  const store = new MockProviderStore();
  const created = store.createEndpoint({
    id: 'google-exact',
    account: 'google-default',
    protocol: 'gemini',
    base_url: 'https://proxy.example/v1/custom-gemini',
    full_url: true,
  });
  assert.equal(created.base_url, 'https://proxy.example/v1/custom-gemini');
  assert.equal(created.full_url, true);

  store.updateEndpoint('google-exact', {
    id: 'google-exact',
    account: 'google-default',
    protocol: 'gemini',
    base_url: 'https://proxy.example/v1/custom-gemini-2',
    full_url: false,
  });
  const updated = store.config().endpoints?.find((ep) => ep.id === 'google-exact');
  assert.equal(updated?.full_url, undefined);
  assert.equal(updated?.base_url, 'https://proxy.example/v1/custom-gemini-2/v1beta');
});

test('cloneModel duplicates model under same account with -2 / -3 suffixes without stealing default', () => {
  const store = new MockProviderStore();
  const c2 = store.cloneModel('gemini-2.5-pro');
  assert.equal(c2.name, 'google-default/gemini-2.5-pro-2');
  assert.equal(c2.model, 'gemini-2.5-pro');
  assert.equal(c2.is_default, false);
  assert.equal(c2.display_name, undefined);

  const c3 = store.cloneModel(c2.name);
  assert.equal(c3.name, 'google-default/gemini-2.5-pro-3');
  assert.equal(store.config().default_provider, 'gemini-2.5-pro');
});

test('multimodal capability flags, skip_tls_verify, and full_url upstream guard stay in sync', () => {
  const store = new MockProviderStore();
  const setup = store.setup({
    account: {
      id: 'omni-gw',
      provider: 'custom',
      protocol: 'chat-completions',
      api_key: 'sk-omni',
      skip_tls_verify: true,
    },
    endpoints: [
      {
        id: 'omni-gw-full',
        account: 'omni-gw',
        protocol: 'chat-completions',
        base_url: 'https://proxy.example/custom/chat',
        full_url: true,
      },
    ],
    models: [
      {
        name: 'omni-gw/omni-1',
        model: 'omni-1',
        endpoint: 'omni-gw-full',
        supports_vision: true,
        supports_video: true,
        supports_audio: false,
        supports_rich_media: true,
      },
    ],
  });

  const account = store.config().accounts?.find((entry) => entry.id === setup.account_id);
  assert.equal(account?.skip_tls_verify, true);

  const created = store.models().find((entry) => entry.provider === 'omni-gw/omni-1');
  assert.equal(created?.supports_vision, true);
  assert.equal(created?.supports_video, true);
  assert.equal(created?.supports_audio, false);
  assert.equal(created?.supports_rich_media, true);

  const updated = store.updateModel('omni-gw/omni-1', { supports_audio: true, clear_supports_video: true });
  assert.equal(updated.supports_audio, true);
  assert.equal(updated.supports_video, undefined);

  const cloned = store.cloneModel('omni-gw/omni-1');
  assert.equal(cloned.supports_audio, true);
  assert.equal(cloned.supports_rich_media, true);

  assert.throws(
    () => store.upstreamModels({ account: 'omni-gw', endpoint: 'omni-gw-full' }),
    /full-URL endpoint/,
  );
});
