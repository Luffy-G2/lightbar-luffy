//! Farbsätze (Paletten) für Leiste, Startseite, Menüs, Popups und Tooltips.
//!
//! Gewählt wird in `settings.txt` mit `theme=<name>`. Eine Palette setzt alle
//! Farben auf einmal; Transparenz und Unschärfe gehören nicht dazu.
//! `theme=custom` liest die Farben aus `%APPDATA%\Lightbar\theme.txt`.

use std::path::PathBuf;
use std::sync::atomic::{AtomicPtr, AtomicU8, Ordering};

use windows_sys::Win32::Foundation::COLORREF;

use crate::util::rgb;

/// Farbsatz. `Dark` ist der Standard (wie bisher).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Theme {
    Dark,
    Oled,
    Midnight,
    Nord,
    Light,
    Dracula,
    Gruvbox,
    Tokyo,
    /// Eigene Farben aus `theme.txt` (`%APPDATA%\Lightbar`).
    Custom,
}

impl Theme {
    pub const ALL: [Theme; 9] = [
        Theme::Dark,
        Theme::Oled,
        Theme::Midnight,
        Theme::Nord,
        Theme::Light,
        Theme::Dracula,
        Theme::Gruvbox,
        Theme::Tokyo,
        Theme::Custom,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Theme::Dark => "dark",
            Theme::Oled => "oled",
            Theme::Midnight => "midnight",
            Theme::Nord => "nord",
            Theme::Light => "light",
            Theme::Dracula => "dracula",
            Theme::Gruvbox => "gruvbox",
            Theme::Tokyo => "tokyo",
            Theme::Custom => "custom",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim().to_ascii_lowercase();
        Self::ALL.into_iter().find(|t| t.key() == s)
    }

    fn index(self) -> u8 {
        Self::ALL.iter().position(|&t| t == self).unwrap_or(0) as u8
    }
}

/// Alle Farben eines Farbsatzes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Palette {
    /// Grundfläche: Leiste, Startseite, Tooltip-Hintergrund.
    pub bg: COLORREF,
    /// Fußzeile der Startseite, Menüflächen.
    pub panel: COLORREF,
    /// Eingabefelder (Suche, KI-Chat).
    pub field: COLORREF,
    /// Rahmen und Trennlinien.
    pub border: COLORREF,
    /// Fläche unter der Maus.
    pub hover: COLORREF,
    /// Gedrückte/gewählte Fläche, aktiver Tab.
    pub active: COLORREF,
    /// Schwacher Text, Platzhalter, Pfeile.
    pub dim: COLORREF,
    /// Haupttext und Symbole.
    pub text: COLORREF,
    /// Zweiter Text (Untertitel, Datum).
    pub sub: COLORREF,
}

