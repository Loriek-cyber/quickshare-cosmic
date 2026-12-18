<script setup lang="ts">
import { computed, ref, type PropType } from 'vue';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { invoke } from '@tauri-apps/api/core';
import { open } from '@tauri-apps/plugin-shell';
import { getThemeAssets } from '@design/assets';
import SettingsSidebar from '@design/components/SettingsSidebar.vue';
import ThemePreviewCard from '@design/components/ThemePreviewCard.vue';
import ToggleSwitch from '@design/components/ToggleSwitch.vue';
import UriHandlerModal from '@design/components/UriHandlerModal.vue';
import WindowBar from '@design/components/WindowBar.vue';
import {
	DEFAULT_URI_RULES,
	type ResolvedTheme,
	type SettingsSection,
	type ThemePreference,
	type UriRule,
} from '@design/types/design';
import { useI18nStore, useThemeStore, utils } from '../vue_lib';
import type { TauriVM } from '../vue_lib/helper/ParamsHelper';

const props = defineProps({
	vm: {
		type: Object as PropType<TauriVM>,
		required: true,
	},
	resolvedTheme: {
		type: String as PropType<ResolvedTheme>,
		required: true,
	},
	themePreference: {
		type: String as PropType<ThemePreference>,
		required: true,
	},
	deviceName: {
		type: String,
		required: true,
	},
	trustedDevices: {
		type: Array as PropType<string[]>,
		required: true,
	},
	uriBehavior: {
		type: String as PropType<'ask' | 'copy' | 'open'>,
		required: true,
	},
	autoCopyText: {
		type: Boolean,
		required: true,
	},
	autoCopyFiles: {
		type: Boolean,
		required: true,
	},
	autoCopyMaxMb: {
		type: Number,
		required: true,
	},
	autoClearMinutes: {
		type: Number,
		required: true,
	},
});

const emit = defineEmits<{
	close: [];
	'open-rename': [];
	'set-theme-preference': [value: ThemePreference];
	'set-xml-theme': [id: string];
	'set-language': [code: string];
	'add-trusted-device': [name: string];
	'remove-trusted-device': [name: string];
	'set-uri-behavior': [mode: 'ask' | 'copy' | 'open'];
	'set-auto-copy-text': [value: boolean];
	'set-auto-copy-files': [value: boolean];
	'set-auto-copy-max-mb': [value: number];
	'set-auto-clear-minutes': [value: number];
}>();

const i18n = useI18nStore();
const themeStore = useThemeStore();

const activeSection = ref<SettingsSection>('general');
const uriModalOpen = ref(false);
const newDeviceName = ref('');
const uriRules = ref<UriRule[]>(DEFAULT_URI_RULES.map((r) => ({ ...r, options: [...r.options] })));

const appWindow = getCurrentWindow();
const assets = computed(() => getThemeAssets(props.resolvedTheme));

const themeLabel = computed(() => {
	const modeText =
		props.themePreference === 'dark'
			? i18n.t('theme.dark')
			: props.themePreference === 'system'
				? i18n.t('theme.system')
				: i18n.t('theme.light');
	const xmlName = themeStore.activeTheme?.name;
	return xmlName ? `${xmlName} · ${modeText}` : modeText;
});

const downloadFolderLabel = computed(() => {
	const raw = props.vm.downloadPath;
	if (!raw) return 'Download';
	const parts = raw.replace(/\/+$/, '').split('/');
	return parts[parts.length - 1] || raw;
});

const limitOptions = computed(() => {
	const base = [5, 10, 25, 50, 100];
	if (!base.includes(props.autoCopyMaxMb)) {
		return [...base, props.autoCopyMaxMb].sort((a, b) => a - b);
	}
	return base;
});

function startDrag(e: MouseEvent) {
	if (e.buttons === 1) {
		appWindow.startDragging();
	}
}

function openDownloadPicker() {
	props.vm
		.dialogOpen({
			title: i18n.t('dialog.select_folder'),
			directory: true,
			multiple: false,
		})
		.then(async (el) => {
			if (el === null) return;
			await utils.setDownloadPath(props.vm, el as string);
		});
}

async function openThemesFolder() {
	try {
		const dir = await invoke<string>('get_themes_dir');
		await open(dir);
	} catch (e) {
		console.error('Failed to open themes folder', e);
	}
}

