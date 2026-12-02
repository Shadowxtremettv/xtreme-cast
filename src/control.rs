//! Local control for the Stream Deck plugin (streamdeck/ folder): a tiny HTTP server on 127.0.0.1 only.
//! Every request needs the pairing code shown in Settings → General → Stream Deck (so web pages and other
//! programs can't switch your scenes). Requests:
//!   GET /api/state?token=…                       → scenes, which is on air, live/rec, vertical
//!   GET /api/do?token=…&cmd=scene&name=Main      (or &index=1, 1 = first scene)
//!   GET /api/do?token=…&cmd=next | prev | transition | record | studio | vertical | mute&name=Mic / Aux
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use dioxus::prelude::*;
use crate::state::{Live, Sel, Studio};

pub const PORT: u16 = 47820;

#[derive(Debug, Clone, PartialEq)]
pub enum Cmd { Scene(String), SceneIndex(usize), Next, Prev, Transition, Record, Studio, Vertical, Mute(String) }

static SNAP: OnceLock<Arc<Mutex<String>>> = OnceLock::new();

// ---- One-click pairing: the plugin asks, you press Allow in Xtreme Cast, the plugin gets the code ----
#[derive(Clone, PartialEq, Debug)]
pub enum PairState { Waiting, Allowed, Denied }
fn pairs() -> &'static Mutex<Vec<(String, PairState, std::time::Instant)>> { static P: OnceLock<Mutex<Vec<(String, PairState, std::time::Instant)>>> = OnceLock::new(); P.get_or_init(Default::default) }
/// Is the Stream Deck asking to connect right now? (For the Allow / Deny prompt.)
pub fn pair_waiting() -> bool { pairs().lock().unwrap_or_else(|e| e.into_inner()).iter().any(|p| p.1 == PairState::Waiting && p.2.elapsed().as_secs() < 300) }
/// Allow or deny every waiting request.
pub fn pair_answer(allow: bool) { for p in pairs().lock().unwrap_or_else(|e| e.into_inner()).iter_mut() { if p.1 == PairState::Waiting { p.1 = if allow { PairState::Allowed } else { PairState::Denied }; } } }
static STATUS: OnceLock<Mutex<String>> = OnceLock::new();

fn token_file() -> Option<std::path::PathBuf> {
    #[cfg(target_os = "windows")] { std::env::var_os("APPDATA").map(|a| std::path::PathBuf::from(a).join("Xtreme Cast").join("streamdeck-code.txt")) }
    #[cfg(not(target_os = "windows"))] { std::env::var_os("HOME").map(|a| std::path::PathBuf::from(a).join(".xtreme-cast-streamdeck.txt")) }
}

/// The pairing code (made once, saved on this device).
pub fn token() -> String {
    static T: OnceLock<String> = OnceLock::new();
    T.get_or_init(|| {
        let f = token_file();
        if let Some(t) = f.as_ref().and_then(|f| std::fs::read_to_string(f).ok()).map(|t| t.trim().to_string()).filter(|t| t.len() >= 8 && t.bytes().all(|b| b.is_ascii_alphanumeric())) { return t; }
        const A: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
        let t: String = (0..10).map(|_| A[fastrand::usize(..A.len())] as char).collect();
        if let Some(f) = f { let _ = std::fs::create_dir_all(f.parent().unwrap()); let _ = std::fs::write(f, &t); }
        t
    }).clone()
}

/// "Listening on port 47820" or why not (for Settings).
pub fn status() -> String { STATUS.get().map(|m| m.lock().unwrap_or_else(|e| e.into_inner()).clone()).unwrap_or_default() }

