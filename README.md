<p align="center"><img src="data/icons/128.png" width="96" alt=""></p>

# Elementary Drive

Un client Nextcloud leggero per **elementary OS 8** e le altre distribuzioni
basate su Ubuntu 24.04 / Debian. Tiene sincronizzate le tue cartelle con
Nextcloud in entrambe le direzioni, con la grafica di elementary OS
(GTK 4 + Granite), e si integra con **File**.

- Solo Nextcloud: client WebDAV nativo, niente rclone, niente librerie pesanti.
- Accesso con il browser (Login Flow v2) o con una password per le app; la
  password resta nel portachiavi di sistema.
- Cartella predefinita `~/Drive` ⇄ tutto il tuo Nextcloud, più altre coppie di
  cartelle a scelta, con esclusioni.
- Conflitti mostrati in chiaro: tieni la tua versione, quella del server o entrambe.
- Si avvia con la sessione e lavora in background.

## L'integrazione con File

Ci sono **due pacchetti separati**:

| Pacchetto | Cosa fa | Obbligatorio |
|---|---|---|
| `elementary-drive` | L'app di sincronizzazione. Non tocca File. | Sì |
| *File con la sezione Drive* (`io.elementary.files` con versione `…+drive1`) | File di elementary OS, stessa versione di quello installato, con la sezione **Drive** ad albero nella barra laterale, gli emblemi di stato sui file, il menu contestuale **Elementary Drive** (Copia link di condivisione, Apri su Nextcloud, Sincronizza ora, Escludi dalla sincronizzazione) e l'interruttore **Mostra Rete** nelle Preferenze di Elementary Drive. | No |

Il plugin di File non avvia mai l'app: se Elementary Drive è chiusa, File
funziona come sempre e la sezione Drive mostra solo le cartelle locali.

Quando elementary OS aggiorna File, il pacchetto modificato viene sostituito
da quello originale: la sezione Drive sparisce, la sincronizzazione continua e
le Preferenze di Elementary Drive lo segnalano. Per riaverla basta rieseguire
lo script del pacchetto di File.

## Installazione

```bash
# Dipendenze per compilare l'app
sudo apt install cargo libgtk-4-dev libgranite-7-dev libsecret-1-dev
./packaging/build-app-deb.sh
sudo apt install ./dist/elementary-drive_*.deb
```

Facoltativo, la sezione Drive in File:

```bash
sudo apt install git meson valac gettext libgee-0.8-dev libgtk-3-dev libgranite-dev \
  libhandy-1-dev libportal-dev libportal-gtk3-dev libpoppler-glib-dev \
  libsqlite3-dev libcanberra-dev libgit2-glib-1.0-dev libcloudproviders-dev \
  libzeitgeist-2.0-dev desktop-file-utils
./packaging/build-files-deb.sh      # scarica il sorgente della versione di File installata
sudo apt install ./dist/*+drive1_*.deb
io.elementary.files -q              # riapri File
```

### Tornare a File originale

```bash
./packaging/restore-stock-files.sh
```

Reinstalla dai repository la versione originale di File (con
`apt-get install --allow-downgrades`). Elementary Drive continua a funzionare.

## Sviluppo

```bash
cargo run            # apre la finestra
cargo run -- -b      # parte in background
cargo test
```

- `src/` l'app (Rust, gtk4-rs, granite-rs).
- `files-integration/` la sezione Drive (`DriveListBox.vala`), la patch per
  File 7.3.x e il plugin `elementary-drive` (emblemi + menu contestuale).
- L'app parla con File tramite `~/.config/elementary-drive/sidebar.ini`
  (cartelle e stato) e l'interfaccia D-Bus
  `io.github.danielecamnasio.ElementaryDrive.Files`.

## Licenza e crediti

GPL-3.0-or-later. Elementary Drive è nato come fork di
[Celeste](https://github.com/hwittenborn/celeste) di Hunter Wittenborn ed è
stato riscritto da zero per Nextcloud ed elementary OS. La parte per File è
derivata da [elementary/files](https://github.com/elementary/files) (GPL-2.0+).
