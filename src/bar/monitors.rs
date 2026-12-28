//! Aus `bar.rs` ausgelagert: mehrere Monitore, Andocken, Work Area und automatisches Ausblenden.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU8, Ordering};
use std::time::Instant;


use crate::menus::{self};
use crate::tray::{self};
use crate::glass;
use super::*;

pub(super) static SECONDARY: std::sync::Mutex<Vec<isize>> = std::sync::Mutex::new(Vec::new());
/// Leiste, auf der zuletzt geklickt wurde – dort öffnen sich die Popups.
pub(super) static ANCHOR: AtomicPtr<c_void> = AtomicPtr::new(null_mut());

/// Skalierung einer Leiste. Zweitleisten können auf Monitoren mit anderer
/// Skalierung liegen (Laptop 150 %, externer Monitor 100 %).
pub(super) unsafe fn bar_dpi(hwnd: HWND) -> u32 {
    if hwnd == self::hwnd() {
        with(|s| s.dpi).unwrap_or(96)
    } else {
        // Monitor-DPI statt Fenster-DPI: ausgeblendet liegt die Leiste ggf.
        // auf dem Nachbarmonitor.
        monitor_dpi(hwnd)
    }
}

/// Schriften einer Leiste in ihrer Skalierung, Größe und Schriftart.
#[derive(Clone, Copy)]
pub(super) struct BarFonts {
    /// Text (Eingabesprache, Usage, Suche) und Datumszeile der Uhr.
    pub(super) text: HFONT,
    /// Uhrzeit (ggf. fett).
    pub(super) time: HFONT,
    pub(super) icons: HFONT,
    /// Zweite Zeile der Eingabesprache.
    pub(super) small: HFONT,
}

impl BarFonts {
    unsafe fn new(dpi: u32) -> Self {
        let s = crate::settings::get();
        let m = metrics(s.bar_size.resolve(crate::display::small_buttons()));
        let face = text_face(s.bar_font);
        BarFonts {
            text: font_face(dpi, m.font, FW_NORMAL, face),
            time: font_face(dpi, m.font, if s.clock_bold { FW_BOLD } else { FW_NORMAL }, face),
            icons: icon_font(dpi, m.icon_font),
            small: font_face(dpi, m.font - 2, FW_NORMAL, face),
        }
    }
}

thread_local! {
    /// Schriften je Skalierung (Haupt- und Zweitleisten, Monitore mit
    /// unterschiedlicher Skalierung), erzeugt beim ersten Zeichnen.
    static FONTS: RefCell<HashMap<u32, BarFonts>> = RefCell::new(HashMap::new());
}

/// Schriften einer Leiste in ihrer Skalierung.
pub(super) unsafe fn bar_fonts(hwnd: HWND) -> (u32, BarFonts) {
    let dpi = bar_dpi(hwnd);
    (dpi, FONTS.with(|f| *f.borrow_mut().entry(dpi).or_insert_with(|| BarFonts::new(dpi))))
}

/// Größe, Schriftart oder Skalierung geändert: Schriften neu erzeugen (beim
/// nächsten Zeichnen) und die Uhrbreite neu messen.
pub(super) unsafe fn reset_fonts() {
    for (_, f) in FONTS.with(|f| std::mem::take(&mut *f.borrow_mut())) {
        for h in [f.text, f.time, f.icons, f.small] {
            DeleteObject(h);
        }
    }
    crate::clockfmt::invalidate();
}

pub(super) fn secondaries() -> Vec<HWND> {
    SECONDARY.lock().map(|v| v.iter().map(|&h| h as HWND).collect()).unwrap_or_default()
}

/// Hauptleiste und alle Zweitleisten.
pub fn all_bars() -> Vec<HWND> {
    let mut v = vec![hwnd()];
    v.extend(secondaries());
    v
}

/// Gehört das Fenster zu unseren Leisten (Haupt- oder Zweitleiste)?
pub fn is_bar(h: HWND) -> bool {
    h == hwnd() || secondaries().contains(&h)
}

/// Leiste, über der Popups (Start, Kalender, Schnelleinstellungen) erscheinen:
/// die zuletzt angeklickte, sonst die Hauptleiste.
pub fn anchor() -> HWND {
    let a = ANCHOR.load(Ordering::Relaxed);
    if !a.is_null() && is_bar(a) && unsafe { IsWindow(a) } != 0 {
        a
    } else {
        hwnd()
    }
}

/// Monitor, zu dem eine Leiste gehört. Ausgeblendet liegt sie größtenteils
/// neben ihrem Bildschirm – oft auf dem Nachbarmonitor –, MonitorFromWindow
/// läge dann daneben. Maßgeblich ist deshalb ihre angedockte Lage.
pub(super) unsafe fn bar_monitor(hwnd: HWND) -> HMONITOR {
    match SLIDES.with(|s| s.borrow().get(&(hwnd as isize)).map(|sl| sl.full)) {
        Some(full) => MonitorFromRect(&full, MONITOR_DEFAULTTONEAREST),
        None => MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST),
    }
}

/// Skalierung des Monitors, zu dem eine Leiste gehört (siehe `bar_monitor`).
pub(super) unsafe fn monitor_dpi(hwnd: HWND) -> u32 {
    let (mut x, mut y) = (0u32, 0u32);
    if GetDpiForMonitor(bar_monitor(hwnd), MDT_EFFECTIVE_DPI, &mut x, &mut y) == 0 && x > 0 {
        x.max(96)
    } else {
        GetDpiForWindow(hwnd).max(96)
    }
}

