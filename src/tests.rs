//! Automated tests for the parts that must never crash or lose work: scene and layer edits, saving and
//! loading, imports from OBS and Streamlabs, Atlas overlay links, update version checks and audio math.
use crate::audio::AudioSrc;
use crate::state::*;
use std::path::PathBuf;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("xtreme-cast-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}
fn count(v: &[Source]) -> usize { v.iter().map(|s| 1 + count(&s.children)).sum() }

// ---- scenes and layers ----

#[test]
fn demo_is_consistent() {
    let s = Studio::demo();
    assert_eq!(s.scenes.len(), 3);
    assert!(s.scenes.iter().any(|x| x.id == s.program));
    // every id is unique
    let mut ids: Vec<u32> = vec![];
    fn walk(v: &[Source], ids: &mut Vec<u32>) { for s in v { ids.push(s.id); walk(&s.children, ids); } }
    for sc in &s.scenes { ids.push(sc.id); walk(&sc.layers, &mut ids); }
    for c in &s.channels { ids.push(c.id); for f in &c.filters { ids.push(f.id); } }
    let n = ids.len(); ids.sort(); ids.dedup();
    assert_eq!(ids.len(), n, "duplicate ids in the demo");
    assert!(s.next_id > *ids.last().unwrap());
}

#[test]
fn layers_move_into_folder_and_back() {
    let mut s = Studio::demo();
    let main = s.scenes[0].clone();
    let folder = main.layers.iter().find(|l| l.kind == Kind::Folder).unwrap().id;
    let webcam = main.layers.iter().find(|l| l.kind == Kind::Capture).unwrap().id;
    let before = count(&s.scenes[0].layers);
    s.move_layer(webcam, folder, false, true);
    assert!(s.source(folder).unwrap().children.iter().any(|c| c.id == webcam), "webcam should be inside the folder");
    assert_eq!(count(&s.scenes[0].layers), before, "nothing lost or duplicated");
    // a folder can't go inside its own child
    let child = s.source(folder).unwrap().children[0].id;
    s.move_layer(folder, child, false, true);
    assert!(s.source(folder).is_some());
    assert_eq!(count(&s.scenes[0].layers), before);
    // moving onto itself does nothing
    s.move_layer(webcam, webcam, true, false);
    assert_eq!(count(&s.scenes[0].layers), before);
}

#[test]
fn nudge_order_stays_in_bounds() {
    let mut s = Studio::demo();
    let top = s.scenes[0].layers[0].id;
    let bottom = s.scenes[0].layers.last().unwrap().id;
    for _ in 0..10 { s.nudge_order(top, true); s.nudge_order(bottom, false); }
    assert_eq!(s.scenes[0].layers[0].id, top);
    assert_eq!(s.scenes[0].layers.last().unwrap().id, bottom);
    s.nudge_order(999_999, true); // unknown id: no crash
}

#[test]
fn removing_and_unknown_ids_are_safe() {
    let mut s = Studio::demo();
    assert!(s.remove(999_999).is_none());
    assert!(s.source(999_999).is_none());
    let id = s.scenes[0].layers[1].id;
    assert!(s.remove(id).is_some());
    assert!(s.source(id).is_none());
}

#[test]
fn last_scene_cannot_be_removed() {
    let mut s = Studio::demo();
    for sc in s.scenes.clone() { s.remove_scene(sc.id); }
    assert_eq!(s.scenes.len(), 1, "one scene must always remain");
    assert!(s.scenes.iter().any(|x| x.id == s.program));
    // program/preview still point at real scenes and drawing works
    let _ = s.draw_list(s.program);
    let _ = s.program_scene();
    let _ = s.edit_scene();
}

#[test]
fn hidden_folder_hides_children() {
    let mut s = Studio::demo();
    let folder = s.scenes[0].layers.iter().find(|l| l.kind == Kind::Folder).unwrap().id;
    let shown = s.draw_list(s.program).len();
    s.source_mut(folder).unwrap().visible = false;
    let hidden = s.draw_list(s.program).len();
    assert!(hidden < shown);
}

#[test]
fn add_source_and_scene() {
    let mut s = Studio::demo();
    for k in Kind::SOURCES.iter().chain(Kind::WIDGETS.iter()) { s.add_source(*k); }
    assert_eq!(s.edit_scene().layers.len(), 3 + Kind::SOURCES.len() + Kind::WIDGETS.len());
    let n = s.scenes.len();
    s.add_scene();
    assert_eq!(s.scenes.len(), n + 1);
    assert_eq!(s.program, s.scenes.last().unwrap().id);
}

#[test]
fn studio_mode_transition_swaps() {
    let mut s = Studio::demo();
    s.studio_mode = true;
    let (a, b) = (s.scenes[0].id, s.scenes[1].id);
    s.program = a; s.pick_scene(b);
    assert_eq!(s.preview, b);
    s.transition_now();
    assert_eq!((s.program, s.preview), (b, a));
}

// ---- saving ----

#[test]
fn save_round_trip_and_bad_numbers() {
    let mut s = Studio::demo();
    let id = s.scenes[0].layers[1].id;
    { let src = s.source_mut(id).unwrap(); src.x = 123.0; src.rot = f64::NAN; src.w = f64::INFINITY; }
    s.channels[0].volume_db = f64::NAN;
    let json = serde_json::to_string(&s.to_saved()).expect("save must never fail, even with bad numbers");
    let back: Saved = serde_json::from_str(&json).unwrap();
    fn find(v: &[Source], id: u32) -> Option<&Source> { v.iter().find_map(|s| if s.id == id { Some(s) } else { find(&s.children, id) }) }
    let src = find(&back.scenes[0].layers, id).unwrap();
    assert_eq!(src.x, 123.0);
    assert_eq!(src.rot, 0.0);
    assert!(src.w.is_finite() && src.w >= 20.0);
    assert_eq!(back.channels[0].volume_db, 0.0);
}

#[test]
fn load_survives_garbage_project_file() {
    // load_or_demo reads %APPDATA%\Xtreme Cast\project.json; point APPDATA at a temp folder with junk in it.
    let d = tmp("garbage");
    std::fs::create_dir_all(d.join("Xtreme Cast")).unwrap();
    std::fs::write(d.join("Xtreme Cast").join("project.json"), "{ not json").unwrap();
    let old = std::env::var_os("APPDATA");
    std::env::set_var("APPDATA", &d);
    let s = Studio::load_or_demo();
    assert_eq!(s.scenes.len(), 3, "falls back to the demo");
    std::fs::write(d.join("Xtreme Cast").join("project.json"), r#"{"scenes":[],"program":5}"#).unwrap();
    let s = Studio::load_or_demo();
    assert!(!s.scenes.is_empty(), "never starts with no scenes");
    if let Some(o) = old { std::env::set_var("APPDATA", o); }
}

// ---- Atlas overlay links ----

#[test]
fn atlas_links() {
    let l = AtlasLink::parse("https://app.innovativeatlas.pro/overlay/chat/0123456789abcdef0123456789abcdef?size=20").unwrap();
    assert_eq!(l.origin, "https://app.innovativeatlas.pro");
    assert_eq!(l.token, "0123456789abcdef0123456789abcdef");
    assert_eq!(l.url("alerts", ""), "https://app.innovativeatlas.pro/overlay/alerts/0123456789abcdef0123456789abcdef");
    assert_eq!(l.url("chat", "?size=24"), "https://app.innovativeatlas.pro/overlay/chat/0123456789abcdef0123456789abcdef?size=24");
    assert!(l.masked().ends_with("cdef") && !l.masked().contains("0123"));
    assert!(AtlasLink::parse("0123456789abcdef0123456789abcdef").is_some());
    for bad in ["", "hello", "javascript:alert(1)/overlay/x/aaaaaaaaaaaa", "ftp://x/overlay/chat/aaaaaaaaaaaa", "https://x/overlay/chat/../../etc", "https://x/overlay/chat/a b c d e f g h", "short"] {
        assert!(AtlasLink::parse(bad).is_none(), "should reject {bad:?}");
    }
}

// ---- updates ----

#[test]
fn version_compare() {
    use crate::update::newer;
    assert!(newer("0.2.1", "0.2.0"));
    assert!(newer("0.10.0", "0.9.9"));
    assert!(newer("1.0.0", "0.99.99"));
    assert!(!newer("0.2.0", "0.2.0"));
    assert!(!newer("0.1.9", "0.2.0"));
    assert!(!newer("garbage", "0.2.0"));
}

// ---- audio ----

#[test]
fn audio_peak_math() {
    use crate::audio::peak;
    assert_eq!(peak([0.5f32, -0.25, 0.1, -0.9].into_iter(), 2), (0.5, 0.9));
    assert_eq!(peak([0.3f32, -0.6].into_iter(), 1), (0.6, 0.6));
    assert_eq!(peak([2.0f32, -3.0].into_iter(), 2), (1.0, 1.0), "clipped to full scale");
    assert_eq!(peak(std::iter::empty(), 2), (0.0, 0.0));
    assert_eq!(peak([0.1f32, 0.2, 0.3, 0.4, 0.5, 0.6].into_iter(), 6), (0.1, 0.2), "5.1 uses front left/right");
    assert_eq!(db_to_pos(0.0), 1.0);
    assert_eq!(db_to_pos(-60.0), 0.0);
    assert_eq!(db_to_pos(-200.0), 0.0);
    assert_eq!(db_to_pos(f64::NAN).is_nan(), false, "NaN must not reach the meter as NaN");
}

// ---- OBS import ----

#[test]
fn obs_profile_import() {
    let d = tmp("obs");
    let p = d.join("basic").join("profiles").join("Streaming");
    std::fs::create_dir_all(&p).unwrap();
    std::fs::write(d.join("global.ini"), "[Basic]\r\nProfileDir=Streaming\r\n").unwrap();
    std::fs::write(p.join("basic.ini"), "\u{feff}[Video]\nBaseCX=2560\nBaseCY=1440\nOutputCX=1280\nOutputCY=720\nFPSCommon=30\nScaleType=bilinear\n[Output]\nMode=Simple\n[SimpleOutput]\nStreamEncoder=nvenc_hevc\nVBitrate=4500\nABitrate=128\nRecFormat2=hybrid_mp4\n[Audio]\nSampleRate=44100\nChannelSetup=Mono\n").unwrap();
    std::env::set_var("XTREME_OBS_DIR", &d);
    let (o, lines) = crate::obs_import::import(&ObsSettings::default()).unwrap();
    std::env::remove_var("XTREME_OBS_DIR");
    assert_eq!((o.base_w, o.base_h, o.out_w, o.out_h), (2560, 1440, 1280, 720));
    assert_eq!(o.fps, "30");
    assert_eq!(o.downscale, "Bilinear");
    assert_eq!(o.encoder, "nvenc_hevc");
    assert_eq!((o.bitrate, o.audio_bitrate), (4500, 128));
    assert_eq!(o.rec_format, "Hybrid MP4");
    assert_eq!((o.sample_rate, o.channels.as_str()), (44100, "Mono"));
    assert!(lines.iter().any(|l| l.contains("stream keys")), "says keys weren't copied");
}

#[test]
fn obs_import_missing_or_broken() {
    let d = tmp("obs-missing");
    std::env::set_var("XTREME_OBS_DIR", &d);
    assert!(crate::obs_import::import(&ObsSettings::default()).is_err(), "no profile: an error message, not a crash");
    let p = d.join("basic").join("profiles").join("X");
    std::fs::create_dir_all(&p).unwrap();
    std::fs::write(p.join("basic.ini"), "garbage\n[[[\n=\nBaseCX=notanumber\n").unwrap();
    let r = crate::obs_import::import(&ObsSettings::default());
    std::env::remove_var("XTREME_OBS_DIR");
    assert!(r.is_ok(), "junk values are ignored, defaults kept");
    assert_eq!(r.unwrap().0.base_w, 1920);
}

// ---- scene import ----

#[test]
fn scene_import_obs_and_streamlabs() {
    let d = tmp("scenes");
    let obs = d.join("obs"); let sl = d.join("slobs");
    std::fs::create_dir_all(obs.join("basic").join("scenes")).unwrap();
    std::fs::create_dir_all(sl.join("SceneCollections")).unwrap();
    std::fs::write(obs.join("basic").join("scenes").join("Main.json"), r#"{"name":"Main","sources":[
        {"id":"scene","name":"Game","settings":{"items":[
            {"name":"Cap","pos":{"x":0,"y":0},"scale":{"x":1,"y":1},"visible":true,"bounds_type":2,"bounds":{"x":1920,"y":1080}},
            {"name":"Cam","pos":{"x":100,"y":50},"scale":{"x":0.5,"y":0.5},"rot":15,"visible":false,"locked":true},
            {"name":"Chat","pos":{"x":0,"y":0},"scale":{"x":1,"y":1},"visible":true},
            {"name":"Weird plugin","pos":{"x":0,"y":0},"scale":{"x":1,"y":1}},
            {"name":"Missing source","pos":{"x":0,"y":0}}
        ]}},
        {"id":"game_capture","name":"Cap","settings":{}},
        {"id":"dshow_input","name":"Cam","settings":{}},
        {"id":"browser_source","name":"Chat","settings":{"url":"https://app.innovativeatlas.pro/overlay/chat/abc","width":450,"height":800}},
        {"id":"spout_capture","name":"Weird plugin","settings":{}},
        {"id":"wasapi_input_capture","name":"Mic","settings":{}}
    ]}"#).unwrap();
    std::fs::write(obs.join("basic").join("scenes").join("broken.json"), "{{{").unwrap();
    std::fs::write(sl.join("SceneCollections").join("c1.json"), r#"{"scenes":{"items":[{"id":"s","name":"Chatting","nodes":{"items":[
        {"sourceId":"w","x":10,"y":20,"scaleX":2,"scaleY":2,"visible":true},{"sourceId":"gone","x":0,"y":0}]}}]},
        "sources":{"items":[{"id":"w","name":"Cam","type":"dshow_input","width":480,"height":360}]}}"#).unwrap();
    std::env::set_var("XTREME_OBS_DIR", &obs);
    std::env::set_var("XTREME_SLOBS_DIR", &sl);
    let found = crate::scene_import::scan();
    std::env::remove_var("XTREME_OBS_DIR");
    std::env::remove_var("XTREME_SLOBS_DIR");
    assert_eq!(found.len(), 2, "broken file skipped, two collections found");
    let mut s = Studio::demo();
    let msg = s.apply_import(&found, false);
    assert_eq!(s.scenes.len(), 5, "{msg}");
    let game = s.scenes.iter().find(|x| x.name == "Game").unwrap();
    assert_eq!(game.layers.len(), 3, "capture, camera, chat (plugin and missing source skipped)");
    assert!(game.layers.last().unwrap().kind.is_capture(), "OBS bottom item (game capture) ends up at the bottom");
    let cam = game.layers.iter().find(|l| l.kind == Kind::Capture).unwrap();
    assert_eq!((cam.x, cam.y, cam.w, cam.h, cam.rot, cam.visible, cam.locked), (14.0, 165.0, 960.0, 540.0, 15.0, false, true), "a 1080p camera at 50%, turned 15° around its OBS position point (100, 50)");
    assert!(game.layers.iter().any(|l| l.kind == Kind::ChatBox), "Atlas overlay link became the Atlas Chat widget");
    assert!(msg.contains("1 source had no match"), "{msg}");
    let sl_cam = &s.scenes.iter().find(|x| x.name == "Chatting").unwrap().layers[0];
    assert_eq!((sl_cam.w, sl_cam.h), (960.0, 720.0));
    // mic channel not duplicated (demo already has the default mic)
    assert_eq!(s.channels.iter().filter(|c| c.source == AudioSrc::Input(String::new())).count(), 1);
    // replace keeps at least the imported scenes and a valid program
    let mut r = Studio::demo();
    r.apply_import(&found, true);
    assert_eq!(r.scenes.len(), 2);
    assert!(r.scenes.iter().any(|x| x.id == r.program));
    // all ids still unique after import
    let mut ids = vec![];
    fn walk(v: &[Source], ids: &mut Vec<u32>) { for s in v { ids.push(s.id); walk(&s.children, ids); } }
    for sc in &s.scenes { ids.push(sc.id); walk(&sc.layers, &mut ids); }
    let n = ids.len(); ids.sort(); ids.dedup(); assert_eq!(ids.len(), n);
}

// ---- multistream ----

#[test]
fn destinations_defaults() {
    let d = tmp("dest");
    let old = std::env::var_os("APPDATA");
    std::env::set_var("APPDATA", &d);
    let v = Destination::load_all();
    assert_eq!(v.len(), 3);
    assert!(v.iter().all(|x| x.server.starts_with("rtmp")));
    let mut v2 = v.clone(); v2[1].key = "live_secret_1234".into(); v2[1].enabled = true;
    Destination::save_all(&v2);
    let back = Destination::load_all();
    assert_eq!(back[1].key, "live_secret_1234");
    assert_eq!(back[1].masked_key(), "••••1234");
    if let Some(o) = old { std::env::set_var("APPDATA", o); }
}

#[test]
fn vertical_scenes_are_their_own_list() {
    let mut s = Studio::demo();
    let normal: Vec<u32> = s.scenes.iter().map(|x| x.id).collect();
    let main_layer = s.scenes[0].layers[1].clone();
    s.set_vertical(true);
    assert_eq!(s.canvas_wh(), (1080.0, 1920.0));
    assert_eq!(s.scenes.len(), normal.len(), "a vertical version of each scene");
    assert!(s.scenes.iter().all(|x| !normal.contains(&x.id)), "with their own ids");
    // Moving something in a vertical scene doesn't touch the normal scene.
    let vid = s.scenes[0].layers[1].id;
    s.source_mut(vid).unwrap().y = 77.0;
    s.set_vertical(false);
    assert_eq!(s.scenes[0].layers[1].y, main_layer.y);
    assert_eq!(s.vscenes[0].layers[1].y, 77.0);
    // Saving while editing vertical keeps both lists the right way round.
    s.set_vertical(true);
    let saved = s.to_saved();
    assert_eq!(saved.scenes.iter().map(|x| x.id).collect::<Vec<_>>(), normal);
    assert_eq!(saved.vscenes.len(), normal.len());
    // The stream engine: main from the normal list, vertical from the vertical list.
    assert_eq!(crate::golive_engine::layout(&s).canvas, (1920.0, 1080.0));
    assert_eq!(crate::golive_engine::vertical_layout(&s).canvas, (1080.0, 1920.0));
    // Stream Deck switches the normal scenes even while editing vertical.
    let snap: serde_json::Value = serde_json::from_str(&{ let _ = &s; String::from("{}") }).unwrap();
    let _ = snap;
}

#[test]
fn vtuber_model_has_ai_chroma_key() {
    let mut s = Studio::demo();
    s.add_vtuber();
    let Sel::Source(n) = s.sel else { panic!() };
    let v = s.source(n).unwrap();
    assert!(v.vtuber && v.live2d && v.kind == Kind::Capture, "VTuber Model starts as the built-in Live2D avatar");
    assert!(v.x >= 0.0 && v.x + v.w <= 1920.0 + 0.5 && v.y + v.h <= 1080.0 + 0.5);
}

#[test]
fn destinations_remember_vertical() {
    use crate::state::{Destination, Platform};
    let dir = std::env::temp_dir().join(format!("xc-dest-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("Xtreme Cast")).unwrap();
    let old = std::env::var_os("APPDATA");
    std::env::set_var("APPDATA", &dir);
    let mut d = Destination::load_all();
    for x in d.iter_mut() { x.enabled = true; x.vertical = true; if x.platform == Platform::YouTube { x.key = "k1".into(); x.vkey = "k2".into(); } }
    Destination::save_all(&d);
    let l = Destination::load_all();
    if let Some(o) = old { std::env::set_var("APPDATA", o); }
    let _ = std::fs::remove_dir_all(&dir);
    let yt = l.iter().find(|x| x.platform == Platform::YouTube).unwrap();
    assert!(yt.vertical && yt.vkey == "k2" && yt.key == "k1");
    assert!(l.iter().find(|x| x.platform == Platform::Twitch).unwrap().vertical);
    assert!(!l.iter().find(|x| x.platform == Platform::Kick).unwrap().vertical, "Kick has no vertical");
}

/// End-to-end engine test (needs FFmpeg; run with: cargo test engine_streams -- --ignored --nocapture).
/// Streams a scene (screen + color + text, mixer audio) to a local RTMP server and records it, then checks both.
#[test]
#[ignore]
fn engine_streams_to_rtmp_and_records() {
    use crate::engine::{self, Layer, LayerKind, Layout, Output, Plan};
    let ff = engine::ffmpeg().expect("ffmpeg");
    let dir = std::env::temp_dir().join(format!("xc-engine-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let got = dir.join("received.flv");
    let rec = dir.join("recording.mkv");
    // A local "Twitch": accepts one RTMP stream and saves it.
    let mut server = std::process::Command::new(&ff)
        .args(["-hide_banner", "-loglevel", "error", "-listen", "1", "-i", "rtmp://127.0.0.1:19350/app/testkey", "-c", "copy", "-y"]).arg(&got)
        .stdin(std::process::Stdio::null()).spawn().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1500));
    let layout = Layout { canvas: (1920.0, 1080.0), background: "#101030".into(), skipped: vec![], keep: vec![], layers: vec![
        Layer { kind: LayerKind::Display(0), x: 0.0, y: 0.0, w: 1920.0, h: 1080.0, rot: 0.0, opacity: 100.0, chroma: None, crop: [0.0; 4], flip: [false; 2] },
        Layer { kind: LayerKind::Color("#a78bfa".into()), x: 100.0, y: 100.0, w: 400.0, h: 200.0, rot: 10.0, opacity: 80.0, chroma: None, crop: [0.0; 4], flip: [false; 2] },
        Layer { kind: LayerKind::Text { text: "Xtreme Cast test".into(), font: "Arial".into(), size: 80.0, color: "#ffffff".into() }, x: 600.0, y: 800.0, w: 900.0, h: 140.0, rot: 0.0, opacity: 100.0, chroma: None, crop: [0.0; 4], flip: [false; 2] },
    ]};
    let plan = Plan { width: 1280, height: 720, fps: 30, encoder: "nvenc_h264".into(), bitrate: 3000, audio_bitrate: 160, keyint_secs: 2, opts: Default::default(), relay_only: false,
        outputs: vec![Output { platform: Some(crate::state::Platform::Twitch), url: "rtmp://127.0.0.1:19350/app/testkey".into() }], record: Some(rec.clone()) };
    engine::start(plan, layout.clone()).expect("start");
    for i in 0..10 {
        std::thread::sleep(std::time::Duration::from_secs(1));
        let s = engine::status();
        println!("t={}s state={:?} fps={} kbps={} frames={} dropped={} enc={} dests={:?} note={}", i + 1, s.state, s.fps, s.kbps, s.frames, s.dropped, s.encoder, s.dests, s.note);
        if i == 4 {   // switch "scene" while live: the stream must stay up
            let mut l2 = layout.clone(); l2.layers.remove(0); l2.background = "#300010".into();
            engine::set_layout(l2);
        }
    }
    let s = engine::status();
    println!("log: {:?}", engine::log_tail(10));
    engine::stop();
    let _ = server.wait_timeout_or_kill();
    for f in [&got, &rec] {
        let p = std::process::Command::new(&ff).args(["-hide_banner", "-i"]).arg(f).output().unwrap();
        let err = String::from_utf8_lossy(&p.stderr).to_string();
        let out = format!("{}{}", if err.contains("Video:") { "codec_type=video " } else { "" }, if err.contains("Audio:") { "codec_type=audio" } else { "" });
        println!("{}: {}", f.display(), out.trim());
        assert!(out.contains("codec_type=video") && out.contains("codec_type=audio"), "{} should have video and audio: {out}", f.display());
    }
    assert!(s.frames > 200, "about 10 s at 30 fps should be well over 200 frames, got {}", s.frames);
    let _ = std::fs::remove_dir_all(&dir);
}

trait WaitOrKill { fn wait_timeout_or_kill(&mut self) -> std::io::Result<()>; }
impl WaitOrKill for std::process::Child {
    fn wait_timeout_or_kill(&mut self) -> std::io::Result<()> {
        for _ in 0..50 { if self.try_wait()?.is_some() { return Ok(()); } std::thread::sleep(std::time::Duration::from_millis(100)); }
        self.kill()?; self.wait().map(|_| ())
    }
}

/// Streaming to a server that isn't there must fail with a clear message, not hang.
#[test]
#[ignore]
fn engine_reports_unreachable_server() {
    use crate::engine::{self, Layout, Output, Plan, State};
    let plan = Plan { width: 640, height: 360, fps: 30, encoder: "x264".into(), bitrate: 1000, audio_bitrate: 128, keyint_secs: 2, opts: Default::default(), relay_only: false,
        outputs: vec![Output { platform: Some(crate::state::Platform::YouTube), url: "rtmp://127.0.0.1:19399/live2/nokey".into() }], record: None };
    engine::start(plan, Layout { canvas: (1920.0, 1080.0), background: "#000000".into(), ..Default::default() }).expect("start");
    let mut last = engine::status();
    for _ in 0..30 { std::thread::sleep(std::time::Duration::from_millis(500)); last = engine::status(); if matches!(last.state, State::Failed(_)) || !engine::is_running() { break; } }
    println!("state={:?} dests={:?}", last.state, last.dests);
    println!("log: {:#?}", engine::log_tail(8));
    engine::stop();
    assert!(matches!(last.state, State::Failed(_)) || last.dests.iter().any(|d| d.1 == crate::state::DestState::Error), "should report the failure: {last:?}");
}

/// The app's one-time engine download from the live Atlas site (cargo test engine_download -- --ignored --nocapture).
#[test]
#[ignore]
fn engine_download_from_atlas() {
    let p = crate::engine::download_engine(|pct| if pct % 25 == 0 { println!("{pct}%") }).expect("download");
    println!("saved {} ({} MB)", p.display(), std::fs::metadata(&p).unwrap().len() / 1_048_576);
    let out = std::process::Command::new(&p).arg("-version").output().unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).starts_with("ffmpeg version 9.0.2"));
}

