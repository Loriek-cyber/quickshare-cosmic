<script setup lang="ts">
import { computed } from 'vue';
import { getThemeAssets } from '../assets';
import FileTypeIcon from './FileTypeIcon.vue';
import type { QueuedFile, ResolvedTheme } from '../types/design';

const props = withDefaults(
  defineProps<{
    variant?: 'idle' | 'single' | 'multi';
    theme?: ResolvedTheme;
    singleLabel?: string;
    file?: QueuedFile;
    files?: QueuedFile[];
    active?: boolean;
  }>(),
  {
    variant: 'idle',
    theme: 'light',
    singleLabel: 'FILE',
    file: undefined,
    files: () => [],
    active: false,
  },
);

const assets = computed(() => getThemeAssets(props.theme));

interface PileCard {
  id: string;
  extension: string;
  previewUrl?: string;
  name: string;
  style: Record<string, string>;
}

// Organic, slightly irregular pile offsets & rotations on top of the upload symbol
const PILE_SLOTS = [
  { x: -16, y: -12, rot: -13, z: 1 },
  { x: 15, y: -8, rot: 11, z: 2 },
  { x: -6, y: 5, rot: -5, z: 3 },
  { x: 9, y: 10, rot: 7, z: 4 },
];

const pileCards = computed<PileCard[]>(() => {
  const source = props.files.slice(0, 4);
  if (source.length === 0) {
    return [
      { id: 'f-1', extension: 'PDF', name: 'File 1', style: slotStyle(0) },
      { id: 'f-2', extension: 'MP4', name: 'File 2', style: slotStyle(1) },
      { id: 'f-3', extension: 'ZIP', name: 'File 3', style: slotStyle(2) },
    ];
  }
  return source.map((f, idx) => ({
    id: f.id,
    extension: f.extension || 'FILE',
    previewUrl: f.previewUrl,
    name: f.name,
    style: slotStyle(idx, f.name),
  }));
});

function hashJitter(seed: string): number {
  let h = 0;
  for (let i = 0; i < seed.length; i += 1) {
    h = (h * 31 + seed.charCodeAt(i)) | 0;
  }
  return ((Math.abs(h) % 9) - 4); // -4..+4
}

function slotStyle(idx: number, seed = ''): Record<string, string> {
  const slot = PILE_SLOTS[idx % PILE_SLOTS.length];
  const jitter = seed ? hashJitter(seed) : 0;
  const x = slot.x + Math.round(jitter * 0.7);
  const y = slot.y + Math.round(jitter * 0.5);
  const rot = slot.rot + jitter;
  return {
    transform: `translate(${x}px, ${y}px) rotate(${rot}deg)`,
    zIndex: String(slot.z),
  };
}
</script>

<template>
  <!-- Idle: clean upload symbol with soft ambient aurora & cast shadow -->
  <div v-if="variant === 'idle'" class="qs-upload-stage qs-upload-stage--idle" aria-hidden="true">
    <div class="qs-aurora" :class="{ 'is-active': active }" />
    <div class="qs-cast-shadow qs-cast-shadow--idle" />
    <div class="qs-upload-symbol">
      <img :src="assets.radarUpload" alt="" width="28" height="28" />
    </div>
  </div>

  <!-- Single file: focused single file tile only, no clutter -->
  <div v-else-if="variant === 'single'" class="qs-upload-stage qs-upload-stage--single" aria-hidden="true">
    <div class="qs-aurora is-active" />
    <div class="qs-cast-shadow qs-cast-shadow--single" />
    <div class="qs-pile-card qs-pile-card--solo">
      <slot name="single-icon">
        <FileTypeIcon :file-name="file?.name" :extension="file?.extension || singleLabel" :size="26" />
        <span class="qs-pile-card__ext">{{ file?.extension || singleLabel }}</span>
      </slot>
    </div>
  </div>

  <!-- Multiple files: piled organically on top of the upload symbol with shadow cast underneath -->
  <div v-else class="qs-upload-stage qs-upload-stage--multi" aria-hidden="true">
    <div class="qs-aurora is-active" />
    <div class="qs-cast-shadow qs-cast-shadow--multi" />

    <div class="qs-upload-symbol qs-upload-symbol--base">
      <img :src="assets.radarCompactUpload" alt="" width="20" height="20" />
    </div>

    <div class="qs-pile-stack">
      <div
        v-for="card in pileCards"
        :key="card.id"
        class="qs-pile-card"
        :class="{ 'has-preview': Boolean(card.previewUrl) }"
        :style="card.style"
      >
        <img
          v-if="card.previewUrl"
          :src="card.previewUrl"
          alt=""
          class="qs-pile-card__thumb"
        />
        <template v-else>
          <slot name="pile-icon" :file="card">
            <FileTypeIcon :file-name="card.name" :extension="card.extension" :size="20" />
            <span class="qs-pile-card__ext">{{ card.extension }}</span>
          </slot>
        </template>
      </div>
    </div>
  </div>
