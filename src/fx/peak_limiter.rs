//! Peak Limiter: a ceiling that is never exceeded, and level control by other signals.
//!
//! The signal passes two gains. The first one is only used with a key input: the signal is
//! reduced by as many dB as the key is above `Threshold`. With several keys, their sum counts. The
//! second one is the limiter. Its attack is instantaneous, so no lookahead and therefore no
//! latency is needed, and the gain is held for 5 ms before the release, which keeps the distortion
//! of low notes small.
//!
//! The filter of [`detector`] is applied to the key, or without one to the signal that is measured
//! by the limiter. In the second case, the ceiling can be exceeded by what is filtered out.

use super::detector::{self, Detector};
use super::{Control, Ctx, Effect, FxInfo};
use crate::dsp::db;
use crate::live::Report;
use crate::params::{Curve::*, Defs, Unit, p, secs};

const PARAMS: Defs = &[
    p("Limiter", "Gain", 0.0, 24.0, 0.0, Lin, Unit::Db),
    p("Limiter", "Ceiling", -24.0, 0.0, -0.3, Lin, Unit::Db),
    secs("Limiter", "Release", 0.005, 1.0, 0.08),
    p("Sidechain", "Threshold", -48.0, 0.0, -18.0, Lin, Unit::Db),
    secs("Sidechain", "Attack", 0.0002, 0.05, 0.001),
    secs("Sidechain", "Release", 0.01, 1.0, 0.12),
    detector::PARAMS[0],
    detector::PARAMS[1],
];

pub static INFO: FxInfo = FxInfo {
    name: "Peak Limiter",
    keyed: true,
    reductions: 1,
    params: PARAMS,
    presets: &[
        ("Safety", &[]),
        ("Louder", &[("limiter.gain", 6.0), ("limiter.ceiling", -1.0), ("limiter.release", 0.12)]),
        ("Flattened", &[("limiter.gain", 12.0), ("limiter.ceiling", -6.0), ("limiter.release", 0.03)]),
        ("Sidechain Duck", &[("sidechain.threshold", -30.0), ("sidechain.release", 0.18)]),
        ("Kick Duck", &[("sidechain.threshold", -30.0), ("sidechain.release", 0.18), ("detector.high_cut", 120.0)]),
    ],
    graphs: crate::graphs::peak_limiter::GRAPHS,
    make: |sr| {
        Box::new(PeakLimiter {
            sr,
            ctl: Control::new(PARAMS),
            detector: Detector::new(sr),
            own: Follower::default(),
            key: Follower::default(),
            duck: 1.0,
        })
    },
};

/// The gain at which the peaks of a signal stay below a limit.
struct Follower {
    gain: f32,
    hold: u32,
}

impl Default for Follower {
    fn default() -> Self {
        Self { gain: 1.0, hold: 0 }
    }
}

impl Follower {
    #[inline]
    fn run(&mut self, level: f32, limit: f32, hold: u32, release: f32) -> f32 {
        let want = if level > limit { limit / level } else { 1.0 };
        if want <= self.gain {
            (self.gain, self.hold) = (want, hold);
        } else if self.hold > 0 {
            self.hold -= 1;
        } else {
            self.gain += (want - self.gain) * release;
        }
        self.gain
    }
}

struct PeakLimiter {
    sr: f32,
    ctl: Control,
    detector: Detector,
    own: Follower,
    key: Follower,
    /// The gain of the key input, with its attack.
    duck: f32,
}

impl Effect for PeakLimiter {
    fn set_params(&mut self, v: &[f32], jump: bool) {
        self.ctl.par.set(v, jump);
    }

    fn process(&mut self, l: &mut [f32], r: &mut [f32], ctx: &Ctx) {
        let hold = (self.sr * 0.005) as u32;
        let mut at = 0;
        while at < l.len() {
            let n = self.ctl.advance(l.len() - at);
            let v = &self.ctl.par.now;
            let coef = |t: f32| 1.0 - (-1.0 / (t * self.sr)).exp();
            let (gain, ceiling, release) = (db(v[0]), db(v[1]), coef(v[2]));
            let (threshold, key_attack, key_release) = (db(v[3]), coef(v[4]), coef(v[5]));
            self.detector.set(v[6], v[7]);
            for (i, (l, r)) in l[at..at + n].iter_mut().zip(&mut r[at..at + n]).enumerate() {
                let level = self.detector.level(ctx.key(at + i, (*l, *r)));
                // Without a key, the first gain returns to 1.
                let (key, own) = if ctx.side.is_some() { (level, l.abs().max(r.abs())) } else { (0.0, level) };
                let want = self.key.run(key, threshold, hold, key_release);
                self.duck = if want < self.duck { self.duck + (want - self.duck) * key_attack } else { want };
                let g = gain * self.duck;
                let g = g * self.own.run(own * g, ceiling, hold, release);
                *l *= g;
                *r *= g;
            }
            at += n;
        }
    }

