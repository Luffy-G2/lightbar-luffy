//! Aus `bar.rs` ausgelagert: Tests der Leiste (Layout, senkrechte Leiste, Auto-Ausblenden, AppBar, Zeichnen).

use std::collections::HashMap;
use std::mem::{size_of, zeroed};


#[cfg(test)]
use crate::settings::BarSize;
use super::*;

#[cfg(test)]
mod tests {
    use super::*;

    const TERMINAL_OLD: &str = r"C:\Program Files\WindowsApps\Microsoft.WindowsTerminal_1.21.2361.0_x64__8wekyb3d8bbwe\WindowsTerminal.exe";
    const TERMINAL_NEW: &str = r"C:\Program Files\WindowsApps\Microsoft.WindowsTerminal_1.22.10352.0_x64__8wekyb3d8bbwe\WindowsTerminal.exe";

    #[test]
    fn status_glyph_hit() {
        // 100 px Bereich, 3 Symbole à 30 px → Start bei 5.
        assert_eq!(status_glyph_at(0, 100, 3, 30, 4), None);
        assert_eq!(status_glyph_at(0, 100, 3, 30, 5), Some(0));
        assert_eq!(status_glyph_at(0, 100, 3, 30, 35), Some(1));
        assert_eq!(status_glyph_at(0, 100, 3, 30, 64), Some(1));
        assert_eq!(status_glyph_at(0, 100, 3, 30, 65), Some(2));
        assert_eq!(status_glyph_at(0, 100, 3, 30, 95), None);
        // Schmaler Bereich: Symbole werden enger.
        assert_eq!(status_glyph_at(10, 50, 2, 30, 31), Some(1));
        assert_eq!(status_glyph_at(10, 10, 2, 30, 10), None);
    }

    #[test]
    fn packaged_exe_normalizes_to_family() {
        assert_eq!(normalize_exe(TERMINAL_OLD), normalize_exe(TERMINAL_NEW));
        assert_eq!(normalize_exe(TERMINAL_OLD), r"c:\program files\windowsapps\microsoft.windowsterminal_8wekyb3d8bbwe\windowsterminal.exe");
        // Squirrel bleibt wie gehabt, gewöhnliche Pfade unverändert.
        assert_eq!(normalize_exe(r"C:\Users\x\AppData\Local\Discord\app-1.0.9264\Discord.exe"), r"c:\users\x\appdata\local\discord\discord.exe");
        assert_eq!(normalize_exe(r"C:\Tools\my_app_1.2_x_y\a.exe"), r"c:\tools\my_app_1.2_x_y\a.exe");
        assert_eq!(package_family("microsoft.outlookforwindows_1.2024.1.0_x64__8wekyb3d8bbwe").as_deref(), Some("microsoft.outlookforwindows_8wekyb3d8bbwe"));
        assert_eq!(package_family("notapackage"), None);
        assert_eq!(family_of_exe(TERMINAL_NEW).as_deref(), Some("microsoft.windowsterminal_8wekyb3d8bbwe"));
        assert!(is_packaged_exe(TERMINAL_NEW));
    }

    #[test]
    fn old_pins_file_migrates() {
        let text = format!("C:\\Windows\\notepad.exe\nexe:{}\naumid:Chrome._crx_abc\tC:\\Chrome\\chrome.exe\nexe:{}\n\n", TERMINAL_OLD.to_lowercase(), TERMINAL_NEW.to_lowercase());
        let (pins, hints) = parse_pins(&text);
        // Beide Terminal-Versionen fallen auf denselben Schlüssel (Duplikat weg).
        assert_eq!(pins.len(), 3);
        assert_eq!(pins[0], r"exe:c:\windows\notepad.exe");
        assert_eq!(pins[1], format!("exe:{}", normalize_exe(TERMINAL_OLD)));
        assert_eq!(hints.get("aumid:Chrome._crx_abc").map(String::as_str), Some(r"c:\chrome\chrome.exe"));
        // Rundreise durchs Dateiformat.
        assert_eq!(parse_pins(&format_pins(&pins, &hints)), (pins.clone(), hints.clone()));

        let mut pins = pins;
        let ids = vec!["Microsoft.WindowsTerminal_8wekyb3d8bbwe!App".to_string(), "Other_x!App".to_string()];
        assert!(migrate_packaged_pins(&mut pins, &ids));
        assert_eq!(pins[1], "aumid:Microsoft.WindowsTerminal_8wekyb3d8bbwe!App");
        // Mehrdeutig (zwei Apps im Paket): bleibt beim exe-Schlüssel.
        let mut amb = vec![format!("exe:{}", normalize_exe(TERMINAL_OLD))];
        let two = vec!["Microsoft.WindowsTerminal_8wekyb3d8bbwe!App".to_string(), "Microsoft.WindowsTerminal_8wekyb3d8bbwe!Preview".to_string()];
        assert!(!migrate_packaged_pins(&mut amb, &two));
    }

    #[test]
    fn group_keys_follow_windows() {
        let chrome = Some(r"c:\chrome\chrome.exe");
        assert_eq!(key_of(Some("Chrome._crx_abc"), None, chrome).as_deref(), Some("aumid:Chrome._crx_abc"));
        assert_eq!(key_of(None, Some("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App"), Some(TERMINAL_NEW)).as_deref(), Some("aumid:Microsoft.WindowsTerminal_8wekyb3d8bbwe!App"));
        assert_eq!(key_of(None, None, chrome).as_deref(), Some(r"exe:c:\chrome\chrome.exe"));
        assert_eq!(key_of(None, None, None), None);
    }

