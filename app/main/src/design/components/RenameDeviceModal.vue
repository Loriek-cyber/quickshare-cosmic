<script setup lang="ts">
import { ref, watch } from 'vue';
import { useI18nStore } from '../../vue_lib/stores/useI18nStore';
import type { ResolvedTheme } from '../types/design';

const props = withDefaults(
  defineProps<{
    modelValue: string;
    theme?: ResolvedTheme;
    inline?: boolean;
  }>(),
  {
    theme: 'light',
    inline: false,
  },
);

const emit = defineEmits<{
  save: [newName: string];
  cancel: [];
}>();

const i18n = useI18nStore();
const draft = ref(props.modelValue);

watch(
  () => props.modelValue,
  (val) => {
    draft.value = val;
  },
);

function handleSubmit() {
  const trimmed = draft.value.trim();
  if (!trimmed) return;
  emit('save', trimmed);
}
</script>

<template>
  <div
    :class="inline ? 'qs-rename-inline' : 'qs-rename-backdrop'"
    :data-theme="theme"
    @click.self="!inline && emit('cancel')"
  >
    <form class="qs-rename-dialog" role="dialog" aria-modal="true" aria-labelledby="qs-rename-title" @submit.prevent="handleSubmit">
      <div class="qs-rename-dialog__header">
        <h2 id="qs-rename-title" class="qs-rename-dialog__title">{{ i18n.t('rename.title') }}</h2>
        <p class="qs-rename-dialog__desc">
          {{ i18n.t('rename.desc') }}
        </p>
      </div>

      <input
        v-model="draft"
        type="text"
        class="qs-rename-dialog__input"
        :aria-label="i18n.t('settings.device_name')"
        :placeholder="i18n.t('rename.placeholder')"
        autofocus
      />

      <div class="qs-rename-dialog__actions">
        <button type="button" class="qs-rename-btn qs-rename-btn--cancel" @click="emit('cancel')">
          {{ i18n.t('rename.cancel') }}
        </button>
        <button type="submit" class="qs-rename-btn qs-rename-btn--save">
          {{ i18n.t('rename.save') }}
        </button>
      </div>
    </form>
  </div>
</template>

<style scoped>
.qs-rename-backdrop {
  position: absolute;
  inset: 0;
  z-index: 40;
  display: flex;
  align-items: center;
  justify-content: center;
  background-color: var(--qs-bg-scrim);
}

.qs-rename-inline {
  display: inline-flex;
}

.qs-rename-dialog {
  width: 332px;
  padding: 16px;
  display: flex;
  flex-direction: column;
  gap: 14px;
  background-color: var(--qs-bg-surface-elevated);
  border: 1px solid var(--qs-border);
  border-radius: var(--qs-radius-dialog);
  box-shadow: var(--qs-shadow-dialog);
  font-family: var(--qs-font-sans);
}

.qs-rename-dialog__header {
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.qs-rename-dialog__title {
  margin: 0;
  font-size: 16px;
  font-weight: 600;
  line-height: 20px;
  color: var(--qs-text-primary);
}

.qs-rename-dialog__desc {
  margin: 0;
  font-size: 12px;
  font-weight: 400;
  line-height: 16px;
  color: var(--qs-text-secondary);
}

.qs-rename-dialog__input {
  width: 100%;
  height: 36px;
  padding: 0 10px;
  border-radius: var(--qs-radius-xs);
  border: 1px solid var(--qs-border-input);
  background-color: var(--qs-bg-input);
  color: var(--qs-text-primary);
  font-family: inherit;
  font-size: 13px;
  font-weight: 400;
  outline: none;
}

.qs-rename-dialog__input:focus {
  border-color: var(--qs-border-strong);
}

.qs-rename-dialog__actions {
  display: flex;
  justify-content: flex-end;
  gap: 8px;
}

.qs-rename-btn {
  padding: 7px 13px;
  border-radius: var(--qs-radius-xs);
  font-size: 12px;
  font-weight: 500;
  line-height: 15px;
  cursor: pointer;
}

.qs-rename-btn--cancel {
  background-color: var(--qs-btn-modal-cancel-bg);
  border: 1px solid var(--qs-border);
  color: var(--qs-text-primary);
}

.qs-rename-btn--save {
  background-color: var(--qs-btn-primary-bg);
  border: 1px solid transparent;
  color: var(--qs-btn-primary-text);
}
</style>
