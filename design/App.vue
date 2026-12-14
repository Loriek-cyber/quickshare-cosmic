<script setup lang="ts">
import { computed, onUnmounted, ref } from 'vue';
import RenameDeviceModal from './components/RenameDeviceModal.vue';
import HomePage from './pages/HomePage.vue';
import SettingsGeneralPage from './pages/SettingsGeneralPage.vue';
import SettingsThemesPage from './pages/SettingsThemesPage.vue';
import SettingsTrustedDevicesPage from './pages/SettingsTrustedDevicesPage.vue';
import {
  DEFAULT_DISCOVERED_DEVICES,
  DEFAULT_GENERAL_SETTINGS,
  DEFAULT_QUEUED_FILES,
  DEFAULT_RECEIVED_FILES,
  DEFAULT_RECEIVE_NOTIFICATION,
  DEFAULT_SINGLE_FILE,
  DEFAULT_TRUSTED_DEVICES,
  DEFAULT_URI_RULES,
  type DiscoveredDevice,
  type GeneralSettings,
  type HomeStage,
  type QueuedFile,
  type ReceiveNotification,
  type ResolvedTheme,
  type SettingsSection,
  type ThemePreference,
  type TrustedDevice,
  type UriRule,
  type VisibilityMode,
} from './types/design';

type ViewKind = 'home' | 'settings' | 'rename-standalone';

interface ScreenPreset {
  id: string;
  label: string;
}

const SCREEN_PRESETS: ScreenPreset[] = [
  { id: 'home-idle', label: '01 · Home' },
  { id: 'home-single', label: 'Home · Un solo file' },
  { id: 'home-queue', label: 'Home · File in coda' },
  { id: 'home-sending', label: 'Home · Invio in corso' },
  { id: 'home-success', label: 'Home · Invio riuscito' },
  { id: 'home-receive', label: 'Ricezione · Avviso' },
  { id: 'settings-general', label: '02 · Generali' },
  { id: 'settings-uri', label: 'Generali · Gestione URI' },
  { id: 'settings-themes', label: '03 · Temi' },
  { id: 'settings-trusted', label: '04 · Dispositivi fidati' },
  { id: 'rename-dialog', label: 'Rinomina dispositivo' },
];

const view = ref<ViewKind>('home');
const homeStage = ref<HomeStage>('idle');
const settingsSection = ref<SettingsSection>('general');

const themePreference = ref<ThemePreference>('light');
const resolvedTheme = computed<ResolvedTheme>(() => {
  if (themePreference.value === 'system') {
    return typeof window !== 'undefined' && window.matchMedia('(prefers-color-scheme: dark)').matches
      ? 'dark'
      : 'light';
  }
  return themePreference.value;
});

const deviceName = ref('MacBook di Alex');
const visibility = ref<VisibilityMode>('everyone');
const receivedFiles = ref([...DEFAULT_RECEIVED_FILES]);
const queuedFiles = ref<QueuedFile[]>([]);
const discoveredDevices = ref([...DEFAULT_DISCOVERED_DEVICES]);
const trustedDevices = ref<TrustedDevice[]>([...DEFAULT_TRUSTED_DEVICES]);
const generalSettings = ref<GeneralSettings>({ ...DEFAULT_GENERAL_SETTINGS });
const uriRules = ref<UriRule[]>(DEFAULT_URI_RULES.map((r) => ({ ...r, options: [...r.options] })));

const targetDeviceName = ref('Pixel di Alex');
const transferProgress = ref(65);
const receiveNotification = ref<ReceiveNotification | null>(null);
const uriModalOpen = ref(false);
const renameModalOpen = ref(false);

let transferTimer: ReturnType<typeof setInterval> | null = null;

function clearTransferTimer() {
  if (transferTimer) {
    clearInterval(transferTimer);
    transferTimer = null;
  }
}

onUnmounted(clearTransferTimer);

const activePresetId = computed(() => {
  if (view.value === 'rename-standalone') return 'rename-dialog';
  if (view.value === 'settings') {
    if (settingsSection.value === 'general') {
      return uriModalOpen.value ? 'settings-uri' : 'settings-general';
    }
    if (settingsSection.value === 'themes') return 'settings-themes';
    return 'settings-trusted';
  }
  if (receiveNotification.value) return 'home-receive';
  switch (homeStage.value) {
    case 'single-file':
      return 'home-single';
    case 'queue':
      return 'home-queue';
    case 'sending':
      return 'home-sending';
    case 'success':
      return 'home-success';
    default:
      return 'home-idle';
  }
});

