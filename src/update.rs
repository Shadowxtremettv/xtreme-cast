//! In-app updates. Checks https://app.innovativeatlas.pro/downloads/xtreme-cast/latest.json on start and
//! every 6 hours, unless "Check automatically" is off in Settings → Updates (AUTO_CHECK); "Check now" always works. A build is only installed if its SHA-256 matches AND its Ed25519 signature over
//! "xtreme-cast|<platform>|<version>|<sha256>" checks out against PUBLIC_KEY below (the private key stays on
//! the Atlas server; tools/release-xtreme-cast.mjs signs releases).
//! Windows: downloads the new .exe, swaps it in for the running one and relaunches.
//! Android: opens the .apk link in the browser to install (Android itself requires the same signing key).
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use dioxus::prelude::*;

pub const LATEST: &str = "https://app.innovativeatlas.pro/downloads/xtreme-cast/latest.json";
const PUBLIC_KEY: &str = "P/qEHDTOzaKIsuUbXkZaR8rgsrKEvDi8wYmuTNVrf+g=";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Settings → Updates → "Check automatically" (ObsSettings::auto_update), mirrored here for the checker thread.
pub static AUTO_CHECK: AtomicBool = AtomicBool::new(true);
#[cfg(target_os = "android")] const PLATFORM: &str = "android";
#[cfg(not(target_os = "android"))] const PLATFORM: &str = "windows";

