//! Capture cards and webcams, the way OBS does it. Each physical device is opened once (one FFmpeg reading it) and
//! stays open while any scene uses it, even scenes that aren't on screen (OBS keeps devices running unless
//! "Deactivate when not showing" is on). Every compositor that shows it (the 16:9 and vertical previews, the streams)
//! gets its pictures from that one reader, so:
//!  - switching scenes never reopens the device (no black gap, no "busy" because the other canvas has it),
//!  - both canvases can show the same card at once,
//!  - sources are matched to the device they really show, whatever name they were saved under: OBS's "Elgato Game
//!    Capture HD", "Elgato 4K X", and a game capture of the 4K Capture Utility standing in for the card are one card,
//!    opened once (Windows lets only one reader have a capture card; a second one gets "I/O error"),
//!  - pictures are read out at the rate they're used: 5 a second while only the editor shows them, the stream's rate
//!    while live (the device itself stays at its own rate, so going live doesn't change what the card is asked for),
//!  - a device that's unplugged is simply waited for: Windows says when a video device arrives or leaves (a cheap
//!    look every second), and only then is FFmpeg's device list read again,
//!  - a device that's busy in another app is tried again after 2, 4, 8, then every 15 seconds, and at once when an
//!    app that usually holds capture cards closes.
//! Pictures are yuv420p at the size picked for the device (or the size set in OBS), sent to each compositor at its
//! own rate (the newest picture each time).
//!
//! It also keeps the list of the PC's video devices and running programs up to date in the background
//! (`devices`, `running`), so nothing on the window's thread ever waits for FFmpeg or the process list.
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use crate::engine::CamSpec;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> { m.lock().unwrap_or_else(std::sync::PoisonError::into_inner) }

/// The rate pictures are read out at while only the editor shows a device (its previews run at 5 a second).
const PREVIEW_RATE: u32 = 5;

/// How a device is doing: opening, sending pictures, or not available (and why, in words for the canvas).
#[derive(Clone, PartialEq, Debug)]
pub enum DevState { Starting, Live, Failed(String) }

/// How a device is opened: what FFmpeg is given, the picture size handed on, and the device's own format options
/// (empty = the device's own choice). Fixed for a reader's life; only the read-out rate changes.
#[derive(Clone, PartialEq, Debug)]
struct Open { input: String, name: String, size: (u32, u32), opts: Vec<String> }

struct Dev {
    /// The physical device ("dev:<Windows device path>", or "name:<name>" when Windows gives no path; "missing:<name>"
    /// while it isn't plugged in).
    id: String,
    open: Open,
    /// Pictures per second read out now, and what the users need.
    rate: AtomicU32,
    want_rate: AtomicU32,
    /// Since when fewer are needed (the stream ended): the rate goes back down after a while, not at once.
    lower_since: Mutex<Option<Instant>>,
    /// A planned restart (new rate): the picture stays, and it isn't a failure.
    planned: AtomicBool,
    state: Arc<Mutex<DevState>>,
    latest: Arc<Mutex<Arc<Vec<u8>>>>,
    /// (Pictures per second, half size) → local port (each compositor reads at its own rate; the editor's previews at
    /// half size).
    ports: Mutex<HashMap<(u32, bool), u16>>,
    alive: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
}

