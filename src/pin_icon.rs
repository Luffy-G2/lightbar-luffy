//! Eigene Symbole für angeheftete Apps (`pin_icons.txt`).
//!
//! Datei: `%APPDATA%\Lightbar\pin_icons.txt`, eine Zeile je Anheftung:
//! `<Anheft-Schlüssel>\t<absoluter Pfad zu .ico oder .bmp>`. Der Schlüssel ist
//! der Anheft-Eintrag (der `slot` einer Gruppe). Fehlt die Datei, gilt überall
//! das normale App-Symbol. Die Symbole werden je (Schlüssel, Pfad, Größe,
//! Zeitstempel) zwischengespeichert; `load_icon` gibt eine Kopie zurück, die
//! der Aufrufer mit `DestroyIcon` freigeben darf.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering};

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject, HBITMAP, HGDIOBJ};
use windows_sys::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CopyIcon, CreateIconIndirect, DestroyIcon, LoadImageW, HICON, ICONINFO, IMAGE_BITMAP, IMAGE_ICON, LR_LOADFROMFILE,
};

use crate::util::{data_dir, log, w16};

/// Dateiname im Datenordner.
const FILE: &str = "pin_icons.txt";
const MAX_PATH_CHARS: usize = 1024;

fn store_path() -> Option<PathBuf> {
    Some(data_dir()?.join(FILE))
}

/// Nur `.ico` und `.bmp`, absolut.
fn valid_path(p: &Path) -> bool {
    let ext = p.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase());
    matches!(ext.as_deref(), Some("ico") | Some("bmp")) && p.is_absolute()
}

/// Pfad für einen Schlüssel aus dem Dateitext (case-insensitiv, letzter gewinnt).
fn find_path(text: &str, key: &str) -> Option<PathBuf> {
    let mut out = None;
    for line in text.lines() {
        let Some((k, v)) = line.split_once('\t') else { continue };
        let (k, v) = (k.trim(), v.trim());
        if k.is_empty() || v.is_empty() || !k.eq_ignore_ascii_case(key) {
            continue;
        }
        let p = PathBuf::from(v);
        if valid_path(&p) {
            out = Some(p);
        }
    }
    out
}

/// Einträge einer Datei als `(Schlüssel, Pfad)` in Reihenfolge (ohne doppelte
/// Schlüssel, letzter gewinnt).
fn parse_store(text: &str) -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = Vec::new();
    for line in text.lines() {
        let Some((k, v)) = line.split_once('\t') else { continue };
        let (k, v) = (k.trim(), v.trim());
        if k.is_empty() || k.contains(['\r', '\n']) {
            continue;
        }
        let p = PathBuf::from(v);
        if v.is_empty() || !valid_path(&p) {
            continue;
        }
        out.retain(|(e, _)| !e.eq_ignore_ascii_case(k));
        out.push((k.to_string(), p));
    }
    out
}

fn format_store(entries: &[(String, PathBuf)]) -> String {
    let mut text = String::new();
    for (k, p) in entries {
        if k.is_empty() || k.contains(['\t', '\r', '\n']) || !valid_path(p) {
            continue;
        }
        text.push_str(k);
        text.push('\t');
        text.push_str(&p.to_string_lossy());
        text.push('\n');
    }
    text
}

fn read_text() -> String {
    store_path().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default()
}

fn save_entries(entries: &[(String, PathBuf)]) -> bool {
    let Some(path) = store_path() else { return false };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let text = format_store(entries);
    match crate::util::write_atomic(&path, text.as_bytes()) {
        Ok(()) => true,
        Err(e) => {
            log(&format!("Eigene Symbole speichern fehlgeschlagen: {e}"));
            false
        }
    }
}

/// Eigenes Symbol für diesen Anheft-Schlüssel (`slot`), falls gesetzt und die
/// Datei noch da ist.
pub fn path_for(key: &str) -> Option<PathBuf> {
    let p = find_path(&read_text(), key)?;
    p.is_file().then_some(p)
}

/// Ist für diesen Schlüssel ein eigenes Symbol gesetzt?
pub fn has(key: &str) -> bool {
    path_for(key).is_some()
}

