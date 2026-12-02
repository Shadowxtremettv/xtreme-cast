//! "Go live to" panel: multistream to Twitch, Kick and YouTube at once, horizontal and/or vertical.
//! Twitch and Kick use your Atlas account (the same Twitch / Kick login as the Atlas dashboard); YouTube uses
//! a stream key, saved on this device only. Twitch and YouTube can also take the vertical (9:16) canvas.
//! The stream itself runs in the streaming engine (engine.rs / golive_engine.rs); this panel shows its real status.
use dioxus::prelude::*;
use crate::{account::Account, components::{icons::Icon, inspector::Switch}, state::{Destination, Live, Platform}, use_studio};

/// What the Go Live buttons do: open this panel when off, end the stream when live.
pub fn go_live_clicked(mut st: Signal<crate::state::Studio>) {
    let mut s = st.write();
    match s.live { Live::Off => s.golive_open = !s.golive_open, Live::On => s.live = Live::Stopping, _ => {} }
}

/// Whether a destination has what it needs: an Atlas-linked channel (Twitch / Kick) or a key (YouTube).
pub fn dest_ready(d: &Destination, acc: &Account) -> bool {
    if d.platform.via_atlas() { acc.signed_in() && acc.channel_on(d.platform.key()).is_some() || !d.key.trim().is_empty() }
    else { !d.key.trim().is_empty() && (!d.vertical || !d.vkey.trim().is_empty()) }
}