</template>

<style scoped>
.qs-upload-stage {
  position: relative;
  display: flex;
  align-items: center;
  justify-content: center;
  flex-shrink: 0;
}

.qs-upload-stage--idle {
  width: 148px;
  height: 136px;
}

.qs-upload-stage--single {
  width: 132px;
  height: 132px;
}

.qs-upload-stage--multi {
  width: 152px;
  height: 142px;
}

/* Soft ambient aurora behind the upload symbol */
.qs-aurora {
  position: absolute;
  width: 118px;
  height: 118px;
  border-radius: 50%;
  background: radial-gradient(
      circle at 35% 35%,
      rgba(99, 102, 241, 0.22),
      transparent 62%
    ),
    radial-gradient(
      circle at 68% 65%,
      rgba(16, 185, 129, 0.2),
      transparent 64%
    ),
    radial-gradient(
      circle at 50% 50%,
      rgba(56, 189, 248, 0.16),
      transparent 70%
    );
  filter: blur(18px);
  opacity: 0.55;
  pointer-events: none;
  will-change: transform, opacity;
}

.qs-aurora.is-active {
  opacity: 0.82;
}

@media (prefers-reduced-motion: no-preference) {
  .qs-aurora {
    animation: qs-aurora-drift 6.5s ease-in-out infinite alternate;
  }

  .qs-aurora.is-active {
    animation: qs-aurora-drift 4s ease-in-out infinite alternate;
  }
}

/* Soft elliptical cast shadow underneath */
.qs-cast-shadow {
  position: absolute;
  border-radius: 50%;
  background: radial-gradient(
    ellipse at center,
    rgba(0, 0, 0, 0.22) 0%,
    rgba(0, 0, 0, 0.08) 52%,
    transparent 76%
  );
  filter: blur(6px);
  pointer-events: none;
}

.qs-cast-shadow--idle {
  bottom: 24px;
  width: 72px;
  height: 16px;
}

.qs-cast-shadow--single {
  bottom: 18px;
  width: 82px;
  height: 18px;
}

.qs-cast-shadow--multi {
  bottom: 14px;
  width: 108px;
  height: 22px;
}

.qs-upload-symbol {
  position: relative;
  z-index: 1;
  width: 62px;
  height: 62px;
  border-radius: 17px;
  background-color: var(--qs-bg-surface-elevated);
  border: 1px solid var(--qs-border);
  box-shadow: 0 8px 20px rgba(0, 0, 0, 0.08);
  display: flex;
  align-items: center;
  justify-content: center;
}

.qs-upload-symbol--base {
  width: 54px;
  height: 54px;
  border-radius: 15px;
  opacity: 0.72;
  transform: translateY(10px);
}

.qs-pile-stack {
  position: absolute;
  inset: 0;
  display: flex;
  align-items: center;
  justify-content: center;
}

.qs-pile-card {
  position: absolute;
  width: 54px;
  height: 64px;
  border-radius: 11px;
  background-color: var(--qs-bg-surface-elevated);
  border: 1px solid var(--qs-border);
  box-shadow:
    0 10px 18px rgba(0, 0, 0, 0.14),
    0 2px 5px rgba(0, 0, 0, 0.08);
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 5px;
  overflow: hidden;
  transition: transform 0.25s ease;
}

.qs-pile-card--solo {
  position: relative;
  z-index: 2;
  width: 74px;
  height: 86px;
  border-radius: 14px;
  gap: 6px;
}

.qs-pile-card.has-preview {
  padding: 0;
}

.qs-pile-card__thumb {
  width: 100%;
  height: 100%;
  object-fit: cover;
  display: block;
}

.qs-pile-card__ext {
  font-size: 10px;
  font-weight: 700;
  line-height: 12px;
  letter-spacing: 0.65px;
  color: var(--qs-text-secondary);
}

@keyframes qs-aurora-drift {
  0% {
    transform: translate(-5px, -3px) scale(0.95) rotate(0deg);
    opacity: 0.55;
  }
  50% {
    transform: translate(4px, 3px) scale(1.06) rotate(45deg);
    opacity: 0.85;
  }
  100% {
    transform: translate(-2px, 5px) scale(0.98) rotate(90deg);
    opacity: 0.65;
  }
}
</style>
