//! Aus `bar.rs` ausgelagert: Animationen (Knopf-Federn, Ziehen, Pulsieren), Glow-Sync.

use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::atomic::{ AtomicPtr, Ordering };
use std::time::Instant;


use super::*;

/// Animierte Werte der Leiste. Ziele kommen aus Layout und Zustand,
/// `step_anim` nähert die aktuellen Werte jedes Bild weich an.
#[derive(Default, Clone)]
pub(super) struct Anim {
    /// Hover-Stärke 0..1 je Element.
    pub(super) hover: HashMap<String, f32>,
    /// Breite des Laufend-Strichs (Pixel) je Gruppe.
    pub(super) ind: HashMap<String, f32>,
    /// Einblenden neuer Buttons 0..1.
    pub(super) appear: HashMap<String, f32>,
    /// Aktuelle linke Kante (Pixel) je Gruppe – Buttons rutschen weich nach.
    pub(super) x: HashMap<String, f32>,
    /// Zuletzt gedrückter Button (Feder-Effekt).
    pub(super) press: Option<(String, Instant)>,
}

pub(super) const PRESS_S: f32 = 0.28;

pub(super) fn hit_id(hit: Hit, groups: &[Group]) -> Option<String> {
    Some(match hit {
        Hit::Start => "start".into(),
        Hit::Task(i) => format!("g:{}", groups.get(i)?.key),
        Hit::Tray(i) => format!("t:{i}"),
        Hit::Chevron => "chevron".into(),
        Hit::More => "more".into(),
        Hit::Search => "search".into(),
        Hit::TaskView => "taskview".into(),
        Hit::Kbd => "kbd".into(),
        Hit::Status => "status".into(),
        Hit::Clock => "clock".into(),
        Hit::Usage => "usage".into(),
        Hit::Desktop => "desktop".into(),
        Hit::TaskMgr => "taskmgr".into(),
        Hit::None => return None,
    })
}

pub(super) fn approach(v: &mut f32, target: f32, speed: f32, eps: f32, moving: &mut bool) {
    let d = target - *v;
    if d.abs() <= eps {
        *v = target;
    } else {
        *v += d * speed;
        *moving = true;
    }
}

/// Animation anstoßen (läuft mit ~60 fps, bis alles ruht).
pub(super) unsafe fn kick(hwnd: HWND) {
    // Den Animationszustand teilen sich alle Leisten; rechnen darf immer nur
    // eine (die zuletzt angestoßene). Zwei Leisten mit unterschiedlicher
    // Skalierung oder Breite zögen ihn sonst endlos in verschiedene Richtungen.
    let prev = ANIM_OWNER.swap(hwnd, Ordering::Relaxed);
    if !prev.is_null() && prev != hwnd {
        KillTimer(prev, TIMER_ANIM);
        // Andere Leiste (anderer Bildschirm, andere Breite und Skalierung):
        // deren Positionen nicht übernehmen – sonst rutschen die Buttons beim
        // Wechsel des Bildschirms erst an ihren Platz. Jeder Eintrag beginnt
        // wieder beim Ziel (`or_insert` in `step_anim`).
        with(|s| s.anim.x.clear());
    }
    SetTimer(hwnd, TIMER_ANIM, 16, None);
}

/// Leiste, deren Layout die Animation gerade antreibt.
pub(super) static ANIM_OWNER: AtomicPtr<c_void> = AtomicPtr::new(null_mut());


/// Gleiten (anim.x, entlang der Leiste – senkrecht also nach y) gilt nur für
/// die Leiste, die es berechnet; die anderen zeichnen ihre Buttons an der
/// Zielposition.
pub(super) fn animates_positions(hwnd: HWND) -> bool {
    let owner = ANIM_OWNER.load(Ordering::Relaxed);
    owner == hwnd || (owner.is_null() && hwnd == self::hwnd())
}

