//! Finds scene collections from other streaming apps and converts them into Xtreme Cast scenes.
//!   OBS Studio:         %APPDATA%\obs-studio\basic\scenes\*.json
//!   Streamlabs Desktop: %APPDATA%\slobs-client\SceneCollections\*.json
//! Everything comes across: images, slide shows, media, browser sources (URL, size, CSS), text (font, size,
//! color), colors, display / window / game capture (with their targets), cameras and capture cards (same
//! device), nested scenes and groups, with position, scale, alignment, bounds, crop, rotation, visibility,
//! locks and filters (chroma / color key, opacity, crop). Browser sources pointing at Atlas overlays become
//! the matching Atlas widget. OBS's Desktop Audio / Mic devices and audio sources become mixer channels.
use std::path::PathBuf;
use serde_json::Value;
use crate::{audio::AudioSrc, state::{Channel, Kind, Scene, Source}};

#[derive(Clone, PartialEq, Debug)]
pub struct Found { pub app: &'static str, pub name: String, pub path: PathBuf, pub scenes: usize, pub sources: usize, pub stamp: String }

fn appdata() -> Option<PathBuf> { std::env::var_os("APPDATA").map(PathBuf::from) }
fn obs_scenes_dir() -> Option<PathBuf> {
    std::env::var_os("XTREME_OBS_DIR").map(PathBuf::from).or_else(|| appdata().map(|a| a.join("obs-studio"))).map(|d| d.join("basic").join("scenes"))
}
fn slobs_dir() -> Option<PathBuf> {
    std::env::var_os("XTREME_SLOBS_DIR").map(PathBuf::from).or_else(|| appdata().map(|a| a.join("slobs-client"))).map(|d| d.join("SceneCollections"))
}

/// Every scene collection found, with how many scenes and sources it has.
pub fn scan() -> Vec<Found> { scan_report().0 }

/// Like scan(), plus the collection files that couldn't be read (and why), so the import can say so instead of
/// "nothing found".
pub fn scan_report() -> (Vec<Found>, Vec<String>) {
    let (mut out, mut bad) = (vec![], vec![]);
    let list = |dir: Option<PathBuf>| -> Vec<PathBuf> {
        dir.and_then(|d| std::fs::read_dir(d).ok()).map(|r| r.flatten().map(|e| e.path())
            .filter(|p| p.extension().map(|x| x == "json").unwrap_or(false) && !p.to_string_lossy().contains(".bak")).collect()).unwrap_or_default()
    };
    for p in list(obs_scenes_dir()) {
        match inspect(&p, Some("OBS Studio")) { Ok(Some(f)) => out.push(f), Ok(None) => {}, Err(e) => bad.push(e) }
    }
    for p in list(slobs_dir()) {
        if p.file_name().map(|n| n == "manifest.json").unwrap_or(false) { continue; }
        match inspect(&p, Some("Streamlabs Desktop")) { Ok(Some(f)) => out.push(f), Ok(None) => {}, Err(e) => bad.push(e) }
    }
    (out, bad)
}

/// A scene collection file picked by hand: an OBS export, a portable OBS, a copy from another PC. OBS Studio or
/// Streamlabs Desktop format, told apart by what's inside.
pub fn from_file(path: &std::path::Path) -> Result<Found, String> {
    let p = path.to_path_buf();
    inspect(&p, None)?.ok_or_else(|| format!("{}: no scenes in it (it isn't an OBS Studio or Streamlabs scene collection)", file_name(&p)))
}

/// What a collection file holds. `app`: where it was found (None: work it out from the contents).
/// Ok(None) = readable, but no scenes in it.
fn inspect(p: &PathBuf, app: Option<&'static str>) -> Result<Option<Found>, String> {
    let j = read_json(p)?;
    let obs = || {
        let srcs = j.get("sources").and_then(Value::as_array)?;
        let scenes = srcs.iter().filter(|s| s.get("id").and_then(Value::as_str) == Some("scene")).count();
        (scenes > 0).then(|| (scenes, srcs.len() - scenes + j.get("groups").and_then(Value::as_array).map(|g| g.len()).unwrap_or(0)))
    };
    let slobs = || {
        let scenes = j.pointer("/scenes/items").and_then(Value::as_array).map(|a| a.len()).filter(|n| *n > 0)?;
        Some((scenes, j.pointer("/sources/items").and_then(Value::as_array).map(|a| a.len()).unwrap_or(0)))
    };
    let (app, counts) = match app {
        Some("OBS Studio") => ("OBS Studio", obs()),
        Some(_) => ("Streamlabs Desktop", slobs()),
        None => match (obs(), slobs()) { (Some(c), _) => ("OBS Studio", Some(c)), (None, Some(c)) => ("Streamlabs Desktop", Some(c)), _ => ("OBS Studio", None) },
    };
    let Some((scenes, sources)) = counts else { return Ok(None) };
    let name = if app == "OBS Studio" { j.get("name").and_then(Value::as_str).map(String::from) } else { slobs_name(p) }.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| stem(p));
    Ok(Some(Found { app, name, scenes, sources, stamp: stamp(p), path: p.clone() }))
}

fn file_name(p: &PathBuf) -> String { p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default() }

/// Reads a collection file, saying why not if it can't (a byte-order mark at the start is fine).
fn read_json(p: &PathBuf) -> Result<Value, String> {
    let text = std::fs::read_to_string(p).map_err(|e| format!("{}: couldn't open it ({e})", file_name(p)))?;
    serde_json::from_str(text.strip_prefix('\u{feff}').unwrap_or(&text)).map_err(|e| format!("{}: not readable as a scene collection ({e})", file_name(p)))
}
fn read(p: &PathBuf) -> Option<Value> { read_json(p).ok() }
fn stem(p: &PathBuf) -> String { p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default() }
fn stamp(p: &PathBuf) -> String {
    let t = std::fs::metadata(p).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0);
    format!("{}|{t}", p.display())
}
/// Streamlabs keeps collection names in manifest.json next to the files.
fn slobs_name(p: &PathBuf) -> Option<String> {
    let m = read(&p.parent()?.join("manifest.json"))?;
    let id = stem(p);
    m.get("collections")?.as_array()?.iter().find(|c| c.get("id").and_then(Value::as_str) == Some(&id))?.get("name")?.as_str().map(String::from)
}

// ---- remembering what was already offered ----
fn seen_file() -> Option<PathBuf> { appdata().map(|a| a.join("Xtreme Cast").join("scene-import-seen.txt")) }
pub fn unseen(found: &[Found]) -> Vec<Found> {
    let seen = seen_file().and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default();
    if seen.lines().any(|l| l == "never") { return vec![]; }
    found.iter().filter(|f| !seen.lines().any(|l| l == f.stamp)).cloned().collect()
}
pub fn mark_seen(found: &[Found], never: bool) {
    let Some(f) = seen_file() else { return };
    let _ = std::fs::create_dir_all(f.parent().unwrap());
    let mut text = std::fs::read_to_string(&f).unwrap_or_default();
    for x in found { text.push_str(&x.stamp); text.push('\n'); }
    if never { text.push_str("never\n"); }
    let _ = std::fs::write(f, text);
}

// ---- converting ----

/// OBS stores colors as 0xAABBGGRR.
fn obs_color(v: Option<&Value>) -> String {
    let c = v.and_then(Value::as_u64).unwrap_or(0xff22253a) as u32;
    format!("#{:02x}{:02x}{:02x}", c & 0xff, (c >> 8) & 0xff, (c >> 16) & 0xff)
}

struct Ids<'a>(&'a mut u32);
impl Ids<'_> { fn next(&mut self) -> u32 { *self.0 += 1; *self.0 } }

