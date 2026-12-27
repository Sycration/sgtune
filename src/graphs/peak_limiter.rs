//! The output level of the Peak Limiter over the input level, and over the level of the key.

use crate::graph::{Graph, Handle, View};

/// The range of all axes in dB. The vertical ones go on to `TOP`.
const LOW: f32 = -48.0;
const TOP: f32 = 6.0;

fn height(level: f32) -> f32 {
    (level - LOW) / (TOP - LOW)
}

pub const GRAPHS: &[Graph] = &[
    Graph::new("", transfer, &[
        Handle::new(None, Some("limiter.ceiling"), |v| (1.0, transfer(v, 1.0))).span(1.0, 24.0 / (TOP - LOW)),
        Handle::new(None, Some("limiter.gain"), |v| (0.1, transfer(v, 0.1))).span(1.0, 24.0 / (TOP - LOW)),
    ])
    .act(|v, x| height(LOW * (1.0 - x) + v.get("limiter.gain")), |_, l| Some((0.0, 1.0 - l.input() / LOW)))
    .now(|_, l, line| line(1.0 - l.input() / LOW)),
    Graph::new("Sidechain", |v, x| height((v.get("Threshold") - LOW * (1.0 - x)).min(0.0)), &[
        Handle::new(Some("Threshold"), None, |v| (1.0 - v.get("Threshold") / LOW, height(0.0))),
    ])
    .act(|_, _| height(0.0), |_, l| Some((0.0, 1.0 - l.side()? / LOW)))
    .now(|_, l, line| l.side().into_iter().for_each(|s| line(1.0 - s / LOW))),
];

fn transfer(v: &View, x: f32) -> f32 {
    height((LOW * (1.0 - x) + v.get("limiter.gain")).min(v.get("limiter.ceiling")))
}
