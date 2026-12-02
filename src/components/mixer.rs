//! Bottom audio strip: per-channel stereo meters with peak hold, fader, mute, and the Filters / VST popover.
use dioxus::prelude::*;
use crate::{audio::AudioSrc, components::{icons::Icon, inspector::{Slider, Switch}}, state::{Channel, Filter, Levels}, use_studio};

#[component]
pub fn Mixer() -> Element {
    let mut st = use_studio();
    let chans: Vec<Channel> = st.read().channels.clone();
    let open = st.read().fx_open.map(|o| o.0);
    // '+ Audio' menu: the real input and output devices, listed when it opens.
    let mut menu = use_signal(|| None::<(Vec<String>, Vec<String>, Vec<String>)>);
    let mut add = move |name: String, src: AudioSrc| {
        let mut s = st.write(); let id = s.new_id();
        s.channels.push(Channel { id, name, volume_db: 0.0, muted: false, source: src, filters: vec![], duck_under: 0, duck_db: 12.0, of_source: 0 });
        drop(s); menu.set(None);
    };
    rsx! {
        section { class: "dock-card glass mixer", "aria-label": "Audio mixer",
            div { class: "dock-head", h2 { "Audio Mixer" }
                button { class: "pill xs ghost", "aria-haspopup": "menu", disabled: !crate::audio::SUPPORTED,
                    title: if crate::audio::SUPPORTED { "Add a microphone, line-in or other device" } else { "Audio capture isn't in the Android version yet" },
                    onclick: move |e| { e.stop_propagation(); if menu().is_some() { menu.set(None) } else { let (i, o) = crate::audio::devices(); menu.set(Some((i, o, apps()))) } }, "+ Audio" }
            }
            if !crate::audio::SUPPORTED { p { class: "muted small", "Audio levels aren't available in the Android version yet." } }
            if let Some((ins, outs, progs)) = menu() {
                div { class: "menu glass audio-menu", role: "menu", onclick: move |e| e.stop_propagation(),
                    div { class: "menu-label", "Microphones & inputs" }
                    if ins.is_empty() { div { class: "menu-empty", "No input devices found" } }
                    for n in ins { button { role: "menuitem", onclick: { let n = n.clone(); move |_| add(n.clone(), AudioSrc::Input(n.clone())) }, Icon { name: "mic" } "{n}" } }
                    div { class: "menu-sep" }
                    div { class: "menu-label", "Desktop audio (what plays on)" }
                    for n in outs { button { role: "menuitem", onclick: { let n = n.clone(); move |_| add(format!("{} audio", n.split(" (").next().unwrap_or(&n)), AudioSrc::Output(n.clone())) }, Icon { name: "vol" } "{n}" } }
                    if cfg!(target_os = "windows") {
                        div { class: "menu-sep" }
                        div { class: "menu-label", "One app only (Application Audio Capture)" }
                        if progs.is_empty() { div { class: "menu-empty", "No apps with windows open" } }
                        for n in progs { button { role: "menuitem", onclick: { let n = n.clone(); move |_| add(app_title(&n), AudioSrc::App(n.clone())) }, Icon { name: "vol" } "{n}" } }
                    }
                }
            }
            div { class: "channels",
                if chans.is_empty() { p { class: "muted pad", "No audio channels. Press + Audio to add one." } }
                for c in chans { Strip { key: "{c.id}", c: c.clone(), fx_open: open == Some(c.id) } }
            }
        }
    }
}

