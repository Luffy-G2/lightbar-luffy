//! Glas-Effekte der durchsichtigen Leiste: Aufnahme des Bildschirms hinter der
//! Leiste, Weichzeichnen, Pillen-Maske, Dock-Schleier und Zwischenspeicher.
//!
//! Nur hier steckt die Bildaufnahme; `util::paint_layered` gibt es nicht mehr,
//! die Leiste ruft `glass::paint_layered` auf.

use std::mem::{size_of, zeroed};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::DwmFlush;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::util::log;

/// Größter Weichzeichner-Radius in Pixeln (bei Unschärfe = 100 %).
const BLUR_MAX_RADIUS: i32 = 60;
/// Größter Zuschlag der Dock-Länge je Seite in logischen Pixeln.
pub const DOCK_MAX_LEN: u8 = 80;

/// Extras einer Pille für die Stil-Vorlagen (0..255, 0 = nichts).
/// `gloss` = Glanz oben, `rim` = heller Rand innen, `light` = Aufhellung,
/// `refract` = Lichtbrechung am Rand (Linseneffekt).
#[derive(Clone, Copy, Default, Debug)]
pub struct PillFx {
    pub gloss: u8,
    pub rim: u8,
    pub light: u8,
    pub refract: u8,
}

/// Breite des Linsenrands innen (Pixel): nur hier wird die Hintergrundprobe
/// verschoben.
const REFRACT_BAND: f64 = 18.0;
/// Größte Verschiebung am Rand in Pixeln (bei Stärke 255).
const REFRACT_MAX_PX: f64 = 40.0;

/// Gebrochene Probenposition für einen Pixel in einer Pille: in der Nähe des
/// Rands wird die Probe zum Pillenmittelpunkt hin verschoben. Je näher am
/// Rand, desto stärker (weich nach innen ausblendend). `None`, wenn der Pixel
/// nicht im Randbereich liegt oder die Stärke 0 ist.
fn refract_source(x: i32, y: i32, w: i32, h: i32, rect: &RECT, strength: u8) -> Option<(i32, i32)> {
    let max_shift = REFRACT_MAX_PX * strength as f64 / 255.0;
    if max_shift <= 0.0 || w <= 1 || h <= 1 {
        return None;
    }
    let dx_edge = (x - rect.left).min(rect.right - 1 - x) as f64;
    let dy_edge = (y - rect.top).min(rect.bottom - 1 - y) as f64;
    if dx_edge < 0.0 || dy_edge < 0.0 || (dx_edge >= REFRACT_BAND && dy_edge >= REFRACT_BAND) {
        return None;
    }
    let cx = (rect.left + rect.right) as f64 / 2.0;
    let cy = (rect.top + rect.bottom) as f64 / 2.0;
    // Achsenweise: nahe der linken/rechten Kante waagerecht zur Mitte, nahe
    // der oberen/unteren Kante senkrecht zur Mitte. Quadratisch abfallend.
    let shift = |edge: f64, toward: f64| -> f64 {
        if edge >= REFRACT_BAND {
            return 0.0;
        }
        let t = 1.0 - edge / REFRACT_BAND;
        t * t * max_shift * toward.signum()
    };
    let nx = (x as f64 + shift(dx_edge, cx - x as f64)).round() as i32;
    let ny = (y as f64 + shift(dy_edge, cy - y as f64)).round() as i32;
    let nx = nx.clamp(0, w - 1);
    let ny = ny.clamp(0, h - 1);
    if nx == x && ny == y {
        return None;
    }
    Some((nx, ny))
}

/// Radius des Weichzeichners für eine Stärke in Prozent (0 = scharf).
/// 40 % → 24 px, 100 % → 60 px.
pub fn blur_radius(pct: u8) -> i32 {
    (pct.min(100) as i32 * BLUR_MAX_RADIUS + 50) / 100
}

/// Deckkraft des Dock-Schleiers (0..255) für eine Dunkelheit in Prozent
/// (0 = ganz klar, 100 = volle Grundfarbe).
pub fn dock_alpha(pct: u8) -> u8 {
    (255 * pct.min(100) as u32 / 100) as u8
}

