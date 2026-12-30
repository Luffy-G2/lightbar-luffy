//! Aus `bar.rs` ausgelagert: Anheften, Fensterliste, Gruppen und App-Aktionen.

use std::collections::HashMap;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};

use super::*;

pub(super) fn pins_path() -> Option<PathBuf> {
    Some(crate::util::data_dir()?.join("taskbar.txt"))
}

/// Angeheftete Gruppenschlüssel und je Schlüssel optional eine exe zum Starten
/// (bei AUMID-Anheftungen, deren App nicht im App-Katalog steht).
pub(super) fn load_pins() -> (Vec<String>, HashMap<String, String>) {
    pins_path().and_then(|p| std::fs::read_to_string(p).ok()).map(|t| parse_pins(&t)).unwrap_or_default()
}

/// Ein Anheft-Schlüssel in heutiger Form. Ältere Dateien enthalten nackte
/// exe-Pfade oder exe-Schlüssel mit Versionsordnern (Store-Apps).
pub(super) fn normalize_pin(line: &str) -> String {
    if line.starts_with("aumid:") {
        line.to_string()
    } else {
        exe_key(line.strip_prefix("exe:").unwrap_or(line))
    }
}

/// Dateiformat: eine Zeile je Anheftung, `schlüssel` oder `schlüssel<TAB>exe`.
pub(super) fn parse_pins(text: &str) -> (Vec<String>, HashMap<String, String>) {
    let mut pins: Vec<String> = Vec::new();
    let mut hints = HashMap::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let (key, hint) = match line.split_once('\t') {
            Some((k, h)) => (k.trim(), Some(h.trim())),
            None => (line, None),
        };
        let key = normalize_pin(key);
        if pins.contains(&key) {
            continue;
        }
        if let Some(h) = hint.filter(|h| !h.is_empty() && key.starts_with("aumid:")) {
            hints.insert(key.clone(), normalize_exe(h));
        }
        pins.push(key);
    }
    (pins, hints)
}

