//! Aus `bar.rs` ausgelagert: Barrierefreiheit (UI Automation: Elemente, Fokus, Tastatur).

use std::ptr::{null, null_mut};


use crate::tray::{self, Click};
use super::*;

/// Ein bedienbares Element der Leiste, wie es Screenreader sehen.
pub struct UiElement {
    pub id: String,
    pub name: String,
    pub help: String,
    /// Bildschirmkoordinaten.
    pub rect: RECT,
    pub(super) hit: Hit,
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
pub(super) unsafe fn click_element(hwnd: HWND, index: usize, msg: u32) {
    let Some(e) = ui_elements().into_iter().nth(index) else { return };
    let mut pt = POINT { x: (e.rect.left + e.rect.right) / 2, y: (e.rect.top + e.rect.bottom) / 2 };
    ScreenToClient(hwnd, &mut pt);
    let lp = (pt.x as u16 as isize) | ((pt.y as u16 as isize) << 16);
    let _ = e.hit;
    wndproc(hwnd, msg, 0, lp);
}

/// Tastatur im Fokusmodus; `true`, wenn die Taste verbraucht wurde.
pub(super) unsafe fn focus_key(hwnd: HWND, vk: u16) -> bool {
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
pub(super) unsafe fn tray_key(index: usize, vk: u16) -> bool {
    let Some(e) = ui_elements().into_iter().nth(index) else { return false };
    let Hit::Tray(i) = e.hit else { return false };
    let anchor = POINT { x: (e.rect.left + e.rect.right) / 2, y: (e.rect.top + e.rect.bottom) / 2 };
    let kind = if matches!(vk, VK_RETURN | VK_SPACE) { Click::Key } else { Click::KeyMenu };
    tray::click(i, kind, anchor);
    true
}

/// Win+T bei Fokus in der Leiste: nächster App-Button nach `cur`, am Ende
/// wieder der erste. `tasks`: Element-Indizes der App-Buttons.
pub(super) fn next_task_focus(tasks: &[usize], cur: usize) -> Option<usize> {
    tasks.iter().copied().find(|&i| i > cur).or_else(|| tasks.first().copied())
}

/// Fokusrahmen in Client-Koordinaten (für das Zeichnen).
pub(super) unsafe fn focus_rect(hwnd: HWND) -> Option<RECT> {
    let i = ui_focus()?;
    let e = ui_elements().into_iter().nth(i)?;
    let mut tl = POINT { x: e.rect.left, y: e.rect.top };
    let mut br = POINT { x: e.rect.right, y: e.rect.bottom };
    ScreenToClient(hwnd, &mut tl);
    ScreenToClient(hwnd, &mut br);
    Some(RECT { left: tl.x, top: tl.y, right: br.x, bottom: br.y })
}

// ------------------------------------------------------------- Animation
