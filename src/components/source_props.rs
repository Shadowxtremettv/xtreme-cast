//! Properties for the OBS-style sources: Image, Media, Image Slide Show, Browser, Scene, Text and
//! Game Capture. Files come from the normal Windows "Open" dialog.
use dioxus::prelude::*;
use crate::{components::{icons::Icon, inspector::Switch}, state::{Kind, Source}, use_studio};

/// Windows "Open" dialog. `multi`: several files at once. Returns full paths (empty if cancelled).
#[cfg(target_os = "windows")]
pub fn pick_files(title: &str, filter: &[(&str, &str)], multi: bool) -> Vec<String> {
    use windows_sys::Win32::UI::Controls::Dialogs::{GetOpenFileNameW, OPENFILENAMEW, OFN_ALLOWMULTISELECT, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_PATHMUSTEXIST};
    let w = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
    let mut filt: Vec<u16> = vec![];
    for (name, pat) in filter { filt.extend(w(name)); filt.push(0); filt.extend(w(pat)); filt.push(0); }
    filt.push(0);
    let mut title_w = w(title); title_w.push(0);
    let mut buf = vec![0u16; 65536];
    let mut ofn: OPENFILENAMEW = unsafe { std::mem::zeroed() };
    ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    ofn.lpstrFilter = filt.as_ptr();
    ofn.lpstrFile = buf.as_mut_ptr();
    ofn.nMaxFile = buf.len() as u32;
    ofn.lpstrTitle = title_w.as_ptr();
    ofn.Flags = OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | if multi { OFN_ALLOWMULTISELECT } else { 0 };
    if unsafe { GetOpenFileNameW(&mut ofn) } == 0 { return vec![]; }
    // Multi-select: "folder\0file1\0file2\0\0"; single: "full path\0".
    let parts: Vec<String> = buf.split(|c| *c == 0).take_while(|p| !p.is_empty()).map(String::from_utf16_lossy).collect();
    match parts.len() { 0 => vec![], 1 => parts, _ => parts[1..].iter().map(|f| format!("{}\\{}", parts[0].trim_end_matches('\\'), f)).collect() }
}
#[cfg(not(target_os = "windows"))]
pub fn pick_files(_title: &str, _filter: &[(&str, &str)], _multi: bool) -> Vec<String> { vec![] }

const IMAGES: (&str, &str) = ("Images", "*.png;*.jpg;*.jpeg;*.gif;*.webp;*.bmp;*.tga");
const MEDIA: (&str, &str) = ("Video and audio", "*.mp4;*.mkv;*.mov;*.webm;*.flv;*.avi;*.ts;*.gif;*.mp3;*.wav;*.ogg;*.m4a;*.flac");
const ALL: (&str, &str) = ("All files", "*.*");
pub const FONTS: [&str; 14] = ["Segoe UI", "Arial", "Arial Black", "Bahnschrift", "Calibri", "Cambria", "Comic Sans MS", "Consolas", "Georgia", "Impact", "Tahoma", "Times New Roman", "Trebuchet MS", "Verdana"];

fn edit(mut st: Signal<crate::state::Studio>, id: u32, f: impl FnOnce(&mut Source)) { if let Some(s) = st.write().source_mut(id) { f(s) } }

/// Image / video size, to size a new one like OBS does: from the file's own header (works before the streaming
/// engine is downloaded), else FFmpeg.
fn media_size(path: &str) -> Option<(f64, f64)> { crate::scene_import::file_size(path) }