pub(super) fn format_pins(pins: &[String], hints: &HashMap<String, String>) -> String {
    pins.iter()
        .map(|p| match hints.get(p) {
            Some(h) => format!("{p}\t{h}"),
            None => p.clone(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn exe_key(exe: &str) -> String {
    format!("exe:{}", normalize_exe(exe))
}

/// Kleinschreibung und Versionsordner entfernen, damit Anheften Updates
/// überlebt: Squirrel-Apps (Discord, Slack & Co.) liegen in
/// …\discord\app-1.0.9264\discord.exe, als Schlüssel zählt …\discord\discord.exe.
/// Store-Apps liegen in …\windowsapps\<Name>_<Version>_<Arch>_<Ressource>_<Herausgeber>\;
/// als Schlüssel zählt die Paketfamilie …\windowsapps\<Name>_<Herausgeber>\.
pub fn normalize_exe(exe: &str) -> String {
    let lower = exe.to_lowercase();
    let parts: Vec<&str> = lower.split('\\').collect();
    let is_version_dir = |p: &str| p.strip_prefix("app-").is_some_and(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_digit() || c == '.'));
    let mut out: Vec<String> = Vec::with_capacity(parts.len());
    for (i, p) in parts.iter().enumerate() {
        if is_version_dir(p) {
            continue;
        }
        let after_windowsapps = i > 0 && parts[i - 1] == "windowsapps";
        match package_family(p).filter(|_| after_windowsapps) {
            Some(family) => out.push(family),
            None => out.push(p.to_string()),
        }
    }
    out.join("\\")
}

/// Paketfamilie aus einem vollen Paketnamen
/// (`microsoft.windowsterminal_1.21.2361.0_x64__8wekyb3d8bbwe` →
/// `microsoft.windowsterminal_8wekyb3d8bbwe`). Paketnamen enthalten keinen
/// Unterstrich, die Version nur Ziffern und Punkte.
pub(super) fn package_family(full: &str) -> Option<String> {
    let f: Vec<&str> = full.split('_').collect();
    let version_ok = |v: &str| !v.is_empty() && v.chars().all(|c| c.is_ascii_digit() || c == '.');
    (f.len() == 5 && !f[0].is_empty() && version_ok(f[1]) && !f[4].is_empty()).then(|| format!("{}_{}", f[0], f[4]))
}

/// Liegt die exe in einem Store-/MSIX-Paket? Solche exe startet man nicht
/// direkt, sondern über die Paket-Aktivierung (AUMID).
pub(super) fn is_packaged_exe(exe: &str) -> bool {
    exe.to_lowercase().contains("\\windowsapps\\")
}

/// Paketfamilie einer (normalisierten oder versionierten) WindowsApps-exe.
pub(super) fn family_of_exe(exe: &str) -> Option<String> {
    let norm = normalize_exe(exe);
    let mut it = norm.split('\\');
    it.by_ref().find(|p| *p == "windowsapps")?;
    it.next().filter(|f| f.contains('_')).map(String::from)
}

/// Alte exe-Anheftungen von Store-Apps auf deren AUMID umstellen, sobald sie
/// sich eindeutig zuordnen lassen (`ids`: AUMIDs aus dem App-Katalog). Bei
/// mehreren Apps im selben Paket bleibt der exe-Schlüssel; den stellt die
/// Leiste um, sobald die App läuft.
pub(super) fn migrate_packaged_pins(pins: &mut [String], ids: &[String]) -> bool {
    let mut changed = false;
    for pin in pins.iter_mut() {
        let Some(exe) = pin.strip_prefix("exe:") else { continue };
        let Some(family) = family_of_exe(exe) else { continue };
        let prefix = format!("{family}!");
        let mut found = ids.iter().filter(|id| id.to_lowercase().starts_with(&prefix));
        if let (Some(id), None) = (found.next(), found.next()) {
            *pin = format!("aumid:{id}");
            changed = true;
        }
    }
    changed
}

/// Gehört der Anheft-Eintrag `pin` zur Gruppe mit Schlüssel `key`?
/// Ausdrücklich am Fenster gesetzte AUMIDs zählen nur über den Schlüssel –
/// so bleiben z. B. Chrome-PWAs von Chrome getrennt. Bei exe-Gruppen und
/// Paket-Apps (deren AUMID aus der exe folgt) zählt auch die exe.
pub(super) fn pin_matches(pin: &str, key: &str, exe: Option<&str>, explicit: bool) -> bool {
    if pin.eq_ignore_ascii_case(key) {
        return true;
    }
    if explicit || key.starts_with("hwnd:") || !pin.starts_with("exe:") {
        return false;
    }
    exe.is_some_and(|e| exe_key(e) == pin)
}

/// Anheftung, die zu einer exe gehört (direkt oder über die Start-exe einer
/// AUMID-Anheftung) – für das Startmenü.
pub(super) fn pin_for_exe(pins: &[String], hints: &HashMap<String, String>, exe: &str) -> Option<String> {
    let key = exe_key(exe);
    pins.iter().find(|p| **p == key || hints.get(*p).is_some_and(|h| exe_key(h) == key)).cloned()
}

/// Platz für eine neue Anheftung in der selbst sortierten Reihenfolge: hinter
/// der letzten angehefteten App, nicht hinter den nur laufenden.
pub(super) fn insert_pinned_slot(order: &mut Vec<String>, pins: &[String], slot: &str, old_slot: Option<&str>) {
    if order.is_empty() {
        return;
    }
    order.retain(|s| s != slot && Some(s.as_str()) != old_slot);
    let at = order.iter().rposition(|s| pins.contains(s)).map_or(0, |i| i + 1);
    order.insert(at, slot.to_string());
}

/// Startbare Form eines (normalisierten) exe-Pfads. Bei Squirrel-Apps: der
/// Update.exe-Starter und die aktuellste echte exe (fürs Icon).
pub(super) enum LaunchTarget {
    Exe(String),
    Squirrel { update: String, exe_name: String, newest: Option<String> },
}

pub(super) fn resolve_launch(exe: &str) -> Option<LaunchTarget> {
    let path = Path::new(exe);
    let dir = path.parent()?;
    let update = dir.join("Update.exe");
    if update.exists() {
        let name = path.file_name()?.to_string_lossy().into_owned();
        let newest = std::fs::read_dir(dir)
            .ok()?
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().to_lowercase().starts_with("app-"))
            .map(|e| e.path().join(&name))
            .filter(|p| p.exists())
            .max_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
            .map(|p| p.to_string_lossy().into_owned());
        return Some(LaunchTarget::Squirrel { update: update.to_string_lossy().into_owned(), exe_name: name, newest });
    }
    path.exists().then(|| LaunchTarget::Exe(exe.to_string()))
}

/// Pfad, aus dem sich ein Icon lesen lässt.
pub(super) fn icon_source(exe: &str) -> Option<String> {
    match resolve_launch(exe)? {
        LaunchTarget::Exe(p) => Some(p),
        LaunchTarget::Squirrel { newest, .. } => newest,
    }
}

pub(super) fn save_pins(pins: &[String], hints: &HashMap<String, String>) {
    if let Some(p) = pins_path() {
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = crate::util::write_atomic(&p, format_pins(pins, hints).as_bytes());
    }
}

/// Anheften oder lösen. Neu Angeheftetes kommt ans Ende der angehefteten
/// Apps (auch in einer selbst sortierten Reihenfolge); `hint` ist die exe zum
/// Starten einer AUMID-Anheftung, `old_slot` der bisherige Platz der Gruppe.
pub(super) unsafe fn toggle_key(key: &str, hint: Option<String>, old_slot: Option<&str>) {
    with(|s| {
        if let Some(i) = s.pins.iter().position(|p| p == key) {
            s.pins.remove(i);
            s.pin_exe.remove(key);
        } else {
            insert_pinned_slot(&mut s.order, &s.pins, key, old_slot);
            s.pins.push(key.to_string());
            if let Some(h) = hint.filter(|_| key.starts_with("aumid:")) {
                s.pin_exe.insert(key.to_string(), normalize_exe(&h));
            }
        }
        save_pins(&s.pins, &s.pin_exe);
    });
    refresh(hwnd(), None);
}

/// Von außen (Startmenü) eine exe an die Taskleiste heften oder lösen.
pub unsafe fn toggle_pin(exe: &str) {
    let existing = with(|s| pin_for_exe(&s.pins, &s.pin_exe, exe)).flatten();
    toggle_key(&existing.unwrap_or_else(|| exe_key(exe)), None, None);
}

pub fn is_pinned(exe: &str) -> bool {
    with(|s| pin_for_exe(&s.pins, &s.pin_exe, exe).is_some()).unwrap_or(false)
}

/// Store-Apps, die noch mit versioniertem exe-Pfad angeheftet sind, einmalig
/// auf ihre AUMID umstellen (der App-Katalog wird nur dann gelesen).
pub(super) unsafe fn migrate_pins_on_start() {
    let needed = with(|s| s.pins.iter().any(|p| p.strip_prefix("exe:").is_some_and(is_packaged_exe))).unwrap_or(false);
    if !needed {
        return;
    }
    let ids: Vec<String> = crate::apps::enumerate().into_iter().map(|a| a.id).filter(|id| id.contains('!')).collect();
    with(|s| {
        if migrate_packaged_pins(&mut s.pins, &ids) {
            let mut seen = std::collections::HashSet::new();
            s.pins.retain(|p| seen.insert(p.clone()));
            save_pins(&s.pins, &s.pin_exe);
        }
    });
}

// ---------------------------------------------------------------- Layout

pub(crate) unsafe fn is_task_window(h: HWND) -> bool {
    if IsWindowVisible(h) == 0 {
        return false;
    }
    let ex = GetWindowLongW(h, GWL_EXSTYLE) as u32;
    if ex & WS_EX_APPWINDOW == 0
        && (ex & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) != 0 || !GetWindow(h, GW_OWNER).is_null())
    {
        return false;
    }
    // Fenster anderer virtueller Desktops und angehaltene UWP-Apps sind "cloaked".
    let mut cloaked: u32 = 0;
    if DwmGetWindowAttribute(h, DWMWA_CLOAKED as _, &mut cloaked as *mut _ as *mut c_void, 4) == 0
        && cloaked != 0
    {
        return false;
    }
    let mut class = [0u16; 32];
    let len = GetClassNameW(h, class.as_mut_ptr(), class.len() as i32) as usize;
    let class = String::from_utf16_lossy(&class[..len]);
    if class == "Progman" || class == "WorkerW" {
        return false;
    }
    // Per ITaskbarList::DeleteTab ausgeblendet (die Markierung setzt das
    // TaskbarList-Objekt selbst am Fenster, siehe taskband). Einen Titel
    // verlangt Windows nicht – manche Apps setzen ihn erst später.
    !crate::taskband::is_deleted(h)
}

pub(crate) unsafe fn exe_of(h: HWND) -> Option<String> {
    process_info(h).0
}

/// exe (kleingeschrieben) und Paket-AUMID des Prozesses hinter einem Fenster –
/// mit einem einzigen OpenProcess.
pub(super) unsafe fn process_info(h: HWND) -> (Option<String>, Option<String>) {
    use windows_sys::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
    let mut pid = 0u32;
    GetWindowThreadProcessId(h, &mut pid);
    let proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
    if proc.is_null() {
        return (None, None);
    }
    let mut buf = vec![0u16; 1024];
    let mut len = buf.len() as u32;
    let ok = QueryFullProcessImageNameW(proc, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len);
    let exe = (ok != 0).then(|| String::from_utf16_lossy(&buf[..len as usize]).to_lowercase());
    // Nur Prozesse mit Paket-Identität haben eine (APPMODEL_ERROR_NO_APPLICATION sonst).
    let mut id = vec![0u16; 256];
    let mut id_len = id.len() as u32;
    let package = (GetApplicationUserModelId(proc, &mut id_len, id.as_mut_ptr()) == 0)
        .then(|| String::from_utf16_lossy(&id[..(id_len as usize).saturating_sub(1)]))
        .filter(|s| !s.is_empty());
    CloseHandle(proc);
    (exe, package)
}

/// Steht eine AUMID im App-Katalog (dann startet die Shell sie samt Argumenten
/// der Verknüpfung, wie Windows es beim Anheften tut)?
pub(super) unsafe fn in_apps_folder(id: &str) -> bool {
    use windows::Win32::System::Com::IBindCtx;
    use windows::Win32::UI::Shell::{IShellItem, SHCreateItemFromParsingName};
    let p = windows::core::HSTRING::from(format!("shell:AppsFolder\\{id}"));
    SHCreateItemFromParsingName::<_, _, IShellItem>(&p, None::<&IBindCtx>).is_ok()
}

/// Icon einer exe in exakt `size` Pixeln (scharf statt hochskaliert).
pub(super) unsafe fn exe_icon(exe: &str, size: i32) -> HICON {
    let mut icon: HICON = null_mut();
    let hr = SHDefExtractIconW(w16(exe).as_ptr(), 0, 0, &mut icon, null_mut(), size as u32);
    if hr == 0 {
        icon
    } else {
        null_mut()
    }
}

pub(super) unsafe fn window_icon(h: HWND) -> HICON {
    for which in [ICON_BIG, ICON_SMALL2] {
        let mut r: usize = 0;
        if SendMessageTimeoutW(h, WM_GETICON, which as usize, 0, SMTO_ABORTIFHUNG, 50, &mut r) != 0
            && r != 0
        {
            return r as HICON;
        }
    }
    for idx in [GCLP_HICON, GCLP_HICONSM] {
        let r = GetClassLongPtrW(h, idx);
        if r != 0 {
            return r as HICON;
        }
    }
    LoadIconW(null_mut(), IDI_APPLICATION)
}

/// Gruppenschlüssel eines Fensters (siehe `key_of`), notfalls das Fenster selbst.
pub(super) fn window_key(h: HWND, i: &WinInfo) -> String {
    key_of(i.explicit.as_deref(), i.package.as_deref(), i.exe.as_deref()).unwrap_or_else(|| format!("hwnd:{}", h as usize))
}

/// Icon einer Gruppe in exakt `size` Pixeln. Rückgabe: (Icon, gehört uns).
/// Reihenfolge: eigenes Symbol der Anheftung (`pin_icon`, Schlüssel = `slot`) →
/// App-Katalog (AUMID, auch Store-Apps) → exe-Ressource → Fenster-Icon.
/// UWP-Fenster gehören dem Frame-Host, dessen exe-Icon wäre falsch.
pub(super) unsafe fn group_icon(slot: &str, key: &str, exe: Option<&str>, sample: Option<HWND>, size: i32) -> (HICON, bool) {
    // Eigenes Symbol für eine angeheftete App: `load_icon` gibt eine Kopie zurück,
    // die der Leiste gehört (wird beim Ersetzen mit DestroyIcon freigegeben).
    if let Some(icon) = crate::pin_icon::load_icon(slot, size) {
        return (icon, true);
    }
    if let Some(id) = key.strip_prefix("aumid:") {
        let icon = crate::apps::shell_hicon(&format!("shell:AppsFolder\\{id}"), size);
        if !icon.is_null() {
            return (icon, true);
        }
    }
    if let Some(exe) = exe.filter(|e| !e.ends_with("applicationframehost.exe")) {
        let source = if Path::new(exe).exists() { Some(exe.to_string()) } else { icon_source(exe) };
        let icon = source.map(|p| exe_icon(&p, size)).unwrap_or(null_mut());
        if !icon.is_null() {
            return (icon, true);
        }
    }
    match sample {
        Some(h) => (window_icon(h), false),
        None => (LoadIconW(null_mut(), IDI_APPLICATION), false),
    }
}

/// Fensterliste neu einlesen und nach App gruppieren. Angeheftete Apps zuerst
/// (in Anheft-Reihenfolge), danach die übrigen in stabiler Reihenfolge.
/// Icons werden nur für neue Gruppen, nach DPI-Wechsel oder für `refetch`
/// (Fenster hat sein Icon geändert) neu erzeugt.
///
/// Nicht wiedereintrittsfähig: Icon-Abfragen (SendMessageTimeout WM_GETICON,
/// COM) pumpen Nachrichten, ein DPI- oder Bildschirmwechsel dazwischen würde
/// ein zweites `refresh` starten – Icons würden doppelt zerstört, nach dem
/// Zerstören benutzt oder gingen verloren. Läuft schon eines, wird das neue
/// per TIMER_REFRESH nachgeholt.
pub(super) unsafe fn refresh(hwnd: HWND, refetch: Option<HWND>) {
    thread_local! {
        static IN_REFRESH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            IN_REFRESH.with(|f| f.set(false));
        }
    }
    if IN_REFRESH.with(|f| f.replace(true)) {
        // `refetch` geht dabei verloren; nach einem DPI-Wechsel werden ohnehin
        // alle Icons neu geholt, sonst holt der nächste Icon-Wechsel es nach.
        SetTimer(self::hwnd(), TIMER_REFRESH, 150, None);
        return;
    }
    let _guard = Guard;
    refresh_inner(hwnd, refetch);
}

