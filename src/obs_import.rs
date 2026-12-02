//! Import from OBS: reads your current OBS Studio profile (%APPDATA%\obs-studio) and copies its video,
//! output/encoder, recording and audio settings into Xtreme Cast. Stream keys are never read.
use std::collections::HashMap;
use std::path::PathBuf;
use crate::state::ObsSettings;

type Ini = HashMap<String, HashMap<String, String>>;

fn parse_ini(text: &str) -> Ini {
    let mut out: Ini = HashMap::new();
    let mut sect = String::new();
    for line in text.lines() {
        let l = line.trim().trim_start_matches('\u{feff}');
        if l.starts_with('[') && l.ends_with(']') { sect = l[1..l.len() - 1].to_string(); continue; }
        if let Some((k, v)) = l.split_once('=') { out.entry(sect.clone()).or_default().insert(k.trim().to_string(), v.trim().to_string()); }
    }
    out
}

fn obs_dir() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("XTREME_OBS_DIR") { return Some(PathBuf::from(d)); }   // for testing
    std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("obs-studio")).filter(|p| p.exists())
}

/// OBS encoder ids → Xtreme Cast encoder ids.
fn map_encoder(id: &str) -> Option<&'static str> {
    let i = id.to_lowercase();
    Some(if i.contains("av1") && (i.contains("nvenc")) { "nvenc_av1" }
        else if i.contains("hevc") && i.contains("nvenc") { "nvenc_hevc" }
        else if i.contains("nvenc") { "nvenc_h264" }
        else if i.contains("qsv") && i.contains("hevc") { "qsv_hevc" }
        else if i.contains("qsv") { "qsv_h264" }
        else if (i.contains("amd") || i.contains("amf")) && i.contains("av1") { "amf_av1" }
        else if (i.contains("amd") || i.contains("amf")) && (i.contains("hevc") || i.contains("265")) { "amf_hevc" }
        else if i.contains("amd") || i.contains("amf") { "amf_h264" }
        else if i.contains("x264") { "x264" }
        else { return None })
}

