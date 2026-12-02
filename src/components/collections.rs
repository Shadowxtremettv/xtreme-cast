//! Scene Collection menu (like OBS's): the button left of the scene buttons shows the open collection.
//! Click it for every collection; click a collection to see its scenes, click a scene to go straight there.
//! Also: new collection, rename, remove, and import from OBS / Streamlabs (each one becomes a collection).
use dioxus::prelude::*;
use crate::{components::icons::Icon, use_studio};

#[component]
pub fn CollectionMenu() -> Element {
    let mut st = use_studio();
    let mut open = use_signal(|| false);
    let mut expanded = use_signal(|| None::<String>);
    let mut renaming = use_signal(|| None::<String>);
    let mut note = use_signal(|| None::<String>);
    let mut deleting = use_signal(|| None::<String>);
    let mut del_scene = use_signal(|| None::<(String, u32)>);
    let s = st.read();
    let current = s.collection.clone();
    let all = s.collections();
    drop(s);
    let shown = expanded().unwrap_or_else(|| current.clone());
    rsx! {
        div { class: "collmenu",
            button { class: "collbtn", "aria-haspopup": "menu", "aria-expanded": "{open()}", title: "Scene collection: switch between sets of scenes",
                onclick: move |e| { e.stop_propagation(); open.set(!open()); expanded.set(None); note.set(None); },
                Icon { name: "folder" } span { class: "nm", "{current}" } Icon { name: "chev-d" } }
            if open() {
                div { class: "scrim clear", onclick: move |_| open.set(false) }
                div { class: "collpop glass", role: "menu", onclick: move |e| e.stop_propagation(),
                    div { class: "sect-h", div { h3 { "Scene collections" } p { class: "muted small", "Each collection is its own set of scenes, like in OBS." } } }
                    div { class: "colllist",
                        for (name, scenes, active) in all.clone() {
                            div { key: "{name}", class: if name == shown { "collrow open" } else { "collrow" },
                                div { class: "collhead",
                                    button { class: "collname", onclick: { let n = name.clone(); move |_| expanded.set(Some(n.clone())) },
                                        Icon { name: if name == shown { "chev-d" } else { "chev-r" } }
                                        b { "{name}" }
                                        span { class: "muted small", {format!("{} scene{}", scenes.len(), if scenes.len() == 1 { "" } else { "s" })} }
                                        if active { span { class: "badge pv", "open" } }
                                    }
                                    if !active {
                                        button { class: "pill xs", onclick: { let n = name.clone(); move |_| { st.write().switch_collection(&n, None); open.set(false); } }, "Open" }
                                    }
                                }
                                if name == shown {
                                    div { class: "collscenes",
                                        for (id, sn) in scenes.clone() {
                                            div { key: "{id}", class: "collscene-row",
                                                button { class: "collscene", onclick: { let n = name.clone(); move |_| { st.write().switch_collection(&n, Some(id)); open.set(false); } },
                                                    Icon { name: "layout" } "{sn}" }
                                                if del_scene() == Some((name.clone(), id)) {
                                                    button { class: "pill xs danger", onclick: { let n = name.clone(); move |_| { st.write().delete_scene_from(&n, id); del_scene.set(None); } }, "Delete" }
                                                    button { class: "pill xs ghost", onclick: move |_| del_scene.set(None), "Keep" }
                                                } else if scenes.len() > 1 {
                                                    button { class: "icon collx", title: "Delete this scene", "aria-label": "Delete {sn}", onclick: { let n = name.clone(); move |_| del_scene.set(Some((n.clone(), id))) }, Icon { name: "x" } }
                                                }
                                            }
                                        }
                                        div { class: "btnrow",
                                            if active {
                                                button { class: "pill xs ghost", onclick: { let n = name.clone(); move |_| renaming.set(Some(n.clone())) }, Icon { name: "pencil" } "Rename" }
                                            }
                                            if deleting() == Some(name.clone()) {
                                                span { class: "muted small", "Delete \u{201c}{name}\u{201d} and its scenes? This can't be undone." }
                                                button { class: "pill xs danger", onclick: { let n = name.clone(); move |_| { st.write().remove_collection(&n); deleting.set(None); expanded.set(None); note.set(Some(format!("Deleted \u{201c}{n}\u{201d}."))); } }, "Delete" }
                                                button { class: "pill xs ghost", onclick: move |_| deleting.set(None), "Cancel" }
                                            } else {
                                                button { class: "pill xs ghost", onclick: { let n = name.clone(); move |_| deleting.set(Some(n.clone())) }, Icon { name: "trash" } "Delete" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if let Some(old) = renaming() {
                        form { class: "row", onsubmit: move |e| { e.prevent_default(); },
                            input { class: "txt", value: "{old}", maxlength: "50", "aria-label": "Collection name", autofocus: true,
                                onkeydown: move |e: KeyboardEvent| e.stop_propagation(),
                                onchange: move |e| { st.write().rename_collection(&e.value()); renaming.set(None); } }
                        }
                    }
                    if let Some(n) = note() { p { class: "muted small", "{n}" } }
                    div { class: "btnrow",
                        button { class: "pill sm", onclick: move |_| { st.write().new_collection("New collection"); open.set(false); }, Icon { name: "plus" } "New collection" }
                        if cfg!(not(target_os = "android")) {
                            button { class: "pill sm ghost", onclick: move |_| {
                                let (found, bad) = crate::scene_import::scan_report();
                                let mut m = if found.is_empty() { "No OBS Studio or Streamlabs scene collections were found on this PC (OBS keeps them in %APPDATA%\\obs-studio\\basic\\scenes). If yours are somewhere else, use Import a .json file.".to_string() } else {
                                    crate::scene_import::mark_seen(&found, false);
                                    st.write().import_collections(&found)
                                };
                                if !bad.is_empty() { m.push_str(&format!(" Couldn't read: {}.", bad.join("; "))); }
                                note.set(Some(m));
                            }, Icon { name: "down" } "Import from OBS / Streamlabs" }
                            // A collection file from anywhere: OBS's Scene Collection → Export, a portable OBS, another PC.
                            button { class: "pill sm ghost", title: "An OBS scene collection you exported (Scene Collection → Export), or one from a portable OBS or another PC",
                                onclick: move |_| {
                                    let files = crate::components::source_props::pick_files("Import a scene collection", &[("Scene collections (*.json)", "*.json"), ("All files", "*.*")], true);
                                    if files.is_empty() { return; }
                                    let (mut found, mut bad) = (vec![], vec![]);
                                    for f in files { match crate::scene_import::from_file(std::path::Path::new(&f)) { Ok(x) => found.push(x), Err(e) => bad.push(e) } }
                                    let mut m = if found.is_empty() { String::new() } else { st.write().import_collections(&found) };
                                    if !bad.is_empty() { if !m.is_empty() { m.push(' '); } m.push_str(&format!("Couldn't import: {}.", bad.join("; "))); }
                                    note.set(Some(m));
                                }, Icon { name: "down" } "Import a .json file…" }
                        }
                    }
                }
            }
        }
    }
}
