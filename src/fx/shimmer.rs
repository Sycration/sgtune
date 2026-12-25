//! Shimmer Reverb: an eight-line feedback delay network with a pitch shifter inside the loop.
//!
//! The input passes a predelay, a bloom stage (a slow attack of the input level) and four
//! diffusing allpass filters. The tank has eight modulated delay lines with a Householder
//! feedback matrix, a low-pass for damping and a high-pass for the low cut in each line. A
//! mono tap of the lines is shifted up or down by a granular shifter with correlation-matched
//! grains, and injected into all lines again, so that each pass through the loop moves the
//! tail further along the interval.
//!
//! Stability: the tap and the injection are unit vectors, and the shifter moves energy to other
//! frequencies, so the loop through it is a ladder. Energy that is sent up or down an interval
//! does not return to its frequency, except for the small part `LEAK` that remains at the
//! source frequency because of the finite grains. The loop gain at any frequency is therefore
//! that of the tank times `1 + LEAK * s`, and the lines are scaled by the inverse of the second
//! factor. A soft clipper limits the injected signal to `s` as a safety net. The decay is at
//! most 60 s and every line gain is below 1.

use super::{Control, Ctx, Effect, FxInfo};
use crate::dsp::{OnePole, Ring, sin1, tanh};
use crate::params::{Curve::*, Defs, Unit, choice, p, pct};

const LINES: usize = 8;
/// Line lengths in seconds at full size.
const LENS: [f32; LINES] = [0.0331, 0.0397, 0.0443, 0.0509, 0.0571, 0.0641, 0.0709, 0.0787];
const DIFF: [f32; 4] = [0.0051, 0.0067, 0.0113, 0.0089];
/// Signs of the tap and injection vector, which has the length 1 with the factor `1 / sqrt(8)`.
const SIGN: [f32; LINES] = [1.0, -1.0, 1.0, -1.0, 1.0, 1.0, -1.0, -1.0];
/// Octave up, fifth up, octave down and two octaves up.
const RATIOS: [f32; 4] = [2.0, 1.498_307, 0.5, 4.0];
/// Share of the shifted signal that returns at the unshifted frequency, which is the only part
/// of the shifter path that adds to the loop gain. See `leakage_is_small`.
const LEAK: f32 = 0.005;
/// Grain length of the shifter in seconds.
const GRAIN: f32 = 0.05;

const PARAMS: Defs = &[
    p("Space", "Decay", 0.3, 60.0, 4.0, Exp, Unit::Sec),
    p("Space", "Size", 0.3, 1.0, 1.0, Lin, Unit::Pct),
    p("Space", "Predelay", 0.0, 0.2, 0.02, Lin, Unit::Sec),
    pct("Space", "Bloom", 0.0),
    p("Tone", "Damping", 800.0, 16000.0, 7000.0, Exp, Unit::Hz),
    p("Tone", "Low Cut", 20.0, 600.0, 60.0, Exp, Unit::Hz),
    pct("Tone", "Motion", 0.4),
    pct("Tone", "Width", 1.0),
    choice("Shimmer", "Interval", &["Octave Up", "Fifth Up", "Octave Down", "Two Octaves"], 0),
    pct("Shimmer", "Amount", 0.35),
    pct("Shimmer", "Mix", 0.35),
];

