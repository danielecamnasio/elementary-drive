#!/bin/bash
# Build "File with the Drive section": the File app (io.elementary.files) of
# THIS system, same version, plus
#   - the "Drive" sidebar section with the tree of synced folders;
#   - the "sidebar-show-network" setting (Elementary Drive → Preferences);
#   - the Elementary Drive plugin (emblems + context menu).
#
# The packages keep the names of the ones installed, with "+drive1" added to
# the version, so they replace them cleanly. An elementary OS update of File
# replaces them back with the stock File: Elementary Drive keeps syncing and
# its Preferences say that the Drive section is gone. Run this script again
# after such an update to get it back. To go back to the stock File by hand:
#   ./packaging/restore-stock-files.sh
#
# Usage: ./packaging/build-files-deb.sh [files-version]
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
WORK="$ROOT/build/files"
OUT="$ROOT/dist"
SUFFIX="+drive1"
ARCH=$(dpkg --print-architecture)

# Packages that hold the installed File, e.g. io.elementary.files and its library.
owner() { dpkg -S "$1" 2>/dev/null | head -1 | cut -d: -f1; }
APP_PKG=$(owner /usr/bin/io.elementary.files || true)
LIB_PKG=$(dpkg -S 'libpantheon-files-core.so.*' 2>/dev/null | head -1 | cut -d: -f1 || true)
if [ -z "$APP_PKG" ]; then
    echo "File (io.elementary.files) non è installato con apt: impossibile continuare." >&2
    exit 1
fi
STOCK_VERSION=$(dpkg-query -W -f='${Version}' "$APP_PKG")
UPSTREAM=${1:-$(echo "$STOCK_VERSION" | grep -oE '^[0-9]+\.[0-9]+\.[0-9]+')}
echo "File installato: $APP_PKG $STOCK_VERSION (sorgente $UPSTREAM)"
if [[ "$STOCK_VERSION" == *"$SUFFIX"* ]]; then
    echo "È già installato File con la sezione Drive. Per ricompilarlo, torna prima a File originale." >&2
    exit 1
fi

rm -rf "$WORK"
mkdir -p "$WORK" "$OUT"
git clone --quiet --depth 1 --branch "$UPSTREAM" https://github.com/elementary/files.git "$WORK/src"

cd "$WORK/src"
cp "$ROOT/files-integration/src/View/Sidebar/DriveListBox.vala" src/View/Sidebar/
cp -r "$ROOT/files-integration/plugins/elementary-drive" plugins/
if ! patch -p1 --forward < "$ROOT/files-integration/files-sidebar-drive.patch"; then
    echo "La modifica non si applica a File $UPSTREAM: serve aggiornare Elementary Drive." >&2
    exit 1
fi

meson setup "$WORK/build" --prefix=/usr --buildtype=release
meson compile -C "$WORK/build"
DESTDIR="$WORK/root" meson install -C "$WORK/build" --no-rebuild >/dev/null

# Split the build like the installed packages: each file goes to the package
# that owns it today; new files (the plugin) go to the app package.
declare -A OWNER
for pkg in $APP_PKG $LIB_PKG; do
    while read -r f; do
        [ -f "$f" ] || [ -L "$f" ] || continue
        OWNER["$f"]=$pkg
    done < <(dpkg -L "$pkg")
done

for pkg in $APP_PKG $LIB_PKG; do
    rm -rf "$WORK/pkg/$pkg"
    mkdir -p "$WORK/pkg/$pkg/DEBIAN"
done

cd "$WORK/root"
while read -r f; do
    path="/${f#./}"
    case "$path" in
        /usr/include/*|*.vapi|*.deps|*/pkgconfig/*) continue ;;  # development files
    esac
    pkg=${OWNER[$path]:-$APP_PKG}
    mkdir -p "$WORK/pkg/$pkg$(dirname "$path")"
    cp -a "$f" "$WORK/pkg/$pkg$path"
done < <(find . \( -type f -o -type l \))

for pkg in $APP_PKG $LIB_PKG; do
    dir="$WORK/pkg/$pkg"
    version=$(dpkg-query -W -f='${Version}' "$pkg")$SUFFIX
    # Same fields as the stock package (dependencies included), new version.
    dpkg-query -s "$pkg" \
        | grep -vE '^(Status|Installed-Size|Version|Conffiles|Description|Source)' \
        | sed '/^ /d' > "$dir/DEBIAN/control"
    # Exact-version links between the two packages must follow the new version.
    sed -i "s/(= ${STOCK_VERSION//./\\.})/(= $STOCK_VERSION$SUFFIX)/g" "$dir/DEBIAN/control"
    {
        echo "Version: $version"
        echo "Installed-Size: $(du -sk "$dir" | cut -f1)"
        echo "Description: File with the Drive section (Elementary Drive)"
        echo " The File app of elementary OS with the \"Drive\" sidebar section,"
        echo " the setting to hide the Network section and the Elementary Drive plugin."
    } >> "$dir/DEBIAN/control"
    # Same maintainer scripts as the stock package (schemas, desktop database).
    for script in postinst postrm; do
        if [ -f "/var/lib/dpkg/info/$pkg.$script" ]; then
            install -m755 "/var/lib/dpkg/info/$pkg.$script" "$dir/DEBIAN/$script"
        elif [ -f "/var/lib/dpkg/info/$pkg:$ARCH.$script" ]; then
            install -m755 "/var/lib/dpkg/info/$pkg:$ARCH.$script" "$dir/DEBIAN/$script"
        fi
    done
    dpkg-deb --root-owner-group --build "$dir" "$OUT/${pkg}_${version}_${ARCH}.deb" >/dev/null
    echo "Creato: $OUT/${pkg}_${version}_${ARCH}.deb"
done

cat <<MSG

Per installare:
  sudo apt install $(for p in $APP_PKG $LIB_PKG; do printf '%s ' "$OUT/${p}_$(dpkg-query -W -f='${Version}' "$p")${SUFFIX}_${ARCH}.deb"; done)
Poi chiudi e riapri File (io.elementary.files -q).
MSG
