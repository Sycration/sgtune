//! The waveshaping curve of the Waveshaper Drive: output over input from -1 to 1.

use crate::dsp::{sin1, tanh};
use crate::graph::{Graph, Handle, View};

pub const GRAPHS: &[Graph] = &[Graph::new("", transfer, &[
    // The handle for the gain is at an input of 0.4, the one for the output at an input of 1.
    Handle::new(None, Some("drive.gain"), |v| (0.7, transfer(v, 0.7))).span(1.0, 0.2),
    Handle::new(None, Some("drive.output"), |v| (1.0, transfer(v, 1.0))).span(1.0, 0.35),
])
.act(|_, x| x, |_, l| {
    // The part of the curve that is reached by the signal.
    let peak = 0.5 * 10f32.powf(l.input() / 20.0).min(1.0);
    Some((0.5 - peak, 0.5 + peak))
})];

/// The curves of the audio code.
fn shape(kind: usize, x: f32) -> f32 {
    match kind {
        0 => tanh(x),
        1 => x.clamp(-0.8, 0.8) * 1.25,
        _ => sin1(x * 0.25),
    }
}

/// The static curve with the output level and the mix; the tone filter is not drawn.
fn transfer(v: &View, x: f32) -> f32 {
    let input = 2.0 * x - 1.0;
    let gain = 10f32.powf(v.get("drive.gain") / 20.0);
    let out = 10f32.powf(v.get("drive.output") / 20.0);
    let wet = shape(v.get("drive.shape") as usize, input * gain) * out;
    0.5 + 0.5 * (input + (wet - input) * v.get("drive.mix"))
}
