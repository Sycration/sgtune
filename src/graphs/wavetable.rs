//! The wave of both oscillators, the filter response and the envelopes of the Wavetable Morph
//! Synth.

use crate::{adsr_graph, lfo_graph};
use crate::dsp::{sin1, wrap};
use crate::graph::{ADSR, Graph, Handle, Look, Pass, View, adsr, adsr_pos, filter_gain, gain_pos, hz_at, hz_pos, sine};
use std::cell::RefCell;
use std::f32::consts::{PI, TAU};

/// An envelope whose release is that of the amplitude envelope. `$live` is its position in the
/// report of the synth.
macro_rules! ads {
    ($group:literal, $live:literal) => {
        Graph::new($group, env, &[
            Handle::new(Some("Attack"), None, |v| (v.norm("Attack") * ADSR[0], 0.94)).span(ADSR[0], 1.0),
            Handle::new(Some("Decay"), Some("Sustain"), |v| {
                (v.norm("Attack") * ADSR[0] + v.norm("Decay") * ADSR[1], v.norm("Sustain") * 0.94)
            })
            .span(ADSR[1], 0.94),
        ])
        .now(|v, l, line| {
            if let Some(at) = l.get($live) {
                line(adsr_pos(v.norm("Attack"), v.norm("Decay"), 0.5, at));
            }
        })
    };
}

pub const GRAPHS: &[Graph] = &[
    Graph::new("Osc A", |v, x| osc(v, x), &[
        Handle::new(Some("Position"), Some("Level"), |v| (v.norm("Position"), 0.5 + 0.45 * v.get("Level")))
            .span(1.0, 0.45),
    ])
    .look(Look::Line),
    Graph::new("Osc B", |v, x| osc(v, x), &[
        Handle::new(Some("Position"), Some("Level"), |v| (v.norm("Position"), 0.5 + 0.45 * v.get("Level")))
            .span(1.0, 0.45),
    ])
    .look(Look::Line),
    Graph::new("Filter", filter, &[
        // The range of 30 Hz to 18 kHz is 0.926 of the axis.
        Handle::new(Some("Cutoff"), Some("Reso"), |v| (hz_pos(v.get("Cutoff")), 0.25 + 0.65 * v.get("Reso")))
            .span(0.926, 0.65),
    ])
    .look(Look::Area)
    .now(|_, l, line| l.get(4).into_iter().for_each(|hz| line(hz_pos(hz)))),
    ads!("Filter env", 1),
    ads!("Pos env", 2),
    lfo_graph!("Pos LFO", 3, "Rate", |v: &View| v.norm("Depth"), ["Depth"], sine),
    adsr_graph!("Amp env", 0, "Attack", "Decay", "Sustain", "Release"),
];

// ---------------------------------------------------------------------------------------------
// Tables
// ---------------------------------------------------------------------------------------------

/// Harmonics that are summed in the drawing; the synth uses up to 256.
const NH: usize = 64;
/// Samples of a drawn cycle.
const N: usize = 128;
const FRAMES: usize = 16;

fn hash(h: usize, seed: u32) -> f32 {
    let mut x = (h as u32).wrapping_mul(0x9E37_79B1) ^ seed.wrapping_mul(0x85EB_CA6B);
    x ^= x >> 15;
    x = x.wrapping_mul(0x2C1B_3C6D);
    x ^= x >> 12;
    x = x.wrapping_mul(0x297A_2D39);
    x ^= x >> 15;
    (x >> 8) as f32 / 16_777_216.0
}

