<script setup lang="ts">
import { computed } from 'vue';
import { getThemeAssets } from '../assets';
import SettingsSidebar from '../components/SettingsSidebar.vue';
import ToggleSwitch from '../components/ToggleSwitch.vue';
import UriHandlerModal from '../components/UriHandlerModal.vue';
import WindowBar from '../components/WindowBar.vue';
import {
  DEFAULT_GENERAL_SETTINGS,
  DEFAULT_URI_RULES,
  type GeneralSettings,
  type ResolvedTheme,
  type SettingsSection,
  type ThemePreference,
  type UriRule,
} from '../types/design';

const props = withDefaults(
  defineProps<{
    theme?: ResolvedTheme;
    themePreference?: ThemePreference;
    deviceName?: string;
    settings?: GeneralSettings;
    uriRules?: UriRule[];
    uriModalOpen?: boolean;
  }>(),
  {
    theme: 'light',
    themePreference: 'light',
    deviceName: 'MacBook di Alex',
    settings: () => DEFAULT_GENERAL_SETTINGS,
    uriRules: () => DEFAULT_URI_RULES,
    uriModalOpen: false,
  },
);

const emit = defineEmits<{
  'navigate-section': [section: SettingsSection];
  'update:settings': [settings: GeneralSettings];
  'update:uriRules': [rules: UriRule[]];
  'open-rename': [];
  'open-uri-modal': [];
  'close-uri-modal': [];
  close: [];
}>();

const assets = computed(() => getThemeAssets(props.theme));

const themeLabel = computed(() => {
  switch (props.themePreference) {
    case 'dark':
      return 'Scuro';
    case 'system':
      return 'Sistema';
    default:
      return 'Chiaro';
  }
});

const limitOptions = [5, 10, 25, 50];
const folderOptions = ['Download', 'Scrivania', 'Documenti'];

function patchSettings<K extends keyof GeneralSettings>(key: K, value: GeneralSettings[K]) {
  emit('update:settings', {
    ...props.settings,
    [key]: value,
  });
}
</script>