/// Converts one collection (`next_id` is advanced for every new scene, source and channel): (normal scenes,
/// vertical scenes, audio channels, the sources with no equivalent).
/// Vertical: scenes on an Aitum Vertical canvas, scenes named "vertical", "TikTok", "Shorts", "Reels", "9:16"
/// or "portrait", or every scene if OBS's canvas itself is portrait. Placed on the 1080×1920 canvas.
pub fn load_split(f: &Found, next_id: &mut u32) -> Result<(Vec<Scene>, Vec<Scene>, Vec<Channel>, Vec<String>), String> {
    let mut j = read_json(&f.path)?;
    let mut ids = Ids(next_id);
    // OBS saves groups in their own list ("groups"), not with the other sources: put them with the rest, or every
    // group (and everything in it) goes missing.
    if f.app == "OBS Studio" {
        let groups = j.get("groups").and_then(Value::as_array).cloned().unwrap_or_default();
        if !groups.is_empty() {
            if !j.get("sources").map(Value::is_array).unwrap_or(false) { j["sources"] = Value::Array(vec![]); }
            if let Some(arr) = j.get_mut("sources").and_then(Value::as_array_mut) {
                for g in groups { let n = g.get("name").and_then(Value::as_str).map(String::from); if !arr.iter().any(|s| s.get("name").and_then(Value::as_str).map(String::from) == n) { arr.push(g); } }
            }
        }
    }
    // Aitum Vertical keeps its canvases in the collection (modules → vertical-canvas): each with its size and
    // its scenes (names, or whole scenes it saves there itself rather than in OBS's own list).
    let mut aitum: Vec<(String, (f64, f64))> = vec![];
    let mut extra: Vec<Value> = vec![];
    if let Some(canvases) = j.pointer("/modules/vertical-canvas").and_then(Value::as_array) {
        let have: Vec<String> = j.get("sources").and_then(Value::as_array).map(|v| v.iter().filter_map(|s| s.get("name").and_then(Value::as_str).map(String::from)).collect()).unwrap_or_default();
        for c in canvases {
            let num = |k: &str| c.get(k).and_then(Value::as_f64).filter(|v| *v > 0.0);
            let size = (num("width").unwrap_or(1080.0), num("height").unwrap_or(1920.0));
            for sc in c.get("scenes").and_then(Value::as_array).cloned().unwrap_or_default() {
                let Some(n) = sc.as_str().or_else(|| sc.get("name").and_then(Value::as_str)).map(String::from) else { continue };
                if sc.pointer("/settings/items").is_some() && !have.contains(&n) {
                    let mut v = sc.clone();
                    if v.get("id").is_none() { v["id"] = Value::from("scene"); }
                    extra.push(v);
                }
                aitum.push((n, size));
            }
        }
    }
    if !extra.is_empty() { if let Some(arr) = j.get_mut("sources").and_then(Value::as_array_mut) { arr.extend(extra); } }
    let (scenes, canvas_of, channels, skipped) = if f.app == "OBS Studio" { load_obs(&j, &mut ids)? } else { let (s, c, k) = load_slobs(&j, &mut ids)?; let n = s.len(); (s, vec![String::new(); n], c, k) };
    let main = if f.app == "OBS Studio" { obs_canvas() } else { (1920.0, 1080.0) };
    let portrait_canvas = f.app == "OBS Studio" && main.1 > main.0;
    let named = |n: &str| { let l = n.to_lowercase(); ["vertical", "tiktok", "tik tok", "shorts", "reels", "9:16", "9x16", "portrait"].iter().any(|k| l.contains(k)) };
    // OBS 31+ canvases: a scene on another canvas (Aitum Vertical's, or another plugin's) carries that canvas's id,
    // and can have the same name as a scene on the main canvas. When the collection says which canvas each scene
    // is on, that decides (not names).
    let main_cu = main_canvas_uuid(&j, &scenes, &canvas_of);
    let defs = canvas_defs(&j);
    let other_default = aitum.first().map(|a| a.1).unwrap_or((1080.0, 1920.0));
    let (mut normal, mut vertical) = (vec![], vec![]);
    for (sc, cu) in scenes.into_iter().zip(canvas_of) {
        if let Some(m) = &main_cu {
            if cu != *m {
                let size = defs.iter().find(|d| d.0 == cu).and_then(|d| d.1).unwrap_or(other_default);
                if size.1 > size.0 { vertical.push(to_vertical(sc, Some((main, size)))); } else { normal.push(sc); }
            } else { normal.push(sc); }
            continue;
        }
        if let Some((_, size)) = aitum.iter().find(|a| a.0 == sc.name) { vertical.push(to_vertical(sc, Some((main, *size)))); }
        else if portrait_canvas { vertical.push(to_vertical(sc, Some((main, main)))); }
        else if named(&sc.name) { vertical.push(to_vertical(sc, None)); }
        else { normal.push(sc); }
    }
    // Aitum Vertical makes a vertical scene for every scene, empty until it's set up: those get the 16:9 scene's layout
    // (centered), so the vertical canvas shows something instead of black. Ones with layers are kept as they are.
    crate::state::fill_empty_verticals(&normal, &mut vertical, ids.0, None);
    // The scene that was on air in OBS goes first on both canvases (the vertical one opens on the same scene).
    if let Some(cur) = j.get("current_scene").and_then(Value::as_str) {
        if let Some(i) = normal.iter().position(|s| s.name == cur) { let s = normal.remove(i); normal.insert(0, s); }
        if let Some(i) = vertical.iter().position(|s| crate::state::same_scene_name(&s.name, cur)) { let s = vertical.remove(i); vertical.insert(0, s); }
    }
    Ok((normal, vertical, channels, skipped))
}

/// Which canvas is OBS's main one, when scenes say which canvas they're on ("canvas_uuid"); None when they don't.
/// Scenes without an id are on the main canvas. Otherwise it's the canvas that isn't a known portrait canvas and has
/// the most scenes in OBS's own scene list (only the main canvas's scenes are listed there), then the most scenes.
fn main_canvas_uuid(j: &Value, scenes: &[Scene], canvas_of: &[String]) -> Option<String> {
    if !canvas_of.iter().any(|c| !c.is_empty()) { return None; }
    let mut ids: Vec<&String> = canvas_of.iter().collect();
    ids.sort(); ids.dedup();
    if ids.len() == 1 { return Some(ids[0].clone()); }
    if canvas_of.iter().any(|c| c.is_empty()) { return Some(String::new()); }
    let listed: Vec<&str> = j.get("scene_order").and_then(Value::as_array).map(|o| o.iter().filter_map(|x| x.get("name").and_then(Value::as_str)).collect()).unwrap_or_default();
    let portrait: Vec<String> = canvas_defs(j).into_iter().filter(|d| d.1.map(|s| s.1 > s.0).unwrap_or(false)).map(|d| d.0).collect();
    ids.into_iter().max_by_key(|cu| {
        let mine = || scenes.iter().zip(canvas_of).filter(|(_, c)| c == cu);
        (!portrait.contains(cu), mine().filter(|(s, _)| listed.contains(&s.name.as_str())).count(), mine().count())
    }).cloned()
}