/// Alle Symbole aller Leisten neu erzeugen und zeichnen. Für eigene Symbole
/// (nach `pin_icon::set`/`clear`) und andere nachträgliche Icon-Wechsel.
pub unsafe fn refresh_icons() {
    if with(|s| {
        s.icon_px = 0;
    })
    .is_none()
    {
        return;
    }
    for b in all_bars() {
        if !b.is_null() {
            refresh(b, None);
            // `refresh` zeichnet nur bei geänderter Gruppe neu; alle Leisten
            // sollen das neue Symbol sofort zeigen.
            InvalidateRect(b, null(), 0);
        }
    }
}

pub(super) unsafe fn refresh_inner(hwnd: HWND, refetch: Option<HWND>) {
    prof(2);
    let mut found: Vec<HWND> = Vec::new();
    EnumWindows(Some(enum_cb), &mut found as *mut _ as LPARAM);
    found.reverse();
    let icon_size = metrics(bar_size()).icon;
    let Some((mut old, size, cached_size, mut pins, mut info, user_order, hints)) = with(|s| {
        let size = px(s.dpi, icon_size);
        let cached = s.icon_px;
        s.icon_px = size;
        // Kopie statt take: Icon-Abfragen können Nachrichten pumpen, ein Paint
        // dazwischen soll weiter die alte Liste zeichnen statt einer leeren.
        (s.groups.clone(), size, cached, s.pins.clone(), s.info.clone(), s.order.clone(), s.pin_exe.clone())
    }) else {
        return;
    };
    // Fingerabdruck vorher: Nur bei echter Änderung neu zeichnen/animieren.
    let before: Vec<(String, Vec<HWND>, usize)> = old.iter().map(|g| (g.key.clone(), g.windows.clone(), g.icon as usize)).collect();

    // Fenster in stabiler Reihenfolge: bekannte wie bisher, neue hinten.
    let mut order: Vec<HWND> = old.iter().flat_map(|g| g.windows.iter().copied()).filter(|h| found.contains(h)).collect();
    for h in &found {
        if !order.contains(h) {
            order.push(*h);
        }
    }
    info.retain(|h, _| found.contains(&(*h as HWND)));
    for &h in &order {
        let e = info.entry(h as usize).or_insert_with(|| {
            let (exe, package) = process_info(h);
            WinInfo { exe, package, explicit: None }
        });
        // Ausdrückliche AUMID frisch lesen (nur die Fenster-Eigenschaft, kein
        // Prozesszugriff): Apps wie Chrome-PWAs setzen sie erst nach dem Öffnen.
        e.explicit = crate::apps::window_app_id(h);
    }

    // Nach Schlüssel gruppieren, Gruppen in bisheriger Reihenfolge halten.
    // (Schlüssel, exe, ausdrückliche AUMID, Fenster)
    let mut grouped: Vec<(String, Option<String>, bool, Vec<HWND>)> = Vec::new();
    for &h in &order {
        let i = &info[&(h as usize)];
        let key = window_key(h, i);
        match grouped.iter_mut().find(|g| g.0 == key) {
            Some(g) => g.3.push(h),
            None => grouped.push((key, i.exe.clone(), i.explicit.is_some(), vec![h])),
        }
    }
    grouped.sort_by_key(|g| old.iter().position(|o| o.key == g.0).unwrap_or(usize::MAX));

    // Anheftungen den Gruppen zuordnen: erst genau über den Schlüssel, dann
    // (für exe-Gruppen und Paket-Apps) über die exe, zuletzt alte exe-Anheftungen
    // von Apps mit ausdrücklicher AUMID, wenn Windows dieselbe AUMID für die exe
    // kennt (Verknüpfung im Startmenü).
    let mut claimed: Vec<Option<usize>> = vec![None; pins.len()];
    let taken = |claimed: &[Option<usize>], gi: usize| claimed.contains(&Some(gi));
    for (pi, pin) in pins.iter().enumerate() {
        claimed[pi] = (0..grouped.len()).find(|&gi| !taken(&claimed, gi) && pin.eq_ignore_ascii_case(&grouped[gi].0));
    }
    for (pi, pin) in pins.iter().enumerate() {
        if claimed[pi].is_none() {
            claimed[pi] = (0..grouped.len()).find(|&gi| !taken(&claimed, gi) && pin_matches(pin, &grouped[gi].0, grouped[gi].1.as_deref(), grouped[gi].2));
        }
    }
    for (pi, pin) in pins.iter().enumerate() {
        let Some(pin_exe) = pin.strip_prefix("exe:").filter(|_| claimed[pi].is_none()) else { continue };
        claimed[pi] = (0..grouped.len()).find(|&gi| {
            let g = &grouped[gi];
            !taken(&claimed, gi)
                && g.2
                && g.1.as_deref().is_some_and(|e| normalize_exe(e) == pin_exe)
                && g.0.strip_prefix("aumid:").is_some_and(|id| {
                    crate::jumplist::app_ids(None, &[pin_exe.to_string()], crate::start::app_id_for_exe).iter().any(|x| x.eq_ignore_ascii_case(id))
                })
        });
    }
    // Über die exe gefundene Anheftungen auf den AUMID-Schlüssel umstellen:
    // Store-Apps überleben so Updates, Apps mit eigener AUMID bleiben eindeutig.
    let mut renamed: Vec<(String, String, Option<String>)> = Vec::new();
    for (pi, gi) in claimed.iter().enumerate() {
        let Some(gi) = *gi else { continue };
        let (key, exe) = (&grouped[gi].0, &grouped[gi].1);
        if key.starts_with("aumid:") && pins[pi] != *key && !pins.contains(key) {
            let hint = exe.as_deref().filter(|e| !is_packaged_exe(e) && !e.ends_with("applicationframehost.exe")).map(normalize_exe);
            renamed.push((pins[pi].clone(), key.clone(), hint));
            pins[pi] = key.clone();
        }
    }

    // (Platz, Schlüssel, exe, ausdrücklich, Fenster): angeheftete zuerst, dann der Rest.
    let mut ordered = Vec::with_capacity(grouped.len() + pins.len());
    let mut used = vec![false; grouped.len()];
    for (pi, pin) in pins.iter().enumerate() {
        match claimed[pi] {
            Some(gi) => {
                used[gi] = true;
                let (key, exe, explicit, windows) = grouped[gi].clone();
                ordered.push((pin.clone(), key, exe, explicit, windows));
            }
            None => {
                let exe = pin.strip_prefix("exe:").map(String::from).or_else(|| hints.get(pin).cloned());
                ordered.push((pin.clone(), pin.clone(), exe, false, Vec::new()));
            }
        }
    }
    ordered.extend(grouped.into_iter().zip(used).filter(|(_, u)| !u).map(|((key, exe, explicit, windows), _)| (key.clone(), key, exe, explicit, windows)));
    // Selbst sortierte Reihenfolge hat Vorrang; Neues kommt ans Ende.
    let mut user_order = user_order;
    for (from, to, _) in &renamed {
        for s in user_order.iter_mut().filter(|s| *s == from) {
            *s = to.clone();
        }
    }
    if !user_order.is_empty() {
        ordered.sort_by_key(|g| user_order.iter().position(|s| *s == g.0).unwrap_or(usize::MAX));
    }
    if !renamed.is_empty() {
        with(|s| {
            for (from, to, hint) in &renamed {
                for p in s.pins.iter_mut().filter(|p| *p == from) {
                    *p = to.clone();
                }
                for o in s.order.iter_mut().filter(|o| *o == from) {
                    *o = to.clone();
                }
                if let Some(h) = hint {
                    s.pin_exe.insert(to.clone(), h.clone());
                }
            }
            save_pins(&s.pins, &s.pin_exe);
        });
    }

    let mut groups = Vec::with_capacity(ordered.len());
    for (slot, key, exe, explicit, windows) in ordered {
        let reuse = cached_size == size && !refetch.is_some_and(|r| windows.contains(&r));
        let cached = if reuse { old.iter().position(|g| g.key == key) } else { None };
        let (icon, owned) = match cached {
            Some(i) => {
                let g = old.swap_remove(i);
                (g.icon, g.owned)
            }
            None => group_icon(&slot, &key, exe.as_deref(), windows.first().copied(), size),
        };
        groups.push(Group { slot, key, exe, windows, icon, owned, explicit });
    }
    // Alles, was nicht übernommen wurde, ist weg oder ersetzt.
    for g in old {
        if g.owned {
            DestroyIcon(g.icon);
        }
    }
    // Neue Fenster begrüßen ("TaskbarButtonCreated"), damit Apps Fortschritt und
    // Zähler-Symbole melden; Meldungen geschlossener Fenster vergessen.
    let all: Vec<HWND> = groups.iter().flat_map(|g| g.windows.iter().copied()).collect();
    crate::taskband::announce(&all);
    let changed = groups.iter().map(|g| (g.key.clone(), g.windows.clone(), g.icon as usize)).ne(before);
    with(|s| {
        s.groups = groups;
        s.info = info;
    });
    if changed {
        prof(3);
        kick(hwnd);
        InvalidateRect(hwnd, null(), 0);
    }
}

