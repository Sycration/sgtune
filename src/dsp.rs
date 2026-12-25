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
        Self { stage: Stage::Idle, level: 0.0 }
    }
}

impl Env {
    pub fn trigger(&mut self) {
        self.stage = Stage::Attack;
    }
    pub fn release(&mut self) {
        if self.stage != Stage::Idle {
            self.stage = Stage::Release;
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
        let g = (PI * (hz / sr).clamp(0.0001, 0.45)).tan();
        let k = 2.0 - 1.96 * reso.clamp(0.0, 1.0).sqrt();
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

/// Magnitudes of the lower half spectrum. `x.len()` must be a power of two.
pub fn spectrum(x: &[f32]) -> Vec<f32> {
    let n = x.len();
    let bits = n.trailing_zeros();
    let mut re = vec![0.0f32; n];
    let mut im = vec![0.0f32; n];
    for (i, v) in x.iter().enumerate() {
        let w = 0.5 - 0.5 * (TAU * i as f32 / n as f32).cos();
        re[i.reverse_bits() >> (usize::BITS - bits)] = v * w;
    }
    let mut size = 2;
    while size <= n {
        let half = size / 2;
        for k in 0..half {
            let (s, c) = (-TAU * k as f32 / size as f32).sin_cos();
            for i in (k..n).step_by(size) {
                let j = i + half;
                let (tr, ti) = (re[j] * c - im[j] * s, re[j] * s + im[j] * c);
                (re[j], im[j]) = (re[i] - tr, im[i] - ti);
                re[i] += tr;
                im[i] += ti;
            }
        }
        size *= 2;
    }
    (0..n / 2).map(|i| (re[i] * re[i] + im[i] * im[i]).sqrt() * 4.0 / n as f32).collect()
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
