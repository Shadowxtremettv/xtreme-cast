//! Real audio levels for the mixer. Each mixer channel listens to one device: a microphone or other input,
//! or an output device captured with WASAPI loopback ("Desktop Audio" = what's playing on your speakers).
//! A background thread owns the capture streams; the meters read the peak level since their last look.
//! While streaming or recording, each channel's sound is also kept (resampled to 48 kHz stereo) and mixed
//! by mix_to(): volume, mute and ducking applied, out as 16-bit PCM for the encoder (engine.rs).
//! Otherwise only the loudness is measured; nothing is kept.
//! Besides devices, a channel can hear one app (Application Audio Capture: WASAPI process loopback) or a
//! Media source's file (decoded by the streaming engine, in real time).
//! Android: capture isn't built in yet, so channels report no level (the mixer says so).
use std::collections::HashMap;
use std::sync::{mpsc, Arc, Mutex, OnceLock};

/// Which device a channel listens to. An empty name means the system default.
#[derive(Clone, PartialEq, Eq, Hash, Debug, serde::Serialize, serde::Deserialize)]
pub enum AudioSrc {
    None, Input(String), Output(String),
    /// One app's sound, by its program file name (e.g. "Spotify.exe"); empty = not picked yet.
    App(String),
    /// A media file's sound (path or URL) and whether it loops.
    Media(String, bool),
    /// The browser sources' sound (the hidden overlay browser), for "Control audio via OBS".
    Browser,
    /// What plays on the speakers, without the browser sources (used instead of the default speakers while
    /// browser audio has its own channel, so it isn't heard twice).
    DesktopNoBrowser,
}

impl AudioSrc {
    pub fn describe(&self) -> String {
        match self {
            AudioSrc::None => "No device".into(),
            AudioSrc::Input(n) if n.is_empty() => "Default microphone".into(),
            AudioSrc::Output(n) if n.is_empty() => "Default speakers (loopback)".into(),
            AudioSrc::Input(n) => n.clone(),
            AudioSrc::Output(n) => format!("{n} (loopback)"),
            AudioSrc::App(n) if n.is_empty() => "Pick an app".into(),
            AudioSrc::App(n) => format!("{n} (app audio)"),
            AudioSrc::Browser => "Browser sources".into(),
            AudioSrc::DesktopNoBrowser => "Default speakers (loopback)".into(),
            AudioSrc::Media(p, _) => format!("{} (media)", p.rsplit(['\\', '/']).next().unwrap_or(p)),
        }
    }
}

enum Cmd { Set(u32, AudioSrc), Remove(u32) }

/// How a channel goes into the stream mix.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct MixParams { pub volume_db: f64, pub muted: bool, pub duck_under: u32, pub duck_db: f64,
    /// The channel's filters: (type name, on, amount 0–100), in order (dsp.rs).
    pub filters: Vec<(String, bool, f64)>,
    /// A microphone (an input device): what Ichirin's button listens to and bleeps (censor.rs).
    pub censor: bool }

pub const MIX_RATE: u32 = 48_000;

pub struct Audio {
    tx: Mutex<mpsc::Sender<Cmd>>,
    /// Captured sound per channel (48 kHz stereo, interleaved) while taps are on.
    pub taps: Arc<Mutex<HashMap<u32, std::collections::VecDeque<f32>>>>,
    pub tapping: Arc<std::sync::atomic::AtomicBool>,
    pub mix: Arc<Mutex<HashMap<u32, MixParams>>>,
    /// More places the mix goes (the vertical stream), until their stop flag is set or writing fails.
    sinks: Arc<Mutex<Vec<(Box<dyn std::io::Write + Send>, Arc<std::sync::atomic::AtomicBool>)>>>,
    /// Peak (left, right) per channel since the meters last read it, 0..1.
    pub peaks: Arc<Mutex<HashMap<u32, (f32, f32)>>>,
    /// Problems opening a device, per channel (shown under the channel name).
    pub errors: Arc<Mutex<HashMap<u32, String>>>,
}

static ENGINE: OnceLock<Audio> = OnceLock::new();

