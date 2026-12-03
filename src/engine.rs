//! The streaming engine (Windows): real capture, compositing, encoding and RTMP output, outside the
//! browser. Built on FFmpeg (a separate program, ffmpeg.exe):
//!
//!   compositor ffmpeg ──raw frames──▶ this app ──steady frames──▶ encoder ffmpeg ──▶ Twitch / Kick / YouTube
//!   (captures the program scene:        (keeps the stream steady       (hardware H.264: NVENC, AMD,   (+ recording)
//!    screen, windows, cameras,           while scenes change)            Intel, or Windows' own)
//!    colors, text, placed and keyed)    mixer audio (audio.rs) ────────▶
//!
//! Only the program scene is composited. Switching scenes restarts the compositor (about half a second);
//! the encoder and the connections to the platforms stay up the whole time, repeating the last frame meanwhile.
//! Web content (Atlas widgets, browser sources, lower thirds, slide shows, Live2D, AI background) comes from the
//! hidden overlay browser (overlay.rs); Spout2 / NDI video from feeds.rs. Both arrive as picture streams.
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use crate::state::{DestState, Platform};

// ---- What to stream ----

#[derive(Clone, PartialEq, Debug)]
pub enum LayerKind {
    /// A whole monitor (0 = main).
    Display(u32),
    /// One window, by its title.
    Window(String),
    /// A camera or capture card (DirectShow name, and OBS's resolution / frame rate if it set its own).
    Camera(CamSpec),
    /// A solid color (#rrggbb).
    Color(String),
    /// Text in a font, size (px at 1080p) and color.
    Text { text: String, font: String, size: f64, color: String },
    /// A picture (GIFs play).
    Image(String),
    /// Pictures that change every N seconds, looping.
    Slides(Vec<String>, f64),
    /// A video file or URL (video only for now), looping or not.
    Media(String, bool),
    /// A web page drawn by the overlay browser (overlay.rs): widgets, browser sources, lower thirds.
    Web(crate::overlay::PageSpec),
    /// Live video from another app: Spout2 or NDI (feeds.rs), with transparency.
    Feed(crate::feeds::FeedSpec),
    /// Game Capture: one game by its program (Windows Graphics Capture), or None = any full-screen game.
    Game(Option<String>),
}

#[derive(Clone, PartialEq, Debug)]
pub struct Layer { pub kind: LayerKind, pub x: f64, pub y: f64, pub w: f64, pub h: f64, pub rot: f64, pub opacity: f64, pub chroma: Option<(String, f64)>, pub crop: [f64; 4], pub flip: [bool; 2] }

/// A scene as the engine sees it: background + layers, bottom first, in canvas pixels.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Layout { pub canvas: (f64, f64), pub background: String, pub layers: Vec<Layer>, pub skipped: Vec<String>,
    /// Browser pages to keep running while they're not on screen (OBS's default: not shut down when hidden).
    pub keep: Vec<crate::overlay::PageSpec> }

#[derive(Clone, PartialEq, Debug)]
pub struct Output { pub platform: Option<Platform>, pub url: String }

/// The encoder options from Settings → Output (Advanced). Empty values mean "the usual for live streaming".
#[derive(Clone, PartialEq, Debug, Default)]
pub struct EncOpts {
    pub preset: String, pub profile: String, pub bframes: Option<u32>, pub rate_control: String, pub tuning: String,
    pub lookahead: bool, pub psycho: bool,
    /// "Hybrid MP4" | "MKV" | "MP4" | "MOV" ("" = MKV).
    pub rec_format: String,
    /// "Same as stream" (or "") | "High Quality…" | "Indistinguishable…" | "Lossless…".
    pub rec_quality: String,
    /// Phone app: stream from the front (selfie) camera instead of the back one.
    pub front_camera: bool,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Plan {
    pub width: u32, pub height: u32, pub fps: u32,
    pub encoder: String, pub bitrate: u32, pub audio_bitrate: u32, pub keyint_secs: u32,
    /// Settings → Output: preset, profile, B-frames, rate control, tuning; recording format and quality.
    pub opts: EncOpts,
    /// Only make the pictures (for Twitch Enhanced Broadcasting, which encodes them itself): no encoder.
    pub relay_only: bool,
    pub outputs: Vec<Output>,
    pub record: Option<PathBuf>,
}

// ---- Status, read by the app ----

#[derive(Clone, PartialEq, Debug, Default)]
pub enum State { #[default] Idle, Starting, Live, Stopping, Failed(String) }

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Status {
    pub state: State,
    pub fps: f64, pub kbps: f64, pub frames: u64, pub dropped: u64,
    pub encoder: String,
    /// Per platform: connecting / live / error (with the reason).
    pub dests: Vec<(Platform, DestState, String)>,
    pub note: String,
}

/// Pipeline 0 = the main (horizontal) stream, 1 = the vertical stream.
fn status_cell(inst: usize) -> &'static Mutex<Status> { static S: OnceLock<[Mutex<Status>; 2]> = OnceLock::new(); &S.get_or_init(|| [Mutex::new(Status::default()), Mutex::new(Status::default())])[inst.min(1)] }
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> { m.lock().unwrap_or_else(std::sync::PoisonError::into_inner) }
pub fn status() -> Status { status_at(0) }
pub fn status_at(inst: usize) -> Status {
    #[cfg(target_os = "android")]
    if inst == 0 { return crate::mobile_live::status(); }
    lock(status_cell(inst)).clone()
}
fn set_status_at(inst: usize, f: impl FnOnce(&mut Status)) { f(&mut lock(status_cell(inst))) }

/// Last lines FFmpeg printed (for "details" when something fails).
fn log_cell() -> &'static Mutex<VecDeque<String>> { static L: OnceLock<Mutex<VecDeque<String>>> = OnceLock::new(); L.get_or_init(|| Mutex::new(VecDeque::new())) }
pub(crate) fn log(line: &str) {
    let mut l = lock(log_cell());
    l.push_back(line.chars().take(400).collect());
    while l.len() > 80 { l.pop_front(); }
}
pub fn log_tail(n: usize) -> Vec<String> { let l = lock(log_cell()); l.iter().rev().take(n).rev().cloned().collect() }

// ---- FFmpeg ----

/// Where ffmpeg.exe is: XTREME_FFMPEG, next to the app, the app's engine folder, C:\ffmpeg\bin, or PATH.
pub fn ffmpeg() -> Option<PathBuf> {
    let mut c: Vec<PathBuf> = vec![];
    if let Some(p) = std::env::var_os("XTREME_FFMPEG") { c.push(PathBuf::from(p)); }
    if let Ok(exe) = std::env::current_exe() { if let Some(d) = exe.parent() { c.push(d.join("ffmpeg.exe")); c.push(d.join("engine").join("ffmpeg.exe")); } }
    if let Some(a) = std::env::var_os("APPDATA") { c.push(PathBuf::from(a).join("Xtreme Cast").join("engine").join("ffmpeg.exe")); }
    c.push(PathBuf::from(r"C:\ffmpeg\bin\ffmpeg.exe"));
    if let Some(path) = std::env::var_os("PATH") { for d in std::env::split_paths(&path) { c.push(d.join("ffmpeg.exe")); } }
    c.into_iter().find(|p| p.is_file())
}

/// Is the streaming engine on this PC? Looked up at most every 3 seconds (cheap enough for every redraw).
pub fn have_engine() -> bool {
    static LAST: OnceLock<Mutex<Option<(Instant, bool)>>> = OnceLock::new();
    let mut g = lock(LAST.get_or_init(Default::default));
    if let Some((t, v)) = *g { if t.elapsed() < Duration::from_secs(3) { return v; } }
    let v = ffmpeg().is_some();
    *g = Some((Instant::now(), v));
    v
}

/// The engine download started from the editor ("Get it now", for the real preview before ever going live):
/// None = not started; Some((percent, None)) = downloading; Some((_, Some(error))) = it failed.
fn fetch_cell() -> &'static Mutex<Option<(u8, Option<String>)>> { static F: OnceLock<Mutex<Option<(u8, Option<String>)>>> = OnceLock::new(); F.get_or_init(Default::default) }
pub fn engine_fetch_state() -> Option<(u8, Option<String>)> { lock(fetch_cell()).clone() }
pub fn engine_fetch_start() {
    {
        let mut g = lock(fetch_cell());
        if matches!(*g, Some((_, None))) { return; }   // already downloading
        *g = Some((0, None));
    }
    std::thread::Builder::new().name("engine-fetch".into()).spawn(|| {
        let r = download_engine(|p| { if let Some(s) = lock(fetch_cell()).as_mut() { s.0 = p; } });
        *lock(fetch_cell()) = match r { Ok(_) => None, Err(e) => Some((0, Some(e))) };
    }).ok();
}

/// The streaming engine isn't on this PC yet: download it once from Atlas (FFmpeg, gzip-compressed, about 80 MB),
/// check it's signed with the Atlas update key, and unpack it to %APPDATA%\Xtreme Cast\engine\ffmpeg.exe.
/// `progress` gets 0–100. FFmpeg is GPL software (https://ffmpeg.org); the license sits next to it.
#[cfg(not(target_os = "android"))]
pub fn download_engine(progress: impl Fn(u8)) -> Result<PathBuf, String> {
    use sha2::{Digest, Sha256};
    const LATEST: &str = "https://app.innovativeatlas.pro/downloads/xtreme-cast/latest.json";
    const BASE: &str = "https://app.innovativeatlas.pro/downloads/xtreme-cast/";
    let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(10)).timeout_read(Duration::from_secs(60)).build();
    let info: serde_json::Value = agent.get(LATEST).call().map_err(|_| "Couldn't reach Atlas to get the streaming engine. Check your connection.".to_string())?
        .into_string().ok().and_then(|t| serde_json::from_str(&t).ok()).ok_or("Couldn't read the engine info from Atlas.")?;
    let eng = &info["engine"];
    let (Some(url), Some(sha), Some(sig), Some(ver)) = (eng["url"].as_str(), eng["sha256"].as_str(), eng["sig"].as_str(), eng["version"].as_str()) else {
        return Err("The streaming engine isn't available for download yet.".into());
    };
    if !url.starts_with(BASE) { return Err("That engine download isn't from Atlas.".into()); }
    if !crate::update::signature_ok_for("engine", ver, sig, sha) { return Err("The engine download isn't signed by Atlas, so it wasn't used.".into()); }
    let res = agent.get(url).call().map_err(|e| format!("Engine download failed: {e}"))?;
    let total: u64 = res.header("Content-Length").and_then(|v| v.parse().ok()).unwrap_or(0);
    let mut body = Vec::with_capacity(total as usize);
    let mut r = res.into_reader();
    let mut buf = [0u8; 64 * 1024];
    let mut last = 255u8;
    loop {
        let n = r.read(&mut buf).map_err(|e| format!("Engine download failed: {e}"))?;
        if n == 0 { break; }
        body.extend_from_slice(&buf[..n]);
        if total > 0 { let p = (body.len() as u64 * 100 / total).min(100) as u8; if p != last { last = p; progress(p); } }
    }
    let got = format!("{:x}", Sha256::digest(&body));
    if !got.eq_ignore_ascii_case(sha) { return Err("The engine download was damaged (checksum didn't match). Try again.".into()); }
    let dir = std::env::var_os("APPDATA").map(PathBuf::from).ok_or("No APPDATA folder.")?.join("Xtreme Cast").join("engine");
    std::fs::create_dir_all(&dir).map_err(|e| format!("Couldn't save the engine: {e}"))?;
    let tmp = dir.join("ffmpeg.exe.part");
    {
        let mut out = std::fs::File::create(&tmp).map_err(|e| format!("Couldn't save the engine: {e}"))?;
        std::io::copy(&mut flate2::read::GzDecoder::new(&body[..]), &mut out).map_err(|e| format!("Couldn't unpack the engine: {e}"))?;
    }
    let exe = dir.join("ffmpeg.exe");
    let _ = std::fs::remove_file(&exe);
    std::fs::rename(&tmp, &exe).map_err(|e| format!("Couldn't save the engine: {e}"))?;
    let _ = std::fs::write(dir.join("FFMPEG-LICENSE.txt"), format!("Xtreme Cast uses FFmpeg {ver} (https://ffmpeg.org), a build by gyan.dev licensed under the GNU GPL version 3.\nSource code: https://ffmpeg.org/download.html and https://www.gyan.dev/ffmpeg/builds/\n"));
    Ok(exe)
}
#[cfg(target_os = "android")]
pub fn download_engine(_progress: impl Fn(u8)) -> Result<PathBuf, String> { Err("Streaming from the phone app isn't available yet.".into()) }

/// An encoder's raw picture input (yuv420p over a local socket).
pub(crate) fn raw_video_input(w: u32, h: u32, fps: u32, port: u16) -> Vec<String> {
    ["-f", "rawvideo", "-pix_fmt", "yuv420p", "-s", &format!("{w}x{h}"), "-r", &fps.to_string(), "-thread_queue_size", "64", "-i", &format!("tcp://127.0.0.1:{port}")].iter().map(|s| s.to_string()).collect()
}



/// Ties a helper process (FFmpeg, the hidden Edge) to Xtreme Cast: when the app closes, or crashes, Windows
/// ends it too (a job object with "kill on close"), so nothing keeps running in the background.
pub fn adopt(child: &Child) {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::JobObjects::{AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE};
        static JOB: OnceLock<usize> = OnceLock::new();
        let job = *JOB.get_or_init(|| unsafe {
            let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if h.is_null() { return 0; }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(h, JobObjectExtendedLimitInformation, &info as *const _ as *const _, std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32);
            h as usize
        });
        let _ = JOB_HANDLE.set(job);
        if job != 0 { unsafe { AssignProcessToJobObject(job as _, child.as_raw_handle() as _); } }
    }
    #[cfg(not(target_os = "windows"))]
    let _ = child;
}
#[cfg(target_os = "windows")]
static JOB_HANDLE: OnceLock<usize> = OnceLock::new();

/// adopt() for a process we didn't start ourselves (the packaged Edge's real browser, started by its launcher).
pub fn adopt_pid(pid: u32) {
    #[cfg(target_os = "windows")]
    unsafe {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
        use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE};
        let Some(&job) = JOB_HANDLE.get() else { return };
        if job == 0 { return; }
        let h = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid);
        if h.is_null() { return; }
        AssignProcessToJobObject(job as _, h);   // may be refused (already in another job): Browser.close / kill_pid still close it
        CloseHandle(h);
    }
    #[cfg(not(target_os = "windows"))]
    let _ = pid;
}

/// Ends a process by id, if it's still running.
pub fn kill_pid(pid: u32) {
    #[cfg(target_os = "windows")]
    unsafe {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};
        let h = OpenProcess(PROCESS_TERMINATE, 0, pid);
        if h.is_null() { return; }
        TerminateProcess(h, 0);
        CloseHandle(h);
    }
    #[cfg(not(target_os = "windows"))]
    let _ = pid;
}

pub(crate) fn cmd(ff: &PathBuf) -> Command {
    let mut c = Command::new(ff);
    #[cfg(target_os = "windows")]
    { use std::os::windows::process::CommandExt; c.creation_flags(0x0800_0000); }   // no console window
    c
}

/// Width × height of a picture or video file, read by FFmpeg itself (the downloaded engine has no ffprobe).
pub fn media_dims(path: &str) -> Option<(f64, f64)> {
    let ff = ffmpeg()?;
    let out = cmd(&ff).args(["-hide_banner", "-i", path]).stdin(Stdio::null()).stdout(Stdio::null()).output().ok()?;
    let text = String::from_utf8_lossy(&out.stderr).to_string();
    let line = text.lines().find(|l| l.contains("Stream #") && l.contains("Video:"))?;
    // "…, yuv420p(tv), 1920x1080 [SAR 1:1 DAR 16:9], …" → the first "WxH" made of digits.
    for part in line.split([',', ' ']) {
        if let Some((w, h)) = part.trim().split_once('x') { if let (Ok(w), Ok(h)) = (w.parse::<f64>(), h.parse::<f64>()) { if w > 0.0 && h > 0.0 { return Some((w, h)); } } }
    }
    None
}

