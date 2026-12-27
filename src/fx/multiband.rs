//! 3-Band Compressor: three frequency bands with a compressor each.
//!
//! ## Band split
//!
//! Two Linkwitz-Riley crossovers (24 dB/oct, two cascaded Butterworth biquads per slope) split
//! the signal at `Low Freq` and `High Freq`. The low band is additionally passed through the
//! low-pass and high-pass at `High Freq` and these two outputs are summed. This allpass has the
//! same phase as the upper bands have after their second split, so the three bands add up to a
//! signal with a flat magnitude (a unit test checks this to 0.2 dB, the real error is far lower).
//! The sum is not equal to the input in phase, however.
//!
//! ## Compression
//!
//! Each band has a peak detector shared by both channels, so that the stereo image is kept.
//! `Attack` and `Release` are scaled per band by `Scaling`: at 100% the low band is 3 times
//! slower than set and the high band 3 times faster, at 0% all bands are equal. The gain is
//! computed in dB every 16 frames and interpolated linearly across the block.
//!
//! - Above `Thresh` the level is reduced by `Ratio` with a 6 dB soft knee.
//! - `Upward` raises the level under `Thresh` (the same ratio and knee), by at most 12 dB, and
//!   the effect fades out below -60 dBFS so that noise floors are not raised.
//! - `Gain` is a fixed trim of the band.
//!
//! ## Mix
//!
//! The summed bands are phase-shifted against the input, so a plain dry/wet blend would produce
//! a comb filter. `Mix` therefore scales all gain amounts of the bands (compression, `Gain` and
//! `Output` in dB) towards 0 dB, which gives parallel-like compression without a phase problem.
//! Only below 4% is the processed signal crossfaded to the raw input, so that at 0 the output is
//! exactly the input. In this small range a weak comb filter is possible.

use super::{Control, Ctx, Effect, FxInfo};
use crate::live::Report;
use crate::params::{Curve::*, Defs, Unit, p, pct, secs};
use std::f32::consts::{PI, SQRT_2};

const PARAMS: Defs = &[
    p("Crossover", "Low Freq", 60.0, 800.0, 200.0, Exp, Unit::Hz),
    p("Crossover", "High Freq", 1000.0, 12000.0, 2500.0, Exp, Unit::Hz),
    p("Low", "Thresh", -48.0, 0.0, -22.0, Lin, Unit::Db),
    p("Low", "Ratio", 1.0, 20.0, 2.5, Exp, Unit::None),
    pct("Low", "Upward", 0.0),
    p("Low", "Gain", -12.0, 12.0, 0.0, Lin, Unit::Db),
    p("Mid", "Thresh", -48.0, 0.0, -22.0, Lin, Unit::Db),
    p("Mid", "Ratio", 1.0, 20.0, 2.5, Exp, Unit::None),
    pct("Mid", "Upward", 0.0),
    p("Mid", "Gain", -12.0, 12.0, 0.0, Lin, Unit::Db),
    p("High", "Thresh", -48.0, 0.0, -22.0, Lin, Unit::Db),
    p("High", "Ratio", 1.0, 20.0, 2.5, Exp, Unit::None),
    pct("High", "Upward", 0.0),
    p("High", "Gain", -12.0, 12.0, 0.0, Lin, Unit::Db),
    secs("Timing", "Attack", 0.0002, 0.1, 0.01),
    secs("Timing", "Release", 0.01, 1.5, 0.15),
    pct("Timing", "Scaling", 0.5),
    p("Main", "Output", -12.0, 12.0, 0.0, Lin, Unit::Db),
    pct("Main", "Mix", 1.0),
];