pub static INFO: FxInfo = FxInfo {
    name: "Shimmer Reverb",
    about: "pitch-climbing reverb tails",
    params: PARAMS,
    presets: &[
        ("Angel Choir", &[]),
        ("Fifth Bloom", &[
            ("shimmer.interval", 1.0), ("shimmer.amount", 0.45), ("space.decay", 7.0), ("space.bloom", 0.6),
            ("space.predelay", 0.04), ("shimmer.mix", 0.4),
        ]),
        ("Sub Cathedral", &[
            ("shimmer.interval", 2.0), ("shimmer.amount", 0.5), ("space.decay", 9.0), ("tone.damping", 4500.0),
            ("shimmer.mix", 0.4),
        ]),
        ("Endless Ascent", &[
            ("shimmer.amount", 0.8), ("space.decay", 18.0), ("tone.low_cut", 150.0), ("space.bloom", 0.35),
            ("tone.damping", 9000.0), ("shimmer.mix", 0.5),
        ]),
        ("Soft Halo", &[
            ("space.decay", 2.0), ("space.size", 0.6), ("shimmer.amount", 0.2), ("tone.motion", 0.2),
            ("shimmer.mix", 0.25),
        ]),
    ],
    graphs: crate::graphs::shimmer::GRAPHS,
    make: |sr| {
        Box::new(Shimmer {
            sr,
            ctl: Control::new(PARAMS),
            pre: Ring::new((sr * 0.21) as usize),
            diff: DIFF.map(|s| Ring::new((s * sr) as usize + 2)),
            lines: LENS.map(|s| Ring::new((s * sr) as usize + 64)),
            damp: Default::default(),
            low: Default::default(),
            phase: 0.0,
            fast: 1e-9,
            slow: 1e-9,
            shifter: Shifter::new(sr),
            inject: 0.0,
        })
    },
};

/// Frames per control tick of the shifter.
const TICK: usize = 16;
/// Samples of the search target, taken every second frame, and the coarse candidates.
const POINTS: usize = 64;
const COARSE: usize = 192;
const PER_TICK: usize = 24;
/// A search starts when a grain restarts within this many frames.
const LEAD: f32 = 208.0;

/// Linear interpolation, for the search.
#[inline]
fn lin(ring: &Ring, d: f32) -> f32 {
    let d = d.clamp(1.0, ring.max_delay() - 2.0);
    let i = d as usize;
    let f = d - i as f32;
    let a = ring.tap(i);
    a + (ring.tap(i + 1) - a) * f
}

/// A search for the restart offset of one grain, by normalised cross-correlation with what the
/// other grain plays. It is spread over ten ticks, so that the load per block is bounded.
struct Search {
    grain: usize,
    ticks: usize,
    /// Delay of the first candidate sample at offset 0, measured from the start of the search.
    base: f32,
    ratio: f32,
    step: f32,
    target: [f32; POINTS],
    energy: f32,
    best: f32,
    best_score: f32,
    best_rho: f32,
}

impl Search {
    fn consider(&mut self, ring: &Ring, offset: f32) {
        let age = (self.ticks * TICK) as f32;
        let (mut c, mut e) = (0.0, 0.0);
        for (j, t) in self.target.iter().enumerate() {
            let x = lin(ring, self.base + offset + age - self.ratio * 2.0 * j as f32);
            c += t * x;
            e += x * x;
        }
        let rho = c / (self.energy * e + 1e-12).sqrt();
        let score = rho - 0.04 * offset.abs() / (COARSE as f32 * 0.5 * self.step);
        if score > self.best_score {
            (self.best_score, self.best, self.best_rho) = (score, offset, rho);
        }
    }

    /// Runs one tick. The offset and its correlation are returned when the search is complete.
    fn advance(&mut self, ring: &Ring) -> Option<(f32, f32)> {
        let t = self.ticks;
        if t < COARSE / PER_TICK {
            for i in t * PER_TICK..(t + 1) * PER_TICK {
                self.consider(ring, (i as f32 - COARSE as f32 * 0.5) * self.step);
            }
        } else if t == COARSE / PER_TICK {
            let centre = self.best;
            for q in 1..self.step as usize {
                self.consider(ring, centre + q as f32);
                self.consider(ring, centre - q as f32);
            }
        } else if self.energy < 1e-9 {
            return Some((0.0, 0.0));
        } else {
            return Some((self.best, self.best_rho.clamp(0.0, 1.0)));
        }
        self.ticks += 1;
        None
    }
}

/// A mono granular shifter: two grains half a cycle apart read one delay line at the speed of
/// the pitch ratio. Restart offsets are chosen by correlation, as in the Granular Pitch Shifter
/// effect. The fade follows the correlation: a sum of weights of 1 for matching grains and an
/// equal-power fade for unrelated ones.
struct Shifter {
    sr: f32,
    ring: Ring,
    since: usize,
    phase: f32,
    now: [f32; 2],
    next: [f32; 2],
    /// Correlation of each grain with its predecessor at its restart.
    rho: [f32; 2],
    next_rho: [f32; 2],
    searched: [bool; 2],
    search: Option<Search>,
    step: f32,
    ratio: f32,
    inc: f32,
    sweep: f32,
    centre: f32,
}

