# Lightbar-luffy

A lightweight replacement for the Windows 11 taskbar and Start menu, written in Rust.
Plain Win32 + GDI, no UI framework, a single ~650 KB executable using about 7 MB of RAM.

> **This is a fork of [SauerExe/lightbar](https://github.com/SauerExe/lightbar).** It adds
tabs, recent apps and recent files on the Start page, a Hibernate entry in the power
menu, and menus in the Start page style. See [FORK.md](FORK.md) for every change and
why it was made.

![Lightbar demo](docs/demo.gif)

<p>
  <img src="docs/screenshots/start-search.png" width="420" alt="Start menu search">
  <img src="docs/screenshots/quick-settings.png" width="300" alt="Quick settings">
  <img src="docs/screenshots/calendar.png" width="280" alt="Calendar">
</p>

> **Status: experimental hobby project.** It runs as a daily driver on one machine, but it is young and not widely tested. The user interface is currently in German.

## Why Lightbar?

Honest answer, based on what was measured and built – including where it is *not* better.

**1. Search – clearly better**
- Windows 11 search is a web page in an embedded Edge browser (WebView2): **~134 MB**.
- Lightbar's search is drawn natively and opens instantly. Taskbar, Start menu and search together use **~7.6 MB**.
- No Bing web results, no ads. Web search goes to DuckDuckGo – and only when you click it.

**2. A Start menu without Microsoft's extras**
- No promoted apps or "recommended" ads – "Recommended" shows only your own recently opened files.
- **Presentation mode** hides your name, files and history with one click – handy for streaming. Windows has nothing like it.

**3. Features Windows doesn't have**
- Claude / Codex usage right in the taskbar
- Task Manager button with a live CPU meter
- Mouse wheel over the speaker icon changes the volume; over an app it cycles through its windows
- ISO week numbers in the calendar
- Tray icons in the accent colour for a calm look
- Optional animated glow edge

**4. You're in control**
- Microsoft changes the taskbar with updates and has removed a lot in Windows 11. Lightbar only changes when you want it to, and anything missing can be added.
- Open source, with honestly measured numbers.

**Where Lightbar is *not* better**
- **Idle CPU:** on par with Windows (≈1.0 vs ≈1.4 ms/s), no real lead.
- **Total memory:** Windows' shell processes keep running in the background, so Lightbar's ~7 MB come on top.
- **Maturity:** Windows is tested on millions of PCs; Lightbar is brand new. Multi-monitor and touch are not yet tested on real hardware.
- **Missing:** its own notification centre, widgets, app-defined tasks in jump lists.

**In one sentence:** Lightbar is not leaner than the Windows taskbar – but its search is lighter and faster, and it gives you features and freedom that Windows doesn't.

## Features

- **Taskbar** – apps grouped by AppUserModelID like Windows 11, pinning, drag & drop reordering, live window previews (DWM thumbnails), Win+1…9, middle-click for a new instance, mouse wheel to cycle a group's windows, jump lists (recent and frequent files) in the right-click menu
- **Start menu** – all apps including Store apps, pinned apps, recently used apps and files (from jump lists and files opened from Start, newest first), search across apps, settings and files (Windows Search index), web search fallback, power menu with Sleep and Hibernate, and account menu
- **Menus in the Start style** – the power menu, the Win+X menu and all taskbar right-click menus share the colors and spacing of the Start page; submenus open next to their row
- **Color themes** – eight built-in palettes plus your own: `dark` (default), `oled`, `midnight`, `nord`, `light`, `dracula`, `gruvbox`, `tokyo` (Tokyo Night) and `custom` (`%APPDATA%\Lightbar\theme.txt`); right-click the taskbar → Theme, or `theme=` in `settings.txt`
- **Own pin icons** – right-click a pinned app → **Choose icon …** to set an `.ico` or `.bmp` file, or **Reset icon** to go back; stored in `%APPDATA%\Lightbar\pin_icons.txt`
- **Icon polish** – soft shadow behind app icons, icons grow slightly on hover, and glass pills bend the background near their edge like refraction
- **Languages** – Deutsch, English, Español, Français (Spanish and French cover most UI text, the rest stays English); right-click the taskbar → Language, or `language=` in `settings.txt`
- **Transparent bar** – see-through bar background with a blurred strip behind the icons and sliders for transparency (0–100 %) and blur strength (0–100) in the taskbar menu
- **Style presets** – right-click the taskbar → Style: `classic` (old look), `glass` (clear glass, light left pill) or `pills` (dark glass pills with gloss and rim); stored as `style=` in `settings.txt`
- **Update check** – right-click the taskbar → “Nach Updates suchen” asks GitHub for the newest `luffy` release tag and shows a link to its release page if a newer one exists; checks in the background at start, at most once a day, and only links (no download)
- **Tabs in the Start menu** – tabs at the top of the Start page group your pinned apps (everyday, games, work, …). Click a tab to switch, click `+` to add one, and fill it in the “Add apps” view: click an app to add it, click again to remove it. Right-click an app to pin it to this or another tab
- **Keyboard** – Win opens the Start menu; Win+S search, Win+X power-user menu, Win+A quick settings, Win+T moves keyboard focus into the taskbar (arrow keys, Enter, context-menu key, Esc)
- **Screen readers** – UI Automation provider: the taskbar is exposed as a toolbar whose buttons have names, descriptions and can be invoked (Narrator, NVDA)
- **System tray** – takes over the notification-area icons, overflow flyout that respects Windows' "show icon" settings, optional icons in the accent colour
- **Quick settings** – Wi-Fi and Bluetooth toggles, project, volume slider, battery
- **Calendar flyout** with ISO week numbers
- **Task Manager button** with a live CPU meter
- **Glow edge** above the taskbar (Aurora, accent colour or neon) and subtle animations – optional
- **Claude / Codex usage** (5-hour and weekly limits) – optional, off by default, see notes
- **Presentation mode** for streaming or screen sharing – hides your name, recent files, file search results and usage
- **Follows your Windows settings** – taskbar alignment (left or centred, also where the Start menu opens) and "Show my taskbar on all displays"
- **Multiple monitors** – taskbars on other displays show Start, search, Task view, apps and the clock; choose per display which ones get a taskbar and whether new displays get one (right-click → Bildschirme); flyouts open on the display you clicked; full-screen apps hide only the taskbar on their display
- **Small and portrait screens** – when space runs out, tray icons move into the overflow, the usage display hides, buttons get narrower, and remaining apps go behind a "…" button instead of overlapping
- **Size and clock style** – right-click → Größe: small, normal, large or extra large (Automatic follows Windows' "small taskbar buttons"); right-click → Uhr or right-click the clock: time and date, time only, with weekday, or without year, seconds, font (Segoe UI Variable, Segoe UI, Bahnschrift, Cascadia Mono, Consolas – only installed ones are offered) and bold time
- Hides the Windows taskbar while running and restores it on exit; maximised windows and full-screen apps are handled
- **Watchdog** – a small companion process restarts Lightbar if it crashes or stops responding, and brings back the Windows taskbar if that keeps failing, so you are never left without a taskbar
- Start button: Lightbar orb, Windows logo or Tux (right-click → Startsymbol)
- Your Windows account picture in the Start menu, with the initial as fallback (right-click → Startmenü → Profilbild anzeigen; hidden in presentation mode)

## Performance

Lightbar is event-driven: when nothing happens it does almost nothing (no polling of volume, network, battery or the window list). Measured idle on the author's machine, 90 s per scenario, all other apps closed, clock with seconds enabled. CPU is reported in milliseconds of CPU time per second; Windows counts CPU time in 15.6 ms steps, so treat small differences as noise.

| | CPU (Explorer + Start/Search hosts + Lightbar) | Lightbar itself |
|---|---|---|
| Windows 11 taskbar | 1.4 ms/s | – |
| Lightbar, glow off | 1.7 ms/s | 1.0 ms/s · 7 MB |
| Lightbar, neon glow | 22.6 ms/s | 20.5 ms/s · 8 MB |

Without the glow, Lightbar is on par with the Windows taskbar. The animated glow costs about 20 ms of CPU per second. Windows' own shell processes (Explorer, Start menu host, search host) keep running in the background, so total memory goes up by Lightbar's ~7 MB rather than down.

### What Windows 11 is built with

A common assumption is that the Windows 11 taskbar is written in JavaScript. Checked on Windows 11 24H2 (build 26100):

| Windows 11 component | Technology | Private memory |
|---|---|---|
| Taskbar (`explorer.exe`, `Taskbar.View.dll`) | native C++ with XAML | part of Explorer |
| Start menu (`StartMenuExperienceHost.exe`) | native C++ with XAML | ~150 MB |
| **Search** (`SearchHost.exe`) | **web UI in an embedded Edge browser (WebView2, HTML/JavaScript)** | **~134 MB** (94 MB host + 41 MB WebView2) |
| **Lightbar** (taskbar + Start menu + search) | native Rust, Win32 + GDI | **~7.6 MB** |

So the taskbar itself was never JavaScript – which is why Lightbar is only on par there. Search is where it differs most: Lightbar replaces a web page in an embedded browser with a natively drawn list that opens instantly. Windows keeps `SearchHost.exe` running in the background regardless, so that memory is not freed – it just goes unused.

## Install

Download `lightbar.exe` from the [releases](../../releases) or build it yourself:

```
cargo build --release
target\release\lightbar.exe --install
```

`--install` copies the executable to `%LOCALAPPDATA%\Programs\Lightbar`, adds it to autostart and starts it (a running instance is closed first). Autostart is a scheduled task "Lightbar" that runs when you sign in, with the Run registry key as a fallback.

| Command | Effect |
|---|---|
| `lightbar.exe --uninstall` | stop, remove autostart (task and Run key), restore the Windows taskbar |
| `lightbar.exe --restore` | only restore the Windows taskbar (e.g. after a crash) |
| `lightbar.exe --usage-test` | query usage once, write the result to `%APPDATA%\Lightbar\usage-test.txt` |
| `lightbar.exe --search-test <term>` | run an index search, write the result to `%APPDATA%\Lightbar\search-test.txt` |
| `lightbar.exe --menu-test` | draw the power menu once, write the picture to `%APPDATA%\Lightbar\menu-test.bmp` |

Start menu tabs are stored in `%APPDATA%\Lightbar\tabs.txt`: one line per tab, the name first, then the app IDs separated by tabs, e.g. `Spiele	Steam	Spotify`. On the first start the old `pins.txt` becomes the tab "Start", and an empty tab "Spiele" is added. If the file is missing or empty, the default set comes back. The apps you started from the Start menu are listed in `%APPDATA%\Lightbar\recent_apps.txt` (one `id<TAB>seconds` line each); the Start page sorts by the last use: that time, or the write time of the app's jump list. The files you opened from the Start menu are listed in `%APPDATA%\Lightbar\recent_docs.txt` (one `path<TAB>seconds` line each). The Start page also reads the jump lists of all apps, so recent files and folders show up without the Start menu. Context menus on the bar, the power menu and the Win+X menu use the colors and spacing of the Start page.

Settings (right-click the taskbar) are stored in `%APPDATA%\Lightbar\settings.txt`.

### Color themes

Right-click the taskbar → **Theme** picks the colors of the taskbar, the Start page, menus, quick settings, the calendar, window previews and tooltips. The same choice is stored as `theme=<name>` in `settings.txt`; edits to the file are picked up the next time a taskbar menu opens, or within 30 seconds. It is a set of fixed palettes; transparency and the blur docks use the colors of the active theme.

| Value | Look |
|---|---|
| `dark` | Dark gray, the default |
| `oled` | Pure black background, for OLED screens |
| `midnight` | Dark blue |
| `nord` | Muted blue-gray |
| `light` | Light gray with dark text |
| `dracula` | Dark purple-gray with pink and cyan accents |
| `gruvbox` | Warm dark brown with orange and green accents |
| `tokyo` | Tokyo Night: deep blue with blue and purple accents |
| `custom` | Colors from `%APPDATA%\Lightbar\theme.txt` |

Example: `theme=nord`. An unknown name keeps the default (`dark`).

For `custom`, right-click the taskbar → Theme → **Edit custom theme (theme.txt)** creates the file with Midnight colors and opens it in Notepad. Each line is `key=#rrggbb` for `bg`, `panel`, `field`, `border`, `hover`, `active`, `dim`, `text` and `sub`. Missing lines keep the Midnight default. The file is read again each time a taskbar menu opens, and within 30 seconds; the bar and Start page repaint when the colors change.

### Style

Right-click the taskbar → **Style** picks a preset:

| Value | Look |
|---|---|
| `classic` | The old look: two pills, no extras. The default, so old settings stay the same |
| `glass` | Clear glass: lighter left pill around Start and Search, soft glowing rim |
| `pills` | Dark glass pills with a glossy top highlight and a thin bright rim |

`glass` and `pills` also draw three pills (Start + Search + Task view, apps, system), rounder icon tiles, a light rounded search field, and a running-app indicator (short line for the active app, dot for running apps). Picking a preset also sets theme, transparency, blur, darkness and length to match. The choice is stored as `style=` in `settings.txt`.

### Transparent bar

Right-click the taskbar → **Transparent bar** opens a slider (0–100 %) that sets how see-through the bar is. The bar changes live while you drag; release to keep the value. The same value is stored as `transparency=<percent>` in `settings.txt` (0 = off). The old key `transparent=1` counts as 22 %.

The **Dock** submenu next to it has three live sliders: **Blur** (0 = sharp, 100 = strong; saved as `blur=`, default 40), **Darkness** (how dark the dock glass is; `dock_dark=`, default 70) and **Length** (how far each dock reaches past its content on each side; `dock_len=` 0–80 px, default 20).

The bar base and the flat hover/active tiles behind icons become see-through by that share; icons, text and the edge line stay fully opaque. The desktop behind the icon group (Start, search, Task view and the app icons) is blurred: Lightbar takes one picture of the screen behind the bar (its own window is left out of the picture for that moment) and applies a soft blur to a pill-shaped strip behind the icons. The **Blur** slider in the Dock submenu sets how strong this blur is; the bar updates live while you drag. The dock behind the icons is its own dark frosted glass: the blurred desktop is baked in, and a veil of the theme background sits on top. The veil is set by the **Darkness** slider (default 70 % of the theme background). A second, matching dock covers the system area on the right (tray icons, overflow arrow, input language, network/volume icons, clock and date). Both docks are longer than their content by the **Length** value and have a minimum length, so the icon dock stays a visible pill even when there are few or no app icons. The rest of the bar shows the desktop sharp, tinted by the transparency value; at 100 % it is fully clear there, and only the icons and the two dark blurred docks stay. The picture is kept and reused: it is not live. It is taken again when the bar moves or changes size, or when Windows sends a setting change (for example a new wallpaper). A slideshow wallpaper refreshes the blur within a second: Lightbar watches the size and time of Windows' wallpaper file.

The bar hides over a full screen window on its own display, even when the focus is on another display (for example a video keeps playing on the first monitor while you work on the second).

Measured idle cost on this PC (two displays, 60 s each, `theme=midnight`, glow off, clock without seconds): CPU 0.78 ms/s with transparency off, 1.04 ms/s at 100 % with blur, and 0.69 ms/s at 100 % with blur 100 and the full screen check; private memory 8.9 MB vs 9.1 MB, working set 41.7 MB vs 40.5 MB.

A custom clock format can only be set there, e.g. `clock_format=HH:mm|ddd dd.MM.`: the picture syntax of Windows' `GetTimeFormatEx`/`GetDateFormatEx` (`H`/`HH` hours, `h` 12-hour, `mm` minutes, `ss` seconds, `tt` AM/PM, `d`/`dd` day, `ddd`/`dddd` weekday, `M`/`MM`/`MMM` month, `yy`/`yyyy` year, text in single quotes). The part after `|` is the second line (empty = one line; without `|` the date follows the menu choice); an empty value uses the regional format. The clock menu shows "Eigenes Format (settings.txt)" checked while one is set and opens the file. Edits are picked up the next time a taskbar menu opens, or within 30 seconds. Starts, exits, watchdog restarts and work-area corrections are logged to `%APPDATA%\Lightbar\lightbar.log` (no personal data). To quit Lightbar for good, use right-click → "Lightbar beenden" or `--uninstall`; killing the process makes the watchdog restart it.

## Notes

- **Antivirus / SmartScreen:** the executable is not code-signed and installs a low-level keyboard hook to take over the Windows key. Some antivirus products flag that pattern. The source is all here.
- **Usage display:** reads the local logins of Claude Code (`~/.claude/.credentials.json`) and Codex (`~/.codex/auth.json`) and calls their *undocumented* usage endpoints. Tokens are never stored, logged or sent anywhere else. These endpoints may change at any time, and using them may not be covered by the providers' terms – which is why the feature is off by default.
- **Proxy:** the usage requests use `HTTPS_PROXY` / `https_proxy` if set (respecting `NO_PROXY`; credentials in the URL like `http://user:pass@proxy:3128` are supported), otherwise the WinHTTP proxy (`netsh winhttp set proxy`), otherwise Windows' proxy settings (including PAC/WPAD).
- Explorer keeps running (desktop, file windows); only its taskbar is hidden.
- **Started from a packaged app** (e.g. the terminal of an MSIX app such as the Claude desktop app): Windows would redirect Lightbar's settings, log and registry writes into that app's private container. Lightbar detects this and relaunches itself outside the container. Writing the Run key from there still lands in the container, so in that case only the scheduled task provides autostart.

## Known limitations

- Multi-monitor support is new and only lightly tested on real multi-display hardware. If Explorer does not reserve a taskbar's space (reported on multi-monitor setups), Lightbar sets that display's work area itself
- Jump lists show recent/frequent items only (no app-defined tasks); notification centre and widgets are Windows' own
- Touch and pen work through Windows' mouse emulation (tap = click, press-and-hold = right-click); untested on real touch hardware
- German UI

## License

[MIT](LICENSE). Not affiliated with or endorsed by Microsoft. Windows is a trademark of Microsoft Corporation; the optional Windows-logo start button is off by default.
