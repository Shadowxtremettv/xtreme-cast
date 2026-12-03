//! Twitch Enhanced Broadcasting ("Dual Format"): Twitch gets your horizontal and vertical canvases in ONE
//! connection, each in several qualities, and picks what each viewer sees (phones get the vertical one).
//!
//! How it works (Twitch's rules for broadcast software, from Amazon IVS's multitrack guide):
//! 1. Ask Twitch what to send (GetClientConfiguration): our hardware and canvases go in; the renditions
//!    (size, frame rate, bitrate, encoder settings, which canvas) and the ingest address come back.
//! 2. One encoder makes every rendition from the two canvases' raw pictures (taken from the running main and
//!    vertical pipelines), with key frames at the same moments on every track. On NVIDIA the scaling runs on
//!    the GPU (CUDA) and NVENC encodes, so the CPU barely notices.
//! 3. Before every key frame, on every track, Twitch needs three small "broadcast performance metrics"
//!    messages (SEI: timestamps, session counters, rendition counters). Our relay adds them to the encoded
//!    stream (FLV) between the encoder and the sender.
//! 4. The sender (FFmpeg, copying) delivers it to Twitch over RTMP as enhanced multitrack FLV: the first track
//!    as normal video packets, the others as multitrack packets with their track number.
//! The stream key is only kept in memory and is never written to the log.
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use serde_json::{json, Value};

pub const CONFIG_URL: &str = "https://ingest.twitch.tv/api/v3/GetClientConfiguration";

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> { m.lock().unwrap_or_else(std::sync::PoisonError::into_inner) }

/// One rendition Twitch asked for.
#[derive(Clone, PartialEq, Debug)]
pub struct Rendition { pub kind: String, pub width: u32, pub height: u32, pub fps: (u32, u32), pub canvas: usize, pub settings: Value }

/// What Twitch told us to send.
#[derive(Clone, PartialEq, Debug)]
pub struct Config { pub url: String, pub renditions: Vec<Rendition>, pub audio_kbps: u32 }

// ---- 1. Asking Twitch ----

/// The request body: who we are, this PC's hardware, and the canvases (output w, h, fps; canvas w, h).
pub fn request_body(key: &str, canvases: &[(u32, u32, u32)], max_tracks: Option<u32>) -> Value {
    let mut prefs = json!({
        "vod_track_audio": false, "composition_gpu_index": 0, "audio_samples_per_sec": 48000, "audio_channels": 2,
        "audio_max_buffering_ms": 960, "audio_fixed_buffering": false,
        "canvases": canvases.iter().map(|(w, h, f)| json!({ "width": w, "height": h, "canvas_width": w, "canvas_height": h, "framerate": { "numerator": f, "denominator": 1 } })).collect::<Vec<_>>(),
    });
    if let Some(m) = max_tracks { prefs["maximum_video_tracks"] = json!(m); }
    json!({
        "service": "IVS", "schema_version": "2025-01-25", "authentication": key,
        "client": { "name": "xtreme-cast", "version": env!("CARGO_PKG_VERSION"), "supported_codecs": ["h264"] },
        "capabilities": capabilities(),
        "preferences": prefs,
    })
}

/// CPU, memory, Windows version and graphics cards, as Twitch's API describes them.
fn capabilities() -> Value {
    let mut sys = sysinfo::System::new();
    sys.refresh_memory();
    let logical = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    let physical = sys.physical_core_count().unwrap_or(logical);
    let (cpu_name, mhz, sysv, gpus) = win_info();
    json!({
        "cpu": { "physical_cores": physical, "logical_cores": logical, "speed": mhz, "name": cpu_name },
        "memory": { "total": sys.total_memory(), "free": sys.available_memory() },
        "gaming_features": Value::Null,
        "system": sysv,
        "gpu": gpus,
    })
}

