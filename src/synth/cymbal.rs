//! The metal of cymbals: a bank of many resonances, for the drum synths.
//!
//! A cymbal has hundreds of inharmonic modes, and four properties by which it is recognized:
//!
//! - **Density.** Single partials are not heard, except for a few in the low range. With six
//!   oscillators, as in analog drum machines, the sound is a chord or a buzz instead.
//! - **Bloom.** The energy of a hit is first in the low modes and is passed on to the high ones
//!   within some 50 ms. Here every mode is driven by noise with its own duration.
//! - **Decay.** The highest modes are the first to end, so that the sound gets darker.
//!
//! - **Chaos.** A strongly struck plate does not vibrate in steady modes. Every mode is smeared to a
//!   narrow band of noise, less so in the low range and when the sound has become soft.
//!
//! The levels, blooms and decays of the [`Metal`]s follow from the median of recorded cymbals in
//! nine bands. Each hit is driven by new noise, so no two hits are quite the same.

use crate::dsp::{Rng, Svf, SvfK};

/// The number of modes. It is a multiple of [`LANES`].
const MODES: usize = 256;
/// Modes that are computed together, which allows for SIMD instructions.
const LANES: usize = 8;
/// Frames between updates of the drive.
const CTRL: u32 = 16;

/// Centre frequencies of the bands of [`Metal::level`].
const BANDS: [f32; 9] = [283.0, 566.0, 1131.0, 2263.0, 4000.0, 6124.0, 8874.0, 12124.0, 16310.0];

/// A kind of cymbal.
#[derive(Clone, Copy, PartialEq)]
pub enum Metal {
    /// A large thin plate with a slow bloom.
    Crash,
    /// A heavy plate with a clear stick sound and some partials above the wash.
    Ride,
    /// Two small plates on each other, by which all bands are damped alike.
    Hats,
}

/// The properties of a kind.
struct Spec {
    /// The lowest mode in Hz.
    low: f32,
    /// Level of the bands in dB.
    level: [f32; 9],
    /// Seconds for which the modes at 300 Hz and at 10 kHz are driven.
    bloom: [f32; 2],
    /// The frequency at which the decay time is half of that of the low modes.
    dark: f32,
    /// The random part of the motion of the high modes, and its bandwidth in Hz.
    chaos: f32,
    smear: f32,
    /// Level of the noise between the modes, relative to the band at 9 kHz.
    air: f32,
    /// The share of modes that stand out, and by how much they do.
    lines: f32,
    boost: f32,
    seed: u32,
}

impl Metal {
    fn spec(self) -> Spec {
        match self {
            Metal::Crash => Spec {
                low: 240.0,
                level: [-23.0, -17.0, -20.0, -12.0, -9.0, -8.0, -11.0, -17.0, -24.0],
                bloom: [0.002, 0.035],
                dark: 12500.0,
                chaos: 1.5,
                smear: 60.0,
                air: 0.5,
                lines: 0.0,
                boost: 1.0,
                seed: 5,
            },
            Metal::Ride => Spec {
                low: 310.0,
                level: [-28.0, -20.0, -20.0, -15.0, -10.5, -9.0, -9.0, -12.0, -19.0],
                bloom: [0.001, 0.0015],
                dark: 15000.0,
                chaos: 0.8,
                smear: 40.0,
                air: 0.3,
                lines: 0.07,
                boost: 3.2,
                seed: 21,
            },
            Metal::Hats => Spec {
                low: 330.0,
                level: [-25.0, -21.0, -19.0, -13.5, -9.0, -7.0, -8.0, -11.0, -19.0],
                bloom: [0.0015, 0.003],
                dark: 30000.0,
                chaos: 2.0,
                smear: 90.0,
                air: 0.8,
                lines: 0.0,
                boost: 1.0,
                seed: 9,
            },
        }
    }
}

/// The settings of a hit.
pub struct Hit {
    /// Factor for all frequencies.
    pub pitch: f32,
    /// Seconds until the low modes have fallen by 60 dB, with the envelope of the caller included.
    pub decay: f32,
    /// Seconds of an envelope that is applied by the caller. Only the rest of the decay is left to
    /// the modes. It can be infinite.
    pub outer: f32,
    /// From 0 to 1. The high modes are reached by less of the energy of a soft hit.
    pub force: f32,
    /// Factor for what still sounds from the previous hit: 0 for silence, and otherwise the gain of
    /// the caller for the previous hit over that for this one.
    pub keep: f32,
}

type Lanes = [[f32; LANES]; MODES / LANES];

