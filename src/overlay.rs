//! Overlays in the stream: Atlas widgets, Browser sources and Lower Thirds are web pages, drawn by a hidden
//! (headless) Microsoft Edge — built into Windows — one page per layer at that layer's own page size, with a
//! see-through background, like OBS's browser source. Edge sends a new picture only when the page changes;
//! each one is decoded once (PNG → QOI, a format FFmpeg reads almost for free) and offered to the compositor
//! at a steady frame rate over a local socket. So still widgets cost close to nothing.
//! Page sound (alert sounds, TTS) plays on the PC's speakers, so Desktop Audio puts it in the stream.
#![cfg(not(target_os = "android"))]
use std::collections::HashMap;
use std::io::Write;
use std::net::TcpListener;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering, AtomicU32};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::Duration;

/// One overlay page: what to show and at which size (CSS pixels, like OBS's browser source width/height).
#[derive(Clone, PartialEq, Debug)]
#[derive(Default)]
pub struct PageSpec {
    pub key: String, pub url: String, pub css: String, pub width: u32, pub height: u32,
    /// Pictures per second from this page (0 = the stream's rate).
    pub fps: u32,
    /// Reload when it comes on screen ("Refresh browser when scene becomes active").
    pub refresh_on_show: bool,
    /// Load without the browser cache ("Refresh cache of current page" was used).
    pub no_cache: bool,
}

/// `fps`: pictures per second it's used at (the fastest user's rate); Edge is held to it. `small`: drawn at half size
/// (only the editor's previews use it, which are half size), so Edge, Xtreme Cast and FFmpeg each move a quarter of the pixels.
/// `ports`: rate → local port; each compositor reads it at its own rate.
struct Page { spec: PageSpec, session: String, target: String, latest: Arc<Mutex<Arc<Vec<u8>>>>, png: PngCell, qoi_on: Arc<AtomicBool>, ports: Mutex<HashMap<u32, u16>>, alive: Arc<AtomicBool>, fps: Arc<AtomicU32>, small: bool }

/// The newest picture Edge sent of a page, as it came (PNG, see-through kept), and how many there have been: turned
/// into QOI once a compositor reads the page.
type PngCell = Arc<Mutex<(u64, Arc<Vec<u8>>)>>;
/// Where a page's pictures go: for the compositors (QOI, made only once one reads the page) and as they came.
/// `size` is the page's own size and `small` whether it's drawn at half scale, to put it right when Edge loses it.
#[derive(Clone)]
struct Slot { qoi: Arc<Mutex<Arc<Vec<u8>>>>, png: PngCell, qoi_on: Arc<AtomicBool>, size: (u32, u32), small: Arc<AtomicBool> }

/// Width and height from a PNG's first bytes (base64, as Edge sends it), without decoding the picture.
pub(crate) fn png_size_b64(b64: &str) -> Option<(u32, u32)> {
    use base64::Engine;
    let head = base64::engine::general_purpose::STANDARD.decode(b64.get(..32)?.as_bytes()).ok()?;
    if head.get(1..4)? != b"PNG" { return None; }
    Some((u32::from_be_bytes(head.get(16..20)?.try_into().ok()?), u32::from_be_bytes(head.get(20..24)?.try_into().ok()?)))
}

/// Is a picture of `pw`×`ph` the page's shape? (Edge fits it inside the asked size, keeping the page's shape.)
pub(crate) fn same_shape((pw, ph): (u32, u32), (w, h): (u32, u32)) -> bool {
    let (a, b) = (pw as f64 * h as f64, ph as f64 * w as f64);
    b > 0.0 && (a - b).abs() <= 0.04 * b
}

/// The rate a compositor running at `fps` reads page `spec` at: the page's own custom rate when it has one (never
/// faster than the compositor), else up to 30 (OBS's browser source rate), so a 5-a-second preview doesn't make a
/// 60 fps overlay be drawn and sent 60 times a second.
pub(crate) fn page_rate(spec: &PageSpec, fps: u32) -> u32 {
    let f = fps.clamp(1, 60);
    if spec.fps > 0 { spec.fps.clamp(1, 60).min(f) } else { f.min(30) }
}