/// The audio engine (started on first use).
pub fn engine() -> &'static Audio {
    ENGINE.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Cmd>();
        let peaks = Arc::new(Mutex::new(HashMap::new()));
        let errors = Arc::new(Mutex::new(HashMap::new()));
        let taps = Arc::new(Mutex::new(HashMap::new()));
        let tapping = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (p2, e2, t2, g2) = (peaks.clone(), errors.clone(), taps.clone(), tapping.clone());
        std::thread::Builder::new().name("audio".into()).spawn(move || run(rx, p2, e2, t2, g2)).ok();
        Audio { tx: Mutex::new(tx), peaks, errors, taps, tapping, mix: Arc::new(Mutex::new(HashMap::new())), sinks: Arc::new(Mutex::new(vec![])) }
    })
}

impl Audio {
    pub fn set(&self, id: u32, src: AudioSrc) { let _ = self.tx.lock().unwrap_or_else(std::sync::PoisonError::into_inner).send(Cmd::Set(id, src)); }
    pub fn remove(&self, id: u32) { let _ = self.tx.lock().unwrap_or_else(std::sync::PoisonError::into_inner).send(Cmd::Remove(id)); }
    /// Peaks since the last call, then reset.
    pub fn take_peaks(&self) -> HashMap<u32, (f32, f32)> { std::mem::take(&mut *self.peaks.lock().unwrap_or_else(std::sync::PoisonError::into_inner)) }
    pub fn error(&self, id: u32) -> Option<String> { self.errors.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(&id).cloned() }
    /// Also send the mix here (a copy), until `stop` is set.
    pub fn add_sink(&self, out: Box<dyn std::io::Write + Send>, stop: Arc<std::sync::atomic::AtomicBool>) { self.sinks.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push((out, stop)); }
    /// Drops (closes) the sinks that were asked to stop, without waiting for the next block of sound.
    pub fn prune_sinks(&self) { self.sinks.lock().unwrap_or_else(std::sync::PoisonError::into_inner).retain(|(_, st)| !st.load(std::sync::atomic::Ordering::Relaxed)); }
    /// Keep the mixer's settings in step with the app (cheap; call whenever channels may have changed).
    pub fn set_mix(&self, all: HashMap<u32, MixParams>) {
        let mut m = self.mix.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if *m != all { *m = all; }
    }
    /// Mixes every channel into 48 kHz stereo 16-bit PCM and writes it to `out` in real time (10 ms blocks)
    /// until `stop` is set or writing fails. Ducking works here too, on the raw sound.
    pub fn mix_to(&self, mut out: impl std::io::Write, stop: Arc<std::sync::atomic::AtomicBool>) {
        use std::sync::atomic::Ordering;
        const BLOCK: usize = (MIX_RATE / 100) as usize;   // frames per 10 ms
        self.tapping.store(true, Ordering::Relaxed);
        self.taps.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clear();
        let mut duck: HashMap<u32, f64> = HashMap::new();
        let mut dsp: HashMap<u32, crate::dsp::ChannelDsp> = HashMap::new();
        let start = std::time::Instant::now();
        let mut blocks: u64 = 0;
        let mut buf = vec![0u8; BLOCK * 4];
        let mut acc = vec![0f32; BLOCK * 2];
        // Ichirin's button: with the stream's delay on, the sound goes out DELAY behind (silence first), the mics
        // separately so the beep can go over them alone; the listener hears the mics as they come in.
        let (session, delay_secs) = crate::censor::session_now();
        let delay = (delay_secs * 100.0).round() as usize;   // in 10 ms blocks
        let mut mic = vec![0f32; BLOCK * 2];
        let mut heard = vec![0f32; BLOCK * 2];
        let mut later_rest: std::collections::VecDeque<Vec<f32>> = (0..delay).map(|_| vec![0f32; BLOCK * 2]).collect();
        let mut later_mic: std::collections::VecDeque<Vec<f32>> = (0..delay).map(|_| vec![0f32; BLOCK * 2]).collect();
        let mut bleeper = if delay > 0 { Some(crate::censor::Bleeper::new()) } else { None };
        let mut reads: HashMap<u32, TapRead> = HashMap::new();
        while !stop.load(Ordering::Relaxed) {
            // Real-time pacing: block n is due at n × 10 ms.
            let due = start + std::time::Duration::from_millis(blocks * 10);
            let now = std::time::Instant::now();
            if due > now { std::thread::sleep(due - now); }
            blocks += 1;
            let params = self.mix.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
            let mut chunks: HashMap<u32, Vec<f32>> = HashMap::new();
            {
                let mut taps = self.taps.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                reads.retain(|id, _| taps.contains_key(id));
                for (id, q) in taps.iter_mut() { chunks.insert(*id, reads.entry(*id).or_insert_with(TapRead::new).take(q, blocks)); }
            }
            // Who has sound (before filters), for ducking.
            let loud: std::collections::HashSet<u32> = chunks.iter().filter(|(_, v)| v.iter().fold(0f32, |m, x| m.max(x.abs())) > 0.0056).map(|(id, _)| *id).collect();
            let talking = |id: u32| loud.contains(&id) && !params.get(&id).map(|p| p.muted).unwrap_or(true);
            acc.iter_mut().for_each(|x| *x = 0.0);
            mic.iter_mut().for_each(|x| *x = 0.0);
            heard.iter_mut().for_each(|x| *x = 0.0);
            dsp.retain(|id, _| params.contains_key(id));
            for (id, v) in chunks.iter_mut() {
                let Some(p) = params.get(id) else { continue };
                // Filters (noise suppression, gate, compressor…) on this channel's sound.
                let d = dsp.entry(*id).or_insert_with(crate::dsp::ChannelDsp::new);
                d.set(&p.filters);
                if !d.is_empty() { d.process(v); }
                let target = if p.duck_under != 0 && talking(p.duck_under) { -p.duck_db.abs() } else { 0.0 };
                let d = duck.entry(*id).or_insert(0.0);
                *d += (target - *d) * if target < *d { 0.2 } else { 0.02 };   // ~50 ms down, ~500 ms up
                if p.muted { continue; }
                let g = 10f64.powf((p.volume_db + *d) / 20.0) as f32;
                if !g.is_finite() { continue; }
                if delay > 0 && p.censor {
                    for (h, x) in heard.iter_mut().zip(v.iter()) { *h += x; }
                    for (a, x) in mic.iter_mut().zip(v.iter()) { *a += x * g; }
                } else {
                    for (a, x) in acc.iter_mut().zip(v.iter()) { *a += x * g; }
                }
            }
            if let Some(b) = bleeper.as_mut() {
                let now = (blocks - 1) * BLOCK as u64;
                b.hear(&heard, now);
                later_rest.push_back(acc.clone());
                later_mic.push_back(mic.clone());
                let rest = later_rest.pop_front().unwrap_or_else(|| vec![0f32; BLOCK * 2]);
                let mut m = later_mic.pop_front().unwrap_or_else(|| vec![0f32; BLOCK * 2]);
                if now >= (delay * BLOCK) as u64 { b.apply(&mut m, now - (delay * BLOCK) as u64); }
                for ((a, r), x) in acc.iter_mut().zip(rest.iter()).zip(m.iter()) { *a = r + x; }
                crate::censor::set_bleeped(b.count.load(std::sync::atomic::Ordering::Relaxed));
            }
            for (i, a) in acc.iter().enumerate() {
                let v = (a.clamp(-1.0, 1.0) * 32767.0) as i16;
                buf[i * 2..i * 2 + 2].copy_from_slice(&v.to_le_bytes());
            }
            if out.write_all(&buf).is_err() { break; }
            {
                let mut sinks = self.sinks.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                sinks.retain_mut(|(w, stop)| !stop.load(Ordering::Relaxed) && w.write_all(&buf).is_ok());
            }
        }
        self.tapping.store(false, Ordering::Relaxed);
        self.taps.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clear();
        crate::censor::end_session(session);
    }
}

