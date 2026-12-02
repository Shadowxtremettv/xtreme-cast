//! Ichirin's button: an automatic swear filter for the microphone.
//!
//! When it's on as a stream or recording starts, everything that goes out (picture and sound) runs 3 seconds
//! behind, so the filter hears a word before it airs. The microphone channels (mixer inputs) are listened to
//! by Vosk, an offline speech recognizer (Apache 2.0, https://alphacephei.com/vosk), with its small English model;
//! a word on the list is covered with a 1 kHz beep on the mic only (game and music sound stay). The picture is
//! delayed the same way in the engine's frame sender, so every encoder gets the two in step.
//!
//! Vosk isn't shipped with the app: the first time the button is turned on, the library (15 MB) and the model
//! (41 MB) are downloaded from Vosk's own servers, checked against the SHA-256 sums below, and unpacked to
//! %APPDATA%\Xtreme Cast\speech. Nothing is sent anywhere: recognition runs on this PC.
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};

/// How far behind the stream runs while the filter is on.
pub const DELAY_SECS: f64 = 3.0;
const RATE: u64 = crate::audio::MIX_RATE as u64;

const LIB_URL: &str = "https://github.com/alphacep/vosk-api/releases/download/v0.3.45/vosk-win64-0.3.45.zip";
const LIB_SHA: &str = "f1dcc9cca460630f81ea8f71794f69c80bed6556d2a4e6237b5785e1d2dff34b";
const LIB_DIR: &str = "vosk-win64-0.3.45";
const MODEL_URL: &str = "https://alphacephei.com/vosk/models/vosk-model-small-en-us-0.15.zip";
const MODEL_SHA: &str = "30f26242c4eb449f948e42cb302dd7a686cb29a3423a8367f99ff41780942498";
const MODEL_DIR: &str = "vosk-model-small-en-us-0.15";

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> { m.lock().unwrap_or_else(std::sync::PoisonError::into_inner) }

// ---- The button and the word list ----

static ENABLED: AtomicBool = AtomicBool::new(false);
fn extra_words() -> &'static Mutex<Vec<String>> { static W: OnceLock<Mutex<Vec<String>>> = OnceLock::new(); W.get_or_init(|| Mutex::new(vec![])) }

/// Keeps the filter in step with the app: Ichirin's button, and the extra words from Settings ("word", or
/// "word*" for every word starting with it), separated by commas or spaces.
pub fn configure(on: bool, extra: &str) {
    ENABLED.store(on, Ordering::Relaxed);
    let list: Vec<String> = extra.split([',', ' ', '\n', ';']).map(|w| w.trim().to_lowercase()).filter(|w| !w.is_empty()).collect();
    let mut g = lock(extra_words());
    if *g != list { *g = list; }
}
pub fn enabled() -> bool { ENABLED.load(Ordering::Relaxed) }

/// Words that are bleeped wherever they appear inside a word ("fucking", "bullshit", "motherfucker").
const ROOTS: [&str; 10] = ["fuck", "shit", "bitch", "cunt", "asshole", "bastard", "whore", "nigg", "faggot", "dickhead"];
/// Words that are bleeped only as themselves (so "class", "cocktail" and "scrap" are left alone).
const EXACT: [&str; 30] = ["ass", "asses", "dick", "dicks", "cock", "cocks", "pussy", "pussies", "slut", "sluts", "piss", "pissed",
    "twat", "twats", "wank", "wanker", "prick", "pricks", "retard", "retards", "retarded", "fag", "fags", "bollocks", "tits", "titties",
    "dildo", "jizz", "goddamn", "skank"];

/// Is this recognized word one to bleep?
pub fn is_bad(word: &str) -> bool {
    let w = word.trim().to_lowercase();
    if w.is_empty() || w == "[unk]" { return false; }
    if ROOTS.iter().any(|r| w.contains(r)) || EXACT.contains(&w.as_str()) { return true; }
    lock(extra_words()).iter().any(|x| match x.strip_suffix('*') { Some(p) => !p.is_empty() && w.starts_with(p), None => *x == w })
}

// ---- The speech engine on disk ----

