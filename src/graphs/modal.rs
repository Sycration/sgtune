//! The mallet and the strike position, the partials of the material, the decay over frequency
//! and the motor of the Modal Mallet Percussion.

use crate::graph::{Graph, Handle, Look, View};
use std::f32::consts::{PI, TAU};
use std::sync::OnceLock;

const MODES: usize = 20;
/// The pitch of the drawing of the partials, middle C, and the sample rate of the sound.
const REF_HZ: f32 = 261.63;
const SR: f32 = 48000.0;

pub const GRAPHS: &[Graph] = &[
    // The shape of the first bar mode, with the strike point on it.
    Graph::new("Mallet", |_, x| (PI * x).sin(), &[
        Handle::new(Some("Position"), None, |v| {
            let p = strike_pos(v.get("Position"));
            (p, (PI * p).sin())
        })
        .span(0.48, 1.0),
    ])
    .look(Look::Area),
    Graph::new("Mallet", pulse, &[
        // The contact time falls by 0.89 of the axis from the softest to the hardest mallet.
        Handle::new(Some("Hardness"), None, |v| (contact(v.get("Hardness")) / PULSE_AXIS, 0.0)).span(-0.89, 1.0),
    ])
    .look(Look::Area),
    Graph::new("", partials, &[
        // The stretch moves a mode with a ratio of 16 by 0.31 of the axis over its range.
        Handle::new(Some("material.stretch"), None, |v| mode_at(v, true)).span(0.25, 1.0),
        // The tilt changes the level of a mode with a ratio of 4 by about 0.2 of the height.
        Handle::new(None, Some("material.bright"), |v| mode_at(v, false)).span(1.0, 0.2),
    ])
    .look(Look::Area),
    Graph::new("Decay", decay, &[
        Handle::new(None, Some("Decay"), |v| (0.02, decay(v, 0.02))).span(1.0, 0.697),
        // At a ratio of 16, the time changes by 2 ln 16 / ln 2000 of the height.
        Handle::new(None, Some("Damping"), |v| (0.5, decay(v, 0.5))).span(1.0, -0.73),
    ]),
    Graph::new("Motor", motor, &[
        // The trough lies at half a period. The span of the rate is the slope at the default.
        Handle::new(Some("Rate"), Some("Depth"), |v| (0.5 / v.get("Rate"), 0.1 + 0.8 * (1.0 - v.get("Depth"))))
            .span(-0.33, -0.8),
    ])
    .now(|v, l, line| l.cycle(0, v.get("Rate")).into_iter().for_each(line)),
];

/// The strike position as a fraction of the bar.
fn strike_pos(position: f32) -> f32 {
    0.02 + 0.48 * position
}

/// The axis of [`pulse`], in periods of the played pitch.
const PULSE_AXIS: f32 = 0.55;

/// The contact time of the mallet in periods, for a note of full velocity.
fn contact(hardness: f32) -> f32 {
    let hard = 1.0 - hardness;
    (0.03 + 0.7 * hard * hard) * 0.7
}

/// The raised cosine that is fed into the modes, scaled to the same height for all widths.
fn pulse(v: &View, x: f32) -> f32 {
    let u = x * PULSE_AXIS / contact(v.get("Hardness"));
    if u < 1.0 { 0.05 + 0.9 * (PI * u).sin().powi(2) } else { 0.0 }
}

/// Frequency ratio of the free-free bar mode `m` (1 is the fundamental).
fn bar(m: usize) -> f32 {
    let x = (2 * m + 1) as f32 / 3.0;
    x * x
}

/// The mode ratios of a model, relative to the played pitch.
fn ratios(model: usize) -> [f32; MODES] {
    let mut out = [1.0; MODES];
    match model {
        0 | 1 => {
            let tuned = if model == 0 { [1.0, 3.95, 9.8] } else { [1.0, 3.99, 10.1] };
            for (k, r) in out.iter_mut().enumerate() {
                *r = if k < 3 { tuned[k] } else { bar(k + 3) };
            }
        }
        2 => {
            // Bending modes of a ring, n (n^2 - 1) / sqrt(n^2 + 1) from n = 2.
            let f = |n: f32| n * (n * n - 1.0) / (n * n + 1.0).sqrt();
            for (k, r) in out.iter_mut().enumerate() {
                *r = f((k + 2) as f32) / f(2.0);
            }
        }
        3 => {
            // Simply supported rectangular plate with sides 1 : 1.37, modes sorted by frequency.
            let mut all = [0.0f32; 36];
            for m in 0..6 {
                for n in 0..6 {
                    all[m * 6 + n] = ((m + 1) * (m + 1)) as f32 + ((n + 1) as f32 / 1.37).powi(2);
                }
            }
            all.sort_by(|a, b| a.total_cmp(b));
            for (r, a) in out.iter_mut().zip(all) {
                *r = a / all[0];
            }
        }
        4 => {
            // Ratios of the zeros of the Bessel functions of a circular membrane.
            const BESSEL: [f32; 16] = [
                1.0, 1.594, 2.136, 2.295, 2.653, 2.917, 3.156, 3.500, 3.598, 3.647, 4.059, 4.131, 4.230, 4.601,
                4.830, 4.903,
            ];
            for (k, r) in out.iter_mut().enumerate() {
                *r = if k < 16 { BESSEL[k] } else { 4.903 + (k - 15) as f32 * 0.38 };
            }
        }
        _ => {
            // The strike tone is the fourth bar mode, so the first modes lie below the played pitch.
            for (k, r) in out.iter_mut().enumerate() {
                *r = bar(k + 3) / bar(4);
            }
        }
    }
    out
}

