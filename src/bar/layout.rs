//! Aus `bar.rs` ausgelagert: Layout der Leiste (waagerecht/senkrecht) und die Dock-Rechtecke.

use std::mem::zeroed;
use std::sync::atomic::Ordering;


use crate::settings::BarSize;
use crate::tray::{self};
use crate::glass;
use super::*;

/// Nicht vorhandene Elemente haben ein leeres Rechteck (trifft nie, zeichnet nichts).
pub(super) struct Layout {
    pub(super) usage: RECT,
    pub(super) show_usage: bool,
    pub(super) taskmgr: RECT,
    pub(super) start: RECT,
    /// Suche (leer, wenn in Windows ausgeschaltet) und wie: 1 Symbol, 2 Suchfeld,
    /// 3 Symbol mit Beschriftung.
    pub(super) search: RECT,
    pub(super) search_mode: u32,
    /// Aufgabenansicht (leer, wenn ausgeschaltet).
    pub(super) taskview: RECT,
    /// Kann kürzer sein als die Gruppenliste, wenn nicht alle Buttons passen.
    pub(super) tasks: Vec<RECT>,
    pub(super) tray: Vec<RECT>,
    pub(super) chevron: Option<RECT>,
    /// "…"-Knopf, wenn nicht alle App-Buttons Platz haben.
    pub(super) more: Option<RECT>,
    /// Eingabesprache (leer, wenn nicht angezeigt).
    pub(super) kbd: RECT,
    pub(super) status: RECT,
    pub(super) clock: RECT,
    pub(super) desktop: RECT,
}

/// Maße der Leiste (logische Pixel) je Größe. "Klein" entspricht der
/// Windows-Einstellung "Kleinere Taskleistenschaltflächen anzeigen", "Normal"
/// der Standard-Taskleiste; "Groß" und "Sehr groß" skalieren alles mit.
#[derive(Debug)]
pub(super) struct Metrics {
    pub(super) bar_h: i32,
    /// Breite einer senkrechten Leiste.
    pub(super) bar_w_v: i32,
    pub(super) btn_w: i32,
    pub(super) btn_h: i32,
    pub(super) icon: i32,
    /// Textschrift (Uhr, Eingabesprache, Usage) und Symbolschrift.
    pub(super) font: i32,
    pub(super) icon_font: i32,
    pub(super) tray_w: i32,
    pub(super) tray_icon: i32,
    pub(super) glyph_w: i32,
    pub(super) kbd_w: i32,
    /// Senkrechte Leiste: Zeilenhöhen von Uhr, Status und Eingabesprache.
    pub(super) clock_h_v: i32,
    pub(super) status_h_v: i32,
    pub(super) kbd_h_v: i32,
}

pub(super) const fn metrics(size: BarSize) -> Metrics {
    let normal = Metrics {
        bar_h: BAR_H,
        bar_w_v: BAR_W_V,
        btn_w: BTN_W,
        btn_h: BTN_H,
        icon: ICON,
        font: 12,
        icon_font: 16,
        tray_w: TRAY_W,
        tray_icon: TRAY_ICON,
        glyph_w: STATUS_GLYPH_W,
        kbd_w: KBD_W,
        clock_h_v: 44,
        status_h_v: 36,
        kbd_h_v: KBD_H_V,
    };
    match size {
        BarSize::Small => Metrics { bar_h: 40, btn_w: 36, btn_h: 32, icon: 20, ..normal },
        BarSize::Large => Metrics { bar_h: 56, bar_w_v: 84, btn_w: 52, btn_h: 48, icon: 28, font: 14, icon_font: 18, tray_w: 32, tray_icon: 20, glyph_w: 30, kbd_w: 46, clock_h_v: 50, status_h_v: 40, kbd_h_v: 46 },
        BarSize::XLarge => Metrics { bar_h: 64, bar_w_v: 96, btn_w: 60, btn_h: 56, icon: 32, font: 16, icon_font: 20, tray_w: 36, tray_icon: 24, glyph_w: 34, kbd_w: 52, clock_h_v: 56, status_h_v: 44, kbd_h_v: 52 },
        BarSize::Normal | BarSize::Auto => normal,
    }
}

/// Größe der Leisten: eigene Wahl, sonst wie Windows (klein oder normal).
pub(super) fn bar_size() -> BarSize {
    crate::settings::get().bar_size.resolve(crate::display::small_buttons())
}

/// Breite der Usage-Anzeige: wächst mit der Schrift.
pub(super) const fn usage_w(m: &Metrics) -> i32 {
    USAGE_W * m.font / 12
}

/// Breite der Uhr, wenn es eng wird: das frühere feste Maß, mit der Schrift skaliert.
pub(super) const fn clock_fallback_w(m: &Metrics) -> i32 {
    CLOCK_W * m.font / 12
}

