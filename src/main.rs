//! Xtreme Cast: OBS + Streamlabs in one, in the Atlas look (liquid glass on indigo, violet and gold).
//! Desktop (Windows) and Android from one Rust codebase. UI: Dioxus components in src/components;
//! state: src/state.rs; simulated telemetry and feed: src/telemetry.rs; look: assets/styles.css.
// Release builds on Windows are GUI programs: no command prompt window opens with the app.
#![cfg_attr(all(not(debug_assertions), target_os = "windows"), windows_subsystem = "windows")]
mod state;
mod telemetry;
mod update;
mod audio;
mod dsp;
mod censor;
mod hotkeys;
mod hw;
mod obs_import;
mod scene_import;
mod account;
mod engine;
mod rtmp;
#[cfg(target_os = "android")]
mod mobile_live;
#[cfg(not(target_os = "android"))]
mod eb;
#[cfg(target_os = "android")]
#[path = "stubs/eb.rs"]
mod eb;
#[cfg(not(target_os = "android"))]
mod overlay;
#[cfg(target_os = "android")]
#[path = "stubs/overlay.rs"]
mod overlay;
#[cfg(not(target_os = "android"))]
mod localserve;
#[cfg(not(target_os = "android"))]
mod editfeed;
#[cfg(not(target_os = "android"))]
mod feeds;
#[cfg(target_os = "android")]
#[path = "stubs/feeds.rs"]
mod feeds;
mod golive_engine;
mod devfeed;
mod control;
mod streamdeck;
#[cfg(test)]
mod tests;
mod components;

use dioxus::prelude::*;
use components::{chrome::{Rail, StatusBar, TopBar}, dock::{ControlsDock, ScenesDock, SourcesDock, TransitionsDock},
    mixer::{FxPopover, Mixer}, pages::{StatsPage, WidgetsPage}, settings::SettingsPage, side::SidePanel, stage::StageArea};
use state::{Page, Sel, Studio};

const CSS: &str = include_str!("../assets/styles.css");
/// Atlas fonts (same as the dashboard); falls back to system fonts offline.
const FONTS: &str = "https://fonts.googleapis.com/css2?family=Barlow+Condensed:ital,wght@0,400;0,500;0,600;0,700;0,800;1,700;1,800&display=swap";

/// Counters that ask the updater to check now / install now.
#[derive(Clone, Copy)] pub struct UpdCheck(pub Signal<u32>);
#[derive(Clone, Copy)] pub struct UpdGo(pub Signal<u32>);

/// The editor's real preview: number of the newest picture (0 = none).
#[derive(Clone, Copy)] pub struct PreviewTick(pub Signal<u64>);
/// The same for the vertical canvas's preview.
#[derive(Clone, Copy)] pub struct VPreviewTick(pub Signal<u64>);
/// Goes up when the PC's list of cameras and capture cards changes (the editor matches its devices again).
#[derive(Clone, Copy)] pub struct DevGen(pub Signal<u64>);

/// The whole studio, shared by every component.
pub fn use_studio() -> Signal<Studio> { use_context::<Signal<Studio>>() }

fn main() {
    install_crash_log();
    #[cfg(feature = "desktop")]
    {
        // Camera, capture card and screen capture (getUserMedia / getDisplayMedia) only work on a secure page.
        // The app is served from its own built-in address, so tell WebView2 that this one address is secure.
        #[cfg(target_os = "windows")]
        {
            const FLAG: &str = "--unsafely-treat-insecure-origin-as-secure=http://dioxus.index.html";
            // XTREME_DEBUG_PORT=9333: a DevTools port, for automated tests of the real window.
            let debug = std::env::var("XTREME_DEBUG_PORT").ok().filter(|p| p.parse::<u16>().is_ok()).map(|p| format!(" --remote-debugging-port={p}")).unwrap_or_default();
            // The editor draws capture cards and webcams itself (getUserMedia): allowed without a prompt, like OBS
            // opening its devices. XTREME_TEST_CAMERA (tests): the browser engine's own moving test camera.
            let cams = if std::env::var_os("XTREME_TEST_CAMERA").is_some() { " --use-fake-ui-for-media-stream --use-fake-device-for-media-stream" } else { " --use-fake-ui-for-media-stream" };
            std::env::set_var("XTREME_WEBVIEW_ARGS", format!("{FLAG}{cams}{debug}"));   // read by the patched dioxus-desktop (vendor/dioxus-desktop)
        }
        use dioxus::desktop::{Config, LogicalSize, WindowBuilder};
        // XTREME_PHONE_PREVIEW=1: a phone-sized window, which shows the same phone layout as the Android app.
        let phone = std::env::var_os("XTREME_PHONE_PREVIEW").is_some();
        let window = WindowBuilder::new()
            .with_title(if phone { "Xtreme Cast (phone preview)" } else { "Xtreme Cast" })
            .with_inner_size(if phone { LogicalSize::new(412.0, 892.0) } else { LogicalSize::new(1680.0, 1000.0) })
            .with_min_inner_size(if phone { LogicalSize::new(320.0, 560.0) } else { LogicalSize::new(1180.0, 720.0) });
        // The Xtreme Cast icon (build.rs puts it in the exe as resource 1): title bar and taskbar, each at the size
        // Windows wants on this screen. Without it dioxus would show its own logo.
        #[cfg(target_os = "windows")]
        let window = {
            use dioxus::desktop::tao::{dpi::PhysicalSize, platform::windows::{IconExtWindows, WindowBuilderExtWindows}, window::Icon};
            use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXICON, SM_CXSMICON};
            let at = |px: i32| Icon::from_resource(1, Some(PhysicalSize::new(px.max(16) as u32, px.max(16) as u32))).ok();
            let (small, big) = unsafe { (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CXICON)) };
            let mut w = window;
            if let Some(i) = at(small) { w = w.with_window_icon(Some(i)); }
            if let Some(i) = at(big) { w = w.with_taskbar_icon(Some(i)); }
            w
        };
        dioxus::LaunchBuilder::desktop()
            .with_cfg(Config::new().with_window(window).with_menu(None).with_background_color((10, 9, 25, 255)).with_disable_context_menu(true))
            .launch(App);
    }
    #[cfg(not(feature = "desktop"))]
    dioxus::launch(App);
}

