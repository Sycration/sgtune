//! Stereo Chorus: three modulated copies per side.

use super::{Control, Ctx, Effect, FxInfo};
use crate::dsp::{Ring, sin1};
use crate::live::Report;
use crate::params::{Curve::*, Defs, Unit, p, pct};

const PARAMS: Defs = &[
    p("Chorus", "Rate", 0.05, 8.0, 0.6, Exp, Unit::Hz),
    pct("Chorus", "Depth", 0.4),
    p("Chorus", "Delay", 0.001, 0.03, 0.009, Exp, Unit::Sec),
    p("Chorus", "Feedback", -0.9, 0.9, 0.0, Lin, Unit::Pct),
    pct("Chorus", "Mix", 0.45),
];

pub static INFO: FxInfo = FxInfo {
    name: "Stereo Chorus",
    keyed: false,
    reductions: 0,
    params: PARAMS,
    presets: &[
        ("Wide", &[]),
        ("Seasick", &[("chorus.rate", 2.2), ("chorus.depth", 0.85), ("chorus.mix", 0.6)]),
        ("Flanger", &[
            ("chorus.rate", 0.15), ("chorus.depth", 0.8), ("chorus.delay", 0.002), ("chorus.feedback", 0.7),
            ("chorus.mix", 0.5),
        ]),
    ],
    graphs: crate::graphs::chorus::GRAPHS,
    make: |sr| {
        let n = (sr * 0.07) as usize;
        Box::new(Chorus { sr, ctl: Control::new(PARAMS), lines: [Ring::new(n), Ring::new(n)], phase: 0.0 })
    },
};

struct Chorus {
    sr: f32,
    ctl: Control,
    lines: [Ring; 2],
    phase: f32,
}

impl Effect for Chorus {
    fn set_params(&mut self, v: &[f32], jump: bool) {
        self.ctl.par.set(v, jump);
    }

    fn process(&mut self, l: &mut [f32], r: &mut [f32], _: &Ctx) {
        let mut at = 0;
        while at < l.len() {
            let n = self.ctl.advance(l.len() - at);
            let v = &self.ctl.par.now;
            let base = v[2] * self.sr;
            let depth = base * v[1] * 0.9;
            for (l, r) in l[at..at + n].iter_mut().zip(&mut r[at..at + n]) {
                self.phase = (self.phase + v[0] / self.sr).fract();
                for (side, x) in [l, r].into_iter().enumerate() {
                    let mut y = 0.0;
                    for k in 0..3 {
                        // The sides are a quarter cycle apart, the copies a third.
                        let ph = self.phase + side as f32 * 0.25 + k as f32 / 3.0;
                        let d = base * (1.0 + k as f32 * 0.31) + sin1(ph) * depth;
                        y += self.lines[side].read(d.max(2.0));
                    }
                    y *= 0.45;
                    self.lines[side].push(*x + y * v[3] * 0.72 + 1e-18);
                    *x += (y - *x) * v[4];
                }
            }
            at += n;
        }
    }

    fn reset(&mut self) {
        self.lines.iter_mut().for_each(Ring::clear);
    }

    // The phase of the first copy on the left.
    fn live(&self, out: &mut Report) {
        out[0] = self.phase;
    }
}