#[component]
pub fn SourceProps(id: u32) -> Element {
    let st = use_studio();
    let Some(src) = st.read().source(id).cloned() else { return rsx! {} };
    let browse = move |what: &'static str, multi: bool| {
        spawn(async move {
            let filter: Vec<(&str, &str)> = if what == "media" { vec![MEDIA, IMAGES, ALL] } else { vec![IMAGES, ALL] };
            let files = tokio::task::spawn_blocking(move || pick_files(if multi { "Choose images" } else { "Choose a file" }, &filter, multi)).await.unwrap_or_default();
            if files.is_empty() { return; }
            let first = files[0].clone();
            let size = tokio::task::spawn_blocking(move || media_size(&first)).await.ok().flatten();
            let (cw, ch) = st.read().canvas_wh();
            edit(st, id, move |s| {
                if multi { s.files.extend(files); } else { s.file = files[0].clone(); }
                if s.name == s.kind.label() || s.name.starts_with(s.kind.label()) {
                    if !multi { s.name = crate::components::capture::file_name(&s.file).chars().take(40).collect(); }
                }
                // Like OBS: a new image/video shows at its own size (fitted to the canvas it's on if it's bigger),
                // in the middle, so a full-screen video covers the canvas exactly.
                if let Some((w, h)) = size {
                    let k = (cw / w).min(ch / h).min(1.0);
                    s.w = (w * k).round(); s.h = (h * k).round();
                    s.x = ((cw - s.w) / 2.0).round(); s.y = ((ch - s.h) / 2.0).round();
                    s.rot = 0.0;
                }
            });
        });
    };
    rsx! {
        match src.kind {
            Kind::Image => rsx! {
                div { class: "sect", h3 { "Image" }
                    div { class: "field wide", label { "File" }
                        span { class: "grow mono small", if src.file.is_empty() { "None picked" } else { "{crate::components::capture::file_name(&src.file)}" } }
                        button { class: "pill xs", onclick: move |_| browse("image", false), "Browse…" }
                    }
                    p { class: "muted small", "PNG, JPG, GIF (animated GIFs play), WebP." }
                }
            },
            Kind::Media => rsx! {
                div { class: "sect", h3 { "Media" }
                    div { class: "field wide", label { "File" }
                        span { class: "grow mono small", if src.file.is_empty() { "None picked" } else { "{crate::components::capture::file_name(&src.file)}" } }
                        button { class: "pill xs", onclick: move |_| browse("media", false), "Browse…" }
                    }
                    div { class: "field wide", label { r#for: "iUrl", "Or a URL" }
                        input { id: "iUrl", class: "txt mono", value: if src.file.contains("://") { src.file.clone() } else { String::new() }, placeholder: "https://… or rtmp://…",
                            onkeydown: move |e: KeyboardEvent| e.stop_propagation(), onchange: move |e| { let v = e.value(); edit(st, id, |s| s.file = v.trim().to_string()) } }
                    }
                    div { class: "sect-h", b { "Loop" } Switch { on: src.looping, label: "Loop", onchange: move |v: bool| edit(st, id, |s| s.looping = v) } }
                }
            },
            Kind::Slideshow => rsx! {
                div { class: "sect", h3 { "Image Slide Show" }
                    for (i, f) in src.files.iter().enumerate() {
                        div { key: "{i}", class: "kv", span { class: "mono small", "{crate::components::capture::file_name(f)}" }
                            button { class: "icon", "aria-label": "Remove", onclick: move |_| edit(st, id, move |s| { if i < s.files.len() { s.files.remove(i); } }), Icon { name: "x" } } }
                    }
                    div { class: "btnrow", button { class: "pill sm", onclick: move |_| browse("image", true), Icon { name: "plus" } "Add images" } }
                    div { class: "field wide", label { r#for: "iInt", "Seconds each" }
                        input { id: "iInt", class: "txt mono", r#type: "number", min: "1", max: "600", value: "{src.interval}",
                            onkeydown: move |e: KeyboardEvent| e.stop_propagation(), onchange: move |e| { if let Ok(v) = e.value().parse::<f64>() { edit(st, id, move |s| s.interval = v.clamp(1.0, 600.0)) } } }
                    }
                }
            },
            Kind::Browser => rsx! { BrowserProps { id } },
            Kind::Scene => rsx! {
                div { class: "sect", h3 { "Scene" }
                    div { class: "field wide", label { r#for: "iScn", "Show" }
                        select { onkeydown: move |e: KeyboardEvent| e.stop_propagation(), id: "iScn", class: "sel", onchange: move |e| { if let Ok(v) = e.value().parse::<u32>() { edit(st, id, move |s| s.scene_ref = v) } },
                            for (sid, name) in st.read().scenes.iter().filter(|x| x.id != st.read().edit_id()).map(|x| (x.id, x.name.clone())).collect::<Vec<_>>() {
                                option { value: "{sid}", selected: sid == src.scene_ref, "{name}" } } }
                    }
                    p { class: "muted small", "Shows another scene inside this one, like OBS's Scene source. Changes to that scene show up here too." }
                }
            },
            Kind::Text => rsx! {
                div { class: "sect", h3 { "Font" }
                    div { class: "field wide", label { r#for: "iFont", "Font" }
                        select { onkeydown: move |e: KeyboardEvent| e.stop_propagation(), id: "iFont", class: "sel", onchange: move |e| { let v = e.value(); edit(st, id, |s| s.font = v) },
                            for f in FONTS { option { value: "{f}", selected: f == src.font, "{f}" } } }
                    }
                    div { class: "field wide", label { r#for: "iFs", "Size" }
                        input { id: "iFs", class: "txt mono", r#type: "number", min: "8", max: "400", value: "{src.font_size}",
                            onkeydown: move |e: KeyboardEvent| e.stop_propagation(), onchange: move |e| { if let Ok(v) = e.value().parse::<f64>() { edit(st, id, move |s| s.font_size = v.clamp(8.0, 400.0)) } } }
                    }
                    div { class: "field", label { r#for: "iTc", "Color" }
                        input { onkeydown: move |e: KeyboardEvent| e.stop_propagation(), id: "iTc", r#type: "color", class: "swatch", value: "{src.color}", oninput: move |e| { let v = e.value(); edit(st, id, |s| s.color = v) } } }
                }
            },
            Kind::Game => rsx! { GameProps { id } },
            Kind::Spout | Kind::Ndi => rsx! { FeedProps { id } },
            _ => rsx! {},
        }
    }
}

/// Game Capture: any full-screen game, or one game picked by its program (works with DirectX games).
/// Spout2 / NDI: pick the sender (the list is read when you open it or press Refresh).
#[component]
fn FeedProps(id: u32) -> Element {
    let st = use_studio();
    let Some(src) = st.read().source(id).cloned() else { return rsx! {} };
    let spout = src.kind == Kind::Spout;
    let mut list = use_signal(|| None::<Result<Vec<String>, String>>);
    let mut look = move || {
        list.set(None);
        spawn(async move {
            #[cfg(not(target_os = "android"))]
            let r = tokio::task::spawn_blocking(move || if spout { Ok(crate::feeds::spout_senders()) } else { crate::feeds::ndi_sources(1500) }).await.unwrap_or_else(|_| Ok(vec![]));
            #[cfg(target_os = "android")]
            let r: Result<Vec<String>, String> = Err("PC only".into());
            list.set(Some(r));
        });
    };
    use_hook(move || look());
    rsx! {
        div { class: "sect", h3 { if spout { "Spout2 sender" } else { "NDI source" } }
            match list() {
                None => rsx! { p { class: "muted small", "Looking…" } },
                Some(Err(e)) => rsx! { p { class: "warnline", "{e}" } },
                Some(Ok(v)) => rsx! {
                    div { class: "field wide", label { "Sender" }
                        select { onkeydown: move |e: KeyboardEvent| e.stop_propagation(), class: "sel", value: "{src.dev}",
                            onchange: move |e| { let v = e.value(); edit(st, id, move |s| { s.dev = v.clone(); s.dev_label = v; }); },
                            option { value: "", selected: src.dev.is_empty(), if v.is_empty() { "None found" } else { "Choose…" } }
                            if !src.dev.is_empty() && !v.contains(&src.dev) { option { value: "{src.dev}", selected: true, "{src.dev} (not running)" } }
                            for n in v.clone() { option { value: "{n}", selected: src.dev == n, "{n}" } }
                        }
                    }
                },
            }
            div { class: "btnrow", button { class: "pill sm ghost", onclick: move |_| look(), "Refresh" } }
            p { class: "muted small", if spout { "Turn on Spout2 output in your VTuber app (VSeeFace: Settings → General → Spout2 output). Transparency comes through, so no chroma key is needed." } else { "NDI sources on this PC and your network. Needs the free NDI Tools (or NDI Runtime) installed." } }
        }
    }
}

#[component]
fn GameProps(id: u32) -> Element {
    let st = use_studio();
    let Some(src) = st.read().source(id).cloned() else { return rsx! {} };
    let mut list = use_signal(|| None::<Vec<(String, String)>>);
    let full = src.dev == "fullscreen" || src.dev.is_empty();
    let exe_name = src.dev.trim_start_matches("exe:").to_string();
    rsx! {
        div { class: "sect", h3 { "Game Capture" }
            div { class: "seg", role: "radiogroup", "aria-label": "Mode",
                button { role: "radio", "aria-checked": "{full}", class: if full { "on" } else { "" }, onclick: move |_| edit(st, id, |s| { s.dev = "fullscreen".into(); s.dev_label.clear(); }), "Any full-screen game" }
                button { role: "radio", "aria-checked": "{!full}", class: if !full { "on" } else { "" },
                    onclick: move |_| { spawn(async move { list.set(Some(tokio::task::spawn_blocking(crate::golive_engine::windows_with_exe).await.unwrap_or_default())); }); }, "A specific game" }
            }
            if let Some(v) = list() {
                div { class: "field wide", label { "Game" }
                    select { onkeydown: move |e: KeyboardEvent| e.stop_propagation(), class: "sel",
                        onchange: move |e| { let v = e.value(); if let Some((exe, title)) = v.split_once('\t') { let (exe, title) = (exe.to_string(), title.to_string()); edit(st, id, move |s| { s.dev = format!("exe:{exe}"); s.dev_label = title; }); } list.set(None); },
                        option { value: "", "Choose a running game or app…" }
                        for (title, exe) in v { option { value: "{exe}\t{title}", "{exe} — {title}" } } }
                }
            } else if !full {
                p { class: "small", b { "{exe_name}" } " · {src.dev_label}" }
            }
            p { class: "muted small", "Uses Windows Graphics Capture, which works with DirectX and Vulkan games (on PCs with a graphics card). Without one, it captures the screen instead." }
        }
    }
}

/// Browser source properties, the same as OBS's.
#[component]
fn BrowserProps(id: u32) -> Element {
    let st = use_studio();
    let Some(src) = st.read().source(id).cloned() else { return rsx! {} };
    let local_path = src.url.strip_prefix("file:///").map(|p| p.replace('/', "\\")).unwrap_or_default();
    let browse = move |_| { spawn(async move {
        let files = tokio::task::spawn_blocking(|| pick_files("Choose a page", &[("Web pages", "*.html;*.htm"), ("All files", "*.*")], false)).await.unwrap_or_default();
        if let Some(f) = files.into_iter().next() { let url = format!("file:///{}", f.replace('\\', "/")); edit(st, id, move |s| { s.url = url; s.local_file = true; }); }
    }); };
    rsx! {
        div { class: "sect", h3 { "Browser" }
            div { class: "sect-h", b { "Local file" } Switch { on: src.local_file, label: "Local file", onchange: move |v: bool| edit(st, id, move |s| { s.local_file = v; if !v && s.url.starts_with("file:///") { s.url.clear(); } }) } }
            if src.local_file {
                div { class: "field wide", label { "Local file" }
                    div { class: "pair",
                        input { onkeydown: move |e: KeyboardEvent| e.stop_propagation(), class: "txt mono", value: "{local_path}", readonly: true, placeholder: "No file chosen" }
                        button { class: "pill sm ghost", onclick: browse, "Browse…" }
                    }
                }
            } else {
                div { class: "field wide", label { r#for: "iBurl", "URL" }
                    // Any address, like a browser's address bar (state::browser_url): shown as it will be loaded.
                    input { id: "iBurl", class: "txt mono", value: "{src.url}", placeholder: "Any address: twitch.tv/…, https://…, C:\\…\\page.html",
                        onkeydown: move |e: KeyboardEvent| e.stop_propagation(), onchange: move |e| { let v = crate::state::browser_url(&e.value()); edit(st, id, move |s| s.url = v) } }
                }
            }
            div { class: "pair",
                div { class: "field", label { "Width" } input { class: "txt mono", r#type: "number", min: "16", max: "8192", value: "{src.page_w}", onkeydown: move |e: KeyboardEvent| e.stop_propagation(),
                    onchange: move |e| { if let Ok(v) = e.value().parse::<f64>() { edit(st, id, move |s| s.page_w = v.clamp(16.0, 8192.0)) } } } }
                div { class: "field", label { "Height" } input { class: "txt mono", r#type: "number", min: "16", max: "8192", value: "{src.page_h}", onkeydown: move |e: KeyboardEvent| e.stop_propagation(),
                    onchange: move |e| { if let Ok(v) = e.value().parse::<f64>() { edit(st, id, move |s| s.page_h = v.clamp(16.0, 8192.0)) } } } }
            }
            div { class: "sect-h", b { "Use custom frame rate" } Switch { on: src.page_fps > 0, label: "Use custom frame rate", onchange: move |v: bool| edit(st, id, move |s| s.page_fps = if v { 30 } else { 0 }) } }
            if src.page_fps > 0 {
                div { class: "field", label { "FPS" } input { class: "txt mono", r#type: "number", min: "1", max: "60", value: "{src.page_fps}", onkeydown: move |e: KeyboardEvent| e.stop_propagation(),
                    onchange: move |e| { if let Ok(v) = e.value().parse::<u32>() { edit(st, id, move |s| s.page_fps = v.clamp(1, 60)) } } } }
            }
            if cfg!(target_os = "windows") {
                div { class: "sect-h", b { "Control audio via OBS" } Switch { on: src.control_audio, label: "Control audio via OBS", onchange: move |v: bool| edit(st, id, move |s| s.control_audio = v) } }
            }
            div { class: "field wide", label { r#for: "iCss", "Custom CSS" }
                textarea { id: "iCss", class: "txt mono", rows: "4", value: "{src.css}",
                    onkeydown: move |e: KeyboardEvent| e.stop_propagation(), onchange: move |e| { let v = e.value(); edit(st, id, move |s| s.css = v) } }
            }
            div { class: "sect-h", b { "Shutdown source when not visible" } Switch { on: src.shutdown_hidden, label: "Shutdown source when not visible", onchange: move |v: bool| edit(st, id, move |s| s.shutdown_hidden = v) } }
            div { class: "sect-h", b { "Refresh browser when scene becomes active" } Switch { on: src.refresh_active, label: "Refresh browser when scene becomes active", onchange: move |v: bool| edit(st, id, move |s| s.refresh_active = v) } }
            div { class: "btnrow",
                button { class: "pill sm ghost", title: "Reload the page without its cache", onclick: move |_| { let mut st = st; st.write().refresh_pages(Some(id)); }, "Refresh cache of current page" }
                button { class: "pill sm ghost", title: "OBS's default CSS (see-through page)", onclick: move |_| edit(st, id, |s| s.css = crate::state::OBS_BROWSER_CSS.into()), "Reset CSS" }
            }
            p { class: "muted small", if crate::state::browser_url_ok(&src.url) { "Drawn like OBS: the page on a see-through background, live in your stream." } else { "Blank until you give it a page; that's normal." } }
        }
    }
}