/// Pille um einen Bereich: auf der langen Achse `pad_long`, quer `pad_short`
/// größer, und mindestens `min_long` lang (mittig erweitert). Alle Maße in der
/// ersten Achse (x).
pub fn grow_pill(c: RECT, pad_long: i32, pad_short: i32, min_long: i32) -> RECT {
    let mut r = RECT { left: c.left - pad_long, top: c.top - pad_short, right: c.right + pad_long, bottom: c.bottom + pad_short };
    if r.right - r.left < min_long {
        let add = (min_long - (r.right - r.left) + 1) / 2;
        r.left -= add;
        r.right += add;
    }
    r
}

/// Kasten-Weichzeichner (laufende Summen), auf einem BGRA-Puffer `w`×`h`.
/// Zweimal angewandt ergibt das einen weichen Gauß-ähnlichen Verlauf.
fn box_blur(buf: &mut [u32], w: i32, h: i32, radius: i32) {
    let (w, h) = (w as usize, h as usize);
    if radius < 1 || w == 0 || h == 0 || buf.len() < w * h {
        return;
    }
    let r = radius as usize;
    let mut tmp = vec![0u32; w * h];
    // Waagerecht: buf → tmp. Geteilt wird durch die Zahl der Pixel im Fenster,
    // damit schmale Ränder (die Leiste ist nur 48 px hoch) nicht dunkler werden.
    for y in 0..h {
        let row = y * w;
        for ch in 0..3u32 {
            let sh = ch * 8;
            let mut sum: u32 = 0;
            for x in 0..=r.min(w - 1) {
                sum += (buf[row + x] >> sh) & 0xff;
            }
            for x in 0..w {
                let cnt = ((x + r).min(w - 1) - x.saturating_sub(r) + 1) as u32;
                let v = sum / cnt;
                tmp[row + x] = (tmp[row + x] & !(0xff << sh)) | (v << sh);
                if x + r + 1 < w {
                    sum += (buf[row + x + r + 1] >> sh) & 0xff;
                }
                if x >= r {
                    sum -= (buf[row + x - r] >> sh) & 0xff;
                }
            }
        }
    }
    // Senkrecht: tmp → buf
    for x in 0..w {
        for ch in 0..3u32 {
            let sh = ch * 8;
            let mut sum: u32 = 0;
            for y in 0..=r.min(h - 1) {
                sum += (tmp[y * w + x] >> sh) & 0xff;
            }
            for y in 0..h {
                let cnt = ((y + r).min(h - 1) - y.saturating_sub(r) + 1) as u32;
                let v = sum / cnt;
                buf[y * w + x] = (buf[y * w + x] & !(0xff << sh)) | (v << sh);
                if y + r + 1 < h {
                    sum += (tmp[(y + r + 1) * w + x] >> sh) & 0xff;
                }
                if y >= r {
                    sum -= (tmp[(y - r) * w + x] >> sh) & 0xff;
                }
            }
        }
    }
}

/// Weiche Kante eines abgerundeten Rechtecks (Pille): 255 = ganz innen,
/// 0 = außen, mit etwa 2 px Übergang.
fn round_mask(x: i32, y: i32, r: &RECT, rad: i32) -> u32 {
    let rad = rad.max(1);
    let cx = x.clamp(r.left + rad, (r.right - 1 - rad).max(r.left + rad));
    let cy = y.clamp(r.top + rad, (r.bottom - 1 - rad).max(r.top + rad));
    let (dx, dy) = ((x - cx) as f64, (y - cy) as f64);
    let t = rad as f64 - (dx * dx + dy * dy).sqrt();
    let m = ((t + 0.5) / 2.0).clamp(0.0, 1.0);
    (m * 255.0) as u32
}

