<script setup lang="ts">
import { computed } from 'vue'
import { useData } from 'vitepress'
import { getThemeMessages } from './i18n'

const { lang, localeIndex } = useData()
const m = computed(() => getThemeMessages(localeIndex.value, lang.value))

function jumpToChinaMirrors() {
  if (typeof window === 'undefined') return
  const card = document.getElementById('china-mirrors')
  if (!card) return
  const heading = card.previousElementSibling instanceof HTMLElement && /^H[1-6]$/.test(card.previousElementSibling.tagName)
    ? card.previousElementSibling
    : card
  const navHeight =
    Number.parseFloat(getComputedStyle(document.documentElement).getPropertyValue('--vp-nav-height')) || 70
  const top = Math.max(0, heading.getBoundingClientRect().top + window.scrollY - navHeight - 20)
  window.scrollTo({ top, behavior: 'smooth' })
  try {
    history.replaceState(null, '', '#china-mirrors')
  } catch {
    // Ignore history API restrictions in embedded frames.
  }
}
</script>

<template>
  <a
    href="#china-mirrors"
    class="china-mirror-jump-bar"
    @click.prevent="jumpToChinaMirrors"
  >
    <span class="china-jump-left">
      <span class="china-jump-dot" aria-hidden="true" />
      <span class="china-jump-text">{{ m.chinaJumpBanner }}</span>
    </span>
    <span class="china-jump-arrow" aria-hidden="true">↓</span>
  </a>
</template>

<style scoped>
.china-mirror-jump-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  margin: 10px 0 18px;
  padding: 11px 16px;
  border: 1px solid rgba(56, 189, 248, 0.42);
  border-radius: 10px;
  background: rgba(56, 189, 248, 0.1);
  color: #38bdf8;
  font-size: 14px;
  font-weight: 600;
  line-height: 1.4;
  text-decoration: none !important;
  cursor: pointer;
  transition: background-color 150ms ease, border-color 150ms ease, transform 150ms ease;
}

.china-mirror-jump-bar:hover {
  border-color: #38bdf8;
  background: rgba(56, 189, 248, 0.18);
  color: #7dd3fc;
}

:root:not(.dark) .china-mirror-jump-bar {
  border-color: rgba(2, 132, 199, 0.35);
  background: rgba(2, 132, 199, 0.08);
  color: #0369a1;
}

:root:not(.dark) .china-mirror-jump-bar:hover {
  border-color: #0284c7;
  background: rgba(2, 132, 199, 0.14);
  color: #0c4a6e;
}

.china-jump-left {
  display: inline-flex;
  align-items: center;
  gap: 10px;
  min-width: 0;
}

.china-jump-dot {
  width: 8px;
  height: 8px;
  border-radius: 50%;
  background: currentColor;
  flex-shrink: 0;
}

.china-jump-text {
  overflow-wrap: anywhere;
}

.china-jump-arrow {
  font-size: 15px;
  font-weight: 700;
  flex-shrink: 0;
  transition: transform 150ms ease;
}

.china-mirror-jump-bar:hover .china-jump-arrow {
  transform: translateY(2px);
}
</style>