/// Wird die Leiste gerade (ganz oder teilweise) ausgeblendet oder gleitet sie?
/// Dann liegt sie womöglich auf dem Nachbarmonitor, und dessen WM_DPICHANGED
/// gehört nicht zu ihr.
pub(super) fn slid_or_sliding(hwnd: HWND) -> bool {
    SLIDES.with(|s| s.borrow().get(&(hwnd as isize)).is_some_and(|sl| sl.moving || sl.shown < 1.0))
}

pub(super) unsafe fn monitor_rect(h: HWND, work: bool) -> RECT {
    let mut mi: MONITORINFO = zeroed();
    mi.cbSize = size_of::<MONITORINFO>() as u32;
    GetMonitorInfoW(bar_monitor(h), &mut mi);
    if work {
        mi.rcWork
    } else {
        mi.rcMonitor
    }
}

/// Dicke einer Leiste: Höhe oben/unten, Breite links/rechts.
pub(super) fn thickness(dpi: u32) -> i32 {
    let m = metrics(bar_size());
    px(dpi, if crate::display::edge().vertical() { m.bar_w_v } else { m.bar_h })
}

/// Liegt die Leiste schon an ihrer Kante, über die ganze Breite bzw. Höhe und
/// in der richtigen Dicke?
pub(super) unsafe fn docked_correctly(hwnd: HWND) -> bool {
    use crate::display::Edge;
    let t = thickness(bar_dpi(hwnd));
    let m = monitor_rect(hwnd, false);
    let mut r: RECT = zeroed();
    GetWindowRect(hwnd, &mut r);
    if autohide_on() {
        // Ausgeblendet liegt die Leiste (teilweise) neben dem Bildschirm.
        let edge = crate::display::edge();
        let full = edge_rect(m, edge, t);
        return SLIDES.with(|s| s.borrow().get(&(hwnd as isize)).is_some_and(|sl| same_rect(&sl.full, &full) && sl.applied >= 0 && same_rect(&r, &slid_rect(full, edge, sl.applied))));
    }
    match crate::display::edge() {
        Edge::Bottom => r.bottom == m.bottom && r.bottom - r.top == t && r.left == m.left && r.right == m.right,
        Edge::Top => r.top == m.top && r.bottom - r.top == t && r.left == m.left && r.right == m.right,
        Edge::Left => r.left == m.left && r.right - r.left == t && r.top == m.top && r.bottom == m.bottom,
        Edge::Right => r.right == m.right && r.right - r.left == t && r.top == m.top && r.bottom == m.bottom,
    }
}

/// Leiste an die eingestellte Kante ihres Monitors legen und dort Platz
/// reservieren (AppBar), dann den Arbeitsbereich absichern.
pub(super) unsafe fn dock(hwnd: HWND, dpi: u32) {
    use crate::display::Edge;
    let edge = crate::display::edge();
    let t = thickness(dpi);
    // Monitor bestimmen, solange der Gleit-Zustand noch da ist (unten wird er
    // ggf. entfernt): Eine ausgeblendete Leiste liegt neben ihrem Bildschirm.
    let m = monitor_rect(hwnd, false);
    if autohide_on() {
        // Automatisch ausblenden: kein Platz reservieren (kein ABM_SETPOS), die
        // Leiste gleitet über den Fenstern ein und aus.
        dock_autohide(hwnd, edge_rect(m, edge, t));
        ensure_work_area(hwnd);
        return;
    }
    if SLIDES.with(|s| s.borrow_mut().remove(&(hwnd as isize))).is_some() {
        KillTimer(hwnd, TIMER_AUTOHIDE);
        SetWindowRgn(hwnd, null_mut(), 1);
    }
    let want = edge_rect(m, edge, t);
    let secondary = hwnd != self::hwnd();
    let mut abd = appbar_data(hwnd);
    abd.rc = want;
    if !secondary {
        // Explorer schiebt uns ggf. vor andere AppBars an dieser Kante; danach
        // wieder auf unsere Dicke bringen.
        SHAppBarMessage(ABM_QUERYPOS, &mut abd);
        match edge {
            Edge::Bottom => abd.rc.top = abd.rc.bottom - t,
            Edge::Top => abd.rc.bottom = abd.rc.top + t,
            Edge::Left => abd.rc.right = abd.rc.left + t,
            Edge::Right => abd.rc.left = abd.rc.right - t,
        }
    }
    SHAppBarMessage(ABM_SETPOS, &mut abd);
    // Auf weiteren Bildschirmen hält Explorer seine eigene versteckte Leiste
    // gern weiter für Platz (48 px am unteren Rand). Dann schiebt er unsere
    // Leiste über diese Reserve – sie schwebt 48 px über der Kante und springt,
    // sobald Explorer seine Leiste anders stellt. Deshalb bleibt die
    // Zweitleiste immer an der Kante; den Arbeitsbereich sichern wir selbst.
    let r = if secondary { want } else { abd.rc };
    if !secondary && !same_rect(&r, &want) {
        crate::util::log(&format!("Andocken: gewünscht {},{}–{},{} bekommen {},{}–{},{}", want.left, want.top, want.right, want.bottom, r.left, r.top, r.right, r.bottom));
    }
    MoveWindow(hwnd, r.left, r.top, r.right - r.left, r.bottom - r.top, 1);
    ensure_work_area(hwnd);
}

