//! The decay of the FDN Reverb over time, and the decay time at each frequency.

use crate::graph::{Graph, Handle, Look, hz_at, hz_pos};

/// The time axis is logarithmic from 10 ms; its length in natural logarithms (15 s).
const SPAN: f32 = 7.313;
/// The mean length of the delay lines in seconds at full size.
const LINE: f32 = 0.04558;

pub const GRAPHS: &[Graph] = &[
    Graph::new("Room", level, &[
        // The point at -30 dB. The decay goes from 0.2 s to 12 s, which is ln(60) of the axis.
        Handle::new(Some("Decay"), None, |v| (time_pos(v.get("Predelay") + v.get("Decay") * 0.5), 0.475))
            .span(4.094 / SPAN, 1.0),
        // The start of the tail. Below 10 ms the position stays at the edge.
        Handle::new(Some("Predelay"), None, |v| (time_pos(v.get("Predelay")), 0.95)).span(2.485 / SPAN, 1.0),
    ])
    .look(Look::Area),
    Graph::new("Room", reverb_time, &[
        // The decay time at low frequencies; 0.2 s to 12 s on the logarithmic axis from 0.1 s to 20 s.
        Handle::new(None, Some("Decay"), |v| (hz_pos(300.0), reverb_time(v, hz_pos(300.0)))).span(1.0, 0.75),
        Handle::new(Some("Tone"), None, |v| (hz_pos(v.get("Tone")), reverb_time(v, hz_pos(v.get("Tone")))))
            .span(0.4337, 1.0),
    ])
    .look(Look::Area),
];

/// The position of a time on the logarithmic axis.
fn time_pos(t: f32) -> f32 {
    (t.max(0.01) / 0.01).ln() / SPAN
}

/// The level in dB, as height, from the end of the predelay on: a straight fall to -60 dB after
/// the decay time.
fn level(v: &crate::graph::View, x: f32) -> f32 {
    let t = 0.01 * (x * SPAN).exp();
    let since = t - v.get("Predelay");
    if since < 0.0 { 0.0 } else { 0.95 * (1.0 - since / v.get("Decay")).max(0.0) }
}

/// The time for a fall of 60 dB at a frequency. A pass through a line has the gain that gives
/// the decay time, times that of the damping and low cut (one-pole magnitudes). The result is
/// drawn on a logarithmic axis from 0.1 s to 20 s.
fn reverb_time(v: &crate::graph::View, x: f32) -> f32 {
    let hz = hz_at(x);
    let (decay, tone) = (v.get("Decay"), v.get("Tone"));
    let line = LINE * v.get("Size");
    let low = (hz / 90.0).powi(2);
    let power = 1.0 / (1.0 + (hz / tone).powi(2)) * low / (1.0 + low);
    // Loss in decades of amplitude per pass.
    let extra = -0.5 * power.max(1e-9).log10();
    let time = 3.0 * line / (3.0 * line / decay + extra);
    ((time / 0.1).ln() / 200f32.ln()).clamp(0.0, 1.0)
}
