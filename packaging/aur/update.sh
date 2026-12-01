#!/usr/bin/env bash
# Updates the stable AUR package to the current repository commit.
#
# Use this after a release or after committing and pushing a change you want
# the stable package to build. The development package (`rogue-launcher-git`)
# updates itself from master and does not need this script.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")"
repo="$(cd ../.. && pwd)"

if ! git -C "$repo" diff --quiet || ! git -C "$repo" diff --cached --quiet; then
  echo "The repository has uncommitted changes; commit and push them first." >&2
  exit 1
fi

version=$(awk -F'"' '/^version = / {print $2; exit}' "$repo/Cargo.toml")
commit=$(git -C "$repo" rev-parse HEAD)
# codeload serves the archive immediately after a push; the github.com/archive
# redirect can answer 404 for a while.
url="https://codeload.github.com/xBh4ne/rogue-launcher/tar.gz/$commit"

if ! curl -fsSL "$url" -o /tmp/rogue-launcher-aur-update.tar.gz; then
  echo "Could not download $url. Is the commit pushed to GitHub?" >&2
  exit 1
fi
hash=$(sha256sum /tmp/rogue-launcher-aur-update.tar.gz | awk '{print $1}')
rm -f /tmp/rogue-launcher-aur-update.tar.gz

sed -i "s/^pkgver=.*/pkgver=$version/" PKGBUILD
sed -i "s/^_commit=.*/_commit=$commit/" PKGBUILD
sed -i "s/^sha256sums=.*/sha256sums=('$hash')/" PKGBUILD
makepkg --printsrcinfo > .SRCINFO

echo "Updated $pkgname to $version ($commit)."
echo "Copy PKGBUILD and .SRCINFO into the AUR clone, commit and push."
