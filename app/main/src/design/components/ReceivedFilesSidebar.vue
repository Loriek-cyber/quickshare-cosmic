<script setup lang="ts">
import { computed } from 'vue';
import { useI18nStore } from '../../vue_lib/stores/useI18nStore';
import CircularProgress from './CircularProgress.vue';
import FileTypeIcon from './FileTypeIcon.vue';
import type { IncomingTransfer, ReceivedFile, ResolvedTheme } from '../types/design';

const props = withDefaults(
  defineProps<{
    files: ReceivedFile[];
    incoming?: IncomingTransfer[];
    theme?: ResolvedTheme;
    showSimulateReceive?: boolean;
  }>(),
  {
    incoming: () => [],
    theme: 'light',
    showSimulateReceive: false,
  },
);

const emit = defineEmits<{
  'select-file': [file: ReceivedFile];
  'clear-files': [];
  'accept-transfer': [id: string];
  'trust-and-accept': [payload: { id: string; sender: string }];
  'reject-transfer': [id: string];
  'cancel-transfer': [id: string];
  'dismiss-transfer': [id: string];
  'simulate-receive': [];
}>();

const i18n = useI18nStore();
const hasAnything = computed(() => props.incoming.length > 0 || props.files.length > 0);

function statusSubtitle(item: IncomingTransfer): string {
  switch (item.state) {
    case 'Cancelled':
      return i18n.t('sidebar.status_cancelled');
    case 'Rejected':
      return i18n.t('sidebar.status_rejected');
    case 'Disconnected':
      return i18n.t('sidebar.status_disconnected');
    default:
      return item.sender;
  }
}
</script>

