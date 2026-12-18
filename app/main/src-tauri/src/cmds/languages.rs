use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LanguageDef {
    pub code: String,
    pub name: String,
    pub strings: HashMap<String, String>,
}

const DEFAULT_LANGUAGES: &[(&str, &str)] = &[
    (
        "it.xml",
        r##"<?xml version="1.0" encoding="UTF-8"?>
<language code="it" name="Italiano">
  <!-- Window Bar -->
  <string key="window.close">Chiudi</string>
  <string key="window.minimize">Riduci a icona</string>
  <string key="window.maximize">Ingrandisci</string>
  <string key="window.controls">Controlli finestra</string>
  <string key="window.rename">Rinomina</string>
  <string key="window.settings">Impostazioni</string>
  <string key="window.open_settings">Apri impostazioni</string>
  <string key="window.visibility_label">Modalità di visibilità</string>
  <string key="window.visibility_everyone">Tutti</string>
  <string key="window.visibility_hidden">Nascosto</string>

  <!-- Home Headers -->
  <string key="home.send_title">Invia file</string>
  <string key="home.send_single_sub">Seleziona un dispositivo per inviare il file.</string>
  <string key="home.send_queue_sub">Seleziona un dispositivo per inviare i file in coda.</string>
  <string key="home.sending_title">Trasferimento file</string>
  <string key="home.sending_sub">Mantieni vicini i dispositivi fino al termine.</string>
  <string key="home.success_title">Invio completato</string>
  <string key="home.success_sub">Il trasferimento si è concluso senza errori.</string>
  <string key="home.devices_heading">DISPOSITIVI TROVATI</string>
  <string key="home.searching_devices">Ricerca dispositivi vicini su Wi-Fi e Bluetooth…</string>
  <string key="home.device_ble_available">Bluetooth · disponibile</string>
  <string key="home.device_wifi_available">Wi-Fi · disponibile</string>
  <string key="home.cancel_transfer">Annulla trasferimento</string>
  <string key="home.nearby_device">Dispositivo vicino</string>
  <string key="home.incoming_file">File in arrivo</string>
  <string key="home.received_file_fallback">File ricevuto</string>

  <!-- DropZone / Queue / Transfer Cards -->
  <string key="dropzone.title">Trascina qui i file o Incolla</string>
  <string key="dropzone.select_files">Seleziona file</string>
  <string key="single.eyebrow">PRONTO PER L’INVIO</string>
  <string key="single.summary">1 file in coda</string>
  <string key="single.remove">Rimuovi file</string>
  <string key="single.add">Aggiungi file</string>
  <string key="queue.eyebrow">FILE IN CODA</string>
  <string key="queue.summary_count">{count} file in coda</string>
  <string key="queue.summary_size">{count} file · {size}</string>
  <string key="queue.clear">Svuota coda</string>
  <string key="queue.add">Aggiungi file</string>
  <string key="transfer.sending_title">Invio in corso…</string>
  <string key="transfer.sending_meta">Trasferimento di {count} file · {size}</string>
  <string key="transfer.sending_aria">Invio a {device}: {progress}%</string>
  <string key="success.title">File inviati con successo</string>
  <string key="success.meta">{count} file inviati · {size}</string>
  <string key="success.empty">Coda vuota</string>
  <string key="success.back_home">Torna alla Home</string>

  <!-- Received Files Sidebar -->
  <string key="sidebar.received_heading">FILE RICEVUTI</string>
  <string key="sidebar.clear">Pulisci</string>
  <string key="sidebar.empty">Nessun file ricevuto</string>
  <string key="sidebar.from_sender">Da {sender}</string>
  <string key="sidebar.accept">Accetta</string>
  <string key="sidebar.accept_aria">Accetta trasferimento</string>
  <string key="sidebar.trust_and_accept">Fidati sempre e accetta</string>
  <string key="sidebar.reject">Rifiuta</string>
  <string key="sidebar.reject_aria">Rifiuta trasferimento</string>
  <string key="sidebar.receiving_ellipsis">{sender} · Ricezione…</string>
  <string key="sidebar.cancel_receive">Annulla ricezione</string>
  <string key="sidebar.dismiss">Rimuovi</string>
  <string key="sidebar.status_cancelled">Annullato</string>
  <string key="sidebar.status_rejected">Rifiutato</string>
  <string key="sidebar.status_disconnected">Disconnesso</string>

  <!-- File Descriptions -->
  <string key="file.pdf">Documento PDF</string>
  <string key="file.image">Immagine</string>
  <string key="file.video">Video</string>
  <string key="file.audio">Audio</string>
  <string key="file.archive">Archivio</string>
  <string key="file.generic_ext">File {ext}</string>
  <string key="file.generic">File</string>

  <!-- Toasts & Dialogs -->
  <string key="toast.auto_accepted">Accettato automaticamente da {sender}</string>
  <string key="toast.text_received">Testo ricevuto</string>
  <string key="toast.file_received">File ricevuto</string>
  <string key="toast.link_opened">Link aperto automaticamente</string>
  <string key="toast.file_copied">File copiato negli appunti (&lt; {maxMb} MB)</string>
  <string key="toast.device_renamed">Nome dispositivo aggiornato: {name}</string>
  <string key="toast.trusted_added">"{name}" aggiunto ai dispositivi fidati</string>
  <string key="toast.clipboard_empty">Nessun file o contenuto negli appunti</string>
  <string key="toast.ready_single">Pronto a inviare: {name}</string>
  <string key="toast.ready_multi">Pronto a inviare {count} file dagli appunti</string>
  <string key="toast.clipboard_error">Errore lettura appunti</string>
  <string key="toast.copied">Copiato negli appunti</string>
  <string key="toast.copy_error">Errore durante la copia</string>
  <string key="toast.uri_error">Impossibile aprire questo URI</string>
  <string key="dialog.select_files">Seleziona file da inviare</string>
  <string key="dialog.select_folder">Seleziona cartella di destinazione</string>

  <!-- Settings Sidebar -->
  <string key="settings.preferences">PREFERENZE</string>
  <string key="settings.nav_aria">Navigazione impostazioni</string>
  <string key="settings.nav_general">Generali</string>
  <string key="settings.nav_themes">Temi</string>
  <string key="settings.nav_trusted">Dispositivi fidati</string>

  <!-- Settings General -->
  <string key="settings.general_title">Generali</string>
  <string key="settings.general_sub">Gestisci il nome del dispositivo, l’aspetto, la lingua, i file ricevuti e gli appunti.</string>
  <string key="settings.device_name">Nome del dispositivo</string>
  <string key="settings.device_name_desc">Visibile agli altri dispositivi durante la condivisione.</string>
  <string key="settings.rename_btn">Rinomina…</string>
  <string key="settings.appearance_heading">ASPETTO E LINGUA</string>
  <string key="settings.theme_row">Tema</string>
  <string key="settings.language_row">Lingua</string>
  <string key="settings.language_desc">Gestita tramite file XML personalizzabili.</string>
  <string key="settings.open_languages_folder">Cartella XML</string>
  <string key="settings.received_heading">FILE RICEVUTI</string>
  <string key="settings.direct_copy_limit">Limite per la copia diretta</string>
  <string key="settings.direct_copy_desc">Fino al limite, copia negli appunti. Oltre il limite, salva su disco.</string>
  <string key="settings.save_folder">Cartella di salvataggio</string>
  <string key="settings.default_downloads">Cartella Scaricati predefinita</string>
  <string key="settings.auto_copy_files">Copia automaticamente i file ricevuti</string>
  <string key="settings.keep_background">Mantieni in background alla chiusura</string>
  <string key="settings.clipboard_heading">APPUNTI E PULIZIA</string>
  <string key="settings.auto_copy_text">Copia automaticamente il testo ricevuto</string>
  <string key="settings.auto_clear_10m">Rimuovi i trasferimenti completati dopo 10 min</string>
  <string key="settings.autostart">Avvia al login</string>
  <string key="settings.start_minimized">Avvia minimizzato</string>
  <string key="settings.manage_uri">Gestisci URI…</string>
  <string key="settings.close">Chiudi</string>

  <!-- Settings Themes -->
  <string key="settings.themes_title">Temi</string>
  <string key="settings.themes_mode_heading">MODALITÀ</string>
  <string key="settings.themes_xml_heading">PALETTE XML</string>
  <string key="settings.themes_xml_sub">Ogni file XML definisce sia i colori chiari che scuri.</string>
  <string key="settings.themes_open_folder">Cartella temi</string>
  <string key="settings.themes_reload">Ricarica</string>
  <string key="theme.light">Chiaro</string>
  <string key="theme.dark">Scuro</string>
  <string key="theme.system">Sistema</string>
  <string key="theme.select_aria">Selezione tema</string>

  <!-- Settings Trusted Devices -->
  <string key="settings.trusted_title">Dispositivi fidati</string>
  <string key="settings.trusted_sub">Accetta automaticamente le richieste da questi dispositivi.</string>
  <string key="settings.trusted_placeholder">Aggiungi dispositivo (es. Pixel di Alex, Laptop di casa…)</string>
  <string key="settings.trusted_add">Aggiungi</string>
  <string key="settings.trusted_heading">DISPOSITIVI AUTORIZZATI</string>
  <string key="settings.trusted_item_sub">Dispositivo autorizzato</string>
  <string key="settings.trusted_remove">Rimuovi</string>
  <string key="settings.trusted_empty">Nessun dispositivo autorizzato al momento.</string>

  <!-- Rename Modal -->
  <string key="rename.title">Rinomina dispositivo</string>
  <string key="rename.desc">Questo nome sarà visibile agli altri dispositivi.</string>
  <string key="rename.placeholder">Es. Laptop di casa</string>
  <string key="rename.cancel">Annulla</string>
  <string key="rename.save">Salva</string>

  <!-- URI Modal -->
  <string key="uri.title">Gestione URI</string>
  <string key="uri.subtitle">Scegli come aprire gli URI ricevuti.</string>
  <string key="uri.default_label">Senza una regola</string>
  <string key="uri.default_value">Lascia scegliere al sistema</string>
  <string key="uri.col_type">TIPO DI URI</string>
  <string key="uri.col_app">APPLICAZIONE</string>
  <string key="uri.remove">Rimuovi</string>
  <string key="uri.footnote">Per usare l’app predefinita, scegli «App di sistema».</string>
  <string key="uri.add_scheme_title">Aggiungi uno schema URI</string>
  <string key="uri.cancel">Annulla</string>
  <string key="uri.done">Fatto</string>
  <string key="uri.add_btn">Aggiungi URI</string>
</language>
"##,
    ),
    (
        "en.xml",
        r##"<?xml version="1.0" encoding="UTF-8"?>
<language code="en" name="English">
  <!-- Window Bar -->
  <string key="window.close">Close</string>
  <string key="window.minimize">Minimize</string>
  <string key="window.maximize">Maximize</string>
  <string key="window.controls">Window controls</string>
  <string key="window.rename">Rename</string>
  <string key="window.settings">Settings</string>
  <string key="window.open_settings">Open settings</string>
  <string key="window.visibility_label">Visibility mode</string>
  <string key="window.visibility_everyone">Everyone</string>
  <string key="window.visibility_hidden">Hidden</string>

  <!-- Home Headers -->
  <string key="home.send_title">Send files</string>
  <string key="home.send_single_sub">Select a device to send the file.</string>
  <string key="home.send_queue_sub">Select a device to send the queued files.</string>
  <string key="home.sending_title">Transferring files</string>
  <string key="home.sending_sub">Keep devices close until transfer completes.</string>
  <string key="home.success_title">Transfer complete</string>
  <string key="home.success_sub">The transfer finished without errors.</string>
  <string key="home.devices_heading">NEARBY DEVICES</string>
  <string key="home.searching_devices">Searching for nearby devices on Wi-Fi and Bluetooth…</string>
  <string key="home.device_ble_available">Bluetooth · available</string>
  <string key="home.device_wifi_available">Wi-Fi · available</string>
  <string key="home.cancel_transfer">Cancel transfer</string>
  <string key="home.nearby_device">Nearby device</string>
  <string key="home.incoming_file">Incoming file</string>
  <string key="home.received_file_fallback">Received file</string>

  <!-- DropZone / Queue / Transfer Cards -->
  <string key="dropzone.title">Drop files here or Paste</string>
  <string key="dropzone.select_files">Select files</string>
  <string key="single.eyebrow">READY TO SEND</string>
  <string key="single.summary">1 file in queue</string>
  <string key="single.remove">Remove file</string>
  <string key="single.add">Add files</string>
  <string key="queue.eyebrow">QUEUED FILES</string>
  <string key="queue.summary_count">{count} files in queue</string>
  <string key="queue.summary_size">{count} files · {size}</string>
  <string key="queue.clear">Clear queue</string>
  <string key="queue.add">Add files</string>
  <string key="transfer.sending_title">Sending…</string>
  <string key="transfer.sending_meta">Transferring {count} file(s) · {size}</string>
  <string key="transfer.sending_aria">Sending to {device}: {progress}%</string>
  <string key="success.title">Files sent successfully</string>
  <string key="success.meta">{count} file(s) sent · {size}</string>
  <string key="success.empty">Queue empty</string>
  <string key="success.back_home">Back to Home</string>

  <!-- Received Files Sidebar -->
  <string key="sidebar.received_heading">RECEIVED FILES</string>
  <string key="sidebar.clear">Clear</string>
  <string key="sidebar.empty">No files received</string>
  <string key="sidebar.from_sender">From {sender}</string>
  <string key="sidebar.accept">Accept</string>
  <string key="sidebar.accept_aria">Accept transfer</string>
  <string key="sidebar.trust_and_accept">Always trust and accept</string>
  <string key="sidebar.reject">Decline</string>
  <string key="sidebar.reject_aria">Decline transfer</string>
  <string key="sidebar.receiving_ellipsis">{sender} · Receiving…</string>
  <string key="sidebar.cancel_receive">Cancel receive</string>
  <string key="sidebar.dismiss">Dismiss</string>
  <string key="sidebar.status_cancelled">Cancelled</string>
  <string key="sidebar.status_rejected">Declined</string>
  <string key="sidebar.status_disconnected">Disconnected</string>

  <!-- File Descriptions -->
  <string key="file.pdf">PDF Document</string>
  <string key="file.image">Image</string>
  <string key="file.video">Video</string>
  <string key="file.audio">Audio</string>
  <string key="file.archive">Archive</string>
  <string key="file.generic_ext">{ext} File</string>
  <string key="file.generic">File</string>

  <!-- Toasts & Dialogs -->
  <string key="toast.auto_accepted">Auto-accepted from {sender}</string>
  <string key="toast.text_received">Text received</string>
  <string key="toast.file_received">File received</string>
  <string key="toast.link_opened">Link opened automatically</string>
  <string key="toast.file_copied">File copied to clipboard (&lt; {maxMb} MB)</string>
  <string key="toast.device_renamed">Device name updated: {name}</string>
  <string key="toast.trusted_added">"{name}" added to trusted devices</string>
  <string key="toast.clipboard_empty">No files or content in clipboard</string>
  <string key="toast.ready_single">Ready to send: {name}</string>
  <string key="toast.ready_multi">Ready to send {count} files from clipboard</string>
  <string key="toast.clipboard_error">Failed to read clipboard</string>
  <string key="toast.copied">Copied to clipboard</string>
  <string key="toast.copy_error">Failed to copy</string>
  <string key="toast.uri_error">Unable to open this URI</string>
  <string key="dialog.select_files">Select files to send</string>
  <string key="dialog.select_folder">Select download folder</string>

  <!-- Settings Sidebar -->
  <string key="settings.preferences">PREFERENCES</string>
  <string key="settings.nav_aria">Settings navigation</string>
  <string key="settings.nav_general">General</string>
  <string key="settings.nav_themes">Themes</string>
  <string key="settings.nav_trusted">Trusted devices</string>

  <!-- Settings General -->
  <string key="settings.general_title">General</string>
  <string key="settings.general_sub">Manage device name, appearance, language, received files, and clipboard.</string>
  <string key="settings.device_name">Device name</string>
  <string key="settings.device_name_desc">Visible to other devices when sharing.</string>
  <string key="settings.rename_btn">Rename…</string>
  <string key="settings.appearance_heading">APPEARANCE &amp; LANGUAGE</string>
  <string key="settings.theme_row">Theme</string>
  <string key="settings.language_row">Language</string>
  <string key="settings.language_desc">Managed via customizable XML files.</string>
  <string key="settings.open_languages_folder">XML folder</string>
  <string key="settings.received_heading">RECEIVED FILES</string>
  <string key="settings.direct_copy_limit">Direct copy limit</string>
  <string key="settings.direct_copy_desc">Up to the limit, copy to clipboard. Above the limit, save to disk.</string>
  <string key="settings.save_folder">Save folder</string>
  <string key="settings.default_downloads">Default Downloads folder</string>
  <string key="settings.auto_copy_files">Automatically copy received files</string>
  <string key="settings.keep_background">Keep running in background on close</string>
  <string key="settings.clipboard_heading">CLIPBOARD &amp; CLEANUP</string>
  <string key="settings.auto_copy_text">Automatically copy received text</string>
  <string key="settings.auto_clear_10m">Clear completed transfers after 10 min</string>
  <string key="settings.autostart">Start at login</string>
  <string key="settings.start_minimized">Start minimized</string>
  <string key="settings.manage_uri">Manage URIs…</string>
  <string key="settings.close">Close</string>

  <!-- Settings Themes -->
  <string key="settings.themes_title">Themes</string>
  <string key="settings.themes_mode_heading">MODE</string>
  <string key="settings.themes_xml_heading">XML PALETTES</string>
  <string key="settings.themes_xml_sub">Each XML file defines both light and dark colors.</string>
  <string key="settings.themes_open_folder">Themes folder</string>
  <string key="settings.themes_reload">Reload</string>
  <string key="theme.light">Light</string>
  <string key="theme.dark">Dark</string>
  <string key="theme.system">System</string>
  <string key="theme.select_aria">Theme selection</string>

  <!-- Settings Trusted Devices -->
  <string key="settings.trusted_title">Trusted devices</string>
  <string key="settings.trusted_sub">Automatically accept incoming transfers from these devices.</string>
  <string key="settings.trusted_placeholder">Add device (e.g. Alex’s Pixel, Home Laptop…)</string>
  <string key="settings.trusted_add">Add</string>
  <string key="settings.trusted_heading">AUTHORIZED DEVICES</string>
  <string key="settings.trusted_item_sub">Authorized device</string>
  <string key="settings.trusted_remove">Remove</string>
  <string key="settings.trusted_empty">No authorized devices yet.</string>

  <!-- Rename Modal -->
  <string key="rename.title">Rename device</string>
  <string key="rename.desc">This name will be visible to other devices.</string>
  <string key="rename.placeholder">e.g. Home Laptop</string>
  <string key="rename.cancel">Cancel</string>
  <string key="rename.save">Save</string>

  <!-- URI Modal -->
  <string key="uri.title">URI Handler</string>
  <string key="uri.subtitle">Choose how to open received URIs.</string>
  <string key="uri.default_label">Without a rule</string>
  <string key="uri.default_value">Let the system decide</string>
  <string key="uri.col_type">URI TYPE</string>
  <string key="uri.col_app">APPLICATION</string>
  <string key="uri.remove">Remove</string>
  <string key="uri.footnote">To use the default app, choose “System app”.</string>
  <string key="uri.add_scheme_title">Add a URI scheme</string>
  <string key="uri.cancel">Cancel</string>
  <string key="uri.done">Done</string>
  <string key="uri.add_btn">Add URI</string>
</language>
"##,
    ),
];

