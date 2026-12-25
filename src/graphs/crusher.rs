//! One cycle of a 440 Hz sine after the Bit Crusher.

use crate::graph::{Graph, Handle, View};
use std::f32::consts::TAU;

/// The frequency of the drawn sine; the window is one cycle.
const HZ: f32 = 440.0;

pub const GRAPHS: &[Graph] = &[Graph::new("", wave, &[
    // The handle is placed freely in the picture, as its position is not a point of the curve.
    Handle::new(Some("crush.rate"), Some("crush.bits"), |v| (0.1 + 0.8 * v.norm("crush.rate"), 0.1 + 0.8 * v.norm("crush.bits")))
        .span(0.8, 0.8),
])];

/// The sine, held at the sample times and rounded to the steps of the bit depth, as in the
/// audio code, blended with the dry sine by the mix.
fn wave(v: &View, x: f32) -> f32 {
    let (steps, rate) = ((v.get("crush.bits") - 1.0).exp2(), v.get("crush.rate"));
    let t = x / HZ;
    let held = (t * rate).floor() / rate;
    let dry = (TAU * x).sin();
    let crushed = ((TAU * held * HZ).sin() * steps).round() / steps;
    0.5 + 0.45 * (dry + (crushed - dry) * v.get("crush.mix"))
}
