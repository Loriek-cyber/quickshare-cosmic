<script setup lang="ts">
import { computed, ref } from 'vue';
import { getThemeAssets } from '../assets';
import { useI18nStore } from '../../vue_lib/stores/useI18nStore';
import RadarVisual from './RadarVisual.vue';
import type { ResolvedTheme } from '../types/design';

const props = withDefaults(
  defineProps<{
    theme?: ResolvedTheme;
  }>(),
  {
    theme: 'light',
  },
);

const emit = defineEmits<{
  'select-files': [];
  'drop-files': [files: FileList];
}>();

const isDragging = ref(false);
const assets = computed(() => getThemeAssets(props.theme));
const i18n = useI18nStore();

function onDrop(event: DragEvent) {
  isDragging.value = false;
  if (event.dataTransfer?.files?.length) {
    emit('drop-files', event.dataTransfer.files);
  } else {
    emit('select-files');
  }
}
</script>

<template>
  <section
    class="qs-dropzone"
    :class="{ 'is-dragging': isDragging }"
    @dragover.prevent="isDragging = true"
    @dragleave.prevent="isDragging = false"
    @drop.prevent="onDrop"
    @click="emit('select-files')"
  >
    <RadarVisual variant="idle" :theme="theme" />

    <div class="qs-dropzone__content">
      <h2 class="qs-dropzone__title">{{ i18n.t('dropzone.title') }}</h2>
      <button
        type="button"
        class="qs-dropzone__cta"
        @click.stop="emit('select-files')"
      >
        <img :src="assets.plus" alt="" width="16" height="16" />
        <span>{{ i18n.t('dropzone.select_files') }}</span>
      </button>
    </div>
  </section>
</template>

<style scoped>
.qs-dropzone {
  display: flex;
  align-items: center;
  gap: 23px;
  min-height: 187px;
  padding: 14px 24px 14px 19px;
  background-color: var(--qs-bg-surface);
  border: 1px solid var(--qs-border);
  border-radius: var(--qs-radius-card);
  cursor: pointer;
  transition: border-color 0.15s ease, background-color 0.15s ease;
}

.qs-dropzone:hover,
.qs-dropzone.is-dragging {
  border-color: var(--qs-border-strong);
}

.qs-dropzone__content {
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  gap: 16px;
}

.qs-dropzone__title {
  margin: 0;
  font-size: 20px;
  font-weight: 600;
  line-height: 26px;
  letter-spacing: -0.45px;
  color: var(--qs-text-primary);
}

.qs-dropzone__cta {
  display: inline-flex;
  align-items: center;
  gap: 7px;
  height: 42px;
  padding: 0 18px 0 13px;
  border: 0;
  border-radius: var(--qs-radius-btn);
  background-color: var(--qs-btn-primary-bg);
  color: var(--qs-btn-primary-text);
  font-size: 13px;
  font-weight: 600;
  line-height: 17px;
  cursor: pointer;
  transition: background-color 0.15s ease;
}

.qs-dropzone__cta:hover {
  background-color: var(--qs-btn-primary-hover);
}
</style>