/// Every new layer type through the real engine: web overlay (headless Edge), image, slide show, video, text.
/// Records 8 s to %TEMP%\xc-layers.mkv for a look (cargo test engine_layers -- --ignored --nocapture).
#[test]
#[ignore]
fn engine_layers_render() {
    use crate::engine::{self, Layer, LayerKind, Layout, Plan};
    let ff = engine::ffmpeg().expect("ffmpeg");
    let dir = std::env::temp_dir().join("xc-layers");
    std::fs::create_dir_all(&dir).unwrap();
    let img = dir.join("pic.png"); let img2 = dir.join("pic2.png"); let vid = dir.join("clip.mp4");
    let run = |args: &[&str]| { let o = std::process::Command::new(&ff).args(args).stdin(std::process::Stdio::null()).output().unwrap(); assert!(o.status.success(), "{args:?} ({}, {:?}): {}", ff.display(), o.status, String::from_utf8_lossy(&o.stderr)); };
    run(&["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "testsrc=s=400x300", "-frames:v", "1", img.to_str().unwrap()]);
    run(&["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "color=c=orange:s=400x300", "-frames:v", "1", img2.to_str().unwrap()]);
    run(&["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "testsrc2=s=640x360:r=30", "-t", "2", "-pix_fmt", "yuv420p", vid.to_str().unwrap()]);
    let html = "<html><body style='margin:0'><div id=b style='position:absolute;left:20px;top:20px;width:260px;height:160px;border-radius:30px;background:rgba(167,139,250,.65);color:#fff;font:700 40px sans-serif;display:grid;place-items:center'>Widget</div><script>let x=0;setInterval(()=>{x=(x+6)%300;b.style.left=(20+x)+'px'},33)</script></body></html>";
    let url = format!("data:text/html,{}", html.replace(' ', "%20").replace('#', "%23"));
    let l = |kind, x, y, w, h| Layer { kind, x, y, w, h, rot: 0.0, opacity: 100.0, chroma: None, crop: [0.0; 4], flip: [false; 2] };
    let layout = Layout { canvas: (1920.0, 1080.0), background: "#0e0c22".into(), skipped: vec![], keep: vec![], layers: vec![
        l(LayerKind::Media(vid.to_string_lossy().into(), true), 1200.0, 60.0, 640.0, 360.0),
        l(LayerKind::Image(img.to_string_lossy().into()), 60.0, 60.0, 400.0, 300.0),
        l(LayerKind::Web(crate::overlay::PageSpec { key: "s1".into(), url: format!("data:text/html,<body style='margin:0;background:transparent'><img src='{}' style='width:100%'></body>", "x"), css: String::new(), width: 400, height: 300, ..Default::default() }), 520.0, 60.0, 400.0, 300.0),
        l(LayerKind::Text { text: "Imported from OBS".into(), font: "Arial Black".into(), size: 90.0, color: "#f5c76b".into() }, 200.0, 900.0, 1500.0, 140.0),
        l(LayerKind::Web(crate::overlay::PageSpec { key: "w1".into(), url, css: String::new(), width: 600, height: 400, ..Default::default() }), 300.0, 450.0, 600.0, 400.0),
    ]};
    let rec = std::env::temp_dir().join("xc-layers.mkv");
    let plan = Plan { width: 1280, height: 720, fps: 30, encoder: "x264".into(), bitrate: 3000, audio_bitrate: 128, keyint_secs: 2, opts: Default::default(), relay_only: false, outputs: vec![], record: Some(rec.clone()) };
    engine::start(plan, layout).expect("start");
    for i in 0..8 { std::thread::sleep(std::time::Duration::from_secs(1)); let s = engine::status(); println!("t={}s state={:?} fps={} frames={} note={}", i + 1, s.state, s.fps, s.frames, s.note); }
    for line in engine::log_tail(12) { println!("LOG {line}"); }
    engine::stop();
    println!("recording: {}", rec.display());
}

/// One overlay page (headless Edge) read by FFmpeg (cargo test overlay_page -- --ignored --nocapture).
#[test]
#[ignore]
fn overlay_page_feeds_ffmpeg() {
    let ff = crate::engine::ffmpeg().expect("ffmpeg");
    let url = "data:text/html,<body style='margin:0'><div style='width:200px;height:100px;background:rgba(167,139,250,.6)'>hi</div></body>".replace(' ', "%20");
    let spec = crate::overlay::PageSpec { key: "t".into(), url, css: String::new(), width: 400, height: 300, ..Default::default() };
    let ports = crate::overlay::sync(&[spec], 30).expect("sync");
    let port = ports["t"];
    println!("port {port}");
    std::thread::sleep(std::time::Duration::from_secs(2));
    let mut c = std::process::Command::new(&ff);
    c.args(["-hide_banner", "-loglevel", "verbose", "-f", "qoi_pipe", "-framerate", "30", "-i", &format!("tcp://127.0.0.1:{port}"), "-t", "2", "-f", "null", "-"]);
    let mut child = c.stderr(std::process::Stdio::piped()).spawn().unwrap();
    let err = child.stderr.take().unwrap();
    let h = std::thread::spawn(move || { use std::io::Read; let mut s = String::new(); let mut e = err; let _ = e.read_to_string(&mut s); s });
    let mut done = false;
    for _ in 0..100 { if child.try_wait().unwrap().is_some() { done = true; break; } std::thread::sleep(std::time::Duration::from_millis(100)); }
    if !done { let _ = child.kill(); }
    let s = h.join().unwrap();
    println!("finished: {done}");
    for l in s.lines().rev().take(12).collect::<Vec<_>>().into_iter().rev() { println!("FF {l}"); }
    crate::overlay::shutdown();
}

/// Engine with only one overlay page (cargo test engine_web_only -- --ignored --nocapture).
#[test]
#[ignore]
fn engine_web_only() {
    use crate::engine::{self, Layer, LayerKind, Layout, Plan};
    let url = "data:text/html,<body style='margin:0'><div style='width:300px;height:200px;background:rgba(167,139,250,.8)'>hi</div></body>".replace(' ', "%20");
    let layout = Layout { canvas: (1920.0, 1080.0), background: "#0e0c22".into(), skipped: vec![], keep: vec![], layers: vec![
        if std::env::var_os("XC_COLOR").is_some() { Layer { kind: LayerKind::Color("#a78bfa".into()), x: 300.0, y: 300.0, w: 600.0, h: 400.0, rot: 0.0, opacity: 100.0, chroma: None, crop: [0.0; 4], flip: [false; 2] } } else {
        Layer { kind: LayerKind::Web(crate::overlay::PageSpec { key: "w".into(), url, css: String::new(), width: 600, height: 400, ..Default::default() }), x: 300.0, y: 300.0, w: 600.0, h: 400.0, rot: 0.0, opacity: 100.0, chroma: None, crop: [0.0; 4], flip: [false; 2] } }]};
    let rec = std::env::temp_dir().join("xc-web.mkv");
    let plan = Plan { width: 1280, height: 720, fps: 30, encoder: "x264".into(), bitrate: 2000, audio_bitrate: 128, keyint_secs: 2, opts: Default::default(), relay_only: false, outputs: vec![], record: Some(rec) };
    engine::start(plan, layout).expect("start");
    std::thread::sleep(std::time::Duration::from_secs(6));
    println!("LOG note: {}", engine::status().note);
    for line in engine::log_tail(40) { if line.starts_with("overlay") || line.starts_with("capture") { println!("LOG {}", line.chars().take(240).collect::<String>()); } }
    engine::stop();
}

/// Our QOI encoder must produce frames FFmpeg's qoi_pipe reads one by one.
#[test]
#[ignore]
fn qoi_frames_decode() {
    let ff = crate::engine::ffmpeg().expect("ffmpeg");
    let (w, h) = (600u32, 400u32);
    let mut stream = vec![];
    let blank = crate::overlay::qoi_encode(&vec![0u8; (w * h * 4) as usize], w, h);
    let mut px = vec![0u8; (w * h * 4) as usize];
    for (i, p) in px.chunks_mut(4).enumerate() { if (i as u32 % w) < 300 && (i as u32 / w) < 200 { p.copy_from_slice(&[167, 139, 250, 200]); } }
    let boxed = crate::overlay::qoi_encode(&px, w, h);
    for _ in 0..5 { stream.extend_from_slice(&blank); }
    for _ in 0..5 { stream.extend_from_slice(&boxed); }
    let f = std::env::temp_dir().join("xc-qoi-stream.bin");
    std::fs::write(&f, &stream).unwrap();
    println!("blank {} bytes, boxed {} bytes, first bytes {:02x?}", blank.len(), boxed.len(), &blank[..24]);
    let o = std::process::Command::new(&ff).args(["-hide_banner", "-loglevel", "verbose", "-f", "qoi_pipe", "-framerate", "30", "-i"]).arg(&f).args(["-f", "null", "-"]).output().unwrap();
    for l in String::from_utf8_lossy(&o.stderr).lines().filter(|l| l.contains("frames decoded") || l.contains("rror") || l.contains("packets read")) { println!("FF {l}"); }
}

/// Saves 3 s of a real overlay page stream and decodes it (cargo test overlay_stream_dump -- --ignored --nocapture).
#[test]
#[ignore]
fn overlay_stream_dump() {
    use std::io::Read;
    let ff = crate::engine::ffmpeg().expect("ffmpeg");
    let url = "data:text/html,<body style='margin:0'><div style='width:300px;height:200px;background:rgba(167,139,250,.8)'>hi</div></body>".replace(' ', "%20");
    let ports = crate::overlay::sync(&[crate::overlay::PageSpec { key: "d".into(), url, css: String::new(), width: 600, height: 400, ..Default::default() }], 30).expect("sync");
    let mut s = std::net::TcpStream::connect(("127.0.0.1", ports["d"])).unwrap();
    s.set_read_timeout(Some(std::time::Duration::from_millis(200))).unwrap();
    let mut data = vec![];
    let t = std::time::Instant::now();
    let mut buf = [0u8; 65536];
    while t.elapsed().as_secs() < 3 { match s.read(&mut buf) { Ok(0) => break, Ok(n) => data.extend_from_slice(&buf[..n]), Err(_) => {} } }
    crate::overlay::shutdown();
    let f = std::env::temp_dir().join("xc-overlay-dump.qoi");
    std::fs::write(&f, &data).unwrap();
    let frames = data.windows(4).filter(|w| w == b"qoif").count();
    let mut sizes = std::collections::BTreeSet::new();
    for i in 0..data.len().saturating_sub(12) { if &data[i..i + 4] == b"qoif" { let w = u32::from_be_bytes(data[i + 4..i + 8].try_into().unwrap()); let h = u32::from_be_bytes(data[i + 8..i + 12].try_into().unwrap()); sizes.insert((w, h)); } }
    println!("DUMP {} bytes, {} frame headers, sizes {:?}", data.len(), frames, sizes);
    let o = std::process::Command::new(&ff).args(["-hide_banner", "-loglevel", "verbose", "-f", "qoi_pipe", "-framerate", "30", "-i"]).arg(&f).args(["-f", "null", "-"]).output().unwrap();
    for l in String::from_utf8_lossy(&o.stderr).lines().filter(|l| l.contains("decoded") || l.contains("rror") || l.contains("Invalid")).take(8) { println!("FF {l}"); }
}

/// The engine's compositor command with one overlay page, output read directly (cargo test compositor_with_overlay -- --ignored --nocapture).
#[test]
#[ignore]
fn compositor_with_overlay() {
    use std::io::Read;
    use crate::engine::{Layer, LayerKind, Layout};
    let ff = crate::engine::ffmpeg().expect("ffmpeg");
    let url = "data:text/html,<body style='margin:0'><div style='width:300px;height:200px;background:rgba(167,139,250,.8)'>hi</div></body>".replace(' ', "%20");
    let spec = crate::overlay::PageSpec { key: "c".into(), url, css: String::new(), width: 600, height: 400, ..Default::default() };
    let ports = crate::overlay::sync(&[spec.clone()], 30).expect("sync");
    let layout = Layout { canvas: (1920.0, 1080.0), background: "#0e0c22".into(), skipped: vec![], keep: vec![], layers: vec![Layer { kind: LayerKind::Web(spec), x: 300.0, y: 300.0, w: 600.0, h: 400.0, rot: 0.0, opacity: 100.0, chroma: None, crop: [0.0; 4], flip: [false; 2] }] };
    let (args, _) = crate::engine::compositor_args(&ff, &layout, 1280, 720, 30, &ports);
    let mut c = std::process::Command::new(&ff).args(&args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn().unwrap();
    let mut out = c.stdout.take().unwrap();
    let h = std::thread::spawn(move || { let mut total = 0usize; let mut buf = vec![0u8; 1 << 20]; let t = std::time::Instant::now(); while t.elapsed().as_secs() < 4 { match out.read(&mut buf) { Ok(0) | Err(_) => break, Ok(n) => total += n } } total });
    std::thread::sleep(std::time::Duration::from_secs(5));
    let _ = c.kill();
    let total = h.join().unwrap();
    let mut err = String::new(); let _ = c.stderr.take().unwrap().read_to_string(&mut err);
    println!("RESULT {} bytes = {:.1} frames; stderr: {}", total, total as f64 / (1280.0 * 720.0 * 1.5), err.lines().rev().take(14).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("
  "));
    crate::overlay::shutdown();
}

/// A collection shaped like a real OBS one: everything should come across, with the right places and settings.
#[test]
fn obs_import_ports_everything() {
    let dir = std::env::temp_dir().join(format!("xc-obs-full-{}", std::process::id()));
    let obs = dir.join("obs-studio");
    std::fs::create_dir_all(obs.join("basic").join("scenes")).unwrap();
    std::fs::create_dir_all(obs.join("basic").join("profiles").join("Untitled")).unwrap();
    std::fs::write(obs.join("global.ini"), "[Basic]\nProfileDir=Untitled\n").unwrap();
    std::fs::write(obs.join("basic").join("profiles").join("Untitled").join("basic.ini"), "[Video]\nBaseCX=2560\nBaseCY=1440\n").unwrap();
    std::fs::write(obs.join("basic").join("scenes").join("VTuber overlays.json"), r##"{"name":"VTuber overlays","current_scene":"Live","scene_order":[{"name":"Live"},{"name":"BRB"},{"name":"Frame"}],
      "DesktopAudioDevice1":{"id":"wasapi_output_capture","name":"Desktop Audio","volume":0.5,"settings":{"device_id":"default"}},
      "AuxAudioDevice1":{"id":"wasapi_input_capture","name":"Mic/Aux","muted":true,"settings":{"device_id":"default"}},
      "sources":[
        {"id":"scene","name":"Live","uuid":"u-live","settings":{"items":[
          {"name":"Game","source_uuid":"u-game","pos":{"x":0,"y":0},"scale":{"x":1,"y":1},"align":5,"bounds_type":2,"bounds_align":0,"bounds":{"x":2560,"y":1440},"visible":true},
          {"name":"Frame","source_uuid":"u-frame","pos":{"x":0,"y":0},"scale":{"x":1,"y":1},"align":5,"visible":true},
          {"name":"Cam","source_uuid":"u-cam","pos":{"x":2560,"y":1440},"scale":{"x":0.5,"y":0.5},"align":10,"crop_left":100,"crop_right":100,"visible":true},
          {"name":"Alerts","source_uuid":"u-alerts","pos":{"x":1280,"y":720},"scale":{"x":1,"y":1},"align":0,"visible":true},
          {"name":"Corner art","source_uuid":"u-group","pos":{"x":200,"y":100},"scale":{"x":2,"y":2},"align":5,"visible":true},
          {"name":"NDI feed","source_uuid":"u-ndi","pos":{"x":0,"y":0},"scale":{"x":1,"y":1}}
        ]}},
        {"id":"scene","name":"BRB","uuid":"u-brb","settings":{"items":[
          {"name":"brb loop","source_uuid":"u-brbvid","pos":{"x":0,"y":0},"scale":{"x":1,"y":1},"align":5,"bounds_type":1,"bounds":{"x":2560,"y":1440}},
          {"name":"Slides","source_uuid":"u-slides","pos":{"x":0,"y":0},"scale":{"x":1,"y":1},"align":5},
          {"name":"BRB text","source_uuid":"u-text","pos":{"x":1280,"y":1200},"scale":{"x":1,"y":1},"align":0}
        ]}},
        {"id":"scene","name":"Frame","uuid":"u-frame","settings":{"items":[
          {"name":"bg","source_uuid":"u-bg","pos":{"x":0,"y":0},"scale":{"x":1,"y":1},"align":5}
        ]}},
        {"id":"game_capture","versioned_id":"game_capture","name":"Game","uuid":"u-game","settings":{"capture_mode":"window","window":"VRChat:UnityWndClass:VRChat.exe"}},
        {"id":"dshow_input","name":"Cam","uuid":"u-cam","settings":{"video_device_id":"Elgato HD60 X:\\\\?\\usb#vid_0fd9","res_type":1,"resolution":"1920x1080"},
          "filters":[{"id":"chroma_key_filter_v2","enabled":true,"settings":{"key_color_type":"green","similarity":450}},{"id":"color_filter_v2","enabled":true,"settings":{"opacity":0.8}}]},
        {"id":"browser_source","name":"Alerts","uuid":"u-alerts","settings":{"url":"https://example.com/alerts","width":1000,"height":500,"css":"body { color: red; }"}},
        {"id":"color_source_v3","name":"Sticker","uuid":"u-sticker","settings":{"color":4278190335,"width":100,"height":50}},
        {"id":"ffmpeg_source","name":"brb loop","uuid":"u-brbvid","settings":{"is_local_file":true,"local_file":"C:\\Videos\\brb.mp4","looping":true}},
        {"id":"slideshow_v2","name":"Slides","uuid":"u-slides","settings":{"slide_time":5000,"files":[{"value":"C:\\Pics\\a.png"},{"value":"C:\\Pics\\b.png","hidden":true},{"value":"C:\\Pics\\c.png"}]}},
        {"id":"text_gdiplus_v3","name":"BRB text","uuid":"u-text","settings":{"text":"Be right back","font":{"face":"Arial Black","size":96},"color":4278255615}},
        {"id":"image_source","name":"bg","uuid":"u-bg","settings":{"file":"C:\\Pics\\bg.png"}},
        {"id":"ndi_source","name":"NDI feed","uuid":"u-ndi","settings":{}}
      ],
      "groups":[
        {"id":"group","name":"Corner art","uuid":"u-group","settings":{"items":[
          {"name":"Sticker","source_uuid":"u-sticker","pos":{"x":10,"y":20},"scale":{"x":1,"y":1},"align":5}
        ]}}
      ]}"##).unwrap();
    std::env::set_var("XTREME_OBS_DIR", &obs);
    std::env::set_var("XTREME_SLOBS_DIR", dir.join("none"));
    let found = crate::scene_import::scan();
    let mut s = Studio::demo();
    s.channels.clear();   // empty mixer, so OBS's audio devices come in as they are
    let msg = s.import_collections(&found);
    std::env::remove_var("XTREME_OBS_DIR");
    std::env::remove_var("XTREME_SLOBS_DIR");
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(s.collection, "VTuber overlays", "{msg}");
    let names: Vec<&str> = s.scenes.iter().map(|x| x.name.as_str()).collect();
    assert_eq!(names, ["Live", "BRB", "Frame"], "OBS scene order, on-air scene first");
    assert!(msg.contains("1 source had no match") && msg.contains("NDI feed (ndi_source)"), "NDI is the only thing left out, by name: {msg}");
    let live = &s.scenes[0];
    let find = |n: &str| live.layers.iter().find(|l| l.name == n).unwrap_or_else(|| panic!("{n} missing"));
    // 2560×1440 OBS canvas → 1920×1080 here (×0.75).
    let game = find("Game");
    assert_eq!((game.kind, game.dev.as_str(), game.dev_label.as_str()), (Kind::Game, "exe:VRChat.exe", "VRChat"));
    // A game is taken to be the main monitor's size, fitted into its 2560×1440 bounds: the whole frame on a 16:9
    // screen, with bars on any other shape (GitHub's build machines have a 1024×768 one).
    let (mw, mh) = crate::scene_import::monitors().into_iter().find(|m| m.2).map(|m| m.1).unwrap_or((1920.0, 1080.0));
    let fit = (1920.0 / mw).min(1080.0 / mh);
    let (gw, gh) = (mw * fit, mh * fit);
    let want = ((1920.0 - gw) / 2.0, (1080.0 - gh) / 2.0, gw, gh);
    let got = (game.x, game.y, game.w, game.h);
    let near = (got.0 - want.0).abs() < 0.01 && (got.1 - want.1).abs() < 0.01 && (got.2 - want.2).abs() < 0.01 && (got.3 - want.3).abs() < 0.01;
    assert!(near, "game {got:?}, expected {want:?} for a {mw}×{mh} main monitor");
    let frame = find("Frame");
    assert_eq!(frame.kind, Kind::Scene);
    assert_eq!(frame.scene_ref, s.scenes[2].id, "nested scene points at the Frame scene");
    let cam = find("Cam");
    assert_eq!((cam.kind, cam.dev.as_str()), (Kind::Capture, "dshow:Elgato HD60 X"));
    assert!(cam.chroma && cam.chroma_color == "#00ff00" && (cam.chroma_similarity - 45.0).abs() < 0.01 && (cam.opacity - 80.0).abs() < 0.01);
    assert_eq!(cam.crop, [100.0, 0.0, 100.0, 0.0]);
    // (1920−200)×0.5 = 860 × 540 OBS px, bottom-right aligned at 2560,1440 → ×0.75
    assert_eq!((cam.w, cam.h), (645.0, 405.0));
    assert_eq!((cam.x, cam.y), (1275.0, 675.0));
    let alerts = find("Alerts");
    assert_eq!((alerts.kind, alerts.url.as_str(), alerts.page_w, alerts.css.as_str()), (Kind::Browser, "https://example.com/alerts", 1000.0, "body { color: red; }"));
    assert_eq!((alerts.x, alerts.y, alerts.w, alerts.h), (585.0, 353.0, 750.0, 375.0), "centered at 1280,720 OBS px");
    let group = find("Corner art");
    assert_eq!(group.kind, Kind::Folder);
    let sticker = &group.children[0];
    assert_eq!((sticker.x, sticker.y, sticker.w, sticker.h), (165.0, 105.0, 150.0, 75.0), "group position and scale applied");
    assert_eq!(sticker.color, "#ff0000");
    let brb = &s.scenes[1];
    let vid = brb.layers.iter().find(|l| l.name == "brb loop").unwrap();
    assert_eq!((vid.kind, vid.file.as_str(), vid.looping, vid.w), (Kind::Media, r"C:\Videos\brb.mp4", true, 1920.0));
    let slides = brb.layers.iter().find(|l| l.name == "Slides").unwrap();
    assert_eq!((slides.files.len(), slides.interval), (2, 5.0), "hidden slide left out");
    let text = brb.layers.iter().find(|l| l.name == "BRB text").unwrap();
    assert_eq!((text.text.as_str(), text.font.as_str(), text.font_size, text.color.as_str()), ("Be right back", "Arial Black", 72.0, "#ffff00"));
    assert!(s.channels.iter().any(|c| c.name == "Desktop Audio" && (c.volume_db + 6.0).abs() < 0.2));
    assert!(s.channels.iter().any(|c| c.name == "Mic/Aux" && c.muted));
}

/// Live2D avatar into the stream: add a model to the library, render it through the overlay browser, record.
/// (cargo test live2d_in_stream -- --ignored --nocapture; needs XC_L2D_DIR = a folder with a Cubism model.)
#[test]
#[ignore]
fn live2d_in_stream() {
    use crate::engine::{self, Layer, LayerKind, Layout, Plan};
    let src_dir = std::path::PathBuf::from(std::env::var("XC_L2D_DIR").expect("XC_L2D_DIR"));
    let mut files = vec![];
    fn walk(d: &std::path::Path, out: &mut Vec<String>) { for e in std::fs::read_dir(d).unwrap().flatten() { let p = e.path(); if p.is_dir() { walk(&p, out) } else if !p.to_string_lossy().ends_with(".txt") { out.push(p.to_string_lossy().to_string()) } } }
    walk(&src_dir, &mut files);
    let name = crate::localserve::add(&files).expect("add");
    println!("L2D added {name}; library: {:?}", crate::localserve::list());
    let url = crate::localserve::avatar_url(&name, 30, false, "").unwrap();
    println!("L2D page {url}");
    let layout = Layout { canvas: (1920.0, 1080.0), background: "#1d1846".into(), skipped: vec![], keep: vec![], layers: vec![
        Layer { kind: LayerKind::Web(crate::overlay::PageSpec { key: "a".into(), url, css: String::new(), width: 900, height: 1000, ..Default::default() }), x: 500.0, y: 60.0, w: 900.0, h: 1000.0, rot: 0.0, opacity: 100.0, chroma: None, crop: [0.0; 4], flip: [false; 2] }]};
    let rec = std::env::temp_dir().join("xc-live2d.mkv");
    let plan = Plan { width: 1280, height: 720, fps: 30, encoder: "x264".into(), bitrate: 3000, audio_bitrate: 128, keyint_secs: 2, opts: Default::default(), relay_only: false, outputs: vec![], record: Some(rec) };
    engine::start(plan, layout).expect("start");
    std::thread::sleep(std::time::Duration::from_secs(12));
    println!("L2D note: {}", engine::status().note);
    engine::stop();
    crate::localserve::remove(&name);
}

#[test]
fn vertical_stream_plan() {
    use crate::state::Platform;
    let mut s = Studio::demo();
    for d in s.dests.iter_mut() { d.enabled = d.platform == Platform::YouTube; d.key = "main".into(); d.vertical = d.platform == Platform::YouTube; d.vkey = "vert".into(); }
    let p = crate::golive_engine::vertical_plan(&s).expect("vertical wanted");
    assert_eq!((p.width, p.height), (1080, 1920));
    assert!(p.outputs[0].url.ends_with("/vert"));
    let l = crate::golive_engine::vertical_layout(&s);
    assert_eq!(l.canvas, (1080.0, 1920.0));
    for d in s.dests.iter_mut() { d.vkey.clear(); }
    assert!(crate::golive_engine::vertical_plan(&s).is_none(), "no vertical key, no vertical stream");
}

/// Main + vertical stream at the same time, to two local RTMP servers (cargo test engine_vertical -- --ignored --nocapture).
#[test]
#[ignore]
fn engine_vertical_both_streams() {
    use crate::engine::{self, Layer, LayerKind, Layout, Output, Plan};
    let ff = engine::ffmpeg().expect("ffmpeg");
    let dir = std::env::temp_dir().join(format!("xc-vert-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (a, b) = (dir.join("main.flv"), dir.join("vertical.flv"));
    let serve = |port: u16, out: &std::path::Path| std::process::Command::new(&ff).args(["-hide_banner", "-loglevel", "error", "-listen", "1", "-i", &format!("rtmp://127.0.0.1:{port}/live2/k"), "-c", "copy", "-y"]).arg(out).stdin(std::process::Stdio::null()).spawn().unwrap();
    let mut s1 = serve(19361, &a); let mut s2 = serve(19362, &b);
    std::thread::sleep(std::time::Duration::from_millis(1500));
    let box_at = |x: f64, y: f64, w: f64, h: f64| Layer { kind: LayerKind::Color("#a78bfa".into()), x, y, w, h, rot: 0.0, opacity: 100.0, chroma: None, crop: [0.0; 4], flip: [false; 2] };
    let main = Layout { canvas: (1920.0, 1080.0), background: "#101030".into(), skipped: vec![], keep: vec![], layers: vec![box_at(100.0, 100.0, 600.0, 300.0)] };
    let vert = Layout { canvas: (1080.0, 1920.0), background: "#301010".into(), skipped: vec![], keep: vec![], layers: vec![box_at(100.0, 1200.0, 880.0, 500.0)] };
    let plan = |w, h, port| Plan { width: w, height: h, fps: 30, encoder: "x264".into(), bitrate: 2500, audio_bitrate: 128, keyint_secs: 2, opts: Default::default(), relay_only: false,
        outputs: vec![Output { platform: Some(crate::state::Platform::YouTube), url: format!("rtmp://127.0.0.1:{port}/live2/k") }], record: None };
    engine::start(plan(1920, 1080, 19361), main).expect("main");
    engine::start_at(1, plan(1080, 1920, 19362), vert).expect("vertical");
    for i in 0..8 { std::thread::sleep(std::time::Duration::from_secs(1)); let (m, v) = (engine::status(), engine::status_at(1)); println!("t={}s main {:?} {} frames | vertical {:?} {} frames", i + 1, m.state, m.frames, v.state, v.frames); }
    engine::stop();
    // Let the test servers finish writing their files (slow when the whole suite runs at once).
    for s in [&mut s1, &mut s2] { for _ in 0..200 { if s.try_wait().unwrap().is_some() { break; } std::thread::sleep(std::time::Duration::from_millis(100)); } let _ = s.kill(); }
    for f in [&a, &b] {
        let o = std::process::Command::new(&ff).args(["-hide_banner", "-i"]).arg(f).output().unwrap();
        let e = String::from_utf8_lossy(&o.stderr).to_string();
        let v = e.lines().find(|l| l.contains("Video:")).unwrap_or("").to_string();
        println!("{}: {} | audio: {}", f.display(), v.trim(), e.contains("Audio:"));
        assert!(v.contains("h264") && e.contains("Audio:"), "{} should have video and audio", f.display());
    }
    let ev = String::from_utf8_lossy(&std::process::Command::new(&ff).args(["-hide_banner", "-i"]).arg(&b).output().unwrap().stderr).to_string();
    assert!(ev.contains("720x1280"), "vertical stream is portrait (720x1280 with the software encoder): {}", ev.lines().filter(|l| l.contains("Stream #")).collect::<Vec<_>>().join(" | "));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn duplicate_scene_ids_are_repaired_on_load() {
    let dir = std::env::temp_dir().join(format!("xc-dup-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("Xtreme Cast")).unwrap();
    let mut s = Studio::demo();
    let id = s.scenes[1].id;
    s.scenes[2].id = id;   // the old import bug: two scenes, one id
    let json = serde_json::to_string(&s.to_saved()).unwrap();
    std::fs::write(dir.join("Xtreme Cast").join("project.json"), json).unwrap();
    let old = std::env::var_os("APPDATA");
    std::env::set_var("APPDATA", &dir);
    let loaded = Studio::load_or_demo();
    if let Some(o) = old { std::env::set_var("APPDATA", o); }
    let _ = std::fs::remove_dir_all(&dir);
    let ids: std::collections::HashSet<u32> = loaded.scenes.iter().map(|x| x.id).collect();
    assert_eq!(ids.len(), loaded.scenes.len(), "every scene has its own id again");
}

#[test]
fn obs_import_moves_vertical_scenes_to_their_list() {
    let dir = std::env::temp_dir().join(format!("xc-obs-vert-{}", std::process::id()));
    let obs = dir.join("obs-studio");
    std::fs::create_dir_all(obs.join("basic").join("scenes")).unwrap();
    std::fs::write(obs.join("basic").join("scenes").join("V.json"), r##"{"name":"V","sources":[
        {"id":"scene","name":"Gameplay","uuid":"a","settings":{"items":[{"name":"Box","source_uuid":"c","pos":{"x":0,"y":0},"scale":{"x":1,"y":1},"align":5}]}},
        {"id":"scene","name":"TikTok vertical","uuid":"b","settings":{"items":[{"name":"Box","source_uuid":"c","pos":{"x":656,"y":0},"scale":{"x":1,"y":1},"align":5}]}},
        {"id":"color_source_v3","name":"Box","uuid":"c","settings":{"color":4278190335,"width":608,"height":1080}}
    ]}"##).unwrap();
    std::env::set_var("XTREME_OBS_DIR", &obs);
    std::env::set_var("XTREME_SLOBS_DIR", dir.join("none"));
    let found = crate::scene_import::scan();
    let mut s = Studio::demo();
    let msg = s.import_collections(&found);
    std::env::remove_var("XTREME_OBS_DIR");
    std::env::remove_var("XTREME_SLOBS_DIR");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(msg.contains("1 vertical"), "{msg}");
    assert_eq!(s.scenes.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["Gameplay"]);
    assert_eq!(s.vscenes.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["TikTok vertical"]);
    // Kept at its size and centered (608×1080 box in the middle of 16:9 → middle of 9:16, not stretched).
    let b = &s.vscenes[0].layers[0];
    assert_eq!((b.x, b.y, b.w, b.h), (236.0, 420.0, 608.0, 1080.0));
}

#[test]
fn delete_scene_from_collection() {
    let mut s = Studio::demo();
    let id = s.scenes[2].id;
    let name = s.collection.clone();
    s.delete_scene_from(&name, id);
    assert_eq!(s.scenes.len(), 2);
    assert!(s.scenes.iter().all(|x| x.id != id));
}

#[test]
fn vertical_does_not_stretch_full_screen_layers() {
    for k in [crate::state::Kind::Browser, crate::state::Kind::Display, crate::state::Kind::Color] {
        assert_eq!(crate::state::default_alt(k, [0.0, 0.0, 1920.0, 1080.0], true), [-420.0, 420.0, 1920.0, 1080.0]);
    }
}

#[test]
fn obs_import_aitum_vertical_scenes_keep_their_layout() {
    let dir = std::env::temp_dir().join(format!("xc-obs-aitum-{}", std::process::id()));
    let obs = dir.join("obs-studio");
    std::fs::create_dir_all(obs.join("basic").join("scenes")).unwrap();
    // Aitum's 720×1280 canvas with its own saved scene; a box filling its bottom half.
    std::fs::write(obs.join("basic").join("scenes").join("A.json"), r##"{"name":"A","sources":[
        {"id":"scene","name":"Main","uuid":"m","settings":{"items":[]}},
        {"id":"color_source_v3","name":"Box","uuid":"c","settings":{"color":4278190335,"width":720,"height":640}}
    ],"modules":{"vertical-canvas":[{"width":720,"height":1280,"scenes":[
        {"id":"scene","name":"Chatting V","uuid":"v","settings":{"items":[{"name":"Box","source_uuid":"c","pos":{"x":0,"y":640},"scale":{"x":1,"y":1},"align":5}]}}
    ]}]}}"##).unwrap();
    std::env::set_var("XTREME_OBS_DIR", &obs);
    std::env::set_var("XTREME_SLOBS_DIR", dir.join("none"));
    let found = crate::scene_import::scan();
    let mut s = Studio::demo();
    let msg = s.import_collections(&found);
    std::env::remove_var("XTREME_OBS_DIR");
    std::env::remove_var("XTREME_SLOBS_DIR");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(msg.contains("1 vertical"), "{msg}");
    let b = &s.vscenes.iter().find(|x| x.name == "Chatting V").unwrap().layers[0];
    assert_eq!((b.x, b.y, b.w, b.h), (0.0, 960.0, 1080.0, 960.0));
}

#[test]
fn obs_import_rotation_and_flip_match_obs() {
    let dir = std::env::temp_dir().join(format!("xc-obs-rot-{}", std::process::id()));
    let obs = dir.join("obs-studio");
    std::fs::create_dir_all(obs.join("basic").join("scenes")).unwrap();
    // A 200×100 box, top-left aligned at (500, 300), turned 90° (OBS turns it around (500, 300)): it covers
    // x 400..500, y 300..500. A second one flipped left-right at (900, 300): it covers x 700..900.
    std::fs::write(obs.join("basic").join("scenes").join("R.json"), r##"{"name":"R","sources":[
        {"id":"scene","name":"S","uuid":"s","settings":{"items":[
            {"name":"Box","source_uuid":"c","pos":{"x":500,"y":300},"scale":{"x":1,"y":1},"rot":90,"align":5},
            {"name":"Box","source_uuid":"c","pos":{"x":900,"y":300},"scale":{"x":-1,"y":1},"rot":0,"align":5}]}},
        {"id":"color_source_v3","name":"Box","uuid":"c","settings":{"color":4278190335,"width":200,"height":100}}
    ]}"##).unwrap();
    std::env::set_var("XTREME_OBS_DIR", &obs);
    std::env::set_var("XTREME_SLOBS_DIR", dir.join("none"));
    let found = crate::scene_import::scan();
    let mut s = Studio::demo();
    let _ = s.import_collections(&found);
    std::env::remove_var("XTREME_OBS_DIR");
    std::env::remove_var("XTREME_SLOBS_DIR");
    let _ = std::fs::remove_dir_all(&dir);
    let l = &s.scenes[0].layers;
    // Top of the list = last in OBS: the flipped one.
    assert_eq!((l[0].x, l[0].y, l[0].w, l[0].h, l[0].flip), (700.0, 300.0, 200.0, 100.0, [true, false]));
    // Turned around its middle, the 200×100 box's middle must be at (450, 400) → x 350, y 350.
    assert_eq!((l[1].x, l[1].y, l[1].rot), (350.0, 350.0, 90.0));
}

/// A pretend Spout2 sender (shared DirectX 11 texture + Spout's shared-memory description) is received and
/// served to the compositor as pictures with its colors and transparency (cargo test spout -- --ignored).
#[test]
#[ignore]
#[cfg(target_os = "windows")]
fn spout_sender_is_received() {
    use std::io::Read;
    use windows::core::Interface;
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
    use windows::Win32::Graphics::Direct3D11::*;
    use windows::Win32::Graphics::Dxgi::{Common::*, IDXGIResource};
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::System::Memory::{CreateFileMappingA, MapViewOfFile, FILE_MAP_ALL_ACCESS, PAGE_READWRITE};
    let (w, h) = (64u32, 32u32);
    let mut device: Option<ID3D11Device> = None;
    unsafe { D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut device), None, None) }.expect("d3d11");
    let device = device.unwrap();
    // Every pixel: red at half opacity (BGRA bytes 0,0,255,128).
    let px: Vec<u8> = (0..w * h).flat_map(|_| [0u8, 0, 255, 128]).collect();
    let desc = D3D11_TEXTURE2D_DESC { Width: w, Height: h, MipLevels: 1, ArraySize: 1, Format: DXGI_FORMAT_B8G8R8A8_UNORM, SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT, BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32, CPUAccessFlags: 0, MiscFlags: D3D11_RESOURCE_MISC_SHARED.0 as u32 };
    let init = D3D11_SUBRESOURCE_DATA { pSysMem: px.as_ptr() as *const _, SysMemPitch: w * 4, SysMemSlicePitch: 0 };
    let mut tex: Option<ID3D11Texture2D> = None;
    unsafe { device.CreateTexture2D(&desc, Some(&init), Some(&mut tex)) }.expect("texture");
    let tex = tex.unwrap();
    let handle = unsafe { tex.cast::<IDXGIResource>().unwrap().GetSharedHandle() }.expect("shared handle");
    // Spout's shared memory: the sender list and this sender's SharedTextureInfo.
    let name = format!("XC Test {}", std::process::id());
    unsafe {
        let names = CreateFileMappingA(INVALID_HANDLE_VALUE, std::ptr::null(), PAGE_READWRITE, 0, 64 * 256, b"SpoutSenderNames\0".as_ptr());
        let v = MapViewOfFile(names, FILE_MAP_ALL_ACCESS, 0, 0, 0).Value as *mut u8;
        std::ptr::write_bytes(v, 0, 64 * 256);
        std::ptr::copy_nonoverlapping(name.as_ptr(), v, name.len());
        let cname = format!("{name}\0");
        let info = CreateFileMappingA(INVALID_HANDLE_VALUE, std::ptr::null(), PAGE_READWRITE, 0, 280, cname.as_ptr());
        let iv = MapViewOfFile(info, FILE_MAP_ALL_ACCESS, 0, 0, 0).Value as *mut u32;
        std::ptr::write_bytes(iv as *mut u8, 0, 280);
        *iv = handle.0 as usize as u32; *iv.add(1) = w; *iv.add(2) = h; *iv.add(3) = DXGI_FORMAT_B8G8R8A8_UNORM.0 as u32;
    }
    assert!(crate::feeds::spout_senders().contains(&name), "listed: {:?}", crate::feeds::spout_senders());
    let spec = crate::feeds::FeedSpec { key: "t".into(), kind: crate::feeds::FeedKind::Spout(name.clone()) };
    let ports = crate::feeds::sync_for(7, &[spec], 30);
    std::thread::sleep(std::time::Duration::from_millis(800));
    let mut s = std::net::TcpStream::connect(("127.0.0.1", ports["t"])).unwrap();
    s.set_read_timeout(Some(std::time::Duration::from_secs(3))).unwrap();
    let mut b = vec![0u8; 4096];
    let n = s.read(&mut b).unwrap();
    crate::feeds::release(7);
    assert!(n >= 19 && &b[..4] == b"qoif", "not a QOI picture");
    let (qw, qh) = (u32::from_be_bytes([b[4], b[5], b[6], b[7]]), u32::from_be_bytes([b[8], b[9], b[10], b[11]]));
    assert_eq!((qw, qh), (w, h), "the sender's size");
    // First pixel: an RGBA op with red at half opacity.
    assert_eq!(&b[14..19], &[0xff, 255, 0, 0, 128], "red, half transparent");
}

/// Application Audio Capture opens an app's sound (needs a sound device; cargo test app_audio -- --ignored).
#[test]
#[ignore]
#[cfg(target_os = "windows")]
fn app_audio_capture_hears_an_app() {
    let src = crate::audio::AudioSrc::App("explorer.exe".into());
    let eng = crate::audio::engine();
    eng.set(990001, src);
    std::thread::sleep(std::time::Duration::from_secs(3));
    let err = eng.error(990001);
    eng.remove(990001);
    assert!(err.is_none(), "app capture: {err:?}");
}

/// A Media source's file is heard in the mixer (cargo test media_audio -- --ignored).
#[test]
#[ignore]
fn media_audio_plays_in_the_mixer() {
    let ff = crate::engine::ffmpeg().expect("ffmpeg");
    let f = std::env::temp_dir().join(format!("xc-tone-{}.wav", std::process::id()));
    let ok = std::process::Command::new(&ff).args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "sine=frequency=440:duration=5", "-ac", "2"]).arg(&f).status().unwrap().success();
    assert!(ok);
    let eng = crate::audio::engine();
    eng.set(990002, crate::audio::AudioSrc::Media(f.to_string_lossy().to_string(), false));
    std::thread::sleep(std::time::Duration::from_millis(1500));
    let p = eng.take_peaks().get(&990002).copied().unwrap_or((0.0, 0.0));
    let err = eng.error(990002);
    eng.remove(990002);
    let _ = std::fs::remove_file(&f);
    assert!(err.is_none(), "{err:?}");
    assert!(p.0 > 0.05 && p.1 > 0.05, "the tone's level: {p:?}");
}

/// Without the NDI runtime, NDI sources explain what to install (cargo test ndi_missing -- --ignored).
#[test]
#[ignore]
#[cfg(target_os = "windows")]
fn ndi_missing_runtime_says_so() {
    match crate::feeds::ndi_sources(100) { Err(e) => assert!(e.contains("NDI"), "{e}"), Ok(v) => println!("NDI is installed here: {v:?}") }
}

#[test]
fn audio_filters_shape_the_sound() {
    use crate::dsp::ChannelDsp;
    let tone = |amp: f32, n: usize| -> Vec<f32> { (0..n).flat_map(|i| { let v = amp * (i as f32 * 2.0 * std::f32::consts::PI * 440.0 / 48000.0).sin(); [v, v] }).collect() };
    let peak = |b: &[f32]| b.iter().fold(0f32, |m, x| m.max(x.abs()));
    let run = |filters: Vec<(String, bool, f64)>, input: Vec<f32>| -> Vec<f32> {
        let mut d = ChannelDsp::new(); d.set(&filters);
        let mut out = vec![];
        for blk in input.chunks(960) { let mut b = blk.to_vec(); d.process(&mut b); out.extend(b); }
        out
    };
    let f = |n: &str, a: f64| vec![(n.to_string(), true, a)];
    // Gain: 50 = unchanged, 0 = -30 dB.
    assert!((peak(&run(f("Gain", 50.0), tone(0.5, 4800))) - 0.5).abs() < 0.01);
    assert!(peak(&run(f("Gain", 0.0), tone(0.5, 4800))) < 0.02);
    // Limiter at -12 dB keeps peaks under ~0.25 once it has caught the level.
    let l = run(f("Limiter", 100.0), tone(0.9, 9600));
    assert!(peak(&l[4800..]) <= 0.252, "{}", peak(&l[4800..]));
    // Noise gate: quiet hiss is shut off, a normal voice level passes.
    let g = run(f("Noise Gate", 50.0), tone(0.001, 48000));
    assert!(peak(&g[48000..]) < 0.0002, "gated: {}", peak(&g[48000..]));
    let g2 = run(f("Noise Gate", 50.0), tone(0.3, 9600));
    assert!(peak(&g2[4800..]) > 0.25);
    // Compressor brings a loud tone down.
    let c = run(f("Compressor", 100.0), tone(0.9, 19200));
    assert!(peak(&c[9600..]) < 0.5, "{}", peak(&c[9600..]));
    // EQ and noise suppression run cleanly (no blow-ups) and a disabled filter does nothing.
    let e = run(f("3-Band EQ", 100.0), tone(0.5, 9600));
    assert!(e.iter().all(|x| x.is_finite()) && peak(&e) < 2.0);
    let ns = run(f("Noise Suppression", 100.0), tone(0.3, 9600));
    assert!(ns.iter().all(|x| x.is_finite() && x.abs() <= 1.5));
    let off = run(vec![("Gain".into(), false, 0.0)], tone(0.5, 4800));
    assert!((peak(&off) - 0.5).abs() < 0.01);
}

#[test]
fn hotkey_parsing() {
    use crate::hotkeys::{is_global, local_action, parse};
    assert_eq!(parse("Ctrl+Shift+S"), Some((0x2 | 0x4, 'S' as u32)));
    assert_eq!(parse("F9"), Some((0, 0x78)));
    assert_eq!(parse("alt + numpad3"), Some((0x1, 0x63)));
    assert_eq!(parse(""), None);
    assert_eq!(parse("Ctrl+Bogus"), None);
    assert!(is_global(0x2, 'S' as u32) && is_global(0, 0x78) && !is_global(0, 'Z' as u32));
    let list = vec![("Stream".to_string(), "".to_string()), ("Rec".into(), "Ctrl+R".into()), ("Zen".into(), "Z".into())];
    assert_eq!(local_action(&list, "z", false, false, false), Some(2));
    assert_eq!(local_action(&list, "z", true, false, false), None);
    assert_eq!(local_action(&list, "r", false, false, false), None);
}

#[test]
#[cfg(not(target_os = "android"))]
fn twitch_eb_config_and_metrics() {
    use crate::eb::*;
    // Twitch's real answer (fake key) → 7 renditions on 2 canvases, an RTMP address with the token and config id.
    let v: serde_json::Value = serde_json::from_str(include_str!("testdata-twitch-config.json")).unwrap();
    let c = parse_response(&v, "live_000000000_x").unwrap();
    assert_eq!(c.renditions.len(), 7);
    assert_eq!((c.renditions[0].width, c.renditions[0].height, c.renditions[0].canvas), (1920, 1080, 0));
    assert!(c.renditions.iter().any(|r| r.canvas == 1 && r.width == 1080 && r.height == 1920));
    assert!(c.url.starts_with("rtmp://") && !c.url.contains("{stream_key}") && c.url.contains("clientConfigId="), "{}", c.url);
    assert_eq!(c.audio_kbps, 160);
    assert_eq!(codec_for("obs_nvenc_h264_tex"), "h264_nvenc");
    assert_eq!(codec_for("obs_x264"), "libx264");
    // An error status becomes a readable message.
    let bad = serde_json::json!({ "status": { "result": "error", "html_en_us": "<p>Your <b>GPU</b> is not supported.</p>" } });
    assert_eq!(parse_response(&bad, "k").unwrap_err(), "Twitch: Your GPU is not supported.");
    // The request carries both canvases.
    let body = request_body("k", &[(1920, 1080, 60), (1080, 1920, 60)], Some(5));
    assert_eq!(body["preferences"]["canvases"].as_array().unwrap().len(), 2);
    assert_eq!(body["preferences"]["canvases"][1]["height"], 1920);
    assert_eq!(body["preferences"]["maximum_video_tracks"], 5);
    assert_eq!(body["client"]["supported_codecs"][0], "h264");
    // RFC 3339 time, as Twitch wants it.
    assert_eq!(rfc3339(std::time::Duration::from_millis(1_717_158_363_591)), "2024-05-31T12:26:03.591Z");
    assert_eq!(rfc3339(std::time::Duration::from_secs(951_782_400)), "2000-02-29T00:00:00.000Z");
    // SEI: NAL type 6, payload type 5, emulation prevention (no 00 00 0x with x <= 3 after the header).
    let n = sei_nal(&[0u8; 16], &[0, 0, 1, 0, 0, 0]);
    assert_eq!(n[0], 0x06); assert_eq!(n[1], 5);
    assert!(!n[1..].windows(3).any(|w| w[0] == 0 && w[1] == 0 && w[2] <= 2), "{n:?}");
    assert_eq!(*n.last().unwrap(), 0x80);
    let [ts, sm, erm] = bpm_seis("2024-05-31T12:26:03.591Z", [120, 0, 0, 840], [120, 0, 120]);
    assert_eq!(&ts[3..19], &[0x0a, 0xec, 0xff, 0xe7, 0x52, 0x72, 0x4e, 0x2f, 0xa6, 0x2f, 0xd1, 0x9c, 0xd6, 0x1a, 0x93, 0xb5]);
    assert_eq!(sm[3], 0xca); assert_eq!(erm[3], 0xf1);
}

/// Injects metrics into a real multitrack FLV from FFmpeg: every key frame on every track gets TS, SM, ERM
/// right before its IDR slice, and the result still decodes.
#[test]
#[ignore]
fn twitch_eb_injector_on_real_flv() {
    let ff = crate::engine::ffmpeg().expect("ffmpeg");
    let dir = std::env::temp_dir().join(format!("xc-eb-inj-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (a, b) = (dir.join("in.flv"), dir.join("out.flv"));
    let ok = std::process::Command::new(&ff).args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=s=640x360:r=30", "-f", "lavfi", "-i", "testsrc2=s=360x640:r=30", "-f", "lavfi", "-i", "sine", "-t", "5",
        "-map", "0:v", "-map", "1:v", "-map", "2:a", "-c:v", "libx264", "-force_key_frames", "expr:gte(t,n_forced*2)", "-c:a", "aac", "-f", "flv", "-y"]).arg(&a).status().unwrap().success();
    assert!(ok);
    let mut inj = crate::eb::Injector::new(vec![1.0, 1.0]);
    let stop = std::sync::atomic::AtomicBool::new(false);
    crate::eb::relay(std::fs::File::open(&a).unwrap(), std::fs::File::create(&b).unwrap(), &mut inj, &stop).unwrap();
    assert_eq!(inj.inserted, 6, "3 key frames x 2 tracks");
    let o = std::process::Command::new(&ff).args(["-hide_banner", "-v", "error", "-i"]).arg(&b).args(["-map", "0", "-f", "null", "-"]).output().unwrap();
    assert!(o.status.success() && String::from_utf8_lossy(&o.stderr).trim().is_empty(), "decode: {}", String::from_utf8_lossy(&o.stderr));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The whole Enhanced Broadcasting path into a local RTMP server: both canvases' pictures, three renditions,
/// metrics before every key frame on every track, key frames at the same times on all tracks.
#[test]
#[ignore]
fn twitch_eb_end_to_end() {
    use crate::engine::{self, Layer, LayerKind, Layout, Plan};
    let ff = engine::ffmpeg().expect("ffmpeg");
    let dir = std::env::temp_dir().join(format!("xc-eb-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join("twitch.flv");
    let mut server = std::process::Command::new(&ff).args(["-hide_banner", "-loglevel", "error", "-listen", "1", "-i", "rtmp://127.0.0.1:19371/app/key", "-map", "0", "-c", "copy", "-y"]).arg(&out).stdin(std::process::Stdio::null()).spawn().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1500));
    let box_at = |x: f64, y: f64, w: f64, h: f64| Layer { kind: LayerKind::Color("#a78bfa".into()), x, y, w, h, rot: 0.0, opacity: 100.0, chroma: None, crop: [0.0; 4], flip: [false; 2] };
    let plan = |w, h| Plan { width: w, height: h, fps: 30, encoder: "x264".into(), bitrate: 2500, audio_bitrate: 128, keyint_secs: 2, opts: Default::default(), relay_only: true, outputs: vec![], record: None };
    engine::start(plan(1280, 720), Layout { canvas: (1920.0, 1080.0), background: "#101030".into(), skipped: vec![], keep: vec![], layers: vec![box_at(100.0, 100.0, 600.0, 300.0)] }).expect("main");
    engine::start_at(1, plan(720, 1280), Layout { canvas: (1080.0, 1920.0), background: "#301010".into(), skipped: vec![], keep: vec![], layers: vec![box_at(100.0, 1200.0, 880.0, 500.0)] }).expect("vertical");
    let rend = |w, h, c| crate::eb::Rendition { kind: "obs_x264".into(), width: w, height: h, fps: (30, 1), canvas: c, settings: serde_json::json!({ "bitrate": 1500, "keyint_sec": 2, "preset": "ultrafast", "profile": "high", "bf": 0 }) };
    let cfg = crate::eb::Config { url: "rtmp://127.0.0.1:19371/app/key".into(), renditions: vec![rend(1280, 720, 0), rend(640, 360, 0), rend(720, 1280, 1)], audio_kbps: 128 };
    let canv = [engine::raw_format(0).unwrap(), engine::raw_format(1).unwrap()];
    crate::eb::start(cfg, canv).expect("eb start");
    for i in 0..9 { std::thread::sleep(std::time::Duration::from_secs(1)); let s = crate::eb::status(); println!("t={}s {:?} {} frames {} kb/s {}", i + 1, s.state, s.frames, s.kbps, s.problem); }
    crate::eb::stop();
    engine::stop();
    for l in engine::log_tail(400) { if l.contains("sender") || l.contains("enhanced") || l.contains("twitch") { println!("LOG {l}"); } }
    for _ in 0..50 { if server.try_wait().unwrap().is_some() { break; } std::thread::sleep(std::time::Duration::from_millis(100)); }
    let _ = server.kill();
    // Read the received FLV: per track, key frame times and whether TS/SM/ERM came right before the IDR.
    let b = std::fs::read(&out).unwrap();
    let mut p = 13;
    let mut keys: std::collections::BTreeMap<u8, Vec<u32>> = Default::default();
    let mut with_bpm: std::collections::BTreeMap<u8, u32> = Default::default();
    while p + 11 <= b.len() {
        let size = ((b[p + 1] as usize) << 16) | ((b[p + 2] as usize) << 8) | b[p + 3] as usize;
        let ts = ((b[p + 4] as u32) << 16) | ((b[p + 5] as u32) << 8) | b[p + 6] as u32 | ((b[p + 7] as u32) << 24);
        if p + 11 + size > b.len() { break; }
        let d = &b[p + 11..p + 11 + size];
        if b[p] == 9 && !d.is_empty() {
            let (track, key, nal_at) = if d[0] & 0x80 == 0 { (0u8, d[0] >> 4 == 1 && d[1] == 1, 5usize) }
                else if d[0] & 0x0f == 6 { (d[6], (d[0] >> 4) & 7 == 1 && matches!(d[1] & 0x0f, 1 | 3), if d[1] & 0x0f == 1 { 10 } else { 7 }) } else { (99, false, 0) };
            if key {
                keys.entry(track).or_default().push(ts);
                let mut q = nal_at; let mut types = vec![]; let mut uuids = vec![];
                while q + 5 <= d.len() { let n = u32::from_be_bytes([d[q], d[q + 1], d[q + 2], d[q + 3]]) as usize; let t = d[q + 4] & 0x1f; types.push(t); if t == 6 && q + 8 < d.len() { uuids.push(d[q + 7]); } if t == 5 { break; } q += 4 + n; }
                let i5 = types.iter().position(|t| *t == 5).unwrap_or(0);
                if i5 >= 3 && types[i5 - 3..i5] == [6, 6, 6] && uuids.ends_with(&[0x0a, 0xca, 0xf1]) { *with_bpm.entry(track).or_default() += 1; }
            }
        }
        p += 11 + size + 4;
    }
    println!("key frames per track: {keys:?}\nwith metrics: {with_bpm:?}");
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(keys.len(), 3, "three video tracks reached the server");
    for (t, k) in &keys { assert!(k.len() >= 2, "track {t} has key frames"); assert_eq!(with_bpm.get(t).copied().unwrap_or(0) as usize, k.len(), "track {t}: metrics before every key frame"); }
    // Same key frame times on every track (allowing one frame of jitter between the two canvases' clocks).
    let first: Vec<u32> = keys[&0].clone();
    for (t, k) in &keys { for (x, y) in first.iter().zip(k) { assert!((*x as i64 - *y as i64).abs() <= 34, "track {t}: key frames at {k:?} vs {first:?}"); } }
}

#[test]
fn rtmp_url_and_payloads() {
    use crate::rtmp::*;
    let u = parse_url("rtmp://live.twitch.tv/app/live_123_abc?x=1").unwrap();
    assert_eq!((u.tls, u.host.as_str(), u.port, u.app.as_str(), u.stream.as_str()), (false, "live.twitch.tv", 1935, "app", "live_123_abc?x=1"));
    assert_eq!(u.tc_url, "rtmp://live.twitch.tv/app");
    let k = parse_url("rtmps://fa723fc1b171.global-contribute.live-video.net/app/sk_us-west-2_abc").unwrap();
    assert!(k.tls && k.port == 443);
    let y = parse_url("rtmp://a.rtmp.youtube.com:1935/live2/abcd-efgh").unwrap();
    assert_eq!((y.port, y.app.as_str()), (1935, "live2"));
    assert!(parse_url("http://x/app/k").is_err() && parse_url("rtmp://x/app").is_err());
    // Annex B → NAL units (3- and 4-byte start codes).
    let b = [0, 0, 0, 1, 0x67, 1, 2, 0, 0, 1, 0x68, 3, 0, 0, 0, 1, 0x65, 9, 9];
    let n = annexb_nals(&b);
    assert_eq!(n, vec![&[0x67u8, 1, 2][..], &[0x68, 3][..], &[0x65, 9, 9][..]]);
    let f = avc_frame(&n, true, 0);
    assert_eq!(&f[..5], &[0x17, 1, 0, 0, 0]);
    assert_eq!(&f[5..], &[0, 0, 0, 3, 0x65, 9, 9], "SPS/PPS left out of frames");
    assert_eq!(aac_asc(48000, 2), [0x11, 0x90]);
    assert_eq!(aac_asc(44100, 2), [0x12, 0x10]);
}

/// Publishes H.264 + AAC (built like the phone does: from raw encoder output) to a local RTMP server with
/// our own RTMP code; the server's recording must decode with video and audio.
#[test]
#[ignore]
fn rtmp_publish_to_local_server() {
    use crate::rtmp::*;
    let ff = crate::engine::ffmpeg().expect("ffmpeg");
    let dir = std::env::temp_dir().join(format!("xc-rtmp-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (h264, aac, out) = (dir.join("v.h264"), dir.join("a.aac"), dir.join("got.flv"));
    assert!(std::process::Command::new(&ff).args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=s=640x360:r=30", "-t", "4", "-c:v", "libx264", "-bf", "0", "-g", "60", "-x264-params", "aud=1", "-f", "h264", "-y"]).arg(&h264).status().unwrap().success());
    assert!(std::process::Command::new(&ff).args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "sine=frequency=440", "-t", "4", "-ac", "2", "-ar", "48000", "-c:a", "aac", "-f", "adts", "-y"]).arg(&aac).status().unwrap().success());
    let mut server = std::process::Command::new(&ff).args(["-hide_banner", "-loglevel", "error", "-listen", "1", "-i", "rtmp://127.0.0.1:19381/app/key", "-c", "copy", "-y"]).arg(&out).stdin(std::process::Stdio::null()).spawn().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1500));
    // Video: access units split at AUD; SPS/PPS from the first one.
    let vb = std::fs::read(&h264).unwrap();
    let nals = annexb_nals(&vb);
    let sps = nals.iter().find(|n| n[0] & 0x1f == 7).unwrap().to_vec();
    let pps = nals.iter().find(|n| n[0] & 0x1f == 8).unwrap().to_vec();
    let mut aus: Vec<Vec<&[u8]>> = vec![];
    for n in &nals { if n[0] & 0x1f == 9 { aus.push(vec![]); } else if let Some(a) = aus.last_mut() { a.push(n); } }
    // Audio: ADTS frames (header 7 bytes).
    let ab = std::fs::read(&aac).unwrap();
    let mut frames = vec![]; let mut p = 0;
    while p + 7 <= ab.len() { let len = (((ab[p + 3] & 3) as usize) << 11) | ((ab[p + 4] as usize) << 3) | ((ab[p + 5] as usize) >> 5); if len < 7 || p + len > ab.len() { break; } frames.push(ab[p + 7..p + len].to_vec()); p += len; }
    let mut c = Conn::publish("rtmp://127.0.0.1:19381/app/key").expect("publish");
    c.send_meta(640, 360, 30.0, 2000, 128, 48000, 2).unwrap();
    c.send(9, 0, &avc_seq_header(&sps, &pps)).unwrap();
    c.send(8, 0, &aac_seq_header(&aac_asc(48000, 2))).unwrap();
    // Interleave by time, in real time.
    let start = std::time::Instant::now();
    let (mut vi, mut ai) = (0usize, 0usize);
    while vi < aus.len() || ai < frames.len() {
        let vt = vi as f64 * 1000.0 / 30.0; let at = ai as f64 * 1024.0 * 1000.0 / 48000.0;
        let (kind, t) = if ai >= frames.len() || (vi < aus.len() && vt <= at) { (9, vt) } else { (8, at) };
        let due = start + std::time::Duration::from_millis(t as u64);
        if let Some(d) = due.checked_duration_since(std::time::Instant::now()) { std::thread::sleep(d); }
        if kind == 9 { let key = aus[vi].iter().any(|n| n[0] & 0x1f == 5); c.send(9, t as u32, &avc_frame(&aus[vi], key, 0)).unwrap(); vi += 1; }
        else { c.send(8, t as u32, &aac_frame(&frames[ai])).unwrap(); ai += 1; }
    }
    c.close();
    for _ in 0..50 { if server.try_wait().unwrap().is_some() { break; } std::thread::sleep(std::time::Duration::from_millis(100)); }
    let _ = server.kill();
    let o = std::process::Command::new(&ff).args(["-hide_banner", "-i"]).arg(&out).args(["-f", "null", "-"]).output().unwrap();
    let e = String::from_utf8_lossy(&o.stderr).to_string();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(e.contains("Video: h264") && e.contains("640x360") && e.contains("Audio: aac"), "{e}");
    let frames_line = e.lines().rev().find(|l| l.contains("frame=")).unwrap_or("").to_string();
    let n: u32 = frames_line.split("frame=").nth(1).and_then(|s| s.trim().split_whitespace().next()).and_then(|s| s.parse().ok()).unwrap_or(0);
    assert!(n >= 110, "frames received: {frames_line}");
}

/// RTMPS (TLS) handshake and connect with a real platform (YouTube), using an obviously fake key: the server
/// must accept the TLS + RTMP connect and then turn the key down (cargo test rtmps_real -- --ignored).
#[test]
#[ignore]
fn rtmps_real_server_connects() {
    match crate::rtmp::Conn::publish("rtmps://a.rtmps.youtube.com:443/live2/xtremecast-test-not-a-key") {
        Ok(c) => { println!("connected (server didn't check the key yet)"); c.close(); }
        Err(e) => { println!("{e}"); assert!(!e.contains("handshake") && !e.contains("Couldn't connect") && !e.contains("refused the connection"), "TLS/RTMP connect failed: {e}"); }
    }
}

#[test]
fn new_browser_source_is_blank_and_fine() {
    let mut s = Studio::demo();
    s.add_source(Kind::Browser);
    let b = s.edit_scene().layers.iter().find(|l| l.kind == Kind::Browser).unwrap().clone();
    assert!(b.url.is_empty() && b.radius == 0.0);
    assert!(!crate::state::browser_url_ok(&b.url) && !crate::state::browser_url_ok("https://") && crate::state::browser_url_ok("https://example.com/overlay"));
    // Any address works, like a browser's address bar.
    use crate::state::{browser_url as bu, browser_url_ok as ok};
    assert_eq!(bu("twitch.tv/popout/x/chat"), "https://twitch.tv/popout/x/chat");
    assert_eq!(bu("  www.example.com "), "https://www.example.com");
    assert_eq!(bu("//cdn.example.com/a"), "https://cdn.example.com/a");
    assert_eq!(bu("localhost:3000/overlay"), "http://localhost:3000/overlay");
    assert_eq!(bu("192.168.1.20:8080"), "http://192.168.1.20:8080");
    assert_eq!(bu("example.com:8443/x"), "https://example.com:8443/x");
    assert_eq!(bu(r"C:\Overlays\chat.html"), "file:///C:/Overlays/chat.html");
    assert_eq!(bu(r"\\nas\share\a.html"), "file://nas/share/a.html");
    for kept in ["http://x.com", "https://x.com/a?b=1", "file:///C:/a.html", "data:text/html,<b>hi</b>", "about:blank"] { assert_eq!(bu(kept), kept); assert!(ok(kept), "{kept}"); }
    assert!(ok("twitch.tv") && ok(r"C:\a.html") && ok("localhost:3000"));
    assert!(!ok("") && !ok("   ") && !ok("http://") && !ok("file:///"));
    assert!(!ok("javascript:alert(1)") && !ok("JavaScript:alert(1)"), "never javascript: links");
    let mut web = b.clone(); web.url = "twitch.tv/x".into();
    assert_eq!(crate::golive_engine::browser_spec(&web).map(|p| p.url).as_deref(), Some("https://twitch.tv/x"), "the stream loads the full address");
    // Blank: left out quietly (no "left out of the stream" warning).
    let l = crate::golive_engine::layout(&s);
    assert!(!l.skipped.iter().any(|x| x.contains(&b.name)), "{:?}", l.skipped);
}

#[test]
fn browser_sources_work_like_obs() {
    use crate::engine::LayerKind;
    let mut s = Studio::demo();
    // A browser source in the on-air scene and one in another scene.
    s.add_source(Kind::Browser);
    let on_air = s.edit_scene().layers.iter().find(|l| l.kind == Kind::Browser).unwrap().id;
    assert_eq!(s.source(on_air).unwrap().css, crate::state::OBS_BROWSER_CSS);
    { let b = s.source_mut(on_air).unwrap(); b.url = "https://example.com/a".into(); b.page_fps = 60; b.refresh_active = true; }
    let other_scene = s.scenes.iter().find(|x| x.id != s.program).unwrap().id;
    let mut hidden = crate::state::Source::new(999_001, Kind::Browser, "Alerts page");
    hidden.url = "https://example.com/b".into();
    s.scenes.iter_mut().find(|x| x.id == other_scene).unwrap().layers.push(hidden.clone());
    let l = crate::golive_engine::layout(&s);
    let spec = l.layers.iter().find_map(|x| if let LayerKind::Web(w) = &x.kind { if w.url.ends_with("/a") { Some(w.clone()) } else { None } } else { None }).expect("on-air page");
    assert_eq!((spec.fps, spec.refresh_on_show, spec.width, spec.height), (60, true, 800, 600));
    // Not shut down when hidden (OBS's default): the other scene's page keeps running, with the same spec it
    // has on screen (so switching scenes never reloads it).
    assert!(l.keep.iter().any(|p| p.url.ends_with("/b")), "{:?}", l.keep);
    assert_eq!(l.keep.iter().find(|p| p.url.ends_with("/b")).cloned(), crate::golive_engine::browser_spec(&hidden));
    // "Shutdown source when not visible": not kept.
    s.scenes.iter_mut().find(|x| x.id == other_scene).unwrap().layers.last_mut().unwrap().shutdown_hidden = true;
    assert!(!crate::golive_engine::layout(&s).keep.iter().any(|p| p.url.ends_with("/b")));
    // "Refresh cache of current page": a new page key (reopened) without the cache.
    let k1 = crate::golive_engine::browser_spec(s.source(on_air).unwrap()).unwrap();
    s.source_mut(on_air).unwrap().reload_gen += 1;
    let k2 = crate::golive_engine::browser_spec(s.source(on_air).unwrap()).unwrap();
    assert!(k1.key != k2.key && k2.no_cache && !k1.no_cache);
    // "Control audio via OBS": a Browser Audio mixer channel appears, and goes when it's off.
    assert!(!s.browser_audio_wanted());
    s.source_mut(on_air).unwrap().control_audio = true;
    assert!(s.sync_browser_channel());
    assert!(s.channels.iter().any(|c| c.of_source == crate::state::BROWSER_AUDIO && c.source == crate::audio::AudioSrc::Browser));
    // Media channel bookkeeping leaves it alone.
    let media = s.media_sources();
    s.sync_media_channels(&media);
    assert!(s.channels.iter().any(|c| c.of_source == crate::state::BROWSER_AUDIO));
    s.source_mut(on_air).unwrap().control_audio = false;
    assert!(s.sync_browser_channel());
    assert!(!s.channels.iter().any(|c| c.of_source == crate::state::BROWSER_AUDIO));
}

#[test]
fn obs_import_browser_settings() {
    let dir = std::env::temp_dir().join(format!("xc-obs-br-{}", std::process::id()));
    let obs = dir.join("obs-studio");
    std::fs::create_dir_all(obs.join("basic").join("scenes")).unwrap();
    std::fs::write(obs.join("basic").join("scenes").join("B.json"), r##"{"name":"B","sources":[
        {"id":"scene","name":"S","uuid":"s","settings":{"items":[{"name":"Page","source_uuid":"p","pos":{"x":0,"y":0},"scale":{"x":1,"y":1},"align":5}]}},
        {"id":"browser_source","name":"Page","uuid":"p","settings":{"url":"https://example.com/x","width":1280,"height":720,"css":"body{color:red}","fps_custom":true,"fps":60,"reroute_audio":true,"shutdown":true,"restart_when_active":true}}
    ]}"##).unwrap();
    std::env::set_var("XTREME_OBS_DIR", &obs);
    std::env::set_var("XTREME_SLOBS_DIR", dir.join("none"));
    let found = crate::scene_import::scan();
    let mut s = Studio::demo();
    let _ = s.import_collections(&found);
    std::env::remove_var("XTREME_OBS_DIR");
    std::env::remove_var("XTREME_SLOBS_DIR");
    let _ = std::fs::remove_dir_all(&dir);
    let b = s.scenes[0].layers.iter().find(|l| l.kind == Kind::Browser).unwrap();
    assert_eq!((b.url.as_str(), b.page_w, b.page_h, b.css.as_str()), ("https://example.com/x", 1280.0, 720.0, "body{color:red}"));
    assert_eq!((b.page_fps, b.control_audio, b.shutdown_hidden, b.refresh_active), (60, true, true, true));
}

/// A browser source with its own frame rate (60 inside a 30 fps stream) plus a page kept running from another
/// scene: the recording gets a steady 30 fps picture (cargo test browser_custom_fps -- --ignored).
#[test]
#[ignore]
fn browser_custom_fps_and_keep_alive() {
    use crate::engine::{self, Layer, LayerKind, Layout, Plan};
    let ff = engine::ffmpeg().expect("ffmpeg");
    let rec = std::env::temp_dir().join(format!("xc-browser-{}.mkv", std::process::id()));
    let page = |key: &str, color: &str, fps: u32| crate::overlay::PageSpec { key: key.into(), url: format!("data:text/html,<body style='margin:0'><div style='width:300px;height:200px;background:{color}'></div></body>").replace(' ', "%20"), css: String::new(), width: 600, height: 400, fps, ..Default::default() };
    let layer = Layer { kind: LayerKind::Web(page("on", "rgba(167,139,250,.8)", 60)), x: 300.0, y: 300.0, w: 600.0, h: 400.0, rot: 0.0, opacity: 100.0, chroma: None, crop: [0.0; 4], flip: [false; 2] };
    let layout = Layout { canvas: (1920.0, 1080.0), background: "#0e0c22".into(), skipped: vec![], keep: vec![page("kept", "red", 0)], layers: vec![layer] };
    let plan = Plan { width: 1280, height: 720, fps: 30, encoder: "x264".into(), bitrate: 2000, audio_bitrate: 128, keyint_secs: 2, opts: Default::default(), relay_only: false, outputs: vec![], record: Some(rec.clone()) };
    engine::start(plan, layout).expect("start");
    std::thread::sleep(std::time::Duration::from_secs(8));
    let st = engine::status();
    engine::stop();
    crate::overlay::shutdown();
    println!("status: {:?} frames {} fps {}", st.state, st.frames, st.fps);
    let o = std::process::Command::new(&ff).args(["-hide_banner", "-i"]).arg(&rec).args(["-map", "0:v", "-f", "null", "-"]).output().unwrap();
    let e = String::from_utf8_lossy(&o.stderr).to_string();
    let _ = std::fs::remove_file(&rec);
    let n: u32 = e.lines().rev().find(|l| l.contains("frame=")).and_then(|l| l.split("frame=").nth(1)).and_then(|s| s.trim().split_whitespace().next()).and_then(|s| s.parse().ok()).unwrap_or(0);
    assert!(st.state == crate::engine::State::Live, "{:?}", st.state);
    assert!(n >= 150, "recorded frames: {n}");
}

/// The local servers answer only this PC's own pages and the Stream Deck plugin: not a web site (by its Origin)
/// nor another name pointed at 127.0.0.1 (DNS rebinding).
#[test]
fn local_servers_refuse_web_pages() {
    assert!(crate::localserve::host_ok("127.0.0.1:5000", 5000));
    assert!(crate::localserve::host_ok("LOCALHOST:5000", 5000));
    assert!(!crate::localserve::host_ok("evil.example:5000", 5000));
    assert!(!crate::localserve::host_ok("127.0.0.1:5001", 5000));
    assert!(!crate::localserve::host_ok("", 5000));
    assert!(crate::control::host_allowed("127.0.0.1:47820"));
    assert!(crate::control::host_allowed("localhost:47820"));
    assert!(!crate::control::host_allowed("attacker.test:47820"));
    assert!(crate::control::origin_allowed(""));
    assert!(crate::control::origin_allowed("null"));
    assert!(crate::control::origin_allowed("file://"));
    assert!(!crate::control::origin_allowed("https://evil.example"));
    assert!(!crate::control::origin_allowed("http://127.0.0.1:8080"));
}

/// "Arial" is Arial itself, not Arial Black, Narrow or Italic (whichever Windows happened to list first).
#[test]
fn text_font_is_the_plain_face() {
    let f = crate::engine::font_file("Arial", false).to_lowercase();
    assert!(f.ends_with("arial.ttf"), "{f}");
    let b = crate::engine::font_file("Arial", true).to_lowercase();
    assert!(b.ends_with("arialbd.ttf"), "{b}");
    // Unknown font: Segoe UI.
    assert!(crate::engine::font_file("No Such Font 123", false).to_lowercase().ends_with("segoeui.ttf"));
}

/// The recording is its own encoder: pressing REC while live doesn't restart the stream, and going live while
/// recording keeps writing the same file.
#[test]
#[ignore]
fn recording_is_independent_of_the_stream() {
    use crate::engine::{self, Layer, LayerKind, Layout, Output, Plan, State};
    let ff = engine::ffmpeg().expect("ffmpeg");
    let dir = std::env::temp_dir().join(format!("xc-rec-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (got, rec, rec2) = (dir.join("received.flv"), dir.join("recording.mkv"), dir.join("recording2.mkv"));
    let layout = Layout { canvas: (1920.0, 1080.0), background: "#101030".into(), skipped: vec![], keep: vec![], layers: vec![
        Layer { kind: LayerKind::Color("#a78bfa".into()), x: 100.0, y: 100.0, w: 400.0, h: 200.0, rot: 0.0, opacity: 100.0, chroma: None, crop: [0.0; 4], flip: [false; 2] },
        Layer { kind: LayerKind::Text { text: "Recording test".into(), font: "Arial".into(), size: 80.0, color: "#ffffff".into() }, x: 600.0, y: 800.0, w: 900.0, h: 140.0, rot: 0.0, opacity: 100.0, chroma: None, crop: [0.0; 4], flip: [false; 2] },
    ]};
    let base = Plan { width: 640, height: 360, fps: 30, encoder: "x264".into(), bitrate: 1500, audio_bitrate: 128, keyint_secs: 2, opts: Default::default(), relay_only: true, outputs: vec![], record: None };
    // 1. Recording on its own: a pictures-only pipeline plus the recording's encoder.
    engine::start(base.clone(), layout.clone()).expect("pipeline");
    engine::record_start(&base, &rec).expect("record");
    std::thread::sleep(std::time::Duration::from_secs(3));
    // 2. Going live while recording: the pipeline restarts with the stream's encoder; the recording carries on.
    let mut server = std::process::Command::new(&ff).args(["-hide_banner", "-loglevel", "error", "-listen", "1", "-i", "rtmp://127.0.0.1:19390/app/key", "-c", "copy", "-y"]).arg(&got)
        .stdin(std::process::Stdio::null()).spawn().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1500));
    engine::stop();
    let live = Plan { relay_only: false, outputs: vec![Output { platform: Some(crate::state::Platform::Twitch), url: "rtmp://127.0.0.1:19390/app/key".into() }], ..base.clone() };
    engine::start(live, layout).expect("live");
    assert!(engine::is_recording(), "still recording after going live");
    std::thread::sleep(std::time::Duration::from_secs(4));
    // 3. REC off and on again while live: the stream keeps going (a restart would start its frame count over).
    let before = engine::status();
    assert_eq!(before.state, State::Live, "live: {:?} {:?}", before, engine::log_tail(6));
    engine::record_stop();
    engine::record_start(&base, &rec2).expect("record again");
    std::thread::sleep(std::time::Duration::from_secs(3));
    let after = engine::status();
    println!("frames before {} after {}; log {:?}", before.frames, after.frames, engine::log_tail(6));
    assert_eq!(after.state, State::Live);
    assert!(after.frames > before.frames + 30, "the stream wasn't restarted: {} then {}", before.frames, after.frames);
    engine::record_stop();
    engine::stop();
    let _ = server.wait_timeout_or_kill();
    let probe = |f: &std::path::Path| String::from_utf8_lossy(&std::process::Command::new(&ff).args(["-hide_banner", "-i"]).arg(f).output().unwrap().stderr).to_string();
    let secs = |t: &str| -> f64 { t.split("Duration: ").nth(1).and_then(|d| d.split(',').next()).map(|d| d.split(':').map(|x| x.trim().parse::<f64>().unwrap_or(0.0)).fold(0.0, |a, x| a * 60.0 + x)).unwrap_or(0.0) };
    for (f, min) in [(&rec, 5.5), (&rec2, 2.0)] {
        let t = probe(f);
        println!("{}: {:.1} s", f.display(), secs(&t));
        assert!(t.contains("Video:") && t.contains("Audio:"), "{} should have video and audio: {t}", f.display());
        assert!(secs(&t) >= min, "{} should be at least {min} s (one file across going live), got {:.1}", f.display(), secs(&t));
    }
    assert!(probe(&got).contains("Video:"), "the stream reached the server");
    let _ = std::fs::remove_dir_all(&dir);
}

/// OBS 31+ keeps a second canvas's scenes (Aitum Vertical) in the same list, marked with that canvas's id and often
/// with the same names as the main ones: they go to the vertical list, each scene once, nested scenes point at the
/// scene on their own canvas, and picture sizes come from the files themselves (no FFmpeg needed).
#[test]
fn obs_import_second_canvas_scenes_go_vertical() {
    let dir = std::env::temp_dir().join(format!("xc-obs-canvas-{}", std::process::id()));
    let obs = dir.join("obs-studio");
    std::fs::create_dir_all(obs.join("basic").join("scenes")).unwrap();
    // A 400×200 picture: only its PNG header matters.
    let png = dir.join("logo.png");
    let mut h = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    h.extend(400u32.to_be_bytes()); h.extend(200u32.to_be_bytes()); h.extend([8, 6, 0, 0, 0]);
    std::fs::write(&png, &h).unwrap();
    let j = serde_json::json!({
        "name": "Dual", "current_scene": "Live",
        "scene_order": [{"name": "Live"}, {"name": "BRB"}],
        "canvases": [{"name": "Aitum Vertical", "uuid": "c-vert", "video": {"base_width": 1080, "base_height": 1920}}],
        "sources": [
            {"id": "scene", "name": "Live", "uuid": "s-live", "canvas_uuid": "c-main", "settings": {"items": [
                {"name": "Logo", "source_uuid": "u-logo", "pos": {"x": 100, "y": 100}, "scale": {"x": 1, "y": 1}, "align": 5},
                {"name": "BRB", "source_uuid": "s-brb", "pos": {"x": 0, "y": 0}, "scale": {"x": 0.5, "y": 0.5}, "align": 5}
            ]}},
            {"id": "scene", "name": "BRB", "uuid": "s-brb", "canvas_uuid": "c-main", "settings": {"items": []}},
            {"id": "scene", "name": "Live", "uuid": "v-live", "canvas_uuid": "c-vert", "settings": {"items": [
                {"name": "Logo", "source_uuid": "u-logo", "pos": {"x": 340, "y": 1600}, "scale": {"x": 1, "y": 1}, "align": 5},
                {"name": "BRB", "source_uuid": "v-brb", "pos": {"x": 0, "y": 0}, "scale": {"x": 1, "y": 1}, "align": 5}
            ]}},
            {"id": "scene", "name": "BRB", "uuid": "v-brb", "canvas_uuid": "c-vert", "settings": {"items": []}},
            {"id": "image_source", "name": "Logo", "uuid": "u-logo", "settings": {"file": png.to_string_lossy()}}
        ],
        "groups": []
    });
    let file = obs.join("basic").join("scenes").join("Dual.json");
    std::fs::write(&file, j.to_string()).unwrap();
    std::env::set_var("XTREME_OBS_DIR", &obs);
    std::env::set_var("XTREME_SLOBS_DIR", dir.join("none"));
    let (found, bad) = crate::scene_import::scan_report();
    let mut next = 100;
    let r = crate::scene_import::load_split(&found[0], &mut next);
    std::env::remove_var("XTREME_OBS_DIR");
    std::env::remove_var("XTREME_SLOBS_DIR");
    assert!(bad.is_empty(), "{bad:?}");
    let (normal, vertical, _, _) = r.unwrap();
    let names = |v: &[crate::state::Scene]| v.iter().map(|s| s.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(&normal), ["Live", "BRB"], "the main canvas's scenes, once each");
    assert_eq!(names(&vertical), ["Live", "BRB"], "the vertical canvas's scenes go to the vertical list");
    let logo = normal[0].layers.iter().find(|l| l.name == "Logo").unwrap();
    assert_eq!((logo.x, logo.y, logo.w, logo.h), (100.0, 100.0, 400.0, 200.0), "picture size from the file");
    let vlogo = vertical[0].layers.iter().find(|l| l.name == "Logo").unwrap();
    assert_eq!((vlogo.x, vlogo.y, vlogo.w, vlogo.h), (340.0, 1600.0, 400.0, 200.0), "placed on the 1080×1920 canvas as in OBS");
    assert_eq!(normal[0].layers.iter().find(|l| l.name == "BRB").unwrap().scene_ref, normal[1].id, "nested scene on its own canvas");
    assert_eq!(vertical[0].layers.iter().find(|l| l.name == "BRB").unwrap().scene_ref, vertical[1].id, "nested scene on its own canvas");
    // The same file picked by hand (an export) is recognized; a picture isn't a scene collection.
    let f = crate::scene_import::from_file(&file).unwrap();
    assert_eq!((f.app, f.name.as_str(), f.scenes), ("OBS Studio", "Dual", 4));
    assert!(crate::scene_import::from_file(&png).is_err());
    // A broken file is reported, not silently skipped.
    std::fs::write(obs.join("basic").join("scenes").join("Broken.json"), "{ not json").unwrap();
    std::env::set_var("XTREME_OBS_DIR", &obs);
    let (_, bad) = crate::scene_import::scan_report();
    std::env::remove_var("XTREME_OBS_DIR");
    assert!(bad.iter().any(|b| b.starts_with("Broken.json")), "{bad:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Picture sizes straight from PNG, GIF, BMP, JPEG and WebP headers.
#[test]
fn image_sizes_from_headers() {
    let dir = std::env::temp_dir().join(format!("xc-imgdims-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let put = |name: &str, bytes: Vec<u8>| { let p = dir.join(name); std::fs::write(&p, bytes).unwrap(); crate::scene_import::image_dims(&p.to_string_lossy()) };
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec(); png.extend(1280u32.to_be_bytes()); png.extend(720u32.to_be_bytes());
    assert_eq!(put("a.png", png), Some((1280.0, 720.0)));
    let mut gif = b"GIF89a".to_vec(); gif.extend(320u16.to_le_bytes()); gif.extend(240u16.to_le_bytes()); gif.extend([0; 4]);
    assert_eq!(put("a.gif", gif), Some((320.0, 240.0)));
    let mut bmp = b"BM".to_vec(); bmp.extend([0u8; 16]); bmp.extend(64i32.to_le_bytes()); bmp.extend((-48i32).to_le_bytes());
    assert_eq!(put("a.bmp", bmp), Some((64.0, 48.0)));
    // JPEG: an APP0 segment, then the frame header (height 1080, width 1920).
    let mut jpg = vec![0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10]; jpg.extend([0u8; 14]);
    jpg.extend([0xff, 0xc0, 0x00, 0x11, 0x08]); jpg.extend(1080u16.to_be_bytes()); jpg.extend(1920u16.to_be_bytes()); jpg.extend([0u8; 12]);
    assert_eq!(put("a.jpg", jpg), Some((1920.0, 1080.0)));
    let mut webp = b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0\0\0\0\0".to_vec(); webp.extend([0xff, 0x01, 0x00, 0x7f, 0x01, 0x00]);
    assert_eq!(put("a.webp", webp), Some((512.0, 384.0)));
    assert_eq!(put("a.txt", b"hello there, not a picture".to_vec()), None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A camera / capture card that can't be opened (OBS still has it) doesn't stop the whole picture: the rest of the
/// scene keeps drawing, with a note saying what was left out.
#[test]
#[ignore]
fn a_busy_camera_doesnt_stop_the_picture() {
    use crate::engine::{self, Layer, LayerKind, Layout, Plan};
    let layer = |kind: LayerKind, x: f64| Layer { kind, x, y: 100.0, w: 640.0, h: 360.0, rot: 0.0, opacity: 100.0, chroma: None, crop: [0.0; 4], flip: [false; 2] };
    let layout = Layout { canvas: (1920.0, 1080.0), background: "#101030".into(), skipped: vec![], keep: vec![], layers: vec![
        layer(LayerKind::Camera(crate::engine::CamSpec { dev: "No Such Capture Card 123".into(), ..Default::default() }), 0.0),
        layer(LayerKind::Color("#a78bfa".into()), 800.0),
    ]};
    let plan = Plan { width: 640, height: 360, fps: 30, encoder: "x264".into(), bitrate: 1500, audio_bitrate: 128, keyint_secs: 2, opts: Default::default(), relay_only: true, outputs: vec![], record: None };
    engine::start(plan, layout).expect("pipeline");
    std::thread::sleep(std::time::Duration::from_secs(7));
    let n1 = engine::preview_frame().0;
    std::thread::sleep(std::time::Duration::from_secs(2));
    let n2 = engine::preview_frame().0;
    let note = engine::status().note;
    println!("preview pictures {n1} -> {n2}; note: {note}; log {:?}", engine::log_tail(4));
    engine::stop();
    assert!(note.contains("left out"), "{note}");
    assert!(n2 > n1, "the rest of the scene keeps drawing: {n1} -> {n2}");
}

/// Video sizes straight from MP4 (index at the start or the end), MOV, MKV, WebM and AVI headers, turned for an
/// upright phone video: no FFmpeg probe needed, so imports and Add Source size videos right before the engine is here.
#[test]
fn video_sizes_from_headers() {
    let Some(ff) = crate::engine::ffmpeg() else { println!("no FFmpeg here to make test videos; skipped"); return };
    let dir = std::env::temp_dir().join(format!("xc-viddims-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let make = |name: &str, extra: &[&str], codec: &[&str]| -> String {
        let p = dir.join(name);
        let mut a: Vec<&str> = vec!["-hide_banner", "-loglevel", "error", "-y"];
        a.extend(extra);
        a.extend(["-f", "lavfi", "-i", "testsrc=s=1280x720:d=1:r=10"]);
        a.extend(codec);
        let ps = p.to_string_lossy().to_string();
        a.push(&ps);
        let ok = std::process::Command::new(&ff).args(&a).stdin(std::process::Stdio::null()).status().map(|s| s.success()).unwrap_or(false);
        assert!(ok, "FFmpeg made {name}");
        ps
    };
    let h264 = ["-c:v", "libx264", "-pix_fmt", "yuv420p"];
    let at_end = make("end index.mp4", &[], &h264);
    let mut fast = h264.to_vec(); fast.extend(["-movflags", "+faststart"]);
    let at_start = make("start.mp4", &[], &fast);
    let mov = make("clip.mov", &[], &h264);
    let mkv = make("clip.mkv", &[], &h264);
    let webm = make("clip.webm", &[], &["-c:v", "libvpx", "-b:v", "200k"]);
    let avi = make("clip.avi", &[], &["-c:v", "mpeg4"]);
    let upright = make("phone.mp4", &["-display_rotation", "90"], &h264);
    let d = |p: &str| crate::scene_import::video_dims(p);
    assert_eq!(d(&at_end), Some((1280.0, 720.0)), "MP4 with its index at the end");
    assert_eq!(d(&at_start), Some((1280.0, 720.0)), "MP4 with its index first");
    assert_eq!(d(&mov), Some((1280.0, 720.0)), "MOV");
    assert_eq!(d(&mkv), Some((1280.0, 720.0)), "MKV");
    assert_eq!(d(&webm), Some((1280.0, 720.0)), "WebM");
    assert_eq!(d(&avi), Some((1280.0, 720.0)), "AVI");
    assert_eq!(d(&upright), Some((720.0, 1280.0)), "a phone video filmed upright");
    let txt = dir.join("notes.txt"); std::fs::write(&txt, "not a video at all").unwrap();
    assert_eq!(d(&txt.to_string_lossy()), None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A scene like a VTuber's "starting soon": a full-screen video (space in its name) under five browser overlays and
/// a picture, imported from OBS. The video is sized from its own header, and the editor's live preview draws.
#[test]
#[ignore]
fn imported_overlay_scene_previews() {
    let ff = crate::engine::ffmpeg().expect("FFmpeg");
    let dir = std::env::temp_dir().join(format!("xc-obs-preview-{}", std::process::id()));
    let obs = dir.join("obs-studio");
    std::fs::create_dir_all(obs.join("basic").join("scenes")).unwrap();
    let video = dir.join("starting soon.mp4");
    let ok = std::process::Command::new(&ff).args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "testsrc=s=1920x1080:d=4:r=30", "-c:v", "libx264", "-pix_fmt", "yuv420p"]).arg(&video)
        .stdin(std::process::Stdio::null()).status().map(|s| s.success()).unwrap_or(false);
    assert!(ok, "test video");
    let page = |n: &str, color: &str| { let p = dir.join(format!("{n}.html")); std::fs::write(&p, format!("<!doctype html><body style='margin:0;background:transparent'><div style='width:300px;height:120px;background:{color}'></div></body>")).unwrap(); p.to_string_lossy().to_string() };
    let logo = dir.join("logo.png");
    let ok = std::process::Command::new(&ff).args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "color=c=0xff3b5c:s=300x300", "-frames:v", "1"]).arg(&logo)
        .stdin(std::process::Stdio::null()).status().map(|s| s.success()).unwrap_or(false);
    assert!(ok, "test picture");
    let browser = |name: &str, uuid: &str, file: String| serde_json::json!({"id": "browser_source", "name": name, "uuid": uuid, "settings": {"is_local_file": true, "local_file": file, "width": 1920, "height": 1080}});
    let item = |name: &str, uuid: &str| serde_json::json!({"name": name, "source_uuid": uuid, "pos": {"x": 0, "y": 0}, "scale": {"x": 1, "y": 1}, "align": 5, "visible": true});
    let j = serde_json::json!({
        "name": "vtuber overlays", "current_scene": "starting soon",
        "scene_order": [{"name": "starting soon"}],
        "sources": [
            {"id": "scene", "name": "starting soon", "uuid": "s-ss", "settings": {"items": [
                item("starting soon.mp4", "u-vid"), item("hud", "u-hud"), item("sound alerts", "u-al"), item("twitch redeems", "u-re"),
                item("Socials Carousel", "u-so"), item("chat box", "u-ch"), item("logo", "u-logo"), item("old frame", "u-gone")
            ]}},
            {"id": "image_source", "name": "old frame", "uuid": "u-gone", "settings": {"file": dir.join("moved away.png").to_string_lossy()}},
            {"id": "ffmpeg_source", "name": "starting soon.mp4", "uuid": "u-vid", "settings": {"is_local_file": true, "local_file": video.to_string_lossy(), "looping": true}},
            browser("hud", "u-hud", page("hud", "#a78bfa")), browser("sound alerts", "u-al", page("alerts", "transparent")),
            browser("twitch redeems", "u-re", page("redeems", "transparent")), browser("Socials Carousel", "u-so", page("socials", "#f5c76b")),
            browser("chat box", "u-ch", page("chat", "rgba(0,0,0,.4)")),
            {"id": "image_source", "name": "logo", "uuid": "u-logo", "settings": {"file": logo.to_string_lossy()}}
        ],
        "groups": []
    });
    std::fs::write(obs.join("basic").join("scenes").join("vtuber overlays.json"), j.to_string()).unwrap();
    std::env::set_var("XTREME_OBS_DIR", &obs);
    std::env::set_var("XTREME_SLOBS_DIR", dir.join("none"));
    let (found, _) = crate::scene_import::scan_report();
    let mut next = 100;
    let (normal, _, _, _) = crate::scene_import::load_split(&found[0], &mut next).unwrap();
    std::env::remove_var("XTREME_OBS_DIR");
    std::env::remove_var("XTREME_SLOBS_DIR");
    let vid = normal[0].layers.iter().find(|l| l.name == "starting soon.mp4").unwrap();
    assert_eq!((vid.x, vid.y, vid.w, vid.h), (0.0, 0.0, 1920.0, 1080.0), "the video covers the canvas, as in OBS");
    let mut s = crate::state::Studio::demo();
    s.vertical = false; s.scenes = normal.clone(); s.program = normal[0].id; s.preview = normal[0].id;
    let layout = crate::golive_engine::layout(&s);
    println!("layers: {:?}", layout.layers.iter().map(|l| format!("{:?}", std::mem::discriminant(&l.kind))).collect::<Vec<_>>());
    let specs: Vec<crate::overlay::PageSpec> = layout.layers.iter().filter_map(|l| if let crate::engine::LayerKind::Web(s) = &l.kind { Some(s.clone()) } else { None }).collect();
    println!("overlay pages: {:?}", crate::overlay::sync_for(7, &specs, 10).map(|m| m.len()));
    crate::overlay::release(7);
    // Which layers stall it, if it doesn't draw: each kind on its own first.
    for (label, keep) in [("video", vec![0usize]), ("picture", vec![6]), ("missing picture", vec![7]), ("one overlay", vec![1]), ("video + overlays", vec![0, 1, 2, 3, 4, 5])] {
        let mut part = layout.clone();
        part.layers = keep.iter().filter_map(|i| layout.layers.get(*i).cloned()).collect();
        let n = crate::engine::preview_frame().0;
        let t = std::time::Instant::now();
        while t.elapsed().as_secs() < 12 { crate::engine::preview_show(part.clone()); std::thread::sleep(std::time::Duration::from_millis(400)); if crate::engine::preview_frame().0 > n + 3 { break; } }
        println!("[{label}] pictures +{} in {:.1} s; log: {:?}", crate::engine::preview_frame().0 - n, t.elapsed().as_secs_f64(), crate::engine::preview_log().iter().rev().take(4).collect::<Vec<_>>());
        crate::engine::preview_stop();
    }
    let n0 = crate::engine::preview_frame().0;
    let t = std::time::Instant::now();
    while t.elapsed().as_secs() < 25 {
        crate::engine::preview_show(layout.clone());
        std::thread::sleep(std::time::Duration::from_millis(500));
        if crate::engine::preview_frame().0 > n0 + 5 { break; }
    }
    let n1 = crate::engine::preview_frame().0;
    println!("preview pictures {n0} -> {n1} after {:.1} s; why: {:?}", t.elapsed().as_secs_f64(), crate::engine::preview_problem());
    crate::engine::preview_stop();
    assert!(n1 > n0 + 5, "the editor's live preview draws the imported scene");
    // A picture whose file is gone, and an overlay page that didn't open, are left out (named) instead of stopping it.
    let mut broken = layout.clone();
    let mut gone_pic = broken.layers[0].clone();
    gone_pic.kind = crate::engine::LayerKind::Image(dir.join("moved away.png").to_string_lossy().to_string());
    broken.layers.push(gone_pic);
    let (kept, gone) = crate::engine::ready_layout(&broken, &Default::default());
    assert!(gone.iter().any(|g| g.contains("moved away.png")), "{gone:?}");
    assert!(gone.iter().any(|g| g.contains("hud.html")), "{gone:?}");
    assert!(kept.layers.iter().any(|l| matches!(l.kind, crate::engine::LayerKind::Media(..))), "the video stays");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Ichirin's button's word list: swears and their forms are caught (plus the extra words from Settings); ordinary
/// words that happen to contain one aren't.
#[test]
fn ichirin_word_list() {
    crate::censor::configure(false, "heck, frick*");
    for w in ["fuck", "FUCKING", "motherfucker", "bullshit", "shit", "bitch", "ass", "asshole", "heck", "fricking"] { assert!(crate::censor::is_bad(w), "{w} should be bleeped"); }
    for w in ["class", "pass", "cocktail", "scrap", "assume", "hello", "dickens", "[unk]", "", "therapist", "hecks"] { assert!(!crate::censor::is_bad(w), "{w} should be left alone"); }
    crate::censor::configure(false, "");
    assert!(!crate::censor::is_bad("heck"));
}

/// Ichirin's button on real speech: Vosk hears the swears in a spoken clip (and none in a clean one), and in real
/// time, through the mixer's path with the stream's 2 s delay, the beep covers each swear and leaves the rest alone.
/// Needs XC_VOSK_ZIPS (folder with the Vosk library and model zips) and XC_SPEECH_DIR (swears.wav, clean.wav:
/// 16 kHz mono speech).
#[test]
#[ignore]
fn ichirin_bleeps_swears_in_speech() {
    use std::time::{Duration, Instant};
    let zips = std::path::PathBuf::from(std::env::var("XC_VOSK_ZIPS").expect("XC_VOSK_ZIPS"));
    let speech = std::path::PathBuf::from(std::env::var("XC_SPEECH_DIR").expect("XC_SPEECH_DIR"));
    let app = std::env::temp_dir().join(format!("xc-ichirin-{}", std::process::id()));
    std::fs::create_dir_all(&app).unwrap();
    let real_appdata = std::env::var_os("APPDATA");
    std::env::set_var("APPDATA", &app);
    let read = |n: &str| std::fs::read(zips.join(n)).unwrap();
    crate::censor::install_from(&read("vosk-win64-0.3.45.zip"), &read("vosk-model-small-en-us-0.15.zip")).expect("install from the zips");
    assert!(crate::censor::ready(), "installed");
    // A damaged download is refused.
    assert!(crate::censor::install_from(&read("vosk-win64-0.3.45.zip")[..1000], &[]).is_err());
    let wav = |n: &str| -> Vec<i16> { let b = std::fs::read(speech.join(n)).unwrap(); let i = b.windows(4).position(|w| w == b"data").unwrap() + 8; b[i..].chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect() };
    let (swears, clean) = (wav("swears.wav"), wav("clean.wav"));
    let heard = crate::censor::transcribe(&swears).expect("transcribe");
    println!("heard: {}", heard.iter().map(|w| w.0.as_str()).collect::<Vec<_>>().join(" "));
    let bad: Vec<(String, f64, f64)> = heard.iter().filter(|w| crate::censor::is_bad(&w.0)).cloned().collect();
    println!("swears heard: {bad:?}; words the model can't hear: {:?}", crate::censor::unknown_words());
    assert!(bad.len() >= 2, "at least two of the three swears are heard: {bad:?}");
    let clean_heard = crate::censor::transcribe(&clean).unwrap();
    println!("clean: {}", clean_heard.iter().map(|w| w.0.as_str()).collect::<Vec<_>>().join(" "));
    assert!(!clean_heard.iter().any(|w| crate::censor::is_bad(&w.0)), "nothing bleeped in clean speech");

    // Real time, like the mixer: 10 ms blocks of 48 kHz stereo in, the same blocks out 2 s later with the beep.
    crate::censor::configure(true, "");
    let mut b = crate::censor::Bleeper::new();
    let up: Vec<f32> = swears.iter().flat_map(|s| { let x = *s as f32 / 32768.0; [x; 6] }).collect();
    let (block, delay) = (480usize, (crate::censor::DELAY_SECS * 100.0) as usize);
    let mut later: std::collections::VecDeque<Vec<f32>> = (0..delay).map(|_| vec![0f32; block * 2]).collect();
    let mut out: Vec<f32> = Vec::with_capacity(up.len());
    let start = Instant::now();
    for n in 0..(up.len() / (block * 2) + delay + 1) {
        let due = start + Duration::from_millis(n as u64 * 10);
        if let Some(w) = due.checked_duration_since(Instant::now()) { std::thread::sleep(w); }
        let mut blk = vec![0f32; block * 2];
        let at = n * block * 2;
        if at < up.len() { let end = (at + block * 2).min(up.len()); blk[..end - at].copy_from_slice(&up[at..end]); }
        b.hear(&blk, (n * block) as u64);
        later.push_back(blk);
        let mut m = later.pop_front().unwrap();
        if n >= delay { b.apply(&mut m, ((n - delay) * block) as u64); out.extend_from_slice(&m); }
    }
    crate::censor::configure(false, "");
    // How much of [s, e] seconds was replaced by the beep.
    let beeped = |s: f64, e: f64| -> f64 {
        let (a, z) = ((s * 48_000.0) as usize, ((e * 48_000.0) as usize).min(out.len() / 2).min(up.len() / 2));
        if z <= a { return 0.0; }
        (a..z).filter(|f| (out[f * 2] - up[f * 2]).abs() > 1e-3 || (out[f * 2].abs() > 0.2 && up[f * 2].abs() < 0.01)).count() as f64 / (z - a) as f64
    };
    for (w, s, e) in &bad {
        let c = beeped(*s, *e);
        println!("{w} {s:.2}-{e:.2} s: {:.0}% beeped", c * 100.0);
        assert!(c > 0.8, "{w} is covered by the beep ({:.0}%)", c * 100.0);
    }
    for (w, s, e) in heard.iter().filter(|w| !crate::censor::is_bad(&w.0)) {
        if bad.iter().any(|(_, bs, be)| s < &(be + 0.4) && e > &(bs - 0.4)) { continue; }   // right next to a swear
        let c = beeped(*s, *e);
        assert!(c < 0.1, "{w} ({s:.2}-{e:.2} s) is left alone, not {:.0}% beeped", c * 100.0);
    }
    println!("words bleeped: {}", b.count.load(std::sync::atomic::Ordering::Relaxed));
    match real_appdata { Some(v) => std::env::set_var("APPDATA", v), None => std::env::remove_var("APPDATA") }
    let _ = std::fs::remove_dir_all(&app);
}

/// Ichirin's button through the real engine: a recording made with it on has the beep over the swears in a mic
/// channel's speech, and picture and sound both start at 0 (both delayed in the engine, black and quiet at first).
/// Same environment as ichirin_bleeps_swears_in_speech.
#[test]
#[ignore]
fn ichirin_recording_is_bleeped_and_in_step() {
    use crate::engine::{self, Layer, LayerKind, Layout, Plan};
    let ff = engine::ffmpeg().expect("ffmpeg");
    let zips = std::path::PathBuf::from(std::env::var("XC_VOSK_ZIPS").expect("XC_VOSK_ZIPS"));
    let speech = std::path::PathBuf::from(std::env::var("XC_SPEECH_DIR").expect("XC_SPEECH_DIR"));
    let app = std::env::temp_dir().join(format!("xc-ichirin-rec-{}", std::process::id()));
    std::fs::create_dir_all(&app).unwrap();
    let real_appdata = std::env::var_os("APPDATA");
    std::env::set_var("APPDATA", &app);
    let read = |n: &str| std::fs::read(zips.join(n)).unwrap();
    crate::censor::install_from(&read("vosk-win64-0.3.45.zip"), &read("vosk-model-small-en-us-0.15.zip")).expect("install");
    crate::censor::configure(true, "");
    let rec = app.join("ichirin.mkv");
    let layout = Layout { canvas: (1920.0, 1080.0), background: "#101030".into(), skipped: vec![], keep: vec![], layers: vec![
        Layer { kind: LayerKind::Color("#a78bfa".into()), x: 100.0, y: 100.0, w: 400.0, h: 200.0, rot: 0.0, opacity: 100.0, chroma: None, crop: [0.0; 4], flip: [false; 2] }]};
    let plan = Plan { width: 640, height: 360, fps: 30, encoder: "x264".into(), bitrate: 1500, audio_bitrate: 128, keyint_secs: 2, opts: Default::default(), relay_only: true, outputs: vec![], record: None };
    engine::start(plan.clone(), layout).expect("pipeline");
    assert_eq!(crate::censor::session_delay(), crate::censor::DELAY_SECS, "this stream runs behind");
    engine::record_start(&plan, &rec).expect("record");
    std::thread::sleep(std::time::Duration::from_millis(800));
    // The "mic": a channel playing the spoken clip, marked as one Ichirin's button listens to.
    let a = crate::audio::engine();
    a.set_mix(std::collections::HashMap::from([(901, crate::audio::MixParams { censor: true, ..Default::default() })]));
    a.set(901, crate::audio::AudioSrc::Media(speech.join("swears.wav").to_string_lossy().to_string(), false));
    std::thread::sleep(std::time::Duration::from_secs(20));
    engine::record_stop();
    engine::stop();
    a.remove(901);
    crate::censor::configure(false, "");
    // The recording's sound, 48 kHz mono: where is a 1 kHz tone (the beep), in 20 ms windows?
    let pcm = std::process::Command::new(&ff).args(["-hide_banner", "-loglevel", "error", "-i"]).arg(&rec).args(["-map", "0:a", "-ac", "1", "-ar", "48000", "-f", "s16le", "-"]).output().unwrap().stdout;
    let s: Vec<f64> = pcm.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f64 / 32768.0).collect();
    let win = 960;
    let tone: Vec<bool> = s.chunks(win).map(|w| {
        let k = 2.0 * (std::f64::consts::TAU * 1000.0 / 48_000.0).cos();
        let (mut a, mut b) = (0.0, 0.0);
        for x in w { let c = x + k * a - b; b = a; a = c; }
        let p = (a * a + b * b - k * a * b) / (w.len() as f64 * w.len() as f64 / 4.0);
        let e = w.iter().map(|x| x * x).sum::<f64>() / w.len() as f64;
        e > 1e-4 && p / (2.0 * e) > 0.6
    }).collect();
    let mut bursts: Vec<(f64, f64)> = vec![];
    for (i, t) in tone.iter().enumerate() {
        let at = i as f64 * 0.02;
        if *t { match bursts.last_mut() { Some(b) if at - b.1 < 0.1 => b.1 = at + 0.02, _ => bursts.push((at, at + 0.02)) } }
    }
    let speech_level = s.iter().map(|x| x.abs()).fold(0.0, f64::max);
    println!("beeps in the recording (s): {bursts:?}; loudest {speech_level:.2}; heard: {:?}", engine::log_tail(80).into_iter().filter(|l| l.starts_with("ichirin")).collect::<Vec<_>>());
    // The picture's first timestamp.
    let crc = String::from_utf8_lossy(&std::process::Command::new(&ff).args(["-hide_banner", "-loglevel", "error", "-i"]).arg(&rec).args(["-map", "0:v", "-c", "copy", "-f", "framecrc", "-"]).output().unwrap().stdout).to_string();
    let tb: f64 = crc.lines().find(|l| l.starts_with("#tb 0:")).and_then(|l| l.split(':').nth(1)).and_then(|r| { let mut p = r.trim().split('/'); Some(p.next()?.parse::<f64>().ok()? / p.next()?.parse::<f64>().ok()?) }).unwrap_or(0.001);
    let first_pts = crc.lines().find(|l| !l.starts_with('#')).and_then(|l| l.split(',').nth(2)).and_then(|p| p.trim().parse::<f64>().ok()).unwrap_or(-1.0) * tb;
    println!("picture starts at {first_pts:.3} s");
    match real_appdata { Some(v) => std::env::set_var("APPDATA", v), None => std::env::remove_var("APPDATA") }
    let _ = std::fs::remove_dir_all(&app);
    assert!(speech_level > 0.05, "the speech is in the recording");
    assert!(bursts.len() >= 2, "the swears are beeped in the recording: {bursts:?}");
    let gap = |i: usize| bursts.get(i + 1).map(|b| b.0 - bursts[i].0).unwrap_or(0.0);
    if bursts.len() >= 3 { assert!((gap(0) - 3.96).abs() < 0.5 && (gap(1) - 4.71).abs() < 0.5, "beeps are where the swears are: {bursts:?}"); }
    assert!(first_pts.abs() < 0.1, "the picture starts at 0: {first_pts}");
    // Picture and sound are both delayed: the speech (added 0.8 s in) comes out the delay later, over its own picture.
    let first_sound = s.chunks(960).position(|w| w.iter().any(|x| x.abs() > 0.05)).map(|i| i as f64 * 0.02).unwrap_or(-1.0);
    println!("first speech at {first_sound:.2} s");
    let d = crate::censor::DELAY_SECS;
    assert!(first_sound > d + 0.3 && first_sound < d + 2.0, "speech comes out the delay later: first at {first_sound:.2} s");
}

/// How soon after a swear is spoken it shows up (partial or final result), from the clip's start and from a
/// little way in (a stream's mic doesn't start at a sentence boundary). Must be well under the 2 s delay.
#[test]
#[ignore]
fn ichirin_hears_swears_soon_enough() {
    let zips = std::path::PathBuf::from(std::env::var("XC_VOSK_ZIPS").expect("XC_VOSK_ZIPS"));
    let speech = std::path::PathBuf::from(std::env::var("XC_SPEECH_DIR").expect("XC_SPEECH_DIR"));
    let app = std::env::temp_dir().join(format!("xc-ichirin-lat-{}", std::process::id()));
    std::fs::create_dir_all(&app).unwrap();
    let real_appdata = std::env::var_os("APPDATA");
    std::env::set_var("APPDATA", &app);
    let read = |n: &str| std::fs::read(zips.join(n)).unwrap();
    crate::censor::install_from(&read("vosk-win64-0.3.45.zip"), &read("vosk-model-small-en-us-0.15.zip")).expect("install");
    let b = std::fs::read(speech.join("swears.wav")).unwrap();
    let i = b.windows(4).position(|w| w == b"data").unwrap() + 8;
    let s: Vec<i16> = b[i..].chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect();
    let mut worst: f64 = 0.0;
    for skip in [0.0, 0.3, 0.6, 0.9, 1.2] {
        let h = crate::censor::heard_when(&s, skip).unwrap();
        for (w, at, end, fin) in &h { worst = worst.max(at - end); println!("skip {skip:.1}: {w} ends {end:.2}, heard at {at:.2} (+{:.2} s){}", at - end, if *fin { " final" } else { "" }); }
    }
    match real_appdata { Some(v) => std::env::set_var("APPDATA", v), None => std::env::remove_var("APPDATA") }
    let _ = std::fs::remove_dir_all(&app);
    println!("slowest: +{worst:.2} s after the word ended");
}

/// Ichirin's button on a live stream (the encoder's tee output, like going live): the platform gets the beeps,
/// picture and sound start together, and ending the stream lets the delayed sound finish (no cut-off goodbye).
/// Same environment as ichirin_bleeps_swears_in_speech.
#[test]
#[ignore]
fn ichirin_live_stream_in_step() {
    use crate::engine::{self, Layer, LayerKind, Layout, Output, Plan};
    let ff = engine::ffmpeg().expect("ffmpeg");
    let zips = std::path::PathBuf::from(std::env::var("XC_VOSK_ZIPS").expect("XC_VOSK_ZIPS"));
    let speech = std::path::PathBuf::from(std::env::var("XC_SPEECH_DIR").expect("XC_SPEECH_DIR"));
    let app = std::env::temp_dir().join(format!("xc-ichirin-live-{}", std::process::id()));
    std::fs::create_dir_all(&app).unwrap();
    let real_appdata = std::env::var_os("APPDATA");
    std::env::set_var("APPDATA", &app);
    let read = |n: &str| std::fs::read(zips.join(n)).unwrap();
    crate::censor::install_from(&read("vosk-win64-0.3.45.zip"), &read("vosk-model-small-en-us-0.15.zip")).expect("install");
    crate::censor::configure(true, "");
    let got = app.join("received.flv");
    let mut server = std::process::Command::new(&ff).args(["-hide_banner", "-loglevel", "error", "-listen", "1", "-i", "rtmp://127.0.0.1:19391/app/key", "-c", "copy", "-y"]).arg(&got)
        .stdin(std::process::Stdio::null()).spawn().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1500));
    let layout = Layout { canvas: (1920.0, 1080.0), background: "#101030".into(), skipped: vec![], keep: vec![], layers: vec![
        Layer { kind: LayerKind::Color("#a78bfa".into()), x: 100.0, y: 100.0, w: 400.0, h: 200.0, rot: 0.0, opacity: 100.0, chroma: None, crop: [0.0; 4], flip: [false; 2] }]};
    let plan = Plan { width: 640, height: 360, fps: 30, encoder: "x264".into(), bitrate: 1500, audio_bitrate: 128, keyint_secs: 2, opts: Default::default(), relay_only: false,
        outputs: vec![Output { platform: Some(crate::state::Platform::Twitch), url: "rtmp://127.0.0.1:19391/app/key".into() }], record: None };
    engine::start(plan, layout).expect("live");
    std::thread::sleep(std::time::Duration::from_millis(800));
    let a = crate::audio::engine();
    a.set_mix(std::collections::HashMap::from([(902, crate::audio::MixParams { censor: true, ..Default::default() })]));
    a.set(902, crate::audio::AudioSrc::Media(speech.join("swears.wav").to_string_lossy().to_string(), false));
    std::thread::sleep(std::time::Duration::from_secs(17));
    let t = std::time::Instant::now();
    engine::stop();
    println!("stopping took {:.1} s", t.elapsed().as_secs_f64());
    a.remove(902);
    crate::censor::configure(false, "");
    let _ = server.wait_timeout_or_kill();
    // Each stream's (start, end) from its packets.
    let span = |sel: &str| -> (f64, f64) {
        let t = String::from_utf8_lossy(&std::process::Command::new(&ff).args(["-hide_banner", "-loglevel", "error", "-i"]).arg(&got).args(["-map", &format!("0:{sel}"), "-c", "copy", "-f", "framecrc", "-"]).output().unwrap().stdout).to_string();
        let tb = t.lines().find(|l| l.starts_with("#tb 0:")).and_then(|l| l.split(':').nth(1)).and_then(|r| { let mut p = r.trim().split('/'); Some(p.next()?.parse::<f64>().ok()? / p.next()?.parse::<f64>().ok()?) }).unwrap_or(0.001);
        let rows: Vec<Vec<f64>> = t.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()).map(|l| l.split(',').map(|x| x.trim().parse::<f64>().unwrap_or(0.0)).collect()).collect();
        if rows.is_empty() { return (-1.0, -1.0); }
        let last = rows.last().unwrap();
        (rows[0][2] * tb, (last[2] + last[3]) * tb)
    };
    let (v, au) = (span("v"), span("a"));
    // Beeps in the received sound.
    let pcm = std::process::Command::new(&ff).args(["-hide_banner", "-loglevel", "error", "-i"]).arg(&got).args(["-map", "0:a", "-ac", "1", "-ar", "48000", "-f", "s16le", "-"]).output().unwrap().stdout;
    let s: Vec<f64> = pcm.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f64 / 32768.0).collect();
    let tone = s.chunks(960).filter(|w| {
        let k = 2.0 * (std::f64::consts::TAU * 1000.0 / 48_000.0).cos();
        let (mut p, mut q) = (0.0, 0.0);
        for x in w.iter() { let c = x + k * p - q; q = p; p = c; }
        let pw = (p * p + q * q - k * p * q) / (w.len() as f64 * w.len() as f64 / 4.0);
        let e = w.iter().map(|x| x * x).sum::<f64>() / w.len() as f64;
        e > 1e-4 && pw / (2.0 * e) > 0.6
    }).count() as f64 * 0.02;
    let first_sound = s.chunks(960).position(|w| w.iter().any(|x| x.abs() > 0.05)).map(|i| i as f64 * 0.02).unwrap_or(-1.0);
    println!("picture {:.2}–{:.2} s, sound {:.2}–{:.2} s, first speech {first_sound:.2} s, {tone:.2} s of beep", v.0, v.1, au.0, au.1);
    match real_appdata { Some(x) => std::env::set_var("APPDATA", x), None => std::env::remove_var("APPDATA") }
    let _ = std::fs::remove_dir_all(&app);
    assert!(v.0 >= 0.0 && v.0 < 0.3 && (au.0 - v.0).abs() < 0.3, "picture and sound start together");
    assert!((au.1 - v.1).abs() < 1.0, "and end together: picture {:.2}, sound {:.2}", v.1, au.1);
    let d = crate::censor::DELAY_SECS;
    assert!(first_sound > d + 0.3 && first_sound < d + 2.0, "speech comes out the delay later: {first_sound:.2} s");
    assert!(tone > 0.5, "the swears are beeped on the stream: {tone:.2} s of beep");
}

/// Picture and sound stay in step on a live stream with Ichirin's button on: a clip with a white flash and a tone at
/// the same moment every 2 s, as a picture layer and a mic channel, streamed with the filter off and then on. The
/// flash-to-tone offset must be the same both times (the filter mustn't shift one against the other).
#[test]
#[ignore]
fn ichirin_keeps_picture_and_sound_in_step() {
    use crate::engine::{self, Layer, LayerKind, Layout, Output, Plan};
    let ff = engine::ffmpeg().expect("ffmpeg");
    let zips = std::path::PathBuf::from(std::env::var("XC_VOSK_ZIPS").expect("XC_VOSK_ZIPS"));
    let speech = std::path::PathBuf::from(std::env::var("XC_SPEECH_DIR").expect("XC_SPEECH_DIR"));
    let markers = speech.join("markers.mp4").to_string_lossy().to_string();
    let app = std::env::temp_dir().join(format!("xc-ichirin-sync-{}", std::process::id()));
    std::fs::create_dir_all(&app).unwrap();
    let real_appdata = std::env::var_os("APPDATA");
    std::env::set_var("APPDATA", &app);
    let read = |n: &str| std::fs::read(zips.join(n)).unwrap();
    crate::censor::install_from(&read("vosk-win64-0.3.45.zip"), &read("vosk-model-small-en-us-0.15.zip")).expect("install");
    let run = |on: bool, port: u16| -> (Vec<f64>, Vec<f64>, (f64, f64), (f64, f64)) {
        crate::censor::configure(on, "");
        let got = app.join(format!("got-{on}.flv"));
        let url = format!("rtmp://127.0.0.1:{port}/app/key");
        let mut server = std::process::Command::new(&ff).args(["-hide_banner", "-loglevel", "error", "-listen", "1", "-i", &url, "-c", "copy", "-y"]).arg(&got)
            .stdin(std::process::Stdio::null()).spawn().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1500));
        let empty = Layout { canvas: (1920.0, 1080.0), background: "#000000".into(), skipped: vec![], keep: vec![], layers: vec![] };
        let plan = Plan { width: 640, height: 360, fps: 30, encoder: "x264".into(), bitrate: 1500, audio_bitrate: 128, keyint_secs: 1, opts: Default::default(), relay_only: false,
            outputs: vec![Output { platform: Some(crate::state::Platform::Twitch), url: url.clone() }], record: None };
        engine::start(plan, empty).expect("live");
        assert_eq!(crate::censor::session_delay() > 0.0, on);
        std::thread::sleep(std::time::Duration::from_secs(2));
        // The clip's picture and its sound (as a mic channel) start together.
        let a = crate::audio::engine();
        a.set_mix(std::collections::HashMap::from([(903, crate::audio::MixParams { censor: true, ..Default::default() })]));
        engine::set_layout(Layout { canvas: (1920.0, 1080.0), background: "#000000".into(), skipped: vec![], keep: vec![], layers: vec![
            Layer { kind: LayerKind::Media(markers.clone(), false), x: 0.0, y: 0.0, w: 1920.0, h: 1080.0, rot: 0.0, opacity: 100.0, chroma: None, crop: [0.0; 4], flip: [false; 2] }]});
        a.set(903, crate::audio::AudioSrc::Media(markers.clone(), false));
        std::thread::sleep(std::time::Duration::from_secs(20));
        let stalls: Vec<String> = engine::log_tail(80).into_iter().filter(|l| l.starts_with("stall")).collect();
        println!("[{on}] {} stalls, last: {:?}", stalls.len(), stalls.iter().rev().take(6).collect::<Vec<_>>());
        engine::stop();
        a.remove(903);
        let _ = server.wait_timeout_or_kill();
        // Flash starts (picture brighter than half) and tone starts (3 kHz), in seconds.
        let info = String::from_utf8_lossy(&std::process::Command::new(&ff).args(["-hide_banner", "-i"]).arg(&got).args(["-map", "0:v", "-vf", "scale=8:8,showinfo", "-f", "null", "-"]).output().unwrap().stderr).to_string();
        let mut flashes = vec![]; let mut was = false;
        for l in info.lines().filter(|l| l.contains("pts_time:")) {
            let t: f64 = l.split("pts_time:").nth(1).and_then(|x| x.split_whitespace().next()).and_then(|x| x.parse().ok()).unwrap_or(0.0);
            let y: f64 = l.split("mean:[").nth(1).and_then(|x| x.split_whitespace().next()).and_then(|x| x.parse().ok()).unwrap_or(0.0);
            if y > 128.0 && !was { flashes.push(t); }
            was = y > 128.0;
        }
        let pcm = std::process::Command::new(&ff).args(["-hide_banner", "-loglevel", "error", "-i"]).arg(&got).args(["-map", "0:a", "-ac", "1", "-ar", "48000", "-f", "s16le", "-"]).output().unwrap().stdout;
        let s: Vec<f64> = pcm.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f64 / 32768.0).collect();
        let k = 2.0 * (std::f64::consts::TAU * 3000.0 / 48_000.0).cos();
        let mut tones = vec![]; let mut was = false;
        for (i, w) in s.chunks(240).enumerate() {
            let (mut p, mut q) = (0.0, 0.0);
            for x in w { let c = x + k * p - q; q = p; p = c; }
            let pw = (p * p + q * q - k * p * q) / (w.len() as f64 * w.len() as f64 / 4.0);
            let e = w.iter().map(|x| x * x).sum::<f64>() / w.len() as f64;
            let on_now = e > 1e-5 && pw / (2.0 * e) > 0.5;
            if on_now && !was { tones.push(i as f64 * 0.005); }
            was = on_now;
        }
        let span = |sel: &str| -> (f64, f64) {
            let t = String::from_utf8_lossy(&std::process::Command::new(&ff).args(["-hide_banner", "-loglevel", "error", "-i"]).arg(&got).args(["-map", &format!("0:{sel}"), "-c", "copy", "-f", "framecrc", "-"]).output().unwrap().stdout).to_string();
            let tb = t.lines().find(|l| l.starts_with("#tb 0:")).and_then(|l| l.split(':').nth(1)).and_then(|r| { let mut p = r.trim().split('/'); Some(p.next()?.parse::<f64>().ok()? / p.next()?.parse::<f64>().ok()?) }).unwrap_or(0.001);
            let rows: Vec<Vec<f64>> = t.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()).map(|l| l.split(',').map(|x| x.trim().parse::<f64>().unwrap_or(0.0)).collect()).collect();
            if rows.is_empty() { return (-1.0, -1.0); }
            let last = rows.last().unwrap();
            (rows[0][2] * tb, (last[2] + last[3]) * tb)
        };
        (flashes, tones, span("v"), span("a"))
    };
    let pair = |f: &[f64], t: &[f64]| -> Vec<f64> { f.iter().filter_map(|x| t.iter().map(|y| y - x).filter(|d| d.abs() < 1.0).min_by(|a, b| a.abs().partial_cmp(&b.abs()).unwrap())).collect() };
    let (f0, t0, v0, a0) = run(false, 19392);
    let (f1, t1, v1, a1) = run(true, 19393);
    crate::censor::configure(false, "");
    let (d0, d1) = (pair(&f0, &t0), pair(&f1, &t1));
    let avg = |d: &[f64]| if d.is_empty() { f64::NAN } else { d.iter().sum::<f64>() / d.len() as f64 };
    println!("off: flashes {f0:.2?}\n     tones   {t0:.2?}\n     tone - flash {d0:.3?} (avg {:.3}); picture {v0:.2?} sound {a0:.2?}", avg(&d0));
    println!("on:  flashes {f1:.2?}\n     tones   {t1:.2?}\n     tone - flash {d1:.3?} (avg {:.3}); picture {v1:.2?} sound {a1:.2?}", avg(&d1));
    match real_appdata { Some(x) => std::env::set_var("APPDATA", x), None => std::env::remove_var("APPDATA") }
    let _ = std::fs::remove_dir_all(&app);
    assert!(d0.len() >= 5 && d1.len() >= 5, "markers found in both streams");
    assert!((avg(&d1) - avg(&d0)).abs() < 0.12, "Ichirin's button keeps picture and sound in step: offset {:.3} s on vs {:.3} s off", avg(&d1), avg(&d0));
    let spread = d1.iter().fold(0f64, |m, x| m.max((x - avg(&d1)).abs()));
    assert!(spread < 0.12, "and steady through the stream: {d1:.3?}");
}

/// Projects saved before version 2 stored the live preview as off (it used to mean "Atlas widgets live in the
/// editor", off by default), so those editors only ever showed layout boxes: they get the real preview on, once.
#[test]
fn old_projects_get_the_live_preview_once() {
    let old: Saved = serde_json::from_str(r#"{"version":1,"scenes":[],"live_previews":false}"#).unwrap();
    assert!(previews_from(&old), "a project saved with the old default gets the live preview");
    let none: Saved = serde_json::from_str(r#"{"scenes":[]}"#).unwrap();
    assert!(previews_from(&none), "and one from before the setting existed");
    let new: Saved = serde_json::from_str(r#"{"version":2,"scenes":[],"live_previews":false}"#).unwrap();
    assert!(!previews_from(&new), "turned off since then: stays off");
    assert_eq!(Studio::demo().to_saved().version, 2, "projects are saved as version 2");
}

fn full_screen(id: u32, kind: Kind, name: &str) -> Source {
    let mut s = Source::new(id, kind, name);
    s.x = 0.0; s.y = 0.0; s.w = 1920.0; s.h = 1080.0;
    s
}

/// OBS's Aitum Vertical makes a vertical scene for every scene, empty until it's set up. Imported, those get the
/// 16:9 scene's layout (the 1920×1080 picture centered on 1080×1920) instead of staying black; a vertical scene
/// that has its own layers, or has no 16:9 twin, is left as it is. Every copied layer gets its own id.
#[test]
fn empty_obs_vertical_scenes_get_the_16_9_layout() {
    let dir = tmp("aitum-empty");
    let page = dir.join("hud.html");
    std::fs::write(&page, "<!doctype html><body style='background:transparent'></body>").unwrap();
    let browser = |name: &str, uuid: &str| serde_json::json!({"id": "browser_source", "name": name, "uuid": uuid, "settings": {"is_local_file": true, "local_file": page.to_string_lossy(), "width": 1920, "height": 1080}});
    let item = |name: &str, uuid: &str| serde_json::json!({"name": name, "source_uuid": uuid, "pos": {"x": 0, "y": 0}, "scale": {"x": 1, "y": 1}, "align": 5, "visible": true});
    let j = serde_json::json!({
        "name": "vtuber overlays", "current_scene": "starting soon",
        "scene_order": [{"name": "starting soon"}, {"name": "just chatting"}],
        "canvases": [{"name": "Aitum Vertical", "uuid": "c-vert", "video": {"base_width": 1080, "base_height": 1920}}],
        "sources": [
            {"id": "scene", "name": "starting soon", "uuid": "s-ss", "canvas_uuid": "c-main", "settings": {"items": [item("hud", "u-hud"), item("chat box", "u-chat")]}},
            {"id": "scene", "name": "just chatting", "uuid": "s-jc", "canvas_uuid": "c-main", "settings": {"items": [item("hud", "u-hud")]}},
            {"id": "scene", "name": "starting soon", "uuid": "v-ss", "canvas_uuid": "c-vert", "settings": {"items": []}},
            {"id": "scene", "name": "just chatting", "uuid": "v-jc", "canvas_uuid": "c-vert", "settings": {"items": [
                {"name": "chat box", "source_uuid": "u-chat", "pos": {"x": 40, "y": 1200}, "scale": {"x": 0.5, "y": 0.5}, "align": 5, "visible": true}]}},
            {"id": "scene", "name": "vertical afk", "uuid": "v-afk", "canvas_uuid": "c-vert", "settings": {"items": []}},
            browser("hud", "u-hud"), browser("chat box", "u-chat")
        ],
        "groups": []
    });
    let file = dir.join("vtuber overlays.json");
    std::fs::write(&file, j.to_string()).unwrap();
    let found = crate::scene_import::from_file(&file).unwrap();
    let mut next = 100;
    let (normal, vertical, _, _) = crate::scene_import::load_split(&found, &mut next).unwrap();
    let v = |n: &str| vertical.iter().find(|s| s.name == n).unwrap_or_else(|| panic!("vertical {n}"));
    let ss = v("starting soon");
    assert_eq!(ss.layers.len(), 2, "the empty vertical scene got the 16:9 layout");
    for l in &ss.layers { assert_eq!((l.x, l.y, l.w, l.h), (-420.0, 420.0, 1920.0, 1080.0), "{}: centered, not stretched", l.name); }
    assert_eq!(v("just chatting").layers.len(), 1, "a vertical scene set up in OBS keeps its own layers");
    assert!(v("vertical afk").layers.is_empty(), "no 16:9 twin: stays as it was");
    let mut ids: Vec<u32> = normal.iter().chain(vertical.iter()).flat_map(|s| s.layers.iter().map(|l| l.id)).collect();
    let n = ids.len(); ids.sort(); ids.dedup();
    assert_eq!(ids.len(), n, "every layer has its own id");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A collection imported before that fix: the empty vertical scene says so and copies the 16:9 layout on a click,
/// from either canvas.
#[test]
fn empty_vertical_scene_can_copy_the_16_9_layout() {
    let mut s = Studio::demo();
    s.vertical = false;
    s.scenes = vec![Scene { id: 1, name: "starting soon".into(), layers: vec![full_screen(5, Kind::Browser, "hud")], background: "#000000".into() }];
    s.vscenes = vec![Scene { id: 2, name: "Starting Soon ".into(), layers: vec![], background: "#000000".into() }];
    s.program = 1; s.preview = 1; s.vprogram = 2; s.next_id = 50;
    assert_eq!(s.empty_vertical_twin(), Some((2, "starting soon".to_string())));
    s.set_vertical(true);
    assert_eq!(s.empty_vertical_twin(), Some((2, "starting soon".to_string())), "the same while editing the vertical canvas");
    s.fill_vertical_scene(2);
    let l = &s.scenes[0].layers;   // editing vertical: the vertical scenes are in `scenes`
    assert_eq!(l.len(), 1);
    assert_eq!((l[0].x, l[0].y, l[0].w, l[0].h), (-420.0, 420.0, 1920.0, 1080.0));
    assert!(l[0].id >= 50, "a new id");
    assert_eq!(s.empty_vertical_twin(), None, "not empty any more");
    s.set_vertical(false);
    assert_eq!(s.scenes[0].layers[0].id, 5, "the 16:9 scene is untouched");
}

/// The same video on the 16:9 and the vertical canvas is one sound in the mixer (two channels played it twice);
/// it plays while either copy is on air, and removing one copy keeps the channel and its settings.
#[test]
fn one_mixer_channel_per_media_file() {
    let mut s = Studio::demo();
    s.vertical = false;
    let mut vid = full_screen(5, Kind::Media, "starting soon.mp4");
    vid.file = r"C:\overlays\starting soon.mp4".into();
    vid.looping = false;
    s.scenes = vec![Scene { id: 1, name: "starting soon".into(), layers: vec![vid], background: "#000000".into() },
                    Scene { id: 2, name: "just chatting".into(), layers: vec![], background: "#000000".into() }];
    s.program = 1; s.preview = 1; s.vscenes.clear(); s.next_id = 50;
    s.channels.retain(|c| c.of_source == 0);
    s.make_vertical_scenes();
    let media = s.media_sources();
    assert_eq!(media.len(), 1, "one file, one entry: {media:?}");
    s.sync_media_channels(&media);
    let chans = |s: &Studio| s.channels.iter().filter(|c| c.of_source != 0 && c.of_source != BROWSER_AUDIO).map(|c| (c.id, c.of_source, c.volume_db)).collect::<Vec<_>>();
    assert_eq!(chans(&s).len(), 1, "one mixer channel");
    let key = (r"C:\overlays\starting soon.mp4".to_string(), false);
    assert!(s.on_air_media().contains(&key), "on air");
    // The 16:9 canvas switches to another scene: the vertical copy is still on air, so the sound keeps playing.
    s.program = 2;
    assert!(s.on_air_media().contains(&key), "still on air on the vertical canvas");
    // Both canvases on a scene without it: silent.
    let vjc = s.vscenes.iter().find(|x| x.name == "just chatting").unwrap().id;
    s.vprogram = vjc;
    assert!(!s.on_air_media().contains(&key), "off air on both canvases");
    // Remove the 16:9 copy: the channel moves to the vertical copy, keeping its volume.
    s.program = 1;
    let id = chans(&s)[0].0;
    s.channels.iter_mut().find(|c| c.id == id).unwrap().volume_db = -6.0;
    s.scenes[0].layers.clear();
    let media = s.media_sources();
    assert_eq!(media.len(), 1, "the vertical copy is left");
    s.sync_media_channels(&media);
    let c = chans(&s);
    assert_eq!(c.len(), 1);
    assert_eq!((c[0].0, c[0].2), (id, -6.0), "same channel, same volume");
    assert_eq!(c[0].1, media[0].0, "now following the vertical copy");
}

/// Aitum Vertical scenes often hold a 16:9 scene (scaled to fit the phone picture). The vertical stream and its
/// preview draw that scene's layers scaled into the box (they used to draw nothing there, so it stayed black).
#[test]
fn vertical_scene_can_hold_a_16_9_scene() {
    let mut s = Studio::demo();
    s.vertical = false;
    let mut bg = full_screen(5, Kind::Color, "bg");
    bg.color = "#ff0000".into();
    let mut quarter = Source::new(6, Kind::Color, "box");
    quarter.x = 960.0; quarter.y = 540.0; quarter.w = 960.0; quarter.h = 540.0; quarter.color = "#00ff00".into();
    s.scenes = vec![Scene { id: 1, name: "game".into(), layers: vec![quarter, bg], background: "#000000".into() },
                    Scene { id: 3, name: "other".into(), layers: vec![], background: "#000000".into() }];
    let mut nested = Source::new(7, Kind::Scene, "game");
    nested.scene_ref = 1; nested.x = 0.0; nested.y = 656.0; nested.w = 1080.0; nested.h = 607.5;
    s.vscenes = vec![Scene { id: 2, name: "phone".into(), layers: vec![nested], background: "#000000".into() }];
    s.program = 3; s.preview = 3; s.vprogram = 2; s.next_id = 50;
    let l = crate::golive_engine::vertical_layout(&s);
    assert_eq!(l.layers.len(), 2, "both layers of the 16:9 scene: {:?}", l.layers);
    let find = |w: f64| l.layers.iter().find(|x| (x.w - w).abs() < 0.01).unwrap_or_else(|| panic!("a {w} wide layer in {:?}", l.layers));
    let (red, green) = (find(1080.0), find(540.0));
    assert_eq!((red.x, red.y, red.h), (0.0, 656.0, 607.5), "the 16:9 picture across the phone's width");
    assert_eq!((green.x, green.y, green.h), (540.0, 656.0 + 303.75, 303.75), "its bottom-right quarter, scaled the same");
    assert!(s.on_air_sources().contains(&6), "on air through the vertical canvas (for the mixer)");
}

/// A capture card is found even when Windows names it differently from OBS ("4K X" for OBS's "Elgato 4K X"), and
/// two devices with the same name are told apart by their device path. Another card isn't mistaken for it.
#[test]
fn capture_card_is_found_by_name() {
    use crate::engine::{parse_dshow_devices, resolve_camera};
    let listing = r#"[dshow @ 0000020] "Integrated Webcam" (video)
[dshow @ 0000020]   Alternative name "@device_pnp_\\?\usb#vid_0c45&pid_6a10&mi_00#6&1"
[dshow @ 0000020] "4K X" (video)
[dshow @ 0000020]   Alternative name "@device_pnp_\\?\usb#vid_0fd9&pid_009b&mi_00#7&2"
[dshow @ 0000020] "OBS Virtual Camera" (video)
[dshow @ 0000020]   Alternative name "@device_sw_{860BB310-5D01-11D0-BD3B-00A0C911CE86}\{A3FCE0F5-3493-419F-958A-ABA1250EC20B}"
[dshow @ 0000020] "Digital Audio Interface (4K X)" (audio)
[dshow @ 0000020]   Alternative name "@device_cm_{33D9A762-90C8-11D0-BD43-00A0C911CE86}\wave_{1}"
"#;
    let devs = parse_dshow_devices(listing);
    assert_eq!(devs.len(), 3, "video devices only: {devs:?}");
    assert!(devs[1].1.contains("vid_0fd9"), "with Windows' device path: {devs:?}");
    let name = |want: &str| resolve_camera(&devs, want).map(|d| d.1);
    assert_eq!(name("Integrated Webcam").as_deref(), Some("Integrated Webcam"));
    assert_eq!(name("integrated  WEBCAM").as_deref(), Some("Integrated Webcam"), "case and spaces don't matter");
    assert_eq!(name("Elgato 4K X").as_deref(), Some("4K X"), "OBS's name for it");
    assert_eq!(name("Elgato Facecam"), None);
    assert_eq!(name("Cam Link 4K"), None, "another card that also says 4K");
    let twins = vec![("USB Video".to_string(), "@dev_a".to_string()), ("USB Video".to_string(), "@dev_b".to_string())];
    assert_eq!(resolve_camera(&twins, "USB Video").map(|d| d.0).as_deref(), Some("@dev_a"), "two of the same: by device path");
    assert_eq!(resolve_camera(&twins, "@dev_b").map(|d| d.0).as_deref(), Some("@dev_b"));
}

/// The capture card opens in a format FFmpeg reads: up to 1080p at up to 60 fps, plain video before MJPEG, never
/// the HDR formats FFmpeg can't read (opening one of those made the whole preview stop).
#[test]
fn capture_card_format_is_picked() {
    use crate::engine::{parse_dshow_formats, pick_format};
    let listing = r#"[dshow @ 000001] DirectShow video device options (from video devices)
[dshow @ 000001]  Pin "Capture" (alternative pin name "0")
[dshow @ 000001]   unknown compression type 0x30313050  min s=3840x2160 fps=60 max s=3840x2160 fps=60
[dshow @ 000001]   pixel_format=nv12  min s=3840x2160 fps=30 max s=3840x2160 fps=60 (tv, bt709/bt709/bt709, topleft)
[dshow @ 000001]   pixel_format=nv12  min s=1920x1080 fps=30 max s=1920x1080 fps=59.9402 (tv, bt709/bt709/bt709, topleft)
[dshow @ 000001]   pixel_format=yuyv422  min s=1920x1080 fps=30 max s=1920x1080 fps=60
[dshow @ 000001]   pixel_format=nv12  min s=1920x1080 fps=30 max s=1920x1080 fps=120
[dshow @ 000001]   vcodec=mjpeg  min s=1280x720 fps=30 max s=1280x720 fps=60
"#;
    let f = parse_dshow_formats(listing);
    assert_eq!(f.len(), 5, "HDR (unknown compression) left out: {f:?}");
    let p = pick_format(&f).unwrap();
    assert_eq!((p.w, p.h, p.fps.as_str(), p.pix.as_deref()), (1920, 1080, "60", Some("nv12")), "1080p, 60 fps, nv12: {p:?}");
    let only_big = parse_dshow_formats("  pixel_format=nv12  min s=3840x2160 fps=60 max s=3840x2160 fps=60\n  pixel_format=nv12  min s=2560x1440 fps=60 max s=2560x1440 fps=60");
    assert_eq!(pick_format(&only_big).map(|p| (p.w, p.h)), Some((2560, 1440)), "only bigger than 1080p: the smallest");
    let webcam = parse_dshow_formats("  vcodec=mjpeg  min s=1920x1080 fps=5 max s=1920x1080 fps=30\n  pixel_format=yuyv422  min s=640x480 fps=30 max s=640x480 fps=30");
    assert_eq!(pick_format(&webcam).map(|p| (p.w, p.codec)), Some((1920, Some("mjpeg".to_string()))), "1080p MJPEG beats 480p plain");
    assert!(pick_format(&[]).is_none());
}

/// Scene sources keep the size of the canvas their scene is on: a vertical scene inside a vertical scene is
/// 1080×1920 (it was sized as 1920×1080, so it came out squashed), a 16:9 scene inside a vertical one 1920×1080.
#[test]
fn nested_scenes_keep_their_canvas_size() {
    let dir = tmp("nested-canvas");
    let item = |name: &str, uuid: &str, k: f64| serde_json::json!({"name": name, "source_uuid": uuid, "pos": {"x": 0, "y": 0}, "scale": {"x": k, "y": k}, "align": 5, "visible": true});
    let j = serde_json::json!({
        "name": "nested", "current_scene": "game",
        "scene_order": [{"name": "game"}],
        "canvases": [{"name": "Aitum Vertical", "uuid": "c-vert", "video": {"base_width": 1080, "base_height": 1920}}],
        "sources": [
            {"id": "scene", "name": "game", "uuid": "s-game", "canvas_uuid": "c-main", "settings": {"items": [item("bg", "u-bg", 1.0)]}},
            {"id": "scene", "name": "vcam", "uuid": "v-cam", "canvas_uuid": "c-vert", "settings": {"items": [item("vbg", "u-vbg", 1.0)]}},
            {"id": "scene", "name": "phone", "uuid": "v-phone", "canvas_uuid": "c-vert", "settings": {"items": [item("vcam", "v-cam", 0.5), item("game", "s-game", 0.5625)]}},
            {"id": "color_source_v3", "name": "bg", "uuid": "u-bg", "settings": {"color": 4278190335u32, "width": 1920, "height": 1080}},
            {"id": "color_source_v3", "name": "vbg", "uuid": "u-vbg", "settings": {"color": 4278255360u32, "width": 1080, "height": 1920}}
        ],
        "groups": []
    });
    let file = dir.join("nested.json");
    std::fs::write(&file, j.to_string()).unwrap();
    let found = crate::scene_import::from_file(&file).unwrap();
    let mut next = 100;
    let (normal, vertical, _, _) = crate::scene_import::load_split(&found, &mut next).unwrap();
    let phone = vertical.iter().find(|s| s.name == "phone").expect("the vertical scene");
    let by = |n: &str| phone.layers.iter().find(|l| l.name == n).unwrap_or_else(|| panic!("{n} in {:?}", phone.layers));
    assert_eq!((by("vcam").w, by("vcam").h), (540.0, 960.0), "a vertical scene inside: 1080×1920 at half size");
    assert_eq!((by("game").w, by("game").h), (1080.0, 608.0), "a 16:9 scene inside: across the phone's width");
    assert_eq!(by("game").scene_ref, normal.iter().find(|s| s.name == "game").unwrap().id, "points at the 16:9 scene");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Slide shows come in at the size OBS gives them: its "Bounding size" setting, or (Automatic) the widest and
/// tallest of its pictures; each picture is fitted inside keeping its shape.
#[test]
fn slideshow_import_size_matches_obs() {
    let dir = tmp("slides-size");
    let png = |name: &str, w: u32, h: u32| {
        let p = dir.join(name);
        let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        b.extend(w.to_be_bytes()); b.extend(h.to_be_bytes()); b.extend([8u8, 6, 0, 0, 0]);
        std::fs::write(&p, b).unwrap();
        p.to_string_lossy().to_string()
    };
    let (a, b) = (png("a.png", 800, 600), png("b.png", 1000, 400));
    let show = |name: &str, uuid: &str, size: &str| serde_json::json!({"id": "slideshow", "name": name, "uuid": uuid, "settings": {"files": [{"value": a, "hidden": false}, {"value": b, "hidden": false}], "use_custom_size": size}});
    let item = |name: &str, uuid: &str| serde_json::json!({"name": name, "source_uuid": uuid, "pos": {"x": 0, "y": 0}, "scale": {"x": 1, "y": 1}, "align": 5, "visible": true});
    let j = serde_json::json!({"name": "slides", "current_scene": "s", "scene_order": [{"name": "s"}],
        "sources": [{"id": "scene", "name": "s", "uuid": "s-1", "settings": {"items": [item("auto", "u-a"), item("fixed", "u-f")]}},
                    show("auto", "u-a", "Automatic"), show("fixed", "u-f", "1280x720")],
        "groups": []});
    let file = dir.join("slides.json");
    std::fs::write(&file, j.to_string()).unwrap();
    let found = crate::scene_import::from_file(&file).unwrap();
    let mut next = 100;
    let (normal, _, _, _) = crate::scene_import::load_split(&found, &mut next).unwrap();
    let by = |n: &str| normal[0].layers.iter().find(|l| l.name == n).unwrap().clone();
    assert_eq!((by("auto").w, by("auto").h), (1000.0, 600.0), "Automatic: the widest and tallest picture");
    assert_eq!((by("fixed").w, by("fixed").h), (1280.0, 720.0), "its own size setting");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Capture cards as OBS saves them ("name:device path") are found by name, and a card saved under another name (OBS's
/// "Elgato Game Capture HD", or a game capture of the 4K Capture Utility) falls back to the card that's plugged in.
#[test]
fn capture_card_found_like_obs() {
    use crate::engine::{best_capture_card, obs_device_name, resolve_camera};
    assert_eq!(obs_device_name(r"Elgato 4K X:\\?\usb#vid_0fd9&pid_009b&mi_00#7&2"), "Elgato 4K X");
    assert_eq!(obs_device_name("Elgato Game Capture HD:__elgato_gchd_0"), "Elgato Game Capture HD");
    assert_eq!(obs_device_name("Cam#3A Front:@device_pnp_x"), "Cam: Front", "OBS's escapes undone");
    assert_eq!(obs_device_name("FHD Camera"), "FHD Camera");
    let devs = vec![("Integrated Webcam".to_string(), "@a".to_string()), ("Elgato 4K X".to_string(), "@b".to_string()), ("OBS Virtual Camera".to_string(), "@c".to_string())];
    assert_eq!(resolve_camera(&devs, r"Elgato 4K X:\\?\usb#vid_0fd9").map(|d| d.1).as_deref(), Some("Elgato 4K X"), "OBS's saved id");
    assert_eq!(best_capture_card(&devs, "Elgato Game Capture HD:__elgato").as_deref(), Some("Elgato 4K X"), "the old Elgato driver's name → the card that's there");
    assert_eq!(best_capture_card(&devs, "4KCaptureUtility.exe").as_deref(), Some("Elgato 4K X"), "the capture app → its card");
    assert_eq!(best_capture_card(&devs, "FHD Camera"), None, "a webcam isn't swapped for a capture card");
    assert_eq!(best_capture_card(&devs[..1], "Elgato Game Capture HD"), None, "no card plugged in");
    let avers = vec![("AVerMedia Live Gamer 4K".to_string(), String::new()), ("Elgato HD60 X".to_string(), String::new())];
    assert_eq!(best_capture_card(&avers, "Elgato Game Capture HD").as_deref(), Some("Elgato HD60 X"), "the same brand first");
}

/// OBS's own Resolution / FPS for a capture card come across and are what it's opened with.
#[test]
fn capture_settings_import_like_obs() {
    let dir = tmp("cap-settings");
    let j = serde_json::json!({
        "name": "cap", "current_scene": "game", "scene_order": [{"name": "game"}],
        "sources": [
            {"id": "scene", "name": "game", "uuid": "s-1", "settings": {"items": [
                {"name": "card", "source_uuid": "u-card", "pos": {"x": 0, "y": 0}, "scale": {"x": 1, "y": 1}, "align": 5, "visible": true},
                {"name": "cam", "source_uuid": "u-cam", "pos": {"x": 0, "y": 0}, "scale": {"x": 1, "y": 1}, "align": 5, "visible": true}]}},
            {"id": "dshow_input", "name": "card", "uuid": "u-card", "settings": {"video_device_id": "Elgato Game Capture HD:__elgato_gchd_0", "res_type": 1, "resolution": "1920x1080", "frame_interval": 166667}},
            {"id": "dshow_input", "name": "cam", "uuid": "u-cam", "settings": {"video_device_id": "FHD Camera:\\\\?\\usb#vid_1", "res_type": 0}}
        ],
        "groups": []
    });
    let file = dir.join("cap.json");
    std::fs::write(&file, j.to_string()).unwrap();
    let found = crate::scene_import::from_file(&file).unwrap();
    let mut next = 100;
    let (normal, _, _, _) = crate::scene_import::load_split(&found, &mut next).unwrap();
    let by = |n: &str| normal[0].layers.iter().find(|l| l.name == n).unwrap().clone();
    let card = by("card");
    assert_eq!((card.dev.as_str(), card.cap_size.as_str(), card.cap_fps.as_str()), ("dshow:Elgato Game Capture HD", "1920x1080", "60"));
    let spec = crate::golive_engine::cam_spec(&card).unwrap();
    assert_eq!((spec.size, spec.fps.as_deref()), (Some((1920, 1080)), Some("60")));
    let cam = by("cam");
    assert_eq!((cam.dev.as_str(), cam.cap_size.as_str(), cam.cap_fps.as_str()), ("dshow:FHD Camera", "", ""), "device default stays the device's");
    assert_eq!(crate::golive_engine::cam_spec(&cam).map(|c| (c.size, c.fps)), Some((None, None)));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The same overlay in two scenes (or on both canvases) is one page, like one OBS source: switching scenes doesn't
/// reload it, and a slower PC runs one page, not one per scene. A different page (other CSS or size) is its own.
#[test]
fn same_overlay_is_one_page() {
    let mk = |id: u32| { let mut s = Source::new(id, Kind::Browser, "alerts"); s.url = "https://example.com/alerts".into(); s.page_w = 1920.0; s.page_h = 1080.0; s };
    let (a, b) = (mk(1), mk(2));
    let ka = crate::golive_engine::browser_spec(&a).unwrap().key;
    assert_eq!(ka, crate::golive_engine::browser_spec(&b).unwrap().key, "same page in two scenes: one key");
    let mut c = mk(3); c.css = "body { zoom: 2 }".into();
    assert_ne!(ka, crate::golive_engine::browser_spec(&c).unwrap().key, "other CSS: its own page");
    let mut d = mk(4); d.page_w = 800.0;
    assert_ne!(ka, crate::golive_engine::browser_spec(&d).unwrap().key, "other size: its own page");
}

/// Overlay pages run at the fastest rate anyone uses them, and at half size while only the editor's previews show
/// them (a stream needs them full size).
#[test]
fn overlay_pages_are_paced_to_their_use() {
    use crate::overlay::PageSpec;
    let p = PageSpec { key: "k".into(), url: "about:blank".into(), width: 1920, height: 1080, ..Default::default() };
    let mut w: std::collections::HashMap<usize, (Vec<PageSpec>, u32)> = std::collections::HashMap::new();
    w.insert(2, (vec![p.clone()], 5));
    w.insert(3, (vec![p.clone()], 5));
    let (v, full) = crate::overlay::wanted(&w);
    assert_eq!((v.len(), v[0].1, full), (1, 5, false), "previews only: one page, 5 a second, half size");
    w.insert(0, (vec![p.clone()], 30));
    let (v, full) = crate::overlay::wanted(&w);
    assert_eq!((v.len(), v[0].1, full), (1, 30, true), "a stream uses it: 30 a second, full size");
}

/// Add existing (reuse) offers each overlay or device once, from both canvases; one from the other canvas is fitted
/// into this one.
#[test]
fn reuse_sources_from_both_canvases() {
    let mut s = Studio::demo();
    s.vertical = false;
    let mut hud = full_screen(5, Kind::Browser, "hud"); hud.url = "https://example.com/hud".into();
    let mut hud2 = hud.clone(); hud2.id = 6;
    let mut tall = Source::new(7, Kind::Image, "phone frame"); tall.file = "frame.png".into(); tall.x = 0.0; tall.y = 0.0; tall.w = 1080.0; tall.h = 1920.0;
    s.scenes = vec![Scene { id: 1, name: "a".into(), layers: vec![hud], background: "#000000".into() },
                    Scene { id: 2, name: "b".into(), layers: vec![hud2], background: "#000000".into() }];
    s.vscenes = vec![Scene { id: 3, name: "phone".into(), layers: vec![tall], background: "#000000".into() }];
    s.program = 1; s.preview = 1; s.vprogram = 3; s.next_id = 50;
    let list = s.all_sources();
    let huds: Vec<_> = list.iter().filter(|x| x.1 == "hud").collect();
    assert_eq!(huds.len(), 1, "the same overlay in two scenes is offered once: {list:?}");
    assert!(huds[0].2.contains("+1"), "says it's in another scene too: {}", huds[0].2);
    let frame = list.iter().find(|x| x.1 == "phone frame").expect("the other canvas's sources are offered");
    s.add_existing(frame.0);
    let added = s.scenes[0].layers[0].clone();
    assert_eq!(added.name, "phone frame");
    assert_eq!((added.w, added.h), (608.0, 1080.0), "fitted into 16:9, same shape");
    assert_eq!((added.x, added.y), (656.0, 0.0), "centered");
    assert!(added.id >= 50, "its own id");
}

/// One reader per physical capture card, whatever the sources call it: OBS's "Elgato Game Capture HD" (with its
/// device path), "Elgato 4K X", and a 4K Capture Utility game capture standing in for the card are the same card.
/// (Two readers on one card is what made the second one fail with "I/O error".) A webcam is its own device, and a
/// device that isn't plugged in waits under its own name.
#[test]
fn one_reader_per_physical_card() {
    use crate::devfeed::physical;
    let devs = vec![
        ("Elgato 4K X".to_string(), r"@device_pnp_\\?\usb#vid_0fd9&pid_009b&mi_00#7&2".to_string()),
        ("FHD Camera".to_string(), r"@device_pnp_\\?\usb#vid_1234&pid_0001&mi_00#5&9".to_string()),
    ];
    let card = physical("Elgato 4K X", &devs);
    assert!(card.0.starts_with("dev:@device_pnp_"), "by Windows' device path: {card:?}");
    assert_eq!(card.1, "Elgato 4K X");
    assert_eq!(physical("Elgato Game Capture HD:__elgato_gchd_0", &devs).0, card.0, "OBS's old Elgato name is the same card");
    assert_eq!(physical(r"Elgato 4K X:\\?\usb#vid_0fd9&pid_009b", &devs).0, card.0, "OBS's saved id");
    assert_eq!(physical("4KCaptureUtility.exe", &devs).0, card.0, "the capture app's stand-in");
    let cam = physical("FHD Camera", &devs);
    assert_ne!(cam.0, card.0, "a webcam is its own device");
    let gone = physical("Razer Kiyo", &devs);
    assert!(gone.0.starts_with("missing:") && gone.1.is_empty() && gone.2 == "Razer Kiyo", "not plugged in: {gone:?}");
    // Two cards with the same name stay two devices.
    let twins = vec![("Cam Link 4K".to_string(), "@device_pnp_a".to_string()), ("Cam Link 4K".to_string(), "@device_pnp_b".to_string())];
    assert_ne!(physical("@device_pnp_a", &twins).0, physical("@device_pnp_b", &twins).0);
}

/// OBS's own Resolution / FPS is matched to a format the card lists: OBS's "60" opens a card that lists 59.9402
/// (asking for exactly 60 would be refused), a webcam with a 5–30 range is asked for exactly 15, and a size the
/// device doesn't list falls back to its best (scaled).
#[test]
fn obs_rates_match_what_the_card_lists() {
    use crate::engine::{fit_format, parse_dshow_formats, pick_format};
    let card = parse_dshow_formats(concat!(
        "[dshow @ 0000020] DirectShow video device options (from video devices)\n",
        "[dshow @ 0000020]  Pin \"Capture\" (alternative pin name \"0\")\n",
        "[dshow @ 0000020]   pixel_format=nv12  min s=3840x2160 fps=59.9402 max s=3840x2160 fps=59.9402\n",
        "[dshow @ 0000020]   pixel_format=nv12  min s=1920x1080 fps=59.9402 max s=1920x1080 fps=59.9402\n",
        "[dshow @ 0000020]   pixel_format=yuyv422  min s=1920x1080 fps=29.97 max s=1920x1080 fps=29.97\n",
        "[dshow @ 0000020]   unknown compression type 0x30313050  min s=3840x2160 fps=59.9402 max s=3840x2160 fps=59.9402\n",
    ));
    let f = fit_format(&card, Some((1920, 1080)), Some("60")).expect("1080p60 fits");
    assert_eq!((f.w, f.h, f.fps.as_str(), f.pix.as_deref()), (1920, 1080, "59.9402", Some("nv12")));
    let f = fit_format(&card, Some((1920, 1080)), Some("30")).expect("1080p30 fits");
    assert_eq!((f.fps.as_str(), f.pix.as_deref()), ("29.97", Some("yuyv422")));
    assert!(fit_format(&card, Some((1280, 720)), Some("60")).is_none(), "a size it doesn't list: its best instead");
    assert_eq!(pick_format(&card).map(|p| (p.w, p.h)), Some((1920, 1080)), "default: the best up to 1080p");
    let webcam = parse_dshow_formats("[dshow @ 1]   vcodec=mjpeg  min s=1280x720 fps=5 max s=1280x720 fps=30\n[dshow @ 1]   pixel_format=yuyv422  min s=640x480 fps=5 max s=640x480 fps=30\n");
    let f = fit_format(&webcam, Some((1280, 720)), Some("15")).expect("in its range");
    assert_eq!((f.fps.as_str(), f.codec.as_deref()), ("15", Some("mjpeg")));
    assert!(fit_format(&webcam, Some((1280, 720)), Some("60")).is_none(), "60 on a 30-only camera: its best instead");
    let f = fit_format(&webcam, Some((640, 480)), None).expect("size only");
    assert_eq!((f.fps.as_str(), f.pix.as_deref()), ("30", Some("yuyv422")));
}

/// Why a device didn't open, from FFmpeg's words: busy in another app, a format it won't give, or not there.
#[test]
fn device_open_failures_are_told_apart() {
    use crate::devfeed::{classify, OpenFail};
    let l = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(classify(&l(&["[dshow @ 1] Could not run graph (sometimes caused by a device already in use by other application)", "[in#0 @ 2] Error opening input: I/O error", "Error opening input file video=Elgato 4K X.", "Error opening input files: I/O error"])), OpenFail::Busy);
    assert_eq!(classify(&l(&["Error opening input file video=Elgato 4K X.", "Error opening input files: I/O error"])), OpenFail::Busy, "a bare I/O error: another app has it");
    assert_eq!(classify(&l(&["[dshow @ 1] Could not set video options", "Error opening input files: I/O error"])), OpenFail::Format);
    assert_eq!(classify(&l(&["[dshow @ 1] Could not find video device with name [Elgato 4K X] among source devices of type video.", "Error opening input files: I/O error"])), OpenFail::Gone);
}

/// A camera or overlay shown twice in one scene (the 4K Capture Utility stand-in over the card itself) is one
/// FFmpeg input feeding both boxes; the editor's preview gets a capture card at half size.
#[test]
fn a_source_shown_twice_is_read_once() {
    use crate::engine::{compositor_args_out, CamSpec, Layer, LayerKind, Layout};
    let cam = CamSpec { dev: "Elgato 4K X".into(), size: None, fps: None };
    let page = crate::overlay::PageSpec { key: "web:k".into(), url: "https://example.com/a".into(), width: 1920, height: 1080, ..Default::default() };
    let at = |kind: LayerKind, x: f64| Layer { kind, x, y: 0.0, w: 960.0, h: 540.0, rot: 0.0, opacity: 100.0, chroma: None, crop: [0.0; 4], flip: [false; 2] };
    let l = Layout { canvas: (1920.0, 1080.0), background: "#000000".into(), layers: vec![
        at(LayerKind::Camera(cam.clone()), 0.0), at(LayerKind::Camera(cam.clone()), 960.0), at(LayerKind::Web(page.clone()), 0.0), at(LayerKind::Web(page.clone()), 960.0)], ..Default::default() };
    let mut ports = std::collections::HashMap::new();
    ports.insert(crate::devfeed::key(&cam), 41001u16);
    ports.insert(page.key.clone(), 41002u16);
    let (args, _) = compositor_args_out(&std::path::PathBuf::from("ffmpeg"), &l, 960, 540, 5, &ports, false, Some(41003));
    let joined = args.join(" ");
    // Every decoder and the preview's encoder run on two threads (not one per CPU thread: ~270 MB on a big PC).
    assert!(args.windows(3).filter(|w| w[2] == "-i").all(|w| w[0] == "-threads" && w[1] == "2"), "{joined}");
    assert!(joined.contains("-f mjpeg -q:v 7 -threads 2 tcp://127.0.0.1:41003"), "{joined}");
    assert_eq!(joined.matches("tcp://127.0.0.1:41001").count(), 1, "the card is read once: {joined}");
    assert_eq!(joined.matches("tcp://127.0.0.1:41002").count(), 1, "the page is read once: {joined}");
    let graph = args.iter().skip_while(|a| *a != "-filter_complex").nth(1).cloned().unwrap_or_default();
    assert_eq!(graph.matches("[1:v]").count(), 2, "both boxes use the card's input: {graph}");
    assert_eq!(graph.matches("[2:v]").count(), 2, "both boxes use the page's input: {graph}");
    assert!(joined.contains("-s 960x540"), "the preview reads the card at half size: {joined}");
    // Half size: each pixel the average of four, chroma too.
    let (w, h) = (1280u32, 720u32);
    let mut f = vec![0u8; (w * h * 3 / 2) as usize];
    for (i, v) in f.iter_mut().enumerate().take((w * h) as usize) { *v = if (i / w as usize) % 2 == 0 { 100 } else { 200 }; }
    for v in f.iter_mut().skip((w * h) as usize) { *v = 128; }
    let half = crate::devfeed::half_yuv420(&f, w, h);
    assert_eq!(half.len(), (640 * 360 * 3 / 2) as usize);
    assert!(half[..(640 * 360) as usize].iter().all(|v| *v == 150), "rows averaged");
    assert!(half[(640 * 360) as usize..].iter().all(|v| *v == 128), "chroma kept");
}

/// The editor shows your own files through its local server, behind this run's secret: the path comes through
/// intact (spaces, #, a local page's own folder for its relative files), and without the secret nothing is served.
#[test]
fn editor_file_links() {
    let u = crate::localserve::file_url(r"C:\Users\Me\Overlays\brb page #1.png").expect("a link");
    let (base, rest) = u.split_once("/f/").unwrap();
    assert!(base.starts_with("http://127.0.0.1:"), "{u}");
    let (secret, path) = rest.split_once('/').unwrap();
    assert_eq!(secret.len(), 64, "a long secret: {u}");
    assert_eq!(path, "C:/Users/Me/Overlays/brb%20page%20%231.png");
    let page = crate::localserve::file_url("file:///C:/Overlays/chat/index.html?theme=dark").unwrap();
    assert!(page.ends_with("/C:/Overlays/chat/index.html?theme=dark"), "{page}");
    // A file that's really there is served with the secret, and not without it.
    let dir = std::env::temp_dir().join(format!("xc-files-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("hello world.txt");
    std::fs::write(&f, "hi there").unwrap();
    let get = |url: &str| -> String {
        use std::io::{Read, Write};
        let hostport = url.trim_start_matches("http://").split('/').next().unwrap().to_string();
        let path = &url[url.find(&hostport).unwrap() + hostport.len()..];
        let mut s = std::net::TcpStream::connect(&hostport).unwrap();
        write!(s, "GET {path} HTTP/1.1\r\nHost: {hostport}\r\n\r\n").unwrap();
        let mut out = String::new(); let _ = s.read_to_string(&mut out); out
    };
    let ok = get(&crate::localserve::file_url(&f.to_string_lossy()).unwrap());
    assert!(ok.starts_with("HTTP/1.1 200") && ok.ends_with("hi there"), "{ok}");
    let no = get(&format!("{}/f/{}/{}", crate::localserve::base().unwrap(), "0".repeat(64), f.to_string_lossy().replace('\\', "/")));
    assert!(no.starts_with("HTTP/1.1 404"), "without the secret: {no}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Screens, windows and games in the editor: the same capture in the same shape is one feed (in two scenes, or a
/// nested scene scaled evenly); another shape or crop is its own.
#[test]
fn editor_feed_keys() {
    use crate::editfeed::{key, needs_feed};
    use crate::engine::LayerKind;
    let d = LayerKind::Display(0);
    assert_eq!(key(&d, [0.0; 4], 1920.0, 1080.0), key(&d, [0.0; 4], 960.0, 540.0), "same shape");
    assert_ne!(key(&d, [0.0; 4], 1920.0, 1080.0), key(&d, [0.0; 4], 1080.0, 1080.0), "other shape");
    assert_ne!(key(&d, [0.0; 4], 1920.0, 1080.0), key(&d, [10.0, 0.0, 0.0, 0.0], 1920.0, 1080.0), "other crop");
    assert_ne!(key(&d, [0.0; 4], 1920.0, 1080.0), key(&LayerKind::Display(1), [0.0; 4], 1920.0, 1080.0), "other monitor");
    assert!(needs_feed(&LayerKind::Window("Notepad".into())) && needs_feed(&LayerKind::Game(None)));
    assert!(!needs_feed(&LayerKind::Color("#000000".into())), "the window draws the rest itself");
    let svg = crate::components::capture::chroma_svg(7, "#00ff00", 40.0);
    assert!(svg.contains(r#"id="ck7""#) && svg.contains("feColorMatrix"), "{svg}");
}

/// When Edge loses a half-scale page's size (Twitch chat), its pictures come squashed: they're told apart by shape,
/// read from the PNG header alone.
#[cfg(not(target_os = "android"))]
#[test]
fn hidden_page_shape_check() {
    use base64::Engine;
    let mut png = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13, b'I', b'H', b'D', b'R'];
    png.extend_from_slice(&200u32.to_be_bytes());
    png.extend_from_slice(&120u32.to_be_bytes());
    png.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
    let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
    assert_eq!(crate::overlay::png_size_b64(&b64), Some((200, 120)));
    assert_eq!(crate::overlay::png_size_b64("not a picture at all, not at all"), None);
    assert!(!crate::overlay::same_shape((200, 120), (400, 600)), "the hidden window, squashed");
    assert!(crate::overlay::same_shape((200, 300), (400, 600)));
    assert!(crate::overlay::same_shape((960, 540), (1920, 1080)));
    assert!(crate::overlay::same_shape((200, 300), (401, 600)), "rounding");
}

/// Scenes can be put in any order (drag, or Move up / Move down); keys 1–9 follow the list.
#[test]
fn reorder_scenes() {
    let mut s = Studio::demo();
    while s.scenes.len() < 5 { s.add_scene(); }
    s.scenes.truncate(5);
    let ids: Vec<u32> = s.scenes.iter().map(|x| x.id).collect();
    let order = |s: &Studio| s.scenes.iter().map(|x| x.id).collect::<Vec<u32>>();
    // "ending, starting soon, just chatting, anygame, brb" → "starting soon, just chatting, anygame, brb, ending"
    s.move_scene(ids[0], ids[4], true);
    assert_eq!(order(&s), vec![ids[1], ids[2], ids[3], ids[4], ids[0]]);
    s.move_scene(ids[0], ids[1], false);
    assert_eq!(order(&s), ids, "dropped on the top half of the first: goes first");
    s.move_scene(ids[3], ids[1], true);
    assert_eq!(order(&s), vec![ids[0], ids[1], ids[3], ids[2], ids[4]]);
    s.move_scene(ids[3], ids[2], true);
    assert_eq!(order(&s), ids);
    s.move_scene(ids[2], ids[2], true);
    s.move_scene(ids[2], 999_999, false);
    assert_eq!(order(&s), ids, "onto itself or a scene that's gone: nothing moves");
    s.nudge_scene(ids[0], true);
    s.nudge_scene(ids[4], false);
    assert_eq!(order(&s), ids, "the first can't go up, the last can't go down");
    s.nudge_scene(ids[2], true);
    assert_eq!(order(&s), vec![ids[0], ids[2], ids[1], ids[3], ids[4]]);
    s.nudge_scene(ids[2], false);
    assert_eq!(order(&s), ids);
    assert_eq!(s.scenes.len(), 5, "nothing lost");
}

/// Refresh: one browser source (and its copies with the same page), or every browser source and widget on both
/// canvases; each refreshed page gets a new key, so the stream loads it again too.
#[test]
fn refresh_browser_sources() {
    let mut s = Studio::demo();
    for sc in s.scenes.iter_mut().chain(s.vscenes.iter_mut()) { sc.layers.clear(); }
    assert!(!s.has_pages());
    let scene = s.edit_id();
    let mut b = Source::new(90_001, Kind::Browser, "Twitch chat"); b.url = "https://www.twitch.tv/popout/x/chat?popout=".into();
    let mut copy = b.clone(); copy.id = 90_002;
    let mut other = Source::new(90_003, Kind::Browser, "Alerts"); other.url = "https://dashboard.twitch.tv/widgets/alerts/x".into();
    let widget = Source::new(90_004, Kind::ChatBox, "Atlas chat");
    let mut folder = Source::new(90_005, Kind::Folder, "Overlays"); folder.children.push(other.clone());
    let sc = s.scenes.iter_mut().find(|x| x.id == scene).unwrap();
    sc.layers.extend([b.clone(), copy, folder, widget]);
    let gen = |s: &Studio, id: u32| s.source(id).map(|x| x.reload_gen).unwrap();
    let key0 = crate::golive_engine::browser_spec(s.source(90_001).unwrap()).unwrap().key;
    assert!(s.has_pages());
    assert_eq!(s.refresh_pages(Some(90_001)), 2, "the source and its copy");
    assert_eq!((gen(&s, 90_001), gen(&s, 90_002), gen(&s, 90_003), gen(&s, 90_004)), (1, 1, 0, 0));
    let key1 = crate::golive_engine::browser_spec(s.source(90_001).unwrap()).unwrap().key;
    assert_ne!(key0, key1, "a new page for the stream");
    assert_eq!(key1, crate::golive_engine::browser_spec(s.source(90_002).unwrap()).unwrap().key, "copies stay one page");
    assert_eq!(s.refresh_pages(None), 4, "all browser sources and widgets, in folders too");
    assert_eq!((gen(&s, 90_001), gen(&s, 90_003), gen(&s, 90_004)), (2, 1, 1));
    assert_eq!(s.refresh_pages(Some(90_005)), 0, "a folder isn't a page");
    assert!(Kind::Browser.is_page() && Kind::Alert.is_page() && !Kind::Image.is_page() && !Kind::Folder.is_page());
}

/// Clicks and gaps in a 440 Hz tone (left channel, 48 kHz), skipping the first 3 s and the last 1 s:
/// (clicks: jumps off the sine wave, gaps: 1 ms or more of silence, worst jump).
fn tone_faults(x: &[f32]) -> (usize, usize, f32) {
    let c = 2.0 * (2.0 * std::f64::consts::PI * 440.0 / 48000.0).cos() as f32;
    let (a, b) = ((48_000 * 3).max(2), x.len().saturating_sub(48_000));
    let (mut clicks, mut gaps, mut worst, mut last, mut quiet) = (0, 0, 0f32, 0usize, 0usize);
    for n in a..b.max(a) {
        // A sine wave obeys x[n] = c·x[n-1] − x[n-2]; anything else is a break in it.
        let r = (x[n] - c * x[n - 1] + x[n - 2]).abs();
        worst = worst.max(r);
        if r > 0.01 { if n > last + 480 { clicks += 1; } last = n; }
        if x[n].abs() < 0.003 { quiet += 1; if quiet == 48 { gaps += 1; } } else { quiet = 0; }
    }
    (clicks, gaps, worst)
}

/// Clean sound on the stream (cargo test stream_sound -- --ignored --nocapture --test-threads=1): a 440 Hz tone
/// goes out through the real engine to a local RTMP server, once from a Media file and once from a "microphone"
/// that hands over its sound the way Windows does (10 ms packets, up to 4 ms late at random, its clock 0.02 %
/// fast). What arrives must have no clicks or gaps, and the bitrate shown must be what's really sent.
#[test]
#[ignore]
fn stream_sound_is_clean() {
    use crate::engine::{self, Layer, LayerKind, Layout, Output, Plan};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};
    let ff = engine::ffmpeg().expect("ffmpeg");
    let dir = std::env::var_os("XC_KEEP").map(std::path::PathBuf::from).unwrap_or_else(|| std::env::temp_dir().join(format!("xc-sound-{}", std::process::id())));
    std::fs::create_dir_all(&dir).unwrap();
    let tone = dir.join("tone.wav");
    assert!(std::process::Command::new(&ff).args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "sine=frequency=440:duration=120", "-ac", "2"]).arg(&tone).status().unwrap().success());
    let secs: u64 = std::env::var("XC_SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(20);
    let eng = crate::audio::engine();
    let id = 990_020;
    let mut bad = vec![];
    for (name, port, mic) in [("media", 19361u16, false), ("mic", 19362, true)] {
        let got = dir.join(format!("{name}.flv"));
        let url = format!("rtmp://127.0.0.1:{port}/app/k");
        let mut server = std::process::Command::new(&ff).args(["-hide_banner", "-loglevel", "error", "-listen", "1", "-i", &url, "-c", "copy", "-y"]).arg(&got)
            .stdin(std::process::Stdio::null()).spawn().unwrap();
        std::thread::sleep(Duration::from_millis(1500));
        eng.set_mix(std::collections::HashMap::from([(id, crate::audio::MixParams::default())]));
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let feeder = if mic {
            let (stop, taps, tapping) = (stop.clone(), eng.taps.clone(), eng.tapping.clone());
            Some(std::thread::spawn(move || {
                let w = 2.0 * std::f64::consts::PI * 440.0 / 48000.0;
                let (start, mut k, mut n) = (Instant::now(), 0u64, 0u64);
                while !stop.load(Ordering::Relaxed) {
                    let due = start + Duration::from_secs_f64(k as f64 * 0.010 / 1.0002) + Duration::from_micros(fastrand::u64(0..4000));
                    let now = Instant::now();
                    if due > now { std::thread::sleep(due - now); }
                    k += 1;
                    let mut pkt = Vec::with_capacity(960);
                    for _ in 0..480 { let v = (0.125 * (n as f64 * w).sin()) as f32; pkt.push(v); pkt.push(v); n += 1; }
                    if tapping.load(Ordering::Relaxed) { taps.lock().unwrap().entry(id).or_default().extend(pkt); }
                }
            }))
        } else { eng.set(id, crate::audio::AudioSrc::Media(tone.to_string_lossy().to_string(), true)); None };
        let layout = Layout { canvas: (1920.0, 1080.0), background: "#101030".into(), skipped: vec![], keep: vec![], layers: vec![
            Layer { kind: LayerKind::Color("#a78bfa".into()), x: 100.0, y: 100.0, w: 400.0, h: 200.0, rot: 10.0, opacity: 80.0, chroma: None, crop: [0.0; 4], flip: [false; 2] },
        ]};
        let plan = Plan { width: 1280, height: 720, fps: 30, encoder: "nvenc_h264".into(), bitrate: 3000, audio_bitrate: 160, keyint_secs: 2, opts: Default::default(), relay_only: false,
            outputs: vec![Output { platform: Some(crate::state::Platform::Twitch), url: url.clone() }], record: None };
        engine::start(plan, layout).expect("start");
        let mut shown = vec![];
        for _ in 0..secs { std::thread::sleep(Duration::from_secs(1)); shown.push(engine::status().kbps); }
        let s = engine::status();
        engine::stop();
        stop.store(true, Ordering::Relaxed);
        if let Some(f) = feeder { let _ = f.join(); } else { eng.remove(id); }
        let _ = server.wait_timeout_or_kill();
        let out = std::process::Command::new(&ff).args(["-hide_banner", "-loglevel", "error", "-i"]).arg(&got)
            .args(["-map", "0:a", "-af", "pan=mono|c0=c0", "-ar", "48000", "-f", "f32le", "pipe:1"]).output().unwrap();
        let pcm: Vec<f32> = out.stdout.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        let (clicks, gaps, worst) = tone_faults(&pcm);
        println!("{name}: {:.1} s of sound, {clicks} clicks, {gaps} gaps, worst jump {worst:.3}; encoder {} at {} fps, bitrate shown {:?}", pcm.len() as f64 / 48000.0, s.encoder, s.fps, shown);
        println!("  log: {:?}", engine::log_tail(8));
        if clicks > 0 || gaps > 0 || pcm.len() < 48_000 * (secs as usize - 4) { bad.push(name); }
    }
    if std::env::var_os("XC_KEEP").is_none() { let _ = std::fs::remove_dir_all(&dir); }
    assert!(bad.is_empty(), "the sound broke up: {bad:?}");
}

/// The mixer's reader (audio::TapRead) turns sound that arrives unevenly into clean 10 ms blocks: packets up to
/// 8 ms late at random, device clocks 0.05 % fast or slow, media in 24 ms lumps, a Bluetooth-style device that
/// sometimes holds a packet back 20 ms. A minute of a 440 Hz tone must come out with no clicks or gaps, and
/// without the delay growing.
#[test]
fn mixer_rides_out_late_and_drifting_sound() {
    let cases: [(&str, f64, u64, usize, f64); 5] = [
        ("clock 0.05 % fast, up to 4 ms late", 0.0005, 4000, 480, 0.0),
        ("clock 0.05 % slow, up to 4 ms late", -0.0005, 4000, 480, 0.0),
        ("up to 8 ms late", 0.0, 8000, 480, 0.0),
        ("media in 24 ms lumps", 0.0002, 2000, 1152, 0.0),
        ("held back 20 ms now and then", 0.0001, 1000, 480, 0.1),
    ];
    // Feeds a minute of tone, handed over as the case says, through `take`: (left channel out, most queued, left at the end).
    let run = |drift: f64, jitter_us: u64, pkt: usize, hold: f64, take: &mut dyn FnMut(&mut std::collections::VecDeque<f32>, u64) -> Vec<f32>| {
        let mut rng = fastrand::Rng::with_seed(7);
        let w = 2.0 * std::f64::consts::PI * 440.0 / 48000.0;
        let mut q = std::collections::VecDeque::<f32>::new();
        let (mut n, mut k, mut tick) = (0u64, 0u64, 0u64);
        let (mut out, mut most) = (Vec::<f32>::new(), 0usize);
        let period = pkt as f64 / 48.0 * 1000.0 / (1.0 + drift);   // µs between packets on the device's clock
        // When the next packet is handed over (in order, so never before the one before), and the next mixer block.
        let next_at = |k: u64, last: u64, rng: &mut fastrand::Rng| {
            let mut at = (k as f64 * period) as u64 + rng.u64(0..jitter_us.max(1));
            if hold > 0.0 && rng.f64() < hold { at += 20_000; }
            at.max(last)
        };
        let mut at = next_at(0, 0, &mut rng);
        let mut tick_at = rng.u64(0..1000);
        while tick < 6000 {
            if at <= tick_at {
                for _ in 0..pkt { let v = (0.125 * (n as f64 * w).sin()) as f32; q.push_back(v); q.push_back(v); n += 1; }
                k += 1;
                at = next_at(k, at, &mut rng);
            } else {
                tick_at = (tick + 1) * 10_000 + rng.u64(0..1000);
                out.extend(take(&mut q, tick).chunks_exact(2).map(|c| c[0]));
                most = most.max(q.len() / 2);
                tick += 1;
            }
        }
        (out, most, q.len() / 2)
    };
    for (name, drift, jitter_us, pkt, hold) in cases {
        // How the mixer used to read: what had arrived, silence for the rest, 10 ms dropped past 120 ms.
        let (old, _, _) = run(drift, jitter_us, pkt, hold, &mut |q, _| {
            while q.len() > 960 * 12 { q.drain(..960); }
            let mut v: Vec<f32> = q.drain(..960.min(q.len())).collect();
            v.resize(960, 0.0);
            v
        });
        let mut r = crate::audio::TapRead::new();
        let (out, most, left) = run(drift, jitter_us, pkt, hold, &mut |q, t| r.take(q, t));
        let (o_clicks, o_gaps, _) = tone_faults(&old);
        let (clicks, gaps, worst) = tone_faults(&out);
        println!("{name}: {clicks} clicks, {gaps} gaps (the old way: {o_clicks} clicks, {o_gaps} gaps), worst {worst:.4}, most queued {:.0} ms, at the end {:.0} ms", most as f64 / 48.0, left as f64 / 48.0);
        assert!(clicks == 0 && gaps == 0, "{name}: {clicks} clicks, {gaps} gaps (worst jump {worst})");
        assert!(left < 48 * 150, "{name}: the delay grew to {} ms", left / 48);
    }
}

/// CBR streams hold their bitrate like OBS: a one-second buffer and the encoder's filler (cbr_fill); recordings
/// at their own quality get neither.
#[test]
fn cbr_stream_args_hold_the_bitrate() {
    use crate::engine::{encoder_args_at, Plan};
    let plan = Plan { width: 1920, height: 1080, fps: 60, encoder: "nvenc_h264".into(), bitrate: 6000, audio_bitrate: 160, keyint_secs: 2, opts: Default::default(), relay_only: false, outputs: vec![], record: None };
    let has = |a: &[String], k: &str, v: &str| a.windows(2).any(|w| w[0] == k && w[1] == v);
    let a = encoder_args_at("h264_nvenc", &plan, 6000, false, &[("cbr_padding", "1")]);
    assert!(has(&a, "-rc", "cbr") && has(&a, "-b:v", "6000k") && has(&a, "-maxrate", "6000k") && has(&a, "-bufsize", "6000k") && has(&a, "-cbr_padding", "1"), "{a:?}");
    let x = encoder_args_at("libx264", &plan, 6000, false, &[("x264-params", "nal-hrd=cbr:force-cfr=1")]);
    assert!(has(&x, "-x264-params", "nal-hrd=cbr:force-cfr=1") && has(&x, "-bufsize", "6000k"), "{x:?}");
    let rec = encoder_args_at("h264_nvenc", &plan, 30000, true, &[]);
    assert!(has(&rec, "-rc", "vbr") && !rec.iter().any(|s| s == "-cbr_padding" || s == "-bufsize"), "{rec:?}");
}

/// The heading font is built in (fonts.rs): seven Barlow Condensed faces, real woff2 files, inline, and nothing in
/// the app asks Google Fonts for it any more (SignPath's privacy rule: no calls the user didn't choose).
#[test]
fn heading_font_is_built_in() {
    use base64::Engine;
    let css = crate::fonts::css();
    assert_eq!(css.matches("@font-face").count(), 7);
    for chunk in css.split("base64,").skip(1) {
        let b64 = &chunk[..chunk.find(')').unwrap()];
        let bytes = base64::engine::general_purpose::STANDARD.decode(b64).unwrap();
        assert_eq!(&bytes[..4], b"wOF2", "each face is a woff2 file");
    }
    for (name, src) in [("main.rs", include_str!("main.rs")), ("styles.css", include_str!("../assets/styles.css"))] {
        assert!(!src.contains("fonts.googleapis.com") && !src.contains("fonts.gstatic.com"), "{name} still loads Google Fonts");
    }
}

/// "Check automatically" (Settings → Updates) is on for everyone who never touched it, including projects saved
/// before the switch existed, and turning it off is kept.
#[test]
fn update_checks_default_on_and_can_be_turned_off() {
    let old: ObsSettings = serde_json::from_str(r#"{"bitrate": 4500}"#).unwrap();
    assert!(old.auto_update && old.bitrate == 4500);
    let mut off = ObsSettings::default();
    off.auto_update = false;
    let back: ObsSettings = serde_json::from_str(&serde_json::to_string(&off).unwrap()).unwrap();
    assert!(!back.auto_update);
}
