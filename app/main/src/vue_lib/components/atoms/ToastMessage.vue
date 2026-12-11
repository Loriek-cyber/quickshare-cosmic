<script lang="ts" setup>
import { PropType } from 'vue';
import { ToastType } from '../../types';

defineProps({
	id: {
		type: Number,
		required: true,
	},
	type: {
		type: String as PropType<ToastType>,
		default: ToastType.Success,
	},
	message: {
		type: String,
		required: true,
	},
});
</script>

<template>
	<div
		class="w-full px-4 py-2.5 rounded-xl shadow-xl border text-xs font-medium backdrop-blur-md"
		:style="{
			backgroundColor: 'var(--c-card-bg)',
			borderColor: type === ToastType.Error ? 'var(--c-error)' : type === ToastType.Success ? 'var(--c-success)' : 'var(--c-border)',
			color: type === ToastType.Error ? 'var(--c-error)' : type === ToastType.Success ? 'var(--c-success)' : 'var(--c-fg)'
		}">
		<span>{{ message }}</span>
	</div>
</template>
