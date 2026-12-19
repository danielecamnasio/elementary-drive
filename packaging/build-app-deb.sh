#!/bin/bash
# Build the elementary-drive .deb (the app alone, it does not touch File).
#
#   ./packaging/build-app-deb.sh        → dist/elementary-drive_<version>_<arch>.deb
set -euo pipefail

cd "$(dirname "$0")/.."
APP_ID=io.github.danielecamnasio.ElementaryDrive
VERSION=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
ARCH=$(dpkg --print-architecture)
STAGE=build/deb/elementary-drive
OUT=dist

cargo build --release --locked 2>/dev/null || cargo build --release

rm -rf "$STAGE"
install -Dm755 target/release/elementary-drive "$STAGE/usr/bin/elementary-drive"
install -Dm644 "data/$APP_ID.desktop" "$STAGE/usr/share/applications/$APP_ID.desktop"
install -Dm644 "data/$APP_ID.metainfo.xml" "$STAGE/usr/share/metainfo/$APP_ID.metainfo.xml"
for size in 16 24 32 48 64 128 256 512; do
    install -Dm644 "data/icons/$size.png" \
        "$STAGE/usr/share/icons/hicolor/${size}x${size}/apps/$APP_ID.png"
done
# Emblems used by the File plugin (synced, syncing, error, paused).
for svg in data/emblems/*.svg; do
    install -Dm644 "$svg" "$STAGE/usr/share/icons/hicolor/scalable/emblems/$(basename "$svg")"
done
# Nemo extension (Linux Mint): used when nemo-python is installed.
install -Dm644 nemo-integration/elementary-drive.py \
    "$STAGE/usr/share/nemo-python/extensions/elementary-drive.py"
install -Dm644 LICENSE "$STAGE/usr/share/doc/elementary-drive/copyright"

# Runtime libraries, computed from the binary.
mkdir -p build/deb/shlibs/debian
cat > build/deb/shlibs/debian/control <<CONTROL
Source: elementary-drive

Package: elementary-drive
Architecture: any
CONTROL
DEPENDS=$(cd build/deb/shlibs && dpkg-shlibdeps -O "../../../$STAGE/usr/bin/elementary-drive" 2>/dev/null | sed 's/^shlibs:Depends=//')

# On Linux Mint this pulls in nemo-python, so the Nemo extension works right
# away; on elementary OS (File) and GNOME (Files) it is already satisfied.
# Linux Mint does not install Recommends by default, hence Depends.
FM_DEPENDS="nemo-python | io.elementary.files | pantheon-files | nautilus"

SIZE=$(du -sk "$STAGE" | cut -f1)
mkdir -p "$STAGE/DEBIAN"
cat > "$STAGE/DEBIAN/control" <<CONTROL
Package: elementary-drive
Version: $VERSION
Architecture: $ARCH
Maintainer: Elementary Drive <noreply@github.com>
Installed-Size: $SIZE
Depends: $DEPENDS, gnome-keyring | org.freedesktop.secrets, $FM_DEPENDS
Section: net
Priority: optional
Homepage: https://github.com/danielecamnasio/elementary-drive
Description: Light Nextcloud client for elementary OS
 Elementary Drive keeps your folders in sync with Nextcloud in both
 directions. It follows the elementary OS look and integrates with the file
 manager: on elementary OS, with the optional "File with the Drive section"
 package, the synced folders appear as a tree in File's sidebar; on Linux
 Mint, with nemo-python, Nemo shows sync emblems and an Elementary Drive
 context menu. The synced folders are also added to the bookmarks.
CONTROL

install -m755 packaging/postinst "$STAGE/DEBIAN/postinst"

mkdir -p "$OUT"
dpkg-deb --root-owner-group --build "$STAGE" "$OUT/elementary-drive_${VERSION}_${ARCH}.deb"
echo "Creato: $OUT/elementary-drive_${VERSION}_${ARCH}.deb"