impl Dev {
    fn stop(&self) {
        self.alive.store(false, Ordering::Relaxed);
        if let Some(mut c) = lock(&self.child).take() { let _ = c.kill(); let _ = c.wait(); }
    }
    /// Restarts FFmpeg at the rate wanted now (the device is reopened; the last picture stays meanwhile).
    fn restart(&self) {
        self.planned.store(true, Ordering::Relaxed);
        if let Some(c) = lock(&self.child).as_mut() { let _ = c.kill(); }
    }
    /// The users now need `want` pictures a second: more → restart now; fewer → after 15 s of needing fewer.
    fn set_rate(&self, want: u32) {
        self.want_rate.store(want, Ordering::Relaxed);
        let cur = self.rate.load(Ordering::Relaxed);
        let mut since = lock(&self.lower_since);
        if want > cur { *since = None; drop(since); self.restart(); }
        else if want < cur { since.get_or_insert_with(Instant::now); }
        else { *since = None; }
    }
    /// The port a compositor running at `fps` reads this device from (`small`: at preview_size).
    fn port_for(&self, fps: u32, small: bool) -> Option<u16> {
        let fps = fps.clamp(1, 60);
        let small = small && preview_size(self.open.size) != self.open.size;
        let mut ports = lock(&self.ports);
        if let Some(p) = ports.get(&(fps, small)) { return Some(*p); }
        let listener = TcpListener::bind("127.0.0.1:0").ok()?;
        let port = listener.local_addr().ok()?.port();
        let (latest, alive, size) = (self.latest.clone(), self.alive.clone(), self.open.size);
        std::thread::Builder::new().name("cam-serve".into()).spawn(move || {
            let _ = listener.set_nonblocking(true);
            while alive.load(Ordering::Relaxed) {
                let Ok((mut sock, _)) = listener.accept() else { std::thread::sleep(Duration::from_millis(50)); continue };
                let _ = sock.set_nonblocking(false);
                let _ = sock.set_nodelay(true);
                let (latest, alive) = (latest.clone(), alive.clone());
                std::thread::Builder::new().name("cam-send".into()).spawn(move || {
                    let every = Duration::from_secs_f64(1.0 / fps as f64);
                    let mut next = Instant::now();
                    // Half size: worked out once per new picture.
                    let mut last: Option<(Arc<Vec<u8>>, Vec<u8>)> = None;
                    while alive.load(Ordering::Relaxed) {
                        let now = Instant::now();
                        if next > now { std::thread::sleep(next - now); } else if now - next > Duration::from_secs(1) { next = now; }
                        next += every;
                        let f = lock(&latest).clone();
                        let ok = if small {
                            if !last.as_ref().is_some_and(|(src, _)| Arc::ptr_eq(src, &f)) { let h = half_yuv420(&f, size.0, size.1); last = Some((f, h)); }
                            last.as_ref().map(|x| sock.write_all(&x.1).is_ok()).unwrap_or(true)
                        } else { sock.write_all(&f).is_ok() };
                        if !ok { break; }
                    }
                }).ok();
            }
        }).ok()?;
        ports.insert((fps, small), port);
        Some(port)
    }
}

/// The size the editor's previews get a device's pictures at: half of a big one (they're drawn 960 wide).
pub fn preview_size(s: (u32, u32)) -> (u32, u32) { if s.0 >= 1280 && s.1 >= 360 { ((s.0 / 2) & !1, (s.1 / 2) & !1) } else { s } }

/// A yuv420p picture at preview_size (each output pixel the average of four).
pub(crate) fn half_yuv420(src: &[u8], w: u32, h: u32) -> Vec<u8> {
    let (nw, nh) = preview_size((w, h));
    let (w, h, nw, nh) = (w as usize, h as usize, nw as usize, nh as usize);
    let mut out = vec![0u8; nw * nh * 3 / 2];
    if src.len() < w * h * 3 / 2 || nw * 2 > w || nh * 2 > h { return out; }
    let avg = |a: u8, b: u8, c: u8, d: u8| ((a as u16 + b as u16 + c as u16 + d as u16 + 2) / 4) as u8;
    for y in 0..nh {
        let (r0, r1) = (&src[2 * y * w..2 * y * w + w], &src[(2 * y + 1) * w..(2 * y + 1) * w + w]);
        let o = &mut out[y * nw..y * nw + nw];
        for x in 0..nw { o[x] = avg(r0[2 * x], r0[2 * x + 1], r1[2 * x], r1[2 * x + 1]); }
    }
    let (cw, ch, ncw, nch) = (w / 2, h / 2, nw / 2, nh / 2);
    for p in 0..2 {
        let s = &src[w * h + p * cw * ch..w * h + (p + 1) * cw * ch];
        let o = &mut out[nw * nh + p * ncw * nch..nw * nh + (p + 1) * ncw * nch];
        for y in 0..nch {
            for x in 0..ncw { o[y * ncw + x] = avg(s[2 * y * cw + 2 * x], s[2 * y * cw + 2 * x + 1], s[(2 * y + 1) * cw + 2 * x], s[(2 * y + 1) * cw + 2 * x + 1]); }
        }
    }
    out
}