#[component]
fn App() -> Element {
    let mut st = use_context_provider(|| { let mut s = Studio::load_or_demo(); s.lite = s.compute_lite(); Signal::new(s) });
    // Save the project a moment after anything changes (scenes, sources, positions, audio, stream info).
    use_future(move || async move {
        let mut last = serde_json::to_string(&st.peek().to_saved()).unwrap_or_default();
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            let now = serde_json::to_string(&st.peek().to_saved()).unwrap_or_default();
            if !now.is_empty() && now != last { Studio::save_project(&now); last = now; }
        }
    });
    // In-app updates (update.rs): state, "check now" and "install now" counters.
    let upd = use_context_provider(|| Signal::new(update::Update::Idle));
    let upd_check = use_context_provider(|| UpdCheck(Signal::new(0u32)));
    let upd_go = use_context_provider(|| UpdGo(Signal::new(0u32)));
    update::use_updates(upd, upd_check.0, upd_go.0);
    let tel = use_context_provider(|| Signal::new(state::Telemetry { fps: 60.0, ..Default::default() }));
    let levels = use_context_provider(|| Signal::new(state::Levels::default()));
    let feed = use_context_provider(|| Signal::new(state::Feed::default()));
    let outs = use_context_provider(|| Signal::new(state::Outputs::default()));
    telemetry::use_telemetry(st, tel, levels, feed, outs);
    components::import_prompt::use_scene_scan(st);
    // Sign in with Atlas (widgets, combined chat, Twitch/Kick): account.rs
    let acc = use_context_provider(|| Signal::new(account::Account::load()));
    use_context_provider(|| components::capture::CapStatus(Signal::new(std::collections::HashMap::new())));
    account::use_account(acc, st, feed);
    // The real streaming engine (engine.rs): Go Live, REC, live scene switching, real numbers.
    golive_engine::use_engine(st, tel, outs, acc);
    // Stream Deck plugin: local control on 127.0.0.1 with a pairing code (control.rs)
    control::use_control(st);
    // The editor's real preview: 0 while there's none, else a number that changes only when the preview
    // (re)starts. The canvas shows one continuous picture stream (localserve /preview.mjpg), so the app isn't
    // redrawn for every frame.
    let mut ptick = use_context_provider(|| PreviewTick(Signal::new(0u64)));
    let mut vtick = use_context_provider(|| VPreviewTick(Signal::new(0u64)));
    // The editor's capture cards and webcams are opened by the window itself (assets/cams.js): it's loaded here,
    // told which devices the collection uses (kept open, so scene switches are instant, like OBS), and the
    // canvases are told when the PC's device list changes.
    let devgen = use_context_provider(|| DevGen(Signal::new(0u64)));
    #[cfg(not(target_os = "android"))]
    use_future(move || async move {
        let mut devgen = devgen;
        let (mut last_keep, mut last_devs) = (String::new(), Vec::<(String, String)>::new());
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(1000)).await;
            let devs = devfeed::devices();
            if devs != last_devs { last_devs = devs; *devgen.0.write() += 1; last_keep.clear(); }
            let have = matches!(document::eval("return !!window.__xc;").await, Ok(serde_json::Value::Bool(true)));
            if !have {
                let test = serde_json::to_string(&std::env::var("XTREME_TEST_CAMERA").unwrap_or_default()).unwrap_or_default();
                let _ = document::eval(&format!("{}\nwindow.__xc.test = {test};\nreturn 1;", include_str!("../assets/cams.js"))).await;
                last_keep.clear();
            }
            let keep = { let s = st.peek(); if s.live_previews && s.live == state::Live::Off && !s.recording { golive_engine::editor_cams_json(&s) } else { String::new() } };
            if !keep.is_empty() && keep != last_keep { let _ = document::eval(&format!("window.__xc && window.__xc.setKeep({keep}); return 1;")); last_keep = keep; }
        }
    });
    use_future(move || async move {
        let mut gen = 0u64;
        loop {
            let busy = { let s = st.peek(); s.page == Page::Editor && !s.hidden && s.live_previews };
            tokio::time::sleep(std::time::Duration::from_millis(if busy { 400 } else { 1000 })).await;
            for (slot, tick) in [(0usize, &mut ptick.0), (1, &mut vtick.0)] {
                let (n, _, at) = engine::preview_frame_at(slot);
                let alive = busy && n > 0 && at.elapsed().as_secs() <= 3;   // stale (stopped): back to the boxes
                let cur = *tick.peek();
                if alive && cur == 0 { gen += 1; tick.set(gen); }
                if !alive && cur != 0 { tick.set(0); }
            }
        }
    });
    // Ichirin's button: keep the swear filter in step with the setting (and finish its download if it was left).
    use_future(move || async move {
        let mut first = true;
        loop {
            let (on, words) = { let s = st.peek(); (s.obs.ichirin, s.obs.bleep_words.clone()) };
            censor::configure(on, &words);
            if first && on && !censor::ready() { censor::fetch_start(); }
            if on { censor::warm_up(); }
            first = false;
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
    });
    // Global hotkeys (Settings → Hotkeys): keep the registrations in step and run what was pressed.
    use_future(move || async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            let list = st.peek().obs.hotkeys.clone();
            hotkeys::set(&list);
            for i in hotkeys::take_pressed() { hotkeys::run(&mut st.write(), i); }
        }
    });
    // Minimized or hidden: background work pauses (meters, stats, demo feed) so the app costs almost no CPU.
    use_future(move || async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(1000)).await;
            #[cfg(feature = "desktop")]
            let hidden = { let w = dioxus::desktop::window(); w.is_minimized() || !w.is_visible() };
            #[cfg(not(feature = "desktop"))]
            let hidden = false;
            if st.peek().hidden != hidden { st.write().hidden = hidden; }
        }
    });

    // The shell only depends on these few settings, so it isn't redrawn on every change (like each step of a drag).
    let shell = use_memo(move || {
        let s = st.read();
        (format!("app{}{}{}{}", if s.zen { " focus" } else { "" }, if s.lite { " lite" } else { "" },
            if matches!(s.live, state::Live::On | state::Live::Stopping) { " is-live" } else { "" },
            match s.page { Page::Editor => "", _ => " paged" }), s.page, s.mtab)
    });
    let (class, page, mtab) = shell();
    // Apply the saved process priority once at start (Settings → Advanced).
    use_hook(|| components::settings::apply_priority(&st.peek().obs.priority));

    rsx! {
        link { rel: "stylesheet", href: FONTS }
        style { {CSS} }
        div { class: "{class}", tabindex: "-1", "data-mtab": "{mtab}",
            onkeydown: move |e: KeyboardEvent| {
                if e.data().code() == Code::Escape {
                    let mut s = st.write();
                    // Esc closes what's open; with nothing open it lets go of the selected source (so a click can pick
                    // one lying on top of it: a press inside the selected source keeps moving it).
                    let open = s.fx_open.is_some() || s.add_menu || s.renaming.is_some() || s.golive_open || s.palette;
                    s.fx_open = None; s.add_menu = false; s.renaming = None; s.golive_open = false; s.palette = false;
                    if !open && matches!(s.sel, Sel::Source(_)) { s.sel = Sel::None; }
                    return;
                }
                let k = e.key();
                let mut s = st.write();
                if s.renaming.is_some() { return; }
                match k {
                    // Ctrl+K: search everything
                    Key::Character(c) if c.eq_ignore_ascii_case("k") && e.modifiers().ctrl() => s.palette = true,
                    // 1–9: switch to scene 1–9 (into Preview when Studio Mode is on)
                    Key::Character(c) if c.len() == 1 && c.as_bytes()[0].is_ascii_digit() && c != "0" && !e.modifiers().ctrl() && !e.modifiers().alt() => {
                        let i = (c.as_bytes()[0] - b'1') as usize;
                        if let Some(id) = s.scenes.get(i).map(|x| x.id) { s.pick_scene(id); s.sel = Sel::Scene(id); }
                    }
                    // Your plain-key hotkeys from Settings (Z Zen, G safe zones, T transition by default).
                    Key::Character(c) if hotkeys::local_action(&s.obs.hotkeys, &c, e.modifiers().ctrl(), e.modifiers().alt(), e.modifiers().shift()).is_some() => {
                        if let Some(i) = hotkeys::local_action(&s.obs.hotkeys, &c, false, false, false) { hotkeys::run(&mut s, i); }
                    }
                    Key::Delete => if let Sel::Source(id) = s.sel { s.remove(id); s.sel = Sel::None; },
                    Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown => {
                        if let Sel::Source(id) = s.sel {
                            let step = if e.modifiers().shift() { 10.0 } else { 1.0 };
                            if let Some(src) = s.source_mut(id) {
                                if !src.locked { match k { Key::ArrowLeft => src.x -= step, Key::ArrowRight => src.x += step, Key::ArrowUp => src.y -= step, _ => src.y += step } }
                            }
                        }
                    }
                    _ => {}
                }
            },
            onclick: move |_| { let open = { let s = st.peek(); s.add_menu || s.fx_open.is_some() }; if open { let mut s = st.write(); s.add_menu = false; s.fx_open = None; } },
            Rail {}
            TopBar {}
            match page {
                Page::Editor => rsx! {
                    StageArea {}
                    div { class: "dock", ScenesDock {} SourcesDock {} Mixer {} TransitionsDock {} ControlsDock {} }
                    components::dock::MobileTabs {}
                },
                // Scene buttons stay on every page, so switching scenes is always one click away.
                Page::Widgets => rsx! { div { class: "page-wrap", components::stage::SceneBar {} WidgetsPage {} } },
                Page::Stats => rsx! { div { class: "page-wrap", components::stage::SceneBar {} StatsPage {} } },
                Page::Settings => rsx! { div { class: "page-wrap", components::stage::SceneBar {} SettingsPage {} } },
            }
            SidePanel {}
            StatusBar {}
            FxPopover {}
            components::golive::GoLivePanel {}
            components::import_prompt::ImportPrompt {}
            components::palette::Palette {}
            StreamError {}
            StreamDeckPrompt {}
        }
    }
}