// Ziehen und Ablegen von Dateien auf App-Buttons (OLE-Ablageziel).
pub(super) unsafe fn activate(h: HWND) {
    if IsIconic(h) != 0 {
        // Asynchron: Ein hängendes Programm darf die Leiste nicht mit einfrieren.
        ShowWindowAsync(h, SW_RESTORE);
    }
    force_foreground(h);
}

/// Fenster einer Gruppe nach Z-Order (oberstes zuerst).
pub(super) unsafe fn by_z_order(windows: &[HWND]) -> Vec<HWND> {
    let mut all: Vec<HWND> = Vec::new();
    EnumWindows(Some(enum_cb), &mut all as *mut _ as LPARAM);
    all.into_iter().filter(|h| windows.contains(h)).collect()
}

/// Neue Instanz bzw. angeheftete App starten.
pub(super) unsafe fn launch(g: &Group) {
    launch_with(g, false, &[]);
}

/// Wie gestartet wird: über die Paket-/Shell-Aktivierung der AUMID oder die exe.
#[derive(Debug, PartialEq)]
pub(super) enum LaunchVia {
    Aumid,
    Exe,
}

/// Startweg einer Gruppe. Store-Apps (exe in WindowsApps oder unbekannt) immer
/// über ihre AUMID – so überlebt eine Anheftung Updates; Apps mit eigener
/// AUMID über den App-Katalog, wenn sie dort steht (dann mit den Argumenten
/// der Verknüpfung, z. B. Chrome-PWAs), sonst über die exe.
pub(super) fn launch_via(key: &str, exe: Option<&str>, in_catalog: impl FnOnce(&str) -> bool) -> Option<LaunchVia> {
    let exe = exe.filter(|e| !e.ends_with("applicationframehost.exe") && !is_packaged_exe(e));
    match (key.strip_prefix("aumid:"), exe) {
        (Some(_), None) => Some(LaunchVia::Aumid),
        (Some(id), Some(_)) if in_catalog(id) => Some(LaunchVia::Aumid),
        (_, Some(_)) => Some(LaunchVia::Exe),
        (None, None) => None,
    }
}

