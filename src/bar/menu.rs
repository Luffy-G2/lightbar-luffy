//! Aus `bar.rs` ausgelagert: Kontextmenüs der Leiste (Taskleiste, Apps, Status, Uhr, Größe).

use std::ptr::null;
use std::sync::atomic::Ordering;


use crate::menus::{self, Item};
use crate::settings::BarSize;
use crate::glass;
use super::*;

/// Was hinter einem Sprunglisten-Eintrag im Menü steckt.
pub(super) enum JumpAction<'a> {
    Dest(&'a crate::destlist::Dest),
    Entry(&'a crate::jumplist::Entry),
}

/// Abschnitte ins Menü: Überschrift, Einträge (IDs ab 100 in der Reihenfolge
/// von `actions`/`labels`), Trennlinie danach.
pub(super) fn push_sections<'a>(items: &mut Vec<Item<'a>>, sections: &'a [crate::jumplist::Section], labels: &'a [String]) {
    use crate::jumplist::{Known, Section};
    let mut n = 0;
    for s in sections {
        let (title, seps): (&str, Vec<bool>) = match s {
            Section::Dests(k, l) => (
                match k {
                    Known::Pinned => t!("Angeheftet", "Pinned"),
                    Known::Recent => t!("Zuletzt verwendet", "Recent"),
                    Known::Frequent => t!("Häufig", "Frequent"),
                },
                vec![false; l.len()],
            ),
            Section::Custom(name, l) => (name.as_str(), l.iter().map(|e| e.title.is_empty()).collect()),
            Section::Tasks(l) => (t!("Aufgaben", "Tasks"), l.iter().map(|e| e.title.is_empty()).collect()),
        };
        items.push(Item::Label(title));
        for sep in seps {
            if sep {
                items.push(Item::Sep);
            } else {
                items.push(Item::Cmd(100 + n, &labels[n]));
            }
            n += 1;
        }
        items.push(Item::Sep);
    }
}

/// Alle Einträge der Abschnitte in Menü-Reihenfolge (Index = ID - 100).
pub(super) fn jump_actions(sections: &[crate::jumplist::Section]) -> Vec<(JumpAction<'_>, String)> {
    use crate::jumplist::Section;
    let mut out = Vec::new();
    for s in sections {
        match s {
            Section::Dests(_, l) => out.extend(l.iter().map(|d| (JumpAction::Dest(d), shorten(&d.name, 48)))),
            Section::Custom(_, l) | Section::Tasks(l) => out.extend(l.iter().map(|e| (JumpAction::Entry(e), shorten(&e.title, 48)))),
        }
    }
    out
}

pub(super) unsafe fn task_menu(hwnd: HWND, g: Group) {
    let name = group_name(&g);
    let title = match g.windows.as_slice() {
        [h] => window_title(*h),
        _ => String::new(),
    };
    let pin = pin_of(&g);
    let pinned = pin.is_some();
    // Sprungliste wie bei Windows: Angeheftet, Kategorien der App (Zuletzt
    // verwendet/Häufig/eigene), Aufgaben. Im Präsentationsmodus nur Aufgaben –
    // der Rest enthält oft Persönliches.
    let sections = crate::jumplist::sections(&app_ids_of(&g), crate::settings::get().presentation);
    let actions = jump_actions(&sections);
    let labels: Vec<String> = actions.iter().map(|(_, l)| l.clone()).collect();
    let mut items = Vec::new();
    push_sections(&mut items, &sections, &labels);
    if !title.is_empty() && title != name {
        items.push(Item::Label(&title));
        items.push(Item::Sep);
    }
    items.push(Item::Cmd(1, &name));
    if !g.key.starts_with("hwnd:") {
        items.push(Item::Cmd(2, if pinned { t!("Von Taskleiste lösen", "Unpin from taskbar") } else { t!("An Taskleiste anheften", "Pin to taskbar") }));
    }
    if pinned {
        items.push(Item::Cmd(4, t!("Icon wählen …", "Choose icon …")));
        if crate::pin_icon::has(&g.slot) {
            items.push(Item::Cmd(5, t!("Icon zurücksetzen", "Reset icon")));
        }
    }
    match g.windows.len() {
        0 => {}
        1 => {
            items.push(Item::Sep);
            items.push(Item::Cmd(3, t!("Fenster schließen", "Close window")));
        }
        _ => {
            items.push(Item::Sep);
            items.push(Item::Cmd(3, t!("Alle Fenster schließen", "Close all windows")));
        }
    }
    match menus::popup(hwnd, &items) {
        1 => launch(&g),
        2 => match pin {
            Some(p) => toggle_key(&p, None, None),
            None => toggle_key(&pin_key_for(&g.key, g.exe.as_deref()), pin_hint_for(&g), Some(&g.slot)),
        },
        id @ 100..=999 => match actions.get(id - 100) {
            Some((JumpAction::Dest(d), _)) => crate::destlist::open(d),
            Some((JumpAction::Entry(e), _)) => crate::jumplist::launch(e),
            None => {}
        },
        3 => {
            for &w in &g.windows {
                PostMessageW(w, WM_CLOSE, 0, 0);
            }
        }
        4 => {
            if let Some(p) = crate::pin_icon::pick(hwnd) {
                if crate::pin_icon::set(&g.slot, &p) {
                    crate::bar::refresh_icons();
                }
            }
        }
        5 => {
            if crate::pin_icon::clear(&g.slot) {
                crate::bar::refresh_icons();
            }
        }
        _ => {}
    }
}

