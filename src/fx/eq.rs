//! 3-Band EQ: low shelf, peak and high shelf.

use super::{Control, Ctx, Effect, FxInfo};
use crate::params::{Curve::*, Defs, Unit, p};
use std::f32::consts::TAU;

const PARAMS: Defs = &[
    p("Low", "Freq", 30.0, 600.0, 120.0, Exp, Unit::Hz),
    p("Low", "Gain", -18.0, 18.0, 0.0, Lin, Unit::Db),
    p("Mid", "Freq", 150.0, 8000.0, 900.0, Exp, Unit::Hz),
    p("Mid", "Gain", -18.0, 18.0, 0.0, Lin, Unit::Db),
    p("Mid", "Width", 0.3, 8.0, 1.0, Exp, Unit::None),
    p("High", "Freq", 1500.0, 16000.0, 6000.0, Exp, Unit::Hz),
    p("High", "Gain", -18.0, 18.0, 0.0, Lin, Unit::Db),
];

pub static INFO: FxInfo = FxInfo {
    name: "3-Band EQ",
    keyed: false,
    reductions: 0,
    params: PARAMS,
    presets: &[
        ("Flat", &[]),
        ("Make Room", &[("low.freq", 200.0), ("low.gain", -9.0), ("high.gain", 1.5)]),
        ("Telephone", &[
            ("low.freq", 600.0), ("low.gain", -18.0), ("mid.freq", 1500.0), ("mid.gain", 7.0),
            ("high.freq", 3500.0), ("high.gain", -18.0),
        ]),
        ("Smile", &[("low.gain", 4.0), ("mid.gain", -3.5), ("high.gain", 4.0)]),
    ],
    graphs: crate::graphs::eq::GRAPHS,
    make: |sr| Box::new(Eq { sr, ctl: Control::new(PARAMS), state: [[[0.0; 2]; 2]; 3] }),
};

struct Eq {
    sr: f32,
    ctl: Control,
    /// Two state values per side and band.
    state: [[[f32; 2]; 2]; 3],
}

/// The shape of a band. `Low` and `High` are shelves.
#[derive(Clone, Copy, PartialEq)]
pub enum Shape {
    Low,
    Peak,
    High,
    LowCut,
    HighCut,
    Notch,
}

impl Shape {
    pub fn has_gain(self) -> bool {
        matches!(self, Shape::Low | Shape::Peak | Shape::High)
    }
}

/// Normalized biquad coefficients b0, b1, b2, a1, a2, after the Audio EQ Cookbook.
pub fn biquad(band: Shape, hz: f32, gain: f32, q: f32, sr: f32) -> [f32; 5] {
    let a = 10f32.powf(gain / 40.0);
    let w = TAU * (hz / sr).min(0.45);
    let (s, c) = w.sin_cos();
    let al = s / (2.0 * q);
    let (b, d) = match band {
        Shape::Peak => ([1.0 + al * a, -2.0 * c, 1.0 - al * a], [1.0 + al / a, -2.0 * c, 1.0 - al / a]),
        Shape::LowCut => ([(1.0 + c) * 0.5, -(1.0 + c), (1.0 + c) * 0.5], [1.0 + al, -2.0 * c, 1.0 - al]),
        Shape::HighCut => ([(1.0 - c) * 0.5, 1.0 - c, (1.0 - c) * 0.5], [1.0 + al, -2.0 * c, 1.0 - al]),
        Shape::Notch => ([1.0, -2.0 * c, 1.0], [1.0 + al, -2.0 * c, 1.0 - al]),
        Shape::Low | Shape::High => {
            // The high shelf is the mirrored low shelf.
            let m = if matches!(band, Shape::Low) { 1.0 } else { -1.0 };
            let (c, k) = (c * m, 2.0 * a.sqrt() * al);
            (
                [
                    a * ((a + 1.0) - (a - 1.0) * c + k),
                    m * 2.0 * a * ((a - 1.0) - (a + 1.0) * c),
                    a * ((a + 1.0) - (a - 1.0) * c - k),
                ],
                [(a + 1.0) + (a - 1.0) * c + k, m * -2.0 * ((a - 1.0) + (a + 1.0) * c), (a + 1.0) + (a - 1.0) * c - k],
            )
        }
    };
    [b[0] / d[0], b[1] / d[0], b[2] / d[0], d[1] / d[0], d[2] / d[0]]
}

/// Filters a block in place. `z` is the state for one side.
pub fn filter(c: &[f32; 5], x: &mut [f32], z: &mut [f32; 2]) {
    for x in x {
        let y = c[0] * *x + z[0];
        z[0] = c[1] * *x - c[3] * y + z[1];
        z[1] = c[2] * *x - c[4] * y;
        *x = y;
    }
}

/// The gain of a filter at a frequency, as a fraction of the sample rate. For graphs.
pub fn response(c: &[f32; 5], f: f32) -> f32 {
    let (s, c1) = (TAU as f64 * f as f64).sin_cos();
    let (s2, c2) = (2.0 * TAU as f64 * f as f64).sin_cos();
    let c = c.map(f64::from);
    let size = |a: f64, b: f64, d: f64| (a + b * c1 + d * c2).hypot(b * s + d * s2);
    (size(c[0], c[1], c[2]) / size(1.0, c[3], c[4]).max(1e-9)) as f32
}

impl Effect for Eq {
    fn set_params(&mut self, v: &[f32], jump: bool) {
        self.ctl.par.set(v, jump);
    }

    fn process(&mut self, l: &mut [f32], r: &mut [f32], _: &Ctx) {
        let mut at = 0;
        while at < l.len() {
            let n = self.ctl.advance(l.len() - at);
            let v = &self.ctl.par.now;
            let bands = [
                biquad(Shape::Low, v[0], v[1], 0.707, self.sr),
                biquad(Shape::Peak, v[2], v[3], v[4], self.sr),
                biquad(Shape::High, v[5], v[6], 0.707, self.sr),
            ];
            for (c, state) in bands.iter().zip(&mut self.state) {
                filter(c, &mut l[at..at + n], &mut state[0]);
                filter(c, &mut r[at..at + n], &mut state[1]);
            }
            at += n;
        }
    }

    fn reset(&mut self) {
        self.state = Default::default();
    }
}

#[test]
fn shelf_and_peak_gains() {
    // Response at 0 Hz and at the Nyquist frequency.
    let at = |c: [f32; 5], s: f32| (c[0] + s * c[1] + c[2]) / (1.0 + s * c[3] + c[4]);
    let near = |a: f32, gain: f32| (20.0 * a.log10() - gain).abs() < 0.05;
    let low = biquad(Shape::Low, 200.0, 6.0, 1.0, 48000.0);
    assert!(near(at(low, 1.0), 6.0) && near(at(low, -1.0), 0.0));
    let high = biquad(Shape::High, 5000.0, -9.0, 1.0, 48000.0);
    assert!(near(at(high, 1.0), 0.0) && near(at(high, -1.0), -9.0));
    let peak = biquad(Shape::Peak, 1000.0, 12.0, 1.0, 48000.0);
    assert!(near(at(peak, 1.0), 0.0) && near(at(peak, -1.0), 0.0));
}
