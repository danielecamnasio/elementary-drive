<p align="center"><img src="data/icons/128.png" width="96" alt=""></p>

# Drive

Un client Nextcloud leggero per **elementary OS 8**, **Linux Mint 22** e le
altre distribuzioni basate su Ubuntu 24.04 / Debian. Tiene sincronizzate le tue cartelle con
Nextcloud in entrambe le direzioni, con la grafica di elementary OS
(GTK 4 + Granite), e si integra con **File** (elementary OS) e **Nemo**
(Linux Mint).

- Solo Nextcloud: client WebDAV nativo, niente rclone, niente librerie pesanti.
- Accesso con il browser (Login Flow v2) o con una password per le app; la
  password resta nel portachiavi di sistema.
- Cartella predefinita `~/Drive` ⇄ tutto il tuo Nextcloud, più altre coppie di
  cartelle a scelta, con esclusioni.
- Conflitti mostrati in chiaro: tieni la tua versione, quella del server o entrambe.
- Si avvia con la sessione e lavora in background.

## L'integrazione con il file manager

| | File (elementary OS) | Nemo (Linux Mint) |
|---|---|---|
| Cartelle sincronizzate nei segnalibri | facoltativo (Preferenze) | sì, attivo di default |
| Sezione **Drive** ad albero nella barra laterale | con il pacchetto facoltativo qui sotto | no |
| Emblemi di stato sui file | con il pacchetto facoltativo | sì, con `nemo-python` |
| Menu contestuale **Drive** | con il pacchetto facoltativo | sì, con `nemo-python` |
| Interruttore **Mostra Rete** | con il pacchetto facoltativo | no |

Su Linux Mint il .deb installa tutto insieme: l'estensione per Nemo e, come
dipendenza, `nemo-python`. Dopo l'installazione basta riavviare Nemo
(`nemo -q`). Nemo non viene modificato.

### Aspetto

Su Linux Mint (Cinnamon) l'app ha l'aspetto delle XApp di Mint: barra del
titolo normale, barra dei menu (File, Modifica, Aiuto), barra degli strumenti
e tema Mint-Y, chiaro o scuro come il resto del sistema. Su elementary OS e
altrove ha l'aspetto di elementary. Per forzarne uno:
`DRIVE_LOOK=xapp` oppure `DRIVE_LOOK=elementary`.

Anche l'icona cambia: con i temi di icone Mint-Y (quelli di Linux Mint) è un
quadrato smussato azzurro in stile Mint, con gli altri temi è la nuvola
originale. Il sorgente è `data/icons/mint/drive-mint.svg`.

### File su elementary OS

Ci sono **due pacchetti separati**:

| Pacchetto | Cosa fa | Obbligatorio |
|---|---|---|
| `drive` | L'app di sincronizzazione. Non tocca File. | Sì |
| *File con la sezione Drive* (`io.elementary.files` con versione `…+drive1`) | File di elementary OS, stessa versione di quello installato, con la sezione **Drive** ad albero nella barra laterale, gli emblemi di stato sui file, il menu contestuale **Drive** (Copia link di condivisione, Apri su Nextcloud, Sincronizza ora, Escludi dalla sincronizzazione) e l'interruttore **Mostra Rete** nelle Preferenze di Drive. | No |

Il plugin di File non avvia mai l'app: se Drive è chiusa, File
funziona come sempre e la sezione Drive mostra solo le cartelle locali.

Quando elementary OS aggiorna File, il pacchetto modificato viene sostituito
da quello originale: la sezione Drive sparisce, la sincronizzazione continua e
le Preferenze di Drive lo segnalano. Per riaverla basta rieseguire
lo script del pacchetto di File.

## Installazione

### Flatpak

```bash
flatpak install --user drive.flatpak   # il pacchetto creato dalla CI
```

Per crearlo da sé (servono `flatpak-builder` e Flathub):

```bash
flatpak-builder --user --install --force-clean build/flatpak \
  flatpak/io.github.danielecamnasio.Drive.yml
```

Con Flatpak funzionano la sincronizzazione, i segnalibri, l'avvio all'accesso
e, su Linux Mint, gli emblemi e il menu di Nemo (l'app copia l'estensione in
`~/.local/share/nemo-python/extensions`). **Non** funzionano con Flatpak, perché
un Flatpak non può installare file di sistema né modificare altre app:

- la sezione **Drive** ad albero di File e l'interruttore **Mostra Rete**
  (servono il pacchetto .deb di File modificato);
- gli emblemi e il menu contestuale in File (il plugin fa parte dello stesso
  pacchetto .deb).

Se ti servono queste funzioni su elementary OS, usa i pacchetti .deb.

Dopo una modifica a `Cargo.lock`, rigenera le fonti per Flatpak con
`python3 flatpak/gen-cargo-sources.py Cargo.lock > flatpak/cargo-sources.json`.

### .deb

```bash
# Dipendenze per compilare l'app
sudo apt install cargo libgtk-4-dev libgranite-7-dev libsecret-1-dev
./packaging/build-app-deb.sh
sudo apt install ./dist/drive_*.deb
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
`apt-get install --allow-downgrades`). Drive continua a funzionare.

## Sviluppo

```bash
cargo run            # apre la finestra
cargo run -- -b      # parte in background
cargo test
```

- `src/` l'app (Rust, gtk4-rs, granite-rs).
- `nemo-integration/` l'estensione Python per Nemo (emblemi + menu contestuale).
- `flatpak/` il manifest Flatpak.
- `files-integration/` la sezione Drive (`DriveListBox.vala`), la patch per
  File 7.3.x e il plugin `drive` (emblemi + menu contestuale).
- L'app parla con File e Nemo tramite `~/.config/drive/sidebar.ini`
  (cartelle e stato) e l'interfaccia D-Bus
  `io.github.danielecamnasio.Drive.Files`.

## Licenza e crediti

GPL-3.0-or-later. Drive è nato come fork di
[Celeste](https://github.com/hwittenborn/celeste) di Hunter Wittenborn ed è
stato riscritto da zero per Nextcloud ed elementary OS. La parte per File è
derivata da [elementary/files](https://github.com/elementary/files) (GPL-2.0+).
