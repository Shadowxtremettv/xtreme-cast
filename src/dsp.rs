//! Audio filters on a mixer channel, applied to the sound that goes into the stream and recording
//! (audio.rs mix_to): Noise Suppression (RNNoise), Noise Gate, Compressor, Limiter, Gain, 3-Band EQ and
//! Expander. Each filter has one "Amount" (0–100) that sets its strength. Blocks are 10 ms of 48 kHz stereo.

const RATE: f32 = 48_000.0;

/// One channel's filters, rebuilt when its settings change (state like envelopes carries between blocks).
pub struct ChannelDsp { key: Vec<(String, bool, i64)>, stages: Vec<Stage> }

enum Stage {
    Gain(f32),
    Gate { thr: f32, env: f32, gain: f32, hold: u32 },
    Comp { thr_db: f32, ratio: f32, env: f32 },
    Expand { thr_db: f32, ratio: f32, env: f32 },
    Limit { ceil: f32, gain: f32 },
    Eq { hp: [Biquad; 2], low: [Biquad; 2], mid: [Biquad; 2], high: [Biquad; 2] },
    Denoise { st: [Box<nnnoiseless::DenoiseState<'static>>; 2], mix: f32, inb: [Vec<f32>; 2], outb: [Vec<f32>; 2] },
}

fn db_to_lin(db: f32) -> f32 { 10f32.powf(db / 20.0) }
fn lin_to_db(x: f32) -> f32 { 20.0 * x.max(1e-9).log10() }
/// One-pole smoothing coefficient for a time constant in milliseconds (per sample).
fn coef(ms: f32) -> f32 { (-1.0 / (ms * 0.001 * RATE)).exp() }

impl ChannelDsp {
    pub fn new() -> Self { ChannelDsp { key: vec![], stages: vec![] } }
    /// (name, enabled, amount 0–100) per filter, in order. Unchanged settings keep the running state.
    pub fn set(&mut self, filters: &[(String, bool, f64)]) {
        let key: Vec<(String, bool, i64)> = filters.iter().map(|(n, e, a)| (n.clone(), *e, (*a * 10.0) as i64)).collect();
        if key == self.key { return; }
        self.key = key;
        self.stages = filters.iter().filter(|f| f.1).filter_map(|(name, _, amount)| stage(name, (*amount as f32).clamp(0.0, 100.0))).collect();
    }
    pub fn is_empty(&self) -> bool { self.stages.is_empty() }
    /// Filters 10 ms of interleaved stereo (any length that's a whole number of frames works).
    pub fn process(&mut self, block: &mut [f32]) {
        for s in self.stages.iter_mut() { s.run(block); }
    }
}

fn stage(name: &str, a: f32) -> Option<Stage> {
    Some(match name {
        // 50 = 0 dB; 0 = -30 dB; 100 = +30 dB.
        "Gain" => Stage::Gain(db_to_lin((a - 50.0) * 0.6)),
        // Opens above the threshold: 0 → -70 dB (barely gates), 50 → -45 dB, 100 → -20 dB.
        "Noise Gate" => Stage::Gate { thr: db_to_lin(-70.0 + a * 0.5), env: 0.0, gain: 1.0, hold: 0 },
        // Threshold 0 → -10 dB … 100 → -40 dB, 4:1.
        "Compressor" => Stage::Comp { thr_db: -10.0 - a * 0.3, ratio: 4.0, env: 0.0 },
        // Below the threshold, quieter still: 0 → -70 dB … 100 → -30 dB, 2:1.
        "Expander" => Stage::Expand { thr_db: -70.0 + a * 0.4, ratio: 2.0, env: 1.0 },
        // Ceiling 0 → 0 dB … 100 → -12 dB.
        "Limiter" => Stage::Limit { ceil: db_to_lin(-a * 0.12), gain: 1.0 },
        // Voice EQ: rumble cut at 80 Hz always; Amount tilts from warm (0) through flat (50) to bright (100):
        // low shelf 200 Hz, presence 3 kHz and air 10 kHz move together.
        "3-Band EQ" => {
            let t = (a - 50.0) / 50.0;   // -1..1
            let hp = Biquad::highpass(80.0, 0.707);
            let low = Biquad::low_shelf(200.0, -t * 4.0);
            let mid = Biquad::peaking(3000.0, 1.0, t * 5.0);
            let high = Biquad::high_shelf(10_000.0, t * 4.0);
            Stage::Eq { hp: [hp, hp], low: [low, low], mid: [mid, mid], high: [high, high] }
        }
        // RNNoise; Amount = how much of the cleaned sound is used (100 = fully cleaned).
        "Noise Suppression" => Stage::Denoise { st: [nnnoiseless::DenoiseState::new(), nnnoiseless::DenoiseState::new()], mix: a / 100.0, inb: [vec![], vec![]], outb: [vec![], vec![]] },
        _ => return None,
    })
}

impl Stage {
    fn run(&mut self, b: &mut [f32]) {
        match self {
            Stage::Gain(g) => { for x in b.iter_mut() { *x *= *g; } }
            Stage::Gate { thr, env, gain, hold } => {
                let (att, rel) = (coef(1.0), coef(100.0));
                let (open, close) = (coef(5.0), coef(150.0));
                for f in b.chunks_exact_mut(2) {
                    let lvl = f[0].abs().max(f[1].abs());
                    *env = if lvl > *env { att * *env + (1.0 - att) * lvl } else { rel * *env + (1.0 - rel) * lvl };
                    if *env > *thr { *hold = (0.1 * RATE) as u32; }   // stays open 100 ms after the sound drops
                    let target = if *hold > 0 { *hold -= 1; 1.0 } else { 0.0 };
                    let c = if target > *gain { open } else { close };
                    *gain = c * *gain + (1.0 - c) * target;
                    f[0] *= *gain; f[1] *= *gain;
                }
            }
            Stage::Comp { thr_db, ratio, env } => {
                let (att, rel) = (coef(5.0), coef(80.0));
                for f in b.chunks_exact_mut(2) {
                    let lvl = f[0].abs().max(f[1].abs());
                    *env = if lvl > *env { att * *env + (1.0 - att) * lvl } else { rel * *env + (1.0 - rel) * lvl };
                    let over = lin_to_db(*env) - *thr_db;
                    if over > 0.0 { let g = db_to_lin(-over * (1.0 - 1.0 / *ratio)); f[0] *= g; f[1] *= g; }
                }
            }
            Stage::Expand { thr_db, ratio, env } => {
                let (att, rel) = (coef(2.0), coef(100.0));
                for f in b.chunks_exact_mut(2) {
                    let lvl = f[0].abs().max(f[1].abs());
                    *env = if lvl > *env { att * *env + (1.0 - att) * lvl } else { rel * *env + (1.0 - rel) * lvl };
                    let under = *thr_db - lin_to_db(*env);
                    if under > 0.0 { let g = db_to_lin(-(under * (*ratio - 1.0)).min(40.0)); f[0] *= g; f[1] *= g; }
                }
            }
            Stage::Limit { ceil, gain } => {
                let rel = coef(60.0);
                for f in b.chunks_exact_mut(2) {
                    let lvl = f[0].abs().max(f[1].abs());
                    let need = if lvl > *ceil { *ceil / lvl } else { 1.0 };
                    *gain = if need < *gain { need } else { rel * *gain + (1.0 - rel) * need };
                    f[0] *= *gain; f[1] *= *gain;
                }
            }
            Stage::Eq { hp, low, mid, high } => {
                for f in b.chunks_exact_mut(2) {
                    for c in 0..2 { f[c] = high[c].run(mid[c].run(low[c].run(hp[c].run(f[c])))); }
                }
            }
            Stage::Denoise { st, mix, inb, outb } => {
                const N: usize = nnnoiseless::DenoiseState::FRAME_SIZE;   // 480 = 10 ms
                let frames = b.len() / 2;
                for c in 0..2 {
                    // RNNoise works on 480-sample frames at 16-bit scale.
                    inb[c].extend(b.chunks_exact(2).map(|f| f[c] * 32768.0));
                    while inb[c].len() >= N {
                        let mut out = [0f32; N];
                        st[c].process_frame(&mut out, &inb[c][..N]);
                        let dry: Vec<f32> = inb[c].drain(..N).collect();
                        outb[c].extend(out.iter().zip(dry).map(|(w, d)| (w * *mix + d * (1.0 - *mix)) / 32768.0));
                    }
                    // Our blocks are 480 frames too, so this is normally exact (no delay).
                    let avail = outb[c].len().min(frames);
                    let pad = frames - avail;
                    for i in 0..pad { b[i * 2 + c] = 0.0; }
                    for (k, v) in outb[c].drain(..avail).enumerate() { b[(pad + k) * 2 + c] = v; }
                }
            }
        }
    }
}

/// A standard (RBJ cookbook) biquad filter, 48 kHz.
#[derive(Clone, Copy)]
struct Biquad { b0: f32, b1: f32, b2: f32, a1: f32, a2: f32, z1: f32, z2: f32 }

impl Biquad {
    fn make(b0: f32, b1: f32, b2: f32, a0: f32, a1: f32, a2: f32) -> Self { Biquad { b0: b0 / a0, b1: b1 / a0, b2: b2 / a0, a1: a1 / a0, a2: a2 / a0, z1: 0.0, z2: 0.0 } }
    fn highpass(f: f32, q: f32) -> Self {
        let w = 2.0 * std::f32::consts::PI * f / RATE; let (s, c) = w.sin_cos(); let al = s / (2.0 * q);
        Self::make((1.0 + c) / 2.0, -(1.0 + c), (1.0 + c) / 2.0, 1.0 + al, -2.0 * c, 1.0 - al)
    }
    fn peaking(f: f32, q: f32, db: f32) -> Self {
        let a = 10f32.powf(db / 40.0); let w = 2.0 * std::f32::consts::PI * f / RATE; let (s, c) = w.sin_cos(); let al = s / (2.0 * q);
        Self::make(1.0 + al * a, -2.0 * c, 1.0 - al * a, 1.0 + al / a, -2.0 * c, 1.0 - al / a)
    }
    fn low_shelf(f: f32, db: f32) -> Self {
        let a = 10f32.powf(db / 40.0); let w = 2.0 * std::f32::consts::PI * f / RATE; let (s, c) = w.sin_cos(); let al = s / 2.0 * 2f32.sqrt(); let sa = 2.0 * a.sqrt() * al;
        Self::make(a * ((a + 1.0) - (a - 1.0) * c + sa), 2.0 * a * ((a - 1.0) - (a + 1.0) * c), a * ((a + 1.0) - (a - 1.0) * c - sa),
            (a + 1.0) + (a - 1.0) * c + sa, -2.0 * ((a - 1.0) + (a + 1.0) * c), (a + 1.0) + (a - 1.0) * c - sa)
    }
    fn high_shelf(f: f32, db: f32) -> Self {
        let a = 10f32.powf(db / 40.0); let w = 2.0 * std::f32::consts::PI * f / RATE; let (s, c) = w.sin_cos(); let al = s / 2.0 * 2f32.sqrt(); let sa = 2.0 * a.sqrt() * al;
        Self::make(a * ((a + 1.0) + (a - 1.0) * c + sa), -2.0 * a * ((a - 1.0) + (a + 1.0) * c), a * ((a + 1.0) + (a - 1.0) * c - sa),
            (a + 1.0) - (a - 1.0) * c + sa, 2.0 * ((a - 1.0) - (a + 1.0) * c), (a + 1.0) - (a - 1.0) * c - sa)
    }
    fn run(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}
