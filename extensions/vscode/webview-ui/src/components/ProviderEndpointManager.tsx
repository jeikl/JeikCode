import React, { useEffect, useMemo, useState } from 'react';
import { useChatContext } from '../state/ChatProvider';
import { postMessage } from '../vscode';
import { useT } from '../i18n';
import type { EndpointInfo } from '../state/types';

export function ProviderEndpointManager() {
  const { state, refreshSetupState } = useChatContext();
  const t = useT();
  const accounts = state.accounts ?? [];
  const endpoints = state.endpoints ?? [];
  const protocols = state.catalog?.protocols ?? [];
  const [account, setAccount] = useState(accounts[0]?.id ?? '');
  const [protocol, setProtocol] = useState(protocols[0]?.id ?? 'chat-completions');
  const [baseUrl, setBaseUrl] = useState('');
  const [editing, setEditing] = useState<EndpointInfo | null>(null);
  const [editProtocol, setEditProtocol] = useState('');
  const [editBaseUrl, setEditBaseUrl] = useState('');
  const accountOptions = useMemo(() => accounts.map((entry) => ({
    value: entry.id,
    label: entry.id,
  })), [accounts]);

  useEffect(() => {
    if (!account && accounts[0]) setAccount(accounts[0].id);
  }, [accounts, account]);

  function startEdit(endpoint: EndpointInfo) {
    setEditing(endpoint);
    setEditProtocol(endpoint.protocol);
    setEditBaseUrl(endpoint.base_url);
  }

  return (
    <section className="settings-section">
      <div className="settings-section-title">{t('provider.endpoints')}</div>
      {endpoints.length === 0 && <div className="settings-empty">{t('provider.noEndpoints')}</div>}
      {endpoints.map((endpoint) => (
        <div className="provider-row provider-endpoint-row" key={endpoint.id}>
          <div className="provider-row-main">
            <span title={endpoint.base_url}>{endpoint.base_url}</span>
            <small>{endpoint.account} · {endpoint.protocol}</small>
          </div>
          {state.accounts?.find((entry) => entry.id === endpoint.account)?.default_endpoint !== endpoint.id && (
            <button className="setup-secondary" onClick={() => postMessage({
              type: 'providerEndpointSave',
              id: endpoint.id,
              endpoint: { ...endpoint, set_default: true },
            })}>{t('provider.defaultEndpoint')}</button>
          )}
          <button className="setup-secondary" onClick={() => startEdit(endpoint)}>{t('provider.edit')}</button>
          <button className="setup-secondary" onClick={() => postMessage({
            type: 'providerEndpointDelete',
            id: endpoint.id,
          })}>{t('provider.delete')}</button>
        </div>
      ))}

      {editing && (
        <form className="provider-form" onSubmit={(event) => {
          event.preventDefault();
          if (!editBaseUrl.trim()) return;
          postMessage({
            type: 'providerEndpointSave',
            id: editing.id,
            endpoint: {
              id: editing.id,
              account: editing.account,
              protocol: editProtocol,
              base_url: editBaseUrl.trim(),
            },
          });
          setEditing(null);
        }}>
          <select value={editProtocol} onChange={(event) => setEditProtocol(event.target.value)} required>
            {protocols.map((option) => <option key={option.id} value={option.id}>{option.label}</option>)}
          </select>
          <input value={editBaseUrl} onChange={(event) => setEditBaseUrl(event.target.value)} placeholder={t('setup.baseUrl')} required />
          <button className="setup-primary setup-wide" type="submit">{t('provider.saveProvider')}</button>
          <button className="setup-secondary setup-wide" type="button" onClick={() => setEditing(null)}>{t('setup.cancel')}</button>
        </form>
      )}

      {!editing && (
        <form className="provider-form" onSubmit={(event) => {
          event.preventDefault();
          if (!account || !baseUrl.trim()) return;
          postMessage({
            type: 'providerEndpointSave',
            endpoint: {
              id: `${account}-endpoint`,
              account,
              protocol,
              base_url: baseUrl.trim(),
              set_default: true,
            },
          });
          setBaseUrl('');
        }}>
          <select value={account} onChange={(event) => setAccount(event.target.value)} required>
            {accountOptions.map((option) => <option key={option.value} value={option.value}>{option.label}</option>)}
          </select>
          <select value={protocol} onChange={(event) => setProtocol(event.target.value)} required>
            {protocols.map((option) => <option key={option.id} value={option.id}>{option.label}</option>)}
          </select>
          <input value={baseUrl} onChange={(event) => setBaseUrl(event.target.value)} placeholder={t('setup.baseUrl')} required />
          <button className="setup-primary setup-wide" type="submit">{t('provider.addEndpoint')}</button>
        </form>
      )}
      {!state.catalog && (
        <button className="setup-secondary setup-wide" onClick={refreshSetupState}>{t('provider.refresh')}</button>
      )}
    </section>
  );
}