    #[test]
    fn pins_match_by_key_for_explicit_aumid() {
        let chrome = Some(r"c:\chrome\chrome.exe");
        let chrome_pin = r"exe:c:\chrome\chrome.exe";
        // exe-Gruppe: exe zählt.
        assert!(pin_matches(chrome_pin, chrome_pin, chrome, false));
        // PWA mit eigener AUMID: nicht über Chromes exe-Anheftung.
        assert!(!pin_matches(chrome_pin, "aumid:Chrome._crx_abc", chrome, true));
        assert!(pin_matches("aumid:chrome._crx_abc", "aumid:Chrome._crx_abc", chrome, true));
        // Paket-App: alte exe-Anheftung (andere Version) passt über die Familie.
        let old_pin = exe_key(TERMINAL_OLD);
        assert!(pin_matches(&old_pin, "aumid:Microsoft.WindowsTerminal_8wekyb3d8bbwe!App", Some(&TERMINAL_NEW.to_lowercase()), false));
        // AUMID-Anheftung passt nie über die exe.
        assert!(!pin_matches("aumid:X", r"exe:c:\x.exe", Some(r"c:\x.exe"), false));
        assert!(!pin_matches(chrome_pin, "hwnd:42", chrome, false));
    }

    #[test]
    fn pin_keys_and_launch_paths() {
        let term = TERMINAL_NEW.to_lowercase();
        assert_eq!(pin_key_for("aumid:Microsoft.WindowsTerminal_8wekyb3d8bbwe!App", Some(&term)), "aumid:Microsoft.WindowsTerminal_8wekyb3d8bbwe!App");
        assert_eq!(pin_key_for(r"exe:c:\x.exe", Some(r"c:\x.exe")), r"exe:c:\x.exe");
        assert_eq!(pin_key_for("aumid:A", Some(r"c:\windows\system32\applicationframehost.exe")), "aumid:A");
        // Paket-Apps immer über die AUMID, auch wenn die exe bekannt ist.
        assert_eq!(launch_via("aumid:T!App", Some(&term), |_| false), Some(LaunchVia::Aumid));
        assert_eq!(launch_via("aumid:Chrome._crx_abc", Some(r"c:\chrome\chrome.exe"), |_| true), Some(LaunchVia::Aumid));
        assert_eq!(launch_via("aumid:Custom", Some(r"c:\custom.exe"), |_| false), Some(LaunchVia::Exe));
        assert_eq!(launch_via(r"exe:c:\x.exe", Some(r"c:\x.exe"), |_| true), Some(LaunchVia::Exe));
        assert_eq!(launch_via("hwnd:1", None, |_| true), None);
        assert_eq!(quote_args(&[r"C:\a b.txt".into(), r"C:\c.txt".into()]), r#""C:\a b.txt" "C:\c.txt""#);
    }

    #[test]
    fn start_menu_sees_aumid_pins_by_exe() {
        let pins = vec!["aumid:Chrome".to_string()];
        let hints: HashMap<String, String> = [("aumid:Chrome".to_string(), r"c:\chrome\chrome.exe".to_string())].into();
        assert_eq!(pin_for_exe(&pins, &hints, r"C:\Chrome\chrome.exe").as_deref(), Some("aumid:Chrome"));
        assert_eq!(pin_for_exe(&pins, &hints, r"C:\other.exe"), None);
    }

    #[test]
    fn new_pin_goes_to_end_of_pinned_block() {
        let pins = vec!["exe:a".to_string(), "exe:b".to_string()];
        let mut order: Vec<String> = ["exe:a", "exe:b", "run1", "exe:new-old-slot", "run2"].iter().map(|s| s.to_string()).collect();
        insert_pinned_slot(&mut order, &pins, "aumid:New", Some("exe:new-old-slot"));
        assert_eq!(order, ["exe:a", "exe:b", "aumid:New", "run1", "run2"]);
        // Keine eigene Reihenfolge: nichts zu tun (angeheftete stehen ohnehin vorn).
        let mut empty = Vec::new();
        insert_pinned_slot(&mut empty, &pins, "x", None);
        assert!(empty.is_empty());
        // Noch nichts angeheftet: ganz nach vorn.
        let mut o: Vec<String> = vec!["run".into()];
        insert_pinned_slot(&mut o, &[], "x", None);
        assert_eq!(o, ["x", "run"]);
    }

    #[test]
    fn flashing_pulses_then_stays_lit() {
        assert!(attention_level(0.0) < 0.01);
        assert!((attention_level(FLASH_PERIOD / 2.0) - 1.0).abs() < 0.01);
        assert!(attention_pulsing(6.5 * FLASH_PERIOD));
        assert!(!attention_pulsing(7.0 * FLASH_PERIOD));
        assert_eq!(attention_level(60.0), 1.0);
    }

    #[test]
    fn win_t_moves_to_next_button() {
        let tasks = [3, 4, 7];
        assert_eq!(next_task_focus(&tasks, 3), Some(4));
        assert_eq!(next_task_focus(&tasks, 4), Some(7));
        assert_eq!(next_task_focus(&tasks, 7), Some(3));
        // Fokus auf Start (vor den Apps) → erste App.
        assert_eq!(next_task_focus(&tasks, 1), Some(3));
        assert_eq!(next_task_focus(&[], 1), None);
    }

    fn non_empty(r: &RECT) -> bool {
        r.right > r.left
    }

    fn overlap(a: &RECT, b: &RECT) -> bool {
        non_empty(a) && non_empty(b) && a.left < b.right && b.left < a.right
    }

    /// Breiten in physischen Pixeln (auch hochkant), gängige Skalierungen,
    /// alle Größen der Leiste, wenige bis sehr viele Apps und Tray-Icons:
    /// nichts überlappt, nichts ragt aus der Leiste, Buttons bleiben bedienbar breit.
    #[test]
    fn layout_fits_every_resolution() {
        let mut dropped = Vec::new();
        for width in [720, 768, 800, 1024, 1080, 1200, 1280, 1366, 1440, 1600, 1920, 2160, 2560, 3440, 3840] {
            for dpi in [96, 120, 144, 168, 192] {
                for size in BarSize::ALL {
                    let m = metrics(size);
                    for n_tasks in [0, 3, 8, 15, 25, 40] {
                        for n_tray in [0, 4, 12] {
                            for (primary, usage, align_left, hidden_tray) in [(true, true, false, true), (true, false, true, false), (true, true, true, false), (false, false, false, false), (false, false, true, false)] {
                                let clock_w = [clock_fallback_w(&m), 116 * m.font / 12, 44][n_tasks % 3];
                                let i = LayoutInput { width, vertical: false, length: px(dpi, m.bar_h), dpi, n_tasks, n_tray, hidden_tray, battery: true, kbd: (n_tasks + n_tray) % 3 != 0, primary, usage, align_left, size, desktop_corner: n_tray != 4, search: (n_tasks % 4) as u32, task_view: n_tray % 2 == 0, clock_w, dock: 0 };
                                let l = layout(&i);
                                let ctx = format!("w={width} dpi={dpi} size={size:?} tasks={n_tasks} tray={n_tray} primary={primary} usage={usage} left={align_left}");
                                let mut all: Vec<(&str, RECT)> = vec![("start", l.start), ("kbd", l.kbd), ("status", l.status), ("clock", l.clock), ("taskmgr", l.taskmgr)];
                                if l.show_usage {
                                    all.push(("usage", l.usage));
                                }
                                all.extend(l.tasks.iter().map(|r| ("task", *r)));
                                all.extend(l.tray.iter().map(|r| ("tray", *r)));
                                all.extend(l.chevron.iter().map(|r| ("chevron", *r)));
                                all.extend(l.more.iter().map(|r| ("more", *r)));
                                if l.tasks.len() < n_tasks {
                                    assert!(l.more.is_some(), "Apps ohne Platz und ohne …-Knopf: {ctx}");
                                }
                                for (name, r) in &all {
                                    if non_empty(r) {
                                        assert!(r.left >= 0 && r.right <= width && r.top >= 0 && r.bottom <= i.length, "{name} außerhalb: {ctx}");
                                    }
                                }
                                for a in 0..all.len() {
                                    for b in a + 1..all.len() {
                                        assert!(!overlap(&all[a].1, &all[b].1), "{} überlappt {}: {ctx}", all[a].0, all[b].0);
                                    }
                                }
                                for r in &l.tasks {
                                    assert!(r.right - r.left >= px(dpi, BTN_MIN_W), "Button zu schmal: {ctx}");
                                }
                                if !primary {
                                    assert!(l.tray.is_empty() && !l.show_usage && !non_empty(&l.taskmgr) && !non_empty(&l.kbd), "Zweitleiste mit Hauptleisten-Elementen: {ctx}");
                                }
                                if l.tasks.len() < n_tasks {
                                    dropped.push(ctx);
                                }
                            }
                        }
                    }
                }
            }
        }
        // Zur Einordnung: wo nicht alle Buttons Platz haben.
        let tight: Vec<&String> = dropped.iter().filter(|c| !c.contains("tasks=40") && !c.contains("tasks=25")).collect();
        println!("{} Fälle mit weggelassenen Buttons, davon {} mit höchstens 15 Apps:", dropped.len(), tight.len());
        for c in tight.iter().filter(|c| c.starts_with("w=1080 ") || c.starts_with("w=1366 ")) {
            println!("  {c}");
        }
    }

    #[test]
    fn setting_change_filter() {
        use SettingAction::*;
        assert_eq!(setting_action(0, Some("Environment")), Ignore);
        assert_eq!(setting_action(0, Some("Policy")), Ignore);
        assert_eq!(setting_action(0, Some(r"Software\Microsoft\Windows\CurrentVersion\Policies\System")), Ignore);
        assert_eq!(setting_action(0, Some(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced")), Taskbar);
        assert_eq!(setting_action(0, Some("TraySettings")), Taskbar);
        assert_eq!(setting_action(0, None), Taskbar);
        assert_eq!(setting_action(0, Some("intl")), Intl);
        assert_eq!(setting_action(0, Some("ImmersiveColorSet")), Look);
        assert_eq!(setting_action(SPI_SETWORKAREA, None), WorkArea);
        assert_eq!(setting_action(SPI_SETNONCLIENTMETRICS, Some("WindowMetrics")), Look);
    }

    #[test]
    fn autohide_polls_only_when_needed() {
        // Gleiten: Bildtakt.
        assert_eq!(autohide_interval(true, 0.5, false, false), FRAME_MS);
        // Ganz weg, kein Grund: kein Takt (Streifen/Ereignisse wecken).
        assert_eq!(autohide_interval(false, 0.0, false, false), 0);
        // Maus ruht auf der Leiste: WM_MOUSELEAVE weckt.
        assert_eq!(autohide_interval(false, 1.0, true, true), 0);
        // Popup/Blinken hält sie: langsam nachsehen.
        assert_eq!(autohide_interval(false, 1.0, true, false), HOLD_MS);
        // Verzögerung nach dem Verlassen läuft.
        assert_eq!(autohide_interval(false, 1.0, false, false), POLL_MS);
    }

    #[test]
    fn tux_pixels_are_premultiplied() {
        let c = rgb(200, 100, 50);
        assert_eq!(premultiplied(c, 1.0), [50, 100, 200, 255]);
        assert_eq!(premultiplied(c, 0.0), [0, 0, 0, 0]);
        // Halbe Deckung: Farbe halb, AlphaBlend mischt dann wie mix(unter, c, 0.5).
        assert_eq!(premultiplied(c, 0.5), [25, 50, 100, 128]);
        // Deckung aus 2 × 2 Maskenpixeln (grüner Kanal).
        let mask = [0, 255, 0, 0, 0, 0, 0, 0, 0, 255, 0, 0, 0, 255, 0, 0];
        assert_eq!(tux_coverage(&mask, 2, 2, 0, 0), 0.75);
    }

    #[test]
    fn glow_pulses_as_long_as_the_buttons() {
        assert_eq!(FLASH_PULSES * FLASH_PERIOD, crate::glow::ATTENTION_PULSE_S);
    }

    /// Eingabesprache sitzt wie bei Windows zwischen Infobereich und Status
    /// (senkrecht: über dem Status), auf Zweitleisten nie – in jeder Größe.
    #[test]
    fn input_language_next_to_status() {
        for size in BarSize::ALL {
            let m = metrics(size);
            for dpi in [96, 144] {
                let l = layout(&kbd_input(dpi, size));
                assert_eq!(l.kbd.right - l.kbd.left, px(dpi, m.kbd_w));
                assert!(l.kbd.right <= l.status.left && l.tray.last().unwrap().right <= l.kbd.left);
                assert_eq!((l.kbd.top, l.kbd.bottom), (l.status.top, l.status.bottom));
                let off = layout(&LayoutInput { kbd: false, ..kbd_input(dpi, size) });
                assert!(!non_empty(&off.kbd));
                assert!(off.tray.last().unwrap().right > l.tray.last().unwrap().right, "ohne Eingabesprache rückt der Infobereich nach");
                let sec = layout(&LayoutInput { primary: false, ..kbd_input(dpi, size) });
                assert!(!non_empty(&sec.kbd));
                let v = layout(&LayoutInput { width: px(dpi, m.bar_w_v), vertical: true, length: 1080, ..kbd_input(dpi, size) });
                assert!(v.kbd.bottom <= v.status.top && v.kbd.bottom > v.kbd.top);
                assert!(v.tray.iter().all(|r| r.bottom <= v.kbd.top));
            }
        }
    }

    /// Breite Uhr (12-Stunden-Format, Wochentag): bekommt ihren Platz, auch bei
    /// vielen Apps ("…"-Knopf); nur wenn gar nichts mehr geht, das Standardmaß.
    #[test]
    fn wide_clock_gets_its_width() {
        for size in BarSize::ALL {
            let wide = 116 * metrics(size).font / 12;
            for dpi in [96, 144] {
                for n_tasks in [6, 40] {
                    let l = layout(&LayoutInput { clock_w: wide, n_tasks, ..kbd_input(dpi, size) });
                    assert_eq!(l.clock.right - l.clock.left, px(dpi, wide), "dpi={dpi} tasks={n_tasks} {size:?}");
                    assert!(l.status.right <= l.clock.left);
                }
            }
            let tight = layout(&LayoutInput { width: 720, clock_w: wide, n_tasks: 3, usage: true, n_tray: 0, ..kbd_input(192, size) });
            // Standardmaß der Größe; große Leisten weichen dort ganz auf "Normal" aus.
            let w = tight.clock.right - tight.clock.left;
            assert!(w == px(192, clock_fallback_w(&metrics(size))) || w == px(192, CLOCK_W), "{size:?}: {w}");
            // Schmale Uhr ("nur Uhrzeit") bleibt schmal, auch wenn es eng wird.
            let narrow = layout(&LayoutInput { width: 720, clock_w: 40, n_tasks: 3, usage: true, n_tray: 0, ..kbd_input(192, size) });
            assert_eq!(narrow.clock.right - narrow.clock.left, px(192, 40));
        }
    }

    /// Abstände an der Uhr: zum Status derselbe wie zwischen den anderen
    /// Elementen, zur Desktop-Ecke knapp; ohne Ecke rückt die Uhr an den Rand.
    #[test]
    fn clock_spacing_is_tight() {
        for size in BarSize::ALL {
            for dpi in [96, 120, 144, 192] {
                for corner in [true, false] {
                    let l = layout(&LayoutInput { desktop_corner: corner, width: 3840, ..kbd_input(dpi, size) });
                    let ctx = format!("{size:?} dpi={dpi} corner={corner}");
                    assert_eq!(l.desktop.right - l.desktop.left, if corner { px(dpi, DESKTOP_W) } else { 0 }, "{ctx}");
                    assert_eq!(l.desktop.left - l.clock.right, px(dpi, CLOCK_EDGE_GAP), "{ctx}");
                    let gap = l.clock.left - l.status.right;
                    assert_eq!(gap, l.status.left - l.kbd.right, "{ctx}");
                    assert_eq!(gap, l.kbd.left - l.tray.last().unwrap().right, "{ctx}");
                    // Senkrecht: gleiche Regel nach unten.
                    let v = layout(&LayoutInput { desktop_corner: corner, width: px(dpi, metrics(size).bar_w_v), vertical: true, length: 1080, ..kbd_input(dpi, size) });
                    assert_eq!(v.desktop.top - v.clock.bottom, px(dpi, CLOCK_EDGE_GAP), "{ctx}");
                    assert_eq!(v.desktop.bottom, 1080);
                }
            }
        }
    }

    /// Größen: "Klein" ist Windows' kleinere Schaltflächen, "Normal" die
    /// Standardleiste, darüber wächst alles mit; Text und Symbole passen.
    #[test]
    fn size_metrics_scale_and_fit() {
        let s = metrics(BarSize::Small);
        assert_eq!((s.bar_h, s.btn_w, s.btn_h, s.icon), (40, 36, 32, 20));
        let n = metrics(BarSize::Normal);
        assert_eq!((n.bar_h, n.btn_w, n.btn_h, n.icon, n.font), (BAR_H, BTN_W, BTN_H, ICON, 12));
        assert_eq!(metrics(BarSize::Auto).bar_h, BAR_H);
        for pair in BarSize::ALL.windows(2) {
            let (a, b) = (metrics(pair[0]), metrics(pair[1]));
            let grows = [(a.bar_h, b.bar_h), (a.bar_w_v, b.bar_w_v), (a.btn_w, b.btn_w), (a.btn_h, b.btn_h), (a.icon, b.icon), (a.font, b.font), (a.icon_font, b.icon_font), (a.tray_w, b.tray_w), (a.tray_icon, b.tray_icon), (a.kbd_w, b.kbd_w), (a.clock_h_v, b.clock_h_v)];
            assert!(grows.iter().all(|(x, y)| x <= y) && a.bar_h < b.bar_h, "{:?} → {:?}", pair[0], pair[1]);
        }
        for size in BarSize::ALL {
            let m = metrics(size);
            // Zwei Textzeilen (Zeilenhöhe etwa 4/3 der Schrift) im Button und in der senkrechten Uhr.
            assert!(2 * m.font * 4 / 3 <= m.btn_h && 2 * m.font * 4 / 3 <= m.clock_h_v, "{size:?}");
            assert!(m.btn_h < m.bar_h && m.icon + 8 <= m.btn_w && m.tray_icon + 8 <= m.tray_w && m.icon_font <= m.glyph_w, "{size:?}");
            assert!(m.btn_w >= BTN_MIN_W && m.bar_w_v >= m.btn_w + 8, "{size:?}");
        }
    }

    /// Schriftwahl: nur installierte Schriften, sonst Segoe UI Variable bzw. Segoe UI.
    #[test]
    fn system_dock_pad_moves_clock_in_and_keeps_pill_symmetric() {
        for dpi in [96u32, 120, 144] {
            let len = 58u8;
            let l0 = layout(&LayoutInput { dock: 0, ..kbd_input(dpi, BarSize::Normal) });
            let l = layout(&LayoutInput { dock: len, ..kbd_input(dpi, BarSize::Normal) });
            assert_eq!(l0.clock.right - l.clock.right, px(dpi, len as i32), "Uhr rückt um das Polster nach innen (dpi={dpi})");
            let c = system_cluster(&l).expect("Systemgruppe");
            let docks = dock_rects(&l, dpi, 1920, l.desktop.bottom, false, len);
            assert_eq!(docks.len(), 2);
            let pill = docks[1];
            assert_eq!(pill.right, l.clock.right + px(dpi, len as i32));
            assert_eq!(pill.left, c.left - px(dpi, len as i32));
            assert!(pill.right <= 1920 - px(dpi, 4), "Pille endet vor der Kante: {}", pill.right);
            assert!(c.left >= pill.left && c.right <= pill.right);
            // Senkrechte Leiste: Uhr rückt um das Polster nach oben.
            let v0 = layout(&LayoutInput { width: px(dpi, 48), vertical: true, length: 1080, dock: 0, ..kbd_input(dpi, BarSize::Normal) });
            let v = layout(&LayoutInput { width: px(dpi, 48), vertical: true, length: 1080, dock: len, ..kbd_input(dpi, BarSize::Normal) });
            assert_eq!(v0.clock.bottom - v.clock.bottom, px(dpi, len as i32));
            let vd = dock_rects(&v, dpi, px(dpi, 48), 1080, true, len);
            let vpill = vd[1];
            assert_eq!(vpill.bottom, v.clock.bottom + px(dpi, len as i32));
            assert!(vpill.bottom <= 1080 - px(dpi, 4), "Pille endet vor der Unterkante: {}", vpill.bottom);
        }
    }

    #[test]
    fn fonts_fall_back_when_missing() {
        use crate::settings::BarFont;
        assert!(font_installed("Segoe UI"));
        assert!(!font_installed("Lightbar Gibt Es Nicht"));
        assert_eq!(text_face(BarFont::Segoe), "Segoe UI");
        // Jede Wahl ergibt eine installierte Schrift (oder Segoe UI als letzte Rückfallebene).
        for f in BarFont::ALL {
            let face = text_face(f);
            assert!(font_installed(face) || face == "Segoe UI", "{f:?} → {face}");
        }
    }

    fn kbd_input(dpi: u32, size: BarSize) -> LayoutInput {
        let length = px(dpi, metrics(size).bar_h);
        LayoutInput { width: 1920, vertical: false, length, dpi, n_tasks: 6, n_tray: 4, hidden_tray: true, battery: true, kbd: true, primary: true, usage: false, align_left: false, size, desktop_corner: true, search: 1, task_view: true, clock_w: clock_fallback_w(&metrics(size)), dock: 0 }
    }
}

#[cfg(test)]
mod vertical_tests {
    use super::*;

    /// Ziehen in einer senkrechten Leiste: der Einfügeplatz richtet sich nach y,
    /// der gezogene Button wandert nur in y, waagerecht bleibt alles wie gehabt.
    #[test]
    fn drag_reorders_along_bar() {
        let dpi = 96;
        let i = LayoutInput { width: px(dpi, BAR_W_V), vertical: true, length: 1080, dpi, n_tasks: 4, n_tray: 0, hidden_tray: false, battery: true, kbd: false, primary: false, usage: false, align_left: true, size: BarSize::Normal, desktop_corner: true, search: 0, task_view: false, clock_w: CLOCK_W, dock: 0 };
        let l = layout(&i);
        assert_eq!(l.tasks.len(), 4);
        let t = &l.tasks;
        // Die Buttons stehen untereinander, alle in derselben Spalte.
        assert!(t.windows(2).all(|p| p[0].bottom <= p[1].top && p[0].left == p[1].left));
        // Ersten Button bis unter die Mitte des dritten ziehen: Platz 2.
        assert_eq!(drop_index(t, true, 0, mid(true, &t[2]) + 1), 2);
        // Ganz nach oben: Platz 0; ganz nach unten: letzter Platz.
        assert_eq!(drop_index(t, true, 3, t[0].top - 50), 0);
        assert_eq!(drop_index(t, true, 0, t[3].bottom + 50), 3);
        // Mit der x-Koordinate (alle Mitten gleich) gäbe es kein sinnvolles Ziel:
        // along() muss senkrecht y liefern.
        assert_eq!(along(true, 10, 500), 500);
        assert_eq!(along(false, 10, 500), 10);
        // Gezogener Button: in y am Zeiger zentriert, Spalte unverändert.
        let pos = 700;
        let r = shifted(true, &t[0], pos - mid(true, &t[0]));
        assert_eq!((r.left, r.right), (t[0].left, t[0].right));
        assert_eq!(mid(true, &r), pos);
        assert_eq!(r.bottom - r.top, t[0].bottom - t[0].top);
        // Waagerecht: Verschiebung nur in x.
        let r = shifted(false, &t[0], 30);
        assert_eq!((r.top, r.bottom, r.left), (t[0].top, t[0].bottom, t[0].left + 30));
        assert_eq!(lead(true, &t[1]), t[1].top);
        assert_eq!(lead(false, &t[1]), t[1].left);
    }

    /// Die Trennlinie liegt an der Kante, die zum Bildschirm zeigt.
    #[test]
    fn border_on_inner_edge() {
        use crate::display::Edge;
        let (w, h) = (72, 1080);
        let r = inner_edge(Edge::Left, w, h, 1);
        assert_eq!((r.left, r.top, r.right, r.bottom), (71, 0, 72, 1080));
        let r = inner_edge(Edge::Right, w, h, 1);
        assert_eq!((r.left, r.top, r.right, r.bottom), (0, 0, 1, 1080));
        let (w, h) = (1920, 48);
        let r = inner_edge(Edge::Bottom, w, h, 1);
        assert_eq!((r.left, r.top, r.right, r.bottom), (0, 0, 1920, 1));
        let r = inner_edge(Edge::Top, w, h, 1);
        assert_eq!((r.left, r.top, r.right, r.bottom), (0, 47, 1920, 48));
    }

    fn overlap(a: &RECT, b: &RECT) -> bool {
        a.right > a.left && b.right > b.left && a.bottom > a.top && b.bottom > b.top && a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
    }

    /// Senkrechte Leiste (links/rechts) bei vielen Bildschirmhöhen und
    /// Skalierungen: nichts überlappt, alles bleibt in der Leiste, Apps ohne
    /// Platz landen hinter dem "…"-Knopf.
    #[test]
    fn vertical_layout_fits() {
        for pills in [false, true] {
        for length in [600, 768, 900, 1080, 1200, 1440, 1600, 1920, 2160] {
            for dpi in [96, 120, 144, 192] {
                for size in BarSize::ALL {
                    let width = px(dpi, metrics(size).bar_w_v);
                    for n_tasks in [0, 5, 12, 25, 40] {
                        for n_tray in [0, 3, 10] {
                            for (primary, align_left, hidden_tray) in [(true, false, true), (true, true, false), (false, false, false)] {
                                let i = LayoutInput { width, vertical: true, length, dpi, n_tasks, n_tray, hidden_tray, battery: true, kbd: (n_tasks + n_tray) % 3 != 0, primary, usage: true, align_left, size, desktop_corner: n_tray != 3, search: (n_tasks % 4) as u32, task_view: n_tray % 2 == 0, clock_w: if n_tasks % 2 == 0 { CLOCK_W } else { 116 }, dock: 0 };
                                let l = layout_styled(&i, pills);
                                let ctx = format!("len={length} dpi={dpi} size={size:?} tasks={n_tasks} tray={n_tray} primary={primary} top={align_left} pills={pills}");
                                let mut all: Vec<(&str, RECT)> = vec![("start", l.start), ("kbd", l.kbd), ("status", l.status), ("clock", l.clock), ("taskmgr", l.taskmgr), ("desktop", l.desktop)];
                                all.extend(l.tasks.iter().map(|r| ("task", *r)));
                                all.extend(l.tray.iter().map(|r| ("tray", *r)));
                                all.extend(l.chevron.iter().map(|r| ("chevron", *r)));
                                all.extend(l.more.iter().map(|r| ("more", *r)));
                                assert!(!l.show_usage, "Usage in senkrechter Leiste: {ctx}");
                                for (name, r) in &all {
                                    if r.right > r.left && r.bottom > r.top {
                                        assert!(r.left >= 0 && r.right <= width && r.top >= 0 && r.bottom <= length, "{name} außerhalb: {ctx}");
                                    }
                                }
                                for a in 0..all.len() {
                                    for b in a + 1..all.len() {
                                        assert!(!overlap(&all[a].1, &all[b].1), "{} überlappt {}: {ctx}", all[a].0, all[b].0);
                                    }
                                }
                                if l.tasks.len() < n_tasks {
                                    assert!(l.more.is_some(), "Apps ohne Platz und ohne …-Knopf: {ctx}");
                                }
                                if !primary {
                                    assert!(l.tray.is_empty() && l.chevron.is_none(), "Zweitleiste mit Tray: {ctx}");
                                }
                            }
                        }
                    }
                }
            }
        }
        }
    }
}

#[cfg(test)]
mod autohide_tests {
    use super::*;
    use crate::display::Edge;

    /// Ausgeblendet bleibt an jeder Kante genau der Streifen auf dem Monitor,
    /// und der sichtbare Teil des Fensters liegt genau dort.
    #[test]
    fn strip_stays_on_screen() {
        let m = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };
        for edge in [Edge::Left, Edge::Top, Edge::Right, Edge::Bottom] {
            let t = 48;
            let full = edge_rect(m, edge, t);
            assert!(same_rect(&slid_rect(full, edge, t), &full));
            let vis = slide_thickness(t, 0.0);
            assert_eq!(vis, STRIP);
            let r = slid_rect(full, edge, vis);
            let (w, h) = (full.right - full.left, full.bottom - full.top);
            let p = visible_part(edge, w, h, vis);
            let on_screen = RECT { left: r.left + p.left, top: r.top + p.top, right: r.left + p.right, bottom: r.top + p.bottom };
            let mut cut: RECT = unsafe { zeroed() };
            unsafe { IntersectRect(&mut cut, &r, &m) };
            assert!(same_rect(&on_screen, &cut), "{edge:?}");
            assert_eq!(if edge.vertical() { cut.right - cut.left } else { cut.bottom - cut.top }, STRIP);
        }
    }

    #[test]
    fn slide_is_monotonic() {
        let mut last = 0;
        for i in 0..=20 {
            let v = slide_thickness(48, i as f32 / 20.0);
            assert!(v >= last);
            last = v;
        }
        assert_eq!(last, 48);
    }
}

// ------------------------------------------------- AppBar-Weiterleitung

#[cfg(test)]
mod appbar_tests {
    use super::*;

    #[test]
    fn taskbar_pos_reports_our_bar() {
        let mut abd: AppBarData32 = unsafe { zeroed() };
        abd.cb_size = size_of::<AppBarData32>() as u32;
        abd.hwnd = 0x1234;
        let rc = RECT { left: 0, top: 1032, right: 1920, bottom: 1080 };
        fill_taskbar_pos(&mut abd, rc, ABE_BOTTOM);
        assert!(same_rect(&abd.rc, &rc));
        assert_eq!(abd.edge, ABE_BOTTOM);
        // Übrige Felder bleiben, wie der Aufrufer sie geschickt hat.
        assert_eq!(abd.hwnd, 0x1234);
    }
}

#[cfg(test)]
mod render {
    use super::*;
    use crate::clockfmt::{self, Spec};
    use crate::settings::{BarFont, ClockDisplay};

    /// Rechter Teil der Leiste (Infobereich, Eingabesprache, Status, Uhr,
    /// Desktop-Ecke) in allen Größen und Uhr-Varianten nach `LIGHTBAR_SHOT`
    /// (BMP), zum Prüfen der Abstände; gibt die Abstände an der Uhr aus.
    /// Nur von Hand: `LIGHTBAR_SHOT=bar.bmp cargo test render_bar -- --ignored --nocapture`
    /// (`LIGHTBAR_DPI=144` für andere Skalierungen).
    #[test]
    #[ignore]
    fn render_bar() {
        let Ok(path) = std::env::var("LIGHTBAR_SHOT") else { return };
        let dpi: u32 = std::env::var("LIGHTBAR_DPI").ok().and_then(|d| d.parse().ok()).unwrap_or(96);
        let mut st: SYSTEMTIME = unsafe { zeroed() };
        (st.wYear, st.wMonth, st.wDay, st.wDayOfWeek, st.wHour, st.wMinute, st.wSecond) = (2026, 10, 22, 4, 14, 5, 9);
        let spec = |d, custom: &str| clockfmt::spec(d, custom, false, false);
        // (Größe, Anzeige, Schrift, fett, Desktop-Ecke)
        let mut rows: Vec<(BarSize, Spec, BarFont, bool, bool)> = BarSize::ALL.iter().map(|&s| (s, spec(ClockDisplay::DateTime, ""), BarFont::SegoeVariable, false, true)).collect();
        rows.push((BarSize::Normal, spec(ClockDisplay::TimeOnly, ""), BarFont::SegoeVariable, false, true));
        rows.push((BarSize::Normal, spec(ClockDisplay::WeekdayDate, ""), BarFont::SegoeVariable, false, true));
        rows.push((BarSize::Normal, spec(ClockDisplay::ShortDate, ""), BarFont::SegoeVariable, true, false));
        rows.push((BarSize::Normal, spec(ClockDisplay::DateTime, "HH:mm|ddd dd.MM."), BarFont::Bahnschrift, false, true));
        rows.push((BarSize::Large, spec(ClockDisplay::DateTime, ""), BarFont::CascadiaMono, true, true));
        let w = px(dpi, 560);
        let h: i32 = rows.iter().map(|r| px(dpi, metrics(r.0).bar_h) + px(dpi, 6)).sum();
        unsafe {
            let screen = GetDC(null_mut());
            let dc = CreateCompatibleDC(screen);
            let bmp = CreateCompatibleBitmap(screen, w, h);
            let old = SelectObject(dc, bmp);
            fill(dc, &RECT { left: 0, top: 0, right: w, bottom: h }, rgb(90, 90, 90));
            let mut y = 0;
            for (size, spec, font, bold, corner) in rows {
                let m = metrics(size);
                let face = text_face(font);
                let fonts = BarFonts {
                    text: font_face(dpi, m.font, FW_NORMAL, face),
                    time: font_face(dpi, m.font, if bold { FW_BOLD } else { FW_NORMAL }, face),
                    icons: icon_font(dpi, m.icon_font),
                    small: font_face(dpi, m.font - 2, FW_NORMAL, face),
                };
                let text_w = clockfmt::width(&spec, &clockfmt::Font { face, size: m.font, bold }, dpi);
                let i = LayoutInput { width: w, vertical: false, length: px(dpi, m.bar_h), dpi, n_tasks: 2, n_tray: 3, hidden_tray: true, battery: true, kbd: true, primary: true, usage: false, align_left: true, size, desktop_corner: corner, search: 0, task_view: false, clock_w: text_w + 2 * CLOCK_PAD, dock: 0 };
                let l = layout(&i);
                // Leiste in einen eigenen Puffer zeichnen, dann an ihre Stelle kopieren.
                let bh = i.length;
                let bar = CreateCompatibleBitmap(screen, w, bh);
                let bdc = CreateCompatibleDC(screen);
                let prev = SelectObject(bdc, bar);
                fill(bdc, &RECT { left: 0, top: 0, right: w, bottom: bh }, pal().bg);
                fill(bdc, &RECT { left: 0, top: 0, right: w, bottom: px(dpi, 1).max(1) }, pal().border);
                let radius = px(dpi, 6);
                for r in [l.start].iter().chain(l.tasks.iter()) {
                    round(bdc, r, pal().active, radius);
                }
                let ts = px(dpi, m.tray_icon);
                for r in &l.tray {
                    let (cx, cy) = ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
                    round(bdc, &RECT { left: cx - ts / 2, top: cy - ts / 2, right: cx + ts / 2, bottom: cy + ts / 2 }, rgb(120, 160, 220), px(dpi, 3));
                }
                if let Some(r) = l.chevron {
                    text(bdc, "\u{E70E}", &r, fonts.icons, pal().text, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                }
                text(bdc, "DEU", &l.kbd, fonts.text, pal().text, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                let n = 3;
                let avail = l.status.right - l.status.left;
                let gw = px(dpi, m.glyph_w).min(avail / n);
                let mut gx = l.status.left + (avail - n * gw) / 2;
                for g in ["\u{E701}", "\u{E767}", "\u{E83F}"] {
                    text(bdc, g, &RECT { left: gx, right: gx + gw, ..l.status }, fonts.icons, pal().text, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                    gx += gw;
                }
                draw_clock_at(bdc, &l.clock, dpi, &fonts, 1.0, &spec, false, &st);
                if corner {
                    let line = RECT { left: l.desktop.left + px(dpi, 3), top: l.desktop.top + px(dpi, 12), right: l.desktop.left + px(dpi, 4), bottom: l.desktop.bottom - px(dpi, 12) };
                    fill(bdc, &line, pal().dim);
                }
                BitBlt(dc, 0, y, w, bh, bdc, 0, 0, SRCCOPY);
                SelectObject(bdc, prev);
                DeleteObject(bar);
                DeleteDC(bdc);
                // Abstände: sichtbarer Text der Uhr gegenüber Status-Symbol und Rand.
                let mdc = CreateCompatibleDC(screen);
                let lines = [Some(clockfmt::line(&st, &spec.time, false)), spec.date.as_ref().map(|d| clockfmt::line(&st, d, false))];
                let shown = lines.iter().zip([fonts.time, fonts.text]).filter_map(|(s, f)| s.as_ref().map(|s| text_width(mdc, s, f))).max().unwrap_or(0);
                DeleteDC(mdc);
                let text_l = l.clock.right - px(dpi, CLOCK_PAD) - shown;
                let text_r = l.clock.right - px(dpi, CLOCK_PAD);
                let glyph_r = gx - (gw - px(dpi, m.icon_font)) / 2;
                println!(
                    "{size:?} {face} bold={bold} corner={corner} {}: Uhr {} px (Text breitester {} / jetzt {}) | Status-Symbol bis Text {} | Text bis Desktop-Ecke {} | Text bis Rand {} | Status-Uhr {} = Eingabesprache-Status {}",
                    if spec.date.is_some() { "2 Zeilen" } else { "1 Zeile" },
                    l.clock.right - l.clock.left,
                    px(dpi, text_w),
                    shown,
                    text_l - glyph_r,
                    l.desktop.left - text_r,
                    w - text_r,
                    l.clock.left - l.status.right,
                    l.status.left - l.kbd.right
                );
                for f in [fonts.text, fonts.time, fonts.icons, fonts.small] {
                    DeleteObject(f);
                }
                y += bh + px(dpi, 6);
            }
            // 24-bit-BMP schreiben (wie in start.rs).
            let row = ((w * 3 + 3) & !3) as usize;
            let mut bi: BITMAPINFO = zeroed();
            bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            bi.bmiHeader.biWidth = w;
            bi.bmiHeader.biHeight = h;
            bi.bmiHeader.biPlanes = 1;
            bi.bmiHeader.biBitCount = 24;
            let mut pixels = vec![0u8; row * h as usize];
            SelectObject(dc, old);
            GetDIBits(dc, bmp, 0, h as u32, pixels.as_mut_ptr() as _, &mut bi, DIB_RGB_COLORS);
            let mut out = Vec::new();
            out.extend_from_slice(b"BM");
            out.extend_from_slice(&((54 + pixels.len()) as u32).to_le_bytes());
            out.extend_from_slice(&[0; 4]);
            out.extend_from_slice(&54u32.to_le_bytes());
            out.extend_from_slice(&40u32.to_le_bytes());
            out.extend_from_slice(&w.to_le_bytes());
            out.extend_from_slice(&h.to_le_bytes());
            out.extend_from_slice(&1u16.to_le_bytes());
            out.extend_from_slice(&24u16.to_le_bytes());
            out.extend_from_slice(&[0; 24]);
            out.extend_from_slice(&pixels);
            std::fs::write(path, out).unwrap();
            DeleteObject(bmp);
            DeleteDC(dc);
            ReleaseDC(null_mut(), screen);
        }
    }
}