impl Shifter {
    fn new(sr: f32) -> Self {
        Self {
            sr,
            ring: Ring::new((sr * 0.4) as usize),
            since: 0,
            phase: 0.0,
            now: [0.0; 2],
            next: [0.0; 2],
            rho: [0.0; 2],
            next_rho: [0.0; 2],
            searched: [false; 2],
            search: None,
            step: (sr / 8000.0).round().max(1.0),
            ratio: 2.0,
            inc: 1.0 / (GRAIN * sr),
            sweep: GRAIN * sr,
            centre: GRAIN * sr,
        }
    }

    fn clear(&mut self) {
        self.ring.clear();
        self.now = [0.0; 2];
        self.next = [0.0; 2];
        self.rho = [0.0; 2];
        self.next_rho = [0.0; 2];
        self.searched = [false; 2];
        self.search = None;
    }

    fn tick(&mut self, ratio: f32) {
        self.ratio += (ratio - self.ratio) * 0.05;
        let dev = (self.ratio - 1.0).abs();
        let length = (GRAIN * self.sr).min(0.1 * self.sr / dev.max(1e-3)).max((0.02 * self.sr).max(520.0));
        self.inc = 1.0 / length;
        self.sweep = (self.ratio - 1.0) * length;
        let reach = COARSE as f32 * 0.5 * self.step;
        self.centre = reach + dev * length * 0.5 + LEAD + 128.0 * self.ratio.max(1.0) + 16.0;
        if let Some(s) = &mut self.search {
            if let Some((at, rho)) = s.advance(&self.ring) {
                (self.next[s.grain], self.next_rho[s.grain]) = (at, rho);
                self.search = None;
            }
            return;
        }
        let left = |g: usize| (1.0 - (self.phase + 0.5 * g as f32).fract()) / self.inc;
        let g = if left(0) <= left(1) { 0 } else { 1 };
        let rem = left(g);
        if rem > LEAD + TICK as f32 || self.searched[g] {
            return;
        }
        self.searched[g] = true;
        let mut s = Search {
            grain: g,
            ticks: 0,
            base: self.centre + self.sweep * 0.5 - rem,
            ratio: self.ratio,
            step: self.step,
            target: [0.0; POINTS],
            energy: 0.0,
            best: 0.0,
            best_score: f32::MIN,
            best_rho: 0.0,
        };
        // What the other grain plays after the restart.
        let from = self.centre + self.now[1 - g] - rem;
        for (j, t) in s.target.iter_mut().enumerate() {
            *t = lin(&self.ring, from - self.ratio * 2.0 * j as f32);
        }
        s.energy = s.target.iter().map(|t| t * t).sum();
        s.advance(&self.ring);
        self.search = Some(s);
    }

    fn restart(&mut self, g: usize) {
        (self.now[g], self.rho[g]) = (self.next[g], self.next_rho[g]);
        self.searched[g] = false;
        if self.search.as_ref().is_some_and(|s| s.grain == g) {
            self.search = None;
        }
    }

    /// Writes `x` and returns the next output frame, shifted by `ratio`.
    #[inline]
    fn run(&mut self, x: f32, ratio: f32) -> f32 {
        if self.since == 0 {
            self.tick(ratio);
        }
        self.since = (self.since + 1) % TICK;
        self.ring.push(x + 1e-18);
        let ph = self.phase;
        let pb = if ph >= 0.5 { ph - 0.5 } else { ph + 0.5 };
        let u = 0.5 - 0.5 * sin1(ph + 0.25);
        // Weights that add up to 1 at full correlation and have equal power at none.
        let p = if ph < 0.5 { self.rho[0] } else { self.rho[1] };
        let fade = |u: f32| u + (sin1(u * 0.25) - u) * (1.0 - p);
        let da = self.centre + self.now[0] + self.sweep * (0.5 - ph);
        let db = self.centre + self.now[1] + self.sweep * (0.5 - pb);
        let y = self.ring.read(da.max(2.0)) * fade(u) + self.ring.read(db.max(2.0)) * fade(1.0 - u);
        let np = ph + self.inc;
        if np >= 1.0 {
            self.phase = np - 1.0;
            self.restart(0);
        } else {
            if ph < 0.5 && np >= 0.5 {
                self.restart(1);
            }
            self.phase = np;
        }
        y
    }
}

