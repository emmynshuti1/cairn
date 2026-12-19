#!/bin/sh
# Installs Cairn for the current user (no root needed):
#   ~/.local/bin/cairn, a menu entry and an icon. "./install.sh --remove" undoes it.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
bin="$HOME/.local/bin"
share="${XDG_DATA_HOME:-$HOME/.local/share}"
entry="$share/applications/cairn.desktop"
icon="$share/icons/hicolor/scalable/apps/cairn.svg"
if [ "${1:-}" = "--remove" ]; then
  rm -f "$bin/cairn" "$entry" "$icon"
  echo "Cairn was removed. Your settings in $share/cairn were kept."
  exit 0
fi
mkdir -p "$bin" "$(dirname "$entry")" "$(dirname "$icon")"
install -m 755 "$here/cairn" "$bin/cairn"
install -m 644 "$here/cairn.svg" "$icon"
sed "s|^Exec=cairn|Exec=$bin/cairn|" "$here/cairn.desktop" > "$entry"
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$(dirname "$entry")" || true
if command -v ldconfig >/dev/null 2>&1 && ! ldconfig -p | grep -q libxkbcommon-x11; then
  echo "Note: on X11 desktops Cairn needs libxkbcommon-x11 (Debian/Ubuntu: sudo apt install libxkbcommon-x11-0)."
fi
echo "Installed. Start it from your app menu or run: cairn"
echo "For a keyboard shortcut, assign one to \"$bin/cairn\" in your desktop's keyboard settings."