fn speech_dir() -> std::path::PathBuf {
    std::env::var_os("APPDATA").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir).join("Xtreme Cast").join("speech")
}
fn lib_path() -> std::path::PathBuf { speech_dir().join(LIB_DIR).join("libvosk.dll") }
fn model_path() -> std::path::PathBuf { speech_dir().join(MODEL_DIR) }

/// Is the speech engine downloaded and unpacked?
pub fn ready() -> bool { cfg!(target_os = "windows") && lib_path().is_file() && model_path().join("am").join("final.mdl").is_file() && speech_dir().join("ready.txt").is_file() }

static FETCHING: AtomicBool = AtomicBool::new(false);
static FETCH_PCT: AtomicU8 = AtomicU8::new(0);
fn fetch_err() -> &'static Mutex<Option<String>> { static E: OnceLock<Mutex<Option<String>>> = OnceLock::new(); E.get_or_init(|| Mutex::new(None)) }

/// Starts the one-time download in the background (does nothing if it's there or already coming).
pub fn fetch_start() {
    if ready() || FETCHING.swap(true, Ordering::SeqCst) { return; }
    *lock(fetch_err()) = None;
    FETCH_PCT.store(0, Ordering::Relaxed);
    std::thread::Builder::new().name("speech-fetch".into()).spawn(|| {
        let r = fetch();
        if let Err(e) = r { *lock(fetch_err()) = Some(e); }
        FETCHING.store(false, Ordering::SeqCst);
    }).ok();
}
/// While downloading: Some((percent, None)); after a failure: Some((_, Some(why))); otherwise None.
pub fn fetch_state() -> Option<(u8, Option<String>)> {
    if FETCHING.load(Ordering::SeqCst) { return Some((FETCH_PCT.load(Ordering::Relaxed), None)); }
    lock(fetch_err()).clone().map(|e| (0, Some(e)))
}

#[cfg(target_os = "windows")]
fn fetch() -> Result<(), String> {
    use std::io::Read;
    let agent = ureq::AgentBuilder::new().timeout_connect(std::time::Duration::from_secs(10)).timeout_read(std::time::Duration::from_secs(60)).build();
    let dir = speech_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("Couldn't make the speech folder: {e}"))?;
    let _ = std::fs::remove_file(dir.join("ready.txt"));
    // (url, sha, folder in the zip, part of the progress bar: the model is the bigger download)
    let parts = [(LIB_URL, LIB_SHA, LIB_DIR, (0u64, 27u64)), (MODEL_URL, MODEL_SHA, MODEL_DIR, (27, 100))];
    for (url, sha, top, (from, to)) in parts {
        let res = agent.get(url).call().map_err(|e| format!("The speech download failed: {e}"))?;
        let total: u64 = res.header("Content-Length").and_then(|v| v.parse().ok()).unwrap_or(0);
        let mut body: Vec<u8> = Vec::with_capacity(total as usize);
        let mut r = res.into_reader();
        let mut buf = [0u8; 64 * 1024];
        loop {
            let n = r.read(&mut buf).map_err(|e| format!("The speech download failed: {e}"))?;
            if n == 0 { break; }
            body.extend_from_slice(&buf[..n]);
            if total > 0 { FETCH_PCT.store((from + body.len() as u64 * (to - from) / total).min(99) as u8, Ordering::Relaxed); }
        }
        install_part(&body, sha, top)?;
    }
    finish_install()?;
    FETCH_PCT.store(100, Ordering::Relaxed);
    Ok(())
}
#[cfg(not(target_os = "windows"))]
fn fetch() -> Result<(), String> { Err("Ichirin's button is only in the PC app for now.".into()) }

