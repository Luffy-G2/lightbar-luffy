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
use std::sync::atomic::{AtomicPtr, AtomicU64, Ordering};
use std::time::Instant;

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::menus::{self};
#[cfg(test)]
use crate::settings::BarSize;
use crate::status::{self, Status};
use crate::tray::{self, Click};
use crate::glass;
use crate::util::*;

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
        apply_style(true);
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

/// Ein bedienbares Element der Leiste, wie es Screenreader sehen.
pub struct UiElement {
    pub id: String,
    pub name: String,
    pub help: String,
    /// Bildschirmkoordinaten.
    pub rect: RECT,
    hit: Hit,
}

/// Alle Elemente von links nach rechts – dieselbe Quelle wie Layout und Hit-Test.
pub fn ui_elements() -> Vec<UiElement> {
    unsafe {
        let hwnd = hwnd();
        let Some((l, tray)) = current_layout(hwnd) else { return Vec::new() };
        let mut origin = POINT { x: 0, y: 0 };
        ClientToScreen(hwnd, &mut origin);
        let screen = |r: RECT| RECT { left: r.left + origin.x, top: r.top + origin.y, right: r.right + origin.x, bottom: r.bottom + origin.y };
        let groups = with(|s| s.groups.clone()).unwrap_or_default();
        let fg = GetForegroundWindow();
        let mut out = Vec::new();
        let mut push = |hit: Hit, id: String, name: String, help: &str, rect: RECT| {
            out.push(UiElement { id, name, help: help.to_string(), rect: screen(rect), hit });
        };
        if l.show_usage {
            push(Hit::Usage, "usage".into(), tip_text(Hit::Usage).replace('\n', ", "), t!("Claude- und Codex-Nutzung, klicken zum Aktualisieren", "Claude and Codex usage, click to refresh"), l.usage);
        }
        push(Hit::TaskMgr, "taskmgr".into(), tip_text(Hit::TaskMgr).replace('\n', ", "), t!("Task-Manager öffnen", "Open Task Manager"), l.taskmgr);
        push(Hit::Start, "start".into(), "Start".into(), t!("Startmenü öffnen", "Open Start menu"), l.start);
        if l.search.right > l.search.left {
            push(Hit::Search, "search".into(), t!("Suchen", "Search").into(), t!("Apps, Einstellungen und Dateien suchen", "Search apps, settings and files"), l.search);
        }
        if l.taskview.right > l.taskview.left {
            push(Hit::TaskView, "taskview".into(), t!("Aufgabenansicht", "Task view").into(), t!("Fenster und Desktops anzeigen", "Show windows and desktops"), l.taskview);
        }
        for (i, g) in groups.iter().enumerate() {
            let Some(&r) = l.tasks.get(i) else { continue };
            let state = match g.windows.len() {
                0 => t!("angeheftet, nicht geöffnet", "pinned, not open").to_string(),
                1 if g.windows[0] == fg => t!("aktiv", "active").to_string(),
                1 => window_title(g.windows[0]),
                n => tf!("{n} Fenster", "{n} windows"),
            };
            push(Hit::Task(i), format!("app:{}", g.slot), group_name(g), &state, r);
        }
        if let Some(r) = l.more {
            push(Hit::More, "more".into(), t!("Weitere Apps", "More apps").into(), t!("Apps, die in der Leiste keinen Platz haben", "Apps that do not fit on the taskbar"), r);
        }
        if let Some(r) = l.chevron {
            push(Hit::Chevron, "overflow".into(), t!("Ausgeblendete Symbole anzeigen", "Show hidden icons").into(), t!("Infobereich", "Notification area"), r);
        }
        for (n, &(index, _)) in tray.iter().enumerate() {
            let name = tray::tip(index);
            let name = if name.is_empty() { t!("Infobereich-Symbol", "Notification area icon").to_string() } else { name };
            push(Hit::Tray(index), format!("tray:{index}"), name, t!("Infobereich", "Notification area"), l.tray[n]);
        }
        if l.kbd.right > l.kbd.left {
            if let Some(k) = with(|s| s.kbd.clone()).flatten() {
                let name = k.active().map(crate::kbd::full_name).unwrap_or_default();
                push(Hit::Kbd, "inputlanguage".into(), tf!("Eingabesprache: {name}", "Input language: {name}"), t!("Eingabesprache wechseln (Windows-Taste + Leertaste)", "Switch input language (Windows key + Space)"), l.kbd);
            }
        }
        push(Hit::Status, "status".into(), tip_text(Hit::Status).replace('\n', ", "), t!("Schnelleinstellungen öffnen", "Open Quick Settings"), l.status);
        push(Hit::Clock, "clock".into(), tip_text(Hit::Clock), t!("Kalender öffnen", "Open calendar"), l.clock);
        if crate::display::desktop_corner() {
            push(Hit::Desktop, "desktop".into(), t!("Desktop anzeigen", "Show desktop").into(), t!("Alle Fenster minimieren", "Minimize all windows"), l.desktop);
        }
        out
    }
}