/// Angedockte Lage einer Leiste der Dicke `t` an `edge` des Monitors `m`.
pub(super) fn edge_rect(m: RECT, edge: crate::display::Edge, t: i32) -> RECT {
    use crate::display::Edge;
    match edge {
        Edge::Bottom => RECT { top: m.bottom - t, ..m },
        Edge::Top => RECT { bottom: m.top + t, ..m },
        Edge::Left => RECT { right: m.left + t, ..m },
        Edge::Right => RECT { left: m.right - t, ..m },
    }
}

pub(super) fn same_rect(a: &RECT, b: &RECT) -> bool {
    (a.left, a.top, a.right, a.bottom) == (b.left, b.top, b.right, b.bottom)
}

// ------------------------------------------------- Automatisch ausblenden
//
// Wie in Windows ("Taskleiste automatisch ausblenden"): Die Leiste reserviert
// keinen Platz und gleitet bis auf einen schmalen Streifen an den Rand. Sie
// kommt zurück, wenn die Maus den Streifen berührt, ein Popup der Leiste
// (Start, Kalender, Schnelleinstellungen, Menü, Vorschau) offen ist oder eine
// App blinkt, und verschwindet kurz nachdem die Maus sie verlassen hat. Das
// Fenster behält seine Größe; es wird nur verschoben und auf den Teil
// beschnitten, der auf seinem Bildschirm liegt (sonst ragte es auf einen
// angrenzenden Monitor).

/// Sichtbarer Streifen einer ausgeblendeten Leiste (physische Pixel, wie Windows).
pub(super) const STRIP: i32 = 2;
/// Dauer des Ein- bzw. Ausgleitens.
pub(super) const SLIDE_S: f32 = 0.15;
/// So lange nach dem Verlassen der Maus bleibt die Leiste noch stehen.
pub(super) const HIDE_DELAY_MS: u128 = 400;
/// Nachsehen während der Ausblend-Verzögerung.
pub(super) const POLL_MS: u32 = 100;
/// Nachsehen, solange etwas anderes als die Maus die Leiste hält (Popup,
/// Blinken, Vorschau): endet es, gleitet sie danach weg.
pub(super) const HOLD_MS: u32 = 250;
pub(super) const FRAME_MS: u32 = 15;

/// Automatisch ausblenden ist für alle Leisten aktiv (siehe `sync_autohide`).
pub(super) static AUTOHIDE: AtomicBool = AtomicBool::new(false);
/// Zuletzt in der Registry gesehener Wert: 0 = noch nie gelesen, 1 = aus, 2 = an.
pub(super) static AUTOHIDE_SEEN: AtomicU8 = AtomicU8::new(0);

/// Gleit-Zustand einer Leiste.
pub(super) struct Slide {
    /// Angedockte (ganz eingeblendete) Lage.
    pub(super) full: RECT,
    /// 0 = bis auf den Streifen weg, 1 = ganz da.
    pub(super) shown: f32,
    /// Ziel: einblenden.
    pub(super) show: bool,
    /// Zuletzt gab es einen Grund zum Zeigen (Maus, Popup, Blinken).
    pub(super) last_want: Instant,
    pub(super) last_step: Instant,
    /// Gleitet gerade.
    pub(super) moving: bool,
    /// Zuletzt gesetzte sichtbare Dicke; -1 = noch nie gesetzt.
    pub(super) applied: i32,
}


pub(super) fn autohide_on() -> bool {
    AUTOHIDE.load(Ordering::Relaxed)
}

/// Will der Nutzer die Leiste automatisch ausblenden? Grundlage ist die
/// Windows-Einstellung (`display::autohide`). Nach der Übernahme steht Explorer
/// aber von uns auf Ausblenden – dann gilt der gemerkte Originalzustand.
/// Solange die Windows-Leiste übernommen ist, zählt in der Registry nur ein
/// Wechsel auf "aus" als Wahl des Nutzers: "an" schreiben wir selbst (bei der
/// Übernahme, nach Explorer-Neustarts), und Explorer tut das mitunter
/// verzögert. Einschalten geht dann über das Kontextmenü der Leiste.
pub(super) fn autohide_wanted() -> bool {
    let reg = crate::display::autohide();
    let now: u8 = if reg { 2 } else { 1 };
    let seen = AUTOHIDE_SEEN.swap(now, Ordering::Relaxed);
    if seen == 2 && now == 1 && crate::shell::active() {
        crate::util::log("Taskleiste automatisch ausblenden in Windows abgeschaltet");
        crate::shell::remember_autohide(false);
        // Explorer hat die Einstellung damit auch für seine versteckte Leiste
        // übernommen und reservierte wieder Platz. Zurück auf Ausblenden (wie
        // bei der Übernahme) – das zählt nicht als Nutzerwahl (siehe oben).
        unsafe { crate::shell::force_autohide() };
    }
    crate::shell::remembered_autohide().unwrap_or(reg)
}