pub(super) struct LayoutInput {
    /// Breite des Fensters.
    pub(super) width: i32,
    /// Senkrechte Leiste (links/rechts): Länge = Höhe des Fensters.
    pub(super) vertical: bool,
    pub(super) length: i32,
    pub(super) dpi: u32,
    pub(super) n_tasks: usize,
    /// Angezeigte Tray-Icons (ohne die, die Windows ohnehin ausblendet).
    pub(super) n_tray: usize,
    /// Gibt es ausgeblendete Tray-Icons (Überlauf-Pfeil nötig)?
    pub(super) hidden_tray: bool,
    pub(super) battery: bool,
    /// Eingabesprache anzeigen (mehrere Layouts, nur Hauptleiste).
    pub(super) kbd: bool,
    /// Hauptleiste: mit Infobereich, Status, Usage und Task-Manager. Zweitleisten
    /// zeigen wie bei Windows nur Start, Apps und Uhr.
    pub(super) primary: bool,
    pub(super) usage: bool,
    pub(super) align_left: bool,
    /// Größe der Leiste (nie `Auto`, siehe `bar_size`).
    pub(super) size: BarSize,
    /// "Desktop anzeigen"-Ecke ganz außen (Windows-Einstellung).
    pub(super) desktop_corner: bool,
    /// Suche: 0 aus, 1 Symbol, 2 Suchfeld, 3 Symbol mit Beschriftung.
    pub(super) search: u32,
    pub(super) task_view: bool,
    /// Breite der Uhr samt Rand (logische Pixel): gemessen in Format, Schrift
    /// und Größe der Leiste (12 h ist breiter, "nur Uhrzeit" schmaler).
    pub(super) clock_w: i32,
    /// Polster des Docks am rechten (bzw. unteren) Rand in logischen Pixeln;
    /// 0 = kein Dock. Der Systembereich rückt um diesen Wert von der Kante
    /// weg, damit die Glas-Pille um ihn herum symmetrisch Platz hat.
    pub(super) dock: u8,
}

/// Polster des Docks in logischen Pixeln: Vorschau des Reglers, sonst
/// Einstellung; 0, wenn die Leiste nicht durchsichtig ist (kein Dock).
pub(super) fn dock_pad_logical(settings: &crate::settings::Settings) -> u8 {
    let pa = PREVIEW_ALPHA.load(Ordering::Relaxed);
    let transparency = if pa != 255 { pa } else { settings.transparency };
    if transparency == 0 {
        return 0;
    }
    let pl = PREVIEW_DOCK_LEN.load(Ordering::Relaxed);
    if pl != 255 { pl } else { settings.dock_len }
}

/// Kleinste Buttonbreite, bevor Buttons wegfallen (Symbol 24 px + Rand).
pub(super) const BTN_MIN_W: i32 = 32;

/// Aufteilung der Leiste. Wird es eng (Hochkant-Bildschirm, viele Apps),
/// weicht die Leiste stufenweise aus: Tray-Icons wandern in den Überlauf,
/// dann verschwindet die Usage-Anzeige, dann werden die Buttons schmaler und
/// zuletzt fallen Buttons am Ende weg, statt sich mit dem Rest zu überlappen.
#[cfg(test)]
pub(super) fn layout(i: &LayoutInput) -> Layout {
    // Tests laufen unabhängig von der Stil-Einstellung des Nutzers (klassisch).
    layout_styled(i, false)
}

/// Aufteilung passend zum Stil: `pills` = neuer Look (Lücke zwischen
/// Start-Gruppe und App-Symbolen, damit drei Pillen Platz haben).
pub(super) fn layout_styled(i: &LayoutInput, pills: bool) -> Layout {
    // Große Leiste auf kleinem Bildschirm: Passt nicht einmal der "…"-Knopf,
    // bekommen die Elemente normale Größe (die Leiste bleibt so dick).
    let big = matches!(i.size, BarSize::Large | BarSize::XLarge);
    if i.vertical {
        let l = layout_vertical_styled(i, pills);
        if big && l.tasks.len() < i.n_tasks && l.more.is_none() {
            return layout_vertical_styled(&LayoutInput { size: BarSize::Normal, ..*i }, pills);
        }
        return l;
    }
    let l = layout_horizontal_styled(i, pills);
    if !cramped(&l, i) {
        return l;
    }
    // Reicht der Platz selbst nach allem Ausweichen nicht (sehr schmale Leiste:
    // kein Platz mehr für den "…"-Knopf), bekommt eine breite Uhr
    // (12-Stunden-Format, Wochentag, eigenes Format) nur das Standardmaß.
    let fallback = clock_fallback_w(&metrics(i.size));
    let i2 = LayoutInput { clock_w: i.clock_w.min(fallback), ..*i };
    let l = if i.clock_w > fallback { layout_horizontal_styled(&i2, pills) } else { l };
    if !big || !cramped(&l, &i2) {
        return l;
    }
    let normal = LayoutInput { size: BarSize::Normal, clock_w: i2.clock_w.min(clock_fallback_w(&metrics(BarSize::Normal))), ..*i };
    let mut l = layout_horizontal_styled(&normal, pills);
    // Mittig in der dickeren Leiste; die Desktop-Ecke reicht über die ganze Höhe.
    let h = px(i.dpi, metrics(i.size).bar_h);
    let dy = (h - px(i.dpi, BAR_H)) / 2;
    let down = |r: &mut RECT| {
        r.top += dy;
        r.bottom += dy;
    };
    for r in [&mut l.usage, &mut l.taskmgr, &mut l.start, &mut l.search, &mut l.taskview, &mut l.kbd, &mut l.status, &mut l.clock] {
        down(r);
    }
    for r in l.tasks.iter_mut().chain(l.tray.iter_mut()).chain(l.chevron.iter_mut()).chain(l.more.iter_mut()) {
        down(r);
    }
    l.desktop.bottom = h;
    l
}