pub fn ui_focus() -> Option<usize> {
    with(|s| s.kb_focus).flatten()
}

/// Tastaturfokus auf ein Element setzen (Win+T, Pfeiltasten, Screenreader).
pub fn ui_set_focus(index: usize) {
    unsafe {
        let h = hwnd();
        let n = ui_elements().len();
        if n == 0 {
            return;
        }
        let index = index.min(n - 1);
        with(|s| s.kb_focus = Some(index));
        let fg = GetForegroundWindow();
        if fg != h {
            // Merken, wem der Fokus gehörte: Esc gibt ihn zurück (wie Windows).
            with(|s| s.focus_return = fg);
            force_foreground(h);
        }
        SetFocus(h);
        InvalidateRect(h, null(), 0);
        crate::uia::raise_focus(h as isize, index);
    }
}

/// Element auslösen (Enter/Leertaste oder Screenreader) – wie ein Klick.
pub fn ui_invoke(index: usize) {
    unsafe {
        PostMessageW(hwnd(), WM_BAR_INVOKE, index, 0);
    }
}

/// Klick (links oder rechts) mittig auf ein Element schicken.
unsafe fn click_element(hwnd: HWND, index: usize, msg: u32) {
    let Some(e) = ui_elements().into_iter().nth(index) else { return };
    let mut pt = POINT { x: (e.rect.left + e.rect.right) / 2, y: (e.rect.top + e.rect.bottom) / 2 };
    ScreenToClient(hwnd, &mut pt);
    let lp = (pt.x as u16 as isize) | ((pt.y as u16 as isize) << 16);
    let _ = e.hit;
    wndproc(hwnd, msg, 0, lp);
}

/// Tastatur im Fokusmodus; `true`, wenn die Taste verbraucht wurde.
unsafe fn focus_key(hwnd: HWND, vk: u16) -> bool {
    let Some(cur) = ui_focus() else { return false };
    let n = ui_elements().len();
    let shift = GetKeyState(VK_SHIFT as i32) < 0;
    match vk {
        // Senkrechte Leiste: Hoch/Runter wie Links/Rechts.
        VK_RIGHT | VK_DOWN | VK_TAB if !shift => ui_set_focus((cur + 1) % n.max(1)),
        VK_LEFT | VK_UP | VK_TAB => ui_set_focus((cur + n.max(1) - 1) % n.max(1)),
        VK_HOME => ui_set_focus(0),
        VK_END => ui_set_focus(n.saturating_sub(1)),
        // Tray-Icons bekommen Tastatur-Meldungen (NIN_KEYSELECT, WM_CONTEXTMENU)
        // statt nachgebildeter Mausklicks, wie bei Explorer.
        VK_RETURN | VK_SPACE | VK_APPS | VK_F10 if tray_key(cur, vk) => {}
        VK_RETURN | VK_SPACE => click_element(hwnd, cur, WM_LBUTTONUP),
        VK_APPS | VK_F10 => click_element(hwnd, cur, WM_RBUTTONUP),
        VK_ESCAPE => {
            let back = with(|s| {
                s.kb_focus = None;
                std::mem::replace(&mut s.focus_return, null_mut())
            })
            .unwrap_or(null_mut());
            InvalidateRect(hwnd, null(), 0);
            // Zurück zum Fenster, das vor Win+T aktiv war.
            if !back.is_null() && IsWindow(back) != 0 && !is_bar(back) {
                force_foreground(back);
            }
        }
        _ => return false,
    }
    true
}

/// Taste auf einem fokussierten Tray-Icon an die App melden; `false`, wenn
/// das Element kein Tray-Icon ist.
unsafe fn tray_key(index: usize, vk: u16) -> bool {
    let Some(e) = ui_elements().into_iter().nth(index) else { return false };
    let Hit::Tray(i) = e.hit else { return false };
    let anchor = POINT { x: (e.rect.left + e.rect.right) / 2, y: (e.rect.top + e.rect.bottom) / 2 };
    let kind = if matches!(vk, VK_RETURN | VK_SPACE) { Click::Key } else { Click::KeyMenu };
    tray::click(i, kind, anchor);
    true
}

