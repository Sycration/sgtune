//! The response of the five formants, the course of the vowel over time and the envelope of the
//! Formant Vocal Synth.

use crate::{adsr_graph, lfo_graph};
use crate::graph::{Graph, Handle, Look, View, gain_pos, sine};

/// The pitch of the drawing, middle C, where the first formant is raised above the fundamental.
const REF_HZ: f32 = 261.63;
/// Lowest frequency of the axis and the natural logarithm of its range (100 Hz to 8 kHz).
const LOW: f32 = 100.0;
const AXIS: f32 = 4.3820; // ln(80)

/// (frequency in Hz, level in dB, bandwidth in Hz) of the five formants.
type Formants = [(f32, f32, f32); 5];


/// Formant data for the vowels A, E, I, O, U, per voice type (bass, tenor, countertenor, alto,
/// soprano), after the table of the Csound manual.
#[rustfmt::skip]
const TABLE: [[Formants; 5]; 5] = [
    [
        [(600.0, 0.0, 60.0), (1040.0, -7.0, 70.0), (2250.0, -9.0, 110.0), (2450.0, -9.0, 120.0), (2750.0, -20.0, 130.0)],
        [(400.0, 0.0, 40.0), (1620.0, -12.0, 80.0), (2400.0, -9.0, 100.0), (2800.0, -12.0, 120.0), (3100.0, -18.0, 120.0)],
        [(250.0, 0.0, 60.0), (1750.0, -30.0, 90.0), (2600.0, -16.0, 100.0), (3050.0, -22.0, 120.0), (3340.0, -28.0, 120.0)],
        [(400.0, 0.0, 40.0), (750.0, -11.0, 80.0), (2400.0, -21.0, 100.0), (2600.0, -20.0, 120.0), (2900.0, -40.0, 120.0)],
        [(350.0, 0.0, 40.0), (600.0, -20.0, 80.0), (2400.0, -32.0, 100.0), (2675.0, -28.0, 120.0), (2950.0, -36.0, 120.0)],
    ],
    [
        [(650.0, 0.0, 80.0), (1080.0, -6.0, 90.0), (2650.0, -7.0, 120.0), (2900.0, -8.0, 130.0), (3250.0, -22.0, 140.0)],
        [(400.0, 0.0, 70.0), (1700.0, -14.0, 80.0), (2600.0, -12.0, 100.0), (3200.0, -14.0, 120.0), (3580.0, -20.0, 120.0)],
        [(290.0, 0.0, 40.0), (1870.0, -15.0, 90.0), (2800.0, -18.0, 100.0), (3250.0, -20.0, 120.0), (3540.0, -30.0, 120.0)],
        [(400.0, 0.0, 40.0), (800.0, -10.0, 80.0), (2600.0, -12.0, 100.0), (2800.0, -12.0, 120.0), (3000.0, -26.0, 120.0)],
        [(350.0, 0.0, 40.0), (600.0, -20.0, 60.0), (2700.0, -17.0, 100.0), (2900.0, -14.0, 120.0), (3300.0, -26.0, 120.0)],
    ],
    [
        [(660.0, 0.0, 80.0), (1120.0, -6.0, 90.0), (2750.0, -23.0, 120.0), (3000.0, -24.0, 130.0), (3350.0, -38.0, 140.0)],
        [(440.0, 0.0, 70.0), (1800.0, -14.0, 80.0), (2700.0, -18.0, 100.0), (3000.0, -20.0, 120.0), (3300.0, -20.0, 120.0)],
        [(270.0, 0.0, 40.0), (1850.0, -24.0, 90.0), (2900.0, -12.0, 100.0), (3350.0, -26.0, 120.0), (3590.0, -26.0, 120.0)],
        [(430.0, 0.0, 40.0), (820.0, -10.0, 80.0), (2700.0, -26.0, 100.0), (3000.0, -22.0, 120.0), (3300.0, -34.0, 120.0)],
        [(370.0, 0.0, 40.0), (630.0, -20.0, 60.0), (2750.0, -23.0, 100.0), (3000.0, -30.0, 120.0), (3400.0, -34.0, 120.0)],
    ],
    [
        [(800.0, 0.0, 80.0), (1150.0, -4.0, 90.0), (2800.0, -20.0, 120.0), (3500.0, -36.0, 130.0), (4950.0, -60.0, 140.0)],
        [(400.0, 0.0, 60.0), (1600.0, -24.0, 80.0), (2700.0, -30.0, 120.0), (3300.0, -35.0, 150.0), (4950.0, -60.0, 200.0)],
        [(350.0, 0.0, 50.0), (1700.0, -20.0, 100.0), (2700.0, -30.0, 120.0), (3700.0, -36.0, 150.0), (4950.0, -60.0, 200.0)],
        [(450.0, 0.0, 70.0), (800.0, -9.0, 80.0), (2830.0, -16.0, 100.0), (3500.0, -28.0, 130.0), (4950.0, -55.0, 135.0)],
        [(325.0, 0.0, 50.0), (700.0, -12.0, 60.0), (2530.0, -30.0, 170.0), (3500.0, -40.0, 180.0), (4950.0, -64.0, 200.0)],
    ],
    [
        [(800.0, 0.0, 80.0), (1150.0, -6.0, 90.0), (2900.0, -32.0, 120.0), (3900.0, -20.0, 130.0), (4950.0, -50.0, 140.0)],
        [(350.0, 0.0, 60.0), (2000.0, -20.0, 100.0), (2800.0, -15.0, 120.0), (3600.0, -40.0, 150.0), (4950.0, -56.0, 200.0)],
        [(270.0, 0.0, 60.0), (2140.0, -12.0, 90.0), (2950.0, -26.0, 100.0), (3900.0, -26.0, 120.0), (4950.0, -44.0, 120.0)],
        [(450.0, 0.0, 40.0), (800.0, -11.0, 80.0), (2830.0, -22.0, 100.0), (3800.0, -22.0, 120.0), (4950.0, -50.0, 120.0)],
        [(325.0, 0.0, 50.0), (700.0, -16.0, 60.0), (2700.0, -35.0, 170.0), (3800.0, -20.0, 180.0), (4950.0, -60.0, 200.0)],
    ],
];