/// Waagerechte Aufteilung ohne Notlösung nicht mehr möglich: Apps fehlen ohne
/// "…"-Knopf, oder die linke Gruppe reicht in die rechte hinein.
pub(super) fn cramped(l: &Layout, i: &LayoutInput) -> bool {
    let set = |r: &RECT| r.right > r.left;
    let left_end = [Some(l.start), Some(l.search), Some(l.taskview), l.tasks.last().copied(), l.more].into_iter().flatten().filter(set).map(|r| r.right).max().unwrap_or(0);
    let right_start = [l.chevron, l.tray.first().copied(), Some(l.kbd), Some(l.status), Some(l.clock)].into_iter().flatten().filter(set).map(|r| r.left).min().unwrap_or(i.width);
    (l.tasks.len() < i.n_tasks && l.more.is_none()) || left_end > right_start
}

/// Waagerechte Aufteilung; `pills` = neuer Stil (drei Pillen).
pub(super) fn layout_horizontal_styled(i: &LayoutInput, pills: bool) -> Layout {
    let (w, dpi) = (i.width, i.dpi);
    let gap = px(dpi, BTN_GAP);
    // Neuer Stil: etwas mehr Abstand zwischen Start-Gruppe und Apps, damit
    // die linke Pille und die App-Pille getrennt sichtbar sind.
    let group_gap = if pills { px(dpi, 10) } else { 0 };
    let m = metrics(i.size);
    let h = px(dpi, m.bar_h);
    let top = (h - px(dpi, m.btn_h)) / 2;
    let bottom = top + px(dpi, m.btn_h);
    let empty = RECT { left: 0, top, right: 0, bottom };

    // Rechte Seite von außen nach innen. Die Desktop-Ecke nur, wenn sie in
    // Windows eingeschaltet ist; die Uhr sitzt knapp daneben.
    let desktop = RECT { left: w - if i.desktop_corner { px(dpi, DESKTOP_W) } else { 0 }, top: 0, right: w, bottom: h };
    let clock_r = desktop.left - px(dpi, CLOCK_EDGE_GAP) - px(dpi, i.dock as i32);
    let clock = RECT { left: clock_r - px(dpi, i.clock_w), top, right: clock_r, bottom };
    let status = if i.primary {
        let glyphs = 2 + i.battery as i32;
        let status_r = clock.left - px(dpi, 4);
        RECT { left: status_r - glyphs * px(dpi, m.glyph_w) - px(dpi, 16), top, right: status_r, bottom }
    } else {
        RECT { left: clock.left, right: clock.left, ..empty }
    };
    // Eingabesprache links neben den Status-Symbolen, wie bei Windows.
    let kbd_rect = |on: bool| {
        if on {
            let r = status.left - px(dpi, 4);
            RECT { left: r - px(dpi, m.kbd_w), top, right: r, bottom }
        } else {
            RECT { left: status.left, right: status.left, ..empty }
        }
    };
    let tray_r = |kbd: bool| kbd_rect(kbd).left - px(dpi, 4);
    let tw = px(dpi, m.tray_w);
    let n_tray = if i.primary { i.n_tray } else { 0 };
    let chevron_needed = |shown: usize| i.primary && (i.hidden_tray || shown < n_tray);
    let right_start = |kbd: bool, shown: usize| tray_r(kbd) - (shown as i32 + chevron_needed(shown) as i32) * tw;

    // Linke Seite: Usage, dann Task-Manager.
    let margin = px(dpi, 8);
    let left_end = |usage: bool| match (i.primary, usage) {
        (false, _) => 0,
        (true, true) => margin + px(dpi, usage_w(&m)) + px(dpi, 4) + px(dpi, TASKMGR_W),
        (true, false) => margin + px(dpi, TASKMGR_W),
    };

    let count = i.n_tasks as i32 + 1;
    // Suche und Aufgabenansicht hinter Start, wie in Windows eingeschaltet
    // (Suchfeld breit, Symbol mit Beschriftung mittel, sonst wie ein Button).
    let search_w = |mode: u32, bw: i32| match mode {
        0 => 0,
        1 => bw,
        2 => px(dpi, 160),
        _ => px(dpi, 104),
    };
    let extra = |mode: u32, tv: bool, bw: i32| {
        let s = search_w(mode, bw);
        (if s > 0 { s + gap } else { 0 }) + if tv { bw + gap } else { 0 }
    };
    let need = |mode: u32, tv: bool, bw: i32| count * bw + (count - 1) * gap + extra(mode, tv, bw) + group_gap;
    let room = |usage: bool, kbd: bool, shown: usize| right_start(kbd, shown) - left_end(usage) - 2 * gap;
    let (mut usage, mut shown, mut bw, mut search, mut task_view) = (i.primary && i.usage, n_tray, px(dpi, m.btn_w), i.search, i.task_view);
    let mut kbd = i.primary && i.kbd;
    let min_bw = px(dpi, BTN_MIN_W);
    // Ausweichen in dieser Reihenfolge; Suche, Aufgabenansicht und zuletzt die
    // Eingabesprache fallen erst weg, wenn selbst die schmalsten Buttons nicht
    // passen (Apps gehen vor).
    while need(search, task_view, bw) > room(usage, kbd, shown) {
        if shown > 0 {
            shown -= 1;
        } else if usage {
            usage = false;
        } else if search >= 2 {
            search = 1; // Suchfeld wird zum Symbol.
        } else if bw > min_bw {
            bw = ((room(usage, kbd, shown) - extra(search, task_view, bw) - group_gap + gap) / count - gap).clamp(min_bw, bw - 1);
        } else if task_view {
            task_view = false;
        } else if search > 0 {
            search = 0;
        } else if kbd {
            kbd = false;
        } else {
            break;
        }
    }
    let kbd_r = kbd_rect(kbd);
    let tray_r = tray_r(kbd);

    // Apps: mittig (über die ganze Breite) oder links, wie in Windows eingestellt;
    // nie über die Elemente links und rechts hinaus.
    let lo = left_end(usage) + gap;
    let hi = right_start(kbd, shown) - gap;
    let fixed = extra(search, task_view, bw) + group_gap;
    let fit = (((hi - lo - fixed + gap) / (bw + gap)).max(1) as usize).min(count as usize);
    let total = (count * bw + (count - 1) * gap).min(fit as i32 * (bw + gap) - gap) + fixed;
    let mut x = if i.align_left { lo } else { ((w - total) / 2).clamp(lo, (hi - total).max(lo)) };
    let mut next = |width: i32| {
        let r = RECT { left: x, top, right: x + width, bottom };
        x += width + gap;
        r
    };
    let start = next(bw);
    let search_r = if search > 0 { next(search_w(search, bw)) } else { empty };
    let taskview = if task_view { next(bw) } else { empty };
    if group_gap > 0 {
        x += group_gap;
    }
    // Neuer Stil: die Lücke vor den Apps ist verbraucht; der nächste Knopf
    // beginnt danach.
    let mut next = |width: i32| {
        let r = RECT { left: x, top, right: x + width, bottom };
        x += width + gap;
        r
    };
    // Passen nicht alle, wird der letzte Platz zum "…"-Knopf für den Rest.
    let overflow = fit - 1 < i.n_tasks && fit >= 2;
    let n_shown = if overflow { fit - 2 } else { (fit - 1).min(i.n_tasks) };
    let tasks = (0..n_shown).map(|_| next(bw)).collect();
    let more = overflow.then(|| next(bw));

    let tray_l = tray_r - shown as i32 * tw;
    let tray = (0..shown as i32).map(|n| RECT { left: tray_l + n * tw, top, right: tray_l + (n + 1) * tw, bottom }).collect();
    let chevron = chevron_needed(shown).then(|| RECT { left: tray_l - tw, top, right: tray_l, bottom });
    let usage_r = if usage { RECT { left: margin, top, right: margin + px(dpi, usage_w(&m)), bottom } } else { empty };
    let taskmgr = if i.primary {
        // Direkt rechts neben der Usage-Anzeige (oder ganz links, wenn die aus ist).
        let tm_left = if usage { usage_r.right + px(dpi, 4) } else { margin };
        RECT { left: tm_left, top, right: tm_left + px(dpi, TASKMGR_W), bottom }
    } else {
        empty
    };
    Layout { usage: usage_r, show_usage: usage, taskmgr, start, search: search_r, search_mode: search, taskview, tasks, tray, chevron, more, kbd: kbd_r, status, clock, desktop }
}