/// Argumente für Dateien (in Anführungszeichen, durch Leerzeichen getrennt).
pub(super) fn quote_args(files: &[String]) -> String {
    files.iter().map(|f| format!("\"{f}\"")).collect::<Vec<_>>().join(" ")
}

/// App starten – `admin` als Administrator ("runas"), `files` zum Öffnen.
pub(super) unsafe fn launch_with(g: &Group, admin: bool, files: &[String]) {
    let verb = if admin { "runas" } else { "open" };
    let exe = g.exe.as_deref();
    match launch_via(&g.key, exe, |id| in_apps_folder(id)) {
        Some(LaunchVia::Aumid) => {
            let id = g.key.strip_prefix("aumid:").unwrap_or_default();
            if !files.is_empty() {
                activate_for_files(id, files);
            } else if admin {
                shell_exec("runas", &format!("shell:AppsFolder\\{id}"), "");
            } else {
                crate::apps::launch(id);
            }
        }
        Some(LaunchVia::Exe) => {
            let args = quote_args(files);
            match exe.and_then(resolve_launch) {
                Some(LaunchTarget::Squirrel { update, exe_name, .. }) => {
                    let mut a = format!("--processStart \"{exe_name}\"");
                    if !files.is_empty() {
                        a += &format!(" --process-start-args \"{}\"", args.replace('"', "\\\""));
                    }
                    shell_exec(verb, &update, &a);
                }
                Some(LaunchTarget::Exe(p)) => {
                    shell_exec(verb, &p, &args);
                }
                None => {
                    // exe nicht (mehr) da: notfalls über die AUMID.
                    if let Some(id) = g.key.strip_prefix("aumid:") {
                        crate::apps::launch(id);
                    }
                }
            }
        }
        None => {}
    }
}