pub static INFO: FxInfo = FxInfo {
    name: "3-Band Compressor",
    keyed: true,
    reductions: 3,
    params: PARAMS,
    presets: &[
        ("Gentle Glue", &[]),
        ("Loud And Dense", &[
            ("low.thresh", -30.0), ("low.ratio", 4.0), ("low.gain", 2.0),
            ("mid.thresh", -28.0), ("mid.ratio", 3.5), ("mid.upward", 0.3), ("mid.gain", 2.0),
            ("high.thresh", -30.0), ("high.ratio", 3.0), ("high.upward", 0.3), ("high.gain", 3.0),
            ("timing.attack", 0.004), ("timing.release", 0.09), ("main.output", 1.0),
        ]),
        ("Tight Low End", &[
            ("crossover.low_freq", 140.0), ("crossover.high_freq", 4000.0),
            ("low.thresh", -26.0), ("low.ratio", 8.0), ("low.gain", -1.0),
            ("mid.thresh", -14.0), ("mid.ratio", 1.8),
            ("high.thresh", -12.0), ("high.ratio", 1.5),
            ("timing.attack", 0.02), ("timing.release", 0.25), ("timing.scaling", 0.8),
        ]),
        ("Bring Up The Air", &[
            ("crossover.high_freq", 5000.0),
            ("low.thresh", -10.0), ("low.ratio", 1.5),
            ("mid.thresh", -12.0), ("mid.ratio", 1.6),
            ("high.thresh", -20.0), ("high.ratio", 2.0), ("high.upward", 0.7), ("high.gain", 1.5),
            ("timing.release", 0.2), ("main.mix", 0.8),
        ]),
        ("Pump", &[
            ("low.thresh", -34.0), ("low.ratio", 12.0), ("low.gain", 4.0),
            ("mid.thresh", -30.0), ("mid.ratio", 6.0), ("mid.gain", 3.0),
            ("high.thresh", -24.0), ("high.ratio", 3.0),
            ("timing.attack", 0.0015), ("timing.release", 0.4), ("timing.scaling", 0.2),
            ("main.output", -1.0), ("main.mix", 0.7),
        ]),
    ],
    graphs: crate::graphs::multiband::GRAPHS,
    make: |sr| {
        Box::new(Multiband {
            sr,
            ctl: Control::new(PARAMS),
            tick: 0,
            net: Default::default(),
            key: Default::default(),
            coefs: Coefs::new(200.0, 2500.0, sr),
            env: [0.0; 3],
            gain: [1.0; 3],
            step: [0.0; 3],
        })
    },
};

/// Coefficients of a biquad, normalised so that `a0` is 1.
#[derive(Clone, Copy, Default)]
struct Coef {
    b: [f32; 3],
    a: [f32; 2],
}

/// A 2nd-order Butterworth low-pass or high-pass.
fn butterworth(hz: f32, high: bool, sr: f32) -> Coef {
    let w = 2.0 * PI * (hz / sr).clamp(0.0001, 0.45);
    let (s, c) = w.sin_cos();
    let alpha = s / SQRT_2;
    let a0 = 1.0 + alpha;
    let (b0, b1) = if high { ((1.0 + c) / 2.0, -(1.0 + c)) } else { ((1.0 - c) / 2.0, 1.0 - c) };
    Coef { b: [b0 / a0, b1 / a0, b0 / a0], a: [-2.0 * c / a0, (1.0 - alpha) / a0] }
}

/// Transposed direct form II state.
#[derive(Clone, Copy, Default)]
struct Biquad([f32; 2]);

impl Biquad {
    #[inline]
    fn run(&mut self, x: f32, c: &Coef) -> f32 {
        let y = c.b[0] * x + self.0[0];
        self.0[0] = c.b[1] * x - c.a[0] * y + self.0[1];
        self.0[1] = c.b[2] * x - c.a[1] * y;
        y
    }
}

/// Coefficients of the two crossovers: low-pass and high-pass at each frequency.
#[derive(Clone, Copy)]
struct Coefs {
    lp: [Coef; 2],
    hp: [Coef; 2],
}

impl Coefs {
    fn new(f1: f32, f2: f32, sr: f32) -> Self {
        Self {
            lp: [butterworth(f1, false, sr), butterworth(f2, false, sr)],
            hp: [butterworth(f1, true, sr), butterworth(f2, true, sr)],
        }
    }
}

