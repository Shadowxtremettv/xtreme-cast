//! Everything the studio knows: scenes and their layers, audio channels, selection and broadcast state.
//! One `Signal<Studio>` holds it (see main.rs); components read and change it through `use_studio()`.
//! Fast-changing things live in their own signals so they only redraw what shows them:
//! `Telemetry` (status bar), `Levels` (audio meters) and `Feed` (recent events + chat).

#[derive(Clone, Copy, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub enum Kind { Webcam, Game, LowerThird, Alert, Text, Image, Browser, Color, ChatBox, EventList, Goal, Stats, Counter, Folder,
    /// Real capture, like OBS: a capture card or webcam, a whole screen, or one window (games too).
    Capture, Display, Window,
    /// OBS-style: a video or audio file (or URL), a set of images that change, another scene inside this one.
    Media, Slideshow, Scene,
    /// Video from another app: a Spout2 sender (VTuber apps, with transparency) or an NDI source.
    Spout, Ndi }

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Webcam => "Webcam", Kind::Game => "Game Capture", Kind::LowerThird => "Lower Third",
            Kind::Alert => "Alert Box", Kind::Text => "Text", Kind::Image => "Image",
            Kind::Browser => "Browser", Kind::Color => "Color", Kind::ChatBox => "Chat",
            Kind::Media => "Media", Kind::Slideshow => "Image Slide Show", Kind::Scene => "Scene",
            Kind::EventList => "Recent Events", Kind::Goal => "Goal Bar", Kind::Stats => "Stream Stats",
            Kind::Counter => "Counter", Kind::Folder => "Folder",
            Kind::Capture => "Video Capture Device", Kind::Display => "Display Capture", Kind::Window => "Window Capture",
            Kind::Spout => "Spout2 Capture", Kind::Ndi => "NDI Source",
        }
    }
    /// Native size, used by the Scale control (100% = this size).
    pub fn native(self) -> (f64, f64) {
        match self {
            Kind::Webcam => (480.0, 360.0), Kind::Game | Kind::Color => (1920.0, 1080.0),
            Kind::LowerThird => (900.0, 150.0), Kind::Alert => (1920.0, 1080.0), Kind::Text => (900.0, 140.0),
            Kind::Image => (600.0, 400.0), Kind::Browser => (800.0, 600.0), Kind::ChatBox => (450.0, 800.0),
            Kind::EventList => (420.0, 340.0), Kind::Goal => (600.0, 120.0), Kind::Stats => (760.0, 120.0),
            Kind::Counter => (500.0, 160.0), Kind::Folder => (0.0, 0.0),
            Kind::Capture | Kind::Display | Kind::Window => (1920.0, 1080.0),
            Kind::Media | Kind::Slideshow | Kind::Scene => (1920.0, 1080.0),
            Kind::Spout | Kind::Ndi => (1920.0, 1080.0),
        }
    }
    /// OBS-style sources (the Sources "+" menu).
    /// The Sources "+" menu, in OBS's order (audio inputs/outputs are added from the same menu, to the mixer).
    pub const SOURCES: [Kind; 14] = [Kind::Browser, Kind::Color, Kind::Display, Kind::Game, Kind::Image, Kind::Slideshow, Kind::Media, Kind::Ndi, Kind::Scene, Kind::Spout, Kind::Text, Kind::Capture, Kind::Window, Kind::LowerThird];
    pub fn is_capture(self) -> bool { matches!(self, Kind::Capture | Kind::Display | Kind::Window | Kind::Game) }
    /// Streamlabs-style widgets (the Widgets page).
    pub const WIDGETS: [Kind; 6] = [Kind::Alert, Kind::ChatBox, Kind::EventList, Kind::Stats, Kind::Goal, Kind::Counter];
    pub fn blurb(self) -> &'static str {
        match self {
            Kind::Alert => "Pop-ups for follows, subs, gifts, cheers and raids. Uses your Atlas alert text and sound.",
            Kind::ChatBox => "Your stream chat on screen. Atlas's own replies glow in purple.",
            Kind::EventList => "Latest follower, sub, gift, cheer and raid, or a scrolling ticker.",
            Kind::Goal => "A community goal's progress bar (set goals in the Atlas dashboard).",
            Kind::Stats => "Viewers, how long you've been live and chat activity.",
            Kind::Counter => "One of your Atlas counters, big. It bounces when a mod changes it.",
            Kind::Capture => "A capture card (Elgato, AVerMedia…) or a webcam.",
            Kind::Display => "A whole monitor.",
            Kind::Window => "One window or game. Use this for PC games.",
            Kind::Spout => "Video from an app that sends Spout2 (VSeeFace, VTube Studio, TouchDesigner…), with transparency.",
            Kind::Ndi => "Video from an NDI source: another PC, a phone app or OBS with NDI. Needs the free NDI Tools.",
            _ => "",
        }
    }
}

#[derive(Clone, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Source {
    pub id: u32,
    pub name: String,
    pub kind: Kind,
    pub x: f64, pub y: f64, pub w: f64, pub h: f64,
    pub rot: f64,
    pub opacity: f64,      // 0..100
    pub radius: f64,       // px
    pub shadow: bool, pub shadow_blur: f64, pub shadow_opacity: f64,
    pub chroma: bool, pub chroma_color: String, pub chroma_similarity: f64,
    /// AI background (no green screen needed): "Off" | "Remove" | "Blur", with quality and edge softness.
    pub ai_bg: String, pub ai_quality: String, pub ai_edge: f64,
    pub visible: bool, pub locked: bool,
    pub text: String, pub subtext: String, pub color: String,
    pub goal: f64, pub goal_now: f64,   // (unused since widgets became Atlas overlays)
    /// Atlas overlay options for widgets, as a query string (e.g. "name=deaths" for a Counter, "size=24" for Chat).
    pub ov: String,
    /// The source's place on the other canvas (vertical when editing horizontal and the other way round):
    /// x, y, w, h. None until it's first placed there (then it's worked out from this layout).
    pub alt: Option<[f64; 4]>,
    /// Capture sources: the chosen camera / capture card (device id) and its name.
    pub dev: String, pub dev_label: String,
    /// Capture sources, like OBS's Resolution / FPS: "1920x1080" and "60" (empty = the device's best up to 1080p60).
    pub cap_size: String, pub cap_fps: String,
    /// VTuber Model: finds the VTuber app's virtual camera by itself; AI chroma key on.
    pub vtuber: bool,
    /// Live2D avatar moved by face tracking (front camera) instead of a capture (components/live2d.rs).
    pub live2d: bool,
    /// Which Live2D model from your library (kept on the device) the avatar shows.
    pub l2d_model: String,
    /// Image / Media: the file (or a URL for Media). Slide show: the images and seconds per image.
    pub file: String, pub files: Vec<String>, pub interval: f64, pub looping: bool,
    /// Browser: page address, page size (px) and extra CSS.
    pub url: String, pub page_w: f64, pub page_h: f64, pub css: String,
    /// Browser, like OBS: a local file instead of a URL; custom frame rate (0 = the stream's); "Control audio via
    /// OBS" (the page's sound goes to the mixer instead of your speakers); shut down when not visible; refresh when
    /// the scene becomes active; and a counter bumped by "Refresh cache of current page".
    pub local_file: bool, pub page_fps: u32, pub control_audio: bool, pub shutdown_hidden: bool, pub refresh_active: bool, pub reload_gen: u32,
    /// Crop in the source's own pixels: left, top, right, bottom.
    pub crop: [f64; 4],
    /// Mirrored left-right / upside down (OBS's Flip Horizontal / Vertical).
    pub flip: [bool; 2],
    /// Scene source: which scene is shown inside this one.
    pub scene_ref: u32,
    /// Text: font name and size (px at 1080p). The color is `color`.
    pub font: String, pub font_size: f64,
    // Folders only
    pub children: Vec<Source>,
    pub open: bool,
}

impl Source {
    pub fn new(id: u32, kind: Kind, name: &str) -> Self {
        let (w, h) = kind.native();
        Source {
            id, name: name.into(), kind, x: (1920.0 - w) / 2.0, y: (1080.0 - h) / 2.0, w, h, rot: 0.0, opacity: 100.0,
            radius: match kind { Kind::Webcam => 28.0, Kind::LowerThird | Kind::Image | Kind::Goal => 18.0, _ => 0.0 },
            shadow: matches!(kind, Kind::Webcam | Kind::LowerThird), shadow_blur: 40.0, shadow_opacity: 45.0,
            chroma: false, chroma_color: "#00d14a".into(), chroma_similarity: 40.0,
            ai_bg: "Off".into(), ai_quality: "Balanced".into(), ai_edge: 30.0,
            visible: true, locked: false,
            text: match kind {
                Kind::LowerThird => "Onyx".into(), Kind::Alert => "New follower!".into(), Kind::Text => "Be right back".into(),
                Kind::Browser => "Overlay".into(), _ => String::new() },
            subtext: match kind { Kind::LowerThird => "Live now · Ranked grind".into(), Kind::Alert => "thanks for the follow".into(), _ => String::new() },
            color: "#a78bfa".into(),
            goal: 500.0, goal_now: 0.0, ov: String::new(), alt: None, dev: String::new(), dev_label: String::new(), cap_size: String::new(), cap_fps: String::new(), vtuber: false, live2d: false, l2d_model: String::new(),
            file: String::new(), files: vec![], interval: 5.0, looping: true,
            url: String::new(), page_w: 800.0, page_h: 600.0, css: String::new(), local_file: false, page_fps: 0, control_audio: false, shutdown_hidden: false, refresh_active: false, reload_gen: 0, crop: [0.0; 4], flip: [false; 2], scene_ref: 0,
            font: "Segoe UI".into(), font_size: 64.0,
            children: vec![], open: true,
        }
    }
    pub fn at(mut self, x: f64, y: f64, w: f64, h: f64) -> Self { self.x = x; self.y = y; self.w = w; self.h = h; self }
    pub fn scale_pct(&self) -> f64 { let (nw, _) = self.kind.native(); if nw > 0.0 { self.w / nw * 100.0 } else { 100.0 } }
}

#[derive(Clone, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub struct Scene { pub id: u32, pub name: String, pub layers: Vec<Source>, pub background: String }

/// A scene collection, like OBS: a named set of scenes ("VTuber overlays", "Gaming overlays"…).
/// The open collection's scenes live in Studio.scenes; the others wait here.
#[derive(Clone, PartialEq, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Collection { pub name: String, pub scenes: Vec<Scene>, pub program: u32, pub vscenes: Vec<Scene>, pub vprogram: u32 }

#[derive(Clone, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub struct Filter { pub id: u32, pub name: String, pub kind: String, pub enabled: bool, pub amount: f64 }