/// Canvases the collection describes: (id, size if given). From OBS's own list ("canvases") and Aitum Vertical's.
fn canvas_defs(j: &Value) -> Vec<(String, Option<(f64, f64)>)> {
    fn size_in(o: &Value, depth: u32) -> Option<(f64, f64)> {
        for (w, h) in [("width", "height"), ("base_width", "base_height"), ("base_cx", "base_cy"), ("canvas_width", "canvas_height"), ("cx", "cy")] {
            if let (Some(a), Some(b)) = (o.get(w).and_then(Value::as_f64), o.get(h).and_then(Value::as_f64)) { if a > 0.0 && b > 0.0 { return Some((a, b)); } }
        }
        if depth == 0 { return None; }
        o.as_object()?.values().filter(|v| v.is_object()).find_map(|v| size_in(v, depth - 1))
    }
    let mut out = vec![];
    for c in j.get("canvases").and_then(Value::as_array).into_iter().flatten() {
        if let Some(u) = c.get("uuid").and_then(Value::as_str) { out.push((u.to_string(), size_in(c, 2))); }
    }
    for c in j.pointer("/modules/vertical-canvas").and_then(Value::as_array).into_iter().flatten() {
        if let Some(u) = ["canvas_uuid", "uuid", "canvas"].iter().find_map(|k| c.get(*k).and_then(Value::as_str)) {
            out.push((u.to_string(), size_in(c, 0).or(Some((1080.0, 1920.0)))));
        }
    }
    out
}

/// A scene's layout onto the 1080×1920 canvas. `native` (OBS main canvas, the scene's own canvas): it was
/// made for a portrait canvas (just rescale); otherwise it was laid out on 16:9, so its 1920×1080 picture is centered on the vertical canvas.
fn to_vertical(mut sc: Scene, native: Option<((f64, f64), (f64, f64))>) -> Scene {
    fn walk(v: &mut [Source], f: &dyn Fn(&mut Source)) { for s in v.iter_mut() { f(s); walk(&mut s.children, f); } }
    if let Some((main, own)) = native {
        // Imported coordinates were scaled by OBS's main canvas (main → 1920×1080), but this scene was laid out
        // on its own portrait canvas (`own`): rescale exactly from that onto 1080×1920.
        let (kx, ky) = (1080.0 / own.0 * main.0 / 1920.0, 1920.0 / own.1 * main.1 / 1080.0);
        walk(&mut sc.layers, &|s| { s.x *= kx; s.w *= kx; s.y *= ky; s.h *= ky; });
    } else {
        // Made on 16:9: keep the 1920×1080 picture at its size, centered (no stretching or zooming).
        walk(&mut sc.layers, &|s| { let r = crate::state::center_on_vertical([s.x, s.y, s.w, s.h]); s.x = r[0]; s.y = r[1]; s.w = r[2]; s.h = r[3]; });
    }
    walk(&mut sc.layers, &|s| { s.x = s.x.round(); s.y = s.y.round(); s.w = s.w.round(); s.h = s.h.round(); });
    sc
}

/// OBS's canvas size from its current profile (basic.ini [Video] BaseCX/BaseCY), else 1920×1080.
fn obs_canvas() -> (f64, f64) {
    let base = std::env::var_os("XTREME_OBS_DIR").map(PathBuf::from).or_else(|| appdata().map(|a| a.join("obs-studio")));
    let Some(base) = base else { return (1920.0, 1080.0) };
    let ini = |p: PathBuf| std::fs::read_to_string(p).unwrap_or_default();
    let global = ini(base.join("global.ini"));
    let pick = |text: &str, sect: &str, key: &str| -> Option<String> {
        let mut cur = String::new();
        for l in text.lines() { let l = l.trim(); if l.starts_with('[') { cur = l.trim_matches(|c| c == '[' || c == ']').to_string(); continue; } if cur == sect { if let Some((k, v)) = l.split_once('=') { if k.trim() == key { return Some(v.trim().to_string()); } } } }
        None
    };
    let profile = pick(&global, "Basic", "ProfileDir").or_else(|| pick(&global, "Basic", "Profile")).unwrap_or_default();
    let b = ini(base.join("basic").join("profiles").join(&profile).join("basic.ini"));
    match (pick(&b, "Video", "BaseCX").and_then(|v| v.parse().ok()), pick(&b, "Video", "BaseCY").and_then(|v| v.parse().ok())) { (Some(w), Some(h)) => (w, h), _ => (1920.0, 1080.0) }
}

/// Width × height of a picture or video file, remembered. Pictures are read from their own header, so their size
/// is right even before the streaming engine (FFmpeg) has been downloaded, which is when the import is first
/// offered. The usual videos (MP4, MOV, MKV, WebM, AVI) are read from their headers too; anything else asks FFmpeg.
/// Only answers are remembered, so a file that couldn't be read yet (no FFmpeg) is tried again later.
pub(crate) fn file_size(path: &str) -> Option<(f64, f64)> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, (f64, f64)>>> = std::sync::OnceLock::new();
    let c = CACHE.get_or_init(Default::default);
    if let Some(v) = c.lock().ok()?.get(path) { return Some(*v); }
    if !std::path::Path::new(path).is_file() { return None; }
    let v = image_dims(path).or_else(|| video_dims(path)).or_else(|| crate::engine::media_dims(path))?;
    if let Ok(mut m) = c.lock() { m.insert(path.to_string(), v); }
    Some(v)
}

/// Width × height of a PNG, JPEG, GIF, BMP or WebP picture, from the start of the file. None for anything else.
pub(crate) fn image_dims(path: &str) -> Option<(f64, f64)> {
    use std::io::Read;
    let mut b = vec![];
    std::fs::File::open(path).ok()?.take(2 << 20).read_to_end(&mut b).ok()?;
    let be16 = |i: usize| -> Option<u32> { Some(((*b.get(i)? as u32) << 8) | *b.get(i + 1)? as u32) };
    let le16 = |i: usize| -> Option<u32> { Some((*b.get(i)? as u32) | ((*b.get(i + 1)? as u32) << 8)) };
    let le24 = |i: usize| -> Option<u32> { Some(le16(i)? | ((*b.get(i + 2)? as u32) << 16)) };
    let size = |w: u32, h: u32| (w > 0 && h > 0).then_some((w as f64, h as f64));
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        return size(u32::from_be_bytes(b.get(16..20)?.try_into().ok()?), u32::from_be_bytes(b.get(20..24)?.try_into().ok()?));
    }
    if b.starts_with(b"GIF8") { return size(le16(6)?, le16(8)?); }
    if b.starts_with(b"BM") {
        let w = i32::from_le_bytes(b.get(18..22)?.try_into().ok()?);
        let h = i32::from_le_bytes(b.get(22..26)?.try_into().ok()?);
        return size(w.unsigned_abs(), h.unsigned_abs());
    }
    if b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP") {
        return match b.get(12..16)? {
            b"VP8 " => size(le16(26)? & 0x3fff, le16(28)? & 0x3fff),
            b"VP8L" => { let (b1, b2, b3, b4) = (*b.get(21)? as u32, *b.get(22)? as u32, *b.get(23)? as u32, *b.get(24)? as u32); size(1 + (b1 | (b2 & 0x3f) << 8), 1 + (b2 >> 6 | b3 << 2 | (b4 & 0xf) << 10)) }
            b"VP8X" => size(1 + le24(24)?, 1 + le24(27)?),
            _ => None,
        };
    }
    if b.starts_with(&[0xff, 0xd8]) {
        // Walk the segments to the frame header (SOF0–SOF15, not DHT / JPG / DAC).
        let mut i = 2;
        while i + 9 < b.len() {
            if b[i] != 0xff { return None; }
            let m = b[i + 1];
            if m == 0xff { i += 1; continue; }
            if (0xd0..=0xd9).contains(&m) || m == 0x01 { i += 2; continue; }
            if (0xc0..=0xcf).contains(&m) && !matches!(m, 0xc4 | 0xc8 | 0xcc) { return size(be16(i + 7)?, be16(i + 5)?); }
            i += 2 + be16(i + 2)? as usize;
        }
    }
    None
}

