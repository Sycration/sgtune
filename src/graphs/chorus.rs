//! The movement of the delay of the Stereo Chorus over time, and the delays of its copies.

use crate::graph::{Graph, Handle, Look, View, wave};

/// The length of the time axis in seconds.
const AXIS: f32 = 4.0;

pub const GRAPHS: &[Graph] = &[
    Graph::new("", movement, &[
        // The first maximum. The rate goes from 0.05 to 8 Hz, exponentially; the span is the
        // slope at a rate of 0.6 Hz, and the position is the reciprocal of the rate.
        Handle::new(Some("chorus.rate"), Some("chorus.depth"), |v| {
            (0.25 / (v.get("chorus.rate") * AXIS), 0.5 + 0.45 * v.get("chorus.depth"))
        })
        .span(-0.5, 0.45),
    ])
    .now(|v, l, line| l.cycle(0, v.get("chorus.rate") * AXIS).into_iter().for_each(line)),
    Graph::new("Chorus", copies, &[
        // The middle copy. The delay is exponential in 1 to 30 ms; the span is the slope at 9 ms.
        Handle::new(Some("Delay"), None, |v| (1.31 * v.get("Delay") / DELAYS, 0.95)).span(0.5, 1.0),
        // The repeat that goes through the feedback twice; its height has the sign of the feedback.
        Handle::new(Some("Delay"), Some("Feedback"), |v| {
            let x = 2.62 * v.get("Delay") / DELAYS;
            (x, copies(v, x))
        })
        .span(1.0, 0.26),
    ])
    .look(Look::Wave),
];

/// The length of the axis of the delay in seconds.
const DELAYS: f32 = 0.08;

/// The delays of the copies, as blocks that cover the range of their movement, and the repeats
/// of the feedback, whose heights are `0.324 feedback` of the first ones (`0.45 * 0.72 * 0.45`
/// of the sum, as in the audio code). Only the second pass is drawn.
fn copies(v: &View, x: f32) -> f32 {
    let (base, depth, fb) = (v.get("Delay"), v.get("Depth"), v.get("Feedback"));
    let half = (base * depth * 0.9 / DELAYS).max(0.006);
    let block = |at: f32, w: f32| ((w - (x - at).abs()) / 0.006).clamp(0.0, 1.0);
    let at = |k: usize| base * (1.0 + 0.31 * k as f32) / DELAYS;
    let first = (0..3).map(|k| block(at(k), half)).fold(0.0, f32::max);
    let second = (0..3)
        .flat_map(|a| (0..3).map(move |b| (a, b)))
        .map(|(a, b)| block(at(a) + at(b), 2.0 * half))
        .fold(0.0, f32::max);
    0.5 + 0.45 * (first + 0.324 * fb * second).clamp(-1.0, 1.0)
}

/// The sine of the first copy of the left side, scaled by the depth. The size of the swing in
/// seconds also depends on the delay, which is not drawn.
fn movement(v: &View, x: f32) -> f32 {
    0.5 + 0.45 * v.get("chorus.depth") * wave(0, v.get("chorus.rate") * AXIS * x)
}
