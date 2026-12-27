//! Bit Crusher: lower resolution and sample rate.

use super::{Control, Ctx, Effect, FxInfo};
use crate::params::{Curve::*, Defs, Unit, p, pct};

const PARAMS: Defs = &[
    p("Crush", "Bits", 2.0, 16.0, 8.0, Int, Unit::None),
    p("Crush", "Rate", 500.0, 48000.0, 12000.0, Exp, Unit::Hz),
    pct("Crush", "Mix", 1.0),
];

pub static INFO: FxInfo = FxInfo {
    name: "Bit Crusher",
    keyed: false,
    reductions: 0,
    params: PARAMS,
    presets: &[
        ("Twelve Bit", &[("crush.bits", 12.0), ("crush.rate", 26000.0)]),
        ("Handheld", &[("crush.bits", 5.0), ("crush.rate", 9000.0)]),
        ("Ruined", &[("crush.bits", 4.0), ("crush.rate", 2500.0), ("crush.mix", 0.7)]),
    ],
    graphs: crate::graphs::crusher::GRAPHS,
    make: |sr| Box::new(Crusher { sr, ctl: Control::new(PARAMS), phase: 1.0, hold: [0.0; 2] }),
};

struct Crusher {
    sr: f32,
    ctl: Control,
    phase: f32,
    hold: [f32; 2],
}

impl Effect for Crusher {
    fn set_params(&mut self, v: &[f32], jump: bool) {
        self.ctl.par.set(v, jump);
    }

    fn process(&mut self, l: &mut [f32], r: &mut [f32], _: &Ctx) {
        let mut at = 0;
        while at < l.len() {
            let n = self.ctl.advance(l.len() - at);
            let v = &self.ctl.par.now;
            let steps = (v[0] - 1.0).exp2();
            let inc = (v[1] / self.sr).min(1.0);
            for (l, r) in l[at..at + n].iter_mut().zip(&mut r[at..at + n]) {
                self.phase += inc;
                if self.phase >= 1.0 {
                    self.phase -= 1.0;
                    self.hold = [*l, *r].map(|x| (x * steps).round() / steps);
                }
                *l += (self.hold[0] - *l) * v[2];
                *r += (self.hold[1] - *r) * v[2];
            }
            at += n;
        }
    }

    fn reset(&mut self) {
        self.hold = [0.0; 2];
    }
}
