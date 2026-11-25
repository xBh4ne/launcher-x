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
- Imports are **local-data only** (manifests/install logs/folders). Do not add
  account-based or network-required import paths.
- Games without online-fix must keep launching normally; fix handling must be
  automatic but never required.

## Architecture (macro level)

- Rust workspace, edition 2024.
  - `crates/launcherx-core`: no GTK dependency. Handles VDF parsing, Steam/Epic/
    local discovery, executable detection, online-fix detection and overrides,
    Proton discovery, launch planning, settings/library persistence, SGDB client.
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
  them. Animated WebP/APNG frames are advanced manually as `gdk::Texture`
  because GTK 4 cannot render `PixbufAnimation` directly. Grid tiles use a
  fixed 2:3 cover aspect ratio in 4-5 columns; the parent constrains the image,
  never the other way around. List rows use the same ratio at a smaller size.
- Game grid is the default Cartridges-style view and its column count follows
  window width; a compact list view is also available. Saving a game or
  downloading one cover refreshes only that tile, never the whole grid.
  Static covers load through `Picture::set_file` (asynchronous GTK loading).
  Category/search changes use FlowBox filter/sort on persistent tiles, so
  switching sections never destroys widgets or re-decodes covers. Covers are
  loaded a few per main-loop tick after the window appears, never all at once
  during startup. Categories live in a
  collapsible sidebar. Left click launches, right click opens the editor.
- Animated vs static covers are chosen with a switch in global Preferences.
  Local games may use a custom WINEPREFIX parent folder; imported games do not.
  Prefix directories are named after the game (slugified, e.g. `moon-sweepers`).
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

## Open problems (NOT solved - next agent please start here)

- **Online-fix game does not show a window.** `Moon Sweepers` starts with our
  Rust reimplementation of `onlinefix-linux` (`proton run`, SteamLinuxRuntime
  wrapper, DLL overrides, `STEAM_COMPAT_*`, Steam overlay via `LD_PRELOAD` +
  `SteamOverlayGameId`, `STEAM_COMPAT_APP_ID=fake id`), but no game window ever
  appears. The same game works with `onlinefix-linux-launcher`. Do NOT delegate
  to that launcher: the goal is a self-contained Rust/GTK launcher. Compare
  with the user's exact OFME setup (`~/.config/OFME-Linux/Games.ini` /
  `Launcher.ini`, minimal-mode launch) and find the missing piece.
- **Startup still feels slow (~20s) to the user**, even though a local timing
  showed the window presented in ~171ms after setting `NON_UNIQUE`. Reproduce
  in the user's real Wayland session; suspect stale GApplication instance,
  SSH/portal/GPU init, or cover work still reaching the main loop. Do not
  assume it is fixed.
- **Animated covers were reported stopped** after a progressive-loading change.
  Current code paints a decoded PNG first frame from a worker thread, then
  starts the real `PixbufAnimation` timer in a later main-loop turn. Verify
  visually that WebP/APNG grids actually animate.
- Do not "solve" these by delegating to another launcher or by removing the
  Steam overlay. Those were explicitly rejected by the user.
