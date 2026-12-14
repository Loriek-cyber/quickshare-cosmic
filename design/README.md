# QuickShare — Figma Design to Code (`design/`)

Implementazione Vue 3 + TypeScript completa di tutte le **22 schermate** (11 schermate/stati × temi **Chiaro** e **Scuro**) esportate dal file Figma [`Quickshare`](https://www.figma.com/design/18DJNbn3ubTdGAQWviSOuR/Quickshare?t=LS0wloY9Z7v2lDGe-0).

## Struttura

- `tokens/theme.css` — Variabili CSS semantiche per i temi `light` (Chiaro) e `dark` (Scuro), raggi, ombre e tipografia `Inter`.
- `types/design.ts` — Tipi TypeScript e dataset predefiniti fedeli al prototipo Figma.
- `assets/figma/` + `assets/index.ts` — Tutti i 101 file SVG scaricati localmente da Figma (zero URL temporanei) e mappati per tema Chiaro/Scuro.
- `components/` — Componenti atomici e compositi riutilizzabili:
  - `WindowBar.vue` — Barra finestra (controlli finestra, nome dispositivo/titolo, avviso ricezione, selettore `Tutti`/`Nascosto`, pulsante impostazioni)
  - `ReceiveToast.vue` — Pillola di notifica ricezione nella barra superiore
  - `ReceivedFilesSidebar.vue` — Barra laterale `FILE RICEVUTI` con badge conteggio e pulsante opzionale `Simula ricezione`
  - `SettingsSidebar.vue` — Navigazione laterale `PREFERENZE` (`Generali`, `Temi`, `Dispositivi fidati`)
  - `RadarVisual.vue` — Illustrazione radar (stato vuoto, singolo file, ventaglio multi-file PDF/MOV/ZIP)
  - `DropZoneCard.vue` — Area di rilascio `Trascina qui i file o Incolla` + `+ Seleziona file`
  - `SingleFileCard.vue` — Card `PRONTO PER L’INVIO` per un singolo file in coda
  - `FileQueueCard.vue` — Card `FILE IN CODA` per coda multi-file con totale dimensione e azioni
  - `TransferProgressCard.vue` — Stato `Invio in corso…` con barra di avanzamento percentuale
  - `TransferSuccessCard.vue` — Stato `File inviati con successo` con `Torna alla Home`
  - `DeviceList.vue` — Elenco `DISPOSITIVI TROVATI`
  - `ToggleSwitch.vue` — Switch interattivo fedele agli asset Chiaro/Scuro
  - `ThemePreviewCard.vue` — Card anteprima finestra per `Chiaro`, `Scuro`, `Sistema`
  - `RenameDeviceModal.vue` — Dialog `Rinomina dispositivo`
  - `UriHandlerModal.vue` — Modale `Gestione URI` con selettori app e aggiunta nuovi schemi (`tel:`, `sms:`, `webcal:`)
- `pages/` — Tutte le pagine complete:
  - `HomePage.vue` — Copre `01 · Home`, `Home · Un solo file`, `Home · File in coda`, `Home · Invio in corso`, `Home · Invio riuscito`, `Ricezione · Avviso nella barra`
  - `SettingsGeneralPage.vue` — Copre `02 · Generali` e `Generali · Gestione URI aperta`
  - `SettingsThemesPage.vue` — Copre `03 · Temi`
  - `SettingsTrustedDevicesPage.vue` — Copre `04 · Dispositivi fidati`
- `App.vue`, `main.ts`, `index.html` — Applicazione interattiva completa con barra di selezione rapida per ispezionare ogni schermata Figma in modalità Chiaro o Scuro.

## Mappatura delle 22 schermate Figma

| # | Schermata Figma | Chiaro (`node-id`) | Scuro (`node-id`) | Componente / Stato |
|---|-----------------|--------------------|-------------------|--------------------|
| 1 | `01 · Home` | `5:2` | `8:5` | `HomePage` (`stage="idle"`) |
| 2 | `02 · Generali` | `5:58` | `8:12` | `SettingsGeneralPage` |
| 3 | `03 · Temi` | `8:24` | `8:28` | `SettingsThemesPage` |
| 4 | `04 · Dispositivi fidati` | `8:32` | `8:36` | `SettingsTrustedDevicesPage` |
| 5 | `Generali · Gestione URI aperta` | `16:12` | `16:131` | `SettingsGeneralPage` (`uriModalOpen`) + `UriHandlerModal` |
| 6 | `Home · File in coda` | `16:248` | `16:341` | `HomePage` (`stage="queue"`) |
| 7 | `Home · Invio in corso` | `20:81` | `20:252` | `HomePage` (`stage="sending"`) |
| 8 | `Home · Invio riuscito` | `20:153` | `20:324` | `HomePage` (`stage="success"`) |
| 9 | `Home · Un solo file` | `24:34` | `24:167` | `HomePage` (`stage="single-file"`) |
| 10 | `Rinomina dispositivo` | `29:96` | `29:115` | `RenameDeviceModal` |
| 11 | `Ricezione · Avviso nella barra` | `29:134` | `29:252` | `HomePage` (`receiveNotification`) + `ReceiveToast` |