/// Windows-Einstellung "automatisch ausblenden" übernehmen. Beim Umschalten
/// melden sich alle Leisten neu als AppBar an: Das hebt die Platzreservierung
/// auf bzw. setzt sie neu (`dock`).
pub(super) unsafe fn sync_autohide() {
    let on = autohide_wanted();
    if AUTOHIDE.swap(on, Ordering::Relaxed) == on {
        return;
    }
    crate::util::log(&format!("Automatisch ausblenden: {}", if on { "an" } else { "aus" }));
    crate::preview::hide();
    crate::tooltip::hide();
    for b in all_bars() {
        let mut abd = appbar_data(b);
        SHAppBarMessage(ABM_REMOVE, &mut abd);
        SHAppBarMessage(ABM_NEW, &mut abd);
        set_pos(b);
    }
    // Explorer zeigt seine Leiste beim Umstellen gern wieder an.
    crate::shell::ensure_hidden();
    crate::glow::sync();
    SetTimer(self::hwnd(), TIMER_REFIT, 500, None);
}

/// Leiste für automatisches Ausblenden andocken: Lage merken, an die
/// aktuelle Gleitposition legen, Zeitgeber starten.
pub(super) unsafe fn dock_autohide(hwnd: HWND, full: RECT) {
    let now = Instant::now();
    SLIDES.with(|s| {
        let mut s = s.borrow_mut();
        let sl = s.entry(hwnd as isize).or_insert(Slide { full, shown: 1.0, show: true, last_want: now, last_step: now, moving: false, applied: -1 });
        sl.full = full;
        sl.applied = -1;
    });
    apply_slide(hwnd);
    SetTimer(hwnd, TIMER_AUTOHIDE, POLL_MS, None);
}

/// Lage der Leiste bei sichtbarer Dicke `vis`: um den Rest zum Rand hin verschoben.
pub(super) fn slid_rect(full: RECT, edge: crate::display::Edge, vis: i32) -> RECT {
    use crate::display::Edge;
    let t = if edge.vertical() { full.right - full.left } else { full.bottom - full.top };
    let d = (t - vis).max(0);
    let (dx, dy) = match edge {
        Edge::Bottom => (0, d),
        Edge::Top => (0, -d),
        Edge::Left => (-d, 0),
        Edge::Right => (d, 0),
    };
    RECT { left: full.left + dx, top: full.top + dy, right: full.right + dx, bottom: full.bottom + dy }
}

/// Sichtbarer Teil (Fensterkoordinaten) einer Leiste der Größe `w` × `h` bei Dicke `vis`.
pub(super) fn visible_part(edge: crate::display::Edge, w: i32, h: i32, vis: i32) -> RECT {
    use crate::display::Edge;
    match edge {
        Edge::Bottom => RECT { left: 0, top: 0, right: w, bottom: vis },
        Edge::Top => RECT { left: 0, top: h - vis, right: w, bottom: h },
        Edge::Left => RECT { left: w - vis, top: 0, right: w, bottom: h },
        Edge::Right => RECT { left: 0, top: 0, right: vis, bottom: h },
    }
}

/// Sichtbare Dicke bei Fortschritt `shown` (0..1), weich beschleunigt und gebremst.
pub(super) fn slide_thickness(t: i32, shown: f32) -> i32 {
    let p = shown.clamp(0.0, 1.0);
    let e = p * p * (3.0 - 2.0 * p);
    let strip = STRIP.min(t);
    strip + ((t - strip) as f32 * e).round() as i32
}

/// Leiste an ihre Gleitposition legen (nur wenn sie sich geändert hat).
pub(super) unsafe fn apply_slide(hwnd: HWND) {
    let edge = crate::display::edge();
    let Some((full, vis)) = SLIDES.with(|s| {
        let mut s = s.borrow_mut();
        let sl = s.get_mut(&(hwnd as isize))?;
        let t = if edge.vertical() { sl.full.right - sl.full.left } else { sl.full.bottom - sl.full.top };
        let vis = slide_thickness(t, sl.shown);
        if vis == sl.applied {
            return None;
        }
        sl.applied = vis;
        Some((sl.full, vis))
    }) else {
        return;
    };
    let (w, h) = (full.right - full.left, full.bottom - full.top);
    let r = slid_rect(full, edge, vis);
    let t = if edge.vertical() { w } else { h };
    SetWindowPos(hwnd, null_mut(), r.left, r.top, w, h, SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER);
    if vis >= t {
        SetWindowRgn(hwnd, null_mut(), 1);
    } else {
        let p = visible_part(edge, w, h, vis);
        // Die Region gehört danach dem System.
        SetWindowRgn(hwnd, CreateRectRgn(p.left, p.top, p.right, p.bottom), 1);
    }
}

/// Ganz eingeblendet (oder gar nicht automatisch ausgeblendet)? Leuchtrand
/// und Popups gehören nur an eine vollständig sichtbare Leiste.
pub fn fully_shown(h: HWND) -> bool {
    SLIDES.with(|s| s.borrow().get(&(h as isize)).map(|sl| sl.shown >= 1.0)).unwrap_or(true)
}

/// Angedockte Lage einer Leiste in Bildschirmkoordinaten – auch wenn sie
/// gerade ausgeblendet ist. Popups richten sich danach aus.
pub unsafe fn docked_rect(h: HWND) -> RECT {
    if let Some(full) = SLIDES.with(|s| s.borrow().get(&(h as isize)).map(|sl| sl.full)) {
        return full;
    }
    let mut r: RECT = zeroed();
    GetWindowRect(h, &mut r);
    r
}

/// "Animationseffekte" in Windows eingeschaltet?
pub(super) fn animations_enabled() -> bool {
    let mut on: BOOL = 1;
    unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, &mut on as *mut BOOL as *mut c_void, 0) };
    on != 0
}

