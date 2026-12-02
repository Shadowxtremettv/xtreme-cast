//! Android: no hidden overlay browser (web layers aren't streamed from the phone). Same names as overlay.rs
//! so the shared engine code compiles.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct PageSpec { pub key: String, pub url: String, pub css: String, pub width: u32, pub height: u32, pub fps: u32, pub refresh_on_show: bool, pub no_cache: bool }
#[allow(dead_code)]
pub fn reload(_key: &str) {}
#[allow(dead_code)]
pub fn browser_pid() -> Option<u32> { None }
pub fn sync_for(_owner: usize, _want: &[PageSpec], _fps: u32) -> Result<std::collections::HashMap<String, u16>, String> { Ok(Default::default()) }
pub fn release(_owner: usize) {}
#[allow(dead_code)]
pub fn shutdown() {}
/// The rate a compositor running at `fps` reads a page at (same rule as the desktop overlay.rs).
pub(crate) fn page_rate(spec: &PageSpec, fps: u32) -> u32 {
    let f = fps.clamp(1, 60);
    if spec.fps > 0 { spec.fps.clamp(1, 60).min(f) } else { f.min(30) }
}
