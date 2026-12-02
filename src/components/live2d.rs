//! Live2D avatar: your Live2D model (Cubism 3/4: .model3.json + .moc3 + textures…) moved by face tracking
//! from your webcam. The same page (assets/avatar.html, served by localserve.rs) draws it in the editor and in
//! the stream (via the hidden overlay browser), so what you see is what goes out. Models live in a library on
//! disk (%APPDATA%\Xtreme Cast\live2d); add as many as you like and pick one per avatar.
//! While you're live, the stream's copy does the face tracking (one camera user at a time), so the editor's
//! copy holds still.
use dioxus::prelude::*;
use crate::{components::{capture::CapStatus, icons::Icon}, state::{Live, Source}, use_studio};

#[cfg(not(target_os = "android"))]
fn page(src: &Source, track: bool) -> Option<String> { crate::localserve::avatar_url(&src.l2d_model, 30, track, if src.dev.starts_with("dshow:") { &src.dev_label } else { "" }) }
#[cfg(target_os = "android")]
fn page(_src: &Source, _track: bool) -> Option<String> { None }

/// The avatar on the canvas.
#[component]
pub fn Live2DView(src: Source) -> Element {
    let st = use_studio();
    let _ = use_context::<CapStatus>();
    let live = !matches!(st.read().live, Live::Off) || st.read().recording;
    // The live preview (on by default) already shows the avatar, with face tracking; a second copy here
    // would fight it for the camera. Only without the preview does the editor draw it itself.
    let preview_on = { let s = st.read(); s.live_previews && (!s.vertical || (s.dual && !s.studio_mode)) };
    if preview_on {
        return rsx! { div { class: "fill v-native", div { class: "native-card", Icon { name: "users" } b { "{src.name}" } span { "Shown in the live preview" } } } };
    }
    if src.l2d_model.is_empty() {
        return rsx! { div { class: "fill v-native missing", div { class: "native-card", Icon { name: "users" } b { "Live2D avatar" } span { "Pick or add a model in Properties" } } } };
    }
    match page(&src, !live) {
        Some(url) => rsx! { iframe { class: "fill", src: "{url}", title: "{src.name}", tabindex: "-1", style: "border:0; background:transparent; pointer-events:none", "allow": "camera" } },
        None => rsx! { div { class: "fill v-native", div { class: "native-card", Icon { name: "users" } b { "Live2D avatar" } span { "Shown on your PC" } } } },
    }
}

/// Properties: which model from your library; add new ones (Windows file picker) or remove one.
#[component]
pub fn Live2DProps(id: u32) -> Element {
    let mut st = use_studio();
    let mut models = use_signal(Vec::<String>::new);
    let mut note = use_signal(|| None::<String>);
    let current = st.read().source(id).map(|s| s.l2d_model.clone()).unwrap_or_default();
    let mut refresh = move || {
        #[cfg(not(target_os = "android"))]
        models.set(crate::localserve::list());
    };
    use_hook(move || refresh());
    let mut choose = move |name: String| { if let Some(s) = st.write().source_mut(id) { s.l2d_model = name; } };
    let add = move |_| {
        spawn(async move {
            let files = tokio::task::spawn_blocking(|| crate::components::source_props::pick_files("Choose all of your Live2D model's files", &[("Live2D model files", "*.json;*.moc3;*.png;*.jpg;*.jpeg;*.webp;*.wav;*.mp3"), ("All files", "*.*")], true)).await.unwrap_or_default();
            if files.is_empty() { return; }
            #[cfg(not(target_os = "android"))]
            match tokio::task::spawn_blocking(move || crate::localserve::add(&files)).await.unwrap_or_else(|_| Err("Couldn't add the model.".into())) {
                Ok(name) => { note.set(Some(format!("Added {name}."))); choose(name); refresh(); }
                Err(e) => note.set(Some(e)),
            }
        });
    };
    let list = models();
    rsx! {
        div { class: "field wide",
            label { r#for: "l2dsel-{id}", "Model" }
            select { onkeydown: move |e: KeyboardEvent| e.stop_propagation(), id: "l2dsel-{id}", class: "sel", onchange: move |e| choose(e.value()),
                option { value: "", selected: current.is_empty(), if list.is_empty() { "No models yet: add one" } else { "Choose a model…" } }
                for m in list.clone() { option { value: "{m}", selected: m == current, "{m}" } }
            }
        }
        div { class: "btnrow",
            button { class: "pill sm", onclick: add, Icon { name: "plus" } "Add a model…" }
            if !current.is_empty() {
                button { class: "pill sm ghost", onclick: { let cur = current.clone(); move |_| {
                    #[cfg(not(target_os = "android"))]
                    crate::localserve::remove(&cur);
                    choose(String::new()); note.set(Some(format!("Removed {cur}."))); refresh();
                } }, Icon { name: "trash" } "Remove from library" }
            }
        }
        if let Some(n) = note() { p { class: "muted small", "{n}" } }
        p { class: "muted small", "Select all of the model's files at once: the .model3.json, the .moc3, the textures, and physics, motions and expressions if it has them. Face tracking uses your webcam (pick which one below, or the default is used)." }
    }
}