/// Start, Schnelleinstellungen, Kalender und Tray-Überlauf schließen.
pub(super) unsafe fn close_popups() {
    let start = crate::start::hwnd();
    if !start.is_null() && IsWindowVisible(start) != 0 {
        crate::start::toggle(false);
    }
    if crate::quick::visible() {
        crate::quick::toggle();
    }
    if crate::calendar::visible() {
        crate::calendar::toggle();
    }
    tray::hide_overflow();
}

/// Ein Popup der Leiste ist offen (Start, Kalender, Schnelleinstellungen,
/// Überlauf, Menü).
pub(super) unsafe fn popup_open() -> bool {
    let start = crate::start::hwnd();
    (!start.is_null() && IsWindowVisible(start) != 0) || crate::calendar::visible() || crate::quick::visible() || tray::overflow_visible() || menus::menu_open()
}

/// Gibt es gerade einen Grund, diese Leiste zu zeigen? (Grund, Maus darauf)
pub(super) unsafe fn wants_shown(hwnd: HWND) -> (bool, bool) {
    if IsWindowVisible(hwnd) == 0 {
        return (false, false);
    }
    // Maus auf dem sichtbaren Teil: dem Streifen bzw. der Leiste.
    let mut pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut pt);
    let mut r: RECT = zeroed();
    GetWindowRect(hwnd, &mut r);
    let m = monitor_rect(hwnd, false);
    let mut vis: RECT = zeroed();
    if IntersectRect(&mut vis, &r, &m) != 0 && PtInRect(&vis, pt) != 0 {
        return (true, true);
    }
    // Popups öffnen sich an der zuletzt benutzten Leiste.
    if hwnd == anchor() && popup_open() {
        return (true, false);
    }
    let me = hwnd == self::hwnd();
    let other = with(|s| {
        // Ziehen, Tastaturfokus (Win+T), Vorschau dieser Leiste.
        s.drag.is_some()
            || (me && s.kb_focus.is_some())
            || (s.hover_hwnd == hwnd && crate::preview::visible())
            // Eine App blinkt (nur Fenster mit Button, wie beim Pulsieren).
            || s.groups.iter().any(|g| s.attention_of(&g.windows).is_some())
    })
    .unwrap_or(false);
    (other, false)
}

/// Nächster Abfrage-Abstand beim automatischen Ausblenden (0 = keiner):
/// im Bildtakt beim Gleiten; keiner, wenn die Leiste ganz weg ist (die Maus
/// auf dem Streifen und Ereignisse wecken sie) oder die Maus auf ihr ruht
/// (WM_MOUSELEAVE weckt); sonst langsam, bis der Grund zum Zeigen endet.
pub(super) fn autohide_interval(moving: bool, shown: f32, want: bool, cursor: bool) -> u32 {
    if moving {
        FRAME_MS
    } else if shown <= 0.0 && !want {
        0
    } else if cursor {
        0
    } else if want {
        HOLD_MS
    } else {
        POLL_MS
    }
}

/// Ein Grund zum Zeigen ist entstanden (Blinken, Popup, Win+T): alle
/// ausgeblendeten Leisten prüfen ihn sofort.
pub unsafe fn autohide_wake() {
    if !autohide_on() {
        return;
    }
    for b in all_bars() {
        if !b.is_null() {
            autohide_tick(b);
        }
    }
}

/// Wie `autohide_wake`, aber erst nach der laufenden Nachricht – ein Popup,
/// das gerade auf- oder zugeht, ist dann schon sichtbar bzw. weg.
pub unsafe fn autohide_wake_later() {
    if autohide_on() {
        PostMessageW(self::hwnd(), WM_BAR_AUTOHIDE, 0, 0);
    }
}

/// Die Maus hat die Leiste gerade verlassen: Verzögerung ab jetzt, dann weg.
pub(super) unsafe fn autohide_left(hwnd: HWND) {
    if !autohide_on() {
        return;
    }
    SLIDES.with(|s| {
        if let Some(sl) = s.borrow_mut().get_mut(&(hwnd as isize)) {
            if sl.show {
                sl.last_want = Instant::now();
            }
        }
    });
    autohide_tick(hwnd);
}

/// Ein Schritt: Gründe prüfen, Ziel setzen, ein Stück gleiten.
pub(super) unsafe fn autohide_tick(hwnd: HWND) {
    if !autohide_on() {
        KillTimer(hwnd, TIMER_AUTOHIDE);
        return;
    }
    let (want, cursor) = wants_shown(hwnd);
    let animate = animations_enabled();
    let was_full = fully_shown(hwnd);
    let Some((moving, hiding, shown)) = SLIDES.with(|s| {
        let mut s = s.borrow_mut();
        let sl = s.get_mut(&(hwnd as isize))?;
        let now = Instant::now();
        if want {
            sl.last_want = now;
            sl.show = true;
        } else if now.duration_since(sl.last_want).as_millis() >= HIDE_DELAY_MS {
            sl.show = false;
        }
        let target = if sl.show { 1.0 } else { 0.0 };
        // Aus dem Ruhezustand heraus nicht gleich den ganzen Abfrage-Abstand aufholen.
        let dt = if sl.moving { now.duration_since(sl.last_step).as_secs_f32().min(0.05) } else { FRAME_MS as f32 / 1000.0 };
        sl.last_step = now;
        let step = if animate { dt / SLIDE_S } else { 1.0 };
        sl.shown = if sl.shown < target { (sl.shown + step).min(target) } else { (sl.shown - step).max(target) };
        sl.moving = sl.shown != target;
        Some((sl.moving, !sl.show, sl.shown))
    }) else {
        KillTimer(hwnd, TIMER_AUTOHIDE);
        return;
    };
    if hiding && was_full {
        crate::tooltip::hide();
    }
    apply_slide(hwnd);
    if was_full != fully_shown(hwnd) {
        // Während des Gleitens wird WM_DPICHANGED ignoriert. Hat sich die
        // Skalierung des eigenen Monitors inzwischen wirklich geändert, jetzt
        // nachholen.
        if !was_full && hwnd == self::hwnd() && with(|s| s.dpi) != Some(monitor_dpi(hwnd)) {
            set_pos(hwnd);
            refresh(hwnd, None);
        }
        crate::glow::sync();
    }
    // Maus auf der Leiste zählt nur als Wecker, wenn ihr Verlassen gemeldet
    // wird (nicht z. B. beim Ziehen von Dateien – dann weiter nachsehen).
    let tracked = cursor && with(|s| s.tracking == hwnd).unwrap_or(false);
    let ms = autohide_interval(moving, shown, want, tracked);
    if ms == 0 {
        KillTimer(hwnd, TIMER_AUTOHIDE);
    } else {
        SetTimer(hwnd, TIMER_AUTOHIDE, ms, None);
    }
}

