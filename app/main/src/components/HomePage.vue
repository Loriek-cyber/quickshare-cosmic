<template>
	<div class="flex flex-col w-full h-full c-window max-w-full max-h-full overflow-hidden border c-border">
		<ToastNotification />
		<SettingsModal
			:vm="vm"
			:themes="themes"
			:active-theme="activeTheme"
			:themes-dir="themesDir"
			:trusted-devices="trustedDevices"
			:uri-behavior="uriBehavior"
			:auto-copy-text="autoCopyText"
			:auto-copy-files="autoCopyFiles"
			:auto-copy-max-mb="autoCopyMaxMb"
			:auto-clear-minutes="autoClearMinutes"
			@close="settingsOpen = false"
			@select-theme="selectTheme"
			@reload-themes="loadThemes"
			@open-themes-dir="openThemesDir"
			@add-trusted-device="addTrustedDevice"
			@remove-trusted-device="removeTrustedDevice"
			@set-uri-behavior="setUriBehavior"
			@set-auto-copy-text="setAutoCopyText"
			@set-auto-copy-files="setAutoCopyFiles"
			@set-auto-copy-max-mb="setAutoCopyMaxMb"
			@set-auto-clear-minutes="setAutoClearMinutes" />

		<Heading
			:vm="vm"
			@open-settings="settingsOpen = true"
			@invert-visibility="invertVisibility(vm)"
			@change-visibility="(v: Visibility) => setVisibility(vm, v)" />

		<main class="flex-1 flex flex-col w-full max-w-full min-w-0 min-h-0 p-5 overflow-y-auto">
			<ContentStatus
				:vm="vm"
				@outbound-payload="(el: OutboundPayload) => outboundPayload = el"
				@discovery-running="discoveryRunning = true"
				@clear-sending="clearSending(vm)" />

			<div
				v-for="item in displayedItems"
				:key="item.id"
				class="w-full rounded-2xl flex flex-row gap-4 p-4 mb-3 c-card transition duration-150"
				:class="{'cursor-pointer': item.endpoint}"
				@click="item.endpoint && sendInfo(vm, item.id)">
				<ItemSide :item="item" />

				<div class="flex-1 flex flex-col text-sm min-w-0" :class="{'justify-center': item.state === undefined}">
					<div class="flex items-center gap-1.5 min-w-0">
						<h4 class="text-sm font-semibold truncate">
							{{ item.name }}
						</h4>
						<span
							v-if="item.isBle"
							class="px-1.5 py-0.5 rounded-md text-[10px] font-medium shrink-0 border c-border"
							style="background-color: var(--c-elevated-bg); color: var(--c-fg-muted);">
							Bluetooth
						</span>
						<span
							v-else-if="item.endpoint"
							class="px-1.5 py-0.5 rounded-md text-[10px] font-medium shrink-0 border c-border"
							style="background-color: var(--c-elevated-bg); color: var(--c-fg-muted);">
							Wi-Fi
						</span>
						<span
							v-if="item.isPersonal"
							class="px-1.5 py-0.5 rounded-md text-[10px] font-semibold shrink-0"
							style="background-color: var(--c-accent); color: var(--c-accent-fg);">
							Personale
						</span>
					</div>
					<p v-if="item.endpoint && item.accountName" class="text-[11px] c-muted truncate">
						{{ item.accountName }}
					</p>

					<div v-if="item.state === 'WaitingForUserConsent'" class="flex-1 flex flex-col justify-between">
						<p class="mt-1.5 text-xs c-muted">
							Vuole condividere {{ item.files?.join(', ') ?? item.text_description ?? 'alcuni file' }}
						</p>
						<div class="flex flex-row justify-end gap-2 mt-3">
							<button
								v-if="!isTrusted(item.name)"
								type="button"
								class="btn btn-ghost active:scale-95"
								@click.stop="trustAndAccept(item.id, item.name)">
								Fidati sempre
							</button>
							<button
								type="button"
								class="btn active:scale-95"
								@click.stop="sendCmd(vm, item.id, 'RejectTransfer')">
								Rifiuta
							</button>
							<button
								type="button"
								class="btn btn-primary active:scale-95"
								@click.stop="sendCmd(vm, item.id, 'AcceptTransfer')">
								Accetta
							</button>
						</div>
					</div>

					<div v-else-if="['SentUkeyClientInit', 'SentIntroduction', 'SendingFiles', 'ReceivingFiles'].includes(item.state ?? 'Initial')">
						<p class="mt-1 text-xs c-muted">
							{{
								item.state === 'SentUkeyClientInit'
									? 'Connessione in corso…'
									: ['SentIntroduction', 'SendingFiles'].includes(item.state ?? 'Initial')
										? 'Invio in corso…'
										: 'Ricezione in corso…'
							}}
						</p>
						<p v-for="f in item.files ?? []" :key="f" class="text-xs truncate mt-0.5">
							{{ f }}
						</p>
						<div class="flex flex-row justify-end mt-2.5">
							<button
								type="button"
								class="btn btn-danger active:scale-95"
								@click.stop="sendCmd(vm, item.id, 'CancelTransfer')">
								Annulla
							</button>
						</div>
					</div>

					<div v-else-if="item.state === 'Finished'">
						<p class="mt-1 text-xs font-medium" style="color: var(--c-success);">
							{{ item.rtype === 'Outbound' ? 'Inviato' : 'Ricevuto' }} <span v-if="item.text_type">testo</span>
						</p>

						<p v-for="f in item.files ?? []" :key="f" class="text-xs truncate mt-0.5">
							{{ f }}
						</p>
						<p v-if="item.files" class="mt-0.5 text-xs c-muted truncate">
							{{ item.destination }}
						</p>

						<p
							v-if="item.text_type"
							class="!select-text cursor-text text-xs rounded-lg px-2.5 py-1.5 mt-2 truncate border c-border"
							style="background-color: var(--c-view-bg);">
							{{ item.text_payload }}
						</p>

						<div class="flex flex-row justify-end gap-2 mt-2.5">
							<button
								v-if="item.destination || (item.text_type === 'Url' && item.text_payload)"
								type="button"
								class="btn btn-primary active:scale-95"
								@click.stop="openUrl(item.destination ?? item.text_payload!)">
								Apri
							</button>
							<button
								v-if="item.text_type && item.text_payload"
								type="button"
								class="btn active:scale-95"
								@click.stop="writeToClipboard(item.text_payload)">
								Copia
							</button>
							<button
								type="button"
								class="btn active:scale-95"
								@click.stop="removeRequest(vm, item.id)">
								Pulisci
							</button>
						</div>
					</div>

					<div v-else-if="item.state === 'Cancelled'">
						<p class="mt-1 text-xs" style="color: var(--c-warning);">Trasferimento annullato</p>
						<div class="flex flex-row justify-end mt-2.5">
							<button type="button" class="btn active:scale-95" @click.stop="removeRequest(vm, item.id)">Pulisci</button>
						</div>
					</div>

					<div v-else-if="item.state === 'Rejected'">
						<p class="mt-1 text-xs" style="color: var(--c-error);">Trasferimento rifiutato</p>
						<div class="flex flex-row justify-end mt-2.5">
							<button type="button" class="btn active:scale-95" @click.stop="removeRequest(vm, item.id)">Pulisci</button>
						</div>
					</div>

					<div v-else-if="item.state === 'Disconnected'">
						<p class="mt-1 text-xs" style="color: var(--c-error);">Disconnessione imprevista</p>
						<div class="flex flex-row justify-end mt-2.5">
							<button type="button" class="btn active:scale-95" @click.stop="removeRequest(vm, item.id)">Pulisci</button>
						</div>
					</div>
				</div>
			</div>
		</main>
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