/// Aufteilung einer senkrechten Leiste (links oder rechts): oben der
/// Task-Manager, dann Start und Apps (oben oder mittig, wie in Windows
/// eingestellt), unten Infobereich als Raster, Status, Uhr und die Ecke
/// "Desktop anzeigen". Bei Platzmangel wie waagerecht: Tray-Icons in den
/// Überlauf, flachere Buttons, "…"-Knopf. Die Usage-Anzeige passt nicht in
/// eine Spalte und entfällt.
/// Senkrechte Aufteilung; `pills` = neuer Stil (drei Pillen).
pub(super) fn layout_vertical_styled(i: &LayoutInput, pills: bool) -> Layout {
    let (w, len, dpi) = (i.width, i.length, i.dpi);
    let gap = px(dpi, BTN_GAP);
    let group_gap = if pills { px(dpi, 10) } else { 0 };
    let m = metrics(i.size);
    let margin = px(dpi, 4);
    let (left, right) = (margin, w - margin);
    let row = |top: i32, h: i32| RECT { left, top, right, bottom: top + h };
    let empty = RECT { left, top: 0, right: left, bottom: 0 };

    // Unten von außen nach innen.
    let desktop = RECT { left: 0, top: len - if i.desktop_corner { px(dpi, DESKTOP_W) } else { 0 }, right: w, bottom: len };
    let clock = row(desktop.top - px(dpi, CLOCK_EDGE_GAP) - px(dpi, i.dock as i32) - px(dpi, m.clock_h_v), px(dpi, m.clock_h_v));
    let status = if i.primary { row(clock.top - px(dpi, 4) - px(dpi, m.status_h_v), px(dpi, m.status_h_v)) } else { RECT { top: clock.top, bottom: clock.top, ..empty } };
    let n_tray = if i.primary { i.n_tray } else { 0 };
    let cell = px(dpi, m.tray_w);
    let cols = ((right - left) / cell).max(1);
    let chevron_needed = |shown: usize| i.primary && (i.hidden_tray || shown < n_tray);
    let tray_rows = |shown: usize| (shown as i32 + chevron_needed(shown) as i32 + cols - 1) / cols;
    // Eingabesprache als eigene Zeile über den Status-Symbolen.
    let kbd = if i.primary && i.kbd { row(status.top - px(dpi, 4) - px(dpi, m.kbd_h_v), px(dpi, m.kbd_h_v)) } else { RECT { top: status.top, bottom: status.top, ..empty } };
    let tray_top = |shown: usize| kbd.top - px(dpi, 4) - tray_rows(shown) * cell;

    let top_end = if i.primary { px(dpi, 8) + px(dpi, TASKMGR_W) } else { 0 };
    // Start, dann Suche (als Symbol) und Aufgabenansicht, wenn eingeschaltet.
    // Bleibt für die Apps nicht einmal der "…"-Knopf, fallen erst die
    // Aufgabenansicht, dann die Suche weg (Apps gehen vor).
    let need = |count: i32, bh: i32| count * bh + (count - 1) * gap + group_gap;
    let room = |shown: usize| tray_top(shown) - top_end - 2 * gap;
    let (mut srch, mut tv) = (i.search > 0, i.task_view);
    let (shown, bh, fit, fixed, ggap) = loop {
        let fixed = srch as i32 + tv as i32;
        let count = i.n_tasks as i32 + 1 + fixed;
        let (mut shown, mut bh) = (n_tray, px(dpi, m.btn_h));
        while need(count, bh) > room(shown) {
            if shown > 0 {
                shown -= 1;
            } else {
                bh = ((room(shown) + gap) / count - gap).max(px(dpi, BTN_MIN_W));
                break;
            }
        }
        let avail_rows = tray_top(shown) - gap - (top_end + gap) + gap;
        let mut fit = ((avail_rows - group_gap) / (bh + gap)).max(1) as usize;
        let mut gg = group_gap;
        // Eng: ohne die Extra-Lücke des neuen Stils passen vielleicht doch noch
        // Start + "…" (oder mehr Apps). Dann gilt für dieses Layout `gg = 0`.
        if i.n_tasks > 0 && fit <= 1 + fixed as usize && group_gap > 0 {
            let f2 = (avail_rows / (bh + gap)).max(1) as usize;
            if f2 > fit {
                fit = f2;
                gg = 0;
            }
        }
        let fit = fit.min(count as usize);
        if i.n_tasks > 0 && fit < 2 + fixed as usize && (tv || srch) {
            if tv {
                tv = false;
            } else {
                srch = false;
            }
            continue;
        }
        break (shown, bh, fit, fixed, gg);
    };

    let lo = top_end + gap;
    let hi = tray_top(shown) - gap;
    let count = i.n_tasks as i32 + 1 + fixed;
    // `need` enthält die Extra-Lücke des neuen Stils, die Obergrenze `fit`
    // (Anzahl Plätze) muss sie ebenfalls enthalten – sonst läuft die letzte
    // App in den Tray-Bereich.
    let total = need(count, bh).min(fit as i32 * (bh + gap) - gap + ggap);
    let mut y = if i.align_left { lo } else { ((len - total) / 2).clamp(lo, (hi - total).max(lo)) };
    let mut next = || {
        let r = row(y, bh);
        y += bh + gap;
        r
    };
    let start = next();
    let search = if srch { next() } else { empty };
    let taskview = if tv { next() } else { empty };
    if ggap > 0 {
        y += ggap;
    }
    // Neuer Stil: die Lücke vor den Apps ist verbraucht.
    let mut next = || {
        let r = row(y, bh);
        y += bh + gap;
        r
    };
    // Plätze für Apps nach Start, Suche und Aufgabenansicht.
    let avail = fit.saturating_sub(1 + fixed as usize);
    let overflow = avail < i.n_tasks && avail >= 1;
    let n_shown = if overflow { avail - 1 } else { avail.min(i.n_tasks) };
    let tasks = (0..n_shown).map(|_| next()).collect();
    let more = overflow.then(|| next());

    // Raster: erst der Überlauf-Pfeil, dann die Icons, zeilenweise.
    let grid_left = left + (right - left - cols * cell) / 2;
    let at = |n: i32| {
        let (c, r) = (n % cols, n / cols);
        let (x, y) = (grid_left + c * cell, tray_top(shown) + r * cell);
        RECT { left: x, top: y, right: x + cell, bottom: y + cell }
    };
    let chevron = chevron_needed(shown).then(|| at(0));
    let first = chevron.is_some() as i32;
    let tray = (0..shown as i32).map(|n| at(first + n)).collect();
    let taskmgr = if i.primary { row(px(dpi, 8), px(dpi, TASKMGR_W)) } else { empty };
    Layout { usage: empty, show_usage: false, taskmgr, start, search, search_mode: srch as u32, taskview, tasks, tray, chevron, more, kbd, status, clock, desktop }
}