fn decode(s: &str) -> String {
    let b = s.as_bytes(); let mut out = Vec::with_capacity(b.len()); let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => { out.push(b' '); i += 1; }
            b'%' if i + 2 < b.len() => { if let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) { out.push(v); i += 3; } else { out.push(b'%'); i += 1; } }
            c => { out.push(c); i += 1; }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The address the request was sent to: this PC by number or "localhost", on our port (or no Host at all, from
/// an old HTTP/1.0 client).
pub(crate) fn host_allowed(host: &str) -> bool {
    let h = host.trim().to_ascii_lowercase();
    h.is_empty() || h == format!("127.0.0.1:{PORT}") || h == format!("localhost:{PORT}")
}
/// Who's asking: no Origin (programs), or a page from local files ("null", file://), like the Stream Deck plugin.
pub(crate) fn origin_allowed(origin: &str) -> bool {
    let o = origin.trim().to_ascii_lowercase();
    o.is_empty() || o == "null" || o.starts_with("file:")
}

fn handle(stream: std::net::TcpStream, tx: &mpsc::Sender<Cmd>, token: &str, snap: &Arc<Mutex<String>>) {
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(3)));
    let mut reader = BufReader::new(match stream.try_clone() { Ok(s) => s, Err(_) => return });
    let mut first = String::new();
    if reader.by_ref().take(4096).read_line(&mut first).is_err() { return; }
    // Headers: only Host and Origin matter.
    let (mut host, mut origin) = (String::new(), String::new());
    let mut line = String::new();
    for _ in 0..64 {
        line.clear();
        match reader.by_ref().take(8192).read_line(&mut line) { Ok(0) | Err(_) => break, Ok(_) if line == "\r\n" || line == "\n" => break, _ => {} }
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("host") { host = v.trim().to_string(); }
            if k.trim().eq_ignore_ascii_case("origin") { origin = v.trim().to_string(); }
        }
    }
    let mut parts = first.split_whitespace();
    let (method, target) = (parts.next().unwrap_or(""), parts.next().unwrap_or("/"));
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let q: std::collections::HashMap<String, String> = query.split('&').filter_map(|kv| kv.split_once('=').map(|(k, v)| (decode(k), decode(v)))).collect();
    let reply = |code: &str, body: String| {
        let mut s = stream.try_clone().ok();
        if let Some(s) = s.as_mut() {
            let _ = write!(s, "HTTP/1.1 {code}\r\nContent-Type: application/json\r\nAccess-Control-Allow-Origin: *\r\nCache-Control: no-store\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}", body.len());
        }
    };
    // Web sites can't use this: not under another name pointed at this PC (DNS rebinding), and not from a page's
    // script (the Stream Deck plugin runs from its own files, so it sends no web address as its Origin). Without
    // this, any open web page could pop up the Allow prompt and, if you clicked Allow, get the pairing code.
    if !host_allowed(&host) || !origin_allowed(&origin) { return reply("403 Forbidden", "{\"error\":\"forbidden\"}".into()); }
    if method == "OPTIONS" { return reply("204 No Content", String::new()); }
    if method != "GET" { return reply("405 Method Not Allowed", "{\"error\":\"GET only\"}".into()); }
    if path == "/api/pair/start" {
        let mut p = pairs().lock().unwrap_or_else(|e| e.into_inner());
        p.retain(|x| x.2.elapsed().as_secs() < 300);
        if p.iter().filter(|x| x.1 == PairState::Waiting).count() >= 3 { return reply("429 Too Many Requests", "{\"error\":\"busy\"}".into()); }
        let id: String = (0..16).map(|_| char::from(b"abcdefghijkmnpqrstuvwxyz23456789"[fastrand::usize(..32)])).collect();
        p.push((id.clone(), PairState::Waiting, std::time::Instant::now()));
        return reply("200 OK", format!("{{\"id\":\"{id}\"}}"));
    }
    if path == "/api/pair/status" {
        let id = q.get("id").cloned().unwrap_or_default();
        let st = pairs().lock().unwrap_or_else(|e| e.into_inner()).iter().find(|x| x.0 == id).map(|x| x.1.clone());
        return match st {
            Some(PairState::Allowed) => { pairs().lock().unwrap_or_else(|e| e.into_inner()).retain(|x| x.0 != id); reply("200 OK", format!("{{\"token\":\"{token}\"}}")) }
            Some(PairState::Denied) => reply("200 OK", "{\"denied\":true}".into()),
            Some(PairState::Waiting) => reply("200 OK", "{\"waiting\":true}".into()),
            None => reply("404 Not Found", "{\"error\":\"expired\"}".into()),
        };
    }
    if q.get("token").map(|t| t.trim().to_uppercase()) != Some(token.to_string()) { return reply("401 Unauthorized", "{\"error\":\"wrong pairing code\"}".into()); }
    match path {
        "/api/state" => reply("200 OK", snap.lock().unwrap_or_else(|e| e.into_inner()).clone()),
        "/api/do" => {
            let name = q.get("name").cloned().unwrap_or_default();
            let cmd = match q.get("cmd").map(String::as_str).unwrap_or("") {
                "scene" => match q.get("index").and_then(|i| i.parse::<usize>().ok()) { Some(i) if i >= 1 => Some(Cmd::SceneIndex(i - 1)), _ if !name.is_empty() => Some(Cmd::Scene(name)), _ => None },
                "next" => Some(Cmd::Next), "prev" => Some(Cmd::Prev), "transition" => Some(Cmd::Transition),
                "record" => Some(Cmd::Record), "studio" => Some(Cmd::Studio), "vertical" => Some(Cmd::Vertical),
                "mute" if !name.is_empty() => Some(Cmd::Mute(name)),
                _ => None,
            };
            match cmd { Some(c) => { let _ = tx.send(c); reply("200 OK", "{\"ok\":true}".into()) } None => reply("400 Bad Request", "{\"error\":\"unknown command\"}".into()) }
        }
        _ => reply("404 Not Found", "{\"error\":\"not found\"}".into()),
    }
}

