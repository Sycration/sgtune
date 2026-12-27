//! Wavetable Morph Synth: two wavetable oscillators that sweep through 16-frame tables.
//!
//! Eight tables are generated in code, as harmonic spectra, on the first `make` call and are
//! shared by all instances (`OnceLock`, so the audio thread only holds a `&'static Bank`).
//! Every frame is rendered by an inverse FFT into nine band-limited mip levels, one per octave
//! (256 harmonics in level 0, half as many in each following level, with a gentle taper over the
//! top quarter). Reading is a cubic interpolation inside a frame, a linear one between two
//! frames, and a short crossfade between two mip levels, so neither the position nor the pitch
//! produce steps. The mip level is chosen from the largest phase increment that occurs: pitch,
//! unison detune and the stretch factor of the warp.
//!
//! Each oscillator has a table, a position, a pitch offset, a level and a warp: *Bend* shifts
//! the phase with one sine period (smooth, no corners), *Twist* does the same with two periods per cycle and
//! *Sync* repeats the table 1 to 8 times per cycle, with a 12-sample fade at the cycle edges
//! instead of a hard reset. The position of both oscillators follows a position envelope and a
//! sine LFO per voice. After the unison stage (up to seven detuned, panned copies) come a
//! multimode state-variable filter with its own envelope and the amplitude envelope.

use super::{Info, Mode, Poly, Synth, Voice};
use crate::dsp::{Env, EnvRates, Rng, Svf, SvfK, pitch_hz, sin1, wrap};
use crate::live::Report;
use crate::params::{Curve::*, Defs, Smooth, Unit, choice, p, pct, secs};
use std::f32::consts::{PI, TAU};
use std::sync::OnceLock;

/// Frames between updates of modulation, filter coefficients and smoothed parameters.
const CTRL: usize = 16;
const UNI: usize = 7;

const FRAMES: usize = 16;
const TABLES: usize = 8;
/// Harmonics in mip level 0.
const H0: usize = 256;
const MIPS: usize = 9;

const TABLE_NAMES: &[&str] = &["Saw>Pulse", "Comb", "Vowels", "FM Sweep", "Bells", "Digital", "Wavefold", "Sync Sweep"];
const WARPS: &[&str] = &["Off", "Bend +", "Bend -", "Twist", "Sync"];

const PARAMS: Defs = &[
    choice("Osc A", "Table", TABLE_NAMES, 0),
    pct("Osc A", "Position", 0.0),
    p("Osc A", "Semi", -24.0, 24.0, 0.0, Int, Unit::Semi),
    p("Osc A", "Fine", -50.0, 50.0, 0.0, Lin, Unit::Cent),
    pct("Osc A", "Level", 0.8),
    choice("Osc A", "Warp", WARPS, 0),
    pct("Osc A", "Warp Amt", 0.4),
    choice("Osc B", "Table", TABLE_NAMES, 0),
    pct("Osc B", "Position", 0.5),
    p("Osc B", "Semi", -24.0, 24.0, 0.0, Int, Unit::Semi),
    p("Osc B", "Fine", -50.0, 50.0, 0.0, Lin, Unit::Cent),
    pct("Osc B", "Level", 0.0),
    choice("Osc B", "Warp", WARPS, 0),
    pct("Osc B", "Warp Amt", 0.4),
    p("Unison", "Voices", 1.0, UNI as f32, 1.0, Int, Unit::None),
    p("Unison", "Detune", 0.0, 60.0, 12.0, Lin, Unit::Cent),
    pct("Unison", "Spread", 0.6),
    p("Pos env", "Amount", -1.0, 1.0, 0.0, Lin, Unit::Pct),
    secs("Pos env", "Attack", 0.001, 8.0, 0.005),
    secs("Pos env", "Decay", 0.005, 10.0, 0.5),
    pct("Pos env", "Sustain", 0.0),
    p("Pos LFO", "Rate", 0.05, 20.0, 1.5, Exp, Unit::Hz),
    pct("Pos LFO", "Depth", 0.0),
    choice("Filter", "Type", &["LP24", "LP12", "Band", "High", "Notch"], 0),
    p("Filter", "Cutoff", 30.0, 18000.0, 6000.0, Exp, Unit::Hz),
    pct("Filter", "Reso", 0.1),
    p("Filter", "Env", -1.0, 1.0, 0.2, Lin, Unit::Pct),
    pct("Filter", "Track", 0.3),
    secs("Filter env", "Attack", 0.001, 8.0, 0.002),
    secs("Filter env", "Decay", 0.005, 10.0, 0.4),
    pct("Filter env", "Sustain", 0.3),
    secs("Amp env", "Attack", 0.001, 8.0, 0.004),
    secs("Amp env", "Decay", 0.005, 10.0, 0.4),
    pct("Amp env", "Sustain", 0.8),
    secs("Amp env", "Release", 0.005, 10.0, 0.2),
    choice("Voice", "Mode", &["Poly", "Mono", "Legato"], 0),
    pct("Voice", "Velocity", 0.5),
    pct("Voice", "Level", 0.7),
];

