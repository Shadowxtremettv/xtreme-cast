//! A tiny web server on this PC only (127.0.0.1), for pages both the editor and the stream's hidden overlay
//! browser draw: the Live2D avatar page (assets/avatar.html) and your Live2D model library, kept on disk in
//! %APPDATA%\Xtreme Cast\live2d\<model name>\. Nothing here is reachable from other computers.
#![cfg(not(target_os = "android"))]
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const AVATAR: &str = include_str!("../assets/avatar.html");
const AIBG: &str = include_str!("../assets/aibg.html");

pub fn models_dir() -> PathBuf {
    std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("Xtreme Cast").join("live2d")
}

/// Starts the server once; its address, e.g. "http://127.0.0.1:52110".
pub fn base() -> Option<String> {
    static BASE: OnceLock<Option<String>> = OnceLock::new();
    BASE.get_or_init(|| {
        let l = std::net::TcpListener::bind("127.0.0.1:0").ok()?;
        let port = l.local_addr().ok()?.port();
        std::thread::Builder::new().name("localserve".into()).spawn(move || {
            for s in l.incoming().flatten() { std::thread::spawn(move || { let _ = handle(s, port); }); }
        }).ok()?;
        Some(format!("http://127.0.0.1:{port}"))
    }).clone()
}

/// The avatar page for a model. `track`: face tracking on (off while the stream's copy is running).
pub fn avatar_url(model: &str, fps: u32, track: bool, cam: &str) -> Option<String> {
    let enc = |s: &str| s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect::<String>();
    Some(format!("{}/avatar.html?model={}&fps={fps}&track={}&cam={}", base()?, enc(model), if track { 1 } else { 0 }, enc(cam)))
}

/// The AI background page for a camera (only used when AI background is on for it).
pub fn aibg_url(src: &crate::state::Source) -> Option<String> {
    let enc = |s: &str| s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect::<String>();
    Some(format!("{}/aibg.html?cam={}&mode={}&chroma={}&key={}&sim={:.0}&q={}&edge={:.0}", base()?, enc(&src.dev_label), enc(&src.ai_bg), if src.chroma { 1 } else { 0 },
        src.chroma_color.trim_start_matches('#'), src.chroma_similarity, enc(&src.ai_quality), src.ai_edge))
}

/// A secret for this run of the app: the editor's links to your own files carry it, so nothing else (a web page
/// that guesses the port) can read files through this server.
fn file_token() -> &'static str {
    static T: OnceLock<String> = OnceLock::new();
    T.get_or_init(|| (0..4).map(|_| format!("{:016x}", fastrand::u64(..))).collect())
}

/// A link the editor can show one of your files by (a picture, a video, a local overlay page and the files next to
/// it): "{base}/f/<secret>/C:/Users/…/file.png". Local web pages work as pages (their own folder is their folder).
pub fn file_url(path: &str) -> Option<String> {
    let p = path.trim();
    let p = p.strip_prefix("file:///").unwrap_or(p);
    let (p, query) = match p.split_once('?') { Some((a, b)) => (a, format!("?{b}")), None => (p, String::new()) };
    let p = decode(&p.replace('\\', "/"));
    if p.is_empty() { return None; }
    let enc = |seg: &str| seg.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~:".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect::<String>();
    let path: Vec<String> = p.split('/').map(enc).collect();
    Some(format!("{}/f/{}/{}{query}", base()?, file_token(), path.join("/")))
}

fn content_type(p: &Path) -> &'static str {
    match p.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase().as_str() {
        "html" | "htm" => "text/html; charset=utf-8", "css" => "text/css", "js" | "mjs" => "text/javascript", "json" => "application/json",
        "png" => "image/png", "jpg" | "jpeg" => "image/jpeg", "gif" => "image/gif", "webp" => "image/webp", "svg" => "image/svg+xml", "bmp" => "image/bmp", "ico" => "image/x-icon",
        "mp4" | "m4v" => "video/mp4", "webm" => "video/webm", "mov" => "video/quicktime", "mkv" => "video/x-matroska", "ogv" => "video/ogg",
        "mp3" => "audio/mpeg", "wav" => "audio/wav", "ogg" | "oga" => "audio/ogg", "m4a" => "audio/mp4",
        "woff" => "font/woff", "woff2" => "font/woff2", "ttf" => "font/ttf", "otf" => "font/otf",
        _ => "application/octet-stream",
    }
}

