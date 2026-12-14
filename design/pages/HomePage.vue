<script setup lang="ts">
import { computed } from 'vue';
import DeviceList from '../components/DeviceList.vue';
import DropZoneCard from '../components/DropZoneCard.vue';
import FileQueueCard from '../components/FileQueueCard.vue';
import ReceivedFilesSidebar from '../components/ReceivedFilesSidebar.vue';
import SingleFileCard from '../components/SingleFileCard.vue';
import TransferProgressCard from '../components/TransferProgressCard.vue';
import TransferSuccessCard from '../components/TransferSuccessCard.vue';
import WindowBar from '../components/WindowBar.vue';
import {
  DEFAULT_DISCOVERED_DEVICES,
  DEFAULT_QUEUED_FILES,
  DEFAULT_RECEIVED_FILES,
  type DiscoveredDevice,
  type HomeStage,
  type QueuedFile,
  type ReceivedFile,
  type ReceiveNotification,
  type ResolvedTheme,
  type VisibilityMode,
} from '../types/design';

const props = withDefaults(
  defineProps<{
    theme?: ResolvedTheme;
    stage?: HomeStage;
    deviceName?: string;
    visibility?: VisibilityMode;
    receivedFiles?: ReceivedFile[];
    queuedFiles?: QueuedFile[];
    discoveredDevices?: DiscoveredDevice[];
    targetDeviceName?: string;
    transferProgress?: number;
    receiveNotification?: ReceiveNotification | null;
    showSimulateReceive?: boolean;
  }>(),
  {
    theme: 'light',
    stage: 'idle',
    deviceName: 'MacBook di Alex',
    visibility: 'everyone',
    receivedFiles: () => DEFAULT_RECEIVED_FILES,
    queuedFiles: () => DEFAULT_QUEUED_FILES,
    discoveredDevices: () => DEFAULT_DISCOVERED_DEVICES,
    targetDeviceName: 'Pixel di Alex',
    transferProgress: 65,
    receiveNotification: null,
    showSimulateReceive: false,
  },
);

const emit = defineEmits<{
  'update:visibility': [value: VisibilityMode];
  'open-settings': [];
  'open-rename': [];
  'select-files': [];
  'add-files': [];
  'remove-single-file': [];
  'keep-only-first': [];
  'select-device': [device: DiscoveredDevice];
  'back-home': [];
  'simulate-receive': [];
  'dismiss-notification': [];
  'select-received-file': [file: ReceivedFile];
}>();

const showRenameHint = computed(() => props.stage !== 'idle');

const headerCopy = computed(() => {
  switch (props.stage) {
    case 'single-file':
      return {
        title: 'Invia file',
        subtitle: 'Seleziona un dispositivo per inviare il file.',
      };
    case 'queue':
      return {
        title: 'Invia file',
        subtitle: 'Seleziona un dispositivo per inviare i file in coda.',
      };
    case 'sending':
      return {
        title: 'Trasferimento file',
        subtitle: 'Mantieni vicini i dispositivi fino al termine.',
      };
    case 'success':
      return {
        title: 'Invio completato',
        subtitle: 'Il trasferimento si è concluso senza errori.',
      };
    default:
      return null;
  }
});

const totalQueuedSizeLabel = computed(() => {
  const total = props.queuedFiles.reduce((sum, file) => sum + file.sizeMb, 0);
  return `${total.toFixed(1).replace('.', ',')} MB`;
});

const showDevices = computed(
  () => props.stage === 'idle' || props.stage === 'single-file' || props.stage === 'queue',
);
</script>

<template>
  <div class="qs-window-shell qs-home-window" :data-theme="theme">
    <WindowBar
      mode="home"
      :theme="theme"
      :device-name="deviceName"
      :show-rename-hint="showRenameHint"
      :visibility="visibility"
      :receive-notification="receiveNotification"
      @update:visibility="emit('update:visibility', $event)"
      @open-settings="emit('open-settings')"
      @open-rename="emit('open-rename')"
      @dismiss-notification="emit('dismiss-notification')"
    />

    <div class="qs-home-body">
      <ReceivedFilesSidebar
        :files="receivedFiles"
        :theme="theme"
        :show-simulate-receive="showSimulateReceive || stage === 'single-file'"
        @select-file="emit('select-received-file', $event)"
        @simulate-receive="emit('simulate-receive')"
      />

      <main class="qs-home-main" :class="{ 'is-idle': stage === 'idle' }">
        <header v-if="headerCopy" class="qs-home-header">
          <h1 class="qs-home-header__title">{{ headerCopy.title }}</h1>
          <p class="qs-home-header__subtitle">{{ headerCopy.subtitle }}</p>
        </header>

        <DropZoneCard
          v-if="stage === 'idle'"
          :theme="theme"
          @select-files="emit('select-files')"
          @drop-files="emit('select-files')"
        />

        <SingleFileCard
          v-else-if="stage === 'single-file' && queuedFiles[0]"
          :file="queuedFiles[0]"
          :theme="theme"
          @remove-file="emit('remove-single-file')"
          @add-file="emit('add-files')"
        />

        <FileQueueCard
          v-else-if="stage === 'queue'"
          :files="queuedFiles"
          :theme="theme"
          :is-demo-queue-full="queuedFiles.length >= 3"
          @keep-only-first="emit('keep-only-first')"
          @add-more="emit('add-files')"
        />

        <TransferProgressCard
          v-else-if="stage === 'sending'"
          :device-name="targetDeviceName"
          :file-count="queuedFiles.length || 3"
          :total-size-label="totalQueuedSizeLabel"
          :progress="transferProgress"
          :theme="theme"
        />

        <TransferSuccessCard
          v-else-if="stage === 'success'"
          :device-name="targetDeviceName"
          :file-count="queuedFiles.length || 3"
          :total-size-label="totalQueuedSizeLabel"
          :theme="theme"
          @back-home="emit('back-home')"
        />

        <DeviceList
          v-if="showDevices"
          :devices="discoveredDevices"
          :theme="theme"
          class="qs-home-devices"
          :class="{ 'qs-home-devices--idle': stage === 'idle' }"
          @select-device="emit('select-device', $event)"
        />
      </main>
    </div>

    <slot name="overlay" />
  </div>
</template>

<style scoped>
.qs-home-window {
  position: relative;
  display: flex;
  flex-direction: column;
  width: 1000px;
  min-height: 680px;
  max-width: 100%;
}

.qs-home-body {
  display: flex;
  flex: 1;
  min-height: 616px;
}

.qs-home-main {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  padding: 23px 32px 32px;
}

.qs-home-main.is-idle {
  padding-top: 65px;
}

.qs-home-header {
  margin-bottom: 12px;
}

.qs-home-header__title {
  margin: 0;
  font-size: 27px;
  font-weight: 600;
  line-height: 37px;
  letter-spacing: -0.6px;
  color: var(--qs-text-primary);
}

.qs-home-header__subtitle {
  margin: 2px 0 0;
  font-size: 13px;
  font-weight: 400;
  line-height: 18px;
  color: var(--qs-text-secondary);
}

.qs-home-devices {
  margin-top: 24px;
}

.qs-home-devices--idle {
  margin-top: 90px;
}
</style>