/// Reads one channel's captured sound for the mixer, 10 ms at a time. Windows hands sound over in packets a few
/// ms early or late (apps and media files in bigger lumps), and every device's clock runs a little fast or slow.
/// Taking just what had arrived by each 10 ms (silence for the rest) made clicks and gaps on stream, so:
/// a cushion is kept (30 ms, more if the sound keeps arriving late), a fast or slow clock is evened out one sample
/// at a time, and silence goes in only when the sound has really stopped.
pub(crate) struct TapRead { primed: bool, target: usize, avg: f64, starved: Option<u64> }

impl TapRead {
    const BLOCK: usize = (MIX_RATE / 100) as usize;
    /// The cushion to start with, the most it grows to, and how far past it the sound can get (after a hold-up)
    /// before the oldest is skipped, all in frames.
    const START: usize = Self::BLOCK * 3;
    const MOST: usize = Self::BLOCK * 25;
    const SLACK: usize = Self::BLOCK * 20;

    pub(crate) fn new() -> Self { TapRead { primed: false, target: Self::START, avg: 0.0, starved: None } }

    /// The next 10 ms (48 kHz stereo, interleaved) from `q`, at mixer block number `tick`.
    pub(crate) fn take(&mut self, q: &mut std::collections::VecDeque<f32>, tick: u64) -> Vec<f32> {
        let b = Self::BLOCK;
        let mut out = vec![0f32; b * 2];
        let have = q.len() / 2;
        if !self.primed {
            // The sound came back within 100 ms of running out: it was late, not finished, so keep a bigger cushion.
            if have > 0 { if let Some(t) = self.starved.take() { if tick.saturating_sub(t) <= 10 { self.target = (self.target + b * 2).min(Self::MOST); } } }
            if have < self.target { return out; }
            self.primed = true;
            self.avg = have as f64;
        }
        if have > self.target + Self::SLACK { q.drain(..(have - self.target) * 2); self.avg = self.target as f64; }
        let have = q.len() / 2;
        self.avg += (have as f64 - self.avg) * 0.01;
        // A clock running fast or slow moves the cushion: past 5 ms off, one sample more or fewer per 10 ms (0.2 %).
        let want = if self.avg > (self.target + b / 2) as f64 { b + 1 } else if self.avg < self.target.saturating_sub(b / 2) as f64 { b - 1 } else { b };
        // Just short of a whole block: repeat a sample rather than run out.
        let want = want.min(have.max(b - 1));
        if have < want {
            // Ran out: what there is, then silence until the cushion has filled again.
            for (o, x) in out.iter_mut().zip(q.drain(..)) { *o = x; }
            self.primed = false;
            self.starved = Some(tick);
            return out;
        }
        let f: Vec<f32> = q.drain(..want * 2).collect();
        if want == b { out.copy_from_slice(&f); return out; }
        // The sample to skip or repeat: where the sound changes least, so the seam can't be heard.
        let d = |n: usize| (f[n * 2 + 2] - f[n * 2]).abs() + (f[n * 2 + 3] - f[n * 2 + 1]).abs();
        let k = (1..want - 1).min_by(|&i, &j| d(i).total_cmp(&d(j))).unwrap_or(1);
        match want.cmp(&b) {
            std::cmp::Ordering::Equal => out.copy_from_slice(&f),
            std::cmp::Ordering::Greater => { out[..k * 2].copy_from_slice(&f[..k * 2]); out[k * 2..].copy_from_slice(&f[(k + 1) * 2..]); }
            std::cmp::Ordering::Less => { out[..(k + 1) * 2].copy_from_slice(&f[..(k + 1) * 2]); out[(k + 1) * 2..].copy_from_slice(&f[k * 2..]); }
        }
        out
    }
}

