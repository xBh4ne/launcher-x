# winetricks

Bundled copy of [winetricks](https://github.com/Winetricks/winetricks), used by
Rogue Launcher to install common Windows components into a game's WINEPREFIX.

- Version: 20260125
- Source: https://raw.githubusercontent.com/Winetricks/winetricks/20260125/src/winetricks
- SHA-256: `431f82fc74000e6c864409f1d8fb495d696c03928808e3e8acffc45179312a7b`
- License: LGPL-2.1-or-later, see `COPYING`

The script is shipped unchanged. It downloads the actual Microsoft
redistributables at runtime; no Microsoft binaries are included in this
repository or in the AppImage. Some verbs also need the system `cabextract`
and `curl` or `wget` programs.