/// If anything panics, write what and where to %APPDATA%\Xtreme Cast\crash.log (newest at the end, last 200 KB kept),
/// then let the default handler run. With panic = "unwind", a panic in a background thread stops only that thread.
fn install_crash_log() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let dir = std::env::var_os("APPDATA").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir).join("Xtreme Cast");
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("crash.log");
        let when = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let thread = std::thread::current().name().unwrap_or("unnamed").to_string();
        let msg = info.payload().downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| info.payload().downcast_ref::<String>().cloned()).unwrap_or_else(|| "unknown".into());
        let at = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
        let line = format!("[unix {when}] Xtreme Cast {} panicked in thread '{thread}' at {at}: {msg}\n", update::VERSION);
        let mut old = std::fs::read_to_string(&file).unwrap_or_default();
        if old.len() > 200_000 { let start = old.len() - 150_000; let cut = (start..old.len()).find(|i| old.is_char_boundary(*i)).unwrap_or(old.len()); old = old[cut..].to_string(); }
        let _ = std::fs::write(&file, old + &line);
        default(info);
    }));
}

/// Why going live (or recording) didn't work, until closed.
#[component]
fn StreamError() -> Element {
    let mut st = use_studio();
    let Some(msg) = st.read().stream_error.clone() else { return rsx! {} };
    rsx! {
        div { class: "stream-error glass", role: "alert",
            components::icons::Icon { name: "zap" }
            span { class: "grow", "{msg}" }
            button { class: "icon", "aria-label": "Close", onclick: move |_| st.write().stream_error = None, components::icons::Icon { name: "x" } }
        }
    }
}

/// "Your Stream Deck wants to control Xtreme Cast" (one click instead of typing a pairing code).
#[component]
fn StreamDeckPrompt() -> Element {
    let mut tick = use_signal(|| 0u32);
    // Checked once a second (cheap): shows up within a second of the Stream Deck asking.
    use_future(move || async move { loop { tokio::time::sleep(std::time::Duration::from_secs(1)).await; if control::pair_waiting() != (tick() % 2 == 1) { tick += 1; } } });
    if tick() % 2 == 0 { return rsx! {} }
    rsx! {
        div { class: "stream-error sd-prompt glass", role: "alert",
            components::icons::Icon { name: "zap" }
            span { class: "grow", b { "Your Stream Deck wants to control Xtreme Cast." } " Allow it to switch scenes from its keys?" }
            button { class: "pill sm", onclick: move |_| { control::pair_answer(true); tick += 1; }, "Allow" }
            button { class: "pill sm ghost", onclick: move |_| { control::pair_answer(false); tick += 1; }, "Deny" }
        }
    }
}