/// Nach dem Umschalten: maximierte Fenster an den Arbeitsbereich anpassen –
/// in beide Richtungen (ohne Reservierung dürfen sie bis an den Rand).
pub(super) unsafe fn refit_maximized(bar: HWND) {
    use crate::display::Edge;
    let edge = crate::display::edge();
    let work = monitor_rect(bar, true);
    let mut windows: Vec<HWND> = Vec::new();
    EnumWindows(Some(enum_cb), &mut windows as *mut _ as LPARAM);
    for h in windows {
        if IsZoomed(h) == 0 || !same_monitor(h, bar) || (borderless(h) && covers_monitor(h)) {
            continue;
        }
        let mut r: RECT = zeroed();
        GetWindowRect(h, &mut r);
        let border = if edge.vertical() { r.bottom - work.bottom } else { work.left - r.left }.max(0);
        let mut fixed = r;
        match edge {
            Edge::Bottom => fixed.bottom = work.bottom + border,
            Edge::Top => fixed.top = work.top - border,
            Edge::Left => fixed.left = work.left - border,
            Edge::Right => fixed.right = work.right + border,
        }
        if same_rect(&fixed, &r) {
            continue;
        }
        SetWindowPos(h, null_mut(), fixed.left, fixed.top, fixed.right - fixed.left, fixed.bottom - fixed.top, SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS);
    }
}

/// Zweitleiste an die eingestellte Kante ihres Monitors legen.
pub(super) unsafe fn set_pos_secondary(hwnd: HWND) {
    crate::util::log("Zweitleiste neu angedockt");
    dock(hwnd, bar_dpi(hwnd));
}

/// Seite des Arbeitsbereichs, die eine Leiste an `edge` begrenzt, und die
/// Innenkante der Leiste dort (bis wohin Fenster reichen dürfen).
pub(super) fn work_side(work: &RECT, edge: crate::display::Edge) -> i32 {
    use crate::display::Edge;
    match edge {
        Edge::Bottom => work.bottom,
        Edge::Top => work.top,
        Edge::Left => work.left,
        Edge::Right => work.right,
    }
}

pub(super) fn set_work_side(work: &mut RECT, edge: crate::display::Edge, v: i32) {
    use crate::display::Edge;
    match edge {
        Edge::Bottom => work.bottom = v,
        Edge::Top => work.top = v,
        Edge::Left => work.left = v,
        Edge::Right => work.right = v,
    }
}

pub(super) fn inner_side(bar: &RECT, edge: crate::display::Edge) -> i32 {
    use crate::display::Edge;
    match edge {
        Edge::Bottom => bar.top,
        Edge::Top => bar.bottom,
        Edge::Left => bar.right,
        Edge::Right => bar.left,
    }
}

/// Reicht der Arbeitsbereich an dieser Kante weiter als `v` (Richtung Rand)?
pub(super) fn beyond(side: i32, v: i32, edge: crate::display::Edge) -> bool {
    use crate::display::Edge;
    match edge {
        Edge::Bottom | Edge::Right => side > v,
        Edge::Top | Edge::Left => side < v,
    }
}

/// Arbeitsbereich-Kante, die wir selbst gesetzt haben, je Monitor (mit der
/// Kante der Leiste). Nur diesen Wert passen wir später auch in die andere
/// Richtung an (z. B. kleinere Skalierung → schmalere Leiste); einen Bereich,
/// den jemand anderes reserviert hat (eine weitere AppBar), lassen wir in Ruhe.
/// Zieht die Leiste an eine andere Kante, geben wir den alten Platz frei.
pub(super) static SET_BY_US: std::sync::Mutex<Vec<(isize, crate::display::Edge, i32)>> = std::sync::Mutex::new(Vec::new());

pub(super) fn set_by_us(mon: isize) -> Option<(crate::display::Edge, i32)> {
    SET_BY_US.lock().ok()?.iter().find(|e| e.0 == mon).map(|e| (e.1, e.2))
}

pub(super) fn remember_set(mon: isize, value: Option<(crate::display::Edge, i32)>) {
    if let Ok(mut v) = SET_BY_US.lock() {
        v.retain(|e| e.0 != mon);
        if let Some((edge, side)) = value {
            v.push((mon, edge, side));
        }
    }
}

