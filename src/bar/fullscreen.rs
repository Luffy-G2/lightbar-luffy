//! Aus `bar.rs` ausgelagert: Vollbild-Erkennung, maximierte Fenster an die Leiste anpassen.

use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::{ null_mut };

use windows_sys::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};

use super::*;

pub(super) unsafe fn same_monitor(a: HWND, b: HWND) -> bool {
    MonitorFromWindow(a, MONITOR_DEFAULTTONEAREST) == MonitorFromWindow(b, MONITOR_DEFAULTTONEAREST)
}

/// Echtes Vollbild-Fenster ohne Rahmen (Spiele, Videoplayer): weder
/// Titelleiste noch Größenrahmen. Rahmenlose Electron-Apps (Discord, VS Code)
/// haben einen Größenrahmen und zählen nicht dazu.
pub(super) unsafe fn borderless(h: HWND) -> bool {
    let style = GetWindowLongW(h, GWL_STYLE) as u32;
    style & WS_CAPTION != WS_CAPTION && style & WS_THICKFRAME == 0
}

/// Bedeckt das Fenster seinen ganzen Monitor (inklusive Platz der Leiste)?
pub(super) unsafe fn covers_monitor(h: HWND) -> bool {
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
pub(super) unsafe fn fit_foreground() {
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
pub(super) unsafe fn fit_window(bar: HWND, h: HWND, edge: crate::display::Edge, work: RECT) {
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
pub(super) unsafe fn window_fullscreen(w: HWND, bar: HWND) -> bool {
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
pub(super) unsafe fn foreground_fullscreen(bar: HWND) -> bool {
    window_fullscreen(GetForegroundWindow(), bar)
}

pub(super) unsafe extern "system" fn enum_fullscreen(h: HWND, lp: LPARAM) -> BOOL {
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
pub(super) unsafe fn fullscreen_on(bar: HWND) -> bool {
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
pub(super) unsafe fn update_fullscreen(hwnd: HWND) {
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
