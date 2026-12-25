//! The spectrum of the carrier of the Ring Modulator: its harmonics on a frequency axis.

use crate::graph::{Graph, Handle, Look, View, hz_pos};

pub const GRAPHS: &[Graph] = &[Graph::new("", spectrum, &[
    // The range of 20 Hz to 5 kHz is 0.799 of the axis.
    Handle::new(Some("carrier.freq"), None, |v| {
        let x = hz_pos(v.get("carrier.freq"));
        (x, spectrum(v, x))
    })
    .span(0.799, 1.0),
    // The edge of the range of the wobble, at half of the height there. Its whole range is two
    // octaves up, which is 0.2 of the axis.
    Handle::new(Some("motion.wobble"), None, |v| {
        let x = hz_pos(v.get("carrier.freq")) + half_width(v);
        (x, 0.5 * spectrum(v, x - 1e-4))
    })
    .span(0.2, 1.0),
])
.look(Look::Area)];

/// The width of a dot of the graph, as a part of the axis (the graph has 2 dots for each cell).
const DOT: f32 = 1.0 / 54.0;

/// The half width on the axis of the range of the carrier frequency, which is moved by the
/// wobble up and down by that many semitones. The axis has a length of ln(1000).
fn half_width(v: &View) -> f32 {
    v.get("motion.wobble") / 12.0 * std::f32::consts::LN_2 / 6.9078
}

/// The harmonics, as spikes of one dot, with their level in dB (40 dB are the height). The sine
/// has one, the triangle odd ones with 1/n^2, the square odd ones with 1/n and the saw all with
/// 1/n. A wobble spreads each over its range, with a lower height by the power per dot. The
/// two channels are detuned by 100 cents at most, which is less than a dot, and is not drawn.
fn spectrum(v: &View, x: f32) -> f32 {
    let (freq, kind) = (v.get("carrier.freq"), v.get("carrier.wave") as usize);
    let half = half_width(v);
    let spread = 10.0 * (2.0 * half / DOT).max(1.0).log10();
    let mut best = 0.0f32;
    for n in 1..=100u32 {
        let pos = hz_pos(freq * n as f32);
        if pos > 1.0 + half {
            break;
        }
        let amp = match kind {
            0 => if n == 1 { 1.0 } else { 0.0 },
            1 => if n % 2 == 1 { 1.0 / (n * n) as f32 } else { 0.0 },
            2 => if n % 2 == 1 { 1.0 / n as f32 } else { 0.0 },
            _ => 1.0 / n as f32,
        };
        if amp == 0.0 {
            continue;
        }
        let top = 0.92 + (20.0 * amp.log10() - spread) / 40.0;
        let d = ((x - pos).abs() - half).max(0.0);
        best = best.max(top * (1.0 - d / DOT).max(0.0));
    }
    best
}