function selectPreset(id: string) {
  clearTransferTimer();
  uriModalOpen.value = false;
  renameModalOpen.value = false;
  receiveNotification.value = null;

  switch (id) {
    case 'home-idle':
      view.value = 'home';
      homeStage.value = 'idle';
      queuedFiles.value = [];
      break;
    case 'home-single':
      view.value = 'home';
      homeStage.value = 'single-file';
      queuedFiles.value = [{ ...DEFAULT_SINGLE_FILE }];
      break;
    case 'home-queue':
      view.value = 'home';
      homeStage.value = 'queue';
      queuedFiles.value = DEFAULT_QUEUED_FILES.map((f) => ({ ...f }));
      break;
    case 'home-sending':
      view.value = 'home';
      homeStage.value = 'sending';
      queuedFiles.value = DEFAULT_QUEUED_FILES.map((f) => ({ ...f }));
      targetDeviceName.value = 'Pixel di Alex';
      transferProgress.value = 65;
      break;
    case 'home-success':
      view.value = 'home';
      homeStage.value = 'success';
      queuedFiles.value = DEFAULT_QUEUED_FILES.map((f) => ({ ...f }));
      targetDeviceName.value = 'Pixel di Alex';
      break;
    case 'home-receive':
      view.value = 'home';
      homeStage.value = 'single-file';
      queuedFiles.value = [{ ...DEFAULT_SINGLE_FILE }];
      receiveNotification.value = { ...DEFAULT_RECEIVE_NOTIFICATION };
      break;
    case 'settings-general':
      view.value = 'settings';
      settingsSection.value = 'general';
      break;
    case 'settings-uri':
      view.value = 'settings';
      settingsSection.value = 'general';
      uriModalOpen.value = true;
      break;
    case 'settings-themes':
      view.value = 'settings';
      settingsSection.value = 'themes';
      break;
    case 'settings-trusted':
      view.value = 'settings';
      settingsSection.value = 'trusted-devices';
      break;
    case 'rename-dialog':
      view.value = 'rename-standalone';
      break;
  }
}

function handleSelectFiles() {
  queuedFiles.value = [{ ...DEFAULT_SINGLE_FILE }];
  homeStage.value = 'single-file';
}

function handleAddFiles() {
  queuedFiles.value = DEFAULT_QUEUED_FILES.map((f) => ({ ...f }));
  homeStage.value = 'queue';
}

function handleRemoveSingleFile() {
  queuedFiles.value = [];
  homeStage.value = 'idle';
}

function handleKeepOnlyFirst() {
  queuedFiles.value = [{ ...DEFAULT_SINGLE_FILE }];
  homeStage.value = 'single-file';
}

function handleSelectDevice(device: DiscoveredDevice) {
  if (homeStage.value === 'idle') return;
  clearTransferTimer();
  targetDeviceName.value = device.name;
  transferProgress.value = 15;
  homeStage.value = 'sending';

  transferTimer = setInterval(() => {
    transferProgress.value = Math.min(100, transferProgress.value + 20);
    if (transferProgress.value >= 100) {
      clearTransferTimer();
      homeStage.value = 'success';
    }
  }, 450);
}

function handleBackHome() {
  clearTransferTimer();
  queuedFiles.value = [];
  homeStage.value = 'idle';
}

function handleSimulateReceive() {
  receiveNotification.value = { ...DEFAULT_RECEIVE_NOTIFICATION };
}

function handleRemoveTrusted(id: string) {
  trustedDevices.value = trustedDevices.value.filter((d) => d.id !== id);
}

function handleSaveDeviceName(newName: string) {
  deviceName.value = newName;
  renameModalOpen.value = false;
  if (view.value === 'rename-standalone') {
    view.value = 'home';
  }
}
</script>