<template>
  <div class="qs-window-shell qs-settings-window" :data-theme="theme">
    <WindowBar mode="settings" :theme="theme" :device-name="deviceName" title="Impostazioni" />

    <div class="qs-settings-body">
      <SettingsSidebar
        active-section="general"
        :theme="theme"
        @update:active-section="emit('navigate-section', $event)"
      />

      <main class="qs-settings-main">
        <div class="qs-settings-scroll">
          <header class="qs-settings-header">
            <h1 class="qs-settings-header__title">Generali</h1>
            <p class="qs-settings-header__subtitle">
              Gestisci il nome del dispositivo, l’aspetto, i file ricevuti e gli appunti.
            </p>
          </header>

          <!-- Nome del dispositivo -->
          <div class="qs-card-row">
            <div class="qs-row-copy">
              <span class="qs-row-title qs-row-title--strong">Nome del dispositivo</span>
              <span class="qs-row-desc">Visibile agli altri dispositivi durante la condivisione.</span>
            </div>

            <div class="qs-row-right">
              <span class="qs-row-value">{{ deviceName }}</span>
              <button type="button" class="qs-btn-outline-sm" @click="emit('open-rename')">
                Rinomina…
              </button>
            </div>
          </div>

          <!-- ASPETTO -->
          <section class="qs-group">
            <h2 class="qs-group__heading">ASPETTO</h2>
            <button
              type="button"
              class="qs-card-row qs-card-row--clickable"
              @click="emit('navigate-section', 'themes')"
            >
              <span class="qs-row-title qs-row-title--lg">Tema</span>
              <span class="qs-fake-select">
                <span>{{ themeLabel }}</span>
                <img :src="assets.chevronDown" alt="" width="15" height="15" />
              </span>
            </button>
          </section>

          <!-- FILE RICEVUTI -->
          <section class="qs-group">
            <h2 class="qs-group__heading">FILE RICEVUTI</h2>
            <div class="qs-card-stack">
              <div class="qs-stack-row qs-stack-row--tall">
                <div class="qs-row-copy">
                  <span class="qs-row-title">Limite per la copia diretta</span>
                  <span class="qs-row-desc">
                    Fino al limite, copia negli appunti. Oltre il limite, salva su disco.
                  </span>
                </div>

                <div class="qs-number-select">
                  <select
                    class="qs-number-select__input"
                    :value="settings.directCopyLimitMb"
                    aria-label="Limite per la copia diretta in MB"
                    @change="patchSettings('directCopyLimitMb', Number(($event.target as HTMLSelectElement).value))"
                  >
                    <option v-for="mb in limitOptions" :key="mb" :value="mb">
                      {{ mb }}
                    </option>
                  </select>
                  <span class="qs-number-select__unit">MB</span>
                </div>
              </div>

              <div class="qs-stack-divider" />

              <div class="qs-stack-row">
                <span class="qs-row-title">Cartella di salvataggio</span>
                <div class="qs-select-control">
                  <select
                    class="qs-select-control__native"
                    :value="settings.saveFolder"
                    aria-label="Cartella di salvataggio"
                    @change="patchSettings('saveFolder', ($event.target as HTMLSelectElement).value)"
                  >
                    <option v-for="folder in folderOptions" :key="folder" :value="folder">
                      {{ folder }}
                    </option>
                  </select>
                  <img :src="assets.chevronDown" alt="" width="15" height="15" class="qs-select-control__chevron" />
                </div>
              </div>

              <div class="qs-stack-divider" />

              <div class="qs-stack-row">
                <span class="qs-row-title">Chiedi dove salvare ogni volta</span>
                <ToggleSwitch
                  :model-value="settings.askWhereToSave"
                  :theme="theme"
                  aria-label="Chiedi dove salvare ogni volta"
                  @update:model-value="patchSettings('askWhereToSave', $event)"
                />
              </div>

              <div class="qs-stack-divider" />

              <div class="qs-stack-row">
                <span class="qs-row-title">Salva anche quando copi</span>
                <ToggleSwitch
                  :model-value="settings.saveEvenWhenCopying"
                  :theme="theme"
                  aria-label="Salva anche quando copi"
                  @update:model-value="patchSettings('saveEvenWhenCopying', $event)"
                />
              </div>
            </div>
          </section>

          <!-- APPUNTI E PULIZIA -->
          <section class="qs-group">
            <h2 class="qs-group__heading">APPUNTI E PULIZIA</h2>
            <div class="qs-card-stack">
              <div class="qs-stack-row">
                <span class="qs-row-title">Copia automaticamente il testo ricevuto</span>
                <ToggleSwitch
                  :model-value="settings.autoCopyReceivedText"
                  :theme="theme"
                  aria-label="Copia automaticamente il testo ricevuto"
                  @update:model-value="patchSettings('autoCopyReceivedText', $event)"
                />
              </div>

              <div class="qs-stack-divider" />

              <div class="qs-stack-row">
                <span class="qs-row-title">Rimuovi i trasferimenti completati dopo 10 min</span>
                <ToggleSwitch
                  :model-value="settings.autoCleanCompletedAfter10Min"
                  :theme="theme"
                  aria-label="Rimuovi i trasferimenti completati dopo 10 min"
                  @update:model-value="patchSettings('autoCleanCompletedAfter10Min', $event)"
                />
              </div>
            </div>
          </section>
        </div>

        <footer class="qs-settings-footer">
          <button type="button" class="qs-btn-footer-secondary" @click="emit('open-uri-modal')">
            Gestisci URI…
          </button>
          <button type="button" class="qs-btn-footer-primary" @click="emit('close')">
            Chiudi
          </button>
        </footer>
      </main>
    </div>

    <UriHandlerModal
      v-if="uriModalOpen"
      :rules="uriRules"
      :theme="theme"
      @update:rules="emit('update:uriRules', $event)"
      @close="emit('close-uri-modal')"
    />

    <slot name="overlay" />
  </div>
</template>

<style scoped>
.qs-settings-window {
  position: relative;
  display: flex;
  flex-direction: column;
  width: 1000px;
  min-height: 622px;
  max-width: 100%;
}

.qs-settings-body {
  display: flex;
  flex: 1;
  min-height: 558px;
}

.qs-settings-main {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  justify-content: space-between;
}

.qs-settings-scroll {
  display: flex;
  flex-direction: column;
  gap: 10px;
  padding: 20px 32px 12px;
}

.qs-settings-header {
  margin-bottom: 4px;
}

.qs-settings-header__title {
  margin: 0;
  font-size: 32px;
  font-weight: 600;
  line-height: 42px;
  letter-spacing: -1px;
  color: var(--qs-text-primary);
}

.qs-settings-header__subtitle {
  margin: 2px 0 0;
  font-size: 14px;
  font-weight: 400;
  line-height: 19px;
  color: var(--qs-text-secondary);
}

