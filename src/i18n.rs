//! Sprache der Oberfläche (Deutsch, Englisch, Spanisch, Französisch).
//!
//! Texte stehen direkt an der Aufrufstelle auf Deutsch und Englisch:
//! `t!("Suchen", "Search")` liefert `&'static str`, `tf!("„{q}“ suchen",
//! "Search \"{q}\"")` einen `String` (wie `format!`, auch mit eingefangenen
//! Variablen). Deutsch und Englisch sind fest eingebaut und laufen über ein
//! einzelnes Atomic. Spanisch und Französisch kommen aus `lang/es.txt` und
//! `lang/fr.txt`: `t!` schlägt den englischen Text in der Tabelle nach (fehlt
//! er, gilt Englisch). `tf!` formatiert für Spanisch/Französisch den
//! englischen Text, weil `format!` eine feste Vorlage zur Übersetzungszeit
//! braucht. Log-Zeilen (lightbar.log) bleiben deutsch.

use std::collections::HashMap;
#[cfg(not(test))]
use std::sync::atomic::AtomicU8;
#[cfg(not(test))]
use std::sync::atomic::Ordering;
#[cfg(not(test))]
use std::sync::OnceLock;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Language {
    De,
    En,
    Es,
    Fr,
}

/// Einstellung `language` in settings.txt.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LangSetting {
    /// Folgt der Windows-Anzeigesprache (Deutsch → De, Spanisch → Es,
    /// Französisch → Fr, sonst En).
    Auto,
    De,
    En,
    Es,
    Fr,
}

impl LangSetting {
    pub fn key(self) -> &'static str {
        match self {
            LangSetting::Auto => "auto",
            LangSetting::De => "de",
            LangSetting::En => "en",
            LangSetting::Es => "es",
            LangSetting::Fr => "fr",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim().to_ascii_lowercase();
        [LangSetting::Auto, LangSetting::De, LangSetting::En, LangSetting::Es, LangSetting::Fr]
            .into_iter()
            .find(|l| l.key() == s)
    }
}

// 0 = noch nicht bestimmt, 1 = De, 2 = En, 3 = Es, 4 = Fr.
#[cfg(not(test))]
static CURRENT: AtomicU8 = AtomicU8::new(0);

#[link(name = "kernel32")]
extern "system" {
    fn GetUserDefaultUILanguage() -> u16;
}

/// Windows-Anzeigesprache als Primärsprach-ID (`id & 0x3FF`).
pub fn language_from_ui_id(id: u16) -> Language {
    match id & 0x3FF {
        0x07 => Language::De,
        0x0A => Language::Es,
        0x0C => Language::Fr,
        _ => Language::En,
    }
}

/// Windows-Anzeigesprache: Deutsch → De, Spanisch → Es, Französisch → Fr,
/// sonst En.
pub fn system_language() -> Language {
    language_from_ui_id(unsafe { GetUserDefaultUILanguage() })
}

pub fn resolve(s: LangSetting) -> Language {
    match s {
        LangSetting::Auto => system_language(),
        LangSetting::De => Language::De,
        LangSetting::En => Language::En,
        LangSetting::Es => Language::Es,
        LangSetting::Fr => Language::Fr,
    }
}

// Tests: Sprache je Thread, Standard Deutsch – unabhängig von settings.txt
// und ohne dass parallele Tests sich gegenseitig umschalten.
#[cfg(test)]
thread_local! {
    static TEST_LANG: std::cell::Cell<Language> = const { std::cell::Cell::new(Language::De) };
}

/// Aktuelle Sprache; beim ersten Aufruf aus den Einstellungen bestimmt.
#[cfg(test)]
pub fn current() -> Language {
    TEST_LANG.with(|c| c.get())
}

#[cfg(test)]
pub fn set(l: Language) {
    TEST_LANG.with(|c| c.set(l));
}

#[cfg(not(test))]
pub fn current() -> Language {
    match CURRENT.load(Ordering::Relaxed) {
        1 => Language::De,
        2 => Language::En,
        3 => Language::Es,
        4 => Language::Fr,
        _ => {
            let l = resolve(crate::settings::get().language);
            set(l);
            l
        }
    }
}

#[cfg(not(test))]
pub fn set(l: Language) {
    let v = match l {
        Language::De => 1,
        Language::En => 2,
        Language::Es => 3,
        Language::Fr => 4,
    };
    CURRENT.store(v, Ordering::Relaxed);
}