/// Checks one downloaded zip against its SHA-256 and unpacks its `top` folder into the speech folder.
#[cfg(target_os = "windows")]
fn install_part(body: &[u8], sha: &str, top: &str) -> Result<(), String> {
    use sha2::{Digest, Sha256};
    let got = format!("{:x}", Sha256::digest(body));
    if !got.eq_ignore_ascii_case(sha) { return Err("The speech download was damaged or changed (checksum didn't match), so it wasn't used. Try again later.".into()); }
    let dir = speech_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("Couldn't make the speech folder: {e}"))?;
    let tmp = dir.join(format!("{top}.part"));
    let _ = std::fs::remove_dir_all(&tmp);
    unzip(body, &tmp, top)?;
    let dest = dir.join(top);
    let _ = std::fs::remove_dir_all(&dest);
    std::fs::rename(tmp.join(top), &dest).map_err(|e| format!("Couldn't save the speech files: {e}"))?;
    let _ = std::fs::remove_dir_all(&tmp);
    Ok(())
}
#[cfg(target_os = "windows")]
fn finish_install() -> Result<(), String> {
    std::fs::write(speech_dir().join("ready.txt"), "Vosk 0.3.45 (Apache 2.0, https://alphacephei.com/vosk) with vosk-model-small-en-us-0.15 (Apache 2.0)\n").map_err(|e| e.to_string())
}
/// Installs the speech engine from zips already on disk (the same files the app downloads, same checks).
#[cfg(target_os = "windows")]
pub(crate) fn install_from(lib_zip: &[u8], model_zip: &[u8]) -> Result<(), String> {
    install_part(lib_zip, LIB_SHA, LIB_DIR)?;
    install_part(model_zip, MODEL_SHA, MODEL_DIR)?;
    finish_install()
}

/// Unpacks a .zip (stored or deflated entries) into `dest`, keeping only what's under `top/` and skipping the
/// import library and header (not needed to run).
#[cfg(target_os = "windows")]
pub(crate) fn unzip(z: &[u8], dest: &std::path::Path, top: &str) -> Result<(), String> {
    use std::io::Read;
    let bad = || "The speech download isn't a zip the app can read.".to_string();
    let u16at = |i: usize| -> Result<usize, String> { Ok(u16::from_le_bytes(z.get(i..i + 2).ok_or_else(bad)?.try_into().unwrap()) as usize) };
    let u32at = |i: usize| -> Result<usize, String> { Ok(u32::from_le_bytes(z.get(i..i + 4).ok_or_else(bad)?.try_into().unwrap()) as usize) };
    // End of central directory: the last "PK\x05\x06" (within the last 64 KB + 22 bytes).
    let from = z.len().saturating_sub(65_557);
    let eocd = (from..z.len().saturating_sub(21)).rev().find(|&i| z[i..i + 4] == [0x50, 0x4b, 0x05, 0x06]).ok_or_else(bad)?;
    let (count, mut at) = (u16at(eocd + 10)?, u32at(eocd + 16)?);
    for _ in 0..count {
        if u32at(at)? != 0x0201_4b50 { return Err(bad()); }
        let (method, csize, usize_, nlen, xlen, clen, local) = (u16at(at + 10)?, u32at(at + 20)?, u32at(at + 24)?, u16at(at + 28)?, u16at(at + 30)?, u16at(at + 32)?, u32at(at + 42)?);
        let name = String::from_utf8_lossy(z.get(at + 46..at + 46 + nlen).ok_or_else(bad)?).replace('\\', "/");
        at += 46 + nlen + xlen + clen;
        if name.ends_with('/') || !name.starts_with(&format!("{top}/")) || name.ends_with(".lib") || name.ends_with(".h") { continue; }
        if name.split('/').any(|p| p == ".." || p.contains(':')) || name.starts_with('/') { return Err(bad()); }
        if u32at(local)? != 0x0403_4b50 { return Err(bad()); }
        let data_at = local + 30 + u16at(local + 26)? + u16at(local + 28)?;
        let data = z.get(data_at..data_at + csize).ok_or_else(bad)?;
        let out = dest.join(&name);
        if let Some(p) = out.parent() { std::fs::create_dir_all(p).map_err(|e| format!("Couldn't save the speech files: {e}"))?; }
        let bytes = match method {
            0 => data.to_vec(),
            8 => { let mut v = Vec::with_capacity(usize_); flate2::read::DeflateDecoder::new(data).read_to_end(&mut v).map_err(|_| bad())?; v }
            _ => return Err(bad()),
        };
        if bytes.len() != usize_ { return Err(bad()); }
        std::fs::write(&out, bytes).map_err(|e| format!("Couldn't save the speech files: {e}"))?;
    }
    Ok(())
}

// ---- Vosk (libvosk.dll, loaded when first needed) ----