#[derive(Clone, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub struct Channel {
    pub id: u32, pub name: String, pub volume_db: f64, pub muted: bool,
    /// Ducking: while this channel id (e.g. the mic) has sound, lower this channel by duck_db. 0 = off.
    #[serde(default)] pub duck_under: u32,
    #[serde(default)] pub duck_db: f64,
    pub source: crate::audio::AudioSrc,          // which device this channel listens to
    pub filters: Vec<Filter>,
    /// A Media source's own sound: that source's id (the channel comes and goes with it). 0 = a normal channel.
    #[serde(default)] pub of_source: u32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Sel { None, Scene(u32), Source(u32) }

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Live { Off, Starting, On, Stopping }

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Page { Editor, Widgets, Stats, Settings }

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Side { Properties, Events, Chat }

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Telemetry { pub fps: f64, pub kbps: f64, pub cpu: f64, pub dropped: u32, pub frames: u64, pub live_secs: u64, pub rec_secs: u64, pub rec_mb: f64, pub viewers: u32 }

#[derive(Clone, PartialEq, Debug)]
pub struct Studio {
    pub hidden: bool,                // window minimized or hidden: background work pauses (less CPU)
    pub palette: bool,               // search box (Ctrl+K) open
    pub settings_tab: String,        // which Settings tab is showing (search can jump to one)
    pub import_offer: Vec<crate::scene_import::Found>,   // scene collections found in OBS / Streamlabs, waiting for an answer
    pub import_note: Option<String>,
    pub obs: ObsSettings,            // OBS-style output/video/audio/advanced settings
    pub demo_feed: bool,             // simulated viewers, events and chat (off by default; Settings)
    pub dests: Vec<Destination>,     // multistream: Twitch, Kick, YouTube
    pub golive_open: bool,
    pub perf: Perf,                  // Auto / Quality / Lite (Settings page)
    pub lite: bool,                  // Lite mode in effect right now
    pub hw: Hardware,
    pub atlas: Option<AtlasLink>,   // where Atlas overlays come from: the signed-in Atlas account (account.rs)
    pub vertical: bool,             // editing the vertical scenes (9:16) instead of the normal ones
    /// The scene list you're NOT editing right now (the vertical scenes while editing the normal ones, and
    /// the other way round) and its on-air scene. Swapped with scenes/program by set_vertical().
    pub vscenes: Vec<Scene>, pub vprogram: u32,
    pub dual: bool,                 // show the horizontal and vertical canvases side by side
    pub stream_error: Option<String>, // why going live / recording didn't work (shown until closed)
    pub collection: String,         // name of the open scene collection
    pub others: Vec<Collection>,    // the other scene collections
    pub live_previews: bool,        // show Atlas widgets live in the editor (off: static cards; the stream has them live either way)
    pub mtab: &'static str,         // phones: which panel shows under the canvas (sources, audio, transitions, side)
    pub scenes: Vec<Scene>,
    pub program: u32,           // scene on air
    pub preview: u32,           // scene being edited in Studio Mode
    pub studio_mode: bool,
    pub transition: String, pub transition_ms: f64,
    pub sel: Sel,
    pub live: Live,
    pub recording: bool,
    pub zen: bool,
    pub safe_zones: bool,
    pub channels: Vec<Channel>,
    pub fx_open: Option<(u32, f64, f64)>, // channel id + where to show the popover
    pub add_menu: bool,
    pub page: Page,
    pub side: Side,
    pub title: String, pub category: String,
    pub renaming: Option<u32>,
    pub next_id: u32,
}

impl Studio {
    pub fn demo() -> Self {
        let mut id = 0u32;
        let mut nid = || { id += 1; id };
        let main_layers = vec![
            Source { children: vec![
                Source::new(nid(), Kind::LowerThird, "Lower Third").at(90.0, 860.0, 900.0, 150.0),
                Source::new(nid(), Kind::Alert, "Alert Box").at(0.0, 0.0, 1920.0, 1080.0),
                Source::new(nid(), Kind::Goal, "Goal Bar").at(80.0, 60.0, 600.0, 120.0),
                Source::new(nid(), Kind::Stats, "Stream Stats").at(1100.0, 60.0, 760.0, 120.0),
            ], ..Source::new(nid(), Kind::Folder, "Widgets") },
            Source { radius: 28.0, shadow: true, ..Source::new(nid(), Kind::Capture, "Webcam").at(1380.0, 600.0, 480.0, 270.0) },
            Source::new(nid(), Kind::Window, "Game Capture").at(0.0, 0.0, 1920.0, 1080.0),
        ];
        let chat_layers = vec![
            Source::new(nid(), Kind::ChatBox, "Chat").at(1380.0, 140.0, 450.0, 800.0),
            Source::new(nid(), Kind::EventList, "Recent Events").at(100.0, 680.0, 420.0, 340.0),
            Source { radius: 28.0, ..Source::new(nid(), Kind::Capture, "Webcam (big)").at(100.0, 120.0, 1040.0, 585.0) },
            Source { color: "#141130".into(), ..Source::new(nid(), Kind::Color, "Backdrop") },
        ];
        let brb_layers = vec![
            Source::new(nid(), Kind::Text, "BRB text").at(510.0, 400.0, 900.0, 140.0),
            Source::new(nid(), Kind::ChatBox, "Chat").at(1400.0, 140.0, 450.0, 800.0),
            Source { color: "#120f2c".into(), ..Source::new(nid(), Kind::Color, "Background") },
        ];
        let scene = |id, name: &str, layers| Scene { id, name: name.into(), layers, background: "#05040d".into() };
        let s1 = nid(); let s2 = nid(); let s3 = nid();
        let f = |id, name: &str, kind: &str, amount| Filter { id, name: name.into(), kind: kind.into(), enabled: true, amount };
        use crate::audio::AudioSrc;
        let ch = |id, name: &str, db, source, filters| Channel { id, name: name.into(), volume_db: db, muted: false, source, filters, duck_under: 0, duck_db: 12.0, of_source: 0 };
        // Like OBS: your default mic and your desktop audio (what you hear). "+ Audio" adds any other device.
        let channels = vec![
            ch(nid(), "Mic / Aux", 0.0, AudioSrc::Input(String::new()), vec![f(nid(), "Noise Suppression", "RNNoise", 70.0)]),
            ch(nid(), "Desktop Audio", -6.0, AudioSrc::Output(String::new()), vec![]),
        ];
        // Your voice on top: desktop audio dips 12 dB whenever the mic has sound.
        let mut channels = channels; let mic = channels[0].id; channels[1].duck_under = mic;
        Studio {
            scenes: vec![scene(s1, "Main Stream", main_layers), scene(s2, "Just Chatting", chat_layers), scene(s3, "BRB", brb_layers)],
            program: s1, preview: s1, studio_mode: false, transition: "Fade".into(), transition_ms: 300.0,
            sel: Sel::None, live: Live::Off, recording: false, zen: false, safe_zones: true,
            channels, fx_open: None, add_menu: false, page: Page::Editor, side: Side::Properties,
            title: "Ranked grind to Diamond | !socials".into(), category: "Valorant".into(),
            renaming: None, next_id: id + 1, atlas: None, vertical: false, vscenes: vec![], vprogram: 0, dual: true, mtab: "sources", live_previews: true, collection: "Main".into(), others: vec![], stream_error: None,
            perf: Perf::load(), lite: false, hw: Hardware::detect(),
            dests: Destination::load_all(), golive_open: false, demo_feed: false, obs: ObsSettings::default(),
            import_offer: vec![], import_note: None,
            hidden: false, palette: false, settings_tab: "General".into(),
        }
    }

    pub fn new_id(&mut self) -> u32 { self.next_id += 1; self.next_id }
    fn scene_by(&self, id: u32) -> &Scene { self.scenes.iter().find(|s| s.id == id).unwrap_or(&self.scenes[0]) }
    pub fn program_scene(&self) -> &Scene { self.scene_by(self.program) }
    /// The scene you're editing: Preview in Studio Mode, otherwise Program.
    pub fn edit_id(&self) -> u32 { if self.studio_mode { self.preview } else { self.program } }
    pub fn edit_scene(&self) -> &Scene { self.scene_by(self.edit_id()) }
    pub fn edit_scene_mut(&mut self) -> &mut Scene { let e = self.edit_id(); let i = self.scenes.iter().position(|s| s.id == e).unwrap_or(0); &mut self.scenes[i] }
    /// Clicking a scene: in Studio Mode it goes to Preview; otherwise it cuts straight to Program.
    pub fn pick_scene(&mut self, id: u32) { if self.studio_mode { self.preview = id } else { self.program = id; self.preview = id } }
    /// Studio Mode's Transition button: Preview goes on air, the old Program becomes Preview (like OBS).
    pub fn transition_now(&mut self) { let p = self.program; self.program = self.preview; self.preview = p; }

