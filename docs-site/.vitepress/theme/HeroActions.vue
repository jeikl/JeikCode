<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import { useData, withBase } from 'vitepress'
import { getLocalePrefix, getThemeMessages } from './i18n'

const { lang, localeIndex } = useData()
const m = computed(() => getThemeMessages(localeIndex.value, lang.value))
const prefix = computed(() => getLocalePrefix(localeIndex.value, lang.value))

const rootRef = ref<HTMLElement | null>(null)
const open = ref(false)
const copied = ref<'ai' | 'unix' | 'windows' | null>(null)

const unixCommand = 'curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh'
const windowsCommand = 'irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex'

function toggleOpen() {
  open.value = !open.value
}

function handleDocumentClick(event: MouseEvent) {
  if (!rootRef.value?.contains(event.target as Node)) {
    open.value = false
  }
}

function handleKeydown(event: KeyboardEvent) {
  if (event.key === 'Escape') {
    open.value = false
  }
}

async function copyCommand(target: 'ai' | 'unix' | 'windows') {
  const command =
    target === 'ai'
      ? m.value.aiInstallPrompt
      : target === 'unix'
        ? unixCommand
        : windowsCommand
  try {
    await navigator.clipboard.writeText(command)
    copied.value = target
    window.setTimeout(() => {
      copied.value = null
    }, 1600)
  } catch {
    copied.value = null
  }
}

onMounted(() => {
  document.addEventListener('click', handleDocumentClick)
  document.addEventListener('keydown', handleKeydown)
})

onBeforeUnmount(() => {
  document.removeEventListener('click', handleDocumentClick)
  document.removeEventListener('keydown', handleKeydown)
})
</script>

<template>
  <div ref="rootRef" class="hero-actions">
    <div class="install-wrap">
      <button
        type="button"
        class="install-trigger"
        :aria-expanded="open"
        aria-controls="hero-install-menu"
        @click="toggleOpen"
      >
        <span>{{ m.quickInstall }}</span>
        <span class="install-chevron" :class="{ open }" aria-hidden="true">⌄</span>
      </button>

      <div v-if="open" id="hero-install-menu" class="install-menu">
        <div class="install-option ai-install-option">
          <div class="install-option-head">
            <span class="install-option-title">
              <strong>{{ m.aiInstallTitle }}</strong>
            </span>
            <button type="button" @click="copyCommand('ai')">
              {{ copied === 'ai' ? m.copied : m.copy }}
            </button>
          </div>
          <p class="ai-prompt-text">{{ m.aiInstallPrompt }}</p>
        </div>

        <div class="install-option">
          <div class="install-option-head">
            <span class="install-option-title">
              <strong>macOS / Linux / OpenWrt</strong>
              <small class="install-option-note">{{ m.autoInstallHint }}</small>
            </span>
            <button type="button" @click="copyCommand('unix')">
              {{ copied === 'unix' ? m.copied : m.copy }}
            </button>
          </div>
          <code><span class="syntax-command">curl</span> <span class="syntax-flag">-fsSL</span> <span class="syntax-url">https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh</span> <span class="syntax-pipe">|</span> <span class="syntax-command">sh</span></code>
        </div>

        <div class="install-option">
          <div class="install-option-head">
            <span class="install-option-title">
              <strong>Windows (PowerShell)</strong>
              <small class="install-option-note">{{ m.autoInstallHint }}</small>
            </span>
            <button type="button" @click="copyCommand('windows')">
              {{ copied === 'windows' ? m.copied : m.copy }}
            </button>
          </div>
          <code><span class="syntax-command">irm</span> <span class="syntax-url">https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1</span> <span class="syntax-pipe">|</span> <span class="syntax-command">iex</span></code>
        </div>

        <a class="desktop-option" href="https://github.com/jeikl/JeikCode/releases/latest" target="_blank" rel="noopener noreferrer">
          <span>
            <strong>{{ m.desktopApp }}</strong>
            <small>Windows · macOS · Linux</small>
          </span>
          <span aria-hidden="true">↓</span>
        </a>

        <a class="all-options" :href="withBase(`${prefix}/guide/installation`)">
          {{ m.allInstallOptions }}
          <span aria-hidden="true">→</span>
        </a>
      </div>
    </div>

    <a class="docs-button" :href="withBase(`${prefix}/guide/introduction`)">
      {{ m.readDocs }}
    </a>
  </div>
</template>

<style scoped>
.hero-actions {
  position: relative;
  z-index: 5;
  display: flex;
  flex-wrap: wrap;
  justify-content: center;
  gap: 14px;
  margin-top: 30px;
}

.install-wrap {
  position: static;
}

.install-trigger,
.docs-button {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 12px;
  min-height: 54px;
  padding: 0 28px;
  border-radius: 10px;
  font-family: var(--vp-font-family-base);
  font-size: 17px;
  font-weight: 500;
  font-feature-settings: "cv11", "ss01";
  letter-spacing: -0.01em;
  line-height: 1;
  text-decoration: none;
  cursor: pointer;
  transition: color 160ms cubic-bezier(0.22, 1, 0.36, 1), background-color 160ms cubic-bezier(0.22, 1, 0.36, 1), border-color 160ms cubic-bezier(0.22, 1, 0.36, 1);
}