/// Dateien mit einer Paket-App öffnen (IApplicationActivationManager).
pub(super) unsafe fn activate_for_files(id: &str, files: &[String]) {
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_LOCAL_SERVER};
    use windows::Win32::UI::Shell::Common::ITEMIDLIST;
    use windows::Win32::UI::Shell::*;
    let pidls: Vec<*mut ITEMIDLIST> = files.iter().map(|f| ILCreateFromPathW(&windows::core::HSTRING::from(f.as_str()))).filter(|p| !p.is_null()).collect();
    let consts: Vec<*const ITEMIDLIST> = pidls.iter().map(|p| *p as *const _).collect();
    let result = (|| -> windows::core::Result<()> {
        let items = SHCreateShellItemArrayFromIDLists(&consts)?;
        let mgr: IApplicationActivationManager = CoCreateInstance(&ApplicationActivationManager, None, CLSCTX_LOCAL_SERVER)?;
        mgr.ActivateForFile(&windows::core::HSTRING::from(id), &items, windows::core::w!("open"))?;
        Ok(())
    })();
    for p in pidls {
        ILFree(Some(p));
    }
    if let Err(e) = result {
        log(&format!("Dateien nicht mit {id} geöffnet: {e:?}"));
    }
}

/// Kennungen, unter denen Windows die Sprunglisten einer Gruppe ablegt:
/// ausdrückliche AppUserModelID (Fenster bzw. Anheft-Eintrag), sonst aus der
/// exe abgeleitet (Explorer, App-Katalog inkl. Squirrel-Update.exe,
/// Standard-Kennung aus dem Pfad). Bei laufenden Fenstern zählt auch der
/// echte exe-Pfad (bei Squirrel-Apps mit Versionsordner).
pub(super) unsafe fn app_ids_of(g: &Group) -> Vec<String> {
    let aumid = g.key.strip_prefix("aumid:");
    let mut exes: Vec<String> = Vec::new();
    if aumid.is_none() {
        exes.extend(g.windows.iter().filter_map(|&h| exe_of(h)));
        exes.extend(g.exe.clone());
        exes.dedup();
    }
    crate::jumplist::app_ids(aumid, &exes, crate::start::app_id_for_exe)
}

