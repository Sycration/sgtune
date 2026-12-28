//! The comb filter of the Stereo Flanger, and the sweep of its first peak.

use crate::fx::flanger::{BEATS, OCTAVES};
use crate::graph::{Graph, Handle, Look, View, gain_pos, hz_at, hz_pos, wave};
use std::f32::consts::TAU;

/// The length of the time axis in seconds.
const AXIS: f32 = 8.0;

pub const GRAPHS: &[Graph] = &[
    Graph::new("", response, &[
        // The first peak. The delay goes from 0.2 to 10 ms, which is ln(50) of the axis ln(1000).
        Handle::new(Some("flanger.delay"), Some("flanger.feedback"), |v| {
            let x = hz_pos(peak(v));
            (x, response(v, x))
        })
        .span(-0.566, 0.45),
    ])
    .look(Look::Area)
    .now(|v, l, line| l.get(1).into_iter().filter(|s| *s > 0.0).for_each(|s| line(hz_pos(first(v) / s)))),
    Graph::new("", sweep, &[
        // The first maximum. The position is the reciprocal of the rate.
        Handle::new(Some("lfo.rate"), Some("flanger.depth"), |v| {
            (0.25 / (rate(v) * AXIS), hz_pos(peak(v) * (OCTAVES * v.get("flanger.depth")).exp2()))
        })
        .span(-0.75, 0.2509),
        Handle::new(None, Some("flanger.delay"), |v| (0.5 / (rate(v) * AXIS), hz_pos(peak(v)))).span(1.0, -0.566),
    ])
    .now(|v, l, line| l.cycle(0, rate(v) * AXIS).into_iter().for_each(line)),
];

/// The first peak of the mix as a multiple of `1 / delay`.
fn first(v: &View) -> f32 {
    if v.get("flanger.polarity") < 0.5 { 1.0 } else { 0.5 }
}

fn peak(v: &View) -> f32 {
    first(v) / v.get("flanger.delay")
}

/// The gain in the middle of the sweep. With the delay `D`, the delayed signal has the response
/// `D / (1 - fb D)`. The filters and the saturator in the feedback are not drawn.
fn response(v: &View, x: f32) -> f32 {
    let (fb, mix) = (v.get("flanger.feedback"), v.get("flanger.mix"));
    let sign = if v.get("flanger.polarity") < 0.5 { 1.0 } else { -1.0 };
    let (sin, cos) = (TAU * hz_at(x) * v.get("flanger.delay")).sin_cos();
    // D = cos - i sin.
    let (dr, di) = (1.0 - fb * cos, fb * sin);
    let norm = dr * dr + di * di;
    let (gr, gi) = ((cos * dr - sin * di) / norm, (-sin * dr - cos * di) / norm);
    let (hr, hi) = (1.0 - mix + mix * sign * gr, mix * sign * gi);
    gain_pos((hr * hr + hi * hi).sqrt(), 0.6, 50.0)
}

/// The rate in Hz, at an assumed 120 bpm for the synced values.
fn rate(v: &View) -> f32 {
    match v.get("lfo.sync") as usize {
        0 => v.get("lfo.rate"),
        s => 2.0 / BEATS[s.min(BEATS.len() - 1)],
    }
}

/// The frequency of the first peak over time. Only the left LFO is drawn.
fn sweep(v: &View, x: f32) -> f32 {
    let lfo = wave(v.get("lfo.shape") as usize, rate(v) * AXIS * x);
    hz_pos(peak(v) * (OCTAVES * v.get("flanger.depth") * lfo).exp2())
}