    /// Finds a layer (at any depth) in any scene.
    pub fn source(&self, id: u32) -> Option<&Source> {
        fn find(v: &[Source], id: u32) -> Option<&Source> { for s in v { if s.id == id { return Some(s); } if let Some(c) = find(&s.children, id) { return Some(c); } } None }
        self.scenes.iter().find_map(|sc| find(&sc.layers, id))
    }
    pub fn source_mut(&mut self, id: u32) -> Option<&mut Source> {
        fn find(v: &mut [Source], id: u32) -> Option<&mut Source> { for s in v.iter_mut() { if s.id == id { return Some(s); } if let Some(c) = find(&mut s.children, id) { return Some(c); } } None }
        self.scenes.iter_mut().find_map(|sc| find(&mut sc.layers, id))
    }
    /// The scene a layer lives in.
    pub fn scene_of(&self, id: u32) -> Option<u32> {
        fn has(v: &[Source], id: u32) -> bool { v.iter().any(|s| s.id == id || has(&s.children, id)) }
        self.scenes.iter().find(|sc| has(&sc.layers, id)).map(|sc| sc.id)
    }
    /// The list a layer sits in and its index there, so it can be moved or removed.
    fn parent_list_mut(&mut self, id: u32) -> Option<(&mut Vec<Source>, usize)> {
        fn find(v: &mut Vec<Source>, id: u32) -> Option<(&mut Vec<Source>, usize)> {
            if let Some(i) = v.iter().position(|s| s.id == id) { return Some((v, i)); }
            for s in v.iter_mut() { if let Some(r) = find(&mut s.children, id) { return Some(r); } }
            None
        }
        for sc in self.scenes.iter_mut() { if let Some(r) = find(&mut sc.layers, id) { return Some(r); } }
        None
    }
    pub fn remove(&mut self, id: u32) -> Option<Source> { let (v, i) = self.parent_list_mut(id)?; Some(v.remove(i)) }
    /// Up = drawn above the layer before it (lists are top-first).
    pub fn nudge_order(&mut self, id: u32, up: bool) {
        if let Some((v, i)) = self.parent_list_mut(id) { if up && i > 0 { v.swap(i, i - 1) } else if !up && i + 1 < v.len() { v.swap(i, i + 1) } }
    }
    /// Drag and drop in the Sources list. `into`: drop inside a folder; otherwise before/after `target`.
    pub fn move_layer(&mut self, id: u32, target: u32, after: bool, into: bool) {
        if id == target { return; }
        if let Some(s) = self.source(id) { if contains(&s.children, target) { return; } } // a folder can't go inside itself
        let Some(item) = self.remove(id) else { return };
        if into {
            if let Some(f) = self.source_mut(target) { f.children.insert(0, item); f.open = true; return; }
        } else if let Some((v, i)) = self.parent_list_mut(target) { v.insert(if after { i + 1 } else { i }, item); return; }
        self.edit_scene_mut().layers.insert(0, item); // target vanished: put it back on top
    }
    /// Refresh: browser sources and widgets load their page again (browser sources without the cache, like OBS's
    /// "Refresh cache of current page"), in the editor and the stream. `only`: that source and its copies in other
    /// scenes (the same page stays one page); None: every one on both canvases. Returns how many.
    pub fn refresh_pages(&mut self, only: Option<u32>) -> usize {
        let pick = match only { Some(id) => match self.source(id) { Some(s) if s.kind.is_page() => Some((s.kind, s.url.trim().to_string(), s.ov.clone())), _ => return 0 }, None => None };
        fn walk(v: &mut [Source], pick: &Option<(Kind, String, String)>, n: &mut usize) {
            for s in v.iter_mut() {
                let hit = s.kind.is_page() && match pick { None => true, Some((k, u, o)) => s.kind == *k && if *k == Kind::Browser { s.url.trim() == u } else { s.ov == *o } };
                if hit { s.reload_gen = s.reload_gen.wrapping_add(1).max(1); *n += 1; }
                walk(&mut s.children, pick, n);
            }
        }
        let mut n = 0;
        for sc in self.scenes.iter_mut().chain(self.vscenes.iter_mut()) { walk(&mut sc.layers, &pick, &mut n); }
        n
    }
    /// Any browser source or widget on either canvas (Refresh all has something to do).
    pub fn has_pages(&self) -> bool {
        fn any(v: &[Source]) -> bool { v.iter().any(|s| s.kind.is_page() || any(&s.children)) }
        self.scenes.iter().chain(self.vscenes.iter()).any(|sc| any(&sc.layers))
    }
    /// Drag and drop in the Scenes list: `id` goes before or after `target` (keys 1–9 follow this order).
    pub fn move_scene(&mut self, id: u32, target: u32, after: bool) {
        if id == target { return; }
        let Some(from) = self.scenes.iter().position(|s| s.id == id) else { return };
        if !self.scenes.iter().any(|s| s.id == target) { return; }
        let sc = self.scenes.remove(from);
        let i = self.scenes.iter().position(|s| s.id == target).unwrap_or(0);
        self.scenes.insert(if after { i + 1 } else { i }, sc);
    }
    /// Move up / Move down in the Scenes list.
    pub fn nudge_scene(&mut self, id: u32, up: bool) {
        if let Some(i) = self.scenes.iter().position(|s| s.id == id) { if up && i > 0 { self.scenes.swap(i, i - 1) } else if !up && i + 1 < self.scenes.len() { self.scenes.swap(i, i + 1) } }
    }
    /// A scene's visible layers, bottom first, with folder visibility/lock passed down.
    pub fn draw_list(&self, scene: u32) -> Vec<(Source, bool)> { Self::draw_list_in(&self.scenes, scene) }
    /// A scene's visible layers (bottom first) from any scene list.
    pub fn draw_list_in(list: &[Scene], scene: u32) -> Vec<(Source, bool)> {
        fn walk(v: &[Source], vis: bool, lock: bool, out: &mut Vec<(Source, bool)>) {
            for s in v.iter().rev() {
                if s.kind == Kind::Folder { walk(&s.children, vis && s.visible, lock || s.locked, out); }
                else if vis && s.visible { out.push((s.clone(), lock || s.locked)); }
            }
        }
        let Some(sc) = list.iter().find(|s| s.id == scene).or(list.first()) else { return vec![] };
        let mut out = vec![]; walk(&sc.layers, true, false, &mut out); out
    }
    /// The normal (16:9) scene list and its on-air scene, whichever list you're editing.
    pub fn main_list(&self) -> (&[Scene], u32) { if self.vertical { (&self.vscenes, self.vprogram) } else { (&self.scenes, self.program) } }
    /// The vertical (9:16) scene list and its on-air scene (empty if you haven't made vertical scenes yet).
    pub fn vertical_list(&self) -> (&[Scene], u32) { if self.vertical { (&self.scenes, self.program) } else { (&self.vscenes, self.vprogram) } }
    /// The list you're not editing: (scenes, on-air id). For the side-by-side canvas.
    pub fn other_list(&self) -> (&[Scene], u32) { (&self.vscenes, self.vprogram) }
    /// Size of the canvas being edited: 1920×1080, or 1080×1920 for vertical.
    /// A scene's layers as they sit on the canvas that ISN'T being edited (for the side-by-side view).
    pub fn draw_list_other(&self, scene: u32) -> Vec<(Source, bool)> {
        let to_vertical = !self.vertical;
        self.draw_list(scene).into_iter().map(|(mut s, l)| {
            let r = s.alt.unwrap_or_else(|| default_alt(s.kind, [s.x, s.y, s.w, s.h], to_vertical));
            s.x = r[0]; s.y = r[1]; s.w = r[2]; s.h = r[3];
            (s, l)
        }).collect()
    }
    pub fn canvas_wh(&self) -> (f64, f64) { if self.vertical { (1080.0, 1920.0) } else { (1920.0, 1080.0) } }
    /// Switch between editing the horizontal and the vertical canvas. Each source keeps its own place on
    /// both; the first time it's shown vertically it's worked out from the horizontal layout.
    pub fn set_vertical(&mut self, v: bool) {
        if self.vertical == v { return; }
        if v && self.vscenes.is_empty() { self.make_vertical_scenes(); }
        std::mem::swap(&mut self.scenes, &mut self.vscenes);
        std::mem::swap(&mut self.program, &mut self.vprogram);
        if !self.scenes.iter().any(|s| s.id == self.program) { self.program = self.scenes.first().map(|s| s.id).unwrap_or(0); }
        self.preview = self.program;
        self.sel = Sel::None;
        self.vertical = v;
    }
    /// The first time you open the vertical scenes: a vertical version of each scene (new ids), placed like
    /// the vertical layout it had before (or fitted to 9:16).
    pub fn make_vertical_scenes(&mut self) {
        let copy = vertical_copy;
        let mut next = self.next_id;
        let mut out = vec![];
        let mut map = vec![];
        for sc in &self.scenes {
            next += 1;
            let id = next;
            map.push((sc.id, id));
            out.push(Scene { id, name: sc.name.clone(), layers: copy(&sc.layers, &mut next), background: sc.background.clone() });
        }
        // Scene sources inside point at the vertical versions.
        fn fix(v: &mut [Source], map: &[(u32, u32)]) { for s in v.iter_mut() { if s.kind == Kind::Scene { if let Some(m) = map.iter().find(|m| m.0 == s.scene_ref) { s.scene_ref = m.1; } } fix(&mut s.children, map); } }
        for sc in out.iter_mut() { fix(&mut sc.layers, &map); }
        if out.is_empty() { next += 1; out.push(Scene { id: next, name: "Vertical 1".into(), layers: vec![], background: "#05040d".into() }); }
        self.vprogram = map.iter().find(|m| m.0 == self.program).map(|m| m.1).unwrap_or(out[0].id);
        self.vscenes = out;
        self.next_id = next + 1;
    }
    /// The vertical canvas's on-air scene when it's empty while the 16:9 scene of the same name has layers (OBS's
    /// Aitum Vertical makes a vertical scene for each scene, empty until you set it up): (its id, that name).
    pub fn empty_vertical_twin(&self) -> Option<(u32, String)> {
        let (v, vp) = self.vertical_list();
        let normal = if self.vertical { &self.vscenes } else { &self.scenes };
        let sc = v.iter().find(|s| s.id == vp).or(v.first())?;
        if !layers_empty(&sc.layers) { return None; }
        normal.iter().find(|x| same_scene_name(&x.name, &sc.name) && !layers_empty(&x.layers)).map(|x| (sc.id, x.name.clone()))
    }
    /// Gives that empty vertical scene the 16:9 scene's layout, centered like the first time you open vertical.
    pub fn fill_vertical_scene(&mut self, vid: u32) {
        let mut next = self.next_id;
        let (normal, vertical) = if self.vertical { (&self.vscenes, &mut self.scenes) } else { (&self.scenes, &mut self.vscenes) };
        fill_empty_verticals(normal, vertical, &mut next, Some(vid));
        self.next_id = next + 1;
    }
    pub fn add_source(&mut self, kind: Kind) {
        let id = self.new_id();
        let n = self.edit_scene().layers.iter().filter(|s| s.kind == kind).count();
        let name = if n == 0 { kind.label().to_string() } else { format!("{} {}", kind.label(), n + 1) };
        let mut s = Source::new(id, kind, &name);
        if kind == Kind::Color { s.color = "#1d1846".into(); }
        if kind == Kind::Text { s.color = "#ffffff".into(); }
        if kind == Kind::Browser { s.url = String::new(); s.w = 800.0; s.h = 600.0; s.css = OBS_BROWSER_CSS.into(); }
        if kind == Kind::Game { s.dev = "fullscreen".into(); s.x = 0.0; s.y = 0.0; }
        if kind == Kind::Scene { s.scene_ref = self.scenes.iter().find(|x| x.id != self.edit_id()).map(|x| x.id).unwrap_or(0); s.x = 0.0; s.y = 0.0; }
        if matches!(kind, Kind::Image | Kind::Media | Kind::Slideshow | Kind::Game | Kind::Scene) { s.radius = 0.0; s.shadow = false; }
        if self.vertical {
            let (cw, ch) = self.canvas_wh();
            if s.w >= 1900.0 && s.h >= 1060.0 { s.x = 0.0; s.y = 0.0; s.w = cw; s.h = ch; }
            else { if s.w > cw { let k = cw / s.w; s.w *= k; s.h *= k; } s.x = ((cw - s.w) / 2.0).round(); s.y = ((ch - s.h) / 2.0).round(); }
        }
        self.edit_scene_mut().layers.insert(0, s);
        self.sel = Sel::Source(id);
        self.add_menu = false;
        self.side = Side::Properties;
    }
    /// VTuber Model: the virtual camera from VTube Studio, VSeeFace, Warudo… with AI chroma key (an AI cutout
    /// of the model plus the green key, so green parts of the model don't get cut out). Tall, bottom right.
    pub fn add_vtuber(&mut self) {
        self.add_source(Kind::Capture);
        let (cw, ch) = self.canvas_wh();
        let Sel::Source(id) = self.sel else { return };
        if let Some(s) = self.source_mut(id) {
            // Live2D built in by default; switch to a VSeeFace / virtual camera in Properties.
            s.name = "VTuber Model".into(); s.vtuber = true; s.live2d = true;
            s.chroma = false; s.chroma_color = "#00ff00".into(); s.chroma_similarity = 40.0;
            s.ai_bg = "Off".into();
            s.radius = 0.0; s.shadow = false;
            let h = (ch * 0.85).round(); let w = (h * 16.0 / 9.0).min(cw).round();
            s.w = w; s.h = h; s.x = (cw - w).max(0.0).round(); s.y = ch - h;
            if cw < ch { s.x = ((cw - w) / 2.0).round(); }
        }
    }
    /// The Live2D toggle (phone Studio tab): shows or hides your Live2D avatar in this scene, adding one the first time.
    pub fn toggle_live2d(&mut self) {
        fn find(v: &[Source]) -> Option<u32> { for s in v { if s.live2d { return Some(s.id); } if let Some(i) = find(&s.children) { return Some(i); } } None }
        if let Some(id) = find(&self.edit_scene().layers) {
            if let Some(s) = self.source_mut(id) { s.visible = !s.visible; }
            return;
        }
        self.add_vtuber();
        let Sel::Source(id) = self.sel else { return };
        if let Some(s) = self.source_mut(id) { s.live2d = true; s.name = "Live2D Avatar".into(); s.chroma = false; s.ai_bg = "Off".into(); }
    }
    /// Is there a visible Live2D avatar in the scene being edited?
    pub fn live2d_on(&self) -> bool {
        fn find(v: &[Source]) -> bool { v.iter().any(|s| (s.live2d && s.visible) || find(&s.children)) }
        find(&self.edit_scene().layers)
    }
    // ---- Scene collections ----
    /// Every collection: (name, its scenes as (id, name), whether it's the open one). Open one first.
    pub fn collections(&self) -> Vec<(String, Vec<(u32, String)>, bool)> {
        let mut v = vec![(self.collection.clone(), self.main_list().0.iter().map(|s| (s.id, s.name.clone())).collect(), true)];
        for c in &self.others { v.push((c.name.clone(), c.scenes.iter().map(|s| (s.id, s.name.clone())).collect(), false)); }
        v
    }
    fn unique_collection_name(&self, want: &str) -> String {
        let base = { let t = want.trim(); if t.is_empty() { "Collection" } else { t } }.chars().take(50).collect::<String>();
        let taken = |n: &str| self.collection.eq_ignore_ascii_case(n) || self.others.iter().any(|c| c.name.eq_ignore_ascii_case(n));
        if !taken(&base) { return base; }
        (2..).map(|i| format!("{base} {i}")).find(|n| !taken(n)).unwrap_or(base)
    }
    /// Open another collection (optionally straight to one of its scenes).
    pub fn switch_collection(&mut self, name: &str, scene: Option<u32>) {
        if name != self.collection {
            let Some(i) = self.others.iter().position(|c| c.name == name) else { return };
            let vertical = self.vertical;
            self.set_vertical(false);   // collections are kept in the horizontal layout
            let next = self.others.remove(i);
            let cur = Collection { name: std::mem::take(&mut self.collection), scenes: std::mem::take(&mut self.scenes), program: self.program, vscenes: std::mem::take(&mut self.vscenes), vprogram: self.vprogram };
            self.others.push(cur);
            self.collection = next.name;
            self.scenes = next.scenes;
            self.vscenes = next.vscenes;
            self.vprogram = next.vprogram;
            if self.scenes.is_empty() { let id = self.new_id(); self.scenes.push(Scene { id, name: "Scene 1".into(), layers: vec![], background: "#05040d".into() }); }
            self.program = if self.scenes.iter().any(|s| s.id == next.program) { next.program } else { self.scenes[0].id };
            self.preview = self.program;
            self.sel = Sel::None;
            self.set_vertical(vertical);
        }
        if let Some(id) = scene.filter(|id| self.scenes.iter().any(|s| s.id == *id)) { self.pick_scene(id); self.sel = Sel::Scene(id); }
    }
    /// A new, empty collection (opened right away).
    pub fn new_collection(&mut self, name: &str) {
        let name = self.unique_collection_name(name);
        let id = self.new_id();
        self.others.push(Collection { name: name.clone(), scenes: vec![Scene { id, name: "Scene 1".into(), layers: vec![], background: "#05040d".into() }], program: id, vscenes: vec![], vprogram: 0 });
        self.switch_collection(&name, None);
    }
    pub fn rename_collection(&mut self, name: &str) {
        let t = name.trim();
        if t.is_empty() || t == self.collection { return; }
        let cur = std::mem::take(&mut self.collection);
        self.collection = self.unique_collection_name(t);
        if self.collection.is_empty() { self.collection = cur; }
    }
    /// Deletes one scene from a collection (the open one or another). A collection keeps at least one scene.
    pub fn delete_scene_from(&mut self, collection: &str, id: u32) {
        if collection == self.collection {
            let was = self.vertical;
            if was { self.set_vertical(false); }
            self.remove_scene(id);
            if was { self.set_vertical(true); }
        } else if let Some(c) = self.others.iter_mut().find(|c| c.name == collection) {
            if c.scenes.len() > 1 { c.scenes.retain(|s| s.id != id); if c.program == id { c.program = c.scenes[0].id; } }
        }
    }
    /// Deletes a collection. Deleting the open one opens another first; deleting the only one leaves an empty "Main".
    pub fn remove_collection(&mut self, name: &str) {
        if name != self.collection { self.others.retain(|c| c.name != name); return; }
        if let Some(next) = self.others.first().map(|c| c.name.clone()) {
            self.switch_collection(&next, None);
            self.others.retain(|c| c.name != name);
        } else {
            // Both canvases start over (while editing the vertical one, the horizontal scenes are the other list).
            let vertical = self.vertical;
            self.set_vertical(false);
            let id = self.new_id();
            self.scenes = vec![Scene { id, name: "Scene 1".into(), layers: vec![], background: "#05040d".into() }];
            self.vscenes.clear(); self.vprogram = 0;
            self.program = id; self.preview = id; self.sel = Sel::None;
            self.collection = "Main".into();
            self.set_vertical(vertical);
        }
    }
    /// Import scene collections from OBS Studio / Streamlabs: each one becomes its own collection (named like it
    /// was there), audio devices are added to the mixer, and the first one opens.
    pub fn import_collections(&mut self, found: &[crate::scene_import::Found]) -> String {
        let (mut made, mut skipped, mut errors) = (vec![], Vec::<String>::new(), vec![]);
        let mut next = self.next_id;
        for f in found {
            match crate::scene_import::load_split(f, &mut next) {
                Ok((mut scenes, vscenes, chans, k)) if !scenes.is_empty() || !vscenes.is_empty() => {
                    if scenes.is_empty() { scenes.push(Scene { id: { next += 1; next }, name: "Scene 1".into(), layers: vec![], background: "#000000".into() }); }
                    skipped.extend(k);
                    let name = self.unique_collection_name(&f.name);
                    let program = scenes[0].id;
                    let n = scenes.len();
                    let vn = vscenes.len();
                    let vprogram = vscenes.first().map(|s| s.id).unwrap_or(0);
                    self.others.push(Collection { name: name.clone(), scenes, program, vscenes, vprogram });
                    for c in chans { if !self.channels.iter().any(|x| x.source == c.source) { self.channels.push(c); } }
                    made.push(if vn > 0 { format!("“{name}” ({n} scene{} + {vn} vertical)", if n == 1 { "" } else { "s" }) } else { format!("“{name}” ({n} scene{})", if n == 1 { "" } else { "s" }) });
                }
                Ok(_) => errors.push(format!("{} ({}): no scenes", f.name, f.app)),
                Err(e) => errors.push(format!("{} ({}): {e}", f.name, f.app)),
            }
        }
        self.next_id = next + 1;
        if made.is_empty() { return if errors.is_empty() { "No OBS Studio or Streamlabs scene collections were found on this PC.".into() } else { format!("Couldn't import: {}", errors.join(", ")) }; }
        let first = self.others[self.others.len() - made.len()].name.clone();
        self.switch_collection(&first, None);
        let mut msg = format!("Imported {} scene collection{}: {}. Switch between them with the Scene Collection button above the scenes.", made.len(), if made.len() == 1 { "" } else { "s" }, made.join(", "));
        if !skipped.is_empty() { msg.push_str(&format!(" {} source{} had no match yet and {} left out: {}.", skipped.len(), if skipped.len() == 1 { "" } else { "s" }, if skipped.len() == 1 { "was" } else { "were" }, skipped.join(", "))); }
        if !errors.is_empty() { msg.push_str(&format!(" Couldn't read: {}", errors.join(", "))); }
        msg
    }
    /// "Add existing": a copy of a source from any scene (folders with everything inside) on top of this scene.
    /// Add existing…: the source (from this canvas or the other one) into the scene being edited. Browser sources and
    /// widgets with the same page are one running overlay (like one OBS source in several scenes), and the same
    /// camera or capture card is one device. From the other canvas, it's fitted into this one.
    pub fn add_existing(&mut self, id: u32) {
        fn find(v: &[Source], id: u32) -> Option<&Source> { for s in v { if s.id == id { return Some(s); } if let Some(c) = find(&s.children, id) { return Some(c); } } None }
        let (src, other) = match self.source(id).cloned() {
            Some(x) => (x, false),
            None => match self.vscenes.iter().find_map(|sc| find(&sc.layers, id)).cloned() { Some(x) => (x, true), None => return },
        };
        fn renumber(s: &mut Source, next: &mut u32) { *next += 1; s.id = *next; for c in s.children.iter_mut() { renumber(c, next); } }
        let mut copy = src;
        if other {
            // Fitted into this canvas, keeping its shape (never bigger than it was), centered.
            let (cw, ch) = if self.vertical { (1080.0, 1920.0) } else { (1920.0, 1080.0) };
            let k = (cw / copy.w.max(1.0)).min(ch / copy.h.max(1.0)).min(1.0);
            let (ox, oy) = (copy.x, copy.y);
            let (nx, ny) = ((cw - copy.w * k) / 2.0, (ch - copy.h * k) / 2.0);
            fn place(s: &mut Source, ox: f64, oy: f64, nx: f64, ny: f64, k: f64) {
                s.x = ((s.x - ox) * k + nx).round(); s.y = ((s.y - oy) * k + ny).round(); s.w = (s.w * k).round(); s.h = (s.h * k).round(); s.alt = None;
                for c in s.children.iter_mut() { place(c, ox, oy, nx, ny, k); }
            }
            place(&mut copy, ox, oy, nx, ny, k);
        }
        let mut next = self.next_id;
        renumber(&mut copy, &mut next);
        self.next_id = next;
        let nid = copy.id;
        self.edit_scene_mut().layers.insert(0, copy);
        self.sel = Sel::Source(nid);
        self.add_menu = false;
        self.side = Side::Properties;
    }
    /// Audio Input / Output Capture from the Sources menu: a new mixer channel (default device; change it in the mixer).
    pub fn add_audio(&mut self, output: bool) {
        let id = self.new_id();
        let n = self.channels.len() + 1;
        let name = if output { format!("Audio Output {n}") } else { format!("Audio Input {n}") };
        let source = if output { crate::audio::AudioSrc::Output(String::new()) } else { crate::audio::AudioSrc::Input(String::new()) };
        self.channels.push(Channel { id, name, volume_db: 0.0, muted: false, source, filters: vec![], duck_under: 0, duck_db: 12.0, of_source: 0 });
        self.add_menu = false;
    }
    /// Media sources with a file, in both scene lists: (source id, name, file, loops).
    pub fn media_sources(&self) -> Vec<(u32, String, String, bool)> {
        fn walk(v: &[Source], out: &mut Vec<(u32, String, String, bool)>) {
            // One per file: the same video on the 16:9 and the vertical canvas (or in two scenes) is one sound, as in OBS.
            for s in v { if s.kind == Kind::Media && !s.file.trim().is_empty() && !out.iter().any(|m| m.0 == s.id || (m.2 == s.file && m.3 == s.looping)) { out.push((s.id, s.name.clone(), s.file.clone(), s.looping)); } walk(&s.children, out); }
        }
        let mut out = vec![];
        for sc in self.scenes.iter().chain(self.vscenes.iter()) { walk(&sc.layers, &mut out); }
        out
    }
    /// Ids of the visible sources on air right now (normal and vertical on-air scenes, nested scenes included).
    pub fn on_air_sources(&self) -> std::collections::HashSet<u32> {
        // A nested scene can be on the other canvas (a vertical scene holding a 16:9 one).
        fn add(all: [&[Scene]; 2], scene: u32, depth: u32, out: &mut std::collections::HashSet<u32>) {
            let Some(list) = all.into_iter().find(|l| l.iter().any(|x| x.id == scene)) else { return };
            for (s, _) in Studio::draw_list_in(list, scene) {
                out.insert(s.id);
                if s.kind == Kind::Scene && depth < 3 && s.scene_ref != scene { add(all, s.scene_ref, depth + 1, out); }
            }
        }
        let mut out = std::collections::HashSet::new();
        let all: [&[Scene]; 2] = [&self.scenes, &self.vscenes];
        let (_, mp) = self.main_list(); add(all, mp, 0, &mut out);
        let (v, vp) = self.vertical_list(); if !v.is_empty() { add(all, vp, 0, &mut out); }
        out
    }
    /// The media files on air right now (a Media source's sound plays while any source with its file is on air).
    pub fn on_air_media(&self) -> std::collections::HashSet<(String, bool)> {
        let on = self.on_air_sources();
        fn walk(v: &[Source], on: &std::collections::HashSet<u32>, out: &mut std::collections::HashSet<(String, bool)>) {
            for s in v { if s.kind == Kind::Media && on.contains(&s.id) && !s.file.trim().is_empty() { out.insert((s.file.clone(), s.looping)); } walk(&s.children, on, out); }
        }
        let mut out = std::collections::HashSet::new();
        for sc in self.scenes.iter().chain(self.vscenes.iter()) { walk(&sc.layers, &on, &mut out); }
        out
    }
    /// Media channels don't match the Media sources (one was added, removed or changed).
    pub fn media_channels_stale(&self, media: &[(u32, String, String, bool)]) -> bool {
        let have: Vec<&Channel> = self.channels.iter().filter(|c| c.of_source != 0 && c.of_source != BROWSER_AUDIO).collect();
        have.len() != media.len() || media.iter().any(|(id, _, file, lp)| !have.iter().any(|c| c.of_source == *id && c.source == crate::audio::AudioSrc::Media(file.clone(), *lp)))
    }
    /// One mixer channel per Media source (kept: its volume, mute, filters; renamed sources keep their channel).
    pub fn sync_media_channels(&mut self, media: &[(u32, String, String, bool)]) {
        // A channel whose source went away while its file is still used (by a copy) moves to that one, settings kept.
        for (id, _, file, lp) in media {
            if self.channels.iter().any(|c| c.of_source == *id) { continue; }
            let src = crate::audio::AudioSrc::Media(file.clone(), *lp);
            if let Some(c) = self.channels.iter_mut().find(|c| c.of_source != 0 && c.of_source != BROWSER_AUDIO && c.source == src && !media.iter().any(|m| m.0 == c.of_source)) { c.of_source = *id; }
        }
        self.channels.retain(|c| c.of_source == 0 || c.of_source == BROWSER_AUDIO || media.iter().any(|m| m.0 == c.of_source));
        for (id, name, file, lp) in media {
            let src = crate::audio::AudioSrc::Media(file.clone(), *lp);
            if let Some(c) = self.channels.iter_mut().find(|c| c.of_source == *id) { if c.source != src { c.source = src; } continue; }
            let cid = self.new_id();
            self.channels.push(Channel { id: cid, name: name.clone(), volume_db: 0.0, muted: false, source: src, filters: vec![], duck_under: 0, duck_db: 12.0, of_source: *id });
        }
    }
    /// Application Audio Capture: a mixer channel for one app; its settings open so you can pick the app.
    pub fn add_app_audio(&mut self) {
        let id = self.new_id();
        self.channels.push(Channel { id, name: "Application Audio".into(), volume_db: 0.0, muted: false, source: crate::audio::AudioSrc::App(String::new()), filters: vec![], duck_under: 0, duck_db: 12.0, of_source: 0 });
        self.add_menu = false;
        self.fx_open = Some((id, 640.0, 520.0));
    }
    /// Any browser source has "Control audio via OBS" on (its sound gets a mixer channel).
    pub fn browser_audio_wanted(&self) -> bool {
        fn walk(v: &[Source]) -> bool { v.iter().any(|s| (s.kind == Kind::Browser && s.control_audio && browser_url_ok(&s.url)) || walk(&s.children)) }
        self.scenes.iter().chain(self.vscenes.iter()).any(|sc| walk(&sc.layers))
    }
    /// Adds or removes the "Browser Audio" mixer channel to match. True if it changed.
    pub fn sync_browser_channel(&mut self) -> bool {
        let want = self.browser_audio_wanted();
        let have = self.channels.iter().any(|c| c.of_source == BROWSER_AUDIO);
        if want == have { return false; }
        if want {
            let id = self.new_id();
            self.channels.push(Channel { id, name: "Browser Audio".into(), volume_db: 0.0, muted: false, source: crate::audio::AudioSrc::Browser, filters: vec![], duck_under: 0, duck_db: 12.0, of_source: BROWSER_AUDIO });
        } else { self.channels.retain(|c| c.of_source != BROWSER_AUDIO); }
        true
    }
    /// Every source in every scene (for "Add existing"): (id, name, scene name).
    /// What Add existing… offers: every source on both canvases, each overlay, file or device once (where it's
    /// used: the first scene, and how many more).
    pub fn all_sources(&self) -> Vec<(u32, String, String, Kind)> {
        fn same(s: &Source) -> String { format!("{:?}|{}|{}|{}|{}|{}|{}", s.kind, s.name, s.url, s.file, s.dev, s.ov, s.text) }
        fn walk(v: &[Source], scene: &str, out: &mut Vec<(u32, String, String, Kind)>, seen: &mut Vec<(String, usize, usize)>) {
            for s in v {
                let k = same(s);
                match seen.iter_mut().find(|x| x.0 == k) { Some(x) => x.2 += 1, None => { seen.push((k, out.len(), 1)); out.push((s.id, s.name.clone(), scene.to_string(), s.kind)); } }
                walk(&s.children, scene, out, seen);
            }
        }
        let (mut out, mut seen) = (vec![], vec![]);
        for sc in &self.scenes { walk(&sc.layers, &sc.name, &mut out, &mut seen); }
        let other = if self.vertical { "16:9" } else { "9:16" };
        for sc in &self.vscenes { walk(&sc.layers, &format!("{} ({other})", sc.name), &mut out, &mut seen); }
        for (_, i, n) in seen { if n > 1 { out[i].2 = format!("{} +{}", out[i].2, n - 1); } }
        out
    }
    pub fn add_scene(&mut self) {
        let id = self.new_id();
        // The next free "Scene N" (after deleting one, the count alone would repeat a name; the Stream Deck picks scenes by name).
        let name = (self.scenes.len() + 1..).map(|n| format!("Scene {n}")).find(|n| !self.scenes.iter().any(|s| s.name.eq_ignore_ascii_case(n))).unwrap_or_default();
        self.scenes.push(Scene { id, name, layers: vec![], background: "#05040d".into() });
        self.pick_scene(id); self.sel = Sel::Scene(id); self.side = Side::Properties;
    }
    pub fn remove_scene(&mut self, id: u32) {
        if self.scenes.len() <= 1 { return; }
        self.scenes.retain(|x| x.id != id);
        let first = self.scenes[0].id;
        if self.program == id { self.program = first; }
        if self.preview == id { self.preview = self.program; }
        self.sel = Sel::None;
    }
}

