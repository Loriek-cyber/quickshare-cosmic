import ToastNotification from './components/organisms/ToastNotification.vue';
import ToastMessage from './components/atoms/ToastMessage.vue';

export * from './types';
export * from './utils';

export { ToastNotification, ToastMessage };

export { useToastStore } from './stores/useToastStore';
export { useI18nStore } from './stores/useI18nStore';
export type { LanguageDef } from './stores/useI18nStore';
export { useThemeStore } from './stores/useThemeStore';
export type { XmlThemeDef } from './stores/useThemeStore';

export function opt<T>(v?: T) {
	return v ?? null;
}