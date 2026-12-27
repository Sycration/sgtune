//! The Tremolo Auto-Panner: the gain of the left and of the right channel over two cycles.

use crate::dsp::sin1;
use crate::graph::{Graph, Handle, View};

pub const GRAPHS: &[Graph] = &[
    Graph::new("", left, &[
        Handle::new(None, Some("shape.depth"), |v| trough(v, 0.0, false)).span(1.0, -0.9),
    ])
    .now(|_, l, line| l.cycle(0, 2.0).into_iter().for_each(line)),
    Graph::new("", right, &[
        // The shift of 180 degrees moves the right channel by a quarter of the picture.
        Handle::new(Some("stereo.spread"), None, |v| trough(v, v.get("stereo.spread") / 360.0, true)).span(-0.25, 1.0),
    ])
    .now(|_, l, line| l.cycle(0, 2.0).into_iter().for_each(line)),
];

/// The length of one cycle in beats for each note division; the first, free, is unused.
const BEATS: [f32; 10] = [0.0, 4.0, 2.0, 1.0, 0.5, 0.25, 1.5, 0.75, 1.0 / 3.0, 1.0 / 6.0];

/// The waves of the audio code, from 0 to 1 over a cycle.
fn wave(kind: usize, ph: f32) -> f32 {
    let ph = ph - ph.floor();
    match kind {
        0 => 0.5 + 0.5 * sin1(ph - 0.25),
        1 => 1.0 - (2.0 * ph - 1.0).abs(),
        2 => (ph < 0.5) as u8 as f32,
        3 => 1.0 - ph,
        _ => ph,
    }
}

/// The wave after the one-pole smoothing, for a phase in cycles. The output of a one-pole filter
/// is a mean of the past input with exponentially falling weights, which is taken here at
/// steps of half a time constant. The cutoff follows the rate as in the audio code; for a
/// division of the tempo, 120 BPM is assumed.
fn smoothed(v: &View, ph: f32) -> f32 {
    let sync = (v.get("rate.sync") as usize).min(BEATS.len() - 1);
    let hz = if sync == 0 { v.get("rate.rate") } else { 2.0 / BEATS[sync] }.min(40.0);
    let round = 1.0 - v.get("shape.smooth");
    let cutoff = (hz * (2.5 + 400.0 * round * round * round)).min(300.0);
    // The time constant in cycles.
    let tau = hz / (std::f32::consts::TAU * cutoff);
    let kind = v.get("shape.wave") as usize;
    let (mut sum, mut weight) = (0.0, 0.0);
    for k in 0..14 {
        let w = (-0.5 * k as f32).exp();
        sum += w * wave(kind, ph - 0.5 * tau * k as f32);
        weight += w;
    }
    sum / weight
}

/// The gain of a channel at a position, which has two cycles. `shift` is the lead of the
/// right channel in cycles.
fn gain(v: &View, x: f32, shift: f32, right: bool) -> f32 {
    let a = smoothed(v, 2.0 * x + shift);
    let depth = v.get("shape.depth");
    let g = if v.get("stereo.mode") >= 0.5 {
        let moved = depth * (2.0 * a - 1.0);
        sin1(0.25 + 0.25 * if right { (-moved).max(0.0) } else { moved.max(0.0) })
    } else {
        1.0 - depth * (1.0 - a)
    };
    0.04 + 0.92 * g
}

fn left(v: &View, x: f32) -> f32 {
    gain(v, x, 0.0, false)
}

fn right(v: &View, x: f32) -> f32 {
    gain(v, x, v.get("stereo.spread") / 360.0, true)
}

/// The lowest point of the curve of a channel in the middle half of the picture.
fn trough(v: &View, shift: f32, right: bool) -> (f32, f32) {
    (0..32)
        .map(|i| 0.25 + 0.5 * i as f32 / 32.0)
        .map(|x| (x, gain(v, x, shift, right)))
        .fold((0.5, f32::MAX), |best, p| if p.1 < best.1 - 1e-4 { p } else { best })
}