/// Width × height of an MP4 / MOV / M4V, MKV / WebM or AVI video, from its own headers (no FFmpeg needed).
/// MP4: the first track header with a picture size, turned for phone videos filmed upright; the index can be at
/// the end of the file, so the boxes are walked with seeks. MKV / WebM: the video track's display size.
pub(crate) fn video_dims(path: &str) -> Option<(f64, f64)> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let mut head = [0u8; 12];
    f.read_exact(&mut head).ok()?;
    let size = |w: f64, h: f64| (w >= 1.0 && h >= 1.0 && w < 20000.0 && h < 20000.0).then_some((w.round(), h.round()));
    // ISO media (MP4 / MOV): the second 4 bytes name a box type.
    if matches!(&head[4..8], b"ftyp" | b"moov" | b"mdat" | b"wide" | b"free" | b"skip" | b"pnot") {
        // Walk boxes between `from` and `to`, going into moov / trak; returns the first video tkhd's size.
        fn walk(f: &mut std::fs::File, from: u64, to: u64, depth: u32) -> Option<(f64, f64)> {
            let mut at = from;
            while at + 8 <= to && depth < 6 {
                f.seek(SeekFrom::Start(at)).ok()?;
                let mut h = [0u8; 16];
                f.read_exact(&mut h[..8]).ok()?;
                let mut sz = u32::from_be_bytes(h[0..4].try_into().ok()?) as u64;
                let mut hl = 8;
                if sz == 1 { f.read_exact(&mut h[8..16]).ok()?; sz = u64::from_be_bytes(h[8..16].try_into().ok()?); hl = 16; }
                if sz == 0 { sz = to - at; }
                if sz < hl { return None; }
                let kind = &h[4..8];
                if kind == b"moov" || kind == b"trak" {
                    if let Some(r) = walk(f, at + hl, (at + sz).min(to), depth + 1) { return Some(r); }
                } else if kind == b"tkhd" {
                    let mut b = vec![0u8; ((sz - hl) as usize).min(128)];
                    f.read_exact(&mut b).ok()?;
                    let base = if b.first() == Some(&1) { 4 + 8 + 8 + 4 + 4 + 8 } else { 4 + 4 + 4 + 4 + 4 + 4 };
                    let m = base + 8 + 2 + 2 + 2 + 2;   // reserved, layer, alternate group, volume, reserved → matrix
                    let fx = |i: usize| -> Option<i32> { Some(i32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?)) };
                    let (w, hgt) = (fx(m + 36)? as f64 / 65536.0, fx(m + 40)? as f64 / 65536.0);
                    if w >= 1.0 && hgt >= 1.0 {
                        // Matrix [a b u; c d v; x y w]: a = 0 with b = ±1 means turned a quarter.
                        let (a, bb) = (fx(m)?, fx(m + 4)?);
                        return Some(if a == 0 && bb.unsigned_abs() == 0x10000 { (hgt, w) } else { (w, hgt) });
                    }
                }
                at += sz;
            }
            None
        }
        let (w, h) = walk(&mut f, 0, len, 0)?;
        return size(w, h);
    }
    let mut b = head.to_vec();
    f.take(4 << 20).read_to_end(&mut b).ok()?;
    // AVI: the main header's width and height.
    if b.starts_with(b"RIFF") && b.get(8..12) == Some(b"AVI ") {
        let i = b.windows(4).position(|w| w == b"avih")?;
        let rd = |o: usize| -> Option<f64> { Some(u32::from_le_bytes(b.get(i + 8 + o..i + 12 + o)?.try_into().ok()?) as f64) };
        return size(rd(32)?, rd(36)?);
    }
    // Matroska / WebM (EBML): Segment → Tracks → TrackEntry → Video → PixelWidth / PixelHeight (display size if set).
    if b.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]) {
        fn vint(b: &[u8], i: usize, keep_marker: bool) -> Option<(u64, usize)> {
            let first = *b.get(i)?;
            let n = first.leading_zeros() as usize + 1;
            if n > 8 { return None; }
            let mut v = if keep_marker { first as u64 } else { (first as u64) & ((1u64 << (8 - n)) - 1) };
            for k in 1..n { v = (v << 8) | *b.get(i + k)? as u64; }
            let unknown = !keep_marker && v == (1u64 << (7 * n)) - 1;
            Some((if unknown { u64::MAX } else { v }, n))
        }
        fn uint(b: &[u8]) -> f64 { b.iter().fold(0u64, |a, x| (a << 8) | *x as u64) as f64 }
        // Elements in b[from..to]; returns (pixel w, pixel h, display w, display h) of the first video track.
        fn scan(b: &[u8], from: usize, to: usize, depth: u32) -> Option<(f64, f64, f64, f64)> {
            let mut i = from;
            let mut px = (0.0, 0.0, 0.0, 0.0);
            while i < to && depth < 8 {
                let (id, idn) = vint(b, i, true)?;
                let (sz, szn) = vint(b, i + idn, false)?;
                let start = i + idn + szn;
                let end = if sz == u64::MAX { to } else { (start as u64 + sz).min(to as u64) as usize };
                match id {
                    0x18538067 | 0x1654ae6b | 0xae => { if let Some(r) = scan(b, start, end, depth + 1) { return Some(r); } }
                    0xe0 => {
                        let mut j = start;
                        while j < end {
                            let (cid, cn) = vint(b, j, true)?;
                            let (csz, csn) = vint(b, j + cn, false)?;
                            let (s, e) = (j + cn + csn, (j + cn + csn + csz as usize).min(end));
                            let v = uint(b.get(s..e)?);
                            match cid { 0xb0 => px.0 = v, 0xba => px.1 = v, 0x54b0 => px.2 = v, 0x54ba => px.3 = v, _ => {} }
                            j = e;
                        }
                        if px.0 > 0.0 && px.1 > 0.0 { return Some(px); }
                    }
                    0x1f43b675 => return None,   // the first cluster: no video track header before the pictures
                    _ => {}
                }
                if end <= i { return None; }
                i = end;
            }
            None
        }
        let (pw, ph, dw, dh) = scan(&b, 0, b.len(), 0)?;
        return if dw > 0.0 && dh > 0.0 { size(dw, dh) } else { size(pw, ph) };
    }
    None
}

/// This PC's monitors in Windows' order (the order OBS numbers them in): OBS-style device id (lowercase),
/// size in pixels, and whether it's the main one.
#[cfg(target_os = "windows")]
pub(crate) fn monitors() -> Vec<(String, (f64, f64), bool)> {
    use windows_sys::Win32::Foundation::{BOOL, LPARAM, RECT};
    use windows_sys::Win32::Graphics::Gdi::{EnumDisplayDevicesW, EnumDisplayMonitors, EnumDisplaySettingsW, GetMonitorInfoW, DEVMODEW, DISPLAY_DEVICEW, ENUM_CURRENT_SETTINGS, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW};
    use windows_sys::Win32::UI::WindowsAndMessaging::{EDD_GET_DEVICE_INTERFACE_NAME, MONITORINFOF_PRIMARY};
    unsafe extern "system" fn each(m: HMONITOR, _: HDC, _: *mut RECT, l: LPARAM) -> BOOL {
        let out = &mut *(l as *mut Vec<(String, (f64, f64), bool)>);
        let mut mi: MONITORINFOEXW = std::mem::zeroed();
        mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(m, &mut mi as *mut MONITORINFOEXW as *mut MONITORINFO) == 0 { return 1; }
        let r = mi.monitorInfo.rcMonitor;
        // The real resolution (the rectangle can be scaled for programs that aren't DPI-aware).
        let mut dm: DEVMODEW = std::mem::zeroed();
        dm.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
        let size = if EnumDisplaySettingsW(mi.szDevice.as_ptr(), ENUM_CURRENT_SETTINGS, &mut dm) != 0 && dm.dmPelsWidth > 0 { (dm.dmPelsWidth as f64, dm.dmPelsHeight as f64) }
            else { ((r.right - r.left) as f64, (r.bottom - r.top) as f64) };
        // The monitor's device path, which OBS saves as "monitor_id".
        let mut dd: DISPLAY_DEVICEW = std::mem::zeroed();
        dd.cb = std::mem::size_of::<DISPLAY_DEVICEW>() as u32;
        let id = if EnumDisplayDevicesW(mi.szDevice.as_ptr(), 0, &mut dd, EDD_GET_DEVICE_INTERFACE_NAME) != 0 {
            let n = dd.DeviceID.iter().position(|c| *c == 0).unwrap_or(dd.DeviceID.len());
            String::from_utf16_lossy(&dd.DeviceID[..n]).to_lowercase()
        } else { String::new() };
        out.push((id, size, mi.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0));
        1
    }
    let mut v: Vec<(String, (f64, f64), bool)> = vec![];
    unsafe { EnumDisplayMonitors(std::ptr::null_mut(), std::ptr::null(), Some(each), &mut v as *mut _ as LPARAM); }
    v
}
#[cfg(not(target_os = "windows"))]
pub(crate) fn monitors() -> Vec<(String, (f64, f64), bool)> { vec![] }