/// Linear resampler to 48 kHz stereo for one device (state carried between callbacks).
#[cfg(not(target_os = "android"))]
struct Resampler { step: f64, pos: f64, prev: (f32, f32) }
#[cfg(not(target_os = "android"))]
impl Resampler {
    fn new(rate: u32) -> Self { Resampler { step: rate.max(1) as f64 / MIX_RATE as f64, pos: 0.0, prev: (0.0, 0.0) } }
    /// frames: (l, r) at the device rate → push 48 kHz interleaved stereo into out.
    fn run(&mut self, frames: &[(f32, f32)], out: &mut std::collections::VecDeque<f32>) {
        // Think of the input as [last frame of the previous block, frames…]: position p sits between
        // entry floor(p) and the next one.
        let n = frames.len() as f64;
        while self.pos < n {
            let i = self.pos.floor() as usize;
            let t = (self.pos - i as f64) as f32;
            let a = if i == 0 { self.prev } else { frames[i - 1] };
            let b = frames[i];
            out.push_back(a.0 + (b.0 - a.0) * t);
            out.push_back(a.1 + (b.1 - a.1) * t);
            self.pos += self.step;
        }
        self.pos -= n;
        if let Some(l) = frames.last() { self.prev = *l; }
    }
}

/// (inputs, outputs) device names.
#[cfg(not(target_os = "android"))]
pub fn devices() -> (Vec<String>, Vec<String>) {
    use cpal::traits::{DeviceTrait, HostTrait};
    let host = cpal::default_host();
    let ins: Vec<String> = host.input_devices().map(|d| d.filter_map(|x| x.name().ok()).collect()).unwrap_or_default();
    let outs: Vec<String> = host.output_devices().map(|d| d.filter_map(|x| x.name().ok()).collect()).unwrap_or_default();
    (ins, outs)
}
#[cfg(target_os = "android")]
pub fn devices() -> (Vec<String>, Vec<String>) { (vec![], vec![]) }