fn pos(hz: f32) -> f32 {
    (hz / LOW).ln() / AXIS
}

/// The frequency, bandwidth and linear level of the five formants for the current vowel, voice
/// type and shift, as computed for a note at `REF_HZ`. The envelope and LFO of the vowel are not
/// applied.
fn formants(v: &View) -> [(f32, f32, f32); 5] {
    let kind = &TABLE[(v.get("voice.type") as usize).min(4)];
    let x = v.get("vowel.vowel").clamp(0.0, 4.0);
    let (i0, f) = ((x as usize).min(3), x - (x as usize).min(3) as f32);
    let semi = v.get("voice.shift");
    let first = (kind[i0][0].0.ln() * (1.0 - f) + kind[i0 + 1][0].0.ln() * f).exp();
    let shift = (semi / 12.0).exp2() * (REF_HZ * 1.05 / (first * (semi / 12.0).exp2())).clamp(1.0, 2.5);
    std::array::from_fn(|j| {
        let (a, b) = (kind[i0][j], kind[i0 + 1][j]);
        let freq = (a.0.ln() * (1.0 - f) + b.0.ln() * f).exp() * shift;
        (freq.min(21000.0), a.2 + (b.2 - a.2) * f, 10f32.powf((a.1 + (b.1 - a.1) * f) / 20.0))
    })
}