pub static INFO: Info = Info {
    name: "Wavetable Morph Synth",
    params: PARAMS,
    presets: &[
        ("Sweep Pluck", &[
            ("osc_a.position", 0.08), ("pos_env.amount", 0.6), ("pos_env.decay", 0.45), ("pos_env.sustain", 0.1),
            ("unison.voices", 3.0), ("unison.detune", 11.0), ("filter.cutoff", 3800.0), ("filter.env", 0.3),
            ("amp_env.decay", 0.5), ("amp_env.sustain", 0.5), ("amp_env.release", 0.25),
        ]),
        ("Vowel Choir", &[
            ("osc_a.table", 2.0), ("osc_a.position", 0.1), ("osc_b.table", 2.0), ("osc_b.position", 0.6),
            ("osc_b.semi", 12.0), ("osc_b.level", 0.3), ("pos_lfo.rate", 0.23), ("pos_lfo.depth", 0.4),
            ("unison.voices", 5.0), ("unison.detune", 16.0), ("unison.spread", 0.9), ("filter.cutoff", 7000.0),
            ("filter.env", 0.0), ("amp_env.attack", 0.45), ("amp_env.sustain", 0.9), ("amp_env.release", 1.3),
            ("voice.level", 0.5),
        ]),
        ("Bell Tower", &[
            ("osc_a.table", 4.0), ("osc_a.position", 0.25), ("osc_b.table", 3.0), ("osc_b.position", 0.35),
            ("osc_b.semi", 12.0), ("osc_b.level", 0.22), ("pos_env.amount", -0.2), ("pos_env.decay", 1.8),
            ("pos_env.sustain", 0.0), ("filter.cutoff", 11000.0), ("filter.env", 0.0), ("amp_env.decay", 2.6),
            ("amp_env.sustain", 0.0), ("amp_env.release", 1.4), ("voice.level", 0.7),
        ]),
        ("Glitch Bass", &[
            ("osc_a.table", 5.0), ("osc_a.position", 0.3), ("osc_a.warp", 3.0), ("osc_a.warp_amt", 0.5),
            ("osc_b.table", 6.0), ("osc_b.position", 0.15), ("osc_b.semi", -12.0), ("osc_b.level", 0.5),
            ("pos_env.amount", 0.4), ("pos_env.decay", 0.2), ("filter.cutoff", 700.0), ("filter.reso", 0.3),
            ("filter.env", 0.6), ("filter_env.decay", 0.22), ("filter_env.sustain", 0.1), ("amp_env.sustain", 0.9),
            ("amp_env.release", 0.1), ("voice.mode", 2.0), ("voice.level", 0.65),
        ]),
        ("Sync Lead", &[
            ("osc_a.table", 7.0), ("osc_a.position", 0.2), ("osc_a.warp", 4.0), ("osc_a.warp_amt", 0.35),
            ("osc_b.table", 0.0), ("osc_b.position", 0.4), ("osc_b.semi", 7.0), ("osc_b.level", 0.3),
            ("pos_env.amount", 0.3), ("pos_env.decay", 0.8), ("pos_env.sustain", 0.4), ("pos_lfo.rate", 5.5),
            ("pos_lfo.depth", 0.06), ("unison.voices", 3.0), ("unison.detune", 14.0), ("filter.cutoff", 4500.0),
            ("amp_env.release", 0.3), ("voice.level", 0.6),
        ]),
        ("Fold Keys", &[
            ("osc_a.table", 6.0), ("osc_a.position", 0.1), ("osc_b.table", 1.0), ("osc_b.position", 0.25),
            ("osc_b.semi", 12.0), ("osc_b.level", 0.3), ("pos_env.amount", 0.7), ("pos_env.attack", 0.001),
            ("pos_env.decay", 0.35), ("pos_env.sustain", 0.15), ("filter.cutoff", 5200.0), ("filter.env", 0.25),
            ("amp_env.decay", 1.1), ("amp_env.sustain", 0.1), ("amp_env.release", 0.35), ("voice.velocity", 0.8),
        ]),
        ("Comb Drift", &[
            ("osc_a.table", 1.0), ("osc_a.position", 0.2), ("osc_a.fine", -6.0), ("osc_b.table", 1.0),
            ("osc_b.position", 0.5), ("osc_b.fine", 6.0), ("osc_b.level", 0.6), ("osc_b.warp", 1.0),
            ("osc_b.warp_amt", 0.5), ("pos_lfo.rate", 0.14), ("pos_lfo.depth", 0.5), ("unison.voices", 5.0),
            ("unison.detune", 20.0), ("unison.spread", 1.0), ("filter.type", 1.0), ("filter.cutoff", 2600.0),
            ("filter.env", 0.1), ("amp_env.attack", 0.7), ("amp_env.sustain", 1.0), ("amp_env.release", 1.8),
            ("voice.level", 0.55),
        ]),
    ],
    pads: &[],
    home: 48,
    graphs: crate::graphs::wavetable::GRAPHS,
    make: |sr| Box::new(Wavetable::new(sr)),
};

