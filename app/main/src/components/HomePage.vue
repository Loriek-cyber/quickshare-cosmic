<template>
	<div class="qs-app-shell" :data-theme="resolvedTheme" :style="themeCssVars">
		<ToastNotification />

		<SettingsModal
			:vm="vm"
			:resolved-theme="resolvedTheme"
			:theme-preference="themePreference"
			:device-name="displayDeviceName"
			:trusted-devices="trustedDevices"
			:uri-behavior="uriBehavior"
			:auto-copy-text="autoCopyText"
			:auto-copy-files="autoCopyFiles"
			:auto-copy-max-mb="autoCopyMaxMb"
			:auto-clear-minutes="autoClearMinutes"
			@close="settingsOpen = false"
			@open-rename="renameModalOpen = true"
			@set-theme-preference="setThemePreference"
			@set-xml-theme="setXmlTheme"
			@set-language="setLanguage"
			@add-trusted-device="addTrustedDevice"
			@remove-trusted-device="removeTrustedDevice"
			@set-uri-behavior="setUriBehavior"
			@set-auto-copy-text="setAutoCopyText"
			@set-auto-copy-files="setAutoCopyFiles"
			@set-auto-copy-max-mb="setAutoCopyMaxMb"
			@set-auto-clear-minutes="setAutoClearMinutes" />

		<WindowBar
			mode="home"
			:theme="resolvedTheme"
			:device-name="displayDeviceName"
			:show-rename-hint="homeStage !== 'idle'"
			:visibility="uiVisibility"
			:receive-notification="receiveNotification"
			@mousedown="startWindowDrag"
			@update:visibility="onUiVisibilityChange"
			@open-settings="settingsOpen = true"
			@open-rename="renameModalOpen = true"
			@dismiss-notification="dismissReceiveNotification"
			@close="closeWindow"
			@minimize="minimizeWindow"
			@maximize="maximizeWindow" />

		<div class="qs-home-body">
			<ReceivedFilesSidebar
				:files="receivedSidebarFiles"
				:incoming="incomingSidebarTransfers"
				:theme="resolvedTheme"
				@select-file="onSelectReceivedFile"
				@clear-files="clearReceivedHistory"
				@accept-transfer="sendCmd(vm, $event, 'AcceptTransfer')"
				@trust-and-accept="trustAndAccept($event.id, $event.sender)"
				@reject-transfer="sendCmd(vm, $event, 'RejectTransfer')"
				@cancel-transfer="sendCmd(vm, $event, 'CancelTransfer')"
				@dismiss-transfer="removeRequest(vm, $event)" />

			<main class="qs-home-main" :class="{ 'is-idle': homeStage === 'idle' }">

				<header v-if="headerCopy" class="qs-home-header">
					<h1 class="qs-home-header__title">{{ headerCopy.title }}</h1>
					<p class="qs-home-header__subtitle">{{ headerCopy.subtitle }}</p>
				</header>

				<!-- Stage 1: Idle DropZone -->
				<DropZoneCard
					v-if="homeStage === 'idle'"
					:theme="resolvedTheme"
					@select-files="openFilePicker(false)"
					@drop-files="openFilePicker(false)" />

				<!-- Stage 2: Single File Queued -->
				<SingleFileCard
					v-else-if="homeStage === 'single-file' && queuedFileModels[0]"
					:file="queuedFileModels[0]"
					:theme="resolvedTheme"
					@remove-file="clearSending(vm)"
					@add-file="openFilePicker(true)" />

				<!-- Stage 3: Multiple Files Queued -->
				<FileQueueCard
					v-else-if="homeStage === 'queue'"
					:files="queuedFileModels"
					:theme="resolvedTheme"
					:is-demo-queue-full="false"
					:clear-label="i18n.t('queue.clear')"
					@keep-only-first="clearSending(vm)"
					@add-more="openFilePicker(true)" />

				<!-- Stage 4: Active Outbound Transfer -->
				<TransferProgressCard
					v-else-if="homeStage === 'sending' && activeOutboundRequest"
					:device-name="activeOutboundRequest.name"
					:file-count="activeOutboundRequest.files?.length || 1"
					:total-size-label="outboundSizeLabel(activeOutboundRequest)"
					:progress="outboundProgressPct(activeOutboundRequest)"
					:theme="resolvedTheme">
					<template #actions>
						<button
							type="button"
							class="qs-action-btn"
							@click="sendCmd(vm, activeOutboundRequest.id, 'CancelTransfer')">
							{{ i18n.t('home.cancel_transfer') }}
						</button>
					</template>
				</TransferProgressCard>

				<!-- Stage 5: Completed Outbound Transfer -->
				<TransferSuccessCard
					v-else-if="homeStage === 'success' && completedOutboundRequest"
					:device-name="completedOutboundRequest.name"
					:file-count="completedOutboundRequest.files?.length || 1"
					:total-size-label="outboundSizeLabel(completedOutboundRequest)"
					:theme="resolvedTheme"
					@back-home="finishOutboundSuccess" />

				<!-- Discovered Devices -->
				<DeviceList
					v-if="showDeviceSection && discoveredDeviceModels.length > 0"
					:devices="discoveredDeviceModels"
					:theme="resolvedTheme"
					:heading="i18n.t('home.devices_heading')"
					class="qs-home-devices"
					:class="{ 'qs-home-devices--idle': homeStage === 'idle' }"
					@select-device="onSelectDevice" />

				<div
					v-else-if="showDeviceSection && discoveryRunning"
					class="qs-discovery-hint"
					:class="{ 'qs-home-devices--idle': homeStage === 'idle' }">
					<span class="qs-discovery-hint__label">{{ i18n.t('home.devices_heading') }}</span>
					<div class="qs-discovery-hint__card">
						{{ i18n.t('home.searching_devices') }}
					</div>
				</div>
			</main>
		</div>

		<RenameDeviceModal
			v-if="renameModalOpen"
			:model-value="displayDeviceName"
			:theme="resolvedTheme"
			@save="saveCustomDeviceName"
			@cancel="renameModalOpen = false" />
	</div>