fn running_devs() -> &'static Mutex<Vec<Arc<Dev>>> { static D: OnceLock<Mutex<Vec<Arc<Dev>>>> = OnceLock::new(); D.get_or_init(Default::default) }
/// Each user's devices and the rate its compositor runs at (0: none, just kept open).
fn wants() -> &'static Mutex<HashMap<usize, (Vec<CamSpec>, u32)>> { static W: OnceLock<Mutex<HashMap<usize, (Vec<CamSpec>, u32)>>> = OnceLock::new(); W.get_or_init(Default::default) }
/// A source's key → the reader of the device it shows.
fn routes() -> &'static Mutex<HashMap<String, Arc<Dev>>> { static R: OnceLock<Mutex<HashMap<String, Arc<Dev>>>> = OnceLock::new(); R.get_or_init(Default::default) }
/// One apply() at a time (it may ask a device for its formats, which takes a moment the first time).
fn apply_lock() -> &'static Mutex<()> { static A: OnceLock<Mutex<()>> = OnceLock::new(); A.get_or_init(Default::default) }

/// A device feed's key (what the compositor's ports are listed under): the source's device and OBS settings.
pub fn key(spec: &CamSpec) -> String {
    format!("cam:{}|{}|{}", spec.dev, spec.size.map(|s| format!("{}x{}", s.0, s.1)).unwrap_or_default(), spec.fps.clone().unwrap_or_default())
}

/// Opens the devices `want` lists for one user (0 and 1 the streams, 2 and 3 the editor's previews, 4 "keep open":
/// every device in the scene collection) and returns each one's port for a compositor running at `fps` (0 = none
/// needed). Devices nobody wants any more close.
pub fn sync_for(owner: usize, want: &[CamSpec], fps: u32) -> HashMap<String, u16> {
    lock(wants()).insert(owner, (want.to_vec(), fps));
    apply();
    if fps == 0 { return HashMap::new(); }
    ports(want, fps, owner == 2 || owner == 3)
}

/// The ports `want` are read from at `fps`, as things are now (nothing is opened or closed). A port that changes
/// means the source now shows another reader (its device was plugged in, or its settings changed): the compositor
/// reading it starts over.
pub fn ports(want: &[CamSpec], fps: u32, small: bool) -> HashMap<String, u16> {
    let r = lock(routes());
    want.iter().filter_map(|s| { let k = key(s); r.get(&k).and_then(|d| d.port_for(fps, small)).map(|p| (k, p)) }).collect()
}

/// One user is done with its devices; ones nobody wants close.
pub fn release(owner: usize) { lock(wants()).remove(&owner); apply(); }

/// The physical device a source shows: (id, what FFmpeg opens, its name). Not plugged in: ("missing:…", "", name).
pub(crate) fn physical(dev: &str, devs: &[(String, String)]) -> (String, String, String) {
    let found = crate::engine::resolve_camera(devs, dev).or_else(|| crate::engine::best_capture_card(devs, dev).map(|n| (n.clone(), n)));
    match found {
        Some((input, name)) => {
            let entry = devs.iter().find(|d| !d.1.is_empty() && d.1 == input).or_else(|| devs.iter().find(|d| d.0 == name));
            let id = match entry { Some(e) if !e.1.is_empty() => format!("dev:{}", e.1), _ => format!("name:{}", name.to_lowercase()) };
            (id, input, name)
        }
        None => { let n = crate::engine::obs_device_name(dev); (format!("missing:{}", n.to_lowercase()), String::new(), n) }
    }
}

/// How to open a device for the sources that show it: OBS's resolution / frame rate when one of them had its own
/// (the biggest, the fastest; matched to a format the device lists, so "60" opens a card that lists 59.94), else the
/// device's best up to 1080p60. A size the device doesn't list: its best, scaled to that size.
fn plan_open(ff: Option<&std::path::Path>, input: &str, name: &str, sizes: &[(u32, u32)], rates: &[String]) -> Open {
    let even = |s: (u32, u32)| (s.0.max(16) & !1, s.1.max(16) & !1);
    let size_req = sizes.iter().max_by_key(|s| s.0 as u64 * s.1 as u64).copied();
    let fps_req = rates.iter().filter_map(|f| f.parse::<f64>().ok().filter(|v| *v > 0.0).map(|v| (v, f.clone()))).max_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal)).map(|x| x.1);
    let (Some(ff), false) = (ff, input.is_empty()) else { return Open { input: input.into(), name: name.into(), size: even(size_req.unwrap_or((1920, 1080))), opts: vec![] } };
    let formats = crate::engine::device_formats(ff, input);
    let fitted = if size_req.is_some() || fps_req.is_some() { crate::engine::fit_format(&formats, size_req, fps_req.as_deref()) } else { None };
    let picked = fitted.or_else(|| crate::engine::pick_format(&formats));
    let size = size_req.or(picked.as_ref().map(|f| (f.w, f.h))).unwrap_or((1920, 1080));
    let opts = match &picked { Some(f) => f.args(), None => vec![] };
    Open { input: input.into(), name: name.into(), size: even(size), opts }
}