/// Cameras and capture cards (DirectShow video devices).
pub fn cameras() -> Vec<String> {
    let Some(ff) = ffmpeg() else { return vec![] };
    let out = cmd(&ff).args(["-hide_banner", "-list_devices", "true", "-f", "dshow", "-i", "dummy"]).stdin(Stdio::null()).output();
    let Ok(out) = out else { return vec![] };
    let text = String::from_utf8_lossy(&out.stderr);
    text.lines().filter(|l| l.contains("(video)")).filter_map(|l| { let a = l.find('"')?; let b = l[a + 1..].find('"')?; Some(l[a + 1..a + 1 + b].to_string()) }).collect()
}

/// Does this encoder work on this PC? (Tries one tiny frame; remembered.)
/// Does this FFmpeg encoder work on this PC (checked once each)?
pub(crate) fn encoder_ok(ff: &PathBuf, codec: &str) -> bool { encoder_works(ff, codec) }

fn encoder_works(ff: &PathBuf, codec: &str) -> bool {
    static CACHE: OnceLock<Mutex<std::collections::HashMap<String, bool>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(Default::default()));
    if let Some(v) = lock(cache).get(codec) { return *v; }
    let ok = cmd(ff).args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "color=c=black:s=256x144:r=30", "-frames:v", "3", "-c:v", codec, "-f", "null", "-"])
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().map(|s| s.success()).unwrap_or(false);
    lock(cache).insert(codec.to_string(), ok);
    ok
}

/// GPU screen capture (Desktop Duplication) works here? Otherwise screens are captured with GDI.
fn ddagrab_works(ff: &PathBuf) -> bool {
    static OK: OnceLock<bool> = OnceLock::new();
    *OK.get_or_init(|| cmd(ff).args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "ddagrab=framerate=10", "-frames:v", "1", "-vf", "hwdownload,format=bgra", "-f", "null", "-"])
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().map(|s| s.success()).unwrap_or(false))
}

/// The H.264 encoder to use: the chosen vendor's if it works, otherwise the first that does — hardware first
/// (NVIDIA, AMD, Intel), then x264 (CPU), then Windows' own Media Foundation encoder (also CPU) last.
fn pick_encoder(ff: &PathBuf, wanted: &str) -> Option<&'static str> {
    let first = match wanted { w if w.starts_with("nvenc") => "h264_nvenc", w if w.starts_with("amf") => "h264_amf", w if w.starts_with("qsv") => "h264_qsv", "x264" => "libx264", _ => "h264_nvenc" };
    // x264 before Windows' encoder: that one can't hold a constant bitrate (a still picture went out at ~10 kb/s).
    let order = [first, "h264_nvenc", "h264_amf", "h264_qsv", "libx264", "h264_mf"];
    order.into_iter().find(|c| encoder_works(ff, c))
}

/// This FFmpeg's help for an encoder (its own options), looked up once.
fn encoder_help(ff: &PathBuf, codec: &str) -> String {
    static CACHE: OnceLock<Mutex<std::collections::HashMap<String, String>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(Default::default()));
    let key = format!("{}|{codec}", ff.display());
    if let Some(v) = lock(cache).get(&key) { return v.clone(); }
    let help = cmd(ff).args(["-hide_banner", "-h", &format!("encoder={codec}")]).stdin(Stdio::null()).stderr(Stdio::null()).output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
    lock(cache).insert(key, help.clone());
    help
}

/// Options that keep a CBR stream really constant, like OBS: filler when the picture is still (otherwise a
/// "Starting soon" screen goes out at ~10 kb/s and Twitch shows the bitrate dropping out). Each is used only if
/// this FFmpeg has it (an older one would refuse to start).
pub(crate) fn cbr_fill(ff: &PathBuf, codec: &str) -> Vec<(&'static str, &'static str)> {
    let want: &[(&'static str, &'static str)] = match codec {
        "h264_nvenc" => &[("cbr_padding", "1")],
        "h264_amf" => &[("filler_data", "1"), ("enforce_hrd", "1")],
        "libx264" => &[("x264-params", "nal-hrd=cbr:force-cfr=1")],
        _ => &[],
    };
    if want.is_empty() { return vec![]; }
    let help = encoder_help(ff, codec);
    let fill: Vec<(&'static str, &'static str)> = want.iter().filter(|(k, _)| help.contains(&format!("-{k} "))).copied().collect();
    if fill.is_empty() { return fill; }
    // And the graphics driver takes them (a short test encode, once).
    static OK: OnceLock<Mutex<std::collections::HashMap<String, bool>>> = OnceLock::new();
    let key = format!("{}|{codec}", ff.display());
    let known = lock(OK.get_or_init(Default::default)).get(&key).copied();
    let ok = known.unwrap_or_else(|| {
        let mut a: Vec<String> = ["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "color=c=black:s=256x144:r=30", "-frames:v", "5", "-c:v", codec].iter().map(|s| s.to_string()).collect();
        if codec != "libx264" { a.extend(["-rc".to_string(), "cbr".into()]); }
        a.extend(["-b:v", "1000k", "-maxrate", "1000k", "-bufsize", "1000k"].iter().map(|s| s.to_string()));
        for (k, v) in &fill { a.push(format!("-{k}")); a.push(v.to_string()); }
        a.extend(["-f", "null", "-"].iter().map(|s| s.to_string()));
        let ok = cmd(ff).args(&a).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().map(|s| s.success()).unwrap_or(false);
        lock(OK.get_or_init(Default::default)).insert(key, ok);
        ok
    });
    if ok { fill } else { vec![] }
}

/// FFmpeg can tell us each packet's size as it goes out (6.1 and later), for the real bitrate.
fn has_packet_stats(ff: &PathBuf) -> bool {
    static CACHE: OnceLock<Mutex<std::collections::HashMap<String, bool>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(Default::default()));
    let key = ff.display().to_string();
    if let Some(v) = lock(cache).get(&key) { return *v; }
    let ok = cmd(ff).args(["-hide_banner", "-h", "long"]).stdin(Stdio::null()).stderr(Stdio::null()).output()
        .map(|o| String::from_utf8_lossy(&o.stdout).contains("-stats_mux_pre_fmt")).unwrap_or(false);
    lock(cache).insert(key, ok);
    ok
}

/// Video encoder arguments for the stream, from Settings → Output, with `fill` (cbr_fill) for a CBR stream.
/// `bitrate_kbps` / `vbr` let the recording use its own quality (a higher bitrate, not capped).
fn encoder_args(codec: &str, p: &Plan, fill: &[(&str, &str)]) -> Vec<String> { encoder_args_at(codec, p, p.bitrate, false, fill) }

pub(crate) fn encoder_args_at(codec: &str, p: &Plan, bitrate_kbps: u32, vbr: bool, fill: &[(&str, &str)]) -> Vec<String> {
    let o = &p.opts;
    let kb = bitrate_kbps.max(500);
    // CBR's buffer is one second of the bitrate (what OBS and Twitch use); twice that let it swing 25 % over.
    let (b, buf) = (format!("{kb}k"), format!("{kb}k"));
    let g = (p.fps * p.keyint_secs.clamp(1, 10)).to_string();
    let rc = if vbr { "VBR" } else if o.rate_control.is_empty() { "CBR" } else { o.rate_control.as_str() };
    let profile = match o.profile.as_str() { "main" | "baseline" | "high" => o.profile.as_str(), _ => "high" };
    let bf = o.bframes.unwrap_or(2).min(4).to_string();
    let mut a: Vec<String> = vec!["-c:v".into(), codec.into()];
    let mut push = |v: &[&str]| a.extend(v.iter().map(|s| s.to_string()));
    match codec {
        "h264_nvenc" => {
            let l = o.preset.to_lowercase();
            let preset = if matches!(l.as_str(), "p1" | "p2" | "p3" | "p4" | "p5" | "p6" | "p7") { l } else { "p4".into() };
            let tune = match o.tuning.as_str() { "High Quality" => "hq", "Ultra Low Latency" => "ull", _ => "ll" };
            push(&["-preset", &preset, "-tune", tune, "-profile:v", profile, "-bf", &bf]);
            match rc { "VBR" => push(&["-rc", "vbr"]), "CQP" => push(&["-rc", "constqp", "-qp", "23"]), _ => push(&["-rc", "cbr"]) }
            if o.lookahead { push(&["-rc-lookahead", "20"]); }
            if o.psycho { push(&["-spatial-aq", "1", "-temporal-aq", "1"]); }
        }
        "h264_amf" => {
            push(&["-usage", "lowlatency", "-quality", "balanced", "-profile:v", profile]);
            match rc { "VBR" => push(&["-rc", "vbr_peak"]), "CQP" => push(&["-rc", "cqp", "-qp_i", "23", "-qp_p", "23"]), _ => push(&["-rc", "cbr"]) }
        }
        "h264_qsv" => push(&["-preset", "medium", "-profile:v", profile]),
        "h264_mf" => push(&["-rate_control", if rc == "VBR" { "u_vbr" } else { "cbr" }, "-scenario", "live_streaming"]),
        _ => {
            let x = ["ultrafast", "superfast", "veryfast", "faster", "fast", "medium", "slow", "slower", "veryslow"];
            let preset = if x.contains(&o.preset.as_str()) { o.preset.as_str() } else { "veryfast" };
            push(&["-preset", preset, "-profile:v", profile, "-bf", &bf]);
            if rc == "CQP" { push(&["-crf", "23"]); }
        }
    }
    if rc == "CQP" { push(&["-g", &g]); }
    else if rc == "VBR" { push(&["-b:v", &b, "-g", &g]); }
    else {
        push(&["-b:v", &b, "-maxrate", &b, "-bufsize", &buf, "-g", &g]);
        for (k, v) in fill { push(&[&format!("-{k}"), v]); }
    }
    push(&["-pix_fmt", "yuv420p", "-flags", "+global_header"]);
    a
}

/// The recording's muxer options for the tee output (Hybrid MP4: fragmented, so a crash still leaves a
/// playable file) and the file extension.
pub fn rec_muxer(format: &str) -> (&'static str, &'static str) {
    match format {
        "Hybrid MP4" => ("f=mp4:movflags=+frag_keyframe+empty_moov+default_base_moof", "mp4"),
        "MP4" => ("f=mp4:movflags=+faststart", "mp4"),
        "MOV" => ("f=mov:movflags=+faststart", "mov"),
        _ => ("f=matroska", "mkv"),
    }
}

/// Recording quality → its own bitrate (None: the stream's encode is reused).
fn rec_bitrate(quality: &str, stream_kbps: u32) -> Option<u32> {
    if quality.starts_with("High") { Some((stream_kbps * 2).max(15_000)) }
    else if quality.starts_with("Indistinguishable") { Some((stream_kbps * 4).max(30_000)) }
    else if quality.starts_with("Lossless") { Some((stream_kbps * 8).max(80_000)) }
    else { None }
}

fn hex_color(c: &str) -> String {
    let h = c.trim().trim_start_matches('#');
    if h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit()) { format!("0x{h}") } else { "0x000000".into() }
}

/// Windows Graphics Capture (FFmpeg's gfxcapture) works here? It needs a graphics card; it captures DirectX
/// and Vulkan games that GDI can't. Without it, windows use GDI and games fall back to screen capture.
fn gfxcapture_works(ff: &PathBuf) -> bool {
    static OK: OnceLock<bool> = OnceLock::new();
    *OK.get_or_init(|| cmd(ff).args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "gfxcapture=monitor_idx=0:max_framerate=10", "-frames:v", "1", "-vf", "hwdownload,format=bgra", "-f", "null", "-"])
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().map(|s| s.success()).unwrap_or(false))
}

/// Can the graphics card resize and convert captured frames itself (scale_d3d11 → NV12)? Then only small,
/// ready-to-encode frames come off the GPU: far less CPU than converting full screenshots on the CPU.
fn gpu_scale_works(ff: &PathBuf) -> bool {
    static OK: OnceLock<bool> = OnceLock::new();
    *OK.get_or_init(|| cmd(ff).args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "ddagrab=framerate=10", "-frames:v", "2", "-vf", "scale_d3d11=width=640:height=360:format=nv12,hwdownload,format=nv12", "-f", "null", "-"])
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().map(|s| s.success()).unwrap_or(false))
}

/// A regular expression matching exactly this text (for gfxcapture's window_title / window_exe).
fn regex_exact(s: &str) -> String {
    let mut o = String::from("^");
    for c in s.chars() { if "\\^$.|?*+()[]{}".contains(c) { o.push('\\'); } o.push(c); }
    o.push('$');
    o
}
/// A temp file for one compositor's layer. Every compositor gets its own (the main and vertical streams and the
/// editor preview run at once; with one name per layer number they overwrote each other's text, and a restart of
/// one deleted the file another was still reading).
fn temp_file(what: &str, layer: usize) -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    std::env::temp_dir().join(format!("xtreme-{what}-{}-{}-{layer}.txt", std::process::id(), N.fetch_add(1, Ordering::Relaxed)))
}

/// Quotes a value for a filter option (single quotes; ' and \ escaped).
fn fq(s: &str) -> String { format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'")) }

/// Windows font file for a font name (from the registry), e.g. "Arial" → C:\Windows\Fonts\arial.ttf.
pub(crate) fn font_file(name: &str, bold: bool) -> String {
    let fallback = if bold { r"C:\Windows\Fonts\segoeuib.ttf" } else { r"C:\Windows\Fonts\segoeui.ttf" };
    #[cfg(target_os = "windows")]
    {
        use winreg::{enums::HKEY_LOCAL_MACHINE, RegKey};
        if let Ok(k) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Fonts") {
            let want = name.to_lowercase();
            let mut best: Option<(u8, String)> = None;
            for (v, data) in k.enum_values().flatten() {
                let n = v.to_lowercase();
                // Only this family: "Arial (TrueType)", "Arial Bold (TrueType)", "Arial & Arial Bold (TrueType)"…,
                // not "Arial Narrow" picked for "Arial" by chance, nor "Arialn" (another font).
                let Some(rest) = n.strip_prefix(&want) else { continue };
                if !(rest.starts_with(' ') || rest.is_empty()) { continue; }
                let rest = rest.trim_start();
                let file = data.to_string();
                // The plain (or bold) face first; then the family's collection file; another style of it last.
                let rank = match (bold, rest) {
                    (false, r) if r.starts_with('(') || r.starts_with("regular") => 0,
                    (true, r) if r.starts_with("bold (") => 0,
                    (true, r) if r.starts_with('(') => 1,
                    (_, r) if r.starts_with('&') => 1,
                    _ => 2,
                };
                if best.as_ref().map(|b| rank < b.0).unwrap_or(true) { best = Some((rank, file)); }
            }
            if let Some((_, f)) = best {
                let f = f.trim_matches('"').to_string();
                let p = if f.contains('\\') { f } else { format!(r"C:\Windows\Fonts\{f}") };
                if std::path::Path::new(&p).is_file() { return p; }
            }
        }
    }
    let _ = name;
    fallback.to_string()
}

/// Builds the compositor command for a layout at the output size. Kept lean for low CPU:
/// generated sources (colors, text, pictures) are paced in real time, blending happens in the video pixel
/// format (yuv420 / yuva420), a full-screen bottom layer is used as the base (no extra blend), few threads.
/// `ports`: local sockets of the overlay pages (overlay.rs), by page key.
pub(crate) fn compositor_args(ff: &PathBuf, l: &Layout, w: u32, h: u32, fps: u32, ports: &std::collections::HashMap<String, u16>) -> (Vec<String>, Vec<PathBuf>) {
    compositor_args_out(ff, l, w, h, fps, ports, true, None)
}