</template>

<script lang="ts">
import { ref, nextTick } from 'vue';
import { UnlistenFn, listen } from '@tauri-apps/api/event';
import { invoke } from '@tauri-apps/api/core';
import { getVersion } from '@tauri-apps/api/app';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { getStore } from '@tauri-apps/plugin-store';
import { isPermissionGranted, requestPermission } from '@tauri-apps/plugin-notification';
import { disable, enable } from '@tauri-apps/plugin-autostart';
import { open as tauriDialog } from '@tauri-apps/plugin-dialog';
import { open } from '@tauri-apps/plugin-shell';
import { writeText } from '@tauri-apps/plugin-clipboard-manager';

import { ChannelMessage } from '@martichou/core_lib/bindings/ChannelMessage';
import { EndpointInfo } from '@martichou/core_lib/bindings/EndpointInfo';
import { OutboundPayload } from '@martichou/core_lib/bindings/OutboundPayload';
import { Visibility } from '@martichou/core_lib/bindings/Visibility';

import DeviceList from '@design/components/DeviceList.vue';
import DropZoneCard from '@design/components/DropZoneCard.vue';
import FileQueueCard from '@design/components/FileQueueCard.vue';
import ReceivedFilesSidebar from '@design/components/ReceivedFilesSidebar.vue';
import RenameDeviceModal from '@design/components/RenameDeviceModal.vue';
import SingleFileCard from '@design/components/SingleFileCard.vue';
import TransferProgressCard from '@design/components/TransferProgressCard.vue';
import TransferSuccessCard from '@design/components/TransferSuccessCard.vue';
import WindowBar from '@design/components/WindowBar.vue';
import type {
	DiscoveredDevice,
	FileCategory,
	HomeStage,
	IncomingTransfer,
	QueuedFile,
	ReceivedFile,
	ReceiveNotification,
	ResolvedTheme,
	ThemePreference,
	VisibilityMode,
} from '@design/types/design';

import {
	ToastNotification,
	ToDelete,
	stateToDisplay,
	autostartKey,
	DisplayedItem,
	useToastStore,
	useI18nStore,
	useThemeStore,
	opt,
	ToastType,
	utils,
} from '../vue_lib';
import SettingsModal from '../composables/SettingsModal.vue';

const THEME_PREF_KEY = 'ui_theme_preference';
const XML_THEME_KEY = 'ui_xml_theme';
const LANGUAGE_KEY = 'ui_language';
const DEVICE_DISPLAY_NAME_KEY = 'device_display_name';
const TRUSTED_KEY = 'trusted_devices';
const URI_BEHAVIOR_KEY = 'uri_behavior';
const AUTO_COPY_TEXT_KEY = 'auto_copy_text';
const AUTO_COPY_FILES_KEY = 'auto_copy_files';
const AUTO_COPY_MAX_MB_KEY = 'auto_copy_max_mb';
const AUTO_CLEAR_MINUTES_KEY = 'auto_clear_minutes';

interface ReceivedHistoryEntry extends ReceivedFile {
	destination?: string;
	filePath?: string;
	textPayload?: string;
	textType?: string;
}

function classifyFile(fileName: string): FileCategory {
	const ext = fileName.split('.').pop()?.toLowerCase() ?? '';
	if (['jpg', 'jpeg', 'png', 'gif', 'webp', 'heic', 'svg', 'bmp', 'avif'].includes(ext)) return 'image';
	if (ext === 'pdf') return 'pdf';
	if (['zip', 'tar', 'gz', '7z', 'rar', 'xz', 'zst'].includes(ext)) return 'archive';
	if (['mov', 'mp4', 'mkv', 'webm', 'avi', 'm4v'].includes(ext)) return 'video';
	if (['mp3', 'wav', 'flac', 'ogg', 'aac', 'm4a', 'opus'].includes(ext)) return 'audio';
	if (['doc', 'docx', 'txt', 'md', 'rtf', 'odt', 'csv', 'xls', 'xlsx', 'ppt', 'pptx'].includes(ext)) return 'document';
	if (['js', 'ts', 'py', 'rs', 'vue', 'html', 'css', 'json', 'sh', 'c', 'cpp', 'go', 'java'].includes(ext)) return 'code';
	return 'other';
}

