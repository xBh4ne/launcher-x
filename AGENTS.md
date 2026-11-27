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
3. Big Picture must remain a fast, controller-first presentation layer over the
   same library and backend, never a second app with duplicated logic.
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
- Big Picture uses only the existing library, settings, cover cache, launch
  planner and process tracker. Do not add a second database, launcher or process
  monitor.
- Controller support uses the Linux joystick API (`/dev/input/js*`) with no new
  crate. `LAUNCHERX_GAMEPAD_DEVICE` is a diagnostic override for self-contained
  tests. Keep controller reading off the GTK main thread.
- Big Picture must not rebuild the hidden desktop while it is visible: `Ui`
  defers that work and rebuilds once on exit. Keep the library grid virtualized
  and all backdrops generated and cached on workers.

## Architecture (macro level)

- Rust workspace, edition 2024.
  - `crates/launcherx-core`: no GTK dependency. Handles VDF parsing, Steam/Epic/
    local discovery, executable detection, online-fix detection and overrides,
    Proton discovery, launch planning, settings/library persistence, cover
    providers (SteamGridDB, IGDB, RAWG, LaunchBox, TheGamesDB, ScreenScraper,
    MobyGames) and the cover source cache.
  - `crates/launcherx-gtk`: binary `launcher-x`. GTK4/Libadwaita UI, background
    threads sending `Job`s to the main loop via `mpsc` + `timeout_add_local`.
    `app.rs` owns the window and job dispatch, `widgets.rs` builds tiles/rows,
    `cover_index.rs` resolves cover files, `thumbs.rs` generates cached
    thumbnails, `animated.rs` decodes animation frames and `cursors.rs` gives
    every actionable control the pointer cursor (text fields keep I-beam).
    `bigpicture/` is the console-style presentation layer (orchestrator,
    cards, virtualized browser, home, detail, settings); `gamepad.rs` reads
    controllers, `backdrop.rs` builds cached blurred backdrops and
    `artwork_fetch.rs` downloads SteamGridDB heroes/logos/icons. Core
    `artwork.rs` owns the asset cache. `game_session.rs` owns each spawned
    game child on a worker and reports its lifecycle.
- The desktop and Big Picture are two pages of one `gtk::Stack` in the same
  window. `Ui` owns the shared state; both modes read the same `Library`,
  `Settings`, cover cache, `running` tracker and launch code.
- State lives in XDG dirs; see `AppDirs` in core. JSON files are written
  atomically; settings file is private.
- Game ids are stable (`steam:<appid>`, `epic:<ns>:<item>`, `local:<folder hash>`).
- Importers return `Game` values merged into the library, which preserves user
  edits and remembers removed ids.
- Launch planning: Steam → `steam -applaunch`, Epic → launcher URI, Windows →
  `umu-run`, Linux → direct exec. Online-fix scans again at launch time and
  merges `WINEDLLOVERRIDES`.

## Behaviours to preserve when touching code

- Local games: one game per **folder**; rescans add new games and prune vanished
  ones under configured roots. Executable detection ignores installers,
  crash/updaters and redistributables. A clear winner is selected automatically;
  when several plausible executables remain the game is imported without a
  guessed executable and the UI asks the user to pick one. The choice is stored
  in the library and reused; a rescan replaces it only if the file is gone.
  Display names come from the folder first, then a readable executable stem for
  generic folders (`Game`, `bin`, `Win64`, ...), and are always editable. The
  folder, display name, independent cover search title, executable and stable
  game id are separate. Renaming a game never renames files or changes its id,
  and automatically updates the cover only when the current cover is automatic.
- Online-fix: detect markers/DLLs near the executable, parse
  `RealAppId`/`FakeAppId`, build overrides from the current files; user overrides
  win. Reference behaviour comes from `onlinefix-linux`.