<template>
  <aside class="qs-sidebar">
    <div class="qs-received-section">
      <div class="qs-received-header">
        <span class="qs-received-header__label">{{ i18n.t('sidebar.received_heading') }}</span>
        <button
          v-if="files.length > 0"
          type="button"
          class="qs-received-clear"
          @click="emit('clear-files')"
        >
          {{ i18n.t('sidebar.clear') }}
        </button>
      </div>

      <div class="qs-received-list">
        <div v-if="!hasAnything" class="qs-received-empty">
          {{ i18n.t('sidebar.empty') }}
        </div>

        <!-- Active / Pending Inbound Transfers -->
        <template v-for="(item, idx) in incoming" :key="item.id">
          <div v-if="idx > 0" class="qs-received-divider" />

          <!-- Waiting for user consent (non-preferred / untrusted device) -->
          <div v-if="item.state === 'WaitingForUserConsent'" class="qs-incoming-consent">
            <div class="qs-incoming-consent__top">
              <span class="qs-incoming-badge" aria-hidden="true">
                <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round">
                  <path d="M12 3v12" />
                  <path d="m7 10 5 5 5-5" />
                  <path d="M5 20h14" />
                </svg>
              </span>
              <div class="qs-received-item__meta">
                <span class="qs-received-item__name" :title="item.fileName">{{ item.fileName }}</span>
                <span class="qs-received-item__sub" :title="item.sender">{{ i18n.t('sidebar.from_sender', { sender: item.sender }) }}</span>
              </div>
            </div>

            <div class="qs-incoming-actions">
              <button
                type="button"
                class="qs-inc-btn qs-inc-btn--accept"
                :title="i18n.t('sidebar.accept')"
                :aria-label="i18n.t('sidebar.accept_aria')"
                @click="emit('accept-transfer', item.id)"
              >
                <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round">
                  <path d="M20 6 9 17l-5-5" />
                </svg>
                <span>{{ i18n.t('sidebar.accept') }}</span>
              </button>

              <button
                v-if="!item.isTrusted"
                type="button"
                class="qs-inc-btn qs-inc-btn--star"
                :title="i18n.t('sidebar.trust_and_accept')"
                :aria-label="i18n.t('sidebar.trust_and_accept')"
                @click="emit('trust-and-accept', { id: item.id, sender: item.sender })"
              >
                <svg width="13" height="13" viewBox="0 0 24 24" fill="currentColor" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round">
                  <polygon points="12 2 15.09 8.26 22 9.27 17 14.14 18.18 21.02 12 17.77 5.82 21.02 7 14.14 2 9.27 8.91 8.26 12 2" />
                </svg>
              </button>

              <button
                type="button"
                class="qs-inc-btn qs-inc-btn--reject"
                :title="i18n.t('sidebar.reject')"
                :aria-label="i18n.t('sidebar.reject_aria')"
                @click="emit('reject-transfer', item.id)"
              >
                <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round">
                  <path d="M18 6 6 18" />
                  <path d="m6 6 12 12" />
                </svg>
              </button>
            </div>
          </div>

          <!-- Actively Receiving Files: circular progress bar on the file side -->
          <div v-else-if="item.state === 'ReceivingFiles'" class="qs-incoming-receiving">
            <CircularProgress
              :value="item.progress"
              :indeterminate="Boolean(item.indeterminate)"
              :size="34"
              :thickness="3.5"
              :show-label="false"
              :aria-label="`${item.fileName}: ${item.progress}%`"
            >
              <span class="qs-mini-pct">
                {{ item.indeterminate ? '…' : `${item.progress}` }}
              </span>
            </CircularProgress>

            <div class="qs-received-item__meta">
              <span class="qs-received-item__name" :title="item.fileName">{{ item.fileName }}</span>
              <span class="qs-received-item__sub">
                {{ item.indeterminate ? i18n.t('sidebar.receiving_ellipsis', { sender: item.sender }) : `${item.sender} · ${item.progress}%` }}
              </span>
            </div>

            <button
              type="button"
              class="qs-inc-icon-btn"
              :title="i18n.t('sidebar.cancel_receive')"
              :aria-label="i18n.t('sidebar.cancel_receive')"
              @click="emit('cancel-transfer', item.id)"
            >
              <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round">
                <path d="M18 6 6 18" />
                <path d="m6 6 12 12" />
              </svg>
            </button>
          </div>

          <!-- Cancelled / Rejected / Disconnected -->
          <div v-else class="qs-incoming-status">
            <div class="qs-received-item__meta">
              <span class="qs-received-item__name">{{ item.sender }}</span>
              <span class="qs-received-item__sub">{{ statusSubtitle(item) }}</span>
            </div>
            <button
              type="button"
              class="qs-inc-icon-btn"
              :title="i18n.t('sidebar.dismiss')"
              :aria-label="i18n.t('sidebar.dismiss')"
              @click="emit('dismiss-transfer', item.id)"
            >
              <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round">
                <path d="M18 6 6 18" />
                <path d="m6 6 12 12" />
              </svg>
            </button>
          </div>
        </template>

        <div v-if="incoming.length > 0 && files.length > 0" class="qs-received-divider" />

        <!-- Completed Received Files -->
        <template v-for="(file, index) in files" :key="file.id">
          <div v-if="index > 0" class="qs-received-divider" />
          <button
            type="button"
            class="qs-received-item"
            :class="{ 'is-just-finished': Boolean(file.justFinished) }"
            @click="emit('select-file', file)"
          >
            <span class="qs-received-item__icon" :class="{ 'has-preview': Boolean(file.previewUrl) }">
              <img
                v-if="file.previewUrl"
                :src="file.previewUrl"
                :alt="file.name"
                class="qs-received-item__thumb"
              />
              <slot v-else name="file-icon" :file="file">
                <FileTypeIcon :file-name="file.name" :category="file.category" :size="18" />
              </slot>
              <span v-if="file.justFinished" class="qs-finish-badge" aria-hidden="true">
                <svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="3.2" stroke-linecap="round" stroke-linejoin="round">
                  <path d="M20 6 9 17l-5-5" />
                </svg>
              </span>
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
  width: 244px;
  flex-shrink: 0;
  background-color: var(--qs-bg-sidebar);
  border-right: 1px solid var(--qs-border);
  padding: 28px 18px 20px;
  overflow-y: auto;
}

.qs-received-section {
  display: flex;
  flex-direction: column;
  gap: 10px;
}

.qs-received-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  min-height: 22px;
  padding: 0 2px;
}

.qs-received-header__label {
  font-size: 10px;
  font-weight: 700;
  line-height: 14px;
  letter-spacing: 1.25px;
  color: var(--qs-text-secondary);
}

.qs-received-clear {
  border: 0;
  background: transparent;
  padding: 2px 6px;
  border-radius: 6px;
  font-size: 11px;
  font-weight: 600;
  line-height: 14px;
  color: var(--qs-text-secondary);
  cursor: pointer;
  transition: background-color 0.15s ease, color 0.15s ease;
}

