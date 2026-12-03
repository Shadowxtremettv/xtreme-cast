//! The program area. `StageArea` shows one editable canvas, or in Studio Mode (like OBS) Preview and
//! Program side by side with the transition controls between them. `Canvas` draws any scene at
//! 1920×1080 scaled to fit; when editable, sources can be selected, moved (with snapping), resized and
//! rotated, with safe zones and the live/preview tally.
use dioxus::prelude::*;
use crate::{components::icons::Icon, state::{Kind, Live, Sel, Source, Studio}, use_studio};

#[component]
pub fn StageArea() -> Element {
    let mut st = use_studio();
    let s = st.read();
    let (studio, program, preview, tr, ms) = (s.studio_mode, s.program, s.preview, s.transition.clone(), s.transition_ms);
    let (dual, vertical) = (s.dual, s.vertical);
    // The canvas you're not editing has its own scene picker (side by side), so each canvas switches on its own.
    let (others, other_on) = { let (o, p) = s.other_list(); (o.iter().map(|x| (x.id, x.name.clone())).collect::<Vec<_>>(), p) };
    drop(s);
    rsx! {
        main { class: if studio { "stage studio" } else { "stage" }, "aria-label": "Program canvas",
            SceneBar {}
            div { class: "stage-row",
            if studio {
                div { class: "studio-col",
                    div { class: "studio-label", span { class: "tag pv", "PREVIEW" } span { class: "muted", "click a scene to load it here" } }
                    Canvas { key: "pv-{preview}", scene: preview, editable: true, role: "preview", other: false }
                }
                div { class: "transition-col glass",
                    button { class: "pill gold", title: "Send Preview to Program", onclick: move |_| st.write().transition_now(), Icon { name: "swap" } "Transition" }
                    button { class: "pill sm ghost", title: "Cut instantly", onclick: move |_| st.write().transition_now(), "Cut" }
                    span { class: "muted small", "{tr} · {ms:.0} ms" }
                }
                div { class: "studio-col",
                    div { class: "studio-label", span { class: "tag pg", "PROGRAM" } span { class: "muted", "what viewers see" } }
                    Canvas { key: "pg-{program}", scene: program, editable: false, role: "program", other: false }
                }
            } else if dual {
                // Side by side: horizontal on the left, vertical on the right. The one you're editing is live to the
                // mouse; click the other to edit it instead.
                for v in [false, true] {
                    div { key: "{v}", class: if v { "studio-col vcol" } else { "studio-col hcol" },
                        div { class: "studio-label",
                            span { class: if v == vertical { "tag pg" } else { "tag" }, if v { "VERTICAL SCENES 9:16" } else { "SCENES 16:9" } }
                            span { class: "muted", if v == vertical { "editing" } else { "click to edit" } }
                            if v != vertical && !others.is_empty() {
                                select { class: "sel vpick", "aria-label": if v { "Scene on the vertical canvas" } else { "Scene on the 16:9 canvas" },
                                    title: "Which scene this canvas shows (switches it on its own)",
                                    onkeydown: move |e: KeyboardEvent| e.stop_propagation(),
                                    onchange: move |e| { if let Ok(id) = e.value().parse::<u32>() { st.write().vprogram = id; } },
                                    for (id, name) in others.clone() { option { key: "{id}", value: "{id}", selected: id == other_on, "{name}" } }
                                }
                            }
                        }
                        Canvas { key: "{v}-{program}-{vertical}", scene: program, editable: v == vertical, role: "program", other: v != vertical }
                    }
                }
            } else {
                div { class: "studio-col single", Canvas { key: "ed-{program}", scene: program, editable: true, role: "program", other: false } }
            }
            }
        }
    }
}

