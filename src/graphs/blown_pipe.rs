//! The harmonics of the pipe, the breath envelope and the output filters of the Blown Pipe
//! Waveguide.

use crate::graph::{Graph, Handle, Look, View, gain_pos, hz_at, hz_pos, sine};
use crate::lfo_graph;
use std::f32::consts::PI;

/// Number of harmonics shown.
const HARMONICS: u16 = 16;
/// The pitch of the drawing of the output filters, middle C.
const REF_HZ: f32 = 261.63;

pub const GRAPHS: &[Graph] = &[
    Graph::new("", harmonics, &[
        Handle::new(None, Some("breath.pressure"), |v| level_at(v, 5)).span(1.0, 0.26),
        Handle::new(None, Some("pipe.damping"), |v| level_at(v, 9)).span(1.0, -0.25),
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
    ])
    .now(|v, l, line| {
        if let Some(at) = l.get(0) {
            let attack = ATTACK * v.norm("Attack") * at.min(1.0);
            line(if at < 3.0 { attack } else { attack + HOLD + RELEASE * v.norm("Release") * (at - 3.0) });
        }
    }),
    lfo_graph!("Vibrato", 1, "Rate", |v: &View| v.norm("Depth"), ["Depth"], sine),
    Graph::new("Tone", output, &[
        // The corner lies at 750 Hz to 14 kHz at this pitch: 0.424 of the axis.
        Handle::new(Some("Tone"), None, |v| {
            let x = hz_pos(tone_corner(v.get("Tone")));
            (x, output(v, x))
        })
        .span(0.424, 1.0),
        // The range of 200 Hz to 4 kHz is 0.434 of the axis; the peak is up to 12 dB high.
        Handle::new(Some("Body Hz"), Some("Body"), |v| {
            let x = hz_pos(v.get("Body Hz"));
            (x, output(v, x))
        })
        .span(0.434, 0.25),
        Handle::new(Some("Body 2 Hz"), Some("Body 2"), |v| {
            let x = hz_pos(v.get("Body 2 Hz"));
            (x, output(v, x))
        })
        .span(0.4, 0.25),
    ]),
];

/// The height of the harmonic `n` at its bar.
fn level_at(v: &View, n: u16) -> (f32, f32) {
    let x = (n as f32 - 0.5) / HARMONICS as f32;
    (x, harmonics(v, x))
}

/// The levels of the harmonics for a note at `REF_HZ`, from 0 dB at the top to -48 dB.
///
/// The source is a rough model of each excitation: the parity of the pipe, the slope that
/// depends on the pressure, and the closed time of the reed on a cone. The losses, the overblow,
/// the bell and the tone are the ones of the instrument. The highest of the bars is not at the
/// top, since the level of the note depends on the pressure and the tone.
fn harmonics(v: &View, x: f32) -> f32 {
    let n = (x * HARMONICS as f32).floor() + 1.0;
    let kind = v.get("pipe.excite") as usize;
    let (emb, damp) = (v.get("pipe.embouch"), v.get("pipe.damping"));
    let (ob, pressure, tone) = (v.get("pipe.overblow"), v.get("breath.pressure"), v.get("tone.tone"));
    let stopped = kind == 1 || kind == 4;
    let even = (n as u32).is_multiple_of(2);
    let slope = match kind {
        0 | 4 => 3.2 - 0.9 * pressure,
        3 => 3.4 - 1.2 * pressure - 1.4 * v.get("pipe.brassy") * pressure,
        _ => 1.6 - 0.6 * pressure,
    };
    let mut a = n.powf(-slope);
    if even {
        a *= match kind {
            0 => 0.1 + 1.2 * emb,
            1 | 4 => 0.05,
            _ => 1.0,
        };
    }
    if kind == 2 {
        let tip = (REF_HZ / v.get("pipe.cone_hz")).clamp(0.18, 0.3);
        a *= (PI * n * tip).sin().abs() / (PI * tip).sin();
    }
    let hz = n * REF_HZ;
    a /= (1.0 + (hz / (7000.0 * 0.1f32.powf(damp))).powi(2)).sqrt();
    // The overblow lowers all harmonics that are not multiples of the harmonic `h`.
    let h = if stopped { 3 } else { 2 };
    if !(n as u32).is_multiple_of(h) {
        a *= (1.0 - ob).powi(2).max(1e-3);
    }
    // The bell, relative to the second harmonic, as in the instrument.
    let bell = |hz: f32| hz / hz.hypot(v.get("pipe.bell_hz"));
    a *= bell(hz) / bell(2.0 * REF_HZ);
    a *= tone_gain(tone, hz);
    (0.85 + 20.0 * a.max(1e-6).log10() / 48.0).clamp(0.0, 1.0)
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

/// The corner of the lowpass in the output, for a loud note at `REF_HZ`.
fn tone_corner(tone: f32) -> f32 {
    (700.0 * 20f32.powf(tone)).hypot(REF_HZ)
}

/// The gain of the lowpass in the output, which has two poles.
fn tone_gain(tone: f32, hz: f32) -> f32 {
    1.0 / (1.0 + (hz / tone_corner(tone)).powi(2))
}

/// The response of the output: the lowpass of the tone and the two formants of the body, which
/// are band-passes added to the signal. The filters of the channels, which are 3 % up and down,
/// are drawn as one.
fn output(v: &View, x: f32) -> f32 {
    let hz = hz_at(x);
    let lowpass = tone_gain(v.get("Tone"), hz);
    let k = 2.0 - 1.96 * 0.6f32.sqrt();
    let (mut re, mut im) = (1.0, 0.0);
    for (amount, centre) in [("Body", "Body Hz"), ("Body 2", "Body 2 Hz")] {
        for s in [0.97, 1.03] {
            // H = jw / (1 - w^2 + k jw), with w = hz / f0.
            let w = hz / (v.get(centre) * s);
            let (a, b) = (1.0 - w * w, k * w);
            let g = 0.5 * 1.5 * v.get(amount) / (a * a + b * b);
            re += g * w * b;
            im += g * w * a;
        }
    }
    gain_pos((re * re + im * im).sqrt() * lowpass, 0.7, 48.0)
}
