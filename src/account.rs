//! Sign in with Atlas: the same account as the Atlas dashboard (Twitch / Kick login). Device-code style:
//! the app asks the site for a short code, opens <site>/link?code=… in your browser, you sign in there the
//! usual way and press Allow, and the app picks up an app token. With it the app reads your channels and
//! their overlay code (so widgets work) and your combined chat (Twitch + Kick + YouTube, as set up in Atlas).
//! The app token is saved on this device only; Sign out deletes it here and on the site.
use dioxus::prelude::*;
use std::sync::{atomic::{AtomicU64, Ordering}, Arc, Mutex};
use std::time::Duration;
use crate::state::{AtlasLink, ChatMsg, Feed, Studio, ATLAS_SITE};

#[derive(Clone, PartialEq, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Chan { pub key: String, pub platform: String, pub channel: String, pub token: String, pub chat: Vec<String> }

#[derive(Clone, PartialEq, Debug, Default)]
pub enum Login { #[default] Out, Starting, Waiting { code: String, url: String }, In, Failed(String) }

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Account { pub login: Login, pub name: String, pub channels: Vec<Chan>, pub picked: String, token: String }

#[derive(serde::Serialize, serde::Deserialize, Default)]
#[serde(default)]
struct SavedAccount { token: String, name: String, picked: String, channels: Vec<Chan> }

impl Account {
    pub fn signed_in(&self) -> bool { self.login == Login::In }
    /// The channel widgets and chat follow: the one you picked, else the first.
    pub fn primary(&self) -> Option<&Chan> { self.channels.iter().find(|c| c.key == self.picked).or(self.channels.first()) }
    pub fn channel_on(&self, platform: &str) -> Option<&Chan> { self.channels.iter().find(|c| c.platform == platform) }
    pub fn link(&self) -> Option<AtlasLink> {
        if !self.signed_in() { return None; }
        self.primary().map(|c| AtlasLink { origin: site(), token: c.token.clone() })
    }
    fn file() -> Option<std::path::PathBuf> {
        #[cfg(target_os = "windows")] { std::env::var_os("APPDATA").map(|a| std::path::PathBuf::from(a).join("Xtreme Cast").join("account.json")) }
        #[cfg(not(target_os = "windows"))] { std::env::var_os("HOME").map(|a| std::path::PathBuf::from(a).join(".xtreme-cast-account.json")) }
    }
    pub fn load() -> Self {
        let s: SavedAccount = Self::file().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        if !is_token(&s.token) { return Account::default(); }
        Account { login: Login::In, name: s.name, channels: s.channels, picked: s.picked, token: s.token }
    }
    fn save(&self) {
        let Some(f) = Self::file() else { return };
        if !self.signed_in() { let _ = std::fs::remove_file(&f); return; }
        let _ = std::fs::create_dir_all(f.parent().unwrap());
        let s = SavedAccount { token: self.token.clone(), name: self.name.clone(), picked: self.picked.clone(), channels: self.channels.clone() };
        if let Ok(t) = serde_json::to_string(&s) { let tmp = f.with_extension("tmp"); if std::fs::write(&tmp, t).is_ok() { let _ = std::fs::rename(&tmp, &f); } }
    }
}

fn is_token(t: &str) -> bool { t.len() == 64 && t.bytes().all(|b| b.is_ascii_hexdigit()) }

/// The Atlas site (XTREME_ATLAS_SITE overrides it for testing).
pub fn site() -> String {
    std::env::var("XTREME_ATLAS_SITE").ok().filter(|s| s.starts_with("https://") || s.starts_with("http://localhost") || s.starts_with("http://127.0.0.1"))
        .map(|s| s.trim_end_matches('/').to_string()).unwrap_or_else(|| ATLAS_SITE.to_string())
}

fn agent(read_secs: u64) -> ureq::Agent { ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(10)).timeout_read(Duration::from_secs(read_secs)).build() }

/// Opens a page of the Atlas site in your browser (only Atlas pages).
pub fn open_site_page(url: &str) {
    if !url.starts_with(&site()) { return; }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("rundll32.exe").args(["url.dll,FileProtocolHandler", url]).creation_flags(0x0800_0000).spawn();
    }
    #[cfg(target_os = "android")]
    { let _ = webbrowser::open(url); }
}

