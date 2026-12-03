//! Connects the app to the streaming engine (engine.rs): Go Live / End Stream / REC start and stop it,
//! the program scene is turned into an engine layout (and updated live when you switch scenes or move
//! things), the mixer settings follow the audio channels, and the engine's real numbers go to the status
//! bar, Stats and the per-platform chips.
use dioxus::prelude::*;
use std::time::Duration;
use crate::engine::{self, Layer, LayerKind, Layout, Output, Plan, State};
use crate::state::{DestState, Kind, Live, Outputs, Platform, Studio, Telemetry};

/// Open windows (titles) for Window / Game Capture, most useful first.
#[cfg(target_os = "windows")]
pub fn windows() -> Vec<String> {
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowTextLengthW, GetWindowTextW, IsWindowVisible, IsIconic, GetWindowLongW, GWL_EXSTYLE, WS_EX_TOOLWINDOW};
    unsafe extern "system" fn each(h: HWND, l: LPARAM) -> BOOL {
        let out = &mut *(l as *mut Vec<String>);
        if IsWindowVisible(h) == 0 { return 1; }
        if (GetWindowLongW(h, GWL_EXSTYLE) as u32) & WS_EX_TOOLWINDOW != 0 { return 1; }
        let n = GetWindowTextLengthW(h);
        if n <= 0 { return 1; }
        let mut buf = vec![0u16; n as usize + 1];
        let got = GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as i32);
        if got > 0 {
            let t = String::from_utf16_lossy(&buf[..got as usize]);
            let minimized = IsIconic(h) != 0;
            if !t.trim().is_empty() && !["Program Manager", "Windows Input Experience", "Settings"].contains(&t.as_str()) && !t.starts_with("Xtreme Cast") {
                out.push(if minimized { format!("{t}") } else { t });
            }
        }
        1
    }
    let mut v: Vec<String> = vec![];
    unsafe { EnumWindows(Some(each), &mut v as *mut _ as LPARAM); }
    v.dedup();
    v
}
#[cfg(not(target_os = "windows"))]
pub fn windows() -> Vec<String> { vec![] }

/// Open windows with the program behind each: (title, "game.exe"). For Game Capture.
#[cfg(target_os = "windows")]
pub fn windows_with_exe() -> Vec<(String, String)> {
    use windows_sys::Win32::Foundation::{BOOL, CloseHandle, HWND, LPARAM};
    use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible, GetWindowLongW, GWL_EXSTYLE, WS_EX_TOOLWINDOW};
    unsafe extern "system" fn each(h: HWND, l: LPARAM) -> BOOL {
        let out = &mut *(l as *mut Vec<(String, String)>);
        if IsWindowVisible(h) == 0 || (GetWindowLongW(h, GWL_EXSTYLE) as u32) & WS_EX_TOOLWINDOW != 0 { return 1; }
        let n = GetWindowTextLengthW(h);
        if n <= 0 { return 1; }
        let mut buf = vec![0u16; n as usize + 1];
        let got = GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as i32);
        if got <= 0 { return 1; }
        let title = String::from_utf16_lossy(&buf[..got as usize]);
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, &mut pid);
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if p.is_null() { return 1; }
        let mut path = vec![0u16; 1024];
        let mut len = path.len() as u32;
        let ok = QueryFullProcessImageNameW(p, 0, path.as_mut_ptr(), &mut len) != 0;
        CloseHandle(p);
        if !ok { return 1; }
        let full = String::from_utf16_lossy(&path[..len as usize]);
        let exe = full.rsplit('\\').next().unwrap_or(&full).to_string();
        let skip = ["explorer.exe", "xtreme-cast.exe", "TextInputHost.exe", "ApplicationFrameHost.exe", "SystemSettings.exe", "msedgewebview2.exe"];
        if !title.trim().is_empty() && !skip.iter().any(|s| s.eq_ignore_ascii_case(&exe)) { out.push((title, exe)); }
        1
    }
    let mut v: Vec<(String, String)> = vec![];
    unsafe { EnumWindows(Some(each), &mut v as *mut _ as LPARAM); }
    v
}
#[cfg(not(target_os = "windows"))]
pub fn windows_with_exe() -> Vec<(String, String)> { vec![] }

/// A slide show as a local page (written only when it changes): file:///…/slides-<id>.html.
fn slides_page(id: u32, files: &[String], secs: f64) -> Option<String> {
    if files.is_empty() { return None; }
    let urls: Vec<String> = files.iter().map(|f| if f.contains("://") { f.clone() } else { format!("file:///{}", f.replace('\\', "/")) }).collect();
    let html = format!(r#"<!doctype html><meta charset="utf-8"><style>html,body{{margin:0;height:100%;background:transparent;overflow:hidden}}img{{position:absolute;inset:0;width:100%;height:100%;object-fit:contain}}</style><img id="i"><script>const u={};let n=0;const s=()=>{{document.getElementById("i").src=u[n%u.length];n++;}};s();setInterval(s,{});</script>"#,
        serde_json::to_string(&urls).unwrap_or_default(), (secs.max(0.5) * 1000.0) as u64);
    let dir = std::env::var_os("APPDATA").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir).join("Xtreme Cast").join("pages");
    let _ = std::fs::create_dir_all(&dir);
    let f = dir.join(format!("slides-{id}.html"));
    if std::fs::read_to_string(&f).ok().as_deref() != Some(html.as_str()) { let _ = std::fs::write(&f, &html); }
    Some(format!("file:///{}?v={}", f.to_string_lossy().replace('\\', "/"), html.len()))
}

