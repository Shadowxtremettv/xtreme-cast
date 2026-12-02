//! Android: no Spout2 / NDI receiving (PC only). Same names as feeds.rs so the shared engine code compiles.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum FeedKind { Spout(String), Ndi(String) }
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct FeedSpec { pub key: String, pub kind: FeedKind }
pub fn sync_for(_owner: usize, _want: &[FeedSpec], _fps: u32) -> std::collections::HashMap<String, u16> { Default::default() }
pub fn release(_owner: usize) {}