- Covers: static and animated are stored separately; the UI can switch between
  them. When animated grids are missing, SteamGridDB falls back to static ones.
  Animated WebP, GIF and APNG frames are decoded with the Rust `image` and
  `image-webp` decoders (gdk-pixbuf/libwebp is used for fast WebP frame
  decoding), scaled once to the tile size and sent to the main loop as shared
  `glib::Bytes`, because GTK 4 cannot render `PixbufAnimation` directly and
  decoding frames on the main thread stalled startup. Every visible cover
  plays its whole loop with no sampling or truncation, and playback runs at
  30-50 fps (delays slower than 33 ms are shortened). Frames are stepped with a
  virtual clock: gdk-pixbuf's animation iterator is time based, so advancing it
  with the wall clock in a decode loop stores duplicate frames and makes
  animations look frozen. Covers keep playing for one viewport of prefetch
  and a 2 s grace after leaving the screen (so scrolling never pauses what is
  visible); far offscreen covers and animations behind a modal dialog pause.
  Playback streams frames from the cache file, so starting a cover costs one
  frame read instead of loading its whole loop. Decoded frames are
  cached on disk (`cache/animations`, pruned to 1 GiB) and warmed in the
  background, so a loop is decoded only when the cover is new and scrolling
  starts immediately. At most eight covers are decoded at once; a gdk-pixbuf
  fallback streams frames for files the fast decoders reject. Grid tiles keep a 2:3
  cover ratio and show only the game name: no source badge, no wrapping, and a
  marquee scroll on hover when the title is too long (padding is around the
  text only). The cover width fixes the tile width so columns follow the cover
  size slider. A play icon fades in on hover. Game lifecycle states use a
  full-cover tinted overlay with centered text (faded in/out): blue launching
  with spinner, dark 50% "IN GIOCO" while
  running, orange stopping, red error, nothing when idle.
- Tile covers use scaled thumbnails from the cache (`cache/thumbs/tiles`,
  keyed by source path, mtime, size and tile size) so hundreds of 600x900
  covers no longer keep hundreds of megabytes of textures alive. Originals are
  still used by the editor and the cover picker. Settings and library writes
  from dialogs are debounced; the game editor writes the library after a short
  pause instead of on every focus change.
- Game grid is the default Cartridges-style view; the compact list view uses
  a fixed 2:3 cover slot (loading/image/placeholder stack) so titles always
  start on the same column, a clear title/store hierarchy with store icon,
  grouped 36 px play/edit actions, themed cards with hover/focus states and a
  content clamp on wide windows. The list uses a larger, fixed cover multiplier
  (independent of the grid size slider) and streams animated covers through the
  same frame worker as the grid. In the list a left click on the cover
  or the play button launches, a right click on the cover or the pencil button
  opens the editor; there is no row-wide click handler, so the action buttons
  keep working. A Preferences slider scales covers only in the grid. Saving a
  game or downloading one cover refreshes only that tile, never the whole grid.
  Static covers load through `Picture::set_file` (asynchronous GTK loading).
  Category/search changes use FlowBox/ListBox filter/sort on persistent widgets
  backed by a per-rebuild visibility and sort snapshot, so switching sections
  never destroys widgets or re-decodes covers. Only the active view is built;
  the other one is created lazily when the user switches. Covers are
  loaded a few per main-loop tick after the window appears, never all at once
  during startup. Categories live in a collapsible sidebar with a plain globe
  icon for Online-fix, a symbolic white Steam icon and the Epic icon. Left
  click launches, right click opens the editor.
