//! Die Leiste selbst: AppBar am unteren Rand, Fensterliste über den Shell-Hook,
//! angeheftete Apps, Infobereich, Status-Symbole, Uhr – doppelt gepuffert in GDI.
//!
//! Die Fensterklasse heißt "Shell_TrayWnd": So finden Apps (Shell_NotifyIcon)
//! und Tools, die nach "der Taskleiste" suchen, unsere statt Explorers.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::sync::atomic::{ AtomicPtr, Ordering };
use std::time::Instant;

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::status::{self, Status};
use crate::tray::{self, Click};
use crate::util::*;

#[cfg(test)]
mod tests;

mod wndproc;
pub use wndproc::*;

mod appbar;
use appbar::*;

mod uia;
pub use uia::*;

mod fullscreen;
pub use fullscreen::*;

mod animation;
use animation::*;

mod apps;
pub use apps::*;

mod monitors;
pub use monitors::*;

mod menu;
use menu::*;

mod paint;
use paint::*;

mod layout;
use layout::*;

// Gleit-Zustand der automatisch ausblendenden Leiste je Fenster.
thread_local! {
    /// Pulsierte beim letzten Animationsschritt ein Button?
    static PULSING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Was die Zweitleisten zuletzt gezeigt haben: Fingerabdruck des
    /// gemeinsamen Zustands und Uhrzeit (siehe `secondary_signature`).
    static SECONDARY_SEEN: std::cell::Cell<(u64, u64)> = const { std::cell::Cell::new((0, 0)) };
}

thread_local! {
    static SLIDES: RefCell<HashMap<isize, Slide>> = RefCell::new(HashMap::new());
}

// Maße in logischen Pixeln (96 DPI), werden pro Monitor-DPI skaliert.
const BAR_H: i32 = 48;
/// Breite einer Leiste am linken oder rechten Rand.
const BAR_W_V: i32 = 72;
const BTN_W: i32 = 44;
const BTN_H: i32 = 40;
const BTN_GAP: i32 = 4;
const ICON: i32 = 24;
/// Rand der Uhr je Seite (innerhalb der Hover-Fläche) und Abstand zur
/// Desktop-Ecke – wie bei Windows knapp.
const CLOCK_PAD: i32 = 4;
const CLOCK_EDGE_GAP: i32 = 2;
/// Uhrbreite, wenn es zu eng wird (sehr schmale Leiste), bei Schrift 12 px.
const CLOCK_W: i32 = 84;
const TRAY_W: i32 = 28;
const TRAY_ICON: i32 = 16;
const STATUS_GLYPH_W: i32 = 26;
const DESKTOP_W: i32 = 8;
/// Eingabesprache ("DEU"): Breite waagerecht, Höhe senkrecht.
const KBD_W: i32 = 40;
const KBD_H_V: i32 = 40;

// WM_APP statt WM_USER: Fremde Tools schicken Shell_TrayWnd eigene WM_USER-Nachrichten.
const WM_APPBAR: u32 = WM_APP + 1;
const WM_MOUSELEAVE: u32 = 0x02A3;
const TIMER_TICK: usize = 1;
const TIMER_TIP: usize = 2;
const TIMER_ANIM: usize = 3;
const TIMER_CPU: usize = 5;
const TIMER_SLOW: usize = 6;
const TIMER_REFRESH: usize = 7;
/// Solange eine Leiste wegen Vollbild ausgeblendet ist: prüfen, ob es noch eins ist
/// (Vollbild kann enden, ohne dass das Vordergrundfenster wechselt).
const TIMER_FULL: usize = 8;
/// Kurz nach einer fremden Änderung des Arbeitsbereichs: unseren Platz prüfen.
const TIMER_WORKAREA: usize = 9;
/// Einmal kurz nach der Übernahme: Explorer blendet seine Leiste beim Wechsel
/// auf "automatisch ausblenden" selbst wieder ein.
const TIMER_REHIDE: usize = 10;
/// Automatisch ausblenden: je Leiste Maus, Popups und Blinken prüfen
/// (beim Gleiten im Bildtakt).
const TIMER_AUTOHIDE: usize = 11;
/// Kurz nach dem Umschalten von "automatisch ausblenden": maximierte Fenster
/// an den neuen Arbeitsbereich anpassen.
const TIMER_REFIT: usize = 12;
/// Eingabesprache prüfen (Win+Leertaste, Alt+Umschalt melden sich nicht bei uns).
const TIMER_KBD: usize = 13;
/// Sicherheitsnetz: Layoutwechsel melden Vordergrundwechsel und Tastaturhook
/// (Win+Leertaste, Alt/Strg+Umschalt); was anders umschaltet (Sprachleiste,
/// Apps selbst), fällt spätestens hier auf.
const KBD_POLL_MS: u32 = 2000;
/// Netzwerkmeldungen bündeln: erst nach dieser Ruhe Status (und WLAN) neu lesen.
const TIMER_NET: usize = 14;
const NET_DEBOUNCE_MS: u32 = 400;
/// Audiogeräte-Meldungen (Bluetooth verbindet: mehrere hintereinander) bündeln.
const TIMER_AUDIO: usize = 15;
const AUDIO_DEBOUNCE_MS: u32 = 300;

/// Energieeinstellung "Bildschirm an/aus" (GUID_CONSOLE_DISPLAY_STATE).
const GUID_CONSOLE_DISPLAY_STATE: windows_sys::core::GUID = windows_sys::core::GUID::from_u128(0x6fe69556_704a_47a0_8f24_c28d936fda47);
/// Anmeldung für die Meldung oben (zum Abmelden beim Beenden).
static DISPLAY_NOTIFY: AtomicPtr<c_void> = AtomicPtr::new(null_mut());

fn guid_eq(a: &windows_sys::core::GUID, b: &windows_sys::core::GUID) -> bool {
    a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
}