/// Abstand eines Pixels innerhalb eines abgerundeten Rechtecks (Pille) zum
/// Rand: positiv innen, 0 am Rand, negativ außen.
fn round_dist(x: i32, y: i32, r: &RECT, rad: i32) -> f64 {
    let rad = rad.max(1);
    let cx = x.clamp(r.left + rad, (r.right - 1 - rad).max(r.left + rad));
    let cy = y.clamp(r.top + rad, (r.bottom - 1 - rad).max(r.top + rad));
    let (dx, dy) = ((x - cx) as f64, (y - cy) as f64);
    rad as f64 - (dx * dx + dy * dy).sqrt()
}

// ------------------------------------------------------------------ Masken

struct MaskCache {
    w: i32,
    h: i32,
    rects: Vec<(i32, i32, i32, i32)>,
    px: Arc<Vec<u8>>,
}

fn mask_cache() -> &'static Mutex<Option<MaskCache>> {
    static M: OnceLock<Mutex<Option<MaskCache>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(None))
}

/// Deckung der Pillen (0..255 je Pixel) für die Fenstergröße `w`×`h`. Einmal
/// berechnet und gespeichert: die Quadratwurzeln laufen nicht bei jedem Bild.
fn mask_for(w: i32, h: i32, rects: &[RECT]) -> Arc<Vec<u8>> {
    let key: Vec<(i32, i32, i32, i32)> = rects.iter().map(|r| (r.left, r.top, r.right, r.bottom)).collect();
    if let Ok(g) = mask_cache().lock() {
        if let Some(c) = g.as_ref() {
            if c.w == w && c.h == h && c.rects == key {
                return c.px.clone();
            }
        }
    }
    let mut v = vec![0u8; (w * h) as usize];
    for r in rects {
        let rad = ((r.bottom - r.top).min(r.right - r.left) / 2).max(1);
        // Etwas Rand für den weichen Übergang, auf das Fenster begrenzt.
        let x0 = (r.left - 2).max(0);
        let x1 = (r.right + 2).min(w);
        let y0 = (r.top - 2).max(0);
        let y1 = (r.bottom + 2).min(h);
        for y in y0..y1 {
            let row = (y * w) as usize;
            for x in x0..x1 {
                let m = round_mask(x, y, r, rad) as u8;
                let slot = &mut v[row + x as usize];
                if m > *slot {
                    *slot = m;
                }
            }
        }
    }
    let arc = Arc::new(v);
    if let Ok(mut g) = mask_cache().lock() {
        *g = Some(MaskCache { w, h, rects: key, px: arc.clone() });
    }
    arc
}

// -------------------------------------------------------------- Hintergrund

/// Zwischenspeicher für den weichgezeichneten Hintergrund: Schlüssel
/// (Fenster, Größe, Position, Unschärfe-Radius) und die Pixel.
struct BehindCache {
    key: (isize, i32, i32, i32, i32, i32),
    px: Arc<Vec<u32>>,
}

fn cache() -> &'static Mutex<Vec<BehindCache>> {
    static CACHE: OnceLock<Mutex<Vec<BehindCache>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(Vec::new()))
}

/// Zwischenspeicher verwerfen: neu aufnehmen (Hintergrundbild geändert,
/// Bildschirm geändert, Unschärfe geändert).
pub fn invalidate_behind() {
    if let Ok(mut g) = cache().lock() {
        g.clear();
    }
}

/// Prüft, ob sich das Hintergrundbild geändert hat (auch bei einer Diashow):
/// Die von Windows erzeugte Bilddatei ändert dann Größe oder Änderungszeit.
/// Bei einem Wechsel wird der Zwischenspeicher verworfen; `true` = geändert.
pub fn refresh_wallpaper_if_changed() -> bool {
    static LAST: Mutex<Option<(u64, u128)>> = Mutex::new(None);
    let Some(base) = std::env::var_os("APPDATA") else { return false };
    let path = std::path::PathBuf::from(base).join("Microsoft").join("Windows").join("Themes").join("TranscodedWallpaper");
    let Ok(md) = std::fs::metadata(&path) else { return false };
    let Some(mtime) = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis()) else { return false };
    let key = (md.len(), mtime);
    let Ok(mut g) = LAST.lock() else { return false };
    let changed = matches!(*g, Some(prev) if prev != key);
    *g = Some(key);
    if changed {
        invalidate_behind();
    }
    changed
}