#[component]
fn Strip(c: Channel, fx_open: bool) -> Element {
    let mut st = use_studio();
    let id = c.id;
    let dev = c.source.describe();
    let err = crate::audio::engine().error(id);
    let ducked = use_context::<Signal<Levels>>().read().1.get(&id).copied();
    let set = move |f: Box<dyn FnOnce(&mut Channel)>| { if let Some(x) = st.write().channels.iter_mut().find(|x| x.id == id) { f(x) } };
    let mut set2 = set;
    let mut set3 = set;
    let mut set4 = set;
    let active_fx = c.filters.iter().filter(|f| f.enabled).count();
    let icon = if c.name.to_lowercase().contains("mic") { "mic" } else if c.muted { "vol-x" } else { "vol" };
    let db = if c.muted { "muted".to_string() } else if c.volume_db <= -59.9 { "-inf dB".to_string() } else { format!("{:.1} dB", c.volume_db) };
    // OBS-style fader: the knob position follows a curve, so the useful range fills the slider.
    let pos = crate::state::db_to_fader(c.volume_db);
    let fader_pct = pos * 100.0;
    let mut confirm = use_signal(|| false);
    rsx! {
        div { class: if c.muted { "ch muted" } else { "ch" },
            div { class: "ch-head",
                span { class: "kind", Icon { name: icon } }
                b { title: "{c.name}: {dev}", "{c.name}" span { class: if err.is_some() { "devname bad" } else { "devname" }, "{err.clone().unwrap_or(dev.clone())}" } }
                button { class: if fx_open { "pill sm ghost fxbtn on" } else { "pill sm ghost fxbtn" }, title: "Filters", "aria-expanded": "{fx_open}",
                    onclick: move |e: MouseEvent| { e.stop_propagation(); let p = e.client_coordinates(); let mut s = st.write(); s.fx_open = if fx_open { None } else { Some((id, p.x, p.y)) }; },
                    Icon { name: "sliders" } if active_fx > 0 { span { class: "fxbadge", "{active_fx}" } }
                }
                button { class: if c.muted { "icon mute on" } else { "icon mute" }, title: if c.muted { "Unmute" } else { "Mute" }, "aria-pressed": "{c.muted}",
                    onclick: move |_| set2(Box::new(|x| x.muted = !x.muted)), Icon { name: if c.muted { "vol-x" } else { "vol" } } }
                if c.of_source != 0 {}
                else if confirm() {
                    button { class: "pill xs danger", title: "Remove {c.name} from the mixer", onclick: move |_| { let mut s = st.write(); s.channels.retain(|x| x.id != id); s.fx_open = None; }, "Remove" }
                    button { class: "pill xs ghost", onclick: move |_| confirm.set(false), "Keep" }
                } else {
                    button { class: "icon chx", title: "Remove {c.name} from the mixer", "aria-label": "Remove {c.name}", onclick: move |_| confirm.set(true), Icon { name: "x" } }
                }
            }
            div { class: "meters", "aria-hidden": "true",
                Meter { id, right: false }
                Meter { id, right: true }
                div { class: "scale", span { "-60" } span { "-40" } span { "-20" } span { "-10" } span { "-5" } span { "0" } }
            }
            div { class: "fader",
                input { onkeydown: move |e: KeyboardEvent| e.stop_propagation(), r#type: "range", min: "0", max: "1000", step: "1", value: "{(pos * 1000.0).round()}", "aria-label": "{c.name} volume", title: "Double-click: back to 0 dB",
                    style: "--p:{fader_pct}%",
                    oninput: move |e| { if let Ok(v) = e.value().parse::<f64>() { let db = (crate::state::fader_to_db(v / 1000.0) * 10.0).round() / 10.0; set3(Box::new(move |x| x.volume_db = db)) } },
                    ondoubleclick: move |_| set4(Box::new(|x| x.volume_db = 0.0)) }
                span { class: "db", "{db}" }
                if let Some(d) = ducked { span { class: "duckbadge", title: "Lowered while your mic has sound", "ducking {d:.0} dB" } }
            }
        }
    }
}

#[component]
fn Meter(id: u32, right: bool) -> Element {
    // Only this component reads the levels signal, so meter ticks redraw just the meters.
    let lv = use_context::<Signal<Levels>>();
    let ((l, r), (pl, pr)) = lv.read().0.get(&id).copied().unwrap_or_default();
    let (level, peak) = if right { (r, pr) } else { (l, pl) };
    // The color gradient stays fixed to the full meter width (green → yellow → red), so a short bar is all green.
    let bg = if level > 0.0 { 100.0 / level } else { 100.0 };
    let (w, p) = (level * 100.0, peak * 100.0);
    rsx! { div { class: "meter", div { class: "fill", style: "width:{w}%; background-size:{bg}% 100%" } div { class: "peak", style: "left:{p}%" } } }
}

const FILTER_TYPES: [(&str, &str); 7] = [("Noise Suppression", "RNNoise"), ("Noise Gate", "Built-in"), ("Compressor", "Built-in"), ("Limiter", "Built-in"), ("Gain", "Built-in"), ("3-Band EQ", "Built-in"), ("Expander", "Built-in")];