/// Opens what anyone wants (one reader per physical device), closes the rest, and sets each reader's rate.
fn apply() {
    let _one = lock(apply_lock());
    let all: Vec<(Vec<CamSpec>, u32)> = lock(wants()).values().cloned().collect();
    let devs = device_list();
    struct Group { id: String, input: String, name: String, sizes: Vec<(u32, u32)>, rates: Vec<String>, rate: u32, keys: Vec<String> }
    let mut groups: Vec<Group> = vec![];
    for (specs, fps) in &all {
        for s in specs {
            let (id, input, name) = physical(&s.dev, &devs);
            let i = match groups.iter().position(|g| g.id == id) {
                Some(i) => i,
                None => { groups.push(Group { id, input, name, sizes: vec![], rates: vec![], rate: 0, keys: vec![] }); groups.len() - 1 }
            };
            let g = &mut groups[i];
            if let Some(z) = s.size { if !g.sizes.contains(&z) { g.sizes.push(z); } }
            if let Some(f) = &s.fps { if !g.rates.contains(f) { g.rates.push(f.clone()); } }
            g.rate = g.rate.max(*fps);
            let k = key(s);
            if !g.keys.contains(&k) { g.keys.push(k); }
        }
    }
    let ff = crate::engine::ffmpeg();
    let plans: Vec<(String, Open, u32, Vec<String>)> = groups.into_iter().map(|g| {
        let open = plan_open(ff.as_deref(), &g.input, &g.name, &g.sizes, &g.rates);
        (g.id, open, g.rate.clamp(PREVIEW_RATE, 60), g.keys)
    }).collect();
    let mut d = lock(running_devs());
    d.retain(|x| { let keep = plans.iter().any(|p| p.0 == x.id && p.1 == x.open); if !keep { x.stop(); } keep });
    let mut r: HashMap<String, Arc<Dev>> = HashMap::new();
    for (id, open, rate, keys) in plans {
        let dev = match d.iter().find(|x| x.id == id) {
            Some(x) => { x.set_rate(rate); x.clone() }
            None => { let x = start(id, open, rate, ff.clone()); d.push(x.clone()); x }
        };
        for k in keys { r.insert(k, dev.clone()); }
    }
    *lock(routes()) = r;
}

/// How the device feed `key` is doing (None: not opened).
pub fn state(key_: &str) -> Option<DevState> { lock(routes()).get(key_).map(|x| lock(&x.state).clone()) }
/// The size device feed `key` sends its pictures at.
pub fn size_of(key_: &str) -> Option<(u32, u32)> { lock(routes()).get(key_).map(|x| x.open.size) }

/// yuv420p black.
fn black(w: u32, h: u32) -> Vec<u8> { let n = (w * h) as usize; let mut v = vec![16u8; n]; v.extend(std::iter::repeat(128u8).take(n / 2)); v }

/// Starts a device's reader on its own thread.
fn start(id: String, open: Open, rate: u32, ff: Option<std::path::PathBuf>) -> Arc<Dev> {
    let (w, h) = open.size;
    let dev = Arc::new(Dev {
        id, open, rate: AtomicU32::new(rate), want_rate: AtomicU32::new(rate), lower_since: Mutex::new(None), planned: AtomicBool::new(false),
        state: Arc::new(Mutex::new(DevState::Starting)), latest: Arc::new(Mutex::new(Arc::new(black(w, h)))),
        ports: Mutex::new(HashMap::new()), alive: Arc::new(AtomicBool::new(true)), child: Arc::new(Mutex::new(None)),
    });
    let d2 = dev.clone();
    std::thread::Builder::new().name("cam-read".into()).spawn(move || run(d2, ff)).ok();
    dev
}