#[derive(Clone, PartialEq, Debug, serde::Deserialize)]
pub struct Build { pub version: String, pub url: String, pub sha256: String, pub sig: String, #[serde(default)] pub size: u64 }

#[derive(Clone, PartialEq, Debug, serde::Deserialize)]
struct Latest { #[serde(default)] notes: String, windows: Option<Build>, android: Option<Build> }

#[derive(Clone, PartialEq, Debug, Default)]
pub enum Update {
    #[default] Idle,
    Checking,
    UpToDate,
    Available { build: Build, notes: String },
    Downloading { version: String, pct: u8 },
    Installing,
    Failed(String),
}

pub(crate) fn newer(a: &str, b: &str) -> bool {
    let p = |s: &str| s.split('.').map(|x| x.parse::<u32>().unwrap_or(0)).collect::<Vec<_>>();
    p(a) > p(b)
}

fn agent() -> ureq::Agent { ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(10)).timeout_read(Duration::from_secs(60)).build() }

/// Asks the server for the newest build for this platform.
fn check() -> Update {
    let res = match agent().get(LATEST).set("User-Agent", &format!("XtremeCast/{VERSION}")).call() {
        Ok(r) => r,
        // Nothing published yet: not an error, there's simply nothing newer.
        Err(ureq::Error::Status(404, _)) => return Update::UpToDate,
        Err(ureq::Error::Status(code, _)) => return Update::Failed(format!("Couldn't check for updates (the server answered {code}). It'll try again later.")),
        Err(ureq::Error::Transport(_)) => return Update::Failed("Couldn't check for updates (no connection). It'll try again later.".into()),
    };
    let latest: Latest = match res.into_string().ok().and_then(|t| serde_json::from_str::<Latest>(&t).ok()) {
        Some(l) => l,
        None => return Update::Failed("Couldn't read the update info. It'll try again later.".into()),
    };
    let build = if PLATFORM == "android" { latest.android } else { latest.windows };
    match build {
        Some(b) if newer(&b.version, VERSION) => Update::Available { build: b, notes: latest.notes },
        _ => Update::UpToDate,
    }
}

/// True if `sha256` (hex) is signed by the Atlas update key for this version.
pub(crate) fn signature_ok_for(what: &str, version: &str, sig_b64: &str, sha256: &str) -> bool {
    use base64::Engine;
    use ed25519_dalek::{Signature, Verifier, VerifyingKey};
    let b64 = base64::engine::general_purpose::STANDARD;
    let Ok(pk) = b64.decode(PUBLIC_KEY) else { return false };
    let Ok(pk) = <[u8; 32]>::try_from(pk.as_slice()) else { return false };
    let Ok(key) = VerifyingKey::from_bytes(&pk) else { return false };
    let Ok(sig) = b64.decode(sig_b64) else { return false };
    let Ok(sig) = Signature::from_slice(&sig) else { return false };
    key.verify(format!("xtreme-cast|{what}|{version}|{sha256}").as_bytes(), &sig).is_ok()
}

fn signature_ok(b: &Build, sha256: &str) -> bool {
    use base64::Engine;
    use ed25519_dalek::{Signature, Verifier, VerifyingKey};
    let b64 = base64::engine::general_purpose::STANDARD;
    let Ok(pk) = b64.decode(PUBLIC_KEY) else { return false };
    let Ok(pk) = <[u8; 32]>::try_from(pk.as_slice()) else { return false };
    let Ok(key) = VerifyingKey::from_bytes(&pk) else { return false };
    let Ok(sig) = b64.decode(&b.sig) else { return false };
    let Ok(sig) = Signature::from_slice(&sig) else { return false };
    key.verify(format!("xtreme-cast|{PLATFORM}|{}|{sha256}", b.version).as_bytes(), &sig).is_ok()
}

/// Windows: download, verify, swap the .exe and relaunch. `set` reports progress.
#[cfg(not(target_os = "android"))]
fn install(b: Build, set: impl Fn(Update)) -> Result<(), String> {
    use sha2::{Digest, Sha256};
    use std::io::{Read, Write};
    if !b.url.starts_with("https://app.innovativeatlas.pro/downloads/xtreme-cast/") { return Err("That update isn't from Atlas.".into()); }
    let res = agent().get(&b.url).call().map_err(|e| format!("Download failed: {e}"))?;
    let total = res.header("Content-Length").and_then(|v| v.parse::<u64>().ok()).unwrap_or(b.size).max(1);
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let new = exe.with_extension("update.exe");
    let mut out = std::fs::File::create(&new).map_err(|e| format!("Can't write the update next to the app: {e}"))?;
    let (mut hasher, mut got, mut buf, mut last) = (Sha256::new(), 0u64, vec![0u8; 64 * 1024], 0u8);
    let mut rd = res.into_reader();
    loop {
        let n = rd.read(&mut buf).map_err(|e| format!("Download interrupted: {e}"))?;
        if n == 0 { break; }
        hasher.update(&buf[..n]); out.write_all(&buf[..n]).map_err(|e| e.to_string())?; got += n as u64;
        let pct = (got * 100 / total).min(100) as u8;
        if pct != last { last = pct; set(Update::Downloading { version: b.version.clone(), pct }); }
    }
    drop(out);
    let sha: String = hasher.finalize().iter().map(|x| format!("{x:02x}")).collect();
    if sha != b.sha256.to_lowercase() || !signature_ok(&b, &sha) {
        let _ = std::fs::remove_file(&new);
        return Err("The download didn't pass the safety check (fingerprint or signature), so it wasn't installed.".into());
    }
    set(Update::Installing);
    // Windows lets a running .exe be renamed, not overwritten: move it aside, put the new one in its place.
    let old = exe.with_extension("old.exe");
    let _ = std::fs::remove_file(&old);
    std::fs::rename(&exe, &old).map_err(|e| format!("Couldn't replace the app: {e}"))?;
    if let Err(e) = std::fs::rename(&new, &exe) { let _ = std::fs::rename(&old, &exe); return Err(format!("Couldn't replace the app: {e}")); }
    std::process::Command::new(&exe).spawn().map_err(|e| format!("Updated, but couldn't restart: {e}. Open Xtreme Cast again."))?;
    std::process::exit(0);
}

/// Android: let the browser download the .apk; the system installer takes it from there.
#[cfg(target_os = "android")]
fn install(b: Build, _set: impl Fn(Update)) -> Result<(), String> {
    if !b.url.starts_with("https://app.innovativeatlas.pro/downloads/xtreme-cast/") { return Err("That update isn't from Atlas.".into()); }
    webbrowser::open(&b.url).map_err(|e| format!("Couldn't open the download: {e}"))
}

/// Leftover from the last update (the old .exe), removed on the next start.
pub fn clean_up() {
    #[cfg(not(target_os = "android"))]
    if let Ok(exe) = std::env::current_exe() { let _ = std::fs::remove_file(exe.with_extension("old.exe")); let _ = std::fs::remove_file(exe.with_extension("update.exe")); }
}

/// Runs the checker in the background and mirrors its state into the `Update` signal.
/// `trigger`: bump to check now; `go`: bump to install the available build.
pub fn use_updates(mut state: Signal<Update>, trigger: Signal<u32>, go: Signal<u32>) {
    let shared = use_hook(|| Arc::new(Mutex::new(Update::Idle)));
    let worker = shared.clone();
    use_hook(move || {
        clean_up();
        let w = worker.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(4));
            // Every 6 hours while "Check automatically" is on; turned back on, it checks within half a minute.
            // (A manual "Check now" runs in its own thread.)
            let mut next = std::time::Instant::now();
            loop {
                if AUTO_CHECK.load(Ordering::Relaxed) && std::time::Instant::now() >= next {
                    *w.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Update::Checking;
                    let r = check();
                    *w.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = r;
                    next = std::time::Instant::now() + Duration::from_secs(6 * 3600);
                }
                std::thread::sleep(Duration::from_secs(30));
            }
        });
    });
    // Copy the worker's state into the UI twice a second.
    let s2 = shared.clone();
    use_future(move || { let s2 = s2.clone(); async move {
        loop {
            tokio::time::sleep(Duration::from_millis(500)).await;
            let v = s2.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
            if *state.peek() != v { state.set(v); }
        }
    } });
    // Manual check.
    let s3 = shared.clone();
    use_effect(move || {
        if trigger() == 0 { return; }
        let s = s3.clone();
        std::thread::spawn(move || { *s.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Update::Checking; let r = check(); *s.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = r; });
    });
    // Install.
    let s4 = shared.clone();
    use_effect(move || {
        if go() == 0 { return; }
        let Update::Available { build, .. } = s4.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone() else { return };
        let s = s4.clone();
        std::thread::spawn(move || {
            let report = |u: Update| *s.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = u;
            if let Err(e) = install(build, report) { *s.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Update::Failed(e); }
        });
    });
}