/// Win+T bei Fokus in der Leiste: nächster App-Button nach `cur`, am Ende
/// wieder der erste. `tasks`: Element-Indizes der App-Buttons.
fn next_task_focus(tasks: &[usize], cur: usize) -> Option<usize> {
    tasks.iter().copied().find(|&i| i > cur).or_else(|| tasks.first().copied())
}

/// Fokusrahmen in Client-Koordinaten (für das Zeichnen).
unsafe fn focus_rect(hwnd: HWND) -> Option<RECT> {
    let i = ui_focus()?;
    let e = ui_elements().into_iter().nth(i)?;
    let mut tl = POINT { x: e.rect.left, y: e.rect.top };
    let mut br = POINT { x: e.rect.right, y: e.rect.bottom };
    ScreenToClient(hwnd, &mut tl);
    ScreenToClient(hwnd, &mut br);
    Some(RECT { left: tl.x, top: tl.y, right: br.x, bottom: br.y })
}

// ------------------------------------------------------------- Animation

/// Animierte Werte der Leiste. Ziele kommen aus Layout und Zustand,
/// `step_anim` nähert die aktuellen Werte jedes Bild weich an.
#[derive(Default, Clone)]
struct Anim {
    /// Hover-Stärke 0..1 je Element.
    hover: HashMap<String, f32>,
    /// Breite des Laufend-Strichs (Pixel) je Gruppe.
    ind: HashMap<String, f32>,
    /// Einblenden neuer Buttons 0..1.
    appear: HashMap<String, f32>,
    /// Aktuelle linke Kante (Pixel) je Gruppe – Buttons rutschen weich nach.
    x: HashMap<String, f32>,
    /// Zuletzt gedrückter Button (Feder-Effekt).
    press: Option<(String, Instant)>,
}

const PRESS_S: f32 = 0.28;

fn hit_id(hit: Hit, groups: &[Group]) -> Option<String> {
    Some(match hit {
        Hit::Start => "start".into(),
        Hit::Task(i) => format!("g:{}", groups.get(i)?.key),
        Hit::Tray(i) => format!("t:{i}"),
        Hit::Chevron => "chevron".into(),
        Hit::More => "more".into(),
        Hit::Search => "search".into(),
        Hit::TaskView => "taskview".into(),
        Hit::Kbd => "kbd".into(),
        Hit::Status => "status".into(),
        Hit::Clock => "clock".into(),
        Hit::Usage => "usage".into(),
        Hit::Desktop => "desktop".into(),
        Hit::TaskMgr => "taskmgr".into(),
        Hit::None => return None,
    })
}

fn approach(v: &mut f32, target: f32, speed: f32, eps: f32, moving: &mut bool) {
    let d = target - *v;
    if d.abs() <= eps {
        *v = target;
    } else {
        *v += d * speed;
        *moving = true;
    }
}

/// Animation anstoßen (läuft mit ~60 fps, bis alles ruht).
unsafe fn kick(hwnd: HWND) {
    // Den Animationszustand teilen sich alle Leisten; rechnen darf immer nur
    // eine (die zuletzt angestoßene). Zwei Leisten mit unterschiedlicher
    // Skalierung oder Breite zögen ihn sonst endlos in verschiedene Richtungen.
    let prev = ANIM_OWNER.swap(hwnd, Ordering::Relaxed);
    if !prev.is_null() && prev != hwnd {
        KillTimer(prev, TIMER_ANIM);
        // Andere Leiste (anderer Bildschirm, andere Breite und Skalierung):
        // deren Positionen nicht übernehmen – sonst rutschen die Buttons beim
        // Wechsel des Bildschirms erst an ihren Platz. Jeder Eintrag beginnt
        // wieder beim Ziel (`or_insert` in `step_anim`).
        with(|s| s.anim.x.clear());
    }
    SetTimer(hwnd, TIMER_ANIM, 16, None);
}

/// Leiste, deren Layout die Animation gerade antreibt.
static ANIM_OWNER: AtomicPtr<c_void> = AtomicPtr::new(null_mut());

thread_local! {
    /// Pulsierte beim letzten Animationsschritt ein Button?
    static PULSING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Was die Zweitleisten zuletzt gezeigt haben: Fingerabdruck des
    /// gemeinsamen Zustands und Uhrzeit (siehe `secondary_signature`).
    static SECONDARY_SEEN: std::cell::Cell<(u64, u64)> = const { std::cell::Cell::new((0, 0)) };
}