async function openLanguagesFolder() {
	try {
		const dir = await invoke<string>('get_languages_dir');
		await open(dir);
	} catch (e) {
		console.error('Failed to open languages folder', e);
	}
}

async function reloadThemes() {
	await themeStore.loadThemes();
}

function submitTrusted() {
	const name = newDeviceName.value.trim();
	if (!name) return;
	emit('add-trusted-device', name);
	newDeviceName.value = '';
}
</script>

<template>
	<div
		v-if="vm.settingsOpen"
		class="qs-settings-root"
		:data-theme="resolvedTheme">
		<WindowBar
			mode="settings"
			:theme="resolvedTheme"
			:device-name="deviceName"
			:title="i18n.t('window.settings')"
			@mousedown="startDrag"
			@close="appWindow.close()"
			@minimize="appWindow.minimize()"
			@maximize="appWindow.toggleMaximize()" />

		<div class="qs-settings-body">
			<SettingsSidebar
				:active-section="activeSection"
				:theme="resolvedTheme"
				@update:active-section="activeSection = $event" />

			<!-- SECTION 1: GENERALI -->
			<main v-if="activeSection === 'general'" class="qs-settings-main">
				<div class="qs-settings-scroll">
					<header class="qs-settings-header">
						<h1 class="qs-settings-header__title">{{ i18n.t('settings.general_title') }}</h1>
						<p class="qs-settings-header__subtitle">
							{{ i18n.t('settings.general_sub') }}
						</p>
					</header>

					<div class="qs-card-row">
						<div class="qs-row-copy">
							<span class="qs-row-title qs-row-title--strong">{{ i18n.t('settings.device_name') }}</span>
							<span class="qs-row-desc">{{ i18n.t('settings.device_name_desc') }}</span>
						</div>
						<div class="qs-row-right">
							<span class="qs-row-value">{{ deviceName }}</span>
							<button type="button" class="qs-btn-outline-sm" @click="emit('open-rename')">
								{{ i18n.t('settings.rename_btn') }}
							</button>
						</div>
					</div>

					<section class="qs-group">
						<h2 class="qs-group__heading">{{ i18n.t('settings.appearance_heading') }}</h2>
						<div class="qs-card-stack">
							<button
								type="button"
								class="qs-stack-row qs-stack-row--clickable"
								@click="activeSection = 'themes'">
								<span class="qs-row-title qs-row-title--lg">{{ i18n.t('settings.theme_row') }}</span>
								<span class="qs-fake-select">
									<span class="qs-fake-select__text">{{ themeLabel }}</span>
									<img :src="assets.chevronDown" alt="" width="15" height="15">
								</span>
							</button>

							<div class="qs-stack-divider" />

							<div class="qs-stack-row qs-stack-row--tall">
								<div class="qs-row-copy">
									<span class="qs-row-title">{{ i18n.t('settings.language_row') }}</span>
									<span class="qs-row-desc">{{ i18n.t('settings.language_desc') }}</span>
								</div>
								<div class="qs-row-right">
									<button
										type="button"
										class="qs-btn-outline-sm"
										@click="openLanguagesFolder">
										{{ i18n.t('settings.open_languages_folder') }}
									</button>
									<div class="qs-lang-select">
										<select
											class="qs-lang-select__input"
											:value="i18n.currentCode"
											:aria-label="i18n.t('settings.language_row')"
											@change="emit('set-language', ($event.target as HTMLSelectElement).value)">
											<option
												v-for="lang in i18n.languages"
												:key="lang.code"
												:value="lang.code">
												{{ lang.name }}
											</option>
										</select>
										<img :src="assets.chevronDown" alt="" width="14" height="14" class="qs-lang-select__chevron">
									</div>
								</div>
							</div>
						</div>
					</section>

					<section class="qs-group">
						<h2 class="qs-group__heading">{{ i18n.t('settings.received_heading') }}</h2>
						<div class="qs-card-stack">
							<div class="qs-stack-row qs-stack-row--tall">
								<div class="qs-row-copy">
									<span class="qs-row-title">{{ i18n.t('settings.direct_copy_limit') }}</span>
									<span class="qs-row-desc">
										{{ i18n.t('settings.direct_copy_desc') }}
									</span>
								</div>
								<div class="qs-number-select">
									<select
										class="qs-number-select__input"
										:value="autoCopyMaxMb"
										:aria-label="i18n.t('settings.direct_copy_limit')"
										@change="emit('set-auto-copy-max-mb', Number(($event.target as HTMLSelectElement).value))">
										<option v-for="mb in limitOptions" :key="mb" :value="mb">
											{{ mb }}
										</option>
									</select>
									<span class="qs-number-select__unit">MB</span>
								</div>
							</div>

							<div class="qs-stack-divider" />

							<div class="qs-stack-row">
								<span class="qs-row-title">{{ i18n.t('settings.save_folder') }}</span>
								<button
									type="button"
									class="qs-folder-btn"
									:title="vm.downloadPath ?? i18n.t('settings.default_downloads')"
									@click="openDownloadPicker">
									<span class="qs-folder-btn__text">{{ downloadFolderLabel }}</span>
									<img :src="assets.chevronDown" alt="" width="15" height="15">
								</button>
							</div>

							<div class="qs-stack-divider" />

							<div class="qs-stack-row">
								<span class="qs-row-title">{{ i18n.t('settings.auto_copy_files') }}</span>
								<ToggleSwitch
									:model-value="autoCopyFiles"
									:theme="resolvedTheme"
									:aria-label="i18n.t('settings.auto_copy_files')"
									@update:model-value="emit('set-auto-copy-files', $event)" />
							</div>

							<div class="qs-stack-divider" />

							<div class="qs-stack-row">
								<span class="qs-row-title">{{ i18n.t('settings.keep_background') }}</span>
								<ToggleSwitch
									:model-value="!vm.realclose"
									:theme="resolvedTheme"
									:aria-label="i18n.t('settings.keep_background')"
									@update:model-value="utils.setRealClose(vm, !$event)" />
							</div>
						</div>
					</section>

					<section class="qs-group">
						<h2 class="qs-group__heading">{{ i18n.t('settings.clipboard_heading') }}</h2>
						<div class="qs-card-stack">
							<div class="qs-stack-row">
								<span class="qs-row-title">{{ i18n.t('settings.auto_copy_text') }}</span>
								<ToggleSwitch
									:model-value="autoCopyText"
									:theme="resolvedTheme"
									:aria-label="i18n.t('settings.auto_copy_text')"
									@update:model-value="emit('set-auto-copy-text', $event)" />
							</div>

							<div class="qs-stack-divider" />

							<div class="qs-stack-row">
								<span class="qs-row-title">{{ i18n.t('settings.auto_clear_10m') }}</span>
								<ToggleSwitch
									:model-value="autoClearMinutes > 0"
									:theme="resolvedTheme"
									:aria-label="i18n.t('settings.auto_clear_10m')"
									@update:model-value="emit('set-auto-clear-minutes', $event ? 10 : 0)" />
							</div>

							<div class="qs-stack-divider" />

							<div class="qs-stack-row">
								<span class="qs-row-title">{{ i18n.t('settings.autostart') }}</span>
								<ToggleSwitch
									:model-value="vm.autostart"
									:theme="resolvedTheme"
									:aria-label="i18n.t('settings.autostart')"
									@update:model-value="utils.setAutoStart(vm, $event)" />
							</div>

							<div class="qs-stack-divider" />

							<div class="qs-stack-row">
								<span class="qs-row-title">{{ i18n.t('settings.start_minimized') }}</span>
								<ToggleSwitch
									:model-value="vm.startminimized"
									:theme="resolvedTheme"
									:aria-label="i18n.t('settings.start_minimized')"
									@update:model-value="utils.setStartMinimized(vm, $event)" />
							</div>
						</div>
					</section>
				</div>

				<footer class="qs-settings-footer">
					<button type="button" class="qs-btn-footer-secondary" @click="uriModalOpen = true">
						{{ i18n.t('settings.manage_uri') }}
					</button>
					<button type="button" class="qs-btn-footer-primary" @click="emit('close')">
						{{ i18n.t('settings.close') }}
					</button>
				</footer>
			</main>

			<!-- SECTION 2: TEMI -->
			<main v-else-if="activeSection === 'themes'" class="qs-settings-main">
				<div class="qs-settings-scroll qs-themes-content">
					<header class="qs-settings-header">
						<h1 class="qs-settings-header__title">{{ i18n.t('settings.themes_title') }}</h1>
					</header>

					<section class="qs-group">
						<h2 class="qs-group__heading">{{ i18n.t('settings.themes_mode_heading') }}</h2>
						<div class="qs-themes-grid" role="radiogroup" :aria-label="i18n.t('theme.select_aria')">
							<ThemePreviewCard
								v-for="opt in (['light', 'dark', 'system'] as ThemePreference[])"
								:key="opt"
								:option="opt"
								:selected="themePreference === opt"
								:theme="resolvedTheme"
								@select="emit('set-theme-preference', $event)" />
						</div>
					</section>

					<section class="qs-group qs-xml-themes-section">
						<div class="qs-xml-themes-header">
							<div>
								<h2 class="qs-group__heading">{{ i18n.t('settings.themes_xml_heading') }}</h2>
								<p class="qs-row-desc">{{ i18n.t('settings.themes_xml_sub') }}</p>
							</div>
							<div class="qs-row-right">
								<button type="button" class="qs-btn-outline-sm" @click="reloadThemes">
									{{ i18n.t('settings.themes_reload') }}
								</button>
								<button type="button" class="qs-btn-outline-sm" @click="openThemesFolder">
									{{ i18n.t('settings.themes_open_folder') }}
								</button>
							</div>
						</div>

						<div class="qs-xml-grid" role="radiogroup" :aria-label="i18n.t('settings.themes_xml_heading')">
							<button
								v-for="tdef in themeStore.themes"
								:key="tdef.id"
								type="button"
								role="radio"
								class="qs-xml-card"
								:class="{ 'is-selected': themeStore.activeThemeId === tdef.id }"
								:aria-checked="themeStore.activeThemeId === tdef.id"
								@click="emit('set-xml-theme', tdef.id)">
								<div class="qs-xml-preview" aria-hidden="true">
									<div
										class="qs-xml-half"
										:style="{ backgroundColor: tdef.light.bg_window || '#ffffff' }">
										<span
											class="qs-xml-surface"
											:style="{
												backgroundColor: tdef.light.bg_surface || '#fafafa',
												borderColor: tdef.light.border || '#dedede',
											}">
											<span
												class="qs-xml-bar"
												:style="{ backgroundColor: tdef.light.text_primary || '#171717' }" />
											<span
												class="qs-xml-pill"
												:style="{ backgroundColor: tdef.light.btn_primary_bg || '#1c1c1c' }" />
										</span>
									</div>
									<div
										class="qs-xml-half"
										:style="{ backgroundColor: tdef.dark.bg_window || '#101010' }">
										<span
											class="qs-xml-surface"
											:style="{
												backgroundColor: tdef.dark.bg_surface || '#181818',
												borderColor: tdef.dark.border || '#353535',
											}">
											<span
												class="qs-xml-bar"
												:style="{ backgroundColor: tdef.dark.text_primary || '#f5f5f5' }" />
											<span
												class="qs-xml-pill"
												:style="{ backgroundColor: tdef.dark.btn_primary_bg || '#f2f2f2' }" />
										</span>
									</div>
								</div>

								<div class="qs-xml-card__footer">
									<span class="qs-xml-card__name">{{ tdef.name }}</span>
									<span class="qs-xml-card__file">{{ tdef.id }}.xml</span>
								</div>
							</button>
						</div>
					</section>
				</div>

				<footer class="qs-settings-footer qs-settings-footer--end">
					<button type="button" class="qs-btn-footer-primary" @click="emit('close')">
						{{ i18n.t('settings.close') }}
					</button>
				</footer>
			</main>

			<!-- SECTION 3: DISPOSITIVI FIDATI -->
			<main v-else class="qs-settings-main">
				<div class="qs-settings-scroll qs-trusted-content">
					<header class="qs-settings-header">
						<h1 class="qs-settings-header__title">{{ i18n.t('settings.trusted_title') }}</h1>
						<p class="qs-settings-header__subtitle">
							{{ i18n.t('settings.trusted_sub') }}
						</p>
					</header>

					<form class="qs-trusted-form" @submit.prevent="submitTrusted">
						<input
							v-model="newDeviceName"
							type="text"
							:placeholder="i18n.t('settings.trusted_placeholder')"
							class="qs-trusted-input">
						<button type="submit" class="qs-btn-footer-primary">
							{{ i18n.t('settings.trusted_add') }}
						</button>
					</form>

					<h2 class="qs-group__heading">{{ i18n.t('settings.trusted_heading') }}</h2>

					<div v-if="trustedDevices.length > 0" class="qs-card-stack">
						<template v-for="(dev, index) in trustedDevices" :key="dev">
							<div v-if="index > 0" class="qs-stack-divider" />
							<div class="qs-trusted-row">
								<span class="qs-trusted-row__icon">
									<img :src="assets.deviceLaptop" alt="" width="20" height="20">
								</span>
								<div class="qs-trusted-row__meta">
									<span class="qs-trusted-row__name">{{ dev }}</span>
									<span class="qs-trusted-row__sub">{{ i18n.t('settings.trusted_item_sub') }}</span>
								</div>
								<button
									type="button"
									class="qs-trusted-remove-btn"
									@click="emit('remove-trusted-device', dev)">
									{{ i18n.t('settings.trusted_remove') }}
								</button>
							</div>
						</template>
					</div>

					<div v-else class="qs-trusted-empty">
						{{ i18n.t('settings.trusted_empty') }}
					</div>
				</div>

				<footer class="qs-settings-footer qs-settings-footer--end">
					<button type="button" class="qs-btn-footer-primary" @click="emit('close')">
						{{ i18n.t('settings.close') }}
					</button>
				</footer>
			</main>
		</div>

		<UriHandlerModal
			v-if="uriModalOpen"
			:rules="uriRules"
			:theme="resolvedTheme"
			@update:rules="uriRules = $event"
			@close="uriModalOpen = false" />
	</div>