/// Swap every source's place with its place on the other canvas. `to_vertical`: which way we're going
/// (for sources that have never been placed on the other canvas yet).
pub fn swap_layout(v: &mut [Source], to_vertical: bool) {
    for s in v.iter_mut() {
        let cur = [s.x, s.y, s.w, s.h];
        let other = s.alt.unwrap_or_else(|| default_alt(s.kind, cur, to_vertical));
        s.x = other[0]; s.y = other[1]; s.w = other[2]; s.h = other[3];
        s.alt = Some(cur);
        swap_layout(&mut s.children, to_vertical);
    }
}
/// Where a source goes on the other canvas the first time: full-canvas sources fill it (a game is cropped
/// to the middle, like a phone shows it); everything else keeps its size ratio and relative place.
pub fn default_alt(kind: Kind, r: [f64; 4], to_vertical: bool) -> [f64; 4] {
    if to_vertical { let _ = kind; return center_on_vertical(r); }
    let (fw, fh, tw, th) = if to_vertical { (1920.0, 1080.0, 1080.0, 1920.0) } else { (1080.0, 1920.0, 1920.0, 1080.0) };
    let full = r[2] >= fw - 20.0 && r[3] >= fh - 20.0;
    if full {
        return if matches!(kind, Kind::Game | Kind::Webcam | Kind::Image | Kind::Capture | Kind::Display | Kind::Window) {
            let k = (tw / r[2]).max(th / r[3]); let (w, h) = (r[2] * k, r[3] * k);
            [((tw - w) / 2.0).round(), ((th - h) / 2.0).round(), w.round(), h.round()]
        } else { [0.0, 0.0, tw, th] };
    }
    let k = (tw / fw).min(th / fh).max(if to_vertical { 0.75 } else { 0.5625 });
    let (w, h) = ((r[2] * k).min(tw), (r[3] * k).min(th));
    let cx = (r[0] + r[2] / 2.0) / fw * tw; let cy = (r[1] + r[3] / 2.0) / fh * th;
    [(cx - w / 2.0).clamp(0.0, tw - w).round(), (cy - h / 2.0).clamp(0.0, th - h).round(), w.round(), h.round()]
}