fn json(r: ureq::Response) -> Option<serde_json::Value> { r.into_string().ok().and_then(|t| serde_json::from_str(&t).ok()) }

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Option<T> { tokio::task::spawn_blocking(f).await.ok() }

fn http_err(e: ureq::Error) -> String {
    match e {
        ureq::Error::Status(429, _) => "Too many sign-in attempts. Wait a few minutes and try again.".into(),
        ureq::Error::Status(c, _) => format!("Atlas answered {c}. Try again in a moment."),
        ureq::Error::Transport(_) => "Couldn't reach Atlas. Check your connection.".into(),
    }
}

/// Fetches your channels with the app token. Err(true) = the token was signed out on the site.
fn fetch_me(token: &str) -> Result<(String, Vec<Chan>), bool> {
    match agent(20).get(&format!("{}/app-api/me", site())).set("Authorization", &format!("Bearer {token}")).call() {
        Ok(r) => {
            let v = json(r).ok_or(false)?;
            let name = v["name"].as_str().unwrap_or("").chars().take(60).collect();
            let channels = serde_json::from_value::<Vec<Chan>>(v["channels"].clone()).unwrap_or_default()
                .into_iter().filter(|c| c.token.len() >= 8 && c.token.len() <= 128 && c.token.bytes().all(|b| b.is_ascii_alphanumeric())).collect();
            Ok((name, channels))
        }
        Err(ureq::Error::Status(401, _)) => Err(true),
        Err(_) => Err(false),
    }
}

fn apply(acc: Signal<Account>, mut st: Signal<Studio>) {
    let link = acc.peek().link();
    if st.peek().atlas != link { st.write().atlas = link; }
    acc.peek().save();
}

/// Go Live follows what's linked on Atlas: a Twitch or Kick channel that's newly linked switches on, and one
/// that's been unlinked switches off. (You can still switch a linked one off yourself; it stays off.)
fn sync_dests(mut st: Signal<Studio>, before: &[Chan], now: &[Chan]) {
    let has = |v: &[Chan], p: &str| v.iter().any(|c| c.platform == p);
    let mut s = st.write();
    let mut changed = false;
    for d in s.dests.iter_mut() {
        let p = d.platform.key();
        if !d.platform.via_atlas() { continue; }
        if has(now, p) && !has(before, p) && !d.enabled { d.enabled = true; changed = true; }
        if !has(now, p) && has(before, p) && d.enabled && d.key.trim().is_empty() { d.enabled = false; changed = true; }
    }
    if changed { crate::state::Destination::save_all(&s.dests); }
}

/// "Sign in with Atlas" button.
pub fn sign_in(mut acc: Signal<Account>, st: Signal<Studio>) {
    if matches!(acc.peek().login, Login::Starting | Login::Waiting { .. }) { return; }
    acc.write().login = Login::Starting;
    spawn(async move {
        let started = blocking(|| agent(20).post(&format!("{}/app-link/start", site())).call().map_err(http_err).and_then(|r| json(r).ok_or_else(|| "Atlas sent something unexpected.".to_string()))).await;
        let v = match started { Some(Ok(v)) => v, Some(Err(e)) => { acc.write().login = Login::Failed(e); return; } None => { acc.write().login = Login::Failed("Sign-in stopped unexpectedly.".into()); return; } };
        let (Some(device), Some(code), Some(url)) = (v["device"].as_str().map(String::from), v["code"].as_str().map(String::from), v["url"].as_str().map(String::from)) else {
            acc.write().login = Login::Failed("Atlas sent something unexpected.".into()); return;
        };
        open_site_page(&url);
        acc.write().login = Login::Waiting { code: code.clone(), url };
        let every = v["interval"].as_u64().unwrap_or(3).clamp(2, 10);
        let until = std::time::Instant::now() + Duration::from_secs(v["expires_in"].as_u64().unwrap_or(600).min(900));
        loop {
            tokio::time::sleep(Duration::from_secs(every)).await;
            if !matches!(&acc.peek().login, Login::Waiting { code: c, .. } if *c == code) { return; }   // cancelled
            if std::time::Instant::now() > until { acc.write().login = Login::Failed("The code expired. Press Sign in with Atlas to get a new one.".into()); return; }
            let d = device.clone();
            let r = blocking(move || {
                match agent(20).post(&format!("{}/app-link/poll", site())).set("Content-Type", "application/json").send_string(&serde_json::json!({ "device": d }).to_string()) {
                    Ok(r) => json(r).map(Ok),
                    Err(ureq::Error::Status(410, _)) => Some(Err(())),
                    Err(_) => None,   // network blip: keep waiting
                }
            }).await.flatten();
            match r {
                Some(Err(())) => { acc.write().login = Login::Failed("The code expired. Press Sign in with Atlas to get a new one.".into()); return; }
                Some(Ok(v)) => if let Some(token) = v["token"].as_str().filter(|t| is_token(t)).map(String::from) {
                    let t = token.clone();
                    let me = blocking(move || fetch_me(&t)).await;
                    let mut a = acc.write();
                    a.token = token; a.login = Login::In;
                    a.name = v["name"].as_str().unwrap_or("").chars().take(60).collect();
                    if let Some(Ok((name, ch))) = me { if !name.is_empty() { a.name = name; } a.channels = ch; }
                    if a.primary().map(|c| c.key != a.picked).unwrap_or(true) { a.picked = a.channels.first().map(|c| c.key.clone()).unwrap_or_default(); }
                    let now = a.channels.clone();
                    drop(a);
                    sync_dests(st, &[], &now);
                    apply(acc, st);
                    return;
                },
                None => {}
            }
        }
    });
}

