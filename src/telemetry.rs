//! Broadcast telemetry and the live feed. CPU is the real system CPU (sysinfo); FPS, bitrate and dropped
//! frames come from the streaming engine; audio levels from the real devices; chat and events from Atlas.
//! The optional demo audience (Settings, off by default) adds pretend viewers, events and chat.
//! Each lives in its own signal, so a tick redraws only what shows it.
use dioxus::prelude::*;
use std::time::{Duration, Instant};
use crate::state::{db_to_pos, ChatMsg, EvKind, Event, Feed, Levels, Live, Outputs, Studio, Telemetry};

const NAMES: [&str; 16] = ["pixelpaladin", "nova_rae", "GGcrumbs", "midnightmage", "lowkeyleo", "skyhopper", "tacoTuesday", "frostbyte", "vibecheck", "luna.exe",
    "ironwolf", "chillpill", "zeroping", "mangoMango", "quietstorm", "rizzlord"];
const COLORS: [&str; 8] = ["#a78bfa", "#f5c76b", "#4ade80", "#fb7185", "#60a5fa", "#f472b6", "#34d399", "#fbbf24"];
const LINES: [&str; 18] = ["W stream", "LETS GOOO", "that flick was clean", "first time here, love the overlay", "o7", "what rank are you?", "KEKW",
    "the audio sounds crisp", "!socials", "gg", "clutch or kick", "hydrate check 💧", "how long you streaming today?", "that alert went hard",
    "lurking but here", "POG", "chat is this real", "song name?"];