/// The layout without what FFmpeg can't open, since one input it can't open stops the whole picture: browser
/// pages and feeds with no local port (the page didn't open, or the overlay browser didn't start; FFmpeg can't open
/// "tcp://127.0.0.1:0"), and pictures / videos whose file isn't there (moved or deleted since the scene was made).
/// Also returns what was left out, in words.
pub(crate) fn ready_layout(l: &Layout, ports: &std::collections::HashMap<String, u16>) -> (Layout, Vec<String>) {
    let local_gone = |p: &str| !p.is_empty() && !p.contains("://") && !std::path::Path::new(p).is_file();
    let missing = |x: &Layer| match &x.kind {
        LayerKind::Web(s) => ports.get(&s.key).copied().unwrap_or(0) == 0,
        LayerKind::Feed(s) => ports.get(&s.key).copied().unwrap_or(0) == 0,
        LayerKind::Camera(c) => ports.get(&crate::devfeed::key(c)).copied().unwrap_or(0) == 0,
        LayerKind::Image(p) | LayerKind::Media(p, _) => local_gone(p),
        LayerKind::Slides(v, _) => !v.is_empty() && v.iter().all(|p| local_gone(p)),
        _ => false,
    };
    if !l.layers.iter().any(missing) { return (l.clone(), vec![]); }
    let short = |u: &str| -> String { u.rsplit(['/', '\\']).find(|p| !p.is_empty() && !p.starts_with('?')).unwrap_or(u).chars().take(40).collect() };
    let gone: Vec<String> = l.layers.iter().filter(|x| missing(x)).map(|x| match &x.kind {
        LayerKind::Web(s) => short(&s.url),
        LayerKind::Image(p) | LayerKind::Media(p, _) => format!("{} (file not found)", short(p)),
        LayerKind::Slides(..) => "a slideshow (its pictures weren't found)".to_string(),
        LayerKind::Camera(c) => obs_device_name(&c.dev),
        _ => "a Spout / NDI feed".to_string(),
    }).collect();
    let mut c = l.clone();
    c.layers.retain(|x| !missing(x));
    (c, gone)
}

/// `raw`: raw frames on stdout (for the encoder). `preview`: also a small JPEG stream (8 fps, 960 wide) to
/// this local port, for the editor's real preview.
/// FFmpeg gives every decoder and encoder one thread per CPU thread unless told otherwise, each with its own
/// picture buffers: one small editor preview took ~270 MB on a 40-thread PC (46 MB with two threads), and a
/// video file's decoder 163 MB (60 MB). So every input gets `n` decoder threads (in front of its -i).
pub(crate) fn lean_inputs(inputs: Vec<String>, n: u32) -> Vec<String> {
    let mut out = Vec::with_capacity(inputs.len() + 16);
    for a in inputs { if a == "-i" { out.push("-threads".into()); out.push(n.to_string()); } out.push(a); }
    out
}

pub(crate) fn compositor_args_out(ff: &PathBuf, l: &Layout, w: u32, h: u32, fps: u32, ports: &std::collections::HashMap<String, u16>, raw: bool, preview: Option<u16>) -> (Vec<String>, Vec<PathBuf>) {
    let (ready, _) = ready_layout(l, ports);
    let l = &ready;
    let k = w as f64 / l.canvas.0.max(1.0);
    let fpss = fps.to_string();
    let dda = l.layers.iter().any(|x| matches!(x.kind, LayerKind::Display(_) | LayerKind::Game(None))) && ddagrab_works(ff);
    let gfx = l.layers.iter().any(|x| matches!(x.kind, LayerKind::Window(_) | LayerKind::Game(Some(_)))) && gfxcapture_works(ff);
    let gpu = (dda || gfx) && gpu_scale_works(ff);
    let mut inputs: Vec<String> = vec![];
    let mut temp: Vec<PathBuf> = vec![];
    let mut chains: Vec<String> = vec![];
    let mut n = 0usize;
    // Adds one layer's input; returns filters that must come first (e.g. hwdownload, drawtext).
    let add_input = |layer: &Layer, lw: u32, lh: u32, i: usize, inputs: &mut Vec<String>, temp: &mut Vec<PathBuf>| -> String {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<String>>();
        let crop_none = layer.crop.iter().sum::<f64>() < 0.5;
        let down = if gpu && crop_none { format!("scale_d3d11=width={lw}:height={lh}:format=nv12,hwdownload,format=nv12,") } else if gpu { "scale_d3d11=format=nv12,hwdownload,format=nv12,".to_string() } else { "hwdownload,format=bgra,".to_string() };
        let screen = |mon: u32, inputs: &mut Vec<String>| -> String {
            if dda { inputs.extend(s(&["-f", "lavfi", "-i"])); inputs.push(format!("ddagrab=output_idx={mon}:framerate={fps}:draw_mouse=1")); down.clone() }
            else { inputs.extend(s(&["-f", "gdigrab", "-framerate", &fpss, "-draw_mouse", "1", "-i", "desktop"])); String::new() }
        };
        match &layer.kind {
            LayerKind::Display(mon) => screen(*mon, inputs),
            LayerKind::Game(None) => screen(0, inputs),
            LayerKind::Game(Some(exe)) => {
                if gfx { inputs.extend(s(&["-f", "lavfi", "-i"])); inputs.push(format!("gfxcapture=window_exe={}:max_framerate={fps}:capture_cursor=0:resize_mode=scale_aspect", fq(&format!("(?i){}", regex_exact(exe))))); down.clone() }
                else { screen(0, inputs) }
            }
            LayerKind::Window(title) => {
                if gfx { inputs.extend(s(&["-f", "lavfi", "-i"])); inputs.push(format!("gfxcapture=window_title={}:max_framerate={fps}:resize_mode=scale_aspect", fq(&regex_exact(title)))); down.clone() }
                else { inputs.extend(s(&["-f", "gdigrab", "-framerate", &fpss, "-draw_mouse", "1", "-i"])); inputs.push(format!("title={title}")); String::new() }
            }
            LayerKind::Camera(c) => {
                // From the device's one reader (devfeed.rs), shared with every other compositor that shows it.
                let k = crate::devfeed::key(c);
                let (cw, ch) = crate::devfeed::size_of(&k).unwrap_or((1920, 1080));
                let (cw, ch) = if raw { (cw, ch) } else { crate::devfeed::preview_size((cw, ch)) };
                inputs.extend(["-f", "rawvideo", "-pix_fmt", "yuv420p", "-s"].iter().map(|x| x.to_string()));
                inputs.push(format!("{cw}x{ch}"));
                inputs.extend(["-r".to_string(), fpss.clone(), "-thread_queue_size".to_string(), "4".to_string(), "-i".to_string()]);
                inputs.push(format!("tcp://127.0.0.1:{}", ports.get(&k).copied().unwrap_or(0)));
                String::new()
            }
            LayerKind::Color(c) => { inputs.extend(s(&["-re", "-f", "lavfi", "-i"])); inputs.push(format!("color=c={}:s={lw}x{lh}:r={fps}", hex_color(c))); String::new() }
            LayerKind::Image(path) => {
                if path.to_lowercase().ends_with(".gif") { inputs.extend(s(&["-re", "-ignore_loop", "0", "-i", path])); }
                else { inputs.extend(s(&["-re", "-loop", "1", "-framerate", &fpss, "-i", path])); }
                String::new()
            }
            LayerKind::Slides(files, secs) => {
                // A looping list: each picture shows for `secs` seconds.
                let f = temp_file("slides", i);
                let mut list = String::from("ffconcat version 1.0\n");
                for p in files { list.push_str(&format!("file '{}'\nduration {:.2}\n", p.replace('\'', "'\\''"), secs.max(0.5))); }
                if let Some(last) = files.last() { list.push_str(&format!("file '{}'\n", last.replace('\'', "'\\''"))); }
                let _ = std::fs::write(&f, list);
                inputs.extend(s(&["-re", "-stream_loop", "-1", "-f", "concat", "-safe", "0", "-i"])); inputs.push(f.to_string_lossy().to_string());
                temp.push(f);
                String::new()
            }
            LayerKind::Media(path, looping) => {
                inputs.push("-re".into());
                if *looping { inputs.extend(s(&["-stream_loop", "-1"])); }
                inputs.extend(s(&["-i", path]));
                String::new()
            }
            LayerKind::Feed(spec) => {
                let port = ports.get(&spec.key).copied().unwrap_or(0);
                inputs.extend(s(&["-f", "qoi_pipe", "-framerate", &fpss, "-probesize", "32", "-analyzeduration", "0", "-fflags", "nobuffer", "-thread_queue_size", "8", "-i"])); inputs.push(format!("tcp://127.0.0.1:{port}"));
                String::new()
            }
            LayerKind::Web(spec) => {
                let port = ports.get(&spec.key).copied().unwrap_or(0);
                // Known format and rate: no probing (probing a picture stream waits for seconds of data first).
                let rate = crate::overlay::page_rate(spec, fps).to_string();
                inputs.extend(s(&["-f", "qoi_pipe", "-framerate", &rate, "-probesize", "32", "-analyzeduration", "0", "-fflags", "nobuffer", "-thread_queue_size", "8", "-i"])); inputs.push(format!("tcp://127.0.0.1:{port}"));
                String::new()
            }
            LayerKind::Text { text, font, size, color } => {
                // The text goes in a file so nothing in it needs escaping.
                let f = temp_file("text", i);
                let _ = std::fs::write(&f, text);
                let fp = f.to_string_lossy().replace('\\', "/").replace(':', "\\:");
                let ff_font = font_file(font, false).replace('\\', "/").replace(':', "\\:");
                temp.push(f);
                inputs.extend(s(&["-re", "-f", "lavfi", "-i"]));
                inputs.push(format!("color=c=black@0.0:s={lw}x{lh}:r={fps},format=rgba"));
                format!("drawtext=textfile='{fp}':fontfile='{ff_font}':fontcolor={}:fontsize={}:x=(w-text_w)/2:y=(h-text_h)/2,", hex_color(color), (size * k).max(6.0) as u32)
            }
        }
    };
    // The preview-only picture is small: the quickest scaling is good enough (the stream keeps the sharp default).
    let sf = if raw { "" } else { ":flags=fast_bilinear" };
    let size = |layer: &Layer| (((layer.w * k).round().max(2.0) as u32) & !1, ((layer.h * k).round().max(2.0) as u32) & !1);
    let plain = |x: &Layer| x.rot.abs() < 0.05 && x.flip == [false, false] && x.opacity >= 99.5 && x.chroma.is_none() && !matches!(x.kind, LayerKind::Text { .. } | LayerKind::Web(_) | LayerKind::Feed(_));
    let crop_of = |x: &Layer| -> String {
        let [l, t, r, b] = x.crop;
        if l + t + r + b < 0.5 { return String::new(); }
        format!("crop=iw-{:.0}:ih-{:.0}:{:.0}:{:.0},", l + r, t + b, l, t)
    };
    let mut layers: &[Layer] = &l.layers;
    // A camera or overlay page shown twice in the scene (a capture card in two boxes, the 4K Capture Utility stand-in
    // over the card itself) is read once: FFmpeg feeds the one input to both.
    let share_key = |x: &Layer| -> Option<String> { match &x.kind { LayerKind::Camera(c) => Some(crate::devfeed::key(c)), LayerKind::Web(p) => Some(format!("web:{}", p.key)), _ => None } };
    let mut shared: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut next_in = 0usize;
    let base = match layers.first() {
        Some(b) if plain(b) && b.x.abs() < 1.0 && b.y.abs() < 1.0 && (b.w - l.canvas.0).abs() < 2.0 && (b.h - l.canvas.1).abs() < 2.0 => {
            let pre = add_input(b, w, h, 0, &mut inputs, &mut temp);
            chains.push(format!("[{next_in}:v]{pre}{}fps={fps},scale={w}:{h}{sf},format=yuv420p[b0]", crop_of(b)));
            if let Some(k) = share_key(b) { shared.insert(k, next_in); }
            next_in += 1; n += 1; layers = &layers[1..];
            "b0".to_string()
        }
        _ => {
            inputs.extend(["-re", "-f", "lavfi", "-i"].iter().map(|s| s.to_string()));
            inputs.push(format!("color=c={}:s={w}x{h}:r={fps},format=yuv420p", hex_color(&l.background)));
            next_in += 1; n += 1;
            "0:v".to_string()
        }
    };
    let mut last = base;
    for (i, layer) in layers.iter().enumerate() {
        let (lw, lh) = size(layer);
        let (idx, pre) = match share_key(layer).and_then(|k| shared.get(&k).copied()) {
            Some(idx) => (idx, String::new()),
            None => {
                let pre = add_input(layer, lw, lh, i + 1, &mut inputs, &mut temp);
                if let Some(k) = share_key(layer) { shared.insert(k, next_in); }
                next_in += 1;
                (next_in - 1, pre)
            }
        };
        let alpha = !plain(layer);
        let mut chain = format!("[{idx}:v]{pre}{}fps={fps},scale={lw}:{lh}{sf}", crop_of(layer));
        if let Some((c, sim)) = &layer.chroma { chain.push_str(&format!(",format=rgba,colorkey={}:{:.2}:0.08", hex_color(c), (sim / 100.0 * 0.6).clamp(0.01, 0.9))); }
        if layer.flip[0] { chain.push_str(",hflip"); }
        if layer.flip[1] { chain.push_str(",vflip"); }
        chain.push_str(if alpha { ",format=yuva420p" } else { ",format=yuv420p" });
        if layer.opacity < 99.5 { chain.push_str(&format!(",lut=a=val*{:.3}", (layer.opacity / 100.0).clamp(0.0, 1.0))); }
        if layer.rot.abs() > 0.05 { let a = layer.rot.to_radians(); chain.push_str(&format!(",rotate={a:.5}:ow=rotw({a:.5}):oh=roth({a:.5}):c=none")); }
        let (cx, cy) = ((layer.x + layer.w / 2.0) * k, (layer.y + layer.h / 2.0) * k);
        chain.push_str(&format!("[s{n}];[{last}][s{n}]overlay=x={cx:.0}-w/2:y={cy:.0}-h/2:eof_action=repeat:format=yuv420[o{n}]"));
        chains.push(chain);
        last = format!("o{n}");
        n += 1;
    }
    let level = if std::env::var_os("XTREME_DEBUG").is_some() { "verbose" } else { "error" };
    let mut args: Vec<String> = ["-hide_banner", "-loglevel", level, "-nostdin", "-filter_complex_threads", "2"].iter().map(|s| s.to_string()).collect();
    // The stream's picture can have 4K video files to decode in real time; previews are small.
    args.extend(lean_inputs(inputs, if raw { 4 } else { 2 }));
    let pw = if w >= h { 960 } else { 540 };
    let tail = match (raw, preview) {
        (true, Some(_)) => format!("[{last}]split=2[out][pv0];[pv0]fps=15,scale={pw}:-2:flags=fast_bilinear[pv]"),
        (false, Some(_)) => format!("[{last}]null[pv]"),   // preview-only: already small and slow
        _ => format!("[{last}]null[out]"),
    };
    let graph = if chains.is_empty() { tail } else { format!("{};{tail}", chains.join(";")) };
    args.extend(["-filter_complex".into(), graph]);
    if raw { args.extend(["-map".into(), "[out]".into(), "-r".into(), fps.to_string(), "-f".into(), "rawvideo".into(), "-pix_fmt".into(), "yuv420p".into(), "pipe:1".into()]); }
    if let Some(port) = preview { args.extend(["-map".into(), "[pv]".into(), "-f".into(), "mjpeg".into(), "-q:v".into(), "7".into(), "-threads".into(), "2".into(), format!("tcp://127.0.0.1:{port}")]); }
    (args, temp)
}