<template>
  <div class="qs-showcase" :data-theme="resolvedTheme">
    <nav class="qs-preset-bar" aria-label="Schermate Figma">
      <div class="qs-preset-pills">
        <button
          v-for="preset in SCREEN_PRESETS"
          :key="preset.id"
          type="button"
          class="qs-preset-pill"
          :class="{ 'is-active': activePresetId === preset.id }"
          @click="selectPreset(preset.id)"
        >
          {{ preset.label }}
        </button>
      </div>

      <div class="qs-theme-toggle" role="group" aria-label="Tema anteprima">
        <button
          type="button"
          class="qs-theme-toggle__btn"
          :class="{ 'is-active': resolvedTheme === 'light' }"
          @click="themePreference = 'light'"
        >
          Chiaro
        </button>
        <button
          type="button"
          class="qs-theme-toggle__btn"
          :class="{ 'is-active': resolvedTheme === 'dark' }"
          @click="themePreference = 'dark'"
        >
          Scuro
        </button>
      </div>
    </nav>

    <div class="qs-stage">
      <HomePage
        v-if="view === 'home'"
        :theme="resolvedTheme"
        :stage="homeStage"
        :device-name="deviceName"
        :visibility="visibility"
        :received-files="receivedFiles"
        :queued-files="queuedFiles"
        :discovered-devices="discoveredDevices"
        :target-device-name="targetDeviceName"
        :transfer-progress="transferProgress"
        :receive-notification="receiveNotification"
        @update:visibility="visibility = $event"
        @open-settings="view = 'settings'; settingsSection = 'general'"
        @open-rename="renameModalOpen = true"
        @select-files="handleSelectFiles"
        @add-files="handleAddFiles"
        @remove-single-file="handleRemoveSingleFile"
        @keep-only-first="handleKeepOnlyFirst"
        @select-device="handleSelectDevice"
        @back-home="handleBackHome"
        @simulate-receive="handleSimulateReceive"
        @dismiss-notification="receiveNotification = null"
      >
        <template #overlay>
          <RenameDeviceModal
            v-if="renameModalOpen"
            :model-value="deviceName"
            :theme="resolvedTheme"
            @save="handleSaveDeviceName"
            @cancel="renameModalOpen = false"
          />
        </template>
      </HomePage>

      <SettingsGeneralPage
        v-else-if="view === 'settings' && settingsSection === 'general'"
        :theme="resolvedTheme"
        :theme-preference="themePreference"
        :device-name="deviceName"
        :settings="generalSettings"
        :uri-rules="uriRules"
        :uri-modal-open="uriModalOpen"
        @navigate-section="settingsSection = $event"
        @update:settings="generalSettings = $event"
        @update:uri-rules="uriRules = $event"
        @open-rename="renameModalOpen = true"
        @open-uri-modal="uriModalOpen = true"
        @close-uri-modal="uriModalOpen = false"
        @close="view = 'home'"
      >
        <template #overlay>
          <RenameDeviceModal
            v-if="renameModalOpen"
            :model-value="deviceName"
            :theme="resolvedTheme"
            @save="handleSaveDeviceName"
            @cancel="renameModalOpen = false"
          />
        </template>
      </SettingsGeneralPage>

      <SettingsThemesPage
        v-else-if="view === 'settings' && settingsSection === 'themes'"
        :theme="resolvedTheme"
        :theme-preference="themePreference"
        :device-name="deviceName"
        @navigate-section="settingsSection = $event"
        @update:theme-preference="themePreference = $event"
        @close="view = 'home'"
      />

      <SettingsTrustedDevicesPage
        v-else-if="view === 'settings' && settingsSection === 'trusted-devices'"
        :theme="resolvedTheme"
        :device-name="deviceName"
        :devices="trustedDevices"
        @navigate-section="settingsSection = $event"
        @remove-device="handleRemoveTrusted"
        @close="view = 'home'"
      />

      <RenameDeviceModal
        v-else
        :model-value="`${deviceName} — Casa`"
        :theme="resolvedTheme"
        inline
        @save="handleSaveDeviceName"
        @cancel="view = 'home'"
      />
    </div>
  </div>
</template>

<style scoped>
.qs-showcase {
  min-height: 100vh;
  padding: 20px;
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 20px;
  background-color: #ececec;
  font-family: var(--qs-font-sans);
}

.qs-showcase[data-theme='dark'] {
  background-color: #090909;
}

.qs-preset-bar {
  width: 100%;
  max-width: 1000px;
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 10px 12px;
  border-radius: 14px;
  background-color: var(--qs-bg-window);
  border: 1px solid var(--qs-border);
}

.qs-preset-pills {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
}

.qs-preset-pill {
  padding: 5px 10px;
  border-radius: 8px;
  border: 1px solid var(--qs-border);
  background-color: var(--qs-bg-surface);
  color: var(--qs-text-secondary);
  font-size: 11px;
  font-weight: 500;
  cursor: pointer;
}

.qs-preset-pill.is-active {
  background-color: var(--qs-btn-primary-bg);
  border-color: transparent;
  color: var(--qs-btn-primary-text);
  font-weight: 600;
}

.qs-theme-toggle {
  display: inline-flex;
  padding: 2px;
  border-radius: 9px;
  background-color: var(--qs-bg-control);
}

.qs-theme-toggle__btn {
  padding: 4px 10px;
  border-radius: 7px;
  border: 1px solid transparent;
  background: transparent;
  color: var(--qs-text-secondary);
  font-size: 11px;
  font-weight: 500;
  cursor: pointer;
}

.qs-theme-toggle__btn.is-active {
  background-color: var(--qs-bg-control-active);
  border-color: var(--qs-border);
  color: var(--qs-text-primary);
  font-weight: 600;
}

.qs-stage {
  display: flex;
  justify-content: center;
  width: 100%;
}
</style>