pub const SUPPORTED: bool = cfg!(not(target_os = "android"));

#[cfg(not(target_os = "android"))]
fn run(rx: mpsc::Receiver<Cmd>, peaks: Arc<Mutex<HashMap<u32, (f32, f32)>>>, errors: Arc<Mutex<HashMap<u32, String>>>,
       taps: Arc<Mutex<HashMap<u32, std::collections::VecDeque<f32>>>>, tapping: Arc<std::sync::atomic::AtomicBool>) {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    let host = cpal::default_host();
    let mut streams: HashMap<u32, (AudioSrc, cpal::Stream)> = HashMap::new();
    // App and media channels each run on their own thread until their stop flag is set.
    let mut feeders: HashMap<u32, (AudioSrc, Arc<std::sync::atomic::AtomicBool>)> = HashMap::new();
    let stop_feeder = |f: &mut HashMap<u32, (AudioSrc, Arc<std::sync::atomic::AtomicBool>)>, id: u32| { if let Some((_, s)) = f.remove(&id) { s.store(true, std::sync::atomic::Ordering::Relaxed); } };
    for cmd in rx {
        match cmd {
            Cmd::Remove(id) => { streams.remove(&id); stop_feeder(&mut feeders, id); errors.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&id); peaks.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&id); }
            Cmd::Set(id, src) => {
                if streams.get(&id).map(|(s, _)| s == &src).unwrap_or(false) || feeders.get(&id).map(|(s, _)| s == &src).unwrap_or(false) { continue; }
                streams.remove(&id);
                stop_feeder(&mut feeders, id);
                errors.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&id);
                peaks.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&id);
                if src == AudioSrc::None { continue; }
                if matches!(src, AudioSrc::App(_) | AudioSrc::Media(..) | AudioSrc::Browser | AudioSrc::DesktopNoBrowser) {
                    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
                    let ctx = Feed { id, stop: stop.clone(), peaks: peaks.clone(), errors: errors.clone(), taps: taps.clone(), tapping: tapping.clone() };
                    let s2 = src.clone();
                    let _ = std::thread::Builder::new().name("audio-feed".into()).spawn(move || match s2 {
                        AudioSrc::App(exe) => app_feed(ctx, exe),
                        AudioSrc::Media(path, looping) => media_feed(ctx, path, looping),
                        AudioSrc::Browser => browser_feed(ctx, true),
                        AudioSrc::DesktopNoBrowser => browser_feed(ctx, false),
                        _ => {}
                    });
                    feeders.insert(id, (src, stop));
                    continue;
                }
                let (loopback, name) = match &src { AudioSrc::Input(n) => (false, n.clone()), AudioSrc::Output(n) => (true, n.clone()), _ => continue };
                let device = if name.is_empty() {
                    if loopback { host.default_output_device() } else { host.default_input_device() }
                } else {
                    let list = if loopback { host.output_devices() } else { host.input_devices() };
                    list.ok().and_then(|mut d| d.find(|x| x.name().map(|n| n == name).unwrap_or(false)))
                };
                let Some(device) = device else { errors.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(id, "Device not found".into()); continue };
                let cfg = if loopback { device.default_output_config() } else { device.default_input_config() };
                let Ok(cfg) = cfg else { errors.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(id, "Couldn't open this device".into()); continue };
                let chans = cfg.channels().max(1) as usize;
                let p = peaks.clone();
                let (tp, tg) = (taps.clone(), tapping.clone());
                let mut rs = Resampler::new(cfg.sample_rate().0);
                let mut frames: Vec<(f32, f32)> = Vec::new();
                // Peaks for the meters; while streaming, the sound itself too (48 kHz stereo).
                let mut record = move |data: &mut dyn Iterator<Item = f32>| {
                    frames.clear();
                    let mut cur = (0f32, 0f32);
                    for (i, v) in data.enumerate() {
                        match i % chans { 0 => { cur.0 = v; if chans == 1 { cur.1 = v; frames.push(cur); } } 1 => { cur.1 = v; } _ => {} }
                        if chans >= 2 && i % chans == chans - 1 { frames.push(cur); }
                    }
                    let (mut l, mut r) = (0f32, 0f32);
                    for f in &frames { l = l.max(f.0.abs()); r = r.max(f.1.abs()); }
                    {
                        let mut m = p.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                        let e = m.entry(id).or_insert((0.0, 0.0));
                        e.0 = e.0.max(l.min(1.0)); e.1 = e.1.max(r.min(1.0));
                    }
                    if tg.load(std::sync::atomic::Ordering::Relaxed) {
                        let mut t = tp.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                        let q = t.entry(id).or_default();
                        rs.run(&frames, q);
                        while q.len() > MIX_RATE as usize * 2 { q.pop_front(); }   // never more than 1 s queued
                    }
                };
                let err_store = errors.clone();
                let on_err = move |e: cpal::StreamError| { err_store.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(id, format!("Audio stopped: {e}")); };
                let config: cpal::StreamConfig = cfg.config();
                // Peak of the first two channels in each block (mono counts for both sides).
                let stream = match cfg.sample_format() {
                    cpal::SampleFormat::F32 => device.build_input_stream(&config, move |d: &[f32], _: &_| record(&mut d.iter().map(|v| *v)), on_err, None),
                    cpal::SampleFormat::I16 => device.build_input_stream(&config, move |d: &[i16], _: &_| record(&mut d.iter().map(|v| *v as f32 / 32768.0)), on_err, None),
                    cpal::SampleFormat::U16 => device.build_input_stream(&config, move |d: &[u16], _: &_| record(&mut d.iter().map(|v| (*v as f32 - 32768.0) / 32768.0)), on_err, None),
                    cpal::SampleFormat::I32 => device.build_input_stream(&config, move |d: &[i32], _: &_| record(&mut d.iter().map(|v| *v as f32 / 2147483648.0)), on_err, None),
                    _ => { errors.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(id, "Unsupported audio format".into()); continue }
                };
                match stream {
                    Ok(s) => { if s.play().is_ok() { streams.insert(id, (src, s)); } else { errors.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(id, "Couldn't start this device".into()); } }
                    Err(e) => { errors.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(id, format!("Couldn't open: {e}")); }
                }
            }
        }
    }
}
/// What a feeder thread (app or media sound) needs: where its sound, levels and problems go.
#[cfg(not(target_os = "android"))]
struct Feed {
    id: u32,
    stop: Arc<std::sync::atomic::AtomicBool>,
    peaks: Arc<Mutex<HashMap<u32, (f32, f32)>>>,
    errors: Arc<Mutex<HashMap<u32, String>>>,
    taps: Arc<Mutex<HashMap<u32, std::collections::VecDeque<f32>>>>,
    tapping: Arc<std::sync::atomic::AtomicBool>,
}