/// "…"-Knopf: die Apps, für die in der Leiste kein Platz ist, als Liste.
pub(super) unsafe fn more_menu(hwnd: HWND) {
    let Some((l, _)) = current_layout(hwnd) else { return };
    let hidden: Vec<Group> = with(|s| s.groups.iter().skip(l.tasks.len()).cloned().collect()).unwrap_or_default();
    let names: Vec<String> = hidden.iter().map(|g| shorten(&group_name(g), 60)).collect();
    let items: Vec<Item> = names.iter().enumerate().map(|(n, name)| Item::Cmd(n + 1, name)).collect();
    let id = menus::popup(hwnd, &items);
    if let Some(g) = id.checked_sub(1).and_then(|n| hidden.get(n)) {
        click_group(g);
    }
}

/// Menü-IDs der Bildschirm-Auswahl (eine pro Bildschirm).
pub(super) const MONITOR_IDS: usize = 50;
/// Menü-IDs der Farbsätze (Index in `Theme::ALL`) und der durchsichtige Leiste.
pub(super) const ID_THEME: usize = 130;
pub(super) const ID_TRANSPARENCY: usize = 30;
pub(super) const ID_BLUR: usize = 31;
pub(super) const ID_DOCK_DARK: usize = 32;
pub(super) const ID_DOCK_LEN: usize = 33;
/// Menü-IDs der Stil-Vorlagen (Index in `StylePreset::ALL`) und der Update-Prüfung.
pub(super) const ID_STYLE: usize = 140;
pub(super) const ID_THEME_FILE: usize = 139;
pub(super) const ID_UPDATE: usize = 150;

pub(super) fn style_label(p: crate::style::StylePreset) -> &'static str {
    use crate::style::StylePreset;
    match p {
        StylePreset::Classic => t!("Klassisch", "Classic"),
        StylePreset::Glass => t!("Glas", "Glass"),
        StylePreset::DarkPills => t!("Dunkle Pillen", "Dark pills"),
    }
}

pub(super) fn theme_label(t: crate::theme::Theme) -> &'static str {
    use crate::theme::Theme;
    match t {
        Theme::Dark => t!("Dunkel", "Dark"),
        Theme::Oled => t!("Schwarz (OLED)", "Black (OLED)"),
        Theme::Midnight => t!("Mitternacht", "Midnight"),
        Theme::Nord => "Nord",
        Theme::Light => t!("Hell", "Light"),
        Theme::Dracula => "Dracula",
        Theme::Gruvbox => "Gruvbox",
        Theme::Tokyo => t!("Tokyo Night", "Tokyo Night"),
        Theme::Custom => t!("Eigenes (theme.txt)", "Custom (theme.txt)"),
    }
}

