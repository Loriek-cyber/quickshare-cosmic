<script setup lang="ts">
import { computed } from 'vue';
import type { FileCategory } from '../types/design';

const props = withDefaults(
  defineProps<{
    fileName?: string;
    extension?: string;
    category?: FileCategory;
    size?: number;
  }>(),
  {
    fileName: '',
    extension: '',
    category: undefined,
    size: 18,
  },
);

const resolvedCategory = computed<FileCategory>(() => {
  if (props.category && props.category !== 'other') {
    return props.category;
  }
  const raw = props.extension
    ? props.extension.replace(/^\./, '').toLowerCase()
    : (props.fileName.includes('.') ? props.fileName.split('.').pop()?.toLowerCase() ?? '' : '');

  if (['mp3', 'wav', 'flac', 'ogg', 'aac', 'm4a', 'opus', 'wma'].includes(raw)) return 'audio';
  if (['mp4', 'mov', 'mkv', 'webm', 'avi', 'm4v', 'wmv'].includes(raw)) return 'video';
  if (['jpg', 'jpeg', 'png', 'gif', 'webp', 'heic', 'svg', 'bmp', 'avif', 'ico'].includes(raw)) return 'image';
  if (raw === 'pdf') return 'pdf';
  if (['zip', 'tar', 'gz', '7z', 'rar', 'xz', 'zst', 'bz2'].includes(raw)) return 'archive';
  if (['doc', 'docx', 'txt', 'md', 'rtf', 'odt', 'csv', 'xls', 'xlsx', 'ppt', 'pptx'].includes(raw)) return 'document';
  if (['js', 'ts', 'py', 'rs', 'vue', 'html', 'css', 'json', 'sh', 'c', 'cpp', 'go', 'java', 'toml', 'yaml', 'yml'].includes(raw)) return 'code';
  return props.category ?? 'other';
});
</script>

<template>
  <!-- Audio (mp3, wav, flac, etc.) -->
  <svg
    v-if="resolvedCategory === 'audio'"
    class="qs-file-icon qs-file-icon--audio"
    :width="size"
    :height="size"
    viewBox="0 0 24 24"
    fill="none"
    stroke="currentColor"
    stroke-width="1.9"
    stroke-linecap="round"
    stroke-linejoin="round"
    aria-hidden="true"
  >
    <path d="M9 18V5l12-2v13" />
    <circle cx="6" cy="18" r="3" />
    <circle cx="18" cy="16" r="3" />
  </svg>

  <!-- Video (mp4, mov, mkv, etc.) -->
  <svg
    v-else-if="resolvedCategory === 'video'"
    class="qs-file-icon qs-file-icon--video"
    :width="size"
    :height="size"
    viewBox="0 0 24 24"
    fill="none"
    stroke="currentColor"
    stroke-width="1.9"
    stroke-linecap="round"
    stroke-linejoin="round"
    aria-hidden="true"
  >
    <rect x="2" y="4" width="20" height="16" rx="2.5" />
    <polygon points="10 9 15 12 10 15 10 9" fill="currentColor" stroke="none" />
  </svg>

  <!-- Image (jpg, png, webp, etc.) -->
  <svg
    v-else-if="resolvedCategory === 'image'"
    class="qs-file-icon qs-file-icon--image"
    :width="size"
    :height="size"
    viewBox="0 0 24 24"
    fill="none"
    stroke="currentColor"
    stroke-width="1.9"
    stroke-linecap="round"
    stroke-linejoin="round"
    aria-hidden="true"
  >
    <rect x="3" y="3" width="18" height="18" rx="2.5" />
    <circle cx="8.5" cy="8.5" r="1.5" />
    <path d="m21 15-5-5L5 21" />
  </svg>

  <!-- PDF -->
  <svg
    v-else-if="resolvedCategory === 'pdf'"
    class="qs-file-icon qs-file-icon--pdf"
    :width="size"
    :height="size"
    viewBox="0 0 24 24"
    fill="none"
    stroke="currentColor"
    stroke-width="1.9"
    stroke-linecap="round"
    stroke-linejoin="round"
    aria-hidden="true"
  >
    <path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z" />
    <polyline points="14 2 14 8 20 8" />
    <path d="M8 13h3a1.5 1.5 0 0 1 0 3H8v-3Z" />
    <path d="M15 13v5" />
  </svg>

  <!-- Archive (zip, tar, 7z, etc.) -->
  <svg
    v-else-if="resolvedCategory === 'archive'"
    class="qs-file-icon qs-file-icon--archive"
    :width="size"
    :height="size"
    viewBox="0 0 24 24"
    fill="none"
    stroke="currentColor"
    stroke-width="1.9"
    stroke-linecap="round"
    stroke-linejoin="round"
    aria-hidden="true"
  >
    <path d="M21 8v13H3V8" />
    <path d="M1 3h22v5H1z" />
    <path d="M10 12h4" />
  </svg>

  <!-- Document / Text -->
  <svg
    v-else-if="resolvedCategory === 'document'"
    class="qs-file-icon qs-file-icon--document"
    :width="size"
    :height="size"
    viewBox="0 0 24 24"
    fill="none"
    stroke="currentColor"
    stroke-width="1.9"
    stroke-linecap="round"
    stroke-linejoin="round"
    aria-hidden="true"
  >
    <path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z" />
    <polyline points="14 2 14 8 20 8" />
    <line x1="8" y1="13" x2="16" y2="13" />
    <line x1="8" y1="17" x2="13" y2="17" />
  </svg>

  <!-- Code -->
  <svg
    v-else-if="resolvedCategory === 'code'"
    class="qs-file-icon qs-file-icon--code"
    :width="size"
    :height="size"
    viewBox="0 0 24 24"
    fill="none"
    stroke="currentColor"
    stroke-width="1.9"
    stroke-linecap="round"
    stroke-linejoin="round"
    aria-hidden="true"
  >
    <polyline points="16 18 22 12 16 6" />
    <polyline points="8 6 2 12 8 18" />
  </svg>

  <!-- Generic fallback -->
  <svg
    v-else
    class="qs-file-icon qs-file-icon--other"
    :width="size"
    :height="size"
    viewBox="0 0 24 24"
    fill="none"
    stroke="currentColor"
    stroke-width="1.9"
    stroke-linecap="round"
    stroke-linejoin="round"
    aria-hidden="true"
  >
    <path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z" />
    <polyline points="14 2 14 8 20 8" />
  </svg>
</template>

<style scoped>
.qs-file-icon {
  display: block;
  flex-shrink: 0;
  color: var(--qs-text-primary);
}

.qs-file-icon--audio {
  color: #a855f7;
}

.qs-file-icon--video {
  color: #3b82f6;
}

.qs-file-icon--image {
  color: #10b981;
}

.qs-file-icon--pdf {
  color: #ef4444;
}

.qs-file-icon--archive {
  color: #f59e0b;
}

.qs-file-icon--document {
  color: #0ea5e9;
}

.qs-file-icon--code {
  color: #6366f1;
}

.qs-file-icon--other {
  color: var(--qs-text-secondary);
}
</style>
