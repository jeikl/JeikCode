import React, { useState } from 'react';
import { postMessage } from '../vscode';
import { useChatContext } from '../state/ChatProvider';
import { MsgKey, useT } from '../i18n';
import { ProviderSetupForm } from './ProviderSetupForm';

interface QuickAction {
  id: string;
  labelKey: MsgKey;
  icon: string;
}

const quickActions: QuickAction[] = [
  { id: 'intro', labelKey: 'welcome.quick.intro', icon: '💡' },
  { id: 'projectOverview', labelKey: 'welcome.quick.projectOverview', icon: '🗂️' },
  { id: 'improvements', labelKey: 'welcome.quick.improvements', icon: '🔎' },
  { id: 'devPlan', labelKey: 'welcome.quick.devPlan', icon: '🧭' },
  { id: 'configuration', labelKey: 'welcome.quick.configuration', icon: '⚙️' },
  { id: 'tips', labelKey: 'welcome.quick.tips', icon: '✨' },
];

export function WelcomeScreen() {
  const { state, refreshSetupState } = useChatContext();
  const t = useT();
  const [manualOpen, setManualOpen] = useState(false);

  function handleAction(action: string) {
    postMessage({ type: 'quickAction', action });
  }

  const needsSetup = state.setupRequired || state.providers.length === 0;

  return (
    <div className="welcome-screen">
      <div className="welcome-content">
        <h1 className="welcome-title">JeikCode</h1>
        <p className="welcome-subtitle">
          {needsSetup ? t('welcome.subtitle.setup') : t('welcome.subtitle.ready')}
        </p>

        {needsSetup && (
          <section className="setup-card">
            <div className="setup-step">
              <div className="setup-copy">
                <div className="setup-title">{t('setup.models')}</div>
                <div className="setup-subtitle">
                  {state.providers.length > 0
                    ? t('setup.providersConfigured', { count: state.providers.length })
                    : t('setup.addProviderManually')}
                </div>
              </div>
            </div>

            <button type="button" className="setup-secondary setup-wide" onClick={() => setManualOpen(!manualOpen)}>
              {t('setup.addProviderManually')}
            </button>

            {manualOpen && (state.catalog ? (
              <ProviderSetupForm onSaved={() => setManualOpen(false)} />
            ) : (
              <button type="button" className="setup-secondary setup-wide" onClick={refreshSetupState}>
                {t('provider.refresh')}
              </button>
            ))}

            {state.setupStatus && <div className="setup-status">{state.setupStatus}</div>}
            {state.setupError && <div className="setup-error">{state.setupError}</div>}
          </section>
        )}

        <div className="quick-actions">
          {quickActions.map((a) => (
            <button
              key={a.id}
              type="button"
              className="quick-action-card"
              onClick={() => handleAction(a.id)}
            >
              <span className="quick-action-icon">{a.icon}</span>
              <span className="quick-action-label">{t(a.labelKey)}</span>
            </button>
          ))}
        </div>
      </div>
    </div>
  );
}
