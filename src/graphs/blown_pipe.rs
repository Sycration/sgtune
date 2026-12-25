//! The harmonics of the pipe, the breath envelope and the output filters of the Blown Pipe
//! Waveguide.

use crate::graph::{Graph, Handle, Look, View, gain_pos, hz_at, hz_pos};
use std::f32::consts::PI;

/// Number of harmonics shown.
const HARMONICS: u16 = 16;
/// The pitch of the drawing of the output filters, middle C.
const REF_HZ: f32 = 261.63;

pub const GRAPHS: &[Graph] = &[
    Graph::new("", harmonics, &[
        // The level of the fifth harmonic changes by 0.9 of 14 dB of the 48 dB shown.
        Handle::new(None, Some("breath.pressure"), |v| level_at(v, 5)).span(1.0, 0.26),
        // The reflection filter lowers the ninth harmonic by about 12 dB over the range.
        Handle::new(None, Some("pipe.damping"), |v| level_at(v, 9)).span(1.0, -0.25),
        // The corner of the output filter lies between 1.6 and 37.6 times the pitch.
        Handle::new(None, Some("tone.tone"), |v| level_at(v, 15)).span(1.0, 0.42),
    ])
    .look(Look::Bars(HARMONICS)),
    Graph::new("Breath", breath, &[
        Handle::new(Some("Attack"), Some("Pressure"), |v| {
            let wa = ATTACK * v.norm("Attack");
            (wa, top(v))
        })
        .span(ATTACK, 0.75),
        Handle::new(Some("Release"), None, |v| (ATTACK * v.norm("Attack") + HOLD + RELEASE * v.norm("Release"), 0.0))
            .span(RELEASE, 1.0),
    ]),
    Graph::new("Tone", output, &[
        // The corner lies at 418 Hz to 9.8 kHz at this pitch: 0.46 of the axis.
        Handle::new(Some("Tone"), None, |v| {
            let x = hz_pos(tone_corner(v.get("Tone")));
            (x, output(v, x))
        })
        .span(0.46, 1.0),
        // The range of 200 Hz to 4 kHz is 0.434 of the axis; the peak is up to 6 dB high.
        Handle::new(Some("Body Hz"), Some("Body"), |v| {
            let x = hz_pos(v.get("Body Hz"));
            (x, output(v, x))
        })
        .span(0.434, 0.125),
    ]),
];

/// The height of the harmonic `n` at its bar.
fn level_at(v: &View, n: u16) -> (f32, f32) {
    let x = (n as f32 - 0.5) / HARMONICS as f32;
    (x, harmonics(v, x))
}

/// The levels of the harmonics of the bore for a note at `REF_HZ`, from 0 dB at the top to -48 dB.
///
/// The factors are the ones of the loop: the lowpass of the reflection, the lowpass of the jet,
/// the comb of the overblow and the output lowpass. The source is a slope that rises with the
/// pressure, and the parity depends on the excitation: the clarinet has few even harmonics,
/// the others have more of them with the embouchure. The source is a rough model; the levels
/// of the real loop are set by the nonlinearity.
fn harmonics(v: &View, x: f32) -> f32 {
    let n = (x * HARMONICS as f32).floor() + 1.0;
    let kind = v.get("pipe.excite") as usize;
    let (emb, jet, damp) = (v.get("pipe.embouch"), v.get("pipe.jet_delay"), v.get("pipe.damping"));
    let (ob, pressure, tone) = (v.get("pipe.overblow"), v.get("breath.pressure"), v.get("tone.tone"));
    let mut a = n.powf(-(1.6 - 0.9 * pressure));
    if n as u32 % 2 == 0 {
        a *= if kind == 1 { 0.05 } else { 0.15 + 0.85 * emb };
    }
    if kind == 0 {
        // The jet is a fraction of the period; a short one is brighter.
        let jr = 0.5 - 0.3 * jet;
        a /= (1.0 + (n * jr / 4.0).powi(2)).sqrt();
    }
    let reflect = 2.6 + 14.0 * (1.0 - damp) * (1.0 - damp);
    a /= (1.0 + (n / reflect).powi(2)).sqrt();
    // The comb of the overblow raises the harmonic `h` and leaves the fundamental alone.
    let h = if kind == 1 { 3.0 } else { 2.0 };
    let c = (0.2 * ob * ob).min(0.12);
    a *= (1.0 - 2.0 * c * (PI * n / h).cos()) / (1.0 - 2.0 * c * (PI / h).cos());
    a /= 1.0 + 1.6 * ob * ob;
    a /= (1.0 + (n / (1.6 + 36.0 * tone * tone)).powi(2)).sqrt();
    (1.0 + 20.0 * a.max(1e-6).log10() / 48.0).max(0.0)
}

/// The widths of the attack, the hold and the release of [`breath`], with the attack and the
/// release as wide as their time position times these values.
const ATTACK: f32 = 0.3;
const HOLD: f32 = 0.25;
const RELEASE: f32 = 0.35;

/// The height of the plateau.
fn top(v: &View) -> f32 {
    0.2 + 0.75 * v.get("Pressure")
}

/// The pressure of the breath: a linear rise, a plateau and a linear fall, scaled by the pressure.
/// The chiff, the noise and the growl are not drawn.
fn breath(v: &View, x: f32) -> f32 {
    let (wa, wr) = ((ATTACK * v.norm("Attack")).max(1e-3), (RELEASE * v.norm("Release")).max(1e-3));
    let level = if x < wa {
        x / wa
    } else if x < wa + HOLD {
        1.0
    } else {
        1.0 - (x - wa - HOLD) / wr
    };
    level.clamp(0.0, 1.0) * top(v)
}

/// The corner of the lowpass in the output, at `REF_HZ`.
fn tone_corner(tone: f32) -> f32 {
    REF_HZ * (1.6 + 36.0 * tone * tone)
}

/// The response of the output: the lowpass of the tone and the body, a band-pass added to the
/// signal. The two filters of the channels, which are 3 % up and down, are drawn as one.
fn output(v: &View, x: f32) -> f32 {
    let hz = hz_at(x);
    let lowpass = 1.0 / (1.0 + (hz / tone_corner(v.get("Tone"))).powi(2)).sqrt();
    let k = 2.0 - 1.96 * 0.6f32.sqrt();
    let (mut re, mut im) = (0.0, 0.0);
    for s in [0.97, 1.03] {
        // H = jw / (1 - w^2 + k jw), with w = hz / f0.
        let w = hz / (v.get("Body Hz") * s);
        let (a, b) = (1.0 - w * w, k * w);
        let n = a * a + b * b;
        re += 0.5 * k * w * w / n;
        im += 0.5 * w * a / n;
    }
    let body = v.get("Body");
    let (re, im) = (1.0 + body * re, body * im);
    gain_pos((re * re + im * im).sqrt() * lowpass, 0.8, 48.0)
}
