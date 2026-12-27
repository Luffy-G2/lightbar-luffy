//! Farbsätze (Paletten) für Leiste, Startseite, Menüs, Popups und Tooltips.
//!
//! Gewählt wird in `settings.txt` mit `theme=<name>`. Eine Palette setzt alle
//! Farben auf einmal; Transparenz und Unschärfe gehören nicht dazu.

use std::sync::atomic::{AtomicU8, Ordering};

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
}

impl Theme {
    pub const ALL: [Theme; 5] = [Theme::Dark, Theme::Oled, Theme::Midnight, Theme::Nord, Theme::Light];

    pub fn key(self) -> &'static str {
        match self {
            Theme::Dark => "dark",
            Theme::Oled => "oled",
            Theme::Midnight => "midnight",
            Theme::Nord => "nord",
            Theme::Light => "light",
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
#[derive(Clone, Copy)]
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

pub const PALETTES: [Palette; 5] = [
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
];

/// Aktueller Farbsatz (Index in `PALETTES`). 0 = `dark`.
static CURRENT: AtomicU8 = AtomicU8::new(0);

/// Farbsatz setzen (aus den Einstellungen).
pub fn set(t: Theme) {
    CURRENT.store(t.index(), Ordering::Relaxed);
}

/// Aktive Palette. Jede Farbabfrage geht hierüber –
/// `let p = pal();` einmal pro Zeichenaufruf holen ist günstig.
pub fn pal() -> &'static Palette {
    &PALETTES[CURRENT.load(Ordering::Relaxed) as usize % PALETTES.len()]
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
        set(Theme::Dark);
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
}
