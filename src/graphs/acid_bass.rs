//! The oscillator, the response and the sweep of the ladder filter and the amplitude envelope of
//! the Acid Bass Line.

use crate::dsp::{osc, sin1, wrap};
use crate::graph::{ADSR, Graph, Handle, Look, View, adsr, adsr_pos, gain_pos, hz_at, hz_pos};
use std::f32::consts::PI;

/// The time axis of the filter sweep, from 2 ms; its length is ln(2000).
const T0: f32 = 0.002;
const TLEN: f32 = 7.6009;
/// The range of the cutoff in octaves that is covered by the envelope at a depth of 1 (no accent).
/// A depth of 1 moves the height by 0.5017 (5 octaves of the 9.97 of the axis).
const OCTS: f32 = 5.0;

pub const GRAPHS: &[Graph] = &[
    Graph::new("Osc", oscillator, &[
        Handle::new(Some("Width"), Some("Sub"), |v| (v.norm("Width"), 0.08 + 0.84 * v.get("Sub"))).span(1.0, 0.84),
    ])
    .look(Look::Wave),
    Graph::new("Filter", response, &[
        // The range of 40 Hz to 8 kHz is 0.767 of the axis.
        Handle::new(Some("Cutoff"), Some("Reso"), |v| (hz_pos(v.get("Cutoff")), 0.25 + 0.65 * v.get("Reso")))
            .span(0.767, 0.65),
    ])
    .look(Look::Area)
    .now(|_, l, line| l.get(2).into_iter().for_each(|hz| line(hz_pos(hz)))),
    Graph::new("Filter", sweep, &[
        Handle::new(None, Some("Env"), |v| (0.0, sweep_at(v, 0.0))).span(1.0, 0.5017),
        Handle::new(Some("Decay"), None, |v| {
            // The time constant is a quarter of the decay time.
            let x = ((0.25 * v.get("Decay") / T0).ln() / TLEN).clamp(0.0, 1.0);
            (x, sweep(v, x))
        })
        // The decay range of 0.03 to 2.5 s is a factor of 83.
        .span(4.42 / TLEN, 1.0),
    ])
    .now(|v, l, line| {
        if let Some(level) = l.get(1) {
            // The time after which the envelope has fallen to this level.
            let t = -0.25 * v.get("Decay") * level.clamp(1e-6, 1.0).ln();
            line(((t.max(T0) / T0).ln() / TLEN).min(1.0));
        }
    }),
    Graph::new("Amp", amp, &[
        Handle::new(Some("Decay"), Some("Sustain"), |v| (v.norm("Decay") * ADSR[1], v.norm("Sustain") * 0.94))
            .span(ADSR[1], 0.94),
        Handle::new(Some("Release"), None, |v| {
            (v.norm("Decay") * ADSR[1] + ADSR[2] + v.norm("Release") * ADSR[3], 0.0)
        })
        .span(ADSR[3], 1.0),
    ])
    .now(|v, l, line| {
        if let Some(at) = l.get(0) {
            line(adsr_pos(0.0, v.norm("Decay"), v.norm("Release"), at));
        }
    }),
];

/// Two cycles of the oscillator with the sub oscillator, which runs one octave lower, before
/// the filter and without accent. The edges are not band limited.
fn oscillator(v: &View, x: f32) -> f32 {
    let t = wrap(2.0 * x);
    let main = osc(v.get("Wave") as usize, t, 0.0001, v.get("Width"));
    let y = (main + sin1(wrap(x)) * v.get("Sub")) * 0.5;
    0.5 + 0.45 * y.clamp(-1.0, 1.0)
}

/// The magnitude of the four stages with feedback. Each stage is a one-pole filter at the
/// warped cutoff; `reso` is 4 at the point of self-oscillation.
fn ladder(cutoff: f32, reso: f32, hz: f32) -> f32 {
    let sr = 48000.0;
    let w = (PI * (hz / sr).min(0.499)).tan() / (PI * (cutoff / sr).clamp(0.0001, 0.45)).tan();
    // 1 / (1 + jw) to the fourth power, as a complex number.
    let (re, im) = (1.0, w);
    let (r2, i2) = (re * re - im * im, 2.0 * re * im);
    let (r4, i4) = (r2 * r2 - i2 * i2, 2.0 * r2 * i2);
    1.0 / ((r4 + reso).powi(2) + i4 * i4).sqrt().max(0.03)
}

fn response(v: &View, x: f32) -> f32 {
    let gain = ladder(v.get("Cutoff"), v.get("Reso") * 4.0, hz_at(x));
    gain_pos(gain, 0.8, 72.0)
}

/// The height of the cutoff after the time `t` from the start of a note.
fn sweep_at(v: &View, t: f32) -> f32 {
    let level = (-4.0 * t / v.get("Decay")).exp();
    hz_pos(v.get("Cutoff") * (v.get("Env") * OCTS * level).exp2())
}

/// The cutoff over time, from 2 ms to 4 s on a logarithmic axis, without tracking and accent.
fn sweep(v: &View, x: f32) -> f32 {
    sweep_at(v, T0 * (x * TLEN).exp())
}

/// The amplitude: the decay to the sustain and the release, after a quick attack.
fn amp(v: &View, x: f32) -> f32 {
    adsr(0.0, v.norm("Decay"), v.norm("Sustain"), v.norm("Release"), x)
}