pub(super) unsafe fn bar_menu(hwnd: HWND) {
    manual_edits();
    use crate::i18n::LangSetting;
    use crate::settings::{GlowStyle, StartLogo};
    let s = crate::settings::get();
    let glow = |id, label, style| Item::Check(id, label, s.glow == style);
    // Bildschirme: Hauptbildschirm hat immer eine Leiste; die übrigen einzeln
    // wählbar, dazu die Regel für weitere (anfangs wie in Windows eingestellt).
    let monitors = crate::display::list();
    let mut screens: Vec<Item> = monitors
        .iter()
        .enumerate()
        .map(|(n, m)| if m.primary { Item::Label(&m.label) } else { Item::Check(MONITOR_IDS + n, &m.label, crate::display::wanted(m)) })
        .collect();
    screens.push(Item::Sep);
    screens.push(Item::Check(19, t!("Auf weiteren Bildschirmen anzeigen", "Show on additional displays"), crate::display::new_monitors()));
    let secondary = hwnd != self::hwnd();
    let last = if secondary { Item::Cmd(20, t!("Auf diesem Bildschirm ausblenden", "Hide on this display")) } else { Item::Cmd(3, t!("Lightbar beenden", "Quit Lightbar")) };
    // Update-Prüfung: neuer luffy-Tag -> anklickbarer Link, sonst Hinweis.
    let update_state = crate::update::state();
    let update_label: String = match &update_state {
        crate::update::State::Newer { tag, .. } => tf!("Update verfügbar: {}", "Update available: {}", tag),
        crate::update::State::Checking => t!("Update-Prüfung läuft …", "Checking for updates …").to_string(),
        crate::update::State::Current(tag) => tf!("Lightbar ist aktuell ({})", "Lightbar is up to date ({})", tag),
        crate::update::State::Unknown | crate::update::State::Failed => t!("Nach Updates suchen", "Check for updates").to_string(),
    };
    let update_clickable = matches!(update_state, crate::update::State::Newer { .. } | crate::update::State::Unknown | crate::update::State::Failed);
    let update_item = if update_clickable { Item::Cmd(ID_UPDATE, &update_label) } else { Item::Label(&update_label) };
    // Vorschau: beim Ziehen am Regler ändert sich die Leiste sofort.
    let live = |id: usize, v: u8| match id {
        ID_TRANSPARENCY => preview_transparency(v),
        ID_BLUR => preview_blur(v),
        ID_DOCK_DARK => preview_dock_dark(v),
        ID_DOCK_LEN => preview_dock_len(v),
        _ => {}
    };
    let id = menus::popup_with(
        hwnd,
        &[
            Item::Cmd(1, t!("Task-Manager", "Task Manager")),
            Item::Cmd(2, t!("Taskleisteneinstellungen", "Taskbar settings")),
            Item::Sep,
            Item::Sub(
                t!("Leuchtrand", "Glow edge"),
                vec![
                    glow(10, "Aurora", GlowStyle::Aurora),
                    glow(11, t!("Akzentfarbe", "Accent color"), GlowStyle::Accent),
                    glow(12, "Neon", GlowStyle::Neon),
                    Item::Sep,
                    glow(13, t!("Aus", "Off"), GlowStyle::Off),
                ],
            ),
            Item::Sub(
                t!("Startsymbol", "Start button"),
                vec![
                    Item::Check(16, "Orb", s.start_logo == StartLogo::Orb),
                    Item::Check(17, t!("Windows-Logo", "Windows logo"), s.start_logo == StartLogo::Windows),
                    Item::Check(21, "Tux", s.start_logo == StartLogo::Tux),
                ],
            ),
            Item::Sub(t!("Startmenü", "Start menu"), vec![Item::Check(22, t!("Profilbild anzeigen", "Show profile picture"), s.start_avatar)]),
            Item::Sub(t!("Größe", "Size"), size_items(&s)),
            Item::Sub(t!("Uhr", "Clock"), clock_items(&s)),
            Item::Sub(
                t!("Farbsatz", "Theme"),
                crate::theme::Theme::ALL
                    .iter()
                    .enumerate()
                    .map(|(n, &th)| Item::Check(ID_THEME + n, theme_label(th), s.theme == th))
                    .chain([Item::Sep, Item::Cmd(ID_THEME_FILE, t!("Eigenes Thema bearbeiten (theme.txt)", "Edit custom theme (theme.txt)"))])
                    .collect(),
            ),
            Item::Sub(
                t!("Stil", "Style"),
                crate::style::StylePreset::ALL.iter().enumerate().map(|(n, &p)| Item::Check(ID_STYLE + n, style_label(p), s.style == p)).collect(),
            ),
            // Abschnitt: durchsichtige Leiste und ihre Glas-Pillen ("Docks").
            Item::Sep,
            Item::Sub(
                t!("Durchsichtige Leiste", "Transparent bar"),
                vec![Item::Slider(ID_TRANSPARENCY, t!("Durchsichtigkeit", "Transparency"), s.transparency, 100)],
            ),
            Item::Sub(
                "Dock",
                vec![
                    Item::Slider(ID_BLUR, t!("Unschärfe", "Blur"), s.blur, 100),
                    Item::Sep,
                    Item::Slider(ID_DOCK_DARK, t!("Dunkelheit", "Darkness"), s.dock_dark, 100),
                    Item::Slider(ID_DOCK_LEN, t!("Länge", "Length"), s.dock_len, glass::DOCK_MAX_LEN),
                ],
            ),
            // Abschnitt: Anzeige-Optionen der Leiste.
            Item::Sep,
            Item::Check(23, t!("Suche anzeigen", "Show search"), s.taskbar_search && crate::display::search_mode() > 0),
            Item::Check(24, t!("Aufgabenansicht anzeigen", "Show Task view"), crate::display::task_view_button()),
            Item::Check(29, t!("Automatisch ausblenden", "Auto-hide"), autohide_on()),
            Item::Check(28, t!("Eingabesprache anzeigen", "Show input language"), s.input_lang),
            Item::Check(15, t!("Claude/Codex-Usage anzeigen", "Show Claude/Codex usage"), s.show_usage),
            Item::Check(5, t!("Tray-Icons in Akzentfarbe", "Tray icons in accent color"), s.mono_tray),
            Item::Check(18, t!("Präsentationsmodus", "Presentation mode"), s.presentation),
            Item::Sep,
            Item::Sub(t!("Bildschirme", "Displays"), screens),
            Item::Sub(
                t!("Sprache", "Language"),
                vec![
                    Item::Check(25, t!("Automatisch (Windows)", "Automatic (Windows)"), s.language == LangSetting::Auto),
                    Item::Check(26, "Deutsch", s.language == LangSetting::De),
                    Item::Check(27, "English", s.language == LangSetting::En),
                    Item::Check(34, "Español", s.language == LangSetting::Es),
                    Item::Check(35, "Français", s.language == LangSetting::Fr),
                ],
            ),
            Item::Sep,
            update_item,
            Item::Sep,
            last,
        ],
        Some(live),
    );
    // Regler-Vorschau gilt nur, solange das Menü offen ist: bei Abbruch (Esc,
    // Fokusverlust) oder jeder anderen Wahl wieder die echten Einstellungen
    // zeigen. Die Regler-Fälle räumen selbst auf.
    if !matches!(id, ID_TRANSPARENCY | ID_BLUR | ID_DOCK_DARK | ID_DOCK_LEN) {
        PREVIEW_ALPHA.store(255, Ordering::Relaxed);
        PREVIEW_BLUR.store(255, Ordering::Relaxed);
        PREVIEW_DOCK_DARK.store(255, Ordering::Relaxed);
        PREVIEW_DOCK_LEN.store(255, Ordering::Relaxed);
        sync_transparency();
        for b in all_bars() {
            InvalidateRect(b, null(), 0);
        }
    }
    match id {
        1 => shell_open("taskmgr.exe", "", SW_SHOWNORMAL),
        // Auch die Auswahl der sichtbaren Tray-Icons: wir lesen dieselbe Einstellung.
        2 => shell_open("ms-settings:taskbar", "", SW_SHOWNORMAL),
        10 => crate::glow::set_style(GlowStyle::Aurora),
        11 => crate::glow::set_style(GlowStyle::Accent),
        12 => crate::glow::set_style(GlowStyle::Neon),
        13 => crate::glow::set_style(GlowStyle::Off),
        ID_TRANSPARENCY => {
            // Wert aus dem Regler übernehmen (zuletzt gemeldeter Wert).
            let pct = match menus::last_slider() {
                Some((id, v)) if id == ID_TRANSPARENCY => v,
                _ => s.transparency,
            };
            crate::settings::update(|st| st.transparency = pct);
            PREVIEW_ALPHA.store(255, Ordering::Relaxed);
            apply_style(false);
        }
        ID_BLUR => {
            let v = match menus::last_slider() {
                Some((id, v)) if id == ID_BLUR => v,
                _ => s.blur,
            };
            crate::settings::update(|st| st.blur = v);
            PREVIEW_BLUR.store(255, Ordering::Relaxed);
            glass::invalidate_behind();
            for b in all_bars() {
                InvalidateRect(b, null(), 0);
            }
        }
        ID_DOCK_DARK => {
            let v = match menus::last_slider() {
                Some((id, v)) if id == ID_DOCK_DARK => v,
                _ => s.dock_dark,
            };
            crate::settings::update(|st| st.dock_dark = v);
            PREVIEW_DOCK_DARK.store(255, Ordering::Relaxed);
            for b in all_bars() {
                InvalidateRect(b, null(), 0);
            }
        }
        ID_DOCK_LEN => {
            let v = match menus::last_slider() {
                Some((id, v)) if id == ID_DOCK_LEN => v,
                _ => s.dock_len,
            };
            crate::settings::update(|st| st.dock_len = v);
            PREVIEW_DOCK_LEN.store(255, Ordering::Relaxed);
            for b in all_bars() {
                InvalidateRect(b, null(), 0);
            }
        }
        n if (ID_THEME..ID_THEME + crate::theme::Theme::ALL.len()).contains(&n) => {
            let th = crate::theme::Theme::ALL[n - ID_THEME];
            crate::settings::update(|s| s.theme = th);
            apply_style(false);
        }
        ID_THEME_FILE => {
            if let Some(p) = crate::theme::custom_file() {
                shell_open(&p.to_string_lossy(), "", SW_SHOWNORMAL);
            }
        }
        n if (ID_STYLE..ID_STYLE + crate::style::StylePreset::ALL.len()).contains(&n) => {
            let p = crate::style::StylePreset::ALL[n - ID_STYLE];
            crate::style::apply(p);
            glass::invalidate_behind();
            apply_style(false);
        }
        ID_UPDATE => match crate::update::state() {
            crate::update::State::Newer { url, .. } => shell_open(&url, "", SW_SHOWNORMAL),
            _ => crate::update::refresh(),
        },
        n if style_item(n) => {}
        16 => crate::settings::update(|s| s.start_logo = StartLogo::Orb),
        17 => crate::settings::update(|s| s.start_logo = StartLogo::Windows),
        21 => crate::settings::update(|s| s.start_logo = StartLogo::Tux),
        22 => crate::settings::update(|s| s.start_avatar = !s.start_avatar),
        // Schreiben dieselben Windows-Einstellungen (Personalisierung → Taskleiste).
        // Lightbar-eigener Schalter; beim Einschalten auch Windows' Suchfeld an.
        23 => {
            let on = !(crate::settings::get().taskbar_search && crate::display::search_mode() > 0);
            crate::settings::update(|s| s.taskbar_search = on);
            if on && crate::display::search_mode() == 0 {
                crate::display::set_search(true);
            }
            apply_taskbar_settings();
        }
        24 => crate::display::set_task_view(!crate::display::task_view_button()),
        // Wie in Windows (Personalisierung → Taskleiste); mit übernommener
        // Windows-Leiste nur als gemerkter Originalzustand (siehe `autohide_wanted`).
        29 => {
            crate::shell::choose_autohide(!autohide_on());
            sync_autohide();
        }
        15 => crate::settings::update(|s| {
            s.show_usage = !s.show_usage;
            // Beide Dienste abgewählt hieße: Anzeige bleibt trotzdem unsichtbar.
            if s.show_usage && !s.usage_claude && !s.usage_codex {
                s.usage_claude = true;
                s.usage_codex = true;
            }
        }),
        28 => {
            crate::settings::update(|s| s.input_lang = !s.input_lang);
            // Die Anzeige sitzt nur auf der Hauptleiste, das Menü kann von einer Zweitleiste kommen.
            update_kbd(self::hwnd(), true);
        }
        5 => crate::settings::update(|s| s.mono_tray = !s.mono_tray),
        18 => crate::settings::update(|s| s.presentation = !s.presentation),
        25 => set_language(LangSetting::Auto),
        26 => set_language(LangSetting::De),
        27 => set_language(LangSetting::En),
        34 => set_language(LangSetting::Es),
        35 => set_language(LangSetting::Fr),
        3 => {
            crate::util::log("Beenden über das Menü");
            DestroyWindow(hwnd);
            return;
        }
        19 => {
            crate::display::set_new_monitors(!crate::display::new_monitors());
            sync_monitors();
        }
        20 => {
            let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            if let Some(m) = monitors.iter().find(|m| m.handle == mon) {
                crate::display::set_wanted(&m.id, false);
            }
            // Zerstört diese Leiste – danach nichts mehr mit `hwnd` anfangen.
            sync_monitors();
            return;
        }
        n if (MONITOR_IDS..MONITOR_IDS + monitors.len()).contains(&n) => {
            let m = &monitors[n - MONITOR_IDS];
            crate::display::set_wanted(&m.id, !crate::display::wanted(m));
            let destroys_self = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) == m.handle && secondary;
            sync_monitors();
            if destroys_self {
                return;
            }
        }
        _ => {}
    }
    InvalidateRect(hwnd, null(), 0);
}
/// Rechtsklick auf die Usage-Anzeige: neu anmelden, wenn ein Login
/// abgelaufen ist ("nicht verfügbar"), oder sofort aktualisieren.
pub(super) unsafe fn usage_menu(hwnd: HWND) {
    let s = crate::settings::get();
    let id = menus::popup(
        hwnd,
        &[
            Item::Cmd(1, t!("Jetzt aktualisieren", "Refresh now")),
            Item::Sep,
            Item::Cmd(2, t!("Bei Claude anmelden …", "Sign in to Claude …")),
            Item::Cmd(3, t!("Bei Codex anmelden …", "Sign in to Codex …")),
            Item::Sep,
            Item::Check(5, t!("Claude anzeigen", "Show Claude"), s.usage_claude),
            Item::Check(6, t!("Codex anzeigen", "Show Codex"), s.usage_codex),
            Item::Sep,
            Item::Cmd(4, t!("Usage-Anzeige ausblenden", "Hide usage display")),
        ],
    );
    match id {
        1 => refresh_usage(hwnd),
        2 => run_in_terminal("claude auth login"),
        3 => run_in_terminal("codex login"),
        4 => {
            crate::settings::update(|s| s.show_usage = false);
            InvalidateRect(hwnd, null(), 0);
        }
        5 | 6 => {
            crate::settings::update(|s| if id == 5 { s.usage_claude = !s.usage_claude } else { s.usage_codex = !s.usage_codex });
            // Frisch eingeschaltet: gleich abfragen.
            refresh_usage(hwnd);
        }
        _ => {}
    }
}