/// Gleiten (anim.x, entlang der Leiste – senkrecht also nach y) gilt nur für
/// die Leiste, die es berechnet; die anderen zeichnen ihre Buttons an der
/// Zielposition.
fn animates_positions(hwnd: HWND) -> bool {
    let owner = ANIM_OWNER.load(Ordering::Relaxed);
    owner == hwnd || (owner.is_null() && hwnd == self::hwnd())
}

/// Während des Ziehens: Button folgt der Maus, die anderen weichen aus.
/// `true`, wenn gerade gezogen wird (dann kein normales Hover). Senkrecht
/// zählt die Bewegung nach y, waagerecht die nach x.
unsafe fn drag_move(hwnd: HWND, x: i32, y: i32) -> bool {
    let vertical = crate::display::edge().vertical();
    let pos = along(vertical, x, y);
    let Some((l, _)) = current_layout(hwnd) else { return false };
    let dpi = bar_dpi(hwnd);
    let moving = with(|s| {
        let d = dpi;
        let drag = s.drag.as_mut()?;
        drag.pos = pos;
        if !drag.active {
            // Mit Finger/Stift wackelt ein Tipp mehr – erst ab größerer Strecke ziehen.
            let threshold = if from_touch() { 20 } else { 6 };
            if (pos - drag.start).abs() < px(d, threshold) {
                return Some(false);
            }
            drag.active = true;
            s.anim.press = None;
        }
        let slot = drag.slot.clone();
        let cur = s.groups.iter().position(|g| g.slot == slot)?;
        let target = drop_index(&l.tasks, vertical, cur, pos);
        if target != cur && target < s.groups.len() {
            let g = s.groups.remove(cur);
            s.groups.insert(target, g);
            s.order = s.groups.iter().map(|g| g.slot.clone()).collect();
        }
        Some(true)
    })
    .flatten();
    if moving != Some(true) {
        return false;
    }
    crate::tooltip::hide();
    crate::preview::hide();
    kick(hwnd);
    InvalidateRect(hwnd, null(), 0);
    true
}

/// Ziehen beenden. Angeheftete Apps behalten die neue Reihenfolge dauerhaft.
/// `true`, wenn wirklich gezogen wurde (dann ist es kein Klick).
unsafe fn drag_end(hwnd: HWND) -> bool {
    let Some(drag) = with(|s| s.drag.take()).flatten() else { return false };
    ReleaseCapture();
    if !drag.active {
        return false;
    }
    with(|s| {
        let mut pins: Vec<String> = s.groups.iter().filter(|g| s.pins.contains(&g.slot)).map(|g| g.slot.clone()).collect();
        for p in &s.pins {
            if !pins.contains(p) {
                pins.push(p.clone());
            }
        }
        s.pins = pins;
        save_pins(&s.pins, &s.pin_exe);
    });
    kick(hwnd);
    InvalidateRect(hwnd, null(), 0);
    true
}

