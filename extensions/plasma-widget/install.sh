#!/usr/bin/env bash
# Installs or updates the "Tiny Dictate" KDE Plasma 6 widget for the current user (no root needed).
set -euo pipefail
cd "$(dirname "$(readlink -f "$0")")"

id="local.tiny.dictate"

if (cd / && kpackagetool6 -t Plasma/Applet -s "$id") >/dev/null 2>&1; then
    kpackagetool6 -t Plasma/Applet -u "./$id"
    echo "Updated $id."
    echo "If the widget is already on your panel, restart Plasma to reload it:"
    echo "  systemctl --user restart plasma-plasmashell"
else
    kpackagetool6 -t Plasma/Applet -i "./$id"
    echo "Installed $id."
    echo "Right-click your panel -> Add or Manage Widgets -> Tiny Dictate."
fi
