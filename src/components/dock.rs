//! The OBS-style bottom dock: Scenes, Sources, (Audio Mixer: mixer.rs), Scene Transitions and Controls,
//! each a liquid-glass card.
use dioxus::prelude::*;
use crate::{components::icons::{kind_icon, Icon}, state::{Kind, Live, Sel, Side}, use_studio};

#[component]
pub fn ScenesDock() -> Element {
    let mut st = use_studio();
    // Which canvas's scenes the panel shows (None: the one you're editing). The other canvas's list is its own scene
    // switcher: a click puts that scene on the other canvas (the vertical stream, say) without leaving this editor.
    let mut shown = use_signal(|| None::<bool>);
    // Dragging a scene to a new place in the list: which one, and where it would go (before/after which scene).
    let mut sdrag = use_signal(|| None::<u32>);
    let mut sover = use_signal(|| None::<(u32, bool)>);
    // Switching which canvas you edit (at the top) brings the panel back to that canvas's scenes.
    let editing = use_memo(move || st.read().vertical);
    use_effect(move || { let _ = editing(); shown.set(None); });
    let s = st.read();
    let editing_vertical = s.vertical;
    let show_vertical = shown().unwrap_or(editing_vertical);
    let other = show_vertical != editing_vertical;
    let others: Vec<(u32, String)> = s.other_list().0.iter().map(|x| (x.id, x.name.clone())).collect();
    let other_program = s.vprogram;
    let scenes: Vec<(u32, String)> = s.scenes.iter().map(|x| (x.id, x.name.clone())).collect();
    let (program, preview, studio, sel, renaming) = (s.program, s.preview, s.studio_mode, s.sel, s.renaming);
    let on_air = matches!(s.live, Live::On | Live::Stopping);
    // The vertical canvas is on air only when a platform takes it.
    let other_on_air = on_air && (!show_vertical || s.dests.iter().any(|d| d.enabled && d.vertical));
    let only = s.scenes.len() <= 1;
    drop(s);
    let current = if studio { preview } else { program };
    let canvas = if show_vertical { "vertical" } else { "16:9" };
    rsx! {
        section { class: "dock-card glass scenes", "aria-label": "Scenes",
            div { class: "dock-head",
                div { class: "canvas-toggle mini", role: "tablist", "aria-label": "Which canvas's scenes",
                    button { role: "tab", "aria-pressed": "{!show_vertical}", title: "The 16:9 canvas's scenes", onclick: move |_| shown.set(Some(false)), Icon { name: "monitor" } "16:9" }
                    button { role: "tab", "aria-pressed": "{show_vertical}", title: "The vertical canvas's scenes (its own switcher)", onclick: move |_| shown.set(Some(true)), Icon { name: "phone" } "9:16" }
                }
                span { class: "muted", if other { "switcher" } else { "editing" } }
            }
            if other {
                div { class: "list", role: "listbox", "aria-label": "Scenes on the {canvas} canvas",
                    if others.is_empty() {
                        p { class: "muted small", "No vertical scenes yet. "
                            button { class: "linkbtn small", onclick: move |_| { let mut s = st.write(); s.set_vertical(true); s.set_vertical(false); }, "Make them from your scenes" } }
                    }
                    for (id, name) in others {
                        div { key: "o{id}", role: "option", "aria-selected": "{id == other_program}", tabindex: "0",
                            class: if id == other_program { "row-item sel" } else { "row-item" },
                            title: "Click: show it on the {canvas} canvas. Double-click: edit it.",
                            onclick: move |_| st.write().vprogram = id,
                            ondoubleclick: move |_| { let mut s = st.write(); s.vprogram = id; s.set_vertical(show_vertical); s.pick_scene(id); s.sel = Sel::Scene(id); drop(s); shown.set(None); },
                            span { class: "kind", Icon { name: if show_vertical { "phone" } else { "monitor" } } }
                            span { class: "name", "{name}" }
                            if id == other_program { span { class: if other_on_air { "badge live" } else { "badge pg" }, if other_on_air { "ON AIR" } else { "SHOWING" } } }
                        }
                    }
                }
                div { class: "dock-foot", span { class: "muted small", "Click to show it on the {canvas} canvas, double-click to edit it." } }
            } else {
            div { class: "list", role: "listbox", "aria-label": "Scenes",
                for (id, name) in scenes {
                    div { key: "{id}", role: "option", "aria-selected": "{id == current}", tabindex: "0", draggable: "true",
                        class: format!("row-item{}{}", if sel == Sel::Scene(id) || (id == current && !matches!(sel, Sel::Scene(_))) { " sel" } else { "" },
                            match sover() { Some((t, false)) if t == id && sdrag().is_some_and(|d| d != id) => " drop-above", Some((t, true)) if t == id && sdrag().is_some_and(|d| d != id) => " drop-below", _ => "" }),
                        onclick: move |_| { let mut s = st.write(); s.pick_scene(id); s.sel = Sel::Scene(id); s.side = Side::Properties; },
                        // Drag a scene up or down to reorder the list (keys 1–9 follow it).
                        ondragstart: move |_| sdrag.set(Some(id)),
                        ondragend: move |_| { sdrag.set(None); sover.set(None); },
                        ondragover: move |e: DragEvent| {
                            if sdrag().is_none() { return; }
                            e.prevent_default();
                            let after = e.element_coordinates().y >= 15.0;
                            if sover() != Some((id, after)) { sover.set(Some((id, after))); }
                        },
                        ondragleave: move |_| { if sover().map(|o| o.0) == Some(id) { sover.set(None); } },
                        ondrop: move |e: DragEvent| {
                            e.prevent_default();
                            if let (Some(from), Some((to, after))) = (sdrag(), sover()) { st.write().move_scene(from, to, after); }
                            sdrag.set(None); sover.set(None);
                        },
                        ondoubleclick: move |_| st.write().renaming = Some(id),
                        span { class: "kind", Icon { name: "clapper" } }
                        if renaming == Some(id) { Rename { id, value: name.clone(), scene: true } } else { span { class: "name", "{name}" } }
                        if id == program { span { class: if on_air { "badge live" } else { "badge pg" }, if on_air { "ON AIR" } else { "PROGRAM" } } }
                        if studio && id == preview && id != program { span { class: "badge pv", "PREVIEW" } }
                    }
                }
            }
            div { class: "dock-foot",
                button { class: "icon", title: "Add scene", "aria-label": "Add scene", onclick: move |_| st.write().add_scene(), Icon { name: "plus" } }
                button { class: "icon", title: "Remove scene", "aria-label": "Remove scene", disabled: only, onclick: move |_| { let id = st.read().edit_id(); st.write().remove_scene(id); }, Icon { name: "minus" } }
                button { class: "icon", title: "Rename scene", "aria-label": "Rename scene", onclick: move |_| { let id = st.read().edit_id(); st.write().renaming = Some(id); }, Icon { name: "pencil" } }
                button { class: "icon", title: "Move scene up (or drag scenes into the order you want)", "aria-label": "Move scene up", disabled: only,
                    onclick: move |_| { let id = st.read().edit_id(); st.write().nudge_scene(id, true); }, Icon { name: "up" } }
                button { class: "icon", title: "Move scene down (or drag scenes into the order you want)", "aria-label": "Move scene down", disabled: only,
                    onclick: move |_| { let id = st.read().edit_id(); st.write().nudge_scene(id, false); }, Icon { name: "down" } }
            }
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Drop { Above, Below, Into }

#[component]
pub fn SourcesDock() -> Element {
    let mut st = use_studio();
    let drag = use_signal(|| None::<u32>);
    let over = use_signal(|| None::<(u32, Drop)>);
    let s = st.read();
    let ids: Vec<u32> = s.edit_scene().layers.iter().map(|l| l.id).collect();
    let scene_name = s.edit_scene().name.clone();
    let (add_menu, sel) = (s.add_menu, s.sel);
    let has_pages = s.has_pages();
    drop(s);
    let mut existing = use_signal(|| false);
    rsx! {
        section { class: "dock-card glass sources", "aria-label": "Sources",
            div { class: "dock-head", h2 { "Sources" } span { class: "muted", "{scene_name}" } }
            div { class: "list tree", role: "tree",
                if ids.is_empty() { p { class: "muted pad", "No sources. Press + to add one, or add a widget from Widgets." } }
                for id in ids { LayerNode { key: "{id}", id, depth: 0, drag, over } }
            }
            div { class: "dock-foot",
                button { class: "icon", title: "Add source", "aria-label": "Add source", "aria-haspopup": "menu", "aria-expanded": "{add_menu}",
                    onclick: move |e| { e.stop_propagation(); let v = !st.read().add_menu; st.write().add_menu = v; }, Icon { name: "plus" } }
                button { class: "icon", title: "Remove source", "aria-label": "Remove source", disabled: !matches!(sel, Sel::Source(_)),
                    onclick: move |_| { let mut s = st.write(); if let Sel::Source(id) = s.sel { s.remove(id); s.sel = Sel::None; } }, Icon { name: "minus" } }
                button { class: "icon", title: "Move up", "aria-label": "Move source up", disabled: !matches!(sel, Sel::Source(_)),
                    onclick: move |_| { let mut s = st.write(); if let Sel::Source(id) = s.sel { s.nudge_order(id, true) } }, Icon { name: "up" } }
                button { class: "icon", title: "Move down", "aria-label": "Move source down", disabled: !matches!(sel, Sel::Source(_)),
                    onclick: move |_| { let mut s = st.write(); if let Sel::Source(id) = s.sel { s.nudge_order(id, false) } }, Icon { name: "down" } }
                button { class: "icon", title: "Refresh all browser sources and widgets (both canvases): their pages load again", "aria-label": "Refresh all browser sources and widgets", disabled: !has_pages,
                    onclick: move |_| { st.write().refresh_pages(None); }, Icon { name: "refresh" } }
            }
            if add_menu {
                div { class: "menu glass addmenu", role: "menu", onclick: move |e| e.stop_propagation(),
                    if existing() {
                        button { role: "menuitem", class: "back", onclick: move |_| existing.set(false), Icon { name: "chev-r" } "Back" }
                        for (sid, name, scene, k) in st.read().all_sources() {
                            button { key: "{sid}", role: "menuitem", onclick: move |_| { st.write().add_existing(sid); existing.set(false); }, Icon { name: kind_icon(k) } "{name}" span { class: "muted small", " · {scene}" } }
                        }
                    } else {
                    button { role: "menuitem", title: "Reuse an overlay, widget, camera or picture you already have (from either canvas): the same overlay runs once, like one OBS source", onclick: move |_| existing.set(true), Icon { name: "plus" } "Add existing (reuse)…" }
                    div { class: "menu-sep" }
                    button { role: "menuitem", onclick: move |_| st.write().add_audio(false), Icon { name: "mic" } "Audio Input Capture" }
                    button { role: "menuitem", onclick: move |_| st.write().add_audio(true), Icon { name: "vol" } "Audio Output Capture" }
                    if cfg!(target_os = "windows") {
                        button { role: "menuitem", title: "One app's sound only (pick the app in the mixer)", onclick: move |_| st.write().add_app_audio(), Icon { name: "vol" } "Application Audio Capture" }
                    }
                    for k in Kind::SOURCES {
                        button { role: "menuitem", onclick: move |_| st.write().add_source(k), Icon { name: kind_icon(k) } "{k.label()}" }
                    }
                    button { role: "menuitem", onclick: move |_| st.write().add_vtuber(), Icon { name: "users" } "VTuber Model (AI chroma key)" }
                    div { class: "menu-sep" }
                    button { role: "menuitem", onclick: move |_| { let mut s = st.write(); s.add_menu = false; s.page = crate::state::Page::Widgets; }, Icon { name: "zap" } "Widgets…" }
                    }
                }
            }
        }
    }
}

#[component]
fn LayerNode(id: u32, depth: u32, drag: Signal<Option<u32>>, over: Signal<Option<(u32, Drop)>>) -> Element {
    let mut st = use_studio();
    let mut drag = drag; let mut over = over;
    let s = st.read();
    let Some(src) = s.source(id) else { return rsx! {} };
    let (name, kind, visible, locked, open) = (src.name.clone(), src.kind, src.visible, src.locked, src.open);
    let children: Vec<u32> = src.children.iter().map(|c| c.id).collect();
    let selected = s.sel == Sel::Source(id);
    let renaming = s.renaming == Some(id);
    drop(s);
    let folder = kind == Kind::Folder;
    let drop_class = match over() { Some((t, Drop::Above)) if t == id => " drop-above", Some((t, Drop::Below)) if t == id => " drop-below", Some((t, Drop::Into)) if t == id => " drop-into", _ => "" };
    let class = format!("row-item{}{}{}", if selected { " sel" } else { "" }, if visible { "" } else { " hidden-src" }, drop_class);
    rsx! {
        div { role: "treeitem", "aria-selected": "{selected}",
            div { class: "{class}", style: "--d:{depth}", tabindex: "0", draggable: "true",
                onclick: move |_| { let mut s = st.write(); s.sel = Sel::Source(id); s.side = Side::Properties; },
                ondoubleclick: move |_| st.write().renaming = Some(id),
                ondragstart: move |_| drag.set(Some(id)),
                ondragend: move |_| { drag.set(None); over.set(None); },
                ondragover: move |e: DragEvent| {
                    e.prevent_default();
                    let y = e.element_coordinates().y;
                    let zone = if folder && y > 8.0 && y < 22.0 { Drop::Into } else if y < 15.0 { Drop::Above } else { Drop::Below };
                    if over() != Some((id, zone)) { over.set(Some((id, zone))); }
                },
                ondragleave: move |_| { if over().map(|o| o.0) == Some(id) { over.set(None); } },
                ondrop: move |e: DragEvent| {
                    e.prevent_default();
                    if let (Some(from), Some((to, zone))) = (drag(), over()) { st.write().move_layer(from, to, zone == Drop::Below, zone == Drop::Into); }
                    drag.set(None); over.set(None);
                },
                if folder {
                    button { class: "tw icon", "aria-label": if open { "Collapse" } else { "Expand" },
                        onclick: move |e| { e.stop_propagation(); if let Some(f) = st.write().source_mut(id) { f.open = !f.open; } },
                        Icon { name: if open { "chev-d" } else { "chev-r" } }
                    }
                }
                span { class: "kind", Icon { name: kind_icon(kind) } }
                if renaming { Rename { id, value: name.clone(), scene: false } } else { span { class: "name", title: "{kind.label()}", "{name}" } }
                span { class: "acts",
                    if kind.is_page() {
                        button { class: "icon", title: "Refresh: load the page again", "aria-label": "Refresh {name}",
                            onclick: move |e| { e.stop_propagation(); st.write().refresh_pages(Some(id)); }, Icon { name: "refresh" } }
                    }
                    button { class: if visible { "icon on" } else { "icon" }, title: if visible { "Hide" } else { "Show" }, "aria-pressed": "{visible}",
                        onclick: move |e| { e.stop_propagation(); if let Some(x) = st.write().source_mut(id) { x.visible = !x.visible; } },
                        Icon { name: if visible { "eye" } else { "eye-off" } } }
                    button { class: if locked { "icon on" } else { "icon" }, title: if locked { "Unlock" } else { "Lock" }, "aria-pressed": "{locked}",
                        onclick: move |e| { e.stop_propagation(); if let Some(x) = st.write().source_mut(id) { x.locked = !x.locked; } },
                        Icon { name: if locked { "lock" } else { "unlock" } } }
                }
            }
            if folder && open { for c in children { LayerNode { key: "{c}", id: c, depth: depth + 1, drag, over } } }
        }
    }
}

/// Inline rename box: Enter or leaving the box saves, Escape cancels.
#[component]
pub fn Rename(id: u32, value: String, scene: bool) -> Element {
    let mut st = use_studio();
    let mut text = use_signal(|| value.clone());
    let mut save = move || {
        let v = text().trim().to_string();
        let mut s = st.write();
        if !v.is_empty() {
            if scene { if let Some(sc) = s.scenes.iter_mut().find(|x| x.id == id) { sc.name = v; } }
            else if let Some(x) = s.source_mut(id) { x.name = v; }
        }
        s.renaming = None;
    };
    rsx! {
        input { class: "rename", value: "{text}", maxlength: "60", "aria-label": "Name",
            onmounted: move |e| async move { let _ = e.set_focus(true).await; },
            onclick: move |e| e.stop_propagation(),
            oninput: move |e| text.set(e.value()),
            onkeydown: move |e: KeyboardEvent| { e.stop_propagation(); match e.key() { Key::Enter => save(), Key::Escape => st.write().renaming = None, _ => {} } },
            onblur: move |_| { if st.read().renaming == Some(id) { save() } },
        }
    }
}

#[component]
pub fn TransitionsDock() -> Element {
    let mut st = use_studio();
    let s = st.read();
    let (tr, ms, studio) = (s.transition.clone(), s.transition_ms, s.studio_mode);
    drop(s);
    let pct = (ms - 50.0) / 1950.0 * 100.0;
    rsx! {
        section { class: "dock-card glass transitions", "aria-label": "Scene transitions",
            div { class: "dock-head", h2 { "Transitions" } }
            div { class: "stack",
                select { onkeydown: move |e: KeyboardEvent| e.stop_propagation(), class: "sel", "aria-label": "Transition", value: "{tr}", onchange: move |e| st.write().transition = e.value(),
                    for t in ["Cut", "Fade", "Swipe", "Slide", "Stinger", "Luma Wipe"] { option { value: "{t}", selected: tr == t, "{t}" } }
                }
                label { class: "lbl", "Duration" span { class: "mono", "{ms:.0} ms" } }
                input { onkeydown: move |e: KeyboardEvent| e.stop_propagation(), r#type: "range", min: "50", max: "2000", step: "50", value: "{ms}", style: "--p:{pct}%", "aria-label": "Transition duration", disabled: tr == "Cut",
                    oninput: move |e| { if let Ok(v) = e.value().parse::<f64>() { st.write().transition_ms = v } } }
                p { class: "muted small", if studio { "Used by the Transition button between Preview and Program." } else { "Used when you switch scenes. Turn on Studio Mode to line up the next scene first." } }
            }
        }
    }
}

#[component]
pub fn ControlsDock() -> Element {
    let mut st = use_studio();
    let s = st.read();
    let (live, rec, studio) = (s.live, s.recording, s.studio_mode);
    let l2d = s.live2d_on();
    drop(s);
    rsx! {
        section { class: "dock-card glass controls", "aria-label": "Controls",
            div { class: "dock-head", h2 { "Controls" } }
            div { class: "stack",
                button { class: if live == Live::Off { "pill wide live" } else { "pill wide live on" }, disabled: matches!(live, Live::Starting | Live::Stopping),
                    onclick: move |_| crate::components::golive::go_live_clicked(st),
                    span { class: "dot" } match live { Live::Off => "Start Streaming", Live::Starting => "Connecting…", Live::On => "Stop Streaming", Live::Stopping => "Stopping…" } }
                button { class: "pill wide ghost l2d-toggle", "aria-pressed": "{l2d}", title: "Your Live2D avatar, moved by the front camera", onclick: move |_| st.write().toggle_live2d(), Icon { name: "users" } if l2d { "Live2D avatar: On" } else { "Live2D avatar: Off" } }
                button { class: if rec { "pill wide rec on" } else { "pill wide rec" }, onclick: move |_| { let v = !st.read().recording; st.write().recording = v; },
                    span { class: "dot" } if rec { "Stop Recording" } else { "Start Recording" } }
                button { class: "pill wide ghost", "aria-pressed": "{studio}", onclick: move |_| { let mut s = st.write(); s.studio_mode = !s.studio_mode; s.preview = s.program; },
                    Icon { name: "columns" } "Studio Mode" }
                if cfg!(target_os = "windows") { IchirinButton {} }
            }
        }
    }
}

/// Ichirin's button: turns the automatic swear filter on or off, and says what it's doing.
#[component]
pub fn IchirinButton() -> Element {
    let mut st = use_studio();
    let on = st.read().obs.ichirin;
    let mut tick = use_signal(|| 0u32);
    use_future(move || async move { loop { tokio::time::sleep(std::time::Duration::from_millis(700)).await; tick += 1; } });
    let _ = tick();
    let running = { let s = st.read(); s.live != Live::Off || s.recording };
    let (status, bad) = ichirin_status(on, running);
    rsx! {
        button { class: if on { "pill wide ghost ichirin on" } else { "pill wide ghost ichirin" }, "aria-pressed": "{on}",
            title: "Automatic swear filter: bleeps swear words on your mic. While it's on, your stream and recordings run 3 seconds behind so words are caught before they air.",
            onclick: move |_| { let v = !st.read().obs.ichirin; st.write().obs.ichirin = v; crate::censor::configure(v, &st.read().obs.bleep_words.clone()); if v { crate::censor::fetch_start(); } },
            Icon { name: "mic" } "Ichirin's button" }
        span { class: if bad { "ichirin-note err" } else { "ichirin-note" }, "{status}" }
    }
}

/// What Ichirin's button is doing, in a few words (and whether it's a problem).
pub fn ichirin_status(on: bool, running: bool) -> (String, bool) {
    if !on { return ("Off · bleeps swear words on your mic when on".into(), false); }
    match crate::censor::fetch_state() {
        Some((p, None)) => (format!("Getting the speech model… {p}%"), false),
        Some((_, Some(e))) => (e, true),
        None if !crate::censor::ready() => ("Getting the speech model…".into(), false),
        None if running && !crate::censor::active_now() => ("On · starts with your next stream or recording".into(), false),
        None if running => (match crate::censor::bleeped() { 0 => "Listening · stream runs 3 s behind".to_string(), 1 => "Listening · 1 word bleeped".to_string(), n => format!("Listening · {n} words bleeped") }, false),
        None => ("On · your stream will run 3 s behind and bleep swears".into(), false),
    }
}

/// Phones: one panel at a time under the canvas, picked with these tabs (hidden on desktop, where every
/// panel is visible at once).
#[component]
pub fn MobileTabs() -> Element {
    let mut st = use_studio();
    let (tab, side) = { let s = st.read(); (s.mtab, s.side) };
    let on = |t: &str, sd: Option<crate::state::Side>| if tab == t && sd.map(|x| x == side).unwrap_or(true) { "on" } else { "" };
    rsx! {
        nav { class: "mtabs glass", role: "tablist", "aria-label": "Panels",
            button { role: "tab", class: on("sources", None), onclick: move |_| st.write().mtab = "sources", Icon { name: "layout" } "Sources" }
            button { role: "tab", class: on("audio", None), onclick: move |_| st.write().mtab = "audio", Icon { name: "vol" } "Audio" }
            button { role: "tab", class: on("side", Some(crate::state::Side::Chat)), onclick: move |_| { let mut s = st.write(); s.mtab = "side"; s.side = crate::state::Side::Chat; }, Icon { name: "chat" } "Chat" }
            button { role: "tab", class: on("side", Some(crate::state::Side::Properties)), onclick: move |_| { let mut s = st.write(); s.mtab = "side"; s.side = crate::state::Side::Properties; }, Icon { name: "sliders" } "Edit" }
            button { role: "tab", class: on("transitions", None), onclick: move |_| st.write().mtab = "transitions", Icon { name: "swap" } "Studio" }
        }
    }
}
