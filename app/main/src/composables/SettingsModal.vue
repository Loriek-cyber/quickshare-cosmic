<script setup lang="ts">
import { ref, PropType, watch } from 'vue';
import { invoke } from '@tauri-apps/api/core';
import { writeText } from '@tauri-apps/plugin-clipboard-manager';
import { GoogleAccountInfo } from '@martichou/core_lib/bindings/GoogleAccountInfo';
import { GoogleSyncReport } from '@martichou/core_lib/bindings/GoogleSyncReport';
import { utils } from '../vue_lib';
import { TauriVM } from '../vue_lib/helper/ParamsHelper';

export interface BluetoothStatus {
	available: boolean;
	powered: boolean;
	adapter_name: string | null;
	address: string | null;
	error: string | null;
}

export interface ThemeDef {
	id: string;
	name: string;
	colors: Record<string, string>;
}

const props = defineProps({
	vm: {
		type: Object as PropType<TauriVM>,
		required: true
	},
	themes: {
		type: Array as PropType<ThemeDef[]>,
		required: true
	},
	activeTheme: {
		type: String,
		required: true
	},
	themesDir: {
		type: String,
		required: true
	},
	trustedDevices: {
		type: Array as PropType<string[]>,
		required: true
	},
	uriBehavior: {
		type: String as PropType<'ask' | 'copy' | 'open'>,
		required: true
	},
	autoCopyText: {
		type: Boolean,
		required: true
	},
	autoCopyFiles: {
		type: Boolean,
		required: true
	},
	autoCopyMaxMb: {
		type: Number,
		required: true
	},
	autoClearMinutes: {
		type: Number,
		required: true
	}
});

const emit = defineEmits([
	'close',
	'selectTheme',
	'reloadThemes',
	'openThemesDir',
	'addTrustedDevice',
	'removeTrustedDevice',
	'setUriBehavior',
	'setAutoCopyText',
	'setAutoCopyFiles',
	'setAutoCopyMaxMb',
	'setAutoClearMinutes'
]);

const activeTab = ref<'general' | 'bluetooth' | 'google' | 'themes' | 'trusted' | 'uri'>('general');
const newDeviceName = ref('');

// Google Account, Personal Devices & Bluetooth status state
const btStatus = ref<BluetoothStatus | null>(null);
const googleInfo = ref<GoogleAccountInfo | null>(null);
const googleBusy = ref(false);
const googleMsg = ref<string | null>(null);
const oauthClientId = ref('');
const oauthClientSecret = ref('');
const requestNearbyScope = ref(true);
const bearerToken = ref('');
const importCertBundle = ref('');
const showAuthAdvanced = ref(false);
const showManualCerts = ref(false);

async function refreshGoogleAndBt() {
	try {
		btStatus.value = await invoke<BluetoothStatus>('bluetooth_status');
	} catch (e) {
		console.error('bluetooth_status error', e);
	}
	try {
		const info = await invoke<GoogleAccountInfo>('google_get_status');
		googleInfo.value = info;
		if (info.oauth_client_id && !oauthClientId.value) {
			oauthClientId.value = info.oauth_client_id;
		}
	} catch (e) {
		console.error('google_get_status error', e);
	}
}

watch(
	() => props.vm.settingsOpen,
	(open) => {
		if (open) {
			refreshGoogleAndBt();
		}
	}
);

async function startGoogleOAuth() {
	if (!oauthClientId.value.trim()) {
		showAuthAdvanced.value = true;
		googleMsg.value = 'Configura una sola volta il tuo Google OAuth Client ID nelle opzioni avanzate qui sotto (oppure incolla un Bearer token).';
		return;
	}
	googleBusy.value = true;
	googleMsg.value = 'Apertura pagina di accesso Google nel browser…';
	try {
		await invoke<string>('google_start_oauth', {
			config: {
				client_id: oauthClientId.value.trim(),
				client_secret: oauthClientSecret.value.trim() || null,
				request_nearby_scope: requestNearbyScope.value,
			}
		});
		googleMsg.value = 'Completa il login nella pagina Google aperta nel browser.';
	} catch (e) {
		googleMsg.value = `Errore OAuth: ${e}`;
	} finally {
		googleBusy.value = false;
	}
}