/// Explorers Leiste kurz nach der Übernahme noch einmal ausblenden.
pub unsafe fn schedule_rehide() {
    SetTimer(hwnd(), TIMER_REHIDE, 3000, None);
}
pub const WM_BAR_WINX: u32 = WM_APP + 30;
pub const WM_BAR_NUM: u32 = WM_APP + 31;
pub const WM_BAR_QUICK: u32 = WM_APP + 32;
const WM_BAR_USAGE: u32 = WM_APP + 33;
const WM_BAR_INVOKE: u32 = WM_APP + 34;
pub const WM_BAR_FOCUS: u32 = WM_APP + 35;
/// Lautstärke/Netz/Akku geändert (gepostet aus status).
pub const WM_BAR_STATUS: u32 = WM_APP + 36;
const WM_BAR_EVENT: u32 = WM_APP + 37;
/// Taskleisten-Einstellungen in der Registry geändert (siehe `display::watch`).
const WM_BAR_SETTINGS: u32 = WM_APP + 39;
/// Win+Umschalt+Zahl: neue Instanz der n-ten App (wParam = n).
pub const WM_BAR_NUM_NEW: u32 = WM_APP + 50;
/// Win+Strg+Zahl: zuletzt aktives Fenster der n-ten App.
pub const WM_BAR_NUM_LAST: u32 = WM_APP + 51;
/// Win+Alt+Zahl: Sprungliste der n-ten App öffnen.
pub const WM_BAR_NUM_JUMP: u32 = WM_APP + 52;
/// Win+B: Tastaturfokus in den Infobereich.
pub const WM_BAR_TRAYFOCUS: u32 = WM_APP + 53;
/// Tastenkürzel für Layoutwechsel gedrückt (aus dem Tastaturhook): nachsehen.
pub const WM_BAR_KBD: u32 = WM_APP + 56;
/// Automatisch ausblenden: Gründe zum Zeigen jetzt prüfen (nach Popups).
const WM_BAR_AUTOHIDE: u32 = WM_APP + 55;
/// Hervorhebung der Tray-Icons in der Registry geändert (`tray::watch_promoted`).
const WM_BAR_TRAYPREFS: u32 = WM_APP + 54;
const USAGE_W: i32 = 236;
const TASKMGR_W: i32 = 40;
const VK_KEY_D: VIRTUAL_KEY = 0x44;

#[derive(Clone, Copy, PartialEq)]
enum Hit {
    None,
    Start,
    Task(usize),
    Tray(usize),
    Chevron,
    /// Suche und Aufgabenansicht (wie in Windows eingeschaltet).
    Search,
    TaskView,
    /// "…": Apps, für die in der Leiste kein Platz mehr ist.
    More,
    /// Eingabesprache ("DEU" / "ENG").
    Kbd,
    Status,
    Clock,
    Desktop,
    Usage,
    TaskMgr,
}

#[derive(Clone)]
struct Drag {
    slot: String,
    /// Mausposition entlang der Leiste (Client-x, senkrecht Client-y): beim
    /// Drücken und jetzt.
    start: i32,
    pos: i32,
    /// Erst ab ein paar Pixeln Bewegung wird aus dem Klick ein Ziehen.
    active: bool,
}

/// Koordinate entlang der Leiste: x bei waagerechter, y bei senkrechter Leiste.
fn along(vertical: bool, x: i32, y: i32) -> i32 {
    if vertical { y } else { x }
}

/// Anfang (links bzw. oben) eines Rechtecks entlang der Leiste.
fn lead(vertical: bool, r: &RECT) -> i32 {
    if vertical { r.top } else { r.left }
}

/// Mitte eines Rechtecks entlang der Leiste.
fn mid(vertical: bool, r: &RECT) -> i32 {
    if vertical { (r.top + r.bottom) / 2 } else { (r.left + r.right) / 2 }
}

/// Rechteck um `d` entlang der Leiste verschoben.
fn shifted(vertical: bool, r: &RECT, d: i32) -> RECT {
    if vertical {
        RECT { top: r.top + d, bottom: r.bottom + d, ..*r }
    } else {
        RECT { left: r.left + d, right: r.right + d, ..*r }
    }
}

/// Neuer Platz des gezogenen Buttons `cur`: so viele andere Buttons, wie ihre
/// Mitte vor dem Zeiger (`pos`, entlang der Leiste) liegt.
fn drop_index(tasks: &[RECT], vertical: bool, cur: usize, pos: i32) -> usize {
    tasks.iter().enumerate().filter(|(i, r)| *i != cur && mid(vertical, r) < pos).count()
}

/// Innenkante der Leiste (Breite × Höhe `w` × `h`, Client-Koordinaten), die zum
/// Bildschirm zeigt: dort sitzt die feine Trennlinie, `t` Pixel stark.
fn inner_edge(edge: crate::display::Edge, w: i32, h: i32, t: i32) -> RECT {
    use crate::display::Edge;
    match edge {
        Edge::Bottom => RECT { left: 0, top: 0, right: w, bottom: t },
        Edge::Top => RECT { left: 0, top: h - t, right: w, bottom: h },
        Edge::Left => RECT { left: w - t, top: 0, right: w, bottom: h },
        Edge::Right => RECT { left: 0, top: 0, right: t, bottom: h },
    }
}

