//! Settings, laid out like OBS: General (performance, updates, demo audience), Output, Video, Audio,
//! Hotkeys and Advanced, plus Import from OBS. Everything is saved with the project.
//! The output, video and recording settings are used by the streaming engine (golive_engine.rs → engine.rs).
use dioxus::prelude::*;
use crate::{components::{icons::Icon, inspector::Switch}, state::{encoder_codec, encoder_label, ObsSettings, Perf, Platform, ENCODERS}, update::Update, use_studio};

/// Settings tabs (names are what search and the tab bar use; st.settings_tab holds the open one).
pub const TABS: [&str; 6] = ["General", "Output", "Video", "Audio", "Hotkeys", "Advanced"];

#[component]
pub fn SettingsPage() -> Element {
    let mut st = use_studio();
    let tab = st.read().settings_tab.clone();
    let mut msg = use_signal(|| None::<(bool, Vec<String>)>);
    let import = move |_| {
        let cur = st.read().obs.clone();
        let mut lines = vec![];
        let mut ok = false;
        match crate::obs_import::import(&cur) { Ok((o, l)) => { st.write().obs = o; lines.extend(l); ok = true; } Err(e) => lines.push(e) }
        // And every OBS / Streamlabs scene collection, each as its own collection.
        let found = crate::scene_import::scan();
        if !found.is_empty() { crate::scene_import::mark_seen(&found, false); let m = st.write().import_collections(&found); lines.push(m); ok = true; }
        else { lines.push("No OBS Studio or Streamlabs scene collections were found on this PC.".into()); }
        msg.set(Some((ok, lines)));
    };
    rsx! {
        main { class: "page glass settings", "aria-label": "Settings",
            div { class: "page-head",
                div { h1 { "Settings" } p { class: "muted", "Xtreme Cast {crate::update::VERSION}" } }
                if cfg!(not(target_os = "android")) { button { class: "pill sm", onclick: import, Icon { name: "down" } "Import from OBS" } }
            }
            if let Some((ok, lines)) = msg() {
                div { class: if ok { "notice ok" } else { "notice bad" },
                    b { if ok { "Imported from OBS" } else { "Couldn't import from OBS" } }
                    for l in lines { p { "{l}" } }
                    button { class: "icon", "aria-label": "Close", onclick: move |_| msg.set(None), Icon { name: "x" } }
                }
            }
            div { class: "seg stabs", role: "tablist",
                for t in TABS {
                    button { role: "tab", class: if tab == t { "on" } else { "" }, "aria-selected": "{tab == t}", onclick: move |_| st.write().settings_tab = t.to_string(), "{t}" }
                }
            }
            match tab.as_str() {
                "Output" => rsx! { Output {} },
                "Video" => rsx! { Video {} },
                "Audio" => rsx! { AudioTab {} },
                "Hotkeys" => rsx! { Hotkeys {} },
                "Advanced" => rsx! { Advanced {} },
                _ => rsx! { General {} },
            }
        }
    }
}

/// Change one OBS setting.
fn set(mut st: Signal<crate::state::Studio>, f: impl FnOnce(&mut ObsSettings)) { f(&mut st.write().obs) }

#[component]
fn Sel(label: &'static str, value: String, options: Vec<(String, String, bool)>, onchange: EventHandler<String>, help: Option<String>) -> Element {
    rsx! {
        div { class: "sfield",
            label { "{label}" }
            select { onkeydown: move |e: KeyboardEvent| e.stop_propagation(), class: "sel", value: "{value}", "aria-label": "{label}", onchange: move |e| onchange.call(e.value()),
                for (v, l, enabled) in options { option { value: "{v}", selected: v == value, disabled: !enabled, "{l}" } }
            }
            if let Some(h) = help { small { class: "muted", "{h}" } }
        }
    }
}
fn opts(list: &[&str]) -> Vec<(String, String, bool)> { list.iter().map(|s| (s.to_string(), s.to_string(), true)).collect() }

