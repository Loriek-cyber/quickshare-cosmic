<script setup lang="ts">
import { computed } from 'vue';
import { getThemeAssets } from '../assets';
import SettingsSidebar from '../components/SettingsSidebar.vue';
import WindowBar from '../components/WindowBar.vue';
import {
  DEFAULT_TRUSTED_DEVICES,
  type ResolvedTheme,
  type SettingsSection,
  type TrustedDevice,
} from '../types/design';

const props = withDefaults(
  defineProps<{
    theme?: ResolvedTheme;
    deviceName?: string;
    devices?: TrustedDevice[];
  }>(),
  {
    theme: 'light',
    deviceName: 'MacBook di Alex',
    devices: () => DEFAULT_TRUSTED_DEVICES,
  },
);

const emit = defineEmits<{
  'navigate-section': [section: SettingsSection];
  'remove-device': [deviceId: string];
  close: [];
}>();

const assets = computed(() => getThemeAssets(props.theme));

function iconForType(type: TrustedDevice['type']): string {
  return type === 'phone' ? assets.value.devicePhone : assets.value.deviceLaptop;
}
</script>

<template>
  <div class="qs-window-shell qs-settings-window" :data-theme="theme">
    <WindowBar mode="settings" :theme="theme" :device-name="deviceName" title="Impostazioni" />

    <div class="qs-settings-body">
      <SettingsSidebar
        active-section="trusted-devices"
        :theme="theme"
        @update:active-section="emit('navigate-section', $event)"
      />

      <main class="qs-settings-main">
        <div class="qs-trusted-content">
          <header class="qs-trusted-header">
            <h1 class="qs-trusted-title">Dispositivi fidati</h1>
            <p class="qs-trusted-subtitle">
              Accetta automaticamente le richieste da questi dispositivi.
            </p>
          </header>

          <h2 class="qs-trusted-section-label">DISPOSITIVI AUTORIZZATI</h2>

          <div v-if="devices.length > 0" class="qs-trusted-list">
            <template v-for="(device, index) in devices" :key="device.id">
              <div v-if="index > 0" class="qs-trusted-divider" />
              <div class="qs-trusted-row">
                <span class="qs-trusted-row__icon">
                  <img :src="iconForType(device.type)" alt="" width="20" height="20" />
                </span>
                <div class="qs-trusted-row__meta">
                  <span class="qs-trusted-row__name">{{ device.name }}</span>
                  <span class="qs-trusted-row__sub">{{ device.subtitle }}</span>
                </div>
                <button
                  type="button"
                  class="qs-trusted-remove-btn"
                  @click="emit('remove-device', device.id)"
                >
                  Rimuovi
                </button>
              </div>
            </template>
          </div>

          <div v-else class="qs-trusted-empty">
            Nessun dispositivo autorizzato al momento.
          </div>
        </div>

        <footer class="qs-settings-footer">
          <button type="button" class="qs-btn-footer-primary" @click="emit('close')">
            Chiudi
          </button>
        </footer>
      </main>
    </div>
  </div>
</template>

<style scoped>
.qs-settings-window {
  position: relative;
  display: flex;
  flex-direction: column;
  width: 1000px;
  min-height: 574px;
  max-width: 100%;
}

.qs-settings-body {
  display: flex;
  flex: 1;
  min-height: 510px;
}

.qs-settings-main {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  justify-content: space-between;
}

.qs-trusted-content {
  padding: 25px 32px 24px;
}

.qs-trusted-header {
  margin-bottom: 24px;
}

.qs-trusted-title {
  margin: 0;
  font-size: 32px;
  font-weight: 600;
  line-height: 42px;
  letter-spacing: -1px;
  color: var(--qs-text-primary);
}

.qs-trusted-subtitle {
  margin: 6px 0 0;
  font-size: 14px;
  font-weight: 400;
  line-height: 19px;
  color: var(--qs-text-secondary);
}

.qs-trusted-section-label {
  margin: 0 0 8px;
  font-size: 11px;
  font-weight: 700;
  line-height: 15px;
  letter-spacing: 0.95px;
  color: var(--qs-text-secondary);
}

.qs-trusted-list {
  display: flex;
  flex-direction: column;
  background-color: var(--qs-bg-surface);
  border: 1px solid var(--qs-border);
  border-radius: var(--qs-radius-group);
}

.qs-trusted-row {
  display: flex;
  align-items: center;
  gap: 12px;
  min-height: 68px;
  padding: 12px 17px 12px 13px;
}

.qs-trusted-row__icon {
  display: flex;
  align-items: center;
  justify-content: center;
  width: 38px;
  height: 38px;
  flex-shrink: 0;
  border-radius: 10px;
  background-color: var(--qs-bg-icon-badge);
}

.qs-trusted-row__meta {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 3px;
}

.qs-trusted-row__name {
  font-size: 14px;
  font-weight: 600;
  line-height: 19px;
  color: var(--qs-text-primary);
}

.qs-trusted-row__sub {
  font-size: 12px;
  font-weight: 400;
  line-height: 16px;
  color: var(--qs-text-secondary);
}

.qs-trusted-remove-btn {
  width: 79px;
  height: 32px;
  border-radius: var(--qs-radius-sm);
  border: 1px solid var(--qs-border);
  background-color: var(--qs-btn-secondary-bg);
  color: var(--qs-btn-secondary-text);
  font-size: 12px;
  font-weight: 600;
  cursor: pointer;
}

.qs-trusted-divider {
  height: 1px;
  margin: 0 14px;
  background-color: var(--qs-border);
}

.qs-trusted-empty {
  padding: 20px 16px;
  border-radius: var(--qs-radius-group);
  border: 1px solid var(--qs-border);
  background-color: var(--qs-bg-surface);
  font-size: 13px;
  color: var(--qs-text-secondary);
}

.qs-settings-footer {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  padding: 11px 32px 12px;
  border-top: 1px solid var(--qs-border);
}

.qs-btn-footer-primary {
  width: 95px;
  height: 34px;
  border-radius: var(--qs-radius-sm);
  border: 0;
  background-color: var(--qs-btn-primary-bg);
  color: var(--qs-btn-primary-text);
  font-size: 12px;
  font-weight: 600;
  cursor: pointer;
}
</style>
