<script setup lang="ts">
import { computed } from 'vue';
import { getThemeAssets } from '../assets';
import { useI18nStore } from '../../vue_lib/stores/useI18nStore';
import type { ResolvedTheme, ThemePreference } from '../types/design';

const props = withDefaults(
  defineProps<{
    option: ThemePreference;
    selected: boolean;
    theme?: ResolvedTheme;
  }>(),
  {
    theme: 'light',
  },
);

const emit = defineEmits<{
  select: [option: ThemePreference];
}>();

const assets = computed(() => getThemeAssets(props.theme));
const i18n = useI18nStore();

const meta = computed(() => {
  switch (props.option) {
    case 'light':
      return {
        label: i18n.t('theme.light'),
        preview: assets.value.themePreviewLight,
        icon: assets.value.themeIconLight,
      };
    case 'dark':
      return {
        label: i18n.t('theme.dark'),
        preview: assets.value.themePreviewDark,
        icon: assets.value.themeIconDark,
      };
    default:
      return {
        label: i18n.t('theme.system'),
        preview: assets.value.themePreviewSystem,
        icon: assets.value.themeIconSystem,
      };
  }
});
</script>

<template>
  <button
    type="button"
    role="radio"
    class="qs-theme-card"
    :class="{ 'is-selected': selected }"
    :aria-checked="selected"
    @click="emit('select', option)"
  >
    <img :src="meta.preview" alt="" width="198" height="113" class="qs-theme-card__preview" />

    <div class="qs-theme-card__footer">
      <span class="qs-theme-card__label-group">
        <img :src="meta.icon" alt="" width="18" height="18" />
        <span class="qs-theme-card__label">{{ meta.label }}</span>
      </span>

      <span class="qs-theme-card__radio" aria-hidden="true">
        <template v-if="selected">
          <img :src="assets.radioSelectedCircle" alt="" width="18" height="18" />
          <img :src="assets.radioSelectedCheck" alt="" width="12" height="12" class="qs-theme-card__check" />
        </template>
        <img v-else :src="assets.radioUnselected" alt="" width="18" height="18" />
      </span>
    </div>
  </button>
</template>

<style scoped>
.qs-theme-card {
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: space-between;
  width: 226px;
  height: 186px;
  padding: 13px 13px 18px;
  background-color: var(--qs-bg-surface);
  border: 1px solid var(--qs-border);
  border-radius: var(--qs-radius-panel);
  cursor: pointer;
  text-align: left;
  transition: border-color 0.15s ease, transform 0.15s ease;
}

.qs-theme-card:hover {
  border-color: var(--qs-border-strong);
}

.qs-theme-card.is-selected {
  border: 1.5px solid var(--qs-border-strong);
}

.qs-theme-card__preview {
  display: block;
  width: 198px;
  height: 113px;
}

.qs-theme-card__footer {
  display: flex;
  align-items: center;
  justify-content: space-between;
  width: 100%;
  padding-top: 8px;
}

.qs-theme-card__label-group {
  display: inline-flex;
  align-items: center;
  gap: 8px;
}

.qs-theme-card__label {
  font-size: 14px;
  font-weight: 600;
  line-height: 19px;
  color: var(--qs-text-primary);
}

.qs-theme-card__radio {
  position: relative;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 18px;
  height: 18px;
}

.qs-theme-card__check {
  position: absolute;
  top: 3px;
  left: 3px;
}
</style>
