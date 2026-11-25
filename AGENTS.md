# AGENTS.md

Short context for future agents and chat sessions working on this repository.
Keep this file concise: update only the macro areas below when they change.

## What this project is

Launcher X is a minimal Linux game launcher. It gathers Steam, Epic Games and
DRM-free/online-fix games in one GTK 4 grid, launches Windows games through
`umu-launcher` + a system Proton, and downloads covers from SteamGridDB.

Priorities right now, in this order:
1. Online-fix games must launch with the Steam overlay, replicating
   onlinefix-linux behaviour in our own Rust/GTK code (no delegation).
2. The app must open and react as fast as possible: no startup scan, covers
   loaded progressively, persistent tiles, background threads for heavy work.
  The GApplication must be NON_UNIQUE: single-instance D-Bus registration used
  to stall startup for ~20s when another instance still held the name.
Everything else already works well enough; avoid churn there. No store
accounts, no logins, no game installation/update management.

## Constraints that must not be broken

- Repository text, README, commits and metadata are in **English**.
- The SteamGridDB API key is a **secret**: it lives only in the local config
  (`~/.config/launcher-x/config.json`) or `LAUNCHERX_SGDB_KEY`. Never commit it,
  never hardcode it.
- Repo is private for now; do not publish or change visibility.
- Keep GTK/Libadwaita feature flags at `v4_22` / `v1_9`: CI runs on Ubuntu
  with GTK 4.22 and Libadwaita 1.9, while local dev may use newer versions.
- Tests must be self-contained: never depend on host binaries such as
  `/usr/bin/steam` existing.
- Never inject `STEAM_OVERLAY=1` into Proton launches: it made the overlay fail
  to load (`err 126`). Use `LD_PRELOAD` + `SteamOverlayGameId` (fake app id)
  instead; the overlay is on by default for online-fix games.
- Online-fix games are launched by our own Rust code, reimplementing
  onlinefix-linux: `proton run <exe>` wrapped in the matching SteamLinuxRuntime
  when available, with its exact env (WINEDLLOVERRIDES, WINEDEBUG,
  STEAM_COMPAT_*, Steam overlay via LD_PRELOAD/SteamOverlayGameId). Never
  delegate to external launchers and never use `umu-run` for them.
- Do not set `PROTON_USE_WINED3D` or `PROTON_ENABLE_WAYLAND` to `"false"` (or
  any non-empty value): Proton treats every non-empty string as enabled, which
  forces WineD3D and the native Wayland driver and made online-fix games exit
  without a window. Leave them unset to match onlinefix-linux.
- Imports are **local-data only** (manifests/install logs/folders). Do not add
  account-based or network-required import paths.
- Games without online-fix must keep launching normally; fix handling must be
  automatic but never required.

## Architecture (macro level)

- Rust workspace, edition 2024.
  - `crates/launcherx-core`: no GTK dependency. Handles VDF parsing, Steam/Epic/
    local discovery, executable detection, online-fix detection and overrides,
    Proton discovery, launch planning, settings/library persistence, cover
    providers (SteamGridDB, IGDB, RAWG, LaunchBox, TheGamesDB, ScreenScraper,
    MobyGames) and the cover source cache.
  - `crates/launcherx-gtk`: binary `launcher-x`. GTK4/Libadwaita UI, background
    threads sending `Job`s to the main loop via `mpsc` + `timeout_add_local`.
- State lives in XDG dirs; see `AppDirs` in core. JSON files are written
  atomically; settings file is private.
- Game ids are stable (`steam:<appid>`, `epic:<ns>:<item>`, `local:<folder hash>`).
- Importers return `Game` values merged into the library, which preserves user
  edits and remembers removed ids.
- Launch planning: Steam → `steam -applaunch`, Epic → launcher URI, Windows →
  `umu-run`, Linux → direct exec. Online-fix scans again at launch time and
  merges `WINEDLLOVERRIDES`.

## Behaviours to preserve when touching code

- Local games: one game per **folder**, best executable auto-detected, rescan
  adds new games and prunes vanished ones under configured roots.
- Online-fix: detect markers/DLLs near the executable, parse
  `RealAppId`/`FakeAppId`, build overrides from the current files; user overrides
  win. Reference behaviour comes from `onlinefix-linux`.
- Covers: static and animated are stored separately; the UI can switch between
  them. When animated grids are missing, SteamGridDB falls back to static ones.
  Animated WebP/APNG frames are decoded and scaled on a worker thread and
  sent to the main loop as raw RGBA (`GdkMemoryTexture`), because GTK 4 cannot
  render `PixbufAnimation` directly and decoding frames on the main thread
  stalled startup. Grid tiles keep a 2:3 cover ratio and show only the game
  name: no source badge, no wrapping, and a marquee scroll on hover when the
  title is too long (padding is around the text only). The cover width fixes
  the tile width so columns follow the cover size slider. A play icon fades in
  on hover. Game lifecycle states use a full-cover tinted overlay with centered
  text (faded in/out): blue launching with spinner, dark 50% "IN GIOCO" while
  running, orange stopping, red error, nothing when idle.
- Game grid is the default Cartridges-style view; the compact list view uses
  a fixed 2:3 cover slot (loading/image/placeholder stack) so titles always
  start on the same column, a clear title/store hierarchy with store icon,
  grouped 36 px play/edit actions, themed cards with hover/focus states and a
  content clamp on wide windows. A Preferences slider scales covers in both
  views. Saving a game or downloading one cover refreshes only that tile, never
  the whole grid.
  Static covers load through `Picture::set_file` (asynchronous GTK loading).
  Category/search changes use FlowBox filter/sort on persistent tiles, so
  switching sections never destroys widgets or re-decodes covers. Covers are
  loaded a few per main-loop tick after the window appears, never all at once
  during startup. Categories live in a collapsible sidebar with a plain globe
  icon for Online-fix, a symbolic white Steam icon and the Epic icon. Left
  click launches, right click opens the editor.
- Covers come from configurable providers tried in priority order with automatic
  fallback (SteamGridDB → IGDB → RAWG → LaunchBox → TheGamesDB → ScreenScraper →
  MobyGames). Credentials stay in the private config; the source of each cover
  is recorded in `cover_sources.json` and manually chosen covers are never
  replaced.
- Animated vs static covers are chosen with a switch in global Preferences.
  Local games may use a custom WINEPREFIX parent folder; imported games do not.
  Prefix directories are named after the game (slugified, e.g. `moon-sweepers`).
- Steam import skips Proton builds, runtimes and redistributables.
- The game editor autosaves on field focus-out and switch/combo changes; there
  are no manual Save or Play buttons inside it.
- Local games get a one-way `.desktop` entry in `~/.local/share/applications`,
  created if missing and removed when the game leaves the library.
- UI language (English/Italian) is auto-detected from the system locale and can
  be changed in Preferences (applies after restart).
- Keep repository text and this file in English.

## Verification

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --release --workspace
```

A GUI smoke test is useful after UI changes: the window must open, scan local
Steam/Epic data and keep running until closed.

## Maintenance

**Update this file.** Any agent or human changing project goals, architecture,
constraints or verification steps must refresh `AGENTS.md` in the same change,
keeping it short and limited to these macro areas. Do not turn it into a full
manual: details belong in `README.md` and in code comments.