fn audio_channel(id: &str, name: &str, src: &Value, ids: &mut Ids) -> Option<Channel> {
    let source = match id {
        "wasapi_input_capture" | "dshow_audio_input" => AudioSrc::Input(String::new()),
        "wasapi_output_capture" => AudioSrc::Output(String::new()),
        // Application Audio Capture: "Title:Class:app.exe" → that app's sound.
        "wasapi_process_output_capture" => {
            let exe = obs_window(src.pointer("/settings/window").and_then(Value::as_str).unwrap_or("")).1;
            if exe.is_empty() { AudioSrc::App(String::new()) } else { AudioSrc::App(exe) }
        }
        _ => return None,
    };
    // OBS's volume is a multiplier; the mixer works in dB. Device ids from OBS don't match Windows' device
    // names, so the default device is used; pick another in the mixer.
    let vol = src.get("volume").and_then(Value::as_f64).unwrap_or(1.0);
    let db = if vol > 0.0 { (20.0 * vol.log10()).clamp(-60.0, 6.0) } else { -60.0 };
    Some(Channel { id: ids.next(), name: name.to_string(), volume_db: (db * 10.0).round() / 10.0, muted: src.get("muted").and_then(Value::as_bool).unwrap_or(false), source, filters: vec![], duck_under: 0, duck_db: 12.0, of_source: 0 })
}

/// "Title:Class:exe" (OBS window string; ':' inside parts is written "#3A") → (title, exe).
fn obs_window(s: &str) -> (String, String) {
    let un = |p: &str| p.replace("#3A", ":").replace("#22", "\"");
    let parts: Vec<&str> = s.split(':').collect();
    (parts.first().map(|p| un(p)).unwrap_or_default(), parts.get(2).map(|p| un(p)).unwrap_or_default())
}