/// Schriftfamilie der Leiste: die gewählte, sonst (nicht installiert)
/// Segoe UI Variable, zuletzt Segoe UI.
pub(super) fn text_face(f: crate::settings::BarFont) -> &'static str {
    [f.face(), crate::settings::BarFont::SegoeVariable.face()].into_iter().find(|n| font_installed(n)).unwrap_or("Segoe UI")
}

/// Schrift der Uhr: Familie und Größe der Leiste, Uhrzeit ggf. fett.
pub(super) fn clock_font(s: &crate::settings::Settings, size: BarSize) -> crate::clockfmt::Font {
    crate::clockfmt::Font { face: text_face(s.bar_font), size: metrics(size).font, bold: s.clock_bold }
}

/// Was die Uhr zeigt (Anzeige, eigenes Format, Sekunden); senkrecht ohne Jahr.
pub(super) fn clock_spec(s: &crate::settings::Settings, vertical: bool) -> crate::clockfmt::Spec {
    crate::clockfmt::spec(s.clock_display, &s.clock_format, clock_seconds(), vertical)
}

/// Layout einer Leiste und die Tray-Icons, die darin Platz haben. Tray-Icons,
/// die nicht mehr passen, zeigt der Überlauf.
pub(super) unsafe fn current_layout(hwnd: HWND) -> Option<(Layout, Vec<(usize, HICON)>)> {
    let (n, battery, kbd) = with(|s| (s.groups.len(), s.status.as_ref().is_some_and(|x| x.battery.is_some()), s.kbd.is_some()))?;
    let dpi = bar_dpi(hwnd);
    let primary = hwnd == self::hwnd();
    let mut tray = if primary { tray::visible() } else { Vec::new() };
    let mut rc: RECT = zeroed();
    GetClientRect(hwnd, &mut rc);
    let settings = crate::settings::get();
    let vertical = crate::display::edge().vertical();
    let size = settings.bar_size.resolve(crate::display::small_buttons());
    let l = layout_styled(&LayoutInput {
        width: rc.right,
        vertical,
        length: rc.bottom,
        dpi,
        n_tasks: n,
        n_tray: tray.len(),
        hidden_tray: tray::has_hidden(),
        battery,
        kbd: kbd && settings.input_lang,
        primary,
        usage: settings.show_usage && !settings.presentation && (settings.usage_claude || settings.usage_codex),
        align_left: crate::display::align_left(),
        size,
        desktop_corner: crate::display::desktop_corner(),
        // Suche und Aufgabenansicht nur auf der Hauptleiste (wie bei Windows
        // zeigen Zweitleisten nur Start und Apps).
        search: if primary && settings.taskbar_search { crate::display::search_mode() } else { 0 },
        task_view: primary && crate::display::task_view_button(),
        clock_w: crate::clockfmt::width(&clock_spec(&settings, vertical), &clock_font(&settings, size), dpi) + 2 * CLOCK_PAD,
        dock: dock_pad_logical(&settings),
    }, settings.style.pills());
    if primary {
        tray::set_shown(l.tray.len());
        tray.truncate(l.tray.len());
    }
    Some((l, tray))
}

