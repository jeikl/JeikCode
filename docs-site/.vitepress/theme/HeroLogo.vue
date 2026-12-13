<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { useData } from 'vitepress'
import { getThemeMessages } from './i18n'

const { lang, localeIndex } = useData()
const m = computed(() => getThemeMessages(localeIndex.value, lang.value))

const stableVersion = ref('v7.5.6')
const betaVersion = ref('v7.5.6-beta.9')

onMounted(async () => {
  try {
    const response = await fetch('https://jeikcode.top/api/releases')
    if (!response.ok) return

    const releases = await response.json()
    if (!Array.isArray(releases)) return

    const stable = releases.find((release) => !release.prerelease)
    const beta = releases.find((release) => release.prerelease)

    if (stable?.tag_name) {
      stableVersion.value = stable.tag_name.startsWith('v')
        ? stable.tag_name
        : `v${stable.tag_name}`
    }
    if (beta?.tag_name) {
      betaVersion.value = beta.tag_name.startsWith('v')
        ? beta.tag_name
        : `v${beta.tag_name}`
    }
  } catch {
    // 离线时保留构建期版本号。
  }
})
</script>

<template>
  <div class="hero-brand" :aria-label="m.brandAriaLabel">
    <div class="brand-stage">
      <span class="brand-coordinate brand-coordinate-top">JEIKCODE / CORE</span>
      <img src="/logo.svg" alt="JeikCode" class="brand-logo" />
      <span class="brand-coordinate brand-coordinate-bottom">RUST · COMMERCIAL AUTH</span>
    </div>

    <div class="version-row">
      <a class="version-stable" :href="`https://github.com/jeikl/JeikCode/releases/tag/${stableVersion}`" target="_blank" rel="noopener noreferrer">
        <span class="version-label">{{ m.stable }}</span>
        <span class="version-value">{{ stableVersion }}</span>
      </a>
      <a v-if="betaVersion" class="version-beta" :href="`https://github.com/jeikl/JeikCode/releases/tag/${betaVersion}`" target="_blank" rel="noopener noreferrer">
        <span class="version-label">{{ m.beta }}</span>
        <span class="version-value">{{ betaVersion }}</span>
      </a>
    </div>
  </div>
</template>

<style scoped>
.hero-brand {
  width: min(100%, 560px);
  margin-inline: auto;
}

.brand-stage {
  position: relative;
  display: grid;
  place-items: center;
  min-height: 420px;
  background: transparent;
  box-shadow: none;
}

.brand-logo {
  width: min(58%, 300px);
  height: auto;
  filter: drop-shadow(0 18px 36px rgba(0, 0, 0, 0.2));
}

.brand-coordinate {
  position: absolute;
  color: var(--vp-c-text-3);
  font-family: var(--vp-font-family-mono);
  font-size: 10px;
  letter-spacing: 0.08em;
}

.brand-coordinate-top {
  top: 24px;
  right: 28px;
}

.brand-coordinate-bottom {
  bottom: 24px;
  left: 28px;
}

.version-row {
  display: flex;
  flex-wrap: wrap;
  justify-content: center;
  gap: 12px;
  margin-top: 20px;
}

.version-row a {
  display: inline-flex;
  align-items: center;
  gap: 10px;
  min-height: 40px;
  padding: 8px 14px;
  border: 1px solid var(--preview-border-strong);
  border-radius: 9px;
  background: var(--preview-raised);
  color: var(--vp-c-text-2);
  font-family: var(--vp-font-family-mono);
  font-size: 13px;
  line-height: 1;
  transition: color 160ms cubic-bezier(0.22, 1, 0.36, 1), background-color 160ms cubic-bezier(0.22, 1, 0.36, 1), border-color 160ms cubic-bezier(0.22, 1, 0.36, 1);
}

.version-row a::before {
  content: "";
  width: 6px;
  height: 6px;
  flex: 0 0 auto;
  border-radius: 50%;
  background: var(--vp-c-text-3);
}

.version-row a:hover {
  border-color: var(--vp-c-brand-1);
  background: var(--preview-surface);
  color: var(--vp-c-text-1);
}

.version-row .version-stable::before {
  background: var(--vp-c-brand-1);
}

.version-row .version-beta::before {
  background: #f59e0b;
}

.version-row .version-beta:hover {
  border-color: #f59e0b;
}

.version-label {
  color: var(--vp-c-text-3);
  font-size: 12px;
}

.version-value {
  color: var(--vp-c-text-1);
  font-size: 15px;
  font-weight: 500;
  font-variant-numeric: tabular-nums;
  letter-spacing: -0.01em;
}

.version-stable .version-value {
  color: var(--vp-c-brand-1);
}

@media (max-width: 640px) {
  .brand-stage {
    min-height: 300px;
  }

  .brand-logo {
    width: min(56%, 210px);
  }

  .brand-coordinate-top {
    top: 18px;
    right: 20px;
  }

  .brand-coordinate-bottom {
    bottom: 18px;
    left: 20px;
  }

  .version-row {
    justify-content: flex-start;
    gap: 8px;
    margin-top: 16px;
  }

  .version-row a {
    min-height: 38px;
    padding: 8px 12px;
  }

  .version-value {
    font-size: 13px;
  }
}
</style>
