import React, { useMemo, useState } from 'react';
import { useChatContext } from '../state/ChatProvider';
import { postMessage } from '../vscode';
import { useT } from '../i18n';

/** Provider/protocol choices always come from the daemon catalog. */
export function ProviderSetupForm({ onSaved }: { onSaved?: () => void }) {
  const { state } = useChatContext();
  const t = useT();
  const providers = state.catalog?.providers ?? [];
  const protocols = state.catalog?.protocols ?? [];
  const [provider, setProvider] = useState(
    providers.find((entry) => entry.id === 'custom')?.id ?? providers[0]?.id ?? 'custom',
  );
  const [protocol, setProtocol] = useState(
    providers.find((entry) => entry.id === provider)?.default_protocol
      ?? protocols[0]?.id
      ?? 'chat-completions',
  );
  const [name, setName] = useState('');
  const [model, setModel] = useState('');
  const [baseUrl, setBaseUrl] = useState('');
  const [apiKey, setApiKey] = useState('');

  const providerOptions = useMemo(() => providers.map((entry) => ({
    value: entry.id,
    label: entry.id === 'custom' ? t('provider.custom') : entry.display_name,
  })), [providers, t]);
  const protocolOptions = useMemo(() => protocols.map((entry) => ({
    value: entry.id,
    label: entry.display_name,
  })), [protocols]);

  function changeProvider(next: string) {
    setProvider(next);
    const descriptor = providers.find((entry) => entry.id === next);
    if (descriptor) {
      setProtocol(descriptor.default_protocol);
      setBaseUrl(descriptor.default_base_url ?? '');
    }
  }

  function submit(event: React.FormEvent) {
    event.preventDefault();
    const account = name.trim();
    if (!account || !model.trim()) return;
    const endpointId = `${account}-default`;
    postMessage({
      type: 'providerSetup',
      request: {
        account: {
          id: account,
          provider,
          protocol,
          api_key: apiKey.trim() || undefined,
          base_url: baseUrl.trim() || undefined,
        },
        endpoints: baseUrl.trim() ? [{
          id: endpointId,
          account,
          protocol,
          base_url: baseUrl.trim(),
        }] : [],
        models: [{
          name: model.trim(),
          model: model.trim(),
          endpoint: baseUrl.trim() ? endpointId : undefined,
        }],
        set_default: true,
      },
    });
    setName('');
    setModel('');
    setApiKey('');
    onSaved?.();
  }

  return (
    <form className="provider-form" onSubmit={submit}>
      <select value={provider} onChange={(event) => changeProvider(event.target.value)} required>
        {providerOptions.map((option) => <option key={option.value} value={option.value}>{option.label}</option>)}
      </select>
      <select value={protocol} onChange={(event) => setProtocol(event.target.value)} required>
        {protocolOptions.map((option) => <option key={option.value} value={option.value}>{option.label}</option>)}
      </select>
      <input value={name} onChange={(event) => setName(event.target.value)} placeholder={t('setup.providerName')} required />
      <input value={model} onChange={(event) => setModel(event.target.value)} placeholder={t('setup.model')} required />
      <input value={baseUrl} onChange={(event) => setBaseUrl(event.target.value)} placeholder={t('setup.baseUrl')} />
      <input value={apiKey} onChange={(event) => setApiKey(event.target.value)} placeholder={t('setup.apiKey')} type="password" />
      <button className="setup-primary setup-wide" type="submit">{t('provider.saveProvider')}</button>
    </form>
  );
}
