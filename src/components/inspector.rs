//! Properties tab of the right panel: controls for whatever is selected in Scenes, Sources or the canvas.
use dioxus::prelude::*;
use crate::{components::icons::Icon, state::{Kind, Sel, Source}, use_studio};

#[component]
pub fn Properties() -> Element {
    let st = use_studio();
    let s = st.read();
    let sel = s.sel;
    let kind_label = match sel { Sel::Source(id) => s.source(id).map(|x| x.kind.label()).unwrap_or(""), Sel::Scene(_) => "Scene", Sel::None => "" };
    drop(s);
    rsx! {
        div { class: "inspector",
            if !kind_label.is_empty() { div { class: "insp-kind", "{kind_label}" } }
            div {
                match sel {
                    Sel::Source(id) => rsx! { SourceInspector { key: "{id}", id } },
                    Sel::Scene(id) => rsx! { SceneInspector { key: "{id}", id } },
                    Sel::None => rsx! { div { class: "empty-insp", p { class: "phone-hide", "Select a scene or source, or click something on the canvas." } p { class: "phone-only", "Tap something on the canvas, or a source in Sources, to edit it here." } p { class: "muted phone-hide", "Z: Zen Mode · G: safe zones · arrows nudge (Shift ×10) · Delete removes" } } },
                }
            }
        }
    }
}

/// Changes the selected source through a closure.
fn edit(mut st: Signal<crate::state::Studio>, id: u32, f: impl FnOnce(&mut Source)) { if let Some(s) = st.write().source_mut(id) { f(s) } }