pub(super) unsafe fn status_menu(hwnd: HWND) {
    let id = menus::popup(
        hwnd,
        &[
            Item::Cmd(1, t!("Netzwerk- und Interneteinstellungen", "Network and Internet settings")),
            Item::Cmd(2, t!("Soundeinstellungen", "Sound settings")),
            Item::Cmd(3, t!("Lautstärkemixer", "Volume mixer")),
            Item::Cmd(4, t!("Energieeinstellungen", "Power settings")),
        ],
    );
    let uri = match id {
        1 => "ms-settings:network-status",
        2 => "ms-settings:sound",
        3 => "ms-settings:apps-volume",
        4 => "ms-settings:powersleep",
        _ => return,
    };
    shell_open(uri, "", SW_SHOWNORMAL);
}

/// Rechtsklick auf das Lautstärkesymbol: Ausgabe- und Eingabegeräte (Haken =
/// Standard) zum schnellen Umschalten, dazu Sound-Einstellungen und Mixer.
pub(super) unsafe fn audio_menu(hwnd: HWND) {
    use crate::audio::{self, Flow};
    const OUT: usize = 100;
    const IN: usize = 300;
    let outputs = audio::list(Flow::Output);
    let inputs = audio::list(Flow::Input);
    let mut items: Vec<Item> = Vec::new();
    if outputs.is_empty() {
        items.push(Item::Label(t!("Keine Ausgabegeräte", "No output devices")));
    }
    for (i, d) in outputs.iter().enumerate().take(IN - OUT) {
        items.push(Item::Check(OUT + i, &d.name, d.default));
    }
    if !inputs.is_empty() {
        items.push(Item::Sep);
        items.push(Item::Label(t!("Eingabe", "Input")));
        for (i, d) in inputs.iter().enumerate().take(200) {
            items.push(Item::Check(IN + i, &d.name, d.default));
        }
    }
    items.push(Item::Sep);
    items.push(Item::Cmd(1, t!("Soundeinstellungen", "Sound settings")));
    items.push(Item::Cmd(2, t!("Lautstärkemixer", "Volume mixer")));
    let id = menus::popup(hwnd, &items);
    let device = match id {
        1 => return shell_open("ms-settings:sound", "", SW_SHOWNORMAL),
        2 => return shell_open("ms-settings:apps-volume", "", SW_SHOWNORMAL),
        id if (OUT..IN).contains(&id) => outputs.get(id - OUT),
        id if id >= IN => inputs.get(id - IN),
        _ => None,
    };
    if let Some(d) = device.filter(|d| !d.default) {
        if let Err(e) = audio::set_default(&d.id) {
            log(&format!("Audiogerät umschalten fehlgeschlagen: {e}"));
        }
        update_status(hwnd);
    }
}