// ---- The editor's real preview ----
// JPEG streams of the program scenes: slot 0 the normal (horizontal) one, slot 1 the vertical one. From the
// stream's own compositor while that stream is live, otherwise from a small preview-only compositor (5 fps).
// Served to the editor by localserve.rs (/preview.mjpg, /preview-v.mjpg).

type Cell = Mutex<(u64, Arc<Vec<u8>>, Instant)>;
fn preview_cell_at(slot: usize) -> &'static Cell { static P: OnceLock<[Cell; 2]> = OnceLock::new(); &P.get_or_init(|| [Mutex::new((0, Arc::new(vec![]), Instant::now())), Mutex::new((0, Arc::new(vec![]), Instant::now()))])[slot.min(1)] }

/// Latest preview picture: (frame number, JPEG bytes, when). Frame number 0 = none yet.
pub fn preview_frame() -> (u64, Arc<Vec<u8>>, Instant) { preview_frame_at(0) }
pub fn preview_frame_at(slot: usize) -> (u64, Arc<Vec<u8>>, Instant) { lock(preview_cell_at(slot)).clone() }

/// The local port compositors send preview pictures to (one at a time); each picture becomes the latest.
fn preview_port() -> u16 { preview_port_at(0) }
fn preview_port_at(slot: usize) -> u16 {
    static PORTS: OnceLock<[OnceLock<u16>; 2]> = OnceLock::new();
    let slot = slot.min(1);
    *PORTS.get_or_init(|| [OnceLock::new(), OnceLock::new()])[slot].get_or_init(|| {
        let Ok(l) = std::net::TcpListener::bind("127.0.0.1:0") else { return 0 };
        let port = l.local_addr().map(|a| a.port()).unwrap_or(0);
        std::thread::Builder::new().name("preview-in".into()).spawn(move || {
            for s in l.incoming().flatten() {
                let mut s = s;
                let mut buf: Vec<u8> = Vec::with_capacity(1 << 20);
                let mut chunk = vec![0u8; 1 << 16];
                loop {
                    let n = match s.read(&mut chunk) { Ok(0) | Err(_) => break, Ok(n) => n };
                    buf.extend_from_slice(&chunk[..n]);
                    // Whole JPEGs: from FF D8 to the first FF D9 after it.
                    loop {
                        let Some(a) = buf.windows(2).position(|w| w == [0xff, 0xd8]) else { buf.clear(); break };
                        let Some(b) = buf[a + 2..].windows(2).position(|w| w == [0xff, 0xd9]) else { if a > 0 { buf.drain(..a); } break };
                        let end = a + 2 + b + 2;
                        let jpg = buf[a..end].to_vec();
                        buf.drain(..end);
                        let mut p = lock(preview_cell_at(slot));
                        *p = (p.0 + 1, Arc::new(jpg), Instant::now());
                    }
                    if buf.len() > 8 << 20 { buf.clear(); }
                }
            }
        }).ok();
        port
    })
}

struct PreviewProc {
    child: Child, layout: Layout, temp: Vec<PathBuf>, started: Instant, partial: bool,
    /// Cameras, windows and games left out because they couldn't be opened (and why); tried again every 10 s.
    left_out: Vec<(LayerKind, String)>, checked: Instant,
    /// Cameras left out because their device isn't available right now (they come back as soon as it is), and the
    /// note about overlays, for redoing the note.
    cams_down: Vec<(LayerKind, String)>, base_note: String,
    /// The ports its cameras are read from (a change means another reader now: start over).
    cam_ports: std::collections::HashMap<String, u16>,
}
fn preview_proc_at(slot: usize) -> &'static Mutex<Option<PreviewProc>> { static P: OnceLock<[Mutex<Option<PreviewProc>>; 2]> = OnceLock::new(); &P.get_or_init(|| [Mutex::new(None), Mutex::new(None)])[slot.min(1)] }
/// Counts preview_stop_at() per slot, so a preview that was still starting when it was stopped doesn't stay on.
fn preview_stops(slot: usize) -> &'static AtomicU64 { static S: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)]; &S[slot.min(1)] }
/// Set while the preview is finding out which camera / window / game didn't open (FFmpeg's own complaint about
/// it is old news by then, so the editor doesn't show it).
fn preview_probing(slot: usize) -> &'static AtomicBool { static P: [AtomicBool; 2] = [AtomicBool::new(false), AtomicBool::new(false)]; &P[slot.min(1)] }
/// Is the preview-only compositor of `slot` there (running or stopped by itself)? Never waits.
pub fn preview_on_at(slot: usize) -> bool { preview_proc_at(slot).try_lock().map(|g| g.is_some()).unwrap_or(true) }

/// Layers that need something outside the app to be open: a window, a game. (Cameras and capture cards have their
/// own readers, devfeed.rs, which say when one isn't available.)
fn fragile(l: &Layer) -> bool { matches!(l.kind, LayerKind::Window(_) | LayerKind::Game(Some(_))) }

// ---- Cameras, capture cards, windows and games that can't be opened ----
// One of them that can't be opened makes FFmpeg stop the whole picture. So each one is tried on its own, only the
// ones that don't open are left out (saying why), and those are tried again every 10 seconds: a capture card comes
// back by itself once OBS (or Camera Hub, or whatever had it) lets go of it.

/// What a camera / window / game is called in notes.
fn fragile_label(k: &LayerKind) -> String {
    match k { LayerKind::Camera(c) => obs_device_name(&c.dev), LayerKind::Window(t) => format!("The window “{t}”"), LayerKind::Game(Some(e)) => e.clone(), _ => "A source".into() }
}

/// DirectShow video devices, read now (FFmpeg's device list). With XTREME_TEST_CAMERA set, that test device is
/// listed too (see devfeed::test_camera).
pub(crate) fn list_dshow_devices(ff: &PathBuf) -> Vec<(String, String)> {
    let mut v = match cmd(ff).args(["-hide_banner", "-list_devices", "true", "-f", "dshow", "-i", "dummy"]).stdin(Stdio::null()).output() {
        Ok(out) => parse_dshow_devices(&String::from_utf8_lossy(&out.stderr)),
        Err(_) => vec![],
    };
    if let Some(t) = crate::devfeed::test_camera() { if !v.iter().any(|d| d.0 == t) { v.push((t.clone(), format!("@device_test_{t}"))); } }
    v
}

/// FFmpeg's device list → (name, alternative name) of each video device.
pub(crate) fn parse_dshow_devices(text: &str) -> Vec<(String, String)> {
    let quoted = |l: &str| -> Option<String> { let a = l.find('"')?; let b = l[a + 1..].rfind('"')?; Some(l[a + 1..a + 1 + b].to_string()) };
    let mut out: Vec<(String, String)> = vec![];
    let mut after_video = false;
    for l in text.lines() {
        if l.contains("Alternative name") {
            if after_video { if let (Some(d), Some(alt)) = (out.last_mut(), quoted(l)) { d.1 = alt; } }
            continue;
        }
        after_video = false;
        if l.contains("(video)") { if let Some(n) = quoted(l) { out.push((n, String::new())); after_video = true; } }
    }
    out
}

/// The device to open for `want` (as saved: OBS's name for it, or the one picked here) → (what to give FFmpeg,
/// the device's name). The same name; else the same ignoring case and spaces; else the closest name that shares
/// the model (an "Elgato 4K X" saved in OBS can show up as "4K X" or "Game Capture 4K X"). Two devices with the
/// same name are told apart by Windows' device path. None = not connected.
pub(crate) fn resolve_camera(devs: &[(String, String)], want: &str) -> Option<(String, String)> {
    let want = &obs_device_name(want);
    let norm = |s: &str| s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect::<String>();
    let words = |s: &str| s.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(String::from).collect::<Vec<String>>();
    let pick = |i: usize| -> (String, String) {
        let (name, alt) = &devs[i];
        let twins = devs.iter().filter(|d| d.0 == *name).count();
        (if twins > 1 && !alt.is_empty() { alt.clone() } else { name.clone() }, name.clone())
    };
    if let Some(i) = devs.iter().position(|d| d.0 == *want || (!d.1.is_empty() && d.1 == *want)) { return Some(pick(i)); }
    if let Some(i) = devs.iter().position(|d| norm(&d.0) == norm(want)) { return Some(pick(i)); }
    let ww = words(want);
    let generic = ["video", "capture", "camera", "device", "webcam", "virtual", "input"];
    let score = |name: &str| -> usize {
        let nw = words(name);
        let shared: Vec<&String> = nw.iter().filter(|w| ww.contains(w)).collect();
        // A word that names the model (has a digit, or a long word that isn't "capture", "camera"…), not just "usb".
        let telling = shared.iter().any(|w| w.chars().any(|c| c.is_ascii_digit()) || (w.len() >= 5 && !generic.contains(&w.as_str())));
        if !telling { return 0; }
        let within = nw.iter().all(|w| ww.contains(w)) || ww.iter().all(|w| nw.contains(w));
        shared.len() * 2 + if within { 3 } else { 0 }
    };
    let best = devs.iter().enumerate().map(|(i, d)| (score(&d.0), i)).filter(|(s, _)| *s >= 4).max_by_key(|(s, i)| (*s, usize::MAX - *i))?;
    Some(pick(best.1))
}

/// One way a camera can send pictures: FFmpeg's -pixel_format or -vcodec, the size, and the frame rate to ask for.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CamFormat { pub pix: Option<String>, pub codec: Option<String>, pub w: u32, pub h: u32, pub fps: String, pub fps_min: f64, pub fps_max: f64 }

/// FFmpeg's "-list_options" for a camera → the formats it can read. "unknown compression" (HDR P010 and the
/// like) is left out: FFmpeg can't read those.
pub(crate) fn parse_dshow_formats(text: &str) -> Vec<CamFormat> {
    let mut out = vec![];
    for l in text.lines() {
        let Some(i) = l.find("max s=") else { continue };
        let kv = |key: &str| -> Option<String> { let j = l.find(key)?; Some(l[j + key.len()..].split_whitespace().next()?.to_string()) };
        let (pix, codec) = (kv("pixel_format="), kv("vcodec="));
        if pix.is_none() && codec.is_none() { continue; }
        let mut max = l[i + 6..].split_whitespace();
        let Some((w, h)) = max.next().and_then(|s| s.split_once('x')).and_then(|(a, b)| Some((a.parse::<u32>().ok()?, b.parse::<u32>().ok()?))) else { continue };
        let fps_max = max.next().and_then(|s| s.strip_prefix("fps=")).unwrap_or("").to_string();
        let fps_min = l.find("min s=").and_then(|j| l[j..].split_whitespace().nth(2)).and_then(|s| s.strip_prefix("fps=")).unwrap_or("").to_string();
        let (fmin, fmax) = (fps_min.parse::<f64>().unwrap_or(0.0), fps_max.parse::<f64>().unwrap_or(0.0));
        // Up to 60 fps: the rate as the device lists it (59.9402 isn't 60), or 60 when it offers a range above it.
        let fps = if fmax <= 60.5 { fps_max } else if fmin > 0.0 && fmin <= 60.0 { "60".into() } else { fps_max };
        if fps.is_empty() || w == 0 || h == 0 { continue; }
        out.push(CamFormat { pix, codec, w, h, fps, fps_min: fmin, fps_max: fmax });
    }
    out
}

/// How cheap a format is to read: plain video first (no decoding), MJPEG after; 9 = FFmpeg can't read it.
fn format_rank(c: &CamFormat) -> u32 {
    match (c.pix.as_deref(), c.codec.as_deref()) {
        (Some("nv12"), _) => 0, (Some("yuyv422" | "uyvy422" | "yuv420p" | "yuvj422p" | "yuvj420p"), _) => 1, (Some(_), _) => 2, (_, Some("mjpeg")) => 3, _ => 9,
    }
}

/// The device's own format for OBS's Resolution / FPS (a source with "Custom" settings): that size, at the rate
/// the device lists closest to the one asked for (OBS's "60" is a card's 59.94 or 60.0002; a range that includes it
/// is asked for exactly). None when the device doesn't list that size (then its best is opened and scaled).
pub(crate) fn fit_format(f: &[CamFormat], size: Option<(u32, u32)>, fps: Option<&str>) -> Option<CamFormat> {
    let want = fps.and_then(|r| r.trim().parse::<f64>().ok()).filter(|r| *r > 0.0);
    let ok: Vec<&CamFormat> = f.iter().filter(|c| format_rank(c) < 9 && size.map(|(w, h)| c.w == w && c.h == h).unwrap_or(true)).collect();
    if ok.is_empty() { return None; }
    let Some(r) = want else {
        // Size only: its fastest rate up to 60, plain video first.
        let rate = |c: &CamFormat| c.fps.parse::<f64>().unwrap_or(0.0).min(60.0);
        return ok.into_iter().max_by(|a, b| rate(a).partial_cmp(&rate(b)).unwrap_or(std::cmp::Ordering::Equal).then(format_rank(b).cmp(&format_rank(a)))).cloned();
    };
    let inside = |c: &CamFormat| c.fps_min > 0.0 && c.fps_min <= r && r <= c.fps_max;
    let gap = |c: &CamFormat| -> f64 { if inside(c) { 0.0 } else { (c.fps_max - r).abs().min((c.fps_min - r).abs()) } };
    let best = ok.into_iter().min_by(|a, b| gap(a).partial_cmp(&gap(b)).unwrap_or(std::cmp::Ordering::Equal).then(format_rank(a).cmp(&format_rank(b))))?;
    // A rate it doesn't come close to (OBS's 60 on a 30-only camera): its best instead.
    if gap(best) > 1.5 { return None; }
    let mut c = best.clone();
    // In its range: ask for exactly that rate. Otherwise the rate it lists (59.94 for "60").
    if inside(best) && (r - c.fps_max).abs() > 0.01 { c.fps = fps.unwrap_or_default().trim().to_string(); }
    Some(c)
}

/// How to open a capture card or camera: the biggest picture up to 1920×1080 at up to 60 fps, as plain video
/// (no decoding) when it offers that. Only bigger ones: the smallest of those.
pub(crate) fn pick_format(f: &[CamFormat]) -> Option<CamFormat> {
    let ok: Vec<&CamFormat> = f.iter().filter(|c| format_rank(c) < 9).collect();
    let fits: Vec<&CamFormat> = ok.iter().copied().filter(|c| c.w <= 1920 && c.h <= 1080).collect();
    if fits.is_empty() { return ok.into_iter().min_by_key(|c| (c.w as u64 * c.h as u64, format_rank(c))).cloned(); }
    let rate = |c: &CamFormat| c.fps.parse::<f64>().unwrap_or(0.0).min(60.0);
    fits.into_iter().max_by(|a, b| {
        (a.w as u64 * a.h as u64).cmp(&(b.w as u64 * b.h as u64))
            .then(rate(a).partial_cmp(&rate(b)).unwrap_or(std::cmp::Ordering::Equal))
            .then(format_rank(b).cmp(&format_rank(a)))
    }).cloned()
}

/// A camera or capture card to show: the device (its name as saved), and OBS's resolution and frame rate when the
/// source had its own ("Resolution/FPS Type: Custom"). None = the device's best up to 1080p60 (see pick_format).
#[derive(Clone, PartialEq, Debug, Default)]
pub struct CamSpec { pub dev: String, pub size: Option<(u32, u32)>, pub fps: Option<String> }