// ---------------------------------------------------------------------------------------------
// The tables
// ---------------------------------------------------------------------------------------------

const fn harmonics(mip: usize) -> usize {
    H0 >> mip
}

/// Samples in one cycle of a mip level: eight per top harmonic, at least 128.
const fn size(mip: usize) -> usize {
    let n = 4 * harmonics(mip);
    if n < 128 { 128 } else { n }
}

/// All frames of all tables in all mip levels. A cycle of `n` samples is stored with three
/// guard samples (`x[n-1]`, `x[0..n]`, `x[0]`, `x[1]`), so cubic reads never wrap.
struct Bank {
    data: Vec<f32>,
    base: [usize; MIPS],
}

static BANK: OnceLock<Bank> = OnceLock::new();

/// The shared tables; built on the first call, which has to be made outside the audio thread.
fn bank() -> &'static Bank {
    BANK.get_or_init(Bank::build)
}

impl Bank {
    fn frame(&self, table: usize, frame: usize, mip: usize) -> &[f32] {
        let len = size(mip) + 3;
        let at = self.base[mip] + (table * FRAMES + frame) * len;
        &self.data[at..at + len]
    }

    fn build() -> Self {
        let mut base = [0; MIPS];
        let mut total = 0;
        for (m, b) in base.iter_mut().enumerate() {
            *b = total;
            total += TABLES * FRAMES * (size(m) + 3);
        }
        let mut data = vec![0.0; total];
        let tw_len = size(0);
        let tw = twiddles(tw_len);
        let (mut re, mut im) = (vec![0.0f32; tw_len], vec![0.0f32; tw_len]);
        let mut sp = [[[0.0f32; H0 + 1]; 2]; 2];
        for t in 0..TABLES {
            for pair in 0..FRAMES / 2 {
                for (k, [a, b]) in sp.iter_mut().enumerate() {
                    frame_spectrum(t, (pair * 2 + k) as f32 / (FRAMES - 1) as f32, a, b);
                }
                let mut scale = [1.0f32; 2];
                for (m, &mip_base) in base.iter().enumerate() {
                    let (n, hm) = (size(m), harmonics(m));
                    re[..n].fill(0.0);
                    im[..n].fill(0.0);
                    // Frame A in the real and frame B in the imaginary part of one transform.
                    for h in 1..=hm {
                        let g = taper(h, hm);
                        let (xa, ya, xb, yb) = (sp[0][0][h] * g, sp[0][1][h] * g, sp[1][0][h] * g, sp[1][1][h] * g);
                        re[h] = 0.5 * (xa + yb);
                        im[h] = 0.5 * (xb - ya);
                        re[n - h] = 0.5 * (xa - yb);
                        im[n - h] = 0.5 * (ya + xb);
                    }
                    ifft(&mut re[..n], &mut im[..n], &tw);
                    for (k, x) in [&re, &im].into_iter().enumerate() {
                        let x = &x[..n];
                        if m == 0 {
                            let peak = x.iter().fold(0.0f32, |a, b| a.max(b.abs()));
                            let rms = (x.iter().map(|v| v * v).sum::<f32>() / n as f32).sqrt();
                            scale[k] = 1.0 / (0.4 * peak + 0.96 * rms).max(1e-6);
                        }
                        let at = mip_base + (t * FRAMES + pair * 2 + k) * (n + 3);
                        let dst = &mut data[at..at + n + 3];
                        dst[0] = x[n - 1] * scale[k];
                        for (d, s) in dst[1..=n].iter_mut().zip(x) {
                            *d = s * scale[k];
                        }
                        dst[n + 1] = x[0] * scale[k];
                        dst[n + 2] = x[1] * scale[k];
                    }
                }
            }
        }
        Self { data, base }
    }
}

