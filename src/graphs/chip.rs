//! The wave, the stepped envelope, the arpeggio, the pitch sweep and the vibrato of the Chip
//! Pulse Synth.

use crate::graph::{ADSR, Graph, Handle, Look, View, adsr, adsr_pos, wave};

/// Duty of the four pulse waves, and the semitone offsets of the arpeggios, as in the sound.
const DUTY: [f32; 4] = [0.125, 0.25, 0.5, 0.75];
const ARP: [&[f32]; 5] = [&[0.0], &[0.0, 12.0], &[0.0, 4.0, 7.0], &[0.0, 3.0, 7.0], &[0.0, 7.0]];
const LEVELS: [f32; 4] = [0.0, 16.0, 8.0, 4.0];

pub const GRAPHS: &[Graph] = &[
    Graph::new("Osc", osc, &[
        // The number of cycles is 2 to 8 times 2^octave, so that the handle sits on the axis.
        Handle::new(Some("Octave"), None, |v| (v.norm("Octave"), osc(v, v.norm("Octave")))),
    ])
    .look(Look::Wave),
    Graph::new("Env", envelope, &[
        Handle::new(Some("Attack"), None, |v| (v.norm("Attack") * ADSR[0], 0.94)).span(ADSR[0], 1.0),
        Handle::new(Some("Decay"), Some("Sustain"), |v| {
            (v.norm("Attack") * ADSR[0] + v.norm("Decay") * ADSR[1], quantize(v, v.norm("Sustain")) * 0.94)
        })
        .span(ADSR[1], 0.94),
        Handle::new(Some("Release"), None, |v| {
            (v.norm("Attack") * ADSR[0] + v.norm("Decay") * ADSR[1] + ADSR[2] + v.norm("Release") * ADSR[3], 0.0)
        })
        .span(ADSR[3], 1.0),
    ])
    .now(|v, l, line| {
        if let Some(at) = l.get(0) {
            line(adsr_pos(v.norm("Attack"), v.norm("Decay"), v.norm("Release"), at));
        }
    }),
    Graph::new("Arp", arp, &[
        // The first step ends at 1 / rate; the rate range of 2 to 60 Hz is ln(30) of the axis.
        Handle::new(Some("Rate"), None, |v| (pos(1.0 / v.get("Rate") * 0.999), arp(v, pos(0.5 / v.get("Rate")))))
            .span(-LN_RATE / AXIS, 1.0),
    ])
    .now(|v, l, line| {
        // The pattern is repeated, so that the line stays in the picture.
        let turn = ARP[(v.get("Chord") as usize).min(4)].len() as f32 / v.get("Rate");
        if let Some(t) = l.get(1).filter(|_| v.get("Chord") >= 1.0) {
            line(pos(fold(t, 2.0, turn).max(0.01)));
        }
    }),
    Graph::new("Sweep", sweep, &[
        Handle::new(Some("Time"), None, |v| (pos_sweep(v.get("Time")), 0.5 + v.get("Amount") / 48.0)).span(LN_TIME / SWEEP_AXIS, 1.0),
        Handle::new(None, Some("Amount"), |v| (0.95, 0.5 + v.get("Amount") / 48.0)).span(1.0, 1.0),
    ])
    .now(|_, l, line| l.get(1).into_iter().for_each(|t| line(pos_sweep(t.max(0.005)).min(1.0)))),
    Graph::new("Vibrato", vibrato, &[
        Handle::new(Some("Delay"), Some("Depth"), |v| {
            let (rate, delay) = (v.get("Rate"), v.get("Delay"));
            // The first top of the wave after the fade-in.
            let top = ((rate * (delay + 0.125) - 0.25).ceil() + 0.25) / rate;
            (top / WINDOW, 0.5 + 0.45 * v.get("Depth") / 2.0)
        })
        .span(0.75, 0.45),
    ])
    .now(|v, l, line| {
        if let Some(t) = l.get(1) {
            line(fold(t, WINDOW, 1.0 / v.get("Rate")) / WINDOW);
        }
    }),
];