/// Eigenes Symbol setzen. `false` bei ungültiger Datei (nur `.ico`/`.bmp`,
/// absolut, vorhanden) oder Schreibfehler.
pub fn set(key: &str, path: &Path) -> bool {
    let key = key.trim();
    if key.is_empty() || key.contains(['\t', '\r', '\n']) || !valid_path(path) || !path.is_file() {
        return false;
    }
    let mut entries = parse_store(&read_text());
    entries.retain(|(k, _)| !k.eq_ignore_ascii_case(key));
    entries.push((key.to_string(), path.to_path_buf()));
    let ok = save_entries(&entries);
    if ok {
        invalidate(key);
    }
    ok
}

/// Eigenes Symbol entfernen. `true`, wenn ein Eintrag gelöscht wurde.
pub fn clear(key: &str) -> bool {
    let mut entries = parse_store(&read_text());
    let before = entries.len();
    entries.retain(|(k, _)| !k.eq_ignore_ascii_case(key));
    if entries.len() == before {
        return false;
    }
    let ok = save_entries(&entries);
    if ok {
        invalidate(key);
    }
    ok
}

// ------------------------------------------------------------- Symbol-Cache

struct Entry {
    key: String,
    path: PathBuf,
    stamp: (u64, u128),
    size: i32,
    master: HICON,
}

thread_local! {
    /// Zwischengespeicherte Originalsymbole (nie an die Leiste herausgegeben –
    /// die bekommt immer eine Kopie).
    static CACHE: RefCell<Vec<Entry>> = const { RefCell::new(Vec::new()) };
}

fn stamp_of(p: &Path) -> (u64, u128) {
    match std::fs::metadata(p) {
        Ok(m) => (
            m.len(),
            m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis()).unwrap_or(0),
        ),
        Err(_) => (0, 0),
    }
}

/// Zwischengespeicherte Symbole für diesen Schlüssel verwerfen.
pub fn invalidate(key: &str) {
    CACHE.with(|c| {
        let mut v = c.borrow_mut();
        let mut keep = Vec::with_capacity(v.len());
        for e in v.drain(..) {
            if e.key.eq_ignore_ascii_case(key) {
                unsafe { DestroyIcon(e.master) };
            } else {
                keep.push(e);
            }
        }
        *v = keep;
    });
}

/// Symbol aus einer Datei laden (ICO direkt, BMP in ein Symbol umwandeln).
unsafe fn load_master(path: &Path, size: i32) -> Option<HICON> {
    let size = size.clamp(8, 256);
    let wide = w16(&path.to_string_lossy());
    let ext = path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase());
    if ext.as_deref() == Some("ico") {
        let h = LoadImageW(null_mut(), wide.as_ptr(), IMAGE_ICON, size, size, LR_LOADFROMFILE);
        return (!h.is_null()).then_some(h as HICON);
    }
    if ext.as_deref() == Some("bmp") {
        let h = LoadImageW(null_mut(), wide.as_ptr(), IMAGE_BITMAP, size, size, LR_LOADFROMFILE);
        if h.is_null() {
            return None;
        }
        let bmp = h as HBITMAP;
        // AND-Maske: alle Bits 0 = Farbsymbol deckend. Farb-Bitmap ist das
        // geladene BMP, auf die gewünschte Größe skaliert.
        let mask_bits = vec![0u8; (((size as usize) + 15) / 16 * 2) * size as usize];
        let mask = CreateBitmap(size, size, 1, 1, mask_bits.as_ptr() as *const _);
        let mut icon: HICON = null_mut();
        if !mask.is_null() {
            let ii = ICONINFO { fIcon: 1, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: bmp };
            icon = CreateIconIndirect(&ii);
            DeleteObject(mask as HGDIOBJ);
        }
        DeleteObject(bmp as HGDIOBJ);
        return (!icon.is_null()).then_some(icon);
    }
    None
}

/// Eigenes Symbol für `key` in `size` Pixeln. Gibt eine **Kopie** zurück (mit
/// `DestroyIcon` freigeben wie jedes andere Symbol der Leiste) oder `None`,
/// wenn kein eigenes Symbol gesetzt oder die Datei nicht lesbar ist.
pub fn load_icon(key: &str, size: i32) -> Option<HICON> {
    let size = size.clamp(8, 256);
    let path = path_for(key)?;
    let stamp = stamp_of(&path);
    let cached = CACHE.with(|c| {
        let v = c.borrow();
        v.iter().find(|e| e.key.eq_ignore_ascii_case(key) && e.path == path && e.size == size && e.stamp == stamp).map(|e| e.master)
    });
    let master = match cached {
        Some(m) if !m.is_null() => m,
        _ => {
            invalidate(key);
            let m = unsafe { load_master(&path, size) }?;
            CACHE.with(|c| {
                c.borrow_mut().push(Entry { key: key.to_string(), path: path.clone(), stamp, size, master: m });
            });
            m
        }
    };
    let copy = unsafe { CopyIcon(master) };
    (!copy.is_null()).then_some(copy)
}