/// One OBS source → an Xtreme Cast source (no position yet) and its own size in OBS pixels.
/// None = no equivalent (plugins and the like); `scene_ids` maps nested scene names to new scene ids.
fn convert_source(id: &str, name: &str, src: &Value, canvas: (f64, f64), scene_ids: &std::collections::HashMap<String, u32>, scene_sizes: &std::collections::HashMap<u32, (f64, f64)>, ids: &mut Ids) -> Option<(Source, (f64, f64))> {
    let set = src.get("settings").cloned().unwrap_or(Value::Null);
    let st = |k: &str| set.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let num = |k: &str| set.get(k).and_then(Value::as_f64);
    let b = |k: &str, d: bool| set.get(k).and_then(Value::as_bool).unwrap_or(d);
    let kind = match id {
        "image_source" => Kind::Image,
        "slideshow" | "slideshow_v2" => Kind::Slideshow,
        "ffmpeg_source" | "vlc_source" => Kind::Media,
        "browser_source" | "streamlabs_widget" => Kind::Browser,
        "text_gdiplus" | "text_gdiplus_v2" | "text_gdiplus_v3" | "text_ft2_source" | "text_ft2_source_v2" => Kind::Text,
        "color_source" | "color_source_v2" | "color_source_v3" => Kind::Color,
        "monitor_capture" | "display_capture" | "screen_capture" => Kind::Display,
        "window_capture" => Kind::Window,
        "game_capture" => Kind::Game,
        "dshow_input" | "av_capture_input" | "v4l2_input" | "nvidia_broadcast_camera" | "elgato_capture" => Kind::Capture,
        "scene" => Kind::Scene,
        "group" => Kind::Folder,
        _ => return None,
    };
    let mut s = Source::new(ids.next(), kind, name);
    s.shadow = false; s.radius = 0.0;
    let mut native = canvas;
    match kind {
        Kind::Image => { s.file = st("file"); if let Some(sz) = file_size(&s.file) { native = sz; } }
        Kind::Slideshow => {
            s.files = set.get("files").and_then(Value::as_array).map(|a| a.iter().filter(|f| !f.get("hidden").and_then(Value::as_bool).unwrap_or(false)).filter_map(|f| f.get("value").and_then(Value::as_str).map(String::from)).collect()).unwrap_or_default();
            s.interval = num("slide_time").map(|ms| ms / 1000.0).unwrap_or(8.0).max(0.5);
            // OBS's "Bounding size / aspect ratio": a size ("1920x1080") or a shape ("16:9"); Automatic = the widest and
            // tallest of its pictures (each one is fitted inside, keeping its shape).
            let custom = st("use_custom_size");
            let num2 = |a: &str, b: &str| -> Option<(f64, f64)> { let (x, y) = (a.trim().parse::<f64>().ok()?, b.trim().parse::<f64>().ok()?); (x > 0.0 && y > 0.0).then_some((x, y)) };
            let set_size = custom.split_once('x').and_then(|(a, b)| num2(a, b)).or_else(|| custom.split_once(':').and_then(|(a, b)| num2(a, b)).map(|(a, b)| (canvas.1 * a / b, canvas.1)));
            let pics: Vec<(f64, f64)> = s.files.iter().filter_map(|f| file_size(f)).collect();
            if let Some(sz) = set_size { native = sz; }
            else if !pics.is_empty() { native = (pics.iter().map(|p| p.0).fold(0.0, f64::max), pics.iter().map(|p| p.1).fold(0.0, f64::max)); }
        }
        Kind::Media => {
            if id == "vlc_source" { s.file = set.pointer("/playlist/0/value").and_then(Value::as_str).unwrap_or("").to_string(); s.looping = b("loop", true); }
            else { s.file = if b("is_local_file", true) { st("local_file") } else { st("input") }; s.looping = b("looping", false); }
            if let Some(sz) = file_size(&s.file) { native = sz; }
        }
        Kind::Browser => {
            let url = if b("is_local_file", false) { format!("file:///{}", st("local_file").replace('\\', "/")) } else { st("url") };
            s.url = url.clone();
            s.page_w = num("width").unwrap_or(800.0); s.page_h = num("height").unwrap_or(600.0);
            s.css = st("css");
            s.local_file = b("is_local_file", false);
            if b("fps_custom", false) { s.page_fps = num("fps").unwrap_or(30.0).clamp(1.0, 60.0) as u32; }
            s.control_audio = b("reroute_audio", false);
            s.shutdown_hidden = b("shutdown", false);
            s.refresh_active = b("restart_when_active", false);
            native = (s.page_w, s.page_h);
            // Atlas overlays become the matching Atlas widget.
            let w = |k: &str| url.contains(&format!("/overlay/{k}/"));
            let widget = if w("alerts") { Some(Kind::Alert) } else if w("chat") { Some(Kind::ChatBox) } else if w("feed") { Some(Kind::EventList) } else if w("stats") { Some(Kind::Stats) } else if w("goal") { Some(Kind::Goal) } else if w("counter") { Some(Kind::Counter) } else { None };
            if let Some(k) = widget { s.kind = k; s.ov = url.split_once('?').map(|(_, q)| q.to_string()).unwrap_or_default(); }
        }
        Kind::Text => {
            s.text = if b("read_from_file", false) { std::fs::read_to_string(st("file")).unwrap_or_default() } else { st("text") };
            s.font = set.pointer("/font/face").and_then(Value::as_str).unwrap_or("Arial").to_string();
            let size = set.pointer("/font/size").and_then(Value::as_f64).unwrap_or(48.0);
            s.font_size = (size * 1080.0 / canvas.1).round().max(8.0);
            s.color = obs_color(set.get("color").or(set.get("color1")).or(Some(&serde_json::json!(0xffffffffu32))));
            let lines = s.text.lines().count().max(1) as f64;
            let longest = s.text.lines().map(|l| l.chars().count()).max().unwrap_or(1).max(1) as f64;
            native = ((longest * size * 0.56).max(size), lines * size * 1.3);
            // A fixed text box in OBS ("Use custom text extents", or FreeType's custom width): exactly that size.
            if b("extents", false) { if let (Some(w), Some(h)) = (num("extents_cx"), num("extents_cy")) { if w > 0.0 && h > 0.0 { native = (w, h); } } }
            if let Some(w) = num("custom_width").filter(|w| *w > 0.0) { native.0 = w; }
        }
        Kind::Color => { s.color = obs_color(set.get("color")); native = (num("width").unwrap_or(canvas.0), num("height").unwrap_or(canvas.1)); }
        Kind::Display => {
            // Which monitor: OBS 28+ saves the monitor's device path ("monitor_id"), older versions its number.
            // Its size is that monitor's resolution (not the canvas: a 1440p screen in a 1080p canvas is scaled 0.75).
            let mons = monitors();
            let want = st("monitor_id").to_lowercase();
            let idx = mons.iter().position(|m| !want.is_empty() && m.0 == want).or_else(|| num("monitor").map(|m| m.max(0.0) as usize)).unwrap_or(0);
            s.dev = idx.to_string();
            if let Some(m) = mons.get(idx) { native = m.1; }
        }
        Kind::Window => { let (t, _) = obs_window(&st("window")); s.dev_label = t; }
        Kind::Game => {
            if st("capture_mode") == "any_fullscreen" || st("window").is_empty() { s.dev = "fullscreen".into(); }
            else { let (t, exe) = obs_window(&st("window")); s.dev = format!("exe:{exe}"); s.dev_label = t; }
            // A game runs full screen on the main monitor, at its resolution.
            if let Some(m) = monitors().into_iter().find(|m| m.2) { native = m.1; }
        }
        Kind::Capture => {
            // OBS saves "name:device path" (a USB path, or "__elgato…" for Elgato's own driver), escaping ':' as #3A.
            let dev = st("video_device_id");
            let name = crate::engine::obs_device_name(&dev);
            if !name.is_empty() { s.dev = format!("dshow:{name}"); s.dev_label = name.clone(); }
            // OBS's own Resolution / FPS ("Resolution/FPS Type: Custom"): opened the same way here.
            if num("res_type").unwrap_or(0.0) as i64 == 1 {
                if st("resolution").split_once('x').map(|(w, h)| w.trim().parse::<u32>().is_ok() && h.trim().parse::<u32>().is_ok()).unwrap_or(false) { s.cap_size = st("resolution"); }
                if let Some(iv) = num("frame_interval").filter(|v| *v > 0.0) { let f = 10_000_000.0 / iv; s.cap_fps = if (f - f.round()).abs() < 0.01 { format!("{}", f.round()) } else { format!("{f:.2}") }; }
            }
            if let Some((w, h)) = st("resolution").split_once('x').and_then(|(w, h)| Some((w.parse::<f64>().ok()?, h.parse::<f64>().ok()?))) { native = (w, h); }
            let l = name.to_lowercase();
            if ["vtube", "vseeface", "warudo", "vnyan", "animaze"].iter().any(|v| l.contains(v)) { s.vtuber = true; }
        }
        Kind::Scene => {
            let by_uuid = src.get("uuid").and_then(Value::as_str).and_then(|u| scene_ids.get(&format!("uuid:{u}")));
            s.scene_ref = by_uuid.or_else(|| scene_ids.get(name)).copied().unwrap_or(0);
            // A scene from a portrait canvas (Aitum Vertical) is that canvas's size, not the main canvas's.
            if let Some(sz) = scene_sizes.get(&s.scene_ref) { native = *sz; }
        }
        _ => {}
    }
    // Filters: chroma / color key, opacity, crop.
    for f in src.get("filters").and_then(Value::as_array).cloned().unwrap_or_default() {
        if !f.get("enabled").and_then(Value::as_bool).unwrap_or(true) { continue; }
        let fid = f.get("id").and_then(Value::as_str).unwrap_or("");
        let fs = f.get("settings").cloned().unwrap_or(Value::Null);
        let fnum = |k: &str| fs.get(k).and_then(Value::as_f64);
        match fid {
            "chroma_key_filter" | "chroma_key_filter_v2" | "color_key_filter" | "color_key_filter_v2" => {
                s.chroma = true;
                s.chroma_color = match fs.get("key_color_type").and_then(Value::as_str).unwrap_or("green") { "blue" => "#0000ff".into(), "magenta" => "#ff00ff".into(), "red" => "#ff0000".into(), "custom" => obs_color(fs.get("key_color")), _ => "#00ff00".into() };
                s.chroma_similarity = (fnum("similarity").unwrap_or(400.0) / 10.0).clamp(1.0, 100.0);
            }
            "color_filter" | "color_filter_v2" => { if let Some(o) = fnum("opacity") { s.opacity = if fid.ends_with("v2") { o * 100.0 } else { o }.clamp(0.0, 100.0); } }
            "crop_filter" => {
                if !fs.get("relative").and_then(Value::as_bool).unwrap_or(true) { continue; }
                for (i, k) in ["left", "top", "right", "bottom"].iter().enumerate() { s.crop[i] += fnum(k).unwrap_or(0.0).max(0.0); }
            }
            _ => {}
        }
    }
    Some((s, native))
}