    fn reset(&mut self) {
        self.own = Follower::default();
        self.key = Follower::default();
        self.duck = 1.0;
        self.detector.reset();
    }

    // The reduction by both inputs, and the level of the detector in dB.
    fn live(&self, out: &mut Report) {
        out[0] = -20.0 * (self.own.gain * self.duck).max(1e-6).log10();
        out[1] = self.detector.shown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::{Rng, sin1};
    use crate::fx::{FxKind, Slot};

    #[test]
    fn the_ceiling_is_never_exceeded() {
        let mut rng = Rng::new(9);
        for ceiling in [-0.3, -12.0] {
            let s = Slot::new(1, FxKind::PeakLimiter, 0).with("limiter.gain", 18.0).with("limiter.ceiling", ceiling);
            let mut e = s.build(48000.0);
            // Bursts of a tone and single clicks.
            let mut l: Vec<f32> = (0..48000)
                .map(|i| {
                    let burst = if i / 6000 % 2 == 0 { sin1(i as f32 / 700.0) } else { 0.02 };
                    burst + if i % 5000 == 77 { 3.0 } else { 0.1 * rng.bi() }
                })
                .collect();
            let mut r = l.iter().map(|x| -x * 0.5).collect::<Vec<_>>();
            e.process(&mut l, &mut r, &Ctx::new(120.0));
            let top = l.iter().chain(&r).fold(0.0f32, |a, b| a.max(b.abs()));
            assert!(top <= db(ceiling) * 1.0001 && top > db(ceiling) * 0.99, "{top}");
        }
    }

    #[test]
    fn the_key_or_the_own_signal_is_filtered() {
        let tone = |hz: f32| (0..48000).map(|i| sin1((i as f32 * hz / 48000.0).fract())).collect::<Vec<f32>>();
        let run = |own: &[f32], key: Option<&[f32]>| {
            let s = Slot::new(1, FxKind::PeakLimiter, 0).with("limiter.ceiling", -12.0).with("sidechain.threshold", -20.0);
            let mut e = s.with("detector.low_cut", 1000.0).build(48000.0);
            let (mut l, mut r) = (own.to_vec(), own.to_vec());
            e.process(&mut l, &mut r, &Ctx { side: key.map(|k| (k, k)), ..Ctx::new(120.0) });
            l[24000..].iter().fold(0.0f32, |a, x| a.max(x.abs()))
        };
        let (low, high) = (tone(50.0), tone(6000.0));
        // Without a key, low tones are passed on and high ones are limited.
        assert!(run(&low, None) > 0.95 && run(&high, None) < db(-11.5));
        // With a key, the ceiling is kept in any case, and only the high key has an effect.
        assert!((run(&low, Some(&low)) - db(-12.0)).abs() < 1e-3);
        assert!(run(&low, Some(&high)) < db(-19.0));
    }

    #[test]
    fn the_signal_is_reduced_by_the_excess_of_the_key() {
        let mut e = Slot::new(1, FxKind::PeakLimiter, 0).with("sidechain.threshold", -20.0).build(48000.0);
        let (mut l, key) = (vec![0.5; 9600], vec![db(-8.0); 9600]);
        let mut r = l.clone();
        e.process(&mut l, &mut r, &Ctx { side: Some((&key, &key)), ..Ctx::new(120.0) });
        assert!((l[9599] - 0.5 * db(-12.0)).abs() < 1e-3);
        // After the key has been disconnected, the signal is back.
        let mut l = vec![0.5; 96000];
        let mut r = l.clone();
        e.process(&mut l, &mut r, &Ctx::new(120.0));
        assert!((l[95999] - 0.5).abs() < 1e-3);
    }
}