/// Während des Ziehens: Button folgt der Maus, die anderen weichen aus.
/// `true`, wenn gerade gezogen wird (dann kein normales Hover). Senkrecht
/// zählt die Bewegung nach y, waagerecht die nach x.
pub(super) unsafe fn drag_move(hwnd: HWND, x: i32, y: i32) -> bool {
    let vertical = crate::display::edge().vertical();
    let pos = along(vertical, x, y);
    let Some((l, _)) = current_layout(hwnd) else { return false };
    let dpi = bar_dpi(hwnd);
    let moving = with(|s| {
        let d = dpi;
        let drag = s.drag.as_mut()?;
        drag.pos = pos;
        if !drag.active {
            // Mit Finger/Stift wackelt ein Tipp mehr – erst ab größerer Strecke ziehen.
            let threshold = if from_touch() { 20 } else { 6 };
            if (pos - drag.start).abs() < px(d, threshold) {
                return Some(false);
            }
            drag.active = true;
            s.anim.press = None;
        }
        let slot = drag.slot.clone();
        let cur = s.groups.iter().position(|g| g.slot == slot)?;
        let target = drop_index(&l.tasks, vertical, cur, pos);
        if target != cur && target < s.groups.len() {
            let g = s.groups.remove(cur);
            s.groups.insert(target, g);
            s.order = s.groups.iter().map(|g| g.slot.clone()).collect();
        }
        Some(true)
    })
    .flatten();
    if moving != Some(true) {
        return false;
    }
    crate::tooltip::hide();
    crate::preview::hide();
    kick(hwnd);
    InvalidateRect(hwnd, null(), 0);
    true
}

/// Ziehen beenden. Angeheftete Apps behalten die neue Reihenfolge dauerhaft.
/// `true`, wenn wirklich gezogen wurde (dann ist es kein Klick).
pub(super) unsafe fn drag_end(hwnd: HWND) -> bool {
    let Some(drag) = with(|s| s.drag.take()).flatten() else { return false };
    ReleaseCapture();
    if !drag.active {
        return false;
    }
    with(|s| {
        let mut pins: Vec<String> = s.groups.iter().filter(|g| s.pins.contains(&g.slot)).map(|g| g.slot.clone()).collect();
        for p in &s.pins {
            if !pins.contains(p) {
                pins.push(p.clone());
            }
        }
        s.pins = pins;
        save_pins(&s.pins, &s.pin_exe);
    });
    kick(hwnd);
    InvalidateRect(hwnd, null(), 0);
    true
}

