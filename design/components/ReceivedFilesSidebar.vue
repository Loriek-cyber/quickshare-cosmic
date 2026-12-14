<script setup lang="ts">
import { computed } from 'vue';
import { getThemeAssets } from '../assets';
import type { FileCategory, ReceivedFile, ResolvedTheme } from '../types/design';

const props = withDefaults(
  defineProps<{
    files: ReceivedFile[];
    theme?: ResolvedTheme;
    showSimulateReceive?: boolean;
  }>(),
  {
    theme: 'light',
    showSimulateReceive: false,
  },
);

const emit = defineEmits<{
  'select-file': [file: ReceivedFile];
  'simulate-receive': [];
}>();

const assets = computed(() => getThemeAssets(props.theme));

function iconForCategory(category: FileCategory): string {
  switch (category) {
    case 'pdf':
      return assets.value.filePdf;
    case 'archive':
      return assets.value.fileArchive;
    default:
      return assets.value.fileImage;
  }
}
</script>

<template>
  <aside class="qs-sidebar">
    <div class="qs-received-section">
      <div class="qs-received-header">
        <span class="qs-received-header__label">FILE RICEVUTI</span>
        <span class="qs-received-header__count">{{ files.length }}</span>
      </div>

      <div class="qs-received-list">
        <div v-if="files.length === 0" class="qs-received-empty">
          Nessun file ricevuto
        </div>
        <template v-for="(file, index) in files" :key="file.id">
          <div v-if="index > 0" class="qs-received-divider" />
          <button
            type="button"
            class="qs-received-item"
            @click="emit('select-file', file)"
          >
            <span class="qs-received-item__icon" :class="{ 'has-preview': Boolean(file.previewUrl) }">
              <img
                v-if="file.previewUrl"
                :src="file.previewUrl"
                :alt="file.name"
                class="qs-received-item__thumb"
              />
              <img v-else :src="iconForCategory(file.category)" alt="" width="16" height="16" />
            </span>
            <span class="qs-received-item__meta">
              <span class="qs-received-item__name">{{ file.name }}</span>
              <span class="qs-received-item__sub">
                {{ file.size ? `${file.sender} · ${file.size}` : file.sender }}
              </span>
            </span>
          </button>
        </template>
      </div>

      <button
        v-if="showSimulateReceive"
        type="button"
        class="qs-simulate-btn"
        @click="emit('simulate-receive')"
      >
        Simula ricezione
      </button>
    </div>
  </aside>
</template>

<style scoped>
.qs-sidebar {
  width: 230px;
  flex-shrink: 0;
  background-color: var(--qs-bg-sidebar);
  border-right: 1px solid var(--qs-border);
  padding: 36px 22px 24px;
}

.qs-received-section {
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.qs-received-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  height: 20px;
  padding: 0 1px;
}

.qs-received-header__label {
  font-size: 10px;
  font-weight: 700;
  line-height: 14px;
  letter-spacing: 1.25px;
  color: var(--qs-text-secondary);
}

.qs-received-header__count {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-width: 22px;
  height: 20px;
  padding: 0 6px;
  border-radius: 10px;
  background-color: var(--qs-bg-control);
  font-size: 10px;
  font-weight: 600;
  line-height: 14px;
  color: var(--qs-text-primary);
}

.qs-received-list {
  display: flex;
  flex-direction: column;
  background-color: var(--qs-bg-surface-elevated);
  border: 1px solid var(--qs-border);
  border-radius: var(--qs-radius-list);
  overflow: hidden;
}

.qs-received-item {
  display: flex;
  align-items: center;
  gap: 8px;
  height: 56px;
  padding: 0 9px;
  border: 0;
  background: transparent;
  cursor: pointer;
  text-align: left;
  transition: background-color 0.15s ease;
}

.qs-received-item:hover {
  background-color: var(--qs-bg-surface);
}

.qs-received-item__icon {
  display: flex;
  align-items: center;
  justify-content: center;
  width: 34px;
  height: 34px;
  flex-shrink: 0;
  border-radius: 7px;
  background-color: var(--qs-bg-icon-badge);
  overflow: hidden;
}

.qs-received-item__icon.has-preview {
  border: 1px solid var(--qs-border);
  background-color: var(--qs-bg-surface);
}

.qs-received-item__thumb {
  width: 100%;
  height: 100%;
  object-fit: cover;
  object-position: top center;
  display: block;
}

.qs-received-item__meta {
  display: flex;
  flex-direction: column;
  min-width: 0;
}

.qs-received-item__name {
  font-size: 12px;
  font-weight: 600;
  line-height: 16px;
  color: var(--qs-text-primary);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.qs-received-item__sub {
  font-size: 10px;
  font-weight: 400;
  line-height: 14px;
  color: var(--qs-text-secondary);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.qs-received-divider {
  height: 1px;
  margin: 0 11px;
  background-color: var(--qs-border);
}

.qs-received-empty {
  padding: 20px 12px;
  text-align: center;
  font-size: 11px;
  line-height: 15px;
  color: var(--qs-text-secondary);
}

.qs-simulate-btn {
  align-self: flex-start;
  margin-top: 6px;
  padding: 7px 10px;
  border: 1px solid var(--qs-border-ghost);
  border-radius: 7px;
  background: transparent;
  font-size: 11px;
  font-weight: 500;
  line-height: 14px;
  color: var(--qs-text-ghost);
  cursor: pointer;
  transition: border-color 0.15s ease, color 0.15s ease;
}

.qs-simulate-btn:hover {
  border-color: var(--qs-border-strong);
  color: var(--qs-text-primary);
}
</style>
