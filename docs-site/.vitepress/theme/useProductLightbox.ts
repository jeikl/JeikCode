import { computed, reactive, readonly, ref } from 'vue'

export interface ProductMediaItem {
  src: string
  alt: string
  title: string
  description?: string
}

const registry = reactive<ProductMediaItem[]>([])
const activeIndex = ref<number | null>(null)

function register(media: ProductMediaItem[]) {
  for (const item of media) {
    const index = registry.findIndex((entry) => entry.src === item.src)
    if (index >= 0) registry[index] = item
    else registry.push(item)
  }
}

function unregister(src: string) {
  const index = registry.findIndex((entry) => entry.src === src)
  if (index >= 0) registry.splice(index, 1)
}

export function useProductLightbox() {
  return {
    register,
    unregister,
    items: registry,
    activeIndex: readonly(activeIndex),
    isOpen: computed(() => activeIndex.value !== null),
    open(src: string, fallback: ProductMediaItem[]) {
      register(fallback)
      const index = registry.findIndex((entry) => entry.src === src)
      activeIndex.value = index >= 0 ? index : null
    },
    close() {
      activeIndex.value = null
    },
    next() {
      if (!registry.length) return
      activeIndex.value = ((activeIndex.value ?? 0) + 1) % registry.length
    },
    prev() {
      if (!registry.length) return
      activeIndex.value = ((activeIndex.value ?? 0) - 1 + registry.length) % registry.length
    },
  }
}
