//! The path through the source, the grains, the filter and the envelope of the Granular Cloud
//! Synth.

use crate::adsr_graph;
use crate::graph::{Graph, Handle, Look, Pass, View, filter_gain, gain_pos, hz_at, hz_pos};
use std::f32::consts::PI;

/// The length of each source in samples at 24 kHz.
const LEN: [f32; 6] = [36480.0, 48000.0, 48000.0, 36480.0, 48000.0, 36480.0];
/// The time shown by the path graph, in seconds.
const WINDOW: f32 = 0.5;
/// The start of the logarithmic time axis of the grains in seconds, and the natural logarithm of
/// the ratio of its end (0.6 s) to its start. The ranges of both parameters are parts of the axis.
const T0: f32 = 0.003;
const AXIS: f32 = 5.298;

pub const GRAPHS: &[Graph] = &[
    Graph::new("Source", path, &[
        Handle::new(None, Some("Position"), |v| (0.5, path(v, 0.5))).span(1.0, 1.0),
        // The span is that of the sources with 36480 samples; the others are longer.
        Handle::new(None, Some("Scan"), |v| (0.92, path(v, 0.92))).span(1.0, 0.92 * 4.0 * 24000.0 * WINDOW / 36480.0),
    ]),
    Graph::new("Grain", grains, &[
        // The end of the first grain, and the start of the second. ln(100) = 4.605, ln(60) = 4.094.
        Handle::new(Some("Size"), None, |v| (pos(v.get("Size")), 0.02)).span(4.605 / AXIS, 1.0),
        Handle::new(Some("Density"), None, |v| (pos(1.0 / v.get("Density")), 0.97)).span(-4.094 / AXIS, 1.0),
    ])
    .look(Look::Area),
    Graph::new("Filter", filter, &[
        // The range of 80 Hz to 18 kHz is 0.784 of the axis.
        Handle::new(Some("Cutoff"), Some("Reso"), |v| (hz_pos(v.get("Cutoff")), 0.25 + 0.65 * v.get("Reso")))
            .span(0.784, 0.65),
    ])
    .look(Look::Area),
    adsr_graph!("Env", 0, "Attack", "Decay", "Sustain", "Release"),
];

/// The position in the source during the first 0.5 s of a note, with the scan that moves it.
/// The source is repeated at its end, so that the line starts again at the bottom.
fn path(v: &View, x: f32) -> f32 {
    let len = LEN[(v.get("Source") as usize).min(5)];
    // The source is played at 24 kHz, so that the scan moves `Scan * 24000` samples per second.
    (v.get("Position") + v.get("Scan") * 24000.0 * x * WINDOW / len).rem_euclid(1.0)
}

/// The position of a time on the axis of the grains.
fn pos(t: f32) -> f32 {
    (t / T0).ln() / AXIS
}

/// The shape of the window at a position from 0 to 1.
fn window(shape: usize, x: f32) -> f32 {
    match shape {
        0 => 0.5 - 0.5 * (2.0 * PI * x).cos(),
        1 => (((-18.0 * (x - 0.5) * (x - 0.5)).exp() - 0.0111) / 0.9889).max(0.0),
        2 => 1.0 - (2.0 * x - 1.0).abs(),
        3 => 0.5 - 0.5 * (PI * (x.min(1.0 - x) / 0.2).min(1.0)).cos(),
        // The percussive and the swell window are scaled to a peak of one.
        4 => (((x / 0.04).min(1.0).powi(2) * (-5.0 * x).exp() * ((1.0 - x) / 0.06).min(1.0)) / 0.37).min(1.0),
        _ => {
            let y = 1.0 - x;
            (((y / 0.04).min(1.0).powi(2) * (-5.0 * y).exp() * (x / 0.06).min(1.0)) / 0.37).min(1.0)
        }
    }
}

/// The grains one after the other without the random timing; where they overlap, the highest is
/// shown.
fn grains(v: &View, x: f32) -> f32 {
    let (size, density, shape) = (v.get("Size"), v.get("Density"), (v.get("Window") as usize).min(5));
    let t = T0 * (x * AXIS).exp();
    // The grains that cover the point are those that started within one grain length before it.
    let last = (t * density) as usize;
    let first = ((t - size) * density).max(0.0).ceil() as usize;
    (first..=last).map(|k| window(shape, (t - k as f32 / density) / size)).fold(0.0, f32::max) * 0.9
}

fn filter(v: &View, x: f32) -> f32 {
    gain_pos(filter_gain(Pass::Low, v.get("Cutoff"), v.get("Reso"), hz_at(x)), 0.6, 60.0)
}