/// The logarithms (base 2) of the mode ratios of all models, computed once.
fn table() -> &'static [[f32; MODES]; 6] {
    static T: OnceLock<[[f32; MODES]; 6]> = OnceLock::new();
    T.get_or_init(|| std::array::from_fn(|m| ratios(m).map(f32::log2)))
}

/// The axis of the partials: ratios from 1/2 to 256 on a logarithmic scale.
fn ratio_pos(log2: f32) -> f32 {
    (log2 + 1.0) / 9.0
}

/// The gains of the modes after the strike, in the same way as at the start of a note, for a
/// note of full velocity at `REF_HZ`, including the spectrum of the mallet pulse. The result is
/// the amplitude of each mode, or 0 for a mode that is not computed.
fn mode_levels(v: &View) -> [f32; MODES] {
    let lr = &table()[(v.get("material.model") as usize).min(5)];
    let expo = 1.0 + 0.35 * v.get("material.stretch");
    let (pos, tilt) = (strike_pos(v.get("mallet.position")), 0.1 + 1.4 * (1.0 - v.get("material.bright")));
    let t = contact(v.get("mallet.hardness"));
    let mut gain = [0.0; MODES];
    let mut energy = 1e-6;
    for k in 0..MODES {
        let a = if lr[k] < 0.0 { (2.0 * lr[k]).exp2() } else { (-tilt * lr[k]).exp2() };
        let reach = REF_HZ * (lr[k] * expo).exp2() < 0.45 * SR && (k as f32) < v.get("material.modes");
        let shape = (PI * (k + 1) as f32 * pos).sin().abs().max(0.04);
        gain[k] = if reach { a * shape } else { 0.0 };
        energy += gain[k] * gain[k];
    }
    for k in 0..MODES {
        // The spectrum of a unit raised cosine of length t: sinc(u) / (1 - u^2), with u = f t.
        let u = (lr[k] * expo).exp2() * t;
        let sinc = if u < 1e-3 { 1.0 } else { (PI * u).sin() / (PI * u) };
        let flat = 1.0 - u * u;
        let spectrum = if flat.abs() < 1e-3 { 0.785 } else { (sinc / flat).abs() };
        gain[k] *= 0.9 / energy.sqrt() * spectrum;
    }
    gain
}

/// The partials on a logarithmic axis, for all parameters of the device. Each is a narrow peak; its height is the
/// level in decibels from -84 dB. The decay, the width and the motor are not drawn.
fn partials(v: &View, x: f32) -> f32 {
    let lr = &table()[(v.get("material.model") as usize).min(5)];
    let expo = 1.0 + 0.35 * v.get("material.stretch");
    let gain = mode_levels(v);
    let mut y = 0.0f32;
    for k in 0..MODES {
        let d = (x - ratio_pos(lr[k] * expo)).abs();
        if gain[k] > 0.0 && d < 0.02 {
            y = y.max(height(gain[k]) * (1.0 - d / 0.02));
        }
    }
    y
}

/// The top of a mode that is high enough to be seen: the second one, or the first, when
/// `last` is false, and else the highest one.
fn mode_at(v: &View, last: bool) -> (f32, f32) {
    let lr = &table()[(v.get("material.model") as usize).min(5)];
    let gain = mode_levels(v);
    let seen = |k: usize| height(gain[k]) > 0.04;
    let k = if last {
        (0..MODES).rev().find(|&k| seen(k)).unwrap_or(0)
    } else {
        [1, 0].into_iter().find(|&k| seen(k)).unwrap_or(0)
    };
    let x = ratio_pos(lr[k] * (1.0 + 0.35 * v.get("material.stretch"))).clamp(0.0, 1.0);
    (x, partials(v, x))
}

/// The height of a mode level: decibels from -84 dB.
fn height(gain: f32) -> f32 {
    1.0 + 20.0 * gain.max(1e-6).log10() / 84.0
}

/// The time to fall by 60 dB over the ratio of the frequency to the pitch, on logarithmic axes:
/// 1 to 256 and 10 ms to 20 s. The release is not drawn.
fn decay(v: &View, x: f32) -> f32 {
    let t = v.get("Decay") * (-2.0 * v.get("Damping") * x * 8.0).exp2();
    (t / 0.01).max(1.0).ln() / 2000f32.ln()
}

/// The amplitude of the motor over one second: the level of the first channel.
fn motor(v: &View, x: f32) -> f32 {
    let m = 1.0 - v.get("Depth") * 0.5 * (1.0 - (TAU * v.get("Rate") * x).cos());
    0.1 + 0.8 * m
}
