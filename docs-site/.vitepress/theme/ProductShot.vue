<script setup lang="ts">
import { computed } from 'vue'
import { useData } from 'vitepress'
import { getThemeMessages } from './i18n'
import { useProductLightbox } from './useProductLightbox'

const props = defineProps<{
  src: string
  alt: string
  title: string
  description?: string
  label?: string
}>()

const { lang, localeIndex } = useData()
const m = computed(() => getThemeMessages(localeIndex.value, lang.value))
const { open, register } = useProductLightbox()

register([props])
</script>

<template>
  <button type="button" class="product-shot" :aria-label="`${title} — ${m.enlarge}`" @click="open(src, [props])">
    <img :src="src" :alt="alt" loading="lazy" />
    <span v-if="label" class="product-shot-label">{{ label }}</span>
    <span class="product-shot-zoom" aria-hidden="true">↗</span>
  </button>
</template>

<style scoped>
.product-shot {
  position: relative;
  display: block;
  width: 100%;
  padding: 0;
  overflow: hidden;
  border: 1px solid var(--home-border-strong);
  border-radius: 16px;
  background: #0b0d14;
  box-shadow: var(--home-panel-shadow);
  cursor: zoom-in;
  transition: border-color 160ms cubic-bezier(0.22, 1, 0.36, 1);
}

.product-shot:hover {
  border-color: var(--vp-c-brand-1);
}

.product-shot img {
  display: block;
  width: 100%;
  height: auto;
  aspect-ratio: 2.09 / 1;
  object-fit: cover;
  object-position: top;
}

.product-shot-label,
.product-shot-zoom {
  position: absolute;
  border: 1px solid var(--home-border-strong);
  background: rgba(11, 13, 20, 0.9);
  color: #eef0f5;
  font-family: var(--vp-font-family-mono);
}

.product-shot-label {
  top: 14px;
  left: 14px;
  padding: 5px 8px;
  border-radius: 5px;
  font-size: 9px;
  letter-spacing: 0.06em;
}

.product-shot-zoom {
  right: 12px;
  bottom: 12px;
  display: grid;
  place-items: center;
  width: 32px;
  height: 32px;
  border-radius: 7px;
  font-size: 16px;
}

@media (max-width: 640px) {
  .product-shot {
    border-radius: 12px;
  }

  .product-shot-label {
    top: 10px;
    left: 10px;
  }
}
</style>
