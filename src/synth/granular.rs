//! Granular Cloud Synth: a granular synthesizer on built-in, synthesized source material.
//!
//! No sample files exist, so six evolving mono sources (choir vowels, bowed metal, glass
//! harmonics, breathy flute, a plucked swarm and a dark drone) are computed once, at the first
//! `make`, into a shared [`Bank`] held in a `OnceLock`. The sources are made at 24 kHz with a
//! root period of exactly 120 samples, and their length is a whole number of periods, so every
//! loop is seamless and a position that is a multiple of the period always has the same phase.
//! Each source is stored in seven versions, each at half the rate of the one before (a mip chain
//! made with a 31-tap half-band filter), so that a grain that is transposed up is read from a
//! version without content above its Nyquist frequency. Reads are cubic-interpolated.
//!
//! Every voice emits overlapping windowed grains from a fixed pool of 64. A grain has a source
//! position (the Position parameter plus a scan that advances at the Scan speed; 0 is a freeze),
//! a playback ratio, a stereo position and a window shape. The grain interval is a whole number
//! of periods of the played note and the start positions are snapped to whole source periods, so
//! all grains are phase-aligned and the pitch is exact as long as the spray amounts are 0. Start
//! times have a sub-sample offset, which keeps the alignment at high pitches. The grain gain is
//! the reciprocal of the expected overlap (coherent sum) or of its square root (incoherent sum),
//! blended by the amount of randomness, so the level stays the same when size and density change.
//!
//! The random numbers are drawn once per grain from a per-voice generator, so the result does
//! not depend on the block length. A lowpass filter and an amplitude envelope follow the grains.

use super::{Info, Poly, Synth, Voice};
use crate::dsp::{Env, EnvRates, Rng, Svf, SvfK, pitch_hz, sin1};
use crate::live::Report;
use crate::params::{Curve::*, Defs, Smooth, Unit, choice, p, pct, secs};
use std::f32::consts::{PI, TAU};
use std::sync::OnceLock;

const SOURCES: &[&str] = &["Choir", "Bowed Metal", "Glass", "Breathy Flute", "Pluck Swarm", "Drone"];
const WINDOWS: &[&str] = &["Hann", "Gauss", "Triangle", "Flat Top", "Percussive", "Swell"];

const SRC: usize = 0;
const POS: usize = 1;
const SCAN: usize = 2;
const SIZE: usize = 3;
const DENS: usize = 4;
const WIN: usize = 5;
const SP_POS: usize = 6;
const SP_PITCH: usize = 7;
const SP_PAN: usize = 8;
const SP_TIME: usize = 9;
const OCT: usize = 10;
const FIFTH: usize = 11;
const REV: usize = 12;
const CUT: usize = 13;
const RESO: usize = 14;
const KEY: usize = 15;
const ATT: usize = 16;
const DEC: usize = 17;
const SUS: usize = 18;
const REL: usize = 19;
const LEVEL: usize = 20;
const FINE: usize = 21;
const VEL: usize = 22;

const PARAMS: Defs = &[
    choice("Source", "Source", SOURCES, 0),
    pct("Source", "Position", 0.1),
    p("Source", "Scan", -2.0, 2.0, 0.15, Lin, Unit::None),
    secs("Grain", "Size", 0.005, 0.5, 0.12),
    p("Grain", "Density", 2.0, 120.0, 40.0, Exp, Unit::Hz),
    choice("Grain", "Window", WINDOWS, 0),
    pct("Spray", "Position", 0.0),
    p("Spray", "Pitch", 0.0, 1200.0, 0.0, Cube, Unit::Cent),
    pct("Spray", "Pan", 0.3),
    pct("Spray", "Timing", 0.0),
    pct("Scatter", "Octave", 0.0),
    pct("Scatter", "Fifth", 0.0),
    pct("Scatter", "Reverse", 0.0),
    p("Filter", "Cutoff", 80.0, 18000.0, 9000.0, Exp, Unit::Hz),
    pct("Filter", "Reso", 0.1),
    pct("Filter", "Keytrack", 0.5),
    secs("Env", "Attack", 0.002, 8.0, 0.03),
    secs("Env", "Decay", 0.01, 8.0, 0.5),
    pct("Env", "Sustain", 1.0),
    secs("Env", "Release", 0.02, 10.0, 0.4),
    pct("Voice", "Level", 0.7),
    p("Voice", "Fine", -100.0, 100.0, 0.0, Lin, Unit::Cent),
    pct("Voice", "Velocity", 0.5),
];

