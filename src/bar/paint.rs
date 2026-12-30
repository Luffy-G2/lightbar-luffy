//! Aus `bar.rs` ausgelagert: Zeichnen (GDI), Vorschau der Glas-/Dock-Regler und `paint`.

use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU8, Ordering};

use windows_sys::Win32::System::SystemInformation::GetLocalTime;

use crate::anim;
use crate::status::{self};
use crate::tray::{self};
use crate::glass;
use super::*;

/// Task-Manager-Knopf: echtes Icon, darunter ein Mini-Balken mit der CPU-Last.
pub(super) unsafe fn draw_taskmgr(dc: HDC, r: &RECT, dpi: u32, hover: f32, icon: HICON, cpu: f32) {
    if hover > 0.01 {
        round(dc, r, mix(pal().bg, pal().hover, hover), px(dpi, 6));
    }
    let is = px(dpi, 20);
    let cx = (r.left + r.right) / 2;
    let iy = r.top + px(dpi, 6);
    if !icon.is_null() {
        DrawIconEx(dc, cx - is / 2, iy, icon, is, is, 0, null_mut(), DI_NORMAL);
    }
    let track = RECT { left: cx - px(dpi, 10), top: r.bottom - px(dpi, 8), right: cx + px(dpi, 10), bottom: r.bottom - px(dpi, 5) };
    round(dc, &track, mix(pal().bg, pal().text, 0.14), px(dpi, 3));
    let w = ((track.right - track.left) as f32 * cpu / 100.0).round() as i32;
    if w > 0 {
        round(dc, &RECT { right: track.left + w.max(px(dpi, 3)), ..track }, level_color(cpu), px(dpi, 3));
    }
}

/// Unten links: je Zeile Claude/Codex mit Balken fürs 5-Stunden-Fenster,
/// daneben 5h- und Wochen-Prozent.
pub(super) unsafe fn draw_usage(dc: HDC, r: &RECT, dpi: u32, font: HFONT, hover: f32) {
    if hover > 0.01 {
        round(dc, r, mix(pal().bg, pal().hover, hover), px(dpi, 6));
    }
    let u = crate::usage::current().unwrap_or_default();
    let line = DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS;
    // Nur eingeschaltete Dienste; zeilenweise auf die Höhe verteilt.
    let s = crate::settings::get();
    // Spalten wachsen mit der Schrift (Größe der Leiste).
    let f = metrics(s.bar_size.resolve(crate::display::small_buttons())).font;
    let col = |v: i32| px(dpi, v * f / 12);
    let rows: Vec<_> = [
        ("Claude", &u.claude, u.claude_paused_until, s.usage_claude, u.claude_label),
        ("Codex", &u.codex, u.codex_paused_until, s.usage_codex, u.codex_label),
    ]
    .into_iter()
    .filter(|r| r.3)
    .collect();
    let n = rows.len().max(1) as i32;
    let inner = RECT { top: r.top + px(dpi, 1), bottom: r.bottom - px(dpi, 1), ..*r };
    for (i, (name, res, paused, _, label)) in rows.into_iter().enumerate() {
        let i = i as i32;
        let h = inner.bottom - inner.top;
        let row = RECT { left: r.left + px(dpi, 8), right: r.right - px(dpi, 8), top: inner.top + h * i / n, bottom: inner.top + h * (i + 1) / n };
        text(dc, name, &RECT { right: row.left + col(46), ..row }, font, pal().sub, line);
        let rest = RECT { left: row.left + col(48), ..row };
        match res {
            Some(Ok(l)) => {
                let cy = (row.top + row.bottom) / 2;
                let five = l.five_hour.map(|w| w.used);
                let track = RECT { left: rest.left, top: cy - px(dpi, 2), right: rest.left + col(56), bottom: cy + px(dpi, 2) };
                round(dc, &track, mix(pal().bg, pal().text, 0.14), px(dpi, 4));
                if let Some(p) = five {
                    let w = ((track.right - track.left) as f32 * (p / 100.0).clamp(0.0, 1.0)) as i32;
                    if w > 0 {
                        round(dc, &RECT { right: track.left + w.max(px(dpi, 4)), ..track }, level_color(p), px(dpi, 4));
                    }
                }
                let pct = |w: Option<f32>| w.map(|p| format!("{:.0} %", p)).unwrap_or_else(|| "–".into());
                let label = match l.week {
                    Some(w) => tf!("{} · Wo. {:.0} %", "{} · Wk. {:.0}%", pct(five), w.used),
                    None => pct(five),
                };
                text(dc, &label, &RECT { left: track.right + px(dpi, 8), ..rest }, font, pal().text, line);
            }
            // Ohne Wert, aber vom Server gedrosselt (429): sagen, bis wann – damit es
            // nicht wie ein Fehler von Lightbar aussieht. Details im Tooltip.
            _ if paused > 0 => text(dc, &tf!("gedrosselt bis {}", "throttled until {}", clock_of(paused)), &rest, font, pal().dim, line),
            // Abgelaufener Login: kein Fehler, das CLI erneuert ihn beim nächsten Start.
            Some(Err(_)) if label.is_some() => text(dc, label.unwrap_or_default(), &rest, font, pal().dim, line),
            Some(Err(_)) => text(dc, t!("nicht verfügbar", "unavailable"), &rest, font, pal().dim, line),
            None => text(dc, t!("wird abgefragt …", "loading …"), &rest, font, pal().dim, line),
        }
    }
}