function describeExtension(ext: string, t: (k: string, p?: Record<string, string | number>) => string): string {
	switch (ext) {
		case 'PDF':
			return t('file.pdf');
		case 'JPG':
		case 'JPEG':
		case 'PNG':
		case 'WEBP':
		case 'GIF':
		case 'HEIC':
			return t('file.image');
		case 'MOV':
		case 'MP4':
		case 'MKV':
		case 'WEBM':
		case 'AVI':
			return t('file.video');
		case 'MP3':
		case 'WAV':
		case 'FLAC':
		case 'OGG':
		case 'AAC':
		case 'M4A':
			return t('file.audio');
		case 'ZIP':
		case 'TAR':
		case '7Z':
		case 'RAR':
		case 'GZ':
			return t('file.archive');
		default:
			return ext ? t('file.generic_ext', { ext }) : t('file.generic');
	}
}

function formatBytes(bytes: number): string {
	if (!Number.isFinite(bytes) || bytes <= 0) return '';
	if (bytes < 1024) return `${bytes} B`;
	if (bytes < 1024 * 1024) return `${Math.round(bytes / 1024)} KB`;
	return `${(bytes / (1024 * 1024)).toFixed(1).replace('.', ',')} MB`;
}

export default {
	name: 'HomePage',

	components: {
		ToastNotification,
		SettingsModal,
		WindowBar,
		ReceivedFilesSidebar,
		DropZoneCard,
		SingleFileCard,
		FileQueueCard,
		TransferProgressCard,
		TransferSuccessCard,
		DeviceList,
		RenameDeviceModal,
	},

	async setup() {
		const store = (await getStore('.settings.json'))!;
		const toastStore = useToastStore();
		const i18n = useI18nStore();
		const themeStore = useThemeStore();
		const dialogOpen = tauriDialog;

		return {
			stateToDisplay,
			store,
			toastStore,
			i18n,
			themeStore,
			invoke,
			getVersion,
			enable,
			disable,
			dialogOpen,
			...utils,
		};
	},

	data() {
		return {
			isAppInForeground: false,
			discoveryRunning: ref(false),
			isDragHovering: ref(false),

			requests: ref<ChannelMessage[]>([]),
			endpointsInfo: ref<EndpointInfo[]>([]),
			toDelete: ref<ToDelete[]>([]),
			outboundPayload: ref<OutboundPayload | undefined>(),

			// eslint-disable-next-line no-undef
			cleanupInterval: opt<NodeJS.Timeout>(),
			// eslint-disable-next-line no-undef
			receiveToastTimer: opt<NodeJS.Timeout>(),
			// eslint-disable-next-line no-undef
			outboundSuccessTimer: opt<NodeJS.Timeout>(),
			unlisten: Array<UnlistenFn>(),
			handledFinished: new Set<string>(),
			autoAcceptedIds: new Set<string>(),
			finishedAt: new Map<string, number>(),

			version: opt<string>(),
			autostart: ref<boolean>(true),
			realclose: ref<boolean>(false),
			startminimized: ref<boolean>(false),
			visibility: ref<Visibility>('Visible'),
			downloadPath: ref<string | undefined>(),
			hostname: ref<string>(),
			customDeviceName: ref<string>(''),
			settingsOpen: ref<boolean>(false),
			renameModalOpen: ref<boolean>(false),
			new_version: opt<string>(),

			// Design theme, received history & toast
			themePreference: ref<ThemePreference>('system'),
			systemPrefersDark: ref<boolean>(
				typeof window !== 'undefined' && window.matchMedia('(prefers-color-scheme: dark)').matches
			),
			receivedHistory: ref<ReceivedHistoryEntry[]>([]),
			receiveNotification: ref<ReceiveNotification | null>(null),
			filePreviews: ref<Record<string, string>>({}),

			// Preferences
			trustedDevices: ref<string[]>([]),
			uriBehavior: ref<'ask' | 'copy' | 'open'>('ask'),
			autoCopyText: ref<boolean>(true),
			autoCopyFiles: ref<boolean>(true),
			autoCopyMaxMb: ref<number>(10),
			autoClearMinutes: ref<number>(10),
		};
	},

	mounted: function () {
		nextTick(async () => {
			if (typeof window !== 'undefined') {
				const mq = window.matchMedia('(prefers-color-scheme: dark)');
				this.systemPrefersDark = mq.matches;
				mq.addEventListener?.('change', (ev) => {
					this.systemPrefersDark = ev.matches;
				});
			}

			this.hostname = await invoke('get_hostname');
			this.version = await getVersion();

			await Promise.all([this.i18n.loadLanguages(), this.themeStore.loadThemes()]);
			await this.loadUserPreferences();
			await this.getVisibility(this);

			if (!(await this.store.has(autostartKey))) {
				await this.setAutoStart(this, true);
			} else {
				await this.applyAutoStart(this);
			}

			await this.getRealclose(this);
			await this.getStartMinimized(this);
			await this.getDownloadPath(this);

			let permissionGranted = await isPermissionGranted();
			if (!permissionGranted) {
				const permission = await requestPermission();
				permissionGranted = permission === 'granted';
			}

			this.unlisten.push(
				await listen('rs2js_channelmessage', async (event) => {
					const cm = event.payload as ChannelMessage;
					const idx = this.requests.findIndex((el) => el.id === cm.id);

					if (cm.state === 'Disconnected') {
						this.toDelete.push({
							id: cm.id,
							triggered: new Date().getTime(),
						});
					}

					let merged: ChannelMessage;
					if (idx !== -1) {
						const prev = this.requests.at(idx)!;
						let nextMeta = cm.meta ?? prev.meta;
						if (
							cm.meta?.source?.device_type === 'Unknown' &&
							prev.meta?.source?.device_type &&
							prev.meta.source.device_type !== 'Unknown'
						) {
							nextMeta = {
								...cm.meta,
								source: {
									...cm.meta.source,
									device_type: prev.meta.source.device_type,
								},
							};
						}
						merged = {
							...cm,
							state: cm.state ?? prev.state,
							meta: nextMeta,
						};
						this.requests.splice(idx, 1, merged);
					} else {
						merged = cm;
						this.requests.push(merged);
					}

					// Auto-accept from Trusted Devices
					if (merged.state === 'WaitingForUserConsent' && !this.autoAcceptedIds.has(merged.id)) {
						const senderName = merged.meta?.source?.name ?? '';
						if (senderName && this.isTrusted(senderName)) {
							this.autoAcceptedIds.add(merged.id);
							await this.sendCmd(this, merged.id, 'AcceptTransfer');
							this.toastStore.addToast(this.i18n.t('toast.auto_accepted', { sender: senderName }), ToastType.Success);
						}
					}

					// Reset completion trackers if a new transfer starts for an existing id
					if (
						merged.state &&
						['SentUkeyClientInit', 'SentIntroduction', 'SendingFiles', 'WaitingForUserConsent', 'ReceivingFiles'].includes(merged.state)
					) {
						this.finishedAt.delete(merged.id);
						this.handledFinished.delete(merged.id);
						if (merged.state !== 'WaitingForUserConsent') {
							this.autoAcceptedIds.delete(merged.id);
						}
					}

					// Track completion time for auto-clear timer
					if (
						merged.state &&
						['Finished', 'Cancelled', 'Rejected', 'Disconnected'].includes(merged.state)
					) {
						this.autoAcceptedIds.delete(merged.id);
						if (!this.finishedAt.has(merged.id)) {
							this.finishedAt.set(merged.id, Date.now());
						}
					}

					// Auto-return to home briefly after outbound transfer finishes
					if (merged.state === 'Finished' && merged.rtype === 'Outbound') {
						if (this.outboundSuccessTimer) clearTimeout(this.outboundSuccessTimer);
						const finishedId = merged.id;
						this.outboundSuccessTimer = setTimeout(() => {
							this.outboundSuccessTimer = null;
							if (this.completedOutboundRequest?.id === finishedId) {
								this.finishOutboundSuccess();
							}
						}, 800);
					}

					// Automatic URI / text / file clipboard handling & sidebar history on inbound Finished
					if (merged.state === 'Finished' && merged.rtype !== 'Outbound' && !this.handledFinished.has(merged.id)) {
						this.handledFinished.add(merged.id);
						const sender = merged.meta?.source?.name ?? this.i18n.t('home.nearby_device');
						const textType = merged.meta?.text_type ?? undefined;
						const textPayload = merged.meta?.text_payload ?? undefined;
						const files = merged.meta?.files ?? undefined;
						const destination = merged.meta?.destination ?? undefined;
						const totalBytes = Number(merged.meta?.total_bytes ?? 0);

						const primaryName =
							files && files.length > 0
								? files[0].split('/').pop() ?? files[0]
								: textPayload
									? textPayload.slice(0, 36)
									: this.i18n.t('home.received_file_fallback');

						const category: FileCategory =
							files && files.length > 0 ? classifyFile(primaryName) : 'other';

						let resolvedFilePath: string | undefined;
						if (files && files.length > 0) {
							const firstFile = files[0];
							if (firstFile.startsWith('/')) {
								resolvedFilePath = firstFile;
							} else if (destination) {
								resolvedFilePath = destination.endsWith(`/${firstFile}`)
									? destination
									: `${destination.replace(/\/+$/, '')}/${firstFile}`;
							}
						}

						const entryId = `${merged.id}-${Date.now()}`;
						this.receivedHistory = [
							{
								id: entryId,
								name: primaryName,
								sender,
								size: formatBytes(totalBytes),
								category,
								destination,
								filePath: resolvedFilePath,
								textPayload,
								textType,
								justFinished: true,
							},
							...this.receivedHistory,
						].slice(0, 12);

						setTimeout(() => {
							const target = this.receivedHistory.find((entry) => entry.id === entryId);
							if (target) {
								target.justFinished = false;
							}
						}, 1800);

						if (resolvedFilePath) {
							void this.loadFilePreview(resolvedFilePath);
						}

						this.showReceiveToast({
							title: textType ? this.i18n.t('toast.text_received') : this.i18n.t('toast.file_received'),
							fileName: primaryName,
							sender,
							category,
						});

						if (textType && textPayload) {
							if (textType === 'Url') {
								if (this.uriBehavior === 'open') {
									await this.openUrl(textPayload);
									this.toastStore.addToast(this.i18n.t('toast.link_opened'), ToastType.Success);
								} else if (this.uriBehavior === 'copy') {
									await this.writeToClipboard(textPayload);
								}
							} else if (this.autoCopyText) {
								await this.writeToClipboard(textPayload);
							}
						} else if (this.autoCopyFiles && destination && files && files.length > 0) {
							try {
								const copied = await invoke<boolean>('copy_received_files', {
									destination,
									files,
									maxMb: this.autoCopyMaxMb,
								});
								if (copied) {
									this.toastStore.addToast(
										this.i18n.t('toast.file_copied', { maxMb: this.autoCopyMaxMb }),
										ToastType.Success
									);
								}
							} catch (e) {
								console.error('Error auto-copying file', e);
							}
						}
					}
				})
			);

			this.unlisten.push(
				await listen('rs2js_endpointinfo', (event) => {
					const ei = event.payload as EndpointInfo;
					const idx = this.endpointsInfo.findIndex((el) => el.id === ei.id);

					if (!ei.present) {
						if (idx !== -1) this.endpointsInfo.splice(idx, 1);
						return;
					}

					if (!this.discoveryRunning) {
						return;
					}

					const isBle = !ei.ip || !ei.port || ei.id.startsWith('ble://');
					const normName = (ei.name ?? '').trim().toLowerCase();

					if (isBle && normName) {
						const hasWifi = this.endpointsInfo.some(
							(el) =>
								Boolean(el.ip && el.port && !el.id.startsWith('ble://')) &&
								(el.name ?? '').trim().toLowerCase() === normName
						);
						if (hasWifi) return;
					} else if (!isBle && normName) {
						const bleIdx = this.endpointsInfo.findIndex(
							(el) =>
								(!el.ip || !el.port || el.id.startsWith('ble://')) &&
								(el.name ?? '').trim().toLowerCase() === normName
						);
						if (bleIdx !== -1 && bleIdx !== idx) {
							this.endpointsInfo.splice(bleIdx, 1);
						}
					}

					const curIdx = this.endpointsInfo.findIndex((el) => el.id === ei.id);
					if (curIdx !== -1) {
						this.endpointsInfo.splice(curIdx, 1, ei);
					} else {
						this.endpointsInfo.push(ei);
					}
				})
			);

			this.unlisten.push(
				await listen('visibility_updated', async () => {
					await this.getVisibility(this);
				})
			);

			this.unlisten.push(
				await listen('rs2js_share_files', async () => {
					await this.consumePendingShareFiles();
				})
			);

			await this.consumePendingShareFiles();

			this.unlisten.push(
				await getCurrentWindow().onDragDropEvent(async (event) => {
					if (event.payload.type === 'over') {
						this.isDragHovering = true;
					} else if (event.payload.type === 'drop') {
						this.isDragHovering = false;
						await this.setQueuedPaths(event.payload.paths, false);
					} else {
						this.isDragHovering = false;
					}
				})
			);

			this.cleanupInterval = setInterval(() => {
				if (this.autoClearMinutes <= 0) return;
				const cutoff = Date.now() - this.autoClearMinutes * 60 * 1000;
				for (const [id, ts] of Array.from(this.finishedAt.entries())) {
					if (ts <= cutoff) {
						this.finishedAt.delete(id);
						this.handledFinished.delete(id);
						this.autoAcceptedIds.delete(id);
						this.removeRequest(this, id);
					}
				}
			}, 15000);

			window.addEventListener('keydown', this.handleKeyDown);
			await this.getLatestVersion(this);
		});
	},

	unmounted: function () {
		window.removeEventListener('keydown', this.handleKeyDown);
		this.unlisten.forEach((el) => el());
		if (this.cleanupInterval) clearInterval(this.cleanupInterval);
		if (this.receiveToastTimer) clearTimeout(this.receiveToastTimer);
		if (this.outboundSuccessTimer) clearTimeout(this.outboundSuccessTimer);
	},

	computed: {
		vm() {
			return this;
		},

		resolvedTheme(): ResolvedTheme {
			if (this.themePreference === 'system') {
				return this.systemPrefersDark ? 'dark' : 'light';
			}
			return this.themePreference;
		},

		themeCssVars(): Record<string, string> {
			return this.themeStore.getCssVars(this.resolvedTheme);
		},

		displayDeviceName(): string {
			return this.customDeviceName.trim() || this.hostname || 'QuickShare';
		},

		uiVisibility(): VisibilityMode {
			return this.visibility === 'Invisible' ? 'hidden' : 'everyone';
		},

		displayedItems(): Array<DisplayedItem> {
			return this._displayedItems(this);
		},

		displayedIsEmpty(): boolean {
			return this.displayedItems.length === 0;
		},

		activeOutboundRequest(): DisplayedItem | undefined {
			return this.displayedItems.find(
				(item) =>
					!item.endpoint &&
					item.rtype === 'Outbound' &&
					['SentUkeyClientInit', 'SentIntroduction', 'SendingFiles'].includes(item.state ?? '')
			);
		},

		completedOutboundRequest(): DisplayedItem | undefined {
			return this.displayedItems.find(
				(item) => !item.endpoint && item.rtype === 'Outbound' && item.state === 'Finished'
			);
		},

		inboundActiveRequests(): Array<DisplayedItem> {
			return this.displayedItems.filter(
				(item) =>
					!item.endpoint &&
					item.id !== this.activeOutboundRequest?.id &&
					item.id !== this.completedOutboundRequest?.id &&
					item.state !== 'Finished'
			);
		},

		homeStage(): HomeStage {
			if (this.activeOutboundRequest) return 'sending';
			if (this.completedOutboundRequest) return 'success';
			const files = this.outboundPayload?.Files ?? [];
			if (files.length === 1) return 'single-file';
			if (files.length > 1) return 'queue';
			return 'idle';
		},

		headerCopy(): { title: string; subtitle: string } | null {
			switch (this.homeStage) {
				case 'single-file':
					return {
						title: this.i18n.t('home.send_title'),
						subtitle: this.i18n.t('home.send_single_sub'),
					};
				case 'queue':
					return {
						title: this.i18n.t('home.send_title'),
						subtitle: this.i18n.t('home.send_queue_sub'),
					};
				case 'sending':
					return {
						title: this.i18n.t('home.sending_title'),
						subtitle: this.i18n.t('home.sending_sub'),
					};
				case 'success':
					return {
						title: this.i18n.t('home.success_title'),
						subtitle: this.i18n.t('home.success_sub'),
					};
				default:
					return null;
			}
		},

		showDeviceSection(): boolean {
			return this.homeStage === 'idle' || this.homeStage === 'single-file' || this.homeStage === 'queue';
		},

		queuedFileModels(): QueuedFile[] {
			const files = this.outboundPayload?.Files ?? [];
			return files.map((fullPath, idx) => {
				const name = fullPath.split('/').pop() ?? fullPath;
				const rawExt = name.includes('.') ? (name.split('.').pop() ?? '').toUpperCase() : 'FILE';
				const extension = rawExt.slice(0, 4);
				return {
					id: `${idx}-${fullPath}`,
					name,
					extension,
					description: describeExtension(rawExt, this.i18n.t),
					size: '',
					sizeMb: 0,
					previewUrl: this.filePreviews[fullPath],
				};
			});
		},

		discoveredDeviceModels(): DiscoveredDevice[] {
			return this.displayedItems
				.filter((item) => item.endpoint)
				.map((item) => ({
					id: item.id,
					name: item.name,
					subtitle: item.isBle
						? this.i18n.t('home.device_ble_available')
						: this.i18n.t('home.device_wifi_available'),
					type: item.deviceType === 'Laptop' ? 'laptop' : 'phone',
				}));
		},

		receivedSidebarFiles(): ReceivedFile[] {
			return this.receivedHistory.map((item) => ({
				...item,
				previewUrl: item.filePath ? this.filePreviews[item.filePath] : item.previewUrl,
			}));
		},

		incomingSidebarTransfers(): IncomingTransfer[] {
			return this.inboundActiveRequests.map((item) => {
				const total = Number(item.total_bytes ?? 0);
				const ack = Number(item.ack_bytes ?? 0);
				const hasBytes = total > 0;
				const progress = hasBytes ? Math.min(100, Math.max(0, Math.round((ack / total) * 100))) : 0;
				const fileName =
					item.files && item.files.length > 0
						? item.files.map((f) => f.split('/').pop() ?? f).join(', ')
						: item.text_description || this.i18n.t('home.incoming_file');
				return {
					id: item.id,
					sender: item.name,
					fileName,
					state: item.state ?? 'ReceivingFiles',
					progress,
					indeterminate: item.state === 'ReceivingFiles' && !hasBytes,
					isTrusted: this.isTrusted(item.name),
				};
			});
		},
	},

	methods: {
		startWindowDrag(e: MouseEvent) {
			if (e.buttons === 1) {
				getCurrentWindow().startDragging();
			}
		},

		closeWindow() {
			getCurrentWindow().close();
		},

		minimizeWindow() {
			getCurrentWindow().minimize();
		},

		maximizeWindow() {
			getCurrentWindow().toggleMaximize();
		},

		async onUiVisibilityChange(mode: VisibilityMode) {
			const nextVis: Visibility = mode === 'hidden' ? 'Invisible' : 'Visible';
			await this.setVisibility(this, nextVis);
		},

		async loadFilePreview(path: string) {
			if (!path || this.filePreviews[path]) return;
			try {
				const dataUrl = await invoke<string | null>('get_file_preview', { path });
				if (dataUrl) {
					this.filePreviews = {
						...this.filePreviews,
						[path]: dataUrl,
					};
				}
			} catch (e) {
				console.warn('Preview generation failed for', path, e);
			}
		},

		async consumePendingShareFiles() {
			try {
				const paths = await invoke<string[]>('take_pending_share_files');
				if (paths && paths.length > 0) {
					this.finishOutboundSuccess();
					await this.setQueuedPaths(paths, false);
				}
			} catch (e) {
				console.error('Error consuming pending share files', e);
			}
		},

		async setQueuedPaths(paths: string[], append: boolean) {
			if (!paths || paths.length === 0) return;
			const existing = append ? (this.outboundPayload?.Files ?? []) : [];
			const merged = Array.from(new Set([...existing, ...paths]));
			this.outboundPayload = { Files: merged } as OutboundPayload;
			merged.forEach((p) => {
				void this.loadFilePreview(p);
			});
			if (!this.discoveryRunning) {
				await invoke('start_discovery');
				this.discoveryRunning = true;
			}
		},

		async openFilePicker(append: boolean) {
			const selected = await this.dialogOpen({
				title: this.i18n.t('dialog.select_files'),
				directory: false,
				multiple: true,
			});
			if (selected === null) return;
			let paths: string[];
			if (Array.isArray(selected)) {
				paths = selected.map((entry: string | { path: string }) =>
					typeof entry === 'string' ? entry : entry.path
				);
			} else {
				paths = [selected];
			}
			await this.setQueuedPaths(paths, append);
		},

		onSelectDevice(device: DiscoveredDevice) {
			if (!this.outboundPayload) return;
			this.sendInfo(this, device.id);
		},

		outboundProgressPct(item: DisplayedItem): number {
			const total = Number(item.total_bytes ?? 0);
			const ack = Number(item.ack_bytes ?? 0);
			if (total > 0) {
				return Math.min(100, Math.max(0, Math.round((ack / total) * 100)));
			}
			return 0;
		},

		outboundSizeLabel(item: DisplayedItem): string {
			const total = Number(item.total_bytes ?? 0);
			return formatBytes(total) || 'Quick Share';
		},

		finishOutboundSuccess() {
			if (this.outboundSuccessTimer) {
				clearTimeout(this.outboundSuccessTimer);
				this.outboundSuccessTimer = null;
			}
			if (this.completedOutboundRequest) {
				this.removeRequest(this, this.completedOutboundRequest.id);
			}
		},

		showReceiveToast(notif: ReceiveNotification) {
			this.receiveNotification = notif;
			if (this.receiveToastTimer) clearTimeout(this.receiveToastTimer);
			this.receiveToastTimer = setTimeout(() => {
				this.receiveNotification = null;
			}, 6000);
		},

		dismissReceiveNotification() {
			this.receiveNotification = null;
			if (this.receiveToastTimer) clearTimeout(this.receiveToastTimer);
		},

		clearReceivedHistory() {
			this.receivedHistory = [];
		},

		async onSelectReceivedFile(file: ReceivedFile) {
			const entry = this.receivedHistory.find((f) => f.id === file.id);
			if (!entry) return;
			if (entry.destination) {
				await this.openUrl(entry.destination);
			} else if (entry.textType === 'Url' && entry.textPayload) {
				await this.openUrl(entry.textPayload);
			} else if (entry.textPayload) {
				await this.writeToClipboard(entry.textPayload);
			}
		},

		async loadUserPreferences() {
			try {
				const savedThemePref = await this.store.get<ThemePreference>(THEME_PREF_KEY);
				if (savedThemePref === 'light' || savedThemePref === 'dark' || savedThemePref === 'system') {
					this.themePreference = savedThemePref;
				}

				const savedXmlTheme = await this.store.get<string>(XML_THEME_KEY);
				if (typeof savedXmlTheme === 'string' && savedXmlTheme.trim()) {
					this.themeStore.setActiveTheme(savedXmlTheme.trim());
				}

				const savedLang = await this.store.get<string>(LANGUAGE_KEY);
				if (typeof savedLang === 'string' && savedLang.trim()) {
					this.i18n.setLanguage(savedLang.trim());
				}

				const savedDisplayName = await this.store.get<string>(DEVICE_DISPLAY_NAME_KEY);
				if (typeof savedDisplayName === 'string' && savedDisplayName.trim()) {
					this.customDeviceName = savedDisplayName.trim();
				}

				const savedTrusted = await this.store.get<string[]>(TRUSTED_KEY);
				if (Array.isArray(savedTrusted)) this.trustedDevices = savedTrusted;

				const savedUri = await this.store.get<'ask' | 'copy' | 'open'>(URI_BEHAVIOR_KEY);
				if (savedUri === 'ask' || savedUri === 'copy' || savedUri === 'open') {
					this.uriBehavior = savedUri;
				}

				const savedCopyText = await this.store.get<boolean>(AUTO_COPY_TEXT_KEY);
				if (typeof savedCopyText === 'boolean') this.autoCopyText = savedCopyText;

				const savedCopyFiles = await this.store.get<boolean>(AUTO_COPY_FILES_KEY);
				if (typeof savedCopyFiles === 'boolean') this.autoCopyFiles = savedCopyFiles;

				const savedMaxMb = await this.store.get<number>(AUTO_COPY_MAX_MB_KEY);
				if (typeof savedMaxMb === 'number' && savedMaxMb >= 1) this.autoCopyMaxMb = savedMaxMb;

				const savedAutoClear = await this.store.get<number>(AUTO_CLEAR_MINUTES_KEY);
				if (typeof savedAutoClear === 'number' && savedAutoClear >= 0) this.autoClearMinutes = savedAutoClear;
			} catch (e) {
				console.error('Error loading preferences', e);
			}
		},

		async setThemePreference(pref: ThemePreference) {
			this.themePreference = pref;
			await this.store.set(THEME_PREF_KEY, pref);
			await this.store.save();
		},

		async setXmlTheme(id: string) {
			this.themeStore.setActiveTheme(id);
			await this.store.set(XML_THEME_KEY, id);
			await this.store.save();
		},

		async setLanguage(code: string) {
			this.i18n.setLanguage(code);
			await this.store.set(LANGUAGE_KEY, code);
			await this.store.save();
		},

		async saveCustomDeviceName(newName: string) {
			this.customDeviceName = newName.trim();
			this.renameModalOpen = false;
			await this.store.set(DEVICE_DISPLAY_NAME_KEY, this.customDeviceName);
			await this.store.save();
			try {
				await invoke('change_device_name', { name: this.customDeviceName });
			} catch (e) {
				console.error('Error syncing device name to backend', e);
			}
			this.toastStore.addToast(
				this.i18n.t('toast.device_renamed', { name: this.displayDeviceName }),
				ToastType.Success
			);
		},

		isTrusted(name: string): boolean {
			const needle = name.trim().toLowerCase();
			return this.trustedDevices.some((d) => d.trim().toLowerCase() === needle);
		},

		async addTrustedDevice(name: string) {
			const clean = name.trim();
			if (!clean || this.isTrusted(clean)) return;
			this.trustedDevices = [...this.trustedDevices, clean];
			await this.store.set(TRUSTED_KEY, this.trustedDevices);
			await this.store.save();
			this.toastStore.addToast(this.i18n.t('toast.trusted_added', { name: clean }), ToastType.Success);
		},

		async removeTrustedDevice(name: string) {
			this.trustedDevices = this.trustedDevices.filter((d) => d !== name);
			await this.store.set(TRUSTED_KEY, this.trustedDevices);
			await this.store.save();
		},

		async trustAndAccept(id: string, name: string) {
			await this.addTrustedDevice(name);
			await this.sendCmd(this, id, 'AcceptTransfer');
		},

		async setUriBehavior(mode: 'ask' | 'copy' | 'open') {
			this.uriBehavior = mode;
			await this.store.set(URI_BEHAVIOR_KEY, mode);
			await this.store.save();
		},

		async setAutoCopyText(val: boolean) {
			this.autoCopyText = val;
			await this.store.set(AUTO_COPY_TEXT_KEY, val);
			await this.store.save();
		},

		async setAutoCopyFiles(val: boolean) {
			this.autoCopyFiles = val;
			await this.store.set(AUTO_COPY_FILES_KEY, val);
			await this.store.save();
		},

		async setAutoCopyMaxMb(val: number) {
			this.autoCopyMaxMb = val;
			await this.store.set(AUTO_COPY_MAX_MB_KEY, val);
			await this.store.save();
		},

		async setAutoClearMinutes(val: number) {
			this.autoClearMinutes = val;
			await this.store.set(AUTO_CLEAR_MINUTES_KEY, val);
			await this.store.save();
		},

		async handleKeyDown(e: KeyboardEvent) {
			if (!(e.ctrlKey || e.metaKey) || e.key.toLowerCase() !== 'v') return;
			if (this.settingsOpen || this.renameModalOpen) return;
			const tag = (document.activeElement?.tagName ?? '').toLowerCase();
			if (tag === 'input' || tag === 'textarea') return;

			e.preventDefault();
			try {
				const paths = await invoke<string[]>('read_clipboard_for_send');
				if (!paths || paths.length === 0) {
					this.toastStore.addToast(this.i18n.t('toast.clipboard_empty'), ToastType.Info);
					return;
				}
				await this.setQueuedPaths(paths, false);
				this.toastStore.addToast(
					paths.length === 1
						? this.i18n.t('toast.ready_single', { name: paths[0].split('/').pop() ?? '' })
						: this.i18n.t('toast.ready_multi', { count: paths.length }),
					ToastType.Success
				);
			} catch (err) {
				console.error('Ctrl+V paste failed', err);
				this.toastStore.addToast(this.i18n.t('toast.clipboard_error'), ToastType.Error);
			}
		},

		writeToClipboard: async function (text: string) {
			try {
				await writeText(text);
				this.toastStore.addToast(this.i18n.t('toast.copied'), ToastType.Success);
			} catch (e) {
				this.toastStore.addToast(this.i18n.t('toast.copy_error'), ToastType.Error);
				console.error('Error copying text', e);
			}
		},

		openUrl: async function (url: string) {
			try {
				await open(url);
			} catch (e) {
				this.toastStore.addToast(this.i18n.t('toast.uri_error'), ToastType.Error);
				console.error('Error opening URL', e);
			}
		},
	},
};
</script>

