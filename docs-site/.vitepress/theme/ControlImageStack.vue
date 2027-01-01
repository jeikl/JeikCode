<script setup lang="ts">
import { computed, watch } from 'vue'
import { useData } from 'vitepress'
import { getThemeMessages } from './i18n'
import { useProductLightbox } from './useProductLightbox'

const { lang, localeIndex } = useData()
const m = computed(() => getThemeMessages(localeIndex.value, lang.value))
const { open, register } = useProductLightbox()

const shots = computed(() => [
  {
    src: '/images/product/prompt-customization.png?v=2',
    alt: m.value.promptsShotTitle,
    title: m.value.promptsShotTitle,
    description: m.value.promptsShotDesc,
  },
  {
    src: '/images/product/mcp-configuration.png?v=2',
    alt: 'JeikCode MCP configuration',
    title: 'MCP',
    description: m.value.mcpShotDesc,
  },
  {
    src: '/images/product/context-compact.png?v=2',
    alt: 'JeikCode Context & Compact settings',
    title: 'Context & Compact',
    description: m.value.skillsShotDesc,
  },
])

watch(shots, (list) => register(list), { immediate: true })
</script>

<template>
  <div class="control-stack" :aria-label="m.controlScreenshotsAria">
    <button
      v-for="(shot, index) in shots"
      :key="shot.src"
      type="button"
      class="control-shot"
      :class="`control-shot-${index + 1}`"
      :aria-label="`${shot.title} — ${m.enlarge}`"
      @click="open(shot.src, shots)"
    >
      <img :src="shot.src" :alt="shot.alt" loading="lazy" />
      <span class="control-shot-label">{{ shot.title }}</span>
    </button>
  </div>
</template>

<style scoped>
.control-stack {
  position: relative;
  min-height: 460px;
}

.control-shot {
  position: absolute;
  display: block;
  padding: 0;
  overflow: hidden;
  border: 1px solid var(--home-border-strong);
  border-radius: 14px;
  background: #0b0d14;
  box-shadow: 0 24px 64px rgba(0, 0, 0, 0.3);
  cursor: zoom-in;
  transition: border-color 160ms cubic-bezier(0.22, 1, 0.36, 1), transform 220ms cubic-bezier(0.22, 1, 0.36, 1);
}

.control-shot:hover {
  z-index: 4;
  border-color: var(--vp-c-brand-1);
  transform: translateY(-4px);
}

.control-shot img {
  display: block;
  width: 100%;
  height: 100%;
  object-fit: cover;
  object-position: top;
}

.control-shot-1 {
  top: 0;
  right: 0;
  z-index: 1;
  width: 88%;
  height: 280px;
}

.control-shot-2 {
  top: 165px;
  left: 0;
  z-index: 2;
  width: 62%;
  height: 200px;
  border-color: var(--home-accent-border);
}

.control-shot-3 {
  right: 4%;
  bottom: 0;
  z-index: 3;
  width: 58%;
  height: 190px;
}

.control-shot-label {
  position: absolute;
  right: 10px;
  bottom: 10px;
  padding: 4px 7px;
  border: 1px solid var(--home-border-strong);
  border-radius: 5px;
  background: rgba(11, 13, 20, 0.9);
  color: #eef0f5;
  font-family: var(--vp-font-family-mono);
  font-size: 9px;
  letter-spacing: 0.04em;
}

.control-shot-2 .control-shot-label {
  right: auto;
  left: 10px;
  color: var(--vp-c-brand-1);
}

@media (max-width: 960px) {
  .control-stack {
    min-height: 390px;
  }

  .control-shot-1 {
    height: 230px;
  }

  .control-shot-2 {
    top: 140px;
    height: 165px;
  }

  .control-shot-3 {
    height: 155px;
  }
}

@media (max-width: 640px) {
  .control-stack {
    min-height: 310px;
  }

  .control-shot {
    border-radius: 10px;
  }

  .control-shot-1 {
    width: 92%;
    height: 180px;
  }

  .control-shot-2 {
    top: 110px;
    width: 66%;
    height: 125px;
  }

  .control-shot-3 {
    right: 0;
    width: 62%;
    height: 115px;
  }
}
</style>