#[component]
fn Num(label: &'static str, value: u32, min: u32, max: u32, unit: &'static str, onchange: EventHandler<u32>) -> Element {
    rsx! {
        div { class: "sfield",
            label { "{label}" }
            div { class: "num",
                input { r#type: "number", min: "{min}", max: "{max}", value: "{value}", "aria-label": "{label}",
                    onkeydown: move |e: KeyboardEvent| e.stop_propagation(),
                    onchange: move |e| { if let Ok(v) = e.value().parse::<u32>() { onchange.call(v.clamp(min, max)) } } }
                span { class: "unit", "{unit}" }
            }
        }
    }
}

#[component]
fn Toggle(label: &'static str, on: bool, onchange: EventHandler<bool>, help: Option<String>) -> Element {
    rsx! {
        div { class: "sfield toggle",
            div { label { "{label}" } if let Some(h) = help { small { class: "muted", "{h}" } } }
            Switch { on, label: label.to_string(), onchange: move |v| onchange.call(v) }
        }
    }
}

#[component]
fn General() -> Element {
    let mut st = use_studio();
    let upd = use_context::<Signal<Update>>();
    let mut check = use_context::<crate::UpdCheck>().0;
    let mut go = use_context::<crate::UpdGo>().0;
    let s = st.read();
    let (perf, lite, hw, demo) = (s.perf, s.lite, s.hw.clone(), s.demo_feed);
    let busy = s.live != crate::state::Live::Off || s.recording;
    drop(s);
    let u = upd.read().clone();
    let mut set_perf = move |p: Perf| { p.save(); let mut s = st.write(); s.perf = p; s.lite = s.compute_lite(); };
    let gpu_line = if hw.gpus.is_empty() { "no graphics card info".to_string() } else { hw.gpus.iter().map(|g| if g.vram_mb > 0 { format!("{} ({} GB)", g.name, (g.vram_mb as f64 / 1024.0).round()) } else { g.name.clone() }).collect::<Vec<_>>().join(", ") };
    let mut sd_msg = use_signal(|| None::<String>);
    rsx! {
        div { class: "kpis two",
            if cfg!(target_os = "windows") { div { class: "glass card-in",
                h3 { "Stream Deck" }
                p { class: "muted small", "Switch scenes from your Elgato Stream Deck: press Install, then drag Switch scene onto a few keys (they fill in your scenes in order). The first time, Xtreme Cast asks you to Allow the Stream Deck: one click, no code to type." }
                div { class: "kv", span { "Pairing code" } b { class: "mono selectable", "{crate::control::token()}" } }
                div { class: "kv", span { "Status" } b { class: "mono", "{crate::control::status()}" } }
                div { class: "btnrow", button { class: "pill sm", onclick: move |_| sd_msg.set(Some(crate::streamdeck::install())), Icon { name: "down" } "Install Stream Deck plugin" } }
                if let Some(m) = sd_msg() { p { class: "muted small", "{m}" } }
            } }
            div { class: "glass card-in",
                h3 { "Performance" }
                div { class: "seg perf", role: "radiogroup", "aria-label": "Performance",
                    for p in [Perf::Auto, Perf::Quality, Perf::Lite] {
                        button { role: "radio", "aria-checked": "{perf == p}", class: if perf == p { "on" } else { "" }, onclick: move |_| set_perf(p), "{p.label()}" }
                    }
                }
                p { b { if lite { "Lite mode is on." } else { "Full quality is on." } } " "
                    match perf {
                        Perf::Auto => if !hw.has_gpu { "Auto picked Lite: no real graphics card, so the CPU would draw the glass effects." } else if hw.low_end { "Auto picked Lite because this device looks low-end." } else { "Auto picked full quality for this device." },
                        Perf::Quality => "Always full quality.",
                        Perf::Lite => "Always Lite.",
                    }
                }
                div { class: "sect-h", b { "Live preview" } Switch { on: st.read().live_previews, label: "Live preview", onchange: move |v: bool| st.write().live_previews = v } }
                p { class: "muted small", "Shows the real picture in the editor (overlays, cameras, captures, widgets), like OBS's preview, at about 5 frames a second. It pauses when you leave the Editor or minimize. Turn off to save a little CPU; your stream is the same either way." }
                p { class: "muted", "This device: {hw.cores} CPU threads, {hw.ram_gb:.1} GB RAM; graphics: {gpu_line}." }
                p { class: "muted small", "Lite turns off the glass blur and light effects, updates the meters and stats less often, pauses Atlas overlays in the Studio Mode preview, and turns off widget previews. Your stream looks the same; only the app's own look gets simpler." }
            }
            div { class: "glass card-in",
                h3 { "Updates" }
                p { class: "upd-line",
                    match &u {
                        Update::Idle if !st.read().obs.auto_update => rsx! { "Automatic checks are off. Click Check now to look for a new version." },
                        Update::Idle | Update::Checking => rsx! { "Checking for updates…" },
                        Update::UpToDate => rsx! { span { class: "okc", "✓ " } "You're on the newest version ({crate::update::VERSION})." },
                        Update::Available { build, .. } => rsx! { b { class: "goldc", "Version {build.version} is ready." } },
                        Update::Downloading { version, pct } => rsx! { "Downloading {version}… {pct}%" },
                        Update::Installing => rsx! { "Installing… Xtreme Cast will reopen." },
                        Update::Failed(e) => rsx! { span { class: "err", "{e}" } },
                    }
                }
                if let Update::Downloading { pct, .. } = &u { div { class: "goal-bar thin", div { class: "goal-fill", style: "width:{pct}%" } } }
                if let Update::Available { notes, .. } = &u { if !notes.is_empty() { p { class: "muted", "What's new: {notes}" } } }
                if matches!(u, Update::Available { .. }) && busy && !cfg!(target_os = "android") { p { class: "muted small", "Xtreme Cast restarts to update, so it waits until your stream and recording are over." } }
                div { class: "btnrow",
                    if matches!(u, Update::Available { .. }) {
                        // The PC app restarts to update: not while streaming or recording (it would cut them off).
                        button { class: "pill gold", disabled: busy && !cfg!(target_os = "android"),
                            title: if busy && !cfg!(target_os = "android") { "Finish your stream and recording first" } else { "" },
                            onclick: move |_| {
                                // Save the project first: the app closes right after the download.
                                if let Ok(j) = serde_json::to_string(&st.peek().to_saved()) { crate::state::Studio::save_project(&j); }
                                go += 1;
                            },
                            Icon { name: "down" } if cfg!(target_os = "android") { "Download update" } else { "Update now" } }
                    }
                    button { class: "pill sm ghost", disabled: matches!(u, Update::Checking | Update::Downloading { .. } | Update::Installing), onclick: move |_| check += 1, Icon { name: "reset" } "Check now" }
                }
                div { class: "sect-h", b { "Check automatically" }
                    Switch { on: st.read().obs.auto_update, label: "Check for updates automatically",
                        onchange: move |v: bool| { st.write().obs.auto_update = v; crate::update::AUTO_CHECK.store(v, std::sync::atomic::Ordering::Relaxed); } } }
                p { class: "muted small",
                    if st.read().obs.auto_update { "Xtreme Cast asks app.innovativeatlas.pro for the newest version when it opens and every 6 hours (nothing about you is sent). " } else { "Xtreme Cast only looks for a new version when you click Check now. " }
                    if cfg!(target_os = "android") { "Updates download in your browser; open the file to install it over this version." } else { "Each update is checked against Atlas's signature before it's installed." } }
            }
            div { class: "glass card-in",
                h3 { "Scenes from other apps" }
                p { style: "margin:0 0 10px", "Looks for scene collections from OBS Studio and Streamlabs Desktop on this PC and asks if you want to bring them in." }
                button { class: "pill sm", onclick: move |_| { let found = crate::scene_import::scan(); let mut s = st.write(); if found.is_empty() { s.import_note = Some("No OBS Studio or Streamlabs Desktop scenes were found on this PC.".into()); } else { s.import_offer = found; } }, Icon { name: "reset" } "Scan for scenes" }
            }
            div { class: "glass card-in",
                h3 { "Demo audience" }
                div { class: "sect-h",
                    p { style: "margin:0", "Simulated viewers, follows, subs and chat while you're live, to show off the Events and Chat panels." }
                    Switch { on: demo, label: "Demo audience", onchange: move |v: bool| st.write().demo_feed = v }
                }
                p { class: "muted small", "Off by default. Your real alerts and chat come through the Atlas overlays; viewers and events from Twitch, Kick and YouTube come in a later version." }
            }
        }
    }
}