impl CamFormat {
    /// FFmpeg's input options for this format.
    pub(crate) fn args(&self) -> Vec<String> {
        let mut v = vec!["-video_size".to_string(), format!("{}x{}", self.w, self.h), "-framerate".to_string(), self.fps.clone()];
        if let Some(p) = &self.pix { v.extend(["-pixel_format".to_string(), p.clone()]); } else if let Some(c) = &self.codec { v.extend(["-vcodec".to_string(), c.clone()]); }
        v
    }
}

/// The formats a device offers (FFmpeg's -list_options for "video=<input>"), asked once per device. A look that
/// found none is asked again after a minute, not every time.
pub(crate) fn device_formats(ff: &std::path::Path, input: &str) -> Vec<CamFormat> {
    static C: OnceLock<Mutex<std::collections::HashMap<String, (Instant, Vec<CamFormat>)>>> = OnceLock::new();
    let c = C.get_or_init(Default::default);
    if let Some((at, v)) = lock(c).get(input) { if !v.is_empty() || at.elapsed() < Duration::from_secs(60) { return v.clone(); } }
    let v = if crate::devfeed::test_camera().as_deref() == Some(input) {
        vec![CamFormat { pix: Some("yuyv422".into()), codec: None, w: 1280, h: 720, fps: "30".into(), fps_min: 30.0, fps_max: 30.0 }]
    } else {
        match cmd(&ff.to_path_buf()).args(["-hide_banner", "-list_options", "true", "-f", "dshow", "-i"]).arg(format!("video={input}")).stdin(Stdio::null()).output() {
            Ok(o) => parse_dshow_formats(&String::from_utf8_lossy(&o.stderr)),
            Err(_) => vec![],
        }
    };
    lock(c).insert(input.to_string(), (Instant::now(), v.clone()));
    v
}

/// The device name in an id as OBS saves it ("Elgato Game Capture HD:\\?\usb#…", or ":__elgato…" for Elgato's own
/// driver): the part before the ':' with OBS's escapes undone (#3A is ':', #22 is '#').
pub(crate) fn obs_device_name(id: &str) -> String {
    let cut = id.find(':').filter(|i| { let r = &id[i + 1..]; r.starts_with("\\") || r.starts_with("__") || r.starts_with('@') || r.starts_with('{') });
    let name = match cut { Some(i) => &id[..i], None => id };
    name.replace("#3A", ":").replace("#22", "#").trim().to_string()
}

const CARD_WORDS: [&str; 15] = ["elgato", "capture", "hd60", "4k60", "4k x", "4k s", "4k pro", "cam link", "avermedia", "live gamer", "magewell", "ripsaw", "genki", "hdmi", "usb video"];
const VIRTUAL_WORDS: [&str; 10] = ["virtual", "obs", "nvidia broadcast", "snap camera", "xsplit", "vcam", "droidcam", "iriun", "camo", "facecam"];

/// Does this device name look like a capture card (not a webcam, not a virtual camera)?
pub(crate) fn looks_like_card(name: &str) -> bool { let l = name.to_lowercase(); CARD_WORDS.iter().any(|w| l.contains(w)) && !VIRTUAL_WORDS.iter().any(|w| l.contains(w)) }

/// The capture card that's plugged in, for a capture card that isn't there under its saved name (OBS's "Elgato Game
/// Capture HD" for a card Windows now lists as "Elgato 4K X") or for a capture app's window (the 4K Capture Utility
/// that isn't running). Same brand first. None when `hint` isn't a capture card, or no card is plugged in.
pub(crate) fn best_capture_card(devs: &[(String, String)], hint: &str) -> Option<String> {
    let h = obs_device_name(hint).to_lowercase();
    let squashed = h.replace(' ', "").replace('.', "");
    let card_hint = looks_like_card(&h) || ["4kcaptureutility", "gamecapture", "elgato", "camerahub", "streamengine", "recentral"].iter().any(|w| squashed.contains(w));
    if !card_hint { return None; }
    let brand = ["elgato", "avermedia", "magewell", "razer", "genki", "evga"].into_iter().find(|b| h.contains(b));
    devs.iter().filter(|d| looks_like_card(&d.0))
        .max_by_key(|d| { let l = d.0.to_lowercase(); (brand.map(|b| l.contains(b)).unwrap_or(false), l.contains("4k")) })
        .map(|d| d.0.clone())
}

/// A program that's open and usually holds capture cards and cameras (only one program can have one open).
pub(crate) fn camera_holder() -> Option<&'static str> { crate::devfeed::holder() }
#[cfg(test)]
#[allow(dead_code)]
fn camera_holder_now() -> Option<&'static str> {
    const APPS: [(&str, &str); 18] = [
        ("obs64.exe", "OBS Studio"), ("obs32.exe", "OBS Studio"), ("obs.exe", "OBS Studio"), ("streamlabs obs.exe", "Streamlabs"),
        ("streamlabs desktop.exe", "Streamlabs"), ("camera hub.exe", "Elgato Camera Hub"), ("camerahub.exe", "Elgato Camera Hub"),
        ("4kcaptureutility.exe", "Elgato 4K Capture Utility"), ("egc4kcaptureutility.exe", "Elgato 4K Capture Utility"), ("gamecapture.exe", "Elgato Game Capture"),
        ("xsplit.core.exe", "XSplit"), ("vmix64.exe", "vMix"), ("twitchstudio.exe", "Twitch Studio"), ("prismlivestudio.exe", "PRISM Live Studio"),
        ("meld studio.exe", "Meld Studio"), ("windowscamera.exe", "the Windows Camera app"), ("zoom.exe", "Zoom"), ("ms-teams.exe", "Teams"),
    ];
    let mut sys = sysinfo::System::new();
    sys.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
    let running: Vec<String> = sys.processes().values().map(|p| p.name().to_string_lossy().to_lowercase()).collect();
    APPS.iter().find(|(exe, _)| running.iter().any(|r| r == exe)).map(|(_, n)| *n)
}

/// FFmpeg's complaints, shortened to what says why.
pub(crate) fn ffmpeg_reason(lines: &[String]) -> String {
    let useful: Vec<&String> = lines.iter().filter(|l| { let x = l.to_lowercase(); ["error", "could not", "cannot", "can't", "failed", "invalid", "not found", "no such", "busy", "in use"].iter().any(|k| x.contains(k)) }).collect();
    let pick: Vec<&String> = if useful.is_empty() { lines.iter().rev().take(1).collect() } else { useful.into_iter().rev().take(2).collect::<Vec<_>>().into_iter().rev().collect() };
    let s = pick.iter().map(|l| l.as_str()).collect::<Vec<_>>().join(" · ");
    if s.is_empty() { "it stopped without saying why".into() } else { s.chars().take(220).collect() }
}

/// Opens one layer on its own for a moment (three pictures). Err = FFmpeg's reason it couldn't.
fn probe_layer(ff: &PathBuf, canvas: (f64, f64), layer: &Layer) -> Result<(), String> {
    let one = Layout { canvas, background: "#000000".into(), layers: vec![layer.clone()], ..Default::default() };
    let (w, h) = if canvas.0 >= canvas.1 { (320, 180) } else { (180, 320) };
    let (mut args, temp) = compositor_args_out(ff, &one, w, h, 5, &Default::default(), false, None);
    args.extend(["-map", "[out]", "-frames:v", "3", "-f", "null", "-"].iter().map(|s| s.to_string()));
    let run = || -> Result<(), String> {
        let mut child = cmd(ff).args(&args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
        adopt(&child);
        let lines = Arc::new(Mutex::new(Vec::<String>::new()));
        let reader = child.stderr.take().map(|e| {
            let l2 = lines.clone();
            std::thread::spawn(move || for line in BufReader::new(e).lines().map_while(Result::ok) { let t = line.trim().to_string(); if !t.is_empty() { lock(&l2).push(t); } })
        });
        let started = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    if let Some(r) = reader { let _ = r.join(); }
                    return if status.success() { Ok(()) } else { Err(ffmpeg_reason(&lock(&lines))) };
                }
                // Opened, just slow to send pictures (a capture card with nothing plugged into it): fine.
                Ok(None) if started.elapsed() > Duration::from_secs(12) => { let _ = child.kill(); let _ = child.wait(); return Ok(()); }
                Ok(None) => std::thread::sleep(Duration::from_millis(100)),
                Err(e) => return Err(e.to_string()),
            }
        }
    };
    let res = run();
    for f in temp { let _ = std::fs::remove_file(f); }
    res
}

/// One window / game on its own. Err = why it can't be opened, in words for the canvas.
fn probe_fragile(ff: &PathBuf, canvas: (f64, f64), l: &Layer) -> Result<(), String> {
    if let Some(why) = quick_check(&l.kind) { return Err(why); }
    probe_layer(ff, canvas, l).map_err(|e| match &l.kind {
        LayerKind::Window(t) => format!("The window “{t}” couldn't be captured ({e})."),
        LayerKind::Game(Some(g)) => format!("{g} couldn't be captured ({e})."),
        _ => e,
    })
}

/// Tries each camera / window / game in `layers` on its own (all at once) → the ones that can't be opened, and why.
fn find_unopenable(ff: &PathBuf, canvas: (f64, f64), layers: &[Layer]) -> Vec<(LayerKind, String)> {
    let mut each: Vec<Layer> = vec![];
    for l in layers.iter().filter(|l| fragile(l)) { if !each.iter().any(|x| x.kind == l.kind) { each.push(l.clone()); } }
    let jobs: Vec<_> = each.into_iter().map(|l| { let ff = ff.clone(); std::thread::spawn(move || { let r = probe_fragile(&ff, canvas, &l); (l.kind, r) }) }).collect();
    jobs.into_iter().filter_map(|j| j.join().ok()).filter_map(|(k, r)| r.err().map(|e| (k, e))).collect()
}