/// Ein Button: alle Fenster einer App (wie bei Windows 11 gruppiert).
#[derive(Clone)]
struct Group {
    /// Fester Platz in der Reihenfolge: Anheft-Eintrag bei angehefteten Apps,
    /// sonst der Gruppenschlüssel. Bleibt gleich, wenn eine angeheftete App
    /// ein Fenster öffnet (und ihr Schlüssel z. B. zur AppUserModelID wird).
    slot: String,
    /// "aumid:<AppUserModelID>" oder "exe:<pfad>" – Gruppier- und Anheft-Schlüssel.
    key: String,
    /// Kleingeschriebener exe-Pfad, soweit ermittelbar.
    exe: Option<String>,
    /// Offene Fenster in stabiler Reihenfolge; leer = nur angeheftet.
    windows: Vec<HWND>,
    icon: HICON,
    /// Selbst erzeugt und damit unser – muss mit DestroyIcon freigegeben werden.
    owned: bool,
    /// Schlüssel ist eine ausdrücklich am Fenster gesetzte AUMID.
    explicit: bool,
}

/// Was über ein Fenster bekannt ist.
#[derive(Clone)]
struct WinInfo {
    exe: Option<String>,
    /// AUMID aus der Paket-Identität des Prozesses (Terminal, neues Outlook,
    /// Teams …) – hängt am Prozess, ändert sich also nie.
    package: Option<String>,
    /// Ausdrücklich am Fenster gesetzte AUMID; manche Apps setzen sie erst
    /// nach dem Öffnen, deshalb bei jedem Einlesen frisch.
    explicit: Option<String>,
}

/// Gruppenschlüssel wie bei Windows: ausdrückliche AUMID, sonst die des
/// Pakets, sonst die exe.
fn key_of(explicit: Option<&str>, package: Option<&str>, exe: Option<&str>) -> Option<String> {
    explicit.or(package).map(|id| format!("aumid:{id}")).or_else(|| exe.map(exe_key))
}

/// Aufmerksamkeit eines Fensters: Stärke des Pulsierens 0..1, nach etwa
/// sieben Pulsen dauerhaft 1 (wie Windows: erst blinken, dann leuchten).
fn attention_level(elapsed: f32) -> f32 {
    if attention_pulsing(elapsed) {
        0.5 - 0.5 * (elapsed * std::f32::consts::TAU / FLASH_PERIOD).cos()
    } else {
        1.0
    }
}

/// Pulst das Blinken noch (dann muss animiert werden)?
fn attention_pulsing(elapsed: f32) -> bool {
    elapsed < FLASH_PULSES * FLASH_PERIOD
}

const FLASH_PULSES: f32 = 7.0;
/// Dauer eines Pulses in Sekunden.
const FLASH_PERIOD: f32 = 1.0;

struct State {
    dpi: u32,
    /// Größe, in der die gecachten Icons erzeugt wurden.
    icon_px: i32,
    shell_msg: u32,
    created_msg: u32,
    groups: Vec<Group>,
    /// Je Fenster: exe und Paket-AUMID (einmal ermittelt), ausdrückliche AUMID
    /// (bei jedem Einlesen frisch).
    info: HashMap<usize, WinInfo>,
    pins: Vec<String>,
    /// Start-exe zu AUMID-Anheftungen (für Apps außerhalb des App-Katalogs).
    pin_exe: HashMap<String, String>,
    /// Vor Win+T aktives Fenster: Esc gibt ihm den Fokus zurück.
    focus_return: HWND,
    /// Vom Nutzer per Ziehen festgelegte Reihenfolge (Platz-Schlüssel).
    order: Vec<String>,
    /// Laufendes Ziehen eines Buttons.
    drag: Option<Drag>,
    /// Tastaturfokus (Win+T) auf einem Element aus ui_elements.
    kb_focus: Option<usize>,
    status: Option<Status>,
    /// Eingabesprache; `None` bei nur einem Layout (Windows zeigt dann nichts).
    kbd: Option<crate::kbd::Indicator>,
    hover: Hit,
    /// Leiste, über der hover gilt (Haupt- oder Zweitleiste).
    hover_hwnd: HWND,
    /// Leiste, deren Mausverlassen gerade verfolgt wird.
    tracking: HWND,
    /// Eine Vollbild-App ist vorne: Leiste ausgeblendet.
    fullscreen: bool,
    anim: Anim,
    /// Systemlast fürs Task-Manager-Symbol (0..100) und letzte Messwerte.
    cpu: f32,
    ram: f32,
    cpu_times: (u64, u64),
    taskmgr_icon: HICON,
    /// Fenster, die blinken (Aufmerksamkeit wollen), mit Beginn des Blinkens –
    /// bis sie aktiviert werden oder das Blinken beenden.
    attention: Vec<(HWND, Instant)>,
    start: Instant,
}

impl State {
    /// Sekunden, seit eines der Fenster blinkt (das am längsten blinkende).
    fn attention_of(&self, windows: &[HWND]) -> Option<f32> {
        self.attention.iter().filter(|(w, _)| windows.contains(w)).map(|(_, t)| t.elapsed().as_secs_f32()).reduce(f32::max)
    }

    /// Beginn des Blinkens (das am längsten blinkende Fenster).
    fn attention_since(&self, windows: &[HWND]) -> Option<Instant> {
        self.attention.iter().filter(|(w, _)| windows.contains(w)).map(|&(_, t)| t).min()
    }
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

/// Kurzer Zugriff auf den Zustand. Nie über Win32-Aufrufe hinweg halten,
/// die Nachrichten zurück in unsere WndProc schicken können.
fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| {
        let mut g = s.try_borrow_mut().ok()?;
        g.as_mut().map(f)
    })
}

static BAR_HWND: AtomicPtr<c_void> = AtomicPtr::new(null_mut());

pub fn hwnd() -> HWND {
    BAR_HWND.load(Ordering::Relaxed)
}

unsafe extern "system" fn enum_cb(h: HWND, lp: LPARAM) -> BOOL {
    if is_task_window(h) {
        (*(lp as *mut Vec<HWND>)).push(h);
    }
    1
}

#[path = "dragdrop.rs"]
mod dragdrop;

// ---------------------------------------------------------------- Aktionen