- Covers come from three configurable providers tried in priority order with
  automatic fallback (SteamGridDB → IGDB → TheGamesDB). These are the only
  sources exposed in Preferences; all provide portrait artwork suitable for the
  2:3 grid. HTTP uses process-wide `ureq` agents so connections are reused
  across provider queries and downloads. RAWG, LaunchBox, ScreenScraper and
  MobyGames are no longer selectable and are stripped from saved settings.
  Credentials stay in the private config; the source of each cover is recorded
  in `cover_sources.json` along with the last outcome (kept in memory with a
  hash index during an update and reloaded only when another writer changes
  it). Manually chosen covers are never replaced.
  Queries progress from the exact title to normalized, subtitle/edition-trimmed,
  franchise-prefix and Roman/Arabic variants; every result is validated with a
  similarity score so a sequel or remaster cannot be picked by mistake. IGDB caches its Twitch token in memory.
  Missing results use a short negative cache that explicit refresh/retry always
  bypasses; errors are never cached as "not found". The GTK update runs on a
  worker thread and reports processed/found/not-found/error counters, the
  current game and source, a live progress bar, cancellation and a final summary
  with a retry action. Diagnostics are also written to `logs/launcher-x.log`;
  secrets are never logged. `launcher-x --check-covers "Title" --provider igdb`
  probes the full request/selection/download path.
  The manual cover picker queries all enabled providers in parallel, shows
  source/resolution metadata, and loads previews incrementally through the
  thumbnail cache. Source priority is edited by dragging the handle (or the
  arrow buttons) in Preferences; rows are always rebuilt from a single state so
  reordering cannot duplicate providers.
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
- Big Picture: fullscreen in the same window (`--big-picture`, Auto-start or
  `Ctrl+B`), dark palette with a cached blurred backdrop, a PS5-inspired Home
  (unfiltered icon rail with every visible game, most recently played first;
  SteamGridDB hero, transparent title logo fitted to a max size and aligned
  with the Play pill, Play pill), virtualized library grid, search, cinematic
  detail with GIOCA, Big Picture settings and a toast/banner surface. The top
  bar has Home and Library sections only.
  The Home and Detail heroes have a real blurred copy behind a glass sheet on
  the left, faded into the sharp artwork at its right edge; the sheet is an
  extra cache entry produced by the backdrop worker. The blurred cover, the
  sharp hero and the glass sheet are two-picture crossfades
  (`bigpicture/layers.rs`) that only start once GTK has decoded the incoming
  texture: a change of game never exposes a half-decoded or previous-game
  image, and the finished texture moves to the back layer instead of being
  decoded twice. Title logos (`bigpicture/logo.rs`) and the shared status
  mapping (`bigpicture/status.rs`) follow the same rules, and the glass sheet
  is cleared as soon as the hero changes so it can never overlap unrelated
  artwork. The outgoing logo is removed before the incoming one appears, the
  sharp hero fades out faster than the new one so a title baked into the old
  artwork never sits under the new logo, and a mouse hover cannot interrupt
  the Home title dissolve. Replaced animations must be paused
  (`stop_animation`): dropping an `AdwTimedAnimation` does not stop it. The
  Detail left column relies on the shared page inset and `overflow: visible`
  so focus outlines, borders and shadows are never clipped at the content
  edge. Source filter chips exist only in Library, never on Home or Search.
  The Library and Search background is a flat two-stop gradient sampled from
  the selected cover (`backdrop::PalettePool`); the blurred cover backdrop is
  Home-only and Detail uses the hero. Buttons, chips, the search field and the
  Play pill are flat, fully rounded, translucent dark pills with white text
  (no glass gradients or inset highlights). Library/Search covers are sized to
  fill the content axis exactly (column count from the preferred cover size,
  then the covers stretch to both edges), and a selected grid card never
  resizes, so the surrounding covers cannot move; only its ring and title
  panel change. The top Home rail is modular: unselected squares occupy 1×,
  the selected one grows to 2× and the
  row reflows horizontally, top-aligned (vertical space for the focused height
  is reserved); click pulse 1 → 1.5 → 1 in 75 ms per leg, a flat outline
  inside the artwork with a short fade (its colour is the cover's average,
  lifted for contrast), and a title panel always allocated at its
  final height that only fades its opacity. Tile radius is 20 px (18 px for
  the single-row icon rail) at the 1920×1080 design size; the outline is
  painted by a Cairo widget inside the cover bounds so selecting a card
  never changes its measure or moves the grid. The Home rail is a fixed-cursor
  carousel: the selected card always stops on the same left anchor and the
  strip (with reserved trailing space, even after the last game) scrolls
  underneath it with a short eased tween. The Home page is full-bleed and the
  hero content (logo/title, metadata, buttons) shares
  `content_padding(width)` with the card anchor: 8% of the width clamped to
  48–160 px, then the content column is capped at 1600 px and centred, so wide
  screens grow the margins instead of the covers; the
  padding lives inside the scrollable strip, so cards before the selection stay
  visible to its left up to the real window edge. The top bar, Library,
  Detail and Settings pages use the same `content_padding` as their symmetric
  horizontal page margin (the top bar subtracts its 4 px CSS padding), so the
  header and every section share one content axis. The library grid scrolls
  with the same kind of tween. The
  selected game's name is a single label on the page overlay, hung beside the
  selected card's lower-right corner (bottom edge 20 px above the card) and
  faded in/out; it never participates in the card layout. While the rail is
  moving, the selected icon stays at 1x and only the strip scrolls; it grows
  to 2x about 400 ms after the last move, once the tween has finished (the
  caption follows after the growth). The title logo/metadata settle at 400 ms
  and the hero cover/background at 550 ms; late artwork may only apply to that
  settled background game. An in-flight info fade is aborted so an intermediate
  game can never flash; hover previews the info panel after a short delay and
  never swaps the artwork. Returning from Detail
  restores the same selected game: while
  a page is remapped, a focus event for a card other than the selected one is
  ignored until the real selection is focused. D-pad/left stick
  navigate with dead zone, hysteresis and
  repeat; A confirms, B/Back/Esc goes back or exits, Y opens search, LB/RB
  switch between Home and Library, LT/RT cycle filter, Start opens
  settings. Keyboard (arrows, Enter, Esc, Ctrl+B, 1–4) and mouse remain fully
  usable. Focus is always visible, screens restore their selection, and
  card/status/cover changes update only the affected game. Home backdrops are
  generated at 480×270 by a worker and cached in `cache/backdrops`; Library
  and Search sample two cover colours for their gradient in a coalescing
  worker; heroes, logos and square icons come from SteamGridDB,
  are fetched by a dedicated worker, and are stored under `data/artwork` with
  an `index.json` negative cache. Big Picture cards use the shared thumbnail
  pool; selecting a game fetches its artwork lazily (cover-derived square icons
  are shown until the real icon arrives), and the Home rail only requests
  covers around the viewport even though it lists the whole library.
