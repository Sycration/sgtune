//! The notches of the Allpass Phaser, and the sweep of its centre frequency.

use crate::graph::{Graph, Handle, Look, View, gain_pos, hz_at, hz_pos, wave};
use std::f32::consts::PI;

const SR: f32 = 48000.0;
const STAGES: [usize; 4] = [4, 6, 8, 12];
/// The length of the time axis in seconds.
const AXIS: f32 = 4.0;
/// The length of a cycle in beats for the choices of `Sync`; 0 is free.
const BEATS: [f32; 6] = [0.0, 16.0, 8.0, 4.0, 2.0, 1.0];

pub const GRAPHS: &[Graph] = &[
    Graph::new("", response, &[
        // The first maximum, where the chain has turned the phase by a whole cycle. The centre
        // goes from 100 Hz to 5 kHz, which is ln(50) of the axis. The height at this point is
        // changed by the feedback, from -2 to +20 dB, in an axis of 50 dB.
        Handle::new(Some("phaser.center"), Some("phaser.feedback"), |v| (peak(v), response(v, peak(v))))
            .span(0.566, 0.45),
    ])
    .look(Look::Area)
    .now(|_, l, line| l.get(1).into_iter().for_each(|hz| line(hz_pos(hz)))),
    Graph::new("", sweep, &[
        // The first maximum. The span of the rate is the slope at 0.5 Hz, and the position is
        // the reciprocal of the rate. The depth is 2.5 octaves of the axis ln(1000) at most.
        Handle::new(Some("lfo.rate"), Some("phaser.depth"), |v| {
            (0.25 / (rate(v) * AXIS), hz_pos(v.get("phaser.center") * (2.5 * v.get("phaser.depth")).exp2()))
        })
        .span(-0.75, 0.2509 * 2.5),
        Handle::new(None, Some("phaser.center"), |v| (0.5 / (rate(v) * AXIS), hz_pos(v.get("phaser.center")))).span(1.0, 0.566),
    ])
    .now(|v, l, line| l.cycle(0, rate(v) * AXIS).into_iter().for_each(line)),
];

/// The frequency, in Hz, at which one stage turns the phase by `angle` for a corner at `center`.
fn at_phase(center: f32, angle: f32) -> f32 {
    let t = (PI * center / SR).tan() * angle.tan();
    t.atan() * SR / PI
}

/// The position where the phase of the whole chain is a full turn.
fn peak(v: &View) -> f32 {
    let n = STAGES[(v.get("phaser.stages") as usize).min(3)] as f32;
    hz_pos(at_phase(v.get("phaser.center"), PI / n))
}

/// The gain at the centre of the sweep. Each stage is an allpass whose phase is
/// `-2 atan(tan(pi f / sr) / tan(pi fc / sr))`. The feedback goes through one frame of delay,
/// so that the chain `C` has the response `C / (1 - fb C z^-1)`; its high-pass and saturator
/// are not drawn.
fn response(v: &View, x: f32) -> f32 {
    let n = STAGES[(v.get("phaser.stages") as usize).min(3)] as f32;
    let (center, fb, mix) = (v.get("phaser.center"), v.get("phaser.feedback"), v.get("phaser.mix"));
    let hz = hz_at(x);
    let stage = -2.0 * ((PI * hz / SR).tan() / (PI * center / SR).tan()).atan();
    let theta = n * stage;
    let omega = 2.0 * PI * hz / SR;
    let (dr, di) = (1.0 - fb * (theta - omega).cos(), -fb * (theta - omega).sin());
    let norm = (dr * dr + di * di).max(1e-9);
    // G = C / D.
    let (gr, gi) = ((theta.cos() * dr + theta.sin() * di) / norm, (theta.sin() * dr - theta.cos() * di) / norm);
    let (hr, hi) = (1.0 - mix + mix * gr, mix * gi);
    gain_pos((hr * hr + hi * hi).sqrt(), 0.6, 50.0)
}

/// The rate in Hz, at an assumed 120 bpm for the synced values.
fn rate(v: &View) -> f32 {
    match v.get("lfo.sync") as usize {
        0 => v.get("lfo.rate"),
        s => 2.0 / BEATS[s.min(5)],
    }
}

/// The corner frequency over time: `Center * 2^(2.5 depth lfo)`. Only the left LFO is drawn.
fn sweep(v: &View, x: f32) -> f32 {
    let ph = rate(v) * AXIS * x;
    let lfo = if v.get("lfo.shape") < 0.5 { wave(0, ph) } else { 1.0 - 4.0 * ((ph + 0.25).rem_euclid(1.0) - 0.5).abs() };
    hz_pos(v.get("phaser.center") * (2.5 * v.get("phaser.depth") * lfo).exp2())
}
