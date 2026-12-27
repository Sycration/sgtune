//! Stereo Compressor: level control with linked sides.

use super::{Control, Ctx, Effect, FxInfo};
use crate::dsp::db;
use crate::live::Report;
use crate::params::{Curve::*, Defs, Unit, p, pct, secs};

const PARAMS: Defs = &[
    p("Dynamics", "Threshold", -48.0, 0.0, -18.0, Lin, Unit::Db),
    p("Dynamics", "Ratio", 1.0, 20.0, 3.0, Exp, Unit::None),
    secs("Dynamics", "Attack", 0.0002, 0.2, 0.01),
    secs("Dynamics", "Release", 0.01, 1.5, 0.14),
    p("Dynamics", "Makeup", 0.0, 24.0, 3.0, Lin, Unit::Db),
    pct("Dynamics", "Mix", 1.0),
];

pub static INFO: FxInfo = FxInfo {
    name: "Stereo Compressor",
    keyed: true,
    reductions: 1,
    params: PARAMS,
    presets: &[
        ("Gentle", &[]),
        ("Glue", &[
            ("dynamics.threshold", -14.0), ("dynamics.ratio", 2.0), ("dynamics.attack", 0.02),
            ("dynamics.release", 0.18), ("dynamics.makeup", 2.0),
        ]),
        ("Squash", &[
            ("dynamics.threshold", -30.0), ("dynamics.ratio", 10.0), ("dynamics.attack", 0.002),
            ("dynamics.release", 0.08), ("dynamics.makeup", 11.0), ("dynamics.mix", 0.6),
        ]),
        // For a key input, such as a kick drum.
        ("Sidechain Pump", &[
            ("dynamics.threshold", -32.0), ("dynamics.ratio", 6.0), ("dynamics.attack", 0.001),
            ("dynamics.release", 0.16), ("dynamics.makeup", 0.0),
        ]),
    ],
    graphs: crate::graphs::compressor::GRAPHS,
    make: |sr| Box::new(Compressor { sr, ctl: Control::new(PARAMS), env: 0.0 }),
};

struct Compressor {
    sr: f32,
    ctl: Control,
    /// Gain reduction in dB, smoothed.
    env: f32,
}

impl Effect for Compressor {
    fn set_params(&mut self, v: &[f32], jump: bool) {
        self.ctl.par.set(v, jump);
    }

    fn process(&mut self, l: &mut [f32], r: &mut [f32], ctx: &Ctx) {
        let mut at = 0;
        while at < l.len() {
            let n = self.ctl.advance(l.len() - at);
            let v = &self.ctl.par.now;
            let slope = 1.0 - 1.0 / v[1];
            let coef = |t: f32| 1.0 - (-1.0 / (t * self.sr)).exp();
            let (att, rel) = (coef(v[2]), coef(v[3]));
            let (makeup, mix) = (db(v[4]), v[5]);
            for (i, (l, r)) in l[at..at + n].iter_mut().zip(&mut r[at..at + n]).enumerate() {
                let key = ctx.key(at + i, (*l, *r));
                let level = 20.0 * key.0.abs().max(key.1.abs()).max(1e-6).log10();
                let over = level - v[0];
                // The knee is 6 dB wide.
                let want = slope * if over <= -3.0 {
                    0.0
                } else if over < 3.0 {
                    (over + 3.0) * (over + 3.0) / 12.0
                } else {
                    over
                };
                self.env += (want - self.env) * if want > self.env { att } else { rel };
                let g = 1.0 + (10f32.powf(-self.env / 20.0) * makeup - 1.0) * mix;
                *l *= g;
                *r *= g;
            }
            at += n;
        }
    }

    fn reset(&mut self) {
        self.env = 0.0;
    }

    // The reduction.
    fn live(&self, out: &mut Report) {
        out[0] = self.env;
    }
}
