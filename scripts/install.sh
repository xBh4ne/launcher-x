#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Installs Launcher X into the current user's XDG directories.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
prefix="${PREFIX:-$HOME/.local}"

echo "Building Launcher X..."
cargo build --release --manifest-path "$root/Cargo.toml"

install -Dm755 "$root/target/release/launcher-x" "$prefix/bin/launcher-x"
install -Dm644 "$root/assets/io.github.xBh4ne.LauncherX.desktop" \
  "$prefix/share/applications/io.github.xBh4ne.LauncherX.desktop"
install -Dm644 "$root/assets/io.github.xBh4ne.LauncherX.svg" \
  "$prefix/share/icons/hicolor/scalable/apps/io.github.xBh4ne.LauncherX.svg"
install -Dm644 "$root/assets/icons/hicolor/symbolic/apps/globe-symbolic.svg" \
  "$prefix/share/icons/hicolor/symbolic/apps/globe-symbolic.svg"
install -Dm644 "$root/assets/icons/hicolor/symbolic/apps/steam-symbolic.svg" \
  "$prefix/share/icons/hicolor/symbolic/apps/steam-symbolic.svg"
install -Dm644 "$root/assets/icons/hicolor/symbolic/apps/space-symbolic.svg" \
  "$prefix/share/icons/hicolor/symbolic/apps/space-symbolic.svg"

if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database "$prefix/share/applications" || true
fi

echo "Installed to $prefix/bin/launcher-x"
