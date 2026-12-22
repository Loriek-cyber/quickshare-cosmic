# Implementare la visibilità “I miei dispositivi” in Quick Share per Linux

## Obiettivo

Implementare nel client Linux di questo repository una modalità equivalente a
Quick Share **“I tuoi dispositivi / Your devices”**. In un luogo pubblico, un
PC Linux e i telefoni Samsung/Android dello stesso utente devono poter
riconoscersi e condividere senza rendere il nome del PC visibile a chiunque.

Il target di compatibilità è l’app Quick Share standard su Android/Windows,
non solo un secondo client Linux. Di conseguenza una lista locale di dispositivi
fidati è utile come prototipo, ma da sola non rende il client riconoscibile come
dispositivo personale da Quick Share di Google.

## Distinguere le due implementazioni possibili

### A. Compatibilità con Quick Share standard (obiettivo principale)

Il client Linux deve interoperare con il flusso personale Quick Share: identità
del dispositivo, credenziali/certificati e metadati pubblicitari cifrati
compatibili con quelli che Android sa risolvere. La modalità personale deve
evitare il nome in chiaro e mostrare il target solo ai dispositivi che riescono
a dimostrare l’identità personale prevista dal protocollo.

I binari Windows contengono riferimenti a certificati privati/pubblici,
visibilità self-share e contatti, download/publish di certificati, OAuth e RPC
Google. Questi riferimenti sono indizi statici da confermare con REA. Non
implicano che esista un’API pubblica di registrazione Linux, né che le API
interne siano utilizzabili da un’app di terze parti.

### B. Modalità fidata gestita dal progetto (fallback separato)

Se non è possibile ottenere un flusso Google compatibile, il progetto può
offrire un’associazione esplicita con codice/QR e un archivio locale di chiavi
fidate. Questa modalità funzionerà solo tra client che implementano il nostro
protocollo (ad esempio due installazioni Linux o un’app Android companion).
Non farà comparire il PC nella categoria Google “I tuoi dispositivi” e non
autorizzerà la Quick Share standard del Samsung ad auto-accettare.

Non presentare la modalità B come equivalente alla modalità A.

## Evidenze attuali nel repository

Il codice esistente ha alcuni pezzi di scaffolding, ma non completa il flusso:

1. `core_lib/src/hdl/blea.rs` contiene
   `receiver_service_data(..., self_share_identity: Option<[u8; 16]>)`. Con
   `Some(identity)` costruisce un annuncio senza nome in chiaro; tuttavia
   `ReceiverAdvertiser::build_payloads()` ignora `_vis` e passa sempre `None`.
   Di conseguenza il ricevitore BLE annuncia attualmente l’identità pubblica.
2. `core_lib/src/hdl/mdns.rs::build_service()` ignora `_visibility` e crea
   sempre il record normale tramite `gen_mdns_endpoint_info()`. La funzione
   `gen_self_share_mdns_endpoint_info()` in `core_lib/src/utils.rs` è solo un
   helper e non risulta collegata al percorso del server mDNS.
3. `core_lib/src/utils.rs` definisce `ENDPOINT_IDENTITY` come valore casuale
   condiviso in memoria tra i record BLE/mDNS. Non è, da solo, un’identità
   personale persistente e non è collegato a un account Google.
4. `Visibility` al momento rappresenta `Visible`, `Invisible` e `Temporarily`.
   Va verificato se `Temporarily` ha il significato atteso nell’interfaccia;
   non usarlo implicitamente come “I miei dispositivi”.
5. La scansione BLE riconosce la struttura di un annuncio con metadati cifrati,
   ma nel codice trovato non c’è un `CertificateManager` integrato che risolva
   l’identità personale.

Riferimenti di partenza:

- `core_lib/src/hdl/blea.rs`: builder e advertiser BLE.
- `core_lib/src/hdl/mdns.rs`: visibilità e pubblicazione mDNS.
- `core_lib/src/hdl/ble_client.rs`: parsing e discovery BLE.
- `core_lib/src/utils.rs`: record endpoint e helper per self-share.
- `core_lib/src/proto_src/wire_format.proto`: frame di certificato e verifica.
- `app/main/src-tauri/src`: comandi e stato applicativo.
- `app/main/src`: UI e impostazioni esposte all’utente.

Le modifiche locali già presenti in `app/main/src-tauri` non vanno sovrascritte
durante l’implementazione.

## REA: analisi del client Windows

La registrazione REA per Codex è stata applicata con autorizzazione; il backup è
in `/home/loriek/.codex/config.toml.rea.backup`. Hopper è disponibile. Ghidra
non è configurato e non va installato per forza: iniziare con il provider che
REA rende disponibile. **Riavviare o riconnettere Codex** prima di usare gli
strumenti; la registrazione nel file di configurazione non ricarica gli
strumenti nella sessione già aperta.

Target principale già presente nel workspace:

```text
quickshare-windows/msi/NearbyShareExe
```