/// Farben der eingebauten Farbsätze; Index = Position in `Theme::ALL` bis
/// `LIGHT` (die eigenen Farben stehen getrennt in `CUSTOM`).
pub const PALETTES: [Palette; 8] = [
    // dark: das bisherige Windows-Dunkelgrau (Standard).
    Palette {
        bg: rgb(32, 32, 32),
        panel: rgb(36, 36, 36),
        field: rgb(28, 28, 28),
        border: rgb(50, 50, 50),
        hover: rgb(48, 48, 48),
        active: rgb(56, 56, 56),
        dim: rgb(140, 140, 140),
        text: rgb(255, 255, 255),
        sub: rgb(190, 190, 190),
    },
    // oled: echtes Schwarz für OLED-Bildschirme.
    Palette {
        bg: rgb(0, 0, 0),
        panel: rgb(10, 10, 10),
        field: rgb(8, 8, 8),
        border: rgb(38, 38, 38),
        hover: rgb(26, 26, 26),
        active: rgb(40, 40, 40),
        dim: rgb(120, 120, 120),
        text: rgb(255, 255, 255),
        sub: rgb(170, 170, 170),
    },
    // midnight: dunkles Blau.
    Palette {
        bg: rgb(16, 20, 32),
        panel: rgb(20, 25, 40),
        field: rgb(12, 16, 26),
        border: rgb(38, 46, 68),
        hover: rgb(30, 38, 58),
        active: rgb(42, 54, 84),
        dim: rgb(120, 132, 155),
        text: rgb(232, 238, 250),
        sub: rgb(160, 175, 200),
    },
    // nord: gedämpftes Blaugrau.
    Palette {
        bg: rgb(46, 52, 64),
        panel: rgb(59, 66, 82),
        field: rgb(39, 44, 55),
        border: rgb(67, 76, 94),
        hover: rgb(59, 66, 82),
        active: rgb(76, 86, 106),
        dim: rgb(130, 140, 160),
        text: rgb(236, 239, 244),
        sub: rgb(200, 208, 222),
    },
    // light: helles Grau mit dunkler Schrift.
    Palette {
        bg: rgb(243, 243, 243),
        panel: rgb(250, 250, 250),
        field: rgb(255, 255, 255),
        border: rgb(208, 208, 208),
        hover: rgb(228, 228, 228),
        active: rgb(214, 214, 214),
        dim: rgb(108, 108, 108),
        text: rgb(26, 26, 26),
        sub: rgb(80, 80, 80),
    },
    // dracula: dunkles Violett mit kräftigen Akzenten.
    Palette {
        bg: rgb(40, 42, 54),
        panel: rgb(48, 50, 64),
        field: rgb(33, 34, 44),
        border: rgb(68, 71, 90),
        hover: rgb(68, 71, 90),
        active: rgb(82, 86, 110),
        dim: rgb(145, 148, 172),
        text: rgb(248, 248, 242),
        sub: rgb(200, 202, 220),
    },
    // gruvbox: warmer dunkler Braunton.
    Palette {
        bg: rgb(40, 40, 40),
        panel: rgb(50, 48, 47),
        field: rgb(29, 32, 33),
        border: rgb(80, 73, 69),
        hover: rgb(60, 56, 54),
        active: rgb(80, 73, 69),
        dim: rgb(168, 153, 132),
        text: rgb(235, 219, 178),
        sub: rgb(213, 196, 161),
    },
    // tokyo: Tokyo Night, dunkles Nachtblau.
    Palette {
        bg: rgb(26, 27, 38),
        panel: rgb(36, 40, 59),
        field: rgb(22, 22, 30),
        border: rgb(59, 66, 97),
        hover: rgb(41, 46, 66),
        active: rgb(52, 59, 88),
        dim: rgb(122, 130, 160),
        text: rgb(192, 202, 245),
        sub: rgb(154, 165, 206),
    },
];

/// Standard für die eigenen Farben, solange keine `theme.txt` da ist oder
/// Felder fehlen (Mitternachtsblau).
const CUSTOM_DEFAULT: Palette = PALETTES[2];

/// Name der Datei für eigene Farben (`theme=custom`).
const CUSTOM_FILE: &str = "theme.txt";

/// Beschriftung der Felder in `theme.txt`, in derselben Reihenfolge wie in
/// [`Palette`].
const FIELDS: [(&str, fn(&mut Palette) -> &mut COLORREF); 9] = [
    ("bg", |p| &mut p.bg),
    ("panel", |p| &mut p.panel),
    ("field", |p| &mut p.field),
    ("border", |p| &mut p.border),
    ("hover", |p| &mut p.hover),
    ("active", |p| &mut p.active),
    ("dim", |p| &mut p.dim),
    ("text", |p| &mut p.text),
    ("sub", |p| &mut p.sub),
];

/// Aktueller Farbsatz (Index in `Theme::ALL`). 0 = `dark`.
static CURRENT: AtomicU8 = AtomicU8::new(0);

/// Eigene Palette (`theme=custom`), zuletzt geladen. Null = noch nicht geladen.
/// Geladene Paletten werden einmal geleakt, damit `pal()` sie ohne Sperre als
/// `&'static Palette` liefern kann; neu laden ersetzt nur den Zeiger.
static CUSTOM: AtomicPtr<Palette> = AtomicPtr::new(std::ptr::null_mut());

/// Farbsatz setzen (aus den Einstellungen). Bei `Custom` wird `theme.txt`
/// sofort neu gelesen.
pub fn set(t: Theme) {
    if t == Theme::Custom {
        reload_custom();
    }
    CURRENT.store(t.index(), Ordering::Relaxed);
}

