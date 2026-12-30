# Lightbar-luffy — fork notes

This repository is a fork of [SauerExe/lightbar](https://github.com/SauerExe/lightbar).
It adds custom app tabs, recent apps and recent files to the Start page, and gives the
power menu and the taskbar right-click menus the same look as the Start page.

License stays MIT. The base version is `0.2.19`; the fork keeps that number on purpose,
so a bug report still points to the right code base.

**Read this file before you change `src/menus.rs` or `src/start.rs`.** Much of the
behavior here is a fix for Windows message-order problems that are not visible from
the code alone.

## What is different from upstream, and why

### 1. Tabs on the Start page (`src/start.rs`, `README.md`)

Upstream had one flat pin list in `pins.txt`. This fork adds tabs at the top of the
Start page, so pins can be grouped (everyday, games, work, …).

- `tabs.txt` in `%APPDATA%\Lightbar`: one line per tab, tab name first, then app IDs
  separated by tabs, e.g. `Games\tSteam\tSpotify`.
- First start migrates the old `pins.txt` into the tab "Start" and adds an empty tab
  "Games".
- An "Add apps" view: click an app to add it (`✓`), click again to remove it (`+`).
  Right-click an app to pin it to this or another tab.
- `pins.txt` is no longer written; `tabs.txt` is the only source.

### 2. Recent apps, sorted by real last use (`src/start.rs`)

Upstream mixed registry data and jump-list data. This fork sorts by the actual last
use time, newest first:

1. own log `%APPDATA%\Lightbar\recent_apps.txt` (written when an app starts from Start),
2. write time of the app's jump list file,
3. registry entries only as filler when neither exists.

### 3. Recent files and folders (`src/start.rs`, `src/destlist.rs`)

"Recommended" only showed a fixed set. This fork collects real recent items:

- `destlist::recent_paths(limit)` reads every jump list in
  `%APPDATA%\Microsoft\Windows\Recent\AutomaticDestinations`, returns existing paths
  with their time, newest first.
- `load_recent()` merges three sources: jump lists, `recent_docs.txt` (paths of files
  opened from Start) and links in the Windows Recent folder.
- `note_recent_doc()` is called from `open()` for `Target::Path`, so a file opened
  from Start shows up again even when no app writes a jump list.
- The home layout reserves space for the files section (`max_rows`), so the pin grid
  does not cover the files.

### 4. Menus drawn by the app (`src/menus.rs`, `src/bar.rs`)

Upstream used native Win32 menus. Windows draws them in the system light or dark
style, which did not match the Start page and could not follow its colors.
This fork draws its own menu window:

- `Item::{Cmd, Check, Label, Sep, Sub}`, a stack of `Level`s (one per open submenu).
- `popup()` opens the window, runs its own message loop, returns the chosen command
  ID or `0` for cancel. `bar.rs` and the Start page both call it.
- Colors and spacing follow the Start page: dark `#242424` panel, white labels,
  gray hover, rounded corners (`RADIUS = 8`), metrics `PAD = 6, ITEM_H = 34,
  SEP_H = 9, MIN_W = 200, GAP = 2`.
- Paint is double-buffered (`util::paint_buffered`) to stop flicker.

Behavior that is easy to break, and the reason for each rule:

- **The Start menu must not hide while a bar menu is open.** `start.rs` ignores
  `WM_ACTIVATE` with `WA_INACTIVE` while `menus::menu_open()` is true. Without this,
  clicking the power button closed the Start menu.
- **The first choice wins.** After a click, `finish()` hides the window. That hide
  sends `WM_ACTIVATE` / `WA_INACTIVE` back to the menu itself. An earlier version
  read that as "cancel" and overwrote the chosen ID with `0`, so no option worked.
  `finish()` now ignores every call once `chosen` is set.
- **A submenu opens at its own row, not at the top of the column.** It starts at the
  top edge of the item that opened it and moves up if there is no room below. When it
  started at the top, the mouse had to cross other rows to reach it, which closed it.
- **Moving the mouse over the opening row must not close its submenu.** The row that
  opened a level is stored in `Level.from`; `hit`/mouse-move ignores it while the
  submenu is open (`submenu_item_is_clickable` test).
- **The first column stays on screen.** The window grows right (or left when there
  is no room) for a submenu and shrinks again when it closes. The window region is
  rebuilt from the level rects (`CreateRoundRectRgn` + `CombineRgn(RGN_OR)`).
- **Cancel restores the previous foreground window** (`chosen == 0`), so focus goes
  back to where it was.

### 5. Hibernate in the power menu (`src/menus.rs`)

`P_HIBERNATE = 906` is shown only when
`HKLM\SYSTEM\CurrentControlSet\Control\Power\HibernateEnabled` is on. It calls
`SetSuspendState(1, 0, 0)` and falls back to `shutdown /h`.

### 6. Taskbar stability on other monitors (`src/bar.rs`)

- `kick()` clears the shared animation state (`anim.x`) when the animation owner
  hands over to another bar. Before, icons slid from one monitor to the other.
- **Second-monitor bar stays at the screen edge.** Explorer keeps its own hidden
  taskbar registered as an app bar on other displays (48 px at the bottom).
  `ABM_SETPOS` placed Lightbar's bar above that reserve, so it floated 48 px
  above the edge and jumped when Explorer changed its hidden bar. A secondary
  bar now skips `ABM_QUERYPOS` and always docks at `edge_rect(monitor)`. Its
  work area is fixed by `ensure_work_area` (log: `Arbeitsbereich korrigiert`).
  The main bar keeps the old path (checkbox: `Andocken: gewünscht … bekommen …`).
- `sync_monitors()` re-docks a second-monitor bar only when it is not docked
  correctly (`docked_correctly`). Before, every setting-change message re-docked
  it. Each re-dock is logged as `Zweitleiste neu angedockt`.

### 7. Color themes (`src/theme.rs`, `src/settings.rs`)

`theme=<name>` in `settings.txt` picks a palette for bar, Start page, menus,
quick settings, calendar, previews and tooltips. Values: `dark` (default and the
old look), `oled`, `midnight`, `nord`, `light`. Unknown names fall back to `dark`.
The taskbar right-click menu has a **Theme** submenu with one checkable entry per
palette (IDs `ID_THEME + index`), so the file need not be edited by hand.

- Palettes live in `theme.rs` as `Palette` structs (`bg, panel, field, border,
  hover, active, dim, text, sub`). `theme::pal()` returns the active one.
- `util.rs` re-exports `pal`; the old constants `BG`, `TEXT`, `HOVER` … are gone.
  Code reads `pal().bg`, `pal().text`, … instead. Do not add fixed colors for
  surfaces; use the palette so light themes keep working.
- `settings::load` and `settings::update` call `theme::set`, so the theme changes
  with the normal 30-second reload. `apply_style` also repaints the Start page.
- Palettes are plain colors; transparency and the blur docks are painted on top
  by the layered path (section 8) using the theme's `bg` and `hover` colors.
- Hard-coded colors that stay fixed on purpose: status colors (red/amber/green),
  attention pulse, glow colors, close button, error text.

### 8. Glass, docks and sliders (`src/glass.rs`, `src/bar.rs`, `src/menus.rs`, `src/settings.rs`)

`transparency=<percent>` (0–100) in `settings.txt`, or the **Transparent bar**
submenu with its slider in the taskbar menu, makes the bar see-through. The old
key `transparent=1` is read as 22 %.

- `transparent_alpha(pct)` = `255 - 255 * pct / 100` (0 = off). `paint()` uses
  `PREVIEW_ALPHA` while the slider is dragged, else the setting.
- The menu has a new `Item::Slider(id, label, value, max)` / `Kind::Slider`.
  `popup_with(owner, items, Some(live))` takes a plain `fn(usize, u8)` callback
  that fires on every value change while dragging (`drag_slider`); the bar uses
  it for `preview_transparency`, which flips `WS_EX_LAYERED` on the bars and
  repaints. On mouse-up the menu returns the slider id and the value is read with
  `menus::last_slider()`. `slider_value()` / `slider_x()` hold the mapping and are
  covered by `slider_value_follows_track`.
- `sync_transparency()` adds or removes `WS_EX_LAYERED` on every bar
  (`SetWindowLongPtrW` + `SetWindowPos(SWP_FRAMECHANGED)`) and logs
  `Durchsichtige Leiste: an/aus`.
- `paint()` checks `layered_bar(hwnd)`. When layered, it skips the clock-only
  fast path and draws into a 32-bit DIB via `util::paint_layered`. The picture
  goes to Windows with `UpdateLayeredWindow`.
- Alpha is no longer only for exact `pal().bg`: `paint_layered` measures the
  channel distance to the background. Distance ≤ 60 (base, field, border, hover,
  active tiles) gets `alpha + distance`, up to 110 it ramps to 255, above that
  (text, icons) it is 255. So tiles behind icons are see-through too. A zero
  alpha is raised to 1: Windows passes mouse clicks through layered-window
  pixels with alpha 0, so at 100 % the whole empty bar area would ignore the
  right-click (no menu) and other clicks. Alpha 1 looks the same.
- Full screen per display: `window_fullscreen(w, bar)` holds the old
  foreground test; `fullscreen_on(bar)` returns true if the foreground window
  matches or if an `EnumWindows` scan (`enum_fullscreen`, skipping hidden and
  cloaked windows) finds a full screen window on the bar's display.
  `update_fullscreen` and `secondaries_fullscreen` use it, so the bar stays
  hidden over a full screen video even when the focus is on another display.
- The glass code lives in `src/glass.rs`: `box_blur`, `round_mask`, `mask_for`
  (cached pill coverage, no per-pixel square root per paint), `behind_for` and
  `capture_blurred` (cache, capture, blur), `paint_layered`, `blur_radius`,
  `dock_alpha`, `grow_pill`, `refresh_wallpaper_if_changed`. `bar.rs` only keeps
  the layout-dependent `dock_rects`/`icon_cluster`/`system_cluster`.
- Blur behind the icons (no Direct2D): `behind_for` takes one screen picture of
  the bar rectangle with `BitBlt` while the bar window has `WDA_EXCLUDEFROMCAPTURE`
  set, so it does not catch itself. `box_blur` (two passes, dividing by the
  real window size so thin edges do not darken) softens it. The radius comes
  from the setting `blur=` (0–100, default 40): `blur_radius(40) = 24`,
  `blur_radius(100) = 60`, `0` skips the blur. Inside the pill the blurred
  picture is baked in and the pixel becomes opaque (`a_out = m + a*(255-m)/255`),
  then a veil covers the background only: `d = dock * m/255 * (255-a)/255`.
  `dock` (0..255) comes from the setting `dock_dark=` (0–100, default 70) via
  `glass::dock_alpha(pct) = 255 * pct / 100` and the Dock submenu's live
  Darkness slider (`ID_DOCK_DARK`). Pixels with `a = 255` (icons, text) get no
  veil and stay at full brightness.
  So the dock is always darker and more solid than the bar, at any transparency
  (earlier versions left the pixel translucent while also mixing in the blur,
  which let the sharp desktop show through twice and made the dock look lighter). The **Transparent bar** submenu
  has `Item::Slider(ID_BLUR, …, s.blur, 100)`; its live callback is
  `preview_blur`, which sets `PREVIEW_BLUR` (255 = off) and repaints; the paint
  uses the preview value while dragging. On release the value is saved and
  `invalidate_behind()` forces a new picture with the new radius (the radius is
  also part of the cache key).
  `paint_layered(hwnd, key, alpha, radius, blur_rects, dock, f)` only mixes in
  the blurred picture inside the given pills (`&[RECT]`), each with a soft edge
  (`round_mask`); outside, the classic premultiplied pixel stays, so the desktop
  shows through sharp. `bar::dock_rects(&l, dpi, bar_w)` builds two pills:
  `icon_cluster(&l)` (Start, search, Task view, `more`, `tasks`, min 260 px) and
  `system_cluster(&l)` (tray, chevron, kbd, status, clock, min 220 px).
  `grow_pill` adds `dock_len` logical px (0-80, default 20) left/right and 5 px
  top/bottom, and widens around the centre to the minimum width. To give the
  system pill room, `LayoutInput::dock` (`dock_pad_logical`: preview or setting
  length, 0 when transparency is 0) moves the clock and the system block inward
  by the dock pad; the pill then has equal padding and ends 8 px before the
  edge on both monitors and on vertical bars (test
  `system_dock_pad_moves_clock_in_and_keeps_pill_symmetric`). `dock_rects`
  still clamps to the bar as a safety net. The pill radius is half its height. If `blur_rects` is empty, no picture is
  taken at all. The picture is cached
  per window/rectangle/radius and not live: it is taken again only when that key
  changes or `glass::invalidate_behind()` is called; the bar calls that on every
  `WM_SETTINGCHANGE` (new wallpaper, look changes). Caching also stops a repaint
  loop, because toggling the capture exclusion triggers a repaint (measured
  257 ms CPU/s without any cache, 0.78 ms/s with the permanent cache). First
  picture logs `Blur-Aufnahme: Ausschluss=…, Fehler=…`.
- Two traps in `paint_layered`, both fixed: `UpdateLayeredWindow` needs a screen
  DC (`GetDC(NULL)`), not the paint DC of the window – otherwise it fails and
  nothing changes. And `COLORREF` is `0x00BBGGRR` while a 32-bit DIB stores
  `B,G,R,A`, so the background key must be byte-swapped before comparing;
  otherwise no pixel matches and the bar stays opaque.
- Check: screen pixels inside the bar (PowerShell `CopyFromScreen`) must change
  with the wallpaper behind the bar. With an opaque bar they equal `pal().bg`
  exactly.
- Alpha ramps with the distance to `pal().bg`: tiles and hover fills are
  partly see-through, icons and text become opaque (see the `SURF`/`SOLID` ramp
  in `paint_layered`).
- Blur is done without DWM acrylic (that needs Direct2D/DirectComposition or a
  non-layered window): section 8 takes one screen picture behind the bar, blurs
  it and shows it in the dock pills. `SetWindowCompositionAttribute` has no
  effect on a layered window; do not use it.
- Measured idle on this PC (two displays, 60 s each, glow off, no seconds):
  transparency off 0.78 ms CPU/s, private 8.9 MB, working set 41.7 MB; on at
  100 % with blur 0.39–1.04 ms CPU/s, private 9.0–9.2 MB, working set
  40.4–40.5 MB. The difference is noise; blur costs no measurable idle CPU.

### 9. Small additions

- `Cargo.toml`: feature `Win32_UI_Controls` (needed by the menu code).
- `--menu-test` in `src/main.rs`: draws the power menu once and saves it to
  `%APPDATA%\Lightbar\menu-test.bmp`. Diagnostic only; it does not open a window on
  screen. Safe to remove if you do not want it.
- README updated: fork name, tabs, recent files, menu style, `--menu-test`.

### 10. Style presets and update check (`src/style.rs`, `src/update.rs`)

- `style=` in `settings.txt` or **Style** in the bar menu picks a look:
  - `classic` (default): the old look, two pills, nothing changes.
  - `glass`: clear glass, lighter left pill, soft glow rim.
  - `pills`: dark glass pills, glossy top highlight, thin bright rim.
- `glass` and `pills` draw three pills (Start + Search + Task view / apps /
  system), rounder icon tiles, a light search field, and a running-app
  indicator (short line for the active app, dot for running apps). They also set
  theme, transparency, blur, darkness and length to fit the look.
- `src/glass.rs`: `PillFx` adds gloss, rim and a light left pill in the pixel
  loop; with no effects the picture is the same as before. The rim has a thin
  bright core plus a soft glow to the inside; gloss fades down from the top
  edge. Tuned on screen against the reference pictures: Glass uses a clear
  centre with a strong glow rim, DarkPills a strong top gloss.
- Vertical bars with the new styles keep the last app inside the bar (the
  extra gap between Start group and apps is counted in the space limit).
- Update check: **Check for updates** in the bar menu asks GitHub for the
  newest `-luffy.` tag. A newer tag shows **Update available: v…** and opens the
  release page in the browser (source only, no download). It runs in the
  background at start, at most once a day, with WinHTTP and no new crate.
  `FORK_TAG` in `src/update.rs` is bumped on each fork release.

### 11. Icon effects, extra themes, own pin icons, more languages

- **Icon shadow and hover grow** (`src/bar/paint.rs`): each app icon gets a soft
  dark shadow behind it (rounded shape, 2 px larger, 2 px lower), so icons stand
  out on bright wallpapers. The hovered icon grows by 10 % (up to 2 px lift) and
  springs back when the mouse leaves. Classic style keeps the old size on hover
  only in the same way as before; shadow is drawn in all styles.
- **Fake refraction** (`src/glass.rs`, `src/style.rs`): `PillFx.refract` pulls
  the cached background sample inward near the pill edge (18 px band, up to
  40 px × strength / 255), like light bending through glass. Classic = 0,
  Glass = 130, Pills = 95. With 0 the picture is the same as before.
- **More themes** (`src/theme.rs`): `dracula`, `gruvbox`, `tokyo` (Tokyo Night)
  and `custom`. `custom` reads `%APPDATA%\Lightbar\theme.txt` (`key=#rrggbb`
  for bg, panel, field, border, hover, active, dim, text, sub). A missing file
  gives a template with Midnight colors. The file is re-read each time a
  taskbar menu opens while `custom` is active, and within 30 seconds; the bar
  and Start page repaint when the colors change. The menu has **Edit custom theme
  (theme.txt)** under Theme, which creates and opens the file.
- **Own pin icons** (`src/pin_icon.rs`, `src/bar/apps.rs`, `src/bar/menu.rs`):
  right-click a pinned app → **Choose icon …** opens a file dialog for `.ico`
  or `.bmp` files (filter and title follow the UI language); **Reset icon**
  removes it. All bars repaint at once, also the second monitor. Stored in
  `%APPDATA%\Lightbar\pin_icons.txt` (`<key>\t<path>`). Icons load via
  `LoadImageW` (ICO) or `CreateIconIndirect` (BMP). `Cargo.toml` adds
  `Win32_UI_Controls_Dialogs`.
- **More languages** (`src/i18n.rs`, `src/lang/es.txt`, `src/lang/fr.txt`):
  `language=es` or `language=fr`, or **Español** / **Français** in the menu.
  Windows display language 0x0A (Spanish) and 0x0C (French) are auto-detected.
  Spanish and French have about 180 strings each (most visible UI text); the
  rest falls back to English. `tf!` in Es/Fr formats the English template.
- Attention glow and taskbar overlay badges/progress were already present in
  the bar; they were not changed.

## Files changed

| File | Change |
|---|---|
| `src/menus.rs` | New custom menu window, submenus, placement, hibernate, tests |
| `src/start.rs` | Tabs, recent apps, recent files, layout reserve, `WM_ACTIVATE` guard |
| `src/bar.rs` | Uses `menus::popup`; clears animation state on bar handover |
| `src/bar/animation.rs` | Button springs, drag slide, pulse, glow sync (split out of `bar.rs`) |
| `src/bar/apps.rs` | Pins, window list/groups, launch and click actions (split out of `bar.rs`) |
| `src/bar/fullscreen.rs` | Fullscreen detection and fitting maximized windows (split out of `bar.rs`) |
| `src/bar/uia.rs` | UI Automation: elements, focus, keyboard (split out of `bar.rs`) |
| `src/bar/appbar.rs` | AppBar forwarding to Explorer (split out of `bar.rs`) |
| `src/bar/wndproc.rs` | Window procedure and `create` of the bar (split out of `bar.rs`) |
| `src/bar/tests.rs` | Bar tests: layout, vertical bar, auto-hide, AppBar, render (split out of `bar.rs`) |
| `src/bar/layout.rs` | Horizontal/vertical layout and dock rectangles (split out of `bar.rs`) |
| `src/bar/menu.rs` | Taskbar, app, status, input, audio and clock menus (split out of `bar.rs`) |
| `src/bar/monitors.rs` | Monitors, docking, work area, auto-hide (split out of `bar.rs`) |
| `src/bar/paint.rs` | GDI drawing, glass/dock preview sliders and `paint` (split out of `bar.rs`) |
| `src/destlist.rs` | `recent_paths`, `filetime_to_system`, `is_file_path` |
| `src/main.rs` | `--menu-test` branch; starts the update check; declares `style` and `update` modules |
| `src/style.rs` | Style presets (`classic`, `glass`, `pills`), refraction strength, values and tests |
| `src/update.rs` | GitHub release check (WinHTTP), tag parsing and tests |
| `src/settings.rs` | `style=` setting |
| `src/glass.rs` | `PillFx` gloss, rim, light left pill and refraction sample |
| `src/bar/layout.rs` | Three-pill layout for the new styles (`dock_rects_styled`) |
| `src/bar/paint.rs` | Round tiles, search field, running indicators, pill effects, icon shadow and hover grow |
| `src/bar/menu.rs` | Style submenu, update check entry, custom icon items, custom theme item, Es/Fr language entries |
| `Cargo.toml` | `Win32_UI_Controls` and `Win32_UI_Controls_Dialogs` features |
| `src/theme.rs` | Dracula, Gruvbox, Tokyo, Custom (`theme.txt`) |
| `src/pin_icon.rs` | Own pin icon store, load, file picker and tests |
| `src/bar/apps.rs` | Custom icon first in `group_icon`, `refresh_icons` |
| `src/i18n.rs` | Spanish and French, `LangSetting::Auto/De/En/Es/Fr`, lookup tables |
| `src/lang/es.txt`, `src/lang/fr.txt` | Spanish and French string tables |
| `README.md` | Fork name and new features |
| `FORK.md` | This file |

## Build and test

```
cargo test
cargo build --release
target\release\lightbar.exe --install
```

`--install` copies the exe to `%LOCALAPPDATA%\Programs\Lightbar`, creates the task
"Lightbar", closes a running instance and starts the new one.

At the time of writing: 222 tests pass, 4 ignored.

## How this fork was checked

- Tabs, recent apps, recent files: checked in the app by the fork owner.
- Menu placement, submenu clicks, power menu keeping Start open, menu option
  clicks: checked in the app by the fork owner.
- Menu look: checked with the `--menu-test` bitmap and on screen.
- Not checked on real multi-monitor or touch hardware.

## Syncing with upstream

The upstream repo is the `origin` remote; this fork is the `mine` remote.

```
git fetch origin
git merge origin/main
```

Resolve conflicts by hand. The upstream code changes often; menu code here is a
rewrite, so take this fork's `src/menus.rs` unless upstream changed the same API.