impl Page {
    /// The port a compositor reads this page from at `rate` pictures a second (the newest picture each time).
    fn port_for(&self, rate: u32) -> Option<u16> {
        let rate = rate.clamp(1, 60);
        // A compositor reads this page from now on: its pictures are made for it from here, starting with the newest.
        if !self.qoi_on.swap(true, Ordering::Relaxed) {
            let png = lock(&self.png).1.clone();
            if !png.is_empty() { if let Some((rgba, w, h)) = png_rgba(&png) { *lock(&self.latest) = Arc::new(qoi_encode(&rgba, w, h)); } }
        }
        let mut ports = lock(&self.ports);
        if let Some(p) = ports.get(&rate) { return Some(*p); }
        let listener = TcpListener::bind("127.0.0.1:0").ok()?;
        let port = listener.local_addr().ok()?.port();
        let (latest, alive) = (self.latest.clone(), self.alive.clone());
        std::thread::Builder::new().name("overlay-serve".into()).spawn(move || {
            let _ = listener.set_nonblocking(true);
            while alive.load(Ordering::Relaxed) {
                let Ok((mut sock, _)) = listener.accept() else { std::thread::sleep(Duration::from_millis(100)); continue };
                if let Err(e) = sock.set_nonblocking(false) { crate::engine::log(&format!("overlay: socket mode: {e}")); }
                let _ = sock.set_nodelay(true);
                // Each compositor that reads this page (the stream, the vertical stream, the editor's two previews)
                // gets its own sender, so one never waits for another to let go.
                let (latest, alive) = (latest.clone(), alive.clone());
                std::thread::Builder::new().name("overlay-send".into()).spawn(move || {
                    let every = Duration::from_secs_f64(1.0 / rate as f64);
                    let mut next = std::time::Instant::now();
                    let mut n: u64 = 0;
                    while alive.load(Ordering::Relaxed) {
                        let now = std::time::Instant::now();
                        if next > now { std::thread::sleep(next - now); } else if now - next > Duration::from_secs(1) { next = now; }
                        next += every;
                        n += 1;
                        let f = lock(&latest).clone();
                        if let Err(e) = sock.write_all(&f) { crate::engine::log(&format!("overlay: send stopped after {n} frames: {e}")); break; }
                    }
                }).ok();
            }
        }).ok()?;
        ports.insert(rate, port);
        Some(port)
    }
}

/// The size Edge sends a page's pictures at.
fn shot_size(spec: &PageSpec, small: bool) -> (u32, u32) {
    let (w, h) = (spec.width.clamp(16, 3840), spec.height.clamp(16, 2160));
    if small { ((w / 2).max(16), (h / 2).max(16)) } else { (w, h) }
}

enum Out { Cmd(String) }

struct Host {
    /// The msedge.exe we started. The packaged Edge (2026 and later) only launches the real browser and exits at
    /// once, so this can be gone while the browser runs; `pid` / `up` are the real browser.
    child: Child,
    /// The real browser's process id (from DevTools), 0 if it couldn't be told.
    pid: u32,
    /// False once the DevTools connection has closed (the browser stopped).
    up: Arc<AtomicBool>,
    tx: mpsc::Sender<Out>,
    pages: Vec<Page>,
    next_id: Arc<Mutex<u64>>,
    replies: Arc<Mutex<HashMap<u64, serde_json::Value>>>,
    frames: Arc<Mutex<HashMap<String, Slot>>>,   // session → where its frames go
    pace: Arc<Mutex<HashMap<String, Arc<AtomicU32>>>>,                 // session → its pictures per second
    profile: std::path::PathBuf,
}

fn host() -> &'static Mutex<Option<Host>> { static H: OnceLock<Mutex<Option<Host>>> = OnceLock::new(); H.get_or_init(|| Mutex::new(None)) }
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> { m.lock().unwrap_or_else(std::sync::PoisonError::into_inner) }

fn edge() -> Option<std::path::PathBuf> {
    ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"].iter().filter_map(|v| std::env::var_os(v)).map(|p| std::path::PathBuf::from(p).join(r"Microsoft\Edge\Application\msedge.exe")).find(|p| p.is_file())
}