#[cfg(target_os = "windows")]
fn win_info() -> (Value, Value, Value, Value) {
    use winreg::{enums::HKEY_LOCAL_MACHINE, RegKey};
    let hk = RegKey::predef(HKEY_LOCAL_MACHINE);
    let cpu = hk.open_subkey(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0").ok();
    let cpu_name = cpu.as_ref().and_then(|k| k.get_value::<String, _>("ProcessorNameString").ok()).map(|s| json!(s.trim())).unwrap_or(Value::Null);
    let mhz = cpu.as_ref().and_then(|k| k.get_value::<u32, _>("~MHz").ok()).map(|v| json!(v)).unwrap_or(Value::Null);
    let cv = hk.open_subkey(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion").ok();
    let dword = |n: &str| cv.as_ref().and_then(|k| k.get_value::<u32, _>(n).ok()).unwrap_or(0);
    let text = |n: &str| cv.as_ref().and_then(|k| k.get_value::<String, _>(n).ok()).unwrap_or_default();
    let sysv = json!({
        "version": format!("{}.{}", dword("CurrentMajorVersionNumber"), dword("CurrentMinorVersionNumber")),
        "name": "Windows", "build": text("CurrentBuildNumber").parse::<u32>().unwrap_or(0),
        "release": text("DisplayVersion"), "revision": dword("UBR").to_string(),
        "bits": if cfg!(target_pointer_width = "64") { 64 } else { 32 },
        "arm": cfg!(target_arch = "aarch64"), "armEmulation": false,
    });
    let gpus: Vec<Value> = crate::hw::gpus().into_iter().filter(|g| g.vendor_id != 0x1414).map(|g| json!({
        "model": g.name, "vendor_id": g.vendor_id, "device_id": g.device_id,
        "dedicated_video_memory": g.vram_mb * 1_048_576, "shared_system_memory": 0, "driver_version": g.driver,
    })).collect();
    (cpu_name, mhz, sysv, if gpus.is_empty() { Value::Null } else { json!(gpus) })
}
#[cfg(not(target_os = "windows"))]
fn win_info() -> (Value, Value, Value, Value) { (Value::Null, Value::Null, json!({ "version": "0.0", "name": "Unknown", "build": 0, "release": "", "revision": "0", "bits": 64, "arm": false, "armEmulation": false }), Value::Null) }

/// Plain text from Twitch's HTML status message.
fn strip_html(s: &str) -> String {
    let mut out = String::new(); let mut tag = false;
    for c in s.chars() { match c { '<' => tag = true, '>' => tag = false, _ if !tag => out.push(c), _ => {} } }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Reads Twitch's answer. `user_key` is used if an endpoint gives no token of its own.
pub fn parse_response(v: &Value, user_key: &str) -> Result<Config, String> {
    if let Some(st) = v.get("status") {
        let msg = st["html_en_us"].as_str().map(strip_html).unwrap_or_default();
        if st["result"].as_str() == Some("error") { return Err(if msg.is_empty() { "Twitch didn't accept Enhanced Broadcasting from this PC.".into() } else { format!("Twitch: {msg}") }); }
    }
    let ep = v["ingest_endpoints"].as_array().and_then(|a| a.iter().find(|e| e["protocol"].as_str().map(|p| p.eq_ignore_ascii_case("RTMP")).unwrap_or(false)))
        .ok_or("Twitch didn't send an ingest address.")?;
    let template = ep["url_template"].as_str().ok_or("Twitch didn't send an ingest address.")?;
    let token = ep["authentication"].as_str().filter(|t| !t.is_empty()).unwrap_or(user_key);
    let mut url = template.replace("{stream_key}", token);
    if let Some(id) = v.pointer("/meta/config_id").and_then(Value::as_str).filter(|s| !s.is_empty()) { url.push_str(if url.contains('?') { "&" } else { "?" }); url.push_str("clientConfigId="); url.push_str(id); }
    let renditions: Vec<Rendition> = v["encoder_configurations"].as_array().ok_or("Twitch didn't send any encoder settings.")?.iter().map(|e| {
        let fr = &e["framerate"];
        Rendition {
            kind: e["type"].as_str().unwrap_or("").to_string(),
            width: e["width"].as_u64().unwrap_or(1280) as u32 & !1, height: e["height"].as_u64().unwrap_or(720) as u32 & !1,
            fps: (fr["numerator"].as_u64().unwrap_or(30) as u32, fr["denominator"].as_u64().unwrap_or(1).max(1) as u32),
            canvas: e["canvas_index"].as_u64().unwrap_or(0) as usize,
            settings: e["settings"].clone(),
        }
    }).collect();
    if renditions.is_empty() { return Err("Twitch didn't send any encoder settings.".into()); }
    if renditions.iter().any(|r| r.canvas > 1) { return Err("Twitch asked for a canvas Xtreme Cast doesn't have.".into()); }
    let audio_kbps = v.pointer("/audio_configurations/live/0/settings/bitrate").and_then(Value::as_u64).unwrap_or(160) as u32;
    Ok(Config { url, renditions, audio_kbps: audio_kbps.clamp(64, 320) })
}

/// Asks Twitch what to send for these canvases. Blocking (a few seconds at most).
pub fn configure(key: &str, canvases: &[(u32, u32, u32)], max_tracks: Option<u32>) -> Result<Config, String> {
    let body = request_body(key, canvases, max_tracks).to_string();
    let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(8)).timeout_read(Duration::from_secs(10)).build();
    let resp = match agent.post(CONFIG_URL).set("Content-Type", "application/json").send_string(&body) {
        Ok(r) => r,
        Err(ureq::Error::Status(code, r)) => {
            let text = r.into_string().unwrap_or_default();
            let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
            return Err(match parse_response(&v, key) { Err(e) => e, Ok(_) => format!("Twitch's Enhanced Broadcasting answered {code}.") });
        }
        Err(_) => return Err("Couldn't reach Twitch to set up Enhanced Broadcasting (check your internet).".into()),
    };
    let v: Value = resp.into_string().ok().and_then(|t| serde_json::from_str(&t).ok()).ok_or("Twitch's answer wasn't readable.")?;
    parse_response(&v, key)
}

// ---- 2. The encoder ----

/// FFmpeg encoder for Twitch's encoder type ("obs_nvenc_h264_tex", "jim_nvenc", "obs_x264"…).
pub fn codec_for(kind: &str) -> &'static str {
    let k = kind.to_lowercase();
    if k.contains("nvenc") { "h264_nvenc" }
    else if k.contains("amf") || k.contains("amd") { "h264_amf" }
    else if k.contains("qsv") || k.contains("quicksync") { "h264_qsv" }
    else { "libx264" }
}

/// Encoder arguments for output video stream `j` from Twitch's settings for it (CBR, as Twitch asks), with
/// `fill` (engine::cbr_fill) so a still picture doesn't drop the bitrate out.
fn rendition_args(j: usize, codec: &str, r: &Rendition, fill: &[(&str, &str)]) -> Vec<String> {
    let s = &r.settings;
    let num = |k: &str| s[k].as_u64();
    let txt = |k: &str| s[k].as_str().unwrap_or("").to_string();
    let kb = num("bitrate").unwrap_or(2500).max(200);
    let keyint = num("keyint_sec").filter(|v| *v > 0).unwrap_or(2).min(10);
    let fps = r.fps.0 as f64 / r.fps.1 as f64;
    let g = ((keyint as f64) * fps).round().max(1.0) as u64;
    let profile = match txt("profile").as_str() { "baseline" => "baseline", "main" => "main", _ => "high" };
    let bf = num("bf").unwrap_or(2).min(4);
    let v = |o: &str| format!("-{o}:v:{j}");
    let mut a: Vec<String> = vec![v("c"), codec.into(), v("b"), format!("{kb}k"), v("maxrate"), format!("{kb}k"), v("bufsize"), format!("{kb}k"),
        v("g"), g.to_string(), v("profile"), profile.into(),
        // Key frames at exactly the same moments on every track (Twitch checks this).
        v("force_key_frames"), format!("expr:gte(t,n_forced*{keyint})")];
    let mut push = |k: &str, val: String| { a.push(v(k)); a.push(val); };
    match codec {
        "h264_nvenc" => {
            let p = txt("preset").to_lowercase();
            push("preset", if matches!(p.as_str(), "p1" | "p2" | "p3" | "p4" | "p5" | "p6" | "p7") { p } else { "p5".into() });
            push("tune", match txt("tune").as_str() { "ll" => "ll", "ull" => "ull", _ => "hq" }.into());
            push("rc", "cbr".into());
            push("bf", bf.to_string());
            push("multipass", match txt("multipass").as_str() { "fullres" => "fullres", "disabled" => "disabled", _ => "qres" }.into());
            if s["lookahead"].as_bool().unwrap_or(false) {
                let depth = txt("opts").split_whitespace().find_map(|o| o.strip_prefix("lookaheadDepth=")).and_then(|d| d.parse::<u32>().ok()).unwrap_or(8);
                push("rc-lookahead", depth.to_string());
            }
            if s["adaptive_quantization"].as_bool().or(s["psycho_aq"].as_bool()).unwrap_or(false) { push("spatial-aq", "1".into()); }
            push("forced-idr", "1".into());
            push("no-scenecut", "1".into());
        }
        "h264_amf" => {
            push("usage", "lowlatency".into());
            push("quality", match txt("preset").as_str() { "quality" => "quality", "speed" => "speed", _ => "balanced" }.into());
            push("rc", "cbr".into());
            push("bf", bf.to_string());
        }
        "h264_qsv" => { push("preset", "medium".into()); }
        _ => {
            let x = ["ultrafast", "superfast", "veryfast", "faster", "fast", "medium", "slow", "slower", "veryslow"];
            let p = txt("preset");
            push("preset", if x.contains(&p.as_str()) { p } else { "veryfast".into() });
            push("bf", bf.to_string());
            push("sc_threshold", "0".into());
        }
    }
    for (k, val) in fill { a.push(v(k)); a.push(val.to_string()); }
    a
}

/// The whole encoder command: inputs (main raw, vertical raw, audio), every rendition, FLV out.
pub fn encoder_args(cfg: &Config, canvases: &[(u32, u32, u32); 2], ports: (u16, u16, u16, u16), cuda: bool, codecs: &[&'static str], fills: &[Vec<(&'static str, &'static str)>]) -> Vec<String> {
    let (p0, p1, pa, pout) = ports;
    let mut a: Vec<String> = ["-hide_banner", "-loglevel", "warning", "-stats_period", "1", "-progress", "pipe:1"].iter().map(|s| s.to_string()).collect();
    if cuda { a.extend(["-init_hw_device", "cuda=cu", "-filter_hw_device", "cu"].iter().map(|s| s.to_string())); }
    for (i, port) in [p0, p1].iter().enumerate() {
        let (w, h, f) = canvases[i];
        a.extend(crate::engine::raw_video_input(w, h, f, *port));
    }
    a.extend(["-f", "s16le", "-ar", "48000", "-ac", "2", "-thread_queue_size", "256", "-i", &format!("tcp://127.0.0.1:{pa}")].iter().map(|s| s.to_string()));
    // Each canvas is split into its renditions: frame rate first (cheaper), then size.
    let mut graph: Vec<String> = vec![];
    let mut label = vec![String::new(); cfg.renditions.len()];
    for c in 0..2usize {
        let mine: Vec<usize> = cfg.renditions.iter().enumerate().filter(|(_, r)| r.canvas == c).map(|(j, _)| j).collect();
        if mine.is_empty() { graph.push(format!("[{c}:v]nullsink")); continue; }
        let up = if cuda { "hwupload_cuda," } else { "" };
        let outs: String = mine.iter().map(|j| format!("[c{c}s{j}]")).collect();
        graph.push(format!("[{c}:v]{up}split={}{outs}", mine.len()));
        for j in mine {
            let r = &cfg.renditions[j];
            let scale = if cuda { format!("scale_cuda=w={}:h={}:interp_algo=bicubic", r.width, r.height) } else { format!("scale={}:{}:flags=bicubic,format=yuv420p", r.width, r.height) };
            graph.push(format!("[c{c}s{j}]fps={}/{},{scale}[v{j}]", r.fps.0, r.fps.1));
            label[j] = format!("[v{j}]");
        }
    }
    a.push("-filter_complex".into()); a.push(graph.join(";"));
    for (j, r) in cfg.renditions.iter().enumerate() {
        a.push("-map".into()); a.push(label[j].clone());
        a.extend(rendition_args(j, codecs[j], r, fills.get(j).map(Vec::as_slice).unwrap_or(&[])));
    }
    a.extend(["-map", "2:a"].iter().map(|s| s.to_string()));
    a.extend(["-c:a", "aac", "-b:a", &format!("{}k", cfg.audio_kbps), "-ar", "48000", "-ac", "2"].iter().map(|s| s.to_string()));
    a.extend(["-flvflags", "no_duration_filesize", "-f", "flv", &format!("tcp://127.0.0.1:{pout}")].iter().map(|s| s.to_string()));
    a
}

// ---- 3. Broadcast performance metrics (SEI) ----

const UUID_TS: [u8; 16] = [0x0a, 0xec, 0xff, 0xe7, 0x52, 0x72, 0x4e, 0x2f, 0xa6, 0x2f, 0xd1, 0x9c, 0xd6, 0x1a, 0x93, 0xb5];
const UUID_SM: [u8; 16] = [0xca, 0x60, 0xe7, 0x1c, 0x6a, 0x8b, 0x43, 0x88, 0xa3, 0x77, 0x15, 0x1d, 0xf7, 0xbf, 0x8a, 0xc2];
const UUID_ERM: [u8; 16] = [0xf1, 0xfb, 0xc1, 0xd5, 0x10, 0x1e, 0x4f, 0xb5, 0xa6, 0x1e, 0xb8, 0xce, 0x3c, 0x07, 0xb8, 0xc0];
const TS_RFC3339: u8 = 1;
const EV_CTS: u8 = 1;
const EV_PIR: u8 = 4;

/// "2024-05-31T12:26:03.591Z" (UTC, milliseconds) for a time since the Unix epoch.
pub fn rfc3339(since_epoch: Duration) -> String {
    let secs = since_epoch.as_secs() as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z", rem / 3600, rem / 60 % 60, rem % 60, since_epoch.subsec_millis())
}

/// An H.264 SEI NAL unit (type 6) holding one user_data_unregistered message (payload type 5).
pub fn sei_nal(uuid: &[u8; 16], body: &[u8]) -> Vec<u8> {
    let mut rbsp = vec![5u8];
    let mut size = 16 + body.len();
    while size >= 255 { rbsp.push(0xff); size -= 255; }
    rbsp.push(size as u8);
    rbsp.extend_from_slice(uuid);
    rbsp.extend_from_slice(body);
    rbsp.push(0x80);   // rbsp_trailing_bits
    // Emulation prevention: never three bytes 00 00 0x (x ≤ 3) in a row inside a NAL unit.
    let mut out = vec![0x06u8];
    let mut zeros = 0;
    for b in rbsp {
        if zeros >= 2 && b <= 3 { out.push(3); zeros = 0; }
        out.push(b);
        zeros = if b == 0 { zeros + 1 } else { 0 };
    }
    out
}

fn ts_entry(out: &mut Vec<u8>, event: u8, when: &str) { out.push(TS_RFC3339); out.push(event); out.extend_from_slice(when.as_bytes()); out.push(0); }

/// The three messages for one key frame on one track: TS, SM (session counters), ERM (this rendition).
pub fn bpm_seis(when: &str, sm: [u32; 4], erm: [u32; 3]) -> [Vec<u8>; 3] {
    let mut ts = vec![0x01u8]; ts_entry(&mut ts, EV_CTS, when); ts_entry(&mut ts, EV_PIR, when);
    let mut s = vec![0x00u8]; ts_entry(&mut s, EV_PIR, when); s.push(0x03);
    for (i, v) in sm.iter().enumerate() { s.push(i as u8 + 1); s.extend_from_slice(&v.to_be_bytes()); }
    let mut e = vec![0x00u8]; ts_entry(&mut e, EV_PIR, when); e.push(0x02);
    for (i, v) in erm.iter().enumerate() { e.push(i as u8 + 1); e.extend_from_slice(&v.to_be_bytes()); }
    [sei_nal(&UUID_TS, &ts), sei_nal(&UUID_SM, &s), sei_nal(&UUID_ERM, &e)]
}

/// Adds the metrics to every key frame of every video track in an FLV stream, counting frames as it goes.
pub struct Injector {
    /// Per track: (canvas frame rate ÷ track frame rate) for the "frames into the rendition" counter.
    ratio: HashMap<u8, f64>,
    nal_len: HashMap<u8, usize>,
    frames_since: HashMap<u8, u32>,
    seen_key: HashMap<u8, bool>,
    session_rendered: u64, session_output: u64,
    sm_ref: HashMap<u8, (u64, u64)>,
    pub inserted: u64,
}

impl Injector {
    pub fn new(ratios: Vec<f64>) -> Self {
        Injector { ratio: ratios.into_iter().enumerate().map(|(i, r)| (i as u8, r.max(1.0))).collect(), nal_len: HashMap::new(), frames_since: HashMap::new(), seen_key: HashMap::new(), session_rendered: 0, session_output: 0, sm_ref: HashMap::new(), inserted: 0 }
    }

    /// One FLV video tag's data (changed in place if it's a key frame).
    pub fn video_tag(&mut self, d: &mut Vec<u8>, now: &str) {
        if d.is_empty() { return; }
        let b0 = d[0];
        // (track, packet type: 0 config / 1 frames, key frame?, where the NAL units start, where avcC starts)
        let (track, pkt, key, nal_at, cfg_at) = if b0 & 0x80 == 0 {
            if b0 & 0x0f != 7 || d.len() < 5 { return; }   // legacy, H.264 only
            let pkt = d[1];
            (0u8, if pkt == 0 { 0 } else if pkt == 1 { 1 } else { 9 }, (b0 >> 4) == 1, 5usize, 5usize)
        } else {
            let ft = (b0 >> 4) & 7;
            let pt = b0 & 0x0f;
            if pt == 6 {
                if d.len() < 7 || d[1] >> 4 != 0 { return; }   // only "one track" multitrack packets (what FFmpeg writes)
                let ipt = d[1] & 0x0f;
                let t = d[6];
                match ipt { 0 => (t, 0, ft == 1, 0, 7), 1 => (t, 1, ft == 1, 10, 0), 3 => (t, 1, ft == 1, 7, 0), _ => return }
            } else {
                match pt { 0 => (0, 0, ft == 1, 0, 5), 1 => (0, 1, ft == 1, 8, 0), 3 => (0, 1, ft == 1, 5, 0), _ => return }
            }
        };
        if pkt == 0 {
            // avcC: lengthSizeMinusOne in byte 4.
            if let Some(b) = d.get(cfg_at + 4) { self.nal_len.insert(track, (*b as usize & 3) + 1); }
            return;
        }
        if pkt != 1 { return; }
        *self.frames_since.entry(track).or_insert(0) += 1;
        self.session_output += 1;
        if track == 0 { self.session_rendered += 1; }
        if !key || nal_at > d.len() { return; }
        // Counters since this track's last key frame (all zero for the first one).
        let first = !self.seen_key.get(&track).copied().unwrap_or(false);
        self.seen_key.insert(track, true);
        let out = self.frames_since.insert(track, 0).unwrap_or(0).saturating_sub(1);   // this key frame starts the next segment
        let (rr, ro) = self.sm_ref.insert(track, (self.session_rendered, self.session_output)).unwrap_or((self.session_rendered, self.session_output));
        let (sm, erm) = if first { ([0; 4], [0; 3]) } else {
            let input = (out as f64 * self.ratio.get(&track).copied().unwrap_or(1.0)).round() as u32;
            ([(self.session_rendered - rr) as u32, 0, 0, (self.session_output - ro) as u32], [input, input.saturating_sub(out), out])
        };
        self.frames_since.insert(track, 1);   // the key frame itself starts the next segment
        let len = self.nal_len.get(&track).copied().unwrap_or(4);
        // Insert just before the IDR slice (after any SPS / PPS / AUD in the same frame).
        let mut p = nal_at;
        let mut at = None;
        while p + len <= d.len() {
            let n = d[p..p + len].iter().fold(0usize, |a, b| (a << 8) | *b as usize);
            if p + len >= d.len() { break; }
            if d[p + len] & 0x1f == 5 { at = Some(p); break; }
            p += len + n;
        }
        let at = at.unwrap_or(nal_at);
        let mut ins = vec![];
        for nal in bpm_seis(now, sm, erm) {
            let n = nal.len();
            for i in (0..len).rev() { ins.push(((n >> (8 * i)) & 0xff) as u8); }
            ins.extend(nal);
        }
        d.splice(at..at, ins);
        self.inserted += 1;
    }
}

/// Copies an FLV stream from `input` to `output`, adding the metrics to every key frame.
pub fn relay(mut input: impl Read, mut output: impl Write, inj: &mut Injector, stop: &AtomicBool) -> std::io::Result<()> {
    let mut head = [0u8; 13];
    input.read_exact(&mut head)?;
    output.write_all(&head)?;
    let mut th = [0u8; 11];
    let mut tail = [0u8; 4];
    while !stop.load(Ordering::Relaxed) {
        if input.read_exact(&mut th).is_err() { break; }
        let size = ((th[1] as usize) << 16) | ((th[2] as usize) << 8) | th[3] as usize;
        let mut d = vec![0u8; size];
        input.read_exact(&mut d)?;
        input.read_exact(&mut tail)?;
        if th[0] == 9 {
            let now = rfc3339(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default());
            inj.video_tag(&mut d, &now);
        }
        let n = d.len();
        th[1] = (n >> 16) as u8; th[2] = (n >> 8) as u8; th[3] = n as u8;
        output.write_all(&th)?;
        output.write_all(&d)?;
        output.write_all(&((n + 11) as u32).to_be_bytes())?;
        // Pass every packet on right away (a still scene makes very little data; never sit on it).
        output.flush()?;
    }
    output.flush()
}

// ---- 4. Running it ----

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Status { pub state: crate::engine::State, pub fps: f64, pub kbps: f64, pub frames: u64, pub dropped: u64, pub tracks: usize, pub problem: String }

fn status_cell() -> &'static Mutex<Status> { static S: OnceLock<Mutex<Status>> = OnceLock::new(); S.get_or_init(Default::default) }
pub fn status() -> Status { lock(status_cell()).clone() }
fn set_status(f: impl FnOnce(&mut Status)) { f(&mut lock(status_cell())) }

struct Run { stop: Arc<AtomicBool>, encoder: Child, sender: Arc<Mutex<Option<Child>>> }
fn run_cell() -> &'static Mutex<Option<Run>> { static R: OnceLock<Mutex<Option<Run>>> = OnceLock::new(); R.get_or_init(Default::default) }
pub fn is_running() -> bool { lock(run_cell()).is_some() }

/// Can this PC scale on the GPU with CUDA (NVIDIA)? Checked once.
fn cuda_works(ff: &std::path::PathBuf) -> bool {
    static OK: OnceLock<bool> = OnceLock::new();
    *OK.get_or_init(|| crate::engine::cmd(ff).args(["-hide_banner", "-loglevel", "error", "-init_hw_device", "cuda=cu", "-filter_hw_device", "cu", "-f", "lavfi", "-i", "color=c=black:s=320x180:r=10", "-frames:v", "2", "-vf", "hwupload_cuda,scale_cuda=w=160:h=90", "-c:v", "h264_nvenc", "-f", "null", "-"])
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().map(|s| s.success()).unwrap_or(false))
}

/// Starts Enhanced Broadcasting to Twitch. The main (0) and vertical (1) pipelines must be running; their
/// raw pictures (`canvases`: w, h, fps of each) and the mixer feed this encoder.
pub fn start(cfg: Config, canvases: [(u32, u32, u32); 2]) -> Result<(), String> {
    if is_running() { return Ok(()); }
    let ff = crate::engine::ffmpeg().ok_or("The streaming engine isn't installed.")?;
    // Encoders Twitch asked for, or the closest that works here.
    let mut codecs: Vec<&'static str> = vec![];
    for r in &cfg.renditions {
        let want = codec_for(&r.kind);
        let got = if crate::engine::encoder_ok(&ff, want) { want } else { return Err(format!("Twitch asked for {} encoding, which this PC can't do. Enhanced Broadcasting needs a supported graphics card (NVIDIA works best).", match want { "h264_nvenc" => "NVIDIA NVENC", "h264_amf" => "AMD", "h264_qsv" => "Intel Quick Sync", _ => "x264" })); };
        codecs.push(got);
    }
    let cuda = codecs.iter().all(|c| *c == "h264_nvenc") && cuda_works(&ff);
    let bind = || std::net::TcpListener::bind("127.0.0.1:0").map_err(|e| format!("Couldn't start: {e}"));
    let (l0, l1, la, lo) = (bind()?, bind()?, bind()?, bind()?);
    let port = |l: &std::net::TcpListener| l.local_addr().map(|a| a.port()).unwrap_or(0);
    let fills: Vec<_> = codecs.iter().map(|c| crate::engine::cbr_fill(&ff, c)).collect();
    let args = encoder_args(&cfg, &canvases, (port(&l0), port(&l1), port(&la), port(&lo)), cuda, &codecs, &fills);
    crate::engine::log(&format!("enhanced broadcasting: {} tracks, {}", cfg.renditions.len(), if cuda { "GPU scaling" } else { "CPU scaling" }));
    set_status(|s| *s = Status { state: crate::engine::State::Starting, tracks: cfg.renditions.len(), ..Default::default() });
    let stop = Arc::new(AtomicBool::new(false));
    // Raw pictures and sound in (the encoder connects to these).
    for (inst, l) in [(0usize, l0), (1usize, l1)] {
        let stop = stop.clone();
        let _ = std::thread::Builder::new().name("eb-raw".into()).spawn(move || { if let Ok((s, _)) = l.accept() { let _ = s.set_nodelay(true); crate::engine::add_raw_sink(inst, Box::new(s), stop); } });
    }
    { let stop = stop.clone(); let _ = std::thread::Builder::new().name("eb-audio".into()).spawn(move || { if let Ok((s, _)) = la.accept() { let _ = s.set_nodelay(true); crate::audio::engine().add_sink(Box::new(s), stop); } }); }
    let mut enc = crate::engine::cmd(&ff).args(&args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| format!("Couldn't start the Twitch encoder: {e}"))?;
    crate::engine::adopt(&enc);
    if let Some(out) = enc.stdout.take() {
        let _ = std::thread::Builder::new().name("eb-progress".into()).spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                let Some((k, v)) = line.split_once('=') else { continue };
                let v = v.trim();
                set_status(|s| match k { "fps" => s.fps = v.parse().unwrap_or(s.fps), "drop_frames" => s.dropped = v.parse().unwrap_or(s.dropped), "frame" => s.frames = v.parse().unwrap_or(s.frames), _ => {} });
            }
        });
    }
    if let Some(err) = enc.stderr.take() { let _ = std::thread::Builder::new().name("eb-enc-log".into()).spawn(move || { for l in BufReader::new(err).lines().map_while(Result::ok) { crate::engine::log(&format!("twitch encoder: {l}")); } }); }
    // Sender: copies the finished stream to Twitch.
    let url = cfg.url.clone();
    let sender: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));
    let ratios: Vec<f64> = cfg.renditions.iter().map(|r| canvases[r.canvas].2 as f64 / (r.fps.0 as f64 / r.fps.1 as f64)).collect();
    {
        let (stop, sender, ff) = (stop.clone(), sender.clone(), ff.clone());
        let _ = std::thread::Builder::new().name("eb-relay".into()).spawn(move || {
            let Ok((sock, _)) = lo.accept() else { return };
            let child = crate::engine::cmd(&ff).args(["-hide_banner", "-loglevel", "warning", "-stats_period", "1", "-progress", "pipe:1", "-probesize", "5000000", "-analyzeduration", "2000000",
                "-f", "flv", "-i", "pipe:0", "-map", "0", "-c", "copy", "-flvflags", "no_duration_filesize", "-f", "flv", &url])
                .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
            let Ok(mut child) = child else { set_status(|s| s.state = crate::engine::State::Failed("Couldn't start sending to Twitch.".into())); return };
            crate::engine::adopt(&child);
            let input = child.stdin.take();
            if let Some(out) = child.stdout.take() {
                let _ = std::thread::Builder::new().name("eb-send-progress".into()).spawn(move || {
                    let mut last: Option<(u64, Instant)> = None;
                    for line in BufReader::new(out).lines().map_while(Result::ok) {
                        if std::env::var_os("XC_EB_DEBUG").is_some() { crate::engine::log(&format!("sender progress: {line}")); }
                        let Some((k, v)) = line.split_once('=') else { continue };
                        if k == "total_size" { if let Ok(n) = v.trim().parse::<u64>() { let now = Instant::now(); if let Some((p, t)) = last { let dt = now.duration_since(t).as_secs_f64(); if dt > 0.3 && n >= p { set_status(|s| s.kbps = ((n - p) as f64 * 8.0 / 1000.0 / dt).round()); } } last = Some((n, now)); } }
                        if k == "progress" && v.trim() == "continue" { set_status(|s| if s.frames > 0 && s.state == crate::engine::State::Starting { s.state = crate::engine::State::Live; }); }
                    }
                });
            }
            if let Some(err) = child.stderr.take() {
                let _ = std::thread::Builder::new().name("eb-send-log".into()).spawn(move || {
                    for l in BufReader::new(err).lines().map_while(Result::ok) {
                        // Never log the address (it carries the stream key).
                        let low = l.to_lowercase();
                        if std::env::var_os("XC_EB_DEBUG").is_some() { crate::engine::log(&format!("sender stderr: {l}")); }
                        let safe = if low.contains("rtmp://") || low.contains("rtmps://") { "twitch sender: (connection message)".to_string() } else { format!("twitch sender: {l}") };
                        crate::engine::log(&safe);
                        if low.contains("error") || low.contains("refused") || low.contains("failed") || low.contains("broken pipe") || low.contains("end of file") {
                            let why = if low.contains("refused") || low.contains("timed out") || low.contains("-10061") || low.contains("-138") { "couldn't connect to Twitch (check your internet)" } else { "Twitch closed the connection (a wrong or expired stream key, or settings Twitch didn't accept)" };
                            set_status(|s| if s.problem.is_empty() { s.problem = why.into(); });
                        }
                    }
                });
            }
            *lock(&sender) = Some(child);
            let Some(input) = input else { return };
            let mut inj = Injector::new(ratios);
            let _ = relay(BufReader::new(sock), std::io::BufWriter::with_capacity(64 * 1024, input), &mut inj, &stop);
            crate::engine::log(&format!("enhanced broadcasting: metrics added to {} key frames", inj.inserted));
        });
    }
    *lock(run_cell()) = Some(Run { stop: stop.clone(), encoder: enc, sender: sender.clone() });
    // Watchdog: if the encoder or the sender ends by itself, say why.
    let _ = std::thread::Builder::new().name("eb-watch".into()).spawn(move || loop {
        std::thread::sleep(Duration::from_millis(500));
        let mut g = lock(run_cell());
        let Some(r) = g.as_mut() else { return };
        let enc_done = matches!(r.encoder.try_wait(), Ok(Some(_)));
        let send_done = lock(&r.sender).as_mut().map(|c| matches!(c.try_wait(), Ok(Some(_)))).unwrap_or(false);
        if enc_done || send_done {
            r.stop.store(true, Ordering::Relaxed);
            let _ = r.encoder.kill();
            if let Some(mut c) = lock(&r.sender).take() { let _ = c.kill(); }
            *g = None;
            let p = status().problem;
            let why = if !p.is_empty() { format!("Twitch: {p}.") } else { format!("The Twitch stream stopped: {}", crate::engine::log_tail(3).join(" · ")) };
            set_status(|s| s.state = crate::engine::State::Failed(why));
            return;
        }
    });
    Ok(())
}