#[cfg(target_os = "windows")]
mod vosk {
    use std::ffi::{c_char, c_int, c_void, CStr, CString};
    type ModelNew = unsafe extern "C" fn(*const c_char) -> *mut c_void;
    type FindWord = unsafe extern "C" fn(*mut c_void, *const c_char) -> c_int;
    type RecNew = unsafe extern "C" fn(*mut c_void, f32) -> *mut c_void;
    type SetInt = unsafe extern "C" fn(*mut c_void, c_int);
    type Accept = unsafe extern "C" fn(*mut c_void, *const i16, c_int) -> c_int;
    type Text = unsafe extern "C" fn(*mut c_void) -> *const c_char;
    type Free = unsafe extern "C" fn(*mut c_void);
    type LogLevel = unsafe extern "C" fn(c_int);

    pub struct Vosk { model: *mut c_void, find_word: FindWord, rec_new: RecNew, set_words: SetInt, set_partial_words: SetInt, accept: Accept,
        result: Text, partial: Text, reset: Free, rec_free: Free }
    // The model is read-only once loaded; Vosk allows recognizers on other threads.
    unsafe impl Send for Vosk {}
    unsafe impl Sync for Vosk {}

    impl Vosk {
        pub fn load(lib: &std::path::Path, model: &std::path::Path) -> Result<Vosk, String> {
            use std::os::windows::ffi::OsStrExt;
            use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_WITH_ALTERED_SEARCH_PATH};
            let wide: Vec<u16> = lib.as_os_str().encode_wide().chain([0]).collect();
            // Altered search path: its own helper DLLs (libstdc++ etc.) are found next to it.
            let h = unsafe { LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), LOAD_WITH_ALTERED_SEARCH_PATH) };
            if h.is_null() { return Err("The speech engine couldn't be loaded.".into()); }
            macro_rules! f { ($name:literal, $t:ty) => {{
                let p = unsafe { GetProcAddress(h, concat!($name, "\0").as_ptr()) };
                match p { Some(p) => unsafe { std::mem::transmute::<unsafe extern "system" fn() -> isize, $t>(p) }, None => return Err(format!("The speech engine is missing {}.", $name)) }
            }}; }
            let log: LogLevel = f!("vosk_set_log_level", LogLevel);
            unsafe { log(-1) };
            let model_new: ModelNew = f!("vosk_model_new", ModelNew);
            let v = Vosk { model: std::ptr::null_mut(), find_word: f!("vosk_model_find_word", FindWord), rec_new: f!("vosk_recognizer_new", RecNew),
                set_words: f!("vosk_recognizer_set_words", SetInt), set_partial_words: f!("vosk_recognizer_set_partial_words", SetInt),
                accept: f!("vosk_recognizer_accept_waveform_s", Accept), result: f!("vosk_recognizer_result", Text), partial: f!("vosk_recognizer_partial_result", Text),
                reset: f!("vosk_recognizer_reset", Free), rec_free: f!("vosk_recognizer_free", Free) };
            let path = CString::new(model.to_string_lossy().as_bytes()).map_err(|_| "Bad model folder name.".to_string())?;
            let m = unsafe { model_new(path.as_ptr()) };
            if m.is_null() { return Err("The speech model couldn't be loaded.".into()); }
            Ok(Vosk { model: m, ..v })
        }
        /// Does the model know this word (can it ever hear it)?
        pub fn knows(&self, word: &str) -> bool { CString::new(word).map(|w| unsafe { (self.find_word)(self.model, w.as_ptr()) } >= 0).unwrap_or(false) }
        pub fn recognizer(&self, rate: f32) -> Option<Rec<'_>> {
            let r = unsafe { (self.rec_new)(self.model, rate) };
            if r.is_null() { return None; }
            unsafe { (self.set_words)(r, 1); (self.set_partial_words)(r, 1); }
            Some(Rec { v: self, r })
        }
    }
    pub struct Rec<'a> { v: &'a Vosk, r: *mut c_void }
    impl Rec<'_> {
        /// Feeds 16 kHz mono sound; true when an utterance just ended (then `result`, else `partial`, is new).
        pub fn accept(&mut self, s: &[i16]) -> bool { unsafe { (self.v.accept)(self.r, s.as_ptr(), s.len() as c_int) == 1 } }
        fn text(&self, f: Text) -> String { unsafe { let p = f(self.r); if p.is_null() { String::new() } else { CStr::from_ptr(p).to_string_lossy().into_owned() } } }
        pub fn result(&self) -> String { self.text(self.v.result) }
        pub fn partial(&self) -> String { self.text(self.v.partial) }
        pub fn reset(&mut self) { unsafe { (self.v.reset)(self.r) } }
    }
    impl Drop for Rec<'_> { fn drop(&mut self) { unsafe { (self.v.rec_free)(self.r) } } }
}