pub(super) unsafe fn hit_at(hwnd: HWND, x: i32, y: i32) -> Hit {
    let Some((l, tray)) = current_layout(hwnd) else { return Hit::None };
    if inside(&l.start, x, y) {
        return Hit::Start;
    }
    if inside(&l.search, x, y) {
        return Hit::Search;
    }
    if inside(&l.taskview, x, y) {
        return Hit::TaskView;
    }
    if let Some(i) = l.tasks.iter().position(|r| inside(r, x, y)) {
        return Hit::Task(i);
    }
    if let Some(i) = l.tray.iter().position(|r| inside(r, x, y)) {
        return Hit::Tray(tray[i].0);
    }
    if l.more.is_some_and(|r| inside(&r, x, y)) {
        return Hit::More;
    }
    if l.chevron.is_some_and(|r| inside(&r, x, y)) {
        return Hit::Chevron;
    }
    if inside(&l.kbd, x, y) {
        return Hit::Kbd;
    }
    if inside(&l.status, x, y) {
        return Hit::Status;
    }
    if inside(&l.clock, x, y) {
        return Hit::Clock;
    }
    // "Ecke ganz rechts für den Desktop" in Windows abgeschaltet: keine Wirkung.
    if crate::display::desktop_corner() && inside(&l.desktop, x, y) {
        return Hit::Desktop;
    }
    if inside(&l.taskmgr, x, y) {
        return Hit::TaskMgr;
    }
    if l.show_usage && inside(&l.usage, x, y) {
        return Hit::Usage;
    }
    Hit::None
}

// ------------------------------------------------------------ Fensterliste