/// Englische Oberfläche?
#[inline]
pub fn en() -> bool {
    current() == Language::En
}

/// Deutsche Oberfläche? (Schneller Weg in `t!`.)
#[inline]
pub fn de() -> bool {
    current() == Language::De
}

/// Spanischer Text (eingebettet in `lang/es.txt`).
#[cfg(not(test))]
static ES: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
/// Französischer Text (eingebettet in `lang/fr.txt`).
#[cfg(not(test))]
static FR: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();

/// Tabellendatei auswerten: eine Zeile `English=Übersetzung`, `#` ist Kommentar.
/// Der erste Eintrag zu einem Schlüssel gilt; leere Werte werden übersprungen.
fn parse_table(text: &'static str) -> HashMap<&'static str, &'static str> {
    let mut m = HashMap::new();
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        if !k.is_empty() && !v.is_empty() {
            m.entry(k).or_insert(v);
        }
    }
    m
}

#[cfg(not(test))]
fn table(l: Language) -> Option<&'static HashMap<&'static str, &'static str>> {
    match l {
        Language::Es => Some(ES.get_or_init(|| parse_table(include_str!("lang/es.txt")))),
        Language::Fr => Some(FR.get_or_init(|| parse_table(include_str!("lang/fr.txt")))),
        _ => None,
    }
}

#[cfg(test)]
thread_local! {
    static TEST_ES: HashMap<&'static str, &'static str> = parse_table(include_str!("lang/es.txt"));
    static TEST_FR: HashMap<&'static str, &'static str> = parse_table(include_str!("lang/fr.txt"));
}

#[cfg(test)]
fn table(l: Language) -> Option<HashMap<&'static str, &'static str>> {
    match l {
        Language::Es => Some(TEST_ES.with(|m| m.clone())),
        Language::Fr => Some(TEST_FR.with(|m| m.clone())),
        _ => None,
    }
}

