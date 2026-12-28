//! The wavetables and noises of the Wavetable Morph Synth.
//!
//! The tables are generated in code, as harmonic spectra, on the first call of [`bank`], and are
//! shared by all instances (`OnceLock`, so the audio thread only holds a `&'static Bank`).
//! Every frame is rendered by an inverse FFT into nine band-limited mip levels, one per octave
//! (256 harmonics in level 0, half as many in each following level, with a gentle taper over the
//! top quarter).

use crate::dsp::{OnePole, Rng, Svf, SvfK};
use std::f32::consts::{PI, TAU};
use std::sync::OnceLock;

pub const FRAMES: usize = 16;
pub const TABLES: usize = 16;
/// Harmonics in mip level 0.
pub const H0: usize = 256;
pub const MIPS: usize = 9;

pub const TABLE_NAMES: &[&str] = &[
    "Saw>Pulse", "Comb", "Vowels", "FM Sweep", "Bells", "Digital", "Wavefold", "Sync Sweep", "Basic Waves", "Harmonics",
    "Drawbars", "Reso Saw", "Formant", "Random Walk", "Hollow", "Two Peaks",
];

const fn harmonics(mip: usize) -> usize {
    H0 >> mip
}

/// Samples in one cycle of a mip level: eight per top harmonic, at least 128.
pub const fn size(mip: usize) -> usize {
    let n = 4 * harmonics(mip);
    if n < 128 { 128 } else { n }
}

/// All frames of all tables in all mip levels. A cycle of `n` samples is stored with three
/// guard samples (`x[n-1]`, `x[0..n]`, `x[0]`, `x[1]`), so cubic reads never wrap.
pub struct Bank {
    data: Vec<f32>,
    base: [usize; MIPS],
}

static BANK: OnceLock<Bank> = OnceLock::new();

/// The shared tables; built on the first call, which has to be made outside the audio thread.
pub fn bank() -> &'static Bank {
    BANK.get_or_init(Bank::build)
}

impl Bank {
    #[inline]
    pub fn frame(&self, table: usize, frame: usize, mip: usize) -> &[f32] {
        let len = size(mip) + 3;
        let at = self.base[mip] + (table * FRAMES + frame) * len;
        &self.data[at..at + len]
    }

