//! The editor's pictures of the captures its window can't open itself: screens, windows, games, Spout / NDI
//! senders. Everything else on the canvas the window draws (capture cards and webcams as live video, overlays as
//! their pages, pictures, videos, text); each of these gets a small FFmpeg of its own (the same capture code as the
//! stream), at its box's shape and up to 960 px, 10 pictures a second, shown in its place as a picture stream
//! (localserve /feed/<key>.mjpg). Nothing runs for them while live (the stream's picture is shown then).
#![cfg(not(target_os = "android"))]
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use crate::engine::{Layer, LayerKind, Layout};

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> { m.lock().unwrap_or_else(std::sync::PoisonError::into_inner) }

/// Pictures a second for these (the editor's; the stream has its own rate).
const RATE: u32 = 10;
/// The Spout / NDI user (devfeed and overlay users are 0–4).
const FEED_OWNER: usize = 5;

type Cell = Arc<Mutex<(u64, Arc<Vec<u8>>)>>;
struct Feed { child: Option<Child>, started: Instant, port: u16, cell: Cell, why: Option<String> }

fn feeds() -> &'static Mutex<HashMap<String, Feed>> { static F: OnceLock<Mutex<HashMap<String, Feed>>> = OnceLock::new(); F.get_or_init(Default::default) }

/// Does the editor show this through a feed (the window can't open it itself)?
pub fn needs_feed(k: &LayerKind) -> bool { matches!(k, LayerKind::Display(_) | LayerKind::Window(_) | LayerKind::Game(_) | LayerKind::Feed(_)) }

/// The key a capture is shown under: the same capture, crop and shape is the same picture (in two scenes, or a
/// nested scene).
pub fn key(kind: &LayerKind, crop: [f64; 4], w: f64, h: f64) -> String {
    use std::hash::{Hash, Hasher};
    let mut hs = std::collections::hash_map::DefaultHasher::new();
    format!("{kind:?}").hash(&mut hs);
    for c in crop { (c.round() as i64).hash(&mut hs); }
    ((w / h.max(1.0) * 100.0).round() as i64).hash(&mut hs);
    format!("{:016x}", hs.finish())
}

/// The newest picture of feed `key`: (number, JPEG).
pub fn frame(key: &str) -> Option<(u64, Arc<Vec<u8>>)> { lock(feeds()).get(key).map(|f| lock(&f.cell).clone()) }

/// The picture size for a box of w × h: its shape, up to 960 px on the long side.
fn out_size(w: f64, h: f64) -> (u32, u32) {
    let a = (w / h.max(1.0)).clamp(0.05, 20.0);
    let (ow, oh) = if a >= 1.0 { (960.0, 960.0 / a) } else { (960.0 * a, 960.0) };
    ((ow.round() as u32).max(16) & !1, (oh.round() as u32).max(16) & !1)
}

/// A local port FFmpeg sends JPEGs to; each whole picture becomes the newest.
fn jpeg_sink() -> Option<(u16, Cell)> {
    let l = std::net::TcpListener::bind("127.0.0.1:0").ok()?;
    let port = l.local_addr().ok()?.port();
    let cell: Cell = Arc::new(Mutex::new((0, Arc::new(vec![]))));
    let c2 = cell.clone();
    std::thread::Builder::new().name("editfeed-in".into()).spawn(move || {
        for s in l.incoming().flatten() {
            let mut s = s;
            let mut buf: Vec<u8> = Vec::with_capacity(1 << 20);
            let mut chunk = vec![0u8; 1 << 16];
            loop {
                let n = match s.read(&mut chunk) { Ok(0) | Err(_) => break, Ok(n) => n };
                buf.extend_from_slice(&chunk[..n]);
                loop {
                    let Some(a) = buf.windows(2).position(|w| w == [0xff, 0xd8]) else { buf.clear(); break };
                    let Some(b) = buf[a + 2..].windows(2).position(|w| w == [0xff, 0xd9]) else { if a > 0 { buf.drain(..a); } break };
                    let end = a + 2 + b + 2;
                    let jpg = buf[a..end].to_vec();
                    buf.drain(..end);
                    let mut p = lock(&c2);
                    *p = (p.0 + 1, Arc::new(jpg));
                }
                if buf.len() > 8 << 20 { buf.clear(); }
            }
            // That FFmpeg stopped: the canvas shows the box's card until the next one sends.
            *lock(&c2) = (lock(&c2).0 + 1, Arc::new(vec![]));
        }
    }).ok()?;
    Some((port, cell))
}