/// The Filters / VST popover for one channel, shown near the button that opened it.
#[component]
pub fn FxPopover() -> Element {
    let mut st = use_studio();
    let Some((id, x, y)) = st.read().fx_open else { return rsx! {} };
    let Some(c) = st.read().channels.iter().find(|c| c.id == id).cloned() else { return rsx! {} };
    let left = (x - 300.0).max(12.0);
    let devs = use_hook(crate::audio::devices);
    let progs = use_hook(apps);
    let others: Vec<(u32, String)> = st.read().channels.iter().filter(|x| x.id != id).map(|x| (x.id, x.name.clone())).collect();
    let mut add = move |name: &str, kind: &str| { let mut s = st.write(); let fid = s.new_id(); if let Some(ch) = s.channels.iter_mut().find(|c| c.id == id) { ch.filters.push(Filter { id: fid, name: name.into(), kind: kind.into(), enabled: true, amount: 50.0 }); } };
    rsx! {
        div { class: "pop glass", role: "dialog", "aria-label": "Filters for {c.name}", style: "left:{left}px; top:{y - 14.0}px; transform:translateY(-100%)",
            onclick: move |e| e.stop_propagation(),
            div { class: "sect-h",
                div { h3 { "{c.name}" } span { class: "muted", "Device and filters" } }
                button { class: "icon", "aria-label": "Close", onclick: move |_| st.write().fx_open = None, Icon { name: "x" } }
            }
            div { class: "field wide", style: "margin-top:10px",
                label { r#for: "chName", "Name" }
                input { id: "chName", class: "txt", value: "{c.name}", maxlength: "40",
                    oninput: move |e| { if let Some(ch) = st.write().channels.iter_mut().find(|c| c.id == id) { ch.name = e.value() } }, onkeydown: move |e: KeyboardEvent| e.stop_propagation() }
            }
            if c.of_source != 0 {
                div { class: "field wide", label { "Plays" } span { class: "mono small", "{c.source.describe()}" } }
                p { class: "muted small", style: "margin:2px 0 0", if c.of_source == crate::state::BROWSER_AUDIO { "Sound from your browser sources that have “Control audio via OBS” on (it's taken out of Desktop Audio so you don't hear it twice)." } else { "The Media source's own sound: it plays while that source is in the on-air scene." } }
            } else if crate::audio::SUPPORTED {
                div { class: "field wide",
                    label { r#for: "chDev", "Device" }
                    select { onkeydown: move |e: KeyboardEvent| e.stop_propagation(), id: "chDev", class: "sel", value: "{dev_key(&c.source)}",
                        onchange: move |e| { let src = parse_dev(&e.value()); if let Some(ch) = st.write().channels.iter_mut().find(|c| c.id == id) { ch.source = src } },
                        option { value: "none", selected: c.source == AudioSrc::None, "No device" }
                        option { value: "in:", selected: c.source == AudioSrc::Input(String::new()), "Default microphone" }
                        option { value: "out:", selected: c.source == AudioSrc::Output(String::new()), "Default speakers (desktop audio)" }
                        optgroup { label: "Microphones & inputs", for n in devs.0.clone() { option { value: "in:{n}", selected: c.source == AudioSrc::Input(n.clone()), "{n}" } } }
                        optgroup { label: "Desktop audio (loopback)", for n in devs.1.clone() { option { value: "out:{n}", selected: c.source == AudioSrc::Output(n.clone()), "{n}" } } }
                        if cfg!(target_os = "windows") {
                            optgroup { label: "One app only",
                                if let AudioSrc::App(cur) = &c.source { if !progs.contains(cur) && !cur.is_empty() { option { value: "app:{cur}", selected: true, "{cur} (not running)" } } }
                                for n in progs.clone() { option { value: "app:{n}", selected: c.source == AudioSrc::App(n.clone()), "{n}" } }
                            }
                        }
                    }
                }
            }
            h3 { style: "margin:12px 0 0", "Ducking" }
            div { class: "field wide", style: "margin-top:6px",
                label { r#for: "chDuck", "Lower while" }
                select { onkeydown: move |e: KeyboardEvent| e.stop_propagation(), id: "chDuck", class: "sel", value: "{c.duck_under}",
                    onchange: move |e| { let v = e.value().parse::<u32>().unwrap_or(0); if let Some(ch) = st.write().channels.iter_mut().find(|c| c.id == id) { ch.duck_under = v; if ch.duck_db == 0.0 { ch.duck_db = 12.0; } } },
                    option { value: "0", selected: c.duck_under == 0, "Never (off)" }
                    for (oid, oname) in others.clone() { option { value: "{oid}", selected: c.duck_under == oid, "{oname} is talking" } }
                }
            }
            if c.duck_under != 0 {
                Slider { label: "By", value: c.duck_db, min: 3.0, max: 30.0, step: 1.0, unit: " dB",
                    onchange: move |v: f64| { if let Some(ch) = st.write().channels.iter_mut().find(|c| c.id == id) { ch.duck_db = v } } }
            }
            p { class: "muted small", style: "margin:2px 0 0", "Keeps your voice on top: this channel dips while the chosen channel has sound and comes back smoothly when it stops." }
            h3 { style: "margin:12px 0 0", "Filters" }
            p { class: "muted small", style: "margin:2px 0 0", "Filters shape this channel's sound in the stream and recording (top to bottom). The meters show the level before filters. Older VST entries are kept but not applied." }
            if c.filters.is_empty() { p { class: "muted", style: "margin:10px 0 0", "No filters yet." } }
            for f in c.filters.clone() {
                div { key: "{f.id}", class: if f.enabled { "fx" } else { "fx off" },
                    Switch { on: f.enabled, label: "Enable {f.name}", onchange: move |v: bool| { if let Some(ch) = st.write().channels.iter_mut().find(|c| c.id == id) { if let Some(x) = ch.filters.iter_mut().find(|x| x.id == f.id) { x.enabled = v } } } }
                    div { class: "grow",
                        b { "{f.name}" } small { "{f.kind}" }
                        Slider { label: "Amount", value: f.amount, min: 0.0, max: 100.0, step: 1.0, unit: "%",
                            onchange: move |v: f64| { if let Some(ch) = st.write().channels.iter_mut().find(|c| c.id == id) { if let Some(x) = ch.filters.iter_mut().find(|x| x.id == f.id) { x.amount = v } } } }
                    }
                    button { class: "icon", title: "Remove", "aria-label": "Remove {f.name}", onclick: move |_| { if let Some(ch) = st.write().channels.iter_mut().find(|c| c.id == id) { ch.filters.retain(|x| x.id != f.id) } }, Icon { name: "trash" } }
                }
            }
            div { class: "addfx",
                select { onkeydown: move |e: KeyboardEvent| e.stop_propagation(), class: "sel", "aria-label": "Add a filter", value: "",
                    onchange: move |e| { let v = e.value(); if let Some(&(n, k)) = FILTER_TYPES.iter().find(|(n, _)| *n == v) { add(n, k) } },
                    option { value: "", disabled: true, selected: true, "+ Add filter…" }
                    for (n, _) in FILTER_TYPES { option { value: "{n}", "{n}" } }
                }
            }
            if c.of_source == 0 {
                div { class: "btnrow end",
                    button { class: "pill sm danger", onclick: move |_| { let mut s = st.write(); s.channels.retain(|c| c.id != id); s.fx_open = None; }, Icon { name: "trash" } "Remove from mixer" }
                }
            }
        }
    }
}

fn dev_key(s: &AudioSrc) -> String {
    match s { AudioSrc::None => "none".into(), AudioSrc::Input(n) => format!("in:{n}"), AudioSrc::Output(n) => format!("out:{n}"), AudioSrc::App(n) => format!("app:{n}"), AudioSrc::Media(..) => "media".into(), AudioSrc::Browser => "browser".into(), AudioSrc::DesktopNoBrowser => "out:".into() }
}
fn parse_dev(v: &str) -> AudioSrc {
    if let Some(n) = v.strip_prefix("in:") { AudioSrc::Input(n.into()) }
    else if let Some(n) = v.strip_prefix("out:") { AudioSrc::Output(n.into()) }
    else if let Some(n) = v.strip_prefix("app:") { AudioSrc::App(n.into()) }
    else { AudioSrc::None }
}

/// Programs with a window open right now (for Application Audio Capture), by file name, without Xtreme Cast itself.
pub fn apps() -> Vec<String> {
    let mut v: Vec<String> = crate::golive_engine::windows_with_exe().into_iter().map(|(_, e)| e)
        .filter(|e| !e.is_empty() && !e.eq_ignore_ascii_case("xtreme-cast.exe")).collect();
    v.sort_by_key(|e| e.to_lowercase());
    v.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    v
}

/// "Spotify.exe" → "Spotify".
pub fn app_title(exe: &str) -> String { exe.strip_suffix(".exe").or_else(|| exe.strip_suffix(".EXE")).unwrap_or(exe).to_string() }