/// Übersetzung eines englischen Textes für die aktuelle Sprache (Es/Fr).
/// Unbekannte Texte und Deutsch/Englisch geben den englischen Text zurück.
pub fn translate(en: &'static str) -> &'static str {
    match table(current()) {
        Some(m) => m.get(en).copied().unwrap_or(en),
        None => en,
    }
}

/// Einstellung ändern, speichern und die Sprache sofort umschalten.
/// Die Aufrufer zeichnen danach Leisten und Popups neu.
pub fn apply(s: LangSetting) {
    crate::settings::update(|x| x.language = s);
    set(resolve(s));
}

/// Paar aus deutschem und englischem Literal → `&'static str`.
/// Für Spanisch/Französisch wird der englische Text nachgeschlagen.
#[macro_export]
macro_rules! t {
    ($de:literal, $en:literal $(,)?) => {{
        if $crate::i18n::de() {
            $de
        } else if $crate::i18n::en() {
            $en
        } else {
            $crate::i18n::translate($en)
        }
    }};
}

/// Wie `format!`, mit deutscher und englischer Vorlage → `String`.
/// Spanisch/Französisch nutzen die englische Vorlage (feste `format!`-Vorlage).
#[macro_export]
macro_rules! tf {
    ($de:literal, $en:literal $(, $arg:expr)* $(,)?) => {
        if $crate::i18n::de() {
            format!($de $(, $arg)*)
        } else {
            format!($en $(, $arg)*)
        }
    };
}

#[cfg(test)]
mod tests {
    //! Prüft alle `t!`/`tf!`-Paare im Quelltext: keine leeren Texte, gleiche
    //! Platzhalter in beiden Sprachen.

    const SOURCES: &[(&str, &str)] = &[
        ("ai.rs", include_str!("ai.rs")),
        ("ai_tools.rs", include_str!("ai_tools.rs")),
        ("apps.rs", include_str!("apps.rs")),
        ("audio.rs", include_str!("audio.rs")),
        ("bar.rs", include_str!("bar.rs")),
        ("bar/appbar.rs", include_str!("bar/appbar.rs")),
        ("bar/animation.rs", include_str!("bar/animation.rs")),
        ("bar/fullscreen.rs", include_str!("bar/fullscreen.rs")),
        ("bar/uia.rs", include_str!("bar/uia.rs")),
        ("bar/wndproc.rs", include_str!("bar/wndproc.rs")),
        ("bar/apps.rs", include_str!("bar/apps.rs")),
        ("bar/layout.rs", include_str!("bar/layout.rs")),
        ("bar/menu.rs", include_str!("bar/menu.rs")),
        ("bar/monitors.rs", include_str!("bar/monitors.rs")),
        ("bar/paint.rs", include_str!("bar/paint.rs")),
        ("calendar.rs", include_str!("calendar.rs")),
        ("chat.rs", include_str!("chat.rs")),
        ("destlist.rs", include_str!("destlist.rs")),
        ("display.rs", include_str!("display.rs")),
        ("jumplist.rs", include_str!("jumplist.rs")),
        ("kbd.rs", include_str!("kbd.rs")),
        ("main.rs", include_str!("main.rs")),
        ("menus.rs", include_str!("menus.rs")),
        ("pin_icon.rs", include_str!("pin_icon.rs")),
        ("preview.rs", include_str!("preview.rs")),
        ("quick.rs", include_str!("quick.rs")),
        ("shell.rs", include_str!("shell.rs")),
        ("start.rs", include_str!("start.rs")),
        ("status.rs", include_str!("status.rs")),
        ("style.rs", include_str!("style.rs")),
        ("tray.rs", include_str!("tray.rs")),
        ("uia.rs", include_str!("uia.rs")),
        ("update.rs", include_str!("update.rs")),
        ("usage.rs", include_str!("usage.rs")),
        ("watchdog.rs", include_str!("watchdog.rs")),
    ];

    /// Liest ein Rust-Stringliteral (normal oder raw) ab `s` (nach Leerraum).
    /// Gibt (Inhalt, Rest) zurück.
    fn literal(s: &str) -> Option<(String, &str)> {
        let s = s.trim_start();
        if let Some(rest) = s.strip_prefix('r') {
            let hashes = rest.chars().take_while(|&c| c == '#').count();
            let rest = rest[hashes..].strip_prefix('"')?;
            let end = format!("\"{}", "#".repeat(hashes));
            let i = rest.find(&end)?;
            return Some((rest[..i].to_string(), &rest[i + end.len()..]));
        }
        let rest = s.strip_prefix('"')?;
        let mut out = String::new();
        let mut it = rest.char_indices();
        while let Some((i, c)) = it.next() {
            match c {
                '\\' => {
                    if let Some((_, e)) = it.next() {
                        out.push(match e {
                            'n' => '\n',
                            't' => '\t',
                            _ => e,
                        });
                    }
                }
                '"' => return Some((out, &rest[i + 1..])),
                _ => out.push(c),
            }
        }
        None
    }

    /// Platzhalter `{…}` (ohne `{{`), sortiert.
    fn placeholders(s: &str) -> Vec<String> {
        let s = s.replace("{{", "").replace("}}", "");
        let mut v: Vec<String> = s.split('{').skip(1).filter_map(|p| p.split_once('}').map(|(a, _)| a.to_string())).collect();
        v.sort();
        v
    }

    fn pairs() -> Vec<(String, String, String)> {
        let mut out = Vec::new();
        for (file, src) in SOURCES {
            for (needle, is_fmt) in [("t!(", false), ("tf!(", true)] {
                let mut rest = *src;
                while let Some(i) = rest.find(needle) {
                    // `tf!(` enthält kein `t!(` an derselben Stelle, aber `t!(`
                    // findet das Ende von `tf!(` – das Zeichen davor prüfen.
                    let before = rest[..i].chars().last();
                    rest = &rest[i + needle.len()..];
                    if !is_fmt && matches!(before, Some(c) if c.is_alphanumeric() || c == '_') {
                        continue;
                    }
                    // Makrodefinition selbst und Kommentare/Doku überspringen.
                    let Some((de, r)) = literal(rest) else { continue };
                    let Some(r) = r.trim_start().strip_prefix(',') else { continue };
                    let Some((en, r)) = literal(r) else { continue };
                    rest = r;
                    out.push((file.to_string(), de, en));
                }
            }
        }
        out
    }

    #[test]
    fn pairs_complete() {
        let all = pairs();
        assert!(all.len() > 250, "zu wenige Textpaare gefunden: {}", all.len());
        for (file, de, en) in &all {
            assert!(!de.trim().is_empty(), "{file}: leerer deutscher Text (en = {en:?})");
            assert!(!en.trim().is_empty(), "{file}: leerer englischer Text (de = {de:?})");
            assert_eq!(placeholders(de), placeholders(en), "{file}: Platzhalter verschieden: {de:?} / {en:?}");
        }
    }

    #[test]
    fn english_has_no_umlauts() {
        for (file, de, en) in pairs() {
            assert!(!en.contains(['ä', 'ö', 'ü', 'Ä', 'Ö', 'Ü', 'ß', '„']), "{file}: deutsch im englischen Text? {en:?} (de = {de:?})");
        }
    }

    #[test]
    fn spot_checks() {
        use super::*;
        let all = pairs();
        let has = |de: &str, en: &str| all.iter().any(|(_, d, e)| d == de && e == en);
        assert!(has("Lightbar beenden", "Quit Lightbar"));
        assert!(has("Task-Manager", "Task Manager"));
        assert!(has("„{raw}“ im Web suchen", "Search the web for \"{raw}\""));
        assert!(has("Kalenderwoche {}", "Week {}"));
        assert!(has("Einstellungen", "Settings"));
        set(Language::En);
        assert_eq!(t!("Suchen", "Search"), "Search");
        let q = "rust";
        assert_eq!(tf!("„{q}“ im Web suchen", "Search the web for \"{q}\""), "Search the web for \"rust\"");
        set(Language::De);
        assert_eq!(t!("Suchen", "Search"), "Suchen");
        assert_eq!(tf!("„{q}“ im Web suchen", "Search the web for \"{q}\""), "„rust“ im Web suchen");
        assert_eq!(LangSetting::parse("en"), Some(LangSetting::En));
        assert_eq!(LangSetting::parse("auto"), Some(LangSetting::Auto));
    }

    #[test]
    fn four_languages_round_trip_and_system_ids() {
        use super::*;
        for l in [LangSetting::Auto, LangSetting::De, LangSetting::En, LangSetting::Es, LangSetting::Fr] {
            assert_eq!(LangSetting::parse(l.key()), Some(l));
        }
        assert_eq!(LangSetting::parse(" ES "), Some(LangSetting::Es));
        assert_eq!(LangSetting::parse("fr"), Some(LangSetting::Fr));
        assert_eq!(LangSetting::parse("nl"), None);
        assert_eq!(language_from_ui_id(0x0407), Language::De);
        assert_eq!(language_from_ui_id(0x0C0A), Language::Es);
        assert_eq!(language_from_ui_id(0x040C), Language::Fr);
        assert_eq!(language_from_ui_id(0x0409), Language::En);
    }

    #[test]
    fn translates_and_falls_back_to_english() {
        use super::*;
        // Beispiele müssen in beiden Tabellen stehen.
        set(Language::Es);
        assert_eq!(t!("Suchen", "Search"), "Buscar");
        // Unbekannter Text → Englisch.
        assert_eq!(translate("No such string in any table"), "No such string in any table");
        set(Language::Fr);
        assert_eq!(t!("Suchen", "Search"), "Rechercher");
        // tf! fällt für Es/Fr auf die englische Vorlage zurück.
        let n = 3;
        assert_eq!(tf!("{} Dateien", "{} files", n), "3 files");
        set(Language::De);
        assert_eq!(t!("Suchen", "Search"), "Suchen");
        set(Language::En);
        assert_eq!(t!("Suchen", "Search"), "Search");
        set(Language::De);
    }

    #[test]
    fn language_tables_are_valid() {
        for (name, text) in [("es.txt", include_str!("lang/es.txt")), ("fr.txt", include_str!("lang/fr.txt"))] {
            let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
            let mut count = 0usize;
            for (n, raw) in text.lines().enumerate() {
                let line = raw.trim_end_matches('\r');
                if line.trim().is_empty() || line.starts_with('#') {
                    continue;
                }
                let Some((k, v)) = line.split_once('=') else {
                    panic!("{name}:{}: Zeile ohne '=': {line:?}", n + 1);
                };
                assert!(!k.is_empty() && !v.is_empty(), "{name}:{}: leerer Schlüssel oder Wert", n + 1);
                assert!(seen.insert(k), "{name}:{}: Schlüssel doppelt: {k:?}", n + 1);
                assert_eq!(placeholders(k), placeholders(v), "{name}:{}: Platzhalter verschieden: {k:?} / {v:?}", n + 1);
                count += 1;
            }
            assert!(count >= 20, "{name}: zu wenige Übersetzungen: {count}");
        }
    }
}