fn shorten(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        s.chars().take(max - 1).collect::<String>() + "…"
    }
}

/// Sprache umschalten und sofort übernehmen: Startmenü-Zwischenspeicher neu,
/// alle Leisten und offenen Popups dieses Threads neu zeichnen. Tooltips und
/// Screenreader-Namen werden ohnehin bei Bedarf frisch erzeugt.
unsafe fn set_language(l: crate::i18n::LangSetting) {
    crate::i18n::apply(l);
    crate::util::log(&format!("Sprache: {}", l.key()));
    crate::tooltip::hide();
    crate::start::language_changed();
    for b in all_bars() {
        InvalidateRect(b, null(), 0);
    }
    unsafe extern "system" fn redraw(h: HWND, _: LPARAM) -> BOOL {
        InvalidateRect(h, null(), 0);
        1
    }
    windows_sys::Win32::UI::WindowsAndMessaging::EnumThreadWindows(windows_sys::Win32::System::Threading::GetCurrentThreadId(), Some(redraw), 0);
}

/// Text für den Tooltip über einem Element.
unsafe fn tip_text(hit: Hit) -> String {
    match hit {
        Hit::Start => "Start".into(),
        Hit::Task(i) => match with(|s| s.groups.get(i).cloned()).flatten() {
            Some(g) => group_name(&g),
            None => String::new(),
        },
        Hit::Tray(i) => tray::tip(i),
        Hit::Chevron => t!("Ausgeblendete Symbole anzeigen", "Show hidden icons").into(),
        Hit::More => t!("Weitere Apps", "More apps").into(),
        Hit::Search => t!("Suchen", "Search").into(),
        Hit::TaskView => t!("Aufgabenansicht", "Task view").into(),
        Hit::Kbd => with(|s| s.kbd.as_ref().map(crate::kbd::tooltip)).flatten().unwrap_or_default(),
        Hit::Status => {
            let Some(s) = with(|s| s.status.clone()).flatten() else { return String::new() };
            let net = match &s.net {
                status::Net::Wifi(_, ssid) => tf!("WLAN: {ssid}", "Wi-Fi: {ssid}"),
                status::Net::Wired => t!("Netzwerk: Ethernet, Internetzugriff", "Network: Ethernet, Internet access").into(),
                status::Net::Offline => t!("Nicht verbunden", "Not connected").into(),
            };
            let vol = if s.muted { t!("Lautsprecher: stumm", "Speakers: muted").into() } else { tf!("Lautsprecher: {} %", "Speakers: {}%", (s.volume * 100.0).round()) };
            let mut lines = vec![net, vol];
            if let Some((p, charging)) = s.battery {
                lines.push(tf!("Akku: {p} %{}", "Battery: {p}%{}", if charging { t!(", wird geladen", ", charging") } else { "" }));
            }
            lines.join("\n")
        }
        Hit::Clock => {
            let mut st: SYSTEMTIME = zeroed();
            GetLocalTime(&mut st);
            // Langes Datum im Regionalformat, wie der Tooltip der Windows-Uhr.
            crate::clockfmt::long_date(&st)
        }
        Hit::Desktop => t!("Desktop anzeigen", "Show desktop").into(),
        Hit::TaskMgr => {
            let (cpu, ram) = with(|s| (s.cpu, s.ram)).unwrap_or((0.0, 0.0));
            tf!("Task-Manager\nCPU {:.0} %  ·  Arbeitsspeicher {:.0} %", "Task Manager\nCPU {:.0}%  ·  Memory {:.0}%", cpu, ram)
        }
        Hit::Usage => {
            let u = crate::usage::current().unwrap_or_default();
            let s = crate::settings::get();
            let mut parts = Vec::new();
            if s.usage_claude {
                parts.push(crate::usage::describe("Claude", &u.claude, u.claude_at, u.claude_local, u.claude_note.as_deref()));
            }
            if s.usage_codex {
                parts.push(crate::usage::describe("Codex", &u.codex, u.codex_at, u.codex_local, u.codex_note.as_deref()));
            }
            parts.push(t!("Klicken zum Aktualisieren, Rechtsklick für Anmelden und Auswahl", "Click to refresh, right-click to sign in or choose services").into());
            parts.join("

")
        }
        Hit::None => String::new(),
    }
}

unsafe fn rect_of(hwnd: HWND, hit: Hit) -> Option<RECT> {
    let (l, tray) = current_layout(hwnd)?;
    match hit {
        Hit::Start => Some(l.start),
        Hit::Task(i) => l.tasks.get(i).copied(),
        Hit::Tray(i) => tray.iter().position(|t| t.0 == i).map(|p| l.tray[p]),
        Hit::Chevron => l.chevron,
        Hit::More => l.more,
        Hit::Search => Some(l.search),
        Hit::TaskView => Some(l.taskview),
        Hit::Kbd => Some(l.kbd),
        Hit::Status => Some(l.status),
        Hit::Clock => Some(l.clock),
        Hit::Desktop => Some(l.desktop),
        Hit::Usage => Some(l.usage),
        Hit::TaskMgr => Some(l.taskmgr),
        Hit::None => None,
    }
}

/// Offene Fenster hinter einem Button (nicht bei angehefteten ohne Fenster).
fn window_at(hit: Hit) -> Option<(Vec<HWND>, HICON)> {
    let Hit::Task(i) = hit else { return None };
    with(|s| s.groups.get(i).map(|g| (g.windows.clone(), g.icon))).flatten().filter(|g| !g.0.is_empty())
}

/// Anker für Popups zu einem Element der Leiste: das Element, quer zur Leiste
/// auf deren ganze Dicke gestreckt (Tooltips halten so Abstand zur Leiste, nicht
/// zum eingerückten Button), in Bildschirmkoordinaten.
unsafe fn element_anchor(hwnd: HWND, r: RECT) -> RECT {
    let mut c: RECT = zeroed();
    GetClientRect(hwnd, &mut c);
    let r = if crate::display::edge().vertical() { RECT { left: c.left, right: c.right, ..r } } else { RECT { top: c.top, bottom: c.bottom, ..r } };
    rect_to_screen(hwnd, r)
}

/// Nach kurzer Verweildauer: Fenster-Vorschau für offene Apps, sonst Tooltip.
unsafe fn show_tip(hwnd: HWND) {
    let Some(hover) = with(|s| s.hover) else { return };
    let dpi = bar_dpi(hwnd);
    let Some(r) = rect_of(hwnd, hover) else { return };
    let anchor = element_anchor(hwnd, r);
    if let Some((targets, icon)) = window_at(hover) {
        crate::preview::show(&targets, icon, anchor, dpi);
    } else {
        crate::tooltip::show(&tip_text(hover), anchor, dpi);
    }
}

/// Mausrad über Netz/Lautstärke: Lautstärke in 2-%-Schritten, mit Anzeige.
unsafe fn wheel_volume(hwnd: HWND, delta: i32) {
    let current = status::poll();
    let v = (current.volume + delta as f32 / 120.0 * 0.02).clamp(0.0, 1.0);
    status::set_volume(v);
    let s = status::poll();
    let label = tf!("Lautstärke: {} %", "Volume: {}%", (s.volume * 100.0).round());
    with(|st| st.status = Some(s));
    InvalidateRect(hwnd, null(), 0);
    if let Some(r) = rect_of(hwnd, Hit::Status) {
        crate::tooltip::show(&label, element_anchor(hwnd, r), bar_dpi(hwnd));
    }
}

/// Mausrad über einer App mit mehreren Fenstern: durchblättern.
unsafe fn cycle_group(g: &Group, forward: bool) {
    if g.windows.len() < 2 {
        return;
    }
    let z = by_z_order(&g.windows);
    let next = match front_window_of(&z) {
        // Vorwärts: unterstes holen (rotiert), rückwärts: zweitoberstes.
        Some(_) if forward => z.last(),
        Some(_) => z.get(1),
        None => z.first(),
    };
    if let Some(&h) = next {
        activate(h);
    }
}

// ------------------------------------------------------------- Profil
//
// Mit LIGHTBAR_PROFILE=1 zählt die Leiste, was sie aufweckt, und schreibt die
// Zahlen alle 30 s nach %APPDATA%\Lightbar\profile.txt.

pub static PROF: [std::sync::atomic::AtomicU32; 8] = [const { std::sync::atomic::AtomicU32::new(0) }; 8];
const PROF_NAMES: [&str; 8] = ["shell-hook", "winevent", "refresh", "refresh-geändert", "paint", "timer", "status", "copydata"];

/// LIGHTBAR_PROFILE gesetzt? Einmal gelesen – der Shell-Hook fragt bei jeder Meldung.
fn profiling() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LIGHTBAR_PROFILE").is_some())
}

