# AUR development package

`rogue-launcher-git` builds the current `master` from GitHub. It is the package
to use while the project is changing quickly: AUR helpers with `--devel`
rebuild it from the latest commit.

```sh
yay -S rogue-launcher-git
# or
paru -S rogue-launcher-git
```

Update a development install:

```sh
yay -Syu --devel
# or
paru -Syu --devel
```

This package conflicts with the stable `rogue-launcher` package because both
install `/usr/bin/rogue-launcher`. Install one or the other.

The package is prepared in this directory. To publish it, follow the same AUR
steps as `packaging/aur/README.md`, using the repository name
`rogue-launcher-git` and this PKGBUILD plus its `.SRCINFO`.