/// Anheft-Eintrag, der zu dieser Gruppe gehört (Platz, Schlüssel oder – bei
/// exe-Gruppen und Paket-Apps – exe).
pub(super) fn pin_of(g: &Group) -> Option<String> {
    with(|s| s.pins.iter().find(|p| **p == g.slot || pin_matches(p, &g.key, g.exe.as_deref(), g.explicit)).cloned()).flatten()
}

/// Anheft-Schlüssel einer Gruppe: Apps mit AUMID (eigene oder aus dem Paket)
/// über die AUMID – Store-Apps überleben so Updates, Chrome-PWAs bleiben
/// eigene Buttons; sonst über die exe.
pub(super) fn pin_key_for(key: &str, exe: Option<&str>) -> String {
    if key.starts_with("aumid:") {
        return key.to_string();
    }
    match exe.filter(|e| !e.ends_with("applicationframehost.exe")) {
        Some(exe) => exe_key(exe),
        None => key.to_string(),
    }
}

/// Start-exe, die zu einer AUMID-Anheftung gemerkt wird (nicht bei Store-Apps).
pub(super) fn pin_hint_for(g: &Group) -> Option<String> {
    g.exe.clone().filter(|e| g.key.starts_with("aumid:") && !is_packaged_exe(e) && !e.ends_with("applicationframehost.exe"))
}