/// QOI encoder (https://qoiformat.org): straight RGBA in, one image out.
pub fn qoi_encode(rgba: &[u8], w: u32, h: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(rgba.len() / 4 + 32);
    out.extend_from_slice(b"qoif"); out.extend_from_slice(&w.to_be_bytes()); out.extend_from_slice(&h.to_be_bytes()); out.push(4); out.push(0);
    let mut index = [[0u8; 4]; 64];
    let mut prev = [0u8, 0, 0, 255];
    let mut run = 0u8;
    let n = (w as usize) * (h as usize);
    for i in 0..n {
        let px = [rgba[i * 4], rgba[i * 4 + 1], rgba[i * 4 + 2], rgba[i * 4 + 3]];
        if px == prev {
            run += 1;
            if run == 62 || i == n - 1 { out.push(0xc0 | (run - 1)); run = 0; }
            continue;
        }
        if run > 0 { out.push(0xc0 | (run - 1)); run = 0; }
        let hi = (px[0] as usize * 3 + px[1] as usize * 5 + px[2] as usize * 7 + px[3] as usize * 11) % 64;
        if index[hi] == px { out.push(hi as u8); }
        else {
            index[hi] = px;
            if px[3] == prev[3] {
                let vr = px[0].wrapping_sub(prev[0]) as i8; let vg = px[1].wrapping_sub(prev[1]) as i8; let vb = px[2].wrapping_sub(prev[2]) as i8;
                let vg_r = vr.wrapping_sub(vg); let vg_b = vb.wrapping_sub(vg);
                if (-2..=1).contains(&vr) && (-2..=1).contains(&vg) && (-2..=1).contains(&vb) { out.push(0x40 | (((vr + 2) as u8) << 4) | (((vg + 2) as u8) << 2) | ((vb + 2) as u8)); }
                else if (-32..=31).contains(&vg) && (-8..=7).contains(&vg_r) && (-8..=7).contains(&vg_b) { out.push(0x80 | ((vg + 32) as u8)); out.push((((vg_r + 8) as u8) << 4) | ((vg_b + 8) as u8)); }
                else { out.extend_from_slice(&[0xfe, px[0], px[1], px[2]]); }
            } else { out.extend_from_slice(&[0xff, px[0], px[1], px[2], px[3]]); }
        }
        prev = px;
    }
    out.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 1]);
    out
}

/// A fully see-through picture (until the page draws its first frame).
fn blank(w: u32, h: u32) -> Vec<u8> { qoi_encode(&vec![0u8; (w * h * 4) as usize], w, h) }

/// PNG (from Edge) → straight RGBA.
fn png_rgba(data: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    let mut dec = png::Decoder::new(std::io::Cursor::new(data));
    dec.set_transformations(png::Transformations::normalize_to_color8());
    let mut r = dec.read_info().ok()?;
    let mut buf = vec![0u8; r.output_buffer_size()];
    let info = r.next_frame(&mut buf).ok()?;
    let (w, h) = (info.width, info.height);
    let px = (w * h) as usize;
    let rgba = match info.color_type {
        png::ColorType::Rgba => { buf.truncate(px * 4); buf }
        png::ColorType::Rgb => { let mut o = Vec::with_capacity(px * 4); for c in buf[..px * 3].chunks(3) { o.extend_from_slice(&[c[0], c[1], c[2], 255]); } o }
        png::ColorType::GrayscaleAlpha => { let mut o = Vec::with_capacity(px * 4); for c in buf[..px * 2].chunks(2) { o.extend_from_slice(&[c[0], c[0], c[0], c[1]]); } o }
        _ => { let mut o = Vec::with_capacity(px * 4); for g in &buf[..px] { o.extend_from_slice(&[*g, *g, *g, 255]); } o }
    };
    Some((rgba, w, h))
}