/// Scene switcher: one button per scene above the canvas (keys 1–9 do the same). Without Studio Mode a click
/// cuts straight to that scene; with Studio Mode it loads the scene into Preview (then press Transition).
#[component]
pub fn SceneBar() -> Element {
    let mut st = use_studio();
    let s = st.read();
    let scenes: Vec<(u32, String)> = s.scenes.iter().map(|x| (x.id, x.name.clone())).collect();
    let (program, preview, studio) = (s.program, s.preview, s.studio_mode);
    let live = matches!(s.live, Live::On | Live::Stopping);
    let (vertical, dual) = (s.vertical, s.dual);
    drop(s);
    rsx! {
        nav { class: "scenebar", "aria-label": "Switch scene",
            crate::components::collections::CollectionMenu {}
            div { class: "canvas-toggle", role: "group", "aria-label": "Canvas",
                button { "aria-pressed": "{!vertical}", title: "Edit the normal 16:9 canvas", onclick: move |_| st.write().set_vertical(false), Icon { name: "monitor" } "Horizontal" }
                button { "aria-pressed": "{vertical}", title: "Edit the vertical 9:16 canvas (for Twitch and YouTube vertical)", onclick: move |_| st.write().set_vertical(true), Icon { name: "phone" } "Vertical" }
                button { "aria-pressed": "{dual}", title: "Show both canvases side by side", onclick: move |_| { let v = !st.read().dual; st.write().dual = v; }, Icon { name: "columns" } "Side by side" }
            }
            // Scene buttons live in the Scenes panel (and keys 1–9, search, Stream Deck), not up here.
            span { class: "muted small scenebar-hint", if vertical { "Editing vertical scenes" } else { "" } }
            { let _ = (scenes, program, preview, studio, live); }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Mode { Move, Resize(i8, i8), Rotate }   // Resize(dx, dy): which edges move (-1 left/top, 1 right/bottom, 0 none)

#[derive(Clone, Copy, PartialEq)]
struct Drag { id: u32, mode: Mode, cx: f64, cy: f64, x: f64, y: f64, w: f64, h: f64, rot: f64, center: (f64, f64), grab_angle: f64 }

/// One scene on the canvas being edited (1920×1080 or vertical 1080×1920). `role`: "program" shows the live/preview tally; "preview" a green PREVIEW tag.
#[component]
pub fn Canvas(scene: u32, editable: bool, role: &'static str, other: bool) -> Element {
    let mut st = use_studio();
    let mut size = use_signal(|| (1200.0f64, 700.0f64));
    let mut drag = use_signal(|| None::<Drag>);
    let mut guides = use_signal(|| (None::<f64>, None::<f64>));
    let (ww, wh) = size();
    // 1920x1080, or 1080x1920 while editing the vertical canvas.
    let (cw, ch) = { let (w, h) = st.read().canvas_wh(); if other { (h, w) } else { (w, h) } };
    let scale = ((ww - 4.0) / cw).min((wh - 4.0) / ch).max(0.05);
    let (ox, oy) = ((ww - cw * scale) / 2.0, (wh - ch * scale) / 2.0);

    let s = st.read();
    let found = if other { let (os, op) = s.other_list(); os.iter().find(|x| x.id == op).or(s.scenes.iter().find(|x| x.id == scene)) } else { s.scenes.iter().find(|x| x.id == scene) };
    let Some(sc) = found else { return rsx! {} };
    let (scene_name, bg) = (sc.name.clone(), sc.background.clone());
    let list = if other {
        let (os, op) = s.other_list();
        if os.is_empty() { s.draw_list_other(scene) } else { Studio::draw_list_in(os, op) }
    } else { s.draw_list(scene) };
    let sel_src = if editable { match s.sel { Sel::Source(id) => list.iter().find(|(x, _)| x.id == id).cloned(), _ => None } } else { None };
    let live = matches!(s.live, Live::On | Live::Stopping);
    let starting = s.live == Live::Starting;
    let safe = s.safe_zones && editable;
    drop(s);
    // Lite mode: overlays in the Studio Mode preview pause (each one is a whole web page); Program stays live.
    let overlays_paused = st.read().lite && (role == "preview" || other);
    // The real preview (the program scene's actual picture), on the main canvas showing the program scene.
    let ptick = use_context::<crate::PreviewTick>().0();
    let vtick = use_context::<crate::VPreviewTick>().0();
    // The preview is the normal on-air scene: on the editing canvas while you edit normal scenes, or on the
    // side-by-side canvas while you edit vertical ones.
    let shows_main = { let s2 = st.read(); if other { s2.vertical } else { !s2.vertical && scene == s2.program } };
    // The vertical program's own preview: on the side-by-side column while you edit normal scenes, or on the
    // editing canvas while you edit vertical ones.
    let shows_vert = { let s2 = st.read(); if other { !s2.vertical } else { s2.vertical && scene == s2.program } };
    // The editor's own picture: with live previews on and nothing live or recording, the window draws every source
    // itself (capture cards and webcams as live video, overlays as their pages, pictures, text…), smooth and on the
    // graphics card like OBS. While live or recording the stream has the capture cards, so its picture is shown.
    let gpu = cfg!(not(target_os = "android")) && { let s2 = st.read(); s2.live_previews && s2.live == Live::Off && !s2.recording };
    #[cfg(not(target_os = "android"))]
    let preview_url = if gpu || !st.read().live_previews || role != "program" { None }
        else if shows_main && ptick > 0 { crate::localserve::base().map(|b| format!("{b}/preview.mjpg?{ptick}")) }
        else if shows_vert && vtick > 0 { crate::localserve::base().map(|b| format!("{b}/preview-v.mjpg?{vtick}")) }
        else { None };
    #[cfg(target_os = "android")]
    let preview_url: Option<String> = { let _ = (ptick, vtick, shows_main, shows_vert); None };
    // An empty vertical scene with a 16:9 twin that has layers (OBS's Aitum Vertical makes those): offer to copy it.
    let empty_twin = if shows_vert { st.read().empty_vertical_twin() } else { None };
    let dual = st.read().dual;
    let (g_x, g_y) = guides();
    let (tally_class, tally_text) = match role {
        "preview" => ("tally preview", "PREVIEW"),
        _ if live => ("tally live", "LIVE"),
        _ if starting => ("tally preview", "CONNECTING"),
        _ => ("tally preview", "PREVIEW"),
    };

    // Moving, resizing and rotating. Mouse events on desktop and touch events on Android both feed these;
    // all the math works from plain screen coordinates (Pt).
    let mut on_move = move |p: Pt| {
        let Some(d) = drag() else { return };
        let (dx, dy) = ((p.x - d.cx) / scale, (p.y - d.cy) / scale);
        let shift = p.shift;
        let mut s = st.write();
        let Some(src) = s.source_mut(d.id) else { return };
        match d.mode {
            Mode::Move => {
                let (mut nx, mut ny) = (d.x + dx, d.y + dy);
                let snap = 10.0 / scale;
                let (mut gx, mut gy) = (None, None);
                for (edge, line) in [(nx, 0.0), (nx + d.w / 2.0, cw / 2.0), (nx + d.w, cw)] { if (edge - line).abs() < snap { nx += line - edge; gx = Some(line); break; } }
                for (edge, line) in [(ny, 0.0), (ny + d.h / 2.0, ch / 2.0), (ny + d.h, ch)] { if (edge - line).abs() < snap { ny += line - edge; gy = Some(line); break; } }
                src.x = nx.round(); src.y = ny.round();
                drop(s);
                if guides() != (gx, gy) { guides.set((gx, gy)); }
            }
            Mode::Resize(ex, ey) => {
                // Work in the source's own (rotated) axes so the opposite edge stays put.
                let (sin, cos) = d.rot.to_radians().sin_cos();
                let (lx, ly) = (dx * cos + dy * sin, -dx * sin + dy * cos);
                let (mut dw, mut dh) = (lx * ex as f64, ly * ey as f64);
                if shift && ex != 0 && ey != 0 { let r = d.w / d.h; if dw.abs() / d.w > dh.abs() / d.h { dh = dw / r } else { dw = dh * r } }
                let nw = (d.w + dw).max(20.0);
                let nh = (d.h + dh).max(20.0);
                let (dw, dh) = (nw - d.w, nh - d.h);
                let (cxl, cyl) = (dw / 2.0 * ex as f64, dh / 2.0 * ey as f64);
                let (cxw, cyw) = (cxl * cos - cyl * sin, cxl * sin + cyl * cos);
                let (ccx, ccy) = (d.x + d.w / 2.0 + cxw, d.y + d.h / 2.0 + cyw);
                src.w = nw.round(); src.h = nh.round();
                src.x = (ccx - nw / 2.0).round(); src.y = (ccy - nh / 2.0).round();
            }
            Mode::Rotate => {
                let a = (p.y - d.center.1).atan2(p.x - d.center.0).to_degrees();
                let mut r = d.rot + (a - d.grab_angle);
                if !r.is_finite() { return; }   // pointer exactly on the center: no angle
                r = ((r + 180.0).rem_euclid(360.0)) - 180.0;
                if shift { r = (r / 15.0).round() * 15.0 } else if r.abs() < 3.0 { r = 0.0 }
                src.rot = (r * 10.0).round() / 10.0;
            }
        }
    };
    let mut end = move || { if drag().is_some() { drag.set(None); guides.set((None, None)); } };
    let mut begin = move |p: Pt, src: &Source, mode: Mode| {
        // For rotation: the source's center on screen is (h/2 + 53) canvas px below the rotate handle,
        // along the source's rotated vertical axis. (p.hx, p.hy) is the handle's center.
        let (sin, cos) = src.rot.to_radians().sin_cos();
        let down = (src.h / 2.0 + 53.0) * scale;
        let center = (p.hx - down * sin, p.hy + down * cos);
        let grab_angle = (p.y - center.1).atan2(p.x - center.0).to_degrees();
        drag.set(Some(Drag { id: src.id, mode, cx: p.x, cy: p.y, x: src.x, y: src.y, w: src.w, h: src.h, rot: src.rot, center, grab_angle }));
    };
    // A press on a source or handle sets this, so the press doesn't also count as "clicked empty canvas"
    // (no reliance on stopping the event from bubbling).
    let mut picked = use_signal(|| false);
    let wrap_class = if other { "canvas-wrap other" } else if editable { "canvas-wrap" } else { "canvas-wrap readonly" };

    rsx! {
        div { class: "{wrap_class}",
            onclick: move |_: MouseEvent| { if other { let v = !st.peek().vertical; st.write().set_vertical(v); } },
            onresize: move |e| { if let Ok(r) = e.get_content_box_size() { if r.width > 0.0 { size.set((r.width, r.height)); } } },
            onmousemove: move |e: MouseEvent| { if drag().is_some() { on_move(Pt::mouse(&e)) } },
            onmouseup: move |_| end(),
            onmouseleave: move |_| end(),
            ontouchmove: move |e: TouchEvent| { if drag().is_some() { if let Some(p) = Pt::touch(&e) { e.prevent_default(); on_move(p) } } },
            ontouchend: move |_| end(),
            ontouchcancel: move |_| end(),
            div { class: format!("canvas{}{}", if safe { "" } else { " no-safe" }, if preview_url.is_some() { " previewing" } else { "" }), style: "left:{ox}px; top:{oy}px; width:{cw}px; height:{ch}px; transform:scale({scale}); background:{bg}",
                onmousedown: move |_| {
                    if picked() { picked.set(false); return; }
                    if editable { let mut s = st.write(); s.sel = Sel::None; s.fx_open = None; }
                },
                ontouchstart: move |_| {
                    if picked() { picked.set(false); return; }
                    if editable { let mut s = st.write(); s.sel = Sel::None; s.fx_open = None; }
                },
                if let Some(u) = preview_url.clone() { img { class: "real-preview", src: "{u}", alt: "", draggable: "false" } }
                div { class: "layers",
                    for (src, locked) in list.clone() {
                        SourceView { key: "{src.id}", src: src.clone(), locked: locked || !editable, selected: sel_src.as_ref().map(|x| x.0.id) == Some(src.id), paused: overlays_paused, preview: role == "preview", gpu,
                            onpick: { let src = src.clone(); move |p: Pt| {
                                if !editable { return; }
                                picked.set(true);
                                { let mut s = st.write(); s.sel = Sel::Source(src.id); s.fx_open = None; s.side = crate::state::Side::Properties; s.mtab = "side"; }
                                if !locked { begin(p, &src, Mode::Move); }
                            } }
                        }
                    }
                }
                if let Some(x) = g_x { div { class: "guide v", style: "left:{x}px" } }
                if let Some(y) = g_y { div { class: "guide h", style: "top:{y}px" } }
                div { class: "safe", "aria-hidden": "true", div { class: "action" } div { class: "title" } span { class: "cross" } }
                if let Some((src, locked)) = sel_src.clone() {
                    div { class: if locked { "selbox locked" } else { "selbox" },
                        style: "left:{src.x}px; top:{src.y}px; width:{src.w}px; height:{src.h}px; transform:rotate({src.rot}deg); --inv:{1.0 / scale}",
                        // A press anywhere inside the selected source keeps it selected and moves it, even where
                        // another source lies on top of it (like OBS). To pick the one on top: the Sources list, or
                        // Esc / a click off the source first.
                        span { class: "grab",
                            onmousedown: { let src = src.clone(); move |e: MouseEvent| { picked.set(true); if !locked { begin(Pt::mouse(&e), &src, Mode::Move); } } },
                            ontouchstart: { let src = src.clone(); move |e: TouchEvent| { if let Some(p) = Pt::touch(&e) { picked.set(true); if !locked { begin(p, &src, Mode::Move); } } } },
                        }
                        for (cls, ex, ey) in [("nw", -1i8, -1i8), ("n", 0, -1), ("ne", 1, -1), ("e", 1, 0), ("se", 1, 1), ("s", 0, 1), ("sw", -1, 1), ("w", -1, 0)] {
                            span { class: "h {cls}",
                                onmousedown: { let src = src.clone(); move |e: MouseEvent| { picked.set(true); begin(Pt::mouse(&e), &src, Mode::Resize(ex, ey)); } },
                                ontouchstart: { let src = src.clone(); move |e: TouchEvent| { if let Some(p) = Pt::touch(&e) { picked.set(true); begin(p, &src, Mode::Resize(ex, ey)); } } },
                            }
                        }
                        span { class: "rot", title: "Rotate (Shift: 15° steps)",
                            onmousedown: { let src = src.clone(); move |e: MouseEvent| { picked.set(true); begin(Pt::mouse(&e), &src, Mode::Rotate); } },
                            ontouchstart: { let src = src.clone(); move |e: TouchEvent| { if let Some(p) = Pt::touch(&e) { picked.set(true); begin(p, &src, Mode::Rotate); } } },
                        }
                        span { class: "dims", if drag().map(|d| d.mode == Mode::Rotate).unwrap_or(false) { "{src.rot:.1}°" } else { "{src.w:.0} × {src.h:.0}" } }
                    }
                }
            }
            div { class: "{tally_class}", style: "left:{ox + 12.0}px; top:{oy + 12.0}px", span { class: "dot" } span { "{tally_text}" } }
            div { class: "scene-tag glass", style: "right:{ox + 12.0}px; top:{oy + 12.0}px", "{scene_name}" }
            // No real picture before the streaming engine is here (it used to arrive only when going live): say so.
            if role == "program" && shows_main && cfg!(target_os = "windows") && st.read().live_previews && !gpu && !crate::engine::have_engine() {
                EngineNote { bottom: oy + 12.0 }
            } else if role == "program" && (shows_main || shows_vert) && cfg!(target_os = "windows") && st.read().live_previews && !live && !gpu {
                PreviewNote { bottom: oy + 12.0, drawing: preview_url.is_some(), slot: if shows_main { 0 } else { 1 } }
            } else if role == "program" && (shows_main || (shows_vert && !dual)) && cfg!(target_os = "windows") && !st.read().live_previews && !live {
                PreviewOffNote { bottom: oy + 12.0 }
            }
            if role == "program" && !live { if let Some((vid, name)) = empty_twin.clone() { EmptyVertical { vid, name } } }
        }
    }
}

/// Why the live preview isn't drawing, or what's left out of it (an overlay that didn't load, a busy camera), so
/// the layout boxes never stand in for the picture without saying why.
#[component]
fn PreviewNote(bottom: f64, drawing: bool, slot: usize) -> Element {
    let mut tick = use_signal(|| 0u32);
    use_future(move || async move { loop { tokio::time::sleep(std::time::Duration::from_millis(1000)).await; tick += 1; } });
    let _ = tick();
    #[cfg(not(target_os = "android"))]
    let text = {
        let note = crate::engine::preview_note_at(slot);
        match crate::engine::preview_problem_at(slot) {
            Some(why) if !drawing => format!("The live preview stopped, so you're seeing the layout. FFmpeg said: {why}{}", if note.is_empty() { String::new() } else { format!(" {note}") }),
            _ => note,
        }
    };
    #[cfg(target_os = "android")]
    let text = { let _ = (drawing, slot); String::new() };
    if text.is_empty() { return rsx! {} }
    rsx! { div { class: "engine-note glass", style: "bottom:{bottom}px", span { class: "small", "{text}" } } }
}

/// Live preview off (Settings): the canvas shows where things sit, not the picture. One click turns it on.
#[component]
fn PreviewOffNote(bottom: f64) -> Element {
    let mut st = use_studio();
    rsx! {
        div { class: "engine-note glass", style: "bottom:{bottom}px",
            onclick: move |e: MouseEvent| e.stop_propagation(),
            span { class: "small", "Live preview is off, so this shows where things sit instead of the picture." }
            button { class: "pill sm", onclick: move |e: MouseEvent| { e.stop_propagation(); st.write().live_previews = true; }, "Turn it on" }
        }
    }
}

/// An empty vertical scene whose 16:9 scene has layers (OBS's Aitum Vertical makes one for every scene, empty until
/// it's set up): one click copies the 16:9 layout in, centered, to move around from there.
#[component]
fn EmptyVertical(vid: u32, name: String) -> Element {
    let mut st = use_studio();
    rsx! {
        div { class: "vempty glass", role: "note",
            onclick: move |e: MouseEvent| e.stop_propagation(),
            b { "This vertical scene is empty" }
            span { class: "muted small", "Copy “{name}” from the 16:9 canvas (centered, then move things where you want them)." }
            button { class: "pill sm gold", onclick: move |e: MouseEvent| { e.stop_propagation(); st.write().fill_vertical_scene(vid); }, Icon { name: "layout" } "Copy the 16:9 layout" }
        }
    }
}

/// "The real picture shows once the streaming engine is here" with a Get it now button, then its progress.
#[component]
fn EngineNote(bottom: f64) -> Element {
    let mut tick = use_signal(|| 0u32);
    use_future(move || async move { loop { tokio::time::sleep(std::time::Duration::from_millis(500)).await; tick += 1; } });
    let _ = tick();
    rsx! {
        div { class: "engine-note glass", style: "bottom:{bottom}px",
            match crate::engine::engine_fetch_state() {
                Some((p, None)) => rsx! { span { "Getting the streaming engine… {p}%" } },
                Some((_, Some(e))) => rsx! { span { class: "err", "{e}" } button { class: "pill xs", onclick: move |_| crate::engine::engine_fetch_start(), "Try again" } },
                None => rsx! {
                    span { "The real picture shows here once the streaming engine is on this PC (one-time download, about 80 MB). Until then you see the layout." }
                    button { class: "pill xs gold", onclick: move |_| crate::engine::engine_fetch_start(), "Get it now" }
                },
            }
        }
    }
}

/// A press position: screen coordinates, Shift, and the center of the pressed element (for the rotate handle).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Pt { x: f64, y: f64, shift: bool, hx: f64, hy: f64 }

impl Pt {
    fn mouse(e: &MouseEvent) -> Self {
        let p = e.client_coordinates();
        let el = e.element_coordinates();
        // The rotate handle is 22px: its center is 11px in from where the press landed inside it.
        Pt { x: p.x, y: p.y, shift: e.modifiers().shift(), hx: p.x - el.x + 11.0, hy: p.y - el.y + 11.0 }
    }
    fn touch(e: &TouchEvent) -> Option<Self> {
        let t = e.touches().into_iter().next()?;
        let p = t.client_coordinates();
        Some(Pt { x: p.x, y: p.y, shift: false, hx: p.x, hy: p.y })
    }
}

/// Mirroring for a flipped source's picture (the box and its handles stay as they are).
fn flip_css(f: [bool; 2]) -> &'static str {
    match f { [true, true] => "transform:scale(-1,-1)", [true, false] => "transform:scaleX(-1)", [false, true] => "transform:scaleY(-1)", _ => "" }
}

#[component]
fn SourceView(src: Source, locked: bool, selected: bool, paused: bool, preview: bool, gpu: bool, onpick: EventHandler<Pt>) -> Element {
    let shadow = if src.shadow { format!("box-shadow:0 {:.0}px {:.0}px rgba(0,0,0,{:.2});", src.shadow_blur / 3.0, src.shadow_blur, src.shadow_opacity / 100.0) } else { String::new() };
    let style = format!("left:{}px; top:{}px; width:{}px; height:{}px; transform:rotate({}deg); opacity:{}; border-radius:{}px; {}",
        src.x, src.y, src.w, src.h, src.rot, src.opacity / 100.0, src.radius, shadow);
    // Full-canvas overlays (like the Atlas Alert Box) let clicks through to what's under them unless selected;
    // select them from the Sources list to move or resize them.
    let passthru = !selected && (src.kind == Kind::Alert || (src.kind.atlas_overlay().is_some() && src.w >= 1000.0 && src.h >= 1000.0));
    let class = format!("src{}{}{}", if locked { " locked" } else { "" }, if selected { " selected" } else { "" }, if passthru { " passthru" } else { "" });
    let r = src.radius;
    rsx! {
        div { class: "{class}", style: "{style}", "aria-label": "{src.name}",
            onmousedown: move |e: MouseEvent| onpick.call(Pt::mouse(&e)),
            ontouchstart: move |e: TouchEvent| { if let Some(p) = Pt::touch(&e) { onpick.call(p) } },
            div { class: "inner", style: "border-radius:{r}px;{flip_css(src.flip)}",
                SourceBody { src: src.clone(), gpu, paused, preview }
            }
        }
    }
}

/// What a source shows inside its box. `gpu`: the real thing, drawn by the window (see Canvas); otherwise a card
/// (the live preview picture is drawn under the boxes then).
#[component]
fn SourceBody(src: Source, gpu: bool, paused: bool, preview: bool) -> Element {
    use crate::components::capture::{CamView, FeedView, FileView};
    use crate::engine::LayerKind;
    // The PC's device list changed: a capture app's game capture may stand in for its card now (or not).
    let _ = use_context::<crate::DevGen>().0();
    rsx! {
                match src.kind {
                    Kind::Game if gpu => match crate::golive_engine::card_app_stand_in(&src) {
                        Some(spec) => rsx! { CamView { src: src.clone(), spec } },
                        None => rsx! { FeedView { src: src.clone(), kind: LayerKind::Game(src.dev.strip_prefix("exe:").map(String::from).filter(|e| !e.is_empty())) } },
                    },
                    Kind::Display if gpu => rsx! { FeedView { src: src.clone(), kind: LayerKind::Display(src.dev.parse().unwrap_or(0)) } },
                    Kind::Window if gpu && !src.dev_label.trim().is_empty() => rsx! { FeedView { src: src.clone(), kind: LayerKind::Window(src.dev_label.clone()) } },
                    Kind::Spout | Kind::Ndi if gpu && !src.dev.trim().is_empty() => rsx! { FeedView { src: src.clone(), kind: LayerKind::Feed(crate::feeds::FeedSpec { key: format!("feed:{}:{}", src.id, src.dev),
                        kind: if src.kind == Kind::Spout { crate::feeds::FeedKind::Spout(src.dev.clone()) } else { crate::feeds::FeedKind::Ndi(src.dev.clone()) } }) } },
                    Kind::Image | Kind::Media | Kind::Slideshow if gpu => rsx! { FileView { src: src.clone() } },
                    Kind::Capture | Kind::Webcam if gpu && !src.live2d => match (aibg_page(&src), crate::golive_engine::cam_spec(&src)) {
                        (Some(u), _) => rsx! { iframe { class: "fill atlas-ov", src: "{u}", title: "{src.name}", tabindex: "-1" } },
                        (None, Some(spec)) => rsx! { CamView { src: src.clone(), spec } },
                        (None, None) => rsx! { crate::components::capture::CaptureView { src: src.clone() } },
                    },
                    Kind::Game | Kind::Image | Kind::Media | Kind::Slideshow => rsx! { crate::components::capture::CaptureView { src: src.clone() } },
                    Kind::Scene => rsx! { NestedScene { scene: src.scene_ref, depth: 1, w: src.w, h: src.h, gpu } },
                    Kind::Spout | Kind::Ndi => rsx! {
                        div { class: if src.dev.is_empty() { "fill v-native missing" } else { "fill v-native" },
                            div { class: "native-card", crate::components::icons::Icon { name: crate::components::icons::kind_icon(src.kind) }
                                b { "{src.name}" }
                                if src.dev.is_empty() { span { "Pick a sender in Properties" } } else { span { "{src.dev} · shown in the live preview" } } } }
                    },
                    Kind::Webcam => rsx! {
                        div { class: if src.ai_bg == "Blur" { "fill v-cam ai-blur" } else { "fill v-cam" },
                            style: if src.chroma || src.ai_bg == "Remove" { "background:transparent".to_string() } else if src.ai_bg == "Blur" { String::new() } else { format!("background:{}", src.chroma_color) },
                            if src.ai_bg == "Blur" { div { class: "room" } }
                            div { class: "head" } div { class: "body" }
                            span { class: "camlabel", if src.ai_bg == "Remove" { "AI background removed" } else if src.ai_bg == "Blur" { "AI background blur" } else if src.chroma { "Chroma key on" } else { "Webcam" } }
                        }
                    },
                    Kind::LowerThird => rsx! { div { class: "fill v-lower", div { class: "accent", style: "background:{src.color}" } div { class: "txt", div { class: "t1", "{src.text}" } div { class: "t2", "{src.subtext}" } } } },
                    Kind::Text => rsx! { div { class: "fill v-text", style: "font-size:{src.font_size.max(8.0)}px; color:{src.color}; font-family:'{src.font}', 'Segoe UI', sans-serif", "{src.text}" } },
                    Kind::Browser => rsx! { BrowserView { src: src.clone(), gpu } },
                    Kind::Color => rsx! { div { class: "fill", style: "background:{src.color}" } },
                    Kind::Alert | Kind::ChatBox | Kind::EventList | Kind::Stats | Kind::Goal | Kind::Counter => rsx! { AtlasOverlay { kind: src.kind, opts: src.ov.clone(), reload: src.reload_gen, paused: paused || (preview && src.kind == Kind::Alert), live: gpu } },
                    Kind::Capture if src.live2d => rsx! { crate::components::live2d::Live2DView { key: "{src.id}-{src.l2d_model}", src: src.clone() } },
                    Kind::Capture | Kind::Display | Kind::Window => rsx! { crate::components::capture::CaptureView { src: src.clone() } },
                    Kind::Folder => rsx! {},
                }
    }
}

/// The AI background page for a camera that has it on (the window draws it like the stream's overlay browser).
fn aibg_page(src: &Source) -> Option<String> {
    if src.ai_bg == "Off" || !src.dev.starts_with("dshow:") { return None; }
    #[cfg(not(target_os = "android"))]
    { return crate::localserve::aibg_url(src); }
    #[allow(unreachable_code)]
    None
}

/// A widget: the real Atlas OBS overlay for it, loaded like an OBS browser source. Without an Atlas
/// link yet, a placeholder says how to connect. The overlay ignores the mouse so the widget can still
/// be selected, moved and resized on the canvas.
#[component]
pub fn AtlasOverlay(kind: Kind, opts: String, paused: bool, live: bool, #[props(default)] reload: u32) -> Element {
    let st = use_studio();
    let link = st.read().atlas.clone();
    // `live`: the window draws the scene itself (the widget's page here); otherwise the live preview picture shows it.
    let previews_on = st.read().live_previews;
    let Some(ov) = kind.atlas_overlay() else { return rsx! {} };
    // A still card (the live preview draws the widget when it is on; off, the editor costs almost no CPU). The stream has it live.
    if link.is_some() && !live {
        return rsx! { div { class: "fill ov-empty", div { class: "ov-card", b { "Atlas {kind.label()}" } span { if previews_on { "Shown in the live preview and your stream." } else { "Shown in your stream. (Live preview is off in Settings.)" } } } } };
    }
    match link {
        Some(_) if paused => rsx! { div { class: "fill ov-empty", div { class: "ov-card", b { "Atlas {kind.label()}" } span { if kind == Kind::Alert { "Alerts play in Program only, so their sound doesn't double up." } else { "Paused in the preview (Lite mode). It's live in Program." } } } } },
        Some(l) => {
            let url = l.url(ov, &opts);
            rsx! { for g in [reload] { iframe { key: "{g}", class: "fill atlas-ov", src: "{url}", title: "Atlas {kind.label()} overlay", tabindex: "-1" } } }
        }
        None => rsx! {
            div { class: "fill ov-empty",
                div { class: "ov-card",
                    b { "Atlas {kind.label()}" }
                    span { "Sign in with Atlas (Widgets page) to show your live overlay here." }
                }
            }
        },
    }
}

/// A Scene source: another scene drawn inside this box (up to 3 levels deep; a scene can't contain itself).
#[component]
fn NestedScene(scene: u32, depth: u32, w: f64, h: f64, gpu: bool) -> Element {
    let st = use_studio();
    let s = st.read();
    // The scene can be on the other canvas (a vertical scene holding a 16:9 one, as Aitum Vertical allows).
    let (list, vert) = if s.scenes.iter().any(|x| x.id == scene) { (&s.scenes, s.vertical) } else { (&s.vscenes, !s.vertical) };
    let Some(sc) = list.iter().find(|x| x.id == scene) else { return rsx! { div { class: "fill ov-empty", div { class: "ov-card", b { "Scene" } span { "Pick which scene to show in Properties." } } } } };
    let (name, bg) = (sc.name.clone(), sc.background.clone());
    let (cw, ch) = if vert { (1080.0, 1920.0) } else { (1920.0, 1080.0) };
    let list = Studio::draw_list_in(list, scene);
    drop(s);
    if depth > 3 { return rsx! { div { class: "fill ov-empty", div { class: "ov-card", b { "{name}" } } } } }
    rsx! {
        div { class: "fill nested", style: "background:{bg}",
            div { class: "nested-canvas", style: "width:{cw}px; height:{ch}px; transform:scale({w / cw}, {h / ch})",
                for (src, _) in list {
                    div { key: "{src.id}", class: "src locked", style: "left:{src.x}px; top:{src.y}px; width:{src.w}px; height:{src.h}px; transform:rotate({src.rot}deg); opacity:{src.opacity / 100.0}",
                        div { class: "inner", style: "border-radius:{src.radius}px;{flip_css(src.flip)}",
                            match src.kind {
                                Kind::Scene if src.scene_ref != scene => rsx! { NestedScene { scene: src.scene_ref, depth: depth + 1, w: src.w, h: src.h, gpu } },
                                _ if gpu => rsx! { SourceBody { src: src.clone(), gpu, paused: false, preview: false } },
                                Kind::Color => rsx! { div { class: "fill", style: "background:{src.color}" } },
                                Kind::Text => rsx! { div { class: "fill v-text", style: "font-size:{src.font_size.max(8.0)}px; color:{src.color}", "{src.text}" } },
                                _ => rsx! { div { class: "fill v-native", div { class: "native-card", Icon { name: crate::components::icons::kind_icon(src.kind) } b { "{src.name}" } } } },
                            }
                        }
                    }
                }
            }
        }
    }
}

/// A Browser source in the editor: the page itself when live previews are on (Settings), otherwise a card.
/// The stream always shows the page live.
#[component]
fn BrowserView(src: Source, gpu: bool) -> Element {
    let st = use_studio();
    // Like OBS: the page itself, on a see-through background. A new browser source (no address yet) is simply
    // blank, which is how you know it's working; while live, the stream's picture shows the page.
    let preview = st.read().live_previews && !gpu;
    let ok = crate::state::browser_url_ok(&src.url);
    let src = { let mut s = src; s.url = crate::state::browser_url(&s.url); s };   // any address (twitch.tv/…, C:\…)
    #[cfg(not(target_os = "android"))]
    let src = { let mut s = src; if s.url.trim().starts_with("file:///") { if let Some(u) = crate::localserve::file_url(&s.url) { s.url = u; } } s };
    if ok && !preview {
        let (pw, ph) = (src.page_w.max(50.0), src.page_h.max(50.0));
        return rsx! { div { class: "fill pagelive",
            // In a one-item list, so a new key (Refresh) makes a new page; a single keyed element would just stay.
            for g in [src.reload_gen] { iframe { key: "{g}", src: "{src.url}", title: "{src.name}", tabindex: "-1", style: "border:0; width:{pw}px; height:{ph}px; transform-origin:0 0; transform:scale({src.w / pw}, {src.h / ph}); pointer-events:none; background:transparent" } } } };
    }
    rsx! { div { class: "fill", style: "background:transparent", title: if ok { src.url.clone() } else { "Blank browser source: add a page address in Properties".to_string() } } }
}
