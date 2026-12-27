//! 8-Band Parametric EQ: eight equal bands, each with a choice of shape.
//!
//! The bands are biquads in series. The slopes of the cuts are 12 dB per octave; two bands with
//! the same frequency have 24 dB. `Gain` applies to bells and shelves, and `Q` to all shapes.

use super::eq::{Shape, biquad, filter};
use super::{Control, Ctx, Effect, FxInfo};
use crate::params::{Curve::*, Defs, ParamDef, Unit, choice, p};

pub const BANDS: usize = 8;
/// The parameters of a band: type, frequency, gain and Q.
pub const PER_BAND: usize = 4;

const TYPES: &[&str] = &["Off", "Bell", "Low Shelf", "High Shelf", "Low Cut", "High Cut", "Notch"];

/// The shape for a value of `Type`; `None` is off.
pub fn shape(v: f32) -> Option<Shape> {
    let all = [Shape::Peak, Shape::Low, Shape::High, Shape::LowCut, Shape::HighCut, Shape::Notch];
    (v as usize).checked_sub(1).map(|i| all[i.min(all.len() - 1)])
}

const fn band(group: &'static str, kind: usize, hz: f32, q: f32) -> [ParamDef; PER_BAND] {
    [
        choice(group, "Type", TYPES, kind),
        p(group, "Freq", 20.0, 20000.0, hz, Exp, Unit::Hz),
        p(group, "Gain", -18.0, 18.0, 0.0, Lin, Unit::Db),
        p(group, "Q", 0.1, 18.0, q, Exp, Unit::None),
    ]
}

const PARAMS: Defs = [
    band("Band 1", 2, 60.0, 0.71),
    band("Band 2", 1, 120.0, 1.0),
    band("Band 3", 1, 250.0, 1.0),
    band("Band 4", 1, 600.0, 1.0),
    band("Band 5", 1, 1400.0, 1.0),
    band("Band 6", 1, 3000.0, 1.0),
    band("Band 7", 1, 6500.0, 1.0),
    band("Band 8", 3, 12000.0, 0.71),
]
.as_flattened();

pub static INFO: FxInfo = FxInfo {
    name: "8-Band Parametric EQ",
    keyed: false,
    reductions: 0,
    params: PARAMS,
    presets: &[
        ("Flat", &[]),
        ("Clean Low End", &[
            ("band_1.type", 4.0), ("band_1.freq", 35.0), ("band_2.freq", 80.0), ("band_2.gain", 2.0),
            ("band_3.freq", 280.0), ("band_3.gain", -4.0), ("band_3.q", 1.4),
        ]),
        ("Vocal Presence", &[
            ("band_1.type", 4.0), ("band_1.freq", 90.0), ("band_3.gain", -3.0), ("band_6.gain", 3.0),
            ("band_6.q", 0.8), ("band_7.gain", -2.0), ("band_7.q", 3.0), ("band_8.gain", 3.0),
        ]),
        ("Scooped", &[("band_1.gain", 3.0), ("band_4.gain", -6.0), ("band_4.q", 0.6), ("band_8.gain", 3.0)]),
        ("Small Speaker", &[
            ("band_1.type", 4.0), ("band_1.freq", 140.0), ("band_2.type", 4.0), ("band_2.freq", 220.0),
            ("band_5.gain", 5.0), ("band_7.type", 5.0), ("band_7.freq", 5000.0), ("band_7.q", 0.71),
            ("band_8.type", 5.0), ("band_8.freq", 7500.0),
        ]),
        ("Air", &[("band_8.gain", 5.0), ("band_8.freq", 10000.0), ("band_3.gain", -1.5)]),
    ],
    graphs: crate::graphs::parametric_eq::GRAPHS,
    make: |sr| Box::new(ParametricEq { sr, ctl: Control::new(PARAMS), state: Default::default() }),
};

struct ParametricEq {
    sr: f32,
    ctl: Control,
    /// Two state values per side and band.
    state: [[[f32; 2]; 2]; BANDS],
}

impl Effect for ParametricEq {
    fn set_params(&mut self, v: &[f32], jump: bool) {
        self.ctl.par.set(v, jump);
    }

    fn process(&mut self, l: &mut [f32], r: &mut [f32], _: &Ctx) {
        let mut at = 0;
        while at < l.len() {
            let n = self.ctl.advance(l.len() - at);
            for (v, state) in self.ctl.par.now.chunks(PER_BAND).zip(&mut self.state) {
                let shape = shape(v[0]).filter(|s| !s.has_gain() || v[2] != 0.0);
                let Some(shape) = shape else {
                    // This is also the state of a bell or shelf at 0 dB.
                    *state = Default::default();
                    continue;
                };
                let c = biquad(shape, v[1], v[2], v[3], self.sr);
                filter(&c, &mut l[at..at + n], &mut state[0]);
                filter(&c, &mut r[at..at + n], &mut state[1]);
            }
            at += n;
        }
    }

    fn reset(&mut self) {
        self.state = Default::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fx::{FxKind, Slot};

    /// The level of a sine after the effect, in dB.
    fn level(s: &Slot, hz: f32) -> f32 {
        let mut e = s.build(48000.0);
        let mut l: Vec<f32> = (0..48000).map(|i| crate::dsp::sin1(i as f32 * hz / 48000.0) * 0.1).collect();
        let mut r = l.clone();
        e.process(&mut l, &mut r, &Ctx::new(120.0));
        20.0 * (l[24000..].iter().fold(0.0f32, |a, b| a.max(b.abs())) / 0.1).log10()
    }

    #[test]
    fn bands_have_the_drawn_response() {
        let flat = Slot::new(1, FxKind::ParametricEq, 0);
        assert!(level(&flat, 1000.0).abs() < 1e-3);
        let s = flat.with("band_5.freq", 1000.0).with("band_5.gain", 9.0).with("band_1.type", 4.0);
        let s = s.with("band_1.freq", 200.0).with("band_7.type", 6.0).with("band_7.freq", 5000.0);
        assert!((level(&s, 1000.0) - 9.0).abs() < 0.2);
        assert!(level(&s, 50.0) < -22.0 && level(&s, 5000.0) < -30.0);
        // The graph is made with the same coefficients.
        let v = crate::graph::View { defs: PARAMS, v: &s.values, whole: true };
        for hz in [50.0, 200.0, 1000.0, 3000.0] {
            let drawn = (crate::graphs::parametric_eq::response(&v, crate::graph::hz_pos(hz)) - 0.5) * 44.0;
            assert!((drawn - level(&s, hz)).abs() < 0.3, "{hz}: {drawn}");
        }
    }
}