/// Sends a file, or the part asked for ("Range: bytes=a-b": videos seek and loop without loading it all).
fn send_file(w: &mut std::net::TcpStream, p: &Path, range: Option<(u64, Option<u64>)>) -> std::io::Result<()> {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(p) else { return write!(w, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n") };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let ct = content_type(p);
    let (start, end) = match range { Some((a, b)) if a < len => (a, b.unwrap_or(len - 1).min(len - 1)), Some(_) => return write!(w, "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{len}\r\nConnection: close\r\n\r\n"), None => (0, len.saturating_sub(1)) };
    let n = if len == 0 { 0 } else { end - start + 1 };
    if range.is_some() { write!(w, "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{len}\r\n")?; } else { write!(w, "HTTP/1.1 200 OK\r\n")?; }
    write!(w, "Content-Type: {ct}\r\nContent-Length: {n}\r\nAccept-Ranges: bytes\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n")?;
    f.seek(SeekFrom::Start(start))?;
    let mut left = n;
    let mut buf = vec![0u8; 1 << 16];
    while left > 0 {
        let take = left.min(buf.len() as u64) as usize;
        let k = f.read(&mut buf[..take])?;
        if k == 0 { break; }
        w.write_all(&buf[..k])?;
        left -= k as u64;
    }
    Ok(())
}

/// Only requests addressed to this server by its own address: a web page that points its own domain name at
/// 127.0.0.1 (DNS rebinding) gets nothing. No cross-origin reads either (no Access-Control-Allow-Origin): the
/// editor shows the preview as a picture and the avatar pages fetch from their own address, which needs neither,
/// while a web site open in a browser could otherwise read the preview, which is your screen.
pub(crate) fn host_ok(host: &str, port: u16) -> bool {
    let h = host.trim().to_ascii_lowercase();
    h == format!("127.0.0.1:{port}") || h == format!("localhost:{port}")
}

fn handle(stream: std::net::TcpStream, port: u16) -> std::io::Result<()> {
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(10)));
    let mut r = BufReader::new(stream.try_clone()?);
    let mut first = String::new();
    r.read_line(&mut first)?;
    let mut line = String::new();
    let mut host = String::new();
    let mut range: Option<(u64, Option<u64>)> = None;
    for _ in 0..100 {
        line.clear();
        if r.read_line(&mut line)? <= 2 { break; }
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("host") { host = v.trim().to_string(); }
            if k.trim().eq_ignore_ascii_case("range") {
                range = v.trim().strip_prefix("bytes=").and_then(|x| x.split(',').next()).and_then(|x| x.split_once('-'))
                    .and_then(|(a, b)| Some((a.trim().parse::<u64>().ok()?, b.trim().parse::<u64>().ok())));
            }
        }
    }
    let target = first.split_whitespace().nth(1).unwrap_or("/");
    let path = target.split('?').next().unwrap_or("/");
    let mut w = stream;
    let send = |w: &mut std::net::TcpStream, code: &str, ctype: &str, body: &[u8]| -> std::io::Result<()> {
        write!(w, "HTTP/1.1 {code}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n", body.len())?;
        w.write_all(body)
    };
    if !host_ok(&host, port) { return send(&mut w, "403 Forbidden", "text/plain", b"no"); }
    if path == "/avatar.html" { return send(&mut w, "200 OK", "text/html; charset=utf-8", AVATAR.as_bytes()); }
    // /preview… is the normal program scene, /preview-v… the vertical one.
    let slot = if path.starts_with("/preview-v.") { 1 } else { 0 };
    if path == "/preview.jpg" || path == "/preview-v.jpg" {
        let (_, jpg, _) = crate::engine::preview_frame_at(slot);
        if !jpg.is_empty() { return send(&mut w, "200 OK", "image/jpeg", &jpg); }
        return send(&mut w, "404 Not Found", "text/plain", b"no preview");
    }
    if path == "/preview.mjpg" || path == "/preview-v.mjpg" {
        // One continuous MJPEG stream: the page shows each new picture by itself (no per-frame reloads or
        // redraws in the app). Ends when the page goes away or the preview has stopped for a while.
        write!(w, "HTTP/1.1 200 OK
Content-Type: multipart/x-mixed-replace; boundary=xcframe
Cache-Control: no-cache
Connection: close

")?;
        let mut last = 0u64;
        loop {
            let (n, jpg, at) = crate::engine::preview_frame_at(slot);
            if at.elapsed().as_secs() > 5 { return Ok(()); }
            if n != last && !jpg.is_empty() {
                last = n;
                write!(w, "--xcframe
Content-Type: image/jpeg
Content-Length: {}

", jpg.len())?;
                w.write_all(&jpg)?;
                w.write_all(b"
")?;
                w.flush()?;
            }
            std::thread::sleep(std::time::Duration::from_millis(40));
        }
    }
    if path == "/aibg.html" { return send(&mut w, "200 OK", "text/html; charset=utf-8", AIBG.as_bytes()); }
    // Your own files for the editor (pictures, videos, local overlay pages), with this run's secret.
    if let Some(rest) = path.strip_prefix("/f/") {
        if let Some(p) = rest.strip_prefix(file_token()).and_then(|r| r.strip_prefix('/')) {
            let p = PathBuf::from(decode(p));
            if p.is_file() { return send_file(&mut w, &p, range); }
        }
        return send(&mut w, "404 Not Found", "text/plain", b"not found");
    }
    // A screen, window, game or Spout / NDI capture drawn on its own for the editor (editfeed.rs).
    if let Some(key) = path.strip_prefix("/feed/").and_then(|k| k.strip_suffix(".mjpg")) {
        write!(w, "HTTP/1.1 200 OK\r\nContent-Type: multipart/x-mixed-replace; boundary=xcframe\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n")?;
        let mut last = 0u64;
        let mut idle = std::time::Instant::now();
        loop {
            match crate::editfeed::frame(key) {
                Some((n, jpg)) if n != last && !jpg.is_empty() => {
                    last = n; idle = std::time::Instant::now();
                    write!(w, "--xcframe\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n", jpg.len())?;
                    w.write_all(&jpg)?;
                    w.write_all(b"\r\n")?;
                    w.flush()?;
                }
                None if idle.elapsed().as_secs() > 30 => return Ok(()),
                _ => {}
            }
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
    }
    if let Some(rest) = path.strip_prefix("/live2d/") {
        let parts: Vec<String> = rest.split('/').map(decode).collect();
        if parts.len() == 2 && parts.iter().all(|p| !p.is_empty() && !p.contains("..") && !p.contains('\\') && !p.contains(':')) {
            let dir = models_dir().join(&parts[0]);
            if parts[1] == "index.json" {
                if let Some(m) = model_file(&dir) { return send(&mut w, "200 OK", "application/json", serde_json::json!({ "model": m }).to_string().as_bytes()); }
            } else if let Ok(body) = std::fs::read(dir.join(&parts[1])) {
                let ct = match Path::new(&parts[1]).extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase().as_str() {
                    "json" => "application/json", "png" => "image/png", "jpg" | "jpeg" => "image/jpeg", "webp" => "image/webp", "wav" => "audio/wav", "mp3" => "audio/mpeg", _ => "application/octet-stream",
                };
                return send(&mut w, "200 OK", ct, &body);
            }
        }
    }
    send(&mut w, "404 Not Found", "text/plain", b"not found")
}

fn decode(s: &str) -> String {
    let b = s.as_bytes(); let mut out = Vec::new(); let mut i = 0;
    while i < b.len() { if b[i] == b'%' && i + 2 < b.len() { if let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) { out.push(v); i += 3; continue; } } out.push(if b[i] == b'+' { b' ' } else { b[i] }); i += 1; }
    String::from_utf8_lossy(&out).into_owned()
}

fn model_file(dir: &Path) -> Option<String> {
    std::fs::read_dir(dir).ok()?.flatten().map(|e| e.file_name().to_string_lossy().to_string()).find(|n| n.to_lowercase().ends_with(".model3.json"))
}

// ---- The model library ----

/// Your Live2D models (folder names), A–Z.
pub fn list() -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(models_dir()).map(|r| r.flatten().filter(|e| e.path().is_dir() && model_file(&e.path()).is_some()).map(|e| e.file_name().to_string_lossy().to_string()).collect()).unwrap_or_default();
    v.sort_by_key(|s| s.to_lowercase());
    v
}

/// Adds a model from its picked files (all in one go: .model3.json, .moc3, textures, physics, motions…).
/// Files are copied into the library; references in the .model3.json are pointed at the copies.
pub fn add(files: &[String]) -> Result<String, String> {
    let model = files.iter().find(|f| f.to_lowercase().ends_with(".model3.json")).ok_or("Pick the model's .model3.json file along with the rest.")?;
    let stem = Path::new(model).file_name().and_then(|n| n.to_str()).unwrap_or("Model").trim_end_matches(".model3.json").trim_end_matches(".MODEL3.JSON");
    let safe: String = stem.chars().map(|c| if c.is_alphanumeric() || " -_".contains(c) { c } else { '_' }).collect::<String>().trim().chars().take(40).collect();
    let mut name = if safe.is_empty() { "Model".to_string() } else { safe };
    let have = list();
    let mut i = 2; let base = name.clone();
    while have.iter().any(|h| h.eq_ignore_ascii_case(&name)) { name = format!("{base} {i}"); i += 1; }
    let dir = models_dir().join(&name);
    std::fs::create_dir_all(&dir).map_err(|e| format!("Couldn't save the model: {e}"))?;
    let names: Vec<String> = files.iter().filter_map(|f| Path::new(f).file_name().map(|n| n.to_string_lossy().to_string())).collect();
    for f in files {
        let Some(n) = Path::new(f).file_name() else { continue };
        if f == model { continue; }
        std::fs::copy(f, dir.join(n)).map_err(|e| format!("Couldn't copy {}: {e}", n.to_string_lossy()))?;
    }
    // Point every reference at the file with that name (models often keep textures/motions in subfolders).
    let mut j: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(model).map_err(|e| e.to_string())?).map_err(|_| "That .model3.json couldn't be read.")?;
    let flat = |v: &mut serde_json::Value| { if let Some(s) = v.as_str() { let n = s.rsplit(['/', '\\']).next().unwrap_or(s).to_string(); *v = serde_json::Value::String(n); } };
    let refs = &mut j["FileReferences"];
    for k in ["Moc", "Physics", "Pose", "DisplayInfo", "UserData"] { if !refs[k].is_null() { flat(&mut refs[k]); } }
    if let Some(t) = refs["Textures"].as_array_mut() { for x in t.iter_mut() { flat(x); } }
    if let Some(e) = refs["Expressions"].as_array_mut() { for x in e.iter_mut() { flat(&mut x["File"]); } }
    if let Some(m) = refs["Motions"].as_object_mut() { for g in m.values_mut() { if let Some(a) = g.as_array_mut() { for x in a.iter_mut() { flat(&mut x["File"]); if !x["Sound"].is_null() { flat(&mut x["Sound"]); } } } } }
    let moc = refs["Moc"].as_str().unwrap_or("").to_string();
    if moc.is_empty() || !names.iter().any(|n| n.eq_ignore_ascii_case(&moc)) { let _ = std::fs::remove_dir_all(&dir); return Err("The .moc3 file is missing: select all of the model's files.".into()); }
    let mname = Path::new(model).file_name().unwrap().to_string_lossy().to_string();
    std::fs::write(dir.join(&mname), serde_json::to_string_pretty(&j).unwrap_or_default()).map_err(|e| e.to_string())?;
    Ok(name)
}

pub fn remove(name: &str) {
    if name.is_empty() || name.contains("..") || name.contains('\\') || name.contains('/') { return; }
    let _ = std::fs::remove_dir_all(models_dir().join(name));
}
