//! The response of the filter of a control signal, see [`crate::fx::detector`].

use crate::fx::detector::active;
use crate::graph::{Graph, Handle, Look, Pass, View, filter_gain, gain_pos, hz_at, hz_pos};

/// The height of 0 dB, and of the whole graph in dB.
pub const ZERO: f32 = 0.85;
pub const RANGE: f32 = 48.0;

pub const GRAPH: Graph = Graph::new("Detector", response, &[
    // The ranges are ln(500) and ln(200) of the axis ln(1000).
    Handle::new(Some("Low Cut"), None, |v| at(v, "Low Cut")).span(0.9, 1.0),
    Handle::new(Some("High Cut"), None, |v| at(v, "High Cut")).span(0.767, 1.0),
])
.look(Look::Area);

fn at(v: &View, name: &str) -> (f32, f32) {
    let x = hz_pos(v.get(name));
    (x, response(v, x))
}

pub fn response(v: &View, x: f32) -> f32 {
    /// The value for a damping of the square root of 2, which is without a resonance.
    const RESO: f32 = 0.0893;
    let (low, high) = (v.get("Low Cut"), v.get("High Cut"));
    let on = active(low, high);
    let gain = |on: bool, pass, cut| if on { filter_gain(pass, cut, RESO, hz_at(x)) } else { 1.0 };
    gain_pos(gain(on.0, Pass::High, low) * gain(on.1, Pass::Low, high), ZERO, RANGE)
}