pub const GRAPHS: &[Graph] = &[
    Graph::new("", response, &[
        // The first formant moves down by 0.2 of the axis from A to U (alto).
        Handle::new(Some("vowel.vowel"), None, |v| peak(v, 0)).span(-0.2, 1.0),
        // All formants are moved together by the shift: 24 semitones are 0.316 of the axis.
        Handle::new(Some("voice.shift"), None, |v| peak(v, 1)).span(0.316, 1.0),
        // The corner of the source lowpass lies at 500 Hz times 14^tension.
        Handle::new(Some("source.tension"), None, |v| {
            let hz = 500.0 * 14f32.powf(v.get("source.tension"));
            (pos(hz), response(v, pos(hz)))
        })
        .span(0.602, 1.0),
    ])
    .look(Look::Area),
    Graph::new("Vowel", vowel_course, &[
        Handle::new(None, Some("Vowel"), |v| (0.9, vowel_course(v, 0.9))).span(1.0, 0.9),
        Handle::new(None, Some("Env Amt"), |v| (0.02, vowel_course(v, 0.02))).span(1.0, 1.8),
        // The time axis is quadratic; the span is the mean slope of the time over the range.
        Handle::new(Some("Env Time"), None, |v| {
            let x = (v.get("Env Time") / TIME).sqrt().min(1.0);
            (x, vowel_course(v, x))
        })
        .span(1.0, 1.0),
    ])
    .now(|v, l, line| {
        if let Some(t) = l.get(1) {
            // At the end of the picture, the last cycles of the LFO are passed again.
            let turns = if v.get("LFO Amt") > 0.0 { ((t - TIME) * v.get("LFO Rate") + 1.0).floor().max(0.0) } else { 0.0 };
            line(((t - turns / v.get("LFO Rate")).max(0.0) / TIME).sqrt().min(1.0));
        }
    }),
    adsr_graph!("Envelope", 0, "Attack", "Decay", "Sustain", "Release"),
    lfo_graph!("Vibrato", 2, "Rate", |v: &View| v.norm("Depth"), ["Depth"], sine),
];

/// The position of a formant peak.
fn peak(v: &View, j: usize) -> (f32, f32) {
    let x = pos(formants(v)[j].0).clamp(0.0, 1.0);
    (x, response(v, x))
}

/// The magnitude of the parallel band-pass filters (summed with their phases), the lowpass of the
/// source. The slope of the sawtooth, the comb of the open phase and the harmonics are not drawn.
fn response(v: &View, x: f32) -> f32 {
    let hz = LOW * (x * AXIS).exp();
    let (mut re, mut im) = (0.0, 0.0);
    for (f0, bw, gain) in formants(v) {
        // H = k jw / (1 - w^2 + k jw), with w = hz / f0 and k = bw / f0.
        let (w, k) = (hz / f0, (bw / f0).clamp(0.02, 2.0));
        let (a, b) = (1.0 - w * w, k * w);
        let n = (a * a + b * b).max(1e-9);
        re += gain * (k * k * w * w) / n;
        im += gain * (k * w * a) / n;
    }
    let cutoff = 500.0 * 14f32.powf(v.get("source.tension"));
    let lowpass = 1.0 / (1.0 + (hz / cutoff).powi(2)).sqrt();
    let gain = (re * re + im * im).sqrt() * lowpass;
    gain_pos(gain, 0.62, 50.0)
}

/// The length of the time axis of [`vowel_course`] in seconds; the axis is quadratic.
const TIME: f32 = 3.0;

/// The vowel position over the first seconds of a note: the value, plus the envelope that decays
/// from its start and the LFO. The result is clamped to the range of the vowels, as in the sound.
fn vowel_course(v: &View, x: f32) -> f32 {
    let t = TIME * x * x;
    let lfo = v.get("LFO Amt") * (std::f32::consts::TAU * v.get("LFO Rate") * t).sin();
    let vowel = (v.get("Vowel") + v.get("Env Amt") * (-t / v.get("Env Time")).exp() + lfo).clamp(0.0, 4.0);
    0.05 + 0.9 * vowel / 4.0
}