#[component]
fn SourceInspector(id: u32) -> Element {
    let mut st = use_studio();
    let Some(src) = st.read().source(id).cloned() else { return rsx! {} };
    let folder = src.kind == Kind::Folder;
    let has_text = matches!(src.kind, Kind::LowerThird | Kind::Text);
    let has_color = matches!(src.kind, Kind::LowerThird | Kind::Color);
    let lock = src.locked;
    rsx! {
        div { class: "sect",
            div { class: "field wide", label { r#for: "iName", "Name" }
                input { onkeydown: move |e: KeyboardEvent| e.stop_propagation(), id: "iName", class: "txt", value: "{src.name}", maxlength: "60", oninput: move |e| edit(st, id, |s| s.name = e.value()) }
            }
            div { class: "btnrow",
                button { class: "pill sm ghost", "aria-pressed": "{src.visible}", onclick: move |_| edit(st, id, |s| s.visible = !s.visible), Icon { name: if src.visible { "eye" } else { "eye-off" } } if src.visible { "Visible" } else { "Hidden" } }
                button { class: "pill sm ghost", "aria-pressed": "{lock}", onclick: move |_| edit(st, id, |s| s.locked = !s.locked), Icon { name: if lock { "lock" } else { "unlock" } } if lock { "Locked" } else { "Unlocked" } }
                button { class: "pill sm ghost", title: "Bring forward", "aria-label": "Bring forward", onclick: move |_| st.write().nudge_order(id, true), Icon { name: "up" } }
                button { class: "pill sm ghost", title: "Send backward", "aria-label": "Send backward", onclick: move |_| st.write().nudge_order(id, false), Icon { name: "down" } }
            }
        }
        if folder {
            div { class: "sect", p { class: "muted", "A folder groups layers. Hiding or locking it hides or locks everything inside. Drag layers onto it in the tree." } }
        } else {
            if src.kind.is_capture() && src.kind != Kind::Game { CaptureProps { id } }
            crate::components::source_props::SourceProps { id }
            div { class: "sect", h3 { "Transform" } fieldset { disabled: lock, class: "plain",
                div { class: "pair",
                    Num { label: "X", value: src.x, onchange: move |v: f64| edit(st, id, |s| s.x = v) }
                    Num { label: "Y", value: src.y, onchange: move |v: f64| edit(st, id, |s| s.y = v) }
                    Num { label: "W", value: src.w, onchange: move |v: f64| edit(st, id, |s| s.w = v.max(20.0)) }
                    Num { label: "H", value: src.h, onchange: move |v: f64| edit(st, id, |s| s.h = v.max(20.0)) }
                }
                Slider { label: "Scale", value: src.scale_pct(), min: 5.0, max: 300.0, step: 1.0, unit: "%",
                    onchange: move |v: f64| edit(st, id, |s| { let (nw, nh) = s.kind.native(); let (cx, cy) = (s.x + s.w / 2.0, s.y + s.h / 2.0); s.w = (nw * v / 100.0).round(); s.h = (nh * v / 100.0).round(); s.x = (cx - s.w / 2.0).round(); s.y = (cy - s.h / 2.0).round(); }) }
                Slider { label: "Rotation", value: src.rot, min: -180.0, max: 180.0, step: 0.5, unit: "°", onchange: move |v: f64| edit(st, id, |s| s.rot = v) }
                div { class: "btnrow",
                    button { class: "pill sm ghost", onclick: move |_| { let (cw, ch) = st.read().canvas_wh(); edit(st, id, move |s| { let (mut w, mut h) = s.kind.native(); if w > cw { h *= cw / w; w = cw; } s.w = w; s.h = h; s.rot = 0.0; s.x = ((cw - w) / 2.0).round(); s.y = ((ch - h) / 2.0).round(); }) }, Icon { name: "reset" } "Reset" }
                    button { class: "pill sm ghost", onclick: move |_| { let (cw, ch) = st.read().canvas_wh(); edit(st, id, move |s| { s.x = 0.0; s.y = 0.0; s.w = cw; s.h = ch; s.rot = 0.0; }) }, Icon { name: "maximize" } "Fill canvas" }
                    button { class: "pill sm ghost", onclick: move |_| { let (cw, ch) = st.read().canvas_wh(); edit(st, id, move |s| { s.x = ((cw - s.w) / 2.0).round(); s.y = ((ch - s.h) / 2.0).round(); }) }, "Center" }
                    if st.read().vertical {
                        button { class: "pill sm ghost", title: "Full 1920 × 1080 picture in the middle of the vertical canvas (drag it to move)", onclick: move |_| { edit(st, id, move |s| { let k = 1920.0 / s.w.max(1.0); s.h = (s.h * k).round(); s.w = 1920.0; s.x = ((1080.0 - s.w) / 2.0).round(); s.y = ((1920.0 - s.h) / 2.0).round(); s.rot = 0.0; }) }, "1920×1080, centered" }
                    }
                }
            } }
            if src.kind.atlas_overlay().is_some() {
                div { class: "sect", h3 { "Atlas overlay" }
                    div { class: "field wide", label { r#for: "iOv", "Options" }
                        input { id: "iOv", class: "txt mono", value: "{src.ov}", maxlength: "300", placeholder: "{ov_hint(src.kind)}",
                            oninput: move |e| edit(st, id, |s| s.ov = e.value()), onkeydown: move |e: KeyboardEvent| e.stop_propagation() }
                    }
                    p { class: "muted small", "{ov_help(src.kind)} Same options as the cards on the Atlas dashboard's OBS overlays page." }
                    if st.read().atlas.is_none() {
                        button { class: "pill sm ghost", onclick: move |_| st.write().page = crate::state::Page::Widgets, Icon { name: "zap" } "Sign in with Atlas" }
                    }
                }
            }
            div { class: "sect", h3 { "Appearance" }
                Slider { label: "Opacity", value: src.opacity, min: 0.0, max: 100.0, step: 1.0, unit: "%", onchange: move |v: f64| edit(st, id, |s| s.opacity = v) }
                Slider { label: "Corners", value: src.radius, min: 0.0, max: 200.0, step: 1.0, unit: "px", onchange: move |v: f64| edit(st, id, |s| s.radius = v) }
            }
            div { class: "sect",
                div { class: "sect-h", h3 { "Drop shadow" } Switch { on: src.shadow, label: "Drop shadow", onchange: move |v: bool| edit(st, id, |s| s.shadow = v) } }
                if src.shadow {
                    Slider { label: "Blur", value: src.shadow_blur, min: 0.0, max: 120.0, step: 1.0, unit: "px", onchange: move |v: f64| edit(st, id, |s| s.shadow_blur = v) }
                    Slider { label: "Strength", value: src.shadow_opacity, min: 0.0, max: 100.0, step: 1.0, unit: "%", onchange: move |v: f64| edit(st, id, |s| s.shadow_opacity = v) }
                }
            }
            if matches!(src.kind, Kind::Webcam | Kind::Capture) && !src.live2d {
                div { class: "sect",
                    h3 { if src.chroma && src.ai_bg == "Remove" { "AI chroma key" } else { "AI background" } }
                    div { class: "seg aiseg", role: "radiogroup", "aria-label": "AI background",
                        for m in ["Off", "Remove", "Blur"] {
                            button { role: "radio", "aria-checked": "{src.ai_bg == m}", class: if src.ai_bg == m { "on" } else { "" },
                                onclick: move |_| edit(st, id, |s| { s.ai_bg = m.into(); if m != "Off" { s.chroma = false; } }), "{m}" }
                        }
                    }
                    if src.ai_bg != "Off" {
                        div { class: "field wide", label { r#for: "iAiQ", "Quality" }
                            select { onkeydown: move |e: KeyboardEvent| e.stop_propagation(), id: "iAiQ", class: "sel", value: "{src.ai_quality}", onchange: move |e| edit(st, id, |s| s.ai_quality = e.value()),
                                for q in ["Fast", "Balanced", "Quality"] { option { value: "{q}", selected: src.ai_quality == q, "{q}" } } }
                        }
                        Slider { label: "Edge softness", value: src.ai_edge, min: 0.0, max: 100.0, step: 1.0, unit: "", onchange: move |v: f64| edit(st, id, |s| s.ai_edge = v) }
                    }
                    p { class: "muted small", if src.chroma && src.ai_bg == "Remove" { "AI chroma key: the AI cuts out you or your model and the green key clears the background, so green parts of a model (eyes, clothes, hair) stay. Best for VTubers." } else { "Removes or blurs what's behind you without a green screen. Turn on Chroma key too for AI chroma key. Fast is lightest on low-end PCs; it runs on the graphics card when there is one. The AI model downloads once the first time." } }
                }
            }
            div { class: "sect",
                div { class: "sect-h", h3 { "Chroma key" } Switch { on: src.chroma, label: "Chroma key", onchange: move |v: bool| edit(st, id, |s| { s.chroma = v; if v { s.ai_bg = "Off".into(); } }) } }
                if src.chroma {
                    div { class: "field", label { r#for: "iKey", "Key color" }
                        input { onkeydown: move |e: KeyboardEvent| e.stop_propagation(), id: "iKey", r#type: "color", class: "swatch", value: "{src.chroma_color}", oninput: move |e| edit(st, id, |s| s.chroma_color = e.value()) }
                        span { class: "mono muted", "{src.chroma_color}" }
                    }
                    Slider { label: "Similarity", value: src.chroma_similarity, min: 1.0, max: 100.0, step: 1.0, unit: "", onchange: move |v: f64| edit(st, id, |s| s.chroma_similarity = v) }
                } else if src.kind == Kind::Webcam {
                    p { class: "muted", "Turn on to remove the green screen behind you." }
                }
            }
            if has_text || has_color {
                div { class: "sect", h3 { "Content" }
                    if has_text {
                        div { class: "field wide", label { r#for: "iT1", "Text" } input { onkeydown: move |e: KeyboardEvent| e.stop_propagation(), id: "iT1", class: "txt", value: "{src.text}", maxlength: "80", oninput: move |e| edit(st, id, |s| s.text = e.value()) } }
                    }
                    if src.kind == Kind::LowerThird {
                        div { class: "field wide", label { r#for: "iT2", "Subtitle" } input { onkeydown: move |e: KeyboardEvent| e.stop_propagation(), id: "iT2", class: "txt", value: "{src.subtext}", maxlength: "80", oninput: move |e| edit(st, id, |s| s.subtext = e.value()) } }
                    }
                    if has_color {
                        div { class: "field", label { r#for: "iCol", if src.kind == Kind::Color { "Color" } else { "Accent" } }
                            input { onkeydown: move |e: KeyboardEvent| e.stop_propagation(), id: "iCol", r#type: "color", class: "swatch", value: "{src.color}", oninput: move |e| edit(st, id, |s| s.color = e.value()) }
                            span { class: "mono muted", "{src.color}" }
                        }
                    }
                }
            }
        }
        div { class: "sect",
            button { class: "pill sm danger", onclick: move |_| { let mut s = st.write(); s.remove(id); s.sel = Sel::None; }, Icon { name: "trash" } if folder { "Delete folder" } else { "Delete source" } }
        }
    }
}

#[component]
fn SceneInspector(id: u32) -> Element {
    let mut st = use_studio();
    let Some(sc) = st.read().scenes.iter().find(|x| x.id == id).cloned() else { return rsx! {} };
    let count = sc.layers.len();
    let only = st.read().scenes.len() <= 1;
    let mut set = move |f: Box<dyn FnOnce(&mut crate::state::Scene)>| { if let Some(x) = st.write().scenes.iter_mut().find(|x| x.id == id) { f(x) } };
    rsx! {
        div { class: "sect",
            div { class: "field wide", label { r#for: "sName", "Name" }
                input { onkeydown: move |e: KeyboardEvent| e.stop_propagation(), id: "sName", class: "txt", value: "{sc.name}", maxlength: "60", oninput: move |e| { let v = e.value(); set(Box::new(move |x| x.name = v)) } }
            }
            p { class: "muted", "{count} top-level layer(s). Without Studio Mode, clicking a scene cuts straight to it (live, that's on air). With Studio Mode it loads into Preview first." }
            div { class: "btnrow",
                button { class: "pill sm ghost", onclick: move |_| { let mut s = st.write(); s.studio_mode = true; s.preview = id; }, Icon { name: "columns" } "Open in Preview" }
                button { class: "pill sm ghost", onclick: move |_| { let mut s = st.write(); s.program = id; if !s.studio_mode { s.preview = id; } }, "Send to Program" }
            }
        }
        div { class: "sect", h3 { "Canvas" }
            div { class: "field", label { r#for: "sBg", "Background" }
                input { onkeydown: move |e: KeyboardEvent| e.stop_propagation(), id: "sBg", r#type: "color", class: "swatch", value: "{sc.background}", oninput: move |e| { let v = e.value(); set(Box::new(move |x| x.background = v)) } }
                span { class: "mono muted", "{sc.background}" }
            }
        }
        div { class: "sect",
            button { class: "pill sm danger", disabled: only, title: if only { "You need at least one scene" } else { "" },
                onclick: move |_| st.write().remove_scene(id),
                Icon { name: "trash" } "Delete scene" }
        }
    }
}

// ---- small controls ----

#[component]
pub fn Slider(label: &'static str, value: f64, min: f64, max: f64, step: f64, unit: &'static str, onchange: EventHandler<f64>) -> Element {
    let pct = ((value - min) / (max - min) * 100.0).clamp(0.0, 100.0);
    let shown = if step < 1.0 { format!("{value:.1}{unit}") } else { format!("{value:.0}{unit}") };
    rsx! {
        div { class: "field",
            label { "{label}" }
            input { onkeydown: move |e: KeyboardEvent| e.stop_propagation(), r#type: "range", min: "{min}", max: "{max}", step: "{step}", value: "{value}", style: "--p:{pct}%", "aria-label": "{label}",
                oninput: move |e| { if let Ok(v) = e.value().parse::<f64>() { onchange.call(v) } } }
            input { onkeydown: move |e: KeyboardEvent| e.stop_propagation(), class: "mini", value: "{shown}", "aria-label": "{label} value",
                onchange: move |e| { let t: String = e.value().chars().filter(|c| c.is_ascii_digit() || *c == '.' || *c == '-').collect(); if let Ok(v) = t.parse::<f64>() { onchange.call(v.clamp(min, max)) } } }
        }
    }
}

#[component]
fn Num(label: &'static str, value: f64, onchange: EventHandler<f64>) -> Element {
    rsx! {
        div { class: "num", span { "{label}" }
            input { onkeydown: move |e: KeyboardEvent| e.stop_propagation(), r#type: "number", value: "{value:.0}", step: "1", "aria-label": "{label}", oninput: move |e| { if let Ok(v) = e.value().parse::<f64>() { onchange.call(v) } } }
        }
    }
}

#[component]
pub fn Switch(on: bool, label: String, onchange: EventHandler<bool>) -> Element {
    rsx! { button { class: "switch", role: "switch", "aria-checked": "{on}", "aria-label": "{label}", onclick: move |_| onchange.call(!on) } }
}

/// Example options for each Atlas overlay (shown as the box's placeholder).
fn ov_hint(k: Kind) -> &'static str {
    match k {
        Kind::ChatBox => "size=20&fade=30&max=12&align=left",
        Kind::Counter => "name=deaths&size=56",
        Kind::Goal => "goal=<goal id>",
        Kind::EventList => "mode=ticker&types=follow,sub,raid",
        Kind::Stats => "show=viewers,uptime,chat&layout=row",
        _ => "",
    }
}
fn ov_help(k: Kind) -> &'static str {
    match k {
        Kind::Alert => "Alert text, sound and text-to-speech come from your Atlas Alert box settings. Keep it full-canvas (1920×1080); alerts appear in the middle.",
        Kind::ChatBox => "Text size, hide after seconds (0 = never), most messages, side, and theme=solid or theme=clean for no background.",
        Kind::Counter => "name = which counter (as in !name). Optional size, icon and label.",
        Kind::Goal => "goal = the goal's id from the Atlas dashboard's Goals page (blank shows your first goal).",
        Kind::EventList => "mode=latest or ticker; types = which events to show.",
        Kind::Stats => "show = viewers, uptime, chat, peak, chatters; layout=row or column; offline=hide.",
        _ => "",
    }
}

/// Capture source settings: the Live2D switch (cameras), then which camera / capture card, window or monitor.
#[component]
fn CaptureProps(id: u32) -> Element {
    let st = use_studio();
    let Some(src) = st.read().source(id).cloned() else { return rsx! {} };
    rsx! {
        div { class: "sect", h3 { if src.live2d { "Live2D avatar" } else { "{src.kind.label()}" } }
            if src.kind == Kind::Capture && src.vtuber {
                // VTuber Model: the built-in Live2D avatar, or a VTuber app's virtual camera (VSeeFace and friends).
                div { class: "seg", role: "radiogroup", "aria-label": "VTuber mode",
                    button { role: "radio", "aria-checked": "{src.live2d}", class: if src.live2d { "on" } else { "" },
                        onclick: move |_| edit(st, id, |s| { s.live2d = true; s.chroma = false; s.ai_bg = "Off".into(); }), "Live2D (built in)" }
                    button { role: "radio", "aria-checked": "{!src.live2d}", class: if !src.live2d { "on" } else { "" },
                        onclick: move |_| {
                            edit(st, id, |s| { s.live2d = false; s.chroma = true; s.chroma_color = "#00ff00".into(); s.chroma_similarity = 40.0; });
                            // Find the VTuber app's virtual camera by its name.
                            spawn(async move {
                                let cams = tokio::task::spawn_blocking(crate::engine::cameras).await.unwrap_or_default();
                                let want = ["vseeface", "vtube", "warudo", "vnyan", "animaze", "vmagicmirror", "3tene", "virtual"];
                                if let Some(c) = cams.into_iter().find(|c| { let l = c.to_lowercase(); want.iter().any(|w| l.contains(w)) }) {
                                    edit(st, id, move |s| { if !s.dev.starts_with("dshow:") { s.dev = format!("dshow:{c}"); s.dev_label = c; } });
                                }
                            });
                        }, "VSeeFace / virtual camera" }
                }
                p { class: "muted small", if src.live2d { "Your Live2D model, moved by face tracking from your webcam." } else { "Turn on the virtual camera in VSeeFace (or VTube Studio, Warudo…) with a green background; the green is keyed out." } }
            } else if src.kind == Kind::Capture {
                div { class: "sect-h", b { "Live2D avatar" } Switch { on: src.live2d, label: "Live2D avatar with face tracking", onchange: move |v: bool| edit(st, id, |s| { s.live2d = v; if v { s.chroma = false; s.ai_bg = "Off".into(); } }) } }
            }
            if src.kind == Kind::Capture && src.live2d { crate::components::live2d::Live2DProps { id } }
            else { crate::components::capture::DeviceProps { id } }
            if matches!(src.kind, Kind::Capture | Kind::Webcam) && !src.live2d { CamFormatProps { id } }
        }
    }
}

/// Like OBS's Resolution / FPS for a video capture device: the device's best (up to 1080p60), or a set size and rate.
#[component]
fn CamFormatProps(id: u32) -> Element {
    let st = use_studio();
    let Some(src) = st.read().source(id).cloned() else { return rsx! {} };
    let sizes = ["", "3840x2160", "2560x1440", "1920x1080", "1600x900", "1280x720", "640x480"];
    let rates = ["", "60", "59.94", "50", "30", "29.97", "25", "24"];
    let odd_size = !sizes.contains(&src.cap_size.as_str());
    let odd_rate = !rates.contains(&src.cap_fps.as_str());
    rsx! {
        div { class: "field wide", label { r#for: "iCapRes", "Resolution" }
            select { onkeydown: move |e: KeyboardEvent| e.stop_propagation(), id: "iCapRes", class: "sel", value: "{src.cap_size}", onchange: move |e| edit(st, id, |s| s.cap_size = e.value()),
                for z in sizes { option { value: "{z}", selected: src.cap_size == z, if z.is_empty() { "Device default (best up to 1080p)" } else { "{z}" } } }
                if odd_size { option { value: "{src.cap_size}", selected: true, "{src.cap_size}" } }
            }
        }
        div { class: "field wide", label { r#for: "iCapFps", "FPS" }
            select { onkeydown: move |e: KeyboardEvent| e.stop_propagation(), id: "iCapFps", class: "sel", value: "{src.cap_fps}", onchange: move |e| edit(st, id, |s| s.cap_fps = e.value()),
                for r in rates { option { value: "{r}", selected: src.cap_fps == r, if r.is_empty() { "Device default (up to 60)" } else { "{r}" } } }
                if odd_rate { option { value: "{src.cap_fps}", selected: true, "{src.cap_fps}" } }
            }
        }
        p { class: "muted small", "Opened once and shared by every scene and both canvases, like OBS. Unplugged or busy in another app? It comes back here by itself." }
    }
}
