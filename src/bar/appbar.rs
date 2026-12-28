//! Aus `bar.rs` ausgelagert: AppBar-Weiterleitung an Explorer (Position und Nachrichten).

use std::ffi::c_void;
use std::mem::{ size_of };


use super::*;

/// APPBARDATA, wie die Shell es zwischen Prozessen transportiert (hWnd 32 Bit,
/// lParam 64 Bit).
#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct AppBarData32 {
    pub(super) cb_size: u32,
    pub(super) hwnd: u32,
    pub(super) callback: u32,
    pub(super) edge: u32,
    pub(super) rc: RECT,
    pub(super) lparam: i64,
}

/// APPBARMSGDATAV3: Inhalt des WM_COPYDATA (dwData = 0) an Shell_TrayWnd.
#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct AppBarMsg {
    pub(super) abd: AppBarData32,
    pub(super) message: u32,
    pub(super) _pad: u32,
    pub(super) shared: u64,
    pub(super) pid: u32,
    pub(super) _pad2: u32,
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
pub(super) unsafe fn forward_appbar(ex: HWND, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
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
pub(super) fn fill_taskbar_pos(abd: &mut AppBarData32, rc: RECT, edge: u32) {
    abd.rc = rc;
    abd.edge = edge;
}
