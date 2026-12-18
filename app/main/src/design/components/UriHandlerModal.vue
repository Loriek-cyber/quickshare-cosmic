<script setup lang="ts">
import { computed, ref } from 'vue';
import { getThemeAssets } from '../assets';
import { useI18nStore } from '../../vue_lib/stores/useI18nStore';
import { ADDABLE_URI_SCHEMES, type ResolvedTheme, type UriRule } from '../types/design';

const props = withDefaults(
  defineProps<{
    rules: UriRule[];
    theme?: ResolvedTheme;
  }>(),
  {
    theme: 'light',
  },
);

const emit = defineEmits<{
  close: [];
  'update:rules': [rules: UriRule[]];
}>();

const assets = computed(() => getThemeAssets(props.theme));
const i18n = useI18nStore();
const showAddPicker = ref(false);

const availableToAdd = computed(() =>
  ADDABLE_URI_SCHEMES.filter(
    (candidate) => !props.rules.some((existing) => existing.scheme === candidate.scheme),
  ),
);

function updateApp(scheme: string, newApp: string) {
  emit(
    'update:rules',
    props.rules.map((rule) => (rule.scheme === scheme ? { ...rule, app: newApp } : rule)),
  );
}

function addScheme(scheme: string, description: string) {
  emit('update:rules', [
    ...props.rules,
    {
      scheme,
      description,
      app: 'App di sistema',
      options: ['App di sistema'],
      removable: true,
    },
  ]);
  showAddPicker.value = false;
}

function removeScheme(scheme: string) {
  emit(
    'update:rules',
    props.rules.filter((rule) => rule.scheme !== scheme),
  );
}
</script>

<template>
  <div class="qs-uri-backdrop" :data-theme="theme" @click.self="emit('close')">
    <div class="qs-uri-modal" role="dialog" aria-modal="true" aria-labelledby="qs-uri-title">
      <div class="qs-uri-modal__body">
        <div class="qs-uri-modal__header">
          <h2 id="qs-uri-title" class="qs-uri-modal__title">{{ i18n.t('uri.title') }}</h2>
          <p class="qs-uri-modal__subtitle">{{ i18n.t('uri.subtitle') }}</p>
        </div>

        <div class="qs-uri-default-row">
          <span class="qs-uri-default-row__label">{{ i18n.t('uri.default_label') }}</span>
          <span class="qs-uri-default-row__value">{{ i18n.t('uri.default_value') }}</span>
        </div>

        <div class="qs-uri-table">
          <div class="qs-uri-table__head">
            <span class="qs-uri-table__col-type">{{ i18n.t('uri.col_type') }}</span>
            <span class="qs-uri-table__col-app">{{ i18n.t('uri.col_app') }}</span>
          </div>

          <template v-for="rule in rules" :key="rule.scheme">
            <div class="qs-uri-table__divider" />
            <div class="qs-uri-table__row">
              <div class="qs-uri-table__type-cell">
                <span class="qs-uri-table__scheme">{{ rule.scheme }}</span>
                <span class="qs-uri-table__desc">{{ rule.description }}</span>
              </div>

              <div class="qs-uri-table__app-cell">
                <div class="qs-select-wrap">
                  <select
                    class="qs-select"
                    :value="rule.app"
                    :aria-label="`Scegli applicazione per ${rule.scheme}`"
                    @change="updateApp(rule.scheme, ($event.target as HTMLSelectElement).value)"
                  >
                    <option v-for="opt in rule.options" :key="opt" :value="opt">
                      {{ opt }}
                    </option>
                  </select>
                  <img :src="assets.chevronDown" alt="" width="15" height="15" class="qs-select-chevron" />
                </div>

                <button
                  v-if="rule.removable"
                  type="button"
                  class="qs-uri-remove-btn"
                  @click="removeScheme(rule.scheme)"
                >
                  {{ i18n.t('uri.remove') }}
                </button>
              </div>
            </div>
          </template>
        </div>

        <p class="qs-uri-modal__footnote">
          {{ i18n.t('uri.footnote') }}
        </p>

        <div v-if="showAddPicker" class="qs-uri-add-picker">
          <p class="qs-uri-add-picker__title">{{ i18n.t('uri.add_scheme_title') }}</p>
          <div class="qs-uri-add-picker__options">
            <button
              v-for="item in availableToAdd"
              :key="item.scheme"
              type="button"
              class="qs-uri-chip"
              @click="addScheme(item.scheme, item.description)"
            >
              <strong>{{ item.scheme }}</strong> · {{ item.description }}
            </button>
            <button type="button" class="qs-uri-chip qs-uri-chip--cancel" @click="showAddPicker = false">
              {{ i18n.t('uri.cancel') }}
            </button>
          </div>
        </div>
      </div>

      <div class="qs-uri-modal__footer">
        <button type="button" class="qs-uri-btn-done" @click="emit('close')">
          {{ i18n.t('uri.done') }}
        </button>

        <button
          type="button"
          class="qs-uri-btn-add"
          :disabled="availableToAdd.length === 0"
          @click="showAddPicker = !showAddPicker"
        >
          <span>+</span>
          <span>{{ i18n.t('uri.add_btn') }}</span>
        </button>
      </div>
    </div>
  </div>
</template>

<style scoped>
.qs-uri-backdrop {
  position: absolute;
  inset: 0;
  z-index: 30;
  display: flex;
  align-items: center;
  justify-content: center;
  background-color: var(--qs-bg-scrim);
}