#[cfg(target_os = "windows")]
fn engine() -> Result<&'static vosk::Vosk, String> {
    static V: OnceLock<Result<vosk::Vosk, String>> = OnceLock::new();
    V.get_or_init(|| if ready() { vosk::Vosk::load(&lib_path(), &model_path()) } else { Err("The speech engine isn't downloaded yet.".into()) }).as_ref().map_err(|e| e.clone())
}

/// Loads the speech model in the background (a second or two), so it's ready before the first word: called when the
/// button is turned on and when a stream starts with it on.
pub fn warm_up() {
    #[cfg(target_os = "windows")]
    {
        static STARTED: AtomicBool = AtomicBool::new(false);
        if ready() && !STARTED.swap(true, Ordering::SeqCst) { std::thread::Builder::new().name("ichirin-warm".into()).spawn(|| { let _ = engine(); }).ok(); }
    }
}

/// Words from the lists that the speech model can't hear at all (it has no such word), for the Settings note.
pub fn unknown_words() -> Vec<String> {
    #[cfg(target_os = "windows")]
    if let Ok(v) = engine() {
        // (Roots that aren't whole words, like "nigg", can't be looked up, so they're left out of the check.)
        let mut list: Vec<String> = ROOTS.iter().chain(EXACT.iter()).filter(|w| **w != "nigg").map(|w| w.to_string()).collect();
        list.extend(lock(extra_words()).iter().filter(|w| !w.ends_with('*')).cloned());
        return list.into_iter().filter(|w| !v.knows(w)).collect();
    }
    vec![]
}

// ---- The stream's delay ----

static SESSION: AtomicU64 = AtomicU64::new(0);
static DELAY_ON: AtomicU64 = AtomicU64::new(0);   // the session number that runs with the delay (0 = none)
static LAST_ON: AtomicBool = AtomicBool::new(false);

/// A stream / recording pipeline is starting: it runs with the delay if Ichirin's button is on and the speech
/// engine is here. `continuing`: a recording carries on across this restart (going live or ending the stream
/// mid-recording), so it keeps the previous pipeline's delay, or the recording would drift out of step; turning
/// the button on or off then takes effect the next time nothing is running. Returns (session number, delay).
pub fn begin_session(continuing: bool) -> (u64, f64) {
    let n = SESSION.fetch_add(1, Ordering::SeqCst) + 1;
    let on = if continuing { LAST_ON.load(Ordering::SeqCst) } else { enabled() && ready() };
    LAST_ON.store(on, Ordering::SeqCst);
    if on { warm_up(); }
    DELAY_ON.store(if on { n } else { 0 }, Ordering::SeqCst);
    (n, if on { DELAY_SECS } else { 0.0 })
}
/// The delay of the pipeline that's running now (encoders started later, like a recording, match it).
pub fn session_delay() -> f64 { if DELAY_ON.load(Ordering::SeqCst) != 0 && DELAY_ON.load(Ordering::SeqCst) == SESSION.load(Ordering::SeqCst) { DELAY_SECS } else { 0.0 } }
/// The pipeline `n` stopped.
pub fn end_session(n: u64) { let _ = DELAY_ON.compare_exchange(n, 0, Ordering::SeqCst, Ordering::SeqCst); }
/// Is the running stream set up for the filter (so turning the button on now works straight away)?
pub fn active_now() -> bool { session_delay() > 0.0 }

// ---- In the mixer ----

enum Msg { Sound(Vec<i16>), Restart(u64) }

/// The mixer's side of the filter for one stream: sends the mic's sound to the listener, and puts the beep over
/// the (delayed) mic where a word on the list was heard. Frame numbers count 48 kHz frames since the stream began.
pub struct Bleeper {
    tx: Option<mpsc::Sender<Msg>>,
    spans: Arc<Mutex<VecDeque<(u64, u64)>>>,
    listening: bool,
    pending: Vec<i16>,
    env: f32,
    phase: f64,
    /// Words bleeped this stream (for the status line).
    pub count: Arc<AtomicU64>,
}