pub static INFO: Info = Info {
    name: "Granular Cloud Synth",
    params: PARAMS,
    presets: &[
        ("Warm Choir", &[]),
        ("Glass Rain", &[
            ("source.source", 2.0), ("source.scan", 0.5), ("grain.size", 0.06), ("grain.density", 70.0),
            ("grain.window", 1.0), ("spray.position", 0.45), ("spray.pitch", 35.0), ("spray.pan", 0.9),
            ("scatter.octave", 0.25), ("scatter.fifth", 0.12), ("env.attack", 0.25), ("env.release", 1.8),
            ("filter.cutoff", 12000.0), ("voice.level", 0.8),
        ]),
        ("Frozen Metal", &[
            ("source.source", 1.0), ("source.position", 0.42), ("source.scan", 0.0), ("grain.size", 0.25),
            ("grain.density", 24.0), ("spray.position", 0.03), ("spray.pan", 0.7), ("filter.cutoff", 3500.0),
            ("filter.reso", 0.3), ("env.attack", 1.2), ("env.release", 3.0), ("spray.pitch", 6.0),
        ]),
        ("Breath Smear", &[
            ("source.source", 3.0), ("source.scan", 0.08), ("grain.size", 0.35), ("grain.density", 14.0),
            ("grain.window", 3.0), ("spray.timing", 0.4), ("spray.pitch", 25.0), ("spray.position", 0.1),
            ("spray.pan", 0.8), ("env.attack", 0.6), ("env.release", 1.5), ("voice.level", 0.8),
        ]),
        ("Pluck Swarm", &[
            ("source.source", 4.0), ("source.scan", 1.0), ("grain.size", 0.05), ("grain.density", 90.0),
            ("grain.window", 4.0), ("spray.position", 0.3), ("spray.pan", 1.0), ("scatter.reverse", 0.2),
            ("scatter.octave", 0.1), ("env.attack", 0.004), ("env.decay", 1.2), ("env.sustain", 0.6),
            ("env.release", 0.6), ("voice.level", 0.8),
        ]),
        ("Reverse Drone", &[
            ("source.source", 5.0), ("source.scan", -0.3), ("grain.size", 0.4), ("grain.density", 12.0),
            ("grain.window", 5.0), ("scatter.reverse", 0.5), ("scatter.octave", 0.3), ("scatter.fifth", 0.2),
            ("filter.cutoff", 2500.0), ("env.attack", 0.8), ("env.release", 2.5), ("spray.pan", 0.6),
        ]),
        ("Shatter Dust", &[
            ("source.source", 0.0), ("source.scan", 0.6), ("grain.size", 0.012), ("grain.density", 120.0),
            ("grain.window", 2.0), ("spray.position", 0.7), ("spray.pitch", 300.0), ("spray.pan", 1.0),
            ("spray.timing", 0.6), ("scatter.octave", 0.4), ("filter.cutoff", 14000.0), ("env.release", 0.7),
            ("voice.level", 0.9),
        ]),
    ],
    pads: &[],
    tabs: &[],
    mods: None,
    shapes: &[],
    home: 60,
    graphs: crate::graphs::granular::GRAPHS,
    make: |sr| Box::new(Granular::new(sr)),
};

// --- the shared source bank ---------------------------------------------------------------

