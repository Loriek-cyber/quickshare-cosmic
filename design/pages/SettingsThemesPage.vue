<script setup lang="ts">
import SettingsSidebar from '../components/SettingsSidebar.vue';
import ThemePreviewCard from '../components/ThemePreviewCard.vue';
import WindowBar from '../components/WindowBar.vue';
import type { ResolvedTheme, SettingsSection, ThemePreference } from '../types/design';

withDefaults(
  defineProps<{
    theme?: ResolvedTheme;
    themePreference?: ThemePreference;
    deviceName?: string;
  }>(),
  {
    theme: 'light',
    themePreference: 'light',
    deviceName: 'MacBook di Alex',
  },
);

const emit = defineEmits<{
  'navigate-section': [section: SettingsSection];
  'update:themePreference': [value: ThemePreference];
  close: [];
}>();

const options: ThemePreference[] = ['light', 'dark', 'system'];
</script>

<template>
  <div class="qs-window-shell qs-settings-window" :data-theme="theme">
    <WindowBar mode="settings" :theme="theme" :device-name="deviceName" title="Impostazioni" />

    <div class="qs-settings-body">
      <SettingsSidebar
        active-section="themes"
        :theme="theme"
        @update:active-section="emit('navigate-section', $event)"
      />

      <main class="qs-settings-main">
        <div class="qs-themes-content">
          <h1 class="qs-themes-title">Temi</h1>

          <div class="qs-themes-grid" role="radiogroup" aria-label="Selezione tema">
            <ThemePreviewCard
              v-for="opt in options"
              :key="opt"
              :option="opt"
              :selected="themePreference === opt"
              :theme="theme"
              @select="emit('update:themePreference', $event)"
            />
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

.qs-themes-content {
  padding: 25px 32px 24px;
}

.qs-themes-title {
  margin: 0 0 75px;
  font-size: 32px;
  font-weight: 600;
  line-height: 42px;
  letter-spacing: -1px;
  color: var(--qs-text-primary);
}

.qs-themes-grid {
  display: flex;
  flex-wrap: wrap;
  gap: 14px;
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