- Big Picture launches are console-style: a full-page overlay (themed scrim,
  cover, title logo or name, localized "Launching <game>…", spinner and a
  Cancel action) fades in, then the window is unmapped once the game is
  confirmed running (1.8 s minimum, 8 s grace). When the session ends the
  window is restored fullscreen with the same screen, game and focus selected.
  A 30 s fallback restores the launcher with a localized slow toast.
  Closing the launcher while a game runs never kills the game. Cancel (B/Esc)
  only terminates direct launches (their own process group, SIGTERM); Steam
  and Epic launches are left alone. Input is ignored while the launcher is
  hidden and while the overlay is up.
- Game sessions are tracked by a background monitor (`game_session.rs`) that
  owns the spawned `Child` and watches the install root or a command-line
  marker (`AppId=...` or the executable path). It reports
  Running/Stopping/Exited (or EarlyExit/Timeout) through the job channel, so
  the GTK main thread never scans `/proc`. `LaunchPlan::spawn` puts the child
  in its own process group and returns it to the caller.
- The desktop and Big Picture both use the system-installed Google Sans
  (`window { font-family: "Google Sans", sans-serif; }` in `style.css`, plus
  the `.bp-root` rule in `bigpicture.css`). Do not introduce per-widget fonts
  that bypass it.
- Keep repository text and this file in English.

## Verification

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --release --workspace
```

A GUI smoke test is useful after UI changes: the window must open, scan local
Steam/Epic data and keep running until closed. For Big Picture, start with
`--big-picture`, verify entry/exit (`Esc`, controller B/Back, `Ctrl+B`), section
switching, detail/play and settings. `LAUNCHERX_GAMEPAD_DEVICE` can point at a
FIFO for self-contained controller navigation tests.

## Maintenance

**Update this file.** Any agent or human changing project goals, architecture,
constraints or verification steps must refresh `AGENTS.md` in the same change,
keeping it short and limited to these macro areas. Do not turn it into a full
manual: details belong in `README.md` and in code comments.