/// OBS scene item transform → canvas box (x, y, w, h) in OBS pixels, given the source's own size.
fn item_box(it: &Value, native: (f64, f64), crop: [f64; 4]) -> (f64, f64, f64, f64) {
    let f = |p: &str, d: f64| it.pointer(p).and_then(Value::as_f64).unwrap_or(d);
    let (cl, ct, cr, cb) = (f("/crop_left", 0.0) + crop[0], f("/crop_top", 0.0) + crop[1], f("/crop_right", 0.0) + crop[2], f("/crop_bottom", 0.0) + crop[3]);
    let (nw, nh) = ((native.0 - cl - cr).max(2.0), (native.1 - ct - cb).max(2.0));
    let mut align = it.get("align").and_then(Value::as_u64).unwrap_or(5);
    // A negative scale (flip) puts the picture on the other side of its position point.
    let flip_bits = |a: u64, lo: u64, hi: u64| if a & lo != 0 { (a & !lo) | hi } else if a & hi != 0 { (a & !hi) | lo } else { a };
    if f("/scale/x", 1.0) < 0.0 { align = flip_bits(align, 1, 2); }
    if f("/scale/y", 1.0) < 0.0 { align = flip_bits(align, 4, 8); }
    let off = |a: u64, w: f64, h: f64| -> (f64, f64) { (if a & 1 != 0 { 0.0 } else if a & 2 != 0 { w } else { w / 2.0 }, if a & 4 != 0 { 0.0 } else if a & 8 != 0 { h } else { h / 2.0 }) };
    let (px, py) = (f("/pos/x", 0.0), f("/pos/y", 0.0));
    let bt = it.get("bounds_type").and_then(Value::as_u64).unwrap_or(0);
    if bt == 0 {
        let (w, h) = (nw * f("/scale/x", 1.0).abs(), nh * f("/scale/y", 1.0).abs());
        let (ox, oy) = off(align, w, h);
        return (px - ox, py - oy, w, h);
    }
    // Bounding box: the item box is the bounds; the picture sits inside it.
    let (bw, bh) = (f("/bounds/x", nw).abs().max(2.0), f("/bounds/y", nh).abs().max(2.0));
    let (bx0, by0) = { let (ox, oy) = off(align, bw, bh); (px - ox, py - oy) };
    let k = match bt { 1 => None, 2 => Some((bw / nw).min(bh / nh)), 3 => Some((bw / nw).max(bh / nh)), 4 => Some(bw / nw), 5 => Some(bh / nh), 6 => Some((bw / nw).min(bh / nh).min(1.0)), _ => None };
    let Some(k) = k else { return (bx0, by0, bw, bh) };
    let (w, h) = (nw * k, nh * k);
    let mut ba = it.get("bounds_align").and_then(Value::as_u64).unwrap_or(0);
    if f("/scale/x", 1.0) < 0.0 || f("/bounds/x", 1.0) < 0.0 { ba = flip_bits(ba, 1, 2); }
    if f("/scale/y", 1.0) < 0.0 || f("/bounds/y", 1.0) < 0.0 { ba = flip_bits(ba, 4, 8); }
    let x = if ba & 1 != 0 { bx0 } else if ba & 2 != 0 { bx0 + bw - w } else { bx0 + (bw - w) / 2.0 };
    let y = if ba & 4 != 0 { by0 } else if ba & 8 != 0 { by0 + bh - h } else { by0 + (bh - h) / 2.0 };
    (x, y, w, h)
}

/// (scenes, which canvas each scene is on ("" = not said), audio channels, left out).
fn load_obs(j: &Value, ids: &mut Ids) -> Result<(Vec<Scene>, Vec<String>, Vec<Channel>, Vec<String>), String> {
    let srcs = j.get("sources").and_then(Value::as_array).cloned().unwrap_or_default();
    let by_name = |n: &str| srcs.iter().find(|s| s.get("name").and_then(Value::as_str) == Some(n));
    let canvas = obs_canvas();
    let (kx, ky) = (1920.0 / canvas.0, 1080.0 / canvas.1);
    let mut skipped: Vec<String> = vec![];
    // Audio: OBS's global devices (Desktop Audio, Mic/Aux) and audio sources.
    let mut channels = vec![];
    for (key, name) in [("DesktopAudioDevice1", "Desktop Audio"), ("DesktopAudioDevice2", "Desktop Audio 2"), ("AuxAudioDevice1", "Mic/Aux"), ("AuxAudioDevice2", "Mic/Aux 2"), ("AuxAudioDevice3", "Mic/Aux 3")] {
        if let Some(d) = j.get(key) { let id = d.get("id").and_then(Value::as_str).unwrap_or(""); if let Some(c) = audio_channel(id, d.get("name").and_then(Value::as_str).unwrap_or(name), d, ids) { channels.push(c); } }
    }
    for s in &srcs {
        let id = s.get("id").and_then(Value::as_str).unwrap_or("");
        if let Some(c) = audio_channel(id, s.get("name").and_then(Value::as_str).unwrap_or("Audio"), s, ids) { channels.push(c); }
    }
    // Scenes in OBS's order, with ids first (so Scene sources can point at them).
    let mut scene_srcs: Vec<&Value> = srcs.iter().filter(|s| s.get("id").and_then(Value::as_str) == Some("scene")).collect();
    if let Some(order) = j.get("scene_order").and_then(Value::as_array) {
        let pos = |n: &str| order.iter().position(|o| o.get("name").and_then(Value::as_str) == Some(n)).unwrap_or(usize::MAX);
        scene_srcs.sort_by_key(|s| pos(s.get("name").and_then(Value::as_str).unwrap_or("")));
    }
    let own_ids: Vec<u32> = scene_srcs.iter().map(|_| ids.next()).collect();
    let mut scene_ids: std::collections::HashMap<String, u32> = std::collections::HashMap::new();
    // Nested scenes are found by their id first: scenes on different canvases can share a name.
    for (s, id) in scene_srcs.iter().zip(&own_ids) {
        scene_ids.entry(s.get("name").and_then(Value::as_str).unwrap_or("").to_string()).or_insert(*id);
        if let Some(u) = s.get("uuid").and_then(Value::as_str) { scene_ids.insert(format!("uuid:{u}"), *id); }
    }
    // Scenes on a portrait canvas (OBS 31+ canvases, Aitum Vertical): their size, for Scene sources showing them.
    let defs = canvas_defs(j);
    let mut scene_sizes: std::collections::HashMap<u32, (f64, f64)> = std::collections::HashMap::new();
    for (s, id) in scene_srcs.iter().zip(&own_ids) {
        let cu = s.get("canvas_uuid").and_then(Value::as_str).unwrap_or("");
        if let Some(sz) = defs.iter().find(|d| !cu.is_empty() && d.0 == cu).and_then(|d| d.1) { if sz.1 > sz.0 { scene_sizes.insert(*id, sz); } }
    }
    fn items(src: &Value) -> Vec<Value> { src.pointer("/settings/items").and_then(Value::as_array).cloned().unwrap_or_default() }
    // Scene items, bottom-first in OBS → top-first here. `t` places a group's items: (x, y, scale x, scale y).
    fn convert_items(list: &[Value], t: (f64, f64, f64, f64), srcs: &[Value], canvas: (f64, f64), scene_ids: &std::collections::HashMap<String, u32>, scene_sizes: &std::collections::HashMap<u32, (f64, f64)>, ids: &mut Ids, skipped: &mut Vec<String>) -> Vec<Source> {
        let mut out = vec![];
        for it in list.iter().rev() {
            let Some(name) = it.get("name").and_then(Value::as_str) else { continue };
            let uuid = it.get("source_uuid").and_then(Value::as_str);
            let Some(src) = srcs.iter().find(|s| uuid.is_some() && s.get("uuid").and_then(Value::as_str) == uuid).or_else(|| srcs.iter().find(|s| s.get("name").and_then(Value::as_str) == Some(name))) else { continue };
            let id = src.get("versioned_id").and_then(Value::as_str).or(src.get("id").and_then(Value::as_str)).unwrap_or("");
            if id.starts_with("wasapi") || id == "dshow_audio_input" { continue; }
            let Some((mut s, native)) = convert_source(id, name, src, canvas, scene_ids, scene_sizes, ids) else { skipped.push(format!("{name} ({id})")); continue };
            let (mut x, mut y, w, h) = item_box(it, native, s.crop);
            // OBS turns an item around its position point; here sources turn around their middle.
            let rot = it.get("rot").and_then(Value::as_f64).unwrap_or(0.0);
            if rot.abs() > 0.01 {
                let (px, py) = (it.pointer("/pos/x").and_then(Value::as_f64).unwrap_or(0.0), it.pointer("/pos/y").and_then(Value::as_f64).unwrap_or(0.0));
                let (sin, cos) = rot.to_radians().sin_cos();
                let (dx, dy) = (x + w / 2.0 - px, y + h / 2.0 - py);
                x = px + dx * cos - dy * sin - w / 2.0;
                y = py + dx * sin + dy * cos - h / 2.0;
            }
            s.flip = [it.pointer("/scale/x").and_then(Value::as_f64).unwrap_or(1.0) < 0.0, it.pointer("/scale/y").and_then(Value::as_f64).unwrap_or(1.0) < 0.0];
            let crop_item = [it.get("crop_left").and_then(Value::as_f64).unwrap_or(0.0), it.get("crop_top").and_then(Value::as_f64).unwrap_or(0.0), it.get("crop_right").and_then(Value::as_f64).unwrap_or(0.0), it.get("crop_bottom").and_then(Value::as_f64).unwrap_or(0.0)];
            for i in 0..4 { s.crop[i] += crop_item[i]; }
            let (kx, ky) = (1920.0 / canvas.0, 1080.0 / canvas.1);
            s.x = ((t.0 + x * t.2) * kx).round(); s.y = ((t.1 + y * t.3) * ky).round();
            s.w = (w * t.2 * kx).max(4.0).round(); s.h = (h * t.3 * ky).max(4.0).round();
            s.rot = it.get("rot").and_then(Value::as_f64).unwrap_or(0.0);
            s.visible = it.get("visible").and_then(Value::as_bool).unwrap_or(true);
            s.locked = it.get("locked").and_then(Value::as_bool).unwrap_or(false);
            if s.kind == Kind::Folder {
                // A group: its items sit relative to the group's own position and scale.
                let (sx, sy) = (it.pointer("/scale/x").and_then(Value::as_f64).unwrap_or(1.0), it.pointer("/scale/y").and_then(Value::as_f64).unwrap_or(1.0));
                let gx = t.0 + it.pointer("/pos/x").and_then(Value::as_f64).unwrap_or(0.0) * t.2;
                let gy = t.1 + it.pointer("/pos/y").and_then(Value::as_f64).unwrap_or(0.0) * t.3;
                s.children = convert_items(&items(src), (gx, gy, t.2 * sx, t.3 * sy), srcs, canvas, scene_ids, scene_sizes, ids, skipped);
            }
            out.push(s);
        }
        out
    }
    let mut scenes = vec![];
    let mut canvas_of = vec![];
    for (sc, own) in scene_srcs.iter().zip(&own_ids) {
        let name = sc.get("name").and_then(Value::as_str).unwrap_or("Scene").to_string();
        let layers = convert_items(&items(sc), (0.0, 0.0, 1.0, 1.0), &srcs, canvas, &scene_ids, &scene_sizes, ids, &mut skipped);
        scenes.push(Scene { id: *own, name, layers, background: "#000000".into() });
        canvas_of.push(sc.get("canvas_uuid").and_then(Value::as_str).unwrap_or("").to_string());
    }
    skipped.sort(); skipped.dedup();
    let _ = (by_name("") , kx, ky);
    Ok((scenes, canvas_of, channels, skipped))
}