fn dirs_config_dir() -> Result<PathBuf, String> {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.trim().is_empty() {
            return Ok(PathBuf::from(xdg));
        }
    }
    let home = std::env::var("HOME").map_err(|e| format!("HOME not set: {}", e))?;
    Ok(PathBuf::from(home).join(".config"))
}

fn languages_dir_path() -> Result<PathBuf, String> {
    let base = dirs_config_dir()?;
    Ok(base.join("rquickshare").join("languages"))
}

fn ensure_default_languages(dir: &PathBuf) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("Failed to create languages dir: {}", e))?;
    for (filename, content) in DEFAULT_LANGUAGES {
        let p = dir.join(filename);
        if !p.exists() {
            let _ = fs::write(p, content);
        }
    }
    Ok(())
}

fn extract_attr(tag: &str, attr: &str) -> Option<String> {
    let needle = format!("{}=\"", attr);
    let start = tag.find(&needle)? + needle.len();
    let rest = &tag[start..];
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

fn unescape_xml(raw: &str) -> String {
    raw.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

fn parse_language_xml(fallback_code: String, xml: &str) -> Option<LanguageDef> {
    let mut code = fallback_code.clone();
    let mut name = fallback_code;

    if let Some(lang_start) = xml.find("<language") {
        if let Some(tag_end) = xml[lang_start..].find('>') {
            let tag = &xml[lang_start..lang_start + tag_end];
            if let Some(c) = extract_attr(tag, "code") {
                if !c.trim().is_empty() {
                    code = c.trim().to_string();
                }
            }
            if let Some(n) = extract_attr(tag, "name") {
                if !n.trim().is_empty() {
                    name = unescape_xml(n.trim());
                }
            }
        }
    }

    let mut strings = HashMap::new();
    let mut cursor = xml;
    while let Some(pos) = cursor.find("<string") {
        let after = &cursor[pos..];
        let Some(open_end) = after.find('>') else {
            break;
        };
        let open_tag = &after[..open_end];
        let content_start = &after[open_end + 1..];
        let Some(close_pos) = content_start.find("</string>") else {
            break;
        };
        let value = unescape_xml(content_start[..close_pos].trim());
        if let Some(key) = extract_attr(open_tag, "key") {
            if !key.is_empty() {
                strings.insert(key, value);
            }
        }
        cursor = &content_start[close_pos + "</string>".len()..];
    }

    if strings.is_empty() {
        return None;
    }

    Some(LanguageDef {
        code,
        name,
        strings,
    })
}

fn bundled_defaults_for(code: &str) -> Option<HashMap<String, String>> {
    let target = format!("{code}.xml");
    DEFAULT_LANGUAGES
        .iter()
        .find(|(file, _)| file.eq_ignore_ascii_case(&target))
        .and_then(|(_, xml)| parse_language_xml(code.to_string(), xml))
        .map(|l| l.strings)
}

#[tauri::command]
pub fn list_languages() -> Result<Vec<LanguageDef>, String> {
    let dir = languages_dir_path()?;
    ensure_default_languages(&dir)?;

    let mut langs = Vec::new();
    let entries =
        fs::read_dir(&dir).map_err(|e| format!("Failed to read languages dir: {}", e))?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path
            .extension()
            .and_then(|s| s.to_str())
            .map(|ext| ext.eq_ignore_ascii_case("xml"))
            .unwrap_or(false)
        {
            let fallback_code = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("lang")
                .to_string();
            if let Ok(xml) = fs::read_to_string(&path) {
                if let Some(mut parsed) = parse_language_xml(fallback_code, &xml) {
                    if let Some(defaults) = bundled_defaults_for(&parsed.code) {
                        for (k, v) in defaults {
                            parsed.strings.entry(k).or_insert(v);
                        }
                    }
                    langs.push(parsed);
                }
            }
        }
    }

    langs.sort_by(|a, b| {
        if a.code == "it" {
            std::cmp::Ordering::Less
        } else if b.code == "it" {
            std::cmp::Ordering::Greater
        } else {
            a.name.to_lowercase().cmp(&b.name.to_lowercase())
        }
    });

    Ok(langs)
}

#[tauri::command]
pub fn get_languages_dir() -> Result<String, String> {
    let dir = languages_dir_path()?;
    ensure_default_languages(&dir)?;
    Ok(dir.to_string_lossy().to_string())
}