// ------------------------------------------------------- Mehrere Monitore
//
// Auf jedem weiteren Bildschirm eine eigene Leiste (wie "Taskleiste auf allen
// Bildschirmen anzeigen" bei Windows 11). Sie teilt Zustand, Zeichnen und
// Klicklogik mit der Hauptleiste – dieselbe WndProc, nur eine andere
// Fensterklasse (Tray-Nachrichten gehen weiter nur an `Shell_TrayWnd`) und
// eine eigene Platzreservierung auf ihrem Monitor. Tray-Übernahme,
// Screenreader und Sekundentakt bleiben bei der Hauptleiste.

/// Startsymbol: standardmäßig ein eigener Orb (Akzentfarbe, versetzter dunkler
/// Kern, Glanzpunkt); auf Wunsch das Windows-Logo (Marke von Microsoft,
/// deshalb nicht voreingestellt).
pub(super) unsafe fn draw_logo(dc: HDC, r: &RECT, dpi: u32) {
    use crate::settings::StartLogo;
    let logo = crate::settings::get().start_logo;
    if logo == StartLogo::Tux {
        draw_tux(dc, r, dpi);
        return;
    }
    if logo == StartLogo::Windows {
        let (q, gap) = (px(dpi, 8), px(dpi, 1).max(1));
        let size = 2 * q + gap;
        let x = r.left + (r.right - r.left - size) / 2;
        let y = r.top + (r.bottom - r.top - size) / 2;
        for (dx, dy) in [(0, 0), (q + gap, 0), (0, q + gap), (q + gap, q + gap)] {
            fill(dc, &RECT { left: x + dx, top: y + dy, right: x + dx + q, bottom: y + dy + q }, accent());
        }
        return;
    }
    let size = px(dpi, 20);
    let x = r.left + (r.right - r.left - size) / 2;
    let y = r.top + (r.bottom - r.top - size) / 2;
    let orb = RECT { left: x, top: y, right: x + size, bottom: y + size };
    round(dc, &orb, accent(), size);
    let core = px(dpi, 9);
    let (cx, cy) = (x + size / 2 + px(dpi, 2), y + size / 2 + px(dpi, 2));
    round(dc, &RECT { left: cx - core / 2, top: cy - core / 2, right: cx + core / 2, bottom: cy + core / 2 }, pal().bg, core);
    let shine = px(dpi, 4).max(2);
    let (sx, sy) = (x + px(dpi, 5), y + px(dpi, 5));
    round(dc, &RECT { left: sx, top: sy, right: sx + shine, bottom: sy + shine }, mix(accent(), rgb(255, 255, 255), 0.6), shine);
}

/// Der sitzende Tux (Larry Ewing) als Strichzeichnung wie die bekannte
/// einfarbige Fassung, entworfen auf 20 × 22 px bei 100 %: Umriss,
/// Gesichtsmaske mit Schnabel, Bauch und Füße in der Akzentfarbe, der Körper
/// selbst bleibt Hintergrund.
///
/// Bei 22 px würden Augen und Schnabel auf ganze Pixel gerundet und den Kopf
/// zerfressen. Deshalb die Form vierfach groß als Maske zeichnen, je 4 × 4
/// Pixel zu einer Deckung mitteln und damit die Akzentfarbe über den
/// vorhandenen Hintergrund mischen (HALFTONE schwingt über: helle und fast
/// schwarze Säume).
///
/// Das Ergebnis wird je (DPI, Akzentfarbe) einmal als Bitmap mit
/// vormultipliziertem Alpha erzeugt und per AlphaBlend gezeichnet – das
/// ergibt dieselbe Mischung mit dem Hintergrund wie Pixel für Pixel.
pub(super) unsafe fn draw_tux(dc: HDC, r: &RECT, dpi: u32) {
    thread_local! {
        /// (DPI, Akzentfarbe, Breite, Höhe, Bitmap).
        static TUX: std::cell::Cell<(u32, COLORREF, i32, i32, HBITMAP)> = const { std::cell::Cell::new((0, 0, 0, 0, std::ptr::null_mut())) };
    }
    let accent = accent();
    let (mut d, mut c, mut w, mut h, mut bmp) = TUX.with(|t| t.get());
    if bmp.is_null() || d != dpi || c != accent {
        if !bmp.is_null() {
            DeleteObject(bmp);
        }
        (w, h, bmp) = render_tux(dc, dpi, accent).unwrap_or((0, 0, null_mut()));
        (d, c) = (dpi, accent);
        TUX.with(|t| t.set((d, c, w, h, bmp)));
    }
    if bmp.is_null() {
        return;
    }
    let (x, y) = (r.left + (r.right - r.left - w) / 2, r.top + (r.bottom - r.top - h) / 2);
    let src = CreateCompatibleDC(dc);
    let old = SelectObject(src, bmp);
    let bf = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
    AlphaBlend(dc, x, y, w, h, src, 0, 0, w, h, bf);
    SelectObject(src, old);
    DeleteDC(src);
}

/// Deckung (0..1) eines Pixels aus SS × SS Maskenpixeln (grüner Kanal).
pub(super) fn tux_coverage(mask: &[u8], bw: i32, ss: i32, px_: i32, py: i32) -> f32 {
    let mut sum = 0u32;
    for sy in 0..ss {
        let row = ((py * ss + sy) * bw + px_ * ss) as usize * 4;
        for sx in 0..ss as usize {
            sum += mask[row + sx * 4 + 1] as u32;
        }
    }
    sum as f32 / (255 * ss * ss) as f32
}