/// Runs a feed for each of `want` (the layers on the canvases on screen; others are ignored) and stops the rest.
/// Called about once a second, off the window's thread; cheap when nothing changed.
pub fn sync(want: Vec<Layer>) {
    let wanted: HashMap<String, Layer> = want.into_iter().filter(|l| needs_feed(&l.kind)).map(|l| (key(&l.kind, l.crop, l.w, l.h), l)).collect();
    let mut map = lock(feeds());
    map.retain(|k, f| { let keep = wanted.contains_key(k); if !keep { if let Some(mut c) = f.child.take() { let _ = c.kill(); let _ = c.wait(); } } keep });
    let specs: Vec<crate::feeds::FeedSpec> = wanted.values().filter_map(|l| if let LayerKind::Feed(s) = &l.kind { Some(s.clone()) } else { None }).collect();
    let ports = if specs.is_empty() { crate::feeds::release(FEED_OWNER); HashMap::new() } else { crate::feeds::sync_for(FEED_OWNER, &specs, RATE) };
    if wanted.is_empty() { return; }
    let Some(ff) = crate::engine::ffmpeg() else { return };
    for (k, l) in wanted {
        if !map.contains_key(&k) {
            let Some((port, cell)) = jpeg_sink() else { continue };
            map.insert(k.clone(), Feed { child: None, started: Instant::now() - Duration::from_secs(60), port, cell, why: None });
        }
        let Some(f) = map.get_mut(&k) else { continue };
        let running = f.child.as_mut().map(|c| matches!(c.try_wait(), Ok(None))).unwrap_or(false);
        if running { continue; }
        // Stopped (or never started): a quick look first (no FFmpeg for a game that isn't running or a window
        // that isn't open), and no more than one try every 5 seconds.
        if let Some(why) = crate::engine::quick_check_pub(&l.kind) { if f.why.as_deref() != Some(why.as_str()) { crate::engine::log(&format!("editfeed: {why}")); } f.why = Some(why); if let Some(mut c) = f.child.take() { let _ = c.wait(); } continue; }
        if f.started.elapsed() < Duration::from_secs(5) { continue; }
        if let Some(mut c) = f.child.take() { let _ = c.wait(); }
        let (ow, oh) = out_size(l.w, l.h);
        // The box itself (position, turning, flips, see-through) is the window's; FFmpeg draws only the capture,
        // cropped, filling the picture.
        let one = Layer { x: 0.0, y: 0.0, w: ow as f64, h: oh as f64, rot: 0.0, opacity: 100.0, flip: [false, false], ..l.clone() };
        let layout = Layout { canvas: (ow as f64, oh as f64), background: "#000000".into(), layers: vec![one], ..Default::default() };
        let (args, _temp) = crate::engine::compositor_args_out(&ff, &layout, ow, oh, RATE, &ports, false, Some(f.port));
        match crate::engine::cmd(&ff).args(&args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn() {
            Ok(mut c) => {
                crate::engine::adopt(&c);
                if let Some(e) = c.stderr.take() { std::thread::spawn(move || for l in BufReader::new(e).lines().map_while(Result::ok) { crate::engine::log(&format!("editfeed: {l}")); }); }
                f.child = Some(c);
                f.why = None;
            }
            Err(e) => f.why = Some(format!("couldn't start FFmpeg: {e}")),
        }
        f.started = Instant::now();
    }
}