pub fn cancel(mut acc: Signal<Account>) { acc.write().login = Login::Out; }

pub fn sign_out(mut acc: Signal<Account>, st: Signal<Studio>) {
    let token = acc.peek().token.clone();
    if is_token(&token) { std::thread::spawn(move || { let _ = agent(10).post(&format!("{}/app-api/signout", site())).set("Authorization", &format!("Bearer {token}")).call(); }); }
    *acc.write() = Account::default();
    apply(acc, st);
}

pub fn pick(mut acc: Signal<Account>, st: Signal<Studio>, key: String) { acc.write().picked = key; apply(acc, st); }

/// At start: use the saved account right away (widgets work offline), then refresh channels from Atlas.
/// Also keeps the combined chat flowing into the Chat panel while signed in.
pub fn use_account(acc: Signal<Account>, st: Signal<Studio>, feed: Signal<Feed>) {
    use_hook(move || apply(acc, st));
    // Signed in once, it stays signed in: at start and every 15 minutes the app re-reads what's linked on Atlas
    // (channels for Go Live, widgets and chat), so linking or unlinking on the dashboard shows up here by itself.
    use_future(move || async move {
        loop {
            let token = acc.peek().token.clone();
            if is_token(&token) && acc.peek().signed_in() {
                match blocking(move || fetch_me(&token)).await {
                    Some(Ok((name, ch))) => {
                        let mut acc = acc;
                        let before = acc.peek().channels.clone();
                        if before != ch || (!name.is_empty() && acc.peek().name != name) {
                            { let mut a = acc.write(); if !name.is_empty() { a.name = name; } a.channels = ch.clone(); if a.primary().map(|c| c.key != a.picked).unwrap_or(true) { a.picked = a.channels.first().map(|c| c.key.clone()).unwrap_or_default(); } }
                            sync_dests(st, &before, &ch);
                        }
                        apply(acc, st);
                    }
                    Some(Err(true)) => { let mut acc = acc; *acc.write() = Account::default(); apply(acc, st); }   // signed out on the site
                    _ => {}
                }
            }
            tokio::time::sleep(Duration::from_secs(15 * 60)).await;
        }
    });
    use_chat(acc, st, feed);
}

// ---- Combined chat ----
// Reads the same live feed as the Atlas chat overlay (<site>/overlay/events/<code>), which already merges
// the channels and YouTube chat you combined in Atlas. Your other linked channel (Twitch or Kick) is added
// too if it isn't already part of that. One quiet background connection per channel; no polling.

struct ChatIn { gen: Arc<AtomicU64>, queue: Arc<Mutex<Vec<ChatMsg>>>, events: Arc<Mutex<Vec<LiveEvent>>> }

/// A real stream event from Atlas (the same ones the Atlas alert box shows): kind, who, amount, note.
type LiveEvent = (crate::state::EvKind, String, f64, String);