/// The rate at which the sources are made.
const SRC_SR: f32 = 24000.0;
/// The period of the root pitch (200 Hz) in source samples.
const P: usize = 120;
/// The number of rate-halved versions of each source.
const NM: usize = 7;
const NSRC: usize = 6;
/// Periods per source; each is a multiple of 8, so that eight halvings stay exact.
const PERIODS: [usize; NSRC] = [304, 400, 400, 304, 400, 304];
const WN: usize = 256;

struct Bank {
    /// For each source, the versions from the full rate down; each has one guard sample before
    /// the loop and two after it for the cubic read.
    src: [[Vec<f32>; NM]; NSRC],
    win: [[f32; WN + 2]; 6],
    /// The mean of each window shape.
    wmean: [f32; 6],
}

static BANK: OnceLock<Bank> = OnceLock::new();

fn bank() -> &'static Bank {
    BANK.get_or_init(Bank::build)
}

/// Adds a partial with `cyc` cycles per sample; `amp` is evaluated at the position 0..1 of the
/// loop, every 128 samples, and interpolated between.
fn add_partial(out: &mut [f32], cyc: f64, ph: f64, amp: &dyn Fn(f32) -> f32) {
    const CH: usize = 128;
    let n = out.len() as f32;
    let mut phase = ph;
    let mut a0 = amp(0.0);
    for (c, chunk) in out.chunks_mut(CH).enumerate() {
        let a1 = amp(((c * CH + chunk.len()) as f32) / n);
        let da = (a1 - a0) / chunk.len() as f32;
        let mut a = a0;
        for o in chunk {
            *o += a * sin1(phase as f32);
            phase += cyc;
            phase -= phase.floor();
            a += da;
        }
        a0 = a1;
    }
}

/// The frequency, in cycles per sample, of a partial of `ratio` times the root. The ratio is
/// rounded to whole cycles per loop, so that the loop is seamless; `beat` is added in cycles
/// per loop.
fn cycles(ratio: f32, beat: i32, periods: usize) -> f64 {
    let loops = (ratio as f64 * periods as f64).round() + beat as f64;
    loops / (periods * P) as f64
}

fn lfo(t: f32, m: f32, ph: f32) -> f32 {
    (TAU * (m * t + ph)).cos()
}