/// A 16:9 layout onto the 1080×1920 canvas without stretching: everything keeps its size and the 1920×1080
/// picture sits in the middle (full-screen layers stay 1920×1080, centered; the sides fall outside).
/// Smaller layers keep their place relative to the middle, nudged inside the frame if they'd fall off.
pub fn center_on_vertical(r: [f64; 4]) -> [f64; 4] {
    let (dx, dy) = ((1080.0 - 1920.0) / 2.0, (1920.0 - 1080.0) / 2.0);
    let full = r[2] >= 1900.0 && r[3] >= 1060.0;
    let mut x = r[0] + dx;
    if !full && r[2] <= 1080.0 { x = x.clamp(0.0, 1080.0 - r[2]); }
    [x.round(), (r[1] + dy).round(), r[2].round(), r[3].round()]
}

/// OBS's default custom CSS for a browser source (see-through page, no margins or scrollbars).
pub const OBS_BROWSER_CSS: &str = "body { background-color: rgba(0, 0, 0, 0); margin: 0px auto; overflow: hidden; }";

/// Mixer channel marker (Channel::of_source) for the sound of browser sources with "Control audio via OBS".
pub const BROWSER_AUDIO: u32 = u32::MAX;

/// What a browser source's address box means: any address works, like a browser's address bar.
/// - "twitch.tv/…", "www.x.com/…", "//x.com/…" → https://…; "localhost:3000/…" and plain IPs → http://…
/// - "C:\Overlays\chat.html" or "\\server\share\x.html" → file:///…
/// - anything with its own scheme (https:, http:, file:, data:, about:…) stays as it is.
pub fn browser_url(u: &str) -> String {
    let u = u.trim();
    if u.is_empty() { return String::new(); }
    let b = u.as_bytes();
    if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/') { return format!("file:///{}", u.replace('\\', "/")); }
    if let Some(rest) = u.strip_prefix("\\\\") { return format!("file://{}", rest.replace('\\', "/")); }
    if let Some(rest) = u.strip_prefix("//") { return format!("https://{rest}"); }
    // Its own scheme: letters, digits, + - . before a ':' that isn't a port ("localhost:3000").
    if let Some((scheme, rest)) = u.split_once(':') {
        let is_scheme = scheme.as_bytes().first().is_some_and(|c| c.is_ascii_alphabetic()) && scheme.bytes().all(|c| c.is_ascii_alphanumeric() || b"+-.".contains(&c));
        if is_scheme && !rest.bytes().next().is_some_and(|c| c.is_ascii_digit()) { return u.to_string(); }
    }
    let host = u.split(['/', ':', '?', '#']).next().unwrap_or("").to_ascii_lowercase();
    let ip = host.split('.').count() == 4 && host.split('.').all(|p| p.parse::<u8>().is_ok());
    format!("{}://{u}", if host == "localhost" || host.ends_with(".localhost") || ip { "http" } else { "https" })
}

