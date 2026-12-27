//! FDN Reverb: an eight-line feedback delay network with input diffusion and slow modulation.

use super::{Control, Ctx, Effect, FxInfo};
use crate::dsp::{OnePole, Ring, sin1};
use crate::params::{Curve::*, Defs, Unit, p, pct};

const LINES: usize = 8;
/// Line lengths in seconds at full size.
const LENS: [f32; LINES] = [0.0297, 0.0371, 0.0411, 0.0437, 0.0533, 0.0617, 0.0683, 0.0797];
const DIFF: [f32; 4] = [0.0047, 0.0036, 0.0127, 0.0093];

const PARAMS: Defs = &[
    p("Room", "Decay", 0.2, 12.0, 2.2, Exp, Unit::Sec),
    p("Room", "Size", 0.3, 1.0, 1.0, Lin, Unit::Pct),
    p("Room", "Tone", 800.0, 16000.0, 6000.0, Exp, Unit::Hz),
    p("Room", "Predelay", 0.0, 0.12, 0.015, Lin, Unit::Sec),
    pct("Room", "Mix", 0.25),
];

pub static INFO: FxInfo = FxInfo {
    name: "FDN Reverb",
    keyed: false,
    reductions: 0,
    params: PARAMS,
    presets: &[
        ("Hall", &[]),
        ("Small Room", &[("room.decay", 0.5), ("room.size", 0.4), ("room.predelay", 0.0), ("room.tone", 5000.0)]),
        ("Endless", &[("room.decay", 9.0), ("room.tone", 3500.0), ("room.predelay", 0.04), ("room.mix", 0.45)]),
    ],
    graphs: crate::graphs::reverb::GRAPHS,
    make: |sr| {
        Box::new(Reverb {
            sr,
            ctl: Control::new(PARAMS),
            pre: Ring::new((sr * 0.13) as usize),
            diff: DIFF.map(|s| Ring::new((s * sr) as usize + 2)),
            lines: LENS.map(|s| Ring::new((s * sr) as usize + 64)),
            damp: Default::default(),
            low: Default::default(),
            phase: 0.0,
        })
    },
};

struct Reverb {
    sr: f32,
    ctl: Control,
    pre: Ring,
    diff: [Ring; 4],
    lines: [Ring; LINES],
    damp: [OnePole; LINES],
    low: [OnePole; LINES],
    phase: f32,
}

impl Effect for Reverb {
    fn set_params(&mut self, v: &[f32], jump: bool) {
        self.ctl.par.set(v, jump);
    }

    fn process(&mut self, l: &mut [f32], r: &mut [f32], _: &Ctx) {
        let sr = self.sr;
        let low = OnePole::coef(90.0, sr);
        let dlen = DIFF.map(|s| (s * sr) as usize);
        let mut at = 0;
        while at < l.len() {
            let n = self.ctl.advance(l.len() - at);
            let v = &self.ctl.par.now;
            let (decay, scale, mix) = (v[0], v[1], v[4]);
            let k = OnePole::coef(v[2], sr);
            let pre = (v[3] * sr) as usize;
            let gain = LENS.map(|s| 10f32.powf(-3.0 * s * scale / decay));
            let size = LENS.map(|s| s * scale * sr);
            for (l, r) in l[at..at + n].iter_mut().zip(&mut r[at..at + n]) {
                self.pre.push((*l + *r) * 0.5 + 1e-18);
                let mut x = self.pre.tap(pre);
                for (d, n) in self.diff.iter_mut().zip(dlen) {
                    let z = d.tap(n - 1);
                    let v = x - 0.62 * z;
                    d.push(v);
                    x = z + 0.62 * v;
                }
                self.phase = (self.phase + 0.7 / sr).fract();
                let mut o = [0.0; LINES];
                for i in 0..LINES {
                    let m = sin1(self.phase + i as f32 * 0.125) * 6.0 + 8.0;
                    let v = self.lines[i].read(size[i] - m);
                    let v = self.damp[i].lp(v, k);
                    o[i] = self.low[i].hp(v, low) * gain[i];
                }
                let sum = o.iter().sum::<f32>() * (2.0 / LINES as f32);
                for i in 0..LINES {
                    // Householder feedback matrix with a rotated line order.
                    self.lines[i].push(x * 0.5 + o[(i + 1) % LINES] - sum);
                }
                *l += ((o[0] - o[2] + o[4] - o[6]) * 0.7 - *l) * mix;
                *r += ((o[1] - o[3] + o[5] - o[7]) * 0.7 - *r) * mix;
            }
            at += n;
        }
    }

    fn reset(&mut self) {
        self.pre.clear();
        self.diff.iter_mut().for_each(Ring::clear);
        self.lines.iter_mut().for_each(Ring::clear);
        self.damp = Default::default();
        self.low = Default::default();
    }
}