/// Hintergrund für das Fenster `hwnd` (Größe `w`×`h`). Die Aufnahme wird
/// gespeichert und nur nach `invalidate_behind` erneuert: das Umschalten von
/// `WDA_EXCLUDEFROMCAPTURE` löst ein Neuzeichnen aus, und ohne Speicher würde
/// sich das endlos wiederholen. Außerdem soll der Hintergrund nicht mitwandern.
unsafe fn behind_for(hwnd: HWND, w: i32, h: i32, radius: i32) -> Option<Arc<Vec<u32>>> {
    let mut wr: RECT = zeroed();
    GetWindowRect(hwnd, &mut wr);
    let key = (hwnd as isize, w, h, wr.left, wr.top, radius);
    if let Ok(g) = cache().lock() {
        if let Some(c) = g.iter().find(|c| c.key == key) {
            return Some(c.px.clone());
        }
    }
    let px = capture_blurred(hwnd, w, h, wr.left, wr.top, radius)?;
    let arc = Arc::new(px);
    if let Ok(mut g) = cache().lock() {
        // Je Fenster ein Eintrag (Haupt- und Zweitleiste), höchstens vier.
        g.retain(|c| c.key != key);
        if g.len() >= 4 {
            g.remove(0);
        }
        g.push(BehindCache { key, px: arc.clone() });
    }
    Some(arc)
}

/// Bildschirm hinter dem Fenster aufnehmen und weichzeichnen (BGRA, `w`×`h`).
/// Das eigene Fenster wird für die Aufnahme kurz ausgeschlossen
/// (`WDA_EXCLUDEFROMCAPTURE`), damit es sich nicht selbst aufnimmt.
///
/// `GetDC(NULL)` deckt den ganzen virtuellen Bildschirm ab; die Koordinaten
/// `left`/`top` sind virtuelle Bildschirmkoordinaten und dürfen negativ sein
/// (Monitor links von oder über dem Hauptbildschirm).
unsafe fn capture_blurred(hwnd: HWND, w: i32, h: i32, left: i32, top: i32, radius: i32) -> Option<Vec<u32>> {
    let aff = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
    DwmFlush();
    static FIRST: AtomicBool = AtomicBool::new(true);
    if FIRST.swap(false, Ordering::Relaxed) {
        log(&format!("Blur-Aufnahme: Ausschluss={aff}, Fehler={}", GetLastError()));
    }
    let screen = GetDC(null_mut());
    if screen.is_null() {
        SetWindowDisplayAffinity(hwnd, WDA_NONE);
        return None;
    }
    let dc = CreateCompatibleDC(screen);
    let mut info: BITMAPINFO = zeroed();
    info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    info.bmiHeader.biWidth = w;
    info.bmiHeader.biHeight = -h;
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    info.bmiHeader.biCompression = BI_RGB as u32;
    let mut bits: *mut std::ffi::c_void = null_mut();
    let dib = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    let mut ok = 0;
    let mut v: Vec<u32> = Vec::new();
    if !dc.is_null() && !dib.is_null() && !bits.is_null() {
        let old = SelectObject(dc, dib);
        ok = BitBlt(dc, 0, 0, w, h, screen, left, top, SRCCOPY);
        SelectObject(dc, old);
        if ok != 0 {
            // Die Bits gehören zur DIB: kopieren, solange sie noch existiert.
            v = std::slice::from_raw_parts(bits as *const u32, (w * h) as usize).to_vec();
        }
    }
    if !dib.is_null() {
        DeleteObject(dib);
    }
    if !dc.is_null() {
        DeleteDC(dc);
    }
    ReleaseDC(null_mut(), screen);
    SetWindowDisplayAffinity(hwnd, WDA_NONE);
    if ok == 0 {
        static FAILED: AtomicBool = AtomicBool::new(false);
        if !FAILED.swap(true, Ordering::Relaxed) {
            log(&format!("Blur-Aufnahme fehlgeschlagen (Fehler {})", GetLastError()));
        }
        return None;
    }
    box_blur(&mut v, w, h, radius);
    box_blur(&mut v, w, h, radius);
    Some(v)
}