fn start_host() -> Result<Host, String> {
    let exe = edge().ok_or("Microsoft Edge wasn't found, so widgets and browser sources can't be drawn into the stream.")?;
    let profile = std::env::var_os("APPDATA").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir).join("Xtreme Cast").join("overlay-browser");
    let _ = std::fs::create_dir_all(&profile);
    // A browser still running on this profile (left from a crash) would take the new start over and keep its
    // old pages: close it first, then wait for its port file to be ours.
    let port_file = profile.join("DevToolsActivePort");
    if let Some(u) = port_file_url(&port_file) {
        if let Ok((mut old, _)) = tungstenite::connect(u.as_str()) {
            let _ = old.send(tungstenite::Message::Text(r#"{"id":1,"method":"Browser.close"}"#.into()));
            let _ = old.flush();
            std::thread::sleep(Duration::from_millis(1500));
        }
    }
    let _ = std::fs::remove_file(&port_file);
    let mut c = Command::new(exe);
    #[cfg(target_os = "windows")] { use std::os::windows::process::CommandExt; c.creation_flags(0x0800_0000); }
    let mut child = c.args(["--headless=new", "--remote-debugging-port=0", "--hide-scrollbars", "--no-first-run", "--no-default-browser-check", "--disable-extensions",
            "--autoplay-policy=no-user-gesture-required", "--use-fake-ui-for-media-stream", "--disable-background-timer-throttling", "--disable-renderer-backgrounding", "--disable-backgrounding-occluded-windows"])
        .arg(format!("--user-data-dir={}", profile.display())).arg("about:blank")
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(|e| format!("Couldn't start the overlay browser: {e}"))?;
    crate::engine::adopt(&child);   // closes with Xtreme Cast
    // Ready when Edge prints "DevTools listening on ws://…", or writes DevToolsActivePort (port, then path) in its
    // profile: the packaged Edge's msedge.exe hands over to the real browser and exits, so nothing is printed.
    let err = child.stderr.take().ok_or("no stderr")?;
    let (utx, urx) = mpsc::channel::<String>();
    std::thread::Builder::new().name("overlay-edge-log".into()).spawn(move || {
        use std::io::BufRead;
        for line in std::io::BufReader::new(err).lines().map_while(Result::ok) { if let Some(i) = line.find("ws://") { let _ = utx.send(line[i..].trim().to_string()); } }
    }).ok();
    let started = std::time::Instant::now();
    let url = loop {
        if let Ok(u) = urx.try_recv() { break u; }
        if let Some(u) = port_file_url(&port_file) { break u; }
        if started.elapsed() > Duration::from_secs(25) { let _ = child.kill(); return Err("The overlay browser didn't start.".to_string()); }
        std::thread::sleep(Duration::from_millis(100));
    };
    let (mut ws, _) = tungstenite::connect(url.as_str()).map_err(|e| { let _ = child.kill(); format!("Couldn't talk to the overlay browser: {e}") })?;
    if let tungstenite::stream::MaybeTlsStream::Plain(s) = ws.get_mut() { let _ = s.set_read_timeout(Some(Duration::from_millis(30))); let _ = s.set_nodelay(true); }
    let (tx, rx) = mpsc::channel::<Out>();
    let replies: Arc<Mutex<HashMap<u64, serde_json::Value>>> = Arc::new(Mutex::new(HashMap::new()));
    let frames: Arc<Mutex<HashMap<String, Slot>>> = Arc::new(Mutex::new(HashMap::new()));
    let pace: Arc<Mutex<HashMap<String, Arc<AtomicU32>>>> = Arc::new(Mutex::new(HashMap::new()));
    let (r2, f2, p2) = (replies.clone(), frames.clone(), pace.clone());
    let up = Arc::new(AtomicBool::new(true));
    let up2 = up.clone();
    // One thread owns the connection: sends commands, receives replies and frames.
    std::thread::Builder::new().name("overlay-cdp".into()).spawn(move || {
        struct Down(Arc<AtomicBool>);
        impl Drop for Down { fn drop(&mut self) { self.0.store(false, Ordering::Relaxed); } }
        let _down = Down(up2);
        let mut decoders: HashMap<String, mpsc::Sender<String>> = HashMap::new();
        let mut ack_id: u64 = 1_000_000_000;
        // Edge sends a page's next picture only after the last one is thanked. Thanking at the page's own rate keeps
        // an animated overlay from being encoded (PNG) 60 times a second when 5 or 30 are used.
        let mut last_ack: HashMap<String, std::time::Instant> = HashMap::new();
        let mut held: HashMap<String, (std::time::Instant, String)> = HashMap::new();
        // Pages whose size Edge lost, put back: when, and how many times in a row.
        let mut fixes: HashMap<String, (std::time::Instant, u32)> = HashMap::new();
        loop {
            while let Ok(Out::Cmd(c)) = rx.try_recv() { if ws.send(tungstenite::Message::Text(c)).is_err() { return; } }
            if !held.is_empty() {
                let now = std::time::Instant::now();
                let due: Vec<String> = held.iter().filter(|(_, (t, _))| *t <= now).map(|(k, _)| k.clone()).collect();
                for k in due { if let Some((_, a)) = held.remove(&k) { if ws.send(tungstenite::Message::Text(a)).is_err() { return; } last_ack.insert(k, now); } }
            }
            match ws.read() {
                Ok(tungstenite::Message::Text(t)) => {
                    let Ok(v) = serde_json::from_str::<serde_json::Value>(&t) else { continue };
                    // Answers to our own thank-yous and fixes (ids from 1e9) aren't waited for: not kept.
                    if let Some(id) = v["id"].as_u64() { if id < 1_000_000_000 { lock(&r2).insert(id, v); } continue; }
                    if v["method"] == "Page.screencastFrame" {
                        let session = v["sessionId"].as_str().unwrap_or("").to_string();
                        // Thank Edge (it sends the next picture only after this) once the page's next picture is due;
                        // decoding happens elsewhere.
                        ack_id += 1;
                        let ack = serde_json::json!({ "id": ack_id, "sessionId": session, "method": "Page.screencastFrameAck", "params": { "sessionId": v["params"]["sessionId"] } }).to_string();
                        let every = lock(&p2).get(&session).map(|f| Duration::from_secs_f64(1.0 / f.load(Ordering::Relaxed).max(1) as f64)).unwrap_or_default();
                        match last_ack.get(&session) {
                            Some(t) if t.elapsed() < every => { held.insert(session.clone(), (*t + every, ack)); }
                            _ => { let _ = ws.send(tungstenite::Message::Text(ack)); last_ack.insert(session.clone(), std::time::Instant::now()); }
                        }
                        let Some(slot) = lock(&f2).get(&session).cloned() else { continue };
                        // Drawn at half scale, Edge sometimes drops the page's own size and sends its whole hidden window
                        // instead (Twitch's popout chat does, once loaded): a squashed picture with the page in a corner.
                        // Such pictures are skipped and the size set again; after 30 in a row they're let through.
                        let md = &v["params"]["metadata"];
                        let dev = (md["deviceWidth"].as_f64().unwrap_or(0.0).round() as u32, md["deviceHeight"].as_f64().unwrap_or(0.0).round() as u32);
                        let lost = dev.0 > 0 && dev != slot.size;
                        let squashed = v["params"]["data"].as_str().and_then(png_size_b64).is_some_and(|s| !same_shape(s, slot.size));
                        if !lost && !squashed { fixes.remove(&session); }
                        else if fixes.get(&session).map_or(true, |f| f.1 < 30) {
                            let now = std::time::Instant::now();
                            let f = fixes.entry(session.clone()).or_insert((now.checked_sub(Duration::from_secs(1)).unwrap_or(now), 0));
                            f.1 += 1;
                            if lost && f.0.elapsed() >= Duration::from_millis(500) {
                                if f.1 == 1 { crate::engine::log(&format!("overlay: Edge lost a page's size ({}x{} instead of {}x{}); set again", dev.0, dev.1, slot.size.0, slot.size.1)); }
                                ack_id += 1;
                                let m = serde_json::json!({ "id": ack_id, "sessionId": session, "method": "Emulation.setDeviceMetricsOverride", "params": { "width": slot.size.0, "height": slot.size.1, "deviceScaleFactor": if slot.small.load(Ordering::Relaxed) { 0.5 } else { 1.0 }, "mobile": false } }).to_string();
                                if ws.send(tungstenite::Message::Text(m)).is_err() { return; }
                                f.0 = now;
                            }
                            continue;
                        }
                        let data = v["params"]["data"].as_str().unwrap_or("").to_string();
                        let dtx = decoders.entry(session.clone()).or_insert_with(|| {
                            let (dtx, drx) = mpsc::channel::<String>();
                            let slot = slot.clone();
                            std::thread::Builder::new().name("overlay-decode".into()).spawn(move || {
                                use base64::Engine;
                                while let Ok(mut b64) = drx.recv() {
                                    while let Ok(newer) = drx.try_recv() { b64 = newer; }   // only the newest picture matters
                                    let Ok(png) = base64::engine::general_purpose::STANDARD.decode(b64.as_bytes()) else { continue };
                                    let png = Arc::new(png);
                                    { let mut p = lock(&slot.png); *p = (p.0 + 1, png.clone()); }
                                    // Decoded for the compositors only once one reads the page (the editor shows the PNG as it is).
                                    if slot.qoi_on.load(Ordering::Relaxed) { if let Some((rgba, w, h)) = png_rgba(&png) { *lock(&slot.qoi) = Arc::new(qoi_encode(&rgba, w, h)); } }
                                }
                            }).ok();
                            dtx
                        });
                        let _ = dtx.send(data);
                    }
                }
                Ok(tungstenite::Message::Close(_)) => return,
                Ok(_) => {}
                Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                Err(_) => return,
            }
        }
    }).ok();
    let mut h = Host { child, pid: 0, up, tx, pages: vec![], next_id: Arc::new(Mutex::new(0)), replies, frames, pace, profile };
    // The real browser process: tied to Xtreme Cast like the rest, and the one whose sound "Control audio" captures.
    if let Ok(info) = h.call("SystemInfo.getProcessInfo", serde_json::json!({}), None) {
        h.pid = info["processInfo"].as_array().and_then(|a| a.iter().find(|p| p["type"] == "browser")).and_then(|p| p["id"].as_u64()).unwrap_or(0) as u32;
    }
    if h.pid != 0 { crate::engine::adopt_pid(h.pid); }
    Ok(h)
}

/// "ws://127.0.0.1:<port><path>" from Edge's DevToolsActivePort file, once it's there.
fn port_file_url(f: &std::path::Path) -> Option<String> {
    let t = std::fs::read_to_string(f).ok()?;
    let mut l = t.lines();
    let port: u16 = l.next()?.trim().parse().ok()?;
    let path = l.next()?.trim();
    (port > 0 && path.starts_with('/')).then(|| format!("ws://127.0.0.1:{port}{path}"))
}

impl Host {
    /// Is the browser still there? (Its DevTools connection is open.)
    fn running(&mut self) -> bool { self.up.load(Ordering::Relaxed) }

    /// Closes the browser: politely over DevTools, then by force if it's still there.
    fn stop(&mut self) {
        for p in &self.pages { p.alive.store(false, Ordering::Relaxed); }
        if self.running() {
            let _ = self.call("Browser.close", serde_json::json!({}), None);
            for _ in 0..30 { if !self.running() { break; } std::thread::sleep(Duration::from_millis(50)); }
        }
        if self.pid != 0 { crate::engine::kill_pid(self.pid); }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    /// Sends a DevTools command and waits (up to 10 s) for its answer.
    fn call(&self, method: &str, params: serde_json::Value, session: Option<&str>) -> Result<serde_json::Value, String> {
        let id = { let mut n = lock(&self.next_id); *n += 1; *n };
        let mut msg = serde_json::json!({ "id": id, "method": method, "params": params });
        if let Some(s) = session { msg["sessionId"] = serde_json::Value::String(s.to_string()); }
        self.tx.send(Out::Cmd(msg.to_string())).map_err(|_| "overlay browser stopped".to_string())?;
        for _ in 0..1000 {
            if let Some(v) = lock(&self.replies).remove(&id) {
                if let Some(e) = v.get("error") { return Err(format!("{method}: {e}")); }
                return Ok(v["result"].clone());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Err(format!("{method}: no answer"))
    }

    fn open(&mut self, spec: PageSpec, fps: u32, small: bool) -> Result<(), String> {
        let fps = fps.clamp(1, 60);
        let (w, h) = (spec.width.clamp(16, 3840), spec.height.clamp(16, 2160));
        let (sw, sh) = shot_size(&spec, small);
        let t = self.call("Target.createTarget", serde_json::json!({ "url": "about:blank" }), None)?;
        let target = t["targetId"].as_str().ok_or("no target")?.to_string();
        let a = self.call("Target.attachToTarget", serde_json::json!({ "targetId": target, "flatten": true }), None)?;
        let session = a["sessionId"].as_str().ok_or("no session")?.to_string();
        let s = Some(session.as_str());
        // Half size: the page is laid out the same (same CSS size) but drawn at half scale, so Edge renders and sends a
        // quarter of the pixels.
        self.call("Emulation.setDeviceMetricsOverride", serde_json::json!({ "width": w, "height": h, "deviceScaleFactor": if small { 0.5 } else { 1.0 }, "mobile": false }), s)?;
        self.call("Emulation.setDefaultBackgroundColorOverride", serde_json::json!({ "color": { "r": 0, "g": 0, "b": 0, "a": 0 } }), s)?;
        self.call("Page.enable", serde_json::json!({}), s)?;
        if spec.no_cache { let _ = self.call("Network.enable", serde_json::json!({}), s); let _ = self.call("Network.setCacheDisabled", serde_json::json!({ "cacheDisabled": true }), s); }
        // Like OBS: see-through page background, no scrollbars, plus the source's own CSS.
        let css = format!("body {{ background-color: rgba(0, 0, 0, 0) !important; margin: 0px auto; overflow: hidden; }}\n{}", spec.css);
        let script = format!("(() => {{ const add = () => {{ const s = document.createElement('style'); s.textContent = {}; (document.head || document.documentElement).appendChild(s); }}; if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', add); else add(); }})();", serde_json::to_string(&css).unwrap_or_default());
        self.call("Page.addScriptToEvaluateOnNewDocument", serde_json::json!({ "source": script }), s)?;
        let latest = Arc::new(Mutex::new(Arc::new(blank(sw, sh))));
        let png: PngCell = Arc::new(Mutex::new((0, Arc::new(vec![]))));
        let qoi_on = Arc::new(AtomicBool::new(false));
        lock(&self.frames).insert(session.clone(), Slot { qoi: latest.clone(), png: png.clone(), qoi_on: qoi_on.clone(), size: (w, h), small: Arc::new(AtomicBool::new(small)) });
        let fpsa = Arc::new(AtomicU32::new(fps));
        lock(&self.pace).insert(session.clone(), fpsa.clone());
        self.call("Page.navigate", serde_json::json!({ "url": spec.url }), s)?;
        // Right after navigating, Edge may still be swapping the page to a new process ("Not attached to an
        // active page"): wait for it and try again rather than losing the overlay.
        let mut tries = 0;
        loop {
            match self.call("Page.startScreencast", serde_json::json!({ "format": "png", "everyNthFrame": 1, "maxWidth": sw, "maxHeight": sh }), s) {
                Ok(_) => break,
                Err(e) if tries < 30 && e.contains("Not attached") => { tries += 1; std::thread::sleep(std::time::Duration::from_millis(100)); }
                Err(e) => return Err(e),
            }
        }
        // Compositors read this page's pictures from a local port per rate (Page::port_for).
        let alive = Arc::new(AtomicBool::new(true));
        self.pages.push(Page { spec, session, target, latest, png, qoi_on, ports: Mutex::new(HashMap::new()), alive, fps: fpsa, small });
        Ok(())
    }

    /// Full size (a stream uses the page) or half size (only the previews do).
    fn resize(&mut self, i: usize, small: bool) {
        let (sw, sh) = shot_size(&self.pages[i].spec, small);
        let (w, h) = (self.pages[i].spec.width.clamp(16, 3840), self.pages[i].spec.height.clamp(16, 2160));
        let session = self.pages[i].session.clone();
        if let Some(sl) = lock(&self.frames).get(&session) { sl.small.store(small, Ordering::Relaxed); }
        let _ = self.call("Page.stopScreencast", serde_json::json!({}), Some(session.as_str()));
        let _ = self.call("Emulation.setDeviceMetricsOverride", serde_json::json!({ "width": w, "height": h, "deviceScaleFactor": if small { 0.5 } else { 1.0 }, "mobile": false }), Some(session.as_str()));
        let _ = self.call("Page.startScreencast", serde_json::json!({ "format": "png", "everyNthFrame": 1, "maxWidth": sw, "maxHeight": sh }), Some(session.as_str()));
        self.pages[i].small = small;
    }

    fn close(&mut self, i: usize) {
        let p = self.pages.remove(i);
        p.alive.store(false, Ordering::Relaxed);
        lock(&self.frames).remove(&p.session);
        lock(&self.pace).remove(&p.session);
        let _ = self.call("Target.closeTarget", serde_json::json!({ "targetId": p.target }), None);
    }
}

/// What each user (0 and 1 the streams, 2 and 3 the editor's previews) needs, and at how many pictures a second.
fn wants() -> &'static Mutex<HashMap<usize, (Vec<PageSpec>, u32)>> { static W: OnceLock<Mutex<HashMap<usize, (Vec<PageSpec>, u32)>>> = OnceLock::new(); W.get_or_init(Default::default) }

/// Every page anyone needs, at the fastest rate any of them uses it; and whether a stream needs them (full size).
/// The same overlay in several scenes, or on both canvases, is one page (like one OBS source).
pub(crate) fn wanted(w: &HashMap<usize, (Vec<PageSpec>, u32)>) -> (Vec<(PageSpec, u32)>, bool) {
    let mut v: Vec<(PageSpec, u32)> = vec![];
    for (list, fps) in w.values() {
        for s in list { let r = page_rate(s, *fps); match v.iter_mut().find(|x| &x.0 == s) { Some(x) => x.1 = x.1.max(r), None => v.push((s.clone(), r)) } }
    }
    (v, w.keys().any(|o| *o < 2))
}

/// Like sync(), for one of several users (the streams, the previews): pages any of them needs stay open.
pub fn sync_for(owner: usize, want: &[PageSpec], fps: u32) -> Result<HashMap<String, u16>, String> {
    let (all, full) = { let mut w = lock(wants()); w.insert(owner, (want.to_vec(), fps)); wanted(&w) };
    sync_paced(&all, full)?;
    Ok(ports_at(want, fps))
}


/// The ports `want` are read from by a compositor running at `fps`.
fn ports_at(want: &[PageSpec], fps: u32) -> HashMap<String, u16> {
    let g = lock(host());
    let Some(h) = g.as_ref() else { return HashMap::new() };
    want.iter().filter_map(|s| h.pages.iter().find(|p| &p.spec == s).and_then(|p| p.port_for(page_rate(s, fps))).map(|p| (s.key.clone(), p))).collect()
}

/// One user is done with its pages; the hidden Edge closes when nobody needs any.
pub fn release(owner: usize) {
    let (all, full) = { let mut w = lock(wants()); w.remove(&owner); wanted(&w) };
    if all.is_empty() { shutdown(); } else { let _ = sync_paced(&all, full); }
}

/// Makes the overlay pages match `want`, all at `fps` and full size.
pub fn sync(want: &[PageSpec], fps: u32) -> Result<HashMap<String, u16>, String> {
    sync_paced(&want.iter().map(|s| (s.clone(), page_rate(s, fps))).collect::<Vec<_>>(), true)?;
    Ok(ports_at(want, fps))
}

/// Makes the overlay pages match `want` (opens new ones, closes old ones, keeps the rest running, each at its rate)
/// and returns each page's local port for the compositor. Starts Edge the first time it's needed.
fn sync_paced(want: &[(PageSpec, u32)], full: bool) -> Result<(), String> {
    let mut g = lock(host());
    if want.is_empty() { if let Some(mut h) = g.take() { h.stop(); } return Ok(()); }
    if !g.as_mut().map(|h| h.running()).unwrap_or(false) { if let Some(mut old) = g.take() { old.stop(); } *g = Some(start_host()?); }
    let h = g.as_mut().ok_or("no overlay browser")?;
    let mut i = 0;
    while i < h.pages.len() {
        match want.iter().find(|w| w.0 == h.pages[i].spec) {
            None => h.close(i),
            Some((spec, fps)) => {
                h.pages[i].fps.store((*fps).clamp(1, 60), Ordering::Relaxed);
                let _ = spec;
                if h.pages[i].small == full { h.resize(i, !full); }
                i += 1;
            }
        }
    }
    let mut errors = vec![];
    for (w, fps) in want { if !h.pages.iter().any(|p| &p.spec == w) { if let Err(e) = h.open(w.clone(), *fps, !full) { errors.push(e); } } }
    if !errors.is_empty() && h.pages.is_empty() { return Err(errors.join("; ")); }
    Ok(())
}

/// Reloads one page (by key), like OBS's "Refresh browser when scene becomes active".
pub fn reload(key: &str) {
    let mut g = lock(host());
    let Some(h) = g.as_mut() else { return };
    let Some(session) = h.pages.iter().find(|p| p.spec.key == key).map(|p| p.session.clone()) else { return };
    let _ = h.call("Page.reload", serde_json::json!({ "ignoreCache": false }), Some(session.as_str()));
}

/// The hidden Edge's process id (its sound can go to the mixer: "Control audio via OBS").
pub fn browser_pid() -> Option<u32> {
    let mut g = lock(host());
    let h = g.as_mut()?;
    if !h.running() { return None; }
    Some(if h.pid != 0 { h.pid } else { h.child.id() })
}

/// Closes every overlay page and the hidden Edge.
pub fn shutdown() {
    if let Some(mut h) = lock(host()).take() {
        h.stop();
        let _ = &h.profile;
    }
}