Non aprire un database IDA al posto del file originale. Usare `open_binary` sul
PE originale e poi le operazioni effettivamente pubblicizzate dalla sessione.
Prima controllare `binary_session` se un’operazione non compare. Non assumere
che le capacità descritte dalla skill esistano nella versione collegata.

### Domande da risolvere con REA

1. Quale funzione crea il BLE service data `0xFEF3` in modalità Everyone e in
   modalità Your Devices?
2. Quale algoritmo e quali input producono i 16 byte personali dell’annuncio?
   Separare i byte pubblici, il salt e i byte cifrati; non dedurre l’algoritmo
   dal solo formato o dalla lunghezza.
3. Come viene generato, conservato, ruotato e revocato il certificato privato?
4. Come viene pubblicata la credenziale e come il client scarica le credenziali
   pubbliche degli altri dispositivi dello stesso account?
5. Quali campi account/contact/device entrano nella risoluzione e quali vengono
   usati soltanto per log o telemetria?
6. Come vengono verificati certificato, scadenza, binding e handshake prima di
   considerare il peer personale?
7. Quali chiamate sono locali e quali sono RPC/HTTP verso Google? Determinare
   host, RPC, request/response e condizioni d’uso dai flussi di codice, non da
   stringhe isolate.
8. La connessione dati tra dispositivi rimane BLE/Wi-Fi peer-to-peer dopo la
   risoluzione del certificato? Verificare separatamente discovery, identità,
   autenticazione e trasferimento.

### Evidenza e limiti

Per ogni risultato mantenere: ID Evidence REA, file/hash, funzione o stringa
esatta, tipo di prova (statica o runtime), copertura e punti ignoti. Non
descrivere stringhe statiche come traffico osservato. Non lanciare il binario
Windows né acquisire rete live senza una richiesta esplicita e un target/runtime
appropriato.

Se servono più prove, fare prima overview/inventory e poi seguire soltanto le
funzioni che rispondono alle domande sopra. Chiudere la sessione binaria al
termine. Non installare Ghidra o altri provider senza averne bisogno concreto e
senza presentare il piano richiesto dalla skill.

## Vincoli di sicurezza e privacy

- Non copiare né riutilizzare il client secret OAuth estratto dal binario
  Windows. Non inserirlo nel repository, nei log, negli esempi o nei test.
- Non inviare token, private key, chiavi di certificato o codici d’associazione
  nei log. Redigere gli eventuali dump prima di condividerli.
- Non aggirare controlli OAuth, autorizzazioni Google, scadenze dei certificati
  o verifica del peer. Se gli endpoint personali sono riservati ai client
  Google, documentare il limite e fermare l’implementazione interoperabile in
  quel punto.
- La modalità personale deve ridurre la divulgazione del nome e dell’identità;
  non promettere invisibilità radio assoluta. Un annuncio BLE può rivelare che
  esiste un dispositivo anche quando i metadati sono cifrati.
- Per l’accettazione automatica richiedere identità personale verificata,
  sessione/trasferimento valido e preferenza esplicita dell’utente. Un semplice
  match dell’endpoint ID, del MAC o del nome non basta.
- Le chiavi private devono essere persistenti ma protette con le API sicure del
  sistema, se disponibili. Evitare file in chiaro e permessi globali.

## Modello di stati richiesto

Separare la visibilità pubblicitaria dalla politica di fiducia:

```rust
enum Visibility {
    Everyone,
    Contacts,
    PersonalDevices,
    Hidden,
    TemporaryEveryone { expires_at: SystemTime },
}

enum PeerTrust {
    Unknown,
    ContactVerified,
    PersonalDeviceVerified,
    InvalidCertificate,
    ExpiredCertificate,
}
```

I nomi sopra sono una proposta di design; prima di cambiare l’API verificare
compatibilità con i binding TypeScript generati e con i settings persistiti.
Mantenere una migrazione per vecchi valori e non cambiare il significato di
`Temporarily` senza migrazione.

## Pseudocodice di implementazione

I dettagli crittografici devono essere sostituiti con quelli confermati da REA
e dal protocollo. Questo pseudocodice non è una specifica crittografica.

### Creazione dell’annuncio

```rust
fn build_receiver_advertisement(
    visibility: Visibility,
    identity: &IdentityStore,
    device_name: &str,
) -> Result<Option<Advertisement>> {
    match visibility {
        Visibility::Hidden => Ok(None),

        Visibility::Everyone | Visibility::TemporaryEveryone { .. } => {
            // Nome/record pubblici come nel protocollo verificato.
            Ok(Some(receiver_service_data(
                endpoint_id(), device_type(), device_name, l2cap_psm(), None,
            )))
        }

        Visibility::PersonalDevices => {
            let cert = identity.current_valid_personal_certificate()?;
            let encrypted_id = protocol::make_personal_advertisement_identity(
                &cert,
                device_name,
                /* parametri verificati con REA */,
            )?;
            // Non includere il nome in chiaro nel record personale.
            Ok(Some(receiver_service_data(
                endpoint_id(), device_type(), "", l2cap_psm(), Some(encrypted_id),
            )))
        }

        Visibility::Contacts => {
            let cert = identity.current_valid_contacts_certificate()?;
            let encrypted_id = protocol::make_contacts_advertisement_identity(&cert)?;
            Ok(Some(receiver_service_data(
                endpoint_id(), device_type(), "", l2cap_psm(), Some(encrypted_id),
            )))
        }
    }
}
```

