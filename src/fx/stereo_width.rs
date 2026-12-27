//! Stereo Width Shaper: mid/side width, mono bass, decorrelated widening and balance.
//!
//! The input is split into mid `(L+R)/2` and side `(L-R)/2`. The side is scaled by `Width`
//! (100% is the input, 0% is mono). `Widener` adds to the side a copy of the mid that has passed
//! four short Schroeder allpasses (1.3 to 5 ms), after a high-pass at 250 Hz so that the bass
//! is not spread. Because the addition is made in the side only, the sum of left and right is
//! always twice the mid, so the result stays compatible with mono playback. `Bass Mono` removes
//! the part of the side below the crossover with a 12 dB low-pass state-variable filter.
//! Balance and output gain follow.

use super::{Control, Ctx, Effect, FxInfo};
use crate::dsp::{OnePole, Svf, SvfK, db};
use crate::params::{Curve::*, Defs, Unit, p, pct};

const PARAMS: Defs = &[
    p("Width", "Width", 0.0, 2.0, 1.0, Lin, Unit::Pct),
    pct("Width", "Widener", 0.0),
    pct("Bass", "Bass Mono", 0.0),
    p("Bass", "Crossover", 40.0, 400.0, 120.0, Exp, Unit::Hz),
    p("Output", "Balance", -1.0, 1.0, 0.0, Lin, Unit::Pan),
    p("Output", "Gain", -12.0, 12.0, 0.0, Lin, Unit::Db),
];

pub static INFO: FxInfo = FxInfo {
    name: "Stereo Width Shaper",
    keyed: false,
    reductions: 0,
    params: PARAMS,
    presets: &[
        (
            "Wide, Solid Bass",
            &[("width.width", 1.4), ("bass.bass_mono", 1.0), ("bass.crossover", 120.0)],
        ),
        ("Mono Check", &[("width.width", 0.0)]),
        (
            "Widen Mono Source",
            &[("width.widener", 0.8), ("bass.bass_mono", 1.0), ("bass.crossover", 150.0)],
        ),
        ("Narrow Focus", &[("width.width", 0.55), ("bass.bass_mono", 0.5)]),
        (
            "Super Wide",
            &[
                ("width.width", 1.8),
                ("width.widener", 0.5),
                ("bass.bass_mono", 1.0),
                ("bass.crossover", 200.0),
                ("output.gain", -1.5),
            ],
        ),
    ],
    graphs: crate::graphs::stereo_width::GRAPHS,
    make: |sr| {
        let ap = |ms: f32, g: f32| Allpass {
            buf: vec![0.0; (ms * 0.001 * sr).round().max(2.0) as usize],
            at: 0,
            g,
        };
        Box::new(StereoWidth {
            sr,
            ctl: Control::new(PARAMS),
            split: OnePole(0.0),
            chain: [ap(1.3, 0.5), ap(2.1, -0.5), ap(3.3, 0.45), ap(5.0, -0.4)],
            low: Svf::default(),
        })
    },
};

/// A Schroeder allpass with a delay of a few milliseconds.
struct Allpass {
    buf: Vec<f32>,
    at: usize,
    g: f32,
}

impl Allpass {
    #[inline]
    fn run(&mut self, x: f32) -> f32 {
        let d = self.buf[self.at];
        let w = x - self.g * d;
        self.buf[self.at] = w;
        self.at = (self.at + 1) % self.buf.len();
        self.g * w + d
    }
}

struct StereoWidth {
    sr: f32,
    ctl: Control,
    /// Low-pass for the high-pass in front of the decorrelator.
    split: OnePole,
    chain: [Allpass; 4],
    low: Svf,
}

impl Effect for StereoWidth {
    fn set_params(&mut self, v: &[f32], jump: bool) {
        self.ctl.par.set(v, jump);
    }

    fn process(&mut self, l: &mut [f32], r: &mut [f32], _: &Ctx) {
        let k_split = OnePole::coef(250.0, self.sr);
        let mut at = 0;
        while at < l.len() {
            let n = self.ctl.advance(l.len() - at);
            let v = &self.ctl.par.now;
            // A Butterworth response needs a damping of the square root of two.
            let cross = SvfK::new(v[3], 0.0894, self.sr);
            let (width, widen, bass) = (v[0], v[1] * 0.7, v[2]);
            let quarter = std::f32::consts::FRAC_PI_2;
            let gain = db(v[5]);
            let gl = gain * (v[4].max(0.0) * quarter).cos();
            let gr = gain * ((-v[4]).max(0.0) * quarter).cos();
            for (l, r) in l[at..at + n].iter_mut().zip(&mut r[at..at + n]) {
                let mid = 0.5 * (*l + *r);
                let mut side = 0.5 * (*l - *r) * width;
                let mut x = mid - self.split.lp(mid, k_split);
                for a in &mut self.chain {
                    x = a.run(x);
                }
                side += widen * x;
                side -= bass * self.low.run(side, &cross).0;
                *l = (mid + side) * gl;
                *r = (mid - side) * gr;
            }
            at += n;
        }
    }

    fn reset(&mut self) {
        self.split = OnePole(0.0);
        self.low = Svf::default();
        for a in &mut self.chain {
            a.buf.fill(0.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build() -> Box<dyn Effect> {
        let mut e = (INFO.make)(48000.0);
        let mut v = crate::params::defaults(PARAMS);
        v[1] = 1.0;
        v[0] = 1.5;
        e.set_params(&v, true);
        e
    }

    #[test]
    fn widening_keeps_the_sum_equal_to_the_mid() {
        let mut e = build();
        let x: Vec<f32> = (0..4800).map(|i| ((i * 37 % 101) as f32 / 50.0 - 1.0) * 0.3).collect();
        let (mut l, mut r) = (x.clone(), x.clone());
        e.process(&mut l, &mut r, &Ctx::new(120.0));
        let side: f32 = l.iter().zip(&r).map(|(a, b)| (a - b).abs()).sum();
        assert!(side > 1.0, "no widening");
        assert!(l.iter().zip(&r).zip(&x).all(|((a, b), x)| (a + b - 2.0 * x).abs() < 1e-4));
    }
}
