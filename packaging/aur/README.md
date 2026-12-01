togli# AUR package

This directory contains the AUR package for Rogue Launcher. The package
installs the release tag `v1.0` and lets pacman install the runtime
dependencies automatically.

## Install from the AUR

On Arch or CachyOS, once the package is published:

```sh
yay -S rogue-launcher
```

or:

```sh
paru -S rogue-launcher
```

Pacman will install GTK 4, Libadwaita, umu-launcher, cabextract, curl and
xdg-utils. Steam and Proton remain optional because they are large and only
needed for Steam and Windows games:

```sh
sudo pacman -S --needed steam
```

On CachyOS, `umu-launcher` is available in the CachyOS repository. On vanilla
Arch, install it from its project page or the AUR if it is not in the official
repositories.

## Publish to the AUR

The package name `rogue-launcher` is currently free on the AUR.

1. Create an AUR account and add your SSH public key to it.
2. Clone the empty AUR repository:

   ```sh
   git clone ssh://aur@aur.archlinux.org/rogue-launcher.git
   cd rogue-launcher
   ```

3. Copy `PKGBUILD` and `.SRCINFO` from this directory into the clone.
4. Update the maintainer line in `PKGBUILD` with your name and email.
5. Regenerate `.SRCINFO` after any PKGBUILD change:

   ```sh
   makepkg --printsrcinfo > .SRCINFO
   ```

6. Commit and push:

   ```sh
   git add PKGBUILD .SRCINFO
   git commit -m "Initial upload: rogue-launcher 1.0.0-1"
   git push
   ```

After that, `yay -S rogue-launcher` or `paru -S rogue-launcher` installs the
application with its dependencies.

`rogue-launcher-git` builds the current `master`, so it is the easiest package
to use while developing. Install it with `yay -S rogue-launcher-git` and update
it with `yay -Syu --devel` (or the paru equivalent).

The stable package can be updated with:

```sh
./packaging/aur/update.sh
```

The script requires a clean tree and a commit already pushed to GitHub. It
updates `pkgver`, `_commit`, `sha256sums` and `.SRCINFO`. Copy the two files to
the AUR clone, commit and push.

## Notes

- The AUR package builds from the source tag. When a new release is published,
  update `pkgver`, the source tag and `sha256sums`, then regenerate
  `.SRCINFO`.
- The AUR package builds from the commit pinned in `_commit`. The `v1.0` tag
  can move when a release asset is updated, so the package pins the commit and
  its tarball checksum instead of the tag.
- The AppImage cannot install system packages. It needs GTK/Libadwaita and the
  runtime tools already installed; the AUR package is the recommended path on
  Arch and CachyOS.
- The package installs the bundled winetricks under
  `/usr/share/rogue-launcher/`; the application finds it from `/usr/bin`.