fn make_source(kind: usize, rng: &mut Rng) -> Vec<f32> {
    let periods = PERIODS[kind];
    let len = periods * P;
    let mut out = vec![0.0f32; len];
    match kind {
        0 => {
            // Three vowels (ah, oh, ee) with three formants each, morphed around the loop.
            const V: [[(f32, f32); 3]; 3] =
                [[(700.0, 1.0), (1100.0, 0.6), (2450.0, 0.3)], [(500.0, 1.0), (800.0, 0.5), (2400.0, 0.2)], [(300.0, 1.0), (2300.0, 0.5), (3000.0, 0.3)]];
            for (beat, shift) in [(0, 0.0), (2, 0.37)] {
                for h in 1..=if beat == 0 { 32usize } else { 14 } {
                    let ph = rng.uni() as f64;
                    let f = h as f32 * 200.0;
                    let amp = move |t: f32| {
                        let u = t * 3.0;
                        let (seg, frac) = (u as usize % 3, u - u.floor());
                        let m = frac * frac * (3.0 - 2.0 * frac);
                        let (a, b) = (&V[seg], &V[(seg + 1) % 3]);
                        let mut s = 0.02 + 0.6 * (-0.5 * ((f - 220.0) / 120.0).powi(2)).exp();
                        for j in 0..3 {
                            let fc = a[j].0 + (b[j].0 - a[j].0) * m;
                            let g = a[j].1 + (b[j].1 - a[j].1) * m;
                            s += g * (-0.5 * ((f - fc) / (0.1 * fc + 60.0)).powi(2)).exp();
                        }
                        s * 0.08 / (h as f32).powf(0.6) * (0.85 + 0.15 * lfo(t, 1.0, shift + h as f32 * 0.13))
                    };
                    add_partial(&mut out, cycles(h as f32, beat, periods), ph, &amp);
                }
            }
        }
        1 => {
            let parts: [(f32, f32); 12] = [
                (1.0, 1.0), (2.0, 0.55), (3.0, 0.35), (4.0, 0.2), (5.0, 0.12), (2.756, 0.35),
                (5.404, 0.25), (8.933, 0.18), (11.34, 0.12), (13.9, 0.08), (17.2, 0.05), (21.5, 0.04),
            ];
            for (i, (r, a)) in parts.into_iter().enumerate() {
                let (m, ph) = (1.0 + (i % 3) as f32, rng.uni());
                let amp = move |t: f32| a * 0.2 * (0.65 + 0.35 * lfo(t, m, ph));
                add_partial(&mut out, cycles(r, 0, periods), rng.uni() as f64, &amp);
            }
            add_partial(&mut out, cycles(1.0, 2, periods), 0.3, &|t| 0.1 * (0.6 + 0.4 * lfo(t, 1.0, 0.5)));
        }
        2 => {
            let parts: [(f32, f32); 8] =
                [(1.0, 1.0), (2.0, 0.4), (3.0, 0.3), (4.0, 0.12), (6.0, 0.06), (5.41, 0.05), (8.12, 0.04), (12.7, 0.03)];
            for (i, (r, a)) in parts.into_iter().enumerate() {
                for (beat, g) in [(0, 1.0), (3, 0.8)] {
                    let ph = rng.uni();
                    let amp = move |t: f32| a * g * 0.12 * (0.75 + 0.25 * lfo(t, 2.0, ph + i as f32 * 0.2));
                    add_partial(&mut out, cycles(r, beat, periods), rng.uni() as f64, &amp);
                }
            }
        }
        3 => {
            for h in 1..=10usize {
                let ph = rng.uni();
                let amp = move |t: f32| 0.2 / (h as f32).powf(1.6) * (0.85 + 0.15 * lfo(t, 1.0, ph));
                add_partial(&mut out, cycles(h as f32, 0, periods), rng.uni() as f64, &amp);
            }
            // Breath noise: band-passed, with the loop seam cross-faded.
            let seam = 2400;
            let k = SvfK::new(2000.0, 0.4, SRC_SR);
            let mut f = Svf::default();
            let nz: Vec<f32> = (0..len + seam).map(|_| f.run(rng.bi(), &k).1).collect();
            let tonal = (out.iter().map(|x| x * x).sum::<f32>() / len as f32).sqrt();
            let mut noise: Vec<f32> = nz[..len].to_vec();
            for n in 0..seam {
                let w = n as f32 / seam as f32 * PI * 0.5;
                noise[n] = nz[n] * w.sin() + nz[n + len] * w.cos();
            }
            let rms = (noise.iter().map(|x| x * x).sum::<f32>() / len as f32).sqrt().max(1e-6);
            for (n, (o, z)) in out.iter_mut().zip(&noise).enumerate() {
                let t = n as f32 / len as f32;
                *o += z / rms * tonal * 0.4 * (0.6 + 0.4 * lfo(t, 2.0, 0.1));
            }
        }
        4 => {
            let tail = SRC_SR as usize / 2;
            let mut tmp = vec![0.0f32; tail];
            let ratios = [1, 1, 2, 1, 3, 2, 1, 4];
            for (i, r) in ratios.into_iter().enumerate() {
                tmp.fill(0.0);
                for k in 1..=7usize {
                    let tau = 0.28 / (1.0 + 0.6 * (k - 1) as f32) * SRC_SR;
                    let amp = move |t: f32| {
                        let n = t * tail as f32;
                        let fade = ((1.0 - t) * 12.0).min(1.0);
                        (-n / tau).exp() * (n / 24.0).min(1.0) * fade / k as f32 * 0.3
                    };
                    add_partial(&mut tmp, (k * r) as f64 / P as f64, 0.0, &amp);
                }
                let g = if i % 2 == 0 { 1.0 } else { 0.6 };
                let start = i * periods / 8 * P;
                for (n, x) in tmp.iter().enumerate() {
                    out[(start + n) % len] += x * g;
                }
            }
        }
        _ => {
            for (beat, shift) in [(0, 0.0), (1, 0.4)] {
                for h in 1..=if beat == 0 { 24usize } else { 10 } {
                    let ph = rng.uni() as f64;
                    let amp = move |t: f32| {
                        let c = 5.0 + 4.0 * lfo(t, 1.0, shift);
                        0.08 / h as f32 * (-(h as f32 / c).powi(2)).exp()
                    };
                    add_partial(&mut out, cycles(h as f32, beat, periods), ph, &amp);
                }
            }
        }
    }
    let mean = out.iter().sum::<f32>() / len as f32;
    let rms = (out.iter().map(|x| (x - mean) * (x - mean)).sum::<f32>() / len as f32).sqrt().max(1e-9);
    out.iter_mut().for_each(|x| *x = (*x - mean) * 0.1 / rms);
    out
}