</template>

<style scoped>
.qs-settings-root {
	position: absolute;
	inset: 0;
	z-index: 25;
	display: flex;
	flex-direction: column;
	background-color: var(--qs-bg-window);
	color: var(--qs-text-primary);
	font-family: var(--qs-font-sans);
}

.qs-settings-body {
	display: flex;
	flex: 1;
	min-height: 0;
}

.qs-settings-main {
	flex: 1;
	min-width: 0;
	display: flex;
	flex-direction: column;
	justify-content: space-between;
}

.qs-settings-scroll {
	flex: 1;
	min-height: 0;
	overflow-y: auto;
	display: flex;
	flex-direction: column;
	gap: 10px;
	padding: 20px 32px 16px;
}

.qs-settings-header {
	margin-bottom: 4px;
}

.qs-settings-header__title {
	margin: 0;
	font-size: 32px;
	font-weight: 600;
	line-height: 42px;
	letter-spacing: -1px;
	color: var(--qs-text-primary);
}

.qs-settings-header__subtitle {
	margin: 2px 0 0;
	font-size: 14px;
	font-weight: 400;
	line-height: 19px;
	color: var(--qs-text-secondary);
}

.qs-group {
	display: flex;
	flex-direction: column;
	gap: 4px;
}

.qs-group__heading {
	margin: 4px 0 2px;
	font-size: 11px;
	font-weight: 700;
	line-height: 15px;
	letter-spacing: 0.95px;
	color: var(--qs-text-secondary);
}