/// Klick auf die Eingabesprache: Layout wählen oder Spracheinstellungen öffnen.
pub(super) unsafe fn kbd_menu(hwnd: HWND) {
    let Some(k) = with(|s| s.kbd.clone()).flatten() else { return };
    if crate::kbd::menu(hwnd, &k) {
        // Das Zielfenster stellt asynchron um: gleich und kurz danach nachsehen.
        update_kbd(self::hwnd(), false);
        KBD_BURST.with(|b| b.set(3));
        arm_kbd(100);
    }
}

// Menü-IDs für Größe, Uhr und Schrift (in Leisten- und Uhrmenü gleich).
pub(super) const ID_CLOCK_DISPLAY: usize = 100; // 100–103: Anzeige der Uhr
pub(super) const ID_SECONDS: usize = 104;
pub(super) const ID_CUSTOM_FORMAT: usize = 105;
pub(super) const ID_CLOCK_BOLD: usize = 106;
pub(super) const ID_FONT: usize = 110; // 110–114: Schriftart (Index in BarFont::ALL)
pub(super) const ID_SIZE: usize = 120; // 120 Automatisch, 121–124: feste Größen

pub(super) const CLOCK_DISPLAYS: [crate::settings::ClockDisplay; 4] = {
    use crate::settings::ClockDisplay::*;
    [DateTime, TimeOnly, WeekdayDate, ShortDate]
};