/// Atlas's "event" message → an event for the Events panel. Dashboard tests are left out.
fn to_event(v: &serde_json::Value) -> Option<LiveEvent> {
    use crate::state::EvKind;
    if v["test"].as_bool().unwrap_or(false) { return None; }
    let who: String = v["user"].as_str().unwrap_or("").chars().take(40).collect();
    let amount = v["amount"].as_f64().unwrap_or(0.0);
    let months = v["months"].as_f64().unwrap_or(0.0);
    Some(match v["type"].as_str()? {
        "follow" => (EvKind::Follow, who, 0.0, String::new()),
        "sub" => (EvKind::Sub, who, 1.0, String::new()),
        "resub" => (EvKind::Sub, who, months.max(1.0), "months".into()),
        "gift" => (EvKind::Sub, who, amount.max(1.0), "gifted".into()),
        "cheer" => (EvKind::Bits, who, amount, String::new()),
        "raid" => (EvKind::Raid, who, amount, "viewers".into()),
        _ => return None,
    })
}

fn plat(p: &str) -> &'static str { match p { "twitch" => "twitch", "kick" => "kick", "youtube" => "youtube", _ => "" } }

fn to_msg(v: &serde_json::Value) -> Option<ChatMsg> {
    if v["bot"].as_bool().unwrap_or(false) { return None; }
    let text: String = v["m"].as_str()?.chars().take(500).collect();
    let who: String = v["d"].as_str().or(v["u"].as_str()).unwrap_or("someone").chars().take(40).collect();
    let c = v["c"].as_str().unwrap_or("");
    let color = if c.len() == 7 && c.starts_with('#') && c[1..].bytes().all(|b| b.is_ascii_hexdigit()) { c.to_string() } else { "#c9c3ff".to_string() };
    let badge = if v["atlas"].as_bool().unwrap_or(false) { "bot" } else if v["mod"].as_bool().unwrap_or(false) { "mod" } else { "" };
    Some(ChatMsg { id: 0, who, color, text, badge, platform: plat(v["p"].as_str().unwrap_or("")) })
}

fn reader(token: String, gen: Arc<AtomicU64>, mine: u64, queue: Arc<Mutex<Vec<ChatMsg>>>, events: Arc<Mutex<Vec<LiveEvent>>>) {
    use std::io::BufRead;
    let push = |m: ChatMsg| { let mut q = queue.lock().unwrap_or_else(|e| e.into_inner()); if q.len() < 500 { q.push(m); } };
    let mut first = true;
    while gen.load(Ordering::Relaxed) == mine {
        if first {
            // The last few messages, so the panel isn't empty when you open it.
            if let Ok(r) = agent(15).get(&format!("{}/overlay/state/{token}", site())).call() {
                if let Some(v) = json(r) { for m in v["chat"].as_array().into_iter().flatten().filter_map(to_msg) { push(m); } }
            }
            first = false;
        }
        if let Ok(r) = agent(180).get(&format!("{}/overlay/events/{token}", site())).call() {
            let mut ev = String::new();
            for line in std::io::BufReader::new(r.into_reader()).lines() {
                if gen.load(Ordering::Relaxed) != mine { return; }
                let Ok(line) = line else { break };
                if let Some(e) = line.strip_prefix("event:") { ev = e.trim().to_string(); }
                else if let Some(d) = line.strip_prefix("data:") {
                    if ev == "chat" { if let Ok(v) = serde_json::from_str::<serde_json::Value>(d.trim()) { if let Some(m) = to_msg(&v) { push(m); } } }
                    else if ev == "event" {
                        if let Some(e) = serde_json::from_str::<serde_json::Value>(d.trim()).ok().as_ref().and_then(to_event) {
                            let mut q = events.lock().unwrap_or_else(|e| e.into_inner()); if q.len() < 200 { q.push(e); }
                        }
                    }
                } else if line.is_empty() { ev.clear(); }
            }
        }
        // Dropped (server restart, network): try again shortly.
        for _ in 0..10 { if gen.load(Ordering::Relaxed) != mine { return; } std::thread::sleep(Duration::from_millis(500)); }
    }
}

