# Launcher X

A minimal Linux game launcher that puts **Steam**, **Epic Games** and **DRM-free /
online-fix games** in one grid. It reads local installation data only: no accounts,
no login, no launcher synchronization and almost no configuration.

Built with Rust, GTK 4 and Libadwaita. Windows games normally run through
[umu-launcher](https://github.com/Open-Wine-Components/umu-launcher) with a
system-wide Proton installation; online-fix games use our own Proton launch path.

> Early alpha: the important paths work, but visual details are still being
> polished and the distro support matrix is small.

## Features

- **Steam import** from `libraryfolders.vdf` and `appmanifest_*.acf` on all
  library drives (including Flatpak Steam). Proton builds, Steam Linux Runtimes
  and redistributables are filtered out, so only real games appear. Games launch
  with `steam -applaunch <appid>`.
- **Epic import** from the official native launcher's `installations.jsonl`,
  `library-cache.json` and `catalog-cache.json`. Games launch through the
  `com.epicgames.launcher://` URI handler, or directly through Proton/umu if
  preferred.
- **Game folders**: pick one or more folders; every subfolder becomes a game.
  The launcher finds the best executable (skipping installers and
  redistributables), detects online-fix files and rescans when asked. IDs are
  stable across rescans, so renames and executable choices survive. Local games
  are also exposed as `.desktop` entries in the system application menu.
- **Online-fix support** based on
  [onlinefix-linux](https://github.com/ZzEdovec/onlinefix-linux): markers such as
  `OnlineFix*.dll`, `steamfix.ini`, `winmm.txt`, `dlllist.txt`,
  `launch_data.of*` and `winmm/winhttp.dll` + `steam_api*.dll` are detected,
  `RealAppId`/`FakeAppId` are parsed and `WINEDLLOVERRIDES` is rebuilt on every
  launch. Games without a fix keep their normal launch mode.
- **Covers** from [SteamGridDB](https://www.steamgriddb.com/), with a manual
  picker and a "refresh all" action. Choose **static** or **animated**
  (WebP/APNG) covers; if animated grids are missing, static ones are used
  instead. Animated frames are decoded on worker threads, so the UI stays fast.
  Epic games can also use their official catalog art without an API key.
- Responsive Cartridges-style grid: the number of columns follows the cover size
  and the window width. Tiles show only the game name (long titles scroll on
  hover), a play icon appears on hover and a spinner shows while launching.
  Categories (All / Steam / Epic / Local / Online-fix) live in a collapsible
  sidebar; a redesigned compact list view is also available.
- Preferences for a **cover size slider**, **UI language** (English/Italian,
  auto-detected from the system locale), global Proton, global environment
  variables, WINEPREFIX parent folder for local games and optional automatic
  Steam start for online-fix games.
- Per-game editor with **autosave** on focus loss / switch changes: name,
  executable, arguments, working directory, launch mode, Proton version,
  WINEPREFIX, environment variables, DLL overrides and cover.

## Requirements

- Linux with GTK 4.22+ and Libadwaita 1.9+ (GTK 4.24 / Libadwaita 1.10 also tested)
- Rust 1.92+ (edition 2024) when building from source
- `umu-launcher` for Windows games without online-fix
- Steam and/or the official Epic Games Launcher if you want to import them
- `xdg-open` (or `gio`) for Epic URI launches
- A [SteamGridDB API key](https://www.steamgriddb.com/api/v2) for online covers

Build dependencies (Arch):

```sh
sudo pacman -S gtk4 libadwaita rust
```

Build dependencies (Debian/Ubuntu):

```sh
sudo apt install libgtk-4-dev libadwaita-1-dev cargo rustc
```

## Install

### AppImage (early alpha)

A prerelease x86_64 AppImage is attached to the
[latest release](https://github.com/xBh4ne/launcher-x/releases). The repo is
private, so you need access to it to download the asset.

```sh
chmod +x LauncherX-x86_64.AppImage
./LauncherX-x86_64.AppImage
```

The AppImage does **not** bundle GTK 4 or Libadwaita: the system must provide
`libgtk-4.so.1` and `libadwaita-1.so.0`. Running it directly requires FUSE;
without FUSE use:

```sh
./LauncherX-x86_64.AppImage --appimage-extract-and-run
```

### From source

```sh
git clone https://github.com/xBh4ne/launcher-x.git
cd launcher-x
./scripts/install.sh
```

This builds a release binary and installs it, the `.desktop` file and the icon
under `~/.local`. To build only:

```sh
cargo build --release -p launcher-x
```

Useful flags: `launcher-x --scan` forces a rescan on startup and
`launcher-x --preferences` opens Preferences directly, `--check <game-id>`
prints the resolved launch command and `--launch <game-id>` starts a game
directly (both useful when debugging a launch).

## Usage

1. Launch **Launcher X** (or run `launcher-x`).
2. Installed Steam and Epic games are imported automatically on first start.
   Use the refresh button in the header bar to rescan at any time.
3. To add games that do not use a launcher, click the **+** button and select a
   **folder containing games**. Each direct subfolder is imported as one game;
   the launcher picks the most likely executable. Add more folders in
   **Preferences → Game folders** and press refresh to rescan.
4. **Left-click** a tile (or list row) to launch a game; **right-click** to edit
   it. The sidebar toggle in the header bar opens/closes the category list; the
   search icon opens the search field and the view toggle switches between the
   grid (default) and the list. Changes in the game editor are saved
   automatically; **Remove** only hides a game from the library and never
   deletes files.
5. Open **Preferences → Covers** to paste your SteamGridDB API key, pick the
   **Animated covers** switch and adjust **Cover size**. Under
   **Preferences → Local games** you can set a custom parent folder for the
   WINEPREFIXes of local games. **Preferences → Language** selects English or
   Italian (restart the app to apply it). The API key is stored only in
   `~/.config/launcher-x/config.json` and is never included in this repository.
   You can also provide it through the `LAUNCHERX_SGDB_KEY` environment variable.

### How online-fix games are launched

Online-fix games are handled entirely by Launcher X; there is no delegation to
`onlinefix-linux-launcher` and `umu-run` is not used for them. The launch plan is:

```text
<SteamLinuxRuntime>/run -- <selected Proton>/proton run <exe> [arguments]
STEAM_COMPAT_DATA_PATH=<WINEPREFIX>
STEAM_COMPAT_CLIENT_INSTALL_PATH=~/.steam/steam
WINEDLLOVERRIDES=d3d11=n;dxgi=n;...;<detected DLL overrides>
WINEDEBUG=-all
SteamOverlayGameId=<FakeAppId or 480>
LD_PRELOAD=<Steam ubuntu12_32 and ubuntu12_64 gameoverlayrenderer.so>
```

`PROTON_USE_WINED3D` and `PROTON_ENABLE_WAYLAND` are deliberately left unset:
Proton treats any non-empty string (including `"false"`) as enabled, which
breaks the native-only DLL overrides and the game window. The override list is
detected again at launch time, so updating a fix does not require a rescan.
User overrides entered in the editor are merged on top. Games without a fix keep
their normal Steam/Epic/native launch mode and still work. Steam is started
automatically when needed, and the Steam overlay is enabled by default for
online-fix games. The bogus `STEAM_OVERLAY=1` variable is not used: it made the
overlay fail to load (`err 126`).

### Files and directories

| Path | Content |
| --- | --- |
| `~/.config/launcher-x/config.json` | settings, paths, API key (mode `0600`) |
| `~/.local/share/launcher-x/library.json` | game library and ignored ids |
| `~/.local/share/launcher-x/covers/` | downloaded covers |
| `~/.local/share/launcher-x/prefixes/` | WINEPREFIX directories, named after each game (e.g. `moon-sweepers`) |
| `~/.local/share/launcher-x/logs/games.log` | game process output |
| `~/.local/share/applications/launcher-x-*.desktop` | generated entries for local games |

All locations can be overridden with `LAUNCHERX_CONFIG_DIR`,
`LAUNCHERX_DATA_DIR` and `LAUNCHERX_CACHE_DIR`.

## Limitations

- Epic games are launched through the official launcher by default; games that
  require Epic authentication may not work with **Direct executable** mode.
- SteamGridDB rate limits automatic downloads (about one request per second),
  so a large library is filled gradually. Animated grids can be large.
- Steam library data must be generated by the real clients; the launcher cannot
  discover games that were never installed locally.
- Online-fix detection is file based. Fixes that need manual registry edits,
  ini patching or extra DLLs outside the game folder may need manual overrides.
- The AppImage does not bundle GTK/Libadwaita and needs FUSE (or the
  `--appimage-extract-and-run` flag).
- Changing the language requires restarting the app.
- No game installation, update, uninstall or store account management.

## Credits

- [onlinefix-linux](https://github.com/ZzEdovec/onlinefix-linux) — reference
  for online-fix detection, `WINEDLLOVERRIDES` and Steam handling.
- [Cartridges](https://codeberg.org/kramo/cartridges) — reference for Steam
  import, SteamGridDB usage and animated cover rendering.
- [umu-launcher](https://github.com/Open-Wine-Components/umu-launcher) and
  Valve's Proton for running Windows games.

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).