/// Bessel functions of the first kind, orders 0..N, by backward recurrence.
fn bessel<const N: usize>(x: f64) -> [f64; N] {
    let mut out = [0.0; N];
    if x < 1e-9 {
        out[0] = 1.0;
        return out;
    }
    let top = N + 30 + x as usize;
    let (mut hi, mut cur) = (0.0f64, 1e-30f64);
    let mut norm = 0.0;
    for k in (1..=top).rev() {
        // `cur` is J_k up to a common factor; the next one down is J_(k-1).
        let lo = 2.0 * k as f64 / x * cur - hi;
        hi = cur;
        cur = lo;
        let n = k - 1;
        if n < N {
            out[n] = cur;
        }
        if n % 2 == 0 {
            norm += if n == 0 { cur } else { 2.0 * cur };
        }
        if cur.abs() > 1e200 {
            for v in out.iter_mut() {
                *v *= 1e-200;
            }
            cur *= 1e-200;
            hi *= 1e-200;
            norm *= 1e-200;
        }
    }
    for v in out.iter_mut() {
        *v /= norm;
    }
    out
}

/// Sine and cosine coefficients (`a[h]`, `b[h]` for `h` in 1..=NH) of frame position `t` in 0..1.
fn frame_spectrum(table: usize, t: f32, a: &mut [f32; NH + 1], b: &mut [f32; NH + 1]) {
    a.fill(0.0);
    b.fill(0.0);
    let set = |a: &mut [f32; NH + 1], b: &mut [f32; NH + 1], h: usize, amp: f32, phase: f32| {
        let (s, c) = phase.sin_cos();
        a[h] = amp * s;
        b[h] = amp * c;
    };
    match table {
        // A falling saw that becomes a square and then a pulse that narrows to 6 percent.
        0 => {
            let mix = (t / 0.3).min(1.0);
            let w = if t < 0.3 { 0.5 } else { 0.5 - 0.44 * (t - 0.3) / 0.7 };
            for h in 1..=NH {
                let hf = h as f32;
                let (s, c) = (TAU * hf * w).sin_cos();
                a[h] = mix * 2.0 * s / (PI * hf);
                b[h] = (1.0 - mix) * 2.0 / (PI * hf) + mix * 2.0 * (1.0 - c) / (PI * hf);
            }
        }
        // A saw with a raised-cosine comb over the harmonic numbers; the period grows from 1 to 12.
        1 => {
            let period = 1.0 + 11.0 * t;
            for (h, bh) in b.iter_mut().enumerate().skip(1) {
                let hf = h as f32;
                let c = 0.5 + 0.5 * (TAU * (hf - 1.0) / period).cos();
                *bh = c * c / hf.powf(0.8);
            }
        }
        // Formant peaks of the vowels a, e, i, o, u, for a source at 110 Hz.
        2 => {
            const V: [[f32; 3]; 5] = [
                [700.0, 1220.0, 2600.0],
                [530.0, 1840.0, 2480.0],
                [270.0, 2290.0, 3010.0],
                [570.0, 840.0, 2410.0],
                [300.0, 870.0, 2240.0],
            ];
            const GAIN: [f32; 3] = [1.0, 0.6, 0.35];
            const BW: [f32; 3] = [90.0, 120.0, 170.0];
            let pos = t * 4.0;
            let i = (pos as usize).min(3);
            let fr = pos - i as f32;
            let f: [f32; 3] = std::array::from_fn(|k| V[i][k] + (V[i + 1][k] - V[i][k]) * fr);
            for (h, bh) in b.iter_mut().enumerate().skip(1) {
                let hz = 110.0 * h as f32;
                let mut e = 0.03;
                for k in 0..3 {
                    let d = (hz - f[k]) / BW[k];
                    if d.abs() < 4.0 {
                        e += GAIN[k] * (-0.5 * d * d).exp();
                    }
                }
                *bh = e / (h as f32).powf(0.8);
            }
        }
        // sin(x + I sin x), with the index I growing from 0 to 9.
        3 => {
            let j = bessel::<64>(9.0 * (t as f64).powf(1.2));
            for h in 1..=62 {
                let sign = if h % 2 == 0 { 1.0 } else { -1.0 };
                b[h] = (j[h - 1] + sign * j[h + 1]) as f32;
            }
        }
        // Partials of a bell, moved upwards over the frames, with scattered phases.
        4 => {
            const R: [f32; 10] = [0.5, 1.0, 1.2, 1.5, 2.0, 2.6, 3.3, 4.2, 5.2, 6.5];
            let s = 2.0 * (1.0 + 1.3 * t);
            for h in 1..=48 {
                let hf = h as f32;
                let mut amp = if h == 1 { 0.6 } else { 0.0 };
                for (k, r) in R.iter().enumerate() {
                    let d = (hf - r * s) / 0.45;
                    if d.abs() < 4.0 {
                        amp += (-0.5 * d * d).exp() / (1.0 + 0.3 * k as f32);
                    }
                }
                set(a, b, h, amp, 1.9 * hf * hf);
            }
        }
        // Random phases and a coarse, quantised random amplitude that takes over with t.
        5 => {
            for h in 1..=NH {
                let q = (hash(h, 11) * 3.0).floor() / 2.0;
                let mix = if h == 1 { 1.0 } else { (1.0 - t) + t * q };
                set(a, b, h, mix / (h as f32).powf(0.6), TAU * hash(h, 77));
            }
        }
        // sin(g sin x): a sine folded back more and more, g from 0.15 to 12.
        6 => {
            let j = bessel::<64>(0.15 + 11.85 * t as f64);
            for h in (1..=63).step_by(2) {
                b[h] = 2.0 * j[h] as f32;
            }
        }
        // One sine, restarted with a ratio from 1 to 4, written out in closed form.
        _ => {
            let r = 1.0 + 3.0 * t;
            let (s, c) = (TAU * r).sin_cos();
            for h in 1..=NH {
                let hf = h as f32;
                let (sum, dif) = (TAU * (r + hf), TAU * (r - hf));
                let (c1, s1) = ((1.0 - c) / sum, -s / sum);
                // The terms with the difference are limits when the ratio meets a harmonic.
                let (c2, s2) = if dif.abs() < 1e-4 { (0.0, 1.0) } else { ((1.0 - c) / dif, s / dif) };
                a[h] = c1 + c2;
                b[h] = s2 + s1;
            }
        }
    }
}