/// A time after the end of the picture is moved back by whole periods.
fn fold(t: f32, end: f32, period: f32) -> f32 {
    if t < end { t } else { t - ((t - end) / period + 1.0).floor() * period }
}

/// A natural logarithm of the ratios of the ranges and of the axes.
const LN_RATE: f32 = 3.401;
const LN_TIME: f32 = 5.298;
const AXIS: f32 = 5.298;
const SWEEP_AXIS: f32 = 6.908;
const WINDOW: f32 = 2.0;

/// The wave over a few cycles; the number of cycles follows the octave. The noise waves show
/// the 31 clocks of a cycle of the short register, and the first clocks of the long one.
fn osc(v: &View, x: f32) -> f32 {
    let cycles = 2.0 * 2f32.powf(v.get("Octave"));
    let t = x * cycles;
    let kind = v.get("Wave") as usize;
    let y = match kind {
        0..=3 => {
            if t.rem_euclid(1.0) < DUTY[kind] {
                1.0
            } else {
                -1.0
            }
        }
        // Sixteen steps, like a 4-bit triangle channel.
        4 => ((wave(1, t) + 1.0) * 7.5).round() / 7.5 - 1.0,
        _ => {
            let step = (t * 31.0) as u32;
            let mut s: u16 = 0x7fff;
            let short = kind == 6;
            if short {
                s = 1;
            }
            // The register is advanced to the clock; the short one has a period of 31.
            for _ in 0..step % if short { 31 } else { 4000 } {
                s = if short {
                    (s >> 1) | (((s ^ (s >> 2)) & 1) << 4)
                } else {
                    (s >> 1) | (((s ^ (s >> 1)) & 1) << 14)
                };
            }
            if s & 1 == 1 { 1.0 } else { -1.0 }
        }
    };
    0.5 + 0.45 * y
}

fn quantize(v: &View, a: f32) -> f32 {
    let levels = LEVELS[(v.get("Steps") as usize).min(3)];
    if levels > 0.0 { (a * levels).round() / levels } else { a }
}

/// The envelope, quantized in the same way as in the sound.
fn envelope(v: &View, x: f32) -> f32 {
    let level = adsr(v.norm("Attack"), v.norm("Decay"), v.norm("Sustain"), v.norm("Release"), x) / 0.94;
    quantize(v, level) * 0.94
}

/// A logarithmic time axis from 10 ms to 2 s.
fn pos(t: f32) -> f32 {
    (t / 0.01).ln() / AXIS
}

/// The semitone offset of the arpeggio, over time. It is 0 in the first step, and rises up to an octave.
fn arp(v: &View, x: f32) -> f32 {
    let t = 0.01 * (x * AXIS).exp();
    let notes = ARP[(v.get("Chord") as usize).min(4)];
    let note = notes[(t * v.get("Rate")) as usize % notes.len()];
    0.1 + 0.8 * note / 12.0
}

fn pos_sweep(t: f32) -> f32 {
    (t / 0.005).ln() / SWEEP_AXIS
}

/// The pitch offset of the sweep, in the range of -24 to 24 semitones, on a logarithmic time
/// axis from 5 ms to 5 s.
fn sweep(v: &View, x: f32) -> f32 {
    let t = 0.005 * (x * SWEEP_AXIS).exp();
    0.5 + 0.5 * v.get("Amount") / 24.0 * (t / v.get("Time")).min(1.0)
}

/// The pitch of the vibrato over 2 s: the depth grows over 125 ms after the delay.
fn vibrato(v: &View, x: f32) -> f32 {
    let t = x * WINDOW;
    let fade = ((t - v.get("Delay")) * 8.0).clamp(0.0, 1.0);
    0.5 + 0.45 * (std::f32::consts::TAU * v.get("Rate") * t).sin() * v.get("Depth") / 2.0 * fade
}
