//! The Stereo Width Shaper: the gain of the side signal over frequency.

use crate::graph::{Graph, Handle, Look, View, hz_at, hz_pos};

pub const GRAPHS: &[Graph] = &[Graph::new("", side, &[
    Handle::new(None, Some("width.width"), |v| (0.8, side(v, 0.8))).span(1.0, 2.0 * UNIT),
    // The gain of the low end falls by the whole share of the width when the bass is mono.
    Handle::new(None, Some("bass.bass_mono"), |v| (0.04, side(v, 0.04))).span(1.0, -UNIT),
    // The range of 40 Hz to 400 Hz is 0.333 of the axis.
    Handle::new(Some("bass.crossover"), None, |v| {
        let x = hz_pos(v.get("bass.crossover"));
        (x, side(v, x))
    })
    .span(0.333, 1.0),
])
.look(Look::Area)];

/// The height of a side gain of 1.
const UNIT: f32 = 0.84 / 2.2;

/// The level of the side signal for an input whose side signal is as loud as its mid signal.
/// The width scales the side. The widener adds a decorrelated copy of the mid above 250 Hz with
/// 0.7 times its amount, and is summed in power with the side. The mono bass then removes the
/// low-passed part of the sum, with a 12 dB filter of the Butterworth type.
fn side(v: &View, x: f32) -> f32 {
    let hz = hz_at(x);
    let w = hz / v.get("bass.crossover");
    let low = 1.0 / (1.0 + w.powi(4)).sqrt();
    let high = 1.0 / (1.0 + (250.0 / hz).powi(2)).sqrt();
    let widen = 0.7 * v.get("width.widener") * high;
    let level = (v.get("width.width").powi(2) + widen * widen).sqrt() * (1.0 - v.get("bass.bass_mono") * low);
    0.08 + UNIT * level
}