/// Ein Animationsschritt: (bewegt sich noch etwas außer dem Blinken?,
/// Gruppen, deren Button gerade pulsiert). Pulsieren allein braucht kein
/// Neuzeichnen der ganzen Leiste – nur dieser Buttons.
unsafe fn step_anim(hwnd: HWND) -> (bool, Vec<usize>) {
    let Some((l, _)) = current_layout(hwnd) else { return (false, Vec::new()) };
    let dpi = bar_dpi(hwnd);
    let fg = GetForegroundWindow();
    let vertical = crate::display::edge().vertical();
    let mut bar_origin = POINT { x: 0, y: 0 };
    ClientToScreen(hwnd, &mut bar_origin);
    let (moving, new_buttons, pulsing) = with(|s| {
        let d = dpi;
        let mut moving = false;
        let hover_id = hit_id(s.hover, &s.groups);
        if let Some(id) = &hover_id {
            s.anim.hover.entry(id.clone()).or_insert(0.0);
        }
        for (id, v) in s.anim.hover.iter_mut() {
            let target = if Some(id) == hover_id.as_ref() { 1.0 } else { 0.0 };
            approach(v, target, 0.22, 0.01, &mut moving);
        }
        s.anim.hover.retain(|id, v| *v > 0.0 || Some(id) == hover_id.as_ref());

        let had_buttons = !s.anim.x.is_empty();
        let mut new_buttons = Vec::new();
        let mut live = Vec::with_capacity(s.groups.len());
        for (i, g) in s.groups.iter().enumerate() {
            let Some(r) = l.tasks.get(i) else { continue };
            let id = format!("g:{}", g.key);
            let ind = if g.windows.is_empty() {
                0.0
            } else if g.windows.contains(&fg) {
                px(d, 16) as f32
            } else {
                px(d, 6) as f32
            };
            approach(s.anim.ind.entry(id.clone()).or_insert(0.0), ind, 0.22, 0.3, &mut moving);
            approach(s.anim.appear.entry(id.clone()).or_insert(0.0), 1.0, 0.16, 0.01, &mut moving);
            if !s.anim.x.contains_key(&id) && had_buttons {
                new_buttons.push(along(vertical, bar_origin.x, bar_origin.y) + mid(vertical, r));
            }
            // Relativ zum Startknopf: Haupt- und Zweitleiste haben verschiedene
            // Breiten. Gleiten entlang der Leiste (senkrecht nach y).
            let rel = (lead(vertical, r) - lead(vertical, &l.start)) as f32;
            approach(s.anim.x.entry(id.clone()).or_insert(rel), rel, 0.22, 0.5, &mut moving);
            live.push(id);
        }
        s.anim.ind.retain(|k, _| live.contains(k));
        s.anim.appear.retain(|k, _| live.contains(k));
        s.anim.x.retain(|k, _| live.contains(k));
        if let Some((_, t0)) = &s.anim.press {
            if t0.elapsed().as_secs_f32() < PRESS_S {
                moving = true;
            } else {
                s.anim.press = None;
            }
        }
        // Aufmerksamkeit pulsiert etwa sieben Mal, danach leuchtet sie ruhig –
        // nur für Fenster mit Button (z. B. nicht auf einem anderen Desktop).
        s.attention.retain(|&(w, _)| IsWindow(w) != 0);
        let pulsing: Vec<usize> = s.groups.iter().enumerate().filter(|(_, g)| s.attention_of(&g.windows).is_some_and(attention_pulsing)).map(|(i, _)| i).collect();
        (moving, new_buttons, pulsing)
    })
    .unwrap_or((false, Vec::new(), Vec::new()));
    // Neu geöffnete App: Lichtimpuls im Leuchtrand.
    for at in new_buttons {
        crate::glow::flash(at);
    }
    (moving, pulsing)
}

/// Leuchtrand mit Hover-Position und Aufmerksamkeits-Buttons versorgen.
unsafe fn sync_glow(hwnd: HWND) {
    if hwnd != self::hwnd() {
        crate::glow::set_hover(None);
        return;
    }
    let Some((l, _)) = current_layout(hwnd) else { return };
    // Positionen entlang der Leiste (Bildschirm-x, senkrecht Bildschirm-y).
    let vertical = crate::display::edge().vertical();
    let mut origin = POINT { x: 0, y: 0 };
    ClientToScreen(hwnd, &mut origin);
    let origin = along(vertical, origin.x, origin.y);
    let hover_hit = with(|s| if s.hover_hwnd == hwnd { s.hover } else { Hit::None }).unwrap_or(Hit::None);
    let hover = rect_of(hwnd, hover_hit).map(|r| origin + mid(vertical, &r));
    let Some(attention) = with(|s| {
        s.attention.retain(|&(w, _)| IsWindow(w) != 0);
        let attention = s
            .groups
            .iter()
            .enumerate()
            .filter_map(|(i, g)| Some((origin + mid(vertical, l.tasks.get(i)?), s.attention_since(&g.windows)?)))
            .collect::<Vec<(i32, Instant)>>();
        attention
    }) else {
        return;
    };
    crate::glow::set_hover(hover);
    crate::glow::set_attention(attention);
}

// ----------------------------------------------- Vollbild & maximierte Fenster

unsafe fn same_monitor(a: HWND, b: HWND) -> bool {
    MonitorFromWindow(a, MONITOR_DEFAULTTONEAREST) == MonitorFromWindow(b, MONITOR_DEFAULTTONEAREST)
}

/// Echtes Vollbild-Fenster ohne Rahmen (Spiele, Videoplayer): weder
/// Titelleiste noch Größenrahmen. Rahmenlose Electron-Apps (Discord, VS Code)
/// haben einen Größenrahmen und zählen nicht dazu.
unsafe fn borderless(h: HWND) -> bool {
    let style = GetWindowLongW(h, GWL_STYLE) as u32;
    style & WS_CAPTION != WS_CAPTION && style & WS_THICKFRAME == 0
}