.qs-received-clear:hover {
  background-color: var(--qs-bg-control);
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

/* Incoming consent item */
.qs-incoming-consent {
  display: flex;
  flex-direction: column;
  gap: 9px;
  padding: 10px 10px 10px;
  background-color: var(--qs-bg-surface);
}

.qs-incoming-consent__top {
  display: flex;
  align-items: center;
  gap: 8px;
}

.qs-incoming-badge {
  display: flex;
  align-items: center;
  justify-content: center;
  width: 32px;
  height: 32px;
  flex-shrink: 0;
  border-radius: 8px;
  background-color: var(--qs-bg-icon-badge);
  color: var(--qs-text-primary);
}

.qs-incoming-actions {
  display: flex;
  align-items: center;
  gap: 6px;
}

.qs-inc-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 5px;
  height: 28px;
  border-radius: 7px;
  border: 1px solid var(--qs-border);
  font-size: 11px;
  font-weight: 600;
  cursor: pointer;
  transition: background-color 0.15s ease, border-color 0.15s ease, color 0.15s ease;
}

.qs-inc-btn--accept {
  flex: 1;
  padding: 0 8px;
  border-color: transparent;
  background-color: var(--qs-btn-primary-bg);
  color: var(--qs-btn-primary-text);
}

.qs-inc-btn--accept:hover {
  background-color: var(--qs-btn-primary-hover);
}

.qs-inc-btn--star {
  width: 28px;
  padding: 0;
  background-color: var(--qs-bg-surface-elevated);
  color: #eab308;
}

.qs-inc-btn--star:hover {
  border-color: #eab308;
}

.qs-inc-btn--reject {
  width: 28px;
  padding: 0;
  background-color: var(--qs-bg-surface-elevated);
  color: var(--qs-text-secondary);
}

.qs-inc-btn--reject:hover {
  border-color: #ef4444;
  color: #ef4444;
}

/* Actively receiving item */
.qs-incoming-receiving {
  display: flex;
  align-items: center;
  gap: 9px;
  min-height: 56px;
  padding: 8px 9px;
}

.qs-mini-pct {
  font-size: 9px;
  font-weight: 700;
  font-variant-numeric: tabular-nums;
  color: var(--qs-text-primary);
}

/* Cancelled / Rejected / Disconnected */
.qs-incoming-status {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  min-height: 46px;
  padding: 6px 9px;
}

.qs-inc-icon-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 24px;
  height: 24px;
  flex-shrink: 0;
  border-radius: 6px;
  border: 1px solid transparent;
  background: transparent;
  color: var(--qs-text-secondary);
  cursor: pointer;
  transition: background-color 0.15s ease, color 0.15s ease;
}

.qs-inc-icon-btn:hover {
  background-color: var(--qs-bg-control);
  color: var(--qs-text-primary);
}

/* Completed item */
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

@media (prefers-reduced-motion: no-preference) {
  .qs-received-item.is-just-finished {
    animation: qs-file-finish-pop 0.55s cubic-bezier(0.22, 1, 0.36, 1);
  }
}

.qs-received-item__icon {
  position: relative;
  display: flex;
  align-items: center;
  justify-content: center;
  width: 34px;
  height: 34px;
  flex-shrink: 0;
  border-radius: 7px;
  background-color: var(--qs-bg-icon-badge);
  overflow: visible;
}

.qs-received-item__icon.has-preview {
  border: 1px solid var(--qs-border);
  background-color: var(--qs-bg-surface);
}

.qs-received-item__thumb {
  width: 100%;
  height: 100%;
  border-radius: 6px;
  object-fit: cover;
  object-position: top center;
  display: block;
}

.qs-finish-badge {
  position: absolute;
  right: -4px;
  bottom: -4px;
  width: 16px;
  height: 16px;
  border-radius: 50%;
  background-color: #16a34a;
  color: #ffffff;
  display: flex;
  align-items: center;
  justify-content: center;
  box-shadow: 0 1px 4px rgba(0, 0, 0, 0.25);
}

@media (prefers-reduced-motion: no-preference) {
  .qs-finish-badge {
    animation: qs-badge-pop 0.45s cubic-bezier(0.34, 1.56, 0.64, 1);
  }
}

.qs-received-item__meta {
  flex: 1;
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

@keyframes qs-file-finish-pop {
  0% {
    opacity: 0.35;
    transform: translateY(-6px) scale(0.97);
  }
  65% {
    opacity: 1;
    transform: translateY(1px) scale(1.01);
  }
  100% {
    opacity: 1;
    transform: translateY(0) scale(1);
  }
}

@keyframes qs-badge-pop {
  0% {
    opacity: 0;
    transform: scale(0.3);
  }
  100% {
    opacity: 1;
    transform: scale(1);
  }
}
</style>