/// Vormultipliziertes BGRA-Pixel der Farbe `c` mit Deckung `k`.
pub(super) fn premultiplied(c: COLORREF, k: f32) -> [u8; 4] {
    let a = (k.clamp(0.0, 1.0) * 255.0).round();
    let ch = |v: u32| ((v & 0xff) as f32 * a / 255.0).round() as u8;
    [ch(c >> 16), ch(c >> 8), ch(c), a as u8]
}

/// Tux in der Akzentfarbe als Bitmap mit vormultipliziertem Alpha: (Breite, Höhe, Bitmap).
pub(super) unsafe fn render_tux(dc: HDC, dpi: u32, accent: COLORREF) -> Option<(i32, i32, HBITMAP)> {
    const SS: i32 = 4;
    // Entwurf 20 × 22, gezeichnet 26 px hoch: kleiner verschwimmt das Gesicht.
    let s = dpi as f32 / 96.0 * 26.0 / 22.0;
    let (w, h) = ((20.0 * s).round() as i32, (22.0 * s).round() as i32);
    let (bw, bh) = (w * SS, h * SS);
    let mut bi: BITMAPINFO = zeroed();
    bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    bi.bmiHeader.biWidth = bw;
    bi.bmiHeader.biHeight = -bh; // von oben nach unten
    bi.bmiHeader.biPlanes = 1;
    bi.bmiHeader.biBitCount = 32;
    let mut bits: *mut c_void = null_mut();
    let bmp = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    if bmp.is_null() {
        return None;
    }
    let mem = CreateCompatibleDC(dc);
    let old = SelectObject(mem, bmp);
    // Maske: weiß = Akzentfarbe, schwarz = Hintergrund.
    let (a, bg) = (rgb(255, 255, 255), rgb(0, 0, 0));
    fill(mem, &RECT { left: 0, top: 0, right: bw, bottom: bh }, bg);
    let s = s * SS as f32;
    let at = |vx: f32, vy: f32| POINT { x: (vx * s).round() as i32, y: (vy * s).round() as i32 };
    // Füllen ohne Rand. Ellipse statt `round`: RoundRect mit quadratischem
    // Radius verzerrt nicht quadratische Flächen zu Spitzen.
    let fill_with = |c: COLORREF, draw: &dyn Fn()| {
        let brush = CreateSolidBrush(c);
        let ob = SelectObject(mem, brush);
        let op = SelectObject(mem, GetStockObject(NULL_PEN));
        draw();
        SelectObject(mem, op);
        SelectObject(mem, ob);
        DeleteObject(brush);
    };
    let ellipse = |x0: f32, y0: f32, x1: f32, y1: f32, c: COLORREF| {
        let (a, b) = (at(x0, y0), at(x1, y1));
        // Mit NULL_PEN lässt Ellipse rechts/unten ein Pixel weg.
        fill_with(c, &|| {
            Ellipse(mem, a.x, a.y, b.x + 1, b.y + 1);
        });
    };
    let polygon = |pts: [(f32, f32); 4], c: COLORREF| {
        let pts = pts.map(|(vx, vy)| at(vx, vy));
        fill_with(c, &|| {
            Polygon(mem, pts.as_ptr(), pts.len() as i32);
        });
    };
    // Umriss: Silhouette aus Rumpf, Kopf und Flossen, innen wieder ausgespart.
    const T: f32 = 1.0;
    ellipse(2.5, 6.5, 17.5, 21.5, a);
    ellipse(5.5, 0.0, 14.5, 11.5, a);
    polygon([(4.2, 9.0), (1.0, 16.5), (2.6, 18.2), (5.6, 12.5)], a);
    polygon([(15.8, 9.0), (19.0, 16.5), (17.4, 18.2), (14.4, 12.5)], a);
    ellipse(2.5 + T, 6.5 + T, 17.5 - T, 21.5 - T, bg);
    ellipse(5.5 + T, T, 14.5 - T, 11.5 - T, bg);
    polygon([(4.6, 10.5), (2.0, 16.3), (2.9, 17.2), (5.8, 13.2)], bg);
    polygon([(15.4, 10.5), (18.0, 16.3), (17.1, 17.2), (14.2, 13.2)], bg);
    ellipse(5.5, 9.5, 15.0, 20.5, a); // Bauch
    // Augen mit Pupillen, darunter der breite Schnabel.
    ellipse(7.4, 3.4, 9.9, 6.8, a);
    ellipse(10.1, 3.4, 12.6, 6.8, a);
    ellipse(8.5, 4.4, 9.5, 6.1, bg);
    ellipse(10.5, 4.4, 11.5, 6.1, bg);
    ellipse(7.0, 5.8, 13.0, 8.4, a);
    ellipse(0.2, 17.0, 8.8, 22.0, a); // Füße
    ellipse(11.2, 17.0, 19.8, 22.0, a);
    GdiFlush();
    let mask = std::slice::from_raw_parts(bits as *const u8, (bw * bh * 4) as usize);
    // Ergebnis in Endgröße: Akzentfarbe mit der gemittelten Deckung als Alpha.
    let mut oi: BITMAPINFO = zeroed();
    oi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    oi.bmiHeader.biWidth = w;
    oi.bmiHeader.biHeight = -h;
    oi.bmiHeader.biPlanes = 1;
    oi.bmiHeader.biBitCount = 32;
    let mut out_bits: *mut c_void = null_mut();
    let out = CreateDIBSection(dc, &oi, DIB_RGB_COLORS, &mut out_bits, null_mut(), 0);
    if !out.is_null() {
        let px_out = std::slice::from_raw_parts_mut(out_bits as *mut u8, (w * h * 4) as usize);
        for py in 0..h {
            for px_ in 0..w {
                let i = ((py * w + px_) * 4) as usize;
                px_out[i..i + 4].copy_from_slice(&premultiplied(accent, tux_coverage(mask, bw, SS, px_, py)));
            }
        }
        GdiFlush();
    }
    SelectObject(mem, old);
    DeleteObject(bmp);
    DeleteDC(mem);
    (!out.is_null()).then_some((w, h, out))
}

