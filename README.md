# Rogue Launcher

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
  The launcher ignores installers, crash handlers, updaters and redistributables
  and ranks the remaining executables. A clear winner is selected automatically;
  if several plausible executables remain, the game is imported without guessing
  and a dialog asks which one starts the game. The choice is saved and reused.
  Display names come from the folder first and from a readable executable name
  only for generic folders (`Game`, `bin`, `Win64`, ...). Folder, display name,
  independent cover-search title and executable stay separate; IDs are stable
  across rescans. Local games are also exposed as `.desktop` entries in the
  system application menu.
- **Online-fix support** based on
  [onlinefix-linux](https://github.com/ZzEdovec/onlinefix-linux): markers such as
  `OnlineFix*.dll`, `steamfix.ini`, `winmm.txt`, `dlllist.txt`,
  `launch_data.of*` and `winmm/winhttp.dll` + `steam_api*.dll` are detected,
  `RealAppId`/`FakeAppId` are parsed and `WINEDLLOVERRIDES` is rebuilt on every
  launch. Games without a fix keep their normal launch mode.
- **Covers** from SteamGridDB, IGDB and TheGamesDB, tried in the configured
  order with automatic fallback. All three provide portrait artwork suitable for
  the 2:3 grid. The manual picker queries all enabled sources in parallel and
  shows each result with its preview, source and resolution as soon as it
  arrives. A "refresh all" action runs on worker threads with a live progress
  bar, per-source counters and a final summary (found / not found / errors) with
  a retry action for missing titles. Choose **static** or **animated**
  (WebP/GIF/APNG; every visible loop plays at 30-50 fps with no frame limit,
  decoded frames are cached on disk and off-screen or modal-covered grids pause) covers; if animated grids are
  missing, static ones are used instead. Epic games can also use their
  official catalog art without an API key.
- Responsive Cartridges-style grid: the number of columns follows the cover size
  and the window width. Tiles show only the game name (long titles scroll on
  hover), a play icon appears on hover and a spinner shows while launching.
  Categories (All / Steam / Epic / Local / Online-fix) live in a collapsible
  sidebar. The compact list view uses larger fixed 2:3 covers (112×168 px,
  independent of the grid slider), animated covers included. In the list a left
  click on the cover or the play button launches; right-click on the cover or
  the pencil button opens the editor. The row itself is not clickable, so the
  action buttons always work.
- **Big Picture** mode: a PS5-inspired, fullscreen, controller-first
  presentation of the same library. Home shows an unfiltered horizontal rail
  with every game (most recently played first), a full-bleed SteamGridDB hero, a
  transparent title logo and a compact Play pill; the left side of the hero sits
  behind a real blurred glass sheet so the title and Play action stand out. When
  a game has no hero artwork, the page falls back to a muted two-tone Material
  You gradient taken from its cover instead of stretching the cover. The
  library, search and detail screens share the same backend, and source filters
  live only in the library. Every screen uses a dynamic Material You palette
  derived from the selected cover (background, surfaces, text, focus rings and
  Play pill); the library and search backgrounds are a single flat surface, and
  the grid dissolves into it at the top and bottom with matching fades instead
  of cutting the covers on a hard edge. Detail keeps GIOCA and the secondary
  actions on two focus levels, and screen changes are a single 240 ms crossfade.
  A global **search overlay** (Y on a controller, the search button or a
  keyboard shortcut) filters the whole library live, with an on-screen
  keyboard, a horizontal rail of covers whose titles truncate and scroll only
  while focused, and B returning to the exact previous result and scroll
  position. Controls are flat, fully rounded pills tinted by the current
  palette. Heroes, logos and square icons are downloaded on demand, cached under
  `data/artwork` and never block the UI thread. It is available from the header
  button, the main menu or `--big-picture`; on the desktop `Ctrl+B` toggles the
  category sidebar (inside Big Picture it leaves the console view). Controllers
  are read from the Linux
  joystick API (hot-plug, dead zone, repeat, D-pad and left stick); keyboard and
  mouse work everywhere. Big Picture preferences (auto-start, dynamic
  background, dimming, cover size, reduced motion) live in the console settings
  page and are saved in `config.json`.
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

### AppImage

The x86_64 AppImage is attached to the
[latest release](https://github.com/xBh4ne/launcher-x/releases).

```sh
chmod +x RogueLauncher-1.0-x86_64.AppImage
./RogueLauncher-1.0-x86_64.AppImage
```

The AppImage does **not** bundle GTK 4 or Libadwaita: the system must provide
`libgtk-4.so.1` and `libadwaita-1.so.0`. Running it directly requires FUSE;
without FUSE use:

```sh
./RogueLauncher-1.0-x86_64.AppImage --appimage-extract-and-run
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
cargo build --release -p rogue-launcher
```

Useful flags: `rogue-launcher --scan` forces a rescan on startup,
`rogue-launcher --preferences` opens Preferences directly, `--big-picture` starts in
the controller-first fullscreen interface, `--check <game-id>` prints the
resolved launch command and `--launch <game-id>` starts a game directly (both
useful when debugging a launch).

## Usage

1. Launch **Rogue Launcher** (or run `rogue-launcher`).
2. Installed Steam and Epic games are imported automatically on first start.
   Use the refresh button in the header bar (or `Ctrl+R`) to rescan at any time.
3. To add games that do not use a launcher, open **Preferences → Game folders**
   (or the button shown while the library has no local games) and select a
   **folder containing games**. Each direct subfolder is imported as one game.
   If the folder contains several plausible executables, a dialog asks you to
   choose the right one; the choice is remembered. Add more folders in the same
   section and press refresh to rescan.
4. In the grid, **left-click** a tile to launch a game and **right-click** to
   edit it. In the list, click the cover or the play button to launch; right-
   click the cover or click the pencil to edit. The editor separates the
   displayed name, an optional independent cover search title and the
   executable. Renaming an automatically covered game starts a new cover
   search; manually chosen covers are preserved. The sidebar toggle in the
   header bar (or `Ctrl+B`) opens/closes the category list; the search icon
   opens the search field and the view toggle switches between the grid
   (default) and the list.
   Changes in the game editor are saved automatically; **Remove** only hides a
   game from the library and never deletes files.
5. Open **Preferences → Cover sources** to configure SteamGridDB, IGDB and
   TheGamesDB (API keys, enable/disable, drag to reorder). **Preferences →
   Covers** contains the **Animated covers** switch, the cover-size slider
   (which affects the grid only; the list always uses larger covers) and
   **Refresh all covers**. Under
   **Preferences → Local games** you can set a custom parent folder for the
   WINEPREFIXes of local games. **Preferences → Language** selects English or
   Italian (restart the app to apply it). Keys are stored only in
   `~/.config/launcher-x/config.json` and are never included in this repository.
   You can also provide the SteamGridDB key through the `LAUNCHERX_SGDB_KEY`
   environment variable. Each provider has a **Test** button that performs a
   real query. For terminal diagnostics, run
   `rogue-launcher --check-covers "Game title" --provider igdb`; it prints every
   provider attempt and downloads the selected image to the configured data
   directory. `rogue-launcher --pick-cover <game-id>` opens the multi-source cover
   picker directly.

### Big Picture controls

- D-pad / left stick: move. **A** confirm, **B / Esc** back, **Y** search,
  **LB / RB** switch Home ↔ Library, **LT / RT** cycle the library filter,
  **Start** opens the console settings. `Ctrl+B` leaves Big Picture; keyboard
  arrows, Enter and Esc work as well.
- Library: A opens the Detail screen, B returns to the previous screen. In
  Detail, Down from GIOCA enters the secondary actions and Up goes back to
  GIOCA.
- Settings: Up/Down walk the categories, Right enters the rows; sliders change
  with Left/Right, and every row is one focus target.

### How online-fix games are launched

Online-fix games are handled entirely by Rogue Launcher; there is no delegation to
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
| `~/.local/share/launcher-x/logs/launcher-x.log` | application and cover-provider diagnostics |
| `~/.local/share/launcher-x/logs/games.log` | game process output |
| `~/.local/share/applications/launcher-x-*.desktop` | generated entries for local games |

All locations can be overridden with `LAUNCHERX_CONFIG_DIR`,
`LAUNCHERX_DATA_DIR` and `LAUNCHERX_CACHE_DIR`.

## Limitations

- Epic games are launched through the official launcher by default; games that
  require Epic authentication may not work with **Direct executable** mode.
- SteamGridDB, IGDB and TheGamesDB rate-limit their public APIs, so a large
  library is filled gradually. The update progress panel shows the source
  currently being queried.
- RAWG, LaunchBox, ScreenScraper and MobyGames integrations are retained in the
  codebase but are no longer selectable in Preferences.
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
- [PS5ish](https://github.com/davidkgriggs/PS5ish) by davidkgriggs — PS5 UI
  reference for Big Picture (focus, press pulse, rotating ring and title
  timings). MIT; see `third_party/ps5ish/LICENSE`. The Sony artwork and
  PlayStation4 font vendored under `third_party/ps5ish/assets` are **not**
  MIT-licensed and are not included in the compiled binary.

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).
