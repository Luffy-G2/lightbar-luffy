//! Aus `bar.rs` ausgelagert: Fensterprozedur `wndproc` und `create` der Leiste.

use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::{ size_of };
use std::ptr::{null, null_mut};
use std::sync::atomic::{ AtomicU64, Ordering };
use std::time::Instant;


use crate::menus::{self};
use crate::status::{ self };
use crate::tray::{self, Click};
use crate::glass;
use super::*;

pub(super) unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let (shell_msg, created_msg) = with(|s| (s.shell_msg, s.created_msg)).unwrap_or((0, 0));
    if created_msg != 0 && msg == created_msg {
        // Explorer wurde neu gestartet und hat AppBars vergessen: neu anmelden.
        // (Kein eigenes announce() hier – wir empfangen auch unseren Broadcast.)
        let mut abd = appbar_data(hwnd);
        SHAppBarMessage(ABM_NEW, &mut abd);
        set_pos(hwnd);
        // Unsere eigene Rundmeldung (Tray-Neuanmeldung nach dem Ausblenden oder
        // beim Wiederherstellen): keine erneute Übernahme – sonst Schleife
        // takeover → rehide → announce → takeover, bzw. beim Beenden würde
        // Explorers Leiste gleich wieder versteckt.
        if crate::shell::own_announce_recent() {
            return 0;
        }
        // Nach dem Login kann Explorer später fertig sein als wir: dann seine
        // Leiste jetzt (erneut) ausblenden und auf Auto-Ausblenden stellen.
        crate::shell::takeover();
        schedule_rehide();
        return 0;
    }
    if shell_msg != 0 && msg == shell_msg {
        prof(0);
        // HSHELL_FLASH (0x8006): Fenster will Aufmerksamkeit; Aktivierung beendet das.
        let target = lp as HWND;
        match wp as u32 {
            // "Blinken von Apps" in Windows abgeschaltet: nicht pulsieren.
            0x8006 if crate::display::flashing() => {
                // Wiederholte Meldungen desselben Blinkens zählen nicht neu.
                with(|s| if !s.attention.iter().any(|(w, _)| *w == target) { s.attention.push((target, Instant::now())) });
                // Ausgeblendete Leiste zeigt sich (wie bei Windows).
                autohide_wake();
                // Leuchtrand pulsiert gleich mit (nicht erst beim nächsten Hover).
                sync_glow(hwnd);
            }
            // 0x8004 = HSHELL_RUDEAPPACTIVATED (fehlt in windows-sys).
            // HSHELL_REDRAW ohne 0x8000: Die App blinkt nicht mehr (FlashWindowEx
            // mit FLASHW_STOP) – wie Windows die Hervorhebung beenden.
            HSHELL_WINDOWACTIVATED | 0x8004 | HSHELL_REDRAW => {
                let had = with(|s| {
                    let n = s.attention.len();
                    s.attention.retain(|(w, _)| *w != target);
                    n != s.attention.len()
                })
                .unwrap_or(false);
                if had {
                    sync_glow(hwnd);
                    kick(hwnd);
                }
            }
            _ => {}
        }
        // Nur so viel tun wie nötig: REDRAW kommt bei jeder Titeländerung (Browser,
        // Chats, Fortschrittsanzeigen) mehrmals pro Sekunde und ändert die Leiste nicht.
        if profiling() {
            let mut cls = [0u16; 64];
            let n = GetClassNameW(target, cls.as_mut_ptr(), 64).max(0) as usize;
            let exe = exe_of(target).unwrap_or_default();
            let exe = exe.rsplit('\\').next().unwrap_or("").to_string();
            PROF_DETAIL.with(|d| *d.borrow_mut().entry(format!("{}:{}:{}", wp & 0x7fff, String::from_utf16_lossy(&cls[..n]), exe)).or_insert(0) += 1);
        }
        match (wp & 0x7fff) as u32 {
            // Nur Fenster, die auf die Leiste gehören – Hintergrundprozesse erzeugen
            // ständig unsichtbare Fenster (z. B. Konsolen), die uns nichts angehen.
            HSHELL_WINDOWCREATED if is_task_window(target) => refresh(hwnd, None),
            HSHELL_WINDOWDESTROYED if is_known(target) => refresh(hwnd, None),
            HSHELL_WINDOWREPLACED => refresh(hwnd, Some(target)),
            HSHELL_WINDOWACTIVATED => {
                // Aktiv-Strich wandert, Vollbild sofort erkennen.
                update_fullscreen(hwnd);
                sync_glow(hwnd);
                kick(hwnd);
            }
            // Unbekanntes Fenster, das inzwischen auf die Leiste gehört (spät
            // sichtbar/freigegeben): gebündelt neu einlesen.
            HSHELL_REDRAW if !is_known(target) && is_task_window(target) => {
                SetTimer(hwnd, TIMER_REFRESH, 150, None);
            }
            HSHELL_REDRAW if wp & 0x8000 != 0 => kick(hwnd), // Blinken (Aufmerksamkeit)
            _ => {}
        }
        return 0;
    }
    match msg {
        WM_COPYDATA => {
            prof(7);
            if let Some((r, change)) = tray::handle_copydata(lp) {
                // Explorer bekommt eine Kopie (Sprechblasen → Benachrichtigungen);
                // die App erhält aber unsere Antwort `r`.
                tray::forward_to_explorer(hwnd, wp, lp);
                match change {
                    // Nur Tooltip oder Icons im Überlauf (der zeichnet sich selbst).
                    tray::TrayChange::None => {}
                    // Nur Bilder: Infobereich samt Pfeil.
                    tray::TrayChange::Icons => {
                        if let Some((l, _)) = current_layout(self::hwnd()) {
                            for r in l.tray.iter().chain(l.chevron.iter()) {
                                InvalidateRect(self::hwnd(), r, 0);
                            }
                        }
                    }
                    // Mehr oder weniger Icons: Aufteilung der Hauptleiste ändert sich.
                    tray::TrayChange::Layout => {
                        InvalidateRect(self::hwnd(), null(), 0);
                    }
                }
                return r;
            }
            // AppBar & Co. gehören weiter Explorer.
            let ex = tray::explorer_tray(hwnd);
            if ex.is_null() {
                return 0;
            }
            if let Some(r) = forward_appbar(ex, wp, lp) {
                return r;
            }
            // Auf dem UI-Thread: kurz warten (hängender Explorer bremst sonst die Leiste),
            // und nicht auf einen Explorer, der sich gerade beendet.
            let mut result: usize = 0;
            SendMessageTimeoutW(ex, WM_COPYDATA, wp, lp, SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT, 500, &mut result);
            result as LRESULT
        }
        WM_PAINT => {
            prof(4);
            paint(hwnd);
            // Zweitleisten zeigen Start, Apps und Uhr: nur mitzeichnen, wenn sich
            // davon etwas geändert hat – nicht bei Hover, CPU-Balken, Tray,
            // Status oder Eingabesprache der Hauptleiste.
            if hwnd == self::hwnd() {
                let now = (secondary_signature(), clock_key());
                let seen = SECONDARY_SEEN.with(|s| s.replace(now));
                if now != seen {
                    for h in secondaries() {
                        if now.0 != seen.0 {
                            InvalidateRect(h, null(), 0);
                        } else if let Some((l, _)) = current_layout(h) {
                            InvalidateRect(h, &l.clock, 0);
                        }
                    }
                }
            }
            0
        }
        WM_ERASEBKGND => 1,
        // Klicks dürfen den Fokus nicht klauen, sonst funktioniert Minimieren per Klick nicht.
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        // Dateien über einer App verweilt: deren Fenster holen.
        WM_TIMER if dragdrop::on_timer(hwnd, wp) => 0,
        WM_TIMER if wp == TIMER_ANIM => {
            let (moving, pulsing) = step_anim(hwnd);
            let was_pulsing = PULSING.with(|p| p.replace(!pulsing.is_empty()));
            if !moving && pulsing.is_empty() {
                KillTimer(hwnd, TIMER_ANIM);
            }
            // Bewegt sich etwas anderes (Hover, Gleiten, Feder) oder endet die
            // Animation: ganze Leiste; sonst nur die pulsierenden Buttons.
            if moving || pulsing.is_empty() {
                InvalidateRect(hwnd, null(), 0);
            }
            // Pulsieren zeigen alle Leisten. Nach dem letzten Puls einmal alle
            // ganz, damit überall der ruhige Endzustand steht.
            for b in all_bars() {
                if b.is_null() || (b == hwnd && (moving || pulsing.is_empty())) {
                    continue;
                }
                if was_pulsing && pulsing.is_empty() {
                    InvalidateRect(b, null(), 0);
                } else if let Some((l, _)) = (!pulsing.is_empty()).then(|| current_layout(b)).flatten() {
                    for r in pulsing.iter().filter_map(|&i| l.tasks.get(i)) {
                        InvalidateRect(b, r, 0);
                    }
                }
            }
            0
        }
        WM_TIMER if wp == TIMER_TIP => {
            KillTimer(hwnd, TIMER_TIP);
            show_tip(hwnd);
            0
        }
        WM_BAR_WINX => {
            menus::winx(hwnd);
            0
        }
        WM_BAR_QUICK => {
            crate::quick::toggle();
            0
        }
        WM_BAR_USAGE => {
            crate::glow::usage_changed();
            InvalidateRect(hwnd, null(), 0);
            0
        }
        // Screenreader fragen nach unserem UI-Automation-Provider.
        WM_GETOBJECT if hwnd == self::hwnd() && lp as i32 == windows::Win32::UI::Accessibility::UiaRootObjectId => {
            use windows::Win32::Foundation as wf;
            let root = crate::uia::root(hwnd as isize);
            windows::Win32::UI::Accessibility::UiaReturnRawElementProvider(wf::HWND(hwnd as _), wf::WPARAM(wp), wf::LPARAM(lp), &root).0
        }
        WM_BAR_INVOKE => {
            click_element(hwnd, wp, WM_LBUTTONUP);
            0
        }
        WM_BAR_FOCUS => {
            autohide_wake();
            // Win+T: auf die erste App, sonst auf Start. Liegt der Fokus schon
            // in der Leiste, weiter zur nächsten App (wie Windows).
            let els = ui_elements();
            let tasks: Vec<usize> = els.iter().enumerate().filter(|(_, e)| matches!(e.hit, Hit::Task(_))).map(|(i, _)| i).collect();
            let cur = ui_focus().filter(|_| GetForegroundWindow() == hwnd);
            let target = match cur {
                Some(c) => next_task_focus(&tasks, c),
                None => tasks.first().copied(),
            };
            let target = target.or_else(|| cur).or_else(|| els.iter().position(|e| e.hit == Hit::Start));
            ui_set_focus(target.unwrap_or(0));
            0
        }
        WM_KEYDOWN | WM_SYSKEYDOWN if focus_key(hwnd, wp as u16) => 0,
        WM_KILLFOCUS => {
            // Fokus ging woandershin: nichts mehr zurückzugeben.
            if with(|s| {
                s.focus_return = null_mut();
                s.kb_focus.take().is_some()
            })
            .unwrap_or(false)
            {
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        WM_BAR_NUM => {
            activate_nth(wp);
            0
        }
        WM_BAR_NUM_NEW | WM_BAR_NUM_LAST | WM_BAR_NUM_JUMP => {
            if let Some(g) = with(|s| s.groups.get(wp).cloned()).flatten() {
                match msg {
                    // Wie Umschalt+Klick bzw. Mittelklick: neue Instanz.
                    WM_BAR_NUM_NEW => launch(&g),
                    // Zuletzt aktives Fenster der App; ohne Fenster starten.
                    WM_BAR_NUM_LAST => match by_z_order(&g.windows).first() {
                        Some(&h) => activate(h),
                        None => launch(&g),
                    },
                    _ => task_menu(hwnd, g),
                }
            }
            0
        }
        WM_BAR_TRAYFOCUS => {
            // Win+B: auf den Überlauf-Pfeil bzw. das erste Tray-Icon, sonst auf die Uhr.
            let els = ui_elements();
            let first = els.iter().position(|e| matches!(e.hit, Hit::Chevron | Hit::Tray(_))).or_else(|| els.iter().position(|e| e.hit == Hit::Clock));
            ui_set_focus(first.unwrap_or(0));
            0
        }
        WM_BAR_AUTOHIDE => {
            autohide_wake();
            0
        }
        // Layout-Kürzel (Hook) oder Sprachwechsel an uns: gleich und kurz danach
        // nachsehen (die Zielanwendung stellt asynchron um).
        WM_BAR_KBD | WM_INPUTLANGCHANGE if hwnd == self::hwnd() => {
            update_kbd(hwnd, false);
            if with(|s| s.kbd.is_some()).unwrap_or(false) {
                KBD_BURST.with(|b| b.set(3));
                arm_kbd(100);
            }
            if msg == WM_INPUTLANGCHANGE {
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
            0
        }
        WM_BAR_TRAYPREFS => {
            tray::load_promoted();
            InvalidateRect(hwnd, null(), 0);
            0
        }
        // Im Leerlauf soll Lightbar fast nichts tun: Änderungen kommen als
        // Ereignisse (Shell-Hook, WinEvents, Audio-/Netz-/Akku-Meldungen).
        // Zeitgeber gibt es nur für das, was sich wirklich mit der Zeit ändert.
        WM_TIMER if wp == TIMER_TICK => {
            prof(5);
            // Uhr: genau zum nächsten Minuten- bzw. Sekundenwechsel.
            if let Some((l, _)) = current_layout(hwnd) {
                InvalidateRect(hwnd, &l.clock, 0);
            }
            schedule_clock(hwnd);
            0
        }
        // Systemzeit oder Zeitzone geändert: Uhr sofort neu, Takt neu ausrichten.
        WM_TIMECHANGE => {
            if let Some((l, _)) = current_layout(hwnd) {
                InvalidateRect(hwnd, &l.clock, 0);
            }
            if hwnd == self::hwnd() {
                schedule_clock(hwnd);
                crate::calendar::refresh();
            }
            0
        }
        WM_TIMER if wp == TIMER_KBD => {
            // Nachsehen (billig, gezeichnet wird nur bei Änderung); stellt den
            // Takt danach selbst auf das Sicherheitsnetz zurück bzw. hält ihn
            // an. Nach einem Layout-Kürzel ein paar Mal kurz hintereinander –
            // die Zielanwendung stellt asynchron um.
            update_kbd(hwnd, false);
            if KBD_BURST.with(|b| b.replace(b.get().saturating_sub(1))) > 0 && with(|s| s.kbd.is_some()).unwrap_or(false) {
                arm_kbd(150);
            }
            0
        }
        WM_TIMER if wp == TIMER_CPU => {
            // CPU-Balken: messen ist billig, neu zeichnen nur bei sichtbarer Änderung.
            let before = with(|s| s.cpu).unwrap_or(0.0);
            measure_load();
            let after = with(|s| s.cpu).unwrap_or(0.0);
            if (before / 5.0).round() != (after / 5.0).round() {
                if let Some((l, _)) = current_layout(hwnd) {
                    InvalidateRect(hwnd, &l.taskmgr, 0);
                }
            }
            0
        }
        WM_TIMER if wp == TIMER_AUTOHIDE => {
            autohide_tick(hwnd);
            0
        }
        WM_TIMER if wp == TIMER_REFIT => {
            KillTimer(hwnd, TIMER_REFIT);
            for b in all_bars() {
                refit_maximized(b);
            }
            0
        }
        WM_TIMER if wp == TIMER_REHIDE => {
            KillTimer(hwnd, TIMER_REHIDE);
            crate::shell::ensure_hidden();
            // Nach einem Neustart von Explorer haben sich die Tray-Programme
            // womöglich bei Explorers (jetzt versteckter) Leiste angemeldet:
            // einmal zu uns holen. Die eigene Meldung löst keine Übernahme aus.
            crate::shell::announce_tray();
            0
        }
        WM_TIMER if wp == TIMER_WORKAREA => {
            KillTimer(hwnd, TIMER_WORKAREA);
            // Notbremse: Hält jemand dauerhaft dagegen, nicht endlos nachsetzen.
            static WINDOW: AtomicU64 = AtomicU64::new(0);
            static COUNT: AtomicU64 = AtomicU64::new(0);
            let now = windows_sys::Win32::System::SystemInformation::GetTickCount64() / 60_000;
            if WINDOW.swap(now, Ordering::Relaxed) != now {
                COUNT.store(0, Ordering::Relaxed);
            }
            if COUNT.fetch_add(1, Ordering::Relaxed) < 10 {
                for b in all_bars() {
                    ensure_work_area(b);
                }
            }
            0
        }
        WM_TIMER if wp == TIMER_FULL => {
            update_fullscreen(hwnd);
            secondaries_fullscreen();
            // Die ausgeblendete Hauptleiste bekommt kein WM_PAINT – und nur sie hat
            // bisher die Zweitleisten mitgezeichnet. Solange: hier direkt (Uhr,
            // Fensterliste, aktive App bleiben so auf den anderen Monitoren aktuell).
            if with(|s| s.fullscreen).unwrap_or(false) {
                for h in secondaries() {
                    InvalidateRect(h, null(), 0);
                }
            }
            let still = with(|s| s.fullscreen).unwrap_or(false) || secondaries().iter().any(|&h| IsWindowVisible(h) == 0);
            if !still {
                KillTimer(hwnd, TIMER_FULL);
            }
            0
        }
        WM_TIMER if wp == TIMER_REFRESH => {
            // Gebündelte Fensterlisten-Aktualisierung nach WinEvents.
            KillTimer(hwnd, TIMER_REFRESH);
            refresh(hwnd, None);
            0
        }
        WM_TIMER if wp == TIMER_SLOW => {
            // Sicherheitsnetz alle 30 s für das, was niemand meldet: WLAN-
            // Signalstärke, verwaiste Tray-Icons, Explorer-Leiste wieder sichtbar,
            // Z-Order gegenüber Explorer.
            refresh(hwnd, None);
            update_status(hwnd);
            // Layout dazugekommen/entfernt, während die Anzeige aus war (kein Takt).
            update_kbd(hwnd, false);
            tray::tick();
            crate::shell::ensure_hidden();
            manual_edits();
            // Position oder automatisches Ausblenden in Windows geändert, ohne
            // dass eine Meldung kam?
            let moved = crate::display::reload();
            sync_autohide();
            if moved {
                relocate();
            }
            ensure_work_area(hwnd);
            fit_maximized(hwnd);
            tick_secondaries();
            // Vor Explorers Shell_TrayWnd bleiben, damit neue Tray-Icons zu uns kommen.
            // Nur wenn nötig (Explorer liegt vorne), nie bei offenem Menü und nie
            // über einer Vollbild-App – sonst verdeckt die Leiste Menüs, Popups, Spiele.
            let first = FindWindowW(w16("Shell_TrayWnd").as_ptr(), null());
            let fullscreen = with(|s| s.fullscreen).unwrap_or(false);
            if first != hwnd && !menus::menu_open() && !fullscreen {
                SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                crate::glow::raise();
            }
            sync_glow(hwnd);
            dump_profile();
            0
        }
        WM_BAR_SETTINGS => {
            apply_taskbar_settings();
            0
        }
        // Wächter fragt, ob die Leiste noch Nachrichten verarbeitet.
        crate::watchdog::WM_BAR_PING => {
            crate::watchdog::pong();
            0
        }
        // Lautstärke, Netzwerk oder Akku haben sich geändert (Meldung aus `status`).
        // Bildschirm an/aus (GUID_CONSOLE_DISPLAY_STATE): Leuchtrand anhalten
        // bzw. fortsetzen – niemand sieht ihn.
        WM_POWERBROADCAST if wp as u32 == PBT_POWERSETTINGCHANGE => {
            let ps = lp as *const windows_sys::Win32::System::Power::POWERBROADCAST_SETTING;
            if hwnd == self::hwnd() && !ps.is_null() && guid_eq(&(*ps).PowerSetting, &GUID_CONSOLE_DISPLAY_STATE) && (*ps).DataLength >= 4 {
                // 0 = aus, 1 = an, 2 = gedimmt (sichtbar).
                let state = std::ptr::read_unaligned((*ps).Data.as_ptr() as *const u32);
                crate::glow::set_paused(crate::glow::PAUSE_DISPLAY_OFF, state == 0);
            }
            1
        }
        // Netzwerk: Meldungen kommen in Schüben – einmal danach nachsehen.
        WM_BAR_STATUS if wp == status::NOTIFY_NETWORK => {
            prof(6);
            SetTimer(hwnd, TIMER_NET, NET_DEBOUNCE_MS, None);
            0
        }
        WM_TIMER if wp == TIMER_NET => {
            KillTimer(hwnd, TIMER_NET);
            status::invalidate_network();
            update_status(hwnd);
            0
        }
        // Audiogeräte dazu/weg oder Standard gewechselt: offene Gerätelisten auffrischen.
        WM_BAR_STATUS if wp == status::NOTIFY_DEVICES => {
            prof(6);
            SetTimer(hwnd, TIMER_AUDIO, AUDIO_DEBOUNCE_MS, None);
            0
        }
        WM_TIMER if wp == TIMER_AUDIO => {
            KillTimer(hwnd, TIMER_AUDIO);
            update_status(hwnd);
            crate::quick::devices_changed();
            0
        }
        WM_BAR_STATUS | WM_POWERBROADCAST => {
            prof(6);
            // Lautstärke/Gerät sofort; das WLAN-Ergebnis bleibt gültig (5 s).
            update_status(hwnd);
            if msg == WM_POWERBROADCAST {
                // Nach dem Standby kann Windows den Tastaturhook still entfernt haben.
                if hwnd == self::hwnd() && matches!(wp as u32, PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND) {
                    crate::keyhook::reinstall();
                }
                return 1;
            }
            0
        }
        // Sitzung entsperrt: Tastaturhook vorsichtshalber neu setzen.
        // Ebenso nach dem Wiederverbinden (Remotedesktop, Wechsel zurück an die Konsole).
        WM_WTSSESSION_CHANGE => {
            if hwnd == self::hwnd() && matches!(wp as u32, WTS_SESSION_UNLOCK | WTS_REMOTE_CONNECT | WTS_CONSOLE_CONNECT) {
                crate::keyhook::reinstall();
            }
            // Gesperrt oder getrennt (RDP zu): Leuchtrand anhalten, danach weiter.
            if hwnd == self::hwnd() {
                use crate::glow::{set_paused, PAUSE_DISCONNECTED, PAUSE_LOCKED};
                match wp as u32 {
                    WTS_SESSION_LOCK => set_paused(PAUSE_LOCKED, true),
                    WTS_SESSION_UNLOCK => set_paused(PAUSE_LOCKED, false),
                    WTS_REMOTE_DISCONNECT | WTS_CONSOLE_DISCONNECT => set_paused(PAUSE_DISCONNECTED, true),
                    WTS_REMOTE_CONNECT | WTS_CONSOLE_CONNECT => set_paused(PAUSE_DISCONNECTED, false),
                    _ => {}
                }
            }
            0
        }
        // WinEvents: Vordergrundwechsel (Vollbild, aktive App) und
        // Ein-/Ausblenden von Fenstern beim Wechsel virtueller Desktops.
        WM_BAR_EVENT => {
            prof(1);
            match wp as u32 {
                EVENT_SYSTEM_FOREGROUND => {
                    update_kbd(hwnd, false);
                    update_fullscreen(hwnd);
                    ensure_work_area(hwnd);
                    // `fullscreen_on` prüft zuerst das neue Vordergrundfenster und
                    // sucht nur bei Bedarf per EnumWindows weiter (Vollbild ohne
                    // Fokus auf einem anderen Bildschirm).
                    secondaries_fullscreen();
                    fit_foreground();
                    kick(hwnd);
                }
                _ => {
                    SetTimer(hwnd, TIMER_REFRESH, 150, None);
                }
            }
            0
        }
        WM_MOUSEMOVE => {
            // Maus auf dem Streifen einer ausgeblendeten Leiste: sofort einblenden.
            if autohide_on() && !fully_shown(hwnd) {
                autohide_tick(hwnd);
            }
            let (x, y) = xy(lp);
            if drag_move(hwnd, x, y) {
                return 0;
            }
            let h = hit_at(hwnd, x, y);
            let (changed, start_tracking) = with(|s| {
                let changed = s.hover != h || s.hover_hwnd != hwnd;
                s.hover = h;
                s.hover_hwnd = hwnd;
                (changed, std::mem::replace(&mut s.tracking, hwnd) != hwnd)
            })
            .unwrap_or((false, false));
            if start_tracking {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                TrackMouseEvent(&mut tme);
            }
            if changed {
                kick(hwnd);
                sync_glow(hwnd);
                if let (Hit::Tray(i), Some(r)) = (h, rect_of(hwnd, h)) {
                    let mut pt = POINT { x: (r.left + r.right) / 2, y: (r.top + r.bottom) / 2 };
                    ClientToScreen(hwnd, &mut pt);
                    tray::hover(i, pt);
                }
                crate::tooltip::hide();
                let window = window_at(h);
                if window.is_some() && crate::preview::visible() {
                    // Zwischen Buttons wandert die Vorschau sofort mit.
                    show_tip(hwnd);
                } else {
                    if window.is_none() {
                        crate::preview::schedule_hide();
                    }
                    if h != Hit::None {
                        SetTimer(hwnd, TIMER_TIP, 450, None);
                    }
                }
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        WM_MOUSELEAVE => {
            // Automatisch ausblenden: Ab jetzt läuft die Verzögerung.
            autohide_left(hwnd);
            KillTimer(hwnd, TIMER_TIP);
            crate::tooltip::hide();
            crate::preview::schedule_hide();
            with(|s| {
                // Nur die eigene Leiste zurücksetzen – die Maus kann schon auf der anderen sein.
                if s.hover_hwnd == hwnd {
                    s.hover = Hit::None;
                }
                if s.tracking == hwnd {
                    s.tracking = null_mut();
                }
            });
            kick(hwnd);
            crate::glow::set_hover(None);
            InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_LBUTTONDOWN | WM_RBUTTONDOWN => {
            ANCHOR.store(hwnd, Ordering::Relaxed);
            KillTimer(hwnd, TIMER_TIP);
            crate::tooltip::hide();
            crate::preview::hide();
            // Der Pfeil schaltet den Überlauf selbst um; jeder andere Klick schließt ihn.
            let (x, y) = xy(lp);
            let hit = hit_at(hwnd, x, y);
            if hit != Hit::Chevron {
                tray::hide_overflow();
            }
            if let (WM_LBUTTONDOWN, Hit::Task(i)) = (msg, hit) {
                // Möglicher Beginn eines Ziehens; zum Ziehen wird es erst ab ein paar Pixeln.
                let pos = along(crate::display::edge().vertical(), x, y);
                with(|s| s.drag = s.groups.get(i).map(|g| Drag { slot: g.slot.clone(), start: pos, pos, active: false }));
                SetCapture(hwnd);
            }
            if msg == WM_LBUTTONDOWN && matches!(hit, Hit::Task(_)) {
                with(|s| s.anim.press = hit_id(hit, &s.groups).map(|id| (id, Instant::now())));
                kick(hwnd);
            }
            0
        }
        WM_CAPTURECHANGED => {
            with(|s| s.drag = None);
            // Nach dem Ziehen kommt nicht unbedingt WM_MOUSELEAVE: Ausblenden neu prüfen.
            autohide_left(hwnd);
            0
        }
        WM_LBUTTONUP => {
            if drag_end(hwnd) {
                return 0; // Gezogen, nicht geklickt.
            }
            let (x, y) = xy(lp);
            match hit_at(hwnd, x, y) {
                Hit::Chevron => {
                    if let Some(r) = rect_of(hwnd, Hit::Chevron) {
                        tray::toggle_overflow(element_anchor(hwnd, r), bar_dpi(hwnd));
                    }
                }
                Hit::Start => crate::start::toggle(false),
                Hit::Clock => crate::calendar::toggle(),
                Hit::Status => crate::quick::toggle(),
                Hit::Kbd => kbd_menu(hwnd),
                Hit::Usage => {
                    let h = hwnd as isize;
                    crate::usage::refresh_now(move || {
                        PostMessageW(h as HWND, WM_BAR_USAGE, 0, 0);
                    });
                }
                Hit::TaskMgr => shell_open("taskmgr.exe", "", SW_SHOWNORMAL),
                Hit::Desktop => send_keys(&[(VK_LWIN, false), (VK_KEY_D, false), (VK_KEY_D, true), (VK_LWIN, true)]),
                Hit::Tray(i) => tray_click(hwnd, i, Click::Left),
                Hit::Task(i) => {
                    if let Some(g) = with(|s| s.groups.get(i).cloned()).flatten() {
                        // Wie Windows: Umschalt = neue Instanz, Strg+Umschalt = als
                        // Administrator, Strg = durch die Fenster der App blättern.
                        let ctrl = GetKeyState(VK_CONTROL as i32) < 0;
                        let shift = GetKeyState(VK_SHIFT as i32) < 0;
                        match (ctrl, shift) {
                            (true, true) => launch_with(&g, true, &[]),
                            (false, true) => launch(&g),
                            (true, false) if g.windows.len() > 1 => cycle_group(&g, true),
                            _ => click_group(&g),
                        }
                    }
                }
                Hit::More => more_menu(hwnd),
                Hit::Search => crate::start::toggle(true),
                // Win+Tab, wie die Aufgabenansicht-Taste von Windows.
                Hit::TaskView => send_keys(&[(VK_LWIN, false), (VK_TAB, false), (VK_TAB, true), (VK_LWIN, true)]),
                Hit::None => {}
            }
            InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp >> 16) & 0xffff) as i16 as i32;
            let mut pt = POINT { x: (lp & 0xffff) as i16 as i32, y: ((lp >> 16) & 0xffff) as i16 as i32 };
            ScreenToClient(hwnd, &mut pt);
            match hit_at(hwnd, pt.x, pt.y) {
                Hit::Status => wheel_volume(hwnd, delta),
                Hit::Task(i) => {
                    if let Some(g) = with(|s| s.groups.get(i).cloned()).flatten() {
                        cycle_group(&g, delta < 0);
                    }
                }
                _ => {}
            }
            0
        }
        // Akzentfarbe geändert (Personalisierung) → neu einlesen.
        0x0320 | WM_SETTINGCHANGE => {
            // Hintergrundbild oder Darstellung kann sich geändert haben: den
            // gespeicherten Weichzeichner-Hintergrund neu aufnehmen lassen.
            glass::invalidate_behind();
            let area = if msg == WM_SETTINGCHANGE { setting_area(lp) } else { None };
            let action = if msg == WM_SETTINGCHANGE { setting_action(wp as u32, area.as_deref()) } else { SettingAction::Look };
            let main = hwnd == self::hwnd();
            match action {
                // Umgebungsvariablen, Richtlinien, win.ini: nichts für die Leiste.
                SettingAction::Ignore => {}
                // Arbeitsbereich von jemand anderem geändert (meist Explorer): kurz
                // danach prüfen, ob unsere Leisten noch Platz haben.
                SettingAction::WorkArea => {
                    if main {
                        SetTimer(hwnd, TIMER_WORKAREA, 200, None);
                    }
                }
                // Regionalformat ("intl"): Uhrbreite neu messen, Uhr und Kalender
                // zeichnen sich danach im neuen Format.
                SettingAction::Intl => {
                    crate::clockfmt::invalidate();
                    if main {
                        crate::calendar::refresh();
                        update_kbd(hwnd, false);
                    }
                    InvalidateRect(hwnd, null(), 0);
                }
                // Akzentfarbe, Design, Systemmetriken: neu einlesen und zeichnen.
                SettingAction::Look => {
                    reload_accent();
                    if main {
                        update_kbd(hwnd, false);
                    }
                    InvalidateRect(hwnd, null(), 0);
                }
                // Taskleisten-Einstellungen von Windows (Ausrichtung, alle
                // Bildschirme, Position) gelten sofort.
                SettingAction::Taskbar => {
                    reload_accent();
                    if main {
                        apply_taskbar_settings();
                        update_kbd(hwnd, false);
                    }
                    InvalidateRect(hwnd, null(), 0);
                }
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_LBUTTONDBLCLK => {
            let (x, y) = xy(lp);
            if let Hit::Tray(i) = hit_at(hwnd, x, y) {
                tray_click(hwnd, i, Click::Double);
            }
            0
        }
        WM_MBUTTONUP => {
            // Mittelklick: neue Instanz, wie bei Windows.
            let (x, y) = xy(lp);
            if let Hit::Task(i) = hit_at(hwnd, x, y) {
                if let Some(g) = with(|s| s.groups.get(i).cloned()).flatten() {
                    launch(&g);
                }
            }
            0
        }
        WM_RBUTTONUP => {
            let (x, y) = xy(lp);
            match hit_at(hwnd, x, y) {
                Hit::Start => menus::winx(hwnd),
                Hit::Task(i) => {
                    if let Some(g) = with(|s| s.groups.get(i).cloned()).flatten() {
                        task_menu(hwnd, g);
                    }
                }
                Hit::Tray(i) => tray_click(hwnd, i, Click::Right),
                Hit::Chevron => bar_menu(hwnd),
                Hit::More => more_menu(hwnd),
                Hit::Status if on_volume_glyph(hwnd, x) => audio_menu(hwnd),
                Hit::Status => status_menu(hwnd),
                Hit::Kbd => kbd_menu(hwnd),
                Hit::Clock => clock_menu(hwnd),
                Hit::Usage => usage_menu(hwnd),
                Hit::Desktop | Hit::TaskMgr | Hit::Search | Hit::TaskView | Hit::None => bar_menu(hwnd),
            }
            InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_APPBAR => {
            match wp as u32 {
                // Nur neu anmelden, wenn die Leiste wirklich falsch liegt: Jede Anmeldung
                // löst bei Explorer wieder ABN_POSCHANGED aus (Rückkopplung).
                ABN_POSCHANGED if !docked_correctly(hwnd) => set_pos(hwnd),
                ABN_POSCHANGED => {}
                // Der Vollbild-Merker gehört der Hauptleiste; Zweitleisten prüfen sich selbst.
                ABN_FULLSCREENAPP if hwnd == self::hwnd() => update_fullscreen(hwnd),
                ABN_FULLSCREENAPP => secondaries_fullscreen(),
                _ => {}
            }
            0
        }
        // Gleitet die Leiste oder ist sie ausgeblendet, kommt WM_DPICHANGED vom
        // Nachbarmonitor, auf dem sie gerade größtenteils liegt – ignorieren.
        WM_DPICHANGED if slid_or_sliding(hwnd) => 0,
        WM_DISPLAYCHANGE | WM_DPICHANGED => {
            // Auflösung oder Bildschirme geändert: offene Popups stünden jetzt an
            // der alten Stelle (evtl. auf einem abgesteckten Monitor) – schließen.
            if msg == WM_DISPLAYCHANGE && hwnd == self::hwnd() {
                close_popups();
            }
            set_pos(hwnd);
            if hwnd == self::hwnd() {
                refresh(hwnd, None);
                // Monitor an- oder abgesteckt: Zweitleisten anpassen.
                sync_monitors();
            }
            0
        }
        // Abmelden/Herunterfahren: Explorers Originalzustand (kein "automatisch
        // ausblenden") zurück. Der überlebt sonst den Neustart – und startet
        // Lightbar danach nicht, wäre die Windows-Leiste versteckt.
        // Restart Manager (Installer, Windows Update) schließt nur diese App
        // (ENDSESSION_CLOSEAPP): regulär beenden – Wiederherstellen, Tray-Symbole
        // an Explorer, Exit-Code 0 (der Wächter startet dann nicht neu). Der
        // Restart Manager startet Lightbar danach selbst wieder
        // (RegisterApplicationRestart in `main`).
        WM_ENDSESSION if hwnd == self::hwnd() && wp != 0 && (lp as u32 & ENDSESSION_CLOSEAPP) != 0 => {
            crate::util::log("Restart Manager schließt Lightbar – reguläres Ende");
            DestroyWindow(hwnd);
            0
        }
        WM_ENDSESSION if hwnd == self::hwnd() && wp != 0 => {
            crate::util::log("Sitzung endet – Windows-Taskleiste wiederhergestellt");
            crate::shell::restore();
            0
        }
        // Von außen geschlossen (z. B. --install, Installer, Restart Manager):
        // festhalten, damit sich ein unerwartetes Ende nachvollziehen lässt.
        WM_CLOSE if hwnd == self::hwnd() => {
            crate::util::log("WM_CLOSE von außen erhalten");
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY if hwnd != self::hwnd() => {
            // Zweitleiste: nur ihren Platz freigeben.
            dragdrop::revoke(hwnd);
            let mut abd = appbar_data(hwnd);
            SHAppBarMessage(ABM_REMOVE, &mut abd);
            release_work_area(hwnd);
            // Lag die Zweitleiste zuletzt auf dem Hauptbildschirm (Monitor abgesteckt),
            // braucht die Hauptleiste ihren Platz jetzt wieder selbst.
            ensure_work_area(self::hwnd());
            SLIDES.with(|s| s.borrow_mut().remove(&(hwnd as isize)));
            if let Ok(mut v) = SECONDARY.lock() {
                v.retain(|&h| h != hwnd as isize);
            }
            0
        }
        WM_DESTROY => {
            crate::util::log("Beendet");
            dragdrop::revoke(hwnd);
            // Zweitleisten zuerst schließen (Liste vorher leeren: ihr WM_DESTROY räumt sonst mit).
            let others = secondaries();
            if let Ok(mut v) = SECONDARY.lock() {
                v.clear();
            }
            for h in others {
                DestroyWindow(h);
            }
            // Vor ABM_REMOVE: Wiederherstellen läuft noch über unsere Weiterleitung.
            crate::shell::restore();
            KillTimer(hwnd, TIMER_TICK);
            DeregisterShellHookWindow(hwnd);
            windows_sys::Win32::System::RemoteDesktop::WTSUnRegisterSessionNotification(hwnd);
            let notify = DISPLAY_NOTIFY.swap(null_mut(), Ordering::Relaxed);
            if !notify.is_null() {
                windows_sys::Win32::System::Power::UnregisterPowerSettingNotification(notify as _);
            }
            // Selbst gesetzten Arbeitsbereich zurückgeben (wie bei den Zweitleisten).
            release_work_area(hwnd);
            let mut abd = appbar_data(hwnd);
            SHAppBarMessage(ABM_REMOVE, &mut abd);
            reset_fonts();
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// Leiste anlegen, als AppBar registrieren und anzeigen.
pub unsafe fn create(inst: HINSTANCE) -> HWND {
    let class = w16("Shell_TrayWnd");
    register_class(inst, &class, Some(wndproc), CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS);
    let hwnd = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
        class.as_ptr(),
        w16("Rust Taskbar").as_ptr(),
        WS_POPUP,
        0,
        0,
        0,
        0,
        null_mut(),
        null_mut(),
        inst,
        null(),
    );
    if hwnd.is_null() {
        return hwnd;
    }
    BAR_HWND.store(hwnd, Ordering::Relaxed);
    let shell_msg = RegisterWindowMessageW(w16("SHELLHOOK").as_ptr());
    let (pins, pin_exe) = load_pins();
    STATE.with(|s| {
        *s.borrow_mut() = Some(State {
            dpi: 96,
            icon_px: 0,
            shell_msg,
            created_msg: RegisterWindowMessageW(w16("TaskbarCreated").as_ptr()),
            groups: Vec::new(),
            info: HashMap::new(),
            pins,
            pin_exe,
            focus_return: null_mut(),
            order: Vec::new(),
            drag: None,
            kb_focus: None,
            status: Some(status::poll()),
            kbd: if crate::settings::get().input_lang { crate::kbd::poll() } else { None },
            hover: Hit::None,
            hover_hwnd: null_mut(),
            tracking: null_mut(),
            fullscreen: false,
            anim: Anim::default(),
            cpu: 0.0,
            ram: 0.0,
            cpu_times: (0, 0),
            taskmgr_icon: null_mut(),
            attention: Vec::new(),
            start: Instant::now(),
        })
    });
    // Vor dem Andocken: Mit "automatisch ausblenden" wird kein Platz reserviert.
    AUTOHIDE.store(autohide_wanted(), Ordering::Relaxed);
    let mut abd = appbar_data(hwnd);
    SHAppBarMessage(ABM_NEW, &mut abd);
    set_pos(hwnd);
    RegisterShellHookWindow(hwnd);
    // Entsperren melden lassen (Tastaturhook neu setzen, siehe keyhook).
    if windows_sys::Win32::System::RemoteDesktop::WTSRegisterSessionNotification(hwnd, windows_sys::Win32::System::RemoteDesktop::NOTIFY_FOR_THIS_SESSION) == 0 {
        crate::util::log("Sitzungsmeldungen (Entsperren) nicht verfügbar");
    }
    // Eingabesprache nur im Takt prüfen, wenn sie angezeigt wird.
    arm_kbd(if with(|s| s.kbd.is_some()).unwrap_or(false) { KBD_POLL_MS } else { 0 });
    // Bildschirm an/aus melden lassen (Leuchtrand pausiert bei dunklem Bildschirm).
    let notify = windows_sys::Win32::System::Power::RegisterPowerSettingNotification(hwnd as _, &GUID_CONSOLE_DISPLAY_STATE, DEVICE_NOTIFY_WINDOW_HANDLE);
    DISPLAY_NOTIFY.store(notify as *mut c_void, Ordering::Relaxed);
    schedule_clock(hwnd);
    SetTimer(hwnd, TIMER_CPU, 2000, None);
    SetTimer(hwnd, TIMER_SLOW, 30_000, None);
    status::watch(hwnd);
    install_win_events();
    migrate_pins_on_start();
    refresh(hwnd, None);
    // Dateien auf App-Buttons ziehen (OLE).
    dragdrop::register(hwnd);
    ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    // set_pos lief noch unsichtbar – jetzt den Arbeitsbereich prüfen.
    ensure_work_area(hwnd);
    // Hervorhebung vor dem Anmelden der Icons kennen – sonst landen alle erst
    // im Überlauf, bis die Einstellung gelesen ist.
    tray::load_promoted();
    tray::announce();
    let tray_target = hwnd as isize;
    tray::watch_promoted(move || {
        PostMessageW(tray_target as HWND, WM_BAR_TRAYPREFS, 0, 0);
    });
    sync_monitors();
    // Taskleisten-Einstellungen sofort übernehmen, auch ohne WM_SETTINGCHANGE.
    let settings_target = hwnd as isize;
    crate::display::watch(move || {
        PostMessageW(settings_target as HWND, WM_BAR_SETTINGS, 0, 0);
    });
    let notify_target = hwnd as isize;
    crate::usage::spawn(move || {
        PostMessageW(notify_target as HWND, WM_BAR_USAGE, 0, 0);
    });
    hwnd
}
