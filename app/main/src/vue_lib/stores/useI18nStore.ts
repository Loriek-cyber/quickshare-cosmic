import { defineStore } from 'pinia';
import { invoke } from '@tauri-apps/api/core';

export interface LanguageDef {
	code: string;
	name: string;
	strings: Record<string, string>;
}

const FALLBACK_IT: Record<string, string> = {
	'window.close': 'Chiudi',
	'window.minimize': 'Riduci a icona',
	'window.maximize': 'Ingrandisci',
	'window.controls': 'Controlli finestra',
	'window.rename': 'Rinomina',
	'window.settings': 'Impostazioni',
	'window.open_settings': 'Apri impostazioni',
	'window.visibility_label': 'Modalità di visibilità',
	'window.visibility_everyone': 'Tutti',
	'window.visibility_hidden': 'Nascosto',
	'home.send_title': 'Invia file',
	'home.send_single_sub': 'Seleziona un dispositivo per inviare il file.',
	'home.send_queue_sub': 'Seleziona un dispositivo per inviare i file in coda.',
	'home.sending_title': 'Trasferimento file',
	'home.sending_sub': 'Mantieni vicini i dispositivi fino al termine.',
	'home.success_title': 'Invio completato',
	'home.success_sub': 'Il trasferimento si è concluso senza errori.',
	'home.devices_heading': 'DISPOSITIVI TROVATI',
	'home.searching_devices': 'Ricerca dispositivi vicini su Wi-Fi e Bluetooth…',
	'home.device_ble_available': 'Bluetooth · disponibile',
	'home.device_wifi_available': 'Wi-Fi · disponibile',
	'home.cancel_transfer': 'Annulla trasferimento',
	'home.nearby_device': 'Dispositivo vicino',
	'home.incoming_file': 'File in arrivo',
	'home.received_file_fallback': 'File ricevuto',
	'dropzone.title': 'Trascina qui i file o Incolla',
	'dropzone.select_files': 'Seleziona file',
	'single.eyebrow': 'PRONTO PER L’INVIO',
	'single.summary': '1 file in coda',
	'single.remove': 'Rimuovi file',
	'single.add': 'Aggiungi file',
	'queue.eyebrow': 'FILE IN CODA',
	'queue.summary_count': '{count} file in coda',
	'queue.summary_size': '{count} file · {size}',
	'queue.clear': 'Svuota coda',
	'queue.add': 'Aggiungi file',
	'transfer.sending_title': 'Invio in corso…',
	'transfer.sending_meta': 'Trasferimento di {count} file · {size}',
	'transfer.sending_aria': 'Invio a {device}: {progress}%',
	'success.title': 'File inviati con successo',
	'success.meta': '{count} file inviati · {size}',
	'success.empty': 'Coda vuota',
	'success.back_home': 'Torna alla Home',
	'sidebar.received_heading': 'FILE RICEVUTI',
	'sidebar.clear': 'Pulisci',
	'sidebar.empty': 'Nessun file ricevuto',
	'sidebar.from_sender': 'Da {sender}',
	'sidebar.accept': 'Accetta',
	'sidebar.accept_aria': 'Accetta trasferimento',
	'sidebar.trust_and_accept': 'Fidati sempre e accetta',
	'sidebar.reject': 'Rifiuta',
	'sidebar.reject_aria': 'Rifiuta trasferimento',
	'sidebar.receiving_ellipsis': '{sender} · Ricezione…',
	'sidebar.cancel_receive': 'Annulla ricezione',
	'sidebar.dismiss': 'Rimuovi',
	'sidebar.status_cancelled': 'Annullato',
	'sidebar.status_rejected': 'Rifiutato',
	'sidebar.status_disconnected': 'Disconnesso',
	'file.pdf': 'Documento PDF',
	'file.image': 'Immagine',
	'file.video': 'Video',
	'file.audio': 'Audio',
	'file.archive': 'Archivio',
	'file.generic_ext': 'File {ext}',
	'file.generic': 'File',
	'toast.auto_accepted': 'Accettato automaticamente da {sender}',
	'toast.text_received': 'Testo ricevuto',
	'toast.file_received': 'File ricevuto',
	'toast.link_opened': 'Link aperto automaticamente',
	'toast.file_copied': 'File copiato negli appunti (< {maxMb} MB)',
	'toast.device_renamed': 'Nome dispositivo aggiornato: {name}',
	'toast.trusted_added': '"{name}" aggiunto ai dispositivi fidati',
	'toast.clipboard_empty': 'Nessun file o contenuto negli appunti',
	'toast.ready_single': 'Pronto a inviare: {name}',
	'toast.ready_multi': 'Pronto a inviare {count} file dagli appunti',
	'toast.clipboard_error': 'Errore lettura appunti',
	'toast.copied': 'Copiato negli appunti',
	'toast.copy_error': 'Errore durante la copia',
	'toast.uri_error': 'Impossibile aprire questo URI',
	'dialog.select_files': 'Seleziona file da inviare',
	'dialog.select_folder': 'Seleziona cartella di destinazione',
	'settings.preferences': 'PREFERENZE',
	'settings.nav_aria': 'Navigazione impostazioni',
	'settings.nav_general': 'Generali',
	'settings.nav_themes': 'Temi',
	'settings.nav_trusted': 'Dispositivi fidati',
	'settings.general_title': 'Generali',
	'settings.general_sub': 'Gestisci il nome del dispositivo, l’aspetto, la lingua, i file ricevuti e gli appunti.',
	'settings.device_name': 'Nome del dispositivo',
	'settings.device_name_desc': 'Visibile agli altri dispositivi durante la condivisione.',
	'settings.rename_btn': 'Rinomina…',
	'settings.appearance_heading': 'ASPETTO E LINGUA',
	'settings.theme_row': 'Tema',
	'settings.language_row': 'Lingua',
	'settings.language_desc': 'Gestita tramite file XML personalizzabili.',
	'settings.open_languages_folder': 'Cartella XML',
	'settings.received_heading': 'FILE RICEVUTI',
	'settings.direct_copy_limit': 'Limite per la copia diretta',
	'settings.direct_copy_desc': 'Fino al limite, copia negli appunti. Oltre il limite, salva su disco.',
	'settings.save_folder': 'Cartella di salvataggio',
	'settings.default_downloads': 'Cartella Scaricati predefinita',
	'settings.auto_copy_files': 'Copia automaticamente i file ricevuti',
	'settings.keep_background': 'Mantieni in background alla chiusura',
	'settings.clipboard_heading': 'APPUNTI E PULIZIA',
	'settings.auto_copy_text': 'Copia automaticamente il testo ricevuto',
	'settings.auto_clear_10m': 'Rimuovi i trasferimenti completati dopo 10 min',
	'settings.autostart': 'Avvia al login',
	'settings.start_minimized': 'Avvia minimizzato',
	'settings.manage_uri': 'Gestisci URI…',
	'settings.close': 'Chiudi',
	'settings.themes_title': 'Temi',
	'settings.themes_mode_heading': 'MODALITÀ',
	'settings.themes_xml_heading': 'PALETTE XML',
	'settings.themes_xml_sub': 'Ogni file XML definisce sia i colori chiari che scuri.',
	'settings.themes_open_folder': 'Cartella temi',
	'settings.themes_reload': 'Ricarica',
	'theme.light': 'Chiaro',
	'theme.dark': 'Scuro',
	'theme.system': 'Sistema',
	'theme.select_aria': 'Selezione tema',
	'settings.trusted_title': 'Dispositivi fidati',
	'settings.trusted_sub': 'Accetta automaticamente le richieste da questi dispositivi.',
	'settings.trusted_placeholder': 'Aggiungi dispositivo (es. Pixel di Alex, Laptop di casa…)',
	'settings.trusted_add': 'Aggiungi',
	'settings.trusted_heading': 'DISPOSITIVI AUTORIZZATI',
	'settings.trusted_item_sub': 'Dispositivo autorizzato',
	'settings.trusted_remove': 'Rimuovi',
	'settings.trusted_empty': 'Nessun dispositivo autorizzato al momento.',
	'rename.title': 'Rinomina dispositivo',
	'rename.desc': 'Questo nome sarà visibile agli altri dispositivi.',
	'rename.placeholder': 'Es. Laptop di casa',
	'rename.cancel': 'Annulla',
	'rename.save': 'Salva',
	'uri.title': 'Gestione URI',
	'uri.subtitle': 'Scegli come aprire gli URI ricevuti.',
	'uri.default_label': 'Senza una regola',
	'uri.default_value': 'Lascia scegliere al sistema',
	'uri.col_type': 'TIPO DI URI',
	'uri.col_app': 'APPLICAZIONE',
	'uri.remove': 'Rimuovi',
	'uri.footnote': 'Per usare l’app predefinita, scegli «App di sistema».',
	'uri.add_scheme_title': 'Aggiungi uno schema URI',
	'uri.cancel': 'Annulla',
	'uri.done': 'Fatto',
	'uri.add_btn': 'Aggiungi URI',
};