/// Bedeckt das Fenster seinen ganzen Monitor (inklusive Platz der Leiste)?
unsafe fn covers_monitor(h: HWND) -> bool {
    let m = monitor_rect(h, false);
    let mut r: RECT = zeroed();
    GetWindowRect(h, &mut r);
    r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom
}

/// Maximierte Fenster, die noch nach dem alten Arbeitsbereich ausgerichtet
/// sind (z. B. maximiert, bevor unsere Leiste Platz reserviert hat), ragen
/// unter die Leiste oder lassen nach einem Umzug der Leiste eine Lücke.
/// Windows passt sie nicht von selbst an – also auf den Arbeitsbereich setzen.
pub unsafe fn fit_maximized(bar: HWND) {
    let edge = crate::display::edge();
    let work = monitor_rect(bar, true);
    let mut windows: Vec<HWND> = Vec::new();
    EnumWindows(Some(enum_cb), &mut windows as *mut _ as LPARAM);
    for h in windows {
        fit_window(bar, h, edge, work);
    }
}

/// Nur das Vordergrundfenster anpassen (bei jedem Vordergrundwechsel – der
/// volle Durchgang mit EnumWindows läuft nur bei Arbeitsbereich-, Bildschirm-
/// und Einstellungsänderungen sowie im 30-s-Takt).
unsafe fn fit_foreground() {
    let fg = GetForegroundWindow();
    if fg.is_null() || IsZoomed(fg) == 0 || !is_task_window(fg) {
        return;
    }
    let edge = crate::display::edge();
    if let Some(bar) = all_bars().into_iter().find(|&b| !b.is_null() && same_monitor(fg, b)) {
        fit_window(bar, fg, edge, monitor_rect(bar, true));
    }
}

/// Ein maximiertes Fenster auf dem Monitor der Leiste an deren Arbeitsbereich anpassen.
unsafe fn fit_window(bar: HWND, h: HWND, edge: crate::display::Edge, work: RECT) {
    use crate::display::Edge;
    // Rahmenlose "maximierte" Vollbild-Fenster (Spiele, Videoplayer) nicht kürzen.
    if IsZoomed(h) == 0 || !same_monitor(h, bar) || (borderless(h) && covers_monitor(h)) {
        return;
    }
    let mut r: RECT = zeroed();
    GetWindowRect(h, &mut r);
    // Rahmenbreite an einer Seite ablesen, die keine Leiste und keine eigene
    // Titelleiste hat (Chrome/Electron stehen oben nicht über): waagerechte
    // Leiste → links, senkrechte → unten.
    let border = if edge.vertical() { r.bottom - work.bottom } else { work.left - r.left }.max(0);
    // Nur die Seite zur Leiste, und nur wenn das Fenster wirklich darunter
    // ragt. Danach ist der Zustand stabil – wer anders maximiert, wird nicht
    // immer wieder umgesetzt (das ließ Fenster springen).
    let mut fixed = r;
    match edge {
        Edge::Bottom if r.bottom > work.bottom + border + 1 => fixed.bottom = work.bottom + border,
        Edge::Top if r.top < work.top - border - 1 => fixed.top = work.top - border,
        Edge::Left if r.left < work.left - border - 1 => fixed.left = work.left - border,
        Edge::Right if r.right > work.right + border + 1 => fixed.right = work.right + border,
        _ => return,
    }
    SetWindowPos(h, null_mut(), fixed.left, fixed.top, fixed.right - fixed.left, fixed.bottom - fixed.top, SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS);
}

/// Deckt dieses Fenster als Vollbild den Monitor der Leiste `bar` ab (Spiel,
/// Video, F11)? Maximierte Fenster zählen nicht – die lassen die Leiste frei.
unsafe fn window_fullscreen(w: HWND, bar: HWND) -> bool {
    // Maximierte Fenster lassen die Leiste frei – außer rahmenlose (Spiele und
    // Videoplayer maximieren sich ohne Titelleiste über den ganzen Monitor).
    if w.is_null() || (IsZoomed(w) != 0 && !borderless(w)) || !same_monitor(w, bar) {
        return false;
    }
    let mut pid = 0u32;
    GetWindowThreadProcessId(w, &mut pid);
    if pid == windows_sys::Win32::System::Threading::GetCurrentProcessId() {
        return false;
    }
    // Per ITaskbarList2::MarkFullscreenWindow als Vollbild gemeldet (auch ohne
    // den ganzen Monitor zu bedecken), ggf. über ein Dialogfenster davor.
    if crate::taskband::marked_fullscreen(w) || crate::taskband::marked_fullscreen(GetAncestor(w, GA_ROOTOWNER)) {
        return true;
    }
    let mut class = [0u16; 32];
    let n = GetClassNameW(w, class.as_mut_ptr(), class.len() as i32) as usize;
    let class = String::from_utf16_lossy(&class[..n]);
    if class == "Progman" || class == "WorkerW" || class == "Shell_TrayWnd" {
        return false;
    }
    let mut mi: MONITORINFO = zeroed();
    mi.cbSize = size_of::<MONITORINFO>() as u32;
    GetMonitorInfoW(MonitorFromWindow(w, MONITOR_DEFAULTTONEAREST), &mut mi);
    let mut r: RECT = zeroed();
    GetWindowRect(w, &mut r);
    let m = mi.rcMonitor;
    r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom
}