/// One Linkwitz-Riley split: both outputs of a pair of cascaded biquads each.
#[derive(Clone, Copy, Default)]
struct Split {
    lp: [Biquad; 2],
    hp: [Biquad; 2],
}

impl Split {
    #[inline]
    fn run(&mut self, x: f32, lp: &Coef, hp: &Coef) -> (f32, f32) {
        let a = self.lp[0].run(x, lp);
        let b = self.hp[0].run(x, hp);
        (self.lp[1].run(a, lp), self.hp[1].run(b, hp))
    }
}

/// The band split of one channel.
#[derive(Clone, Copy, Default)]
struct Network {
    /// The split at the low frequency, applied to the input.
    first: Split,
    /// The split at the high frequency, applied to the upper part.
    upper: Split,
    /// The same split applied to the low band, as phase compensation.
    lower: Split,
}

impl Network {
    /// Returns the low, mid and high band.
    #[inline]
    fn run(&mut self, x: f32, c: &Coefs) -> [f32; 3] {
        let (low, rest) = self.first.run(x + 1e-18, &c.lp[0], &c.hp[0]);
        let (mid, high) = self.upper.run(rest, &c.lp[1], &c.hp[1]);
        let (a, b) = self.lower.run(low, &c.lp[1], &c.hp[1]);
        [a + b, mid, high]
    }
}

/// The gain in dB that a band receives at a level, before the trim.
fn curve(level: f32, thresh: f32, ratio: f32, upward: f32) -> f32 {
    let slope = 1.0 - 1.0 / ratio;
    let knee = |o: f32| {
        if o <= -3.0 {
            0.0
        } else if o < 3.0 {
            (o + 3.0) * (o + 3.0) / 12.0
        } else {
            o
        }
    };
    let over = level - thresh;
    let boost = (upward * slope * knee(-over)).min(12.0) * ((level + 75.0) / 15.0).clamp(0.0, 1.0);
    boost - slope * knee(over)
}

struct Multiband {
    sr: f32,
    ctl: Control,
    /// Frames since the start of the current 16-frame control block.
    tick: usize,
    net: [Network; 2],
    /// The band split of the key input.
    key: [Network; 2],
    coefs: Coefs,
    /// Peak envelope per band, linear.
    env: [f32; 3],
    /// Linear gain per band and its change per frame.
    gain: [f32; 3],
    step: [f32; 3],
}

impl Effect for Multiband {
    fn set_params(&mut self, v: &[f32], jump: bool) {
        self.ctl.par.set(v, jump);
    }

    fn process(&mut self, l: &mut [f32], r: &mut [f32], ctx: &Ctx) {
        let mut at = 0;
        while at < l.len() {
            let n = self.ctl.advance(l.len() - at);
            let mut v = [0.0; PARAMS.len()];
            v.copy_from_slice(&self.ctl.par.now);
            let mix = v[18];
            let mut att = [0.0; 3];
            let mut rel = [0.0; 3];
            for i in 0..3 {
                let scale = [3.0f32, 1.0, 1.0 / 3.0][i].powf(v[16]);
                let coef = |t: f32| 1.0 - (-1.0 / (t * scale * self.sr)).exp();
                (att[i], rel[i]) = (coef(v[14]), coef(v[15]));
            }
            if self.tick == 0 {
                self.coefs = Coefs::new(v[0], v[1], self.sr);
                for i in 0..3 {
                    let level = 20.0 * self.env[i].max(1e-6).log10();
                    let o = 2 + i * 4;
                    let db = curve(level, v[o], v[o + 1], v[o + 2]) + v[o + 3] + v[17];
                    let target = (db * mix * std::f32::consts::LN_10 / 20.0).exp();
                    self.step[i] = (target - self.gain[i]) / Control::FRAMES as f32;
                }
            }
            let xf = (mix / 0.04).min(1.0);
            for (k, (l, r)) in l[at..at + n].iter_mut().zip(&mut r[at..at + n]).enumerate() {
                let bl = self.net[0].run(*l, &self.coefs);
                let br = self.net[1].run(*r, &self.coefs);
                let (kl, kr) = match ctx.side {
                    Some((l, r)) => (self.key[0].run(l[at + k], &self.coefs), self.key[1].run(r[at + k], &self.coefs)),
                    None => (bl, br),
                };
                let mut wet = [0.0; 2];
                for i in 0..3 {
                    let peak = kl[i].abs().max(kr[i].abs());
                    let k = if peak > self.env[i] { att[i] } else { rel[i] };
                    self.env[i] += (peak - self.env[i]) * k;
                    self.gain[i] += self.step[i];
                    wet[0] += bl[i] * self.gain[i];
                    wet[1] += br[i] * self.gain[i];
                }
                *l += (wet[0] - *l) * xf;
                *r += (wet[1] - *r) * xf;
            }
            self.tick = (self.tick + n) % Control::FRAMES;
            at += n;
        }
    }