/// Why FFmpeg couldn't open a device, from what it printed.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum OpenFail { Format, Busy, Gone, Other }
pub(crate) fn classify(lines: &[String]) -> OpenFail {
    let t = lines.join(" ").to_lowercase();
    if ["could not set video options", "could not find output pin", "renderstream", "unknown compression", "could not get media type", "could not set format"].iter().any(|k| t.contains(k)) { OpenFail::Format }
    else if ["could not find video device", "no such device"].iter().any(|k| t.contains(k)) { OpenFail::Gone }
    else if ["run graph", "in use", "i/o error", "busy", "access is denied", "0x800700aa"].iter().any(|k| t.contains(k)) { OpenFail::Busy }
    else { OpenFail::Other }
}

/// The test camera (XTREME_TEST_CAMERA): a device by that name is listed, and opening it gives FFmpeg's moving test
/// picture; like a real capture card only one reader can have it (a second gets "I/O error").
pub(crate) fn test_camera() -> Option<String> { std::env::var("XTREME_TEST_CAMERA").ok().filter(|t| !t.trim().is_empty()) }
fn test_open() -> &'static Mutex<HashSet<String>> { static T: OnceLock<Mutex<HashSet<String>>> = OnceLock::new(); T.get_or_init(Default::default) }

/// Keeps the device open while it's wanted: opens it, reads its pictures, and when it can't be opened (busy in
/// another app) says why and tries again (2, 4, 8, then every 15 seconds; at once when a capture app closes).
fn run(dev: Arc<Dev>, ff: Option<std::path::PathBuf>) {
    let set = |s: DevState| *lock(&dev.state) = s;
    let name = dev.open.name.clone();
    let Some(ff) = ff else { set(DevState::Failed("The streaming engine (FFmpeg) isn't here yet.".into())); return };
    if dev.open.input.is_empty() {
        // Nothing to do until Windows lists it: the watcher sees it arrive and a reader for it starts then.
        set(DevState::Failed(format!("{name} isn't connected (Windows doesn't list it). Plug it in and it comes back here by itself.")));
        return;
    }
    let (w, h) = dev.open.size;
    let frame_len = (w * h * 3 / 2) as usize;
    let test = test_camera().filter(|t| *t == dev.open.input);
    let mut plain = false;   // after the picked format failed: let the device pick
    let mut wait = Duration::from_secs(2);
    while dev.alive.load(Ordering::Relaxed) {
        let rate = dev.want_rate.load(Ordering::Relaxed).clamp(1, 60);
        dev.rate.store(rate, Ordering::Relaxed);
        *lock(&dev.lower_since) = None;
        let mut args: Vec<String> = ["-hide_banner", "-loglevel", "error", "-nostdin"].iter().map(|s| s.to_string()).collect();
        match &test {
            Some(_) => args.extend(["-re", "-f", "lavfi", "-i"].iter().map(|s| s.to_string()).chain([format!("testsrc2=size={w}x{h}:rate=30")])),
            None => {
                args.extend(["-f", "dshow", "-rtbufsize", "256M"].iter().map(|s| s.to_string()));
                if !plain { args.extend(dev.open.opts.iter().cloned()); }
                args.extend(["-i".to_string(), format!("video={}", dev.open.input)]);
            }
        }
        // Only the pictures that are used are scaled and sent on (the device keeps its own rate).
        args.extend(["-an".to_string(), "-vf".into(), format!("fps={rate},scale={w}:{h}:flags=fast_bilinear,format=yuv420p"),
            "-f".into(), "rawvideo".into(), "-pix_fmt".into(), "yuv420p".into(), "pipe:1".into()]);
        let lines = Arc::new(Mutex::new(Vec::<String>::new()));
        let mut got = 0u64;
        let opened = Instant::now();
        let held_by_another = test.as_ref().map(|t| !lock(test_open()).insert(t.clone())).unwrap_or(false);
        if held_by_another {
            lock(&lines).extend(["Could not run graph (sometimes caused by a device already in use by other application)".to_string(), "Error opening input files: I/O error".to_string()]);
        } else {
            match crate::engine::cmd(&ff).args(&args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn() {
                Err(e) => { lock(&lines).push(e.to_string()); if let Some(t) = &test { lock(test_open()).remove(t); } }
                Ok(mut child) => {
                    crate::engine::adopt(&child);
                    if let Some(e) = child.stderr.take() { let l2 = lines.clone(); std::thread::spawn(move || for l in BufReader::new(e).lines().map_while(Result::ok) { let t = l.trim().to_string(); if !t.is_empty() { lock(&l2).push(t); } }); }
                    let out = child.stdout.take();
                    *lock(&dev.child) = Some(child);
                    if !dev.alive.load(Ordering::Relaxed) { if let Some(mut c) = lock(&dev.child).take() { let _ = c.kill(); } if let Some(t) = &test { lock(test_open()).remove(t); } return; }
                    if let Some(mut out) = out {
                        let mut buf = vec![0u8; frame_len];
                        while dev.alive.load(Ordering::Relaxed) && out.read_exact(&mut buf).is_ok() {
                            let old = std::mem::replace(&mut *lock(&dev.latest), Arc::new(std::mem::take(&mut buf)));
                            buf = Arc::try_unwrap(old).unwrap_or_else(|_| vec![0u8; frame_len]);
                            if buf.len() != frame_len { buf = vec![0u8; frame_len]; }
                            got += 1;
                            if got == 1 { set(DevState::Live); }
                        }
                    }
                    if let Some(mut c) = lock(&dev.child).take() { let _ = c.kill(); let _ = c.wait(); }
                    if let Some(t) = &test { lock(test_open()).remove(t); }
                }
            }
        }
        if !dev.alive.load(Ordering::Relaxed) { return; }
        // A new rate: straight back, keeping the picture (not a failure).
        if dev.planned.swap(false, Ordering::Relaxed) { continue; }
        if got > 0 && opened.elapsed() > Duration::from_secs(10) { wait = Duration::from_secs(2); }
        std::thread::sleep(Duration::from_millis(150));   // FFmpeg's last words
        let lines = lock(&lines).clone();
        let fail = classify(&lines);
        // The format picked didn't work: once more as the device likes it.
        if got == 0 && !plain && fail == OpenFail::Format && !dev.open.opts.is_empty() { plain = true; continue; }
        // Stopped: black, not a frozen last picture; and why (the same words each time it's tried, so the canvas
        // doesn't restart for every try).
        *lock(&dev.latest) = Arc::new(black(w, h));
        let why = crate::engine::ffmpeg_reason(&lines);
        set(DevState::Failed(if got > 0 {
            format!("{name} stopped sending pictures (unplugged, or its signal changed). It comes back here by itself.")
        } else {
            match fail {
                OpenFail::Busy => match holder() {
                    Some(app) => format!("{name} is busy: {app} is open and is probably using it. Close {app} (or turn the capture card off there) and it comes back here by itself."),
                    None => format!("{name} is in use by another app (only one app at a time can have it). Close that app and it comes back here by itself."),
                },
                OpenFail::Format => format!("{name} couldn't be opened in a picture format FFmpeg can read ({why}). Try another Resolution or FPS in its properties."),
                OpenFail::Gone => format!("{name} isn't connected (Windows doesn't list it). Plug it in and it comes back here by itself."),
                OpenFail::Other => format!("{name} couldn't be opened ({why}). It's tried again by itself."),
            }
        }));
        if got > 0 || fail == OpenFail::Gone { check_devices_soon(); }
        plain = false;
        let first = if got > 0 { Duration::from_secs(1) } else { wait };
        if !pause(&dev, first) { return; }
        if got == 0 { wait = (wait * 2).min(Duration::from_secs(15)); }
    }
}

/// Waits up to `d`, or less when something changed that may make the device openable (a device came or went, a
/// capture app closed, a new rate). False when the reader is closing.
fn pause(dev: &Dev, d: Duration) -> bool {
    let gen = changes().load(Ordering::Relaxed);
    let until = Instant::now() + d;
    while Instant::now() < until {
        if !dev.alive.load(Ordering::Relaxed) { return false; }
        if changes().load(Ordering::Relaxed) != gen || dev.planned.swap(false, Ordering::Relaxed) { break; }
        std::thread::sleep(Duration::from_millis(100));
    }
    dev.alive.load(Ordering::Relaxed)
}

// ---- What's plugged in and running, kept fresh in the background ----

/// Programs that usually hold capture cards and cameras (only one program can have one open).
const HOLDER_APPS: [(&str, &str); 19] = [
    ("obs64.exe", "OBS Studio"), ("obs32.exe", "OBS Studio"), ("obs.exe", "OBS Studio"), ("streamlabs obs.exe", "Streamlabs"),
    ("streamlabs desktop.exe", "Streamlabs"), ("camera hub.exe", "Elgato Camera Hub"), ("camerahub.exe", "Elgato Camera Hub"),
    ("4kcaptureutility.exe", "Elgato 4K Capture Utility"), ("egc4kcaptureutility.exe", "Elgato 4K Capture Utility"), ("gamecapture.exe", "Elgato Game Capture"),
    ("xsplit.core.exe", "XSplit"), ("vmix64.exe", "vMix"), ("twitchstudio.exe", "Twitch Studio"), ("prismlivestudio.exe", "PRISM Live Studio"),
    ("meld studio.exe", "Meld Studio"), ("windowscamera.exe", "the Windows Camera app"), ("zoom.exe", "Zoom"), ("ms-teams.exe", "Teams"),
    ("vtube studio.exe", "VTube Studio"),
];

/// A program that's open and usually holds capture cards (as last seen; never waits).
pub(crate) fn holder() -> Option<&'static str> {
    watch();
    let s = lock(snap());
    HOLDER_APPS.iter().find(|(exe, _)| s.procs.contains(*exe)).map(|(_, n)| *n)
}

