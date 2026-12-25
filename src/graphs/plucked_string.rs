//! The string with the pick position, the spectrum of the pluck, the decay of the harmonics and
//! the response of the body of the KS Plucked String.

use crate::graph::{Graph, Handle, Look, View, gain_pos};

/// The pitch of the drawings, as at the reference of the damping in the sound.
const HZ: f32 = 220.0;
const SR: f32 = 48000.0;
/// Number of harmonics in the spectrum of the pluck and in the decay.
const PLUCK_BARS: u16 = 12;
const DECAY_BARS: u16 = 16;

pub const GRAPHS: &[Graph] = &[
    Graph::new("Pluck", string, &[
        // The pick position runs from 0.02 to 0.5 of the string.
        Handle::new(Some("Position"), None, |v| {
            let p = pick(v);
            (p, string(v, p))
        })
        .span(0.48, 1.0),
    ]),
    Graph::new("Pluck", pluck_spectrum, &[
        // At the seventh harmonic, the level changes by about 9 dB over the range.
        Handle::new(None, Some("Hardness"), |v| {
            let x = 6.5 / PLUCK_BARS as f32;
            (x, pluck_spectrum(v, x))
        })
        .span(1.0, 0.25),
    ])
    .look(Look::Bars(PLUCK_BARS)),
    Graph::new("String", decay, &[
        Handle::new(None, Some("Decay"), |v| {
            let x = 0.5 / DECAY_BARS as f32;
            (x, decay(v, x))
        })
        .span(1.0, 0.767),
        Handle::new(None, Some("Damping"), |v| {
            let x = 8.5 / DECAY_BARS as f32;
            (x, decay(v, x))
        })
        .span(1.0, -0.6),
    ])
    .look(Look::Bars(DECAY_BARS)),
    Graph::new("Body", body, &[
        // Size moves the three resonances; its range of 0.5 to 2 is 0.2 of the axis.
        Handle::new(Some("Size"), None, |v| {
            let x = body_pos(105.0 * v.get("Size"));
            (x, body(v, x))
        })
        .span(0.2, 1.0),
        // At the end of the axis, the level falls by 6 dB at most, which is 0.43 of the height.
        Handle::new(None, Some("Amount"), |v| (0.97, body(v, 0.97))).span(1.0, -0.43),
    ]),
];

/// The pick position as a fraction of the string.
fn pick(v: &View) -> f32 {
    0.02 + 0.48 * v.get("Position")
}

/// The initial shape of the string: a triangle with its peak at the pick. The corner is rounded
/// by a soft pick, like the lowpass that smooths the excitation in the sound. The scrape is shown
/// as a fixed roughness. The widths are not those of the sound, only the order is.
fn string(v: &View, x: f32) -> f32 {
    let p = pick(v);
    let r = 0.02 + 0.14 * (1.0 - v.get("Hardness"));
    let (a, b) = (x / p, (1.0 - x) / (1.0 - p));
    let m = a.min(b);
    let smooth = m - r * ((-(a - m) / r).exp() + (-(b - m) / r).exp()).ln();
    let rough = v.get("Scrape") * 0.05 * ((x * 90.0).sin() + (x * 41.0 + 1.0).sin());
    (smooth * 0.9 + rough * x * (1.0 - x) * 4.0).clamp(0.0, 1.0)
}

/// The levels of the harmonics in the pluck: the comb of the pick position, the two lowpasses
/// of the hardness, and a mix of the sawtooth and the noise of the scrape.
fn pluck_spectrum(v: &View, x: f32) -> f32 {
    let n = (x * PLUCK_BARS as f32).floor() + 1.0;
    let (hard, scrape) = (v.get("Hardness"), v.get("Scrape"));
    let comb = (std::f32::consts::PI * n * pick(v)).sin().abs();
    let cutoff = (HZ * 2.0 + 200.0 * 80f32.powf(hard)).min(18000.0);
    let lowpass = 1.0 / (1.0 + (n * HZ / cutoff).powi(2));
    // The noise is flat; its level is relative to the first harmonic of the sawtooth.
    let saw = (1.0 - scrape) * 0.64 / n;
    let noise = (0.25 + scrape) * 0.3;
    let gain = comb * lowpass * saw.hypot(noise);
    gain_pos(gain * 1.5, 1.0, 40.0)
}

/// The time in which a harmonic falls by 60 dB, from the decay of the fundamental and the
/// lowpass in the loop, on a logarithmic axis from 20 ms to 20 s. The dispersion of the
/// stiffness and the detuning of the two strings are not drawn.
fn decay(v: &View, x: f32) -> f32 {
    // Every fourth harmonic is shown: 1, 5, 9, ...
    let n = (x * DECAY_BARS as f32).floor() * 4.0 + 1.0;
    let (t60, damp) = (v.get("Decay"), v.get("Damping"));
    let b = (damp * damp * 0.75).clamp(0.0, 0.85);
    let lp = |w: f32| (1.0 - b) / (1.0 - 2.0 * b * w.cos() + b * b).sqrt();
    let w1 = std::f32::consts::TAU * HZ / SR;
    let extra = HZ * (lp(w1) / lp(w1 * n)).log10() / 3.0;
    let t = 1.0 / (1.0 / t60 + extra.max(0.0));
    (t / 0.02).ln() / 1000f32.ln()
}

/// The position on the axis of the body, from 50 Hz to 1 kHz.
fn body_pos(hz: f32) -> f32 {
    (hz / 50.0).ln() / 20f32.ln()
}

/// The response of the body: the dry signal and the sum of three resonances, with their phases.
fn body(v: &View, x: f32) -> f32 {
    let hz = 50.0 * 20f32.powf(x);
    let (amount, size) = (v.get("Amount") * 0.55, v.get("Size"));
    let (mut re, mut im) = (0.0, 0.0);
    for (f, q) in [(105.0, 0.75f32), (215.0, 0.8), (430.0, 0.7)] {
        // H = jw / (1 - w^2 + k jw), with w = hz / f0.
        let (w, k) = (hz / (f * size), 2.0 - 1.96 * q.sqrt());
        let (a, b) = (1.0 - w * w, k * w);
        let n = a * a + b * b;
        re += k * w * w / n;
        im += w * a / n;
    }
    let (re, im) = (1.0 - amount * 0.5 + amount * 0.6 * re, amount * 0.6 * im);
    gain_pos((re * re + im * im).sqrt(), 0.55, 14.0)
}
