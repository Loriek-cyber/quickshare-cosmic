<script setup lang="ts">
import { computed } from 'vue';

const props = withDefaults(
  defineProps<{
    value?: number;
    indeterminate?: boolean;
    size?: number;
    thickness?: number;
    ariaLabel?: string;
    showLabel?: boolean;
    completed?: boolean;
  }>(),
  {
    value: 0,
    indeterminate: false,
    size: 92,
    thickness: 7,
    ariaLabel: 'Progresso trasferimento',
    showLabel: true,
    completed: false,
  },
);

const clamped = computed(() => Math.min(100, Math.max(0, Math.round(props.value))));
const ariaValueText = computed(() => (props.indeterminate ? 'In corso' : `${clamped.value}%`));
</script>

<template>
  <div
    class="qs-ring-wrap"
    :class="{ 'is-indeterminate': indeterminate, 'is-completed': completed || (!indeterminate && clamped >= 100) }"
    :style="{
      '--ring-size': `${size}px`,
      '--ring-thickness': `${thickness}px`,
      '--value': clamped,
    }"
  >
    <!-- Semantic native progress kept visually hidden so WebKitGTK never paints a native bar -->
    <progress
      class="qs-ring-sr"
      :value="indeterminate ? undefined : clamped"
      max="100"
      :aria-label="ariaLabel"
      :aria-valuetext="ariaValueText"
    />

    <div class="qs-ring-visual" aria-hidden="true" />

    <div class="qs-ring-center" aria-hidden="true">
      <slot>
        <span v-if="showLabel && !indeterminate" class="qs-ring-pct">{{ clamped }}%</span>
      </slot>
    </div>
  </div>
</template>

<style scoped>
.qs-ring-wrap {
  position: relative;
  display: grid;
  place-items: center;
  width: var(--ring-size);
  height: var(--ring-size);
  flex-shrink: 0;
}

.qs-ring-sr {
  position: absolute;
  width: 1px;
  height: 1px;
  margin: -1px;
  padding: 0;
  border: 0;
  overflow: hidden;
  clip-path: inset(50%);
  opacity: 0;
  pointer-events: none;
}

.qs-ring-visual {
  --track-color: var(--qs-progress-track);
  --fill-color: var(--qs-progress-fill);
  width: 100%;
  height: 100%;
  border-radius: 50%;
  background: conic-gradient(
    var(--fill-color) calc(var(--value, 0) * 1%),
    var(--track-color) 0
  );
  mask-image: radial-gradient(
    transparent calc(50% - var(--ring-thickness)),
    black calc(50% - var(--ring-thickness) + 0.75px)
  );
  -webkit-mask-image: radial-gradient(
    transparent calc(50% - var(--ring-thickness)),
    black calc(50% - var(--ring-thickness) + 0.75px)
  );
  transition: --value 0s ease-out;
}

@media (prefers-reduced-motion: no-preference) {
  .qs-ring-visual {
    transition-duration: 0.35s;
  }
}

.qs-ring-wrap.is-indeterminate .qs-ring-visual {
  background: conic-gradient(
    from 0deg,
    var(--fill-color) 0% 26%,
    var(--track-color) 26% 100%
  );
}

@media (prefers-reduced-motion: no-preference) {
  .qs-ring-wrap.is-indeterminate .qs-ring-visual {
    animation: qs-ring-spin 1.15s linear infinite;
  }
}

.qs-ring-wrap.is-completed .qs-ring-visual {
  --fill-color: #16a34a;
}

@media (forced-colors: active) {
  .qs-ring-visual {
    forced-color-adjust: none;
    --fill-color: CanvasText;
    --track-color: Canvas;
  }
}

.qs-ring-center {
  position: absolute;
  inset: 0;
  display: flex;
  align-items: center;
  justify-content: center;
  pointer-events: none;
}

.qs-ring-pct {
  font-size: 16px;
  font-weight: 700;
  letter-spacing: -0.3px;
  font-variant-numeric: tabular-nums;
  color: var(--qs-text-primary);
}

@keyframes qs-ring-spin {
  to {
    transform: rotate(360deg);
  }
}
</style>
