//! Stereo Compressor: level control with linked sides. The level is measured after the filter of
//! [`detector`], of the key input or of the own signal.

use super::detector::{self, Detector};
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
    detector::PARAMS[0],
    detector::PARAMS[1],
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
        ("Untouched Bass", &[
            ("dynamics.threshold", -22.0), ("dynamics.ratio", 3.0), ("dynamics.makeup", 2.0), ("detector.low_cut", 150.0),
        ]),
        ("De-Esser", &[
            ("dynamics.threshold", -34.0), ("dynamics.ratio", 5.0), ("dynamics.attack", 0.001), ("dynamics.release", 0.05),
            ("dynamics.makeup", 0.0), ("detector.low_cut", 5000.0),
        ]),
    ],
    graphs: crate::graphs::compressor::GRAPHS,
    make: |sr| Box::new(Compressor { sr, ctl: Control::new(PARAMS), detector: Detector::new(sr), env: 0.0 }),
};

struct Compressor {
    sr: f32,
    ctl: Control,
    detector: Detector,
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
            self.detector.set(v[6], v[7]);
            for (i, (l, r)) in l[at..at + n].iter_mut().zip(&mut r[at..at + n]).enumerate() {
                let level = self.detector.level(ctx.key(at + i, (*l, *r)));
                let level = 20.0 * level.max(1e-6).log10();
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
        self.detector.reset();
    }

    // The reduction and the level of the detector in dB.
    fn live(&self, out: &mut Report) {
        out[0] = self.env;
        out[1] = self.detector.shown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::sin1;
    use crate::fx::{FxKind, Slot};

    /// The change of a steady signal in dB, with a tone as the own signal or as the key.
    fn change(hz: f32, keyed: bool, cuts: (f32, f32)) -> f32 {
        let s = Slot::new(1, FxKind::Compressor, 0).with("dynamics.makeup", 0.0);
        let mut e = s.with("detector.low_cut", cuts.0).with("detector.high_cut", cuts.1).build(48000.0);
        let tone: Vec<f32> = (0..48000).map(|i| sin1((i as f32 * hz / 48000.0).fract())).collect();
        let mut l = if keyed { vec![0.5; 48000] } else { tone.clone() };
        let mut r = l.clone();
        let before = l.clone();
        let side = keyed.then_some((&tone[..], &tone[..]));
        e.process(&mut l, &mut r, &Ctx { side, ..Ctx::new(120.0) });
        let sum = |x: &[f32]| x[24000..].iter().map(|x| x * x).sum::<f32>();
        10.0 * (sum(&l) / sum(&before)).log10()
    }

    #[test]
    fn only_the_filtered_signal_counts() {
        const OFF: (f32, f32) = (20.0, 20000.0);
        for keyed in [false, true] {
            let c = |hz, cuts| change(hz, keyed, cuts);
            assert!(c(60.0, OFF) < -5.0 && c(5000.0, OFF) < -5.0);
            assert!(c(60.0, (1000.0, 20000.0)).abs() < 0.1);
            assert!((c(5000.0, (1000.0, 20000.0)) - c(5000.0, OFF)).abs() < 0.3);
            assert!(c(5000.0, (20.0, 300.0)).abs() < 0.1);
            assert!((c(60.0, (20.0, 300.0)) - c(60.0, OFF)).abs() < 0.3);
        }
    }
}