/// Deckt das Vordergrundfenster den ganzen Monitor ab (Spiel, Video, F11)?
unsafe fn foreground_fullscreen(bar: HWND) -> bool {
    window_fullscreen(GetForegroundWindow(), bar)
}

unsafe extern "system" fn enum_fullscreen(h: HWND, lp: LPARAM) -> BOOL {
    let d = &mut *(lp as *mut (HWND, bool));
    if d.1 || IsWindowVisible(h) == 0 {
        return 1;
    }
    // Fenster auf einem anderen virtuellen Desktop überspringen.
    let mut cloaked: u32 = 0;
    if DwmGetWindowAttribute(h, DWMWA_CLOAKED as _, &mut cloaked as *mut _ as *mut c_void, 4) == 0 && cloaked != 0 {
        return 1;
    }
    if window_fullscreen(h, d.0) {
        d.1 = true;
        return 0;
    }
    1
}

/// Ist auf dem Monitor dieser Leiste ein Vollbildfenster zu sehen? Das gilt
/// auch, wenn der Fokus auf einem anderen Bildschirm liegt (Video läuft
/// weiter) – anders als bei Windows bleibt die Leiste dann versteckt.
unsafe fn fullscreen_on(bar: HWND) -> bool {
    if foreground_fullscreen(bar) {
        return true;
    }
    let mut d = (bar, false);
    EnumWindows(Some(enum_fullscreen), &mut d as *mut _ as LPARAM);
    d.1
}

/// Eine App hat per MarkFullscreenWindow ihren Vollbild-Zustand gemeldet.
pub unsafe fn fullscreen_marks_changed() {
    update_fullscreen(hwnd());
    secondaries_fullscreen();
}

/// Fensterliste gebündelt neu einlesen (z. B. nach ITaskbarList::AddTab/DeleteTab).
pub unsafe fn schedule_refresh() {
    SetTimer(hwnd(), TIMER_REFRESH, 50, None);
}

/// Bei Vollbild ausblenden, danach wieder zeigen – wie die Windows-Leiste.
unsafe fn update_fullscreen(hwnd: HWND) {
    let now = fullscreen_on(hwnd);
    let changed = with(|s| std::mem::replace(&mut s.fullscreen, now) != now).unwrap_or(false);
    if !changed {
        return;
    }
    if now {
        crate::preview::hide();
        crate::tooltip::hide();
        ShowWindow(hwnd, SW_HIDE);
        SetTimer(self::hwnd(), TIMER_FULL, 1000, None);
    } else {
        SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
    }
    crate::glow::sync();
}

