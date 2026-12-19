#!/bin/bash
# Go back to the stock File of elementary OS, removing the Drive section.
# Elementary Drive keeps working; only the tree in File's sidebar goes away.
set -euo pipefail

PKGS=$(dpkg-query -W -f='${Package} ${Version}\n' 2>/dev/null | awk '$2 ~ /\+drive[0-9]+$/ {print $1}')
if [ -z "$PKGS" ]; then
    echo "È già installato File originale."
    exit 0
fi

sudo apt-get update
ARGS=()
for pkg in $PKGS; do
    stock=$(apt-cache madison "$pkg" | awk -F'|' '{gsub(/ /,"",$2); print $2}' | grep -v '+drive' | head -1)
    if [ -z "$stock" ]; then
        echo "Nessuna versione originale di $pkg trovata nei repository." >&2
        exit 1
    fi
    ARGS+=("$pkg=$stock")
done
sudo apt-get install -y --allow-downgrades "${ARGS[@]}"
echo "Fatto: chiudi e riapri File (io.elementary.files -q)."
