//! Capture sources, like OBS: Video Capture Device (capture card or webcam), Display Capture (a monitor)
//! and Window / Game Capture (one window or game). Capture is native, done by the streaming engine
//! (engine.rs, outside the browser); the editor shows where each one sits and what it captures.
//! The Live2D avatar (live2d.rs) is the one browser-drawn source here, like the Atlas widgets.
use dioxus::prelude::*;
use std::collections::HashMap;
use crate::{components::icons::{kind_icon, Icon}, state::{Kind, Source, Studio}, use_studio};

/// Live2D status per source id (live2d.rs): "", "ok:…", "nomodel", "error:…".
#[derive(Clone, Copy)]
pub struct CapStatus(pub Signal<HashMap<u32, String>>);

/// When you pick a capture card, add its sound to the mixer too (if Windows shows it as an audio input
/// with a matching name and it isn't in the mixer yet).
pub fn auto_audio(mut st: Signal<Studio>, label: &str) {
    const GENERIC: [&str; 12] = ["usb", "video", "capture", "camera", "hd", "webcam", "integrated", "device", "the", "virtual", "uvc", "cam"];
    let words: Vec<String> = label.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| w.len() >= 3 && !GENERIC.contains(w)).map(String::from).collect();
    let Some(first) = words.first().cloned() else { return };
    let (ins, _) = crate::audio::devices();
    let Some(dev) = ins.into_iter().find(|n| n.to_lowercase().contains(&first)) else { return };
    let mut s = st.write();
    if s.channels.iter().any(|c| c.source == crate::audio::AudioSrc::Input(dev.clone())) { return; }
    let id = s.new_id();
    let name: String = format!("{} audio", label.split('(').next().unwrap_or(label).trim()).chars().take(40).collect();
    s.channels.push(crate::state::Channel { id, name, volume_db: 0.0, muted: false, source: crate::audio::AudioSrc::Input(dev), filters: vec![], duck_under: 0, duck_db: 12.0, of_source: 0 });
}

/// "C:\\…\\brb.png" → "brb.png" (URLs stay as they are).
pub fn file_name(p: &str) -> String { if p.contains("://") { p.to_string() } else { p.rsplit(['\\', '/']).next().unwrap_or(p).to_string() } }

/// What a capture source captures, in words.
pub fn describe(src: &Source) -> String {
    match src.kind {
        Kind::Display => format!("Monitor {}", src.dev.parse::<u32>().unwrap_or(0) + 1),
        Kind::Window => if src.dev_label.is_empty() { "No window picked yet".into() } else { src.dev_label.clone() },
        Kind::Game => if src.dev == "fullscreen" || src.dev.is_empty() { "Any full-screen game".into() } else { src.dev_label.clone() },
        Kind::Image | Kind::Media => if src.file.is_empty() { "No file picked yet".into() } else { file_name(&src.file) },
        Kind::Slideshow => match src.files.len() { 0 => "No images yet".into(), n => format!("{n} image{}, {:.0} s each", if n == 1 { "" } else { "s" }, src.interval) },
        _ => if src.dev_label.is_empty() || !src.dev.starts_with("dshow:") { "No camera picked yet".into() } else { src.dev_label.clone() },
    }
}

fn needs_pick(src: &Source) -> bool {
    match src.kind {
        Kind::Window => src.dev_label.is_empty(),
        Kind::Capture | Kind::Webcam => !src.dev.starts_with("dshow:"),
        Kind::Image | Kind::Media => src.file.is_empty(),
        Kind::Slideshow => src.files.is_empty(),
        _ => false,
    }
}

/// A capture source on the canvas: where it sits and what it captures. The picture itself is captured
/// natively by the engine and goes straight into the stream.
#[component]
pub fn CaptureView(src: Source) -> Element {
    let what = describe(&src);
    let missing = needs_pick(&src);
    rsx! {
        div { class: if missing { "fill v-native missing" } else { "fill v-native" },
            div { class: "native-card",
                Icon { name: kind_icon(src.kind) }
                b { "{src.name}" }
                span { "{what}" }
                if missing { span { class: "hint", "Pick it in Properties" } }
            }
        }
    }
}