.qs-card-row {
	display: flex;
	align-items: center;
	justify-content: space-between;
	min-height: 46px;
	width: 100%;
	padding: 6px 12px 6px 14px;
	background-color: var(--qs-bg-surface);
	border: 1px solid var(--qs-border);
	border-radius: var(--qs-radius-group);
	text-align: left;
}

.qs-card-stack {
	display: flex;
	flex-direction: column;
	background-color: var(--qs-bg-surface);
	border: 1px solid var(--qs-border);
	border-radius: var(--qs-radius-group);
}

.qs-stack-row {
	display: flex;
	align-items: center;
	justify-content: space-between;
	gap: 12px;
	min-height: 36px;
	padding: 5px 17px 5px 14px;
	background: transparent;
	border: 0;
	width: 100%;
	text-align: left;
}

.qs-stack-row--clickable {
	min-height: 44px;
	cursor: pointer;
}

.qs-stack-row--clickable:hover {
	background-color: var(--qs-bg-control);
	border-radius: var(--qs-radius-group) var(--qs-radius-group) 0 0;
}

.qs-stack-row--tall {
	min-height: 46px;
}

.qs-stack-divider {
	height: 1px;
	margin: 0 14px;
	background-color: var(--qs-border);
}

.qs-row-copy {
	display: flex;
	flex-direction: column;
	gap: 1px;
}

