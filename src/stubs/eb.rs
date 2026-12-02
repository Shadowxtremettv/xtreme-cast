//! Android: no Twitch Enhanced Broadcasting from the phone. Same names as eb.rs.
#[derive(Clone, PartialEq, Debug)]
pub struct Config;
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Status { pub state: crate::engine::State, pub fps: f64, pub kbps: f64, pub frames: u64, pub dropped: u64, pub tracks: usize, pub problem: String }
pub fn configure(_key: &str, _canvases: &[(u32, u32, u32)], _max: Option<u32>) -> Result<Config, String> { Err("PC only".into()) }
pub fn start(_cfg: Config, _canvases: [(u32, u32, u32); 2]) -> Result<(), String> { Err("PC only".into()) }
pub fn stop() {}
pub fn status() -> Status { Status::default() }
pub fn is_running() -> bool { false }
