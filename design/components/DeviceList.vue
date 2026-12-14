<script setup lang="ts">
import { computed } from 'vue';
import { getThemeAssets } from '../assets';
import type { DiscoveredDevice, ResolvedTheme } from '../types/design';

const props = withDefaults(
  defineProps<{
    devices: DiscoveredDevice[];
    theme?: ResolvedTheme;
    heading?: string;
  }>(),
  {
    theme: 'light',
    heading: 'DISPOSITIVI TROVATI',
  },
);

const emit = defineEmits<{
  'select-device': [device: DiscoveredDevice];
}>();

const assets = computed(() => getThemeAssets(props.theme));

function iconForType(type: DiscoveredDevice['type']): string {
  return type === 'phone' ? assets.value.devicePhone : assets.value.deviceLaptop;
}
</script>

<template>
  <section class="qs-devices">
    <h3 class="qs-devices__heading">{{ heading }}</h3>

    <div class="qs-devices__card">
      <template v-for="(device, index) in devices" :key="device.id">
        <div v-if="index > 0" class="qs-devices__divider" />
        <button
          type="button"
          class="qs-device-row"
          @click="emit('select-device', device)"
        >
          <span class="qs-device-row__icon">
            <img :src="iconForType(device.type)" alt="" width="20" height="20" />
          </span>
          <span class="qs-device-row__meta">
            <span class="qs-device-row__name">{{ device.name }}</span>
            <span class="qs-device-row__subtitle">{{ device.subtitle }}</span>
          </span>
          <img
            :src="assets.chevronRight"
            alt=""
            width="16"
            height="16"
            class="qs-device-row__chevron"
          />
        </button>
      </template>
    </div>
  </section>
</template>

<style scoped>
.qs-devices {
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.qs-devices__heading {
  margin: 0;
  font-size: 10px;
  font-weight: 700;
  line-height: 13px;
  letter-spacing: 1.25px;
  color: var(--qs-text-secondary);
}

.qs-devices__card {
  display: flex;
  flex-direction: column;
  background-color: var(--qs-bg-surface-elevated);
  border: 1px solid var(--qs-border);
  border-radius: var(--qs-radius-panel);
  overflow: hidden;
}

.qs-device-row {
  display: flex;
  align-items: center;
  gap: 12px;
  height: 61px;
  width: 100%;
  padding: 0 18px 0 13px;
  border: 0;
  background: transparent;
  cursor: pointer;
  text-align: left;
  transition: background-color 0.15s ease;
}

.qs-device-row:hover {
  background-color: var(--qs-bg-surface);
}

.qs-device-row__icon {
  display: flex;
  align-items: center;
  justify-content: center;
  width: 40px;
  height: 40px;
  flex-shrink: 0;
  border-radius: 10px;
  background-color: var(--qs-bg-icon-badge);
}

.qs-device-row__meta {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 1px;
}

.qs-device-row__name {
  font-size: 14px;
  font-weight: 600;
  line-height: 19px;
  color: var(--qs-text-primary);
}

.qs-device-row__subtitle {
  font-size: 12px;
  font-weight: 400;
  line-height: 16px;
  color: var(--qs-text-secondary);
}

.qs-device-row__chevron {
  flex-shrink: 0;
}

.qs-devices__divider {
  height: 1px;
  margin-left: 65px;
  margin-right: 15px;
  background-color: var(--qs-border);
}
</style>
