<script setup lang="ts">
import { OutboundPayload } from '@martichou/core_lib/bindings/OutboundPayload';
import { TauriVM } from '../vue_lib/helper/ParamsHelper';
import { PropType } from 'vue';

const props = defineProps({
	vm: {
		type: Object as PropType<TauriVM>,
		required: true
	}
});

const emits = defineEmits(['outboundPayload', 'discoveryRunning', 'clearSending']);

function openFilePicker() {
	props.vm.dialogOpen({
		title: "Seleziona file da inviare",
		directory: false,
		multiple: true,
	}).then(async (el) => {
		let elem;
		if (el === null) {
			return;
		}

		if (el instanceof Array) {
			if (el.length > 0 && Object.hasOwn(el[0], 'path')) {
				elem = el.map((e) => e.path);
			} else {
				elem = el;
			}
		} else {
			elem = [el];
		}

		emits('outboundPayload', {
			Files: elem
		} as OutboundPayload);
		if (!props.vm.discoveryRunning) await props.vm.invoke('start_discovery');
		emits('discoveryRunning');
	});
}
</script>

<template>
	<!-- Active outbound selection bar -->
	<div
		v-if="props.vm.outboundPayload !== undefined"
		class="c-card rounded-2xl px-4 py-3 mb-4 flex items-center justify-between gap-4">
		<div class="min-w-0">
			<p class="text-sm font-medium truncate">
				Invio {{ props.vm.outboundPayload.Files.length }} file:
				<span class="c-muted font-normal">
					{{ props.vm.outboundPayload.Files.map((f: string) => f.split('/').pop()).join(', ') }}
				</span>
			</p>
		</div>
		<button type="button" class="btn btn-danger shrink-0 active:scale-95" @click="emits('clearSending')">
			Annulla
		</button>
	</div>

	<!-- Idle centered radar + dropzone -->
	<div
		v-if="props.vm.displayedIsEmpty && props.vm.endpointsInfo.length === 0"
		class="flex-1 flex flex-col items-center justify-center gap-6">
		<div class="status-indicator">
			<div class="circle circle--animated circle-main" />
			<div class="circle circle--animated circle-secondary" />
			<div class="circle circle--animated circle-tertiary" />
		</div>

		<div
			v-if="props.vm.outboundPayload === undefined"
			class="w-full max-w-md border border-dashed rounded-2xl p-6 flex flex-col justify-center items-center transition duration-150"
			:style="{
				backgroundColor: props.vm.isDragHovering ? 'var(--c-elevated-bg)' : 'var(--c-card-bg)',
				borderColor: props.vm.isDragHovering ? 'var(--c-accent)' : 'var(--c-border)'
			}">
			<h4 class="text-sm font-medium">
				Trascina qui i file o premi Ctrl+V
			</h4>
			<button
				type="button"
				class="btn btn-primary mt-3.5 active:scale-95"
				@click="openFilePicker()">
				<svg xmlns="http://www.w3.org/2000/svg" height="17" viewBox="0 -960 960 960" width="17">
					<path d="M440-440H200v-80h240v-240h80v240h240v80H520v240h-80v-240Z" />
				</svg>
				<span>Seleziona file</span>
			</button>
		</div>
	</div>
</template>
