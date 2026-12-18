<script setup lang="ts">
import { computed } from 'vue';
import { useI18nStore } from '../../vue_lib/stores/useI18nStore';
import CircularProgress from './CircularProgress.vue';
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
    progress: 0,
    theme: 'light',
  },
);

const i18n = useI18nStore();
const clampedProgress = computed(() => Math.min(100, Math.max(0, Math.round(props.progress))));
</script>

<template>
  <section class="qs-transfer-card" aria-live="polite">
    <div class="qs-transfer-visual">
      <div class="qs-transfer-aurora" aria-hidden="true" />
      <CircularProgress
        :value="clampedProgress"
        :size="96"
        :thickness="7"
        :aria-label="i18n.t('transfer.sending_aria', { device: deviceName, progress: clampedProgress })"
      />
    </div>

    <h2 class="qs-transfer-card__title">{{ i18n.t('transfer.sending_title') }}</h2>
    <p class="qs-transfer-card__device">{{ deviceName }}</p>
    <p class="qs-transfer-card__meta">
      {{ i18n.t('transfer.sending_meta', { count: fileCount, size: totalSizeLabel }) }}
    </p>

    <div v-if="$slots.actions" class="qs-transfer-card__actions">
      <slot name="actions" />
    </div>
  </section>
</template>

<style scoped>
.qs-transfer-card {
  position: relative;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  min-height: 256px;
  padding: 26px 24px 24px;
  background-color: var(--qs-bg-surface);
  border: 1px solid var(--qs-border);
  border-radius: var(--qs-radius-card);
  text-align: center;
  overflow: hidden;
}

.qs-transfer-visual {
  position: relative;
  display: grid;
  place-items: center;
  width: 120px;
  height: 120px;
  margin-bottom: 12px;
}

.qs-transfer-aurora {
  position: absolute;
  inset: -12px;
  border-radius: 50%;
  background: radial-gradient(
      circle at 30% 30%,
      rgba(99, 102, 241, 0.28),
      transparent 60%
    ),
    radial-gradient(
      circle at 72% 68%,
      rgba(16, 185, 129, 0.24),
      transparent 62%
    ),
    radial-gradient(
      circle at 60% 25%,
      rgba(56, 189, 248, 0.22),
      transparent 58%
    );
  filter: blur(18px);
  opacity: 0.78;
  pointer-events: none;
  will-change: transform, opacity;
}

@media (prefers-reduced-motion: no-preference) {
  .qs-transfer-aurora {
    animation: qs-transfer-aurora-spin 5.5s ease-in-out infinite alternate;
  }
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
  margin: 6px 0 0;
  font-size: 12px;
  font-weight: 400;
  line-height: 17px;
  color: var(--qs-text-secondary);
}

.qs-transfer-card__actions {
  margin-top: 16px;
}

@keyframes qs-transfer-aurora-spin {
  0% {
    transform: scale(0.92) rotate(0deg);
    opacity: 0.58;
  }
  50% {
    transform: scale(1.08) rotate(90deg);
    opacity: 0.92;
  }
  100% {
    transform: scale(0.96) rotate(180deg);
    opacity: 0.68;
  }
}
</style>