struct Shimmer {
    sr: f32,
    ctl: Control,
    pre: Ring,
    diff: [Ring; 4],
    lines: [Ring; LINES],
    damp: [OnePole; LINES],
    low: [OnePole; LINES],
    phase: f32,
    /// Level followers with a fast and a slow attack, which form the bloom.
    fast: f32,
    slow: f32,
    shifter: Shifter,
    /// The shifted signal that is added to the lines in the next frame.
    inject: f32,
}

impl Effect for Shimmer {
    fn set_params(&mut self, v: &[f32], jump: bool) {
        self.ctl.par.set(v, jump);
    }

    fn process(&mut self, l: &mut [f32], r: &mut [f32], _: &Ctx) {
        let sr = self.sr;
        let dlen = DIFF.map(|s| (s * sr) as usize);
        let mut at = 0;
        while at < l.len() {
            let n = self.ctl.advance(l.len() - at);
            let v = &self.ctl.par.now;
            let (decay, scale, pre, bloom) = (v[0], v[1], (v[2] * sr) as usize, v[3]);
            let (damp, low, motion, width) = (OnePole::coef(v[4], sr), OnePole::coef(v[5], sr), v[6], v[7]);
            let ratio = RATIOS[(v[8] as usize).min(3)];
            let (send, mix) = (v[9] * 0.8, v[10]);
            let comp = 1.0 / (1.0 + LEAK * send);
            let gain = LENS.map(|s| 10f32.powf(-3.0 * s * scale / decay) * comp);
            let size = LENS.map(|s| s * scale * sr);
            let rise = 1.0 - (-1.0 / ((0.002 + bloom * 0.5) * sr)).exp();
            let quick = 1.0 - (-1.0 / (0.001 * sr)).exp();
            let fall = 1.0 - (-1.0 / (0.15 * sr)).exp();
            for (l, r) in l[at..at + n].iter_mut().zip(&mut r[at..at + n]) {
                self.pre.push((*l + *r) * 0.5 + 1e-18);
                let mut x = self.pre.tap(pre);
                // The slow follower never exceeds the fast one, so the factor is at most 1.
                let a = x.abs() + 1e-9;
                self.fast += (a - self.fast) * if a > self.fast { quick } else { fall };
                self.slow += (a - self.slow) * if a > self.slow { rise } else { fall };
                x *= self.slow / self.fast;
                for (d, n) in self.diff.iter_mut().zip(dlen) {
                    let z = d.tap(n - 1);
                    let v = x - 0.62 * z;
                    d.push(v);
                    x = z + 0.62 * v;
                }
                self.phase = (self.phase + 0.9 / sr).fract();
                let mut o = [0.0; LINES];
                let mut tap = 0.0;
                for i in 0..LINES {
                    let m = sin1(self.phase + i as f32 * 0.125) * motion * 6.0 + 8.0;
                    let v = self.lines[i].read(size[i] - m);
                    let v = self.damp[i].lp(v, damp);
                    o[i] = self.low[i].hp(v, low) * gain[i];
                    tap += o[i] * SIGN[i];
                }
                let sum = o.iter().sum::<f32>() * (2.0 / LINES as f32);
                for i in 0..LINES {
                    // Householder feedback matrix with a rotated line order.
                    let back = self.inject * SIGN[i] * 0.353_553_4;
                    self.lines[i].push(x * 0.5 + o[(i + 1) % LINES] - sum + back + 1e-18);
                }
                self.inject = tanh(self.shifter.run(tap * 0.353_553_4, ratio)) * send;
                let (wl, wr) = ((o[0] - o[2] + o[4] - o[6]) * 0.7, (o[1] - o[3] + o[5] - o[7]) * 0.7);
                let mid = (wl + wr) * 0.5;
                *l += (mid + (wl - mid) * width - *l) * mix;
                *r += (mid + (wr - mid) * width - *r) * mix;
            }
            at += n;
        }
    }