import { ToastNotification, ToDelete, stateToDisplay, autostartKey, DisplayedItem, useToastStore, opt, ToastType, utils } from '../vue_lib';

import SettingsModal, { ThemeDef } from '../composables/SettingsModal.vue';
import Heading from '../composables/Heading.vue';
import ContentStatus from '../composables/ContentStatus.vue';
import ItemSide from '../composables/ItemSide.vue';

const THEME_KEY = 'cosmic_theme';
const TRUSTED_KEY = 'trusted_devices';
const URI_BEHAVIOR_KEY = 'uri_behavior';
const AUTO_COPY_TEXT_KEY = 'auto_copy_text';
const AUTO_COPY_FILES_KEY = 'auto_copy_files';
const AUTO_COPY_MAX_MB_KEY = 'auto_copy_max_mb';
const AUTO_CLEAR_MINUTES_KEY = 'auto_clear_minutes';

export default {
	name: 'HomePage',

	components: {
		ToastNotification,
		SettingsModal,
		Heading,
		ContentStatus,
		ItemSide
	},

	async setup() {
		const store = (await getStore('.settings.json'))!;
		const toastStore = useToastStore();
		const dialogOpen = tauriDialog;

		return {
			stateToDisplay,
			store,
			toastStore,
			invoke,
			getVersion,
			enable,
			disable,
			dialogOpen,
			...utils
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
			settingsOpen: ref<boolean>(false),
			new_version: opt<string>(),

			// Themes, Trusted Devices, URI & Clipboard, Auto-clear
			themes: ref<ThemeDef[]>([]),
			activeTheme: ref<string>('cosmic-dark'),
			themesDir: ref<string>('~/.config/rquickshare/themes'),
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
			this.hostname = await invoke('get_hostname');
			this.version = await getVersion();

			await this.loadUserPreferences();
			await this.loadThemes();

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
							triggered: new Date().getTime()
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

					// Auto-accept from Trusted Devices or cryptographically verified Personal Devices (Google)
					if (merged.state === 'WaitingForUserConsent' && !this.autoAcceptedIds.has(merged.id)) {
						const senderName = merged.meta?.source?.name ?? '';
						if (merged.meta?.is_personal) {
							this.autoAcceptedIds.add(merged.id);
							await this.sendCmd(this, merged.id, 'AcceptTransfer');
							this.toastStore.addToast(`Accettato automaticamente (dispositivo personale: ${senderName || 'Google'})`, ToastType.Success);
						} else if (senderName && this.isTrusted(senderName)) {
							this.autoAcceptedIds.add(merged.id);
							await this.sendCmd(this, merged.id, 'AcceptTransfer');
							this.toastStore.addToast(`Accettato automaticamente da ${senderName}`, ToastType.Success);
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

					// Automatic URI / text / file clipboard handling on inbound Finished
					if (merged.state === 'Finished' && merged.rtype !== 'Outbound' && !this.handledFinished.has(merged.id)) {
						this.handledFinished.add(merged.id);
						const textType = merged.meta?.text_type;
						const textPayload = merged.meta?.text_payload;
						const files = merged.meta?.files;
						const destination = merged.meta?.destination;

						if (textType && textPayload) {
							if (textType === 'Url') {
								if (this.uriBehavior === 'open') {
									await this.openUrl(textPayload);
									this.toastStore.addToast('Link aperto automaticamente', ToastType.Success);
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
									maxMb: this.autoCopyMaxMb
								});
								if (copied) {
									this.toastStore.addToast(`File copiato negli appunti (< ${this.autoCopyMaxMb} MB)`, ToastType.Success);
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
						// Prefer Wi-Fi LAN: ignore BLE duplicate if this device is already
						// discovered over Wi-Fi LAN.
						const hasWifi = this.endpointsInfo.some(
							(el) =>
								Boolean(el.ip && el.port && !el.id.startsWith('ble://')) &&
								(el.name ?? '').trim().toLowerCase() === normName
						);
						if (hasWifi) {
							return;
						}
					} else if (!isBle && normName) {
						// Wi-Fi LAN endpoint arrived: remove any older BLE-only duplicate
						// for the same device so the user always sends over Wi-Fi LAN.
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
				await listen('google_account_updated', () => {
					this.toastStore.addToast('Account Google collegato', ToastType.Success);
				})
			);

			this.unlisten.push(
				await listen<string>('google_oauth_error', (event) => {
					this.toastStore.addToast(`Errore login Google: ${event.payload}`, ToastType.Error);
				})
			);

			this.unlisten.push(
				await getCurrentWindow().onDragDropEvent(async (event) => {
					if (event.payload.type === 'over') {
						this.isDragHovering = true;
					} else if (event.payload.type === 'drop') {
						this.isDragHovering = false;
						this.outboundPayload = {
							Files: event.payload.paths
						} as OutboundPayload;
						if (!this.discoveryRunning) await invoke('start_discovery');
						this.discoveryRunning = true;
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
		if (this.cleanupInterval) {
			clearInterval(this.cleanupInterval);
		}
	},

	computed: {
		vm() {
			return this;
		},
		displayedIsEmpty(): boolean {
			return this.displayedItems.length == 0;
		},
		displayedItems(): Array<DisplayedItem> {
			return this._displayedItems(this);
		}
	},

	methods: {
		async loadUserPreferences() {
			try {
				const savedTheme = await this.store.get<string>(THEME_KEY);
				if (savedTheme) this.activeTheme = savedTheme;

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

		async loadThemes() {
			try {
				this.themesDir = await invoke<string>('get_themes_dir');
				const list = await invoke<ThemeDef[]>('list_themes');
				this.themes = list;
				const current = list.find((t) => t.id === this.activeTheme) ?? list[0];
				if (current) {
					this.activeTheme = current.id;
					this.applyTheme(current);
				}
			} catch (e) {
				console.error('Error loading XML themes', e);
			}
		},

		applyTheme(theme: ThemeDef) {
			const root = document.documentElement;
			for (const [key, val] of Object.entries(theme.colors)) {
				const cssVar = `--c-${key.replace(/_/g, '-')}`;
				root.style.setProperty(cssVar, val);
			}
		},

		async selectTheme(id: string) {
			const found = this.themes.find((t) => t.id === id);
			if (!found) return;
			this.activeTheme = id;
			this.applyTheme(found);
			await this.store.set(THEME_KEY, id);
			await this.store.save();
		},

		async openThemesDir() {
			if (this.themesDir) {
				await this.openUrl(this.themesDir);
			}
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
			this.toastStore.addToast(`"${clean}" aggiunto ai dispositivi fidati`, ToastType.Success);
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
			if (this.settingsOpen) return;
			const tag = (document.activeElement?.tagName ?? '').toLowerCase();
			if (tag === 'input' || tag === 'textarea') return;

			e.preventDefault();
			try {
				const paths = await invoke<string[]>('read_clipboard_for_send');
				if (!paths || paths.length === 0) {
					this.toastStore.addToast('Nessun file o contenuto negli appunti', ToastType.Info);
					return;
				}
				this.outboundPayload = { Files: paths } as OutboundPayload;
				if (!this.discoveryRunning) await invoke('start_discovery');
				this.discoveryRunning = true;
				this.toastStore.addToast(
					paths.length === 1
						? `Pronto a inviare: ${paths[0].split('/').pop()}`
						: `Pronto a inviare ${paths.length} file dagli appunti`,
					ToastType.Success
				);
			} catch (err) {
				console.error('Ctrl+V paste failed', err);
				this.toastStore.addToast('Errore lettura appunti', ToastType.Error);
			}
		},

		writeToClipboard: async function (text: string) {
			try {
				await writeText(text);
				this.toastStore.addToast('Copiato negli appunti', ToastType.Success);
			} catch (e) {
				this.toastStore.addToast('Errore durante la copia', ToastType.Error);
				console.error('Error copying text', e);
			}
		},

		openUrl: async function (url: string) {
			try {
				await open(url);
			} catch (e) {
				this.toastStore.addToast('Impossibile aprire questo URI', ToastType.Error);
				console.error('Error opening URL', e);
			}
		},
	},
};
</script>