.qs-uri-modal {
  width: 600px;
  max-width: calc(100% - 32px);
  display: flex;
  flex-direction: column;
  background-color: var(--qs-bg-surface);
  border: 1px solid var(--qs-border);
  border-radius: var(--qs-radius-modal);
  box-shadow: var(--qs-shadow-modal);
  overflow: hidden;
  font-family: var(--qs-font-sans);
}

.qs-uri-modal__body {
  display: flex;
  flex-direction: column;
  gap: 14px;
  padding: 20px 23px 16px;
}

.qs-uri-modal__header {
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.qs-uri-modal__title {
  margin: 0;
  font-size: 22px;
  font-weight: 600;
  line-height: 30px;
  letter-spacing: -0.5px;
  color: var(--qs-text-primary);
}

.qs-uri-modal__subtitle {
  margin: 0;
  font-size: 13px;
  font-weight: 400;
  line-height: 18px;
  color: var(--qs-text-secondary);
}

.qs-uri-default-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  height: 40px;
  padding: 0 12px;
  background-color: var(--qs-bg-surface-elevated);
  border: 1px solid var(--qs-border);
  border-radius: 9px;
}

.qs-uri-default-row__label {
  font-size: 13px;
  font-weight: 500;
  color: var(--qs-text-primary);
}

.qs-uri-default-row__value {
  font-size: 12px;
  font-weight: 600;
  color: var(--qs-text-secondary);
}

.qs-uri-table {
  display: flex;
  flex-direction: column;
  background-color: var(--qs-bg-surface-elevated);
  border: 1px solid var(--qs-border);
  border-radius: 10px;
  overflow: hidden;
}

.qs-uri-table__head {
  display: flex;
  align-items: center;
  gap: 16px;
  height: 32px;
  padding: 0 14px;
  font-size: 11px;
  font-weight: 600;
  color: var(--qs-text-secondary);
}

.qs-uri-table__col-type {
  width: 216px;
  flex-shrink: 0;
}

.qs-uri-table__divider {
  height: 1px;
  background-color: var(--qs-border);
}

.qs-uri-table__row {
  display: flex;
  align-items: center;
  gap: 16px;
  min-height: 48px;
  padding: 6px 14px;
}

.qs-uri-table__type-cell {
  width: 216px;
  flex-shrink: 0;
  display: flex;
  flex-direction: column;
  gap: 2px;
}

.qs-uri-table__scheme {
  font-size: 14px;
  font-weight: 600;
  line-height: 17px;
  color: var(--qs-text-primary);
}

.qs-uri-table__desc {
  font-size: 11px;
  font-weight: 400;
  line-height: 14px;
  color: var(--qs-text-secondary);
}

.qs-uri-table__app-cell {
  flex: 1;
  display: flex;
  align-items: center;
  gap: 8px;
}

.qs-select-wrap {
  position: relative;
  flex: 1;
  display: flex;
  align-items: center;
}

.qs-select {
  width: 100%;
  height: 30px;
  padding: 0 28px 0 10px;
  border-radius: 7px;
  border: 1px solid var(--qs-border);
  background-color: var(--qs-bg-surface-elevated);
  color: var(--qs-text-primary);
  font-family: inherit;
  font-size: 13px;
  font-weight: 500;
  appearance: none;
  cursor: pointer;
}

.qs-select-chevron {
  position: absolute;
  right: 8px;
  pointer-events: none;
}

.qs-uri-remove-btn {
  height: 30px;
  padding: 0 10px;
  border-radius: 7px;
  border: 1px solid var(--qs-border);
  background-color: var(--qs-btn-secondary-bg);
  color: var(--qs-text-primary);
  font-size: 12px;
  font-weight: 500;
  cursor: pointer;
}

.qs-uri-modal__footnote {
  margin: 0;
  font-size: 12px;
  line-height: 16px;
  color: var(--qs-text-secondary);
}

.qs-uri-add-picker {
  padding: 10px 12px;
  border-radius: 9px;
  border: 1px solid var(--qs-border);
  background-color: var(--qs-bg-surface-elevated);
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.qs-uri-add-picker__title {
  margin: 0;
  font-size: 12px;
  font-weight: 600;
  color: var(--qs-text-primary);
}

.qs-uri-add-picker__options {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
}

.qs-uri-chip {
  padding: 5px 10px;
  border-radius: 7px;
  border: 1px solid var(--qs-border);
  background-color: var(--qs-bg-surface);
  color: var(--qs-text-primary);
  font-size: 12px;
  cursor: pointer;
}

.qs-uri-chip--cancel {
  color: var(--qs-text-secondary);
}

.qs-uri-modal__footer {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 10px 23px 12px;
  border-top: 1px solid var(--qs-border);
}

.qs-uri-btn-done {
  height: 32px;
  min-width: 76px;
  padding: 0 16px;
  border-radius: var(--qs-radius-sm);
  border: 1px solid var(--qs-border);
  background-color: var(--qs-btn-secondary-bg);
  color: var(--qs-btn-secondary-text);
  font-size: 12px;
  font-weight: 600;
  cursor: pointer;
}

.qs-uri-btn-add {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  height: 32px;
  padding: 0 14px;
  border-radius: var(--qs-radius-sm);
  border: 0;
  background-color: var(--qs-btn-primary-bg);
  color: var(--qs-btn-primary-text);
  font-size: 12px;
  font-weight: 600;
  cursor: pointer;
}

.qs-uri-btn-add:disabled {
  opacity: 0.45;
  cursor: default;
}
</style>