pub fn prof(i: usize) {
    PROF[i].fetch_add(1, Ordering::Relaxed);
}

thread_local! {
    static PROF_DETAIL: RefCell<HashMap<String, u32>> = RefCell::new(HashMap::new());
}

fn dump_profile() {
    if !profiling() {
        return;
    }
    let mut detail: Vec<(String, u32)> = PROF_DETAIL.with(|d| d.borrow_mut().drain().collect());
    detail.sort_by(|a, b| b.1.cmp(&a.1));
    let top: Vec<String> = detail.iter().take(6).map(|(k, v)| format!("{k}={v}")).collect();
    let line: Vec<String> = PROF.iter().zip(PROF_NAMES).map(|(c, n)| format!("{n}={}", c.swap(0, Ordering::Relaxed))).collect();
    if let Some(dir) = crate::util::data_dir() {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("profile.txt")) {
            let _ = writeln!(f, "{}", line.join(" "));
            let _ = writeln!(f, "  Code:Klasse:exe → {}", top.join(", "));
        }
    }
}

/// Uhr mit Sekunden: wie in Windows eingestellt, sonst Lightbars eigene Einstellung.
fn clock_seconds() -> bool {
    crate::display::clock_seconds().unwrap_or_else(|| crate::settings::get().clock_seconds)
}

/// Muss die Uhr jede Sekunde neu gezeichnet werden (Sekunden oder eigenes
/// Format mit Sekunden)?
fn clock_ticks_seconds() -> bool {
    clock_spec(&crate::settings::get(), false).shows_seconds()
}

/// Uhr-Zeitgeber auf den nächsten Sekunden- bzw. Minutenwechsel stellen.
unsafe fn schedule_clock(hwnd: HWND) {
    let mut st: SYSTEMTIME = zeroed();
    GetLocalTime(&mut st);
    let ms = st.wMilliseconds as u32;
    let due = if clock_ticks_seconds() { 1000 - ms } else { (60 - st.wSecond as u32) * 1000 - ms };
    SetTimer(hwnd, TIMER_TICK, due.max(20), None);
}

/// Status neu lesen; nur bei Änderung die Status-Symbole neu zeichnen.
unsafe fn update_status(hwnd: HWND) {
    let s = status::poll();
    let changed = with(|st| {
        let changed = st.status.as_ref() != Some(&s);
        st.status = Some(s);
        changed
    })
    .unwrap_or(false);
    if changed {
        if let Some((l, _)) = current_layout(hwnd) {
            InvalidateRect(hwnd, &l.status, 0);
        }
    }
}