// ---------------------------------------------------------------- Zeichnen

/// Wie `util::paint_buffered`, aber für ein geschichtetes Fenster
/// (`WS_EX_LAYERED`) mit Pro-Pixel-Alpha: die Grundfläche `key` wird um `alpha`
/// durchsichtig (0 = ganz durchsichtig, 255 = deckend). Nur in den Rechtecken
/// `blur_rects` (Pillen, Kundenkoordinaten) wird der Bildschirm dahinter
/// aufgenommen und weichgezeichnet; außerhalb sieht man den Desktop scharf
/// durch. `dock` (0..255) ist der dunkle Schleier über den Flächen in den Pillen.
pub unsafe fn paint_layered(hwnd: HWND, key: COLORREF, alpha: u8, radius: i32, blur_rects: &[RECT], dock: u8, fx: &[PillFx], f: impl FnOnce(HDC, i32, i32)) {
    let mut ps: PAINTSTRUCT = zeroed();
    let hdc = BeginPaint(hwnd, &mut ps);
    let mut rc: RECT = zeroed();
    GetClientRect(hwnd, &mut rc);
    let (w, h) = (rc.right, rc.bottom);
    if w <= 0 || h <= 0 {
        EndPaint(hwnd, &ps);
        return;
    }
    let mut info: BITMAPINFO = zeroed();
    info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    info.bmiHeader.biWidth = w;
    info.bmiHeader.biHeight = -h;
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    info.bmiHeader.biCompression = BI_RGB as u32;
    let mut bits: *mut std::ffi::c_void = null_mut();
    let dc = CreateCompatibleDC(hdc);
    let dib = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    if dc.is_null() || dib.is_null() || bits.is_null() {
        if !dib.is_null() {
            DeleteObject(dib);
        }
        if !dc.is_null() {
            DeleteDC(dc);
        }
        EndPaint(hwnd, &ps);
        return;
    }
    let old = SelectObject(dc, dib);
    f(dc, w, h);
    // Durchsichtigkeit aus dem Abstand zur Grundfarbe ableiten, vormultipliziertes
    // BGRA: Grundfläche = `alpha`, Flächen (Feld, Rahmen, Hover, Aktiv) etwas
    // deckender, Text und Symbole voll deckend.
    // Achtung: COLORREF ist 0x00BBGGRR, ein 32-Bit-DIB liegt als B,G,R,A im
    // Speicher – die Kanäle müssen also getauscht verglichen werden.
    let buf = std::slice::from_raw_parts_mut(bits as *mut u32, (w * h) as usize);
    let r0 = (key & 0xff) as i32;
    let g0 = ((key >> 8) & 0xff) as i32;
    let b0 = ((key >> 16) & 0xff) as i32;
    let base = alpha as u32;
    // Bis hierher gilt jedes Pixel als Fläche, ab `SOLID` als Text/Symbol.
    const SURF: i32 = 60;
    const SOLID: i32 = 110;
    // Weichgezeichneter Bildschirm hinter der Leiste, nur in den Pillen und
    // nur wenn durchsichtig.
    let behind = if alpha < 255 && !blur_rects.is_empty() { behind_for(hwnd, w, h, radius) } else { None };
    let mask = behind.as_ref().map(|_| mask_for(w, h, blur_rects));
    let dock_alpha = dock as u32;
    let fx_on = fx.iter().any(|e| e.gloss > 0 || e.rim > 0 || e.light > 0);
    let refract_on = fx.iter().any(|e| e.refract > 0);
    for (i, p) in buf.iter_mut().enumerate() {
        let c = *p & 0x00ff_ffff;
        let b = (c & 0xff) as i32;
        let g = ((c >> 8) & 0xff) as i32;
        let r = ((c >> 16) & 0xff) as i32;
        let dist = (r - r0).abs().max((g - g0).abs()).max((b - b0).abs());
        let a: u32 = if dist <= SURF {
            (base + dist as u32).min(255)
        } else if dist >= SOLID {
            255
        } else {
            let t = (dist - SURF) as u32;
            ((base + SURF as u32) * (SOLID as u32 - SURF as u32 - t) + 255 * t) / (SOLID as u32 - SURF as u32)
        };
        let m = mask.as_ref().map_or(0, |mk| mk[i] as u32);
        // Mindestens 1: Windows lässt Mausklicks durch Fensterstellen mit Alpha 0
        // hindurch. Bei 100 % wäre die ganze Leistenfläche sonst nicht klickbar.
        let a = a.max(1);
        let mut pb = b as u32 * a / 255;
        let mut pg = g as u32 * a / 255;
        let mut pr = r as u32 * a / 255;
        let mut a_out = a;
        if let Some(bh) = &behind {
            if m > 0 {
                // Stil-Vorlagen: Lichtbrechung am Pillenrand. Nur über den
                // Flächen (nicht über Symbolen/Text) und nur, wenn die Pille
                // eine Stärke hat; die Probe kommt aus demselben, bereits
                // weichgezeichneten Zwischenspeicher (keine neue Aufnahme).
                let mut q = bh.get(i).copied();
                if refract_on && a < 255 {
                    let x = (i % w as usize) as i32;
                    let y = (i / w as usize) as i32;
                    let pill = blur_rects
                        .iter()
                        .enumerate()
                        .find(|(_, r)| x >= r.left - 1 && x <= r.right && y >= r.top - 1 && y <= r.bottom)
                        .and_then(|(n, r)| fx.get(n).filter(|e| e.refract > 0).map(|e| (r, e)));
                    if let Some((rect, e)) = pill {
                        if let Some((nx, ny)) = refract_source(x, y, w, h, rect, e.refract) {
                            q = bh.get((ny * w + nx) as usize).copied().or(q);
                        }
                    }
                }
                if let Some(q) = q {
                    // Weichgezeichneten Hintergrund einbacken: Das Pixel wird dort
                    // deckend (Alpha 255), sonst würde der scharfe Desktop noch
                    // einmal dahinter gemischt.
                    let ia = (255 - a) * m / 255;
                    pb += (q & 0xff) * ia / 255;
                    pg += ((q >> 8) & 0xff) * ia / 255;
                    pr += ((q >> 16) & 0xff) * ia / 255;
                    a_out = m + a * (255 - m) / 255;
                }
            }
        }
        // Dock-Schleier: Grundfarbe mit `dock_alpha` über das bisherige Bild.
        // Nur über den Flächen (Alpha < 255): Symbole und Text bleiben unberührt.
        if m > 0 && a < 255 {
            let d = dock_alpha * m / 255 * (255 - a) / 255;
            let keep = 255 - d;
            pb = pb * keep / 255 + (b0 as u32) * d / 255;
            pg = pg * keep / 255 + (g0 as u32) * d / 255;
            pr = pr * keep / 255 + (r0 as u32) * d / 255;
            a_out = d + keep * a_out / 255;
        }
        // Extras der Stil-Vorlagen: Aufhellung, Glanz oben und heller Rand,
        // nur über den Flächen (nicht über Symbolen und Text).
        if fx_on && m > 0 && a < 255 {
            let x = (i % w as usize) as i32;
            let y = (i / w as usize) as i32;
            let hit = blur_rects.iter().enumerate().find(|(_, r)| x >= r.left - 1 && x <= r.right && y >= r.top - 1 && y <= r.bottom);
            if let Some((n, rect)) = hit {
                if let Some(e) = fx.get(n) {
                    let rad = ((rect.bottom - rect.top).min(rect.right - rect.left) / 2).max(1);
                    let d = round_dist(x, y, rect, rad);
                    if d >= -1.0 {
                        let cover = m as f32 / 255.0;
                        let h = (rect.bottom - rect.top).max(1) as f32;
                        let mut k = 0.0f32;
                        if e.light > 0 {
                            k += (e.light as f32 / 255.0) * cover;
                        }
                        if e.gloss > 0 {
                            // Oberer Teil: heller Glanz, nach unten weich ausblendend.
                            let u = (y - rect.top) as f32 / h;
                            let g = (1.0 - u / 0.62).clamp(0.0, 1.0).powf(1.35);
                            k += (e.gloss as f32 / 255.0) * g * cover;
                        }
                        if e.rim > 0 {
                            // Heller Rand innen: schmaler Kern und weicher Schein nach
                            // innen; oben stärker als unten. Der Rand bleibt auch im
                            // weichen Maskenübergang (cover) sichtbar.
                            let edge = if (y - rect.top) * 2 < rect.bottom - rect.top { 1.0 } else { 0.7 };
                            let core = ((2.4 - d) / 2.4).clamp(0.0, 1.0) as f32;
                            let halo = (((10.0 - d) / 10.0).clamp(0.0, 1.0) as f32).powf(2.5) * 0.4;
                            let cover_r = cover.max(0.65);
                            k += (e.rim as f32 / 255.0) * (core + halo).min(1.0) * edge * cover_r;
                        }
                        let k = k.clamp(0.0, 1.0);
                        if k > 0.001 {
                            let kf = (k * 255.0).round() as i64;
                            let whiten = |c: u32| -> u32 { (c as i64 + (a_out as i64 - c as i64) * kf / 255).clamp(0, 255) as u32 };
                            pb = whiten(pb);
                            pg = whiten(pg);
                            pr = whiten(pr);
                        }
                    }
                }
            }
        }
        *p = pb.min(255) | pg.min(255) << 8 | pr.min(255) << 16 | a_out.min(255) << 24;
    }
    let mut wr: RECT = zeroed();
    GetWindowRect(hwnd, &mut wr);
    let pos = POINT { x: wr.left, y: wr.top };
    let size = SIZE { cx: w, cy: h };
    let src = POINT { x: 0, y: 0 };
    let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
    // `hdcDst` muss ein Bildschirm-DC sein (oder NULL), nicht der Mal-DC des
    // Fensters – sonst schlägt UpdateLayeredWindow fehl und nichts wird gezeigt.
    let screen = GetDC(null_mut());
    if screen.is_null() {
        SelectObject(dc, old);
        DeleteObject(dib);
        DeleteDC(dc);
        EndPaint(hwnd, &ps);
        return;
    }
    let ok = UpdateLayeredWindow(hwnd, screen, &pos, &size, dc, &src, 0, &blend, ULW_ALPHA);
    ReleaseDC(null_mut(), screen);
    if ok == 0 {
        log(&format!("UpdateLayeredWindow fehlgeschlagen (Fehler {})", GetLastError()));
    }
    SelectObject(dc, old);
    DeleteObject(dib);
    DeleteDC(dc);
    EndPaint(hwnd, &ps);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn box_blur_softens_and_zero_radius_keeps() {
        // Eine Zeile mit einem hellen Punkt in der Mitte.
        let make = || vec![0u32, 0, 0, 0, 0, 0x00ff_ffff, 0, 0, 0, 0, 0];
        let mut sharp = make();
        box_blur(&mut sharp, 11, 1, 0);
        assert_eq!(sharp, make());
        let mut soft = make();
        box_blur(&mut soft, 11, 1, 2);
        box_blur(&mut soft, 11, 1, 2);
        let center = soft[5] & 0xff;
        assert!(center < 255 && center > 0, "Mitte {center}");
        assert!(soft[3] & 0xff > 0 && soft[7] & 0xff > 0, "Nachbarn heller");
        assert!(soft[0] & 0xff <= soft[3] & 0xff);
    }

    #[test]
    fn round_mask_inside_and_outside() {
        let r = RECT { left: 10, top: 10, right: 110, bottom: 50 };
        let rad = (r.bottom - r.top) / 2;
        assert_eq!(round_mask(60, 30, &r, rad), 255);
        assert_eq!(round_mask(5, 30, &r, rad), 0);
        assert_eq!(round_mask(60, 5, &r, rad), 0);
        // Ecke oben links liegt außerhalb der Pille, Mitte des linken Bogens innen.
        assert_eq!(round_mask(11, 11, &r, rad), 0);
        assert!(round_mask(20, 30, &r, rad) > 0);
    }

    #[test]
    fn round_dist_is_positive_inside() {
        let r = RECT { left: 10, top: 10, right: 110, bottom: 50 };
        let rad = 20;
        assert!(round_dist(60, 30, &r, rad) > 19.0);
        assert!(round_dist(60, 10, &r, rad).abs() < 0.5, "Rand oben");
        assert!(round_dist(5, 30, &r, rad) < 0.0, "außerhalb");
        // Ecke: weiter außen als an der Kante.
        assert!(round_dist(11, 11, &r, rad) < 0.0);
    }

    #[test]
    fn blur_radius_mapping() {
        assert_eq!(blur_radius(0), 0);
        assert_eq!(blur_radius(40), 24);
        assert_eq!(blur_radius(100), 60);
        assert_eq!(blur_radius(250), 60);
        assert!(blur_radius(100) > blur_radius(60) && blur_radius(60) > blur_radius(20));
    }

    #[test]
    fn dock_alpha_maps_percent() {
        assert_eq!(dock_alpha(0), 0);
        assert_eq!(dock_alpha(100), 255);
        assert_eq!(dock_alpha(70), 178);
        assert_eq!(dock_alpha(250), 255);
    }

    #[test]
    fn grow_pill_keeps_min_width() {
        let c = RECT { left: 500, top: 8, right: 540, bottom: 40 };
        // Mit Polsterung 20 px: 80 breit; Mindestbreite 260 → je 90 dazu.
        let r = grow_pill(c, 20, 5, 260);
        assert_eq!(r.right - r.left, 260);
        assert_eq!(r.left, 390);
        assert_eq!(r.right, 650);
        assert_eq!(r.top, 3);
        assert_eq!(r.bottom, 45);
        // Breit genug: nur Polsterung.
        let wide = RECT { left: 100, top: 8, right: 600, bottom: 40 };
        let r2 = grow_pill(wide, 20, 5, 260);
        assert_eq!((r2.left, r2.right), (80, 620));
    }

    #[test]
    fn mask_for_is_cached_and_inside_pill() {
        let rects = [RECT { left: 10, top: 10, right: 110, bottom: 50 }];
        let a = mask_for(120, 60, &rects);
        let b = mask_for(120, 60, &rects);
        assert!(Arc::ptr_eq(&a, &b), "gleiche Maske aus dem Speicher");
        assert_eq!(a[30 * 120 + 60], 255);
        assert_eq!(a[0], 0);
        assert_eq!(a[59 * 120 + 119], 0);
    }

    #[test]
    fn refract_pulls_edge_inward_and_keeps_center() {
        let r = RECT { left: 10, top: 10, right: 210, bottom: 60 };
        let (w, h) = (220, 70);
        // Oberkante, mittig: Probe rückt nach unten (zur Mitte).
        let (nx, ny) = refract_source(110, 11, w, h, &r, 130).expect("Rand wird gebrochen");
        assert_eq!(nx, 110);
        assert!(ny > 11 && ny <= 11 + (REFRACT_MAX_PX * 130.0 / 255.0).ceil() as i32);
        // Linke Kante: Probe rückt nach rechts.
        let (lx, ly) = refract_source(11, 35, w, h, &r, 130).expect("linker Rand");
        assert!(lx > 11 && ly == 35);
        // Mitte: keine Verschiebung.
        assert_eq!(refract_source(110, 35, w, h, &r, 130), None);
        // Stärke 0 oder außerhalb: nichts.
        assert_eq!(refract_source(110, 11, w, h, &r, 0), None);
        assert_eq!(refract_source(5, 35, w, h, &r, 130), None);
        // Probe bleibt im Fenster.
        let (ex, ey) = refract_source(200, 11, w, h, &r, 255).unwrap();
        assert!(ex < w && ey < h && ey >= 0);
    }
}