/// Halves the rate of a looped signal with a windowed-sinc lowpass.
fn halve(x: &[f32]) -> Vec<f32> {
    const HALF: usize = 15;
    let fc = 0.23f32;
    let mut h = [0.0f32; 2 * HALF + 1];
    for (j, c) in h.iter_mut().enumerate() {
        let d = j as f32 - HALF as f32;
        let sinc = if d == 0.0 { 1.0 } else { (TAU * fc * d / 2.0).sin() / (PI * d) };
        let w = 0.42 - 0.5 * (TAU * j as f32 / (2 * HALF) as f32).cos() + 0.08 * (2.0 * TAU * j as f32 / (2 * HALF) as f32).cos();
        *c = sinc * w;
    }
    let sum: f32 = h.iter().sum();
    h.iter_mut().for_each(|c| *c /= sum);
    let n = x.len();
    // The loop is extended on both sides, so that no wrap-around is needed in the filter.
    let mut e = Vec::with_capacity(n + 2 * HALF);
    e.extend_from_slice(&x[n - HALF..]);
    e.extend_from_slice(x);
    e.extend_from_slice(&x[..HALF]);
    (0..n / 2)
        .map(|i| {
            let w = &e[2 * i..2 * i + 2 * HALF + 1];
            let mut s = h[HALF] * w[HALF];
            for j in 0..HALF {
                s += h[j] * (w[j] + w[2 * HALF - j]);
            }
            s
        })
        .collect()
}

/// Adds the guard samples for the cubic read.
fn guarded(x: &[f32]) -> Vec<f32> {
    let n = x.len();
    let mut v = Vec::with_capacity(n + 3);
    v.push(x[n - 1]);
    v.extend_from_slice(x);
    v.extend_from_slice(&[x[0], x[1]]);
    v
}

impl Bank {
    fn build() -> Self {
        let mut rng = Rng::new(0x5EED);
        let src = std::array::from_fn(|kind| {
            let mut level = make_source(kind, &mut rng);
            let mut mips: [Vec<f32>; NM] = Default::default();
            for m in &mut mips {
                *m = guarded(&level);
                level = halve(&level);
            }
            mips
        });
        let mut win = [[0.0f32; WN + 2]; 6];
        let mut wmean = [0.0f32; 6];
        for (s, (tab, mean)) in win.iter_mut().zip(&mut wmean).enumerate() {
            for (i, w) in tab.iter_mut().enumerate().take(WN + 1) {
                let x = i as f32 / WN as f32;
                *w = match s {
                    0 => 0.5 - 0.5 * (TAU * x).cos(),
                    1 => ((-18.0 * (x - 0.5) * (x - 0.5)).exp() - 0.0111) / 0.9889,
                    2 => 1.0 - (2.0 * x - 1.0).abs(),
                    3 => 0.5 - 0.5 * (PI * (x.min(1.0 - x) / 0.2).min(1.0)).cos(),
                    4 => (x / 0.04).min(1.0).powi(2) * (-5.0 * x).exp() * ((1.0 - x) / 0.06).min(1.0),
                    _ => {
                        let y = 1.0 - x;
                        (y / 0.04).min(1.0).powi(2) * (-5.0 * y).exp() * (x / 0.06).min(1.0)
                    }
                };
            }
            tab[WN + 1] = tab[WN];
            // Percussive shapes are scaled to a peak of one.
            let peak = tab.iter().fold(0.0f32, |a, b| a.max(*b)).max(1e-6);
            tab.iter_mut().for_each(|w| *w /= peak);
            *mean = tab[..WN].iter().sum::<f32>() / WN as f32;
        }
        Self { src, win, wmean }
    }
}