.install-trigger {
  border: 1px solid transparent;
  background: var(--vp-button-brand-bg);
  color: var(--vp-button-brand-text);
  box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.12);
}

.install-trigger:hover,
.install-trigger[aria-expanded="true"] {
  background: var(--vp-button-brand-hover-bg);
  color: var(--vp-button-brand-text);
}

.install-chevron {
  display: inline-flex;
  align-items: center;
  font-size: 14px;
  line-height: 1;
  transform: translateY(-2px);
  transition: transform 160ms cubic-bezier(0.22, 1, 0.36, 1);
}

.install-chevron.open {
  transform: translateY(1px) rotate(180deg);
}

.docs-button {
  border: 1px solid var(--vp-c-divider);
  background: var(--vp-button-alt-bg);
  color: var(--vp-button-alt-text);
}

.docs-button:hover {
  border-color: var(--vp-c-text-3);
  background: var(--vp-button-alt-hover-bg);
  color: var(--vp-button-alt-text);
}

.install-menu {
  position: absolute;
  top: calc(100% + 12px);
  left: 50%;
  transform: translateX(-50%);
  z-index: 20;
  width: min(820px, calc(100vw - 32px));
  padding: 10px;
  border: 1px solid var(--preview-border-strong);
  border-radius: 14px;
  background: var(--preview-surface);
  box-shadow: var(--preview-shadow);
  text-align: left;
}

.install-option {
  padding: 14px 16px;
  border-bottom: 1px solid var(--preview-border);
}

.install-option-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 16px;
  margin-bottom: 10px;
}

.install-option-title {
  display: inline-flex;
  align-items: baseline;
  flex-wrap: wrap;
  gap: 6px 10px;
}

.install-option-note {
  color: var(--vp-c-text-3);
  font-size: 12px;
  font-weight: 400;
  line-height: 1.4;
}

.install-option-head strong,
.desktop-option strong {
  color: var(--vp-c-text-1);
  font-family: var(--vp-font-family-base);
  font-size: 17px;
  font-weight: 500;
  font-feature-settings: "cv11", "ss01";
  letter-spacing: -0.01em;
}

.install-option-head button {
  flex-shrink: 0;
  min-height: 28px;
  padding: 0 8px;
  border: 1px solid var(--preview-border);
  border-radius: 5px;
  background: var(--preview-raised);
  color: var(--vp-c-text-2);
  font-size: 11px;
  cursor: pointer;
}

.install-option-head button:hover {
  border-color: var(--vp-c-brand-1);
  color: var(--vp-c-text-1);
}

.ai-prompt-text {
  margin: 0;
  color: var(--vp-c-text-2);
  font-size: 13.5px;
  line-height: 1.65;
  white-space: normal;
  word-break: break-word;
}

.install-option code {
  display: block;
  overflow-x: auto;
  overflow-y: hidden;
  padding-bottom: 2px;
  color: var(--vp-c-text-2);
  font-family: var(--vp-font-family-mono);
  font-size: 13px;
  font-variant-ligatures: none;
  line-height: 1.7;
  scrollbar-color: var(--preview-border-strong) transparent;
  scrollbar-width: thin;
  white-space: nowrap;
}

.install-option code::-webkit-scrollbar {
  height: 4px;
}

.install-option code::-webkit-scrollbar-thumb {
  border-radius: 2px;
  background: var(--preview-border-strong);
}

.syntax-command {
  color: #34d399;
}

.syntax-flag {
  color: #fbbf24;
}

.syntax-url {
  color: #38bdf8;
}

.syntax-pipe {
  color: #fb7185;
}

.desktop-option {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 16px;
  min-height: 68px;
  padding: 14px 16px;
  border-bottom: 1px solid var(--preview-border);
  color: var(--vp-c-text-2);
  text-decoration: none;
}

.desktop-option:hover {
  color: var(--vp-c-text-1);
}

.desktop-option > span:first-child {
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.desktop-option small {
  color: var(--vp-c-text-3);
  font-family: var(--vp-font-family-mono);
  font-size: 11px;
}

.all-options {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 16px;
  min-height: 40px;
  padding: 8px 12px;
  color: var(--vp-c-text-3);
  font-size: 12px;
  text-decoration: none;
}

.all-options:hover {
  color: var(--vp-c-brand-1);
}

@media (max-width: 959px) {
  .hero-actions {
    justify-content: center;
    margin-top: 22px;
  }
}

@media (max-width: 640px) {
  .hero-actions {
    margin-top: 20px;
  }

  .install-trigger,
  .docs-button {
    min-height: 44px;
    padding-inline: 18px;
    font-size: 14px;
  }

  .install-wrap {
    position: static;
  }

  .install-menu {
    left: 50%;
    transform: translateX(-50%);
    width: calc(100vw - 32px);
  }

  .install-option {
    padding: 12px;
  }

  .install-option-head strong,
  .desktop-option strong {
    font-size: 15px;
  }

  .install-option code {
    font-size: 11px;
  }

  .desktop-option small {
    font-size: 10px;
  }

  .install-option-note {
    font-size: 11px;
  }

  .desktop-option {
    padding: 12px;
  }
}
</style>