/// The resonances of one cymbal, with two outputs.
#[derive(Clone)]
pub struct Cymbal {
    // The state of the modes, as the two parts of a rotating vector.
    x: Lanes,
    y: Lanes,
    // Rotation and decay per frame.
    cos: Lanes,
    sin: Lanes,
    drive: Lanes,
    /// The value that the drive approaches while both of them fall.
    source: Lanes,
    /// Factor for the drive per [`CTRL`] frames.
    fall: Lanes,
    left: Lanes,
    right: Lanes,
    /// The random motion of the lanes. Neighbouring modes are in different lanes.
    motion: [[f32; LANES]; 2],
    step: [[f32; LANES]; 2],
    slow: [[f32; LANES]; 2],
    /// The amount of random motion of the rows, which is larger for high modes.
    chaos: [f32; MODES / LANES],
    calm: f32,
    smear: f32,
    tick: u32,
    air: [Svf; 2],
    air_k: SvfK,
    air_rise: f32,
    air_level: f32,
    air_fall: f32,
    air_top: f32,
}

impl Cymbal {
    /// Allocates about 8 kB; not for the audio thread.
    pub fn new() -> Box<Self> {
        let zero = [[0.0; LANES]; MODES / LANES];
        Box::new(Self {
            x: zero,
            y: zero,
            cos: zero,
            sin: zero,
            drive: zero,
            source: zero,
            fall: zero,
            left: zero,
            right: zero,
            motion: Default::default(),
            step: Default::default(),
            slow: Default::default(),
            chaos: [0.0; MODES / LANES],
            calm: 1.0,
            smear: 0.0,
            tick: 0,
            air: Default::default(),
            air_k: SvfK::default(),
            air_rise: 0.0,
            air_level: 0.0,
            air_fall: 0.0,
            air_top: 0.0,
        })
    }

    /// Starts a hit. A cymbal that still sounds continues, as a real one does.
    pub fn hit(&mut self, metal: Metal, h: &Hit, sr: f32) {
        let spec = metal.spec();
        // The positions of the modes are a property of the cymbal and the same for every hit.
        let mut rng = Rng::new(spec.seed);
        // Between the even distances of a plate and equal ratios.
        let (from, to) = (spec.low.sqrt(), 18000f32.sqrt());
        // The time after which the decay of the caller and that of the modes are the total decay.
        let inner = (1.0 / h.decay - 1.0 / h.outer).max(0.0);
        let force = h.force.clamp(0.0, 1.0);
        // A part of the vibration is damped by the stick.
        let keep = h.keep * 0.85;
        for i in 0..MODES {
            let (a, b) = (i / LANES, i % LANES);
            let u = (i as f32 + 0.5 + 0.48 * rng.bi()) / MODES as f32;
            let root = from + (to - from) * u;
            let hz = root * root * h.pitch;
            let pan = 0.55 * rng.bi();
            let line = rng.uni() < spec.lines && root * root < 7000.0;
            let grain = 1.0 + 0.4 * rng.bi();
            self.x[a][b] *= keep;
            self.y[a][b] *= keep;
            if hz > 0.45 * sr {
                self.source[a][b] = 0.0;
                self.x[a][b] = 0.0;
                self.y[a][b] = 0.0;
                continue;
            }
            let rate = 6.9078 * (inner + (hz / spec.dark).powf(1.6) / h.decay);
            let fall = (-rate / sr).exp();
            let (sin, cos) = (std::f32::consts::TAU * hz / sr).sin_cos();
            self.cos[a][b] = cos * fall;
            self.sin[a][b] = sin * fall;
            // A range of high modes is reached later.
            let high = ((hz / 300.0).ln() / 3.5).clamp(0.0, 1.0);
            let bloom = spec.bloom[0] * (spec.bloom[1] / spec.bloom[0]).powf(high);
            self.fall[a][b] = (-(CTRL as f32) / (bloom * sr)).exp();
            // The level of a band is shared by its modes, whose number is proportional to the root.
            let level = 10f32.powf(band(&spec.level, root * root) / 20.0) / root.sqrt();
            let soft = (hz / 700.0).max(1.0).powf(-0.9 * (1.0 - force));
            let lift = if line { spec.boost } else { grain };
            self.source[a][b] = level * soft * lift * 6.0 / (bloom * sr).sqrt();
            if b == 0 {
                self.chaos[a] = spec.chaos * ((hz / 500.0).ln() / 2.0).clamp(0.05, 1.0) * (0.4 + 0.6 * force);
            }
            self.left[a][b] = (1.0 - pan).sqrt();
            self.right[a][b] = (1.0 + pan).sqrt();
        }
        let block = CTRL as f32 / sr;
        self.calm = (-block * 0.7 / h.decay).exp();
        self.smear = 1.0 - (-std::f32::consts::TAU * spec.smear * block).exp();
        let hz = 6500.0 * h.pitch;
        self.air_k = SvfK::new(hz.min(0.4 * sr), 0.0, sr);
        self.air_top = spec.air * 0.1 * (hz / 700.0).max(1.0).powf(-0.9 * (1.0 - force));
        self.air_level *= keep;
        self.air_rise = 1.0 - (-block / (spec.bloom[1] * 0.5)).exp();
        self.air_fall = (-6.9078 * block * (inner + (hz * 1.4 / spec.dark).powf(1.6) / h.decay)).exp();
        self.tick = 0;
    }