Il builder BLE e il record mDNS devono rappresentare la stessa identità e
visibilità, oppure la modalità non deve pubblicare mDNS. Non lasciare che una
transizione da personale a Everyone mantenga dati cifrati vecchi, o viceversa.

### Risoluzione di un target personale

```rust
async fn resolve_target(advert: Advertisement, certs: &CertificateStore) -> Option<Target> {
    if advert.is_public() {
        return Some(target_from_public_advert(advert)?);
    }

    let candidates = certs.valid_personal_certificates_for_current_account().await?;
    for cert in candidates {
        if let Some(metadata) = protocol::decrypt_and_validate_metadata(&advert, &cert) {
            if metadata.visibility == PersonalDevices
                && metadata.account_binding == cert.account_binding()
                && cert.is_valid_now()
            {
                return Some(Target::verified_personal(metadata, cert));
            }
        }
    }
    None // Non mostrare il nome e non promuovere il peer alla UI.
}
```

Il flusso deve rifiutare certificati scaduti, binding errati, replay e dati
malformati. Il matching deve essere account-scoped, non basato solo su display
name o MAC address.

### Accettazione automatica

```rust
fn may_auto_accept(peer: &VerifiedPeer, setting: ReceivePolicy) -> bool {
    setting.auto_accept_own_devices
        && peer.trust == PeerTrust::PersonalDeviceVerified
        && peer.certificate.is_valid_now()
        && peer.handshake_verified
        && peer.transfer_is_well_formed
}
```

Se la condizione è falsa, richiedere la normale conferma; non trasformare un
errore di verifica in accettazione.

## Ordine di lavoro

1. Riconnettere Codex e verificare che gli strumenti REA compaiano.
2. Aprire `NearbyShareExe` con REA e costruire un dossier ristretto sulle
   funzioni certificate, OAuth, pubblicazione, discovery e handshake indicate
   sopra.
3. Separare i dettagli confermati dai dettagli non ricostruibili. Decidere se
   esiste una via interoperabile legittima per ottenere i certificati personali
   sul client Linux.
4. Se la via Google è disponibile e autorizzata, implementare lo storage e il
   lifecycle delle credenziali, poi collegare advertisement BLE/mDNS, discovery,
   verifica e UI.
5. Se non è disponibile, implementare il fallback con associazione locale come
   funzione distinta, chiarendo che non equivale alla modalità Google “I tuoi
   dispositivi”.
6. Migrare i settings e i binding con compatibilità esplicita; non sovrascrivere
   le modifiche locali già presenti.
7. Verificare staticamente i flussi e predisporre controlli per entrambe le
   direzioni (Linux→Samsung e Samsung→Linux), transizioni di visibilità, revoca,
   scadenza e peer non autorizzato. Eseguire i test soltanto quando richiesto.
8. Documentare ciò che è stato verificato su hardware reale separandolo dai
   risultati statici REA.

## Comandi Linux utili

Eseguire la build dal repository, senza `sudo`:

```bash
cd /percorso/del/repository
cargo check --manifest-path core_lib/Cargo.toml
```

I comandi seguenti sono esempi amministrativi facoltativi per una distro Debian
o Ubuntu. Non sono parte della procedura di pairing e non vanno lanciati
automaticamente:

```bash
# Controllare se BlueZ è già presente e attivo.
systemctl status bluetooth --no-pager

# Se BlueZ manca, installare il pacchetto della distribuzione.
sudo apt update
sudo apt install bluez

# Avviare il daemon solo se il sistema lo tiene fermo.
sudo systemctl enable --now bluetooth

# Log del daemon Bluetooth per diagnosi.
sudo journalctl -u bluetooth -b --no-pager
```

Non usare `sudo cargo`, `chmod -R 777`, né eseguire il client come root per
aggirare problemi D-Bus. Prima diagnosticare adapter, permessi D-Bus e stato del
daemon. I pacchetti e i nomi dei servizi vanno adattati alla distribuzione.

## Criteri di completamento

La modalità è pronta solo quando:

- in PersonalDevices il nome non compare in chiaro negli annunci;
- un Samsung con lo stesso account vede il client Linux come proprio dispositivo
  e un account diverso non lo risolve come tale;
- l’identità è verificata con certificato/binding/handshake, non con nome o
  indirizzo radio;
- i due versi di trasferimento rispettano la stessa politica;
- revoca, scadenza, logout e cambio account invalidano correttamente la fiducia;
- Everyone, Contacts, PersonalDevices e Hidden hanno comportamenti distinti e
  testabili;
- l’eventuale auto-accettazione è limitata a dispositivi personali verificati
  ed è controllabile dall’utente;
- la documentazione dichiara chiaramente ogni limite di compatibilità con i
  servizi Google.