/// Which camera / capture card, window or monitor (native lists, no browser).
#[component]
pub fn DeviceProps(id: u32) -> Element {
    let mut st = use_studio();
    let Some(src) = st.read().source(id).cloned() else { return rsx! {} };
    let mut list = use_signal(|| None::<Vec<String>>);
    let kind = src.kind;
    let load = move |_: MouseEvent| {
        spawn(async move {
            let v = tokio::task::spawn_blocking(move || if kind == Kind::Window { crate::golive_engine::windows() } else { crate::engine::cameras() }).await.unwrap_or_default();
            list.set(Some(v));
        });
    };
    let current = if needs_pick(&src) { String::new() } else { src.dev_label.clone() };
    let monitor = src.dev.parse::<u32>().unwrap_or(0);
    if kind == Kind::Display {
        return rsx! {
            div { class: "field wide", label { r#for: "iMon", "Monitor" }
                select { onkeydown: move |e: KeyboardEvent| e.stop_propagation(), id: "iMon", class: "sel", onchange: move |e| { let v = e.value(); if let Some(s) = st.write().source_mut(id) { s.dev = v; } },
                    for i in 0..4u32 { option { value: "{i}", selected: monitor == i, {format!("Monitor {}{}", i + 1, if i == 0 { " (main)" } else { "" })} } } }
            }
            p { class: "muted small", "Captured on the graphics card when it can (very light on the CPU). Good for full-screen games." }
        };
    }
    rsx! {
        div { class: "field wide",
            label { if kind == Kind::Window { "Window" } else { "Device" } }
            match list() {
                None => rsx! {
                    span { class: "grow mono small", if current.is_empty() { "None picked" } else { "{current}" } }
                    button { class: "pill xs", onclick: load, if current.is_empty() { "Pick…" } else { "Change" } }
                },
                Some(v) if v.is_empty() => rsx! {
                    span { class: "err grow", if kind == Kind::Window { "No open windows found." } else { "No cameras or capture cards found. Plug one in and try again." } }
                    button { class: "pill xs", onclick: load, "Refresh" }
                },
                Some(v) => rsx! {
                    select { onkeydown: move |e: KeyboardEvent| e.stop_propagation(), class: "sel",
                        onchange: move |e| {
                            let name = e.value();
                            if name.is_empty() { return; }
                            if let Some(s) = st.write().source_mut(id) {
                                s.dev_label = name.clone();
                                if kind != Kind::Window { s.dev = format!("dshow:{name}"); }
                            }
                            if kind != Kind::Window { auto_audio(st, &name); }
                            list.set(None);
                        },
                        option { value: "", selected: current.is_empty(), "Choose…" }
                        for n in v { option { value: "{n}", selected: n == current, "{n}" } }
                    }
                },
            }
        }
        p { class: "muted small",
            if kind == Kind::Window { "Captures that one window. For a game, run it in borderless window mode, or use Display Capture for full screen." }
            else if src.vtuber { "Pick your VTuber app's virtual camera (VTube Studio Cam, VSeeFace, Warudo…), with a green background behind the model." }
            else { "Capture cards (Elgato, AVerMedia…) and webcams. Its sound is added to the mixer when Windows shows it as an audio input." } }
    }
}

// ---- The editor's own picture (live previews on, nothing live): the window draws each source itself ----

/// A capture card or webcam as live video, opened by the window itself (assets/cams.js), like a browser shows a
/// webcam: the graphics card draws it, at the device's own rate. `spec`: the device (a game capture of a card's own
/// app stands in for the card). Cropped and chroma-keyed like the stream.
#[component]
pub fn CamView(src: Source, spec: crate::engine::CamSpec) -> Element {
    let _ = use_context::<crate::DevGen>().0();   // the device list changed: match the name again
    let name = crate::devfeed::physical(&spec.dev, &crate::devfeed::devices()).2;
    let (w, h) = spec.size.unwrap_or((1920, 1080));
    let fps = spec.fps.as_deref().and_then(|f| f.parse::<f64>().ok()).unwrap_or(60.0).round() as u32;
    let c = src.crop;
    let crop = if c.iter().sum::<f64>() > 0.5 { format!("object-view-box: inset({:.0}px {:.0}px {:.0}px {:.0}px);", c[1], c[2], c[3], c[0]) } else { String::new() };
    let key = if src.chroma { format!("filter:url(#ck{});", src.id) } else { String::new() };
    rsx! {
        div { class: if src.chroma { "fill camlive ck" } else { "fill camlive" },
            if src.chroma { div { class: "ckdefs", dangerous_inner_html: chroma_svg(src.id, &src.chroma_color, src.chroma_similarity) } }
            video { "data-cam": "{name}", "data-w": "{w}", "data-h": "{h}", "data-fps": "{fps}", "autoplay": "true", "muted": "true", "playsinline": "true", style: "{crop}{key}" }
        }
    }
}

/// A chroma key as an SVG color matrix (the graphics card applies it): the key color goes see-through, the rest
/// stays. Similarity 1–100 like OBS.
pub fn chroma_svg(id: u32, color: &str, similarity: f64) -> String {
    let hex = color.trim_start_matches('#');
    let ch = |i: usize| u8::from_str_radix(hex.get(i..i + 2).unwrap_or("00"), 16).unwrap_or(0) as f64;
    let (g, b) = (ch(2), ch(4));
    let (k, t) = (4.0, 0.62 - similarity.clamp(1.0, 100.0) * 0.005);
    let c = 1.0 + k * t;
    let alpha = if b > g { format!("{} {} {} 0 {c:.3}", k / 2.0, k / 2.0, -k) } else { format!("{} {} {} 0 {c:.3}", k / 2.0, -k, k / 2.0) };
    format!(r#"<svg width="0" height="0" style="position:absolute"><filter id="ck{id}" color-interpolation-filters="sRGB"><feColorMatrix type="matrix" values="1 0 0 0 0  0 1 0 0 0  0 0 1 0 0  {alpha}"/></filter></svg>"#)
}

/// A screen, window, game or Spout / NDI capture: its own small feed (editfeed.rs) shown in its box, over the card
/// that says what it is (seen until the first picture comes, or when the window isn't open).
#[component]
pub fn FeedView(src: Source, kind: crate::engine::LayerKind) -> Element {
    #[cfg(not(target_os = "android"))]
    {
        let key = crate::editfeed::key(&kind, src.crop, src.w, src.h);
        let url = crate::localserve::base().map(|b| format!("{b}/feed/{key}.mjpg"));
        return rsx! {
            div { class: "fill feedlive",
                CaptureView { src: src.clone() }
                if let Some(u) = url { img { class: "feedimg", src: "{u}", alt: "", draggable: "false", "onerror": "this.style.visibility='hidden'" } }
            }
        };
    }
    #[allow(unreachable_code)]
    { let _ = kind; rsx! { CaptureView { src: src.clone() } } }
}

/// A picture, video or slide show from your files, drawn by the window (stretched to its box like the stream).
#[component]
pub fn FileView(src: Source) -> Element {
    #[cfg(not(target_os = "android"))]
    {
        if src.kind == Kind::Slideshow { return rsx! { SlidesView { src: src.clone() } }; }
        let Some(url) = crate::localserve::file_url(&src.file) else { return rsx! { CaptureView { src: src.clone() } } };
        let c = src.crop;
        let crop = if c.iter().sum::<f64>() > 0.5 { format!("object-view-box: inset({:.0}px {:.0}px {:.0}px {:.0}px);", c[1], c[2], c[3], c[0]) } else { String::new() };
        return if src.kind == Kind::Media {
            rsx! { video { class: "fill filevid", src: "{url}", "autoplay": "true", "muted": "true", "playsinline": "true", "loop": if src.looping { "true" } else { "false" }, style: "{crop}" } }
        } else {
            rsx! { img { class: "fill fileimg", src: "{url}", alt: "", draggable: "false", style: "{crop}" } }
        };
    }
    #[allow(unreachable_code)]
    { rsx! { CaptureView { src: src.clone() } } }
}

/// A slide show: one picture at a time, the next every few seconds.
#[component]
fn SlidesView(src: Source) -> Element {
    let mut n = use_signal(|| 0usize);
    let secs = src.interval.max(0.5);
    use_future(move || async move { loop { tokio::time::sleep(std::time::Duration::from_secs_f64(secs)).await; n += 1; } });
    #[cfg(not(target_os = "android"))]
    let files: Vec<String> = src.files.iter().filter_map(|f| crate::localserve::file_url(f)).collect();
    #[cfg(target_os = "android")]
    let files: Vec<String> = vec![];
    if files.is_empty() { return rsx! { CaptureView { src: src.clone() } } }
    let u = files[n() % files.len()].clone();
    rsx! { img { class: "fill fileimg contain", src: "{u}", alt: "", draggable: "false" } }
}