.qs-row-title {
	font-size: 13px;
	font-weight: 500;
	line-height: 17px;
	color: var(--qs-text-primary);
}

.qs-row-title--strong {
	font-weight: 600;
}

.qs-row-title--lg {
	font-size: 14px;
	font-weight: 600;
	line-height: 19px;
}

.qs-row-desc {
	margin: 0;
	font-size: 11px;
	font-weight: 400;
	line-height: 15px;
	color: var(--qs-text-muted);
}

.qs-row-right {
	display: flex;
	align-items: center;
	gap: 10px;
}

.qs-row-value {
	font-size: 13px;
	font-weight: 500;
	color: var(--qs-text-primary);
}

.qs-btn-outline-sm {
	height: 28px;
	padding: 0 12px;
	border-radius: 7px;
	border: 1px solid var(--qs-border);
	background-color: var(--qs-bg-surface-elevated);
	color: var(--qs-text-primary);
	font-size: 12px;
	font-weight: 500;
	cursor: pointer;
}

.qs-btn-outline-sm:hover {
	border-color: var(--qs-border-strong);
}

.qs-fake-select {
	display: inline-flex;
	align-items: center;
	justify-content: space-between;
	gap: 8px;
	min-width: 148px;
	max-width: 220px;
	height: 31px;
	padding: 0 10px;
	border-radius: 8px;
	border: 1px solid var(--qs-border);
	background-color: var(--qs-bg-surface-elevated);
	font-size: 12px;
	font-weight: 500;
	color: var(--qs-text-primary);
}