/// A browser source has a page to show: any address (see browser_url) with something after its scheme. Never
/// javascript: links (the editor shows pages inside the app's own window).
pub fn browser_url_ok(u: &str) -> bool {
    let u = browser_url(u);
    let Some((scheme, rest)) = u.split_once(':') else { return false };
    !scheme.eq_ignore_ascii_case("javascript") && !rest.trim_start_matches('/').is_empty()
}

fn contains(v: &[Source], id: u32) -> bool { v.iter().any(|s| s.id == id || contains(&s.children, id)) }

/// Volume fader like OBS's (cubic): position 0..1 ↔ dB. Full right = 0 dB, middle ≈ -18 dB, far left = silent.
pub fn fader_to_db(p: f64) -> f64 { if !(p > 0.001) { -60.0 } else { (60.0 * p.min(1.0).log10()).max(-60.0) } }
pub fn db_to_fader(db: f64) -> f64 { if !db.is_finite() || db <= -60.0 { 0.0 } else { 10f64.powf(db / 60.0).clamp(0.0, 1.0) } }

/// dB to meter position (0..1 over -60..0 dB).
pub fn db_to_pos(db: f64) -> f64 { if db.is_nan() { 0.0 } else { ((db + 60.0) / 60.0).clamp(0.0, 1.0) } }

/// Live meter positions per channel id: ((left, right), (peak left, peak right)), 0..1.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Levels(pub std::collections::HashMap<u32, ((f64, f64), (f64, f64))>, pub std::collections::HashMap<u32, f64>);   // .1 = dB each channel is ducked by right now

// ---- Streamlabs-style recent events and chat (simulated while live) ----

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum EvKind { Follow, Sub, Bits, Tip, Raid }

impl EvKind {
    pub fn label(self) -> &'static str { match self { EvKind::Follow => "Follow", EvKind::Sub => "Sub", EvKind::Bits => "Bits", EvKind::Tip => "Tip", EvKind::Raid => "Raid" } }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Event { pub id: u64, pub kind: EvKind, pub who: String, pub amount: f64, pub note: String, pub secs: u64 }

#[derive(Clone, PartialEq, Debug)]
pub struct ChatMsg { pub id: u64, pub who: String, pub color: String, pub text: String, pub badge: &'static str, pub platform: &'static str }

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Feed {
    pub events: Vec<Event>,       // newest first
    pub chat: Vec<ChatMsg>,       // oldest first
    pub next: u64,
    pub followers: u32, pub subs: u32, pub bits: u32, pub tips: f64, pub peak_viewers: u32,
    pub alert: Option<(String, String, u64)>,   // alert text on the canvas + when it ends (secs of stream)
}

// ---- Atlas overlays ----
// Widgets show the real Atlas OBS overlays (Atlas dashboard → OBS overlays). Those are web pages at
// <site>/overlay/<type>/<private code>; Xtreme Cast loads them on the canvas like OBS browser sources.

#[derive(Clone, PartialEq, Debug)]
pub struct AtlasLink { pub origin: String, pub token: String }

pub const ATLAS_SITE: &str = "https://app.innovativeatlas.pro";

impl Kind {
    /// A web page Refresh can reload: a browser source or an Atlas widget.
    pub fn is_page(self) -> bool { self == Kind::Browser || self.atlas_overlay().is_some() }
    /// Which Atlas overlay a widget shows: overlay type in the URL.
    pub fn atlas_overlay(self) -> Option<&'static str> {
        match self { Kind::Alert => Some("alerts"), Kind::ChatBox => Some("chat"), Kind::EventList => Some("feed"),
            Kind::Stats => Some("stats"), Kind::Goal => Some("goal"), Kind::Counter => Some("counter"), _ => None }
    }
}

impl AtlasLink {
    /// Accepts any Atlas overlay link (…/overlay/chat/<code>?…) or just the code.
    pub fn parse(input: &str) -> Option<Self> {
        let s = input.trim();
        let ok = |t: &str| t.len() >= 8 && t.len() <= 128 && t.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        if let Some(i) = s.find("/overlay/") {
            let origin = s[..i].trim_end_matches('/').to_string();
            if !(origin.starts_with("https://") || origin.starts_with("http://")) { return None; }
            let rest = &s[i + "/overlay/".len()..];
            let token = rest.split(['?', '#']).next()?.split('/').nth(1)?.to_string();
            return ok(&token).then_some(AtlasLink { origin, token });
        }
        ok(s).then(|| AtlasLink { origin: ATLAS_SITE.into(), token: s.to_string() })
    }
    /// The overlay URL for a widget, with its options.
    pub fn url(&self, kind: &str, opts: &str) -> String {
        let q = opts.trim().trim_start_matches('?');
        format!("{}/overlay/{}/{}{}{}", self.origin, kind, self.token, if q.is_empty() { "" } else { "?" }, q)
    }
    /// Only the last 4 characters, for showing on screen (the code is private).
    pub fn masked(&self) -> String { let n = self.token.len(); format!("••••{}", &self.token[n.saturating_sub(4)..]) }
}

// ---- Performance (Lite mode for low-end hardware) ----

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Perf { Auto, Quality, Lite }

#[derive(Clone, PartialEq, Debug)]
pub struct Hardware { pub cores: usize, pub ram_gb: f64, pub low_end: bool, pub gpus: Vec<crate::hw::Gpu>, pub has_gpu: bool, pub nvidia: Option<String> }

impl Hardware {
    /// Low-end: 4 or fewer CPU threads, about 6 GB of RAM or less, or no real graphics card (then the
    /// interface is drawn by the CPU). Phones count as low-end too.
    pub fn detect() -> Self {
        let mut s = sysinfo::System::new();
        s.refresh_memory();
        let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2);
        let ram_gb = s.total_memory() as f64 / 1_073_741_824.0;
        let phone = cfg!(target_os = "android");
        let gpus = crate::hw::gpus();
        let has_gpu = phone || gpus.iter().any(crate::hw::is_hardware);
        let nvidia = crate::hw::nvidia(&gpus);
        Hardware { cores, ram_gb, low_end: phone || cores <= 4 || (ram_gb > 0.0 && ram_gb <= 6.5) || !has_gpu, gpus, has_gpu, nvidia }
    }
}

impl Perf {
    pub fn label(self) -> &'static str { match self { Perf::Auto => "Auto", Perf::Quality => "Quality", Perf::Lite => "Lite" } }
    fn file() -> Option<std::path::PathBuf> {
        #[cfg(target_os = "windows")] { std::env::var_os("APPDATA").map(|a| std::path::PathBuf::from(a).join("Xtreme Cast").join("performance.txt")) }
        #[cfg(not(target_os = "windows"))] { std::env::var_os("HOME").map(|a| std::path::PathBuf::from(a).join(".xtreme-cast-performance.txt")) }
    }
    pub fn load() -> Self {
        match Self::file().and_then(|f| std::fs::read_to_string(f).ok()).as_deref().map(str::trim) { Some("quality") => Perf::Quality, Some("lite") => Perf::Lite, _ => Perf::Auto }
    }
    pub fn save(self) {
        if let Some(f) = Self::file() { let _ = std::fs::create_dir_all(f.parent().unwrap()); let _ = std::fs::write(f, self.label().to_lowercase()); }
    }
}

impl Studio {
    /// Whether Lite mode is on, from the setting and the hardware.
    pub fn compute_lite(&self) -> bool { match self.perf { Perf::Lite => true, Perf::Quality => false, Perf::Auto => self.hw.low_end } }
}

// ---- Multistream: Twitch, Kick and YouTube ----

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Platform { Twitch, Kick, YouTube }

