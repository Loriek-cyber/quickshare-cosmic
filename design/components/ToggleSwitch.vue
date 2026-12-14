<script setup lang="ts">
import { computed } from 'vue';
import { getThemeAssets } from '../assets';
import type { ResolvedTheme } from '../types/design';

const props = withDefaults(
  defineProps<{
    modelValue: boolean;
    theme?: ResolvedTheme;
    ariaLabel?: string;
  }>(),
  {
    theme: 'light',
    ariaLabel: 'Attiva o disattiva opzione',
  },
);

const emit = defineEmits<{
  'update:modelValue': [value: boolean];
}>();

const assets = computed(() => getThemeAssets(props.theme));
</script>

<template>
  <button
    type="button"
    role="switch"
    class="qs-toggle"
    :aria-checked="modelValue"
    :aria-label="ariaLabel"
    @click="emit('update:modelValue', !modelValue)"
  >
    <img
      :src="modelValue ? assets.toggleOn : assets.toggleOff"
      alt=""
      width="39"
      height="22"
    />
  </button>
</template>

<style scoped>
.qs-toggle {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 39px;
  height: 22px;
  padding: 0;
  border: 0;
  background: transparent;
  cursor: pointer;
  flex-shrink: 0;
}

.qs-toggle:focus-visible {
  outline: 2px solid var(--qs-border-strong);
  outline-offset: 2px;
  border-radius: 999px;
}
</style>
