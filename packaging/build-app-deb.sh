#!/bin/bash
# Build the drive .deb (the app alone, it does not touch File).
#
#   ./packaging/build-app-deb.sh        → dist/drive_<version>_<arch>.deb
set -euo pipefail

cd "$(dirname "$0")/.."
APP_ID=io.github.danielecamnasio.Drive
VERSION=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
ARCH=$(dpkg --print-architecture)
STAGE=build/deb/drive
OUT=dist

cargo build --release --locked 2>/dev/null || cargo build --release

rm -rf "$STAGE"
install -Dm755 target/release/drive "$STAGE/usr/bin/drive"
install -Dm644 "data/$APP_ID.desktop" "$STAGE/usr/share/applications/$APP_ID.desktop"
install -Dm644 "data/$APP_ID.metainfo.xml" "$STAGE/usr/share/metainfo/$APP_ID.metainfo.xml"
for size in 16 24 32 48 64 128 256 512; do
    install -Dm644 "data/icons/$size.png" \
        "$STAGE/usr/share/icons/hicolor/${size}x${size}/apps/$APP_ID.png"
done
# Linux Mint: a Mint-Y style icon (rounded light-blue square). It goes in
# the Mint-Y theme, which every Mint-Y-* variant inherits, so Mint shows it
# and every other icon theme keeps the hicolor icon above.
for png in data/icons/mint/*.png; do
    name=$(basename "$png" .png)
    install -Dm644 "$png" "$STAGE/usr/share/icons/Mint-Y/apps/$name/$APP_ID.png"
done
# Emblems used by the File plugin (synced, syncing, error, paused).
for svg in data/emblems/*.svg; do
    install -Dm644 "$svg" "$STAGE/usr/share/icons/hicolor/scalable/emblems/$(basename "$svg")"
done
# Nemo extension (Linux Mint): used when nemo-python is installed.
install -Dm644 nemo-integration/drive.py \
    "$STAGE/usr/share/nemo-python/extensions/drive.py"
install -Dm644 LICENSE "$STAGE/usr/share/doc/drive/copyright"

# Runtime libraries, computed from the binary.
mkdir -p build/deb/shlibs/debian
cat > build/deb/shlibs/debian/control <<CONTROL
Source: drive

Package: drive
Architecture: any
CONTROL
DEPENDS=$(cd build/deb/shlibs && dpkg-shlibdeps -O "../../../$STAGE/usr/bin/drive" 2>/dev/null | sed 's/^shlibs:Depends=//')

# On Linux Mint this pulls in nemo-python, so the Nemo extension works right
# away; on elementary OS (File) and GNOME (Files) it is already satisfied.
# Linux Mint does not install Recommends by default, hence Depends.
FM_DEPENDS="nemo-python | io.elementary.files | pantheon-files | nautilus"

SIZE=$(du -sk "$STAGE" | cut -f1)
mkdir -p "$STAGE/DEBIAN"
cat > "$STAGE/DEBIAN/control" <<CONTROL
Package: drive
Version: $VERSION
Architecture: $ARCH
Maintainer: Drive <noreply@github.com>
Installed-Size: $SIZE
Depends: $DEPENDS, gnome-keyring | org.freedesktop.secrets, $FM_DEPENDS
Conflicts: elementary-drive
Replaces: elementary-drive
Section: net
Priority: optional
Homepage: https://github.com/danielecamnasio/elementary-drive
Description: Light Nextcloud client for elementary OS and Linux Mint
 Drive keeps your folders in sync with Nextcloud in both
 directions. It follows the elementary OS look and integrates with the file
 manager: on elementary OS, with the optional "File with the Drive section"
 package, the synced folders appear as a tree in File's sidebar; on Linux
 Mint, with nemo-python, Nemo shows sync emblems and an Drive
 context menu. The synced folders are also added to the bookmarks.
CONTROL

install -m755 packaging/postinst "$STAGE/DEBIAN/postinst"
install -m755 packaging/postrm "$STAGE/DEBIAN/postrm"

mkdir -p "$OUT"
dpkg-deb --root-owner-group --build "$STAGE" "$OUT/drive_${VERSION}_${ARCH}.deb"
echo "Creato: $OUT/drive_${VERSION}_${ARCH}.deb"