    pub fn build() -> Self {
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
pub fn hash(h: usize, seed: u32) -> f32 {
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
pub fn frame_spectrum(table: usize, t: f32, a: &mut [f32; H0 + 1], b: &mut [f32; H0 + 1]) {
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
        7 => {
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
        // Sine, triangle, saw and square, one after the other.
        8 => {
            let at = (t * 3.0).min(2.999);
            let (i, f) = (at as usize, at.fract());
            let wave = |k: usize, h: usize| {
                let (hf, odd) = (h as f32, h % 2 == 1);
                match k {
                    0 => (h == 1) as u8 as f32,
                    1 if odd => (if h % 4 == 1 { 0.81 } else { -0.81 }) / (hf * hf),
                    2 => 0.64 / hf,
                    3 if odd => 1.0 / hf,
                    _ => 0.0,
                }
            };
            for h in 1..=H0 {
                b[h] = wave(i, h) * (1.0 - f) + wave(i + 1, h) * f;
            }
        }
        // Single harmonics from 1 to 16 over a quiet fundamental.
        9 => {
            let at = 1.0 + 15.0 * t;
            for h in 1..=18 {
                b[h] = (1.0 - (h as f32 - at).abs() / 1.7).max(0.0) + if h == 1 { 0.25 } else { 0.0 };
            }
        }
        // The nine drawbars of an organ, added one after the other.
        10 => {
            for (i, h) in [2, 4, 1, 3, 6, 8, 12, 16, 10].into_iter().enumerate() {
                b[h] = (t * 8.0 + 1.0 - i as f32).clamp(0.0, 1.0) * if h == 1 { 1.0 } else { 0.8 };
            }
        }
        // A saw below a resonance, which is moved from the 2nd to the 48th harmonic.
        11 => {
            let at = 2.0 * 24f32.powf(t);
            for h in 1..=H0 {
                let x = h as f32 / at;
                b[h] = 1.0 / (h as f32) / ((1.0 - x * x).powi(2) + (0.18 * x).powi(2)).sqrt();
            }
        }
        // A cluster of harmonics that is moved up, as in a voice with a single formant.
        12 => {
            let at = 1.0 + 30.0 * t * t;
            for h in 1..=H0 {
                let d = (h as f32 - at) / (1.0 + 0.16 * at);
                b[h] = (-0.5 * d * d).exp() + if h == 1 { 0.25 } else { 0.0 };
            }
        }
        // Every harmonic has a random course of its own.
        13 => {
            for h in 1..=96 {
                let at = t * 5.0;
                let (i, f) = (at as u32, at.fract());
                let f = f * f * (3.0 - 2.0 * f);
                let of = |k: u32| hash(h, 200 + k).powi(3);
                set(a, b, h, (of(i) * (1.0 - f) + of(i + 1) * f) / (h as f32).powf(0.4), TAU * hash(h, 99));
            }
        }
        // Odd harmonics, to which the even ones are added while the upper ones become weaker.
        14 => {
            for h in 1..=H0 {
                let even = if h % 2 == 0 { t } else { 1.0 };
                set(a, b, h, even / (h as f32).powf(0.7 + 1.1 * t), PI * 0.5 * (h / 2 % 2) as f32);
            }
        }
        // Two peaks that cross each other.
        _ => {
            for h in 1..=H0 {
                let peak = |at: f32| (-0.5 * ((h as f32 - at) / (0.6 + 0.08 * at)).powi(2)).exp();
                b[h] = peak(2.0 + 28.0 * t) + 0.8 * peak(14.0 - 11.0 * t) + if h == 1 { 0.5 } else { 0.0 };
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Noises
// ---------------------------------------------------------------------------------------------

pub const NOISE_NAMES: &[&str] = &["White", "Pink", "Brown", "Blue", "Breath", "Wind", "Crackle", "Metal", "Machine", "Sizzle"];
/// The length of each noise in frames; 1.4 seconds at 48 kHz.
pub const NOISE: usize = 1 << 16;

static NOISES: OnceLock<Vec<Vec<f32>>> = OnceLock::new();

/// The noises, each with four guard frames, so that reads never wrap. As with [`bank`], the first call has to
/// be made outside the audio thread.
pub fn noises() -> &'static [Vec<f32>] {
    NOISES.get_or_init(|| (0..NOISE_NAMES.len()).map(noise).collect())
}

fn noise(kind: usize) -> Vec<f32> {
    const FADE: usize = 2048;
    let mut rng = Rng::new(900 + kind as u32);
    let sr = 48000.0;
    let mut low: [OnePole; 3] = Default::default();
    let mut sv: [Svf; 4] = Default::default();
    let mut hold = 0.0;
    let k = |hz: f32| OnePole::coef(hz, sr);
    let tuned = |hz: f32, damp: f32| SvfK::damped(hz, damp, sr);
    let metal: [SvfK; 4] = [tuned(2350.0, 0.004), tuned(3710.0, 0.004), tuned(5570.0, 0.003), tuned(8130.0, 0.003)];
    let breath = [tuned(1700.0, 0.7), tuned(4200.0, 0.5)];
    let pink = [k(40.0), k(400.0), k(4000.0)];
    let (deep, high, click) = (k(20.0), k(6000.0), tuned(3200.0, 0.8));
    let mut x: Vec<f32> = (0..NOISE + FADE).map(|i| {
        let w = rng.bi();
        let t = i as f32 / NOISE as f32;
        match kind {
            0 => w,
            1 => low[0].lp(w, pink[0]) * 7.0 + low[1].lp(w, pink[1]) * 2.4 + low[2].lp(w, pink[2]) * 0.7 + w * 0.1,
            2 => low[0].lp(w, deep),
            3 => low[0].hp(w, high),
            4 => sv[0].band(w, &breath[0]) + 0.6 * sv[1].band(w, &breath[1]) + 0.05 * w,
            5 => {
                // The pitch of the wind is changed slowly; a whole number of cycles is in the loop.
                let hz = 500.0 * (0.9 * (TAU * 2.0 * t).sin() + 0.5 * (TAU * 5.0 * t).sin()).exp2();
                sv[0].band(w, &tuned(hz, 0.25))
            }
            6 => {
                let hit = if rng.uni() < 0.0006 { rng.bi() * 30.0 } else { 0.0 };
                sv[0].band(hit, &click) + 0.01 * w
            }
            7 => metal.iter().zip(&mut sv).map(|(k, s)| s.band(w, k)).sum(),
            8 => {
                // Steps at 94 Hz with a little noise.
                if i % 32 == 0 {
                    hold = hash(i / 32 % 16, 5) * 2.0 - 1.0;
                }
                hold + 0.1 * w
            }
            _ => {
                let gate = if hash(i / 180, 8) > 0.6 { 1.0 } else { 0.15 };
                low[1].hp(w, high) * gate
            }
        }
    })
    .collect();
    // The end is faded into the part before the start, so that the loop is not heard.
    for i in 0..FADE {
        let f = (i as f32 / FADE as f32 * PI * 0.5).sin();
        x[i] = x[i] * f + x[NOISE + i] * (1.0 - f * f).sqrt();
    }
    x.truncate(NOISE);
    let mean = x.iter().sum::<f32>() / NOISE as f32;
    x.iter_mut().for_each(|x| *x -= mean);
    let rms = (x.iter().map(|x| x * x).sum::<f32>() / NOISE as f32).sqrt();
    x.iter_mut().for_each(|x| *x = (*x * 0.3 / rms).clamp(-1.5, 1.5));
    x.extend_from_within(..4);
    x
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(ms < 100.0, "{ms}");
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
                assert!(pk < 1.85 && r > 0.25 && r < 0.75, "table {t} frame {f}: peak {pk} rms {r}");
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

    #[test]
    fn noises_are_loops_with_the_same_level() {
        for (x, name) in noises().iter().zip(NOISE_NAMES) {
            assert!(x.len() == NOISE + 4 && x.iter().all(|x| x.is_finite()), "{name}");
            assert!((0.1..0.35).contains(&rms(x)), "{name}: {}", rms(x));
            let step = x[1000..60000].windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
            assert!((x[NOISE - 1] - x[0]).abs() <= step * 1.2, "{name}");
        }
    }
}