/// Aktive Palette. Jede Farbabfrage geht hierüber –
/// `let p = pal();` einmal pro Zeichenaufruf holen ist günstig.
pub fn pal() -> &'static Palette {
    let i = CURRENT.load(Ordering::Relaxed) as usize % Theme::ALL.len();
    if i < PALETTES.len() {
        &PALETTES[i]
    } else {
        custom_palette()
    }
}

/// Gerade geladene eigene Palette (oder der Standard, solange keine geladen ist).
fn custom_palette() -> &'static Palette {
    let p = CUSTOM.load(Ordering::Relaxed);
    if p.is_null() {
        &CUSTOM_DEFAULT
    } else {
        // Zeiger kommt nur aus `Box::leak` in `store_custom`.
        unsafe { &*p }
    }
}

/// Eigene Palette setzen; gleich gebliebene Paletten werden nicht neu angelegt.
/// `true`, wenn sich die Palette geändert hat.
fn store_custom(p: Palette) -> bool {
    let old = CUSTOM.load(Ordering::Relaxed);
    if !old.is_null() && unsafe { *old } == p {
        return false;
    }
    let leaked: &'static Palette = Box::leak(Box::new(p));
    CUSTOM.store(leaked as *const Palette as *mut Palette, Ordering::Relaxed);
    true
}

/// Pfad der eigenen Palette (`%APPDATA%\Lightbar\theme.txt`). Fehlt die Datei,
/// wird eine Vorlage mit den Standardfarben angelegt, damit das Menü sie im
/// Editor öffnen kann.
pub fn custom_file() -> Option<PathBuf> {
    let path = crate::util::data_dir()?.join(CUSTOM_FILE);
    if !path.exists() {
        let _ = std::fs::write(&path, custom_template());
    }
    Some(path)
}

/// `theme.txt` neu lesen und die eigene Palette ersetzen. Fehlt die Datei oder
/// ist sie nicht lesbar, gelten die Standardfarben. `true`, wenn sich die
/// Palette geändert hat.
pub fn reload_custom() -> bool {
    let text = crate::util::data_dir()
        .and_then(|d| std::fs::read_to_string(d.join(CUSTOM_FILE)).ok());
    let p = match text {
        Some(t) => parse_custom(&t),
        None => CUSTOM_DEFAULT,
    };
    store_custom(p)
}

/// Vorlage für eine neue `theme.txt`.
fn custom_template() -> String {
    let mut s = String::from(
        "# Lightbar: eigene Farben (theme=custom in settings.txt).\n\
         # Farben als #rrggbb. Geänderte Datei: Leistenmenü öffnen oder 30 s warten.\n",
    );
    let p = custom_palette();
    for (name, get) in FIELDS {
        let c = *get(&mut { *p });
        s.push_str(&format!(
            "{name}=#{:02x}{:02x}{:02x}\n",
            c & 0xff,
            (c >> 8) & 0xff,
            (c >> 16) & 0xff
        ));
    }
    s
}

/// `#rrggbb` oder `rrggbb` → COLORREF.
fn parse_hex(s: &str) -> Option<COLORREF> {
    let h = s.trim().strip_prefix('#').unwrap_or(s.trim());
    if h.len() != 6 || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let v = u32::from_str_radix(h, 16).ok()?;
    Some(rgb(((v >> 16) & 0xff) as u8, ((v >> 8) & 0xff) as u8, (v & 0xff) as u8))
}

