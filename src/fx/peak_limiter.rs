//! Peak Limiter: a ceiling that is never exceeded, and level control by other signals.
//!
//! The signal passes two gains. The first one is only used with a key input: the signal is
//! reduced by as many dB as the key is above `Threshold`. With several keys, their sum counts. The
//! second one is the limiter. Its attack is instantaneous, so no lookahead and therefore no
//! latency is needed, and the gain is held for 5 ms before the release, which keeps the distortion
//! of low notes small.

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
    ],
    graphs: crate::graphs::peak_limiter::GRAPHS,
    make: |sr| {
        Box::new(PeakLimiter {
            sr,
            ctl: Control::new(PARAMS),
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
            for (i, (l, r)) in l[at..at + n].iter_mut().zip(&mut r[at..at + n]).enumerate() {
                // Without a key, the first gain returns to 1.
                let key = if ctx.side.is_some() { ctx.key(at + i, (0.0, 0.0)) } else { (0.0, 0.0) };
                let want = self.key.run(key.0.abs().max(key.1.abs()), threshold, hold, key_release);
                self.duck = if want < self.duck { self.duck + (want - self.duck) * key_attack } else { want };
                let g = gain * self.duck;
                let g = g * self.own.run(l.abs().max(r.abs()) * g, ceiling, hold, release);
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
    }

    // The reduction by both inputs.
    fn live(&self, out: &mut Report) {
        out[0] = -20.0 * (self.own.gain * self.duck).max(1e-6).log10();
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
