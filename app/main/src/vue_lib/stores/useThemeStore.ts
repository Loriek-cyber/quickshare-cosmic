import { defineStore } from 'pinia';
import { invoke } from '@tauri-apps/api/core';

export interface XmlThemeDef {
	id: string;
	name: string;
	light: Record<string, string>;
	dark: Record<string, string>;
}

export const useThemeStore = defineStore('xmlThemes', {
	state: () => ({
		themes: [] as XmlThemeDef[],
		activeThemeId: 'default',
	}),
	getters: {
		activeTheme(state): XmlThemeDef | undefined {
			return (
				state.themes.find((t) => t.id === state.activeThemeId) ??
				state.themes[0]
			);
		},
	},
	actions: {
		async loadThemes() {
			try {
				const loaded = await invoke<XmlThemeDef[]>('list_themes');
				if (Array.isArray(loaded) && loaded.length > 0) {
					this.themes = loaded;
					if (!this.themes.some((t) => t.id === this.activeThemeId)) {
						this.activeThemeId = this.themes[0].id;
					}
				}
			} catch (e) {
				console.warn('Failed to load XML themes', e);
			}
		},
		setActiveTheme(id: string) {
			if (this.themes.some((t) => t.id === id)) {
				this.activeThemeId = id;
			}
		},
		getCssVars(resolvedMode: 'light' | 'dark'): Record<string, string> {
			const theme = this.activeTheme;
			if (!theme) return {};
			const palette = resolvedMode === 'dark' ? theme.dark : theme.light;
			const vars: Record<string, string> = {};
			for (const [key, value] of Object.entries(palette ?? {})) {
				const cssVarName = `--qs-${key.replace(/_/g, '-')}`;
				vars[cssVarName] = value;
			}
			return vars;
		},
	},
});
