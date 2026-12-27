//! The registers, the envelope, the tone filters, the ensemble and the phaser of the String
//! Machine Ensemble.

use crate::graph::{ADSR, Graph, Handle, Look, Pass, View, adsr, adsr_pos, filter_gain, gain_pos, hz_at, hz_pos};
use std::f32::consts::TAU;

/// The registers as bars. The bars are the level of each register, before the fixed gains.
macro_rules! register {
    ($name:literal, $i:literal) => {
        Handle::new(None, Some($name), |v| (($i as f32 + 0.5) / 4.0, v.norm($name)))
    };
}

pub const GRAPHS: &[Graph] = &[
    Graph::new("Registers", |v, x| v.norm(["Basses", "Cellos", "Violas", "Violins"][((x * 4.0) as usize).min(3)]), &[
        register!("Basses", 0),
        register!("Cellos", 1),
        register!("Violas", 2),
        register!("Violins", 3),
    ])
    .look(Look::Bars(4)),
    Graph::new("Env", |v, x| adsr(v.norm("Attack"), 0.0, 1.0, v.norm("Release"), x), &[
        Handle::new(Some("Attack"), None, |v| (v.norm("Attack") * ADSR[0], 0.94)).span(ADSR[0], 1.0),
        Handle::new(Some("Release"), None, |v| (v.norm("Attack") * ADSR[0] + ADSR[2] + v.norm("Release") * ADSR[3], 0.0))
            .span(ADSR[3], 1.0),
    ])
    .look(Look::Area)
    .now(|v, l, line| {
        if let Some(at) = l.get(0) {
            line(adsr_pos(v.norm("Attack"), 0.0, v.norm("Release"), at));
        }
    }),
    Graph::new("Tone", tone, &[
        // The range of 20 Hz to 1 kHz is 0.566 of the axis, and 800 Hz to 16 kHz is 0.434.
        Handle::new(Some("Low Cut"), None, |v| (hz_pos(v.get("Low Cut")), tone(v, hz_pos(v.get("Low Cut"))))).span(0.566, 1.0),
        Handle::new(Some("High Cut"), None, |v| (hz_pos(v.get("High Cut")), tone(v, hz_pos(v.get("High Cut"))))).span(0.434, 1.0),
    ])
    .look(Look::Area),
    Graph::new("Ensemble", ensemble, &[
        Handle::new(None, Some("Depth"), |v| (0.25 / v.get("Slow") / 3.0, 0.5 + 0.45 * SLOW * v.get("Depth") / REACH)).span(1.0, 0.45 * SLOW / REACH),
    ])
    .now(|v, l, line| l.cycle(1, 3.0 * v.get("Slow")).into_iter().for_each(line)),
    Graph::new("Phaser", sweep, &[
        Handle::new(None, Some("Depth"), |v| (0.125, 0.5 + 0.5 * v.get("Depth"))).span(1.0, 0.5),
    ])
    .now(|_, l, line| l.cycle(2, 2.0).into_iter().for_each(line)),
];

/// The delay swing of the slow LFO, and of the two LFOs at most, in milliseconds.
const SLOW: f32 = 2.2;
const REACH: f32 = 2.2 + 0.7;

/// The filters after the registers, both with 12 dB per octave.
fn tone(v: &View, x: f32) -> f32 {
    let hz = hz_at(x);
    let gain = filter_gain(Pass::High, v.get("Low Cut"), 0.0, hz) * filter_gain(Pass::Low, v.get("High Cut"), 0.0, hz);
    gain_pos(gain, 0.8, 50.0)
}

/// The delay of the first tap of the ensemble over 3 s: the slow LFO and the fast one.
fn ensemble(v: &View, x: f32) -> f32 {
    let t = x * 3.0;
    let d = v.get("Depth");
    let slow = SLOW * d * (TAU * v.get("Slow") * t).sin();
    let fast = 0.35 * 2.0 * d * v.get("Shimmer") * (TAU * v.get("Fast") * t).sin();
    0.5 + 0.45 * (slow + fast) / REACH
}

/// The frequency of the all-pass stages over two turns of the LFO, on a logarithmic scale
/// from 250 Hz to 3.5 kHz.
fn sweep(v: &View, x: f32) -> f32 {
    0.5 + 0.5 * v.get("Depth") * (TAU * 2.0 * x).sin()
}