/// Text einer `theme.txt` auswerten. Unbekannte Zeilen und ungültige Farben
/// werden übersprungen; fehlende Felder kommen aus [`CUSTOM_DEFAULT`].
fn parse_custom(text: &str) -> Palette {
    let mut p = CUSTOM_DEFAULT;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        let key = k.trim().to_ascii_lowercase();
        let Some((_, get)) = FIELDS.iter().find(|(name, _)| *name == key) else { continue };
        if let Some(c) = parse_hex(v) {
            *get(&mut p) = c;
        }
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_names_round_trip() {
        for t in Theme::ALL {
            assert_eq!(Theme::parse(t.key()), Some(t));
        }
        assert_eq!(Theme::parse("  NORD "), Some(Theme::Nord));
        assert_eq!(Theme::parse("DRACULA"), Some(Theme::Dracula));
        assert_eq!(Theme::parse("custom"), Some(Theme::Custom));
        assert_eq!(Theme::parse("neon"), None);
        assert_eq!(Theme::parse(""), None);
    }

    #[test]
    fn dark_is_default_and_set_switches() {
        set(Theme::Dark);
        assert_eq!(pal().bg, rgb(32, 32, 32));
        assert_eq!(pal().text, rgb(255, 255, 255));
        set(Theme::Light);
        assert_eq!(pal().bg, rgb(243, 243, 243));
        assert_eq!(pal().text, rgb(26, 26, 26));
        // Helles Design: Text dunkler als der Grund.
        assert!(pal().text < pal().bg);
        set(Theme::Dracula);
        assert_eq!(pal().bg, rgb(40, 42, 54));
        set(Theme::Tokyo);
        assert_eq!(pal().bg, rgb(26, 27, 38));
        set(Theme::Dark);
    }

    #[test]
    fn dark_stays_first_and_custom_last() {
        assert_eq!(Theme::ALL[0], Theme::Dark);
        assert_eq!(*Theme::ALL.last().unwrap(), Theme::Custom);
        assert_eq!(PALETTES.len(), Theme::ALL.len() - 1);
        for (i, t) in Theme::ALL.iter().take(PALETTES.len()).enumerate() {
            assert_eq!(t.index() as usize, i);
        }
    }

    #[test]
    fn every_palette_has_readable_contrast() {
        // Grobe Prüfung: Text und Grund unterscheiden sich deutlich.
        let lum = |c: COLORREF| ((c & 0xff) * 3 + ((c >> 8) & 0xff) * 6 + ((c >> 16) & 0xff)) as i32;
        for p in PALETTES {
            assert!((lum(p.text) - lum(p.bg)).abs() > 400, "text vs bg too close");
            assert!((lum(p.sub) - lum(p.bg)).abs() > 150, "sub vs bg too close");
        }
    }

    #[test]
    fn hex_colors_with_and_without_hash() {
        assert_eq!(parse_hex("#112233"), Some(rgb(0x11, 0x22, 0x33)));
        assert_eq!(parse_hex("AABBCC"), Some(rgb(0xaa, 0xbb, 0xcc)));
        assert_eq!(parse_hex("  #ff8000 "), Some(rgb(0xff, 0x80, 0x00)));
        assert_eq!(parse_hex("#12345"), None);
        assert_eq!(parse_hex("#1234567"), None);
        assert_eq!(parse_hex("#gggggg"), None);
        assert_eq!(parse_hex(""), None);
        assert_eq!(parse_hex("#-12345"), None);
    }

    #[test]
    fn custom_parse_reads_fields_and_falls_back() {
        let text = "# Kommentar\n\nbg=#102030\nTEXT =  #abcdef\nunknown=#000000\nborder=notacolor\nfield=#111111\n";
        let p = parse_custom(text);
        assert_eq!(p.bg, rgb(0x10, 0x20, 0x30));
        assert_eq!(p.text, rgb(0xab, 0xcd, 0xef));
        assert_eq!(p.field, rgb(0x11, 0x11, 0x11));
        // Ungültige und fehlende Felder bleiben beim Standard.
        assert_eq!(p.border, CUSTOM_DEFAULT.border);
        assert_eq!(p.hover, CUSTOM_DEFAULT.hover);
        assert_eq!(parse_custom(""), CUSTOM_DEFAULT);
    }

    #[test]
    fn custom_store_switches_palette_without_changing_current() {
        let p = parse_custom("bg=#010203\ntext=#fefefe\n");
        store_custom(p);
        assert_eq!(custom_palette().bg, rgb(1, 2, 3));
        assert_eq!(custom_palette().text, rgb(0xfe, 0xfe, 0xfe));
        // Andere Farbsätze bleiben unberührt.
        assert_eq!(PALETTES[0].bg, rgb(32, 32, 32));
        // Zurücksetzen auf den Standard für andere Tests.
        store_custom(CUSTOM_DEFAULT);
        assert_eq!(custom_palette(), &CUSTOM_DEFAULT);
    }

    #[test]
    fn template_contains_all_fields_as_hex() {
        let t = custom_template();
        for (name, _) in FIELDS {
            assert!(t.contains(&format!("{name}=#")), "missing {name}");
        }
        // Die Vorlage lässt sich wieder einlesen und ergibt die Standardfarben.
        assert_eq!(parse_custom(&t), CUSTOM_DEFAULT);
    }
}