// --- the instrument -----------------------------------------------------------------------

const POOL: usize = 64;
const CTRL: usize = 16;

#[derive(Clone, Copy, Default)]
struct Grain {
    live: bool,
    src: u8,
    mip: u8,
    shape: u8,
    /// The read position in the samples of the chosen version, and its step.
    pos: f32,
    inc: f32,
    /// Progress through the window, 0..1, and its step.
    wp: f32,
    winc: f32,
    gl: f32,
    gr: f32,
}

struct V {
    pitch: f32,
    vel: f32,
    env: Env,
    grains: [Grain; POOL],
    /// Frames until the next grain, with the part of a frame that is left over.
    until: f64,
    /// The scan offset in source samples.
    scan: f64,
    rng: Rng,
    seed: u32,
    lp: [Svf; 2],
}

impl Voice for V {
    fn start(&mut self, pitch: u8, vel: f32, legato: bool) {
        if self.env.idle() {
            self.grains = [Grain::default(); POOL];
            self.lp = Default::default();
            self.scan = 0.0;
            self.rng = Rng::new(self.seed);
        }
        self.pitch = pitch as f32;
        self.vel = vel;
        self.until = self.until.min(0.0);
        if !legato {
            self.env.trigger();
        }
    }
    fn release(&mut self) {
        self.env.release();
    }
    fn idle(&self) -> bool {
        self.env.idle()
    }
}

/// Values that are the same for all voices within a control block.
struct Ctl {
    src: usize,
    shape: usize,
    pos0: f32,
    scan_inc: f64,
    sp_pos: f32,
    sp_pitch: f32,
    sp_pan: f32,
    sp_time: f32,
    oct: f32,
    fifth: f32,
    rev: f32,
}

/// Values of one voice within a control block.
struct Vc {
    step: f32,
    winc: f32,
    gnorm: f32,
}

fn emit(vo: &mut V, c: &Ctl, vc: &Vc, lag: f32) {
    let Some(slot) = vo.grains.iter().position(|g| !g.live) else { return };
    let rng = &mut vo.rng;
    let mut ratio = 1.0f32;
    if c.sp_pitch > 0.0 {
        ratio *= (rng.bi() * c.sp_pitch / 1200.0).exp2();
    }
    if c.oct > 0.0 && rng.chance(c.oct) {
        ratio *= if rng.chance(0.5) { 2.0 } else { 0.5 };
    }
    if c.fifth > 0.0 && rng.chance(c.fifth) {
        ratio *= if rng.chance(0.5) { 1.5 } else { 2.0 / 3.0 };
    }
    let reverse = c.rev > 0.0 && rng.chance(c.rev);
    let bank = bank();
    let len = (bank.src[c.src][0].len() - 3) as f32;
    let mut pos = c.pos0 + vo.scan as f32;
    if c.sp_pos > 0.0 {
        pos += rng.bi() * c.sp_pos * 0.5 * len;
    }
    // Starting on a whole period keeps the phase the same for every grain.
    pos = (pos / P as f32).round() * P as f32;
    pos -= (pos / len).floor() * len;
    let step = (vc.step * ratio).max(1e-4);
    let mip = (step.log2().ceil().max(0.0) as usize).min(NM - 1);
    let scale = 1.0 / (1 << mip) as f32;
    let inc = step * scale * if reverse { -1.0 } else { 1.0 };
    let pan = (rng.bi() * c.sp_pan).clamp(-1.0, 1.0);
    let (sn, cs) = ((pan + 1.0) * PI * 0.25).sin_cos();
    vo.grains[slot] = Grain {
        live: true,
        src: c.src as u8,
        mip: mip as u8,
        shape: c.shape as u8,
        pos: pos * scale + inc * lag,
        inc,
        wp: vc.winc * lag,
        winc: vc.winc,
        gl: cs * std::f32::consts::SQRT_2 * vc.gnorm,
        gr: sn * std::f32::consts::SQRT_2 * vc.gnorm,
    };
}