/// Weight of harmonic `h` of `hm`: 1 up to three quarters, then a raised-cosine fade.
fn taper(h: usize, hm: usize) -> f32 {
    let start = 0.75 * hm as f32;
    let h = h as f32;
    if h <= start {
        1.0
    } else {
        0.5 + 0.5 * (PI * (h - start) / (0.25 * hm as f32 + 1.0)).cos()
    }
}

/// In-place inverse transform (positive exponent, no scaling) for any power-of-two length up to
/// `twiddles(..).len()`. Entry `half + k` of `tw` is `cos, sin` of `pi k / half`, so every stage
/// reads a contiguous run.
fn ifft(re: &mut [f32], im: &mut [f32], tw: &[(f32, f32)]) {
    let n = re.len();
    let bits = n.trailing_zeros();
    for i in 0..n {
        let j = i.reverse_bits() >> (usize::BITS - bits);
        if j > i {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut half = 1;
    while half < n {
        let w = &tw[half..2 * half];
        for (rb, ib) in re.chunks_exact_mut(2 * half).zip(im.chunks_exact_mut(2 * half)) {
            let (r0, r1) = rb.split_at_mut(half);
            let (i0, i1) = ib.split_at_mut(half);
            for k in 0..half {
                let (c, s) = w[k];
                let tr = r1[k] * c - i1[k] * s;
                let ti = r1[k] * s + i1[k] * c;
                r1[k] = r0[k] - tr;
                i1[k] = i0[k] - ti;
                r0[k] += tr;
                i0[k] += ti;
            }
        }
        half *= 2;
    }
}

/// The twiddle factors for `ifft` up to length `n`.
fn twiddles(n: usize) -> Vec<(f32, f32)> {
    let mut tw = vec![(1.0, 0.0); n];
    let mut half = 1;
    while half < n {
        for k in 0..half {
            let (s, c) = (PI * k as f32 / half as f32).sin_cos();
            tw[half + k] = (c, s);
        }
        half *= 2;
    }
    tw
}

/// Deterministic pseudo-random value in 0..1 for a harmonic number and a seed.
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

/// Sine and cosine coefficients (`a[h]`, `b[h]` for `h` in 1..=H0) of frame position `t` in 0..1.
fn frame_spectrum(table: usize, t: f32, a: &mut [f32; H0 + 1], b: &mut [f32; H0 + 1]) {
    a.fill(0.0);
    b.fill(0.0);
    let set = |a: &mut [f32; H0 + 1], b: &mut [f32; H0 + 1], h: usize, amp: f32, phase: f32| {
        let (s, c) = phase.sin_cos();
        a[h] = amp * s;
        b[h] = amp * c;
    };
    match table {
        // A falling saw that becomes a square and then a pulse that narrows to 6 percent.
        0 => {
            let mix = (t / 0.3).min(1.0);
            let w = if t < 0.3 { 0.5 } else { 0.5 - 0.44 * (t - 0.3) / 0.7 };
            for h in 1..=H0 {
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
            for h in 1..=H0 {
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
            for h in 1..=H0 {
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

// ---------------------------------------------------------------------------------------------
// Oscillator
// ---------------------------------------------------------------------------------------------

/// Mip levels to read: a finer one, a safe one and the weight of the finer one.
type Mips = (usize, usize, f32);

/// Chooses the mip levels for the largest phase increment `dt` that is read.
///
/// Level `m` is free of aliasing when `dt` is at most `0.5 / (H0 >> m)`. In the last 15 percent
/// of the octave below that limit the finer level is faded out, so no step is heard.
fn pick_mips(dt: f32) -> Mips {
    let l = (2.0 * H0 as f32 * dt).max(1e-9).log2();
    if l <= 0.0 {
        return (0, 0, 0.0);
    }
    let lo = l.floor();
    let safe = (lo as usize + 1).min(MIPS - 1);
    let fine = (lo as usize).min(MIPS - 1);
    let u = l - lo;
    if u < 0.15 && fine != safe { (fine, safe, 1.0 - u / 0.15) } else { (safe, safe, 0.0) }
}

/// Reads two frames at `x` in 0..1 with a cubic interpolation and mixes them with `ff`.
#[inline]
fn read2(f0: &[f32], f1: &[f32], n: usize, x: f32, ff: f32) -> f32 {
    let pos = x * n as f32;
    let i = (pos as usize).min(n - 1);
    let f = pos - i as f32;
    let f2 = f * f;
    let f3 = f2 * f;
    let w0 = -0.5 * f3 + f2 - 0.5 * f;
    let w1 = 1.5 * f3 - 2.5 * f2 + 1.0;
    let w2 = -1.5 * f3 + 2.0 * f2 + 0.5 * f;
    let w3 = 0.5 * f3 - 0.5 * f2;
    let (a, b) = (&f0[i..i + 4], &f1[i..i + 4]);
    let s0 = a[0] * w0 + a[1] * w1 + a[2] * w2 + a[3] * w3;
    let s1 = b[0] * w0 + b[1] * w1 + b[2] * w2 + b[3] * w3;
    s0 + (s1 - s0) * ff
}

/// Warp of the cycle phase `ph`: the phase to read and a window that is 1 except for sync.
///
/// `amt` is the amount for bend and twist and the repeat ratio for sync; `tw` is the fade
/// length of sync in cycles.
#[inline]
fn warp(kind: usize, amt: f32, ph: f32, tw: f32) -> (f32, f32) {
    match kind {
        1 | 2 => {
            let s = if kind == 1 { 0.9 } else { -0.9 };
            ((ph - s * amt * sin1(ph) * (1.0 / TAU)).clamp(0.0, 0.999_999), 1.0)
        }
        3 => ((ph - 0.9 * amt * sin1(2.0 * ph) * (0.5 / TAU)).clamp(0.0, 0.999_999), 1.0),
        4 => {
            let fade = |u: f32| if u >= 1.0 { 1.0 } else { 0.5 - 0.5 * (PI * u).cos() };
            (wrap(ph * amt), fade(ph / tw) * fade((1.0 - ph) / tw))
        }
        _ => (ph, 1.0),
    }
}

/// The largest stretch of the phase increment that a warp causes.
fn stretch(kind: usize, amt: f32) -> f32 {
    match kind {
        1..=3 => 1.0 + 3.0 * amt,
        // The fades at the cycle edges add about two harmonics of the cycle on each side.
        4 => amt + 2.0,
        _ => 1.0,
    }
}

// ---------------------------------------------------------------------------------------------
// Voices
// ---------------------------------------------------------------------------------------------

struct V {
    pitch: f32,
    vel: f32,
    amp: Env,
    filt: Env,
    pos_env: Env,
    lfo: f32,
    ph: [[f32; UNI]; 2],
    /// Position now and its change per frame until the next control update.
    pos: [f32; 2],
    step: [f32; 2],
    mips: [Mips; 2],
    /// Warp amount, or the repeat ratio with sync.
    wpar: [f32; 2],
    fl: [Svf; 2],
    fr: [Svf; 2],
    k: SvfK,
    flat: SvfK,
    /// The present cutoff.
    hz: f32,
    fresh: bool,
}

impl Voice for V {
    fn start(&mut self, pitch: u8, vel: f32, legato: bool) {
        self.pitch = pitch as f32;
        self.vel = vel;
        if self.amp.idle() {
            self.fresh = true;
            self.lfo = 0.0;
            self.fl = Default::default();
            self.fr = Default::default();
        }
        if !legato {
            self.amp.trigger();
            self.filt.trigger();
            self.pos_env.trigger();
        }
    }
    fn release(&mut self) {
        self.amp.release();
        self.filt.release();
        self.pos_env.release();
    }
    fn idle(&self) -> bool {
        self.amp.idle()
    }
}

struct Wavetable {
    sr: f32,
    bank: &'static Bank,
    par: Smooth,
    poly: Poly<V>,
    /// Frames since the last control update; kept across `render` calls.
    tick: usize,
    env_a: EnvRates,
    env_f: EnvRates,
    env_p: EnvRates,
}

impl Wavetable {
    fn new(sr: f32) -> Self {
        let bank = bank();
        let mut rng = Rng::new(31);
        let phases: Vec<[[f32; UNI]; 2]> =
            (0..12).map(|_| std::array::from_fn(|_| std::array::from_fn(|_| rng.uni()))).collect();
        let e = EnvRates::new(0.01, 0.1, 1.0, 0.1, sr);
        Self {
            sr,
            bank,
            par: Smooth::new(PARAMS),
            poly: Poly::new(12, |i| V {
                pitch: 60.0,
                vel: 0.0,
                amp: Env::default(),
                filt: Env::default(),
                pos_env: Env::default(),
                lfo: 0.0,
                ph: phases[i],
                pos: [0.0; 2],
                step: [0.0; 2],
                mips: [(0, 0, 0.0); 2],
                wpar: [0.0; 2],
                fl: Default::default(),
                fr: Default::default(),
                k: SvfK::default(),
                flat: SvfK::default(),
                hz: 0.0,
                fresh: true,
            }),
            tick: 0,
            env_a: e,
            env_f: e,
            env_p: e,
        }
    }

    fn control(&mut self) {
        self.par.step();
        let v = &self.par.now;
        let rel = v[34];
        self.env_p = EnvRates::new(v[18], v[19], v[20], rel, self.sr);
        self.env_f = EnvRates::new(v[28], v[29], v[30], rel, self.sr);
        self.env_a = EnvRates::new(v[31], v[32], v[33], rel, self.sr);
    }
}

impl Synth for Wavetable {
    fn set_params(&mut self, v: &[f32], jump: bool) {
        self.par.set(v, jump);
        let mode = [Mode::Poly, Mode::Mono, Mode::Legato][(v[35] as usize).min(2)];
        if mode != self.poly.mode {
            self.poly.release_all();
            self.poly.mode = mode;
        }
    }
    fn note_on(&mut self, pitch: u8, vel: f32) {
        self.poly.note_on(pitch, vel);
    }
    fn note_off(&mut self, pitch: u8) {
        self.poly.note_off(pitch);
    }

    fn render(&mut self, l: &mut [f32], r: &mut [f32]) {
        l.fill(0.0);
        r.fill(0.0);
        let mut at = 0;
        while at < l.len() {
            let ctl = self.tick == 0;
            if ctl {
                self.control();
            }
            let n = (CTRL - self.tick).min(l.len() - at);
            self.tick = (self.tick + n) % CTRL;
            self.voices(&mut l[at..at + n], &mut r[at..at + n], ctl);
            at += n;
        }
    }

    // The envelopes of the amplitude, the filter and the position, the phase of the LFO, and the
    // cutoff in Hz.
    fn live(&self, out: &mut Report) {
        if let Some(vo) = self.poly.latest() {
            let v = &self.par.now;
            (out[0], out[1], out[2]) = (vo.amp.at(v[33]), vo.filt.at(v[30]), vo.pos_env.at(v[20]));
            (out[3], out[4]) = (vo.lfo, vo.hz);
        }
    }
}

/// The settings of one oscillator, as read from the parameters for one block.
struct Osc {
    table: usize,
    pos: f32,
    ratio: f32,
    gain: f32,
    warp: usize,
    amt: f32,
}

impl Wavetable {
    fn voices(&mut self, l: &mut [f32], r: &mut [f32], ctl: bool) {
        let v = &self.par.now;
        let sr = self.sr;
        let bank = self.bank;
        let uni = v[14] as usize;
        let norm = 1.0 / (uni as f32).sqrt();
        let level = v[37] * v[37] * 1.44;
        let osc: [Osc; 2] = std::array::from_fn(|o| {
            let q = &v[o * 7..o * 7 + 7];
            Osc {
                table: (q[0] as usize).min(TABLES - 1),
                pos: q[1],
                ratio: ((q[2] + q[3] / 100.0) / 12.0).exp2(),
                gain: q[4] * norm,
                warp: q[5] as usize,
                amt: q[6],
            }
        });
        let mut det = [1.0; UNI];
        let mut pan = [(0.707, 0.707); UNI];
        if uni > 1 {
            for i in 0..uni {
                let x = i as f32 / (uni - 1) as f32 * 2.0 - 1.0;
                det[i] = (x * v[15] / 1200.0).exp2();
                let a = (x * v[16] + 1.0) * std::f32::consts::FRAC_PI_4;
                pan[i] = (a.cos(), a.sin());
            }
        }
        let det_max = det[uni - 1].max(1.0);
        let (pos_amt, lfo_rate, lfo_depth) = (v[17], v[21], v[22]);
        let (kind, cutoff, reso, f_env, track) = (v[23] as usize, v[24], v[25], v[26], v[27]);
        let vel_sens = v[36];
        // The band output is scaled to a peak of about 1 at the cutoff.
        let band_k = 2.0 - 1.96 * reso.clamp(0.0, 1.0).sqrt();

        for vo in &mut self.poly.voices {
            if vo.amp.idle() {
                continue;
            }
            if ctl || vo.fresh {
                if ctl {
                    vo.lfo = wrap(vo.lfo + lfo_rate * CTRL as f32 / sr);
                }
                let m = pos_amt * vo.pos_env.level + lfo_depth * sin1(vo.lfo);
                for (o, s) in osc.iter().enumerate() {
                    let target = (s.pos + m).clamp(0.0, 1.0);
                    if vo.fresh {
                        vo.pos[o] = target;
                        vo.step[o] = 0.0;
                    } else {
                        vo.step[o] = (target - vo.pos[o]) / CTRL as f32;
                    }
                    let dt = pitch_hz(vo.pitch) / sr * s.ratio * det_max;
                    // The repeated table is kept below an eighth of the sample rate.
                    vo.wpar[o] = if s.warp == 4 { (1.0 + 7.0 * s.amt).min((0.12 / dt).max(1.0)) } else { s.amt };
                    vo.mips[o] = pick_mips(dt * stretch(s.warp, vo.wpar[o]));
                }
                let oct = f_env * vo.filt.level * 6.0 * (1.0 - vel_sens + vel_sens * vo.vel)
                    + track * (vo.pitch - 60.0) / 12.0;
                let hz = (cutoff * oct.exp2()).clamp(20.0, 19000.0);
                vo.hz = hz;
                vo.k = SvfK::new(hz, reso, sr);
                vo.flat = SvfK::new(hz, 0.09, sr);
                vo.fresh = false;
            }
            let dt0 = pitch_hz(vo.pitch) / sr;
            let amp = level * (1.0 - vel_sens + vel_sens * vo.vel * vo.vel);
            for (l, r) in l.iter_mut().zip(r.iter_mut()) {
                let (mut x, mut y) = (0.0, 0.0);
                for (o, s) in osc.iter().enumerate() {
                    if s.gain <= 0.0 {
                        continue;
                    }
                    vo.pos[o] = (vo.pos[o] + vo.step[o]).clamp(0.0, 1.0);
                    let fpos = vo.pos[o] * (FRAMES - 1) as f32;
                    let fi = (fpos as usize).min(FRAMES - 2);
                    let ff = fpos - fi as f32;
                    let (fine, safe, wf) = vo.mips[o];
                    let (n_f, n_s) = (size(fine), size(safe));
                    let (a0, a1) = (bank.frame(s.table, fi, fine), bank.frame(s.table, fi + 1, fine));
                    let (b0, b1) = (bank.frame(s.table, fi, safe), bank.frame(s.table, fi + 1, safe));
                    let dt = dt0 * s.ratio;
                    let tw = (12.0 * dt).min(0.45);
                    for u in 0..uni {
                        let d = (dt * det[u]).min(0.45);
                        vo.ph[o][u] = wrap(vo.ph[o][u] + d);
                        let (xw, win) = warp(s.warp, vo.wpar[o], vo.ph[o][u], tw);
                        let mut c = read2(b0, b1, n_s, xw, ff);
                        if wf > 0.0 {
                            c += (read2(a0, a1, n_f, xw, ff) - c) * wf;
                        }
                        c *= s.gain * win;
                        x += c * pan[u].0;
                        y += c * pan[u].1;
                    }
                }
                let pick = |o: (f32, f32, f32)| match kind {
                    0 | 1 => o.0,
                    2 => o.1 * band_k,
                    3 => o.2,
                    _ => o.0 + o.2,
                };
                x = pick(vo.fl[0].run(x, &vo.k));
                y = pick(vo.fr[0].run(y, &vo.k));
                if kind == 0 {
                    // The second stage has no resonance, so the peak is not doubled.
                    x = vo.fl[1].run(x, &vo.flat).0;
                    y = vo.fr[1].run(y, &vo.flat).0;
                }
                vo.filt.next(&self.env_f);
                vo.pos_env.next(&self.env_p);
                let a = vo.amp.next(&self.env_a) * amp;
                // The path is linear, so that no harmonics are created above the band limit.
                *l += x.clamp(-4.0, 4.0) * a;
                *r += y.clamp(-4.0, 4.0) * a;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::spectrum;
    use crate::synth::{Kind, Patch, render_note};

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
    }

    /// Distance of two frames of mip 2 (equal lengths), as a fraction of their level.
    fn dist(t0: usize, f0: usize, t1: usize, f1: usize) -> f32 {
        let b = bank();
        let (x, y) = (b.frame(t0, f0, 2), b.frame(t1, f1, 2));
        let d: Vec<f32> = x[1..=size(2)].iter().zip(&y[1..=size(2)]).map(|(a, b)| a - b).collect();
        rms(&d) / rms(&x[1..=size(2)]).max(rms(&y[1..=size(2)]))
    }

    #[test]
    fn building_the_tables_is_fast() {
        let t = std::time::Instant::now();
        let b = Bank::build();
        let ms = t.elapsed().as_secs_f32() * 1000.0;
        assert!(b.data.iter().all(|v| v.is_finite()));
        assert!(ms < 50.0);
    }

    #[test]
    fn tables_are_different_and_morph_smoothly() {
        for a in 0..TABLES {
            for b in a + 1..TABLES {
                let mean: f32 = (0..FRAMES).map(|f| dist(a, f, b, f)).sum::<f32>() / FRAMES as f32;
                assert!(mean > 0.35, "tables {a} and {b} are too alike: {mean}");
            }
            assert!(dist(a, 0, a, FRAMES - 1) > 0.3, "table {a} does not change");
            for f in 1..FRAMES {
                let d = dist(a, f - 1, a, f);
                assert!(d > 0.003 && d < 1.2, "table {a} frame {f}: step {d}");
            }
        }
    }

    #[test]
    fn frame_levels_are_even() {
        let b = bank();
        for t in 0..TABLES {
            for f in 0..FRAMES {
                let x = &b.frame(t, f, 0)[1..=size(0)];
                let (pk, r) = (x.iter().fold(0.0f32, |a, v| a.max(v.abs())), rms(x));
                assert!(pk < 1.8 && r > 0.25 && r < 0.75, "table {t} frame {f}: peak {pk} rms {r}");
            }
        }
    }

    #[test]
    fn fm_spectrum_matches_bessel() {
        let (mut a, mut b) = ([0.0; H0 + 1], [0.0; H0 + 1]);
        frame_spectrum(3, 1.0, &mut a, &mut b);
        // sin(x + 9 sin x) written out at a few points.
        let x = 0.3f32;
        let direct = (TAU * x + 9.0 * (TAU * x).sin()).sin();
        let sum: f32 = (1..=62).map(|h| b[h] * (TAU * x * h as f32).sin()).sum();
        assert!((direct - sum).abs() < 1e-3, "{direct} {sum}");
    }

    /// Share of the energy that is not at a harmonic of `hz` (aliasing and other noise), in dB.
    fn inharmonic_db(l: &[f32], hz: f32) -> f32 {
        let n = 16384;
        let s = spectrum(&l[l.len() - n..]);
        let bin = 48000.0 / n as f32;
        let (mut bad, mut all) = (0.0f32, 0.0f32);
        for (i, m) in s.iter().enumerate().skip(8) {
            let h = (i as f32 * bin / hz).round().max(1.0);
            let near = (i as f32 * bin - h * hz).abs() < 12.0 * bin;
            all += m * m;
            if !near {
                bad += m * m;
            }
        }
        10.0 * (bad / all).log10()
    }

    #[test]
    fn high_notes_do_not_alias() {
        let k = Kind::Wavetable;
        for table in 0..TABLES {
            for (warp, amt) in [(0.0, 0.0), (1.0, 0.8), (3.0, 1.0), (4.0, 0.3)] {
                for pitch in [84u8, 100, 108] {
                    let mut p = Patch::preset(k, 0).1;
                    let set = |p: &mut Patch, id: &str, v: f32| {
                        let i = PARAMS.iter().position(|d| d.id() == id).unwrap();
                        p.values[i] = v;
                    };
                    set(&mut p, "osc_a.table", table as f32);
                    set(&mut p, "osc_a.position", 0.55);
                    set(&mut p, "osc_a.warp", warp);
                    set(&mut p, "osc_a.warp_amt", amt);
                    set(&mut p, "unison.voices", 1.0);
                    set(&mut p, "filter.cutoff", 18000.0);
                    set(&mut p, "filter.env", 0.0);
                    set(&mut p, "filter.track", 0.0);
                    set(&mut p, "pos_env.amount", 0.0);
                    set(&mut p, "amp_env.attack", 0.001);
                    let (l, _) = render_note(&p, 48000.0, pitch, 1.0, 1.0);
                    let hz = pitch_hz(pitch as f32);
                    let db = inharmonic_db(&l, hz);
                    assert!(db < -52.0, "table {table} warp {warp} amt {amt} pitch {pitch}: {db:.1} dB");
                }
            }
        }
    }

    #[test]
    fn position_sweep_has_no_steps() {
        // Reads at neighbouring positions of every table differ by a small amount only.
        let b = bank();
        for t in 0..TABLES {
            for mip in [0, 3, 6] {
                let n = size(mip);
                let mut prev: Option<Vec<f32>> = None;
                for i in 0..=400 {
                    let fpos = i as f32 / 400.0 * (FRAMES - 1) as f32;
                    let fi = (fpos as usize).min(FRAMES - 2);
                    let ff = fpos - fi as f32;
                    let (f0, f1) = (b.frame(t, fi, mip), b.frame(t, fi + 1, mip));
                    let w: Vec<f32> = (0..64).map(|k| read2(f0, f1, n, k as f32 / 64.0, ff)).collect();
                    if let Some(p) = &prev {
                        let d: f32 = w.iter().zip(p).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
                        assert!(d < 0.12, "table {t} mip {mip} step {i}: {d}");
                    }
                    prev = Some(w);
                }
            }
        }
    }
}