    fn reset(&mut self) {
        self.pre.clear();
        self.diff.iter_mut().for_each(Ring::clear);
        self.lines.iter_mut().for_each(Ring::clear);
        self.damp = Default::default();
        self.low = Default::default();
        self.shifter.clear();
        self.inject = 0.0;
        self.fast = 1e-9;
        self.slow = 1e-9;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fx::{FxKind, Slot};

    const SR: f32 = 48000.0;

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|a| a * a).sum::<f32>() / x.len() as f32).sqrt()
    }

    /// A burst of noise and then silence, at the extremes of decay and amount.
    #[test]
    fn maximum_decay_and_amount_do_not_grow() {
        for interval in [0, 2] {
            let s = Slot::new(1, FxKind::Shimmer, 0)
                .with("space.decay", 60.0)
                .with("shimmer.amount", 1.0)
                .with("shimmer.interval", interval as f32)
                .with("tone.damping", 16000.0)
                .with("shimmer.mix", 1.0);
            let mut e = s.build(SR);
            let mut rng = crate::dsp::Rng::new(5);
            let (mut l, mut r): (Vec<f32>, Vec<f32>) = (0..24000).map(|_| (rng.bi() * 0.5, rng.bi() * 0.5)).unzip();
            e.process(&mut l, &mut r, &Ctx { bpm: 120.0 });
            let mut level = vec![];
            for _ in 0..40 {
                let (mut l, mut r) = (vec![0.0; 48000], vec![0.0; 48000]);
                for (l, r) in l.chunks_mut(64).zip(r.chunks_mut(64)) {
                    e.process(l, r, &Ctx { bpm: 120.0 });
                }
                assert!(l.iter().all(|x| x.is_finite() && x.abs() < 2.0));
                level.push(rms(&l));
            }
            assert!(level[39] <= level[5] + 1e-4 && level[15] <= level[5] + 1e-4);
        }
    }

    /// The part of a shifted sine that remains at the source frequency.
    #[test]
    fn leakage_is_small() {
        for ratio in RATIOS {
            let mut sh = Shifter::new(SR);
            let y: Vec<f32> = (0..96000)
                .map(|i| sh.run((std::f32::consts::TAU * 220.0 * i as f32 / SR).sin(), ratio))
                .collect();
            let sp = crate::dsp::spectrum(&y[y.len() - 32768..]);
            let band = |hz: f32| sp[(hz * 0.97 * 32768.0 / SR) as usize..(hz * 1.03 * 32768.0 / SR) as usize + 1]
                .iter()
                .map(|a| a * a)
                .sum::<f32>();
            let leak = (band(220.0) / band(220.0 * ratio)).sqrt();
            assert!(leak <= LEAK);
        }
    }

    #[test]
    fn shimmer_adds_energy_above_the_input() {
        // A low tone is fed to the reverb; the octave-up path puts energy at twice the frequency.
        let run = |amount: f32| {
            let s = Slot::new(1, FxKind::Shimmer, 0).with("shimmer.amount", amount).with("shimmer.mix", 1.0);
            let mut e = s.build(SR);
            let mut l: Vec<f32> = (0..96000).map(|i| (std::f32::consts::TAU * 220.0 * i as f32 / SR).sin() * 0.3).collect();
            let mut r = l.clone();
            for (l, r) in l.chunks_mut(64).zip(r.chunks_mut(64)) {
                e.process(l, r, &Ctx { bpm: 120.0 });
            }
            let sp = crate::dsp::spectrum(&l[l.len() - 32768..]);
            let bin = |hz: f32| (hz * 32768.0 / SR) as usize;
            let band = |c: f32| sp[bin(c * 0.95)..bin(c * 1.05)].iter().map(|a| a * a).sum::<f32>();
            band(440.0) / band(220.0)
        };
        let (off, on) = (run(0.0), run(1.0));
        assert!(on > off * 3.0);
    }
}