#[component]
fn Output() -> Element {
    let st = use_studio();
    let s = st.read();
    let (o, hw) = (s.obs.clone(), s.hw.clone());
    let kick = s.dests.iter().any(|d| d.enabled && d.platform == Platform::Kick);
    let twitch = s.dests.iter().any(|d| d.enabled && d.platform == Platform::Twitch);
    drop(s);
    let names: Vec<String> = hw.gpus.iter().map(|g| g.name.to_lowercase()).collect();
    let intel = names.iter().any(|n| n.contains("intel"));
    let amd = names.iter().any(|n| n.contains("amd") || n.contains("radeon"));
    let nv = hw.nvidia.clone();
    let av1 = nv.as_deref().map(crate::hw::nvidia_av1).unwrap_or(false);
    let enc_opts: Vec<(String, String, bool)> = ENCODERS.iter().map(|(id, label, needs)| {
        let ok = match *needs { "nvidia" => nv.is_some(), "nvidia-av1" => av1, "intel" => intel, "amd" => amd, _ => true };
        let why = match *needs { "nvidia" => " (needs an NVIDIA GPU)", "nvidia-av1" => " (needs an RTX 40-series or newer)", "intel" => " (needs Intel graphics)", "amd" => " (needs an AMD GPU)", _ => "" };
        (id.to_string(), if ok { label.to_string() } else { format!("{label}{why}") }, ok)
    }).collect();
    let nvenc = o.encoder.starts_with("nvenc");
    let presets: Vec<&str> = if nvenc { vec!["P1", "P2", "P3", "P4", "P5", "P6", "P7"] } else if o.encoder == "x264" { vec!["ultrafast", "superfast", "veryfast", "faster", "fast", "medium", "slow", "slower"] } else { vec!["Speed", "Balanced", "Quality"] };
    let codec = encoder_codec(&o.encoder);
    let mut warn = vec![];
    if codec != "H.264" { warn.push(format!("Streams go out as H.264 on this vendor's encoder (what Twitch, Kick and YouTube all take); {codec} isn't used for streaming yet.")); }
    let _ = (kick, twitch);
    if nv.is_none() && o.encoder.starts_with("nvenc") { warn.push("No NVIDIA GPU was found on this device, so NVENC won't be available here.".into()); }
    rsx! {
        div { class: "kpis two",
            div { class: "glass card-in",
                h3 { "Streaming" }
                Sel { label: "Output mode", value: o.output_mode.clone(), options: opts(&["Simple", "Advanced"]), onchange: move |v| set(st, |o| o.output_mode = v), help: None }
                Sel { label: "Video encoder", value: o.encoder.clone(), options: enc_opts, onchange: move |v: String| set(st, |o| { o.encoder = v.clone(); o.preset = if v.starts_with("nvenc") { "P5".into() } else if v == "x264" { "veryfast".into() } else { "Balanced".into() }; }),
                    help: Some(match &nv { Some(n) => format!("NVIDIA GPU found: {n}. NVENC encodes on the graphics card, leaving the CPU free."), None => "No NVIDIA GPU found; software x264 uses the CPU.".into() }) }
                for w in warn { p { class: "warnline", "⚠ {w}" } }
                Sel { label: "Rate control", value: o.rate_control.clone(), options: opts(&["CBR", "VBR", "CQP"]), onchange: move |v| set(st, |o| o.rate_control = v), help: Some("CBR is what Twitch, Kick and YouTube recommend for live.".into()) }
                Num { label: "Video bitrate", value: o.bitrate, min: 500, max: 50000, unit: "kbps", onchange: move |v| set(st, |o| o.bitrate = v) }
                Num { label: "Audio bitrate", value: o.audio_bitrate, min: 64, max: 320, unit: "kbps", onchange: move |v| set(st, |o| o.audio_bitrate = v) }
                Num { label: "Keyframe interval", value: o.keyint, min: 0, max: 10, unit: "s", onchange: move |v| set(st, |o| o.keyint = v) }
                if o.output_mode == "Advanced" {
                    Sel { label: "Preset", value: o.preset.clone(), options: opts(&presets), onchange: move |v| set(st, |o| o.preset = v), help: if nvenc { Some("P1 is fastest, P7 is best quality.".into()) } else { None } }
                    if nvenc {
                        Sel { label: "Tuning", value: o.tuning.clone(), options: opts(&["High Quality", "Low Latency", "Ultra Low Latency"]), onchange: move |v| set(st, |o| o.tuning = v), help: None }
                        Sel { label: "Multipass mode", value: o.multipass.clone(), options: opts(&["Disabled", "Two Passes (Quarter Resolution)", "Two Passes (Full Resolution)"]), onchange: move |v| set(st, |o| o.multipass = v), help: None }
                        Toggle { label: "Look-ahead", on: o.lookahead, onchange: move |v| set(st, |o| o.lookahead = v), help: None }
                        Toggle { label: "Psycho-visual tuning", on: o.psycho, onchange: move |v| set(st, |o| o.psycho = v), help: None }
                    }
                    Sel { label: "Profile", value: o.profile.clone(), options: opts(if codec == "HEVC" { &["main", "main10"] } else { &["high", "main", "baseline"] }), onchange: move |v| set(st, |o| o.profile = v), help: None }
                    Num { label: "B-frames", value: o.bframes, min: 0, max: 4, unit: "", onchange: move |v| set(st, |o| o.bframes = v) }
                }
            }
            div { class: "glass card-in",
                h3 { "Recording" }
                div { class: "sfield", label { "Recording path" }
                    input { class: "txt mono", value: "{o.rec_path}", "aria-label": "Recording path", onkeydown: move |e: KeyboardEvent| e.stop_propagation(),
                        onchange: move |e| set(st, |o| o.rec_path = e.value()) } }
                Sel { label: "Recording format", value: o.rec_format.clone(), options: opts(&["Hybrid MP4", "MKV", "MP4", "MOV"]), onchange: move |v| set(st, |o| o.rec_format = v), help: Some("Hybrid MP4 and MKV survive a crash; plain MP4 doesn't.".into()) }
                Sel { label: "Recording quality", value: o.rec_quality.clone(), options: opts(&["Same as stream", "High Quality, Medium File Size", "Indistinguishable Quality, Large File Size", "Lossless Quality, Tremendously Large File Size"]), onchange: move |v| set(st, |o| o.rec_quality = v), help: None }
                p { class: "muted small", "Encoder: {encoder_label(&o.encoder)} (streams use its H.264 version, which every platform takes). A recording quality other than “Same as stream” encodes the recording separately on hardware encoders; with software x264 it uses the stream's encode to keep the CPU low." }
            }
        }
    }
}

