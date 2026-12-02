//! Search everything (Ctrl+K or the search button in the top bar): scenes, sources, actions (Go Live,
//! record, mute…), adding sources and widgets, pages and Settings tabs. Type a few letters, then Enter
//! or click. Arrow keys move through the results.
use dioxus::prelude::*;
use crate::{components::icons::{kind_icon, Icon}, state::{Kind, Live, Page, Sel, Side, Studio}, use_studio};

#[derive(Clone, PartialEq)]
enum Act {
    Scene(u32), Source(u32), Page(Page), Settings(&'static str), Add(Kind),
    Collection(String, Option<u32>), Vtuber, Dual, RefreshPages, GoLive, Record, StudioMode, Zen, Safe, Mute(u32), Vertical(bool), SignIn, ScanScenes, ImportObs, Chat,
}

#[derive(Clone, PartialEq)]
struct Item { group: &'static str, label: String, words: String, icon: &'static str, act: Act }

fn items(s: &Studio, signed_in: bool) -> Vec<Item> {
    let mut v = vec![];
    let it = |group, label: String, words: &str, icon, act| Item { group, words: format!("{} {}", label, words).to_lowercase(), label, icon, act };
    for (i, sc) in s.scenes.iter().enumerate() {
        v.push(it("Scenes", sc.name.clone(), &format!("scene switch {}", i + 1), "layout", Act::Scene(sc.id)));
    }
    fn walk(list: &[crate::state::Source], scene: &str, out: &mut Vec<(u32, String, String, Kind)>) {
        for x in list { if x.kind == Kind::Folder { walk(&x.children, scene, out) } else { out.push((x.id, x.name.clone(), scene.to_string(), x.kind)) } }
    }
    let mut srcs = vec![];
    for sc in &s.scenes { walk(&sc.layers, &sc.name, &mut srcs); }
    for (cname, scenes, active) in s.collections() {
        if !active {
            v.push(it("Collections", format!("Collection: {cname}"), "scene collection open switch", "folder", Act::Collection(cname.clone(), None)));
            for (id, n) in scenes { v.push(it("Scenes", format!("{n} · {cname}"), "scene switch collection", "layout", Act::Collection(cname.clone(), Some(id)))); }
        }
    }
    for (id, name, scene, k) in srcs { v.push(it("Sources", format!("{name} · {scene}"), &format!("source {}", k.label()), kind_icon(k), Act::Source(id))); }
    let on = matches!(s.live, Live::On | Live::Stopping);
    v.push(it("Actions", if on { "End stream".into() } else { "Go Live".into() }, "stream start multistream twitch kick youtube", "zap", Act::GoLive));
    v.push(it("Actions", if s.recording { "Stop recording".into() } else { "Start recording".into() }, "rec record", "video", Act::Record));
    v.push(it("Actions", if s.studio_mode { "Turn off Studio Mode".into() } else { "Turn on Studio Mode".into() }, "preview program transition", "columns", Act::StudioMode));
    v.push(it("Actions", if s.zen { "Exit Zen Mode".into() } else { "Zen Mode".into() }, "hide panels focus", "maximize", Act::Zen));
    v.push(it("Actions", if s.safe_zones { "Hide safe zones".into() } else { "Show safe zones".into() }, "guides", "square", Act::Safe));
    v.push(it("Actions", if s.vertical { "Edit horizontal canvas".into() } else { "Edit vertical canvas".into() }, "vertical 9:16 portrait phone tiktok shorts horizontal 16:9", "phone", Act::Vertical(!s.vertical)));
    for c in &s.channels {
        v.push(it("Audio", format!("{} {}", if c.muted { "Unmute" } else { "Mute" }, c.name), "audio mic aux desktop sound mixer", if c.muted { "vol" } else { "vol-x" }, Act::Mute(c.id)));
    }
    v.push(it("Actions", "Open chat".into(), "combined chat twitch kick youtube messages", "chat", Act::Chat));
    if s.has_pages() { v.push(it("Actions", "Refresh browser sources and widgets".into(), "refresh reload browser source page widget overlay cache twitch chat alerts", "refresh", Act::RefreshPages)); }
    if !signed_in { v.push(it("Account", "Sign in with Atlas".into(), "login account widgets twitch kick", "users", Act::SignIn)); }
    for k in Kind::SOURCES { v.push(it("Add source", format!("Add {}", k.label()), "new source capture card camera webcam screen monitor window game", kind_icon(k), Act::Add(k))); }
    v.push(it("Add source", "Add VTuber Model".into(), "vtuber vtube studio vseeface warudo avatar model ai chroma key green screen", "users", Act::Vtuber));
    for k in Kind::WIDGETS { v.push(it("Add widget", format!("Add {}", k.label()), "widget atlas overlay", kind_icon(k), Act::Add(k))); }
    for (p, name, icon) in [(Page::Editor, "Editor", "layout"), (Page::Widgets, "Widgets", "zap"), (Page::Stats, "Stats", "chart"), (Page::Settings, "Settings", "sliders")] {
        v.push(it("Pages", name.into(), "page go to open", icon, Act::Page(p)));
    }
    for (t, words) in [("General", "performance lite quality updates demo"), ("Output", "encoder bitrate nvenc hevc x264 recording path format"), ("Video", "resolution fps canvas downscale"),
                       ("Audio", "sample rate channels devices"), ("Hotkeys", "keys shortcuts keyboard"), ("Advanced", "priority process color renderer")] {
        v.push(it("Settings", format!("Settings: {t}"), words, "sliders", Act::Settings(t)));
    }
    v.push(it("Settings", "Stream Deck: pairing code and plugin".into(), "stream deck elgato plugin buttons keys", "sliders", Act::Settings("General")));
    v.push(it("Actions", if s.dual { "Hide the side-by-side vertical canvas".into() } else { "Show horizontal and vertical side by side".into() }, "dual vertical side by side", "columns", Act::Dual));
    v.push(it("Settings", "Import settings from OBS".into(), "obs import", "down", Act::ImportObs));
    v.push(it("Settings", "Scan for OBS / Streamlabs scenes".into(), "import scenes streamlabs obs", "reset", Act::ScanScenes));
    v
}

fn run(mut st: Signal<Studio>, acc: Signal<crate::account::Account>, act: Act) {
    match act {
        Act::SignIn => { st.write().palette = false; crate::account::sign_in(acc, st); return; }
        Act::GoLive => { st.write().palette = false; crate::components::golive::go_live_clicked(st); return; }
        _ => {}
    }
    let mut s = st.write();
    s.palette = false;
    match act {
        Act::Scene(id) => { s.page = Page::Editor; s.pick_scene(id); s.sel = Sel::Scene(id); }
        Act::Source(id) => {
            if let Some(sc) = s.scene_of(id) { s.pick_scene(sc); }
            s.page = Page::Editor; s.sel = Sel::Source(id); s.side = Side::Properties;
        }
        Act::Page(p) => s.page = p,
        Act::Settings(t) => { s.page = Page::Settings; s.settings_tab = t.to_string(); }
        Act::Add(k) => { s.page = Page::Editor; s.add_source(k); }
        Act::Collection(n, sc) => { s.page = Page::Editor; s.switch_collection(&n, sc); }
        Act::Vtuber => { s.page = Page::Editor; s.add_vtuber(); }
        Act::Dual => { s.page = Page::Editor; s.dual = !s.dual; }
        Act::Record => s.recording = !s.recording,
        Act::StudioMode => { s.studio_mode = !s.studio_mode; s.preview = s.program; }
        Act::Zen => s.zen = !s.zen,
        Act::Safe => s.safe_zones = !s.safe_zones,
        Act::RefreshPages => { s.refresh_pages(None); }
        Act::Vertical(v) => { s.page = Page::Editor; s.set_vertical(v); }
        Act::Mute(id) => if let Some(c) = s.channels.iter_mut().find(|c| c.id == id) { c.muted = !c.muted },
        Act::Chat => { s.side = Side::Chat; if s.zen { s.zen = false; } }
        Act::ScanScenes => {
            let found = crate::scene_import::scan();
            if found.is_empty() { s.import_note = Some("No OBS Studio or Streamlabs Desktop scenes were found on this PC.".into()); } else { s.import_offer = found; }
        }
        Act::ImportObs => { s.page = Page::Settings; s.settings_tab = "General".into(); }
        Act::SignIn | Act::GoLive => {}
    }
}

#[component]
pub fn Palette() -> Element {
    let st = use_studio();
    if !st.read().palette { return rsx! {} }
    rsx! { PaletteBox {} }
}

#[component]
fn PaletteBox() -> Element {
    let mut st = use_studio();
    let acc = use_context::<Signal<crate::account::Account>>();
    let mut q = use_signal(String::new);
    let mut cur = use_signal(|| 0usize);
    let all = items(&st.read(), acc.read().signed_in());
    let query = q().to_lowercase();
    let words: Vec<&str> = query.split_whitespace().collect();
    let mut found: Vec<Item> = all.into_iter().filter(|i| words.iter().all(|w| i.words.contains(w))).collect();
    if !query.is_empty() { found.sort_by_key(|i| !i.label.to_lowercase().starts_with(&query)); }
    // With nothing typed: scenes and the main actions first.
    let found: Vec<Item> = if query.is_empty() { found.into_iter().filter(|i| matches!(i.group, "Scenes" | "Actions" | "Collections")).take(14).collect() } else { found.into_iter().take(14).collect() };
    let n = found.len();
    let sel = cur().min(n.saturating_sub(1));
    let pick = found.get(sel).map(|i| i.act.clone());
    rsx! {
        div { class: "scrim", onclick: move |_| st.write().palette = false }
        div { class: "palette glass", role: "dialog", "aria-label": "Search", onclick: move |e| e.stop_propagation(),
            div { class: "pal-in",
                Icon { name: "search" }
                input { class: "txt", autofocus: true, placeholder: "Search scenes, sources, actions, settings…", value: "{q}", "aria-label": "Search",
                    onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                    oninput: move |e| { q.set(e.value()); cur.set(0); },
                    onkeydown: move |e: KeyboardEvent| {
                        e.stop_propagation();
                        match e.key() {
                            Key::ArrowDown => { e.prevent_default(); if n > 0 { cur.set((sel + 1) % n); } }
                            Key::ArrowUp => { e.prevent_default(); if n > 0 { cur.set((sel + n - 1) % n); } }
                            Key::Enter => if let Some(a) = pick.clone() { run(st, acc, a) },
                            Key::Escape => st.write().palette = false,
                            _ => {}
                        }
                    } }
                span { class: "kbd", "Esc" }
            }
            div { class: "pal-list", role: "listbox",
                if n == 0 { p { class: "muted pal-empty", "Nothing matches “{q}”." } }
                for (i, item) in found.into_iter().enumerate() {
                    button { key: "{i}-{item.label}", role: "option", class: if i == sel { "pal-item on" } else { "pal-item" }, "aria-selected": "{i == sel}",
                        onmouseenter: move |_| cur.set(i),
                        onclick: { let a = item.act.clone(); move |_| run(st, acc, a.clone()) },
                        Icon { name: item.icon } span { class: "grow", "{item.label}" } span { class: "pal-group", "{item.group}" }
                    }
                }
            }
            p { class: "muted small pal-foot", "↑ ↓ to move · Enter to open · keys 1–9 switch scenes · Ctrl+K opens this" }
        }
    }
}