/// Liegt eines der Fenster vorne – auch über ein eigenes Dialogfenster davor
/// (Besitzer-Kette bis zur Wurzel, wie Windows)?
pub(super) unsafe fn front_window_of(windows: &[HWND]) -> Option<HWND> {
    let fg = GetForegroundWindow();
    if fg.is_null() {
        return None;
    }
    let root = GetAncestor(fg, GA_ROOTOWNER);
    windows.iter().copied().find(|&w| w == fg || w == root)
}

/// Klick auf einen Gruppen-Button wie bei Windows: starten, aktivieren,
/// minimieren – oder bei mehreren Fenstern durch die Fenster blättern.
pub(super) unsafe fn click_group(g: &Group) {
    match g.windows.len() {
        0 => launch(g),
        1 => {
            let h = g.windows[0];
            if front_window_of(&g.windows).is_some() && IsIconic(h) == 0 {
                ShowWindowAsync(h, SW_MINIMIZE);
            } else {
                activate(h);
            }
        }
        _ => {
            let z = by_z_order(&g.windows);
            // Ist schon eins vorne, das unterste holen – so rotiert man durch alle.
            let next = if front_window_of(&z).is_some() { z.last() } else { z.first() };
            if let Some(&h) = next {
                activate(h);
            }
        }
    }
}

pub(super) fn app_name(exe: &str) -> String {
    let stem = Path::new(exe).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let mut c = stem.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

pub(super) unsafe fn window_title(h: HWND) -> String {
    let mut buf = [0u16; 256];
    let n = GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as i32);
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// Anzeigename einer Gruppe: App-Name aus der exe, bei Store-Apps der Fenstertitel.
pub(super) unsafe fn group_name(g: &Group) -> String {
    if let Some(exe) = g.exe.as_deref().filter(|e| !e.ends_with("applicationframehost.exe")) {
        return app_name(exe);
    }
    if let Some(&h) = g.windows.first() {
        return window_title(h);
    }
    g.key.split_once(':').map(|(_, v)| v.to_string()).unwrap_or_default()
}