fn use_chat(acc: Signal<Account>, st: Signal<Studio>, mut feed: Signal<Feed>) {
    let chat = use_hook(|| Arc::new(ChatIn { gen: Arc::new(AtomicU64::new(0)), queue: Arc::new(Mutex::new(vec![])), events: Arc::new(Mutex::new(vec![])) }));
    let tel = use_context::<Signal<crate::state::Telemetry>>();
    use_future(move || { let chat = chat.clone(); async move {
        let mut running: Vec<String> = vec![];
        loop {
            // Which channel feeds to read: the picked channel (which already includes what it's combined with in
            // Atlas) plus any other linked channel that isn't part of it.
            let want: Vec<String> = {
                let a = acc.peek();
                match (a.signed_in(), a.primary()) {
                    (true, Some(p)) => {
                        let mut v = vec![p.token.clone()];
                        for c in a.channels.iter().filter(|c| c.key != p.key && !p.chat.contains(&c.key)) { v.push(c.token.clone()); }
                        v
                    }
                    _ => vec![],
                }
            };
            if want != running {
                let g = chat.gen.fetch_add(1, Ordering::Relaxed) + 1;
                chat.queue.lock().unwrap_or_else(|e| e.into_inner()).clear();
                if !want.is_empty() { feed.write().chat.clear(); }
                chat.events.lock().unwrap_or_else(|e| e.into_inner()).clear();
                for t in &want { let (gen, q, ev, t) = (chat.gen.clone(), chat.queue.clone(), chat.events.clone(), t.clone()); let _ = std::thread::Builder::new().name("atlas-chat".into()).spawn(move || reader(t, gen, g, q, ev)); }
                running = want;
            }
            let hidden = st.peek().hidden;
            tokio::time::sleep(Duration::from_millis(if hidden || running.is_empty() { 2000 } else { 400 })).await;
            let new: Vec<ChatMsg> = std::mem::take(&mut *chat.queue.lock().unwrap_or_else(|e| e.into_inner()));
            if !new.is_empty() {
                let mut f = feed.write();
                for mut m in new {
                    // Skip exact repeats (the same line arriving from two feeds).
                    if f.chat.iter().rev().take(30).any(|x| x.who == m.who && x.text == m.text && x.platform == m.platform) { continue; }
                    f.next += 1; m.id = f.next; f.chat.push(m);
                }
                let n = f.chat.len(); if n > 200 { f.chat.drain(..n - 200); }
            }
            // Real follows, subs, cheers and raids (Atlas sees them in your Twitch chat and follower list).
            let evs: Vec<LiveEvent> = std::mem::take(&mut *chat.events.lock().unwrap_or_else(|e| e.into_inner()));
            if !evs.is_empty() {
                use crate::state::{EvKind, Event};
                let secs = tel.peek().live_secs;
                let mut f = feed.write();
                for (kind, who, amount, note) in evs {
                    match kind { EvKind::Follow => f.followers += 1, EvKind::Sub => f.subs += if note == "gifted" { amount.max(1.0) as u32 } else { 1 }, EvKind::Bits => f.bits += amount as u32, EvKind::Tip => f.tips += amount, EvKind::Raid => {} }
                    f.next += 1;
                    let ev = Event { id: f.next, kind, who, amount, note, secs };
                    f.events.insert(0, ev);
                }
                f.events.truncate(60);
            }
        }
    }});
}

/// Your Twitch or Kick stream key, read live from the platform through Atlas with your linked login.
/// Kept in memory for this stream only; never saved. Ok((server, key)) or a message to show.
pub fn stream_key(acc: &Account, platform: &str) -> Result<(String, String), String> {
    if !acc.signed_in() || !is_token(&acc.token) { return Err(format!("Sign in with Atlas to go live on {platform} with your linked channel, or type its stream key under Custom server or key.")); }
    let url = format!("{}/app-api/stream-key?platform={platform}", site());
    let parse = |r: ureq::Response| json(r).unwrap_or_default();
    match agent(20).get(&url).set("Authorization", &format!("Bearer {}", acc.token)).call() {
        Ok(r) => {
            let v = parse(r);
            match (v["server"].as_str(), v["key"].as_str()) {
                (Some(s), Some(k)) if !k.trim().is_empty() => Ok((s.to_string(), k.to_string())),
                _ => Err("Atlas didn't send a stream key.".into()),
            }
        }
        Err(ureq::Error::Status(401, _)) => Err("You were signed out of Atlas. Sign in again (Widgets page).".into()),
        Err(ureq::Error::Status(_, r)) => Err(parse(r)["error"].as_str().unwrap_or("Atlas couldn't get your stream key.").to_string()),
        Err(ureq::Error::Transport(_)) => Err("Couldn't reach Atlas to get your stream key. Check your connection.".into()),
    }
}