struct Granular {
    sr: f32,
    bank: &'static Bank,
    par: Smooth,
    poly: Poly<V>,
    tick: usize,
}

impl Granular {
    fn new(sr: f32) -> Self {
        let bank = bank();
        let voice = |i: usize| V {
            pitch: 60.0,
            vel: 0.0,
            env: Env::default(),
            grains: [Grain::default(); POOL],
            until: 0.0,
            scan: 0.0,
            rng: Rng::new(100 + i as u32),
            seed: 100 + i as u32,
            lp: Default::default(),
        };
        Self { sr, bank, par: Smooth::new(PARAMS), poly: Poly::new(8, voice), tick: 0 }
    }

    fn voices(&mut self, l: &mut [f32], r: &mut [f32]) {
        let v = &self.par.now;
        let (sr, bank) = (self.sr, self.bank);
        let src = (v[SRC] as usize).min(NSRC - 1);
        let shape = (v[WIN] as usize).min(5);
        let len = (bank.src[src][0].len() - 3) as f32;
        let ctl = Ctl {
            src,
            shape,
            pos0: v[POS] * len,
            scan_inc: (v[SCAN] * SRC_SR / sr) as f64,
            sp_pos: v[SP_POS],
            sp_pitch: v[SP_PITCH],
            sp_pan: v[SP_PAN],
            sp_time: v[SP_TIME],
            oct: v[OCT],
            fifth: v[FIFTH],
            rev: v[REV],
        };
        // The more random the grains, the less they add up in phase.
        let incoh = (12.0 * v[SP_POS] + v[SP_PITCH] / 60.0 + 2.0 * (v[OCT] + v[FIFTH]) + 3.0 * v[SP_TIME] + 0.5 * v[REV]).min(1.0);
        let rates = EnvRates::new(v[ATT], v[DEC], v[SUS], v[REL], sr);
        let glen = (v[SIZE] * sr).max(8.0);
        let level = v[LEVEL] * v[LEVEL] * 1.6;
        let wmean = bank.wmean[shape];
        let len0 = len as f64;
        for vo in &mut self.poly.voices {
            if vo.env.idle() {
                continue;
            }
            let hz = pitch_hz(vo.pitch + v[FINE] / 100.0);
            let period = sr / hz;
            // The interval is a whole number of periods of the note.
            let n = ((sr / v[DENS]) / period).round().max(1.0);
            let interval = (n * period).max(1.0);
            let m = (glen / interval * wmean).max(0.7);
            let vc = Vc {
                step: hz * P as f32 / sr,
                winc: 1.0 / glen,
                gnorm: (1.0 - incoh) / m + incoh / m.sqrt(),
            };
            let cut = (v[CUT] * ((vo.pitch - 60.0) / 12.0 * v[KEY]).exp2()).clamp(80.0, 18000.0);
            let k = SvfK::new(cut, v[RESO], sr);
            let vel = (1.0 - v[VEL]) + v[VEL] * vo.vel;
            for (l, r) in l.iter_mut().zip(r.iter_mut()) {
                vo.until -= 1.0;
                if vo.until <= 0.0 {
                    emit(vo, &ctl, &vc, -vo.until as f32);
                    let jitter = if ctl.sp_time > 0.0 { (1.0 + vo.rng.bi() * ctl.sp_time * 0.8).max(0.1) } else { 1.0 };
                    vo.until += (interval * jitter).max(1.0) as f64;
                }
                vo.scan += ctl.scan_inc;
                vo.scan -= (vo.scan / len0).floor() * len0;
                let (mut sl, mut sr_) = (0.0f32, 0.0f32);
                for g in vo.grains.iter_mut().filter(|g| g.live) {
                    let m = &bank.src[g.src as usize][g.mip as usize];
                    let mlen = (m.len() - 3) as f32;
                    let i = (g.pos as usize).min(m.len() - 4);
                    let f = g.pos - i as f32;
                    let s = &m[i..i + 4];
                    let (a, b, c, d) = (s[0], s[1], s[2], s[3]);
                    let m0 = (c - a) * 0.5;
                    let m1 = (d - b) * 0.5;
                    let q = b - c;
                    let x = b + f * (m0 + f * (-3.0 * q - 2.0 * m0 - m1 + f * (2.0 * q + m0 + m1)));
                    let wt = &bank.win[g.shape as usize];
                    let wx = g.wp * WN as f32;
                    let wi = wx as usize;
                    let w = wt[wi] + (wt[wi + 1] - wt[wi]) * (wx - wi as f32);
                    let y = x * w;
                    sl += y * g.gl;
                    sr_ += y * g.gr;
                    g.pos += g.inc;
                    if g.pos >= mlen {
                        g.pos -= mlen;
                    } else if g.pos < 0.0 {
                        g.pos += mlen;
                    }
                    g.wp += g.winc;
                    g.live = g.wp < 1.0;
                }
                let e = vo.env.next(&rates) * vel * level;
                *l += vo.lp[0].run(sl, &k).0 * e;
                *r += vo.lp[1].run(sr_, &k).0 * e;
            }
        }
    }
}