/// Zählt Korrekturen des Arbeitsbereichs; mehr als 3 in 10 s heißt, Explorer
/// hält dagegen – dann 5 Minuten keine Korrekturen. `true` = jetzt nicht setzen.
pub(super) fn fighting_explorer() -> bool {
    static STATE: std::sync::Mutex<(u64, u32, u64)> = std::sync::Mutex::new((0, 0, 0));
    let now = unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() };
    let Ok(mut s) = STATE.lock() else { return false };
    let (start, count, paused_until) = &mut *s;
    if now < *paused_until {
        return true;
    }
    if now.saturating_sub(*start) > 10_000 {
        *start = now;
        *count = 0;
    }
    *count += 1;
    if *count > 3 {
        *paused_until = now + 300_000;
        crate::util::log("Explorer setzt den Arbeitsbereich immer wieder zurück – Lightbar korrigiert 5 Minuten lang nicht");
        return true;
    }
    false
}

/// Die Leiste muss ihren Platz auch wirklich vom Arbeitsbereich abziehen,
/// sonst legen sich maximierte Fenster darunter. Normalerweise erledigt das
/// Explorer über die AppBar-Anmeldung; hat er es nicht getan (gemeldet auf
/// Systemen mit mehreren Bildschirmen), setzen wir den Arbeitsbereich dieses
/// Monitors selbst.
pub(super) unsafe fn ensure_work_area(bar: HWND) {
    // Automatisch ausblenden: Die Leiste beansprucht keinen Platz – was wir
    // selbst abgezogen hatten, zurückgeben.
    if autohide_on() {
        release_work_area(bar);
        return;
    }
    if IsWindowVisible(bar) == 0 {
        return;
    }
    let edge = crate::display::edge();
    let mon = bar_monitor(bar) as isize;
    // Leiste an eine andere Kante gezogen: unseren alten Platz zuerst freigeben.
    if set_by_us(mon).is_some_and(|(e, _)| e != edge) {
        release_work_area(bar);
    }
    let mut br: RECT = zeroed();
    GetWindowRect(bar, &mut br);
    let mut work = monitor_rect(bar, true);
    let inner = inner_side(&br, edge);
    let side = work_side(&work, edge);
    let too_big = beyond(side, inner, edge);
    let ours_too_small = side != inner && !too_big && set_by_us(mon) == Some((edge, side));
    if too_big || ours_too_small {
        // Notbremse: Setzt Explorer den Bereich immer wieder zurück, entsteht ein
        // Hin und Her (Fenster springen, der Bildschirm flackert). Dann lieber
        // 5 Minuten stillhalten.
        if fighting_explorer() {
            return;
        }
        set_work_side(&mut work, edge, inner);
        set_work_area(work);
        remember_set(mon, Some((edge, inner)));
        // Explorer hat den Platz der Leiste nicht reserviert. Höchstens einmal pro
        // Minute protokollieren, falls er immer wieder dagegenhält.
        static LAST_LOG: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let t = windows_sys::Win32::System::SystemInformation::GetTickCount64();
        if t.saturating_sub(LAST_LOG.swap(t, Ordering::Relaxed)) > 60_000 {
            crate::util::log(&format!("Arbeitsbereich korrigiert ({edge:?}): reichte bis {side}, Leiste beginnt bei {inner}"));
        }
        fit_maximized(bar);
    }
}

/// Arbeitsbereich setzen, ohne WM_SETTINGCHANGE zu verschicken.
/// Mit SPIF_SENDCHANGE rechnet Explorer daraufhin neu, setzt den Bereich
/// zurück, wir setzen ihn wieder … – er sprang im Halbsekundentakt, und weil
/// die Meldung synchron an alle Fenster geht, hing die Leiste dabei an
/// Explorer bzw. PowerToys FancyZones fest (kein WM_PAINT, unsichtbar).
/// Maximierte Fenster passt `fit_maximized` an.
pub(super) unsafe fn set_work_area(mut work: RECT) {
    SystemParametersInfoW(SPI_SETWORKAREA, 0, &mut work as *mut RECT as *mut c_void, 0);
}

/// Den Platz, den wir auf dem Monitor dieser Leiste selbst reserviert hatten,
/// wieder freigeben (Zweitleiste entfernt, Leiste an andere Kante gezogen).
pub(super) unsafe fn release_work_area(bar: HWND) {
    let mut work = monitor_rect(bar, true);
    let m = monitor_rect(bar, false);
    let mon = bar_monitor(bar) as isize;
    // Nur zurückgeben, was wir selbst gesetzt haben (die Leiste kann beim
    // Abstecken eines Monitors schon woanders hingeschoben worden sein).
    if let Some((edge, side)) = set_by_us(mon) {
        if work_side(&work, edge) == side {
            set_work_side(&mut work, edge, work_side(&m, edge));
            set_work_area(work);
        }
        remember_set(mon, None);
    }
}

/// Leisten an die neue Kante ziehen (Position in Windows geändert).
pub(super) unsafe fn relocate() {
    crate::util::log(&format!("Taskleistenposition: {:?}", crate::display::edge()));
    crate::preview::hide();
    crate::tooltip::hide();
    tray::hide_overflow();
    set_pos(self::hwnd());
    sync_monitors();
}