thread_local! {
    /// Aktueller Takt der Eingabesprache in ms (0 = keiner).
    static KBD_TIMER: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    /// Noch so viele schnelle Nachsehen nach einem Layout-Kürzel.
    static KBD_BURST: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

/// Takt der Eingabesprache an der Hauptleiste setzen (0 = anhalten).
unsafe fn arm_kbd(ms: u32) {
    if KBD_TIMER.with(|t| t.replace(ms)) == ms {
        return;
    }
    if ms == 0 {
        KillTimer(self::hwnd(), TIMER_KBD);
    } else {
        SetTimer(self::hwnd(), TIMER_KBD, ms, None);
    }
}

/// Eingabesprache neu bestimmen; nur bei Änderung neu zeichnen. Kommt sie dazu
/// oder fällt sie weg (zweites Layout installiert/entfernt, Einstellung), ändert
/// sich das Layout der Leiste – dann alles neu zeichnen.
unsafe fn update_kbd(hwnd: HWND, relayout: bool) {
    let on = crate::settings::get().input_lang;
    // Häufigster Fall (Takt): alles wie gehabt – ohne Speicheranforderung.
    if on && !relayout && with(|s| s.kbd.as_ref().is_some_and(crate::kbd::unchanged)).unwrap_or(false) {
        arm_kbd(KBD_POLL_MS);
        return;
    }
    let next = if on { crate::kbd::poll() } else { None };
    // Nachsehen im Takt nur, solange die Anzeige zu sehen ist (an und mehrere
    // Layouts). Sonst prüfen Vordergrundwechsel, Einstellungen und der
    // 30-s-Takt, ob sie (wieder) nötig ist.
    arm_kbd(if next.is_some() { KBD_POLL_MS } else { 0 });
    let Some((changed, shown_changed)) = with(|s| {
        let changed = s.kbd != next;
        let shown_changed = s.kbd.is_some() != next.is_some();
        if changed {
            s.kbd = next;
        }
        (changed, shown_changed)
    }) else {
        return;
    };
    if relayout || shown_changed {
        InvalidateRect(hwnd, null(), 0);
    } else if changed {
        if let Some((l, _)) = current_layout(hwnd) {
            InvalidateRect(hwnd, &l.kbd, 0);
        }
    }
}

/// WinEvents (außerhalb unseres Prozesses, nur Fenster-Objekte) an die Leiste weiterreichen.
unsafe extern "system" fn win_event(_: windows_sys::Win32::UI::Accessibility::HWINEVENTHOOK, event: u32, h: HWND, object: i32, child: i32, _: u32, _: u32) {
    if h.is_null() || object != OBJID_WINDOW || child != 0 {
        return;
    }
    // Ein-/Ausblenden passiert ständig (Menüs, Tooltips, Konsolen): nur
    // weiterreichen, wenn es ein Leisten-Fenster ist oder wird.
    if event == EVENT_OBJECT_SHOW && !is_task_window(h) {
        return;
    }
    if event == EVENT_OBJECT_HIDE && !is_known(h) {
        return;
    }
    PostMessageW(self::hwnd(), WM_BAR_EVENT, event as usize, 0);
}

/// Steht das Fenster gerade als Button auf der Leiste?
fn is_known(h: HWND) -> bool {
    with(|s| s.groups.iter().any(|g| g.windows.contains(&h))).unwrap_or(false)
}

/// Hat das Fenster einen Button (für Fortschritt/Zähler aus `taskband`)?
pub fn has_button(h: HWND) -> bool {
    is_known(h)
}

/// Nur die Buttons dieser Fenster neu zeichnen, auf allen Leisten (Zähler,
/// Fortschritt). Fenster ohne Button: nichts.
pub unsafe fn invalidate_buttons_of(windows: &[HWND]) {
    let Some(idx) = with(|s| s.groups.iter().enumerate().filter(|(_, g)| g.windows.iter().any(|w| windows.contains(w))).map(|(i, _)| i).collect::<Vec<_>>()) else { return };
    if idx.is_empty() {
        return;
    }
    for b in all_bars() {
        if b.is_null() {
            continue;
        }
        if let Some((l, _)) = current_layout(b) {
            for r in idx.iter().filter_map(|&i| l.tasks.get(i)) {
                InvalidateRect(b, r, 0);
            }
        }
    }
}

/// Vordergrundwechsel, Cloaking (virtuelle Desktops) und Ein-/Ausblenden abonnieren.
unsafe fn install_win_events() {
    use windows_sys::Win32::UI::Accessibility::SetWinEventHook;
    let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
    SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, null_mut(), Some(win_event), 0, 0, flags);
    SetWinEventHook(EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED, null_mut(), Some(win_event), 0, 0, flags);
    SetWinEventHook(EVENT_OBJECT_SHOW, EVENT_OBJECT_HIDE, null_mut(), Some(win_event), 0, 0, flags);
}

/// Win+1…9: n-ten Button aktivieren oder starten.
unsafe fn activate_nth(n: usize) {
    if let Some(g) = with(|s| s.groups.get(n).cloned()).flatten() {
        click_group(&g);
    }
}

/// Usage neu abfragen und die Leiste danach neu zeichnen.
unsafe fn refresh_usage(hwnd: HWND) {
    let h = hwnd as isize;
    crate::usage::refresh_now(move || {
        PostMessageW(h as HWND, WM_BAR_USAGE, 0, 0);
    });
}

/// Befehl in einem sichtbaren Terminal ausführen (Windows Terminal, sonst
/// Eingabeaufforderung); das Fenster bleibt danach offen.
unsafe fn run_in_terminal(cmd: &str) {
    if !shell_exec("open", "wt.exe", &format!("cmd /k {cmd}")) {
        shell_exec("open", "cmd.exe", &format!("/k {cmd}"));
    }
}