/// Glas-Pillen der Leiste (Kundenkoordinaten): die Symbolgruppe in der Mitte
/// und der Systembereich (Tray, Eingabesprache, Status, Uhr). Beide sind etwas
/// länger als ihr Inhalt und haben eine Mindestbreite – auch ohne App-Symbole
/// bleibt so eine sichtbare Pille.
#[cfg(test)]
pub(super) fn dock_rects(l: &Layout, dpi: u32, bar_w: i32, bar_h: i32, vertical: bool, dock_len: u8) -> Vec<RECT> {
    dock_rects_styled(l, dpi, bar_w, bar_h, vertical, dock_len, crate::style::StylePreset::Classic)
}

/// Pillen passend zum Stil: klassisch zwei (Symbolgruppe, Systembereich), bei
/// den Stil-Vorlagen drei (Start + Suche, App-Symbole, Systembereich).
pub(super) fn dock_rects_styled(l: &Layout, dpi: u32, bar_w: i32, bar_h: i32, vertical: bool, dock_len: u8, style: crate::style::StylePreset) -> Vec<RECT> {
    if style.pills() {
        return styled_dock_rects(l, dpi, bar_w, bar_h, vertical, dock_len);
    }
    classic_dock_rects(l, dpi, bar_w, bar_h, vertical, dock_len)
}

fn classic_dock_rects(l: &Layout, dpi: u32, bar_w: i32, bar_h: i32, vertical: bool, dock_len: u8) -> Vec<RECT> {
    // Lange Achse: waagerechte Leiste = x, senkrechte Leiste = y.
    let (long_pad, short_pad) = (px(dpi, dock_len as i32), px(dpi, 5));
    let mut out = Vec::new();
    for (bbox, min_long) in [(icon_cluster(l), px(dpi, 260)), (system_cluster(l), px(dpi, 220))] {
        let Some(c) = bbox else { continue };
        let mut r = if vertical {
            let t = RECT { left: c.top, top: c.left, right: c.bottom, bottom: c.right };
            let g = glass::grow_pill(t, long_pad, short_pad, min_long);
            RECT { left: g.top, top: g.left, right: g.bottom, bottom: g.right }
        } else {
            glass::grow_pill(c, long_pad, short_pad, min_long)
        };
        let long = if vertical {
            r.top = r.top.max(0);
            r.bottom = r.bottom.min(bar_h);
            r.bottom - r.top
        } else {
            r.left = r.left.max(0);
            r.right = r.right.min(bar_w);
            r.right - r.left
        };
        if long > 8 {
            out.push(r);
        }
    }
    out
}

/// Rechteck um den Systembereich rechts: Tray-Symbole, Überlauf-Pfeil,
/// Eingabesprache, Status und Uhr; `None`, wenn nichts davon da ist.
pub(super) fn system_cluster(l: &Layout) -> Option<RECT> {
    let mut out: Option<RECT> = None;
    let mut add = |r: &RECT| {
        if r.right > r.left && r.bottom > r.top {
            out = Some(match out {
                None => *r,
                Some(u) => RECT {
                    left: u.left.min(r.left),
                    top: u.top.min(r.top),
                    right: u.right.max(r.right),
                    bottom: u.bottom.max(r.bottom),
                },
            });
        }
    };
    for t in &l.tray {
        add(t);
    }
    if let Some(c) = &l.chevron {
        add(c);
    }
    add(&l.kbd);
    add(&l.status);
    add(&l.clock);
    out
}

/// Rechteck um die Symbolgruppe der Leiste (Start, Suche, Aufgabenansicht,
/// App-Symbole); `None`, wenn keine davon Platz hat.
pub(super) fn icon_cluster(l: &Layout) -> Option<RECT> {
    let mut out: Option<RECT> = None;
    let mut add = |r: &RECT| {
        if r.right > r.left && r.bottom > r.top {
            out = Some(match out {
                None => *r,
                Some(u) => RECT {
                    left: u.left.min(r.left),
                    top: u.top.min(r.top),
                    right: u.right.max(r.right),
                    bottom: u.bottom.max(r.bottom),
                },
            });
        }
    };
    add(&l.start);
    add(&l.search);
    add(&l.taskview);
    if let Some(m) = &l.more {
        add(m);
    }
    for t in &l.tasks {
        add(t);
    }
    out
}

/// Rechteck um Start, Suche und Aufgabenansicht (linke Pille der Presets).
pub(super) fn start_cluster(l: &Layout) -> Option<RECT> {
    let mut out: Option<RECT> = None;
    for r in [&l.start, &l.search, &l.taskview] {
        if r.right > r.left && r.bottom > r.top {
            out = Some(match out {
                None => *r,
                Some(u) => RECT { left: u.left.min(r.left), top: u.top.min(r.top), right: u.right.max(r.right), bottom: u.bottom.max(r.bottom) },
            });
        }
    }
    out
}

/// Rechteck um die App-Symbole und den „…“-Knopf; `None` ohne Apps.
pub(super) fn app_cluster(l: &Layout) -> Option<RECT> {
    let mut out: Option<RECT> = None;
    let mut add = |r: &RECT| {
        if r.right > r.left && r.bottom > r.top {
            out = Some(match out {
                None => *r,
                Some(u) => RECT { left: u.left.min(r.left), top: u.top.min(r.top), right: u.right.max(r.right), bottom: u.bottom.max(r.bottom) },
            });
        }
    };
    for t in &l.tasks {
        add(t);
    }
    if let Some(m) = &l.more {
        add(m);
    }
    out
}