/// Ein Animationsschritt: (bewegt sich noch etwas außer dem Blinken?,
/// Gruppen, deren Button gerade pulsiert). Pulsieren allein braucht kein
/// Neuzeichnen der ganzen Leiste – nur dieser Buttons.
pub(super) unsafe fn step_anim(hwnd: HWND) -> (bool, Vec<usize>) {
    let Some((l, _)) = current_layout(hwnd) else { return (false, Vec::new()) };
    let dpi = bar_dpi(hwnd);
    let fg = GetForegroundWindow();
    let vertical = crate::display::edge().vertical();
    let mut bar_origin = POINT { x: 0, y: 0 };
    ClientToScreen(hwnd, &mut bar_origin);
    let (moving, new_buttons, pulsing) = with(|s| {
        let d = dpi;
        let mut moving = false;
        let hover_id = hit_id(s.hover, &s.groups);
        if let Some(id) = &hover_id {
            s.anim.hover.entry(id.clone()).or_insert(0.0);
        }
        for (id, v) in s.anim.hover.iter_mut() {
            let target = if Some(id) == hover_id.as_ref() { 1.0 } else { 0.0 };
            approach(v, target, 0.22, 0.01, &mut moving);
        }
        s.anim.hover.retain(|id, v| *v > 0.0 || Some(id) == hover_id.as_ref());

        let had_buttons = !s.anim.x.is_empty();
        let mut new_buttons = Vec::new();
        let mut live = Vec::with_capacity(s.groups.len());
        for (i, g) in s.groups.iter().enumerate() {
            let Some(r) = l.tasks.get(i) else { continue };
            let id = format!("g:{}", g.key);
            let ind = if g.windows.is_empty() {
                0.0
            } else if g.windows.contains(&fg) {
                px(d, 16) as f32
            } else {
                px(d, 6) as f32
            };
            approach(s.anim.ind.entry(id.clone()).or_insert(0.0), ind, 0.22, 0.3, &mut moving);
            approach(s.anim.appear.entry(id.clone()).or_insert(0.0), 1.0, 0.16, 0.01, &mut moving);
            if !s.anim.x.contains_key(&id) && had_buttons {
                new_buttons.push(along(vertical, bar_origin.x, bar_origin.y) + mid(vertical, r));
            }
            // Relativ zum Startknopf: Haupt- und Zweitleiste haben verschiedene
            // Breiten. Gleiten entlang der Leiste (senkrecht nach y).
            let rel = (lead(vertical, r) - lead(vertical, &l.start)) as f32;
            approach(s.anim.x.entry(id.clone()).or_insert(rel), rel, 0.22, 0.5, &mut moving);
            live.push(id);
        }
        s.anim.ind.retain(|k, _| live.contains(k));
        s.anim.appear.retain(|k, _| live.contains(k));
        s.anim.x.retain(|k, _| live.contains(k));
        if let Some((_, t0)) = &s.anim.press {
            if t0.elapsed().as_secs_f32() < PRESS_S {
                moving = true;
            } else {
                s.anim.press = None;
            }
        }
        // Aufmerksamkeit pulsiert etwa sieben Mal, danach leuchtet sie ruhig –
        // nur für Fenster mit Button (z. B. nicht auf einem anderen Desktop).
        s.attention.retain(|&(w, _)| IsWindow(w) != 0);
        let pulsing: Vec<usize> = s.groups.iter().enumerate().filter(|(_, g)| s.attention_of(&g.windows).is_some_and(attention_pulsing)).map(|(i, _)| i).collect();
        (moving, new_buttons, pulsing)
    })
    .unwrap_or((false, Vec::new(), Vec::new()));
    // Neu geöffnete App: Lichtimpuls im Leuchtrand.
    for at in new_buttons {
        crate::glow::flash(at);
    }
    (moving, pulsing)
}

/// Leuchtrand mit Hover-Position und Aufmerksamkeits-Buttons versorgen.
pub(super) unsafe fn sync_glow(hwnd: HWND) {
    if hwnd != self::hwnd() {
        crate::glow::set_hover(None);
        return;
    }
    let Some((l, _)) = current_layout(hwnd) else { return };
    // Positionen entlang der Leiste (Bildschirm-x, senkrecht Bildschirm-y).
    let vertical = crate::display::edge().vertical();
    let mut origin = POINT { x: 0, y: 0 };
    ClientToScreen(hwnd, &mut origin);
    let origin = along(vertical, origin.x, origin.y);
    let hover_hit = with(|s| if s.hover_hwnd == hwnd { s.hover } else { Hit::None }).unwrap_or(Hit::None);
    let hover = rect_of(hwnd, hover_hit).map(|r| origin + mid(vertical, &r));
    let Some(attention) = with(|s| {
        s.attention.retain(|&(w, _)| IsWindow(w) != 0);
        let attention = s
            .groups
            .iter()
            .enumerate()
            .filter_map(|(i, g)| Some((origin + mid(vertical, l.tasks.get(i)?), s.attention_since(&g.windows)?)))
            .collect::<Vec<(i32, Instant)>>();
        attention
    }) else {
        return;
    };
    crate::glow::set_hover(hover);
    crate::glow::set_attention(attention);
}

// ----------------------------------------------- Vollbild & maximierte Fenster
