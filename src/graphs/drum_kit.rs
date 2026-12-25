//! Decay envelopes, pitch drops and spectra of the pads of the Analog Drum Kit.
//!
//! All envelopes share a logarithmic time axis from `T0` to `T1`. A decay time is then a shift
//! of the curve to the left or right, and the handle of a decay follows the pointer exactly.

use crate::graph::{Graph, Handle, Look, Pass, View, filter_gain, gain_pos, hz_at, hz_pos};

const T0: f32 = 0.003;
const T1: f32 = 8.0;
/// The natural logarithm of `T1 / T0`.
const AXIS: f32 = 7.8;

/// The time at a position of the axis, and the position of a time.
fn time(x: f32) -> f32 {
    T0 * (T1 / T0).powf(x)
}
fn pos(t: f32) -> f32 {
    (t / T0).ln() / AXIS
}
/// The amplitude of an envelope that falls by 60 dB in `decay` seconds.
fn fade(t: f32, decay: f32) -> f32 {
    (-6.9 * t / decay).exp()
}

/// A natural logarithm for constants.
const fn ln(x: f32) -> f32 {
    let (y, mut term, mut sum, mut n) = ((x - 1.0) / (x + 1.0), 0.0, 0.0, 0);
    while n < 200 {
        term = if n == 0 { y } else { term * y * y };
        sum += 2.0 * term / (2 * n + 1) as f32;
        n += 1;
    }
    sum
}

/// The amplitude envelope of a pad. The output level is applied squared in the sound. The
/// decay handle is at the point where the envelope has fallen to one tenth (-20 dB).
macro_rules! decay {
    ($group:literal, $d:literal, $lo:literal, $hi:literal, $l:literal) => {
        Graph::new($group, |v, x| v.get($l).powi(2) * fade(time(x), v.get($d)), &[
            Handle::new(Some($d), None, |v| (pos(0.333 * v.get($d)), 0.1 * v.get($l).powi(2)))
                .span(ln($hi / $lo) / AXIS, 1.0),
            Handle::new(None, Some($l), |v| (0.02, v.get($l).powi(2) * fade(time(0.02), v.get($d)))).span(1.0, 0.95),
        ])
        .look(Look::Area)
    };
}

pub const GRAPHS: &[Graph] = &[
    Graph::new("Kick", kick_pitch, &[
        Handle::new(None, Some("Tune"), |v| (0.95, kick_pitch(v, 0.95))).span(1.0, 0.31),
        Handle::new(None, Some("Punch"), |v| (0.02, kick_pitch(v, 0.02))).span(1.0, 0.47),
    ]),
    decay!("Kick", "Decay", 0.08, 2.0, "Level"),
    decay!("Snare", "Decay", 0.05, 0.8, "Level"),
    Graph::new("Snare", snare_spectrum, &[
        Handle::new(Some("Tune"), None, |v| (hz_pos(v.get("Tune")), snare_spectrum(v, hz_pos(v.get("Tune"))))).span(0.159, 1.0),
        Handle::new(None, Some("Snap"), |v| (0.9, snare_spectrum(v, 0.9))).span(1.0, 0.55),
    ])
    .look(Look::Area),
    Graph::new("Clap", clap_envelope, &[
        Handle::new(Some("Decay"), None, |v| (pos(0.03 + 0.333 * v.get("Decay")), 0.1 * v.get("Level").powi(2)))
            .span(ln(1.0 / 0.05) / AXIS, 1.0),
        Handle::new(None, Some("Level"), |v| (pos(0.01), v.get("Level").powi(2))).span(1.0, 1.0),
    ])
    .look(Look::Area),
    Graph::new("Clap", clap_band, &[
        Handle::new(Some("Tone"), None, |v| (hz_pos(800.0 + 1600.0 * v.get("Tone")), 0.85)).span(0.159, 1.0),
    ])
    .look(Look::Area),
    decay!("Hats", "Closed", 0.015, 0.3, "Level"),
    decay!("Hats", "Open", 0.08, 1.5, "Level"),
    Graph::new("Toms", tom_pitch, &[
        Handle::new(None, Some("Tune"), |v| (0.95, tom_pitch(v, 0.95))).span(1.0, 0.44),
    ]),
    decay!("Toms", "Decay", 0.08, 1.2, "Level"),
    decay!("Perc", "Decay", 0.02, 0.8, "Level"),
    decay!("Crash", "Decay", 0.3, 5.0, "Level"),
    Graph::new("Bus", bus_transfer, &[
        Handle::new(None, Some("Drive"), |v| (0.55, bus_transfer(v, 0.55))).span(1.0, 0.1),
    ]),
];

/// The height of a frequency of the pitch graphs, from 20 Hz to 700 Hz on a logarithmic scale.
fn hz_height(hz: f32) -> f32 {
    (hz / 20.0).ln() / 3.555
}

/// The pitch of the kick over time: a fast and a slower drop, as in the sound.
fn kick_pitch(v: &View, x: f32) -> f32 {
    let t = time(x);
    let drop = 1.0 + v.get("Punch") * (5.0 * (-t * 55.0).exp() + 1.6 * (-t * 14.0).exp());
    hz_height(v.get("Tune") * drop)
}

/// The pitch of the middle tom over time. The two others are the same curve moved vertically.
fn tom_pitch(v: &View, x: f32) -> f32 {
    hz_height(118.0 * v.get("Tune") * (1.0 + 0.9 * (-time(x) * 28.0).exp()))
}

/// A bump on the logarithmic frequency axis.
fn peak(x: f32, at: f32) -> f32 {
    (-((x - at) / 0.025).powi(2)).exp()
}

/// The two partials of the snare body and the noise. The heights of the two kinds are not
/// comparable in the sound, so that the proportion is only an estimate.
fn snare_spectrum(v: &View, x: f32) -> f32 {
    let (tune, snap) = (v.get("Tune"), v.get("Snap"));
    let body = (1.1 - 0.7 * snap) / 1.1 * 0.85;
    let hz = hz_at(x);
    let noise = snap * 0.6 * (filter_gain(Pass::Band, 3200.0, 0.1, hz) + filter_gain(Pass::High, 3200.0, 0.1, hz));
    (body * (peak(x, hz_pos(tune)) + 0.6 * peak(x, hz_pos(tune * 1.78))) + 0.9 * noise).min(1.0)
}

/// Three short bursts at 0, 10 and 20 ms, and then the tail. The part before 3 ms is not shown.
fn clap_envelope(v: &View, x: f32) -> f32 {
    let t = time(x);
    let e = if t < 0.030 { (-(t % 0.010) * 260.0).exp() } else { fade(t - 0.030, v.get("Decay")) };
    v.get("Level").powi(2) * e
}

/// The band-pass of the noise of the clap.
fn clap_band(v: &View, x: f32) -> f32 {
    let centre = 800.0 + 1600.0 * v.get("Tone");
    gain_pos(filter_gain(Pass::Band, centre, 0.45, hz_at(x)), 0.85, 36.0)
}

/// The output of the drum bus for an input from -1 to 1, with the compensation of the level.
fn bus_transfer(v: &View, x: f32) -> f32 {
    let drive = v.get("Drive");
    let g = 1.0 + drive * drive * 9.0;
    let back = 0.85 / (1.0 + drive * 1.6);
    0.5 + 0.5 * (((x * 2.0 - 1.0) * g * 1.3).tanh() * back) / 0.9
}