pub fn use_telemetry(mut st: Signal<Studio>, mut tel: Signal<Telemetry>, mut levels: Signal<Levels>, mut feed: Signal<Feed>, mut outs: Signal<Outputs>) {
    // Status bar numbers, go-live handshake, viewers, events and chat — 4 times a second.
    use_future(move || async move {
        let mut sys = sysinfo::System::new();
        let mut live_since: Option<Instant> = None;
        let mut rec_since: Option<Instant> = None;
        let mut phase_since = Instant::now();
        let mut last_live = Live::Off;
        let (mut dropped, mut frames, mut viewers) = (0u32, 0u64, 0f64);
        loop {
            // Once a second when idle (and always in Lite); twice a second while streaming or recording.
            // Fewer updates = fewer redraws, which matters most on machines without a real GPU.
            let (lite, busy, hidden) = { let s = st.peek(); (s.lite, s.live != Live::Off || s.recording, s.hidden) };
            // Minimized or hidden and not streaming: check only every 3 s (nothing to show).
            let tick = if hidden && !busy { 3000u64 } else if lite || !busy { 1000 } else { 500 };
            tokio::time::sleep(Duration::from_millis(tick)).await;
            let k = tick as f64 / 250.0;
            sys.refresh_cpu_usage();
            let cpu_real = sys.global_cpu_usage() as f64;
            let (live, recording) = { let s = st.peek(); (s.live, s.recording) };
            if live != last_live { phase_since = Instant::now(); last_live = live; }
            // Going live, ending and the numbers are real now (golive_engine.rs). New stream: fresh demo feed.
            if live == Live::On && live_since.is_none() {
                live_since = Some(Instant::now()); dropped = 0; frames = 0; viewers = 3.0;
                let mut f = feed.write(); f.events.clear(); f.followers = 0; f.subs = 0; f.bits = 0; f.tips = 0.0; f.peak_viewers = 0; f.alert = None;
            }
            if live == Live::Off { live_since = None; }
            let _ = (&phase_since, &mut outs, &mut dropped, &mut frames);
            let on = matches!(st.peek().live, Live::On | Live::Stopping);
            let br = st.peek().obs.bitrate as f64;   // Settings → Output → Video bitrate
            let _ = (br, recording, &mut rec_since, k);
            let live_secs = live_since.map(|t| t.elapsed().as_secs()).unwrap_or(0);
            let demo = st.peek().demo_feed;
            if on && demo { viewers = (viewers + (fastrand::f64() - 0.38) * 1.6).max(1.0); }
            // CPU is this PC's real CPU use; the stream numbers (fps, bitrate, dropped, times) come from the engine.
            {
                let cur = tel.peek().clone();
                let next = Telemetry { cpu: cpu_real.max(0.0), viewers: if on && demo { viewers.round() as u32 } else { 0 }, ..cur };
                if *tel.peek() != next { tel.set(next); }
            }
            // Demo audience (Settings → off by default): simulated supporters and chat, roughly like a small stream.
            if !on || !demo { continue; }
            let mut f = feed.write();
            f.peak_viewers = f.peak_viewers.max(viewers.round() as u32);
            if fastrand::f64() < 0.045 * k {
                let who = NAMES[fastrand::usize(..NAMES.len())].to_string();
                let r = fastrand::f64();
                let (kind, amount, note) = if r < 0.5 { (EvKind::Follow, 0.0, String::new()) }
                    else if r < 0.7 { (EvKind::Sub, (1 + fastrand::u32(0..12)) as f64, "months".into()) }
                    else if r < 0.85 { (EvKind::Bits, [100.0, 250.0, 500.0, 1000.0][fastrand::usize(..4)], String::new()) }
                    else if r < 0.96 { (EvKind::Tip, [2.0, 5.0, 10.0, 20.0][fastrand::usize(..4)], "keep it up!".into()) }
                    else { (EvKind::Raid, (5 + fastrand::u32(0..60)) as f64, "viewers".into()) };
                match kind { EvKind::Follow => f.followers += 1, EvKind::Sub => f.subs += 1, EvKind::Bits => f.bits += amount as u32, EvKind::Tip => f.tips += amount, EvKind::Raid => viewers += amount }
                f.next += 1;
                let ev = Event { id: f.next, kind, who, amount, note, secs: live_secs };
                f.alert = Some(alert_text(&ev, live_secs));
                f.events.insert(0, ev);
                f.events.truncate(60);
            }
            if fastrand::f64() < (0.3 * k).min(0.9) {
                let i = fastrand::usize(..NAMES.len());
                f.next += 1;
                let id = f.next;
                f.chat.push(ChatMsg { id, who: NAMES[i].into(), color: COLORS[i % COLORS.len()].into(), text: LINES[fastrand::usize(..LINES.len())].into(),
                    badge: match fastrand::u32(0..10) { 0 => "mod", 1 | 2 => "sub", _ => "" }, platform: ["twitch", "kick", "youtube"][fastrand::usize(..3)] });
                let n = f.chat.len(); if n > 120 { f.chat.drain(..n - 120); }
            }
            if let Some((_, _, until)) = f.alert { if live_secs > until { f.alert = None; } }
        }
    });
    // Audio meters from the real devices (audio.rs). Levels are peak dBFS after the fader and ducking; mute
    // shows nothing. The peak marker holds and falls back slowly, like a hardware meter.
    // CPU: 15 updates a second normally, 8 in Lite, 4 after a few seconds of silence, and none while the
    // window is minimized or hidden.
    // Ducking: a channel set to duck under another (Desktop Audio under Mic / Aux by default) drops by its
    // duck amount while that channel has sound: fast down (~50 ms), smooth back up (~500 ms).
    use_future(move || async move {
        let eng = crate::audio::engine();
        let mut known: std::collections::HashMap<u32, crate::audio::AudioSrc> = std::collections::HashMap::new();
        let mut duck: std::collections::HashMap<u32, f64> = std::collections::HashMap::new();
        let mut quiet_ticks = 0u32;
        loop {
            // The mixer is only on screen in the Editor (and not in Zen). Otherwise: no meter redraws at all.
            let (lite, hidden) = { let s = st.peek(); (s.lite, s.hidden || s.page != crate::state::Page::Editor || s.zen) };
            let ms = if hidden { 1000 } else if quiet_ticks > 30 { 300 } else if lite { 150 } else { 100 };
            tokio::time::sleep(Duration::from_millis(ms)).await;
            // Media sources' own sound: one mixer channel per Media source with a file, heard while it's on air.
            let (media, on_air) = { let s = st.peek(); (s.media_sources(), s.on_air_media()) };
            let stale = { let s = st.peek(); s.media_channels_stale(&media) };
            if stale { st.write().sync_media_channels(&media); }
            let browser_now = { let s = st.peek(); s.browser_audio_wanted() != s.channels.iter().any(|c| c.of_source == crate::state::BROWSER_AUDIO) };
            if browser_now { st.write().sync_browser_channel(); }
            let browser_ch = st.peek().channels.iter().any(|c| c.of_source == crate::state::BROWSER_AUDIO);
            let chans: Vec<(u32, f64, bool, crate::audio::AudioSrc, u32, f64)> = st.peek().channels.iter()
                .map(|c| (c.id, c.volume_db, c.muted,
                    if c.of_source != 0 && c.of_source != crate::state::BROWSER_AUDIO && !matches!(&c.source, crate::audio::AudioSrc::Media(f, lp) if on_air.contains(&(f.clone(), *lp))) { crate::audio::AudioSrc::None }
                    else if browser_ch && cfg!(target_os = "windows") && c.source == crate::audio::AudioSrc::Output(String::new()) { crate::audio::AudioSrc::DesktopNoBrowser }
                    else { c.source.clone() }, c.duck_under, c.duck_db)).collect();
            // Keep the capture streams in step with the mixer (added, removed or re-pointed channels).
            for (id, _, _, src, _, _) in &chans { if known.get(id) != Some(src) { eng.set(*id, src.clone()); known.insert(*id, src.clone()); } }
            let gone: Vec<u32> = known.keys().filter(|k| !chans.iter().any(|c| c.0 == **k)).copied().collect();
            for id in gone { eng.remove(id); known.remove(&id); duck.remove(&id); }
            let peaks = eng.take_peaks();
            if hidden { continue; }   // keep draining peaks, but don't redraw anything nobody can see
            // Who's talking: a channel counts as "has sound" above about -45 dBFS before its fader.
            let talking = |id: u32| -> bool {
                chans.iter().find(|c| c.0 == id).map(|c| !c.2).unwrap_or(false)
                    && peaks.get(&id).map(|(l, r)| l.max(*r) > 0.0056).unwrap_or(false)
            };
            let dt = ms as f64 / 1000.0;
            for (id, _, _, _, under, amount) in &chans {
                let target = if *under != 0 && talking(*under) { -amount.abs() } else { 0.0 };
                let cur = duck.entry(*id).or_insert(0.0);
                // attack ~50 ms down, release ~500 ms up
                let rate = if target < *cur { dt / 0.05 } else { dt / 0.5 };
                *cur += (target - *cur) * rate.min(1.0);
                if cur.abs() < 0.05 { *cur = 0.0; }
            }
            let old = levels.peek().0.clone();
            let mut next = std::collections::HashMap::new();
            let mut any_sound = false;
            for (id, db, muted, _, _, _) in &chans {
                let d = duck.get(id).copied().unwrap_or(0.0);
                let (pl, pr) = peaks.get(id).copied().unwrap_or((0.0, 0.0));
                let pos = |a: f32| -> f64 { if a <= 0.000_01 { 0.0 } else { db_to_pos(20.0 * (a as f64).log10() + db + d) } };
                // Rounded to 1% so tiny changes (room noise) don't redraw the meters.
                let q = |v: f64| (v * 50.0).round() / 50.0;   // 2% steps: room noise doesn't redraw the meters
                let (l, r) = if *muted { (0.0, 0.0) } else { (q(pos(pl)), q(pos(pr))) };
                if l > 0.0 || r > 0.0 { any_sound = true; }
                let (_, (hl, hr)) = old.get(id).copied().unwrap_or_default();
                let fall = |p: f64, v: f64| if v > p { v } else { q((p - 0.02).max(0.0)) };
                next.insert(*id, ((l, r), (fall(hl, l), fall(hr, r))));
            }
            quiet_ticks = if any_sound { 0 } else { quiet_ticks.saturating_add(1) };
            let ducked: std::collections::HashMap<u32, f64> = duck.iter().filter(|(_, v)| **v < -0.5).map(|(k, v)| (*k, (v * 10.0).round() / 10.0)).collect();
            let new = Levels(next, ducked);
            if *levels.peek() != new { levels.set(new); }
        }
    });
}

/// What the Alert Box shows for an event, and until when (5 seconds).
pub fn alert_text(e: &Event, now: u64) -> (String, String, u64) {
    let (a, b) = match e.kind {
        EvKind::Follow => (format!("{} followed!", e.who), "welcome to the crew".to_string()),
        EvKind::Sub => (format!("{} subscribed!", e.who), format!("{} months", e.amount)),
        EvKind::Bits => (format!("{} cheered {} bits!", e.who, e.amount), "thank you!".to_string()),
        EvKind::Tip => (format!("{} tipped ${:.2}!", e.who, e.amount), e.note.clone()),
        EvKind::Raid => (format!("{} is raiding!", e.who), format!("with {} viewers", e.amount)),
    };
    (a, b, now + 5)
}

pub fn clock(secs: u64) -> String { format!("{:02}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60) }
