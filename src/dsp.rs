//! Small signal-processing building blocks.

use std::f32::consts::{PI, TAU};

/// Sine of a phase given in cycles. The error is below 2e-3.
#[inline]
pub fn sin1(phase: f32) -> f32 {
    let x = phase - phase.floor() - 0.5;
    let y = x * (8.0 - 16.0 * x.abs());
    -y * (0.775 + 0.225 * y.abs())
}

#[inline]
pub fn db(v: f32) -> f32 {
    if v <= -60.0 { 0.0 } else { 10f32.powf(v / 20.0) }
}

#[inline]
pub fn pitch_hz(p: f32) -> f32 {
    440.0 * ((p - 69.0) / 12.0).exp2()
}

/// Rational tanh approximation, exact at the clamp points.
#[inline]
pub fn tanh(x: f32) -> f32 {
    let x = x.clamp(-3.0, 3.0);
    x * (27.0 + x * x) / (27.0 + 9.0 * x * x)
}

#[derive(Clone)]
pub struct Rng(pub u32);

impl Rng {
    pub fn new(seed: u32) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9) | 1)
    }
    #[inline]
    pub fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0
    }
    /// White noise in -1..1.
    #[inline]
    pub fn bi(&mut self) -> f32 {
        self.next() as i32 as f32 / 2_147_483_648.0
    }
    /// Uniform in 0..1.
    pub fn uni(&mut self) -> f32 {
        (self.next() >> 8) as f32 / 16_777_216.0
    }
    pub fn below(&mut self, n: usize) -> usize {
        (self.uni() * n as f32) as usize % n.max(1)
    }
    pub fn chance(&mut self, p: f32) -> bool {
        self.uni() < p
    }
}

/// Band-limited step residual for discontinuities at phase 0.
#[inline]
pub fn blep(t: f32, dt: f32) -> f32 {
    if t < dt {
        let x = t / dt;
        x + x - x * x - 1.0
    } else if t > 1.0 - dt {
        let x = (t - 1.0) / dt;
        x * x + x + x + 1.0
    } else {
        0.0
    }
}

#[inline]
pub fn wrap(t: f32) -> f32 {
    t - t.floor()
}

