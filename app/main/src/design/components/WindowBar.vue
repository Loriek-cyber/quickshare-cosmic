<script setup lang="ts">
import { computed } from 'vue';
import { getThemeAssets } from '../assets';
import { useI18nStore } from '../../vue_lib/stores/useI18nStore';
import ReceiveToast from './ReceiveToast.vue';
import type { ReceiveNotification, ResolvedTheme, VisibilityMode } from '../types/design';

const props = withDefaults(
  defineProps<{
    mode?: 'home' | 'settings';
    theme?: ResolvedTheme;
    deviceName?: string;
    title?: string;
    showRenameHint?: boolean;
    visibility?: VisibilityMode;
    receiveNotification?: ReceiveNotification | null;
  }>(),
  {
    mode: 'home',
    theme: 'light',
    deviceName: 'MacBook di Alex',
    title: 'Impostazioni',
    showRenameHint: false,
    visibility: 'everyone',
    receiveNotification: null,
  },
);

const emit = defineEmits<{
  'update:visibility': [value: VisibilityMode];
  'open-settings': [];
  'open-rename': [];
  'dismiss-notification': [];
  close: [];
  minimize: [];
  maximize: [];
}>();

const assets = computed(() => getThemeAssets(props.theme));
const i18n = useI18nStore();
</script>

<template>
  <header class="qs-window-bar" data-tauri-drag-region>
    <div class="qs-window-bar__left">
      <div class="qs-traffic-lights" :aria-label="i18n.t('window.controls')" @mousedown.stop>
        <button
          type="button"
          class="qs-traffic-btn qs-traffic-btn--close"
          :title="i18n.t('window.close')"
          :aria-label="i18n.t('window.close')"
          @click="emit('close')"
        >
          <svg class="qs-traffic-glyph" viewBox="0 0 8 8" width="8" height="8" aria-hidden="true">
            <path d="M1.5 1.5L6.5 6.5M6.5 1.5L1.5 6.5" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" />
          </svg>
        </button>
        <button
          type="button"
          class="qs-traffic-btn qs-traffic-btn--minimize"
          :title="i18n.t('window.minimize')"
          :aria-label="i18n.t('window.minimize')"
          @click="emit('minimize')"
        >
          <svg class="qs-traffic-glyph" viewBox="0 0 8 8" width="8" height="8" aria-hidden="true">
            <path d="M1.4 4H6.6" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" />
          </svg>
        </button>
        <button
          type="button"
          class="qs-traffic-btn qs-traffic-btn--maximize"
          :title="i18n.t('window.maximize')"
          :aria-label="i18n.t('window.maximize')"
          @click="emit('maximize')"
        >
          <svg class="qs-traffic-glyph" viewBox="0 0 8 8" width="8" height="8" aria-hidden="true">
            <path d="M4 1.4V6.6M1.4 4H6.6" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" />
          </svg>
        </button>
      </div>

      <button
        v-if="mode === 'home'"
        type="button"
        class="qs-device-title-btn"
        @mousedown.stop
        @click="emit('open-rename')"
      >
        <span class="qs-device-title-btn__name">{{ deviceName }}</span>
        <span v-if="showRenameHint" class="qs-device-title-btn__hint">{{ i18n.t('window.rename') }}</span>
      </button>

      <h1 v-else class="qs-settings-title">{{ title }}</h1>
    </div>

    <div v-if="mode === 'home' && receiveNotification" class="qs-window-bar__center" @mousedown.stop>
      <ReceiveToast
        :notification="receiveNotification"
        :theme="theme"
        @dismiss="emit('dismiss-notification')"
      />
    </div>

    <div class="qs-window-bar__right" @mousedown.stop>
      <template v-if="mode === 'home'">
        <div class="qs-segmented" role="radiogroup" :aria-label="i18n.t('window.visibility_label')">
          <button
            type="button"
            role="radio"
            class="qs-segmented__btn"
            :class="{ 'is-active': visibility === 'everyone' }"
            :aria-checked="visibility === 'everyone'"
            @click="emit('update:visibility', 'everyone')"
          >
            {{ i18n.t('window.visibility_everyone') }}
          </button>
          <button
            type="button"
            role="radio"
            class="qs-segmented__btn"
            :class="{ 'is-active': visibility === 'hidden' }"
            :aria-checked="visibility === 'hidden'"
            @click="emit('update:visibility', 'hidden')"
          >
            {{ i18n.t('window.visibility_hidden') }}
          </button>
        </div>

        <button
          type="button"
          class="qs-icon-btn"
          :aria-label="i18n.t('window.open_settings')"
          @click="emit('open-settings')"
        >
          <img :src="assets.settings" alt="" width="18" height="18" />
        </button>
      </template>

      <span v-else class="qs-settings-device-label">{{ deviceName }}</span>
    </div>
  </header>