async function connectGoogleToken() {
	if (!bearerToken.value.trim()) return;
	googleBusy.value = true;
	googleMsg.value = null;
	try {
		await invoke('google_connect_token', { token: bearerToken.value.trim() });
		bearerToken.value = '';
		await refreshGoogleAndBt();
		googleMsg.value = 'Token Google collegato. Ora puoi sincronizzare i dispositivi personali.';
	} catch (e) {
		googleMsg.value = `Errore connessione token: ${e}`;
	} finally {
		googleBusy.value = false;
	}
}

async function syncGoogleDevices() {
	googleBusy.value = true;
	googleMsg.value = 'Registrazione PC e sincronizzazione certificati con Google…';
	try {
		const report = await invoke<GoogleSyncReport>('google_sync_devices');
		googleMsg.value = report.message;
		await refreshGoogleAndBt();
	} catch (e) {
		googleMsg.value = `Errore sincronizzazione: ${e}`;
	} finally {
		googleBusy.value = false;
	}
}

async function signOutGoogle() {
	googleBusy.value = true;
	try {
		await invoke('google_sign_out');
		googleMsg.value = 'Account Google disconnesso.';
		await refreshGoogleAndBt();
	} catch (e) {
		googleMsg.value = `Errore disconnessione: ${e}`;
	} finally {
		googleBusy.value = false;
	}
}

async function copyLocalCertBundle() {
	try {
		const bundle = await invoke<string>('google_export_cert_bundle');
		await writeText(bundle);
		googleMsg.value = 'Certificato personale di questo PC copiato negli appunti.';
	} catch (e) {
		googleMsg.value = `Errore esportazione certificato: ${e}`;
	}
}

async function submitImportCertBundle() {
	const raw = importCertBundle.value.trim();
	if (!raw) return;
	try {
		const count = await invoke<number>('google_import_cert_bundle', { bundle: raw });
		importCertBundle.value = '';
		await refreshGoogleAndBt();
		googleMsg.value = `Importati ${count} certificati dispositivo personale.`;
	} catch (e) {
		googleMsg.value = `Errore importazione: ${e}`;
	}
}

async function removePersonalCert(secretIdHex: string) {
	try {
		await invoke('google_remove_personal_device', { secretIdHex });
		await refreshGoogleAndBt();
	} catch (e) {
		googleMsg.value = `Errore rimozione: ${e}`;
	}
}

function openDownloadPicker() {
	props.vm.dialogOpen({
		title: "Seleziona cartella di destinazione",
		directory: true,
		multiple: false,
	}).then(async (el) => {
		if (el === null) return;
		await utils.setDownloadPath(props.vm, el as string);
	});
}

function submitTrusted() {
	const name = newDeviceName.value.trim();
	if (!name) return;
	emit('addTrustedDevice', name);
	newDeviceName.value = '';
}

function onMaxMbInput(e: Event) {
	const val = Math.max(1, Math.min(2048, Number((e.target as HTMLInputElement).value) || 10));
	emit('setAutoCopyMaxMb', val);
}

function onAutoClearInput(e: Event) {
	const raw = Number((e.target as HTMLInputElement).value);
	const val = Number.isFinite(raw) && raw >= 0 ? Math.min(1440, Math.floor(raw)) : 0;
	emit('setAutoClearMinutes', val);
}
</script>