/// Shows `layout` in the editor's preview (starts or updates the preview-only compositor). Not while live:
/// then the stream's compositor feeds the preview. A camera, window or game that can't be opened is left out (the
/// rest still shows, and the canvas says why) and tried again every 10 seconds.
/// Runs off the window's thread: starting the overlay browser and its pages takes seconds the first time.
pub fn preview_show(layout: Layout) { preview_show_at(0, layout) }
/// preview_show() for a slot: 0 the normal program scene, 1 the vertical one (side by side, or editing vertical).
pub fn preview_show_at(slot: usize, layout: Layout) {
    let slot = slot.min(1);
    if is_running_at(slot) { preview_stop_at(slot); return; }
    let Some(ff) = ffmpeg() else { return };
    let stops = preview_stops(slot).load(Ordering::SeqCst);
    let owner = 2 + slot;   // overlay / feed / device users 2 and 3 (0 and 1 are the streams)
    // Cameras and capture cards come from their shared readers (devfeed.rs), opened now if they aren't yet. One
    // that isn't there (unplugged, busy in another app) is left out with the reason and comes back as soon as it is.
    let cams: Vec<CamSpec> = layout.layers.iter().filter_map(|l| if let LayerKind::Camera(c) = &l.kind { Some(c.clone()) } else { None }).collect();
    let cam_ports = crate::devfeed::sync_for(owner, &cams, 5);
    let cams_down = cams_down_of(&cams);
    // Decide quickly: the editor reads this lock every second, so nothing slow happens while it's held.
    let mut left_out: Vec<(LayerKind, String)>;
    let mut retry: Vec<Layer> = vec![];
    let mut find_out = false;
    {
        let mut g = lock(preview_proc_at(slot));
        left_out = g.as_ref().map(|p| p.left_out.iter().filter(|(k, _)| layout.layers.iter().any(|l| &l.kind == k)).cloned().collect()).unwrap_or_default();
        if let Some(p) = g.as_mut() {
            if p.layout == layout && p.cams_down == cams_down && p.cam_ports == cam_ports {
                match p.child.try_wait().ok().flatten() {
                    // Running without some: look again every 10 seconds, or at once when a quick look says one's back
                    // (the game started, the window opened).
                    None if !p.left_out.is_empty() && (p.checked.elapsed() > Duration::from_secs(10) || p.left_out.iter().any(|(k, why)| why.contains("(it comes back when it") && quick_check(k).is_none())) => {
                        p.checked = Instant::now();
                        retry = layout.layers.iter().filter(|l| p.left_out.iter().any(|x| x.0 == l.kind)).cloned().collect();
                    }
                    // Running, but some overlays didn't load: try them again now and then.
                    None if p.partial && p.started.elapsed() > Duration::from_secs(15) => {}
                    None => return,
                    // Stopped by itself straight away with a window or game in it: find out which one.
                    Some(_) if p.started.elapsed() < Duration::from_secs(8) && layout.layers.iter().any(|l| fragile(l) && !left_out.iter().any(|x| x.0 == l.kind)) => find_out = true,
                    // Stopped otherwise: wait a little, then try again (something it needed may be there by then).
                    Some(_) if p.started.elapsed() < Duration::from_secs(20) => return,
                    Some(_) => {}
                }
            }
        }
    }
    let tried = |left: &[(LayerKind, String)]| -> Vec<Layer> { layout.layers.iter().filter(|l| fragile(l) && !left.iter().any(|x| x.0 == l.kind)).cloned().collect() };
    if find_out {
        preview_probing(slot).store(true, Ordering::SeqCst);
        *lock(preview_note_cell_at(slot)) = "Checking which window or game didn't open…".into();
        let mut bad = find_unopenable(&ff, layout.canvas, &tried(&left_out));
        preview_probing(slot).store(false, Ordering::SeqCst);
        // Each one opens on its own, but together they stopped the picture: leave them out for now, try again soon.
        if bad.is_empty() { bad = tried(&left_out).iter().map(|l| (l.kind.clone(), format!("{} stopped the preview, so it's left out for now (trying again every 10 seconds).", fragile_label(&l.kind)))).collect(); }
        bad.dedup_by(|a, b| a.0 == b.0);
        left_out.extend(bad);
    } else if !retry.is_empty() {
        let still = find_unopenable(&ff, layout.canvas, &retry);
        let distinct = { let mut v: Vec<&LayerKind> = vec![]; for l in &retry { if !v.contains(&&l.kind) { v.push(&l.kind); } } v.len() };
        if still.len() == distinct {
            // Nothing came back: keep going as it is, with the latest reasons.
            let mut g = lock(preview_proc_at(slot));
            if let Some(p) = g.as_mut() {
                p.left_out = still;
                let why = p.left_out.iter().chain(p.cams_down.iter()).map(|x| x.1.as_str()).collect::<Vec<_>>().join(" ");
                *lock(preview_note_cell_at(slot)) = format!("{} {why}", p.base_note).trim().to_string();
            }
            return;
        }
        left_out = still;
    }
    // Quick looks before starting (no FFmpeg, nothing to wait for): a game that isn't running, a window that isn't open.
    for l in tried(&left_out) { if let Some(why) = quick_check(&l.kind) { if !left_out.iter().any(|x| x.0 == l.kind) { left_out.push((l.kind.clone(), why)); } } }
    // The old one goes first.
    if let Some(mut p) = lock(preview_proc_at(slot)).take() { let _ = p.child.kill(); let _ = p.child.wait(); for f in p.temp { let _ = std::fs::remove_file(f); } }
    let mut shown = layout.clone();
    shown.layers.retain(|l| !left_out.iter().chain(cams_down.iter()).any(|x| x.0 == l.kind));
    let specs: Vec<crate::overlay::PageSpec> = shown.layers.iter().filter_map(|l| if let LayerKind::Web(s) = &l.kind { Some(s.clone()) } else { None }).collect();
    let mut want = specs.clone(); want.extend(shown.keep.iter().cloned());
    // The first time, the hidden browser and every overlay page start up (a few seconds): say so on the canvas.
    let (frames, _, at) = preview_frame_at(slot);
    if !want.is_empty() && (frames == 0 || at.elapsed() > Duration::from_secs(3)) { *lock(preview_note_cell_at(slot)) = "Loading the overlays…".into(); }
    let mut note = String::new();
    // At the preview's own 5 pictures a second (pages and feeds aren't made faster than they're used).
    let mut ports = match crate::overlay::sync_for(owner, &want, 5) { Ok(p) => p, Err(e) => { note = e; Default::default() } };
    ports.extend(crate::feeds::sync_for(owner, &feed_specs(&shown), 5));
    let cam_ports_then = cam_ports.clone();
    ports.extend(cam_ports);
    let (_, gone) = ready_layout(&shown, &ports);
    if !gone.is_empty() { note = format!("{note} Left out of the preview because they couldn't be opened: {}.", gone.join(", ")).trim().to_string(); }
    let base_note = note.clone();
    for (_, why) in left_out.iter().chain(cams_down.iter()) { note = format!("{note} {why}").trim().to_string(); }
    *lock(preview_note_cell_at(slot)) = note;
    let partial = !gone.is_empty();
    let (w, h) = if shown.canvas.0 >= shown.canvas.1 { (960, 540) } else { (540, 960) };
    // 5 fps: plenty for placing things, and light on the CPU.
    let (mut args, temp) = compositor_args_out(&ff, &shown, w, h, 5, &ports, false, Some(preview_port_at(slot)));
    args.insert(0, "-nostats".into());   // its complaints are read line by line (no endless progress line)
    lock(preview_errs_at(slot)).clear();
    match cmd(&ff).args(&args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn() {
        Ok(mut child) => {
            adopt(&child);
            // Stopped while this was starting (left the editor, went live): it doesn't stay on.
            if preview_stops(slot).load(Ordering::SeqCst) != stops { let _ = child.kill(); let _ = child.wait(); for f in temp { let _ = std::fs::remove_file(f); } return; }
            // FFmpeg's complaints, kept so the editor can say why the preview isn't drawing (preview_problem).
            if let Some(err) = child.stderr.take() {
                std::thread::Builder::new().name("preview-err".into()).spawn(move || {
                    for line in BufReader::new(err).lines().map_while(Result::ok) {
                        let l = line.trim();
                        if l.is_empty() || l.starts_with("frame=") || l.starts_with("  ") { continue; }
                        let mut e = lock(preview_errs_at(slot));
                        e.push_back(l.chars().take(300).collect());
                        while e.len() > 40 { e.pop_front(); }
                    }
                }).ok();
            }
            *lock(preview_proc_at(slot)) = Some(PreviewProc { child, layout, temp, started: Instant::now(), partial, left_out, checked: Instant::now(), cams_down, base_note, cam_ports: cam_ports_then });
        }
        Err(e) => { lock(preview_errs_at(slot)).push_back(format!("FFmpeg didn't start: {e}")); }
    }
}

/// The cameras in `cams` whose device isn't available right now, with the reason.
fn cams_down_of(cams: &[CamSpec]) -> Vec<(LayerKind, String)> {
    let mut v: Vec<(LayerKind, String)> = vec![];
    for c in cams {
        if let Some(crate::devfeed::DevState::Failed(why)) = crate::devfeed::state(&crate::devfeed::key(c)) {
            if !v.iter().any(|x| x.0 == LayerKind::Camera(c.clone())) { v.push((LayerKind::Camera(c.clone()), why)); }
        }
    }
    v
}

/// quick_check for the editor's own feeds (editfeed.rs).
#[cfg(not(target_os = "android"))]
pub(crate) fn quick_check_pub(k: &LayerKind) -> Option<String> { quick_check(k) }

/// A quick look (no FFmpeg) at whether a window or game can be captured: Some(why not) when the game isn't running
/// or the window isn't open; None when it might be (FFmpeg then tells).
fn quick_check(k: &LayerKind) -> Option<String> {
    match k {
        LayerKind::Game(Some(g)) => (crate::devfeed::running(g) == Some(false)).then(|| format!("{g} isn't running, so its game capture is left out (it comes back when it starts).")),
        #[cfg(target_os = "windows")]
        LayerKind::Window(t) => (!crate::golive_engine::windows().iter().any(|w| w == t)).then(|| format!("The window “{t}” isn't open, so it's left out (it comes back when it opens).")),
        _ => None,
    }
}

fn preview_note_cell_at(slot: usize) -> &'static Mutex<String> { static N: OnceLock<[Mutex<String>; 2]> = OnceLock::new(); &N.get_or_init(|| [Mutex::new(String::new()), Mutex::new(String::new())])[slot.min(1)] }

/// What's left out of the editor's preview and why (overlays that didn't load, a busy camera); empty when all is there.
pub fn preview_note() -> String { preview_note_at(0) }
pub fn preview_note_at(slot: usize) -> String { lock(preview_note_cell_at(slot)).clone() }

fn preview_errs_at(slot: usize) -> &'static Mutex<VecDeque<String>> { static E: OnceLock<[Mutex<VecDeque<String>>; 2]> = OnceLock::new(); &E.get_or_init(|| [Mutex::new(VecDeque::new()), Mutex::new(VecDeque::new())])[slot.min(1)] }

/// The preview compositor's last lines (tests and debugging).
pub fn preview_log() -> Vec<String> { lock(preview_errs_at(0)).iter().cloned().collect() }

/// Why the editor's preview isn't drawing, in FFmpeg's words, when its compositor has stopped (None while it runs).
pub fn preview_problem() -> Option<String> { preview_problem_at(0) }
pub fn preview_problem_at(slot: usize) -> Option<String> {
    if preview_probing(slot).load(Ordering::SeqCst) { return None; }
    let exited = { let Ok(mut g) = preview_proc_at(slot).try_lock() else { return None }; match g.as_mut() { Some(p) => p.child.try_wait().ok().flatten().is_some(), None => false } };
    if !exited { return None; }
    let e = lock(preview_errs_at(slot));
    let useful: Vec<&String> = e.iter().filter(|l| { let x = l.to_lowercase(); x.contains("error") || x.contains("no such") || x.contains("invalid") || x.contains("failed") || x.contains("could not") || x.contains("cannot") || x.contains("not found") }).collect();
    let pick: Vec<&String> = if useful.is_empty() { e.iter().rev().take(2).collect::<Vec<_>>().into_iter().rev().collect() } else { useful.into_iter().rev().take(3).collect::<Vec<_>>().into_iter().rev().collect() };
    Some(if pick.is_empty() { "The preview stopped without saying why.".to_string() } else { pick.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(" · ") })
}

/// Stops the preview-only compositor (leaving the editor, minimizing, going live, turning previews off).
pub fn preview_stop() { preview_stop_at(0) }
pub fn preview_stop_at(slot: usize) {
    preview_stops(slot).fetch_add(1, Ordering::SeqCst);
    lock(preview_note_cell_at(slot)).clear();
    if let Some(mut p) = lock(preview_proc_at(slot)).take() { let _ = p.child.kill(); let _ = p.child.wait(); for f in p.temp { let _ = std::fs::remove_file(f); } crate::overlay::release(2 + slot.min(1)); crate::feeds::release(2 + slot.min(1)); }
    crate::devfeed::release(2 + slot.min(1));
}

// ---- Running ----

struct Running {
    stop: Arc<AtomicBool>,
    encoder: Option<Child>,
    compositor: Arc<Mutex<Option<Child>>>,
    layout: Layout,
    plan: Plan,
    frame: Arc<Mutex<Arc<Vec<u8>>>>,
    comp_gen: Arc<AtomicU64>,
    temp: Vec<PathBuf>,
    /// Cameras, windows and games left out because they couldn't be opened (and why).
    left_out: Vec<(LayerKind, String)>,
}

fn running_at(inst: usize) -> &'static Mutex<Option<Running>> { static R: OnceLock<[Mutex<Option<Running>>; 2]> = OnceLock::new(); &R.get_or_init(|| [Mutex::new(None), Mutex::new(None)])[inst.min(1)] }

type Sinks = Arc<Mutex<Vec<(Box<dyn Write + Send>, Arc<AtomicBool>)>>>;
/// More places pipeline `inst`'s raw pictures go (Twitch Enhanced Broadcasting's encoder, the recording), until
/// their stop flag is set or writing fails. Kept outside the pipeline, so they carry on when it restarts (going
/// live or ending the stream while recording keeps the same recording).
fn raw_sinks_at(inst: usize) -> &'static Sinks { static S: OnceLock<[Sinks; 2]> = OnceLock::new(); &S.get_or_init(Default::default)[inst.min(1)] }
/// Drops the sinks that were asked to stop (closing them), without waiting for the next picture.
fn prune_raw_sinks(inst: usize) { lock(raw_sinks_at(inst)).retain(|(_, st)| !st.load(Ordering::Relaxed)); }

pub fn is_running() -> bool { is_running_at(0) }
pub fn is_running_at(inst: usize) -> bool {
    #[cfg(target_os = "android")]
    if inst == 0 { return crate::mobile_live::is_running(); }
    lock(running_at(inst)).is_some()
}

fn host_of(url: &str) -> String { url.split("://").nth(1).unwrap_or(url).split('/').next().unwrap_or("").to_lowercase() }

/// Starts streaming (and/or recording). Returns an error to show if it can't start.
pub fn start(plan: Plan, layout: Layout) -> Result<(), String> { start_at(0, plan, layout) }

/// Starts pipeline `inst` (0 main, 1 vertical). The vertical one shares the main one's audio.
pub fn start_at(inst: usize, plan: Plan, layout: Layout) -> Result<(), String> {
    // The phone: camera + microphone straight to the platforms (mobile_live.rs).
    #[cfg(target_os = "android")]
    { let _ = &layout; if inst != 0 { return Err("The vertical stream comes from the PC app.".into()); } let front = plan.opts.front_camera; return crate::mobile_live::start(plan, front); }
    #[cfg(not(target_os = "android"))]
    if !cfg!(target_os = "windows") { return Err("Streaming needs Windows or the Android app.".into()); }
    if is_running_at(inst) { return Ok(()); }
    if inst == 0 { preview_stop(); }
    let ff = ffmpeg().ok_or("The streaming engine (FFmpeg) isn't installed. Put ffmpeg.exe next to Xtreme Cast or in C:\\ffmpeg\\bin.")?;
    if plan.outputs.is_empty() && plan.record.is_none() && !plan.relay_only { return Err("Pick a platform to go live on.".into()); }
    let relay_only = plan.relay_only && plan.outputs.is_empty() && plan.record.is_none();
    let enc_codec = pick_encoder(&ff, &plan.encoder);
    let codec = if relay_only { "none" } else { enc_codec.ok_or("No video encoder works on this PC.")? };
    let mut plan = plan;
    // Sized for the encoder that will be used even when this pipeline only makes pictures (for the recording or
    // Twitch's encoder), so the picture size stays the same when going live or ending the stream mid-recording.
    let software = matches!(enc_codec, Some("libx264" | "h264_mf"));
    let mut note = String::new();
    if software && (plan.width * plan.height > 1280 * 720 || plan.fps > 30) {
        if plan.height > plan.width { plan.width = 720; plan.height = 1280; } else { plan.width = 1280; plan.height = 720; }
        plan.fps = plan.fps.min(30); plan.bitrate = plan.bitrate.min(4500);
        note = "No hardware video encoder on this PC, so the stream and recordings run at 720p 30 fps to keep the CPU low.".into();
    }
    if inst == 0 { lock(log_cell()).clear(); }
    set_status_at(inst, |s| { *s = Status { state: State::Starting, encoder: codec.into(), note: note.clone(), dests: plan.outputs.iter().filter_map(|o| o.platform.map(|p| (p, DestState::Connecting, String::new()))).collect(), ..Default::default() }; });

    let (w, h, fps) = (plan.width & !1, plan.height & !1, plan.fps.clamp(10, 60));
    // Ichirin's button: the main pipeline decides whether this stream runs behind (the mixer delays the sound);
    // the vertical one matches it. The picture gets the same offset, so both stay in step.
    // (A recording that carries on across this restart keeps the delay it started with, so it stays in step.)
    let delay = if inst == 0 { crate::censor::begin_session(is_recording()).1 } else { crate::censor::session_delay() };
    let vl = std::net::TcpListener::bind("127.0.0.1:0").map_err(|e| format!("Couldn't start: {e}"))?;
    let al = std::net::TcpListener::bind("127.0.0.1:0").map_err(|e| format!("Couldn't start: {e}"))?;
    let (vp, ap) = (vl.local_addr().map_err(|e| e.to_string())?.port(), al.local_addr().map_err(|e| e.to_string())?.port());

    // Encoder: steady raw frames + mixer audio in, H.264 + AAC out to every platform (and the recording).
    let mut targets: Vec<String> = plan.outputs.iter().map(|o| format!("[f=flv:onfail=ignore]{}", o.url)).collect();
    // The recording: in the same encode ("Same as stream"), or its own higher-quality encode (hardware
    // encoders only, so the CPU isn't doing two encodes).
    let rec_own = plan.record.as_ref().and_then(|_| if software { None } else { rec_bitrate(&plan.opts.rec_quality, plan.bitrate) });
    // The stream's bytes so far, counted from FFmpeg's per-packet sizes (when it can give them).
    let counted = !relay_only && !targets.is_empty() && has_packet_stats(&ff);
    let sent = Arc::new(AtomicU64::new(0));
    let rec_path = plan.record.as_ref().map(|r| r.to_string_lossy().replace('\\', "/"));
    let (mux, _) = rec_muxer(&plan.opts.rec_format);
    if let (Some(r), None) = (&rec_path, rec_own) { targets.push(format!("[{mux}:onfail=ignore]{r}")); }
    let mut args: Vec<String> = ["-hide_banner", "-loglevel", "warning", "-stats_period", "1", "-progress", "pipe:1"].iter().map(|s| s.to_string()).collect();
    args.extend(raw_video_input(w, h, fps, vp));
    args.extend(["-f", "s16le", "-ar", "48000", "-ac", "2", "-thread_queue_size", "256", "-i", &format!("tcp://127.0.0.1:{ap}")].iter().map(|s| s.to_string()));
    if !targets.is_empty() {
        args.extend(["-map", "0:v", "-map", "1:a"].iter().map(|s| s.to_string()));
        args.extend(encoder_args(codec, &plan, &cbr_fill(&ff, codec)));
        // Every packet's size on stderr, for the bitrate really going out (FFmpeg can't say with several outputs).
        if counted { args.extend(["-stats_mux_pre", "pipe:2", "-stats_mux_pre_fmt", "xcpkt {size}"].iter().map(|s| s.to_string())); }
        args.extend(["-c:a", "aac", "-b:a", &format!("{}k", plan.audio_bitrate.clamp(64, 320)), "-ar", "48000", "-f", "tee", &targets.join("|")].iter().map(|s| s.to_string()));
    }
    if let (Some(r), Some(kb)) = (&rec_path, rec_own) {
        args.extend(["-map", "0:v", "-map", "1:a"].iter().map(|s| s.to_string()));
        args.extend(encoder_args_at(codec, &plan, kb, true, &[]));
        let mut m: Vec<String> = vec!["-c:a".into(), "aac".into(), "-b:a".into(), "320k".into(), "-ar".into(), "48000".into()];
        let (f, flags) = match plan.opts.rec_format.as_str() { "Hybrid MP4" => ("mp4", Some("+frag_keyframe+empty_moov+default_base_moof")), "MP4" => ("mp4", Some("+faststart")), "MOV" => ("mov", Some("+faststart")), _ => ("matroska", None) };
        m.extend(["-f".into(), f.into()]);
        if let Some(fl) = flags { m.extend(["-movflags".into(), fl.into()]); }
        m.push(r.clone());
        args.extend(m);
    }
    let mut enc = if relay_only { None } else {
        let e = cmd(&ff).args(&args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| format!("Couldn't start the encoder: {e}"))?;
        adopt(&e);
        Some(e)
    };
    if relay_only { set_status_at(inst, |s| s.state = State::Live); }
    let raw_sinks = raw_sinks_at(inst).clone();

    let stop = Arc::new(AtomicBool::new(false));
    let frame_len = (w * h * 3 / 2) as usize;
    // Black until the first real frame (Y=16, U=V=128).
    let mut black = vec![16u8; (w * h) as usize]; black.resize(frame_len, 128);
    let frame: Arc<Mutex<Arc<Vec<u8>>>> = Arc::new(Mutex::new(Arc::new(black)));

    // Video: one frame every 1/fps, always (repeats the last frame while a scene is switching).
    // Ichirin's button: the picture goes out `delay` late, like the mixer's sound, so every encoder (stream,
    // recording, vertical, Twitch's) gets the two in step and in real time; black until the delay has filled.
    let delay_frames = (delay * fps as f64).round() as usize;
    { let (stop, frame, sinks) = (stop.clone(), frame.clone(), raw_sinks.clone());
      std::thread::Builder::new().name("engine-video".into()).spawn(move || {
          let blank = lock(&frame).clone();
          let mut later: VecDeque<Arc<Vec<u8>>> = VecDeque::with_capacity(delay_frames + 1);
          let stalls = std::env::var_os("XTREME_STALLS").is_some();
          // The encoder connects first (none in pictures-only mode).
          let mut sock = if relay_only { None } else {
              let _ = vl.set_nonblocking(false);
              let Ok((s, _)) = vl.accept() else { return };
              let _ = s.set_nodelay(true);
              Some(s)
          };
          let start = Instant::now();
          let mut n: u64 = 0;
          while !stop.load(Ordering::Relaxed) {
              let due = start + Duration::from_secs_f64(n as f64 / fps as f64);
              let now = Instant::now();
              if due > now { std::thread::sleep(due - now); }
              n += 1;
              let latest = lock(&frame).clone();
              let f = if delay_frames == 0 { latest } else {
                  later.push_back(latest);
                  if later.len() > delay_frames { later.pop_front().unwrap_or_else(|| blank.clone()) } else { blank.clone() }
              };
              if let Some(s) = sock.as_mut() {
                  let w0 = Instant::now();
                  if s.write_all(&f).is_err() { break; }
                  // XTREME_STALLS=1: say when the encoder kept the sender waiting (it should never, now).
                  if stalls { let ms = w0.elapsed().as_millis(); if ms > 40 { log(&format!("stall: frame {n} waited {ms} ms, {:.0} ms behind", (Instant::now() - start).as_secs_f64() * 1000.0 - n as f64 * 1000.0 / fps as f64)); } }
              }
              let mut sk = lock(&sinks);
              if !sk.is_empty() { sk.retain_mut(|(w, st)| !st.load(Ordering::Relaxed) && w.write_all(&f).is_ok()); }
              drop(sk);
              if relay_only { set_status_at(inst, |s| s.frames = n); }
          }
      }).ok(); }
    // Audio: the mixer, in real time.
    { let stop = stop.clone();
      std::thread::Builder::new().name("engine-audio".into()).spawn(move || {
          // Pictures-only main pipeline: the mixer still runs (Twitch Enhanced Broadcasting takes a copy).
          if relay_only { if inst == 0 { crate::audio::engine().mix_to(std::io::sink(), stop); } return; }
          let Ok((sock, _)) = al.accept() else { return };
          let _ = sock.set_nodelay(true);
          // The main stream runs the mixer; the vertical stream gets a copy of the same sound.
          if inst == 0 { crate::audio::engine().mix_to(sock, stop); } else { crate::audio::engine().add_sink(Box::new(sock), stop); }
      }).ok(); }
    // Progress (frame=, fps=, bitrate=, drop_frames=, progress=) every second.
    if let Some(out) = enc.as_mut().and_then(|e| e.stdout.take()) {
        let target = plan.bitrate as f64 + plan.audio_bitrate as f64;
        let sent = sent.clone();
        std::thread::Builder::new().name("engine-progress".into()).spawn(move || {
            // Bitrate: FFmpeg reports it as N/A when sending to several places at once, so it's worked out
            // from the packets' sizes (or the bytes written, total_size) between updates; the target as a last resort.
            let mut last_size: Option<(u64, Instant)> = None;
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                let Some((k, v)) = line.split_once('=') else { continue };
                let v = v.trim();
                if k == "total_size" {
                    let n = if counted { Ok(sent.load(Ordering::Relaxed)) } else { v.parse::<u64>() };
                    if let Ok(n) = n {
                        let now = Instant::now();
                        if let Some((p, t)) = last_size { let dt = now.duration_since(t).as_secs_f64(); if dt > 0.3 && n >= p { let kb = (n - p) as f64 * 8.0 / 1000.0 / dt; set_status_at(inst, |s| s.kbps = kb.round()); } }
                        last_size = Some((n, now));
                    } else { set_status_at(inst, |s| if s.frames > 0 { s.kbps = target; }); }
                    continue;
                }
                set_status_at(inst, |s| match k {
                    "frame" => { if let Ok(f) = v.parse() { s.frames = f; if f > 0 && s.state == State::Starting { s.state = State::Live; } } }
                    "fps" => { s.fps = v.parse().unwrap_or(s.fps); }
                    "bitrate" => { if let Ok(b) = v.trim_end_matches("kbits/s").parse::<f64>() { s.kbps = b.round(); } }
                    "drop_frames" => { s.dropped = v.parse().unwrap_or(s.dropped); }
                    "progress" if v == "continue" => { for d in s.dests.iter_mut() { if d.1 == DestState::Connecting && s.frames > (fps as u64) * 2 { d.1 = DestState::Live; } } }
                    _ => {}
                });
            }
        }).ok();
    }
    // Warnings and errors: which platform failed, and why.
    if let Some(err) = enc.as_mut().and_then(|e| e.stderr.take()) {
        let hosts: Vec<(Platform, String)> = plan.outputs.iter().filter_map(|o| o.platform.map(|p| (p, host_of(&o.url)))).collect();
        // FFmpeg's messages name the output address, which ends in the stream key. They're kept for error messages
        // shown on screen (where a screen capture could put them on stream), so the keys are blanked out first.
        let keys: Vec<String> = plan.outputs.iter().filter_map(|o| o.url.rsplit('/').next().map(str::to_string)).filter(|k| k.len() >= 4).collect();
        std::thread::Builder::new().name("engine-log".into()).spawn(move || {
            for line in BufReader::new(err).lines().map_while(Result::ok) {
                // A packet going out (-stats_mux_pre): counted, not logged. (Its line can come out glued to a message.)
                let line = match line.find("xcpkt ") {
                    Some(i) => { let n = line[i + 6..].trim(); if let Ok(b) = n.parse::<u64>() { sent.fetch_add(b, Ordering::Relaxed); } if i == 0 { continue; } line[..i].to_string() }
                    None => line,
                };
                let line = keys.iter().fold(line, |l, k| l.replace(k.as_str(), "••••"));
                log(&line);
                let low = line.to_lowercase();
                if !(low.contains("error") || low.contains("failed") || low.contains("refused") || low.contains("timed out") || low.contains("cannot open connection")) { continue; }
                // The first reason found for a platform wins (later lines are usually knock-on effects).
                for (p, host) in &hosts {
                    if !host.is_empty() && low.contains(host.as_str()) {
                        let why = if low.contains("cannot open connection") || low.contains("refused") || low.contains("timed out") || low.contains("-138") || low.contains("-10061") || low.contains("network") { "couldn't connect (check your internet and the server address)" }
                            else if low.contains("error opening") || low.contains("i/o error") || low.contains("broken pipe") || low.contains("end of file") { "the platform closed the connection (usually a wrong or expired stream key)" }
                            else { "the platform didn't accept the stream" };
                        set_status_at(inst, |s| { if let Some(d) = s.dests.iter_mut().find(|d| d.0 == *p && d.1 != DestState::Error) { d.1 = DestState::Error; d.2 = why.into(); } });
                    }
                }
            }
        }).ok();
    }
    let comp = Arc::new(Mutex::new(None));
    let comp_gen = Arc::new(AtomicU64::new(0));
    let mut r = Running { stop, encoder: enc, compositor: comp, layout: Layout::default(), plan: plan.clone(), frame, comp_gen, temp: vec![], left_out: vec![] };
    start_compositor(inst, &ff, &mut r, layout, w, h, fps, vec![]);
    *lock(running_at(inst)) = Some(r);
    // Watchdog: if the encoder ends by itself, say why.
    std::thread::Builder::new().name("engine-watch".into()).spawn(move || loop {
        std::thread::sleep(Duration::from_millis(500));
        let mut g = lock(running_at(inst));
        let Some(r) = g.as_mut() else { return };
        let ended = match r.encoder.as_mut() { Some(e) => e.try_wait().ok().flatten(), None => None };
        if let Some(code) = ended {
            // In plain words: which platforms failed and why; otherwise the last thing FFmpeg said.
            let st = status_at(inst);
            let failed: Vec<String> = st.dests.iter().filter(|d| d.1 == DestState::Error).map(|d| format!("{}: {}", d.0.label(), d.2)).collect();
            let tail = log_tail(4).join(" · ");
            let reason = if !failed.is_empty() { format!("Couldn't go live. {}.", failed.join("; ")) }
                else if tail.is_empty() { format!("The encoder stopped (code {}).", code.code().unwrap_or(-1)) }
                else { format!("The stream stopped: {tail}") };
            r.stop.store(true, Ordering::Relaxed);
            if let Some(mut c) = lock(&r.compositor).take() { let _ = c.kill(); }
            for f in &r.temp { let _ = std::fs::remove_file(f); }
            *g = None;
            crate::overlay::release(inst);
            crate::feeds::release(inst);
            crate::devfeed::release(inst);
            set_status_at(inst, |s| { if s.state != State::Stopping { s.state = State::Failed(reason.clone()); } else { s.state = State::Idle; } for d in s.dests.iter_mut() { if d.1 != DestState::Error { d.1 = DestState::Off; } } });
            return;
        }
    }).ok();
    Ok(())
}