.qs-fake-select__text {
	overflow: hidden;
	text-overflow: ellipsis;
	white-space: nowrap;
}

.qs-lang-select {
	position: relative;
	display: inline-flex;
	align-items: center;
	min-width: 124px;
	height: 28px;
	border-radius: 7px;
	border: 1px solid var(--qs-border);
	background-color: var(--qs-bg-surface-elevated);
}

.qs-lang-select__input {
	width: 100%;
	height: 100%;
	padding: 0 26px 0 10px;
	border: 0;
	background: transparent;
	color: var(--qs-text-primary);
	font-family: inherit;
	font-size: 12px;
	font-weight: 600;
	appearance: none;
	cursor: pointer;
	outline: none;
}

.qs-lang-select__chevron {
	position: absolute;
	right: 8px;
	pointer-events: none;
}

.qs-number-select {
	display: inline-flex;
	align-items: center;
	justify-content: space-between;
	width: 91px;
	height: 27px;
	padding: 0 9px;
	border-radius: 7px;
	border: 1px solid var(--qs-border);
	background-color: var(--qs-bg-surface-elevated);
}

.qs-number-select__input {
	width: 44px;
	border: 0;
	background: transparent;
	color: var(--qs-text-primary);
	font-family: inherit;
	font-size: 12px;
	font-weight: 600;
	appearance: none;
	cursor: pointer;
	outline: none;
}

.qs-number-select__unit {
	font-size: 11px;
	font-weight: 500;
	color: var(--qs-text-secondary);
}

.qs-folder-btn {
	display: inline-flex;
	align-items: center;
	justify-content: space-between;
	gap: 8px;
	min-width: 132px;
	max-width: 220px;
	height: 27px;
	padding: 0 10px;
	border-radius: 8px;
	border: 1px solid var(--qs-border);
	background-color: var(--qs-bg-surface-elevated);
	color: var(--qs-text-primary);
	font-size: 12px;
	font-weight: 500;
	cursor: pointer;
}

.qs-folder-btn__text {
	overflow: hidden;
	text-overflow: ellipsis;
	white-space: nowrap;
}

.qs-themes-grid {
	display: flex;
	flex-wrap: wrap;
	gap: 12px;
}

.qs-xml-themes-section {
	margin-top: 12px;
	gap: 10px;
}

.qs-xml-themes-header {
	display: flex;
	align-items: flex-end;
	justify-content: space-between;
	gap: 12px;
	flex-wrap: wrap;
}

.qs-xml-grid {
	display: grid;
	grid-template-columns: repeat(auto-fill, minmax(170px, 1fr));
	gap: 12px;
}

.qs-xml-card {
	display: flex;
	flex-direction: column;
	gap: 8px;
	padding: 10px;
	border-radius: var(--qs-radius-panel);
	border: 1px solid var(--qs-border);
	background-color: var(--qs-bg-surface);
	cursor: pointer;
	text-align: left;
	transition: border-color 0.15s ease;
}

