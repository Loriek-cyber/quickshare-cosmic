<script setup lang="ts">
import { computed } from 'vue';
import { getThemeAssets } from '../assets';
import { useI18nStore } from '../../vue_lib/stores/useI18nStore';
import FileTypeIcon from './FileTypeIcon.vue';
import RadarVisual from './RadarVisual.vue';
import type { QueuedFile, ResolvedTheme } from '../types/design';

const props = withDefaults(
  defineProps<{
    files: QueuedFile[];
    theme?: ResolvedTheme;
    isDemoQueueFull?: boolean;
    clearLabel?: string;
  }>(),
  {
    theme: 'light',
    isDemoQueueFull: true,
    clearLabel: 'Tieni solo il PDF',
  },
);

const emit = defineEmits<{
  'keep-only-first': [];
  'add-more': [];
}>();

const assets = computed(() => getThemeAssets(props.theme));
const i18n = useI18nStore();

const totalSizeLabel = computed(() => {
  const total = props.files.reduce((sum, file) => sum + file.sizeMb, 0);
  if (total <= 0) return '';
  return `${total.toFixed(1).replace('.', ',')} MB`;
});
</script>

<template>
  <section class="qs-queue-card">
    <div class="qs-queue-card__body">
      <RadarVisual variant="multi" :theme="theme" :files="files" />

      <div class="qs-queue-card__list-col">
        <p class="qs-queue-card__eyebrow">{{ i18n.t('queue.eyebrow') }}</p>

        <div class="qs-queue-list">
          <template v-for="(file, index) in files" :key="file.id">
            <div v-if="index > 0" class="qs-queue-list__divider" />
            <div class="qs-queue-list__row">
              <span v-if="file.previewUrl" class="qs-queue-list__thumb-wrap">
                <img :src="file.previewUrl" :alt="file.name" class="qs-queue-list__thumb" />
              </span>
              <span v-else class="qs-queue-list__icon-wrap">
                <FileTypeIcon :file-name="file.name" :extension="file.extension" :size="18" />
              </span>
              <span class="qs-queue-list__name">{{ file.name }}</span>
              <span class="qs-queue-list__size">{{ file.size }}</span>
            </div>
          </template>
        </div>
      </div>
    </div>

    <div class="qs-queue-card__divider" />

    <div class="qs-queue-card__footer">
      <span class="qs-queue-card__summary">
        {{
          totalSizeLabel
            ? i18n.t('queue.summary_size', { count: files.length, size: totalSizeLabel })
            : i18n.t('queue.summary_count', { count: files.length })
        }}
      </span>

      <div class="qs-queue-card__actions">
        <button type="button" class="qs-btn-secondary" @click="emit('keep-only-first')">
          <img :src="assets.minus" alt="" width="16" height="16" />
          <span>{{ clearLabel }}</span>
        </button>

        <button
          type="button"
          class="qs-btn-add"
          :class="{ 'is-disabled': isDemoQueueFull }"
          :disabled="isDemoQueueFull"
          @click="emit('add-more')"
        >
          <img :src="assets.plusAction" alt="" width="16" height="16" />
          <span>{{ i18n.t('queue.add') }}</span>
        </button>
      </div>
    </div>
  </section>
</template>

<style scoped>
.qs-queue-card {
  display: flex;
  flex-direction: column;
  background-color: var(--qs-bg-surface);
  border: 1px solid var(--qs-border);
  border-radius: var(--qs-radius-card);
  padding: 16px 23px 13px;
}

.qs-queue-card__body {
  display: flex;
  align-items: center;
  gap: 14px;
}

.qs-queue-card__list-col {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.qs-queue-card__eyebrow {
  margin: 0;
  font-size: 10px;
  font-weight: 700;
  line-height: 14px;
  letter-spacing: 1.1px;
  color: var(--qs-text-secondary);
}

.qs-queue-list {
  display: flex;
  flex-direction: column;
  background-color: var(--qs-bg-surface-elevated);
  border: 1px solid var(--qs-border);
  border-radius: var(--qs-radius-list);
  overflow: hidden;
}

.qs-queue-list__row {
  display: flex;
  align-items: center;
  gap: 12px;
  height: 46px;
  padding: 0 13px 0 12px;
}

.qs-queue-list__thumb-wrap {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 34px;
  height: 34px;
  border-radius: 7px;
  border: 1px solid var(--qs-border);
  background-color: var(--qs-bg-surface);
  overflow: hidden;
  flex-shrink: 0;
}

.qs-queue-list__thumb {
  width: 100%;
  height: 100%;
  object-fit: cover;
  object-position: top center;
  display: block;
}

.qs-queue-list__icon-wrap {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 34px;
  height: 34px;
  border-radius: 7px;
  background-color: var(--qs-bg-icon-badge);
  flex-shrink: 0;
}

.qs-queue-list__name {
  flex: 1;
  min-width: 0;
  font-size: 13px;
  font-weight: 600;
  line-height: 18px;
  color: var(--qs-text-primary);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.qs-queue-list__size {
  font-size: 12px;
  font-weight: 400;
  line-height: 17px;
  color: var(--qs-text-secondary);
  white-space: nowrap;
}

.qs-queue-list__divider {
  height: 1px;
  margin: 0 12px;
  background-color: var(--qs-border);
}

.qs-queue-card__divider {
  height: 1px;
  margin: 15px 0 12px;
  background-color: var(--qs-border);
}

.qs-queue-card__footer {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
}

.qs-queue-card__summary {
  font-size: 12px;
  font-weight: 500;
  line-height: 17px;
  color: var(--qs-text-secondary);
}

.qs-queue-card__actions {
  display: flex;
  align-items: center;
  gap: 12px;
}

.qs-btn-secondary,
.qs-btn-add {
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
}

.qs-btn-secondary {
  background-color: var(--qs-btn-secondary-bg);
  border: 1px solid var(--qs-border);
  color: var(--qs-btn-secondary-text);
}

.qs-btn-secondary:hover {
  background-color: var(--qs-btn-secondary-hover);
}

.qs-btn-add {
  background-color: var(--qs-btn-primary-bg);
  border: 1px solid transparent;
  color: var(--qs-btn-primary-text);
}

.qs-btn-add.is-disabled {
  background-color: var(--qs-btn-disabled-bg);
  color: var(--qs-btn-disabled-text);
  cursor: default;
}
</style>
