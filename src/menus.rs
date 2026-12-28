//! Kontextmenüs: Win+X (Rechtsklick auf Start), Energie, Konto.
//!
//! Die Menüs zeichnet die App selbst – gleiche Farben, Schrift und Abstände wie
//! das Startmenü. Ein eigenes Fenster zeigt sie; Untermenüs sind weitere
//! Spalten darin. Maus, Tastatur und Schließen bei Fokusverlust macht dieses
//! Fenster selbst.

use std::cell::{Cell, RefCell};
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Power::SetSuspendState;
use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD};
use windows_sys::Win32::System::Shutdown::{ExitWindowsEx, LockWorkStation, EWX_LOGOFF};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::util::*;

pub enum Item<'a> {
    Cmd(usize, &'a str),
    /// Mit Häkchen, wenn aktiv.
    Check(usize, &'a str, bool),
    /// Ausgegraut, z. B. Überschrift mit App-Namen.
    Label(&'a str),
    Sep,
    Sub(&'a str, Vec<Item<'a>>),
    /// Schieberegler: Kennung, Beschriftung, Wert, Hchstwert (0..=max).
    /// Ziehen mit der Maus ändert den Wert; beim Loslassen gilt die Kennung
    /// als gewählt, der Wert steht dann in `last_slider()`.
    Slider(usize, &'a str, u8, u8),
}

#[derive(Clone, Copy)]
enum Kind {
    Cmd,
    Check(bool),
    Label,
    Sep,
    Sub,
    Slider(u8, u8),
}

/// Ein Eintrag des Menüs; Untereinträge nur bei `Sub`.
#[derive(Clone)]
struct Node {
    label: String,
    /// Kennung für den Aufrufer (0 = nichts zu tun).
    id: usize,
    kind: Kind,
    kids: Vec<Node>,
}

impl Node {
    fn is_sep(&self) -> bool {
        matches!(self.kind, Kind::Sep)
    }
    /// Anklickbar (keine Trennlinie, keine Überschrift).
    fn is_pick(&self) -> bool {
        !self.is_sep() && !matches!(self.kind, Kind::Label)
    }
}

/// Eine Spalte: Einträge, Auswahl und Lage im Fenster.
struct Level {
    items: Vec<Node>,
    sel: usize,
    /// Eintrag der Spalte davor, der diese geöffnet hat.
    from: Option<usize>,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

struct Menu {
    dpi: u32,
    levels: Vec<Level>,
    /// Gewählte Kennung, `None` solange offen.
    chosen: Option<usize>,
    closed: bool,
    /// Arbeitsfläche des Bildschirms mit dem Menü.
    work: RECT,
    /// Obere linke Ecke des Fensters, sobald nur die erste Spalte offen ist.
    /// Bleibt fest, damit die Spalte unter dem Mauszeiger nicht wandert.
    origin: POINT,
    /// Wann das Menü aufging (kurz danach keinen Fokusverlust beachten).
    opened: Instant,
}

// Maße (logisch, 96 DPI).
const PAD: i32 = 6;
const ITEM_H: i32 = 34;
const SEP_H: i32 = 9;
const SIDE: i32 = 14;
const MIN_W: i32 = 200;
const GAP: i32 = 2;
const RADIUS: i32 = 8;

thread_local! {
    static MENU: RefCell<Option<Menu>> = const { RefCell::new(None) };
    static HWND_MENU: Cell<HWND> = const { Cell::new(null_mut()) };
    static FONTS: Cell<(u32, HFONT, HFONT)> = const { Cell::new((0, null_mut(), null_mut())) };
    /// Rückruf während des Ziehens an einem Schieberegler (Vorschau).
    static LIVE: Cell<Option<fn(usize, u8)>> = const { Cell::new(None) };
    /// Zuletzt gewählter Reglerwert (Kennung, Wert).
    static LAST_SLIDER: Cell<Option<(usize, u8)>> = const { Cell::new(None) };
    /// Regler, der gerade gezogen wird: Spalte und Eintrag.
    static DRAG: Cell<Option<(usize, usize)>> = const { Cell::new(None) };
}

static MENU_OPEN: AtomicBool = AtomicBool::new(false);

/// Solange ein Menü offen ist, darf sich die Leiste nicht in der Z-Order
/// nach vorne schieben – sonst verdeckt sie das Menü.
pub fn menu_open() -> bool {
    MENU_OPEN.load(Ordering::Relaxed)
}

/// Schrift in Textgröße und Symbolschrift für diese Skalierung.
unsafe fn fonts(dpi: u32) -> (HFONT, HFONT) {
    let (d, text, icon) = FONTS.with(|f| f.get());
    if d == dpi {
        return (text, icon);
    }
    if !text.is_null() {
        DeleteObject(text);
        DeleteObject(icon);
    }
    let text = make_font(dpi, 13, FW_NORMAL);
    let icon = icon_font(dpi, 10);
    FONTS.with(|f| f.set((dpi, text, icon)));
    (text, icon)
}

fn nodes(items: &[Item]) -> Vec<Node> {
    items
        .iter()
        .map(|it| match it {
            Item::Cmd(id, l) => Node { label: l.to_string(), id: *id, kind: Kind::Cmd, kids: Vec::new() },
            Item::Check(id, l, on) => Node { label: l.to_string(), id: *id, kind: Kind::Check(*on), kids: Vec::new() },
            Item::Label(l) => Node { label: l.to_string(), id: 0, kind: Kind::Label, kids: Vec::new() },
            Item::Sep => Node { label: String::new(), id: 0, kind: Kind::Sep, kids: Vec::new() },
            Item::Sub(l, sub) => Node { label: l.to_string(), id: 0, kind: Kind::Sub, kids: nodes(sub) },
            Item::Slider(id, l, v, max) => Node { label: l.to_string(), id: *id, kind: Kind::Slider((*v).min(*max), *max), kids: Vec::new() },
        })
        .collect()
}

/// Breite und Höhe einer Spalte bestimmen.
unsafe fn layout(level: &mut Level, dc: HDC, dpi: u32) {
    let (font, _) = fonts(dpi);
    let mut w = px(dpi, MIN_W);
    let mut h = px(dpi, PAD) * 2;
    for n in &level.items {
        if n.is_sep() {
            h += px(dpi, SEP_H);
            continue;
        }
        h += px(dpi, ITEM_H);
        let mut extra = 0;
        if let Kind::Check(_) = n.kind {
            extra += px(dpi, 24);
        }
        if let Kind::Sub = n.kind {
            extra += px(dpi, 22);
        }
        if let Kind::Slider(..) = n.kind {
            // Platz für Wert und Bahn rechts.
            extra += px(dpi, 178);
        }
        w = w.max(text_width(dc, &n.label, font) + px(dpi, 2 * SIDE) + extra);
    }
    level.w = w;
    level.h = h;
}

/// Erster bzw. letzter anklickbarer Eintrag einer Spalte.
fn edge_pick(level: &Level, last: bool) -> usize {
    let mut idx: Vec<usize> = level.items.iter().enumerate().filter(|(_, n)| n.is_pick()).map(|(i, _)| i).collect();
    if last {
        return idx.pop().unwrap_or(0);
    }
    idx.first().copied().unwrap_or(0)
}

/// Nächster anklickbarer Eintrag in Richtung `down`.
fn step(level: &Level, from: usize, down: bool) -> usize {
    let n = level.items.len();
    if n == 0 {
        return 0;
    }
    let mut i = from;
    for _ in 0..n {
        i = if down { (i + 1) % n } else { (i + n - 1) % n };
        if level.items[i].is_pick() {
            return i;
        }
    }
    from
}

/// Spalten legen und das Fenster anpassen: die erste Spalte bleibt, wo sie
/// beim Öffnen war; Untermenüs kommen rechts daneben (links, wenn rechts kein
/// Platz ist). So wandert die Spalte unter dem Mauszeiger nie – sonst klappt
/// das Untermenü im Takt wieder zu und auf.
unsafe fn place(m: &mut Menu, hwnd: HWND) {
    let d = m.dpi;
    let pad = px(d, PAD);
    m.levels[0].x = pad;
    m.levels[0].y = pad;
    for i in 1..m.levels.len() {
        let (prev_x, prev_y, prev_w) = (m.levels[i - 1].x, m.levels[i - 1].y, m.levels[i - 1].w);
        let (w, h) = (m.levels[i].w, m.levels[i].h);
        let from = m.levels[i].from.unwrap_or(0);
        // Oberkante des Eintrags, der das Untermenü geöffnet hat: dort beginnt
        // das Untermenü, wie bei Windows – nicht oben an der Spalte.
        let mut top = prev_y + pad;
        for (k, n) in m.levels[i - 1].items.iter().enumerate() {
            if k >= from {
                break;
            }
            top += if n.is_sep() { px(d, SEP_H) } else { px(d, ITEM_H) };
        }
        let right = prev_x + prev_w + px(d, GAP);
        let left = prev_x - px(d, GAP) - w;
        let fits_right = m.origin.x + right + w + pad <= m.work.right;
        let fits_left = m.origin.x + left >= m.work.left;
        let x = if fits_right || !fits_left { right } else { left };
        // Nicht unter den Bildschirm rutschen.
        let max_y = m.work.bottom - m.origin.y - h - pad;
        m.levels[i].x = x;
        m.levels[i].y = top.min(max_y).max(pad);
    }
    // Geht eine Spalte links über das Fenster hinaus, rückt der Inhalt nach
    // rechts; das Fenster rückt um dasselbe Maß nach links. Die erste Spalte
    // bleibt dabei auf dem Bildschirm, wo sie ist.
    let min_x = m.levels.iter().map(|l| l.x).min().unwrap_or(pad);
    let shift = (pad - min_x).max(0);
    for l in m.levels.iter_mut() {
        l.x += shift;
    }
    let w = m.levels.iter().map(|l| l.x + l.w).max().unwrap_or(0) + pad;
    let h = m.levels.iter().map(|l| l.y + l.h).max().unwrap_or(0) + pad;
    SetWindowPos(hwnd, HWND_TOPMOST, m.origin.x - shift, m.origin.y, w, h, SWP_NOACTIVATE);
    // Abgerundete Ecken: eine Region aus allen Spalten.
    let r = CreateRectRgn(0, 0, 0, 0);
    for level in &m.levels {
        let part = CreateRoundRectRgn(level.x, level.y, level.x + level.w + 1, level.y + level.h + 1, px(d, RADIUS), px(d, RADIUS));
        CombineRgn(r, r, part, RGN_OR);
        DeleteObject(part);
    }
    SetWindowRgn(hwnd, r, 1);
    InvalidateRect(hwnd, null(), 0);
}

/// Zeichnet das Menü in `dc` (Fenstergröße `w` × `h`).
unsafe fn draw(m: &Menu, dc: HDC, w: i32, h: i32) {
    let d = m.dpi;
    // Grund: fast schwarz, damit die abgerundeten Ecken nicht auffallen.
    fill(dc, &RECT { left: 0, top: 0, right: w, bottom: h }, pal().bg);
    let (font, icon) = fonts(d);
    let last = m.levels.len().saturating_sub(1);
    for (li, level) in m.levels.iter().enumerate() {
        let panel = RECT { left: level.x, top: level.y, right: level.x + level.w, bottom: level.y + level.h };
        round(dc, &panel, pal().panel, px(d, RADIUS));
        outline(dc, &panel, pal().border, px(d, RADIUS));
        let mut y = level.y + px(d, PAD);
        for (i, n) in level.items.iter().enumerate() {
            if n.is_sep() {
                let yy = y + px(d, SEP_H) / 2;
                fill(dc, &RECT { left: level.x + px(d, SIDE), top: yy, right: level.x + level.w - px(d, SIDE), bottom: yy + 1 }, pal().border);
                y += px(d, SEP_H);
                continue;
            }
            let row = RECT { left: level.x + px(d, 4), top: y, right: level.x + level.w - px(d, 4), bottom: y + px(d, ITEM_H) };
            // Auswahl: der Punkt unter der Maus/Tastatur in der letzten Spalte;
            // in den Spalten davor der Eintrag, der das Untermenü geöffnet hat.
            let hot = if li == last {
                i == level.sel
            } else {
                m.levels.get(li + 1).is_some_and(|next| next.from == Some(i))
            };
            if hot && n.is_pick() {
                round(dc, &row, pal().hover, px(d, 6));
            }
            let mut left = row.left + px(d, SIDE);
            if let Kind::Slider(v, max) = n.kind {
                // Beschriftung links, Wert und Bahn rechts, Knopf auf dem Wert.
                let (tl, tr, ty) = track_geom(d, &row);
                text(dc, &n.label, &RECT { left, right: tl - px(d, 44), ..row }, font, pal().text, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
                let vt = format!("{v} %");
                text(dc, &vt, &RECT { left: tl - px(d, 44), right: tl - px(d, 8), ..row }, font, pal().sub, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
                let th = px(d, 4).max(2);
                round(dc, &RECT { left: tl, top: ty - th / 2, right: tr, bottom: ty + th / 2 }, mix(pal().bg, pal().text, 0.22), th / 2);
                let kx = slider_x(tl, tr, v, max);
                if kx > tl {
                    round(dc, &RECT { left: tl, top: ty - th / 2, right: kx, bottom: ty + th / 2 }, accent(), th / 2);
                }
                let kr = px(d, 6).max(3);
                round(dc, &RECT { left: kx - kr, top: ty - kr, right: kx + kr, bottom: ty + kr }, pal().text, kr);
                y += px(d, ITEM_H);
                continue;
            }
            if let Kind::Check(on) = n.kind {
                if on {
                    let cr = RECT { left: row.left + px(d, 8), right: left + px(d, 12), ..row };
                    text(dc, "✓", &cr, icon, accent(), DT_LEFT | DT_VCENTER | DT_SINGLELINE);
                }
                left += px(d, 22);
            }
            let color = match n.kind {
                Kind::Label => pal().dim,
                _ => pal().text,
            };
            text(dc, &n.label, &RECT { left, right: row.right - px(d, 24), ..row }, font, color, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
            if let Kind::Sub = n.kind {
                let cr = RECT { left: row.right - px(d, 24), right: row.right - px(d, 10), ..row };
                text(dc, "\u{E76C}", &cr, icon, pal().dim, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
            }
            y += px(d, ITEM_H);
        }
    }
}

/// Eintrag unter (x, y): Spalte und Index.
fn hit(m: &Menu, x: i32, y: i32) -> Option<(usize, usize)> {
    for (li, level) in m.levels.iter().enumerate() {
        if x < level.x || x >= level.x + level.w || y < level.y || y >= level.y + level.h {
            continue;
        }
        let mut top = level.y + px(m.dpi, PAD);
        for (i, n) in level.items.iter().enumerate() {
            let h = if n.is_sep() { px(m.dpi, SEP_H) } else { px(m.dpi, ITEM_H) };
            if y >= top && y < top + h {
                return (!n.is_sep()).then_some((li, i));
            }
            top += h;
        }
    }
    None
}

/// Bahn eines Schiebereglers in einer Zeile: (links, rechts, Mitte).
fn track_geom(d: u32, row: &RECT) -> (i32, i32, i32) {
    let tw = px(d, 96);
    let tr = row.right - px(d, 14);
    (tr - tw, tr, (row.top + row.bottom) / 2)
}

/// Knopfposition (x) für Wert und Höchstwert auf der Bahn.
fn slider_x(tl: i32, tr: i32, v: u8, max: u8) -> i32 {
    let f = if max > 0 { (v.min(max)) as f32 / max as f32 } else { 0.0 };
    tl + ((tr - tl) as f32 * f).round() as i32
}

/// Wert für die Mausposition x auf der Bahn.
fn slider_value(tl: i32, tr: i32, x: i32, max: u8) -> u8 {
    let span = (tr - tl).max(1);
    let f = ((x - tl) as f32 / span as f32).clamp(0.0, 1.0);
    (f * max as f32).round() as u8
}

/// Rechteck der Zeile (li, i) in Fensterkoordinaten.
fn row_rect(m: &Menu, li: usize, i: usize) -> Option<RECT> {
    let level = m.levels.get(li)?;
    let d = m.dpi;
    let mut top = level.y + px(d, PAD);
    for (k, n) in level.items.iter().enumerate() {
        let h = if n.is_sep() { px(d, SEP_H) } else { px(d, ITEM_H) };
        if k == i {
            return Some(RECT { left: level.x + px(d, 4), top, right: level.x + level.w - px(d, 4), bottom: top + h });
        }
        top += h;
    }
    None
}

/// Gerade gezogenen Schieberegler auf die Mausposition x setzen; ruft den
/// Vorschau-Rückruf, wenn sich der Wert ändert.
unsafe fn drag_slider(hwnd: HWND, x: i32) {
    let Some((li, i)) = DRAG.with(|d| d.get()) else { return };
    let mut changed: Option<(usize, u8)> = None;
    MENU.with(|m| {
        let mut g = m.borrow_mut();
        let Some(m) = g.as_mut() else { return };
        let dpi = m.dpi;
        let Some(row) = row_rect(m, li, i) else { return };
        let (tl, tr, _) = track_geom(dpi, &row);
        let Some(node) = m.levels.get_mut(li).and_then(|l| l.items.get_mut(i)) else { return };
        let Kind::Slider(v, max) = node.kind else { return };
        let nv = slider_value(tl, tr, x, max);
        if nv != v {
            node.kind = Kind::Slider(nv, max);
            changed = Some((node.id, nv));
        }
    });
    if let Some((id, v)) = changed {
        LAST_SLIDER.with(|c| c.set(Some((id, v))));
        InvalidateRect(hwnd, null(), 0);
        if let Some(f) = LIVE.with(|l| l.get()) {
            f(id, v);
        }
    }
}

/// Untermenü zum Eintrag (li, i) öffnen; ohne Untermenü nichts.
unsafe fn open_sub(hwnd: HWND, li: usize, i: usize) {
    let mut opened = false;
    MENU.with(|m| {
        let mut g = m.borrow_mut();
        let Some(m) = g.as_mut() else { return };
        if m.levels.len() != li + 1 {
            return;
        }
        let Some(node) = m.levels.get(li).and_then(|l| l.items.get(i)) else { return };
        if node.kids.is_empty() {
            return;
        }
        let mut level = Level { items: node.kids.clone(), sel: 0, from: Some(i), x: 0, y: 0, w: 0, h: 0 };
        level.sel = edge_pick(&level, false);
        m.levels.push(level);
        opened = true;
    });
    if !opened {
        return;
    }
    let dc = GetDC(hwnd);
    MENU.with(|g| {
        let mut b = g.borrow_mut();
        if let Some(m) = b.as_mut() {
            let dpi = m.dpi;
            if let Some(last) = m.levels.last_mut() {
                layout(last, dc, dpi);
            }
        }
    });
    ReleaseDC(hwnd, dc);
    MENU.with(|g| {
        let mut b = g.borrow_mut();
        if let Some(m) = b.as_mut() {
            place(m, hwnd);
        }
    });
}

/// Menü schließen; `id` 0 = abgebrochen. Die erste Wahl gilt: Das Ausblenden
/// meldet dem Fenster selbst den Fokusverlust – der darf die Wahl nicht
/// wieder auf „abgebrochen“ setzen.
unsafe fn finish(hwnd: HWND, id: usize) {
    let mut done = false;
    MENU.with(|m| {
        if let Some(g) = m.borrow_mut().as_mut() {
            if g.chosen.is_none() {
                g.chosen = Some(id);
                g.closed = true;
                done = true;
            }
        }
    });
    if done {
        ShowWindow(hwnd, SW_HIDE);
    }
}

/// Mausposition aus einem Nachrichtenparameter.
fn xy(lp: LPARAM) -> (i32, i32) {
    let v = lp as i32;
    let f = |x: i32| if x > 0x7fff { x - 0x1_0000 } else { x };
    (f(v & 0xffff), f((v >> 16) & 0xffff))
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            // Doppelt gepuffert: kein Flackern beim Auf- und Zuklappen.
            paint_buffered(hwnd, |dc, w, h| {
                MENU.with(|m| {
                    if let Some(g) = m.borrow().as_ref() {
                        draw(g, dc, w, h);
                    }
                });
            });
            0
        }
        WM_ERASEBKGND => 1,
        WM_MOUSEACTIVATE => MA_ACTIVATE as LRESULT,
        WM_MOUSEMOVE => {
            let (x, y) = xy(lp);
            // Schieberegler gezogen: nur den Wert setzen.
            if DRAG.with(|d| d.get()).is_some() {
                drag_slider(hwnd, x);
                return 0;
            }
            let mut sub = None;
            let mut shrunk = false;
            let mut changed = false;
            MENU.with(|m| {
                let mut g = m.borrow_mut();
                let Some(m) = g.as_mut() else { return };
                let Some((li, i)) = hit(m, x, y) else { return };
                // Über einer höheren Spalte: tiefere schließen (und das Fenster
                // wieder kleiner machen, sonst bleibt eine leere Fläche stehen).
                // Ausnahme: derselbe Eintrag, der das Untermenü geöffnet hat,
                // lässt es offen – sonst klappt es beim bloßen Zucken der Maus
                // über dem Eintrag wieder zu, und ein Klick geht daneben.
                let opener = m.levels.get(li + 1).is_some_and(|next| next.from == Some(i));
                if m.levels.len() > li + 1 && !opener {
                    m.levels.truncate(li + 1);
                    shrunk = true;
                }
                if m.levels.get(li).is_some_and(|l| l.sel != i) {
                    m.levels[li].sel = i;
                    changed = true;
                }
                if m.levels.len() == li + 1 && m.levels[li].items.get(i).is_some_and(|n| !n.kids.is_empty()) {
                    sub = Some((li, i));
                }
            });
            if shrunk {
                MENU.with(|g| {
                    let mut b = g.borrow_mut();
                    if let Some(m) = b.as_mut() {
                        place(m, hwnd);
                    }
                });
                changed = false;
            }
            if let Some((li, i)) = sub {
                open_sub(hwnd, li, i);
            } else if changed {
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        WM_LBUTTONDOWN => {
            let (x, y) = xy(lp);
            let hitr = MENU.with(|m| m.borrow().as_ref().and_then(|m| hit(m, x, y)));
            if let Some((li, i)) = hitr {
                let is_slider = MENU.with(|m| m.borrow().as_ref().and_then(|m| m.levels.get(li)?.items.get(i).map(|n| matches!(n.kind, Kind::Slider(..)))).unwrap_or(false));
                if is_slider {
                    DRAG.with(|d| d.set(Some((li, i))));
                    drag_slider(hwnd, x);
                }
            }
            0
        }
        WM_LBUTTONUP => {
            let (x, y) = xy(lp);
            // Schieberegler losgelassen: Wert übernehmen, Menü mit seiner Kennung schließen.
            if let Some((li, i)) = DRAG.with(|d| d.get()) {
                DRAG.with(|d| d.set(None));
                drag_slider(hwnd, x);
                let id = MENU.with(|m| m.borrow().as_ref().and_then(|m| m.levels.get(li)?.items.get(i).map(|n| n.id))).unwrap_or(0);
                finish(hwnd, id);
                return 0;
            }
            let mut pick: Option<(usize, usize, usize, bool)> = None;
            MENU.with(|m| {
                if let Some(g) = m.borrow().as_ref() {
                    if let Some((li, i)) = hit(g, x, y) {
                        if let Some(n) = g.levels.get(li).and_then(|l| l.items.get(i)) {
                            pick = Some((li, i, n.id, n.kids.is_empty()));
                        }
                    }
                }
            });
            match pick {
                Some((_, _, id, true)) => finish(hwnd, id),
                Some((li, i, _, false)) => open_sub(hwnd, li, i),
                None => finish(hwnd, 0),
            }
            0
        }
        WM_KEYDOWN => {
            let key = wp as u16;
            let mut redraw = false;
            let mut done: Option<usize> = None;
            let mut pop = false;
            let mut sub = false;
            MENU.with(|m| {
                let mut g = m.borrow_mut();
                let Some(m) = g.as_mut() else { return };
                let last = m.levels.len().saturating_sub(1);
                match key {
                    VK_UP | VK_DOWN => {
                        if let Some(l) = m.levels.get_mut(last) {
                            l.sel = step(l, l.sel, key == VK_DOWN);
                            redraw = true;
                        }
                    }
                    VK_HOME | VK_END => {
                        if let Some(l) = m.levels.get_mut(last) {
                            l.sel = edge_pick(l, key == VK_END);
                            redraw = true;
                        }
                    }
                    VK_RETURN | VK_SPACE => {
                        if let Some(n) = m.levels.get(last).and_then(|l| l.items.get(l.sel)) {
                            if n.kids.is_empty() {
                                done = Some(n.id);
                            } else {
                                sub = true;
                            }
                        }
                    }
                    VK_ESCAPE => {
                        if last > 0 {
                            pop = true;
                        } else {
                            done = Some(0);
                        }
                    }
                    VK_LEFT => {
                        if last > 0 {
                            pop = true;
                        }
                    }
                    VK_RIGHT => sub = true,
                    _ => {}
                }
            });
            if pop {
                MENU.with(|g| {
                    let mut b = g.borrow_mut();
                    if let Some(m) = b.as_mut() {
                        let last = m.levels.len().saturating_sub(1);
                        if last > 0 {
                            m.levels.truncate(last);
                        }
                        place(m, hwnd);
                    }
                });
            }
            if sub {
                let (li, i) = MENU.with(|g| g.borrow().as_ref().map(|m| (m.levels.len() - 1, m.levels.last().map(|l| l.sel).unwrap_or(0)))).unwrap_or((0, 0));
                open_sub(hwnd, li, i);
            }
            if redraw {
                InvalidateRect(hwnd, null(), 0);
            }
            if let Some(id) = done {
                finish(hwnd, id);
            }
            0
        }
        // Fokus weg (Klick woanders, Alt+Tab): Menü zu. Kurz nach dem Öffnen
        // nicht – sonst schließt es sich beim eigenen Aktivieren.
        WM_ACTIVATE if (wp & 0xffff) as u32 == WA_INACTIVE => {
            let early = MENU.with(|m| m.borrow().as_ref().is_none_or(|m| m.opened.elapsed() < std::time::Duration::from_millis(250)));
            if !early {
                finish(hwnd, 0);
            }
            0
        }
        // Das Ausblenden nach einer Wahl meldet Fokusverlust: nichts tun.
        WM_ACTIVATE => 0,
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// Menüfenster einmalig anlegen (bleibt versteckt).
unsafe fn ensure_window() -> HWND {
    let h = HWND_MENU.with(|h| h.get());
    if !h.is_null() {
        return h;
    }
    let class = w16("LightbarMenu");
    let inst = GetModuleHandleW(null());
    let wc = WNDCLASSW {
        style: CS_DROPSHADOW,
        lpfnWndProc: Some(proc),
        hInstance: inst,
        lpszClassName: class.as_ptr(),
        ..zeroed()
    };
    RegisterClassW(&wc);
    let h = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
        class.as_ptr(),
        w16("").as_ptr(),
        WS_POPUP,
        0,
        0,
        10,
        10,
        null_mut(),
        null_mut(),
        inst,
        null(),
    );
    HWND_MENU.with(|c| c.set(h));
    h
}

/// Menü am Mauszeiger zeigen, gewählte ID zurückgeben (0 = abgebrochen).
pub unsafe fn popup(owner: HWND, items: &[Item]) -> usize {
    popup_with(owner, items, None)
}

/// Zuletzt mit einem Schieberegler gewählter Wert (Kennung, Wert).
pub fn last_slider() -> Option<(usize, u8)> {
    LAST_SLIDER.with(|c| c.get())
}

/// Wie `popup`, meldet Schieberegler-Werte aber schon während des Ziehens an
/// `live` (Vorschau). `live` muss bis zum Ende des Aufrufs gültig bleiben.
pub unsafe fn popup_with(owner: HWND, items: &[Item], live: Option<fn(usize, u8)>) -> usize {
    // Automatisch ausgeblendete Leiste: nach dem Öffnen/Schließen nachsehen.
    crate::bar::autohide_wake_later();
    let hwnd = ensure_window();
    if hwnd.is_null() {
        return 0;
    }
    LIVE.with(|l| l.set(live));
    LAST_SLIDER.with(|c| c.set(None));
    let dpi = GetDpiForWindow(owner).max(96);
    let mut anchor: POINT = zeroed();
    GetCursorPos(&mut anchor);
    let mon = MonitorFromPoint(anchor, MONITOR_DEFAULTTONEAREST);
    let mut mi: MONITORINFO = zeroed();
    mi.cbSize = size_of::<MONITORINFO>() as u32;
    GetMonitorInfoW(mon, &mut mi);
    let mut level = Level { items: nodes(items), sel: 0, from: None, x: 0, y: 0, w: 0, h: 0 };
    level.sel = edge_pick(&level, false);
    let mut menu = Menu { dpi, levels: vec![level], chosen: None, closed: false, work: mi.rcWork, origin: POINT { x: 0, y: 0 }, opened: Instant::now() };
    let dc = GetDC(hwnd);
    if let Some(l) = menu.levels.last_mut() {
        layout(l, dc, dpi);
    }
    ReleaseDC(hwnd, dc);
    // Fensterlage für die erste Spalte: über dem Mauszeiger, wenn unten kein
    // Platz ist (Leiste unten), sonst darunter. Später bleibt sie fest.
    let pad = px(dpi, PAD);
    let w0 = menu.levels[0].w + 2 * pad;
    let h0 = menu.levels[0].h + 2 * pad;
    let ox = (anchor.x - px(dpi, 8)).min(mi.rcWork.right - w0).max(mi.rcWork.left);
    let above = anchor.y - h0;
    let oy = if above > mi.rcWork.top { above } else { anchor.y.min(mi.rcWork.bottom - h0) };
    menu.origin = POINT { x: ox, y: oy };
    MENU.with(|m| *m.borrow_mut() = Some(menu));
    // Vor dem Aktivieren merken, wer vorne war – beim Abbruch kommt es zurück.
    let prev = GetForegroundWindow();
    ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    MENU.with(|g| {
        let mut b = g.borrow_mut();
        if let Some(m) = b.as_mut() {
            place(m, hwnd);
        }
    });
    force_foreground(owner);
    // Muss vor dem Aktivieren stehen: Das Startmenü darf sich jetzt nicht
    // wegen Fokusverlust ausblenden.
    MENU_OPEN.store(true, Ordering::Relaxed);
    SetForegroundWindow(hwnd);
    SetFocus(hwnd);
    SetCapture(hwnd);
    let mut msg: MSG = zeroed();
    loop {
        let closed = MENU.with(|m| m.borrow().as_ref().is_none_or(|m| m.closed));
        if closed || GetMessageW(&mut msg, null_mut(), 0, 0) <= 0 {
            break;
        }
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    MENU_OPEN.store(false, Ordering::Relaxed);
    LIVE.with(|l| l.set(None));
    DRAG.with(|d| d.set(None));
    ReleaseCapture();
    ShowWindow(hwnd, SW_HIDE);
    let chosen = MENU.with(|m| m.borrow_mut().take().and_then(|m| m.chosen)).unwrap_or(0);
    // Abgebrochen: Der vorherige Vordergrund (z. B. das Startmenü) bekommt den
    // Fokus zurück und bleibt offen.
    if chosen == 0 && !prev.is_null() && IsWindow(prev) != 0 && IsWindowVisible(prev) != 0 {
        force_foreground(prev);
    }
    PostMessageW(owner, WM_NULL, 0, 0);
    chosen
}

// ---------------------------------------------------------------- Energie

const P_LOCK: usize = 901;
const P_LOGOFF: usize = 902;
const P_SLEEP: usize = 903;
const P_RESTART: usize = 904;
const P_SHUTDOWN: usize = 905;
const P_HIBERNATE: usize = 906;

/// Ist der Ruhezustand eingeschaltet?
fn hibernate_offered() -> bool {
    let mut on: u32 = 0;
    let mut size = size_of::<u32>() as u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w16(r"SYSTEM\CurrentControlSet\Control\Power").as_ptr(),
            w16("HibernateEnabled").as_ptr(),
            RRF_RT_REG_DWORD,
            null_mut(),
            &mut on as *mut u32 as *mut _,
            &mut size,
        )
    };
    // Nicht lesbar: anbieten.
    r != 0 || on != 0
}

fn power_items() -> Vec<Item<'static>> {
    let mut v = vec![
        Item::Cmd(P_LOCK, t!("Sperren", "Lock")),
        Item::Cmd(P_LOGOFF, t!("Abmelden", "Sign out")),
        Item::Sep,
        Item::Cmd(P_SLEEP, t!("Energie sparen", "Sleep")),
    ];
    if hibernate_offered() {
        v.push(Item::Cmd(P_HIBERNATE, t!("Ruhezustand", "Hibernate")));
    }
    v.push(Item::Cmd(P_RESTART, t!("Neu starten", "Restart")));
    v.push(Item::Cmd(P_SHUTDOWN, t!("Herunterfahren", "Shut down")));
    v
}

/// Führt eine Energie-Aktion aus; `false`, wenn die ID keine war.
pub unsafe fn power_action(id: usize) -> bool {
    match id {
        P_LOCK => {
            LockWorkStation();
        }
        P_LOGOFF => {
            ExitWindowsEx(EWX_LOGOFF, 0);
        }
        P_SLEEP => {
            SetSuspendState(0, 0, 0);
        }
        P_HIBERNATE => {
            // 1 = Ruhezustand; ohne Schlafdatei über shutdown.exe.
            if SetSuspendState(1, 0, 0) == 0 {
                shell_open("shutdown.exe", "/h", SW_HIDE);
            }
        }
        P_RESTART => shell_open("shutdown.exe", "/r /t 0", SW_HIDE),
        P_SHUTDOWN => shell_open("shutdown.exe", "/s /t 0", SW_HIDE),
        _ => return false,
    }
    true
}

pub unsafe fn power_menu(owner: HWND) -> bool {
    let id = popup(owner, &power_items());
    id != 0 && power_action(id)
}

pub unsafe fn account_menu(owner: HWND) -> bool {
    let id = popup(
        owner,
        &[
            Item::Cmd(1, t!("Kontoeinstellungen ändern", "Change account settings")),
            Item::Sep,
            Item::Cmd(P_LOCK, t!("Sperren", "Lock")),
            Item::Cmd(P_LOGOFF, t!("Abmelden", "Sign out")),
        ],
    );
    match id {
        1 => shell_open("ms-settings:yourinfo", "", SW_SHOWNORMAL),
        0 => return false,
        other => {
            power_action(other);
        }
    }
    true
}

/// Terminal starten; ohne Windows Terminal auf PowerShell ausweichen.
unsafe fn terminal(admin: bool) {
    let verb = if admin { "runas" } else { "open" };
    if !shell_exec(verb, "wt.exe", "") {
        shell_exec(verb, "powershell.exe", "");
    }
}

/// Das Win+X-Menü (Rechtsklick auf Start).
pub unsafe fn winx(owner: HWND) {
    let id = popup(
        owner,
        &[
            Item::Cmd(1, t!("Installierte Apps", "Installed apps")),
            Item::Cmd(2, t!("Energieoptionen", "Power Options")),
            Item::Cmd(3, t!("Ereignisanzeige", "Event Viewer")),
            Item::Cmd(4, "System"),
            Item::Cmd(5, t!("Geräte-Manager", "Device Manager")),
            Item::Cmd(6, t!("Netzwerkverbindungen", "Network Connections")),
            Item::Cmd(7, t!("Datenträgerverwaltung", "Disk Management")),
            Item::Cmd(8, t!("Computerverwaltung", "Computer Management")),
            Item::Sep,
            Item::Cmd(9, "Terminal"),
            Item::Cmd(10, t!("Terminal (Administrator)", "Terminal (Admin)")),
            Item::Sep,
            Item::Cmd(11, t!("Task-Manager", "Task Manager")),
            Item::Cmd(12, t!("Einstellungen", "Settings")),
            Item::Cmd(13, t!("Datei-Explorer", "File Explorer")),
            Item::Cmd(14, t!("Suchen", "Search")),
            Item::Cmd(15, t!("Ausführen", "Run")),
            Item::Sep,
            Item::Sub(t!("Herunterfahren oder abmelden", "Shut down or sign out"), power_items()),
            Item::Cmd(16, "Desktop"),
        ],
    );
    match id {
        1 => shell_open("ms-settings:appsfeatures", "", SW_SHOWNORMAL),
        2 => shell_open("ms-settings:powersleep", "", SW_SHOWNORMAL),
        3 => shell_open("eventvwr.msc", "", SW_SHOWNORMAL),
        4 => shell_open("ms-settings:about", "", SW_SHOWNORMAL),
        5 => shell_open("devmgmt.msc", "", SW_SHOWNORMAL),
        6 => shell_open("ms-settings:network-status", "", SW_SHOWNORMAL),
        7 => shell_open("diskmgmt.msc", "", SW_SHOWNORMAL),
        8 => shell_open("compmgmt.msc", "", SW_SHOWNORMAL),
        9 => terminal(false),
        10 => terminal(true),
        11 => shell_open("taskmgr.exe", "", SW_SHOWNORMAL),
        12 => shell_open("ms-settings:", "", SW_SHOWNORMAL),
        13 => shell_open("explorer.exe", "", SW_SHOWNORMAL),
        14 => crate::start::toggle(true),
        15 => send_keys(&[(VK_LWIN, false), (b'R' as u16, false), (b'R' as u16, true), (VK_LWIN, true)]),
        16 => send_keys(&[(VK_LWIN, false), (b'D' as u16, false), (b'D' as u16, true), (VK_LWIN, true)]),
        other => {
            power_action(other);
        }
    }
}

// ---------------------------------------------------------------- Tests

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slider_value_follows_track() {
        let (tl, tr, max) = (100, 196, 80);
        assert_eq!(slider_value(tl, tr, tl - 20, max), 0);
        assert_eq!(slider_value(tl, tr, tl, max), 0);
        assert_eq!(slider_value(tl, tr, tr, max), 80);
        assert_eq!(slider_value(tl, tr, tr + 50, max), 80);
        assert_eq!(slider_value(tl, tr, (tl + tr) / 2, max), 40);
        // Umkehrung: Knopfposition eines Werts ergibt denselben Wert.
        for v in [0u8, 1, 22, 40, 79, 80] {
            let x = slider_x(tl, tr, v, max);
            assert_eq!(slider_value(tl, tr, x, max), v);
        }
    }

    fn at(x: i32, y: i32) -> LPARAM {
        (((y as u32) << 16) | (x as u32 & 0xffff)) as LPARAM
    }

    /// Mitte eines Eintrags einer Spalte in Fensterkoordinaten.
    fn center(level: usize, item: usize) -> (i32, i32) {
        MENU.with(|m| {
            let g = m.borrow();
            let m = g.as_ref().unwrap();
            let l = &m.levels[level];
            let mut top = l.y + px(m.dpi, PAD);
            for (i, n) in l.items.iter().enumerate() {
                let h = if n.is_sep() { px(m.dpi, SEP_H) } else { px(m.dpi, ITEM_H) };
                if i == item {
                    return (l.x + l.w / 2, top + h / 2);
                }
                top += h;
            }
            (0, 0)
        })
    }

    #[test]
    fn submenu_item_is_clickable() {
        unsafe {
            let hwnd = ensure_window();
            assert!(!hwnd.is_null());
            // Untermenü ganz unten: Es muss an seinem Eintrag stehen, nicht oben.
            let items = vec![
                Item::Cmd(1, "A"),
                Item::Cmd(2, "B"),
                Item::Cmd(3, "C"),
                Item::Sub("D", vec![Item::Cmd(7, "D1"), Item::Cmd(8, "D2")]),
            ];
            let level = Level { items: nodes(&items), sel: 0, from: None, x: 0, y: 0, w: 0, h: 0 };
            let menu = Menu {
                dpi: 96,
                levels: vec![level],
                chosen: None,
                closed: false,
                work: RECT { left: 0, top: 0, right: 2000, bottom: 1000 },
                origin: POINT { x: 100, y: 100 },
                opened: Instant::now(),
            };
            MENU.with(|m| *m.borrow_mut() = Some(menu));
            let dc = GetDC(hwnd);
            MENU.with(|m| layout(m.borrow_mut().as_mut().unwrap().levels.last_mut().unwrap(), dc, 96));
            ReleaseDC(hwnd, dc);
            MENU.with(|m| place(m.borrow_mut().as_mut().unwrap(), hwnd));
            // Maus auf den Eintrag mit Untermenü: Es öffnet sich.
            let (x, y) = center(0, 3);
            SendMessageW(hwnd, WM_MOUSEMOVE, 0, at(x, y));
            let opened = MENU.with(|m| m.borrow().as_ref().unwrap().levels.len());
            assert_eq!(opened, 2, "submenu did not open");
            // Noch eine Mausbewegung auf demselben Eintrag: Es bleibt offen.
            SendMessageW(hwnd, WM_MOUSEMOVE, 0, at(x, y));
            let still = MENU.with(|m| m.borrow().as_ref().unwrap().levels.len());
            assert_eq!(still, 2, "submenu closed on its own row");
            let (hint, vint, h, v) = MENU.with(|m| {
                let g = m.borrow();
                let l = &g.as_ref().unwrap().levels[1];
                (l.x, l.y, l.w, l.h)
            });
            assert!(hint > 0 && vint > 0 && h > 0 && v > 0);
            // Oberkante des Untermenüs liegt am Eintrag, nicht an der Spalte.
            assert!(vint > y - px(96, ITEM_H), "submenu not at its row: {vint} vs {y}");
            // Klick auf den zweiten Eintrag des Untermenüs.
            let (sx, sy) = center(1, 1);
            SendMessageW(hwnd, WM_LBUTTONUP, 0, at(sx, sy));
            let done = MENU.with(|m| {
                let g = m.borrow();
                let m = g.as_ref().unwrap();
                (m.chosen, m.closed)
            });
            assert_eq!(done, (Some(8), true));
            // Fokusverlust nach der Wahl (kommt beim Ausblenden): Wahl bleibt.
            SendMessageW(hwnd, WM_ACTIVATE, WA_INACTIVE as usize, 0);
            let after = MENU.with(|m| m.borrow().as_ref().unwrap().chosen);
            assert_eq!(after, Some(8));
            MENU.with(|m| *m.borrow_mut() = None);
        }
    }
}

// ---------------------------------------------------------------- Prüfbild

/// Zeichnet das Energie-Menü in eine Bitmap und schreibt sie als BMP
/// (Diagnose `--menu-test`, ohne Fenster). Gibt den Pfad zurück.
pub unsafe fn save_picture() -> Option<std::path::PathBuf> {
    let dpi = 96;
    let mut level = Level { items: nodes(&power_items()), sel: 1, from: None, x: 0, y: 0, w: 0, h: 0 };
    let w = 320;
    let h = 300;
    let dc = CreateCompatibleDC(null_mut());
    // Pixel als BGRA auslesen und als BMP schreiben.
    let mut info: BITMAPINFO = zeroed();
    info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    info.bmiHeader.biWidth = w;
    info.bmiHeader.biHeight = -h;
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    info.bmiHeader.biCompression = BI_RGB as u32;
    let mut bits: *mut std::ffi::c_void = null_mut();
    let dib = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    let old = SelectObject(dc, dib);
    layout(&mut level, dc, dpi);
    let menu = Menu { dpi, levels: vec![level], chosen: None, closed: false, work: RECT { left: 0, top: 0, right: w, bottom: h }, origin: POINT { x: 0, y: 0 }, opened: Instant::now() };
    draw(&menu, dc, w, h);
    let pixels = std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize);
    let mut out = Vec::with_capacity(pixels.len() + 54);
    let size = (pixels.len() + 54) as u32;
    // BMP-Zeilen laufen von unten nach oben: Höhe negativ eintragen, weil die
    // Pixel schon oben-anfangen geschrieben sind.
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&[0u8; 4]);
    out.extend_from_slice(&54u32.to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&w.to_le_bytes());
    out.extend_from_slice(&(-h).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(pixels.len() as u32).to_le_bytes());
    out.extend_from_slice(&[0u8; 16]);
    out.extend_from_slice(pixels);
    SelectObject(dc, old);
    DeleteDC(dc);
    DeleteObject(dib);
    let path = data_dir()?.join("menu-test.bmp");
    std::fs::write(&path, out).ok()?;
    Some(path)
}
