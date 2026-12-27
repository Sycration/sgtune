//! Oscillator waves, the filter response, the envelopes and the LFO of the Analog Subtractive.

use crate::{adsr_graph, lfo_graph};
use crate::graph::{Graph, Handle, Look, Pass, View, filter_gain, gain_pos, hz_at, hz_pos, wave};

pub const GRAPHS: &[Graph] = &[
    Graph::new("Osc 1", |v, x| osc(v, x, 0.0), &[
        Handle::new(Some("Width"), Some("Level"), |v| (v.norm("Width"), 0.5 + 0.45 * v.get("Level"))).span(1.0, 0.45),
    ])
    .look(Look::Wave),
    Graph::new("Osc 2", |v, x| osc(v, x, v.get("Semi")), &[
        Handle::new(Some("Semi"), Some("Level"), |v| (v.norm("Semi"), 0.5 + 0.45 * v.get("Level"))).span(1.0, 0.45),
    ])
    .look(Look::Wave),
    Graph::new("Filter", filter, &[
        // The range of 30 Hz to 18 kHz is 0.926 of the axis.
        Handle::new(Some("Cutoff"), Some("Reso"), |v| (hz_pos(v.get("Cutoff")), 0.25 + 0.65 * v.get("Reso")))
            .span(0.926, 0.65),
    ])
    .look(Look::Area)
    .now(|_, l, line| l.get(3).into_iter().for_each(|hz| line(hz_pos(hz)))),
    adsr_graph!("Filter env", 1, "Attack", "Decay", "Sustain", "Release"),
    adsr_graph!("Amp env", 0, "Attack", "Decay", "Sustain", "Release"),
    lfo_graph!("LFO", 2, "Rate", full, [], lfo),
];

/// Two cycles of the oscillator, or more or fewer after a transposition.
fn osc(v: &View, x: f32, semi: f32) -> f32 {
    // The pulse width is only defined for the first oscillator.
    let width = v.find("Width").map_or(0.5, |i| v[i]);
    let t = x * 2.0 * 2f32.powf(semi / 12.0);
    let y = match v.get("Wave") as usize {
        0 => wave(2, t),
        1 => if t.fract() < width { 1.0 } else { -1.0 },
        2 => wave(1, t),
        _ => wave(0, t),
    };
    0.5 + 0.45 * y * v.get("Level")
}

fn filter(v: &View, x: f32) -> f32 {
    let (hz, cut, reso) = (hz_at(x), v.get("Cutoff"), v.get("Reso"));
    let gain = match v.get("Type") as usize {
        0 => filter_gain(Pass::Low, cut, reso, hz) * filter_gain(Pass::Low, cut, 0.0, hz),
        1 => filter_gain(Pass::Low, cut, reso, hz),
        2 => filter_gain(Pass::Band, cut, reso, hz),
        _ => filter_gain(Pass::High, cut, reso, hz),
    };
    gain_pos(gain, 0.6, 60.0)
}

/// The LFO is drawn at its full height, as it has several depths.
fn full(_: &View) -> f32 {
    1.0
}

/// The waves of the LFO. The random values of the last one are examples.
fn lfo(v: &View, t: f32) -> f32 {
    match v.get("Wave") as usize {
        0 => wave(0, t),
        1 => wave(1, t),
        2 => wave(2, t),
        _ => 2.0 * ((t.floor() + 1.0) * 0.618).fract() - 1.0,
    }
}
