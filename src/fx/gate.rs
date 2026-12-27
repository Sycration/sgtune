//! Noise Gate: a linked-stereo gate with hysteresis, hold and a limited range.
//!
//! The detector is a high-pass (the sidechain low cut) followed by a peak follower or an RMS
//! follower with a time constant of 10 ms, taken from the louder of the two channels so that
//! the image does not move. The gate opens when the level is above `Threshold` and closes when
//! it has been below `Threshold - Hysteresis` for the hold time. The gain rises to 1 in the
//! attack time and falls to the gain of `Range` in the release time, each time being the length
//! of a change of 60 dB at a constant rate in dB. The gate has no
//! lookahead, so it adds no latency.

use super::{Control, Ctx, Effect, FxInfo};
use crate::dsp::{OnePole, db};
use crate::live::Report;
use crate::params::{Curve::*, Defs, Unit, choice, p, secs};

const PARAMS: Defs = &[
    p("Level", "Threshold", -70.0, 0.0, -35.0, Lin, Unit::Db),
    p("Level", "Hysteresis", 0.0, 12.0, 4.0, Lin, Unit::Db),
    p("Level", "Range", -60.0, 0.0, -60.0, Lin, Unit::Db),
    secs("Timing", "Attack", 0.0001, 0.1, 0.001),
    p("Timing", "Hold", 0.0, 0.5, 0.04, Cube, Unit::Sec),
    secs("Timing", "Release", 0.005, 2.0, 0.15),
    p("Sidechain", "Low Cut", 20.0, 2000.0, 80.0, Exp, Unit::Hz),
    choice("Sidechain", "Detect", &["Peak", "RMS"], 0),
];

pub static INFO: FxInfo = FxInfo {
    name: "Noise Gate",
    keyed: true,
    reductions: 1,
    params: PARAMS,
    presets: &[
        ("Tidy Gate", &[]),
        (
            "Tight Drums",
            &[
                ("level.threshold", -28.0),
                ("timing.attack", 0.0003),
                ("timing.hold", 0.02),
                ("timing.release", 0.06),
                ("sidechain.low_cut", 120.0),
            ],
        ),
        (
            "Hard Chop",
            &[
                ("level.threshold", -24.0),
                ("level.hysteresis", 2.0),
                ("timing.attack", 0.0002),
                ("timing.hold", 0.0),
                ("timing.release", 0.02),
            ],
        ),
        (
            "Soft Expander",
            &[
                ("level.threshold", -40.0),
                ("level.hysteresis", 6.0),
                ("level.range", -18.0),
                ("timing.attack", 0.005),
                ("timing.release", 0.3),
                ("sidechain.detect", 1.0),
            ],
        ),
        (
            "Hum Killer",
            &[
                ("level.threshold", -45.0),
                ("timing.hold", 0.12),
                ("timing.release", 0.4),
                ("sidechain.low_cut", 200.0),
                ("sidechain.detect", 1.0),
            ],
        ),
    ],
    graphs: crate::graphs::gate::GRAPHS,
    make: |sr| {
        Box::new(Gate {
            sr,
            ctl: Control::new(PARAMS),
            hp: [OnePole(0.0), OnePole(0.0)],
            follow_k: 1.0 - (-1.0 / (sr * 0.01)).exp(),
            peak: 0.0,
            ms: 0.0,
            open: false,
            hold_left: 0.0,
            gain: 0.0,
            primed: false,
        })
    },
};

struct Gate {
    sr: f32,
    ctl: Control,
    hp: [OnePole; 2],
    /// The smoothing coefficient of the detectors, for 10 ms.
    follow_k: f32,
    peak: f32,
    /// The mean square of the RMS detector.
    ms: f32,
    open: bool,
    /// The remaining hold time in samples.
    hold_left: f32,
    gain: f32,
    /// Whether `gain` has a valid value; this is not the case at the start and after `reset`.
    primed: bool,
}

impl Effect for Gate {
    fn set_params(&mut self, v: &[f32], jump: bool) {
        self.ctl.par.set(v, jump);
    }

    fn process(&mut self, l: &mut [f32], r: &mut [f32], ctx: &Ctx) {
        let mut at = 0;
        while at < l.len() {
            let n = self.ctl.advance(l.len() - at);
            let v = &self.ctl.par.now;
            let open_at = 10f32.powf(v[0] / 20.0);
            let close_at = open_at * 10f32.powf(-v[1] / 20.0);
            let floor = db(v[2]);
            // The gain moves by a constant factor per sample: 60 dB in the attack or release time.
            let step = |t: f32| 1e-3f32.powf(1.0 / (self.sr * t));
            let (rise, fall) = (1.0 / step(v[3]), step(v[5]));
            let hold = v[4] * self.sr;
            let k_hp = OnePole::coef(v[6], self.sr);
            let rms = v[7] >= 0.5;
            if !self.primed {
                self.gain = floor;
                self.primed = true;
            }
            for (i, (l, r)) in l[at..at + n].iter_mut().zip(&mut r[at..at + n]).enumerate() {
                let key = ctx.key(at + i, (*l, *r));
                let kl = self.hp[0].hp(key.0, k_hp);
                let kr = self.hp[1].hp(key.1, k_hp);
                let level = if rms {
                    self.ms += (0.5 * (kl * kl + kr * kr) - self.ms) * self.follow_k;
                    self.ms.sqrt() * std::f32::consts::SQRT_2
                } else {
                    self.peak = (kl.abs().max(kr.abs())).max(self.peak * (1.0 - self.follow_k));
                    self.peak
                };
                if !self.open {
                    if level > open_at {
                        self.open = true;
                        self.hold_left = hold;
                    }
                } else if level > close_at {
                    self.hold_left = hold;
                } else if self.hold_left > 0.0 {
                    self.hold_left -= 1.0;
                } else {
                    self.open = false;
                }
                if self.open {
                    self.gain = (self.gain.max(1e-4) * rise).min(1.0);
                } else if self.gain > floor {
                    self.gain = (self.gain * fall).max(floor);
                    if self.gain < 1e-4 {
                        self.gain = floor;
                    }
                }
                if self.peak < 1e-9 {
                    self.peak = 0.0;
                }
                *l *= self.gain;
                *r *= self.gain;
            }
            at += n;
        }
    }

    fn reset(&mut self) {
        self.hp = [OnePole(0.0), OnePole(0.0)];
        self.peak = 0.0;
        self.ms = 0.0;
        self.open = false;
        self.hold_left = 0.0;
        self.primed = false;
    }

    // The reduction, the level of the detector in dB, and the position in the course of the gain:
    // 0 to 1 is the attack, 2 to 3 the hold and 3 to 4 the release.
    fn live(&self, out: &mut Report) {
        let v = &self.ctl.par.now;
        let gain = 20.0 * self.gain.max(1e-6).log10();
        let fallen = (gain / v[2].min(-0.1)).clamp(0.0, 1.0);
        let level = if v[7] >= 0.5 { (self.ms * 2.0).sqrt() } else { self.peak };
        out[0] = if self.primed { -gain } else { 0.0 };
        out[1] = 20.0 * level.max(1e-6).log10();
        let hold = 1.0 - self.hold_left / (v[4] * self.sr).max(1.0);
        if self.open {
            out[2] = if self.gain < 1.0 { 1.0 - fallen } else if hold > 0.0 { 2.0 + hold } else { 1.0 };
        } else if self.primed && fallen < 1.0 {
            out[2] = 3.0 + fallen;
        }
    }
}