/// Uhr samt Hover-Fläche zeichnen (volles Zeichnen und Schnellweg).
pub(super) unsafe fn draw_clock(dc: HDC, r: &RECT, dpi: u32, fonts: &BarFonts, hover: f32) {
    let mut st: SYSTEMTIME = zeroed();
    GetLocalTime(&mut st);
    let vertical = crate::display::edge().vertical();
    draw_clock_at(dc, r, dpi, fonts, hover, &clock_spec(&crate::settings::get(), vertical), vertical, &st);
}

/// Uhr für eine bestimmte Zeit zeichnen. Waagerecht rechtsbündig mit
/// `CLOCK_PAD` Rand (die Breite ist auf den breitesten Text gemessen),
/// senkrecht mittig.
#[allow(clippy::too_many_arguments)]
pub(super) unsafe fn draw_clock_at(dc: HDC, r: &RECT, dpi: u32, fonts: &BarFonts, hover: f32, spec: &crate::clockfmt::Spec, vertical: bool, st: &SYSTEMTIME) {
    if hover > 0.01 {
        round(dc, r, mix(pal().bg, pal().hover, hover), px(dpi, 6));
    }
    let mid = (r.top + r.bottom) / 2;
    let flags = if vertical { DT_CENTER } else { DT_RIGHT } | DT_SINGLELINE;
    let pad = px(dpi, CLOCK_PAD);
    let cr = RECT { left: r.left + pad, right: r.right - pad, ..*r };
    // Regionalformat von Windows (12/24 h, Datumsreihenfolge), nicht die UI-Sprache.
    let time = crate::clockfmt::line(st, &spec.time, spec.seconds);
    match &spec.date {
        None => text(dc, &time, &cr, fonts.time, pal().text, flags | DT_VCENTER),
        Some(d) => {
            text(dc, &time, &RECT { bottom: mid, ..cr }, fonts.time, pal().text, flags | DT_BOTTOM);
            let date = crate::clockfmt::line(st, d, spec.seconds);
            text(dc, &date, &RECT { top: mid, ..cr }, fonts.text, pal().text, flags | DT_TOP);
        }
    }
}

/// Ist nur die Uhr ungültig (Sekunden-/Minutentakt)?
pub(super) unsafe fn clock_only_update(hwnd: HWND) -> Option<RECT> {
    let mut ur: RECT = zeroed();
    if GetUpdateRect(hwnd, &mut ur, 0) == 0 {
        return None;
    }
    let (l, _) = current_layout(hwnd)?;
    let c = l.clock;
    (ur.left >= c.left && ur.right <= c.right && ur.top >= c.top && ur.bottom <= c.bottom).then_some(c)
}

/// Schnellweg: nur die Uhr in einen kleinen Puffer zeichnen statt der ganzen Leiste.
pub(super) unsafe fn paint_clock_only(hwnd: HWND, c: RECT) {
    let Some(k) = with(|s| {
        let hover = if s.hover_hwnd == hwnd { s.anim.hover.get("clock").copied().unwrap_or(0.0) } else { 0.0 };
        if crate::calendar::visible() { 1.0 } else { hover }
    }) else {
        return;
    };
    let (dpi, fonts) = bar_fonts(hwnd);
    // Der Puffer ist nur so groß wie der ungültige Bereich (die Uhr).
    paint_buffered(hwnd, |dc, _, _| {
        fill(dc, &c, pal().bg);
        draw_clock(dc, &c, dpi, &fonts, k);
    });
}

/// Was ein Bild von einem App-Button braucht.
pub(super) struct PaintGroup {
    pub(super) id: String,
    pub(super) windows: Vec<HWND>,
    pub(super) icon: HICON,
    /// Aufmerksamkeit (Pulsstärke) oder None.
    pub(super) attention: Option<f32>,
    /// Animationswerte: Position, Einblenden, Laufend-Strich.
    pub(super) x: Option<f32>,
    pub(super) appear: f32,
    pub(super) ind: f32,
}

/// Deckkraft der Grundfläche (0–255) für eine Durchsichtigkeit in Prozent
/// (0 = aus, also deckend; 100 = ganz durchsichtig, nur noch der weichgezeichnete
/// Hintergrund und die Symbole sind zu sehen).
pub(super) fn transparent_alpha(pct: u8) -> u8 {
    let p = (pct as u32).min(100);
    (255 - 255 * p / 100) as u8
}

/// Vorschau-Deckkraft während des Ziehens am Regler; 255 = keine Vorschau
/// (ein gültiger Wert 0 heißt: ganz durchsichtig).
pub(super) static PREVIEW_ALPHA: AtomicU8 = AtomicU8::new(255);

/// Regler gezogen: Leiste sofort passend durchsichtig zeichnen.
pub unsafe fn preview_transparency(pct: u8) {
    PREVIEW_ALPHA.store(transparent_alpha(pct.min(100)), Ordering::Relaxed);
    set_layered(pct > 0);
    for b in all_bars() {
        InvalidateRect(b, null(), 0);
    }
}

