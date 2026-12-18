<script setup lang="ts">
import { computed } from 'vue';
import { getThemeAssets } from '../assets';
import { useI18nStore } from '../../vue_lib/stores/useI18nStore';
import RadarVisual from './RadarVisual.vue';
import type { QueuedFile, ResolvedTheme } from '../types/design';

const props = withDefaults(
  defineProps<{
    file: QueuedFile;
    theme?: ResolvedTheme;
  }>(),
  {
    theme: 'light',
  },
);

const emit = defineEmits<{
  'remove-file': [];
  'add-file': [];
}>();

const assets = computed(() => getThemeAssets(props.theme));
const i18n = useI18nStore();
</script>

<template>
  <section class="qs-single-card">
    <div class="qs-single-card__body">
      <div v-if="file.previewUrl" class="qs-single-preview">
        <img
          :src="file.previewUrl"
          :alt="`Anteprima di ${file.name}`"
          class="qs-single-preview__img"
        />
        <span class="qs-single-preview__badge">{{ file.extension }}</span>
      </div>
      <RadarVisual v-else variant="single" :theme="theme" :file="file" :single-label="file.extension" />

      <div class="qs-single-card__info">
        <p class="qs-single-card__eyebrow">{{ i18n.t('single.eyebrow') }}</p>
        <h2 class="qs-single-card__name">{{ file.name }}</h2>
        <p class="qs-single-card__meta">
          {{ file.size ? `${file.description} · ${file.size}` : file.description }}
        </p>
      </div>
    </div>

    <div class="qs-single-card__divider" />

    <div class="qs-single-card__footer">
      <span class="qs-single-card__summary">{{ i18n.t('single.summary') }}</span>

      <div class="qs-single-card__actions">
        <button type="button" class="qs-btn-secondary" @click="emit('remove-file')">
          <img :src="assets.minus" alt="" width="16" height="16" />
          <span>{{ i18n.t('single.remove') }}</span>
        </button>
        <button type="button" class="qs-btn-primary" @click="emit('add-file')">
          <img :src="assets.plusAction" alt="" width="16" height="16" />
          <span>{{ i18n.t('single.add') }}</span>
        </button>
      </div>
    </div>
  </section>
</template>

<style scoped>
.qs-single-card {
  display: flex;
  flex-direction: column;
  background-color: var(--qs-bg-surface);
  border: 1px solid var(--qs-border);
  border-radius: var(--qs-radius-card);
  padding: 14px 23px 12px;
}

.qs-single-card__body {
  display: flex;
  align-items: center;
  gap: 20px;
  min-height: 146px;
}

.qs-single-preview {
  position: relative;
  width: 120px;
  height: 140px;
  flex-shrink: 0;
  border-radius: 12px;
  border: 1px solid var(--qs-border);
  background-color: var(--qs-bg-surface-elevated);
  overflow: hidden;
  box-shadow: var(--qs-shadow-toast);
}

.qs-single-preview__img {
  width: 100%;
  height: 100%;
  object-fit: cover;
  object-position: top center;
  display: block;
}

.qs-single-preview__badge {
  position: absolute;
  right: 6px;
  bottom: 6px;
  padding: 2px 6px;
  border-radius: 5px;
  background-color: rgba(20, 20, 20, 0.78);
  color: #ffffff;
  font-size: 9px;
  font-weight: 700;
  letter-spacing: 0.5px;
  line-height: 12px;
}

.qs-single-card__info {
  display: flex;
  flex-direction: column;
  gap: 4px;
  min-width: 0;
}

.qs-single-card__eyebrow {
  margin: 0;
  font-size: 10px;
  font-weight: 700;
  line-height: 14px;
  letter-spacing: 1.1px;
  color: var(--qs-text-secondary);
}

.qs-single-card__name {
  margin: 0;
  font-size: 24px;
  font-weight: 600;
  line-height: 32px;
  letter-spacing: -0.4px;
  color: var(--qs-text-primary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.qs-single-card__meta {
  margin: 0;
  font-size: 13px;
  font-weight: 400;
  line-height: 19px;
  color: var(--qs-text-secondary);
}

.qs-single-card__divider {
  height: 1px;
  margin: 8px 0 11px;
  background-color: var(--qs-border);
}

.qs-single-card__footer {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
}

.qs-single-card__summary {
  font-size: 12px;
  font-weight: 500;
  line-height: 17px;
  color: var(--qs-text-secondary);
}

.qs-single-card__actions {
  display: flex;
  align-items: center;
  gap: 12px;
}

.qs-btn-secondary,
.qs-btn-primary {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 6px;
  height: 34px;
  padding: 0 14px 0 11px;
  border-radius: var(--qs-radius-sm);
  font-size: 12px;
  font-weight: 600;
  line-height: 17px;
  cursor: pointer;
  transition: background-color 0.15s ease, border-color 0.15s ease;
}

.qs-btn-secondary {
  background-color: var(--qs-btn-secondary-bg);
  border: 1px solid var(--qs-border);
  color: var(--qs-btn-secondary-text);
}

.qs-btn-secondary:hover {
  background-color: var(--qs-btn-secondary-hover);
}

.qs-btn-primary {
  background-color: var(--qs-btn-primary-bg);
  border: 1px solid transparent;
  color: var(--qs-btn-primary-text);
}

.qs-btn-primary:hover {
  background-color: var(--qs-btn-primary-hover);
}
</style>