impl Bleeper {
    pub fn new() -> Bleeper {
        let spans: Arc<Mutex<VecDeque<(u64, u64)>>> = Arc::new(Mutex::new(VecDeque::new()));
        let count = Arc::new(AtomicU64::new(0));
        let mut b = Bleeper { tx: None, spans: spans.clone(), listening: false, pending: Vec::with_capacity(1600), env: 0.0, phase: 0.0, count: count.clone() };
        #[cfg(target_os = "windows")]
        {
            let (tx, rx) = mpsc::channel::<Msg>();
            if std::thread::Builder::new().name("ichirin-listen".into()).spawn(move || listen(rx, spans, count)).is_ok() { b.tx = Some(tx); }
        }
        b
    }

    /// The mic channels' sound for 10 ms (48 kHz stereo, after their filters) starting at `frame`.
    pub fn hear(&mut self, stereo: &[f32], frame: u64) {
        let on = enabled() && self.tx.is_some();
        if on && !self.listening { self.pending.clear(); if let Some(t) = &self.tx { let _ = t.send(Msg::Restart(frame)); } }
        self.listening = on;
        if !on { return; }
        // 48 kHz stereo → 16 kHz mono: the average of each 3 frames (both sides).
        for f in stereo.chunks(6) {
            let s: f32 = f.iter().sum::<f32>() / f.len().max(1) as f32;
            self.pending.push((s.clamp(-1.0, 1.0) * 32767.0) as i16);
        }
        if self.pending.len() >= 1600 {   // 100 ms at a time
            let chunk = std::mem::replace(&mut self.pending, Vec::with_capacity(1600));
            if let Some(t) = &self.tx { if t.send(Msg::Sound(chunk)).is_err() { self.tx = None; } }
        }
    }

    /// The delayed mic sound for 10 ms starting at `frame`: replaced by the beep where a word was heard
    /// (5 ms fades in and out, so it doesn't click).
    pub fn apply(&mut self, mic: &mut [f32], frame: u64) {
        let mut spans = lock(&self.spans);
        while spans.front().map(|s| s.1 + RATE < frame).unwrap_or(false) { spans.pop_front(); }
        let any = spans.iter().any(|&(a, b)| a < frame + (mic.len() / 2) as u64 + 240 && b + 240 > frame);
        if !any && self.env <= 0.0 { return; }
        for (i, pair) in mic.chunks_mut(2).enumerate() {
            let f = frame + i as u64;
            let target = if spans.iter().any(|&(a, b)| f >= a && f < b) { 1.0 } else { 0.0 };
            self.env += (target - self.env).clamp(-1.0 / 240.0, 1.0 / 240.0);
            self.phase = (self.phase + 1000.0 / RATE as f64) % 1.0;
            let beep = (self.phase * std::f64::consts::TAU).sin() as f32 * 0.32;
            for x in pair.iter_mut() { *x = *x * (1.0 - self.env) + beep * self.env; }
        }
    }
}

impl Default for Bleeper { fn default() -> Self { Self::new() } }

