//! Oscilloscope / Vectorscope: a display of the signal at its place in the chain.
//!
//! The signal is not changed. The parameters are only used by the display, which is drawn in
//! `src/ui/scope.rs` with the samples from [`Shared::watch`](crate::engine::Shared::watch).

use super::{Ctx, Effect, FxInfo};
use crate::params::{Curve::*, Defs, Unit, choice, p, secs};

const PARAMS: Defs = &[
    secs("Oscilloscope", "Time", 0.001, 0.5, 0.02),
    choice("Oscilloscope", "Trigger", &["Rising", "Falling", "Off"], 0),
    choice("Oscilloscope", "Channels", &["Split", "Overlay", "Mid/Side"], 0),
    p("Oscilloscope", "Gain", -24.0, 48.0, 6.0, Lin, Unit::Db),
    choice("Vectorscope", "Axes", &["Mid/Side", "Left/Right"], 0),
    p("Vectorscope", "Gain", -24.0, 48.0, 6.0, Lin, Unit::Db),
];

pub static INFO: FxInfo = FxInfo {
    name: "Oscilloscope / Vectorscope",
    keyed: false,
    reductions: 0,
    params: PARAMS,
    presets: &[
        ("Waveform", &[]),
        ("Slow", &[("oscilloscope.time", 0.5), ("oscilloscope.trigger", 2.0)]),
        ("Close-Up", &[("oscilloscope.time", 0.004), ("oscilloscope.channels", 1.0)]),
        ("Mid and Side", &[("oscilloscope.channels", 2.0)]),
    ],
    graphs: &[],
    make: |_| Box::new(Scope),
};

struct Scope;

impl Effect for Scope {
    fn set_params(&mut self, _: &[f32], _: bool) {}
    fn process(&mut self, _: &mut [f32], _: &mut [f32], _: &Ctx) {}
    fn reset(&mut self) {}
}