/// Taskleisten-Einstellungen von Windows neu lesen und anwenden: Ausrichtung,
/// Bildschirme, Position und automatisches Ausblenden. Zieht die Leiste an eine andere Kante, legen sich
/// alle Leisten neu an (Platz, Arbeitsbereich, maximierte Fenster, Leuchtrand).
pub(super) unsafe fn apply_taskbar_settings() {
    let moved = crate::display::reload();
    sync_autohide();
    sync_transparency();
    if moved {
        relocate();
    }
    // Kleinere Schaltflächen an/aus (zählt bei Größe "Automatisch"): andere
    // Dicke, Schrift und Symbolgröße. Zweitleisten dockt `sync_monitors` an.
    reset_fonts();
    if !moved && !docked_correctly(self::hwnd()) {
        set_pos(self::hwnd());
        refresh(self::hwnd(), None);
    }
    // Sekunden an/aus: Uhr-Takt neu stellen.
    schedule_clock(self::hwnd());
    sync_monitors();
    for b in all_bars() {
        InvalidateRect(b, null(), 0);
    }
}

/// Zweitleisten an die aktuelle Monitor-Anordnung anpassen: neue Monitore
/// bekommen eine Leiste (wenn gewünscht, siehe `display`), entfernte oder
/// abgewählte verlieren ihre, vorhandene werden neu ausgerichtet.
pub unsafe fn sync_monitors() {
    let mut monitors: Vec<(HMONITOR, RECT)> = crate::display::list()
        .into_iter()
        .filter(|m| !m.primary && crate::display::wanted(m))
        .map(|m| (m.handle, m.rect))
        .collect();
    let existing = secondaries();
    let mut keep = Vec::new();
    for h in existing {
        // Ausgeblendete Leisten nach ihrer angedockten Lage zuordnen. NULL statt
        // NEAREST: Ist ihr Monitor abgesteckt, soll die Leiste verschwinden.
        let full = SLIDES.with(|s| s.borrow().get(&(h as isize)).map(|sl| sl.full));
        let mon = match full {
            Some(full) => MonitorFromRect(&full, MONITOR_DEFAULTTONULL),
            None => MonitorFromWindow(h, MONITOR_DEFAULTTONULL),
        };
        if let Some(i) = monitors.iter().position(|(m, _)| *m == mon) {
            monitors.remove(i);
            // Nur neu andocken, wenn die Leiste wirklich falsch liegt. Jedes
            // Neu-Andocken (ABM_QUERYPOS/SETPOS) kann Explorer auf einen leicht
            // verschobenen Platz setzen – und `sync_monitors` läuft bei vielen
            // Einstellungs-Meldungen, nicht nur bei Bildschirm-Änderungen.
            if !docked_correctly(h) {
                set_pos_secondary(h);
            }
            keep.push(h as isize);
        } else {
            DestroyWindow(h);
        }
    }
    let inst = windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(null());
    for (_, rect) in monitors {
        if let Some(h) = create_secondary(inst, rect) {
            keep.push(h as isize);
        }
    }
    if let Ok(mut v) = SECONDARY.lock() {
        *v = keep;
    }
    sync_transparency();
    crate::glow::sync();
}

pub(super) unsafe fn create_secondary(inst: HINSTANCE, rect: RECT) -> Option<HWND> {
    let class = w16("LightbarSecondary");
    // Mehrfaches Registrieren schlägt nur fehl, schadet aber nicht.
    register_class(inst, &class, Some(wndproc), CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS);
    // Gleich auf dem Zielmonitor anlegen, damit MonitorFromWindow stimmt.
    let hwnd = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
        class.as_ptr(),
        w16("Lightbar").as_ptr(),
        WS_POPUP,
        rect.left,
        rect.bottom - 1,
        1,
        1,
        null_mut(),
        null_mut(),
        inst,
        null(),
    );
    if hwnd.is_null() {
        return None;
    }
    let mut abd = appbar_data(hwnd);
    SHAppBarMessage(ABM_NEW, &mut abd);
    set_pos_secondary(hwnd);
    ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    ensure_work_area(hwnd);
    dragdrop::register(hwnd);
    Some(hwnd)
}

/// Sekundentakt der Hauptleiste für die Zweitleisten: maximierte Fenster
/// kürzen und bei Vollbild auf ihrem Monitor aus-/einblenden.
pub(super) unsafe fn tick_secondaries() {
    for h in secondaries() {
        ensure_work_area(h);
        fit_maximized(h);
    }
    secondaries_fullscreen();
    // Diashow-Hintergrund: neues Bild → Blur-Aufnahme erneuern und neu zeichnen.
    if crate::settings::get().transparency > 0 && glass::refresh_wallpaper_if_changed() {
        for b in all_bars() {
            InvalidateRect(b, null(), 0);
        }
    }
}

/// Zweitleisten bei Vollbild auf ihrem Monitor aus- bzw. wieder einblenden.
/// Prüft zuerst das Vordergrundfenster; sonst alle Fenster (Video ohne Fokus).
pub(super) unsafe fn secondaries_fullscreen() {
    let mut changed = false;
    for h in secondaries() {
        let full = fullscreen_on(h);
        let visible = IsWindowVisible(h) != 0;
        if full && visible {
            ShowWindow(h, SW_HIDE);
            SetTimer(self::hwnd(), TIMER_FULL, 1000, None);
            changed = true;
        } else if !full && !visible {
            SetWindowPos(h, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
            changed = true;
        }
    }
    if changed {
        crate::glow::sync();
    }
}