#[component]
pub fn GoLivePanel() -> Element {
    let mut st = use_studio();
    let acc = use_context::<Signal<Account>>();
    let s = st.read();
    if !s.golive_open || s.live != Live::Off { return rsx! {} }
    let dests = s.dests.clone();

    drop(s);
    let a = acc.read().clone();
    let n = dests.iter().filter(|d| d.enabled).count();
    let nv = dests.iter().filter(|d| d.enabled && d.vertical).count();
    let mut show = use_signal(|| None::<Platform>);
    let mut custom = use_signal(|| None::<Platform>);
    let mut edit = move |p: Platform, f: Box<dyn FnOnce(&mut Destination)>| {
        let mut s = st.write();
        if let Some(d) = s.dests.iter_mut().find(|d| d.platform == p) { f(d) }
        Destination::save_all(&s.dests);
    };
    rsx! {
        div { class: "scrim", onclick: move |_| st.write().golive_open = false }
        div { class: "golive glass", role: "dialog", "aria-label": "Go live", onclick: move |e| e.stop_propagation(),
            div { class: "sect-h",
                div { h3 { "Go live to" } p { class: "muted small", "Multistream to Twitch, Kick and YouTube at once. Twitch and YouTube can get your vertical canvas too." } }
                button { class: "icon", "aria-label": "Close", onclick: move |_| st.write().golive_open = false, Icon { name: "x" } }
            }
            // The phone app streams its camera and microphone; pick which camera.
            if cfg!(target_os = "android") {
                div { class: "vert-row",
                    div { class: "grow",
                        b { "Front camera" }
                        p { class: "muted small", "From the phone, the stream is your camera and microphone (scenes and overlays come from the PC app). Hold the phone sideways for a horizontal stream, and keep Xtreme Cast open while live." }
                    }
                    Switch { on: st.read().obs.front_camera, label: "Use the front camera".to_string(), onchange: move |v: bool| st.write().obs.front_camera = v }
                }
            }
            // One sign-in for everything; after that Twitch and Kick follow what's linked on Atlas.
            if !a.signed_in() { crate::components::pages::AtlasSignIn { why: "Twitch and Kick go live through your Atlas account." } }
            for d in dests {
                div { key: "{d.platform.key()}", class: if d.enabled { "dest on" } else { "dest" }, style: "--pc:{d.platform.color()}",
                    div { class: "dest-head",
                        span { class: "pdot" }
                        b { "{d.platform.label()}" }
                        if d.enabled && !dest_ready(&d, &a) { span { class: "badge pv", if d.platform.via_atlas() { "Sign in with Atlas" } else { "No key yet" } } }
                        if d.enabled && d.vertical { span { class: "badge vert", "+ vertical" } }
                        span { class: "grow" }
                        Switch { on: d.enabled, label: format!("Stream to {}", d.platform.label()), onchange: move |v: bool| edit(d.platform, Box::new(move |x| x.enabled = v)) }
                    }
                    if d.enabled {
                        div { class: "dest-body",
                            if d.platform.via_atlas() {
                                // Twitch / Kick: your Atlas account (same login as the dashboard).
                                match (a.signed_in(), a.channel_on(d.platform.key()).cloned()) {
                                    (true, Some(c)) => rsx! { p { class: "acct-line", Icon { name: "check" } "Linked on Atlas: " b { "{c.channel}" } " · stream key comes from Atlas" } },
                                    (true, None) => rsx! { p { class: "muted small", "No {d.platform.label()} channel is linked on Atlas. Link it on the Atlas dashboard and it shows up here by itself." } },
                                    _ => rsx! { p { class: "muted small", "Sign in with Atlas above; your linked {d.platform.label()} channel is used automatically." } },
                                }
                                button { class: "linkbtn small", onclick: move |_| custom.set(if custom() == Some(d.platform) { None } else { Some(d.platform) }),
                                    if custom() == Some(d.platform) { "Hide custom server" } else { "Custom server or key (advanced)" } }
                            }
                            if !d.platform.via_atlas() || custom() == Some(d.platform) {
                                label { class: "lbl", r#for: "srv-{d.platform.key()}", "Server" }
                                input { id: "srv-{d.platform.key()}", class: "txt mono", value: "{d.server}", maxlength: "300",
                                    onchange: move |e| { let v = e.value(); edit(d.platform, Box::new(move |x| x.server = v)) }, onkeydown: move |e: KeyboardEvent| e.stop_propagation() }
                                label { class: "lbl", r#for: "key-{d.platform.key()}", "Stream key" }
                                div { class: "row",
                                    input { id: "key-{d.platform.key()}", class: "txt mono", r#type: if show() == Some(d.platform) { "text" } else { "password" },
                                        value: "{d.key}", maxlength: "300", autocomplete: "off", placeholder: "Paste your {d.platform.label()} stream key",
                                        onchange: move |e| { let v = e.value(); edit(d.platform, Box::new(move |x| x.key = v)) }, onkeydown: move |e: KeyboardEvent| e.stop_propagation() }
                                    button { class: "pill xs ghost", onclick: move |_| show.set(if show() == Some(d.platform) { None } else { Some(d.platform) }), if show() == Some(d.platform) { "Hide" } else { "Show" } }
                                }
                                p { class: "muted small", "{d.platform.key_help()} Keep it secret: anyone with it can stream to your channel." }
                            }
                            if d.platform.vertical_ok() {
                                div { class: "vert-row",
                                    div { class: "grow",
                                        b { "Vertical too" }
                                        p { class: "muted small", if d.platform == Platform::Twitch { "Sends Twitch both canvases in one connection (Twitch Enhanced Broadcasting / Dual Format), in the qualities Twitch picks for your PC. Viewers on phones get the vertical one. Needs a graphics card Twitch supports (NVIDIA works best)." } else { "A second YouTube live stream from your vertical (9:16) canvas, shown in Shorts." } }
                                    }
                                    Switch { on: d.vertical, label: format!("Vertical to {}", d.platform.label()), onchange: move |v: bool| edit(d.platform, Box::new(move |x| x.vertical = v)) }
                                }
                                if d.vertical && d.platform == Platform::YouTube {
                                    label { class: "lbl", r#for: "vkey-youtube", "Vertical stream key" }
                                    input { id: "vkey-youtube", class: "txt mono", r#type: if show() == Some(d.platform) { "text" } else { "password" },
                                        value: "{d.vkey}", maxlength: "300", autocomplete: "off", placeholder: "Key of a second YouTube stream for vertical",
                                        onchange: move |e| { let v = e.value(); edit(d.platform, Box::new(move |x| x.vkey = v)) }, onkeydown: move |e: KeyboardEvent| e.stop_propagation() }
                                    p { class: "muted small", "YouTube Studio → Go live → create a second stream → copy its key." }
                                }
                            }
                        }
                    }
                }
            }
            p { class: "muted small", "Twitch and Kick get your stream key from Atlas when you go live (nothing to paste); a key typed under Custom server or key wins. YouTube keys are saved on this device only." }
            div { class: "btnrow end",
                button { class: "pill ghost", onclick: move |_| st.write().golive_open = false, "Cancel" }
                button { class: "pill live", disabled: n == 0, onclick: move |_| { let mut s = st.write(); s.golive_open = false; s.live = Live::Starting; },
                    span { class: "dot" }
                    if n == 0 { "Pick a platform" } else if nv > 0 { "Go Live on {n} · {nv} vertical" } else if n == 1 { "Go Live on 1 platform" } else { "Go Live on {n} platforms" } }
            }
        }
    }
}

/// Small per-platform chips (status bar and Stats).
#[component]
pub fn OutputChips() -> Element {
    let outs = use_context::<Signal<crate::state::Outputs>>();
    let o = outs.read().0.clone();
    rsx! {
        for (p, state, kbps) in o {
            span { class: "st out", style: "--pc:{p.color()}", span { class: "pdot" } "{p.label()} "
                b { class: "mono", match state { crate::state::DestState::Live => format!("{kbps:.0} kb/s"), crate::state::DestState::Connecting => "connecting…".into(), crate::state::DestState::Error => "error".into(), _ => String::new() } }
            }
        }
    }
}