<template>
	<div
		v-if="vm.settingsOpen"
		class="fixed inset-0 z-30 flex justify-center items-center bg-black/55 backdrop-blur-sm p-4"
		@click.self="emit('close')">
		<div
			class="c-card rounded-2xl shadow-2xl w-full max-w-lg overflow-hidden flex flex-col max-h-[85vh]"
			style="color: var(--c-fg);">
			<!-- Modal Header -->
			<div class="flex flex-row justify-between items-center px-5 py-3.5 border-b c-border">
				<h3 class="font-semibold text-base tracking-tight">
					Impostazioni
				</h3>
				<button type="button" class="btn btn-ghost !h-8 !min-h-0 !px-2.5 active:scale-95" @click="emit('close')">
					Chiudi
				</button>
			</div>

			<!-- Tabs -->
			<div class="flex flex-row flex-wrap gap-1 px-4 pt-3 pb-2 border-b c-border" style="background-color: var(--c-view-bg);">
				<button
					v-for="tab in [
						{ id: 'general', label: 'App' },
						{ id: 'bluetooth', label: 'Bluetooth' },
						{ id: 'google', label: 'Google' },
						{ id: 'themes', label: 'Temi' },
						{ id: 'trusted', label: 'Fidati' },
						{ id: 'uri', label: 'Appunti & URI' }
					]"
					:key="tab.id"
					type="button"
					class="px-3 py-1.5 rounded-lg text-xs font-medium transition cursor-pointer"
					:style="activeTab === tab.id
						? { backgroundColor: 'var(--c-accent)', color: 'var(--c-accent-fg)' }
						: { backgroundColor: 'transparent', color: 'var(--c-fg-muted)' }"
					@click="activeTab = tab.id as any">
					{{ tab.label }}
				</button>
			</div>

			<!-- Tab Body -->
			<div class="p-4 overflow-y-auto flex-1 flex flex-col gap-2">
				<!-- TAB 1: APP BASE -->
				<template v-if="activeTab === 'general'">
					<label
						class="cursor-pointer flex flex-row justify-between items-center rounded-xl px-3.5 py-3 border c-border"
						style="background-color: var(--c-view-bg);"
						@click.prevent="utils.setAutoStart(vm, !vm.autostart)">
						<span class="text-sm font-medium">Avvia al login</span>
						<input type="checkbox" :checked="vm.autostart" class="cosmic-switch pointer-events-none">
					</label>

					<label
						class="cursor-pointer flex flex-row justify-between items-center rounded-xl px-3.5 py-3 border c-border"
						style="background-color: var(--c-view-bg);"
						@click.prevent="utils.setRealClose(vm, !vm.realclose)">
						<span class="text-sm font-medium">Mantieni in background alla chiusura</span>
						<input type="checkbox" :checked="!vm.realclose" class="cosmic-switch pointer-events-none">
					</label>

					<label
						class="cursor-pointer flex flex-row justify-between items-center rounded-xl px-3.5 py-3 border c-border"
						style="background-color: var(--c-view-bg);"
						@click.prevent="utils.setStartMinimized(vm, !vm.startminimized)">
						<span class="text-sm font-medium">Avvia minimizzato</span>
						<input type="checkbox" :checked="vm.startminimized" class="cosmic-switch pointer-events-none">
					</label>

					<div
						class="flex flex-row justify-between items-center gap-3 rounded-xl px-3.5 py-3 border c-border"
						style="background-color: var(--c-view-bg);">
						<div>
							<div class="text-sm font-medium">Pulizia automatica trasferimenti</div>
							<div class="text-xs c-muted">Minuti prima di svuotare la lista (0 = disattivato)</div>
						</div>
						<div class="flex items-center gap-1.5 shrink-0">
							<input
								type="number"
								min="0"
								max="1440"
								:value="autoClearMinutes"
								class="w-16 rounded-lg px-2 py-1 text-xs text-center border c-border focus:outline-none"
								style="background-color: var(--c-card-bg); color: var(--c-fg);"
								@change="onAutoClearInput">
							<span class="text-xs c-muted">min</span>
						</div>
					</div>

					<button
						type="button"
						class="text-left flex flex-col items-start rounded-xl px-3.5 py-3 border c-border cursor-pointer"
						style="background-color: var(--c-view-bg);"
						@click="openDownloadPicker()">
						<span class="text-sm font-medium">Cartella di download</span>
						<span class="text-xs c-muted truncate w-full mt-0.5">
							{{ vm.downloadPath ?? 'Cartella Scaricati predefinita' }}
						</span>
					</button>
				</template>

				<!-- TAB 2: BLUETOOTH -->
				<template v-else-if="activeTab === 'bluetooth'">
					<div
						class="rounded-xl px-4 py-3.5 border c-border flex items-center justify-between gap-3"
						style="background-color: var(--c-view-bg);">
						<div class="min-w-0">
							<div class="text-sm font-medium flex items-center gap-2">
								<span>Adattatore Bluetooth Quick Share</span>
								<span
									class="inline-block w-2 h-2 rounded-full"
									:style="{ backgroundColor: btStatus?.available ? 'var(--c-success)' : 'var(--c-error)' }" />
							</div>
							<div class="text-xs c-muted mt-1">
								<template v-if="btStatus?.available">
									Interfaccia <span class="font-mono">{{ btStatus.adapter_name }}</span>
									({{ btStatus.address || 'MAC sconosciuto' }})
								</template>
								<template v-else>
									{{ btStatus?.error || 'Controllo adattatore Bluetooth…' }}
								</template>
							</div>
						</div>
						<button type="button" class="btn !h-7 !min-h-0 !px-2.5 !text-xs shrink-0" @click="refreshGoogleAndBt">
							Aggiorna
						</button>
					</div>

					<div
						class="rounded-xl px-4 py-3 border c-border flex flex-col gap-1.5 text-xs c-muted"
						style="background-color: var(--c-view-bg);">
						<div class="text-sm font-medium" style="color: var(--c-fg);">
							Protocolli attivi
						</div>
						<p>• Rilevamento BLE (Fast Initiation 0xFE2C / Quick Share 0xFEF3)</p>
						<p>• Canale L2CAP CoC + GATT / RFCOMM con upgrade automatico a Wi-Fi LAN / Hotspot 5 GHz</p>
						<p>• Soppressione automatica della scansione BLE durante i trasferimenti ad alta banda</p>
					</div>
				</template>

				<!-- TAB 3: GOOGLE ACCOUNT & PERSONAL DEVICES (Windows Quick Share style) -->
				<template v-else-if="activeTab === 'google'">
					<!-- Sign-in / Connected Account Card -->
					<div
						class="rounded-xl px-4 py-4 border c-border flex flex-col gap-3"
						style="background-color: var(--c-view-bg);">
						<template v-if="googleInfo?.connected">
							<div class="flex items-center justify-between gap-3">
								<div class="flex items-center gap-3 min-w-0">
									<img
										v-if="googleInfo.avatar_url"
										:src="googleInfo.avatar_url"
										alt="Avatar"
										class="w-10 h-10 rounded-full object-cover shrink-0 border c-border">
									<div
										v-else
										class="w-10 h-10 rounded-full flex items-center justify-center font-semibold text-sm shrink-0"
										style="background-color: var(--c-accent); color: var(--c-accent-fg);">
										{{ (googleInfo.name || googleInfo.email || 'G').charAt(0).toUpperCase() }}
									</div>
									<div class="min-w-0">
										<div class="text-sm font-semibold truncate flex items-center gap-2">
											<span>{{ googleInfo.name || 'Account Google' }}</span>
											<span
												v-if="googleInfo.registered_with_google"
												class="px-2 py-0.5 rounded-full text-[10px] font-semibold"
												style="background-color: var(--c-success); color: #000;">
												Sincronizzato
											</span>
										</div>
										<div class="text-xs c-muted truncate">
											{{ googleInfo.email || 'Connesso via OAuth' }}
										</div>
										<div class="text-[11px] c-muted mt-0.5">
											ID PC: <span class="font-mono">{{ googleInfo.device_id }}</span> · Certificati: {{ googleInfo.local_cert_count }}
										</div>
									</div>
								</div>
								<div class="flex gap-1.5 shrink-0">
									<button
										type="button"
										class="btn btn-primary !h-8 !min-h-0 !px-3 !text-xs"
										:disabled="googleBusy"
										@click="syncGoogleDevices">
										Sincronizza
									</button>
									<button
										type="button"
										class="btn btn-ghost !h-8 !min-h-0 !px-2.5 !text-xs"
										:disabled="googleBusy"
										@click="signOutGoogle">
										Esci
									</button>
								</div>
							</div>
						</template>

						<template v-else>
							<div class="flex flex-col items-center text-center gap-2.5 py-2">
								<div class="text-sm font-semibold">
									Accedi con il tuo Account Google
								</div>
								<p class="text-xs c-muted max-w-sm leading-relaxed">
									Collega il tuo account come su Quick Share per Windows per condividere rapidamente tra i tuoi dispositivi.
								</p>
								<button
									type="button"
									class="mt-1 inline-flex items-center justify-center gap-2.5 rounded-full px-5 py-2.5 text-xs font-semibold shadow-sm border c-border transition active:scale-95 cursor-pointer"
									style="background-color: #ffffff; color: #1f1f1f;"
									:disabled="googleBusy"
									@click="startGoogleOAuth">
									<svg width="16" height="16" viewBox="0 0 24 24" aria-hidden="true">
										<path fill="#4285F4" d="M23.49 12.27c0-.79-.07-1.54-.19-2.27H12v4.51h6.47c-.29 1.48-1.14 2.73-2.4 3.58v3h3.86c2.26-2.09 3.56-5.17 3.56-8.82z" />
										<path fill="#34A853" d="M12 24c3.24 0 5.95-1.08 7.93-2.91l-3.86-3c-1.08.72-2.45 1.16-4.07 1.16-3.13 0-5.78-2.11-6.73-4.96H1.29v3.09C3.26 21.3 7.31 24 12 24z" />
										<path fill="#FBBC05" d="M5.27 14.29A7.12 7.12 0 0 1 4.9 12c0-.79.14-1.56.37-2.29V6.62H1.29A11.99 11.99 0 0 0 0 12c0 1.94.46 3.77 1.29 5.38l3.98-3.09z" />
										<path fill="#EA4335" d="M12 4.75c1.77 0 3.35.61 4.6 1.8l3.42-3.42C17.95 1.19 15.24 0 12 0 7.31 0 3.26 2.7 1.29 6.62l3.98 3.09c.95-2.85 3.6-4.96 6.73-4.96z" />
									</svg>
									<span>{{ googleBusy ? 'Apertura browser…' : 'Accedi con Google' }}</span>
								</button>

								<button
									type="button"
									class="text-[11px] c-muted underline cursor-pointer mt-1"
									@click="showAuthAdvanced = !showAuthAdvanced">
									{{ showAuthAdvanced ? 'Nascondi opzioni avanzate' : 'Opzioni avanzate (OAuth Client ID / Token)' }}
								</button>
							</div>

							<div v-if="showAuthAdvanced" class="flex flex-col gap-2 pt-2 border-t c-border">
								<input
									v-model="oauthClientId"
									type="text"
									placeholder="Google OAuth Client ID (….apps.googleusercontent.com)"
									class="rounded-lg px-2.5 py-1.5 text-xs border c-border focus:outline-none"
									style="background-color: var(--c-card-bg); color: var(--c-fg);">
								<input
									v-model="oauthClientSecret"
									type="password"
									placeholder="Client Secret (opzionale)"
									class="rounded-lg px-2.5 py-1.5 text-xs border c-border focus:outline-none"
									style="background-color: var(--c-card-bg); color: var(--c-fg);">
								<label class="flex items-center gap-2 text-[11px] c-muted cursor-pointer">
									<input v-model="requestNearbyScope" type="checkbox">
									<span>Richiedi scope nearbysharing-pa</span>
								</label>
								<div class="flex gap-1.5 pt-1">
									<input
										v-model="bearerToken"
										type="password"
										placeholder="Oppure incolla Bearer token (ya29.…)"
										class="flex-1 rounded-lg px-2.5 py-1.5 text-xs border c-border focus:outline-none"
										style="background-color: var(--c-card-bg); color: var(--c-fg);">
									<button
										type="button"
										class="btn !h-8 !min-h-0 !px-3 !text-xs shrink-0"
										:disabled="googleBusy"
										@click="connectGoogleToken">
										Collega token
									</button>
								</div>
							</div>
						</template>

						<p v-if="googleMsg || googleInfo?.last_sync_note" class="text-[11px] c-muted leading-snug">
							{{ googleMsg || googleInfo?.last_sync_note }}
						</p>
					</div>

					<!-- Personal Devices List -->
					<div
						class="rounded-xl px-4 py-3 border c-border flex flex-col gap-2"
						style="background-color: var(--c-view-bg);">
						<div class="flex items-center justify-between gap-2">
							<span class="text-xs font-semibold uppercase tracking-wider c-muted">
								I tuoi dispositivi ({{ googleInfo?.personal_devices.length ?? 0 }})
							</span>
							<button
								type="button"
								class="text-[11px] c-muted underline cursor-pointer"
								@click="showManualCerts = !showManualCerts">
								{{ showManualCerts ? 'Chiudi abbinamento offline' : 'Abbinamento offline' }}
							</button>
						</div>

						<div v-if="showManualCerts" class="flex flex-col gap-2 pb-2 border-b c-border">
							<div class="flex gap-1.5">
								<input
									v-model="importCertBundle"
									type="text"
									placeholder="Incolla certificato di un altro dispositivo personale…"
									class="flex-1 rounded-lg px-2.5 py-1.5 text-xs border c-border focus:outline-none"
									style="background-color: var(--c-card-bg); color: var(--c-fg);">
								<button
									type="button"
									class="btn !h-8 !min-h-0 !px-2.5 !text-xs shrink-0"
									@click="submitImportCertBundle">
									Importa
								</button>
							</div>
							<button
								type="button"
								class="btn !h-7 !min-h-0 !px-2.5 !text-[11px] w-fit"
								@click="copyLocalCertBundle">
								Copia certificato di questo PC
							</button>
						</div>

						<div
							v-if="!googleInfo || googleInfo.personal_devices.length === 0"
							class="text-xs c-muted text-center py-3 rounded-lg border border-dashed c-border">
							Nessun dispositivo personale sincronizzato.
						</div>

						<div v-else class="flex flex-col gap-1.5">
							<div
								v-for="dev in googleInfo.personal_devices"
								:key="dev.secret_id_hex"
								class="flex items-center justify-between px-3 py-2 rounded-lg border c-border"
								style="background-color: var(--c-card-bg);">
								<div class="min-w-0">
									<div class="text-xs font-semibold truncate">
										{{ dev.device_name }}
										<span class="text-[10px] font-normal c-muted ml-1">[{{ dev.source }}]</span>
									</div>
									<div v-if="dev.account_name" class="text-[11px] c-muted truncate">{{ dev.account_name }}</div>
								</div>
								<button
									type="button"
									class="btn btn-ghost !h-6 !min-h-0 !px-2 !text-[11px]"
									@click="removePersonalCert(dev.secret_id_hex)">
									Rimuovi
								</button>
							</div>
						</div>
					</div>
				</template>

				<!-- TAB 3: TEMI XML RUNTIME -->
				<template v-else-if="activeTab === 'themes'">
					<div class="flex items-center justify-between gap-2 mb-1">
						<span class="text-xs c-muted truncate" :title="themesDir">{{ themesDir }}</span>
						<div class="flex gap-1.5 shrink-0">
							<button type="button" class="btn !h-7 !min-h-0 !px-2.5 !text-xs" @click="emit('reloadThemes')">
								Ricarica
							</button>
							<button type="button" class="btn !h-7 !min-h-0 !px-2.5 !text-xs" @click="emit('openThemesDir')">
								Apri cartella
							</button>
						</div>
					</div>

					<div class="grid grid-cols-2 gap-2">
						<button
							v-for="t in themes"
							:key="t.id"
							type="button"
							class="text-left rounded-xl p-3 border transition cursor-pointer flex flex-col gap-2"
							:style="{
								backgroundColor: 'var(--c-view-bg)',
								borderColor: activeTheme === t.id ? 'var(--c-accent)' : 'var(--c-border)'
							}"
							@click="emit('selectTheme', t.id)">
							<div class="flex items-center justify-between">
								<span class="text-xs font-semibold truncate">{{ t.name }}</span>
								<span
									v-if="activeTheme === t.id"
									class="w-2 h-2 rounded-full shrink-0"
									style="background-color: var(--c-accent);" />
							</div>
							<div class="flex items-center gap-1.5">
								<span class="w-4 h-4 rounded-full border border-white/20" :style="{ backgroundColor: t.colors.window_bg || '#06041b' }" />
								<span class="w-4 h-4 rounded-full border border-white/20" :style="{ backgroundColor: t.colors.card_bg || '#16152f' }" />
								<span class="w-4 h-4 rounded-full border border-white/20" :style="{ backgroundColor: t.colors.accent || '#ffffff' }" />
								<span class="w-4 h-4 rounded-full border border-white/20" :style="{ backgroundColor: t.colors.success || '#5edb8c' }" />
							</div>
						</button>
					</div>
				</template>

				<!-- TAB 3: TRUSTED DEVICES -->
				<template v-else-if="activeTab === 'trusted'">
					<p class="text-xs c-muted mb-1">
						I trasferimenti provenienti da questi dispositivi vengono accettati automaticamente senza conferma.
					</p>

					<form class="flex gap-2 mb-2" @submit.prevent="submitTrusted">
						<input
							v-model="newDeviceName"
							type="text"
							placeholder="Nome dispositivo (es. Pixel 8, Galaxy S24…)"
							class="flex-1 rounded-xl px-3 py-2 text-xs border c-border focus:outline-none"
							style="background-color: var(--c-view-bg); color: var(--c-fg);">
						<button type="submit" class="btn btn-primary !h-9 !min-h-0 !text-xs">
							Aggiungi
						</button>
					</form>

					<div v-if="trustedDevices.length === 0" class="text-xs c-muted text-center py-6 rounded-xl border border-dashed c-border">
						Nessun dispositivo fidato configurato.
					</div>

					<div v-else class="flex flex-col gap-1.5">
						<div
							v-for="dev in trustedDevices"
							:key="dev"
							class="flex items-center justify-between px-3.5 py-2.5 rounded-xl border c-border"
							style="background-color: var(--c-view-bg);">
							<span class="text-sm font-medium truncate">{{ dev }}</span>
							<button
								type="button"
								class="btn btn-ghost !h-7 !min-h-0 !px-2 !text-xs"
								@click="emit('removeTrustedDevice', dev)">
								Rimuovi
							</button>
						</div>
					</div>
				</template>

				<!-- TAB 4: APPUNTI & GESTIONE URI -->
				<template v-else-if="activeTab === 'uri'">
					<p class="text-xs font-semibold uppercase tracking-wider c-muted px-0.5">
						Link / URI ricevuti
					</p>

					<div class="flex flex-col gap-1.5">
						<button
							v-for="opt in [
								{ id: 'ask', title: 'Manuale', desc: 'Mostra pulsanti Apri e Copia' },
								{ id: 'copy', title: 'Copia automaticamente', desc: 'Copia subito il link negli appunti' },
								{ id: 'open', title: 'Apri automaticamente', desc: 'Apri subito il link nel browser o app predefinita' }
							]"
							:key="opt.id"
							type="button"
							class="text-left rounded-xl px-3.5 py-2.5 border transition cursor-pointer flex items-center justify-between"
							:style="{
								backgroundColor: 'var(--c-view-bg)',
								borderColor: uriBehavior === opt.id ? 'var(--c-accent)' : 'var(--c-border)'
							}"
							@click="emit('setUriBehavior', opt.id)">
							<div>
								<div class="text-sm font-medium">{{ opt.title }}</div>
								<div class="text-xs c-muted">{{ opt.desc }}</div>
							</div>
							<span
								v-if="uriBehavior === opt.id"
								class="w-2.5 h-2.5 rounded-full shrink-0"
								style="background-color: var(--c-accent);" />
						</button>
					</div>

					<p class="text-xs font-semibold uppercase tracking-wider c-muted px-0.5 mt-2">
						Copia automatica negli appunti
					</p>

					<label
						class="cursor-pointer flex flex-row justify-between items-center rounded-xl px-3.5 py-3 border c-border"
						style="background-color: var(--c-view-bg);"
						@click.prevent="emit('setAutoCopyText', !autoCopyText)">
						<div>
							<div class="text-sm font-medium">Testo semplice (non URI)</div>
							<div class="text-xs c-muted">Copia subito qualsiasi testo ricevuto negli appunti</div>
						</div>
						<input type="checkbox" :checked="autoCopyText" class="cosmic-switch pointer-events-none">
					</label>

					<div
						class="rounded-xl px-3.5 py-3 border c-border flex flex-col gap-2.5"
						style="background-color: var(--c-view-bg);">
						<label
							class="cursor-pointer flex flex-row justify-between items-center"
							@click.prevent="emit('setAutoCopyFiles', !autoCopyFiles)">
							<div>
								<div class="text-sm font-medium">File ricevuti sotto una soglia</div>
								<div class="text-xs c-muted">Copia il file negli appunti (pronto per Ctrl+V)</div>
							</div>
							<input type="checkbox" :checked="autoCopyFiles" class="cosmic-switch pointer-events-none">
						</label>

						<div v-if="autoCopyFiles" class="flex items-center justify-between pt-2 border-t c-border">
							<span class="text-xs c-muted">Dimensione massima (under)</span>
							<div class="flex items-center gap-1.5">
								<input
									type="number"
									min="1"
									max="2048"
									:value="autoCopyMaxMb"
									class="w-16 rounded-lg px-2 py-1 text-xs text-center border c-border focus:outline-none"
									style="background-color: var(--c-card-bg); color: var(--c-fg);"
									@change="onMaxMbInput">
								<span class="text-xs c-muted">MB</span>
							</div>
						</div>
					</div>
				</template>
			</div>
		</div>
	</div>
</template>