#[component]
fn Video() -> Element {
    let st = use_studio();
    let o = st.read().obs.clone();
    let res = |w: u32, h: u32| format!("{w}x{h}");
    let common = ["3840x2160", "2560x1440", "1920x1080", "1600x900", "1280x720", "1080x1920", "852x480"];
    let base_opts: Vec<(String, String, bool)> = common.iter().map(|r| (r.to_string(), r.to_string(), true)).collect();
    let parse = |v: &str| -> Option<(u32, u32)> { let (a, b) = v.split_once('x')?; Some((a.parse().ok()?, b.parse().ok()?)) };
    rsx! {
        div { class: "kpis two",
            div { class: "glass card-in",
                h3 { "Video" }
                Sel { label: "Base (canvas) resolution", value: res(o.base_w, o.base_h), options: base_opts.clone(), onchange: move |v: String| { if let Some((w, h)) = parse(&v) { set(st, |o| { o.base_w = w; o.base_h = h; }) } }, help: Some("The size you design scenes at.".into()) }
                Sel { label: "Output (scaled) resolution", value: res(o.out_w, o.out_h), options: base_opts, onchange: move |v: String| { if let Some((w, h)) = parse(&v) { set(st, |o| { o.out_w = w; o.out_h = h; }) } }, help: Some("What viewers get. 1280x720 is easiest on low-end PCs and slow uploads.".into()) }
                Sel { label: "Downscale filter", value: o.downscale.clone(), options: opts(&["Bilinear", "Area", "Bicubic", "Lanczos"]), onchange: move |v| set(st, |o| o.downscale = v), help: Some("Bilinear is fastest; Lanczos is sharpest.".into()) }
                Sel { label: "Common FPS values", value: o.fps.clone(), options: opts(&["24 NTSC", "25 PAL", "29.97", "30", "48", "50 PAL", "59.94", "60"]), onchange: move |v| set(st, |o| o.fps = v), help: None }
            }
            div { class: "glass card-in",
                h3 { "For low-end PCs" }
                p { "Lower the output to 1280x720 at 30 FPS, use Bilinear scaling, and an NVIDIA/AMD/Intel hardware encoder if you have one. That cuts CPU use the most." }
                button { class: "pill sm ghost", onclick: move |_| set(st, |o| { o.out_w = 1280; o.out_h = 720; o.fps = "30".into(); o.downscale = "Bilinear".into(); o.bitrate = o.bitrate.min(3500); }), "Use low-end video settings" }
            }
        }
    }
}