/// Index des Status-Symbols (0 = Netz, 1 = Lautstärke, 2 = Akku) an x; gleiche
/// Aufteilung wie beim Zeichnen (n Symbole à gw, mittig im Bereich).
fn status_glyph_at(left: i32, right: i32, n: i32, glyph_w: i32, x: i32) -> Option<usize> {
    let avail = right - left;
    let gw = glyph_w.min(avail / n.max(1));
    if gw <= 0 {
        return None;
    }
    let start = left + (avail - n * gw) / 2;
    let i = (x - start).div_euclid(gw);
    (x >= start && i < n).then_some(i as usize)
}

/// Rechtsklick traf das Lautstärkesymbol (nicht Netz/Akku)?
unsafe fn on_volume_glyph(hwnd: HWND, x: i32) -> bool {
    let Some((l, _)) = current_layout(hwnd) else { return false };
    let battery = with(|s| s.status.as_ref().and_then(|s| s.battery)).flatten().is_some();
    let n = 2 + battery as i32;
    status_glyph_at(l.status.left, l.status.right, n, px(bar_dpi(hwnd), metrics(bar_size()).glyph_w), x) == Some(1)
}

/// settings.txt von Hand geändert (z. B. `clock_format`): übernehmen.
unsafe fn manual_edits() {
    if crate::settings::reload_if_changed() {
        crate::util::log("settings.txt von Hand geändert – neu gelesen");
        let lang = crate::i18n::current();
        apply_style(true);
        if crate::i18n::current() != lang {
            crate::start::language_changed();
        }
    }
    // Eigene Farben in theme.txt: kleine Datei, bei jedem Menüöffnen frisch lesen.
    if crate::settings::get().theme == crate::theme::Theme::Custom && crate::theme::reload_custom() {
        apply_style(false);
    }
}

/// Größe, Schrift oder Uhr geändert: sofort übernehmen. Schriften und
/// Uhrbreite neu; bei neuer Größe alle Leisten neu andocken (Dicke,
/// Arbeitsbereich, maximierte Fenster) und App-Symbole in der neuen Größe holen.
unsafe fn apply_style(resized: bool) {
    reset_fonts();
    sync_transparency();
    crate::tooltip::hide();
    if resized {
        crate::preview::hide();
        tray::hide_overflow();
        set_pos(self::hwnd());
        sync_monitors();
        refresh(self::hwnd(), None);
        SetTimer(self::hwnd(), TIMER_REFIT, 500, None);
    }
    // Der Uhr-Takt läuft an der Hauptleiste (Sekunden ja/nein).
    schedule_clock(self::hwnd());
    for b in all_bars() {
        InvalidateRect(b, null(), 0);
    }
    // Farbsatz geändert? Die offene Startseite neu zeichnen.
    let s = crate::start::hwnd();
    if !s.is_null() && IsWindowVisible(s) != 0 {
        InvalidateRect(s, null(), 0);
    }
}

unsafe fn tray_click(hwnd: HWND, index: usize, kind: Click) {
    // Anker = Mitte des Icons, so wie Explorer es meldet.
    let mut pt: POINT = zeroed();
    GetCursorPos(&mut pt);
    if let Some((l, tray)) = current_layout(hwnd) {
        if let Some(pos) = tray.iter().position(|t| t.0 == index) {
            let r = l.tray[pos];
            pt = POINT { x: (r.left + r.right) / 2, y: (r.top + r.bottom) / 2 };
            ClientToScreen(hwnd, &mut pt);
        }
    }
    tray::click(index, kind, pt);
}

// ----------------------------------------------------------------- AppBar

unsafe fn appbar_data(hwnd: HWND) -> APPBARDATA {
    APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: hwnd,
        uCallbackMessage: WM_APPBAR,
        uEdge: crate::display::edge().abe(),
        rc: zeroed(),
        lParam: 0,
    }
}

/// Platz am unteren Rand reservieren und Fenster dorthin legen.
unsafe fn set_pos(hwnd: HWND) {
    if hwnd != self::hwnd() {
        set_pos_secondary(hwnd);
        return;
    }
    // DPI des eigenen Monitors, nicht des Fensters: ausgeblendet liegt die
    // Leiste evtl. auf dem Nachbarmonitor.
    let dpi = monitor_dpi(hwnd);
    with(|s| s.dpi = dpi);
    // Skalierung, Größe oder Schrift können sich geändert haben.
    reset_fonts();
    dock(hwnd, dpi);
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
    let icon = exe_icon(&format!("{root}\\System32\\Taskmgr.exe"), px(dpi, 20));
    with(|s| {
        if !s.taskmgr_icon.is_null() {
            DestroyIcon(s.taskmgr_icon);
        }
        s.taskmgr_icon = icon;
    });
    crate::glow::sync();
}

// ------------------------------------------------- Barrierefreiheit (UIA)

/// Unix-Sekunden → lokale Uhrzeit "HH:MM".
fn clock_of(unix: i64) -> String {
    unsafe {
        use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
        let ticks = (unix as u64 + 11_644_473_600) * 10_000_000;
        let ft = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
        let (mut utc, mut local): (SYSTEMTIME, SYSTEMTIME) = (zeroed(), zeroed());
        if FileTimeToSystemTime(&ft, &mut utc) == 0 || SystemTimeToTzSpecificLocalTime(null(), &utc, &mut local) == 0 {
            return String::new();
        }
        format!("{:02}:{:02}", local.wHour, local.wMinute)
    }
}

fn level_color(used: f32) -> COLORREF {
    if used >= 90.0 {
        rgb(255, 99, 71)
    } else if used >= 70.0 {
        rgb(255, 185, 0)
    } else {
        accent()
    }
}