/// The Spout / NDI feeds a layout uses.
fn feed_specs(layout: &Layout) -> Vec<crate::feeds::FeedSpec> {
    layout.layers.iter().filter_map(|l| if let LayerKind::Feed(s) = &l.kind { Some(s.clone()) } else { None }).collect()
}

/// Starts (or restarts) pipeline `inst`'s compositor for `layout`, leaving out the cameras, windows and games in
/// `left_out` (ones that couldn't be opened: one of those stops the whole picture).
fn start_compositor(inst: usize, ff: &PathBuf, r: &mut Running, layout: Layout, w: u32, h: u32, fps: u32, left_out: Vec<(LayerKind, String)>) {
    // The old one goes first: a camera can only be opened by one program at a time.
    if let Some(mut c) = lock(&r.compositor).take() { let _ = c.kill(); let _ = c.wait(); }
    for f in r.temp.drain(..) { let _ = std::fs::remove_file(f); }
    // What's drawn; `layout` (the scene as asked for) is what's remembered, so the same scene doesn't restart.
    let requested = layout;
    // Cameras and capture cards from their shared readers (devfeed.rs): opened now if they aren't yet, and one that
    // isn't available is left out until it is (the watcher below puts it back).
    let cams: Vec<CamSpec> = requested.layers.iter().filter_map(|l| if let LayerKind::Camera(c) = &l.kind { Some(c.clone()) } else { None }).collect();
    let cam_ports = crate::devfeed::sync_for(inst, &cams, fps);
    let cams_down = cams_down_of(&cams);
    // Quick looks first: a game that isn't running or a window that isn't open is left out without trying it.
    let mut left_out = left_out;
    for l in requested.layers.iter().filter(|l| fragile(l)) { if !left_out.iter().any(|x| x.0 == l.kind) { if let Some(why) = quick_check(&l.kind) { left_out.push((l.kind.clone(), why)); } } }
    let layout = { let mut x = requested.clone(); x.layers.retain(|l| !left_out.iter().chain(cams_down.iter()).any(|k| k.0 == l.kind)); x };
    r.left_out = left_out.clone();
    let specs: Vec<crate::overlay::PageSpec> = layout.layers.iter().filter_map(|l| if let LayerKind::Web(s) = &l.kind { Some(s.clone()) } else { None }).collect();
    let mut want = specs.clone(); want.extend(layout.keep.iter().cloned());
    let mut ports = match crate::overlay::sync_for(inst, &want, fps) { Ok(p) => p, Err(e) => { set_status_at(inst, |s| s.note = e); Default::default() } };
    // "Refresh browser when scene becomes active": pages that just came on screen start over.
    let before: Vec<String> = r.layout.layers.iter().filter_map(|l| if let LayerKind::Web(s) = &l.kind { Some(s.key.clone()) } else { None }).collect();
    if !before.is_empty() || r.comp_gen.load(Ordering::Relaxed) > 0 {
        for s in specs.iter().filter(|s| s.refresh_on_show && !before.contains(&s.key)) { crate::overlay::reload(&s.key); }
    }
    ports.extend(crate::feeds::sync_for(inst, &feed_specs(&layout), fps.min(60)));
    let cam_ports_then = cam_ports.clone();
    ports.extend(cam_ports);
    if !cams_down.is_empty() || !left_out.is_empty() {
        let why = left_out.iter().chain(cams_down.iter()).map(|x| x.1.as_str()).collect::<Vec<_>>().join(" ");
        set_status_at(inst, |s| s.note = format!("{why} The rest of the scene keeps going."));
    }
    // Overlays that didn't open are left out (the stream keeps going) and named in the note.
    let (_, gone) = ready_layout(&layout, &ports);
    if !gone.is_empty() {
        let why = lock(status_cell(inst)).note.clone();
        let msg = format!("Left out because they couldn't be opened: {}.", gone.join(", "));
        set_status_at(inst, |s| s.note = if why.is_empty() || why.starts_with("Left out because") { msg } else { format!("{why} {msg}") });
    }
    // Each stream's compositor feeds its own canvas's preview (the vertical stream the vertical one).
    let (args, temp) = compositor_args_out(ff, &layout, w, h, fps, &ports, true, Some(preview_port_at(inst)));
    log(&format!("compositor: {}", args.join(" ")));
    #[cfg(debug_assertions)] { let _ = std::fs::write(std::env::temp_dir().join("xc-compositor-args.json"), serde_json::to_string(&args).unwrap_or_default()); }
    r.temp = temp;
    r.layout = requested.clone();
    let gen = r.comp_gen.fetch_add(1, Ordering::Relaxed) + 1;
    let child = cmd(ff).args(&args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
    let Ok(mut child) = child else { set_status_at(inst, |s| s.note = "Couldn't start the capture.".into()); return };
    adopt(&child);
    let frame_len = (w * h * 3 / 2) as usize;
    if let Some(mut out) = child.stdout.take() {
        let (frame, cg, stop) = (r.frame.clone(), r.comp_gen.clone(), r.stop.clone());
        std::thread::Builder::new().name("engine-frames".into()).spawn(move || {
            let mut buf = vec![0u8; frame_len];
            while !stop.load(Ordering::Relaxed) && cg.load(Ordering::Relaxed) == gen {
                if out.read_exact(&mut buf).is_err() { break; }
                // Publish this frame; reuse the previous buffer if nobody's still sending it.
                let old = std::mem::replace(&mut *lock(&frame), Arc::new(std::mem::take(&mut buf)));
                buf = Arc::try_unwrap(old).unwrap_or_else(|_| vec![0u8; frame_len]);
                if buf.len() != frame_len { buf = vec![0u8; frame_len]; }
            }
        }).ok();
    }
    if let Some(err) = child.stderr.take() {
        std::thread::Builder::new().name("engine-capture-log".into()).spawn(move || {
            for line in BufReader::new(err).lines().map_while(Result::ok) {
                log(&format!("capture: {line}"));
                let low = line.to_lowercase();
                let note = if low.contains("could not find video device") || low.contains("i/o error") && low.contains("video=") { Some("A camera or capture card couldn't be opened (unplugged, or busy in another app).") }
                    else if low.contains("can't find window") || low.contains("couldn't find window") { Some("A window you're capturing isn't open. Open it, or pick another window.") }
                    else { None };
                if let Some(n) = note { set_status_at(inst, |s| s.note = n.into()); }
            }
        }).ok();
    }
    *lock(&r.compositor) = Some(child);
    // Cameras, windows and games: one that can't be opened stops the whole picture. Stopped by itself within a few
    // seconds: each one is tried on its own and only the ones that don't open are left out (the rest of the scene
    // keeps going). Those are tried again every 10 seconds and come back by themselves (a capture card once OBS
    // lets go of it).
    let tried: Vec<Layer> = layout.layers.iter().filter(|l| fragile(l)).cloned().collect();
    let out: Vec<Layer> = requested.layers.iter().filter(|l| fragile(l) && left_out.iter().any(|x| x.0 == l.kind)).cloned().collect();
    if !tried.is_empty() || !out.is_empty() || !cams.is_empty() {
        let (cg, stop, comp, ff, canvas) = (r.comp_gen.clone(), r.stop.clone(), r.compositor.clone(), ff.clone(), requested.canvas);
        std::thread::Builder::new().name("engine-capture-watch".into()).spawn(move || {
            let gone = || stop.load(Ordering::Relaxed) || cg.load(Ordering::Relaxed) != gen;
            let started = Instant::now();
            while !tried.is_empty() && started.elapsed() < Duration::from_secs(8) {
                std::thread::sleep(Duration::from_millis(250));
                if gone() { return; }
                let exited = lock(&comp).as_mut().map(|c| matches!(c.try_wait(), Ok(Some(_)))).unwrap_or(false);
                if !exited { continue; }
                let mut bad = find_unopenable(&ff, canvas, &tried);
                if bad.is_empty() { bad = tried.iter().map(|l| (l.kind.clone(), format!("{} stopped the picture, so it's left out for now (trying again every 10 seconds).", fragile_label(&l.kind)))).collect(); }
                bad.dedup_by(|a, b| a.0 == b.0);
                let mut all = left_out.clone();
                all.extend(bad);
                restart_without(inst, gen, &ff, all);
                return;
            }
            if out.is_empty() && cams.is_empty() { return; }
            let mut round = 0u32;
            loop {
                for _ in 0..4 { std::thread::sleep(Duration::from_millis(250)); if gone() { return; } }
                round += 1;
                // A camera's device came back or went away: at once.
                if cams_down_of(&cams) != cams_down || crate::devfeed::ports(&cams, fps, false) != cam_ports_then { restart_without(inst, gen, &ff, left_out.clone()); return; }
                // A window or game left out: every 10 seconds, or at once when a quick look says it's back.
                if !out.is_empty() && (round % 10 == 0 || left_out.iter().any(|(k, why)| why.contains("(it comes back when it") && quick_check(k).is_none())) {
                    let still = find_unopenable(&ff, canvas, &out);
                    if gone() { return; }
                    if still.len() < left_out.len() { restart_without(inst, gen, &ff, still); return; }
                }
            }
        }).ok();
    }
}

/// Restarts pipeline `inst`'s compositor (if it's still the one started as `gen`) leaving out `left_out`, and
/// says why on the stream's status.
fn restart_without(inst: usize, gen: u64, ff: &PathBuf, left_out: Vec<(LayerKind, String)>) {
    let mut g = lock(running_at(inst));
    let Some(r) = g.as_mut() else { return };
    if r.comp_gen.load(Ordering::Relaxed) != gen { return; }
    let (layout, w, h, fps) = (r.layout.clone(), r.plan.width & !1, r.plan.height & !1, r.plan.fps.clamp(10, 60));
    let why = left_out.iter().map(|x| x.1.as_str()).collect::<Vec<_>>().join(" ");
    start_compositor(inst, ff, r, layout, w, h, fps, left_out);
    set_status_at(inst, |s| s.note = if why.is_empty() { String::new() } else { format!("{why} The rest of the scene keeps going.") });
}

/// Also send pipeline `inst`'s raw pictures (yuv420p, its size and rate) to `out` until `stop`. False if
/// that pipeline isn't running.
pub fn add_raw_sink(inst: usize, out: Box<dyn Write + Send>, stop: Arc<AtomicBool>) -> bool {
    if !is_running_at(inst) { return false; }
    lock(raw_sinks_at(inst)).push((out, stop));
    true
}

/// Pipeline `inst`'s picture size and frame rate (after any automatic downscale), if it's running.
pub fn raw_format(inst: usize) -> Option<(u32, u32, u32)> {
    lock(running_at(inst)).as_ref().map(|r| (r.plan.width & !1, r.plan.height & !1, r.plan.fps.clamp(10, 60)))
}

/// The program scene changed (switch, or something moved): re-composite. Ignored when nothing changed.
pub fn set_layout(layout: Layout) { set_layout_at(0, layout) }
pub fn set_layout_at(inst: usize, layout: Layout) {
    let Some(ff) = ffmpeg() else { return };
    let mut g = lock(running_at(inst));
    let Some(r) = g.as_mut() else { return };
    if r.layout == layout { return; }
    let (w, h, fps) = (r.plan.width & !1, r.plan.height & !1, r.plan.fps.clamp(10, 60));
    set_status_at(inst, |s| s.note.clear());
    // Still-missing cameras / windows / games stay out (they come back by themselves once they open).
    let keep: Vec<(LayerKind, String)> = r.left_out.iter().filter(|(k, _)| layout.layers.iter().any(|l| &l.kind == k)).cloned().collect();
    start_compositor(inst, &ff, r, layout, w, h, fps, keep);
}

/// Ends the stream: the encoder finishes cleanly (so recordings are complete), then everything closes.
pub fn stop() { finish_delayed(); stop_at(1); stop_at(0) }

/// Ichirin's button: what goes out runs `delay` behind, so ending at once would cut its last seconds ("bye!").
/// This lets the delayed part play out first (returns at once when there's no delay, or it's already been done).
pub fn finish_delayed() {
    static DONE_FOR: AtomicU64 = AtomicU64::new(u64::MAX);
    let delay = crate::censor::session_delay();
    if delay <= 0.0 { return; }
    let session = crate::censor::session_now().0;
    if DONE_FOR.swap(session, Ordering::SeqCst) == session { return; }
    let streaming = [0, 1].iter().any(|&i| lock(running_at(i)).as_ref().map(|r| r.encoder.is_some()).unwrap_or(false)) || crate::eb::is_running();
    if !streaming { return; }
    for inst in [0, 1] { if lock(running_at(inst)).is_some() { set_status_at(inst, |s| s.state = State::Stopping); } }
    std::thread::sleep(Duration::from_secs_f64(delay + 0.3));
}
pub fn stop_at(inst: usize) {
    #[cfg(target_os = "android")]
    if inst == 0 { crate::mobile_live::stop(); return; }
    let r = lock(running_at(inst)).take();
    let Some(mut r) = r else { set_status_at(inst, |s| s.state = State::Idle); return };
    set_status_at(inst, |s| s.state = State::Stopping);
    r.stop.store(true, Ordering::Relaxed);
    if let Some(mut c) = lock(&r.compositor).take() { let _ = c.kill(); }
    if let Some(enc) = r.encoder.as_mut() {
        if let Some(mut i) = enc.stdin.take() { let _ = i.write_all(b"q"); }
        let until = Instant::now() + Duration::from_secs(5);
        while Instant::now() < until { if let Ok(Some(_)) = enc.try_wait() { break; } std::thread::sleep(Duration::from_millis(100)); }
        let _ = enc.kill();
        let _ = enc.wait();
    }
    for f in &r.temp { let _ = std::fs::remove_file(f); }
    crate::overlay::release(inst);
    crate::feeds::release(inst);
    crate::devfeed::release(inst);
    set_status_at(inst, |s| { s.state = State::Idle; s.fps = 0.0; s.kbps = 0.0; for d in s.dests.iter_mut() { d.1 = DestState::Off; } });
}

// ---- Recording ----
// The recording is its own encoder, fed a copy of the main pipeline's pictures (a raw sink) and of the mixer's
// sound (an audio sink). So it starts and stops on its own: pressing REC while live never restarts the stream,
// and going live or ending the stream while recording keeps writing the same file (the pipeline takes about a
// second to switch over; the recording simply carries on from there).

struct Recorder { child: Child, stop: Arc<AtomicBool>, format: (u32, u32, u32), gen: u64 }
fn recorder_cell() -> &'static Mutex<Option<Recorder>> { static R: OnceLock<Mutex<Option<Recorder>>> = OnceLock::new(); R.get_or_init(|| Mutex::new(None)) }
fn record_error_cell() -> &'static Mutex<Option<String>> { static E: OnceLock<Mutex<Option<String>>> = OnceLock::new(); E.get_or_init(|| Mutex::new(None)) }

/// Is a recording being made?
pub fn is_recording() -> bool { lock(recorder_cell()).is_some() }
/// The picture size and rate the recording was started with.
pub fn recording_format() -> Option<(u32, u32, u32)> { lock(recorder_cell()).as_ref().map(|r| r.format) }
/// Why the recording stopped by itself (disk full, folder gone…), once.
pub fn take_record_error() -> Option<String> { lock(record_error_cell()).take() }

/// Starts recording to `path` with `plan`'s encoder settings, from the running main pipeline.
pub fn record_start(plan: &Plan, path: &std::path::Path) -> Result<(), String> {
    #[cfg(target_os = "android")]
    { let _ = (plan, path); return Err("Recording isn't available in the phone app yet (streaming works).".into()); }
    #[cfg(not(target_os = "android"))]
    {
        if is_recording() { return Ok(()); }
        let ff = ffmpeg().ok_or("The streaming engine (FFmpeg) isn't installed.")?;
        let (w, h, fps) = raw_format(0).ok_or("The picture isn't running, so there's nothing to record.")?;
        let codec = pick_encoder(&ff, &plan.encoder).ok_or("No video encoder works on this PC.")?;
        let vl = std::net::TcpListener::bind("127.0.0.1:0").map_err(|e| format!("Couldn't start: {e}"))?;
        let al = std::net::TcpListener::bind("127.0.0.1:0").map_err(|e| format!("Couldn't start: {e}"))?;
        let (vp, ap) = (vl.local_addr().map_err(|e| e.to_string())?.port(), al.local_addr().map_err(|e| e.to_string())?.port());
        let mut p = plan.clone();
        p.width = w; p.height = h; p.fps = fps;
        // "Same as stream" uses the stream's bitrate; the higher qualities their own (variable) bitrate.
        let own = rec_bitrate(&p.opts.rec_quality, p.bitrate);
        let mut args: Vec<String> = ["-hide_banner", "-loglevel", "warning"].iter().map(|s| s.to_string()).collect();
        args.extend(raw_video_input(w, h, fps, vp));
        args.extend(["-f", "s16le", "-ar", "48000", "-ac", "2", "-thread_queue_size", "256", "-i", &format!("tcp://127.0.0.1:{ap}")].iter().map(|s| s.to_string()));
        args.extend(["-map", "0:v", "-map", "1:a"].iter().map(|s| s.to_string()));
        args.extend(encoder_args_at(codec, &p, own.unwrap_or(p.bitrate), own.is_some(), &[]));
        let ab = if own.is_some() { 320 } else { p.audio_bitrate.clamp(64, 320) };
        args.extend(["-c:a".to_string(), "aac".into(), "-b:a".into(), format!("{ab}k"), "-ar".into(), "48000".into()]);
        let (f, flags) = match p.opts.rec_format.as_str() { "Hybrid MP4" => ("mp4", Some("+frag_keyframe+empty_moov+default_base_moof")), "MP4" => ("mp4", Some("+faststart")), "MOV" => ("mov", Some("+faststart")), _ => ("matroska", None) };
        args.extend(["-f".to_string(), f.into()]);
        if let Some(fl) = flags { args.extend(["-movflags".to_string(), fl.into()]); }
        args.push(path.to_string_lossy().replace('\\', "/"));
        let mut child = cmd(&ff).args(&args).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(|e| format!("Couldn't start the recording: {e}"))?;
        adopt(&child);
        let stop = Arc::new(AtomicBool::new(false));
        // FFmpeg connects to both inputs as it opens them; each becomes a sink. Given up after 15 s (FFmpeg failed).
        let accept = |l: std::net::TcpListener, stop: Arc<AtomicBool>, video: bool| {
            std::thread::Builder::new().name("record-accept".into()).spawn(move || {
                let _ = l.set_nonblocking(true);
                let until = Instant::now() + Duration::from_secs(15);
                while Instant::now() < until && !stop.load(Ordering::Relaxed) {
                    match l.accept() {
                        Ok((s, _)) => {
                            let _ = s.set_nonblocking(false);
                            let _ = s.set_nodelay(true);
                            if video { lock(raw_sinks_at(0)).push((Box::new(s), stop)); } else { crate::audio::engine().add_sink(Box::new(s), stop); }
                            return;
                        }
                        Err(_) => std::thread::sleep(Duration::from_millis(20)),
                    }
                }
            }).ok();
        };
        accept(vl, stop.clone(), true);
        accept(al, stop.clone(), false);
        if let Some(err) = child.stderr.take() {
            std::thread::Builder::new().name("record-log".into()).spawn(move || { for line in BufReader::new(err).lines().map_while(Result::ok) { log(&format!("record: {line}")); } }).ok();
        }
        static GEN: AtomicU64 = AtomicU64::new(0);
        let gen = GEN.fetch_add(1, Ordering::Relaxed) + 1;
        *lock(record_error_cell()) = None;
        *lock(recorder_cell()) = Some(Recorder { child, stop, format: (w, h, fps), gen });
        // Watchdog: the recording ended by itself (disk full, folder removed, a bad setting): say why.
        std::thread::Builder::new().name("record-watch".into()).spawn(move || loop {
            std::thread::sleep(Duration::from_millis(500));
            let mut g = lock(recorder_cell());
            let Some(r) = g.as_mut().filter(|r| r.gen == gen) else { return };
            if let Ok(Some(code)) = r.child.try_wait() {
                r.stop.store(true, Ordering::Relaxed);
                *g = None;
                drop(g);
                prune_raw_sinks(0);
                crate::audio::engine().prune_sinks();
                let tail: Vec<String> = log_tail(12).into_iter().filter(|l| l.starts_with("record: ")).map(|l| l["record: ".len()..].to_string()).collect();
                let why = tail.last().cloned().unwrap_or_else(|| format!("code {}", code.code().unwrap_or(-1)));
                *lock(record_error_cell()) = Some(format!("The recording stopped: {why}"));
                return;
            }
        }).ok();
        Ok(())
    }
}

/// Ends the recording: the file is finished properly (closed inputs, then FFmpeg is asked to quit).
pub fn record_stop() {
    let Some(mut r) = lock(recorder_cell()).take() else { return };
    r.stop.store(true, Ordering::Relaxed);
    prune_raw_sinks(0);
    crate::audio::engine().prune_sinks();
    if let Some(mut i) = r.child.stdin.take() { let _ = i.write_all(b"q"); }
    let until = Instant::now() + Duration::from_secs(10);
    while Instant::now() < until { if let Ok(Some(_)) = r.child.try_wait() { return; } std::thread::sleep(Duration::from_millis(100)); }
    let _ = r.child.kill();
    let _ = r.child.wait();
}