/// Untermenü "Größe": Automatisch (wie Windows) oder eine feste Größe.
pub(super) fn size_items(s: &crate::settings::Settings) -> Vec<Item<'static>> {
    let label = |b: BarSize| match b {
        BarSize::Auto => t!("Automatisch (Windows)", "Automatic (Windows)"),
        BarSize::Small => t!("Klein", "Small"),
        BarSize::Normal => "Normal",
        BarSize::Large => t!("Groß", "Large"),
        BarSize::XLarge => t!("Sehr groß", "Extra large"),
    };
    let mut items = vec![Item::Check(ID_SIZE, label(BarSize::Auto), s.bar_size == BarSize::Auto), Item::Sep];
    items.extend(BarSize::ALL.iter().enumerate().map(|(n, &b)| Item::Check(ID_SIZE + 1 + n, label(b), s.bar_size == b)));
    items
}

/// Einträge für die Uhr: Anzeige, Sekunden, eigenes Format, Schrift, fett.
/// Stehen im Leistenmenü unter "Uhr" und im Rechtsklickmenü der Uhr.
pub(super) fn clock_items(s: &crate::settings::Settings) -> Vec<Item<'static>> {
    use crate::settings::{BarFont, ClockDisplay};
    let label = |d: ClockDisplay| match d {
        ClockDisplay::DateTime => t!("Uhrzeit und Datum", "Time and date"),
        ClockDisplay::TimeOnly => t!("Nur Uhrzeit", "Time only"),
        ClockDisplay::WeekdayDate => t!("Uhrzeit, Wochentag und Datum", "Time, weekday and date"),
        ClockDisplay::ShortDate => t!("Uhrzeit und Datum ohne Jahr", "Time and date without year"),
    };
    let mut items: Vec<Item> = CLOCK_DISPLAYS.iter().enumerate().map(|(n, &d)| Item::Check(ID_CLOCK_DISPLAY + n, label(d), s.clock_display == d)).collect();
    items.push(Item::Sep);
    items.push(Item::Check(ID_SECONDS, t!("Sekunden anzeigen", "Show seconds"), clock_seconds()));
    // Kein Eingabefeld: Das Muster steht in settings.txt (Klick öffnet die Datei).
    items.push(Item::Check(ID_CUSTOM_FORMAT, t!("Eigenes Format (settings.txt)", "Custom format (settings.txt)"), !s.clock_format.trim().is_empty()));
    items.push(Item::Sep);
    // Nur installierte Schriften; fehlt die gewählte, gilt Segoe UI Variable.
    let face = text_face(s.bar_font);
    let fonts = BarFont::ALL.iter().enumerate().filter(|(_, f)| font_installed(f.face())).map(|(n, f)| Item::Check(ID_FONT + n, f.label(), f.face() == face)).collect();
    items.push(Item::Sub(t!("Schriftart", "Font"), fonts));
    items.push(Item::Check(ID_CLOCK_BOLD, t!("Uhrzeit fett", "Bold time"), s.clock_bold));
    items
}