/// Vorschau der Unschärfe während des Ziehens; 255 = keine Vorschau.
pub(super) static PREVIEW_BLUR: AtomicU8 = AtomicU8::new(255);
/// Vorschau der Dock-Dunkelheit (Prozent, 0..100); 255 = keine Vorschau.
pub(super) static PREVIEW_DOCK_DARK: AtomicU8 = AtomicU8::new(255);
/// Vorschau der Dock-Länge (Zuschlag je Seite); 255 = keine Vorschau.
pub(super) static PREVIEW_DOCK_LEN: AtomicU8 = AtomicU8::new(255);

/// Letzter Zeitpunkt der Unschärfe-Vorschau: jedes Ziehen neu aufzunehmen und
/// zu warten wäre zu träge, darum höchstens alle 40 ms.
pub(super) static LAST_BLUR_PREVIEW: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

pub(super) unsafe fn repaint_bars() {
    for b in all_bars() {
        InvalidateRect(b, null(), 0);
    }
}

/// Regler gezogen: Unschärfe sofort umstellen und Leisten neu zeichnen.
pub unsafe fn preview_blur(pct: u8) {
    if let Ok(mut g) = LAST_BLUR_PREVIEW.lock() {
        if g.is_some_and(|t| t.elapsed().as_millis() < 40) {
            return;
        }
        *g = Some(std::time::Instant::now());
    }
    // Der Radius steckt im Schlüssel des Zwischenspeichers: neuer Radius →
    // neue Aufnahme mit neuer Unschärfe.
    PREVIEW_BLUR.store(pct.min(100), Ordering::Relaxed);
    repaint_bars();
}

/// Regler gezogen: Dunkelheit des Docks sofort zeigen.
pub unsafe fn preview_dock_dark(pct: u8) {
    PREVIEW_DOCK_DARK.store(pct.min(100), Ordering::Relaxed);
    repaint_bars();
}

/// Regler gezogen: Länge des Docks sofort zeigen.
pub unsafe fn preview_dock_len(v: u8) {
    PREVIEW_DOCK_LEN.store(v.min(glass::DOCK_MAX_LEN), Ordering::Relaxed);
    repaint_bars();
}

/// Ist diese Leiste geschichtet (durchsichtig)? Dann zeichnet `paint_layered`.
pub(super) unsafe fn layered_bar(hwnd: HWND) -> bool {
    GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & WS_EX_LAYERED as isize != 0
}