// ------------------------------------------------------------- Dateiauswahl

static PICKING: AtomicBool = AtomicBool::new(false);

/// Dateiauswahl für ein eigenes Symbol (`.ico` oder `.bmp`). `None` bei Abbruch.
pub unsafe fn pick(hwnd: HWND) -> Option<PathBuf> {
    if PICKING.swap(true, Ordering::SeqCst) {
        return None;
    }
    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            PICKING.store(false, Ordering::SeqCst);
        }
    }
    let _guard = Guard;
    // Filter: Paare aus Beschreibung und Muster, doppelt NUL am Ende.
    let filter: Vec<u16> = "Icons (*.ico;*.bmp)\0*.ico;*.bmp\0All files (*.*)\0*.*\0\0".encode_utf16().collect();
    let title = w16("Choose icon");
    let mut buf = vec![0u16; MAX_PATH_CHARS];
    let mut ofn: OPENFILENAMEW = std::mem::zeroed();
    ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = hwnd;
    ofn.lpstrFilter = filter.as_ptr();
    ofn.lpstrFile = buf.as_mut_ptr();
    ofn.nMaxFile = buf.len() as u32;
    ofn.lpstrTitle = title.as_ptr();
    ofn.Flags = OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;
    if GetOpenFileNameW(&mut ofn) == 0 {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let p = PathBuf::from(String::from_utf16_lossy(&buf[..len]));
    (valid_path(&p) && p.is_file()).then_some(p)
}

/// Nur für Tests/Diagnose: Schlüssel gilt als gültig?
#[allow(dead_code)]
fn valid_key(key: &str) -> bool {
    !key.trim().is_empty() && !key.contains(['\t', '\r', '\n'])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_round_trip_and_lookup() {
        let a = r"C:\icons\notepad.ico";
        let b = r"D:\pics\game.bmp";
        let entries = vec![("exe:c:\\windows\\notepad.exe".to_string(), PathBuf::from(a)), ("aumid:App!Main".to_string(), PathBuf::from(b))];
        let text = format_store(&entries);
        assert_eq!(parse_store(&text), entries);
        assert_eq!(find_path(&text, "AUMID:app!main").as_deref(), Some(Path::new(b)));
        assert_eq!(find_path(&text, "exe:c:\\windows\\notepad.exe").as_deref(), Some(Path::new(a)));
        assert_eq!(find_path(&text, "exe:c:\\other.exe"), None);
    }

    #[test]
    fn invalid_lines_are_ignored_and_last_wins() {
        let text = "a\tC:\\x\\one.ico\nbad line\nb\tC:\\x\\two.png\nc\trelative.ico\na\tC:\\x\\three.bmp\nd\tC:\\x\\four.ICO\n";
        let entries = parse_store(text);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0], ("a".to_string(), PathBuf::from(r"C:\x\three.bmp")));
        assert_eq!(entries[1], ("d".to_string(), PathBuf::from(r"C:\x\four.ICO")));
        assert_eq!(find_path(text, "b"), None);
        assert_eq!(find_path(text, "c"), None);
        assert_eq!(find_path(text, "d").as_deref(), Some(Path::new(r"C:\x\four.ICO")));
    }

    #[test]
    fn path_validation() {
        assert!(valid_path(Path::new(r"C:\icons\a.ico")));
        assert!(valid_path(Path::new(r"C:\icons\A.BMP")));
        assert!(!valid_path(Path::new(r"C:\icons\a.png")));
        assert!(!valid_path(Path::new(r"C:\icons\a")));
        assert!(!valid_path(Path::new(r"relative\a.ico")));
        assert!(valid_key("exe:c:\\windows\\notepad.exe"));
        assert!(!valid_key("  "));
        assert!(!valid_key("a\tb"));
    }

    #[test]
    fn formatting_drops_bad_entries() {
        let entries = vec![
            ("ok".to_string(), PathBuf::from(r"C:\x\a.ico")),
            ("bad".to_string(), PathBuf::from(r"C:\x\a.png")),
            ("".to_string(), PathBuf::from(r"C:\x\b.ico")),
        ];
        assert_eq!(format_store(&entries), "ok\tC:\\x\\a.ico\n");
    }
}