.qs-group {
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.qs-group__heading {
  margin: 0;
  font-size: 11px;
  font-weight: 700;
  line-height: 15px;
  letter-spacing: 0.95px;
  color: var(--qs-text-secondary);
}

.qs-card-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  min-height: 46px;
  width: 100%;
  padding: 6px 12px 6px 14px;
  background-color: var(--qs-bg-surface);
  border: 1px solid var(--qs-border);
  border-radius: var(--qs-radius-group);
  text-align: left;
}

.qs-card-row--clickable {
  cursor: pointer;
}

.qs-card-row--clickable:hover {
  border-color: var(--qs-border-strong);
}

.qs-card-stack {
  display: flex;
  flex-direction: column;
  background-color: var(--qs-bg-surface);
  border: 1px solid var(--qs-border);
  border-radius: var(--qs-radius-group);
}

.qs-stack-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  min-height: 34px;
  padding: 4px 17px 4px 14px;
}

.qs-stack-row--tall {
  min-height: 43px;
}

.qs-stack-divider {
  height: 1px;
  margin: 0 14px;
  background-color: var(--qs-border);
}

.qs-row-copy {
  display: flex;
  flex-direction: column;
  gap: 1px;
}

.qs-row-title {
  font-size: 13px;
  font-weight: 500;
  line-height: 17px;
  color: var(--qs-text-primary);
}

.qs-row-title--strong {
  font-weight: 600;
}

.qs-row-title--lg {
  font-size: 14px;
  font-weight: 600;
  line-height: 19px;
}

.qs-row-desc {
  font-size: 11px;
  font-weight: 400;
  line-height: 15px;
  color: var(--qs-text-muted);
}

.qs-row-right {
  display: flex;
  align-items: center;
  gap: 12px;
}

.qs-row-value {
  font-size: 13px;
  font-weight: 500;
  color: var(--qs-text-primary);
}

.qs-btn-outline-sm {
  height: 28px;
  padding: 0 12px;
  border-radius: 7px;
  border: 1px solid var(--qs-border);
  background-color: var(--qs-bg-surface-elevated);
  color: var(--qs-text-primary);
  font-size: 12px;
  font-weight: 500;
  cursor: pointer;
}

.qs-fake-select {
  display: inline-flex;
  align-items: center;
  justify-content: space-between;
  width: 132px;
  height: 33px;
  padding: 0 10px;
  border-radius: 8px;
  border: 1px solid var(--qs-border);
  background-color: var(--qs-bg-surface-elevated);
  font-size: 12px;
  font-weight: 500;
  color: var(--qs-text-primary);
}

.qs-number-select {
  display: inline-flex;
  align-items: center;
  justify-content: space-between;
  width: 91px;
  height: 27px;
  padding: 0 9px;
  border-radius: 7px;
  border: 1px solid var(--qs-border);
  background-color: var(--qs-bg-surface-elevated);
}

.qs-number-select__input {
  width: 44px;
  border: 0;
  background: transparent;
  color: var(--qs-text-primary);
  font-family: inherit;
  font-size: 12px;
  font-weight: 600;
  appearance: none;
  cursor: pointer;
  outline: none;
}

.qs-number-select__unit {
  font-size: 11px;
  font-weight: 500;
  color: var(--qs-text-secondary);
}

.qs-select-control {
  position: relative;
  width: 132px;
  height: 27px;
  display: inline-flex;
  align-items: center;
}

.qs-select-control__native {
  width: 100%;
  height: 100%;
  padding: 0 26px 0 10px;
  border-radius: 8px;
  border: 1px solid var(--qs-border);
  background-color: var(--qs-bg-surface-elevated);
  color: var(--qs-text-primary);
  font-family: inherit;
  font-size: 12px;
  font-weight: 500;
  appearance: none;
  cursor: pointer;
}

.qs-select-control__chevron {
  position: absolute;
  right: 9px;
  pointer-events: none;
}

.qs-settings-footer {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 11px 32px 12px;
  border-top: 1px solid var(--qs-border);
}

.qs-btn-footer-secondary {
  width: 136px;
  height: 34px;
  border-radius: var(--qs-radius-sm);
  border: 1px solid var(--qs-border);
  background-color: var(--qs-btn-secondary-bg);
  color: var(--qs-btn-secondary-text);
  font-size: 12px;
  font-weight: 600;
  cursor: pointer;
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