/// Ends the Twitch stream cleanly (the encoder finishes, the sender sends what's left).
pub fn stop() {
    let r = lock(run_cell()).take();
    // Not running (or it already failed): clear the old status so it doesn't show on the next stream.
    let Some(mut r) = r else { set_status(|s| *s = Status::default()); return };
    set_status(|s| s.state = crate::engine::State::Stopping);
    if let Some(mut i) = r.encoder.stdin.take() { let _ = i.write_all(b"q"); }
    let until = Instant::now() + Duration::from_secs(5);
    while Instant::now() < until { if let Ok(Some(_)) = r.encoder.try_wait() { break; } std::thread::sleep(Duration::from_millis(100)); }
    r.stop.store(true, Ordering::Relaxed);
    let _ = r.encoder.kill();
    let _ = r.encoder.wait();
    let until = Instant::now() + Duration::from_secs(3);
    loop {
        let done = lock(&r.sender).as_mut().map(|c| matches!(c.try_wait(), Ok(Some(_)))).unwrap_or(true);
        if done || Instant::now() > until { break; }
        std::thread::sleep(Duration::from_millis(100));
    }
    if let Some(mut c) = lock(&r.sender).take() { let _ = c.kill(); let _ = c.wait(); }
    set_status(|s| { s.state = crate::engine::State::Idle; s.fps = 0.0; s.kbps = 0.0; });
}