fn load_slobs(j: &Value, ids: &mut Ids) -> Result<(Vec<Scene>, Vec<Channel>, Vec<String>), String> {
    let srcs = j.pointer("/sources/items").and_then(Value::as_array).cloned().unwrap_or_default();
    let src_by_id = |id: &str| srcs.iter().find(|s| s.get("id").and_then(Value::as_str) == Some(id));
    let canvas = (1920.0, 1080.0);
    let mut skipped: Vec<String> = vec![];
    let mut channels = vec![];
    for s in &srcs {
        let t = s.get("type").and_then(Value::as_str).unwrap_or("");
        if let Some(c) = audio_channel(t, s.get("name").and_then(Value::as_str).unwrap_or("Audio"), s, ids) { channels.push(c); }
    }
    let scene_list = j.pointer("/scenes/items").and_then(Value::as_array).cloned().unwrap_or_default();
    let own_ids: Vec<u32> = scene_list.iter().map(|_| ids.next()).collect();
    let mut scene_ids: std::collections::HashMap<String, u32> = std::collections::HashMap::new();
    for (s, id) in scene_list.iter().zip(&own_ids) { scene_ids.entry(s.get("name").and_then(Value::as_str).unwrap_or("").to_string()).or_insert(*id); }
    let mut scenes = vec![];
    for (sc, own) in scene_list.into_iter().zip(own_ids) {
        let mut layers = vec![];
        let nodes = sc.pointer("/nodes/items").and_then(Value::as_array).cloned().unwrap_or_default();
        for n in nodes.iter().rev() {
            if n.get("sceneNodeType").and_then(Value::as_str) == Some("folder") { continue; }
            let Some(sid) = n.get("sourceId").and_then(Value::as_str) else { continue };
            let Some(src) = src_by_id(sid) else { continue };
            let t = src.get("type").and_then(Value::as_str).unwrap_or("");
            if t.starts_with("wasapi") { continue; }
            let name = src.get("name").and_then(Value::as_str).unwrap_or("Source");
            let Some((mut s, mut native)) = convert_source(t, name, src, canvas, &scene_ids, &std::collections::HashMap::new(), ids) else { skipped.push(format!("{name} ({t})")); continue };
            if let (Some(w), Some(h)) = (src.get("width").and_then(Value::as_f64).filter(|v| *v > 0.0), src.get("height").and_then(Value::as_f64).filter(|v| *v > 0.0)) { native = (w, h); }
            let crop = |k: &str| n.pointer(&format!("/crop/{k}")).and_then(Value::as_f64).unwrap_or(0.0);
            s.crop = [crop("left"), crop("top"), crop("right"), crop("bottom")];
            let (cw, ch) = ((native.0 - s.crop[0] - s.crop[2]).max(2.0), (native.1 - s.crop[1] - s.crop[3]).max(2.0));
            s.x = n.get("x").and_then(Value::as_f64).unwrap_or(0.0).round();
            s.y = n.get("y").and_then(Value::as_f64).unwrap_or(0.0).round();
            s.w = (cw * n.get("scaleX").and_then(Value::as_f64).unwrap_or(1.0)).abs().max(4.0).round();
            s.h = (ch * n.get("scaleY").and_then(Value::as_f64).unwrap_or(1.0)).abs().max(4.0).round();
            s.rot = n.get("rotation").and_then(Value::as_f64).unwrap_or(0.0);
            // Streamlabs places items like OBS with top-left alignment: a negative scale (flip) puts the picture
            // left of / above its position, and it turns around that position point (here: around its middle).
            let (sx, sy) = (n.get("scaleX").and_then(Value::as_f64).unwrap_or(1.0), n.get("scaleY").and_then(Value::as_f64).unwrap_or(1.0));
            s.flip = [sx < 0.0, sy < 0.0];
            let (px, py) = (s.x, s.y);
            if sx < 0.0 { s.x -= s.w; }
            if sy < 0.0 { s.y -= s.h; }
            if s.rot.abs() > 0.01 {
                let (sin, cos) = s.rot.to_radians().sin_cos();
                let (dx, dy) = (s.x + s.w / 2.0 - px, s.y + s.h / 2.0 - py);
                s.x = (px + dx * cos - dy * sin - s.w / 2.0).round();
                s.y = (py + dx * sin + dy * cos - s.h / 2.0).round();
            }
            s.visible = n.get("visible").and_then(Value::as_bool).unwrap_or(true);
            s.locked = n.get("locked").and_then(Value::as_bool).unwrap_or(false);
            layers.push(s);
        }
        let name = sc.get("name").and_then(Value::as_str).unwrap_or("Scene").to_string();
        scenes.push(Scene { id: own, name, layers, background: "#000000".into() });
    }
    Ok((scenes, channels, skipped))
}