    fn reset(&mut self) {
        self.net = Default::default();
        self.key = Default::default();
        self.env = [0.0; 3];
    }

    // The reductions of the bands, and their levels in dB.
    fn live(&self, out: &mut Report) {
        let v = &self.ctl.par.now;
        for i in 0..3 {
            let level = 20.0 * self.env[i].max(1e-6).log10();
            let o = 2 + i * 4;
            out[i] = (-curve(level, v[o], v[o + 1], v[o + 2])).max(0.0);
            out[3 + i] = level;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::with_changes;

    /// The magnitude of the summed bands at a frequency, in dB, from an impulse response.
    fn sum_response(f1: f32, f2: f32) -> Vec<f32> {
        let sr = 48000.0;
        let (c, mut net) = (Coefs::new(f1, f2, sr), Network::default());
        let h: Vec<f32> = (0..16384).map(|i| net.run(if i == 0 { 1.0 } else { 0.0 }, &c).iter().sum()).collect();
        (0..120)
            .map(|k| {
                let w = 2.0 * std::f64::consts::PI * 30.0 * (18000.0f64 / 30.0).powf(k as f64 / 119.0) / sr as f64;
                let (re, im) = h.iter().enumerate().fold((0.0f64, 0.0f64), |(re, im), (i, x)| {
                    let (s, c) = (w * i as f64).sin_cos();
                    (re + *x as f64 * c, im - *x as f64 * s)
                });
                20.0 * (re * re + im * im).sqrt().log10() as f32
            })
            .collect()
    }

    #[test]
    fn bands_add_up_flat() {
        for (f1, f2) in [(200.0, 2500.0), (60.0, 1000.0), (800.0, 12000.0), (400.0, 1200.0)] {
            for (i, db) in sum_response(f1, f2).iter().enumerate() {
                assert!(db.abs() < 0.2, "{f1}/{f2}: {db} dB at point {i}");
            }
        }
    }

    #[test]
    fn upward_compression_raises_quiet_bands() {
        let gain = |changes: &[(&str, f32)]| {
            let mut e = (INFO.make)(48000.0);
            e.set_params(&with_changes(PARAMS, changes), true);
            let mut l: Vec<f32> = (0..48000).map(|i| 0.01 * (2.0 * PI * 1000.0 * i as f32 / 48000.0).sin()).collect();
            let mut r = l.clone();
            for (l, r) in l.chunks_mut(64).zip(r.chunks_mut(64)) {
                e.process(l, r, &Ctx::new(120.0));
            }
            l[40000..].iter().fold(0.0f32, |a, b| a.max(b.abs())) / 0.01
        };
        let off = gain(&[("mid.thresh", -20.0)]);
        let on = gain(&[("mid.thresh", -20.0), ("mid.upward", 1.0)]);
        assert!((off - 1.0).abs() < 0.05 && on > 1.5, "{off} {on}");
    }
}