#[component]
fn AudioTab() -> Element {
    let st = use_studio();
    let o = st.read().obs.clone();
    rsx! {
        div { class: "kpis two",
            div { class: "glass card-in",
                h3 { "Audio" }
                Sel { label: "Sample rate", value: o.sample_rate.to_string(), options: vec![("44100".into(), "44.1 kHz".into(), true), ("48000".into(), "48 kHz".into(), true)],
                    onchange: move |v: String| { if let Ok(r) = v.parse() { set(st, |o| o.sample_rate = r) } }, help: Some("48 kHz is standard for streaming.".into()) }
                Sel { label: "Channels", value: o.channels.clone(), options: opts(&["Mono", "Stereo", "2.1", "4.0", "4.1", "5.1", "7.1"]), onchange: move |v| set(st, |o| o.channels = v), help: None }
                p { class: "muted small", "Microphones and desktop audio are picked per channel in the Audio Mixer (+ Audio, or a channel's settings)." }
            }
            if cfg!(target_os = "windows") { IchirinCard {} }
        }
    }
}

/// Ichirin's button: the automatic swear filter, its extra words, and which words the speech model can't hear.
#[component]
fn IchirinCard() -> Element {
    let st = use_studio();
    let o = st.read().obs.clone();
    let mut unknown = use_signal(Vec::<String>::new);
    let words = o.bleep_words.clone();
    use_effect(use_reactive!(|(words,)| { let _ = words; if crate::censor::ready() { spawn(async move { let v = tokio::task::spawn_blocking(crate::censor::unknown_words).await.unwrap_or_default(); unknown.set(v); }); } }));
    let unknown_text = unknown().join(", ");
    let (status, bad) = crate::components::dock::ichirin_status(o.ichirin, { let s = st.read(); s.live != crate::state::Live::Off || s.recording });
    rsx! {
        div { class: "glass card-in",
            h3 { "Ichirin's button" }
            Toggle { label: "Ichirin's button", on: o.ichirin, onchange: move |v: bool| { set(st, |o| o.ichirin = v); if v { crate::censor::fetch_start(); } },
                help: Some("Bleeps swear words on your microphones automatically. While it's on, your stream and recordings run 3 seconds behind, so a word is caught before it airs. Game and music sound aren't touched.".into()) }
            p { class: if bad { "small err" } else { "muted small" }, "{status}" }
            div { class: "sfield",
                label { "Extra words to bleep" }
                input { class: "txt", value: "{o.bleep_words}", placeholder: "e.g. heck, frick*", "aria-label": "Extra words to bleep", onkeydown: move |e: KeyboardEvent| e.stop_propagation(),
                    onchange: move |e: FormEvent| { let v = e.value(); set(st, |o| o.bleep_words = v) } }
                small { class: "muted", "Separate words with commas. End one with * to catch every word that starts with it. The usual swear words are already on the list." }
            }
            if !unknown_text.is_empty() { p { class: "muted small", "The speech model doesn't know these words, so it can't catch them: {unknown_text}." } }
            p { class: "muted small", "Speech recognition runs on this PC (Vosk, offline). The first time it's turned on, it downloads the speech model (56 MB)." }
        }
    }
}