/// Oscillator output for a phase in 0..1 and an increment `dt`.
#[inline]
pub fn osc(wave: usize, t: f32, dt: f32, pw: f32) -> f32 {
    match wave {
        0 => 1.0 - 2.0 * t + blep(t, dt),
        1 => {
            let raw = if t < pw { 1.0 } else { -1.0 };
            raw + blep(t, dt) - blep(wrap(t + 1.0 - pw), dt) - (2.0 * pw - 1.0)
        }
        2 => 1.0 - 4.0 * (wrap(t + 0.25) - 0.5).abs(),
        _ => sin1(t),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Stage {
    Idle,
    Attack,
    Decay,
    Release,
}

/// ADSR with exponential segments. A retrigger continues from the current level.
#[derive(Clone)]
pub struct Env {
    stage: Stage,
    pub level: f32,
    /// The level at the start of the release.
    from: f32,
}

#[derive(Clone, Copy)]
pub struct EnvRates {
    a: f32,
    d: f32,
    s: f32,
    r: f32,
}

impl EnvRates {
    pub fn new(a: f32, d: f32, s: f32, r: f32, sr: f32) -> Self {
        // The attack is aimed at 1.3, which gives ln(1.3/0.3) time constants to reach 1.
        let k = |t: f32, n: f32| 1.0 - (-n / (t.max(0.0005) * sr)).exp();
        Self { a: k(a, 1.466), d: k(d, 4.0), s, r: k(r, 5.0) }
    }
}

impl Default for Env {
    fn default() -> Self {
        Self { stage: Stage::Idle, level: 0.0, from: 0.0 }
    }
}

impl Env {
    pub fn trigger(&mut self) {
        self.stage = Stage::Attack;
    }
    pub fn release(&mut self) {
        if !matches!(self.stage, Stage::Idle | Stage::Release) {
            self.stage = Stage::Release;
            self.from = self.level;
        }
    }
    /// The position in the course of the envelope, for graphs: 0 to 1 is the attack, 1 to 2 the
    /// decay, 2 the sustain, whose level is `s`, and 3 to 4 the release. NaN when idle.
    pub fn at(&self, s: f32) -> f32 {
        // The part of an exponential fall that has passed, for `n` time constants.
        let fall = |x: f32, n: f32| (-x.clamp((-n).exp(), 1.0).ln() / n).clamp(0.0, 1.0);
        match self.stage {
            Stage::Idle => f32::NAN,
            Stage::Attack => fall(1.0 - self.level / 1.3, 1.466),
            Stage::Decay if s > 0.999 => 2.0,
            Stage::Decay => 1.0 + fall((self.level - s) / (1.0 - s), 4.0),
            Stage::Release => 3.0 + fall(self.level / self.from.max(1e-4), 5.0),
        }
    }
    pub fn idle(&self) -> bool {
        self.stage == Stage::Idle
    }
    #[inline]
    pub fn next(&mut self, r: &EnvRates) -> f32 {
        match self.stage {
            Stage::Idle => {}
            Stage::Attack => {
                self.level += (1.3 - self.level) * r.a;
                if self.level >= 1.0 {
                    self.level = 1.0;
                    self.stage = Stage::Decay;
                }
            }
            Stage::Decay => {
                self.level += (r.s - self.level) * r.d;
                if r.s < 1e-4 && self.level < 1e-4 {
                    self.level = 0.0;
                    self.stage = Stage::Idle;
                }
            }
            Stage::Release => {
                self.level -= self.level * r.r;
                if self.level < 1e-4 {
                    self.level = 0.0;
                    self.stage = Stage::Idle;
                }
            }
        }
        self.level
    }
}

/// Zero-delay-feedback state-variable filter.
#[derive(Clone, Default)]
pub struct Svf {
    a: f32,
    b: f32,
}

#[derive(Clone, Copy, Default)]
pub struct SvfK {
    g: f32,
    k: f32,
    h: f32,
}

impl SvfK {
    /// `reso` runs from 0 (flat) to 1 (near self-oscillation).
    pub fn new(hz: f32, reso: f32, sr: f32) -> Self {
        Self::damped(hz, 2.0 - 1.96 * reso.clamp(0.0, 1.0).sqrt(), sr)
    }
    /// With the damping `k`, which is the inverse of the Q.
    pub fn damped(hz: f32, k: f32, sr: f32) -> Self {
        let g = (PI * (hz / sr).clamp(0.0001, 0.45)).tan();
        Self { g, k, h: 1.0 / (1.0 + g * (g + k)) }
    }
}

impl Svf {
    /// Returns (low, band, high).
    #[inline]
    pub fn run(&mut self, x: f32, c: &SvfK) -> (f32, f32, f32) {
        let v3 = x - self.b;
        let v1 = c.h * (self.a + c.g * v3);
        let v2 = self.b + c.g * v1;
        self.a = 2.0 * v1 - self.a;
        self.b = 2.0 * v2 - self.b;
        (v2, v1, x - c.k * v1 - v2)
    }
}

impl Svf {
    /// The band-pass with a gain of 1 at its centre.
    #[inline]
    pub fn band(&mut self, x: f32, c: &SvfK) -> f32 {
        self.run(x, c).1 * c.k
    }
}

#[derive(Clone, Default)]
pub struct OnePole(pub f32);

impl OnePole {
    pub fn coef(hz: f32, sr: f32) -> f32 {
        1.0 - (-TAU * (hz / sr).min(0.49)).exp()
    }
    #[inline]
    pub fn lp(&mut self, x: f32, k: f32) -> f32 {
        self.0 += (x - self.0) * k;
        self.0
    }
    #[inline]
    pub fn hp(&mut self, x: f32, k: f32) -> f32 {
        x - self.lp(x, k)
    }
}

/// Power-of-two ring buffer with interpolated reads.
pub struct Ring {
    buf: Vec<f32>,
    mask: usize,
    w: usize,
}

impl Ring {
    pub fn new(min_len: usize) -> Self {
        let n = (min_len + 8).next_power_of_two();
        Self { buf: vec![0.0; n], mask: n - 1, w: 0 }
    }
    pub fn clear(&mut self) {
        self.buf.fill(0.0);
    }
    pub fn max_delay(&self) -> f32 {
        (self.buf.len() - 4) as f32
    }
    #[inline]
    pub fn push(&mut self, x: f32) {
        self.w = (self.w + 1) & self.mask;
        self.buf[self.w] = x;
    }
    /// The sample pushed `d` pushes ago; 0 is the most recent.
    #[inline]
    pub fn tap(&self, d: usize) -> f32 {
        self.buf[self.w.wrapping_sub(d) & self.mask]
    }
    /// Cubic interpolation; `d` must be at least 1.
    #[inline]
    pub fn read(&self, d: f32) -> f32 {
        let i = d as usize;
        let f = d - i as f32;
        let (a, b, c, e) = (self.tap(i - 1), self.tap(i), self.tap(i + 1), self.tap(i + 2));
        let m0 = (c - a) * 0.5;
        let m1 = (e - b) * 0.5;
        let k = b - c;
        b + f * (m0 + f * (-3.0 * k - 2.0 * m0 - m1 + f * (2.0 * k + m0 + m1)))
    }
}

/// Half of the coefficients of the half-band filter that are not 0, from the middle outwards. It
/// has 47 taps with a Kaiser window: it is flat up to 19 kHz at 48 kHz, and what would be
/// mirrored to below that is lowered by 80 dB.
const TAPS: usize = 12;
/// The length of the history, which is a power of two above 47.
const HIST: usize = 64;

/// Reduces the sample rate of a stereo signal by half.
pub struct Halve {
    k: [f32; TAPS],
    past: [[f32; 2]; HIST],
    at: usize,
}

impl Halve {
    pub fn new() -> Self {
        let bessel = |x: f64| {
            let mut term = 1.0;
            (1..40).fold(1.0, |sum, i| {
                term *= (x / 2.0 / i as f64).powi(2);
                sum + term
            })
        };
        let mut k = std::array::from_fn(|i| {
            let n = (2 * i + 1) as f64;
            let window = bessel(8.0 * (1.0 - (n / (2 * TAPS) as f64).powi(2)).sqrt()) / bessel(8.0);
            ((n * std::f64::consts::FRAC_PI_2).sin() / (n * std::f64::consts::PI) * window) as f32
        });
        // The gain is exactly 1 at 0 Hz.
        let sum: f32 = k.iter().sum();
        k.iter_mut().for_each(|k| *k *= 0.25 / sum);
        Self { k, past: [[0.0; 2]; HIST], at: 0 }
    }

    /// Takes two frames and gives one.
    #[inline]
    pub fn run(&mut self, two: [[f32; 2]; 2]) -> [f32; 2] {
        for x in two {
            self.at = (self.at + 1) % HIST;
            self.past[self.at] = x;
        }
        let tap = |d: usize| self.past[(self.at + HIST - d) % HIST];
        const MID: usize = 2 * TAPS - 1;
        let mut y = tap(MID).map(|x| 0.5 * x);
        for (i, k) in self.k.iter().enumerate() {
            let (a, b) = (tap(MID - (2 * i + 1)), tap(MID + (2 * i + 1)));
            y[0] += k * (a[0] + b[0]);
            y[1] += k * (a[1] + b[1]);
        }
        y
    }
}

/// A Fourier transform of a fixed length, which is a power of two. `run` does not allocate.
pub struct Fft {
    swaps: Vec<(u32, u32)>,
    /// Cosines and sines for each stage, one stage after the other.
    cos: Vec<f32>,
    sin: Vec<f32>,
}

impl Fft {
    pub fn new(n: usize) -> Self {
        assert!(n.is_power_of_two() && n > 1);
        let bits = n.trailing_zeros();
        let swaps = (0..n).map(|i| (i as u32, (i.reverse_bits() >> (usize::BITS - bits)) as u32));
        let angles = (0..bits).flat_map(|b| (0..1usize << b).map(move |k| -PI * k as f32 / (1usize << b) as f32));
        Self {
            swaps: swaps.filter(|(a, b)| a < b).collect(),
            cos: angles.clone().map(f32::cos).collect(),
            sin: angles.map(f32::sin).collect(),
        }
    }

    /// The forward transform in place. With `re` and `im` exchanged, this is the inverse
    /// transform, times the length.
    pub fn run(&self, re: &mut [f32], im: &mut [f32]) {
        let n = self.cos.len() + 1;
        let (re, im) = (&mut re[..n], &mut im[..n]);
        for (a, b) in &self.swaps {
            re.swap(*a as usize, *b as usize);
            im.swap(*a as usize, *b as usize);
        }
        let mut half = 1;
        while half < n {
            let (cos, sin) = (&self.cos[half - 1..half * 2 - 1], &self.sin[half - 1..half * 2 - 1]);
            for (re, im) in re.chunks_exact_mut(half * 2).zip(im.chunks_exact_mut(half * 2)) {
                let ((ar, br), (ai, bi)) = (re.split_at_mut(half), im.split_at_mut(half));
                let a = ar.iter_mut().zip(ai);
                for (((ar, ai), (br, bi)), (c, s)) in a.zip(br.iter_mut().zip(bi)).zip(cos.iter().zip(sin)) {
                    let (tr, ti) = (*br * c - *bi * s, *br * s + *bi * c);
                    (*br, *bi) = (*ar - tr, *ai - ti);
                    *ar += tr;
                    *ai += ti;
                }
            }
            half *= 2;
        }
    }
}

/// Magnitudes of the lower half spectrum. `x.len()` must be a power of two.
pub fn spectrum(x: &[f32]) -> Vec<f32> {
    spectrum_with(x, &[0.5, 0.5])
}

/// The same with another window, given by the factors of its cosine series. A sine with the
/// amplitude 1 has the magnitude 1.
pub fn spectrum_with(x: &[f32], window: &[f32]) -> Vec<f32> {
    let n = x.len();
    let shape = |i: usize| -> f32 {
        let term = |(k, a): (usize, &f32)| a * (TAU * (k * i) as f32 / n as f32).cos() * if k % 2 == 0 { 1.0 } else { -1.0 };
        window.iter().enumerate().map(term).sum()
    };
    let mut re: Vec<f32> = x.iter().enumerate().map(|(i, x)| x * shape(i)).collect();
    let mut im = vec![0.0; n];
    Fft::new(n).run(&mut re, &mut im);
    let scale = 2.0 / (n as f32 * window[0]);
    re.iter().zip(&im).take(n / 2).map(|(a, b)| (a * a + b * b).sqrt() * scale).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sine_is_accurate() {
        for i in 0..1000 {
            let p = i as f32 / 333.0 - 1.0;
            assert!((sin1(p) - (p * TAU).sin()).abs() < 2e-3, "{p}");
        }
    }

    #[test]
    fn spectrum_peak_is_at_the_sine() {
        let x: Vec<f32> = (0..1024).map(|i| (TAU * 64.0 * i as f32 / 1024.0).sin()).collect();
        let s = spectrum(&x);
        let peak = (0..512).max_by(|a, b| s[*a].total_cmp(&s[*b])).unwrap();
        assert_eq!(peak, 64);
        assert!((s[64] - 1.0).abs() < 0.01);
    }

    #[test]
    fn the_transform_is_correct_and_invertible() {
        let mut rng = Rng::new(9);
        let x: Vec<(f32, f32)> = (0..64).map(|_| (rng.bi(), rng.bi())).collect();
        let (mut re, mut im): (Vec<f32>, Vec<f32>) = x.iter().copied().unzip();
        let fft = Fft::new(64);
        fft.run(&mut re, &mut im);
        for k in 0..64 {
            let sum = x.iter().enumerate().fold((0.0, 0.0), |s, (i, x)| {
                let (b, a) = (-TAU * (i * k % 64) as f32 / 64.0).sin_cos();
                (s.0 + x.0 * a - x.1 * b, s.1 + x.0 * b + x.1 * a)
            });
            assert!((sum.0 - re[k]).abs() < 1e-3 && (sum.1 - im[k]).abs() < 1e-3);
        }
        fft.run(&mut im, &mut re);
        assert!(x.iter().zip(re.iter().zip(&im)).all(|(x, y)| (x.0 - y.0 / 64.0).abs() < 1e-5 && (x.1 - y.1 / 64.0).abs() < 1e-5));
    }

    #[test]
    fn the_course_of_an_envelope_is_known() {
        let r = EnvRates::new(0.1, 0.2, 0.5, 0.4, 48000.0);
        let mut e = Env::default();
        let after = |e: &mut Env, secs: f32| {
            (0..(secs * 48000.0) as usize).for_each(|_| { e.next(&r); });
            e.at(0.5)
        };
        assert!(after(&mut e, 0.1).is_nan());
        e.trigger();
        assert!((after(&mut e, 0.05) - 0.5).abs() < 0.01);
        assert!((after(&mut e, 0.15) - 1.5).abs() < 0.01);
        assert_eq!(after(&mut e, 0.3), 2.0);
        e.release();
        assert!((after(&mut e, 0.1) - 3.25).abs() < 0.01);
        assert!(after(&mut e, 2.0).is_nan());
    }

    #[test]
    fn envelope_ends() {
        let r = EnvRates::new(0.01, 0.1, 0.5, 0.1, 48000.0);
        let mut e = Env::default();
        e.trigger();
        for _ in 0..48000 {
            e.next(&r);
        }
        assert!((e.level - 0.5).abs() < 0.01);
        e.release();
        for _ in 0..48000 {
            e.next(&r);
        }
        assert!(e.idle());
    }
}
