<script setup lang="ts">
import { computed } from 'vue';
import { getThemeAssets } from '../assets';
import { useI18nStore } from '../../vue_lib/stores/useI18nStore';
import type { ResolvedTheme } from '../types/design';

const props = withDefaults(
  defineProps<{
    deviceName: string;
    fileCount: number;
    totalSizeLabel: string;
    theme?: ResolvedTheme;
  }>(),
  {
    theme: 'light',
  },
);

const emit = defineEmits<{
  'back-home': [];
}>();

const assets = computed(() => getThemeAssets(props.theme));
const i18n = useI18nStore();
</script>

<template>
  <div class="qs-success-wrapper">
    <section class="qs-success-card" aria-live="polite">
      <img :src="assets.transferSuccess" alt="" width="70" height="70" class="qs-success-card__icon" />

      <h2 class="qs-success-card__title">{{ i18n.t('success.title') }}</h2>
      <p class="qs-success-card__device">{{ deviceName }}</p>
      <p class="qs-success-card__meta">{{ i18n.t('success.meta', { count: fileCount, size: totalSizeLabel }) }}</p>
      <p class="qs-success-card__empty">✓&nbsp;&nbsp;{{ i18n.t('success.empty') }}</p>
    </section>

    <button type="button" class="qs-success-cta" @click="emit('back-home')">
      {{ i18n.t('success.back_home') }}
    </button>
  </div>
</template>

<style scoped>
.qs-success-wrapper {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 20px;
}

.qs-success-card {
  width: 100%;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  min-height: 241px;
  padding: 22px 24px 20px;
  background-color: var(--qs-bg-surface);
  border: 1px solid var(--qs-border);
  border-radius: var(--qs-radius-card);
  text-align: center;
}

.qs-success-card__icon {
  margin-bottom: 10px;
}

.qs-success-card__title {
  margin: 0;
  font-size: 22px;
  font-weight: 600;
  line-height: 30px;
  letter-spacing: -0.35px;
  color: var(--qs-text-primary);
}

.qs-success-card__device {
  margin: 6px 0 0;
  font-size: 14px;
  font-weight: 600;
  line-height: 19px;
  color: var(--qs-text-primary);
}

.qs-success-card__meta {
  margin: 8px 0 0;
  font-size: 12px;
  font-weight: 400;
  line-height: 17px;
  color: var(--qs-text-secondary);
}

.qs-success-card__empty {
  margin: 12px 0 0;
  font-size: 12px;
  font-weight: 500;
  line-height: 17px;
  color: var(--qs-text-secondary);
}

.qs-success-cta {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 152px;
  height: 34px;
  border: 0;
  border-radius: var(--qs-radius-sm);
  background-color: var(--qs-btn-primary-bg);
  color: var(--qs-btn-primary-text);
  font-size: 12px;
  font-weight: 600;
  line-height: 16px;
  cursor: pointer;
  transition: background-color 0.15s ease;
}

.qs-success-cta:hover {
  background-color: var(--qs-btn-primary-hover);
}
</style>
