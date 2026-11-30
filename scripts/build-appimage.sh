#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Builds the x86_64 AppImage published with GitHub releases.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"

if command -v appimagetool >/dev/null 2>&1; then
  appimagetool="$(command -v appimagetool)"
elif [[ -n "${APPIMAGETOOL:-}" && -x "${APPIMAGETOOL}" ]]; then
  appimagetool="$APPIMAGETOOL"
else
  echo "appimagetool not found. Set APPIMAGETOOL or install appimagetool." >&2
  exit 1
fi

echo "Building release binary..."
cargo build --release --workspace

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
appdir="$work/AppDir"
mkdir -p \
  "$appdir/usr/bin" \
  "$appdir/usr/share/applications" \
  "$appdir/usr/share/icons/hicolor/scalable/apps" \
  "$appdir/usr/share/icons/hicolor/symbolic/apps" \
  "$appdir/usr/share/rogue-launcher"

install -Dm755 target/release/rogue-launcher "$appdir/usr/bin/rogue-launcher"
install -Dm755 third_party/winetricks/winetricks \
  "$appdir/usr/share/rogue-launcher/winetricks"
install -Dm644 third_party/winetricks/COPYING \
  "$appdir/usr/share/rogue-launcher/winetricks-COPYING"
install -Dm644 assets/io.github.xBh4ne.LauncherX.desktop \
  "$appdir/io.github.xBh4ne.LauncherX.desktop"
install -Dm644 assets/icons/hicolor/scalable/apps/io.github.xBh4ne.LauncherX.svg \
  "$appdir/io.github.xBh4ne.LauncherX.svg"
install -Dm644 assets/io.github.xBh4ne.LauncherX.desktop \
  "$appdir/usr/share/applications/io.github.xBh4ne.LauncherX.desktop"
install -Dm644 assets/icons/hicolor/scalable/apps/io.github.xBh4ne.LauncherX.svg \
  "$appdir/usr/share/icons/hicolor/scalable/apps/io.github.xBh4ne.LauncherX.svg"
for icon in assets/icons/hicolor/symbolic/apps/*.svg; do
  install -Dm644 "$icon" \
    "$appdir/usr/share/icons/hicolor/symbolic/apps/$(basename "$icon")"
done

cat > "$appdir/AppRun" <<'EOF'
#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
export APPDIR="$HERE"
exec "$HERE/usr/bin/rogue-launcher" "$@"
EOF
chmod +x "$appdir/AppRun"

output="$root/target/RogueLauncher-x86_64.AppImage"
rm -f "$output"
echo "Creating $output..."
ARCH=x86_64 "$appimagetool" "$appdir" "$output"
chmod +x "$output"
echo "Built $output"