export const useI18nStore = defineStore('i18n', {
	state: () => ({
		languages: [
			{ code: 'it', name: 'Italiano', strings: { ...FALLBACK_IT } },
		] as LanguageDef[],
		currentCode: 'it',
	}),
	getters: {
		activeLanguage(state): LanguageDef | undefined {
			return (
				state.languages.find((l) => l.code === state.currentCode) ??
				state.languages[0]
			);
		},
	},
	actions: {
		async loadLanguages() {
			try {
				const loaded = await invoke<LanguageDef[]>('list_languages');
				if (Array.isArray(loaded) && loaded.length > 0) {
					this.languages = loaded;
					if (!this.languages.some((l) => l.code === this.currentCode)) {
						this.currentCode = this.languages[0].code;
					}
				}
			} catch (e) {
				console.warn('Failed to load XML languages', e);
			}
		},
		setLanguage(code: string) {
			if (this.languages.some((l) => l.code === code)) {
				this.currentCode = code;
			}
		},
		t(key: string, params?: Record<string, string | number>): string {
			const lang = this.activeLanguage;
			let template = lang?.strings?.[key] ?? FALLBACK_IT[key] ?? key;
			if (params) {
				for (const [k, v] of Object.entries(params)) {
					template = template.replace(new RegExp(`\\{${k}\\}`, 'g'), String(v));
				}
			}
			return template;
		},
	},
});