// ---------------------------------------------------------- Usage-Anzeige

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

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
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
        for length in [600, 768, 900, 1080, 1200, 1440, 1600, 1920, 2160] {
            for dpi in [96, 120, 144, 192] {
                for size in BarSize::ALL {
                    let width = px(dpi, metrics(size).bar_w_v);
                    for n_tasks in [0, 5, 12, 25, 40] {
                        for n_tray in [0, 3, 10] {
                            for (primary, align_left, hidden_tray) in [(true, false, true), (true, true, false), (false, false, false)] {
                                let i = LayoutInput { width, vertical: true, length, dpi, n_tasks, n_tray, hidden_tray, battery: true, kbd: (n_tasks + n_tray) % 3 != 0, primary, usage: true, align_left, size, desktop_corner: n_tray != 3, search: (n_tasks % 4) as u32, task_view: n_tray % 2 == 0, clock_w: if n_tasks % 2 == 0 { CLOCK_W } else { 116 }, dock: 0 };
                                let l = layout(&i);
                                let ctx = format!("len={length} dpi={dpi} size={size:?} tasks={n_tasks} tray={n_tray} primary={primary} top={align_left}");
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

/// APPBARDATA, wie die Shell es zwischen Prozessen transportiert (hWnd 32 Bit,
/// lParam 64 Bit).
#[repr(C)]
#[derive(Clone, Copy)]
struct AppBarData32 {
    cb_size: u32,
    hwnd: u32,
    callback: u32,
    edge: u32,
    rc: RECT,
    lparam: i64,
}

/// APPBARMSGDATAV3: Inhalt des WM_COPYDATA (dwData = 0) an Shell_TrayWnd.
#[repr(C)]
#[derive(Clone, Copy)]
struct AppBarMsg {
    abd: AppBarData32,
    message: u32,
    _pad: u32,
    shared: u64,
    pid: u32,
    _pad2: u32,
}

const _: () = assert!(size_of::<AppBarData32>() == 0x28 && size_of::<AppBarMsg>() == 0x40);

/// AppBar-Nachrichten mit Ergebnisblock (QUERYPOS, SETPOS, GETTASKBARPOS) an
/// Explorer weiterreichen. Weil Lightbar das erste Shell_TrayWnd ist, legt
/// shell32 den Block für Lightbars Prozess an – bei eigenen Aufrufen sogar nur
/// als Heap-Zeiger. Explorer kann ihn nicht öffnen und verwirft SETPOS still;
/// dann zieht er keine AppBar vom Arbeitsbereich ab. Also den Block für
/// Explorer neu anlegen und das Ergebnis zurückkopieren (wie ManagedShell).
/// GETTASKBARPOS beantworten wir selbst (Lage der Hauptleiste, nicht
/// Explorers versteckte Leiste).
unsafe fn forward_appbar(ex: HWND, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
    let cds = &*(lp as *const COPYDATASTRUCT);
    if cds.dwData != 0 || cds.cbData as usize != size_of::<AppBarMsg>() || cds.lpData.is_null() {
        return None;
    }
    let mut m: AppBarMsg = std::ptr::read_unaligned(cds.lpData as *const AppBarMsg);
    if !matches!(m.message, ABM_QUERYPOS | ABM_SETPOS | ABM_GETTASKBARPOS) || m.shared == 0 {
        return None;
    }
    let old = SHLockShared(m.shared as HANDLE, m.pid) as *mut AppBarData32;
    if old.is_null() {
        return Some(0);
    }
    // GETTASKBARPOS selbst beantworten: Explorer meldete seine versteckte
    // Leiste, gefragt ist aber die sichtbare Taskleiste – unsere Hauptleiste.
    let main = self::hwnd();
    if m.message == ABM_GETTASKBARPOS && !main.is_null() {
        fill_taskbar_pos(&mut *old, docked_rect(main), crate::display::edge().abe());
        SHUnlockShared(old as *const c_void);
        return Some(1);
    }
    let mut ex_pid = 0u32;
    GetWindowThreadProcessId(ex, &mut ex_pid);
    let new = SHAllocShared(old as *const c_void, size_of::<AppBarData32>() as u32, ex_pid);
    if new.is_null() {
        SHUnlockShared(old as *const c_void);
        return Some(0);
    }
    m.shared = new as u64;
    m.pid = ex_pid;
    let fwd = COPYDATASTRUCT { dwData: 0, cbData: size_of::<AppBarMsg>() as u32, lpData: &mut m as *mut _ as *mut c_void };
    let mut result = 0usize;
    let sent = SendMessageTimeoutW(ex, WM_COPYDATA, wp, &fwd as *const _ as LPARAM, SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT, 3000, &mut result) != 0;
    if sent {
        // QUERYPOS/SETPOS: Explorer passt das Rechteck ggf. an.
        let back = SHLockShared(new, ex_pid) as *const AppBarData32;
        if !back.is_null() {
            *old = *back;
            SHUnlockShared(back as *const c_void);
        }
    }
    SHUnlockShared(old as *const c_void);
    // Nur nach erfolgreicher Zustellung freigeben. Bei Zeitüberschreitung
    // bearbeitet Explorer die Nachricht evtl. noch später und griffe dann auf
    // einen freigegebenen (oder schon neu vergebenen) Block zu. Lieber diese
    // paar Bytes in Explorers Prozess liegen lassen (kleines Leck).
    if sent {
        SHFreeShared(new, ex_pid);
    }
    Some(result as LRESULT)
}

/// Antwort auf ABM_GETTASKBARPOS: Lage und Kante (ABE_*) der Taskleiste.
fn fill_taskbar_pos(abd: &mut AppBarData32, rc: RECT, edge: u32) {
    abd.rc = rc;
    abd.edge = edge;
}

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