.qs-xml-card:hover {
	border-color: var(--qs-border-strong);
}

.qs-xml-card.is-selected {
	border: 1.5px solid var(--qs-border-strong);
}

.qs-xml-preview {
	display: grid;
	grid-template-columns: 1fr 1fr;
	height: 62px;
	border-radius: 8px;
	overflow: hidden;
	border: 1px solid var(--qs-border);
}

.qs-xml-half {
	display: flex;
	align-items: center;
	justify-content: center;
	padding: 7px;
}

.qs-xml-surface {
	width: 100%;
	height: 100%;
	border-radius: 6px;
	border: 1px solid;
	padding: 6px;
	display: flex;
	flex-direction: column;
	justify-content: space-between;
}

.qs-xml-bar {
	display: block;
	width: 70%;
	height: 5px;
	border-radius: 3px;
	opacity: 0.85;
}

.qs-xml-pill {
	display: block;
	width: 46%;
	height: 8px;
	border-radius: 4px;
}

.qs-xml-card__footer {
	display: flex;
	align-items: baseline;
	justify-content: space-between;
	gap: 6px;
}

.qs-xml-card__name {
	font-size: 13px;
	font-weight: 600;
	color: var(--qs-text-primary);
}

.qs-xml-card__file {
	font-size: 10px;
	color: var(--qs-text-secondary);
}

.qs-trusted-form {
	display: flex;
	gap: 10px;
	margin: 4px 0 8px;
}

.qs-trusted-input {
	flex: 1;
	height: 34px;
	padding: 0 12px;
	border-radius: 8px;
	border: 1px solid var(--qs-border);
	background-color: var(--qs-bg-surface);
	color: var(--qs-text-primary);
	font-family: inherit;
	font-size: 13px;
	outline: none;
}

.qs-trusted-input:focus {
	border-color: var(--qs-border-strong);
}

.qs-trusted-row {
	display: flex;
	align-items: center;
	gap: 12px;
	min-height: 68px;
	padding: 12px 17px 12px 13px;
}

.qs-trusted-row__icon {
	display: flex;
	align-items: center;
	justify-content: center;
	width: 38px;
	height: 38px;
	flex-shrink: 0;
	border-radius: 10px;
	background-color: var(--qs-bg-icon-badge);
}

.qs-trusted-row__meta {
	flex: 1;
	min-width: 0;
	display: flex;
	flex-direction: column;
	gap: 3px;
}

.qs-trusted-row__name {
	font-size: 14px;
	font-weight: 600;
	line-height: 19px;
	color: var(--qs-text-primary);
}

.qs-trusted-row__sub {
	font-size: 12px;
	font-weight: 400;
	line-height: 16px;
	color: var(--qs-text-secondary);
}

.qs-trusted-remove-btn {
	width: 79px;
	height: 32px;
	border-radius: var(--qs-radius-sm);
	border: 1px solid var(--qs-border);
	background-color: var(--qs-btn-secondary-bg);
	color: var(--qs-btn-secondary-text);
	font-size: 12px;
	font-weight: 600;
	cursor: pointer;
}

.qs-trusted-empty {
	padding: 20px 16px;
	border-radius: var(--qs-radius-group);
	border: 1px solid var(--qs-border);
	background-color: var(--qs-bg-surface);
	font-size: 13px;
	color: var(--qs-text-secondary);
}

.qs-settings-footer {
	display: flex;
	align-items: center;
	justify-content: space-between;
	padding: 11px 32px 12px;
	border-top: 1px solid var(--qs-border);
	flex-shrink: 0;
}

.qs-settings-footer--end {
	justify-content: flex-end;
}

.qs-btn-footer-secondary {
	width: 136px;
	height: 34px;
	border-radius: var(--qs-radius-sm);
	border: 1px solid var(--qs-border);
	background-color: var(--qs-btn-secondary-bg);
	color: var(--qs-btn-secondary-text);
	font-size: 12px;
	font-weight: 600;
	cursor: pointer;
}

.qs-btn-footer-primary {
	width: 95px;
	height: 34px;
	border-radius: var(--qs-radius-sm);
	border: 0;
	background-color: var(--qs-btn-primary-bg);
	color: var(--qs-btn-primary-text);
	font-size: 12px;
	font-weight: 600;
	cursor: pointer;
}
</style>