/// Reads the current OBS profile. Returns the updated settings and what was copied, or why it couldn't.
pub fn import(current: &ObsSettings) -> Result<(ObsSettings, Vec<String>), String> {
    let dir = obs_dir().ok_or("OBS Studio isn't installed for this Windows user (no %APPDATA%\\obs-studio folder).")?;
    let global = std::fs::read_to_string(dir.join("global.ini")).map(|t| parse_ini(&t)).unwrap_or_default();
    let profile_dir = global.get("Basic").and_then(|b| b.get("ProfileDir").or(b.get("Profile"))).cloned();
    let profiles = dir.join("basic").join("profiles");
    let pdir = match profile_dir.map(|p| profiles.join(p)).filter(|p| p.join("basic.ini").exists()) {
        Some(p) => p,
        None => std::fs::read_dir(&profiles).ok().and_then(|mut d| d.find_map(|e| e.ok().map(|e| e.path()).filter(|p| p.join("basic.ini").exists())))
            .ok_or("No OBS profile found.")?,
    };
    let ini = parse_ini(&std::fs::read_to_string(pdir.join("basic.ini")).map_err(|e| format!("Couldn't read the OBS profile: {e}"))?);
    let get = |s: &str, k: &str| ini.get(s).and_then(|m| m.get(k)).cloned();
    let num = |s: &str, k: &str| get(s, k).and_then(|v| v.parse::<u32>().ok());
    let mut o = current.clone();
    let mut done = vec![format!("Profile: {}", pdir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default())];

    // Video
    if let (Some(w), Some(h)) = (num("Video", "BaseCX"), num("Video", "BaseCY")) { o.base_w = w; o.base_h = h; }
    if let (Some(w), Some(h)) = (num("Video", "OutputCX"), num("Video", "OutputCY")) { o.out_w = w; o.out_h = h; }
    if let Some(f) = get("Video", "FPSCommon") { o.fps = f; } else if let Some(f) = num("Video", "FPSInt") { o.fps = f.to_string(); }
    if let Some(s) = get("Video", "ScaleType") { o.downscale = match s.to_lowercase().as_str() { "bilinear" => "Bilinear", "area" => "Area", "bicubic" => "Bicubic", _ => "Lanczos" }.into(); }
    done.push(format!("Video: {}×{} canvas → {}×{} at {} FPS, {} scaling", o.base_w, o.base_h, o.out_w, o.out_h, o.fps, o.downscale));

    // Output
    let mode = get("Output", "Mode").unwrap_or_else(|| "Simple".into());
    o.output_mode = if mode.eq_ignore_ascii_case("advanced") { "Advanced".into() } else { "Simple".into() };
    if o.output_mode == "Advanced" {
        if let Some(e) = get("AdvOut", "Encoder").as_deref().and_then(map_encoder) { o.encoder = e.into(); }
        if let Some(b) = num("AdvOut", "FFABitrate").or(num("AdvOut", "Track1Bitrate")) { o.audio_bitrate = b; }
        if let Some(p) = get("AdvOut", "RecFilePath") { o.rec_path = p; }
        // Advanced encoder details live in streamEncoder.json
        if let Ok(t) = std::fs::read_to_string(pdir.join("streamEncoder.json")) {
            if let Ok(j) = serde_json::from_str::<serde_json::Value>(&t) {
                if let Some(b) = j.get("bitrate").and_then(|v| v.as_u64()) { o.bitrate = b as u32; }
                if let Some(r) = j.get("rate_control").and_then(|v| v.as_str()) { o.rate_control = r.to_uppercase(); }
                if let Some(k) = j.get("keyint_sec").and_then(|v| v.as_u64()) { o.keyint = k as u32; }
                if let Some(p) = j.get("preset2").or(j.get("preset")).and_then(|v| v.as_str()) { o.preset = if p.starts_with('p') { p.to_uppercase() } else { p.to_string() }; }
                if let Some(t) = j.get("tune").and_then(|v| v.as_str()) { o.tuning = match t { "ll" => "Low Latency", "ull" => "Ultra Low Latency", _ => "High Quality" }.into(); }
                if let Some(m) = j.get("multipass").and_then(|v| v.as_str()) { o.multipass = match m { "disabled" => "Disabled", "fullres" => "Two Passes (Full Resolution)", _ => "Two Passes (Quarter Resolution)" }.into(); }
                if let Some(p) = j.get("profile").and_then(|v| v.as_str()) { o.profile = p.into(); }
                if let Some(b) = j.get("bf").and_then(|v| v.as_u64()) { o.bframes = b as u32; }
                if let Some(v) = j.get("lookahead").and_then(|v| v.as_bool()) { o.lookahead = v; }
                if let Some(v) = j.get("psycho_aq").and_then(|v| v.as_bool()) { o.psycho = v; }
            }
        }
    } else {
        if let Some(e) = get("SimpleOutput", "StreamEncoder").as_deref().and_then(map_encoder) { o.encoder = e.into(); }
        if let Some(b) = num("SimpleOutput", "VBitrate") { o.bitrate = b; }
        if let Some(b) = num("SimpleOutput", "ABitrate") { o.audio_bitrate = b; }
        if let Some(p) = get("SimpleOutput", "FilePath") { o.rec_path = p; }
        if let Some(p) = get("SimpleOutput", "NVENCPreset2").filter(|_| o.encoder.starts_with("nvenc")).or(get("SimpleOutput", "Preset")) { o.preset = if p.starts_with('p') { p.to_uppercase() } else { p }; }
        o.rate_control = "CBR".into();
    }
    if let Some(f) = get("SimpleOutput", "RecFormat2").or(get("AdvOut", "RecFormat2")).or(get("SimpleOutput", "RecFormat")) {
        o.rec_format = match f.to_lowercase().as_str() { "mkv" => "MKV", "mp4" => "MP4", "mov" => "MOV", "hybrid_mp4" => "Hybrid MP4", "fragmented_mp4" => "Hybrid MP4", _ => "MKV" }.into();
    }
    done.push(format!("Output ({} mode): {} · {} {} kbps · keyframe {} s · preset {}", o.output_mode, crate::state::encoder_label(&o.encoder), o.rate_control, o.bitrate, o.keyint, o.preset));
    done.push(format!("Recording: {} to {}", o.rec_format, o.rec_path));

    // Audio
    if let Some(r) = num("Audio", "SampleRate") { o.sample_rate = r; }
    if let Some(c) = get("Audio", "ChannelSetup") { o.channels = c; }
    done.push(format!("Audio: {} Hz {}, {} kbps", o.sample_rate, o.channels, o.audio_bitrate));
    done.push("Not copied: stream keys and scenes (add stream keys in the Go Live panel).".into());
    Ok((o, done))
}