/// Gewählten Eintrag aus `size_items`/`clock_items` ausführen. `false`, wenn
/// die ID nicht dazugehört.
pub(super) unsafe fn style_item(id: usize) -> bool {
    use crate::settings::BarFont;
    match id {
        n if (ID_CLOCK_DISPLAY..ID_CLOCK_DISPLAY + CLOCK_DISPLAYS.len()).contains(&n) => {
            let d = CLOCK_DISPLAYS[n - ID_CLOCK_DISPLAY];
            crate::settings::update(|s| s.clock_display = d);
            apply_style(false);
        }
        ID_SECONDS => {
            // Gleiche Einstellung wie in Windows (Personalisierung → Taskleiste).
            let on = !clock_seconds();
            crate::settings::update(|s| s.clock_seconds = on);
            crate::display::set_clock_seconds(on);
            apply_style(false);
        }
        ID_CUSTOM_FORMAT => {
            // settings.txt im Editor öffnen. Gespeicherte Änderungen übernimmt die
            // Leiste beim nächsten Öffnen eines Menüs, spätestens nach 30 s
            // (`manual_edits`).
            if let Some(dir) = crate::util::data_dir() {
                shell_open(&dir.join("settings.txt").to_string_lossy(), "", SW_SHOWNORMAL);
            }
        }
        ID_CLOCK_BOLD => {
            crate::settings::update(|s| s.clock_bold = !s.clock_bold);
            apply_style(false);
        }
        n if (ID_FONT..ID_FONT + BarFont::ALL.len()).contains(&n) => {
            let f = BarFont::ALL[n - ID_FONT];
            crate::settings::update(|s| s.bar_font = f);
            apply_style(false);
        }
        ID_SIZE => {
            crate::settings::update(|s| s.bar_size = BarSize::Auto);
            apply_style(true);
        }
        n if (ID_SIZE + 1..=ID_SIZE + BarSize::ALL.len()).contains(&n) => {
            let b = BarSize::ALL[n - ID_SIZE - 1];
            crate::settings::update(|s| s.bar_size = b);
            apply_style(true);
        }
        _ => return false,
    }
    true
}

pub(super) unsafe fn clock_menu(hwnd: HWND) {
    manual_edits();
    let s = crate::settings::get();
    let mut items = vec![
        Item::Cmd(1, t!("Datum und Uhrzeit anpassen", "Adjust date and time")),
        Item::Cmd(2, t!("Benachrichtigungseinstellungen", "Notification settings")),
        Item::Sep,
        Item::Check(3, t!("Kalenderwochen anzeigen", "Show week numbers"), s.week_numbers),
        Item::Sep,
    ];
    items.extend(clock_items(&s));
    let id = menus::popup(hwnd, &items);
    match id {
        1 => shell_open("ms-settings:dateandtime", "", SW_SHOWNORMAL),
        2 => shell_open("ms-settings:notifications", "", SW_SHOWNORMAL),
        3 => {
            crate::settings::update(|s| s.week_numbers = !s.week_numbers);
            crate::calendar::refresh();
        }
        n => {
            style_item(n);
        }
    }
}