#[cfg(not(target_os = "android"))]
impl Feed {
    fn stopped(&self) -> bool { self.stop.load(std::sync::atomic::Ordering::Relaxed) }
    /// Sleeps up to `ms`, waking early if the channel is stopped.
    fn wait(&self, ms: u64) { let t = std::time::Instant::now(); while !self.stopped() && t.elapsed().as_millis() < ms as u128 { std::thread::sleep(std::time::Duration::from_millis(50)); } }
    fn problem(&self, m: Option<String>) {
        let mut e = self.errors.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        match m { Some(m) => { if e.get(&self.id) != Some(&m) { e.insert(self.id, m); } } None => { e.remove(&self.id); } }
    }
    /// 48 kHz stereo sound (interleaved): meter peaks, and the sound itself while streaming.
    fn push(&self, samples: &[f32]) {
        let (mut l, mut r) = (0f32, 0f32);
        for c in samples.chunks_exact(2) { l = l.max(c[0].abs()); r = r.max(c[1].abs()); }
        {
            let mut m = self.peaks.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let e = m.entry(self.id).or_insert((0.0, 0.0));
            e.0 = e.0.max(l.min(1.0)); e.1 = e.1.max(r.min(1.0));
        }
        if self.tapping.load(std::sync::atomic::Ordering::Relaxed) {
            let mut t = self.taps.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let q = t.entry(self.id).or_default();
            q.extend(samples.iter().copied());
            while q.len() > MIX_RATE as usize * 2 { q.pop_front(); }   // never more than 1 s queued
        }
    }
}