impl Platform {
    pub const ALL: [Platform; 3] = [Platform::Twitch, Platform::Kick, Platform::YouTube];
    pub fn label(self) -> &'static str { match self { Platform::Twitch => "Twitch", Platform::Kick => "Kick", Platform::YouTube => "YouTube" } }
    pub fn key(self) -> &'static str { match self { Platform::Twitch => "twitch", Platform::Kick => "kick", Platform::YouTube => "youtube" } }
    pub fn color(self) -> &'static str { match self { Platform::Twitch => "#9146ff", Platform::Kick => "#53fc18", Platform::YouTube => "#ff0033" } }
    /// The platform's official ingest server (editable in the Go Live panel).
    pub fn default_server(self) -> &'static str {
        match self {
            Platform::Twitch => "rtmp://live.twitch.tv/app",
            Platform::Kick => "rtmps://fa723fc1b171.global-contribute.live-video.net/app",
            Platform::YouTube => "rtmp://a.rtmp.youtube.com/live2",
        }
    }
    /// Platforms that take a vertical (9:16) stream: Twitch (dual format) and YouTube (vertical live / Shorts).
    pub fn vertical_ok(self) -> bool { matches!(self, Platform::Twitch | Platform::YouTube) }
    /// Twitch and Kick sign in through your Atlas account (same login as the dashboard); YouTube uses a stream key.
    pub fn via_atlas(self) -> bool { matches!(self, Platform::Twitch | Platform::Kick) }
    pub fn key_help(self) -> &'static str {
        match self {
            Platform::Twitch => "Twitch: Creator Dashboard → Settings → Stream → Primary Stream key.",
            Platform::Kick => "Kick: Dashboard → Settings → Stream URL & Key.",
            Platform::YouTube => "YouTube: YouTube Studio → Go live → Stream → Stream key.",
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
/// `vertical`: also send the vertical (9:16) canvas. Twitch and YouTube only. `vkey`: YouTube needs a
/// second stream (and key) for the vertical one.
pub struct Destination { pub platform: Platform, pub enabled: bool, pub server: String, pub key: String, pub vertical: bool, pub vkey: String }

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum DestState { Off, Connecting, Live, Error }

impl Destination {
    fn file() -> Option<std::path::PathBuf> {
        #[cfg(target_os = "windows")] { std::env::var_os("APPDATA").map(|a| std::path::PathBuf::from(a).join("Xtreme Cast").join("destinations.txt")) }
        #[cfg(not(target_os = "windows"))] { std::env::var_os("HOME").map(|a| std::path::PathBuf::from(a).join(".xtreme-cast-destinations.txt")) }
    }
    /// Saved destinations (one line each: platform<TAB>on/off<TAB>server<TAB>key), or the three defaults.
    pub fn load_all() -> Vec<Destination> {
        let saved = Self::file().and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default();
        Platform::ALL.iter().map(|&p| {
            let line = saved.lines().find(|l| l.split('\t').next() == Some(p.key()));
            let parts: Vec<&str> = line.map(|l| l.split('\t').collect()).unwrap_or_default();
            Destination {
                platform: p,
                enabled: parts.get(1).map(|v| *v == "on").unwrap_or(p == Platform::Twitch),
                server: parts.get(2).filter(|s| !s.is_empty()).map(|s| s.to_string()).unwrap_or_else(|| p.default_server().into()),
                key: parts.get(3).map(|s| s.to_string()).unwrap_or_default(),
                vertical: p.vertical_ok() && parts.get(4) == Some(&"v"),
                vkey: parts.get(5).map(|s| s.to_string()).unwrap_or_default(),
            }
        }).collect()
    }
    /// Saved on this device only (like OBS keeps stream keys in its profile).
    pub fn save_all(v: &[Destination]) {
        let Some(f) = Self::file() else { return };
        let _ = std::fs::create_dir_all(f.parent().unwrap());
        let text: String = v.iter().map(|d| format!("{}\t{}\t{}\t{}\t{}\t{}\n", d.platform.key(), if d.enabled { "on" } else { "off" }, d.server.trim(), d.key.trim(), if d.vertical { "v" } else { "-" }, d.vkey.trim())).collect();
        let _ = std::fs::write(f, text);
    }
    pub fn masked_key(&self) -> String { let n = self.key.chars().count(); if n == 0 { String::new() } else { format!("••••{}", self.key.chars().skip(n.saturating_sub(4)).collect::<String>()) } }
}

/// Per-platform live state and bitrate (simulated in the prototype).
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Outputs(pub Vec<(Platform, DestState, f64)>);

impl Default for Source { fn default() -> Self { Source::new(0, Kind::Color, "Source") } }

// ---- Saving the project (scenes, sources, audio channels, stream info) ----

fn yes() -> bool { true }
/// The live preview setting from a saved project. Before version 2 it meant "Atlas widgets live in the editor" and
/// was off by default, so those projects never showed the real picture: they get the preview on (once).
pub(crate) fn previews_from(v: &Saved) -> bool { v.version < 2 || v.live_previews }

/// A copy of layers for the vertical canvas (new ids): each where its vertical layout was, or centered (the 1920×1080
/// picture in the middle of 1080×1920, nothing stretched).
pub(crate) fn vertical_copy(v: &[Source], next: &mut u32) -> Vec<Source> {
    v.iter().map(|s| {
        let mut c = s.clone();
        *next += 1; c.id = *next;
        // An old vertical layout that just squeezed a full-screen layer to 1080×1920 is redone (centered, not stretched).
        let squeezed = |r: [f64; 4]| r == [0.0, 0.0, 1080.0, 1920.0] && s.w >= 1900.0 && s.h >= 1060.0;
        let r = s.alt.filter(|r| !squeezed(*r)).unwrap_or_else(|| default_alt(s.kind, [s.x, s.y, s.w, s.h], true));
        c.x = r[0]; c.y = r[1]; c.w = r[2]; c.h = r[3]; c.alt = None;
        c.children = vertical_copy(&s.children, next);
        c
    }).collect()
}

/// No layers at all (folders with nothing in them count as nothing).
pub(crate) fn layers_empty(v: &[Source]) -> bool { v.iter().all(|s| s.kind == Kind::Folder && layers_empty(&s.children)) }

pub(crate) fn same_scene_name(a: &str, b: &str) -> bool { a.trim().eq_ignore_ascii_case(b.trim()) }

/// Empty vertical scenes get the layout of the 16:9 scene with the same name (`only`: just that one). Nested scenes
/// inside point at the vertical scene of the same name. Returns how many were filled.
pub(crate) fn fill_empty_verticals(normal: &[Scene], vertical: &mut [Scene], next: &mut u32, only: Option<u32>) -> usize {
    let names: Vec<(u32, String)> = vertical.iter().map(|s| (s.id, s.name.clone())).collect();
    let mut filled = 0;
    for sc in vertical.iter_mut() {
        if only.map(|o| o != sc.id).unwrap_or(false) || !layers_empty(&sc.layers) { continue; }
        let Some(twin) = normal.iter().find(|x| same_scene_name(&x.name, &sc.name) && !layers_empty(&x.layers)) else { continue };
        let mut layers = vertical_copy(&twin.layers, next);
        fn fix(v: &mut [Source], normal: &[Scene], names: &[(u32, String)]) {
            for s in v.iter_mut() {
                if s.kind == Kind::Scene {
                    if let Some(n) = normal.iter().find(|x| x.id == s.scene_ref).map(|x| x.name.clone()) {
                        if let Some(v) = names.iter().find(|v| same_scene_name(&v.1, &n)) { s.scene_ref = v.0; }
                    }
                }
                fix(&mut s.children, normal, names);
            }
        }
        fix(&mut layers, normal, &names);
        sc.layers = layers;
        filled += 1;
    }
    filled
}

#[derive(serde::Serialize, serde::Deserialize, Default)]
#[serde(default)]
pub struct Saved {
    pub version: u32,
    pub scenes: Vec<Scene>,
    pub collection: String,
    pub others: Vec<Collection>,
    pub vscenes: Vec<Scene>,
    pub vprogram: u32,
    pub program: u32,
    pub channels: Vec<Channel>,
    pub transition: String,
    pub transition_ms: f64,
    pub title: String,
    pub category: String,
    pub safe_zones: bool,
    pub demo_feed: bool,
    /// The editor's real preview; projects from before it existed get it on.
    #[serde(default = "yes")]
    pub live_previews: bool,
    pub next_id: u32,
    pub obs: Option<ObsSettings>,
}

impl Studio {
    fn project_file() -> Option<std::path::PathBuf> {
        #[cfg(target_os = "windows")] { std::env::var_os("APPDATA").map(|a| std::path::PathBuf::from(a).join("Xtreme Cast").join("project.json")) }
        #[cfg(not(target_os = "windows"))] { std::env::var_os("HOME").map(|a| std::path::PathBuf::from(a).join(".xtreme-cast-project.json")) }
    }
    pub fn to_saved(&self) -> Saved {
        // Never save a broken number (NaN or infinity can't be written as JSON and would lose the project).
        fn clean(v: &mut [Source]) {
            for s in v.iter_mut() {
                for (f, d) in [(&mut s.x, 0.0), (&mut s.y, 0.0), (&mut s.rot, 0.0), (&mut s.opacity, 100.0), (&mut s.radius, 0.0), (&mut s.shadow_blur, 40.0), (&mut s.shadow_opacity, 45.0), (&mut s.chroma_similarity, 40.0), (&mut s.ai_edge, 30.0), (&mut s.goal, 500.0), (&mut s.goal_now, 0.0)] { if !f.is_finite() { *f = d; } }
                if !s.w.is_finite() || s.w < 1.0 { s.w = s.kind.native().0.max(20.0); }
                if !s.h.is_finite() || s.h < 1.0 { s.h = s.kind.native().1.max(20.0); }
                clean(&mut s.children);
            }
        }
        let mut scenes = self.scenes.clone();
        let mut others = self.others.clone();
        for c in others.iter_mut() { for sc in c.scenes.iter_mut().chain(c.vscenes.iter_mut()) { clean(&mut sc.layers); } }
        // The project file always holds the normal scenes as "scenes" and the vertical ones as "vscenes".
        let (mut vscenes, vprogram, program) = if self.vertical { let v = scenes; scenes = self.vscenes.clone(); (v, self.program, self.vprogram) } else { (self.vscenes.clone(), self.vprogram, self.program) };
        for sc in vscenes.iter_mut() { clean(&mut sc.layers); }
        for sc in scenes.iter_mut() { clean(&mut sc.layers); }
        let mut channels = self.channels.clone();
        for c in channels.iter_mut() { if !c.volume_db.is_finite() { c.volume_db = 0.0; } for f in c.filters.iter_mut() { if !f.amount.is_finite() { f.amount = 50.0; } } }
        let tm = if self.transition_ms.is_finite() { self.transition_ms } else { 300.0 };
        Saved { version: 2, scenes, vscenes, vprogram, collection: self.collection.clone(), others, program, channels, transition: self.transition.clone(),
            transition_ms: tm, title: self.title.clone(), category: self.category.clone(), safe_zones: self.safe_zones,
            demo_feed: self.demo_feed, live_previews: self.live_previews, next_id: self.next_id, obs: Some(self.obs.clone()) }
    }
    /// The saved project if there is one (and it's readable), otherwise the demo.
    pub fn load_or_demo() -> Self {
        let mut s = Studio::demo();
        let saved = Self::project_file().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| serde_json::from_str::<Saved>(&t).ok());
        if let Some(v) = saved.filter(|v| !v.scenes.is_empty()) {
            s.program = if v.scenes.iter().any(|x| x.id == v.program) { v.program } else { v.scenes[0].id };
            if !v.collection.trim().is_empty() { s.collection = v.collection.clone(); }
            s.others = v.others.clone();
            s.vscenes = v.vscenes.clone();
            s.vprogram = v.vprogram;
            s.live_previews = previews_from(&v);
            s.preview = s.program;
            s.scenes = v.scenes;
            s.channels = v.channels;
            // Older projects: turn on "desktop audio dips under the mic" (your voice on top) if it was never set.
            if let Some(mic) = s.channels.iter().find(|c| c.source == crate::audio::AudioSrc::Input(String::new())).map(|c| c.id) {
                for c in s.channels.iter_mut() { if c.source == crate::audio::AudioSrc::Output(String::new()) && c.duck_under == 0 && c.duck_db == 0.0 { c.duck_under = mic; c.duck_db = 12.0; } }
            }
            if !v.transition.is_empty() { s.transition = v.transition; s.transition_ms = v.transition_ms; }
            s.title = v.title; s.category = v.category; s.safe_zones = v.safe_zones; s.demo_feed = v.demo_feed;
            if let Some(o) = v.obs { s.obs = o; }
            // Never reuse an id that's already taken.
            fn max_id(v: &[Source]) -> u32 { v.iter().map(|s| s.id.max(max_id(&s.children))).max().unwrap_or(0) }
            // Ids in the other scene collections count too (they come back when you switch).
            let used = s.scenes.iter().chain(s.vscenes.iter()).chain(s.others.iter().flat_map(|c| c.scenes.iter().chain(c.vscenes.iter()))).map(|x| x.id.max(max_id(&x.layers)))
                .chain(s.channels.iter().map(|c| c.id.max(c.filters.iter().map(|f| f.id).max().unwrap_or(0)))).max().unwrap_or(0);
            s.next_id = v.next_id.max(used) + 1;
            // Imports before 0.2.7 could give two scenes the same id (same name in OBS): give each its own.
            let mut seen = std::collections::HashSet::new();
            let mut next = s.next_id;
            for sc in s.scenes.iter_mut().chain(s.vscenes.iter_mut()).chain(s.others.iter_mut().flat_map(|c| c.scenes.iter_mut().chain(c.vscenes.iter_mut()))) {
                if !seen.insert(sc.id) { next += 1; sc.id = next; }
            }
            s.next_id = next + 1;
            if !s.scenes.iter().any(|x| x.id == s.program) { s.program = s.scenes[0].id; }
            s.preview = s.program;
        }
        s
    }
    /// Writes the project (atomically: temp file, then rename). Returns the JSON written.
    pub fn save_project(json: &str) {
        let Some(f) = Self::project_file() else { return };
        let _ = std::fs::create_dir_all(f.parent().unwrap());
        let tmp = f.with_extension("json.tmp");
        if std::fs::write(&tmp, json).is_ok() { let _ = std::fs::rename(&tmp, &f); }
    }
}

