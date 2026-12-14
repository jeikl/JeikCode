<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { useData } from 'vitepress'
import { getThemeMessages } from './i18n'
import { useProductLightbox, type ProductMediaItem } from './useProductLightbox'

const { lang, localeIndex } = useData()
const m = computed(() => getThemeMessages(localeIndex.value, lang.value))
const { items, activeIndex, isOpen, close, next, prev } = useProductLightbox()
const dialogRef = ref<HTMLElement | null>(null)
const touchStartX = ref<number | null>(null)
const touchStartY = ref<number | null>(null)

const current = ref<ProductMediaItem | null>(null)

watch(
  [items, activeIndex],
  () => {
    current.value = activeIndex.value === null ? null : items[activeIndex.value] ?? null
  },
  { immediate: true },
)

function handleKeydown(event: KeyboardEvent) {
  if (!isOpen.value) return
  if (event.key === 'Escape') close()
  if (event.key === 'ArrowRight') next()
  if (event.key === 'ArrowLeft') prev()
}

function handleTouchStart(event: TouchEvent) {
  touchStartX.value = event.touches[0]?.clientX ?? null
  touchStartY.value = event.touches[0]?.clientY ?? null
}

function handleTouchEnd(event: TouchEvent) {
  if (touchStartX.value === null || touchStartY.value === null) return
  const touch = event.changedTouches[0]
  const deltaX = (touch?.clientX ?? touchStartX.value) - touchStartX.value
  const deltaY = (touch?.clientY ?? touchStartY.value) - touchStartY.value
  touchStartX.value = null
  touchStartY.value = null

  if (Math.abs(deltaX) < 48 || Math.abs(deltaX) < Math.abs(deltaY)) return
  if (deltaX < 0) next()
  else prev()
}

onMounted(() => {
  document.addEventListener('keydown', handleKeydown)
})

onBeforeUnmount(() => {
  document.removeEventListener('keydown', handleKeydown)
})
</script>

<template>
  <Teleport to="body">
    <div v-if="current" class="media-lightbox" role="dialog" aria-modal="true" :aria-label="m.lightboxLabel" @click.self="close">
      <button type="button" class="media-close" :aria-label="m.closePreview" @click="close">×</button>

      <figure ref="dialogRef" class="media-figure" @touchstart="handleTouchStart" @touchend="handleTouchEnd">
        <div class="media-stage">
          <img :src="current.src" :alt="current.alt" />
          <button type="button" class="media-arrow media-prev" :aria-label="m.prevImage" @click="prev">‹</button>
          <button type="button" class="media-arrow media-next" :aria-label="m.nextImage" @click="next">›</button>
        </div>
        <figcaption>
          <span class="media-counter">{{ String((activeIndex ?? 0) + 1).padStart(2, '0') }} / {{ String(items.length).padStart(2, '0') }}</span>
          <span class="media-caption">
            <strong>{{ current.title }}</strong>
            <span v-if="current.description">{{ current.description }}</span>
          </span>
        </figcaption>
      </figure>
    </div>
  </Teleport>
</template>

<style scoped>
.media-lightbox {
  position: fixed;
  z-index: 1000;
  inset: 0;
  display: grid;
  place-items: center;
  padding: 64px 24px;
  background: rgba(3, 5, 10, 0.94);
  backdrop-filter: blur(16px);
  cursor: zoom-out;
}

.media-figure {
  position: relative;
  width: min(1400px, 100%);
  max-height: calc(100svh - 128px);
  margin: 0;
  cursor: default;
}

.media-stage {
  position: relative;
}

.media-stage > img {
  display: block;
  width: 100%;
  max-height: calc(100svh - 208px);
  object-fit: contain;
  border: 1px solid var(--home-border-strong);
  border-radius: 12px;
  background: #0b0d14;
  box-shadow: 0 32px 96px rgba(0, 0, 0, 0.5);
}

.media-figure figcaption {
  display: grid;
  grid-template-columns: 64px minmax(0, 1fr);
  gap: 16px;
  align-items: baseline;
  margin-top: 16px;
}

.media-counter {
  color: var(--vp-c-brand-1);
  font-family: var(--vp-font-family-mono);
  font-size: 11px;
  font-variant-numeric: tabular-nums;
}

.media-caption {
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.media-caption strong {
  color: var(--vp-c-text-1);
  font-size: 14px;
  font-weight: 500;
}

.media-caption > span {
  color: var(--vp-c-text-3);
  font-size: 12px;
  line-height: 1.6;
}

.media-close,
.media-arrow {
  position: absolute;
  display: grid;
  place-items: center;
  border: 1px solid var(--home-border-strong);
  background: var(--home-surface);
  color: var(--vp-c-text-1);
  cursor: pointer;
  transition: border-color 160ms cubic-bezier(0.22, 1, 0.36, 1), color 160ms cubic-bezier(0.22, 1, 0.36, 1);
}

.media-close:hover,
.media-arrow:hover {
  border-color: var(--vp-c-brand-1);
  color: var(--vp-c-brand-1);
}

.media-close {
  top: 20px;
  right: 24px;
  width: 40px;
  height: 40px;
  border-radius: 8px;
  font-size: 24px;
  line-height: 1;
}

.media-arrow {
  top: 50%;
  width: 48px;
  height: 56px;
  border-radius: 9px;
  font-size: 30px;
  line-height: 1;
  transform: translateY(-50%);
}

.media-prev {
  right: auto;
  left: 12px;
}

.media-next {
  right: 12px;
  left: auto;
}

@media (max-width: 767px) {
  .media-lightbox {
    padding: 64px 16px 32px;
  }

  .media-figure {
    max-height: calc(100svh - 96px);
  }

  .media-stage > img {
    max-height: calc(100svh - 176px);
  }

  .media-close {
    top: 16px;
    right: 16px;
  }

  .media-arrow {
    top: 50%;
    bottom: auto;
    width: 40px;
    height: 44px;
    transform: translateY(-50%);
  }

  .media-prev {
    right: auto;
    left: 8px;
  }

  .media-next {
    right: 8px;
    left: auto;
  }

  .media-figure figcaption {
    grid-template-columns: 48px minmax(0, 1fr);
    gap: 8px;
  }
}
</style>