fn start() -> Option<mpsc::Receiver<Cmd>> {
    let (tx, rx) = mpsc::channel();
    let snap = SNAP.get_or_init(|| Arc::new(Mutex::new("{}".into()))).clone();
    let status = STATUS.get_or_init(|| Mutex::new(String::new()));
    let token = token();
    match std::net::TcpListener::bind(("127.0.0.1", PORT)) {
        Ok(l) => {
            *status.lock().unwrap_or_else(|e| e.into_inner()) = format!("Ready on port {PORT}");
            let _ = std::thread::Builder::new().name("streamdeck".into()).spawn(move || {
                for s in l.incoming().flatten() {
                    let (tx, token, snap) = (tx.clone(), token.clone(), snap.clone());
                    let _ = std::thread::Builder::new().name("streamdeck-req".into()).spawn(move || handle(s, &tx, &token, &snap));
                }
            });
            Some(rx)
        }
        Err(e) => { *status.lock().unwrap_or_else(|e| e.into_inner()) = format!("Port {PORT} is in use ({e}). Is Xtreme Cast already open?"); None }
    }
}

fn apply(s: &mut Studio, c: Cmd) {
    // Always the normal scenes (even while you're editing the vertical ones).
    if s.vertical && !matches!(c, Cmd::Vertical) { s.set_vertical(false); apply_now(s, c); s.set_vertical(true); return; }
    apply_now(s, c);
}

fn apply_now(s: &mut Studio, c: Cmd) {
    let ids: Vec<u32> = s.scenes.iter().map(|x| x.id).collect();
    let cur = s.edit_id();
    let pos = ids.iter().position(|i| *i == cur).unwrap_or(0);
    let pick = |s: &mut Studio, id: u32| { s.pick_scene(id); s.sel = Sel::Scene(id); };
    match c {
        Cmd::Scene(n) => if let Some(id) = s.scenes.iter().find(|x| x.name.eq_ignore_ascii_case(n.trim())).map(|x| x.id) { pick(s, id) },
        Cmd::SceneIndex(i) => if let Some(&id) = ids.get(i) { pick(s, id) },
        Cmd::Next => if !ids.is_empty() { pick(s, ids[(pos + 1) % ids.len()]) },
        Cmd::Prev => if !ids.is_empty() { pick(s, ids[(pos + ids.len() - 1) % ids.len()]) },
        Cmd::Transition => if s.studio_mode { s.transition_now() },
        Cmd::Record => s.recording = !s.recording,
        Cmd::Studio => { s.studio_mode = !s.studio_mode; s.preview = s.program; }
        Cmd::Vertical => { let v = !s.vertical; s.set_vertical(v); }
        Cmd::Mute(n) => if let Some(ch) = s.channels.iter_mut().find(|c| c.name.eq_ignore_ascii_case(n.trim())) { ch.muted = !ch.muted },
    }
}

fn snapshot(s: &Studio) -> String {
    let main_pos = { let (l, p) = s.main_list(); l.iter().position(|x| x.id == p).unwrap_or(0) + 1 };
    serde_json::json!({
        "app": "Xtreme Cast", "version": crate::update::VERSION,
        "scenes": s.main_list().0.iter().map(|x| x.name.clone()).collect::<Vec<_>>(),
        "program": main_pos,
        "preview": s.scenes.iter().position(|x| x.id == s.preview).unwrap_or(0) + 1,
        "studio": s.studio_mode, "live": matches!(s.live, Live::On | Live::Stopping), "recording": s.recording, "vertical": s.vertical,
        "muted": s.channels.iter().filter(|c| c.muted).map(|c| c.name.clone()).collect::<Vec<_>>(),
    }).to_string()
}

/// Starts the Stream Deck control server and applies its button presses.
pub fn use_control(mut st: Signal<Studio>) {
    use_future(move || async move {
        if cfg!(target_os = "android") { return; }   // Stream Deck is a PC thing
        let Some(rx) = tokio::task::spawn_blocking(start).await.ok().flatten() else { return };
        let snap = SNAP.get().cloned();
        let mut last = String::new();
        loop {
            let hidden = st.peek().hidden;
            tokio::time::sleep(std::time::Duration::from_millis(if hidden { 500 } else { 250 })).await;
            let cmds: Vec<Cmd> = rx.try_iter().collect();
            if !cmds.is_empty() { let mut s = st.write(); for c in cmds { apply(&mut s, c); } }
            let now = snapshot(&st.peek());
            if now != last { if let Some(sn) = &snap { *sn.lock().unwrap_or_else(|e| e.into_inner()) = now.clone(); } last = now; }
        }
    });
}