</template>

<style scoped>
.qs-window-bar {
  position: relative;
  display: flex;
  align-items: center;
  justify-content: space-between;
  height: 64px;
  padding: 0 22px 0 23px;
  background-color: var(--qs-bg-titlebar);
  border-bottom: 1px solid var(--qs-border);
  flex-shrink: 0;
  user-select: none;
}

.qs-window-bar__left {
  display: flex;
  align-items: center;
  gap: 15px;
  min-width: 0;
}

.qs-traffic-lights {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-shrink: 0;
}

.qs-traffic-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 13px;
  height: 13px;
  padding: 0;
  border-radius: 999px;
  border: 0.5px solid transparent;
  cursor: pointer;
  transition: filter 0.12s ease, transform 0.1s ease;
}

.qs-traffic-btn:active {
  transform: scale(0.92);
}

.qs-traffic-btn--close {
  background-color: #ff5f57;
  border-color: #e0443e;
  color: #4d0000;
}

.qs-traffic-btn--minimize {
  background-color: #febc2e;
  border-color: #d89e24;
  color: #5a3c00;
}

.qs-traffic-btn--maximize {
  background-color: #28c840;
  border-color: #1aab29;
  color: #004d0f;
}

.qs-traffic-glyph {
  opacity: 0;
  transition: opacity 0.12s ease;
  fill: none;
}

.qs-traffic-lights:hover .qs-traffic-glyph,
.qs-traffic-btn:focus-visible .qs-traffic-glyph {
  opacity: 0.9;
}

.qs-device-title-btn {
  display: inline-flex;
  align-items: center;
  gap: 10px;
  height: 34px;
  padding: 0 8px;
  border: 0;
  border-radius: 7px;
  background: transparent;
  cursor: pointer;
  transition: background-color 0.15s ease;
}

.qs-device-title-btn:hover {
  background-color: var(--qs-bg-control);
}

.qs-device-title-btn__name {
  font-size: 15px;
  font-weight: 600;
  line-height: 20px;
  color: var(--qs-text-primary);
  white-space: nowrap;
}

.qs-device-title-btn__hint {
  font-size: 11px;
  font-weight: 500;
  line-height: 14px;
  color: var(--qs-text-subtle);
  white-space: nowrap;
}

.qs-settings-title {
  margin: 0 0 0 8px;
  font-size: 15px;
  font-weight: 600;
  line-height: 20px;
  color: var(--qs-text-primary);
}

.qs-window-bar__center {
  position: absolute;
  left: 50%;
  top: 50%;
  transform: translate(-55%, -50%);
  z-index: 2;
}

.qs-window-bar__right {
  display: flex;
  align-items: center;
  gap: 16px;
  flex-shrink: 0;
}

.qs-segmented {
  display: inline-flex;
  align-items: center;
  padding: 3px;
  height: 32px;
  width: 182px;
  border-radius: 9px;
  background-color: var(--qs-bg-control);
}

.qs-segmented__btn {
  flex: 1;
  height: 26px;
  border: 1px solid transparent;
  border-radius: 7px;
  background: transparent;
  font-size: 12px;
  font-weight: 500;
  line-height: 16px;
  color: var(--qs-text-secondary);
  cursor: pointer;
  transition: background-color 0.15s ease, color 0.15s ease, border-color 0.15s ease;
}

.qs-segmented__btn.is-active {
  background-color: var(--qs-bg-control-active);
  border-color: var(--qs-border);
  font-weight: 600;
  color: var(--qs-text-primary);
}

.qs-icon-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 36px;
  height: 36px;
  border-radius: 10px;
  background-color: var(--qs-bg-control);
  border: 1px solid var(--qs-border);
  cursor: pointer;
  transition: opacity 0.15s ease, border-color 0.15s ease;
}

.qs-icon-btn:hover {
  border-color: var(--qs-border-strong);
}

.qs-settings-device-label {
  font-size: 12px;
  font-weight: 500;
  line-height: 16px;
  color: var(--qs-text-secondary);
  padding-right: 20px;
}
</style>
