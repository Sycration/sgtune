//! The bands of the Channel Vocoder for the carrier, on a frequency axis.

use crate::fx::vocoder::{centre, damping};
use crate::graph::{Graph, Handle, Look, View, hz_at, hz_pos};

pub const GRAPHS: &[Graph] = &[Graph::new("", bands, &[
    // The ranges of 40 Hz to 600 Hz and of 2 kHz to 14 kHz are 0.392 and 0.282 of the axis.
    Handle::new(Some("bands.low"), None, |v| (hz_pos(v.get("bands.low")) + shift(v), 0.9)).span(0.392, 1.0),
    Handle::new(Some("bands.high"), None, |v| (hz_pos(v.get("bands.high")) + shift(v), 0.9)).span(0.282, 1.0),
    // Two octaves are 0.2 of the axis.
    Handle::new(Some("bands.formant"), Some("bands.width"), |v| {
        let middle = (hz_pos(v.get("bands.low")) + hz_pos(v.get("bands.high"))) * 0.5;
        (middle + shift(v), 0.1 + 0.7 * v.norm("bands.width"))
    })
    .span(0.2, 0.7),
])
.look(Look::Area)];

fn shift(v: &View) -> f32 {
    v.get("bands.formant") / 12.0 * std::f32::consts::LN_2 / 6.9078
}

/// The level of the nearest band over 48 dB.
fn bands(v: &View, x: f32) -> f32 {
    let (low, high) = (v.get("bands.low"), v.get("bands.high"));
    let n = v.get("bands.count") as usize;
    let k = damping(n, low, high, v.get("bands.width"));
    let hz = hz_at(x - shift(v));
    let level = |i: usize| {
        let w = hz / centre(i, n, low, high);
        // The power of one filter is the gain of two.
        1.0 / (1.0 + ((w - 1.0 / w) / k).powi(2))
    };
    let best = (0..n).map(level).fold(1e-6f32, f32::max);
    0.9 + 20.0 * best.log10() / 48.0
}