<style scoped>
.qs-app-shell {
	position: relative;
	display: flex;
	flex-direction: column;
	width: 100%;
	height: 100%;
	background-color: var(--qs-bg-window);
	color: var(--qs-text-primary);
	font-family: var(--qs-font-sans);
	border: 1px solid var(--qs-border);
	overflow: hidden;
}

.qs-home-body {
	display: flex;
	flex: 1;
	min-height: 0;
}

.qs-home-main {
	flex: 1;
	min-width: 0;
	min-height: 0;
	overflow-y: auto;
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
	margin-top: 72px;
}

.qs-discovery-hint {
	margin-top: 24px;
	display: flex;
	flex-direction: column;
	gap: 8px;
}

.qs-discovery-hint__label {
	font-size: 10px;
	font-weight: 700;
	line-height: 13px;
	letter-spacing: 1.25px;
	color: var(--qs-text-secondary);
}

.qs-discovery-hint__card {
	padding: 18px 16px;
	border-radius: var(--qs-radius-panel);
	border: 1px solid var(--qs-border);
	background-color: var(--qs-bg-surface);
	font-size: 13px;
	color: var(--qs-text-secondary);
}

.qs-action-btn {
	height: 32px;
	padding: 0 12px;
	border-radius: var(--qs-radius-sm);
	border: 1px solid var(--qs-border);
	background-color: var(--qs-btn-secondary-bg);
	color: var(--qs-btn-secondary-text);
	font-size: 12px;
	font-weight: 600;
	cursor: pointer;
}
</style>
