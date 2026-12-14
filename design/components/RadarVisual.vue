<script setup lang="ts">
import { computed } from 'vue';
import { getThemeAssets } from '../assets';
import type { ResolvedTheme } from '../types/design';

const props = withDefaults(
  defineProps<{
    variant?: 'idle' | 'single' | 'multi';
    theme?: ResolvedTheme;
    singleLabel?: string;
  }>(),
  {
    variant: 'idle',
    theme: 'light',
    singleLabel: 'PDF',
  },
);

const assets = computed(() => getThemeAssets(props.theme));
</script>

<template>
  <div v-if="variant === 'idle'" class="qs-radar qs-radar--idle" aria-hidden="true">
    <img :src="assets.radarRingOuter" alt="" class="qs-radar__ring qs-radar__ring--outer" width="146" height="146" />
    <img :src="assets.radarRingMid" alt="" class="qs-radar__ring qs-radar__ring--mid" width="116" height="116" />
    <img :src="assets.radarRingInner" alt="" class="qs-radar__ring qs-radar__ring--inner" width="86" height="86" />
    <img :src="assets.radarDotTop" alt="" class="qs-radar__dot qs-radar__dot--top" width="7" height="7" />
    <img :src="assets.radarDotBottom" alt="" class="qs-radar__dot qs-radar__dot--bottom" width="6" height="6" />
    <div class="qs-radar__center">
      <img :src="assets.radarUpload" alt="" width="26" height="26" />
    </div>
  </div>

  <div v-else class="qs-radar qs-radar--compact" aria-hidden="true">
    <div class="qs-radar-compact-rings">
      <img :src="assets.radarCompactRingOuter" alt="" class="qs-radar-c__ring qs-radar-c__ring--outer" width="102" height="102" />
      <img :src="assets.radarCompactRingMid" alt="" class="qs-radar-c__ring qs-radar-c__ring--mid" width="81" height="81" />
      <img :src="assets.radarCompactRingInner" alt="" class="qs-radar-c__ring qs-radar-c__ring--inner" width="60" height="60" />
      <img :src="assets.radarCompactDotTop" alt="" class="qs-radar-c__dot qs-radar-c__dot--top" width="5" height="5" />
      <img :src="assets.radarCompactDotBottom" alt="" class="qs-radar-c__dot qs-radar-c__dot--bottom" width="4" height="4" />
      <div class="qs-radar-c__center">
        <img :src="assets.radarCompactUpload" alt="" width="18" height="18" />
      </div>
    </div>

    <div v-if="variant === 'single'" class="qs-file-tile qs-file-tile--single">
      <img :src="assets.badgePdf" alt="" width="22" height="22" />
      <span class="qs-file-tile__ext">{{ singleLabel }}</span>
    </div>

    <template v-else>
      <div class="qs-file-tile qs-file-tile--fan-left">
        <img :src="assets.badgePdf" alt="" width="22" height="22" />
        <span class="qs-file-tile__ext">PDF</span>
      </div>
      <div class="qs-file-tile qs-file-tile--fan-mid">
        <img :src="assets.badgeMov" alt="" width="22" height="22" />
        <span class="qs-file-tile__ext">MOV</span>
      </div>
      <div class="qs-file-tile qs-file-tile--fan-right">
        <img :src="assets.badgeZip" alt="" width="22" height="22" />
        <span class="qs-file-tile__ext">ZIP</span>
      </div>
    </template>
  </div>
</template>

<style scoped>
.qs-radar--idle {
  position: relative;
  width: 186px;
  height: 157px;
  flex-shrink: 0;
}

.qs-radar__ring,
.qs-radar__dot {
  position: absolute;
  display: block;
}

.qs-radar__ring--outer {
  left: 20px;
  top: 5.5px;
}

.qs-radar__ring--mid {
  left: 35px;
  top: 20.5px;
}

.qs-radar__ring--inner {
  left: 50px;
  top: 35.5px;
}

.qs-radar__dot--top {
  left: 139px;
  top: 24px;
}

.qs-radar__dot--bottom {
  left: 34px;
  top: 105px;
}

.qs-radar__center {
  position: absolute;
  left: 66px;
  top: 51px;
  width: 54px;
  height: 54px;
  border-radius: 15px;
  background-color: var(--qs-bg-surface-elevated);
  border: 1px solid var(--qs-border);
  display: flex;
  align-items: center;
  justify-content: center;
}

.qs-radar--compact {
  position: relative;
  width: 156px;
  height: 146px;
  flex-shrink: 0;
}

.qs-radar-compact-rings {
  position: absolute;
  left: 4px;
  bottom: 2px;
  width: 130px;
  height: 110px;
}

.qs-radar-c__ring,
.qs-radar-c__dot {
  position: absolute;
  display: block;
}

.qs-radar-c__ring--outer {
  left: 14px;
  top: 4px;
}

.qs-radar-c__ring--mid {
  left: 24.5px;
  top: 14.5px;
}

.qs-radar-c__ring--inner {
  left: 35px;
  top: 25px;
}

.qs-radar-c__dot--top {
  left: 97px;
  top: 17px;
}

.qs-radar-c__dot--bottom {
  left: 24px;
  top: 73.5px;
}

.qs-radar-c__center {
  position: absolute;
  left: 46px;
  top: 36px;
  width: 38px;
  height: 38px;
  border-radius: 10.5px;
  background-color: var(--qs-bg-surface-elevated);
  border: 1px solid var(--qs-border);
  display: flex;
  align-items: center;
  justify-content: center;
}

.qs-file-tile {
  position: absolute;
  width: 50px;
  height: 57px;
  border-radius: 10px;
  background-color: var(--qs-bg-surface-elevated);
  border: 1px solid var(--qs-border);
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 5px;
}

.qs-file-tile__ext {
  font-size: 9px;
  font-weight: 700;
  line-height: 12px;
  letter-spacing: 0.65px;
  color: var(--qs-text-secondary);
}

.qs-file-tile--single {
  left: 44px;
  top: 6px;
}

.qs-file-tile--fan-left {
  left: 34px;
  top: 2px;
  transform: rotate(-12deg);
}

.qs-file-tile--fan-mid {
  left: 65px;
  top: 3px;
  z-index: 2;
}

.qs-file-tile--fan-right {
  left: 92px;
  top: 23px;
  transform: rotate(15deg);
  z-index: 3;
}
</style>
