<script setup lang="ts">
import { TauriVM } from '../vue_lib/helper/ParamsHelper';
import { PropType } from 'vue';

const props = defineProps({
	vm: {
		type: Object as PropType<TauriVM>,
		required: true
	}
});

const emits = defineEmits(['invertVisibility', 'clearSending']);
const pluralize = (n: number, s: string) => (n === 1 ? s : `${s}s`);
</script>

<template>
	<aside class="w-64 shrink-0 bg-[#0f0e27] border-r border-[#2d2c3e] p-4 flex flex-col justify-between">
		<div v-if="props.vm.outboundPayload === undefined" class="flex flex-col gap-3">
			<p class="text-[11px] font-semibold uppercase tracking-wider text-[#a6a5bf] px-1">
				Visibilità dispositivo
			</p>

			<button
				type="button"
				class="btn !w-full !justify-between !h-auto !py-3 !px-3.5 bg-[#16152f] active:scale-[0.98]"
				@click="emits('invertVisibility')">
				<span class="flex items-center gap-2.5 text-sm font-medium text-[#e7e7e7]">
					<span
						class="w-2 h-2 rounded-full shrink-0"
						:class="props.vm.visibility === 'Invisible' ? 'bg-[#a6a5bf]' : 'bg-[#5edb8c]'" />
					<span v-if="props.vm.visibility === 'Visible'">Sempre visibile</span>
					<span v-else-if="props.vm.visibility === 'Invisible'">Nascosto</span>
					<span v-else>Visibile (1 min)</span>
				</span>

				<svg
					xmlns="http://www.w3.org/2000/svg"
					height="18"
					viewBox="0 -960 960 960"
					width="18"
					class="text-[#a6a5bf] transition-transform duration-150"
					:class="{'rotate-180': props.vm.visibility === 'Invisible'}">
					<path d="M504-480 320-664l56-56 240 240-240 240-56-56 184-184Z" />
				</svg>
			</button>

			<div class="rounded-xl bg-[#16152f]/70 border border-[#2d2c3e] p-3 text-xs leading-relaxed text-[#a6a5bf]">
				<span v-if="props.vm.visibility === 'Visible'">
					I dispositivi vicini possono inviarti file. Riceverai sempre una richiesta di conferma prima di accettare.
				</span>
				<span v-else-if="props.vm.visibility === 'Invisible'">
					Nessuno può vedere il PC al momento. Se qualcuno vicino avvia Quick Share, riceverai una notifica per renderti visibile per 1 minuto.
				</span>
				<span v-else>
					Sei visibile temporaneamente a tutti i dispositivi vicini.
				</span>
			</div>
		</div>

		<div v-else class="flex flex-col justify-between h-full gap-4">
			<div class="flex flex-col gap-3">
				<p class="text-[11px] font-semibold uppercase tracking-wider text-[#a6a5bf] px-1">
					Invio in corso ({{ props.vm.outboundPayload.Files.length }} {{ pluralize(props.vm.outboundPayload.Files.length, 'file') }})
				</p>

				<div class="rounded-2xl bg-[#16152f] border border-[#2d2c3e] p-4 flex flex-col items-center gap-2.5">
					<div class="w-12 h-12 rounded-xl bg-[#1a1a35] border border-[#2d2c3e] flex items-center justify-center text-[#ffffff]">
						<svg xmlns="http://www.w3.org/2000/svg" height="24" viewBox="0 -960 960 960" width="24">
							<path d="M240-80q-33 0-56.5-23.5T160-160v-640q0-33 23.5-56.5T240-880h320l240 240v480q0 33-23.5 56.5T720-80H240Zm280-520v-200H240v640h480v-440H520ZM240-800v200-200 640-640Z" />
						</svg>
					</div>
					<div class="w-full flex flex-col gap-1 max-h-36 overflow-y-auto">
						<p
							v-for="f in props.vm.outboundPayload.Files"
							:key="f"
							class="text-xs text-[#e7e7e7] text-center truncate px-1">
							{{ f.split('/').pop() }}
						</p>
					</div>
				</div>

				<p class="text-xs leading-relaxed text-[#a6a5bf] px-1">
					Assicurati che entrambi i dispositivi siano sbloccati, vicini e con Bluetooth e Quick Share attivi.
				</p>
			</div>

			<button
				type="button"
				class="btn btn-danger !w-full active:scale-[0.98]"
				@click="emits('clearSending')">
				Annulla invio
			</button>
		</div>

		<div v-if="props.vm.outboundPayload === undefined" class="rounded-xl bg-[#16152f]/50 border border-[#2d2c3e]/70 px-3 py-2.5 text-[11px] text-[#a6a5bf] flex items-center gap-2">
			<span class="w-2 h-2 rounded-full bg-[#5edb8c] shrink-0" />
			<span>In ascolto su rete locale e Bluetooth BLE</span>
		</div>
	</aside>
</template>