/// One cycle of a frame, scaled as in the synth: the sum of `a cos + b sin` of the harmonics,
/// divided by `0.4 * peak + 0.96 * rms`. Only `NH` harmonics are summed, so the edges of the
/// tables with many harmonics are softer than in the sound.
fn frame_wave(table: usize, frame: usize, trig: &[(f32, f32); N]) -> [f32; N] {
    let (mut a, mut b) = ([0.0; NH + 1], [0.0; NH + 1]);
    frame_spectrum(table, frame as f32 / (FRAMES - 1) as f32, &mut a, &mut b);
    let mut out = [0.0; N];
    for (j, o) in out.iter_mut().enumerate() {
        *o = (1..=NH).map(|h| {
            let (s, c) = trig[h * j % N];
            a[h] * c + b[h] * s
        }).sum();
    }
    let peak = out.iter().fold(0.0f32, |m, x| m.max(x.abs()));
    let rms = (out.iter().map(|x| x * x).sum::<f32>() / N as f32).sqrt();
    let scale = 1.0 / (0.4 * peak + 0.96 * rms).max(1e-6);
    out.iter_mut().for_each(|x| *x *= scale);
    out
}

struct Slot {
    key: (usize, u32),
    wave: [f32; N],
}

thread_local! {
    /// The last waves that were computed, so that the 200 to 400 reads of a frame of the UI
    /// compute each wave only once. A change of the table or position replaces the oldest.
    static CACHE: RefCell<(usize, Vec<Slot>)> = const { RefCell::new((0, Vec::new())) };
}