struct Snapshot { devices: Vec<(String, String)>, procs: HashSet<String>, devices_at: Option<Instant>, procs_at: Option<Instant> }
fn snap() -> &'static Mutex<Snapshot> { static S: OnceLock<Mutex<Snapshot>> = OnceLock::new(); S.get_or_init(|| Mutex::new(Snapshot { devices: vec![], procs: HashSet::new(), devices_at: None, procs_at: None })) }
/// Goes up when something changed that may let a device open: the device list, or which capture apps are open.
fn changes() -> &'static AtomicU64 { static C: AtomicU64 = AtomicU64::new(0); &C }
/// Read FFmpeg's device list on the next look (a device stopped, or FFmpeg says it isn't there).
fn force_list() -> &'static AtomicBool { static F: AtomicBool = AtomicBool::new(false); &F }
fn check_devices_soon() { force_list().store(true, Ordering::Relaxed); watch(); }
/// Until when something the scenes need is missing (a capture card for a capture app's game capture).
fn wanted_until() -> &'static AtomicU64 { static H: AtomicU64 = AtomicU64::new(0); &H }
fn now_ms() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0) }

/// Something the scenes need may show up (a capture card for a capture app's game capture): keep looking for a
/// while. Cheap to call often: plugging a device in is noticed within a second anyway.
pub fn hurry() { wanted_until().store(now_ms() + 30_000, Ordering::Relaxed); watch(); }