#[component]
fn Hotkeys() -> Element {
    let mut st = use_studio();
    let keys = st.read().obs.hotkeys.clone();
    rsx! {
        div { class: "glass card-in",
            h3 { "Hotkeys" }
            p { class: "muted small", "Type a key or combination (like Ctrl+Shift+S or F9). Combinations with Ctrl, Alt, Shift or Win, and F-keys, work everywhere, even in a game; a single plain key (like Z) only works while Xtreme Cast is focused." }
            for (i, (action, key)) in keys.into_iter().enumerate() {
                div { class: "sfield", key: "{i}",
                    label { "{action}" }
                    input { class: "txt mono", value: "{key}", placeholder: "Not set", maxlength: "40", "aria-label": "{action} hotkey", onkeydown: move |e: KeyboardEvent| e.stop_propagation(),
                        onchange: move |e| { if let Some(h) = st.write().obs.hotkeys.get_mut(i) { h.1 = e.value() } } }
                }
            }
        }
    }
}

#[component]
fn Advanced() -> Element {
    let st = use_studio();
    let o = st.read().obs.clone();
    rsx! {
        div { class: "kpis two",
            div { class: "glass card-in",
                h3 { "General" }
                Sel { label: "Process priority", value: o.priority.clone(), options: opts(&["High", "Above Normal", "Normal", "Below Normal", "Idle"]), onchange: move |v: String| { set(st, |o| o.priority = v.clone()); crate::components::settings::apply_priority(&v); }, help: Some("Above Normal helps on busy PCs; Below Normal keeps games smooth.".into()) }
                h3 { style: "margin-top:14px", "Video" }
                Sel { label: "Color format", value: o.color_format.clone(), options: opts(&["NV12", "I420", "I444", "P010"]), onchange: move |v| set(st, |o| o.color_format = v), help: Some("NV12 is fastest and what streaming sites expect.".into()) }
                Sel { label: "Color space", value: o.color_space.clone(), options: opts(&["Rec. 709", "Rec. 601", "sRGB", "Rec. 2100 (PQ)", "Rec. 2100 (HLG)"]), onchange: move |v| set(st, |o| o.color_space = v), help: None }
                Sel { label: "Color range", value: o.color_range.clone(), options: opts(&["Limited", "Full"]), onchange: move |v| set(st, |o| o.color_range = v), help: None }
            }
            div { class: "glass card-in",
                h3 { "Stream delay" }
                Toggle { label: "Enable", on: o.stream_delay, onchange: move |v| set(st, |o| o.stream_delay = v), help: None }
                if o.stream_delay { Num { label: "Duration", value: o.stream_delay_s, min: 1, max: 1800, unit: "s", onchange: move |v| set(st, |o| o.stream_delay_s = v) } }
                h3 { style: "margin-top:14px", "Automatically reconnect" }
                Toggle { label: "Enable", on: o.reconnect, onchange: move |v| set(st, |o| o.reconnect = v), help: None }
                if o.reconnect {
                    Num { label: "Retry delay", value: o.reconnect_delay_s, min: 1, max: 30, unit: "s", onchange: move |v| set(st, |o| o.reconnect_delay_s = v) }
                    Num { label: "Maximum retries", value: o.reconnect_max, min: 1, max: 10000, unit: "", onchange: move |v| set(st, |o| o.reconnect_max = v) }
                }
                h3 { style: "margin-top:14px", "Network" }
                Toggle { label: "Dynamically change bitrate", on: o.dynamic_bitrate, onchange: move |v| set(st, |o| o.dynamic_bitrate = v), help: Some("Drops bitrate instead of frames when the connection struggles.".into()) }
                Toggle { label: "Low latency mode", on: o.low_latency, onchange: move |v| set(st, |o| o.low_latency = v), help: None }
            }
        }
    }
}

/// Process priority (Advanced → General), applied to the app right away on Windows.
pub fn apply_priority(p: &str) {
    #[cfg(target_os = "windows")]
    {
        let class = match p { "High" => 0x80u32, "Above Normal" => 0x8000, "Below Normal" => 0x4000, "Idle" => 0x40, _ => 0x20 };
        #[link(name = "kernel32")]
        extern "system" { fn GetCurrentProcess() -> isize; fn SetPriorityClass(h: isize, class: u32) -> i32; }
        unsafe { SetPriorityClass(GetCurrentProcess(), class); }
    }
    #[cfg(not(target_os = "windows"))]
    let _ = p;
}
