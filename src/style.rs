//! Stil-Vorlagen der Leiste: klassisch, Glas und dunkle Pillen.
//!
//! Eine Vorlage setzt Theme, Durchsichtigkeit, Unschärfe, Dock-Dunkelheit,
//! Dock-Länge und den Stil selbst. `Classic` ist der Standard: das bisherige
//! Aussehen. `Glass` und `DarkPills` zeichnen drei Pillen (Start/Suche,
//! App-Symbole, Systembereich), runde Symbol-Kacheln, Glanz oben und einen
//! hellen Rand. Die Vorlage selbst wird als `style=` in settings.txt gemerkt.

use crate::theme::Theme;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StylePreset {
    /// Bisheriges Aussehen: zwei Pillen, keine Extras.
    Classic,
    /// Klares Glas: helle linke Pille, weicher Rand, Desktop scheint durch.
    Glass,
    /// Dunkle Glas-Pillen mit Glanz oben und hellem Rand.
    DarkPills,
}

/// Werte, die eine Vorlage in den Einstellungen setzt.
#[derive(Debug, PartialEq, Eq)]
pub struct PresetValues {
    pub theme: Theme,
    pub transparency: u8,
    pub blur: u8,
    pub dock_dark: u8,
    pub dock_len: u8,
}

impl StylePreset {
    pub const ALL: [StylePreset; 3] = [StylePreset::Classic, StylePreset::Glass, StylePreset::DarkPills];

    pub fn key(self) -> &'static str {
        match self {
            StylePreset::Classic => "classic",
            StylePreset::Glass => "glass",
            StylePreset::DarkPills => "pills",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim().to_ascii_lowercase();
        Self::ALL.into_iter().find(|p| p.key() == s)
    }

    /// Zeichnet die Leiste drei Pillen, runde Kacheln und Glanz/Rand?
    pub fn pills(self) -> bool {
        self != StylePreset::Classic
    }

    /// Glanz oben in den Pillen (0..255, 0 = keiner).
    pub fn gloss(self) -> u8 {
        match self {
            StylePreset::Classic => 0,
            StylePreset::Glass => 30,
            StylePreset::DarkPills => 100,
        }
    }

    /// Heller Rand der Pillen (0..255, 0 = keiner).
    pub fn rim(self) -> u8 {
        match self {
            StylePreset::Classic => 0,
            StylePreset::Glass => 200,
            StylePreset::DarkPills => 165,
        }
    }

    /// Aufhellung der linken Pille (Start + Suche), 0..255.
    pub fn light_left(self) -> u8 {
        match self {
            StylePreset::Classic => 0,
            StylePreset::Glass => 8,
            StylePreset::DarkPills => 0,
        }
    }

    /// Lichtbrechung am Pillenrand (0..255, 0 = keine): der Hintergrund wird
    /// nahe dem Rand zum Pilleninneren hin verschoben (Linseneffekt).
    pub fn refract(self) -> u8 {
        match self {
            StylePreset::Classic => 0,
            StylePreset::Glass => 130,
            StylePreset::DarkPills => 95,
        }
    }
}

/// Einstellungen, die eine Vorlage setzt.
pub fn values(p: StylePreset) -> PresetValues {
    match p {
        StylePreset::Classic => PresetValues { theme: Theme::Dark, transparency: 0, blur: 40, dock_dark: 70, dock_len: 20 },
        StylePreset::Glass => PresetValues { theme: Theme::Midnight, transparency: 82, blur: 65, dock_dark: 30, dock_len: 22 },
        StylePreset::DarkPills => PresetValues { theme: Theme::Oled, transparency: 100, blur: 80, dock_dark: 90, dock_len: 18 },
    }
}

/// Vorlage anwenden: Werte in die Einstellungen schreiben (sofort gespeichert).
pub fn apply(p: StylePreset) {
    let v = values(p);
    crate::settings::update(|s| {
        s.theme = v.theme;
        s.transparency = v.transparency;
        s.blur = v.blur;
        s.dock_dark = v.dock_dark;
        s.dock_len = v.dock_len;
        s.style = p;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip_and_fallback() {
        for p in StylePreset::ALL {
            assert_eq!(StylePreset::parse(p.key()), Some(p));
        }
        assert_eq!(StylePreset::parse("  GLASS "), Some(StylePreset::Glass));
        assert_eq!(StylePreset::parse("pills"), Some(StylePreset::DarkPills));
        assert_eq!(StylePreset::parse("neon"), None);
        assert_eq!(StylePreset::parse(""), None);
    }

    #[test]
    fn classic_has_no_extras_and_new_looks_do() {
        assert!(!StylePreset::Classic.pills());
        assert_eq!((StylePreset::Classic.gloss(), StylePreset::Classic.rim(), StylePreset::Classic.light_left()), (0, 0, 0));
        assert_eq!(StylePreset::Classic.refract(), 0);
        for p in [StylePreset::Glass, StylePreset::DarkPills] {
            assert!(p.pills(), "{p:?}");
            assert!(p.gloss() > 0 && p.rim() > 0 && p.refract() > 0, "{p:?}");
        }
        // Nur das Glas-Aussehen hellt die linke Pille auf.
        assert!(StylePreset::Glass.light_left() > 0);
        assert_eq!(StylePreset::DarkPills.light_left(), 0);
    }

    #[test]
    fn preset_values_fit_the_look() {
        let c = values(StylePreset::Classic);
        assert_eq!((c.transparency, c.blur, c.dock_dark, c.dock_len), (0, 40, 70, 20));
        assert_eq!(c.theme, Theme::Dark);
        let g = values(StylePreset::Glass);
        assert_eq!(g.theme, Theme::Midnight);
        assert!(g.transparency > 0 && g.transparency < 100 && g.dock_dark <= 40, "Glas bleibt klar");
        let d = values(StylePreset::DarkPills);
        assert_eq!(d.theme, Theme::Oled);
        assert_eq!(d.transparency, 100);
        assert!(d.dock_dark >= 80 && d.dock_dark <= 100, "dunkle Pillen");
        for v in [&c, &g, &d] {
            assert!(v.dock_len <= crate::glass::DOCK_MAX_LEN);
        }
    }
}