/// The wave of a table at a position from 0 to 1, with a linear mix of the two nearest frames.
fn table_at(table: usize, pos: f32, x: f32) -> f32 {
    let key = (table, pos.to_bits());
    CACHE.with(|c| {
        let (next, slots) = &mut *c.borrow_mut();
        let i = match slots.iter().position(|s| s.key == key) {
            Some(i) => i,
            None => {
                let trig: [(f32, f32); N] = std::array::from_fn(|k| (k as f32 * TAU / N as f32).sin_cos());
                let fpos = pos.clamp(0.0, 1.0) * (FRAMES - 1) as f32;
                let fi = (fpos as usize).min(FRAMES - 2);
                let ff = fpos - fi as f32;
                let (w0, w1) = (frame_wave(table, fi, &trig), frame_wave(table, fi + 1, &trig));
                let wave = std::array::from_fn(|j| w0[j] + (w1[j] - w0[j]) * ff);
                let slot = Slot { key, wave };
                if slots.len() < 4 {
                    slots.push(slot);
                    slots.len() - 1
                } else {
                    *next = (*next + 1) % 4;
                    slots[*next] = slot;
                    *next
                }
            }
        };
        let w = &slots[i].wave;
        let p = wrap(x) * N as f32;
        let (j, f) = ((p as usize).min(N - 1), p.fract());
        w[j] + (w[(j + 1) % N] - w[j]) * f
    })
}

/// The phase to read and the window of the sync warp, as in the synth. `tw` is the fade length.
fn warp(kind: usize, amt: f32, ph: f32, tw: f32) -> (f32, f32) {
    match kind {
        1 | 2 => {
            let s = if kind == 1 { 0.9 } else { -0.9 };
            ((ph - s * amt * sin1(ph) * (1.0 / TAU)).clamp(0.0, 0.999_999), 1.0)
        }
        3 => ((ph - 0.9 * amt * sin1(2.0 * ph) * (0.5 / TAU)).clamp(0.0, 0.999_999), 1.0),
        4 => {
            let fade = |u: f32| if u >= 1.0 { 1.0 } else { 0.5 - 0.5 * (PI * u).cos() };
            (wrap(ph * (1.0 + 7.0 * amt)), fade(ph / tw) * fade((1.0 - ph) / tw))
        }
        _ => (ph, 1.0),
    }
}

/// Two cycles of the oscillator, or more or fewer after a transposition, at the set position
/// without modulation and without unison. The sync repeat is not limited for high notes.
fn osc(v: &View, x: f32) -> f32 {
    let ratio = ((v.get("Semi") + v.get("Fine") / 100.0) / 12.0).exp2();
    let ph = wrap(x * 2.0 * ratio);
    // The fade of the sync is twelve samples at the pitch of middle C.
    let tw = (12.0 * 261.63 / 48000.0 * ratio).min(0.45);
    let (xw, win) = warp(v.get("Warp") as usize, v.get("Warp Amt"), ph, tw);
    let y = table_at(v.get("Table") as usize, v.get("Position"), xw) * win * v.get("Level");
    0.5 + 0.45 * y.clamp(-1.0, 1.0)
}

// ---------------------------------------------------------------------------------------------
// Filter and envelopes
// ---------------------------------------------------------------------------------------------

/// The response at the set cutoff, before the envelope and the key tracking. The 24 dB type is
/// a resonant stage followed by a stage with little resonance.
fn filter(v: &View, x: f32) -> f32 {
    let (hz, cut, reso) = (hz_at(x), v.get("Cutoff"), v.get("Reso"));
    let gain = match v.get("Type") as usize {
        0 => filter_gain(Pass::Low, cut, reso, hz) * filter_gain(Pass::Low, cut, 0.09, hz),
        1 => filter_gain(Pass::Low, cut, reso, hz),
        2 => filter_gain(Pass::Band, cut, reso, hz),
        3 => filter_gain(Pass::High, cut, reso, hz),
        _ => {
            // The sum of the low and high outputs: the numerator is 1 - w^2.
            let w = hz / cut;
            filter_gain(Pass::Low, cut, reso, hz) * (1.0 - w * w).abs()
        }
    };
    gain_pos(gain, 0.6, 60.0)
}

/// The envelope of the filter or the position. The release is the one of the amplitude envelope, which is not available
/// in this group, so a fixed width is drawn.
fn env(v: &View, x: f32) -> f32 {
    adsr(v.norm("Attack"), v.norm("Decay"), v.norm("Sustain"), 0.5, x)
}
