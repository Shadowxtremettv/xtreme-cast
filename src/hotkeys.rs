//! Hotkeys from Settings → Hotkeys. A key with Ctrl, Alt, Shift or Win (or an F-key) works everywhere in
//! Windows, even while a game has focus (RegisterHotKey); a plain single key (like Z) only works while
//! Xtreme Cast is focused, so it never steals that key from other apps.
//! Actions are by position in ObsSettings::hotkeys: start/stop streaming, start/stop recording, Studio Mode
//! transition, mute mic, Zen Mode, safe zones.
use std::sync::{Arc, Mutex, OnceLock};

/// Parses "Ctrl+Shift+S" → (modifier flags, virtual-key code). None for empty or unknown keys.
pub fn parse(s: &str) -> Option<(u32, u32)> {
    const ALT: u32 = 0x1; const CTRL: u32 = 0x2; const SHIFT: u32 = 0x4; const WIN: u32 = 0x8;
    let mut mods = 0;
    let mut key: Option<u32> = None;
    for t in s.split('+').map(|t| t.trim()).filter(|t| !t.is_empty()) {
        let l = t.to_lowercase();
        match l.as_str() {
            "ctrl" | "control" => mods |= CTRL,
            "alt" => mods |= ALT,
            "shift" => mods |= SHIFT,
            "win" | "windows" | "super" | "meta" | "cmd" => mods |= WIN,
            _ => {
                if key.is_some() { return None; }
                key = Some(match l.as_str() {
                    "space" => 0x20, "pageup" | "pgup" => 0x21, "pagedown" | "pgdn" => 0x22, "end" => 0x23, "home" => 0x24,
                    "left" => 0x25, "up" => 0x26, "right" => 0x27, "down" => 0x28, "insert" | "ins" => 0x2D, "delete" | "del" => 0x2E,
                    "pause" => 0x13, "scrolllock" => 0x91, "tab" => 0x09, "enter" | "return" => 0x0D, "backspace" => 0x08,
                    "-" | "minus" => 0xBD, "=" | "plus" => 0xBB, "," => 0xBC, "." => 0xBE, "/" => 0xBF, ";" => 0xBA, "'" => 0xDE, "[" => 0xDB, "]" => 0xDD, "\\" => 0xDC, "`" => 0xC0,
                    k if k.len() == 1 && k.as_bytes()[0].is_ascii_alphanumeric() => k.to_ascii_uppercase().as_bytes()[0] as u32,
                    k if k.starts_with("numpad") => { let n: u32 = k[6..].parse().ok().filter(|n| *n <= 9)?; 0x60 + n }
                    k if k.starts_with('f') && k.len() <= 3 => { let n: u32 = k[1..].parse().ok().filter(|n| (1..=24).contains(n))?; 0x6F + n }
                    _ => return None,
                });
            }
        }
    }
    key.map(|k| (mods, k))
}

/// Works everywhere in Windows (has a modifier, or is an F-key / Pause / Scroll Lock / Numpad key).
pub fn is_global(mods: u32, vk: u32) -> bool { mods != 0 || (0x70..=0x87).contains(&vk) || vk == 0x13 || vk == 0x91 || (0x60..=0x69).contains(&vk) }

/// Hotkeys pressed since the app last looked (action index).
fn pressed() -> &'static Arc<Mutex<Vec<usize>>> { static P: OnceLock<Arc<Mutex<Vec<usize>>>> = OnceLock::new(); P.get_or_init(Default::default) }
fn wanted() -> &'static Mutex<Option<Vec<(usize, u32, u32)>>> { static W: OnceLock<Mutex<Option<Vec<(usize, u32, u32)>>>> = OnceLock::new(); W.get_or_init(Default::default) }

pub fn take_pressed() -> Vec<usize> { std::mem::take(&mut *pressed().lock().unwrap_or_else(std::sync::PoisonError::into_inner)) }

/// Sets the global hotkeys (from the Settings list). Cheap to call often: only changes are applied.
pub fn set(list: &[(String, String)]) {
    let v: Vec<(usize, u32, u32)> = list.iter().enumerate().filter_map(|(i, (_, k))| parse(k).filter(|(m, vk)| is_global(*m, *vk)).map(|(m, vk)| (i, m, vk))).collect();
    static LAST: OnceLock<Mutex<Option<Vec<(usize, u32, u32)>>>> = OnceLock::new();
    let mut last = LAST.get_or_init(Default::default).lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if last.as_ref() == Some(&v) { return; }
    *last = Some(v.clone());
    *wanted().lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(v);
    start();
}

/// One thread owns the registrations (Windows ties them to the thread) and reads WM_HOTKEY.
#[cfg(target_os = "windows")]
fn start() {
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        let _ = std::thread::Builder::new().name("hotkeys".into()).spawn(|| {
            use windows_sys::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey, MOD_NOREPEAT};
            use windows_sys::Win32::UI::WindowsAndMessaging::{PeekMessageW, MSG, PM_REMOVE, WM_HOTKEY};
            let mut active: Vec<i32> = vec![];
            loop {
                if let Some(v) = wanted().lock().unwrap_or_else(std::sync::PoisonError::into_inner).take() {
                    for id in active.drain(..) { unsafe { UnregisterHotKey(std::ptr::null_mut(), id); } }
                    for (i, m, vk) in v {
                        let id = i as i32 + 1;
                        // Taken by another app: that hotkey just doesn't work here (logged).
                        if unsafe { RegisterHotKey(std::ptr::null_mut(), id, m | MOD_NOREPEAT, vk) } != 0 { active.push(id); }
                        else { crate::engine::log(&format!("hotkey {i}: already used by another app")); }
                    }
                }
                let mut msg: MSG = unsafe { std::mem::zeroed() };
                while unsafe { PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) } != 0 {
                    if msg.message == WM_HOTKEY && msg.wParam >= 1 {
                        let mut p = pressed().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                        if p.len() < 20 { p.push(msg.wParam - 1); }
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(30));
            }
        });
    });
}
#[cfg(not(target_os = "windows"))]
fn start() {}

/// In-app keys: a plain key from the list (no modifiers) pressed while Xtreme Cast is focused → its action.
pub fn local_action(list: &[(String, String)], key: &str, ctrl: bool, alt: bool, shift: bool) -> Option<usize> {
    if ctrl || alt || shift || key.chars().count() != 1 { return None; }
    list.iter().position(|(_, k)| { let k = k.trim(); k.chars().count() == 1 && k.eq_ignore_ascii_case(key) })
}

/// Does action `i` (by Settings position) on the studio.
pub fn run(s: &mut crate::state::Studio, i: usize) {
    use crate::state::Live;
    match i {
        0 => match s.live {
            Live::Off => { if s.dests.iter().any(|d| d.enabled) { s.live = Live::Starting; } else { s.golive_open = true; } }
            Live::On => s.live = Live::Stopping,
            _ => {}
        },
        1 => s.recording = !s.recording,
        2 => { if s.studio_mode { s.transition_now(); } }
        3 => { if let Some(c) = s.channels.iter_mut().find(|c| matches!(c.source, crate::audio::AudioSrc::Input(_))) { c.muted = !c.muted; } }
        4 => s.zen = !s.zen,
        5 => s.safe_zones = !s.safe_zones,
        _ => {}
    }
}