/// `WS_EX_LAYERED` auf allen Leisten setzen oder entfernen.
pub(super) unsafe fn set_layered(want: bool) {
    for b in all_bars() {
        if b.is_null() || IsWindow(b) == 0 {
            continue;
        }
        let ex = GetWindowLongPtrW(b, GWL_EXSTYLE);
        let has = ex & WS_EX_LAYERED as isize != 0;
        if want != has {
            let new = if want { ex | WS_EX_LAYERED as isize } else { ex & !(WS_EX_LAYERED as isize) };
            SetWindowLongPtrW(b, GWL_EXSTYLE, new);
            // Stiländerung anwenden (sonst wirkt WS_EX_LAYERED erst nach dem nächsten Anlegen).
            SetWindowPos(b, null_mut(), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
            InvalidateRect(b, null(), 0);
        }
    }
}

/// Durchsichtige Leiste an/aus nach den Einstellungen.
pub(super) unsafe fn sync_transparency() {
    let want = crate::settings::get().transparency > 0;
    static LAST: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(2);
    if LAST.swap(want as u8, Ordering::Relaxed) != want as u8 {
        crate::util::log(&format!("Durchsichtige Leiste: {}", if want { "an" } else { "aus" }));
    }
    set_layered(want);
}

pub(super) unsafe fn paint(hwnd: HWND) {
    let layered = layered_bar(hwnd);
    if !layered {
        if let Some(c) = clock_only_update(hwnd) {
            paint_clock_only(hwnd, c);
            return;
        }
    }
    // Nur die Werte, die dieses Bild braucht – nicht den ganzen Animationszustand.
    let snapshot = with(|s| {
        let groups: Vec<PaintGroup> = s
            .groups
            .iter()
            .map(|g| {
                let id = format!("g:{}", g.key);
                PaintGroup {
                    x: s.anim.x.get(&id).copied(),
                    appear: s.anim.appear.get(&id).copied().unwrap_or(0.0),
                    ind: s.anim.ind.get(&id).copied().unwrap_or(0.0),
                    windows: g.windows.clone(),
                    icon: g.icon,
                    attention: s.attention_of(&g.windows).map(attention_level),
                    id,
                }
            })
            .collect();
        let dragged = s.drag.as_ref().filter(|d| d.active).and_then(|d| s.groups.iter().find(|g| g.slot == d.slot).map(|g| (format!("g:{}", g.key), d.pos)));
        // Hover gilt nur auf der Leiste unter der Maus.
        let hover: Vec<(String, f32)> = if s.hover_hwnd == hwnd { s.anim.hover.iter().map(|(k, v)| (k.clone(), *v)).collect() } else { Vec::new() };
        (s.status.clone(), groups, hover, s.anim.press.clone(), s.start.elapsed().as_secs_f32(), s.taskmgr_icon, s.cpu, dragged)
    });
    let Some((status, groups, hover, press_anim, t, taskmgr_icon, cpu, dragged)) = snapshot else {
        let mut ps: PAINTSTRUCT = zeroed();
        BeginPaint(hwnd, &mut ps);
        EndPaint(hwnd, &ps);
        return;
    };
    let (dpi, fonts) = bar_fonts(hwnd);
    let (font, icons) = (fonts.text, fonts.icons);
    let m = metrics(bar_size());
    let slide = animates_positions(hwnd);
    let edge = crate::display::edge();
    let vertical = edge.vertical();
    let hv = |id: &str| hover.iter().find(|(k, _)| k == id).map_or(0.0, |(_, v)| *v);
    let Some((l, tray)) = current_layout(hwnd) else {
        ValidateRect(hwnd, null());
        return;
    };
    let focus = if hwnd == self::hwnd() { focus_rect(hwnd) } else { None };
    let kbd = with(|s| s.kbd.clone()).flatten();
    let settings = crate::settings::get();
    let mono_on = settings.mono_tray;
    let style = settings.style;
    let pills = style.pills();
    let body = |dc: HDC, w: i32, h: i32| {
        let rc = RECT { left: 0, top: 0, right: w, bottom: h };
        fill(dc, &rc, pal().bg);
        // Trennlinie an der Kante zum Bildschirm (unten: oben, seitlich: innen).
        fill(dc, &inner_edge(edge, w, h, px(dpi, 1).max(1)), pal().border);

        let battery = status.as_ref().and_then(|s| s.battery);
        // Stil-Vorlagen: rundere Symbol-Kacheln; klassisch wie bisher.
        let radius = if pills { (px(dpi, m.btn_h) / 4).max(px(dpi, 6)) } else { px(dpi, 6) };
        let hover_bg = |dc: HDC, r: &RECT, k: f32| {
            if k > 0.01 {
                round(dc, r, mix(pal().bg, pal().hover, k), radius);
            }
        };
        hover_bg(dc, &l.start, hv("start"));
        draw_logo(dc, &l.start, dpi);

        // Suche (Symbol, Suchfeld oder Symbol mit Beschriftung) und Aufgabenansicht.
        if l.search.right > l.search.left {
            let r = l.search;
            let line = DT_VCENTER | DT_SINGLELINE;
            if l.search_mode == 2 {
                let field = RECT { top: r.top + px(dpi, 4), bottom: r.bottom - px(dpi, 4), ..r };
                // Stil-Vorlagen: helles, rundes Suchfeld in der linken Pille.
                let field_bg = if pills { mix(pal().bg, pal().text, 0.12) } else { pal().field };
                round(dc, &field, mix(field_bg, pal().hover, hv("search")), (field.bottom - field.top) / 2);
                text(dc, "\u{E721}", &RECT { left: field.left + px(dpi, 12), right: field.left + px(dpi, 32), ..field }, icons, pal().dim, DT_CENTER | line);
                text(dc, t!("Suchen", "Search"), &RECT { left: field.left + px(dpi, 38), ..field }, font, pal().dim, DT_LEFT | line | DT_END_ELLIPSIS);
            } else {
                hover_bg(dc, &r, hv("search"));
                if l.search_mode == 3 {
                    text(dc, "\u{E721}", &RECT { left: r.left + px(dpi, 8), right: r.left + px(dpi, 30), ..r }, icons, pal().text, DT_CENTER | line);
                    text(dc, t!("Suchen", "Search"), &RECT { left: r.left + px(dpi, 34), ..r }, font, pal().text, DT_LEFT | line | DT_END_ELLIPSIS);
                } else {
                    text(dc, "\u{E721}", &r, icons, pal().text, DT_CENTER | line);
                }
            }
        }
        if l.taskview.right > l.taskview.left {
            hover_bg(dc, &l.taskview, hv("taskview"));
            text(dc, "\u{E7C4}", &l.taskview, icons, pal().text, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        }

        let fg = GetForegroundWindow();
        let is = px(dpi, m.icon);
        for (i, PaintGroup { id, windows, icon, attention, x: anim_x, appear: anim_appear, ind: anim_ind }) in groups.iter().enumerate() {
            let Some(base) = l.tasks.get(i) else { continue };
            // Weich nachrutschende Position (entlang der Leiste).
            let rel = lead(vertical, base) - lead(vertical, &l.start);
            let d = if slide { anim_x.map(|x| x.round() as i32 - rel).unwrap_or(0) } else { 0 };
            let mut r = shifted(vertical, base, d);
            // Gezogener Button klebt am Mauszeiger (senkrecht nur in y).
            let is_dragged = dragged.as_ref().is_some_and(|(did, _)| did == id);
            if let Some((_, pos)) = dragged.as_ref().filter(|_| is_dragged) {
                r = shifted(vertical, base, pos - mid(vertical, base));
                round(dc, &r, mix(pal().active, pal().text, 0.15), radius);
            }
            let active = windows.iter().any(|w| *w == fg);
            // Hover-Stärke des Buttons (0..1, bereits animiert): Symbole wachsen
            // beim Überfahren leicht und heben sich etwas an.
            let hover = hv(id).clamp(0.0, 1.0);
            if let Some(pulse) = *attention {
                round(dc, &r, mix(rgb(92, 58, 18), rgb(160, 96, 20), pulse), radius);
            } else if active {
                round(dc, &r, mix(pal().active, pal().text, 0.10), radius);
            } else {
                hover_bg(dc, &r, hv(id));
            }
            // Einblenden (wächst aus 55 %) und Feder beim Klick.
            let appear = anim::ease_out(*anim_appear);
            let press = match &press_anim {
                Some((pid, t0)) if pid == id => {
                    let p = (t0.elapsed().as_secs_f32() / PRESS_S).min(1.0);
                    1.0 - 0.16 * (p * std::f32::consts::PI).sin()
                }
                _ => 1.0,
            };
            // Große Symbole in schmal gewordenen Buttons (viele Apps) nicht überstehen lassen.
            let is = is.min((r.right - r.left).min(r.bottom - r.top) - px(dpi, 8));
            // Hover: bis 10 % größer (bleibt im Button, Trefferfläche unverändert).
            let grow = 1.0 + 0.10 * hover;
            let size = ((is as f32) * (0.55 + 0.45 * appear) * press * grow).round() as i32;
            if size > 2 {
                let cx = (r.left + r.right) / 2;
                let cy = (r.top + r.bottom) / 2 - px(dpi, 2) - (hover * px(dpi, 2) as f32).round() as i32;
                // Weicher Schatten unter dem Symbol (dezent, folgt Größe und Anheben).
                let drop = px(dpi, 2).max(1);
                let pad = px(dpi, 2).max(1);
                let shadow = RECT {
                    left: cx - size / 2 - pad / 2,
                    top: cy - size / 2 + drop / 2,
                    right: cx + size / 2 + pad / 2,
                    bottom: cy + size / 2 + drop / 2 + pad,
                };
                round(dc, &shadow, mix(pal().bg, rgb(0, 0, 0), 0.30), (size / 2).max(2));
                DrawIconEx(dc, cx - size / 2, cy - size / 2, *icon, size, size, 0, null_mut(), DI_NORMAL);
                // Was die App über ITaskbarList3 meldet: Zähler-Symbol unten
                // rechts am Icon, Fortschritt als Balken darunter.
                let (overlay, progress) = crate::taskband::badge(windows);
                if !overlay.is_null() {
                    let os = px(dpi, 16);
                    DrawIconEx(dc, cx + size / 2 - os + px(dpi, 4), cy + size / 2 - os + px(dpi, 4), overlay, os, os, 0, null_mut(), DI_NORMAL);
                }
                if let Some(p) = progress {
                    use crate::taskband::{PROGRESS_MAX, TBPF_ERROR, TBPF_INDETERMINATE, TBPF_PAUSED};
                    let track = RECT { left: r.left + px(dpi, 8), top: r.bottom - px(dpi, 8), right: r.right - px(dpi, 8), bottom: r.bottom - px(dpi, 5) };
                    let tw = track.right - track.left;
                    let h = track.bottom - track.top;
                    round(dc, &track, mix(pal().bg, pal().text, 0.16), h);
                    let color = if p.state & TBPF_ERROR != 0 {
                        rgb(232, 17, 35)
                    } else if p.state & TBPF_PAUSED != 0 {
                        rgb(255, 185, 0)
                    } else {
                        rgb(6, 176, 37)
                    };
                    let bar = if p.state & TBPF_INDETERMINATE != 0 {
                        // Wanderndes Stück für "unbestimmt".
                        let seg = tw * 3 / 10;
                        let x = ((t * 0.8).fract() * (tw + seg) as f32) as i32 - seg;
                        RECT { left: track.left + x.max(0), right: track.left + (x + seg).min(tw), ..track }
                    } else {
                        RECT { right: track.left + (tw as i64 * p.value as i64 / PROGRESS_MAX as i64) as i32, ..track }
                    };
                    if bar.right > bar.left {
                        round(dc, &bar, color, h);
                    }
                }
            }
            let iw = anim_ind.round() as i32;
            if iw >= 1 {
                let cx = (r.left + r.right) / 2;
                if pills {
                    // Stil-Vorlagen: aktive App = kurzer Strich, laufende App = Punkt
                    // (mehrere Fenster: etwas größerer Punkt).
                    let bottom = r.bottom - 1;
                    if active {
                        let w = px(dpi, 18).min(iw.max(px(dpi, 14))).max(px(dpi, 8));
                        let ih = px(dpi, 2).max(2);
                        let ind = RECT { left: cx - w / 2, top: bottom - ih, right: cx - w / 2 + w, bottom };
                        round(dc, &ind, accent(), ih);
                    } else {
                        let d = px(dpi, if windows.len() > 1 { 5 } else { 4 }).max(2);
                        let dot = RECT { left: cx - d / 2, top: bottom - d, right: cx - d / 2 + d, bottom };
                        round(dc, &dot, if windows.len() > 1 { pal().sub } else { pal().dim }, d);
                    }
                } else {
                    let ih = px(dpi, 3).max(2);
                    let ind = RECT { left: cx - iw / 2, top: r.bottom - ih - 1, right: cx + iw - iw / 2, bottom: r.bottom - 1 };
                    if windows.len() > 1 && !active && iw <= px(dpi, 8) {
                        // Mehrere Fenster: zwei kurze Striche statt einem.
                        let seg = px(dpi, 4).max(2);
                        let gap = px(dpi, 3).max(2);
                        let left = RECT { left: cx - seg - gap / 2, right: cx - gap / 2, ..ind };
                        let right = RECT { left: cx + gap - gap / 2, right: cx + gap - gap / 2 + seg, ..ind };
                        round(dc, &left, pal().dim, ih);
                        round(dc, &right, pal().dim, ih);
                    } else {
                        round(dc, &ind, if active { accent() } else { pal().dim }, ih);
                    }
                }
            }
        }

        // "…": Apps ohne Platz in der Leiste.
        if let Some(r) = l.more {
            hover_bg(dc, &r, hv("more"));
            text(dc, "\u{E712}", &r, icons, pal().text, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        }

        // Infobereich
        let ts = px(dpi, m.tray_icon);
        for (n, &(index, icon)) in tray.iter().enumerate() {
            let r = l.tray[n];
            hover_bg(dc, &r, hv(&format!("t:{index}")));
            let icon = if mono_on { tray::mono(icon, ts) } else { icon };
            DrawIconEx(dc, r.left + (r.right - r.left - ts) / 2, r.top + (r.bottom - r.top - ts) / 2, icon, ts, ts, 0, null_mut(), DI_NORMAL);
        }
        if let Some(r) = l.chevron {
            let k = if tray::overflow_visible() { 1.0 } else { hv("chevron") };
            hover_bg(dc, &r, k);
            text(dc, "\u{E70E}", &r, icons, pal().text, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        }

        // Eingabesprache: "DEU", bei gleicher Sprache mehrfach mit zweiter Zeile ("CH").
        if l.kbd.right > l.kbd.left {
            if let Some(e) = kbd.as_ref().and_then(|k| k.active()) {
                hover_bg(dc, &l.kbd, hv("kbd"));
                let flags = DT_CENTER | DT_SINGLELINE;
                match &e.sub {
                    None => text(dc, &e.abbr, &l.kbd, font, pal().text, flags | DT_VCENTER),
                    Some(sub) => {
                        let mid = (l.kbd.top + l.kbd.bottom) / 2;
                        text(dc, &e.abbr, &RECT { bottom: mid, ..l.kbd }, font, pal().text, flags | DT_BOTTOM);
                        text(dc, sub, &RECT { top: mid, ..l.kbd }, fonts.small, pal().text, flags | DT_TOP);
                    }
                }
            }
        }

        // Status: Netz, Lautstärke, Akku
        hover_bg(dc, &l.status, hv("status"));
        if let Some(s) = status.as_ref().filter(|_| l.status.right > l.status.left) {
            // Symbolbreite nach Platz (schmale senkrechte Leiste), mittig verteilt.
            let n = 2 + battery.is_some() as i32;
            let avail = l.status.right - l.status.left;
            let gw = px(dpi, m.glyph_w).min(avail / n);
            let mut gx = l.status.left + (avail - n * gw) / 2;
            let mut glyph = |g: &str| {
                text(dc, g, &RECT { left: gx, right: gx + gw, ..l.status }, icons, pal().text, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                gx += gw;
            };
            glyph(status::net_glyph(&s.net));
            glyph(status::volume_glyph(s.volume, s.muted));
            if let Some((p, charging)) = battery {
                glyph(&status::battery_glyph(p, charging));
            }
        }

        // Uhr
        let k = if crate::calendar::visible() { 1.0 } else { hv("clock") };
        draw_clock(dc, &l.clock, dpi, &fonts, k);

        if l.show_usage {
            draw_usage(dc, &l.usage, dpi, font, hv("usage"));
        }
        if l.taskmgr.right > l.taskmgr.left {
            draw_taskmgr(dc, &l.taskmgr, dpi, hv("taskmgr"), taskmgr_icon, cpu);
        }

        // Tastaturfokus (Win+T): deutlich sichtbarer Rahmen.
        if let Some(r) = focus {
            outline(dc, &r, pal().text, radius);
            outline(dc, &RECT { left: r.left + 1, top: r.top + 1, right: r.right - 1, bottom: r.bottom - 1 }, pal().text, radius);
        }

        // "Desktop anzeigen": dünne Kante ganz rechts, blendet ein.
        let k = if crate::display::desktop_corner() { hv("desktop") } else { 0.0 };
        if k > 0.01 {
            let line = RECT { left: l.desktop.left + px(dpi, 3), top: l.desktop.top + px(dpi, 12), right: l.desktop.left + px(dpi, 4), bottom: l.desktop.bottom - px(dpi, 12) };
            fill(dc, &line, mix(pal().bg, pal().dim, k));
        }
    };
    if layered {
        // Durchsichtige Leiste: nur hinter der Symbolgruppe (Start, Suche,
        // Aufgabenansicht, App-Symbole) liegt ein weichgezeichneter Streifen;
        // der übrige Desktop ist scharf zu sehen.
        let preview = PREVIEW_ALPHA.load(Ordering::Relaxed);
        let alpha = if preview != 255 { preview } else { transparent_alpha(settings.transparency) };
        let pb = PREVIEW_BLUR.load(Ordering::Relaxed);
        let radius = glass::blur_radius(if pb != 255 { pb } else { settings.blur });
        let pd = PREVIEW_DOCK_DARK.load(Ordering::Relaxed);
        let dock = glass::dock_alpha(if pd != 255 { pd } else { settings.dock_dark });
        let pl = PREVIEW_DOCK_LEN.load(Ordering::Relaxed);
        let len = if pl != 255 { pl } else { settings.dock_len };
        let mut crc: RECT = zeroed();
        GetClientRect(hwnd, &mut crc);
        let docks = dock_rects_styled(&l, dpi, crc.right, crc.bottom, vertical, len, style);
        // Extras der Stil-Vorlagen: Glanz oben, heller Rand, linke Pille heller
        // (nur beim Glas-Aussehen).
        let fx: Vec<glass::PillFx> = if pills {
            docks
                .iter()
                .enumerate()
                .map(|(n, _)| glass::PillFx { gloss: style.gloss(), rim: style.rim(), light: if n == 0 { style.light_left() } else { 0 }, refract: style.refract() })
                .collect()
        } else {
            Vec::new()
        };
        glass::paint_layered(hwnd, pal().bg, alpha, radius, &docks, dock, &fx, body);
    } else {
        paint_buffered(hwnd, body);
    }
}