/// Application Audio Capture: one app's sound (and its child processes'), found by program file name.
/// Waits for the app to start, and picks it up again if it restarts.
#[cfg(target_os = "windows")]
fn app_feed(f: Feed, exe: String) {
    let _ = wasapi::initialize_mta();
    let mut sys = sysinfo::System::new();
    while !f.stopped() {
        if exe.is_empty() { f.problem(Some("Pick which app to hear".into())); f.wait(1000); continue; }
        let Some(pid) = root_pid(&mut sys, &exe) else { f.problem(Some(format!("Waiting for {exe} to start"))); f.wait(2000); continue };
        if let Err(e) = app_capture(&f, pid, &mut sys) { f.problem(Some(format!("Couldn't hear {exe}: {e}"))); f.wait(3000); }
    }
}
#[cfg(all(not(target_os = "windows"), not(target_os = "android")))]
fn app_feed(f: Feed, _exe: String) { f.problem(Some("Application audio is Windows-only".into())); }

/// The overlay browser's sound (include = true), or everything except it (include = false). Waits for the
/// browser to start; follows it if it restarts.
#[cfg(target_os = "windows")]
fn browser_feed(f: Feed, include: bool) {
    let _ = wasapi::initialize_mta();
    let mut sys = sysinfo::System::new();
    while !f.stopped() {
        let Some(pid) = crate::overlay::browser_pid() else {
            if include { f.problem(Some("Plays when a browser source with Control audio via OBS is running".into())); }
            f.wait(1000);
            continue;
        };
        f.problem(None);
        if let Err(e) = app_capture_mode(&f, pid, &mut sys, include) { f.problem(Some(format!("Couldn't capture: {e}"))); f.wait(2000); }
    }
}
#[cfg(all(not(target_os = "windows"), not(target_os = "android")))]
fn browser_feed(f: Feed, _include: bool) { f.problem(Some("Windows only".into())); }

/// The app's top process with that file name (capturing it includes its child processes).
#[cfg(target_os = "windows")]
fn root_pid(sys: &mut sysinfo::System, exe: &str) -> Option<u32> {
    sys.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
    let procs = sys.processes();
    let same = |p: &sysinfo::Process| p.name().to_string_lossy().eq_ignore_ascii_case(exe);
    procs.values().filter(|p| same(p))
        .find(|p| p.parent().and_then(|pp| procs.get(&pp)).map(|pp| !same(pp)).unwrap_or(true))
        .map(|p| p.pid().as_u32())
}

#[cfg(target_os = "windows")]
fn app_capture(f: &Feed, pid: u32, sys: &mut sysinfo::System) -> Result<(), String> { app_capture_mode(f, pid, sys, true) }