    /// One frame of both channels.
    #[inline]
    pub fn next(&mut self, rng: &mut Rng) -> [f32; 2] {
        if self.tick == 0 {
            for ((d, e), f) in self.drive.iter_mut().zip(&mut self.source).zip(&self.fall) {
                for i in 0..LANES {
                    // The offset prevents denormal numbers.
                    d[i] = d[i] * f[i] + e[i] * (1.0 - f[i]) + 1e-20;
                    e[i] *= f[i];
                }
            }
            // The gain gives the filtered noise a standard deviation of about one.
            let gain = (3.0 * (2.0 - self.smear) / self.smear).sqrt() * self.smear;
            for ((m, d), z) in self.motion.iter().zip(&mut self.step).zip(&mut self.slow) {
                for i in 0..LANES {
                    z[i] += rng.bi() * gain - z[i] * self.smear;
                    d[i] = (z[i] - m[i]) / CTRL as f32;
                }
            }
            self.chaos.iter_mut().for_each(|c| *c *= self.calm);
            self.air_level += (self.air_top - self.air_level) * self.air_rise;
            self.air_level *= self.air_fall;
            self.air_top *= self.air_fall;
        }
        self.tick = (self.tick + 1) % CTRL;
        let [p, q] = &mut self.motion;
        for i in 0..LANES {
            p[i] += self.step[0][i];
            q[i] += self.step[1][i];
        }
        let n = rng.bi();
        let (mut l, mut r) = ([0.0; LANES], [0.0; LANES]);
        for k in 0..MODES / LANES {
            let (x, y, c, s, d) = (&mut self.x[k], &mut self.y[k], &self.cos[k], &self.sin[k], &self.drive[k]);
            let (pl, pr, w) = (&self.left[k], &self.right[k], self.chaos[k]);
            let g = 1.0 / (1.0 + w * w).sqrt();
            for i in 0..LANES {
                let a = x[i] * c[i] - y[i] * s[i] + n * d[i];
                y[i] = x[i] * s[i] + y[i] * c[i];
                x[i] = a;
                // The mode is turned and scaled by the random motion.
                let z = (a + w * (a * p[i] + y[i] * q[i]) * std::f32::consts::FRAC_1_SQRT_2) * g;
                l[i] += z * pl[i];
                r[i] += z * pr[i];
            }
        }
        let g = self.air_level;
        let (a, b) = (self.air[0].run(n, &self.air_k).2, self.air[1].run(rng.bi(), &self.air_k).2);
        [l.iter().sum::<f32>() + a * g, r.iter().sum::<f32>() + b * g]
    }
}

/// The level in dB at a frequency, between the bands.
fn band(level: &[f32; 9], hz: f32) -> f32 {
    let i = BANDS.iter().rposition(|b| *b <= hz).unwrap_or(0).min(7);
    let t = (hz / BANDS[i]).ln() / (BANDS[i + 1] / BANDS[i]).ln();
    level[i] + (level[i + 1] - level[i]) * t.clamp(-1.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn play(metal: Metal, force: f32) -> Vec<f32> {
        let mut c = Cymbal::new();
        let mut rng = Rng::new(3);
        c.hit(metal, &Hit { pitch: 1.0, decay: 3.0, outer: f32::INFINITY, force, keep: 0.0 }, 48000.0);
        (0..96000).map(|_| c.next(&mut rng)[0]).collect()
    }

    /// The energy above and below 3 kHz.
    fn split(x: &[f32]) -> (f32, f32) {
        let (mut f, k) = (Svf::default(), SvfK::new(3000.0, 0.0, 48000.0));
        x.iter().fold((0.0, 0.0), |(a, b), x| {
            let (low, _, high) = f.run(*x, &k);
            (a + high * high, b + low * low)
        })
    }

    fn bright(x: &[f32]) -> f32 {
        let (high, low) = split(x);
        high / low
    }

    #[test]
    fn crash_blooms_and_then_gets_darker() {
        let x = play(Metal::Crash, 1.0);
        let (hit, bloom, tail) = (bright(&x[..480]), bright(&x[3840..8640]), bright(&x[72000..]));
        assert!(bloom > 1.5 * hit && bloom > 2.0 * tail, "{hit} {bloom} {tail}");
    }

    #[test]
    fn soft_hits_are_darker() {
        assert!(bright(&play(Metal::Ride, 0.2)[..9600]) < 0.6 * bright(&play(Metal::Ride, 1.0)[..9600]));
    }
}
