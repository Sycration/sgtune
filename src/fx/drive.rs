//! Waveshaper Drive: saturation, clipping and folding.

use super::{Control, Ctx, Effect, FxInfo};
use crate::dsp::{OnePole, sin1, tanh};
use crate::params::{Curve::*, Defs, Unit, choice, p, pct};

const PARAMS: Defs = &[
    choice("Drive", "Shape", &["Soft", "Hard", "Fold"], 0),
    p("Drive", "Gain", 0.0, 36.0, 12.0, Lin, Unit::Db),
    p("Drive", "Tone", 500.0, 18000.0, 9000.0, Exp, Unit::Hz),
    p("Drive", "Output", -24.0, 6.0, -6.0, Lin, Unit::Db),
    pct("Drive", "Mix", 1.0),
];

pub static INFO: FxInfo = FxInfo {
    name: "Waveshaper Drive",
    keyed: false,
    reductions: 0,
    params: PARAMS,
    presets: &[
        ("Warm", &[]),
        ("Fuzz", &[("drive.shape", 1.0), ("drive.gain", 30.0), ("drive.tone", 4500.0), ("drive.output", -12.0)]),
        ("Folded", &[("drive.shape", 2.0), ("drive.gain", 16.0), ("drive.output", -10.0), ("drive.mix", 0.6)]),
    ],
    graphs: crate::graphs::drive::GRAPHS,
    make: |sr| Box::new(Drive { sr, ctl: Control::new(PARAMS), last: [0.0; 2], tone: Default::default() }),
};

struct Drive {
    sr: f32,
    ctl: Control,
    last: [f32; 2],
    tone: [OnePole; 2],
}

fn shape(kind: usize, x: f32) -> f32 {
    match kind {
        0 => tanh(x),
        1 => x.clamp(-0.8, 0.8) * 1.25,
        _ => sin1(x * 0.25),
    }
}

impl Effect for Drive {
    fn set_params(&mut self, v: &[f32], jump: bool) {
        self.ctl.par.set(v, jump);
    }

    fn process(&mut self, l: &mut [f32], r: &mut [f32], _: &Ctx) {
        let mut at = 0;
        while at < l.len() {
            let n = self.ctl.advance(l.len() - at);
            let v = &self.ctl.par.now;
            let kind = v[0] as usize;
            let gain = 10f32.powf(v[1] / 20.0);
            let out = 10f32.powf(v[3] / 20.0);
            let k = OnePole::coef(v[2], self.sr);
            for (side, x) in [&mut l[at..at + n], &mut r[at..at + n]].into_iter().enumerate() {
                for x in x {
                    // The curve is applied at twice the rate, which lowers the aliasing.
                    let mid = (*x + self.last[side]) * 0.5;
                    self.last[side] = *x;
                    let y = (shape(kind, mid * gain) + shape(kind, *x * gain)) * 0.5;
                    let y = self.tone[side].lp(y, k) * out;
                    *x += (y - *x) * v[4];
                }
            }
            at += n;
        }
    }

    fn reset(&mut self) {
        self.last = [0.0; 2];
        self.tone = Default::default();
    }
}