/// Process loopback: `include` = that process tree's sound; otherwise everything except it.
#[cfg(target_os = "windows")]
fn app_capture_mode(f: &Feed, pid: u32, sys: &mut sysinfo::System, include: bool) -> Result<(), String> {
    use wasapi::*;
    let e = |x: WasapiError| x.to_string();
    let fmt = WaveFormat::new(32, 32, SampleType::Float, MIX_RATE as usize, 2, None);
    let mut client = AudioClient::new_application_loopback_client(pid, include).map_err(e)?;
    client.initialize_client(&fmt, Direction::Capture, StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: 0 }, None).map_err(e)?;
    let event = client.set_get_eventhandle().map_err(e)?;
    let capture = client.get_audiocaptureclient().map_err(e)?;
    client.start_stream().map_err(e)?;
    f.problem(None);
    let mut q: std::collections::VecDeque<u8> = std::collections::VecDeque::new();
    let mut samples: Vec<f32> = Vec::new();
    let mut checked = std::time::Instant::now();
    let result = loop {
        if f.stopped() { break Ok(()); }
        let _ = event.wait_for_event(100);   // timing out is normal while the app is quiet
        let mut failed = None;
        loop {
            match capture.get_next_packet_size() {
                Ok(Some(n)) if n > 0 => { if let Err(x) = capture.read_from_device_to_deque(&mut q) { failed = Some(x.to_string()); break; } }
                Ok(_) => break,
                Err(x) => { failed = Some(x.to_string()); break; }
            }
        }
        if let Some(x) = failed { break Err(x); }
        let whole = q.len() / 8 * 8;
        if whole > 0 {
            samples.clear();
            let bytes: Vec<u8> = q.drain(..whole).collect();
            samples.extend(bytes.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])));
            f.push(&samples);
        }
        // The app closed: go back to waiting for it.
        if checked.elapsed().as_secs() >= 2 {
            checked = std::time::Instant::now();
            let p = sysinfo::Pid::from_u32(pid);
            sys.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[p]), true);
            if sys.process(p).is_none() { break Ok(()); }
        }
    };
    let _ = client.stop_stream();
    result
}

/// A Media source's sound: the streaming engine decodes the file in real time (looping if the source loops).
#[cfg(not(target_os = "android"))]
fn media_feed(f: Feed, path: String, looping: bool) {
    use std::io::Read;
    while !f.stopped() {
        let Some(ff) = crate::engine::ffmpeg() else {
            f.problem(Some("Plays once the streaming engine is on this PC (it downloads the first time you go live)".into()));
            f.wait(5000);
            continue;
        };
        let mut c = crate::engine::cmd(&ff);
        c.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-re"]);
        if looping { c.args(["-stream_loop", "-1"]); }
        // Each decoded packet goes out as it's ready (not 85 ms at a time), so the mixer gets the sound evenly.
        c.args(["-i", path.as_str(), "-vn", "-ac", "2", "-ar", "48000", "-flush_packets", "1", "-f", "f32le", "pipe:1"])
            .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null());
        let Ok(mut child) = c.spawn() else { f.problem(Some("Couldn't play this file".into())); f.wait(5000); continue };
        crate::engine::adopt(&child);
        let Some(mut out) = child.stdout.take() else { let _ = child.kill(); let _ = child.wait(); f.wait(5000); continue };
        f.problem(None);
        let mut buf = vec![0u8; 480 * 8 * 2];
        let mut have = 0usize;
        let mut any = false;
        let mut samples: Vec<f32> = Vec::new();
        while !f.stopped() {
            match out.read(&mut buf[have..]) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    have += n; any = true;
                    let whole = have / 8 * 8;
                    samples.clear();
                    samples.extend(buf[..whole].chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])));
                    f.push(&samples);
                    buf.copy_within(whole..have, 0);
                    have -= whole;
                }
            }
        }
        let _ = child.kill();
        let _ = child.wait();
        if f.stopped() { break; }
        if !any { f.problem(Some("This file has no sound (or couldn't be opened)".into())); }
        // Played to the end (no loop), or nothing to play: quiet until the channel changes.
        if !looping || !any { while !f.stopped() { f.wait(1000); } }
    }
}

#[cfg(target_os = "android")]
fn run(rx: mpsc::Receiver<Cmd>, _peaks: Arc<Mutex<HashMap<u32, (f32, f32)>>>, _errors: Arc<Mutex<HashMap<u32, String>>>,
       _taps: Arc<Mutex<HashMap<u32, std::collections::VecDeque<f32>>>>, _tapping: Arc<std::sync::atomic::AtomicBool>) { for _ in rx {} }

#[cfg(not(target_os = "android"))]
pub(crate) fn peak(samples: impl Iterator<Item = f32>, chans: usize) -> (f32, f32) {
    let (mut l, mut r) = (0f32, 0f32);
    for (i, v) in samples.enumerate() {
        let a = v.abs();
        match i % chans { 0 => { l = l.max(a); if chans == 1 { r = r.max(a) } } 1 => r = r.max(a), _ => {} }
    }
    (l.min(1.0), r.min(1.0))
}
