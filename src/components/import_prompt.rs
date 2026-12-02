//! "Found scenes from other apps" prompt. Shown when OBS Studio or Streamlabs Desktop scene collections
//! are found (at start, or from Settings → Scan for scenes) and asks whether to apply them.
use dioxus::prelude::*;
use crate::{components::icons::Icon, scene_import, use_studio};

/// Scans in the background shortly after start, and offers what it finds (once per collection version).
pub fn use_scene_scan(mut st: Signal<crate::state::Studio>) {
    use_future(move || async move {
        if cfg!(target_os = "android") { return; }
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        let found = scene_import::unseen(&scene_import::scan());
        if !found.is_empty() { st.write().import_offer = found; }
    });
}

#[component]
pub fn ImportPrompt() -> Element {
    let mut st = use_studio();
    let offer = st.read().import_offer.clone();
    let note = st.read().import_note.clone();
    let mut picked = use_signal(|| None::<Vec<bool>>);
    if offer.is_empty() {
        return match note {
            Some(n) => rsx! { div { class: "toast glass import-toast", role: "status", span { "{n}" } button { class: "icon", "aria-label": "Close", onclick: move |_| st.write().import_note = None, Icon { name: "x" } } } },
            None => rsx! {},
        };
    }
    let checks = picked().filter(|p| p.len() == offer.len()).unwrap_or_else(|| vec![true; offer.len()]);
    let chosen: Vec<scene_import::Found> = offer.iter().zip(&checks).filter(|(_, c)| **c).map(|(f, _)| f.clone()).collect();
    let n = chosen.len();
    let mut finish = move |apply: Option<bool>, never: bool| {
        let all = st.read().import_offer.clone();
        scene_import::mark_seen(&all, never);
        let mut s = st.write();
        if let Some(as_collections) = apply { let msg = if as_collections { s.import_collections(&chosen) } else { s.apply_import(&chosen, false) }; s.import_note = Some(msg); s.page = crate::state::Page::Editor; }
        s.import_offer.clear();
        drop(s); picked.set(None);
    };
    let mut finish2 = finish.clone();
    let mut finish3 = finish.clone();
    let mut finish4 = finish.clone();
    rsx! {
        div { class: "scrim" }
        div { class: "golive glass import", role: "dialog", "aria-label": "Scenes found in other apps",
            div { class: "sect-h",
                div { h3 { "Found scenes from other apps" } p { class: "muted small", "Want to bring them into Xtreme Cast? Each one becomes its own scene collection, like in OBS. Your current scenes are kept." } }
            }
            for (i, f) in offer.iter().enumerate() {
                label { class: "dest on imp", key: "{i}",
                    input { onkeydown: move |e: KeyboardEvent| e.stop_propagation(), r#type: "checkbox", checked: checks[i], onchange: { let checks = checks.clone(); move |e: FormEvent| { let mut c = checks.clone(); c[i] = e.checked(); picked.set(Some(c)); } } }
                    div { class: "grow",
                        b { "{f.name}" } span { class: "muted small", " · {f.app}" }
                        div { class: "muted small", "{counts(f.scenes, f.sources)}" }
                    }
                }
            }
            p { class: "muted small", "Cameras, game/window/display capture, text, images, browser sources, colors and groups come across with their positions and sizes. Atlas overlay links become Atlas widgets. Stream keys aren't read." }
            div { class: "btnrow end",
                button { class: "pill ghost sm", onclick: move |_| finish(None, true), "Don't ask again" }
                button { class: "pill ghost sm", onclick: move |_| finish2(None, false), "Not now" }
                button { class: "pill sm", disabled: n == 0, onclick: move |_| finish3(Some(false), false), "Add to my current scenes" }
                button { class: "pill gold sm", disabled: n == 0, onclick: move |_| finish4(Some(true), false), Icon { name: "folder" } "Import as scene collections" }
            }
        }
    }
}

fn counts(scenes: usize, sources: usize) -> String {
    format!("{scenes} scene{}, {sources} source{}", if scenes == 1 { "" } else { "s" }, if sources == 1 { "" } else { "s" })
}
