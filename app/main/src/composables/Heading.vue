<script setup lang="ts">
import { PropType } from 'vue';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { Visibility } from '@martichou/core_lib/bindings/Visibility';
import { TauriVM } from '../vue_lib/helper/ParamsHelper';

const props = defineProps({
	vm: {
		type: Object as PropType<TauriVM>,
		required: true
	}
});

const emit = defineEmits(['openSettings', 'invertVisibility', 'changeVisibility']);

const appWindow = getCurrentWindow();

function startDrag(e: MouseEvent) {
	if (e.buttons === 1) {
		appWindow.startDragging();
	}
}

function minimizeWindow() {
	appWindow.minimize();
}

function closeWindow() {
	appWindow.close();
}

function selectVis(v: Visibility) {
	emit('changeVisibility', v);
}
</script>

<template>
	<header
		class="flex flex-row justify-between items-center px-5 h-12 shrink-0 border-b c-border select-none"
		style="background-color: var(--c-window-bg);"
		@mousedown="startDrag">
		<h2 class="text-sm font-semibold tracking-tight truncate pr-3" style="color: var(--c-fg);">
			{{ props.vm.hostname || 'RQuickShare' }}
		</h2>

		<div class="flex items-center gap-2" @mousedown.stop>
			<!-- Visibility mode selector: Tutti | Personali | Nascosto -->
			<div
				class="flex items-center rounded-lg p-0.5 border c-border text-[11px] font-medium"
				style="background-color: var(--c-view-bg);"
				title="Modalità visibilità Quick Share (Bluetooth + Wi-Fi)">
				<button
					v-for="opt in [
						{ id: 'Visible' as Visibility, label: 'Tutti' },
						{ id: 'SelfShare' as Visibility, label: 'Personali' },
						{ id: 'Invisible' as Visibility, label: 'Nascosto' }
					]"
					:key="opt.id"
					type="button"
					class="px-2 py-0.5 rounded-md transition cursor-pointer"
					:style="(props.vm.visibility === opt.id || (opt.id === 'Visible' && props.vm.visibility === 'Temporarily'))
						? { backgroundColor: 'var(--c-accent)', color: 'var(--c-accent-fg)' }
						: { backgroundColor: 'transparent', color: 'var(--c-fg-muted)' }"
					@click="selectVis(opt.id)">
					{{ opt.label }}
				</button>
			</div>

			<button
				type="button"
				title="Impostazioni"
				class="btn btn-ghost !w-8 !h-8 !min-h-0 !p-0 rounded-lg active:scale-95"
				@click="emit('openSettings')">
				<svg xmlns="http://www.w3.org/2000/svg" height="18" viewBox="0 -960 960 960" width="18">
					<path d="m370-80-16-128q-13-5-24.5-12T307-235l-119 50L78-375l103-78q-1-7-1-13.5v-27q0-6.5 1-13.5L78-585l110-190 119 50q11-8 23-15t24-12l16-128h220l16 128q13 5 24.5 12t22.5 15l119-50 110 190-103 78q1 7 1 13.5v27q0 6.5-2 13.5l103 78-110 190-118-50q-11 8-23 15t-24 12L590-80H370Zm70-80h79l14-106q31-8 57.5-23.5T639-327l99 41 39-68-86-65q5-14 7-29.5t2-31.5q0-16-2-31.5t-7-29.5l86-65-39-68-99 42q-22-23-48.5-38.5T533-694l-13-106h-79l-14 106q-31 8-57.5 23.5T321-633l-99-41-39 68 86 64q-5 15-7 30t-2 32q0 16 2 31t7 30l-86 65 39 68 99-42q22 23 48.5 38.5T427-266l13 106Zm42-180q58 0 99-41t41-99q0-58-41-99t-99-41q-59 0-99.5 41T342-480q0 58 40.5 99t99.5 41Zm-2-140Z" />
				</svg>
			</button>

			<div class="w-px h-4 mx-0.5" style="background-color: var(--c-border);" />

			<button
				type="button"
				title="Riduci a icona"
				class="btn btn-ghost !w-7 !h-7 !min-h-0 !p-0 rounded-lg active:scale-95"
				@click="minimizeWindow">
				<svg xmlns="http://www.w3.org/2000/svg" height="16" viewBox="0 -960 960 960" width="16">
					<path d="M240-440v-80h480v80H240Z" />
				</svg>
			</button>

			<button
				type="button"
				title="Chiudi"
				class="btn btn-ghost !w-7 !h-7 !min-h-0 !p-0 rounded-lg active:scale-95"
				@click="closeWindow">
				<svg xmlns="http://www.w3.org/2000/svg" height="16" viewBox="0 -960 960 960" width="16">
					<path d="m256-200-56-56 224-224-224-224 56-56 224 224 224-224 56 56-224 224 224 224-56 56-224-224-224 224Z" />
				</svg>
			</button>
		</div>
	</header>
</template>