/// A Lower Third as a little web page (drawn by the overlay browser like the editor shows it).
fn lower_third_page(src: &crate::state::Source) -> String {
    let esc = |t: &str| t.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let accent = if src.color.starts_with('#') && src.color.len() == 7 { src.color.clone() } else { "#a78bfa".into() };
    let html = format!(r#"<!doctype html><meta charset="utf-8"><style>
html,body{{margin:0;height:100%;background:transparent;overflow:hidden;font-family:'Segoe UI',sans-serif}}
.b{{position:absolute;inset:0;display:flex;align-items:center;gap:22px;padding:0 34px 0 0;border-radius:18px;background:linear-gradient(90deg,rgba(18,15,44,.92),rgba(30,24,70,.86));box-shadow:0 10px 34px rgba(0,0,0,.45)}}
.a{{width:12px;align-self:stretch;border-radius:18px 0 0 18px;background:{accent}}}
.t1{{color:#fff;font-weight:800;font-size:{}px;line-height:1.05}} .t2{{color:#f5c76b;font-weight:600;font-size:{}px;margin-top:6px}}
</style><div class="b"><div class="a"></div><div><div class="t1">{}</div><div class="t2">{}</div></div></div>"#,
        (src.h * 0.34).max(12.0) as u32, (src.h * 0.17).max(10.0) as u32, esc(&src.text), esc(&src.subtext));
    use base64::Engine;
    format!("data:text/html;base64,{}", base64::engine::general_purpose::STANDARD.encode(html))
}

/// The program scene as the engine sees it (horizontal canvas). Scene sources are flattened (their own
/// layers, moved and scaled into the box); web pages (widgets, browser sources, lower thirds) become
/// overlay pages.
pub fn layout(s: &Studio) -> Layout {
    let (scenes, program) = s.main_list();
    let list = Studio::draw_list_in(scenes, program);
    let bg = scenes.iter().find(|x| x.id == program).or(scenes.first()).map(|x| x.background.clone()).unwrap_or_else(|| "#000000".into());
    let mut layers = vec![];
    let mut skipped = vec![];
    add_layers(s, scenes, program, list, (0.0, 0.0, 1.0, 1.0), 0, &mut layers, &mut skipped);
    let keep = keep_alive(scenes, &layers);
    Layout { canvas: (1920.0, 1080.0), background: bg, layers, skipped, keep }
}

/// An overlay page's key: what it shows (address, size, CSS, rate…), not which source asked for it. So the same
/// overlay in several scenes, or on both canvases, is one page like one OBS source: switching scenes doesn't
/// reload it, and a slower PC runs one page instead of one per scene.
pub fn page_key(url: &str, css: &str, w: u32, h: u32, extra: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut hs = std::collections::hash_map::DefaultHasher::new();
    (url, css, w, h, extra).hash(&mut hs);
    format!("web:{:016x}", hs.finish())
}

/// A browser source as an overlay page, exactly as OBS would load it (same spec whether on screen or not, so
/// switching scenes never reloads a page that stays alive).
pub fn browser_spec(src: &crate::state::Source) -> Option<crate::overlay::PageSpec> {
    if !crate::state::browser_url_ok(&src.url) { return None; }
    let url = crate::state::browser_url(&src.url);
    let (w, h) = (src.page_w.round().max(16.0) as u32, src.page_h.round().max(16.0) as u32);
    Some(crate::overlay::PageSpec {
        key: page_key(&url, &src.css, w, h, &format!("{}:{}:{}:{}", src.page_fps, src.reload_gen, src.refresh_active, src.reload_gen > 0)), url, css: src.css.clone(),
        width: src.page_w.round().max(16.0) as u32, height: src.page_h.round().max(16.0) as u32,
        fps: src.page_fps, refresh_on_show: src.refresh_active, no_cache: src.reload_gen > 0,
    })
}

/// Browser sources in other scenes that keep running (not "Shutdown source when not visible"), like OBS.
fn keep_alive(scenes: &[crate::state::Scene], layers: &[Layer]) -> Vec<crate::overlay::PageSpec> {
    fn walk(v: &[crate::state::Source], out: &mut Vec<crate::overlay::PageSpec>) {
        for s in v { if s.kind == Kind::Browser && !s.shutdown_hidden { if let Some(p) = browser_spec(s) { if !out.contains(&p) { out.push(p); } } } walk(&s.children, out); }
    }
    let mut all = vec![];
    for sc in scenes { walk(&sc.layers, &mut all); }
    all.retain(|p| !layers.iter().any(|l| matches!(&l.kind, LayerKind::Web(w) if w.key == p.key)));
    all
}

/// The program scene on the vertical (9:16) canvas, for the vertical stream.
pub fn vertical_layout(s: &Studio) -> Layout {
    let mut layers = vec![];
    let mut skipped = vec![];
    let (vs, vp) = s.vertical_list();
    let bg;
    if !vs.is_empty() {
        // Your vertical scenes.
        bg = vs.iter().find(|x| x.id == vp).or(vs.first()).map(|x| x.background.clone()).unwrap_or_default();
        add_layers(s, vs, vp, Studio::draw_list_in(vs, vp), (0.0, 0.0, 1.0, 1.0), 0, &mut layers, &mut skipped);
    } else {
        // No vertical scenes yet: the normal on-air scene, fitted to 9:16.
        let (ms, mp) = s.main_list();
        bg = ms.iter().find(|x| x.id == mp).or(ms.first()).map(|x| x.background.clone()).unwrap_or_default();
        let list: Vec<_> = Studio::draw_list_in(ms, mp).into_iter().map(|(mut x, l)| { let r = x.alt.unwrap_or_else(|| crate::state::default_alt(x.kind, [x.x, x.y, x.w, x.h], true)); x.x = r[0]; x.y = r[1]; x.w = r[2]; x.h = r[3]; (x, l) }).collect();
        add_layers(s, ms, mp, list, (0.0, 0.0, 1.0, 1.0), 0, &mut layers, &mut skipped);
    }
    let keep = { let (vs, _) = s.vertical_list(); if vs.is_empty() { vec![] } else { keep_alive(vs, &layers) } };
    Layout { canvas: (1080.0, 1920.0), background: bg, layers, skipped, keep }
}

/// A scene from the normal list as the engine sees it (Studio Mode's preview scene).
pub fn scene_layout(s: &Studio, id: u32) -> Layout {
    let (scenes, _) = s.main_list();
    let mut layers = vec![];
    let mut skipped = vec![];
    add_layers(s, scenes, id, Studio::draw_list_in(scenes, id), (0.0, 0.0, 1.0, 1.0), 0, &mut layers, &mut skipped);
    Layout { canvas: (1920.0, 1080.0), background: "#000000".into(), layers, skipped, ..Default::default() }
}

/// The capture cards and webcams the collection uses, for the editor's window to keep open (cams.js setKeep):
/// [{name, w, h, fps}], each device once, by the name Windows gives it.
#[cfg(not(target_os = "android"))]
pub fn editor_cams_json(s: &Studio) -> String {
    let devs = crate::devfeed::devices();
    let mut out: Vec<serde_json::Value> = vec![];
    for c in collection_cams(s) {
        let name = crate::devfeed::physical(&c.dev, &devs).2;
        if out.iter().any(|x| x["name"] == name) { continue; }
        let (w, h) = c.size.unwrap_or((1920, 1080));
        let fps = c.fps.as_deref().and_then(|f| f.parse::<f64>().ok()).unwrap_or(60.0).round();
        out.push(serde_json::json!({ "name": name, "w": w, "h": h, "fps": fps }));
    }
    serde_json::Value::Array(out).to_string()
}

/// The vertical stream's plan: YouTube's second (vertical) stream key. Twitch's vertical needs its Enhanced
/// Broadcasting protocol, which isn't supported yet. None = no vertical stream wanted.
pub fn vertical_plan(s: &Studio) -> Option<Plan> {
    let outputs: Vec<Output> = s.dests.iter()
        .filter(|d| d.enabled && d.vertical && d.platform == Platform::YouTube && !d.vkey.trim().is_empty())
        .map(|d| Output { platform: Some(d.platform), url: format!("{}/{}", d.server.trim().trim_end_matches('/'), d.vkey.trim()) })
        .collect();
    if outputs.is_empty() { return None; }
    let h = s.obs.out_h.max(360);
    Some(Plan { width: h, height: (h as f64 * 16.0 / 9.0).round() as u32, fps: fps_of(&s.obs.fps), encoder: s.obs.encoder.clone(), bitrate: s.obs.bitrate, audio_bitrate: s.obs.audio_bitrate,
        keyint_secs: if s.obs.keyint == 0 { 2 } else { s.obs.keyint }, opts: enc_opts(s), relay_only: false, outputs, record: None })
}

/// A capture source's device, the way OBS opens it: its name, and OBS's own resolution / frame rate if it had them.
pub(crate) fn cam_spec(src: &crate::state::Source) -> Option<crate::engine::CamSpec> {
    let dev = src.dev.strip_prefix("dshow:").filter(|n| !n.trim().is_empty())?;
    let size = src.cap_size.split_once('x').and_then(|(w, h)| Some((w.trim().parse::<u32>().ok()?, h.trim().parse::<u32>().ok()?))).filter(|s| s.0 >= 16 && s.1 >= 16);
    let fps = Some(src.cap_fps.trim().to_string()).filter(|f| f.parse::<f64>().map(|v| v > 0.0).unwrap_or(false));
    Some(crate::engine::CamSpec { dev: dev.to_string(), size, fps })
}

/// Capture cards' own viewer apps: OBS setups often game-capture these instead of adding the card.
const CARD_APPS: [&str; 6] = ["4kcaptureutility.exe", "egc4kcaptureutility.exe", "gamecapture.exe", "elgato game capture hd.exe", "streamengine.exe", "recentral.exe"];

/// For a game capture of a capture card's app that isn't running: the capture card that's plugged in, opened
/// directly. None otherwise (the app is running, it isn't a capture app, or no card is plugged in).
pub(crate) fn card_app_stand_in(src: &crate::state::Source) -> Option<crate::engine::CamSpec> {
    if src.kind != Kind::Game { return None; }
    let exe = src.dev.strip_prefix("exe:")?.to_lowercase();
    if !CARD_APPS.contains(&exe.as_str()) { return None; }
    #[cfg(not(target_os = "android"))]
    {
        if crate::devfeed::running(&exe) != Some(false) { return None; }
        let card = crate::engine::best_capture_card(&crate::devfeed::devices(), &exe);
        if card.is_none() { crate::devfeed::hurry(); }
        return card.map(|dev| crate::engine::CamSpec { dev, size: None, fps: None });
    }
    #[allow(unreachable_code)]
    None
}

/// Every capture device the scene collection uses (both canvases, every scene): kept open like OBS does, so
/// switching scenes is instant and both canvases can show the same card.
pub(crate) fn collection_cams(s: &Studio) -> Vec<crate::engine::CamSpec> {
    fn walk(v: &[crate::state::Source], out: &mut Vec<crate::engine::CamSpec>) {
        for src in v {
            let c = match src.kind {
                Kind::Capture | Kind::Webcam if !src.live2d && src.ai_bg == "Off" => cam_spec(src),
                Kind::Game => card_app_stand_in(src),
                _ => None,
            };
            if let Some(c) = c { if !out.contains(&c) { out.push(c); } }
            walk(&src.children, out);
        }
    }
    let mut out = vec![];
    for sc in s.scenes.iter().chain(s.vscenes.iter()) { walk(&sc.layers, &mut out); }
    out
}

/// Adds sources (bottom first) as engine layers; `t` = (x offset, y offset, x scale, y scale) for nested scenes.
fn add_layers(s: &Studio, scenes: &[crate::state::Scene], program: u32, list: Vec<(crate::state::Source, bool)>, t: (f64, f64, f64, f64), depth: u32, layers: &mut Vec<Layer>, skipped: &mut Vec<String>) {
    let file_ok = |p: &str| p.contains("://") || std::path::Path::new(p).is_file();
    for (src, _) in list {
        let (x, y, w, h) = (t.0 + src.x * t.2, t.1 + src.y * t.3, src.w * t.2, src.h * t.3);
        if src.kind == Kind::Scene {
            // Another scene inside this one: its layers, scaled into this box (up to 3 levels). It can be on the other
            // canvas: Aitum Vertical scenes often hold a 16:9 scene (scaled or cropped to fit the phone picture).
            let (vl, ml) = (s.vertical_list().0, s.main_list().0);
            let has = |l: &[crate::state::Scene]| l.iter().any(|sc| sc.id == src.scene_ref);
            let found: Option<&[crate::state::Scene]> = if has(scenes) { Some(scenes) } else if has(vl) { Some(vl) } else if has(ml) { Some(ml) } else { None };
            match found {
                Some(list) if depth < 3 && src.scene_ref != program => {
                    // A scene from the vertical list is laid out on 1080×1920.
                    let is_vertical = std::ptr::eq(list.as_ptr(), vl.as_ptr()) && !list.is_empty();
                    let (cw, ch) = if is_vertical { (1080.0, 1920.0) } else { (1920.0, 1080.0) };
                    add_layers(s, list, program, Studio::draw_list_in(list, src.scene_ref), (x, y, w / cw, h / ch), depth + 1, layers, skipped);
                }
                None if src.visible => skipped.push(format!("{} (the scene it shows is gone)", src.name)),
                _ => {}
            }
            continue;
        }
        // Refresh (a widget's reload count) makes it a new page; never refreshed, the key is as it always was.
        let reload = if src.reload_gen > 0 { format!("r{}", src.reload_gen) } else { String::new() };
        let page = |url: String, css: String, pw: f64, ph: f64| { let (w, h) = (pw.round().max(16.0) as u32, ph.round().max(16.0) as u32); LayerKind::Web(crate::overlay::PageSpec { key: page_key(&url, &css, w, h, &reload), url, css, width: w, height: h, ..Default::default() }) };
        let kind = match src.kind {
            Kind::Display => Some(LayerKind::Display(src.dev.parse().unwrap_or(0))),
            // A game capture of a capture card's own app (Elgato's 4K Capture Utility…) that isn't running: the capture
            // card itself instead, as a media device (the app only shows the card).
            Kind::Game => match card_app_stand_in(&src) {
                Some(c) => Some(LayerKind::Camera(c)),
                None => Some(LayerKind::Game(src.dev.strip_prefix("exe:").map(String::from).filter(|e| !e.is_empty()))),
            },
            Kind::Window => if src.dev_label.trim().is_empty() { skipped.push(format!("{} (no window picked)", src.name)); None } else { Some(LayerKind::Window(src.dev_label.clone())) },
            Kind::Capture | Kind::Webcam if src.live2d => {
                #[cfg(not(target_os = "android"))]
                let url = if src.l2d_model.is_empty() { None } else { crate::localserve::avatar_url(&src.l2d_model, 30, true, if src.dev.starts_with("dshow:") { &src.dev_label } else { "" }) };
                #[cfg(target_os = "android")]
                let url: Option<String> = None;
                match url { Some(u) => Some(page(u, String::new(), src.w, src.h)), None => { skipped.push(format!("{} (no Live2D model picked)", src.name)); None } }
            }
            // AI background on: the camera goes through the AI cutout page (overlay browser) instead.
            Kind::Capture | Kind::Webcam if src.ai_bg != "Off" && src.dev.starts_with("dshow:") => {
                #[cfg(not(target_os = "android"))]
                let url = crate::localserve::aibg_url(&src);
                #[cfg(target_os = "android")]
                let url: Option<String> = None;
                url.map(|u| page(u, String::new(), src.w, src.h))
            }
            Kind::Capture | Kind::Webcam => match cam_spec(&src) {
                Some(c) => Some(LayerKind::Camera(c)),
                None => { skipped.push(format!("{} (no camera picked)", src.name)); None }
            },
            #[cfg(not(target_os = "android"))]
            Kind::Spout | Kind::Ndi => if src.dev.trim().is_empty() { skipped.push(format!("{} (no sender picked)", src.name)); None } else {
                let fk = if src.kind == Kind::Spout { crate::feeds::FeedKind::Spout(src.dev.clone()) } else { crate::feeds::FeedKind::Ndi(src.dev.clone()) };
                Some(LayerKind::Feed(crate::feeds::FeedSpec { key: format!("feed:{}:{}", src.id, src.dev), kind: fk }))
            },
            #[cfg(target_os = "android")]
            Kind::Spout | Kind::Ndi => { skipped.push(format!("{} (PC only)", src.name)); None }
            Kind::Color => Some(LayerKind::Color(src.color.clone())),
            Kind::Text => Some(LayerKind::Text { text: src.text.clone(), font: src.font.clone(), size: src.font_size, color: src.color.clone() }),
            Kind::Image => if file_ok(&src.file) { Some(LayerKind::Image(src.file.clone())) } else { skipped.push(format!("{} (file not found)", src.name)); None },
            Kind::Media => if file_ok(&src.file) { Some(LayerKind::Media(src.file.clone(), src.looping)) } else { skipped.push(format!("{} (file not found)", src.name)); None },
            Kind::Slideshow => {
                // Drawn by the overlay browser as a tiny page: one picture at a time, a new frame only on change.
                // (A slide show straight into FFmpeg makes one frame every few seconds, which stalls the blend.)
                let files: Vec<String> = src.files.iter().filter(|f| file_ok(f)).cloned().collect();
                match slides_page(src.id, &files, src.interval) {
                    Some(url) => Some(page(url, String::new(), src.w, src.h)),
                    None => { skipped.push(format!("{} (no images)", src.name)); None }
                }
            }
            // No address yet: a blank (see-through) browser source, nothing to draw and nothing to warn about.
            Kind::Browser => browser_spec(&src).map(LayerKind::Web),
            Kind::LowerThird => Some(page(lower_third_page(&src), String::new(), src.w, src.h)),
            Kind::Alert | Kind::ChatBox | Kind::EventList | Kind::Stats | Kind::Goal | Kind::Counter => match (&s.atlas, src.kind.atlas_overlay()) {
                (Some(link), Some(ov)) => Some(page(link.url(ov, &src.ov), String::new(), src.w, src.h)),
                _ => { skipped.push(format!("{} (sign in with Atlas)", src.name)); None }
            },
            Kind::Folder | Kind::Scene => None,
        };
        if let Some(kind) = kind {
            let chroma = if src.chroma && matches!(src.kind, Kind::Capture | Kind::Webcam | Kind::Window | Kind::Display | Kind::Game | Kind::Media | Kind::Image) { Some((src.chroma_color.clone(), src.chroma_similarity)) } else { None };
            layers.push(Layer { kind, x, y, w, h, rot: src.rot, opacity: src.opacity, chroma, crop: src.crop, flip: src.flip });
        }
    }
}

pub(crate) fn fps_of(s: &str) -> u32 { s.split_whitespace().next().and_then(|v| v.parse::<f64>().ok()).map(|v| v.round() as u32).unwrap_or(30).clamp(10, 60) }

/// What to send where. Err = a message for the person (missing key, nothing picked…).
pub fn plan(s: &Studio, live: bool, atlas_keys: &std::collections::HashMap<Platform, (String, String)>) -> Result<Plan, String> {
    let mut outputs = vec![];
    let eb = live && wants_eb(s);
    if live {
        for d in s.dests.iter().filter(|d| d.enabled && !(eb && d.platform == Platform::Twitch)) {
            // A key typed in Go Live wins; otherwise Twitch / Kick use the one Atlas read for this stream.
            let (server, key) = if !d.key.trim().is_empty() { (d.server.trim().to_string(), d.key.trim().to_string()) }
                else if let Some((s, k)) = atlas_keys.get(&d.platform) { (s.clone(), k.clone()) }
                else { return Err(format!("Add your {} stream key in the Go Live panel.", d.platform.label())); };
            let (server, key) = (server.trim_end_matches('/').to_string(), key);
            if !(server.starts_with("rtmp://") || server.starts_with("rtmps://")) { return Err(format!("The {} server should start with rtmp:// or rtmps://.", d.platform.label())); }
            outputs.push(Output { platform: Some(d.platform), url: format!("{server}/{key}") });
        }
        if outputs.is_empty() && !eb { return Err("Turn on at least one platform in the Go Live panel.".into()); }
    }
    // The recording isn't part of this plan: it's its own encoder on top of the pipeline (rec_plan, rec_path),
    // so it can start and stop without touching the stream. Not live: the pipeline only makes the pictures.
    Ok(Plan { relay_only: eb || !live, outputs, ..rec_plan(s) })
}

/// The encoder settings for the recording (and the stream's size, rate and encoder settings).
pub fn rec_plan(s: &Studio) -> Plan {
    Plan {
        width: s.obs.out_w.max(320), height: s.obs.out_h.max(180), fps: fps_of(&s.obs.fps),
        encoder: s.obs.encoder.clone(), bitrate: s.obs.bitrate, audio_bitrate: s.obs.audio_bitrate, keyint_secs: if s.obs.keyint == 0 { 2 } else { s.obs.keyint },
        opts: enc_opts(s), relay_only: false, outputs: vec![], record: None,
    }
}

/// A new recording's file: Settings → Output's folder (or Videos), "Xtreme Cast <time>.<format>".
pub fn rec_path(s: &Studio) -> std::path::PathBuf {
    let dir = if s.obs.rec_path.trim().is_empty() { std::env::var_os("USERPROFILE").map(|p| std::path::PathBuf::from(p).join("Videos")).unwrap_or_else(std::env::temp_dir) } else { std::path::PathBuf::from(s.obs.rec_path.trim()) };
    let _ = std::fs::create_dir_all(&dir);
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    dir.join(format!("Xtreme Cast {stamp}.{}", crate::engine::rec_muxer(&s.obs.rec_format).1))
}

/// Twitch is on with "Vertical too": it goes out as Enhanced Broadcasting (both canvases, one connection).
pub fn wants_eb(s: &Studio) -> bool { cfg!(target_os = "windows") && s.dests.iter().any(|d| d.enabled && d.vertical && d.platform == Platform::Twitch) }

/// The vertical pipeline for Twitch Enhanced Broadcasting when nothing else needs it: pictures only.
fn vertical_pictures_plan(s: &Studio) -> Plan {
    let h = s.obs.out_h.max(360);
    Plan { width: h, height: (h as f64 * 16.0 / 9.0).round() as u32, fps: fps_of(&s.obs.fps), encoder: s.obs.encoder.clone(), bitrate: s.obs.bitrate, audio_bitrate: s.obs.audio_bitrate,
        keyint_secs: 2, opts: enc_opts(s), relay_only: true, outputs: vec![], record: None }
}

/// Twitch Enhanced Broadcasting is the only thing going out (no other platform, no recording).
fn eb_only(s: &Studio) -> bool { wants_eb(s) && !s.recording && !s.dests.iter().any(|d| d.enabled && d.platform != Platform::Twitch) }

/// Stops everything: Twitch Enhanced Broadcasting first (it reads the pipelines' pictures), then the pipelines.
fn stop_all() { engine::finish_delayed(); crate::eb::stop(); engine::stop(); }

/// Settings → Output as encoder options. Simple mode uses the usual live settings (only bitrate, keyframes
/// and the encoder are yours); Advanced uses everything you set.
fn enc_opts(s: &Studio) -> crate::engine::EncOpts {
    let o = &s.obs;
    let mut e = crate::engine::EncOpts { rate_control: o.rate_control.clone(), rec_format: o.rec_format.clone(), rec_quality: o.rec_quality.clone(), front_camera: o.front_camera, ..Default::default() };
    if o.output_mode == "Advanced" {
        e.preset = o.preset.clone(); e.profile = o.profile.clone(); e.bframes = Some(o.bframes); e.tuning = o.tuning.clone();
        e.lookahead = o.lookahead; e.psycho = o.psycho;
    }
    e
}

fn mix_params(s: &Studio) -> std::collections::HashMap<u32, crate::audio::MixParams> {
    s.channels.iter().map(|c| (c.id, crate::audio::MixParams { volume_db: c.volume_db, muted: c.muted, duck_under: c.duck_under, duck_db: c.duck_db,
        filters: c.filters.iter().map(|f| (f.name.clone(), f.enabled, f.amount)).collect(), censor: matches!(c.source, crate::audio::AudioSrc::Input(_)) })).collect()
}

/// Runs the engine for the app: starts/stops it with Go Live and REC, keeps the scene and mixer in step,
/// and reports real numbers.
pub fn use_engine(mut st: Signal<Studio>, mut tel: Signal<Telemetry>, mut outs: Signal<Outputs>, acc: Signal<crate::account::Account>) {
    use_future(move || async move {
        // What the engine is doing for us: (live, recording).
        let mut want_now = (false, false);
        let mut live_since: Option<std::time::Instant> = None;
        let mut rec_since: Option<std::time::Instant> = None;
        // The engine's latest note (a camera that couldn't be opened, a window that closed), shown when it changes.
        let mut last_note = String::new();
        // Scene switches, Go Live, REC and canvas changes are acted on within a tenth of a second; edits (moving
        // things) and the numbers every half second while live, every second otherwise.
        let mut last_round = std::time::Instant::now() - Duration::from_secs(5);
        let mut last_key = String::new();
        let mut kept: Option<Vec<crate::engine::CamSpec>> = None;
        // The editor's window has let go of the capture cards (for the stream / recording).
        #[cfg(not(target_os = "android"))]
        let mut cams_released = false;
        loop {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let busy = engine::is_running() || st.peek().live != Live::Off || st.peek().recording;
            let key = { let s = st.peek(); format!("{} {} {} {} {} {} {:?} {} {} {:?} {}", s.program, s.vprogram, s.preview, s.vertical, s.dual, s.studio_mode, s.page, s.hidden, s.live_previews, s.live, s.recording) };
            if key == last_key && last_round.elapsed() < Duration::from_millis(if busy { 500 } else { 1000 }) { continue; }
            last_key = key;
            last_round = std::time::Instant::now();
            // Capture cards and webcams: while nothing is live the editor's window has them (it draws them itself).
            // Going live or recording, it lets go of them first (only one program can have a capture card), then the
            // stream's readers open every device the collection uses (like OBS, so switching scenes is instant); after,
            // they close and the window takes them back.
            #[cfg(not(target_os = "android"))]
            {
                if busy && !cams_released {
                    let ev = dioxus::document::eval("return await (window.__xc ? window.__xc.release() : 1);");
                    let _ = tokio::time::timeout(Duration::from_millis(3000), std::future::IntoFuture::into_future(ev)).await;
                    cams_released = true;
                }
                let s = st.peek();
                let want = if busy { collection_cams(&s) } else { vec![] };
                drop(s);
                if kept.as_ref() != Some(&want) {
                    let w2 = want.clone();
                    let _ = tokio::task::spawn_blocking(move || if w2.is_empty() { crate::devfeed::release(4) } else { let _ = crate::devfeed::sync_for(4, &w2, 0); }).await;
                    kept = Some(want);
                }
                if !busy && cams_released { let _ = dioxus::document::eval("window.__xc && window.__xc.resume(); return 1;"); cams_released = false; }
            }
            let (live, rec) = { let s = st.peek(); (s.live, s.recording) };
            let mut want = (matches!(live, Live::Starting | Live::On), rec);
            // The phone can't record yet: say so instead of showing REC with nothing being saved.
            if want.1 && cfg!(target_os = "android") {
                let mut s = st.write(); s.recording = false; s.stream_error = Some("Recording isn't available in the phone app yet (streaming works).".into());
                want.1 = false;
            }
            // Start, stop or restart when Go Live / End Stream / REC changed. The main pipeline (pictures and sound,
            // plus the stream's encoder while live) restarts only when going live, ending the stream, or when nothing
            // needs it any more. The recording is its own encoder on top of it, so REC never interrupts the stream,
            // and going live or ending the stream keeps the same recording going.
            if want != want_now {
                let restart = want.0 != want_now.0 || (want.0 || want.1) != (want_now.0 || want_now.1);
                if restart {
                    if engine::is_running() || crate::eb::is_running() { let _ = tokio::task::spawn_blocking(stop_all).await; }
                    if live == Live::Stopping { st.write().live = Live::Off; }
                    if !(want.0 || want.1) && engine::is_recording() { let _ = tokio::task::spawn_blocking(engine::record_stop).await; }
                    if (want.0 || want.1) && cfg!(target_os = "windows") && engine::ffmpeg().is_none() {
                        st.write().stream_error = Some("Getting the streaming engine (one-time download, about 80 MB)…".into());
                        let pct = std::sync::Arc::new(std::sync::atomic::AtomicU8::new(0));
                        let p2 = pct.clone();
                        let job = tokio::task::spawn_blocking(move || engine::download_engine(|p| p2.store(p, std::sync::atomic::Ordering::Relaxed)));
                        tokio::pin!(job);
                        let res = loop {
                            tokio::select! {
                                r = &mut job => break r.unwrap_or_else(|_| Err("The download stopped unexpectedly.".into())),
                                _ = tokio::time::sleep(Duration::from_millis(500)) => {
                                    let p = pct.load(std::sync::atomic::Ordering::Relaxed);
                                    st.write().stream_error = Some(format!("Getting the streaming engine (one-time download)… {p}%"));
                                }
                            }
                        };
                        match res {
                            Ok(_) => { st.write().stream_error = None; }
                            Err(e) => { let mut s = st.write(); s.stream_error = Some(e); s.live = Live::Off; s.recording = false; want_now = (false, false); continue; }
                        }
                    }
                    if want.0 || want.1 {
                        // Twitch / Kick with no key typed in: ask Atlas for this person's own keys (memory only).
                        // Going live failing never stops a recording: the next round starts the pipeline for it alone.
                        let mut atlas_keys = std::collections::HashMap::new();
                        if want.0 {
                            let need: Vec<Platform> = st.peek().dests.iter().filter(|d| d.enabled && d.platform.via_atlas() && d.key.trim().is_empty()).map(|d| d.platform).collect();
                            let mut failed = None;
                            for p in need {
                                let a = acc.peek().clone();
                                let r = tokio::task::spawn_blocking(move || crate::account::stream_key(&a, p.key())).await.unwrap_or_else(|_| Err("Couldn't get the stream key.".into()));
                                match r { Ok(v) => { atlas_keys.insert(p, v); } Err(e) => { failed = Some(format!("{}: {e}", p.label())); break; } }
                            }
                            if let Some(e) = failed { let mut s = st.write(); s.stream_error = Some(e); s.live = Live::Off; want_now = (false, false); continue; }
                        }
                        let p = plan(&st.peek(), want.0, &atlas_keys);
                        let l = layout(&st.peek());
                        match p {
                            Err(e) => { let mut s = st.write(); s.stream_error = Some(e); s.live = Live::Off; want_now = (false, false); continue; }
                            Ok(p) => {
                                crate::audio::engine().set_mix(mix_params(&st.peek()));
                                let skipped = l.skipped.clone();
                                match tokio::task::spawn_blocking(move || engine::start(p, l)).await.unwrap_or_else(|_| Err("The engine stopped unexpectedly.".into())) {
                                    Err(e) => {
                                        let mut s = st.write(); s.stream_error = Some(e); s.live = Live::Off;
                                        // Nothing else to try for a recording on its own.
                                        if !want.0 { s.recording = false; drop(s); if engine::is_recording() { let _ = tokio::task::spawn_blocking(engine::record_stop).await; } }
                                        want_now = (false, false);
                                        continue;
                                    }
                                    Ok(()) => {
                                        if want.0 {
                                            let eb = wants_eb(&st.peek());
                                            let vplan = vertical_plan(&st.peek()).or_else(|| if eb { Some(vertical_pictures_plan(&st.peek())) } else { None });
                                            if let Some(vp) = vplan {
                                                let vl = vertical_layout(&st.peek());
                                                if let Err(e) = tokio::task::spawn_blocking(move || engine::start_at(1, vp, vl)).await.unwrap_or_else(|_| Err("stopped".into())) {
                                                    st.write().stream_error = Some(format!("The vertical stream didn't start: {e}"));
                                                }
                                            }
                                        }
                                        // Twitch Enhanced Broadcasting: ask Twitch what to send, then start its encoder.
                                        if want.0 && wants_eb(&st.peek()) {
                                            let key = st.peek().dests.iter().find(|d| d.platform == Platform::Twitch).map(|d| d.key.trim().to_string()).filter(|k| !k.is_empty())
                                                .or_else(|| atlas_keys.get(&Platform::Twitch).map(|(_, k)| k.clone()));
                                            let canv = (engine::raw_format(0), engine::raw_format(1));
                                            let res = match (key, canv) {
                                                (Some(key), (Some(a), Some(b))) => {
                                                    // Fewer tracks when the main pipeline is also encoding (graphics cards limit how many encodes run at once).
                                                    let max = if eb_only(&st.peek()) { None } else { Some(5) };
                                                    tokio::task::spawn_blocking(move || crate::eb::configure(&key, &[a, b], max).and_then(|cfg| crate::eb::start(cfg, [a, b]))).await.unwrap_or_else(|_| Err("stopped".into()))
                                                }
                                                (None, _) => Err("Add your Twitch stream key in Go Live, or sign in with Atlas.".into()),
                                                _ => Err("The vertical canvas didn't start.".into()),
                                            };
                                            if let Err(e) = res {
                                                if eb_only(&st.peek()) {
                                                    let _ = tokio::task::spawn_blocking(stop_all).await;
                                                    let mut s = st.write(); s.stream_error = Some(format!("Twitch Enhanced Broadcasting: {e}")); s.live = Live::Off;
                                                    want_now = (false, false);
                                                    continue;
                                                }
                                                st.write().stream_error = Some(format!("Twitch Enhanced Broadcasting didn't start: {e} (your other platforms are live)."));
                                            }
                                        }
                                        let mut msg = engine::status().note;
                                        last_note = msg.clone();
                                        if !skipped.is_empty() { if !msg.is_empty() { msg.push(' '); } msg.push_str(&format!("Left out of the stream: {}.", skipped.join(", "))); }
                                        if !msg.is_empty() { st.write().stream_error = Some(msg); }
                                    }
                                }
                            }
                        }
                    }
                }
                // The recording: its own encoder on the running pipeline. A new file only if the picture size changed
                // (Settings → Output changed between recording on its own and going live).
                if want.1 && engine::is_recording() && engine::recording_format() != engine::raw_format(0) { let _ = tokio::task::spawn_blocking(engine::record_stop).await; }
                if want.1 && !engine::is_recording() {
                    let (p, path) = { let s = st.peek(); (rec_plan(&s), rec_path(&s)) };
                    if let Err(e) = tokio::task::spawn_blocking(move || engine::record_start(&p, &path)).await.unwrap_or_else(|_| Err("stopped".into())) {
                        { let mut s = st.write(); s.stream_error = Some(format!("Recording didn't start: {e}")); s.recording = false; }
                        // The pipeline was running only for the recording: stop it too.
                        if !want.0 { let _ = tokio::task::spawn_blocking(stop_all).await; }
                        want_now = (want.0, false);
                        rec_since = None;
                        continue;
                    }
                }
                if !want.1 && engine::is_recording() { let _ = tokio::task::spawn_blocking(engine::record_stop).await; }
                want_now = want;
                if want.1 { rec_since.get_or_insert_with(std::time::Instant::now); } else { rec_since = None; }
            }
            // The recording stopped by itself (disk full, folder gone): say why, and REC goes off.
            if let Some(e) = engine::take_record_error() { let mut s = st.write(); s.stream_error = Some(e); s.recording = false; }
            if live == Live::Stopping && !engine::is_running() { st.write().live = Live::Off; }
            // While running: keep scene and mixer in step, and read the real numbers.
            if engine::is_running() {
                let note = engine::status().note;
                if !note.is_empty() && note != last_note { st.write().stream_error = Some(note.clone()); }
                last_note = note;
                // Off the window's thread: a new scene can start overlay pages (seconds), which would freeze the window.
                { let l = layout(&st.peek()); let _ = tokio::task::spawn_blocking(move || engine::set_layout(l)).await; }
                if engine::is_running_at(1) { let l = vertical_layout(&st.peek()); let _ = tokio::task::spawn_blocking(move || engine::set_layout_at(1, l)).await; }
                if let State::Failed(why) = engine::status_at(1).state { st.write().stream_error = Some(format!("The vertical stream stopped: {why}")); engine::stop_at(1); }
                crate::audio::engine().set_mix(mix_params(&st.peek()));
            }
            // The editor's picture: drawn by the window itself while nothing is live or recording (stage.rs, cams.js), so
            // nothing runs for it here except small feeds for screens, windows, games and Spout / NDI senders on the
            // canvases on screen (editfeed.rs). While live or recording, the stream's own compositor feeds the preview.
            #[cfg(not(target_os = "android"))]
            {
                let s = st.peek();
                let editing = s.live_previews && s.page == crate::state::Page::Editor && !s.hidden && !busy;
                let mut want: Vec<crate::engine::Layer> = vec![];
                if editing {
                    if !s.vertical || (s.dual && !s.studio_mode) { want.extend(layout(&s).layers); }
                    if !s.studio_mode && (s.vertical || s.dual) { want.extend(vertical_layout(&s).layers); }
                    if s.studio_mode && s.preview != s.program { want.extend(scene_layout(&s, s.preview).layers); }
                }
                drop(s);
                let _ = tokio::task::spawn_blocking(move || crate::editfeed::sync(want)).await;
                if !engine::is_running() && engine::preview_on_at(0) { let _ = tokio::task::spawn_blocking(engine::preview_stop).await; }
                if !engine::is_running_at(1) && engine::preview_on_at(1) { let _ = tokio::task::spawn_blocking(|| engine::preview_stop_at(1)).await; }
            }
            // (The phone has no preview compositor.)
            #[cfg(target_os = "android")]
            {
                let s = st.peek();
                // (The preview shows the normal scenes: not needed while only the vertical canvas is on screen.)
                let want = s.live_previews && s.page == crate::state::Page::Editor && !s.hidden && !engine::is_running() && (!s.vertical || (s.dual && !s.studio_mode));
                let l = if want { Some(layout(&s)) } else { None };
                // The vertical canvas's own preview: while it's on screen (side by side, or being edited), unless the
                // vertical stream is live (then that stream's picture feeds it).
                let want_v = s.live_previews && s.page == crate::state::Page::Editor && !s.hidden && !engine::is_running_at(1) && !s.studio_mode && (s.vertical || s.dual);
                let lv = if want_v { Some(vertical_layout(&s)) } else { None };
                drop(s);
                match l { Some(l) => { let _ = tokio::task::spawn_blocking(move || engine::preview_show(l)).await; } None => if !engine::is_running() && engine::preview_on_at(0) { let _ = tokio::task::spawn_blocking(engine::preview_stop).await; } }
                match lv { Some(l) => { let _ = tokio::task::spawn_blocking(move || engine::preview_show_at(1, l)).await; } None => if !engine::is_running_at(1) && engine::preview_on_at(1) { let _ = tokio::task::spawn_blocking(|| engine::preview_stop_at(1)).await; } }
            }
            let mut es = engine::status();
            // Twitch Enhanced Broadcasting's own status joins the picture.
            let ebs = crate::eb::status();
            if crate::eb::is_running() || matches!(ebs.state, State::Failed(_)) {
                let d = match &ebs.state { State::Live => DestState::Live, State::Failed(_) => DestState::Error, _ => DestState::Connecting };
                let why = match &ebs.state { State::Failed(w) => w.clone(), _ => String::new() };
                es.dests.retain(|x| x.0 != Platform::Twitch);
                es.dests.push((Platform::Twitch, d, why));
                if eb_only(&st.peek()) && st.peek().live != Live::Off {
                    // Twitch is the only platform: its stream is the stream.
                    es.state = match &ebs.state { State::Failed(w) => State::Failed(w.clone()), State::Live => State::Live, s => if es.state == State::Live { State::Starting } else { s.clone() } };
                    es.kbps = ebs.kbps; es.fps = ebs.fps; es.dropped = ebs.dropped;
                } else { es.kbps += ebs.kbps; }
            }
            // Every platform failed (wrong keys, no connection): that's a failed stream, even before the encoder gives up.
            if engine::is_running() && st.peek().live != Live::Off && !es.dests.is_empty() && es.dests.iter().all(|d| d.1 == DestState::Error) && !matches!(es.state, State::Failed(_)) {
                es.state = State::Failed(format!("Couldn't go live. {}.", es.dests.iter().map(|d| format!("{}: {}", d.0.label(), d.2)).collect::<Vec<_>>().join("; ")));
            }
            match &es.state {
                State::Live if st.peek().live == Live::Starting => { st.write().live = Live::On; live_since = Some(std::time::Instant::now()); }
                State::Failed(why) => {
                    // The stream failed. A recording carries on: the next round restarts the pipeline for it alone.
                    let why = why.clone();
                    let mut s = st.write();
                    if s.live != Live::Off { s.stream_error = Some(if s.recording { format!("{why} (Still recording.)") } else { why }); s.live = Live::Off; }
                    drop(s);
                    want_now = (false, false);
                    let _ = tokio::task::spawn_blocking(stop_all).await;
                }
                _ => {}
            }
            if st.peek().live == Live::Off { live_since = None; }
            let next = Outputs(if st.peek().live == Live::Off { vec![] } else { es.dests.iter().map(|(p, d, _)| (*p, *d, if *d == DestState::Live { es.kbps.round() } else { 0.0 })).collect() });
            if *outs.peek() != next { outs.set(next); }
            let on = engine::is_running();
            let t = tel.peek().clone();
            let live_secs = live_since.map(|t| t.elapsed().as_secs()).unwrap_or(0);
            let rec_secs = rec_since.map(|t| t.elapsed().as_secs()).unwrap_or(0);
            let next = Telemetry { fps: if on { es.fps } else { t.fps }, kbps: if on && st.peek().live != Live::Off { es.kbps } else { 0.0 }, dropped: es.dropped as u32, frames: es.frames,
                live_secs, rec_secs, rec_mb: if rec_secs > 0 { rec_secs as f64 * (st.peek().obs.bitrate as f64 / 8000.0) } else { 0.0 }, ..t };
            if *tel.peek() != next { tel.set(next); }
        }
    });
}

/// Per-platform problem to show in Go Live (e.g. "Twitch: couldn't connect").
pub fn dest_problems() -> Vec<(Platform, String)> {
    engine::status().dests.into_iter().filter(|d| d.1 == DestState::Error).map(|d| (d.0, d.2)).collect()
}