/// CPU-Last aus der Differenz der Systemzeiten seit dem letzten Tick,
/// RAM-Auslastung direkt.
unsafe fn measure_load() {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    use windows_sys::Win32::System::Threading::GetSystemTimes;
    let (mut idle, mut kernel, mut user): (FILETIME, FILETIME, FILETIME) = (zeroed(), zeroed(), zeroed());
    if GetSystemTimes(&mut idle, &mut kernel, &mut user) == 0 {
        return;
    }
    let ft = |f: FILETIME| ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64;
    // Kernel-Zeit enthält die Leerlaufzeit bereits.
    let (idle, total) = (ft(idle), ft(kernel) + ft(user));
    let mut mem: MEMORYSTATUSEX = zeroed();
    mem.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    let ram = if GlobalMemoryStatusEx(&mut mem) != 0 { mem.dwMemoryLoad as f32 } else { 0.0 };
    with(|s| {
        let (pi, pt) = s.cpu_times;
        if pt != 0 && total > pt {
            let busy = 1.0 - (idle - pi) as f32 / (total - pt) as f32;
            s.cpu = (busy * 100.0).clamp(0.0, 100.0);
        }
        s.cpu_times = (idle, total);
        s.ram = ram;
    });
}

/// Fingerabdruck dessen, was Zweitleisten außer der Uhr zeigen: Buttons
/// (Apps, Fenster, Icons, aktive App, Aufmerksamkeit ruhig/pulsierend,
/// Laufend-Strich und Einblenden), Feder, Ziehen, Startsymbol und Akzentfarbe.
/// Hover der Hauptleiste, Tray, Status, CPU-Balken und Eingabesprache gehören
/// nicht dazu. Fortschritt/Zähler zeichnet `taskband` selbst auf allen Leisten neu.
fn secondary_signature() -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let fg = unsafe { GetForegroundWindow() } as usize;
    with(|s| {
        for g in &s.groups {
            g.key.hash(&mut h);
            for w in &g.windows {
                (*w as usize).hash(&mut h);
            }
            (g.icon as usize).hash(&mut h);
            g.windows.iter().any(|w| *w as usize == fg).hash(&mut h);
            // Pulsieren selbst zeichnet der Animations-Takt auf allen Leisten.
            s.attention_of(&g.windows).map(attention_pulsing).hash(&mut h);
            let id = format!("g:{}", g.key);
            s.anim.ind.get(&id).map(|v| v.round() as i32).hash(&mut h);
            s.anim.appear.get(&id).map(|v| (v * 64.0) as i32).hash(&mut h);
        }
        s.anim.press.as_ref().map(|(id, t0)| (id.clone(), (t0.elapsed().as_secs_f32() * 60.0) as i32)).hash(&mut h);
        s.drag.as_ref().filter(|d| d.active).map(|d| (d.slot.clone(), d.pos)).hash(&mut h);
    });
    (crate::settings::get().start_logo as u8).hash(&mut h);
    accent().hash(&mut h);
    h.finish()
}

/// Angezeigte Uhrzeit als Zahl (Tag, Stunde, Minute, ggf. Sekunde): ändert sich
/// genau dann, wenn die Uhr anders aussieht.
fn clock_key() -> u64 {
    let mut st: SYSTEMTIME = unsafe { zeroed() };
    unsafe { GetLocalTime(&mut st) };
    let sec = if clock_ticks_seconds() { st.wSecond as u64 } else { 0 };
    ((((st.wYear as u64 * 13 + st.wMonth as u64) * 32 + st.wDay as u64) * 24 + st.wHour as u64) * 60 + st.wMinute as u64) * 60 + sec
}

/// Was ein WM_SETTINGCHANGE für die Leiste bedeutet.
#[derive(Clone, Copy, PartialEq, Debug)]
enum SettingAction {
    /// Nichts (Umgebung, Richtlinien, win.ini-Abschnitte).
    Ignore,
    /// Fremde Änderung des Arbeitsbereichs: Platz nachprüfen.
    WorkArea,
    /// Regionalformat.
    Intl,
    /// Aussehen (Akzentfarbe, Design, Metriken): neu zeichnen.
    Look,
    /// Mögliche Taskleisten-Einstellung: neu lesen und anwenden.
    Taskbar,
}

/// Bereich (lParam-Zeichenkette) eines WM_SETTINGCHANGE, falls vorhanden.
unsafe fn setting_area(lp: LPARAM) -> Option<String> {
    if lp == 0 {
        return None;
    }
    let p = lp as *const u16;
    let mut v = Vec::new();
    for i in 0..128 {
        let c = *p.add(i);
        if c == 0 {
            break;
        }
        v.push(c);
    }
    Some(String::from_utf16_lossy(&v))
}

/// WM_SETTINGCHANGE einordnen (wParam = SPI_*, `area` = lParam-Text): Nur
/// Taskleisten-Meldungen ("TraySettings" oder die allgemeine ohne Angaben)
/// lesen die Einstellungen neu und gleichen die Bildschirme ab.
fn setting_action(spi: u32, area: Option<&str>) -> SettingAction {
    if spi == SPI_SETWORKAREA {
        return SettingAction::WorkArea;
    }
    match area {
        Some(a) if a.eq_ignore_ascii_case("intl") => SettingAction::Intl,
        Some(a) if a.eq_ignore_ascii_case("TraySettings") => SettingAction::Taskbar,
        Some(a) if ["Environment", "Policy", "Windows", "Extensions", "Devices", "PrinterPorts"].iter().any(|x| a.eq_ignore_ascii_case(x)) => SettingAction::Ignore,
        // Registry-Pfade (z. B. Richtlinien-Schlüssel) betreffen die Leiste nur unter Explorer.
        Some(a) if a.contains('\\') => {
            if a.to_ascii_lowercase().contains("explorer") {
                SettingAction::Taskbar
            } else {
                SettingAction::Ignore
            }
        }
        // Allgemeine Meldung ohne Angaben: kann alles sein, auch die Leiste.
        None if spi == 0 => SettingAction::Taskbar,
        _ => SettingAction::Look,
    }
}
