# PS5ish reference (vendored)

Design reference used by Rogue Launcher Big Picture.

- Upstream: https://github.com/davidkgriggs/PS5ish
- Version: 5.0.3
- Commit: `c0659d82058f22b98d4df0545a38904c8a2530fa`
- Author: davidkgriggs
- License: MIT (see `LICENSE`)

Contents:

- `ps5ish.css` — a CSS translation of the theme tokens and storyboards
  (source of the timings, palette, radii and keyframe names used by the
  launcher).
- `demo.html` — browser demo of the same animation values.
- `assets/` — Sony artwork and the PlayStation4 symbol font copied from the
  upstream theme at the project owner's request. These assets are
  © Sony Interactive Entertainment and are **not** covered by the MIT license.
  They are reference/packaging material, not MIT-licensed code.

Rogue Launcher does not ship these Sony assets in its compiled binary; only the
MIT-licensed timing/palette values are implemented in the GTK UI. Keep this
directory and `LICENSE` intact when redistributing the source.

## Token and keyframe mapping

GTK CSS has no custom properties (`--ps-*`) and no `transform`, so the values
are consumed by the GTK implementation instead of being copied into CSS. The
vendored `ps5ish.css` remains the single source of truth.

| Reference | Rogue Launcher |
| --- | --- |
| `--ps-dur-in`, `ps5-focus-in` | `FOCUS_IN_MS = 100`, `FOCUS_SCALE = 1.06`, `ease_ps` in `cards.rs` |
| `--ps-dur-out`, `ps5-focus-out` | `FOCUS_OUT_MS = 200` |
| `--ps-dur-press`, `ps5-press` | `PRESS_MS = 75`, `PRESS_SCALE = 1.5` |
| `--ps-dur-base`, `ps5-title-reveal` | `TITLE_MS = 200`, `TITLE_HEIGHT = 120` (`cards.rs`) |
| `ps5-ring-spin` | `SPIN = 4000 ms`, `STROKE = 3` (`ring.rs`) |
| `--ps-border-dark/light/bright` | `DARK` / `LIGHT` / `BRIGHT` (`ring.rs`) |
| `--ps-radius-card` / `--ps-radius-single` | 20 px cover / 18 px icon CSS radii |
| `--ps-ease` / `--ps-ease-out` | `cubic_bezier(.22,.61,.36,1)` / `(.16,1,.3,1)` |
| `RenderTransformOrigin="0.5,0.1"` | `SCALE_ORIGIN_Y = 0.1` (`cards.rs`) |
