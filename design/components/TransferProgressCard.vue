<script setup lang="ts">
import { computed } from 'vue';
import { getThemeAssets } from '../assets';
import type { ResolvedTheme } from '../types/design';

const props = withDefaults(
  defineProps<{
    deviceName: string;
    fileCount: number;
    totalSizeLabel: string;
    progress?: number;
    theme?: ResolvedTheme;
  }>(),
  {
    progress: 65,
    theme: 'light',
  },
);

const assets = computed(() => getThemeAssets(props.theme));
const clampedProgress = computed(() => Math.min(100, Math.max(0, Math.round(props.progress))));
</script>

<template>
  <section class="qs-transfer-card" aria-live="polite">
    <img :src="assets.transferSending" alt="" width="70" height="70" class="qs-transfer-card__icon" />

    <h2 class="qs-transfer-card__title">Invio in corso…</h2>
    <p class="qs-transfer-card__device">{{ deviceName }}</p>
    <p class="qs-transfer-card__meta">
      Trasferimento di {{ fileCount }} {{ fileCount === 1 ? 'file' : 'file' }} · {{ totalSizeLabel }}
    </p>

    <div class="qs-progress-row">
      <div
        class="qs-progress-track"
        role="progressbar"
        :aria-valuenow="clampedProgress"
        aria-valuemin="0"
        aria-valuemax="100"
      >
        <div class="qs-progress-fill" :style="{ width: `${clampedProgress}%` }" />
      </div>
      <span class="qs-progress-pct">{{ clampedProgress }}%</span>
    </div>

    <div v-if="$slots.actions" class="qs-transfer-card__actions">
      <slot name="actions" />
    </div>
  </section>
</template>

<style scoped>
.qs-transfer-card {
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  min-height: 241px;
  padding: 22px 24px 24px;
  background-color: var(--qs-bg-surface);
  border: 1px solid var(--qs-border);
  border-radius: var(--qs-radius-card);
  text-align: center;
}

.qs-transfer-card__icon {
  margin-bottom: 10px;
}

.qs-transfer-card__title {
  margin: 0;
  font-size: 22px;
  font-weight: 600;
  line-height: 30px;
  letter-spacing: -0.35px;
  color: var(--qs-text-primary);
}

.qs-transfer-card__device {
  margin: 6px 0 0;
  font-size: 14px;
  font-weight: 600;
  line-height: 19px;
  color: var(--qs-text-primary);
}

.qs-transfer-card__meta {
  margin: 8px 0 0;
  font-size: 12px;
  font-weight: 400;
  line-height: 17px;
  color: var(--qs-text-secondary);
}

.qs-progress-row {
  display: flex;
  align-items: center;
  gap: 10px;
  margin-top: 16px;
}

.qs-progress-track {
  width: 264px;
  height: 6px;
  border-radius: 3px;
  background-color: var(--qs-progress-track);
  overflow: hidden;
}

.qs-progress-fill {
  height: 100%;
  border-radius: 3px;
  background-color: var(--qs-progress-fill);
  transition: width 0.25s ease;
}

.qs-progress-pct {
  min-width: 34px;
  text-align: left;
  font-size: 12px;
  font-weight: 600;
  line-height: 17px;
  color: var(--qs-text-primary);
}

.qs-transfer-card__actions {
  margin-top: 14px;
}
</style>
