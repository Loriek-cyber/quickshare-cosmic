<script setup lang="ts">
import { computed } from 'vue';
import { getThemeAssets } from '../assets';
import { useI18nStore } from '../../vue_lib/stores/useI18nStore';
import type { ResolvedTheme, SettingsSection } from '../types/design';

const props = withDefaults(
  defineProps<{
    activeSection: SettingsSection;
    theme?: ResolvedTheme;
  }>(),
  {
    theme: 'light',
  },
);

const emit = defineEmits<{
  'update:activeSection': [section: SettingsSection];
}>();

const assets = computed(() => getThemeAssets(props.theme));
const i18n = useI18nStore();

const items = computed<Array<{ id: SettingsSection; label: string; icon: string; activeIcon: string }>>(() => [
  {
    id: 'general',
    label: i18n.t('settings.nav_general'),
    icon: assets.value.navGeneral,
    activeIcon: assets.value.navGeneralActive,
  },
  {
    id: 'themes',
    label: i18n.t('settings.nav_themes'),
    icon: assets.value.navThemes,
    activeIcon: assets.value.navThemesActive,
  },
  {
    id: 'trusted-devices',
    label: i18n.t('settings.nav_trusted'),
    icon: assets.value.navTrusted,
    activeIcon: assets.value.navTrustedActive,
  },
]);
</script>

<template>
  <aside class="qs-settings-sidebar">
    <p class="qs-settings-sidebar__heading">{{ i18n.t('settings.preferences') }}</p>
    <nav class="qs-settings-nav" :aria-label="i18n.t('settings.nav_aria')">
      <button
        v-for="item in items"
        :key="item.id"
        type="button"
        class="qs-settings-nav__item"
        :class="{ 'is-active': activeSection === item.id }"
        :aria-current="activeSection === item.id ? 'page' : undefined"
        @click="emit('update:activeSection', item.id)"
      >
        <span class="qs-settings-nav__icon">
          <img
            :src="activeSection === item.id ? item.activeIcon : item.icon"
            alt=""
            width="15"
            height="15"
          />
        </span>
        <span class="qs-settings-nav__label">{{ item.label }}</span>
      </button>
    </nav>
  </aside>
</template>

<style scoped>
.qs-settings-sidebar {
  width: 230px;
  flex-shrink: 0;
  background-color: var(--qs-bg-sidebar);
  border-right: 1px solid var(--qs-border);
  padding: 24px 12px;
}

.qs-settings-sidebar__heading {
  margin: 0 0 12px 11px;
  font-size: 10px;
  font-weight: 700;
  line-height: 13px;
  letter-spacing: 1.25px;
  color: var(--qs-text-secondary);
}

.qs-settings-nav {
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.qs-settings-nav__item {
  display: flex;
  align-items: center;
  gap: 10px;
  height: 39px;
  width: 100%;
  padding: 0 9px;
  border: 0;
  border-radius: var(--qs-radius-nav);
  background: transparent;
  cursor: pointer;
  text-align: left;
  transition: background-color 0.15s ease;
}

.qs-settings-nav__item:hover:not(.is-active) {
  background-color: var(--qs-bg-control);
}

.qs-settings-nav__item.is-active {
  background-color: var(--qs-bg-nav-active);
}

.qs-settings-nav__icon {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 25px;
  height: 25px;
  border-radius: 7px;
  background-color: var(--qs-bg-icon-badge);
  flex-shrink: 0;
}

.qs-settings-nav__item.is-active .qs-settings-nav__icon {
  background-color: var(--qs-bg-icon-badge-active);
}

.qs-settings-nav__label {
  font-size: 13px;
  font-weight: 500;
  line-height: 17px;
  color: var(--qs-text-primary);
}

.qs-settings-nav__item.is-active .qs-settings-nav__label {
  font-weight: 600;
}
</style>