// ---- OBS-style settings (Settings → Output / Video / Audio / Hotkeys / Advanced) ----

#[derive(Clone, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ObsSettings {
    // Output (streaming)
    pub output_mode: String,      // "Simple" | "Advanced"
    pub encoder: String,          // see ENCODERS
    pub rate_control: String,     // CBR | VBR | CQP
    pub bitrate: u32,             // kbps
    pub keyint: u32,              // seconds (0 = auto)
    pub preset: String,           // NVENC P1–P7, x264 ultrafast…slow
    pub tuning: String,           // High Quality | Low Latency | Ultra Low Latency
    pub multipass: String,        // Disabled | Two Passes (Quarter Resolution) | Two Passes (Full Resolution)
    pub profile: String,          // high | main | baseline
    pub bframes: u32,
    pub lookahead: bool,
    pub psycho: bool,
    pub audio_bitrate: u32,       // kbps
    // Recording
    pub rec_path: String,
    pub rec_format: String,       // Hybrid MP4 | MKV | MP4 | MOV
    pub rec_quality: String,      // Same as stream | High Quality | Indistinguishable | Lossless
    // Video
    pub base_w: u32, pub base_h: u32,
    pub out_w: u32, pub out_h: u32,
    pub fps: String,              // 24 NTSC | 25 PAL | 29.97 | 30 | 48 | 50 PAL | 59.94 | 60
    pub downscale: String,        // Bilinear | Area | Bicubic | Lanczos
    // Audio
    pub sample_rate: u32,         // 44100 | 48000
    pub channels: String,         // Mono | Stereo | 2.1 | 4.0 | 4.1 | 5.1 | 7.1
    // Hotkeys
    pub hotkeys: Vec<(String, String)>,
    // Advanced
    pub priority: String,         // High | Above Normal | Normal | Below Normal | Idle
    pub color_format: String,     // NV12 | I420 | I444 | P010
    pub color_space: String,      // Rec. 709 | Rec. 601 | sRGB | Rec. 2100 (PQ)
    pub color_range: String,      // Limited | Full
    pub stream_delay: bool, pub stream_delay_s: u32,
    pub reconnect: bool, pub reconnect_delay_s: u32, pub reconnect_max: u32,
    pub dynamic_bitrate: bool,
    pub low_latency: bool,
    /// Phone app: stream the front (selfie) camera.
    pub front_camera: bool,
    /// Ichirin's button: the automatic swear filter on the mic (censor.rs).
    pub ichirin: bool,
    /// More words for it to bleep ("word", or "word*" for every word starting with it), comma separated.
    pub bleep_words: String,
    /// Settings → Updates: look for a new version when the app opens and every 6 hours (on unless turned off).
    pub auto_update: bool,
}

impl Default for ObsSettings {
    fn default() -> Self {
        let actions = ["Start/stop streaming", "Start/stop recording", "Studio Mode transition", "Mute mic", "Zen Mode", "Toggle safe zones"];
        let keys = ["", "", "T", "", "Z", "G"];
        ObsSettings {
            output_mode: "Simple".into(), encoder: "x264".into(), rate_control: "CBR".into(), bitrate: 6000, keyint: 2, preset: "veryfast".into(),
            tuning: "High Quality".into(), multipass: "Two Passes (Quarter Resolution)".into(), profile: "high".into(), bframes: 2, lookahead: false, psycho: true,
            audio_bitrate: 160,
            rec_path: default_rec_path(), rec_format: "Hybrid MP4".into(), rec_quality: "Same as stream".into(),
            base_w: 1920, base_h: 1080, out_w: 1920, out_h: 1080, fps: "60".into(), downscale: "Lanczos".into(),
            sample_rate: 48000, channels: "Stereo".into(),
            hotkeys: actions.iter().zip(keys).map(|(a, k)| (a.to_string(), k.to_string())).collect(),
            priority: "Normal".into(), color_format: "NV12".into(), color_space: "Rec. 709".into(), color_range: "Limited".into(),
            stream_delay: false, stream_delay_s: 20, reconnect: true, reconnect_delay_s: 2, reconnect_max: 25, dynamic_bitrate: true, low_latency: false, front_camera: false, ichirin: false, bleep_words: String::new(), auto_update: true,
        }
    }
}

fn default_rec_path() -> String {
    #[cfg(target_os = "windows")] { std::env::var("USERPROFILE").map(|p| format!("{p}\\Videos")).unwrap_or_else(|_| "C:\\Videos".into()) }
    #[cfg(not(target_os = "windows"))] { "/sdcard/Movies/Xtreme Cast".into() }
}

/// (id, label, needs) for every encoder OBS offers on Windows. needs: "" any PC, "nvidia", "nvidia-av1", "intel", "amd".
pub const ENCODERS: [(&str, &str, &str); 9] = [
    ("x264", "Software (x264)", ""),
    ("nvenc_h264", "NVIDIA NVENC H.264", "nvidia"),
    ("nvenc_hevc", "NVIDIA NVENC HEVC (H.265)", "nvidia"),
    ("nvenc_av1", "NVIDIA NVENC AV1", "nvidia-av1"),
    ("qsv_h264", "Intel QuickSync H.264", "intel"),
    ("qsv_hevc", "Intel QuickSync HEVC", "intel"),
    ("amf_h264", "AMD HW H.264 (AVC)", "amd"),
    ("amf_hevc", "AMD HW H.265 (HEVC)", "amd"),
    ("amf_av1", "AMD HW AV1", "amd"),
];

pub fn encoder_label(id: &str) -> &'static str { ENCODERS.iter().find(|e| e.0 == id).map(|e| e.1).unwrap_or("Software (x264)") }
pub fn encoder_codec(id: &str) -> &'static str { if id.contains("hevc") { "HEVC" } else if id.contains("av1") { "AV1" } else { "H.264" } }

impl Studio {
    /// Applies scene collections from other apps. replace: swap out the current scenes (and audio channels,
    /// if the import has any); otherwise add them after the current ones. Returns a short summary.
    pub fn apply_import(&mut self, found: &[crate::scene_import::Found], replace: bool) -> String {
        let (mut scenes, mut vscenes, mut chans, mut skipped, mut errors) = (vec![], vec![], vec![], 0usize, vec![]);
        let mut next = self.next_id;
        for f in found {
            match crate::scene_import::load_split(f, &mut next) {
                Ok((s, v, c, k)) => { scenes.extend(s); vscenes.extend(v); chans.extend(c); skipped += k.len(); }
                Err(e) => errors.push(format!("{} ({}): {e}", f.name, f.app)),
            }
        }
        self.next_id = next + 1;
        if scenes.is_empty() && vscenes.is_empty() { return if errors.is_empty() { "Nothing to import.".into() } else { errors.join(" ") }; }
        let (n, vn) = (scenes.len(), vscenes.len());
        // Vertical scenes go on the vertical canvas, normal ones on the normal canvas, whichever you're editing.
        let was_vertical = self.vertical;
        if was_vertical { self.set_vertical(false); }
        if replace {
            if !scenes.is_empty() { self.scenes = scenes; }
            if !vscenes.is_empty() { self.vscenes = std::mem::take(&mut vscenes); }
            if !chans.is_empty() { self.channels = chans; }
        } else {
            // Same scene name already here: tell them apart by the app it came from.
            for s in scenes.iter_mut() { if self.scenes.iter().any(|x| x.name == s.name) { s.name = format!("{} (imported)", s.name); } }
            for s in vscenes.iter_mut() { if self.vscenes.iter().any(|x| x.name == s.name) { s.name = format!("{} (imported)", s.name); } }
            self.scenes.extend(scenes);
            self.vscenes.extend(vscenes);
            for c in chans { if !self.channels.iter().any(|x| x.source == c.source) { self.channels.push(c); } }
        }
        if (replace && n > 0) || !self.scenes.iter().any(|x| x.id == self.program) { self.program = self.scenes[0].id; }
        if let Some(first) = self.vscenes.first().map(|x| x.id) { if (replace && vn > 0) || !self.vscenes.iter().any(|x| x.id == self.vprogram) { self.vprogram = first; } }
        self.preview = self.program;
        self.sel = Sel::None;
        if was_vertical { self.set_vertical(true); }
        let what = if vn > 0 { format!("{n} scene{} + {vn} vertical", if n == 1 { "" } else { "s" }) } else { format!("{n} scene{}", if n == 1 { "" } else { "s" }) };
        let mut msg = format!("{} {what} from {}.", if replace { "Replaced your scenes with" } else { "Added" },
            found.iter().map(|f| format!("{} \u{201c}{}\u{201d}", f.app, f.name)).collect::<Vec<_>>().join(" and "));
        if skipped > 0 { msg.push_str(&format!(" {skipped} source{} had no match yet (plugins, media players and the like) and were left out.", if skipped == 1 { "" } else { "s" })); }
        if !errors.is_empty() { msg.push_str(&format!(" Couldn't read: {}", errors.join(", "))); }
        msg
    }
}