impl Synth for Granular {
    fn set_params(&mut self, v: &[f32], jump: bool) {
        self.par.set(v, jump);
    }
    fn note_on(&mut self, pitch: u8, vel: f32) {
        self.poly.note_on(pitch, vel);
    }
    fn note_off(&mut self, pitch: u8) {
        self.poly.note_off(pitch);
    }
    fn render(&mut self, l: &mut [f32], r: &mut [f32]) {
        l.fill(0.0);
        r.fill(0.0);
        let mut at = 0;
        while at < l.len() {
            if self.tick == 0 {
                self.par.step();
            }
            let n = (CTRL - self.tick).min(l.len() - at);
            self.tick = (self.tick + n) % CTRL;
            self.voices(&mut l[at..at + n], &mut r[at..at + n]);
            at += n;
        }
    }

    // The envelope.
    fn live(&self, out: &mut Report) {
        if let Some(vo) = self.poly.latest() {
            out[0] = vo.env.at(self.par.now[SUS]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synth::{Kind, Patch, render_note};

    #[test]
    fn loops_are_seamless_and_mips_are_sized() {
        let b = bank();
        for s in &b.src {
            let n = s[0].len() - 3;
            assert!((s[0][1] - s[0][n]).abs() < 0.05, "seam {} {}", s[0][1], s[0][n]);
            for (k, m) in s.iter().enumerate() {
                assert_eq!(m.len() - 3, n >> k);
            }
        }
    }

    #[test]
    fn level_is_consistent_over_density_and_size() {
        let rms = |size: f32, dens: f32| {
            let mut p = Patch::preset(Kind::Granular, 0).1;
            p.values[SIZE] = size;
            p.values[DENS] = dens;
            let (l, _) = render_note(&p, 48000.0, 60, 2.0, 2.5);
            (l[24000..96000].iter().map(|x| x * x).sum::<f32>() / 72000.0).sqrt()
        };
        let base = rms(0.12, 40.0);
        for (s, d) in [(0.05, 40.0), (0.3, 40.0), (0.12, 15.0), (0.12, 100.0), (0.4, 80.0)] {
            let db = 20.0 * (rms(s, d) / base).log10();
            assert!(db.abs() < 5.0, "{s} {d}: {db} dB");
        }
    }
}
