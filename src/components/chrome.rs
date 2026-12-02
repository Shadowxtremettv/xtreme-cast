//! The frame around the studio: the Streamlabs-style left rail, the top bar (stream info, Studio Mode,
//! Zen, REC, Go Live) and the OBS-style status bar.
use dioxus::prelude::*;
use crate::{components::icons::Icon, state::{Live, Page, Telemetry}, telemetry::clock, use_studio};

/// Atlas's own logo: for "Sign in to Atlas".
const LOGO: &[u8] = include_bytes!("../../assets/atlas-logo.png");
/// Xtreme Cast's icon (assets/icon/xtreme-cast.svg, rendered by render-icons.mjs): the rail.
const APP_ICON: &[u8] = include_bytes!("../../assets/icon/png/xtreme-cast-128.png");

pub fn logo_uri() -> String { png_uri(LOGO) }
pub fn app_icon_uri() -> String { png_uri(APP_ICON) }

fn png_uri(png: &[u8]) -> String {
    // Small embedded base64 encoder so the pictures ship inside the .exe/.apk.
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::from("data:image/png;base64,");
    for c in png.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 { if i <= c.len() { s.push(T[(n >> (18 - 6 * i) & 63) as usize] as char) } else { s.push('=') } }
    }
    s
}

#[component]
pub fn Rail() -> Element {
    let mut st = use_studio();
    let page = st.read().page;
    let logo = use_hook(app_icon_uri);
    rsx! {
        nav { class: "rail glass", "aria-label": "Sections",
            img { class: "rail-logo", src: "{logo}", alt: "Xtreme Cast" }
            for (p, label, icon) in [(Page::Editor, "Editor", "layout"), (Page::Widgets, "Widgets", "zap"), (Page::Stats, "Stats", "chart"), (Page::Settings, "Settings", "gear")] {
                button { class: if page == p { "rail-btn on" } else { "rail-btn" }, "aria-current": if page == p { "page" } else { "false" },
                    onclick: move |_| st.write().page = p, Icon { name: icon } span { "{label}" } }
            }
        }
    }
}

#[component]
pub fn TopBar() -> Element {
    let mut st = use_studio();
    let tel = use_context::<Signal<Telemetry>>();
    let s = st.read();
    let (live, rec, zen, safe, studio) = (s.live, s.recording, s.zen, s.safe_zones, s.studio_mode);

    drop(s);
    let t = tel.read().clone();
    let on = matches!(live, Live::On | Live::Stopping);
    rsx! {
        header { class: "topbar glass", role: "toolbar", "aria-label": "Stream controls",
            // The Atlas wordmark style: italic capitals over the violet, pink and gold bars.
            div { class: "brand", "aria-label": "Xtreme Cast", b { "Xtreme Cast" } small { "aria-hidden": "true", i {} i {} i {} } }
            // Stream title and category are set on Twitch, YouTube and Kick themselves.
            div { class: "grow" }
            button { class: "searchbtn", title: "Search everything (Ctrl+K)", "aria-label": "Search", onclick: move |_| st.write().palette = true,
                Icon { name: "search" } span { "Search" } span { class: "kbd", "Ctrl K" } }
            UpdatePill {}
            if on && t.viewers > 0 { span { class: "viewers", Icon { name: "users" } b { "{t.viewers}" } } }
            div { class: "top-actions",
                button { class: "pill ghost", "aria-pressed": "{studio}", title: "Studio Mode: line up the next scene in Preview",
                    onclick: move |_| { let mut s = st.write(); s.studio_mode = !s.studio_mode; s.preview = s.program; }, Icon { name: "columns" } "Studio Mode" }
                button { class: "pill ghost", "aria-pressed": "{safe}", title: "Safe zones (G)", onclick: move |_| { let v = !st.read().safe_zones; st.write().safe_zones = v; }, "Safe zones" }
                button { class: "pill ghost", "aria-pressed": "{zen}", title: "Zen Mode hides the panels (Z)", onclick: move |_| { let v = !st.read().zen; st.write().zen = v; }, if zen { "Exit Zen" } else { "Zen" } }
                button { class: "pill rec", "aria-pressed": "{rec}", onclick: move |_| { let v = !st.read().recording; st.write().recording = v; },
                    span { class: "dot" } span { class: "mono", if rec { "REC {clock(t.rec_secs)}" } else { "REC" } } }
                button { class: "pill live", "aria-pressed": "{live != Live::Off}", disabled: matches!(live, Live::Starting | Live::Stopping),
                    onclick: move |_| crate::components::golive::go_live_clicked(st),
                    span { class: "dot" } span { match live { Live::Off => "Go Live", Live::Starting => "Connecting…", Live::On => "End Stream", Live::Stopping => "Ending…" } } }
            }
        }
    }
}

#[component]
pub fn StatusBar() -> Element {
    let st = use_studio();
    let tel = use_context::<Signal<Telemetry>>();
    let t = tel.read().clone();
    let (live, rec, target) = { let s = st.read(); (s.live, s.recording, crate::golive_engine::fps_of(&s.obs.fps)) };
    let on = matches!(live, Live::On | Live::Stopping);
    let drop_pct = if t.frames > 0 { t.dropped as f64 / t.frames as f64 * 100.0 } else { 0.0 };
    // The engine's real frame rate against Settings → Output's (just the setting while nothing is running).
    let running = live != Live::Off || rec;
    rsx! {
        footer { class: "status glass", "aria-label": "Status",
            span { class: if on { "st live" } else { "st" }, span { class: "dot" } "LIVE " b { class: "mono", "{clock(t.live_secs)}" } }
            span { class: if rec { "st rec" } else { "st" }, span { class: "dot" } "REC " b { class: "mono", "{clock(t.rec_secs)}" } }
            span { class: "st", "CPU " b { class: if t.cpu > 80.0 { "mono warn" } else { "mono" }, "{t.cpu:.1}%" } }
            if running { span { class: "st", b { class: "mono", "{t.fps:.2}" } " / {target} FPS" } } else { span { class: "st", b { class: "mono", "{target}" } " FPS" } }
            span { class: "st", "Dropped " b { class: if t.dropped > 0 { "mono warn" } else { "mono" }, "{t.dropped} ({drop_pct:.1}%)" } }
            span { class: "st", b { class: "mono", if t.kbps > 0.0 { "{t.kbps:.0}" } else { "0" } } " kb/s" }
            crate::components::golive::OutputChips {}
            span { class: "grow" }
            span { class: "st muted", if rec { "Recording · {t.rec_mb:.0} MB" } else { "Xtreme Cast {crate::update::VERSION} · prototype" } }
        }
    }
}

/// Gold "Update" button in the top bar when a new version is ready; opens Settings.
#[component]
fn UpdatePill() -> Element {
    let mut st = use_studio();
    let upd = use_context::<Signal<crate::update::Update>>();
    let state = upd.read().clone();
    match state {
        crate::update::Update::Available { build, .. } => rsx! {
            button { class: "pill gold sm", title: "A new version of Xtreme Cast is ready", onclick: move |_| st.write().page = Page::Settings, Icon { name: "down" } "Update {build.version}" }
        },
        crate::update::Update::Downloading { pct, .. } => rsx! { span { class: "pill sm ghost", "Updating {pct}%" } },
        _ => rsx! {},
    }
}