/// The listener thread: Vosk on the mic's sound; every word on the list (as soon as it shows up in a partial
/// result, and again with the final timing) becomes a span to beep, a little wider than the word.
#[cfg(target_os = "windows")]
fn listen(rx: mpsc::Receiver<Msg>, spans: Arc<Mutex<VecDeque<(u64, u64)>>>, count: Arc<AtomicU64>) {
    let Ok(v) = engine() else { return };
    let Some(mut rec) = v.recognizer(16_000.0) else { return };
    let debug = std::env::var_os("XTREME_DEBUG").is_some();
    let mut base: u64 = 0;
    let mut seen: Vec<(u64, u64)> = vec![];   // spans already counted (partials repeat)
    let mut mark = |json: &str, base: u64, seen: &mut Vec<(u64, u64)>| {
        let Ok(j) = serde_json::from_str::<serde_json::Value>(json) else { return };
        let words = j.get("result").or_else(|| j.get("partial_result")).and_then(|w| w.as_array()).cloned().unwrap_or_default();
        for w in words {
            let word = w["word"].as_str().unwrap_or("");
            if !is_bad(word) { continue; }
            let (s, e) = (w["start"].as_f64().unwrap_or(0.0), w["end"].as_f64().unwrap_or(0.0));
            let a = base + ((s - 0.08).max(0.0) * RATE as f64) as u64;
            let b = base + ((e + 0.10) * RATE as f64) as u64;
            if b <= a { continue; }
            if !seen.iter().any(|&(x, y)| a < y && b > x) { count.fetch_add(1, Ordering::Relaxed); seen.push((a, b)); if seen.len() > 64 { seen.remove(0); } }
            let mut g = lock(&spans);
            g.push_back((a, b));
            if g.len() > 256 { g.pop_front(); }
        }
    };
    while let Ok(m) = rx.recv() {
        match m {
            Msg::Restart(f) => { rec.reset(); base = f; seen.clear(); }
            Msg::Sound(s) => {
                let done = rec.accept(&s);
                let json = if done { rec.result() } else { rec.partial() };
                if done && debug { crate::engine::log(&format!("ichirin heard: {}", serde_json::from_str::<serde_json::Value>(&json).ok().and_then(|j| j["text"].as_str().map(String::from)).unwrap_or_default())); }
                mark(&json, base, &mut seen);
            }
        }
    }
}

/// Words Vosk heard in a 16 kHz mono recording, with their times (tests, and checking the model).
#[cfg(target_os = "windows")]
pub fn transcribe(samples: &[i16]) -> Result<Vec<(String, f64, f64)>, String> {
    let v = engine()?;
    let mut rec = v.recognizer(16_000.0).ok_or("no recognizer")?;
    let mut out = vec![];
    let mut take = |json: String| {
        if let Ok(j) = serde_json::from_str::<serde_json::Value>(&json) {
            for w in j["result"].as_array().cloned().unwrap_or_default() { out.push((w["word"].as_str().unwrap_or("").to_string(), w["start"].as_f64().unwrap_or(0.0), w["end"].as_f64().unwrap_or(0.0))); }
        }
    };
    for c in samples.chunks(1600) { if rec.accept(c) { take(rec.result()); } }
    rec.accept(&vec![0i16; 16_000]);   // a second of quiet ends the last utterance
    take(rec.result());
    Ok(out)
}

/// The running pipeline's (session number, delay in seconds), read by the mixer as it starts.
pub fn session_now() -> (u64, f64) {
    let n = SESSION.load(Ordering::SeqCst);
    (n, if n != 0 && DELAY_ON.load(Ordering::SeqCst) == n { DELAY_SECS } else { 0.0 })
}

static BLEEPED: AtomicU64 = AtomicU64::new(0);
/// Words bleeped in the current stream (for the status line).
pub fn bleeped() -> u64 { BLEEPED.load(Ordering::Relaxed) }
pub(crate) fn set_bleeped(n: u64) { BLEEPED.store(n, Ordering::Relaxed); }

/// For checking the model: when (seconds of sound fed) each partial or final result first showed a word to bleep,
/// and that word's own end time. Starts `skip` seconds into the recording.
#[cfg(target_os = "windows")]
pub fn heard_when(samples: &[i16], skip: f64) -> Result<Vec<(String, f64, f64, bool)>, String> {
    let v = engine()?;
    let mut rec = v.recognizer(16_000.0).ok_or("no recognizer")?;
    let mut out: Vec<(String, f64, f64, bool)> = vec![];
    let start = ((skip * 16_000.0) as usize).min(samples.len());
    for (i, c) in samples[start..].chunks(1600).enumerate() {
        let done = rec.accept(c);
        let json = if done { rec.result() } else { rec.partial() };
        let now = (i + 1) as f64 * 0.1;
        if let Ok(j) = serde_json::from_str::<serde_json::Value>(&json) {
            for w in j.get("result").or_else(|| j.get("partial_result")).and_then(|w| w.as_array()).cloned().unwrap_or_default() {
                let word = w["word"].as_str().unwrap_or("").to_string();
                let end = w["end"].as_f64().unwrap_or(0.0);
                if is_bad(&word) && !out.iter().any(|o| o.0 == word && (o.2 - end).abs() < 0.5) { out.push((word, now, end, done)); }
            }
        }
    }
    Ok(out)
}