/// Windows' video devices as a number that changes when one arrives or leaves (a cheap look, no FFmpeg). None where
/// that isn't available.
#[cfg(target_os = "windows")]
fn device_fingerprint() -> Option<u64> {
    use std::hash::{Hash, Hasher};
    use windows_sys::core::GUID;
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{CM_Get_Device_Interface_ListW, CM_Get_Device_Interface_List_SizeW, CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CR_SUCCESS};
    // Kernel streaming capture devices, cameras, and video devices: capture cards and webcams are all in these.
    const CATS: [GUID; 3] = [
        GUID::from_u128(0x65E8773D_8F56_11D0_A3B9_00A0C9223196),
        GUID::from_u128(0xE5323777_F976_4F5B_9B55_B94699C46E44),
        GUID::from_u128(0x6994AD05_93EF_11D0_A3CC_00A0C9223196),
    ];
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for g in &CATS {
        let mut len: u32 = 0;
        if unsafe { CM_Get_Device_Interface_List_SizeW(&mut len, g, std::ptr::null(), CM_GET_DEVICE_INTERFACE_LIST_PRESENT) } != CR_SUCCESS { return None; }
        let mut buf = vec![0u16; len as usize + 2];
        if unsafe { CM_Get_Device_Interface_ListW(g, std::ptr::null(), buf.as_mut_ptr(), buf.len() as u32, CM_GET_DEVICE_INTERFACE_LIST_PRESENT) } != CR_SUCCESS { return None; }
        buf.hash(&mut h);
    }
    Some(h.finish())
}
#[cfg(not(target_os = "windows"))]
fn device_fingerprint() -> Option<u64> { None }

