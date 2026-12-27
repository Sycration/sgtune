//! Spectrum Analyzer: a display of the frequencies at its place in the chain.
//!
//! The signal is not changed. The parameters are only used by the display, which is drawn in
//! `src/ui/spectrum.rs` with the samples from [`Shared::watch`](crate::engine::Shared::watch).

use super::{Ctx, Effect, FxInfo};
use crate::params::{Curve::*, Defs, Unit, choice, p};

const PARAMS: Defs = &[
    choice("Display", "View", &["Spectrum", "Spectrogram", "Both"], 0),
    choice("Display", "Channels", &["Mix", "Left/Right", "Mid/Side"], 0),
    choice("Display", "Peaks", &["Off", "Falling", "Held"], 1),
    p("Display", "Gain", -24.0, 48.0, 0.0, Lin, Unit::Db),
    p("Display", "Range", 24.0, 120.0, 72.0, Lin, Unit::Db),
    choice("Analysis", "FFT Size", &["1024", "2048", "4096", "8192", "16384", "32768"], 3),
    choice("Analysis", "Window", &["Hann", "Hamming", "Blackman-Harris", "Flat Top", "Rectangular"], 0),
    p("Analysis", "Reaction", 0.0, 2.0, 0.1, Cube, Unit::Sec),
    p("Analysis", "Tilt", 0.0, 6.0, 3.0, Lin, Unit::Db),
];

pub static INFO: FxInfo = FxInfo {
    name: "Spectrum Analyzer",
    keyed: false,
    reductions: 0,
    params: PARAMS,
    presets: &[
        ("Spectrum", &[]),
        ("Spectrogram", &[("display.view", 1.0), ("analysis.reaction", 0.0)]),
        ("Left and Right", &[("display.channels", 1.0)]),
        ("Mix Balance", &[("analysis.reaction", 1.5), ("analysis.fft_size", 4.0), ("display.peaks", 0.0)]),
        ("Fine Tuning", &[
            ("analysis.fft_size", 5.0), ("analysis.window", 2.0), ("analysis.tilt", 0.0), ("display.range", 96.0),
        ]),
    ],
    graphs: &[],
    make: |_| Box::new(Spectrum),
};

struct Spectrum;

impl Effect for Spectrum {
    fn set_params(&mut self, _: &[f32], _: bool) {}
    fn process(&mut self, _: &mut [f32], _: &mut [f32], _: &Ctx) {}
    fn reset(&mut self) {}
}
