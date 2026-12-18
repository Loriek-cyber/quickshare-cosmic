<script setup lang="ts">
import { computed } from 'vue';
import { getThemeAssets } from '../assets';
import type { ReceiveNotification, ResolvedTheme } from '../types/design';

const props = withDefaults(
  defineProps<{
    notification: ReceiveNotification;
    theme?: ResolvedTheme;
  }>(),
  {
    theme: 'light',
  },
);

const emit = defineEmits<{
  dismiss: [];
}>();

const assets = computed(() => getThemeAssets(props.theme));

const iconSrc = computed(() => {
  switch (props.notification.category) {
    case 'pdf':
      return assets.value.filePdf;
    case 'archive':
      return assets.value.fileArchive;
    default:
      return assets.value.fileImage;
  }
});
</script>

<template>
  <button
    type="button"
    class="qs-receive-toast"
    :aria-label="`${notification.title}: ${notification.fileName} da ${notification.sender}`"
    @click="emit('dismiss')"
  >
    <span class="qs-receive-toast__icon-box">
      <img :src="iconSrc" alt="" width="16" height="16" />
    </span>
    <span class="qs-receive-toast__text">
      <span class="qs-receive-toast__title">{{ notification.title }}</span>
      <span class="qs-receive-toast__subtitle">
        {{ notification.fileName }} · da {{ notification.sender }}
      </span>
    </span>
  </button>
</template>

<style scoped>
.qs-receive-toast {
  display: inline-flex;
  align-items: center;
  gap: 10px;
  height: 46px;
  min-width: 244px;
  padding: 0 10px;
  background-color: var(--qs-bg-surface-elevated);
  border: 1px solid var(--qs-border-subtle);
  border-radius: 10px;
  box-shadow: var(--qs-shadow-toast);
  cursor: pointer;
  text-align: left;
  transition: transform 0.15s ease, border-color 0.15s ease;
}

.qs-receive-toast:hover {
  border-color: var(--qs-border-strong);
}

.qs-receive-toast__icon-box {
  display: flex;
  align-items: center;
  justify-content: center;
  width: 30px;
  height: 30px;
  flex-shrink: 0;
  border-radius: 7px;
  background-color: var(--qs-bg-icon-badge);
}

.qs-receive-toast__text {
  display: flex;
  flex-direction: column;
  gap: 2px;
  min-width: 0;
}

.qs-receive-toast__title {
  font-size: 12px;
  font-weight: 600;
  line-height: 15px;
  color: var(--qs-text-primary);
  white-space: nowrap;
}

.qs-receive-toast__subtitle {
  font-size: 11px;
  font-weight: 400;
  line-height: 14px;
  color: var(--qs-text-secondary);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
</style>