/// Starts the background watcher once. Every second: has a video device come or gone (cheap)? Only then is FFmpeg's
/// device list read (also once a minute while something's missing, for virtual cameras Windows doesn't report).
/// Every 2 seconds: the running programs (names only).
fn watch() {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::SeqCst) { return; }
    std::thread::Builder::new().name("device-watch".into()).spawn(|| {
        let mut sys = sysinfo::System::new();
        let mut last_fp: Option<u64> = None;
        let mut last_list: Option<Instant> = None;
        let mut last_holders: Option<Vec<&'static str>> = None;
        let mut tick = 0u64;
        loop {
            if tick % 2 == 0 {
                sys.refresh_processes_specifics(sysinfo::ProcessesToUpdate::All, true, sysinfo::ProcessRefreshKind::nothing());
                let procs: HashSet<String> = sys.processes().values().map(|p| p.name().to_string_lossy().to_lowercase()).collect();
                let holders: Vec<&'static str> = HOLDER_APPS.iter().filter(|(e, _)| procs.contains(*e)).map(|(e, _)| *e).collect();
                { let mut s = lock(snap()); s.procs = procs; s.procs_at = Some(Instant::now()); }
                // A capture app closed (or opened): a busy device may be free now.
                if last_holders.as_ref().is_some_and(|l| *l != holders) { changes().fetch_add(1, Ordering::Relaxed); }
                last_holders = Some(holders);
            }
            let fp = device_fingerprint();
            let missing = wanted_until().load(Ordering::Relaxed) > now_ms() || lock(running_devs()).iter().any(|d| d.open.input.is_empty());
            let since = last_list.map(|t| t.elapsed()).unwrap_or(Duration::MAX);
            let due = force_list().swap(false, Ordering::Relaxed) || last_list.is_none()
                || (fp.is_some() && fp != last_fp)
                || (fp.is_none() && missing && since >= Duration::from_secs(15))
                || (missing && since >= Duration::from_secs(60));
            if due {
                if let Some(ff) = crate::engine::ffmpeg() {
                    let v = crate::engine::list_dshow_devices(&ff);
                    let changed = { let mut s = lock(snap()); let c = s.devices != v || s.devices_at.is_none(); s.devices = v; s.devices_at = Some(Instant::now()); c };
                    if changed {
                        changes().fetch_add(1, Ordering::Relaxed);
                        // Sources go to the reader of the device they show now (a card plugged in, one unplugged).
                        if !lock(wants()).is_empty() { apply(); }
                    }
                }
                last_list = Some(Instant::now());
                last_fp = fp;
            }
            // A stream ended a while ago: back to reading out only what the editor uses.
            for d in lock(running_devs()).iter() {
                let lower = lock(&d.lower_since).is_some_and(|t| t.elapsed() > Duration::from_secs(15));
                if lower && d.want_rate.load(Ordering::Relaxed) < d.rate.load(Ordering::Relaxed) { *lock(&d.lower_since) = None; d.restart(); }
            }
            tick += 1;
            std::thread::sleep(Duration::from_secs(1));
        }
    }).ok();
}

/// The PC's video devices (name, Windows' device path) as last seen; empty until the first look. Never waits.
pub fn devices() -> Vec<(String, String)> { watch(); lock(snap()).devices.clone() }
/// The device list for matching sources to devices: as last seen, or read now the first time (off the window's
/// thread: apply() runs on the engine's threads).
fn device_list() -> Vec<(String, String)> {
    watch();
    { let s = lock(snap()); if s.devices_at.is_some() { return s.devices.clone(); } }
    let Some(ff) = crate::engine::ffmpeg() else { return vec![] };
    let v = crate::engine::list_dshow_devices(&ff);
    let mut s = lock(snap()); s.devices = v.clone(); s.devices_at = Some(Instant::now());
    v
}
/// Is a program with this file name running ("4kcaptureutility.exe")? None until the first look. Never waits.
pub fn running(exe: &str) -> Option<bool> {
    watch();
    let s = lock(snap());
    s.procs_at.map(|_| s.procs.contains(&exe.to_lowercase()))
}