/// Drei Pillen für die Stil-Vorlagen: Start + Suche, App-Symbole,
/// Systembereich. Benachbarte Pillen bekommen eine kleine Lücke, damit sie
/// auch bei wenig Abstand getrennt aussehen.
fn styled_dock_rects(l: &Layout, dpi: u32, bar_w: i32, bar_h: i32, vertical: bool, dock_len: u8) -> Vec<RECT> {
    let (long_pad, short_pad) = (px(dpi, dock_len as i32), px(dpi, 5));
    let mut clusters: Vec<(RECT, i32)> = Vec::new();
    match (start_cluster(l), app_cluster(l)) {
        (Some(a), Some(b)) => {
            clusters.push((a, px(dpi, 150)));
            clusters.push((b, px(dpi, 96)));
        }
        (Some(a), None) => clusters.push((a, px(dpi, 150))),
        (None, Some(b)) => clusters.push((b, px(dpi, 96))),
        (None, None) => {}
    }
    if let Some(s) = system_cluster(l) {
        clusters.push((s, px(dpi, 220)));
    }
    let mut out: Vec<RECT> = Vec::new();
    for (bbox, min_long) in clusters {
        let mut r = if vertical {
            let t = RECT { left: bbox.top, top: bbox.left, right: bbox.bottom, bottom: bbox.right };
            let g = glass::grow_pill(t, long_pad, short_pad, min_long);
            RECT { left: g.top, top: g.left, right: g.bottom, bottom: g.right }
        } else {
            glass::grow_pill(bbox, long_pad, short_pad, min_long)
        };
        if vertical {
            r.top = r.top.max(0);
            r.bottom = r.bottom.min(bar_h);
        } else {
            r.left = r.left.max(0);
            r.right = r.right.min(bar_w);
        }
        out.push(r);
    }
    let gap = px(dpi, 6);
    for n in 1..out.len() {
        let (prev_end, cur_start) = if vertical { (out[n - 1].bottom, out[n].top) } else { (out[n - 1].right, out[n].left) };
        if prev_end + gap > cur_start {
            let a = (((prev_end + cur_start) / 2) - gap / 2).max(0);
            if vertical {
                out[n - 1].bottom = a;
                out[n].top = out[n].top.max(a + gap);
            } else {
                out[n - 1].right = a;
                out[n].left = out[n].left.max(a + gap);
            }
        }
    }
    out.retain(|r| (r.right - r.left) > 8 && (r.bottom - r.top) > 8);
    out
}

// --------------------------------------------------------------- WndProc

#[cfg(test)]
mod tests {
    use super::*;

    fn input(dpi: u32, width: i32) -> LayoutInput {
        let m = metrics(BarSize::Normal);
        LayoutInput { width, vertical: false, length: px(dpi, m.bar_h), dpi, n_tasks: 5, n_tray: 3, hidden_tray: false, battery: true, kbd: true, primary: true, usage: false, align_left: false, size: BarSize::Normal, desktop_corner: false, search: 2, task_view: true, clock_w: 90, dock: 20 }
    }

    #[test]
    fn styled_pills_are_three_and_do_not_touch() {
        use crate::style::StylePreset;
        let dpi = 96;
        let l = layout_styled(&input(dpi, 1920), true);
        let docks = dock_rects_styled(&l, dpi, 1920, l.desktop.bottom, false, 20, StylePreset::DarkPills);
        assert_eq!(docks.len(), 3, "linke Pille, App-Pille, System-Pille");
        for n in 1..docks.len() {
            assert!(docks[n - 1].right + px(dpi, 6) <= docks[n].left, "Lücke zwischen Pille {n} und {}", n - 1);
        }
        let left = start_cluster(&l).unwrap();
        let apps = app_cluster(&l).unwrap();
        let sys = system_cluster(&l).unwrap();
        for (pill, c) in [(&docks[0], &left), (&docks[1], &apps), (&docks[2], &sys)] {
            assert!(pill.left <= c.left && pill.right >= c.right, "Pille deckt ihren Inhalt: {}..{} / {}..{}", pill.left, pill.right, c.left, c.right);
        }
        // Klassisch bleibt bei zwei Pillen.
        let lc = layout_styled(&input(dpi, 1920), false);
        assert_eq!(dock_rects(&lc, dpi, 1920, lc.desktop.bottom, false, 20).len(), 2);
    }

    #[test]
    fn styled_layout_makes_room_between_start_group_and_apps() {
        let dpi = 96;
        let a = layout_styled(&input(dpi, 1920), false);
        let b = layout_styled(&input(dpi, 1920), true);
        // Start und Apps rücken im neuen Stil weiter auseinander.
        let gap_a = a.tasks[0].left - a.taskview.right;
        let gap_b = b.tasks[0].left - b.taskview.right;
        assert!(gap_b >= gap_a + px(dpi, 10), "Abstand {gap_a} → {gap_b}");
    }
}
