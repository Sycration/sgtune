//! The filter types of the Wavetable Morph Synth.
//!
//! All types have the same settings: the frequency, the resonance, and `var`, whose meaning depends on the
//! type, such as the distance of two filters, the vowel or the gain of an equalizer. A [`Filter`]
//! is the state for one channel of one voice. It holds delay lines and is therefore allocated in
//! advance; [`Coefs`] are computed at control rate.
//!
//! Without the types that saturate in the feedback, every type is linear. The saturation before the filter
//! (`Drive`) belongs to the synth.

use crate::dsp::{OnePole, Ring, Svf, SvfK, sin1, tanh, wrap};

#[derive(Clone, Copy, PartialEq, Debug)]
enum Pass {
    Low,
    Band,
    High,
    Peak,
    Notch,
}
use Pass::*;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Model {
    /// A transistor ladder with one to four poles.
    Ladder(usize),
    /// Slopes in steps of 6 dB per octave. The resonance is that of the first stage.
    Slope(Pass, usize),
    /// Two in a row, at a distance of `var`.
    Pair(Pass, Pass),
    /// From the first over the second to the third with `var`; one or two stages.
    Morph([Pass; 3], usize),
    /// A delay with feedback, whose damping is `var`.
    Comb(f32),
    /// The input and its delayed copy.
    Flanger(f32),
    /// The number of all-passes, whose distance is `var`.
    Phaser(usize, f32),
    LowShelf,
    Bell,
    HighShelf,
    Ring,
    RingTwice,
    Hold,
    HoldRest,
    Combs,
    Allpasses,
    Reverb,
    French,
    German,
    AddBass,
    /// Three resonances of a vowel, chosen with `var`, in one of three voices.
    Formant(usize),
    Reject,
    DistComb(Pass),
    Scream(Pass),
}

macro_rules! types {
    ($(($name:literal, $model:expr)),* $(,)?) => {
        pub const NAMES: &[&str] = &[$($name),*];
        const MODELS: &[Model] = &[$($model),*];
    };
}

types![
    ("Ladder 6", Model::Ladder(1)), ("Ladder 12", Model::Ladder(2)), ("Ladder 18", Model::Ladder(3)),
    ("Ladder 24", Model::Ladder(4)),
    ("Low 6", Model::Slope(Low, 1)), ("Low 12", Model::Slope(Low, 2)), ("Low 18", Model::Slope(Low, 3)),
    ("Low 24", Model::Slope(Low, 4)),
    ("High 6", Model::Slope(High, 1)), ("High 12", Model::Slope(High, 2)), ("High 18", Model::Slope(High, 3)),
    ("High 24", Model::Slope(High, 4)),
    ("Band 12", Model::Slope(Band, 2)), ("Band 24", Model::Slope(Band, 4)),
    ("Peak 12", Model::Slope(Peak, 2)), ("Peak 24", Model::Slope(Peak, 4)),
    ("Notch 12", Model::Slope(Notch, 2)), ("Notch 24", Model::Slope(Notch, 4)),
    ("Low + High", Model::Pair(Low, High)), ("Low + Band", Model::Pair(Low, Band)), ("Low + Peak", Model::Pair(Low, Peak)),
    ("Low + Notch", Model::Pair(Low, Notch)), ("High + Band", Model::Pair(High, Band)), ("High + Peak", Model::Pair(High, Peak)),
    ("High + Notch", Model::Pair(High, Notch)), ("Band + Band", Model::Pair(Band, Band)),
    ("Band + Peak", Model::Pair(Band, Peak)), ("Band + Notch", Model::Pair(Band, Notch)),
    ("Peak + Peak", Model::Pair(Peak, Peak)), ("Peak + Notch", Model::Pair(Peak, Notch)),
    ("Notch + Notch", Model::Pair(Notch, Notch)),
    ("L>B>H 12", Model::Morph([Low, Band, High], 1)), ("L>B>H 24", Model::Morph([Low, Band, High], 2)),
    ("L>P>H 12", Model::Morph([Low, Peak, High], 1)), ("L>P>H 24", Model::Morph([Low, Peak, High], 2)),
    ("L>N>H 12", Model::Morph([Low, Notch, High], 1)), ("L>N>H 24", Model::Morph([Low, Notch, High], 2)),
    ("B>P>N 12", Model::Morph([Band, Peak, Notch], 1)), ("B>P>N 24", Model::Morph([Band, Peak, Notch], 2)),
    ("Comb +", Model::Comb(1.0)), ("Comb -", Model::Comb(-1.0)),
    ("Flanger +", Model::Flanger(1.0)), ("Flanger -", Model::Flanger(-1.0)),
    ("Phaser 12 +", Model::Phaser(2, 1.0)), ("Phaser 12 -", Model::Phaser(2, -1.0)),
    ("Phaser 24 +", Model::Phaser(4, 1.0)), ("Phaser 24 -", Model::Phaser(4, -1.0)),
    ("Phaser 36 +", Model::Phaser(6, 1.0)), ("Phaser 36 -", Model::Phaser(6, -1.0)),
    ("Phaser 48 +", Model::Phaser(8, 1.0)), ("Phaser 48 -", Model::Phaser(8, -1.0)),
    ("Low Shelf", Model::LowShelf), ("Bell", Model::Bell), ("High Shelf", Model::HighShelf),
    ("Ring Mod", Model::Ring), ("Ring Mod x2", Model::RingTwice),
    ("Sample Hold", Model::Hold), ("Hold Rest", Model::HoldRest),
    ("Combs", Model::Combs), ("Allpasses", Model::Allpasses), ("Reverb", Model::Reverb),
    ("French Low", Model::French), ("German Low", Model::German), ("Add Bass", Model::AddBass),
    ("Formant 1", Model::Formant(0)), ("Formant 2", Model::Formant(1)), ("Formant 3", Model::Formant(2)),
    ("Band Reject", Model::Reject),
    ("Dist Comb L", Model::DistComb(Low)), ("Dist Comb B", Model::DistComb(Band)),
    ("Scream L", Model::Scream(Low)), ("Scream B", Model::Scream(Band)),
];

/// The longest delay: one cycle of 20 Hz at 96 kHz.
const LONG: usize = 4800;
const SHORT: usize = 2000;
/// The lengths of the delays of the types with several, as parts of the longest.
const PARTS: [f32; 4] = [1.0, 0.7937, 0.6433, 0.5219];

/// The vowels a, e, i, o, u: frequencies and gains.
const VOWELS: [[[f32; 3]; 5]; 3] = [
    [[730.0, 1090.0, 2440.0], [530.0, 1840.0, 2480.0], [270.0, 2290.0, 3010.0], [570.0, 840.0, 2410.0], [300.0, 870.0, 2240.0]],
    [[850.0, 1220.0, 2810.0], [610.0, 2330.0, 2990.0], [310.0, 2790.0, 3310.0], [590.0, 920.0, 2710.0], [370.0, 950.0, 2670.0]],
    [[400.0, 1600.0, 4800.0], [300.0, 2400.0, 5200.0], [900.0, 1500.0, 3600.0], [250.0, 1200.0, 6000.0], [600.0, 3000.0, 4000.0]],
];
const VOICE: [f32; 3] = [1.0, 0.7, 0.4];

/// Whether a type adds frequencies that are not in its input.
pub fn rough(kind: usize) -> bool {
    use Model::*;
    matches!(MODELS[kind.min(MODELS.len() - 1)], Ladder(_) | French | DistComb(_) | Scream(_) | Ring | RingTwice | Hold | HoldRest)
}

/// The settings of a filter for one control block.
#[derive(Clone, Copy)]
pub struct Coefs {
    model: Model,
    main: SvfK,
    flat: SvfK,
    more: [SvfK; 2],
    pole: f32,
    reso: f32,
    var: f32,
    /// A gain or a feedback.
    gain: f32,
    /// The damping of the band output, for a peak of 1.
    band: f32,
    /// The length of the delay in frames, or the increment of a phase.
    delay: f32,
    inc: f32,
    /// The tuned feedforward gains of the all-passes of a phaser.
    all: [f32; 8],
    g: f32,
}

impl Default for Coefs {
    fn default() -> Self {
        Self::new(0, 1000.0, 0.0, 0.5, 48000.0)
    }
}

impl Coefs {
    pub fn new(kind: usize, hz: f32, reso: f32, var: f32, sr: f32) -> Self {
        let model = MODELS[kind.min(MODELS.len() - 1)];
        let hz = hz.clamp(20.0, sr * 0.45);
        let reso = reso.clamp(0.0, 1.0);
        let far = |oct: f32| (hz * oct.exp2()).clamp(20.0, sr * 0.45);
        let main = SvfK::new(hz, reso, sr);
        let mut c = Self {
            model,
            main,
            flat: SvfK::new(hz, 0.09, sr),
            more: [main; 2],
            pole: OnePole::coef(hz, sr),
            reso,
            var,
            gain: 0.0,
            band: 2.0 - 1.96 * reso.sqrt(),
            delay: (sr / hz).clamp(2.0, LONG as f32),
            inc: hz / sr,
            all: [0.0; 8],
            g: 0.0,
        };
        // The damping in the feedback of a delay: at 0 dull, at 1 open.
        let open = |v: f32| OnePole::coef(300.0 * 60f32.powf(v), sr);
        match model {
            Model::Ladder(_) => {
                let g = (std::f32::consts::PI * c.inc.min(0.45)).tan();
                (c.g, c.gain) = (g / (1.0 + g), 3.96 * reso);
            }
            // From four octaves below to four above.
            Model::Pair(..) => c.more[0] = SvfK::new(far((var - 0.5) * 8.0), reso, sr),
            Model::Comb(_) => (c.gain, c.pole) = (0.98 * reso.sqrt(), open(var)),
            // The slope of the saturation at rest is 1.5.
            Model::DistComb(_) => (c.gain, c.pole) = (0.72 * reso.sqrt(), open(var)),
            Model::Flanger(_) => c.gain = 0.9 * reso,
            Model::Combs | Model::Reverb => (c.gain, c.pole) = (0.5 + 0.47 * reso, open(var)),
            Model::Allpasses => c.gain = 0.3 + 0.6 * reso,
            Model::Phaser(n, _) => {
                c.gain = 0.92 * reso;
                for (i, a) in c.all.iter_mut().enumerate().take(n) {
                    let place = i as f32 / (n - 1) as f32 * 2.0 - 1.0;
                    let t = (std::f32::consts::PI * far(place * var * 4.0) / sr).tan();
                    *a = (t - 1.0) / (t + 1.0);
                }
            }
            Model::LowShelf | Model::Bell | Model::HighShelf => {
                // Up to 24 dB down or up.
                c.gain = 10f32.powf((var - 0.5) * 48.0 / 20.0);
                c.band = 1.8 - 1.6 * reso;
                c.main = SvfK::damped(hz, c.band, sr);
            }
            Model::RingTwice => c.g = far((var - 0.5) * 4.0) / sr,
            Model::German => c.more = [SvfK::new(hz, 0.16 + 0.8 * reso, sr), SvfK::new(hz, 0.05 + 0.5 * reso, sr)],
            Model::Formant(who) => {
                let at = var.clamp(0.0, 1.0) * 4.0;
                let i = (at as usize).min(3);
                let q = 0.3 - 0.27 * reso;
                let [a, b, d] = std::array::from_fn(|k| {
                    let f = VOWELS[who][i][k] + (VOWELS[who][i + 1][k] - VOWELS[who][i][k]) * (at - i as f32);
                    SvfK::damped((f * hz / 1000.0).clamp(20.0, sr * 0.45), q, sr)
                });
                (c.main, c.more, c.band) = (a, [b, d], q);
            }
            Model::Reject => {
                let width = 0.2 + 2.0 * var;
                c.more = [SvfK::new(far(-width), reso * 0.5, sr), SvfK::new(far(width), reso * 0.5, sr)];
            }
            // It starts to sound by itself only near the end of the range.
            Model::Scream(_) => c.gain = 1.0 + 4.0 * reso,
            _ => {}
        }
        c
    }
}

/// The state for one channel.
pub struct Filter {
    sv: [Svf; 3],
    pole: [OnePole; 2],
    z: [f32; 8],
    phase: [f32; 2],
    held: f32,
    long: Ring,
    short: [Ring; 3],
    /// Whether the delay lines were written to.
    wet: bool,
}

impl Default for Filter {
    fn default() -> Self {
        Self {
            sv: Default::default(),
            pole: Default::default(),
            z: [0.0; 8],
            phase: [0.0; 2],
            held: 0.0,
            long: Ring::new(LONG),
            short: std::array::from_fn(|_| Ring::new(SHORT)),
            wet: false,
        }
    }
}

fn pick(p: Pass, (low, band, high): (f32, f32, f32), k: f32) -> f32 {
    match p {
        Low => low,
        Band => band * k,
        High => high,
        // The input with a resonance on top.
        Peak => low + high + band * k + band * (1.0 - k * 0.5).max(0.0),
        Notch => low + high,
    }
}

impl Filter {
    pub fn clear(&mut self) {
        self.sv = Default::default();
        self.pole = Default::default();
        (self.z, self.phase, self.held) = ([0.0; 8], [0.0; 2], 0.0);
        if std::mem::take(&mut self.wet) {
            self.long.clear();
            self.short.iter_mut().for_each(Ring::clear);
        }
    }

    /// Filters a block of both sides in place. For the most common types, the sides are computed together.
    pub fn block(both: &mut [Self; 2], l: &mut [f32], r: &mut [f32], c: &Coefs) {
        let [a, b] = both;
        match c.model {
            Model::Ladder(poles) => {
                // The same as in `run`.
                let (g, k) = (c.g, c.gain);
                let (into, back, whole) = (1.0 + 0.4 * k, k * (1.0 - g), 1.0 / (1.0 + k * g * g * g * g));
                let mut z: [[f32; 2]; 4] = std::array::from_fn(|i| [a.z[i], b.z[i]]);
                for (l, r) in l.iter_mut().zip(r) {
                    let x = [*l, *r];
                    let mut y: [f32; 2] = std::array::from_fn(|s| {
                        let sum = ((z[0][s] * g + z[1][s]) * g + z[2][s]) * g + z[3][s];
                        2.0 * tanh((x[s] * into - back * sum) * whole * 0.5)
                    });
                    let mut out = [0.0; 2];
                    for (i, z) in z.iter_mut().enumerate() {
                        for s in 0..2 {
                            let v = (y[s] - z[s]) * g;
                            y[s] = v + z[s];
                            z[s] = y[s] + v;
                        }
                        if i + 1 == poles {
                            out = y;
                        }
                    }
                    (*l, *r) = (out[0], out[1]);
                }
                (0..4).for_each(|i| (a.z[i], b.z[i]) = (z[i][0], z[i][1]));
            }
            Model::Slope(Low, n @ (2 | 4)) => {
                for (f, x) in [(a, l), (b, r)] {
                    x.iter_mut().for_each(|x| *x = f.sv[0].run(*x, &c.main).0);
                    if n == 4 {
                        x.iter_mut().for_each(|x| *x = f.sv[1].run(*x, &c.flat).0);
                    }
                }
            }
            _ => {
                l.iter_mut().for_each(|x| *x = a.run(*x, c));
                r.iter_mut().for_each(|x| *x = b.run(*x, c));
            }
        }
    }

    #[inline]
    pub fn run(&mut self, x: f32, c: &Coefs) -> f32 {
        match c.model {
            Model::Ladder(poles) => {
                let (g, k) = (c.g, c.gain);
                // The output of the four stages for a given input is solved without a delay.
                let s = self.z[0] * g * g * g + self.z[1] * g * g + self.z[2] * g + self.z[3];
                let u = (x * (1.0 + 0.4 * k) - k * s * (1.0 - g)) / (1.0 + k * g * g * g * g);
                let mut y = 2.0 * tanh(u * 0.5);
                let mut out = 0.0;
                for i in 0..4 {
                    let v = (y - self.z[i]) * g;
                    y = v + self.z[i];
                    self.z[i] = y + v;
                    if i + 1 == poles {
                        out = y;
                    }
                }
                out
            }
            Model::Slope(p, n) => {
                let mut y = x;
                if n >= 2 {
                    let o = self.sv[0].run(y, &c.main);
                    y = pick(p, o, c.band);
                }
                if n == 4 {
                    let low = matches!(p, Low | High);
                    let o = self.sv[1].run(y, if low { &c.flat } else { &c.main });
                    y = pick(p, o, c.band);
                }
                if n % 2 == 1 {
                    let low = self.pole[0].lp(y, c.pole);
                    y = if p == High { y - low } else { low };
                }
                y
            }
            Model::Pair(a, b) => {
                let y = pick(a, self.sv[0].run(x, &c.main), c.band);
                pick(b, self.sv[1].run(y, &c.more[0]), c.band)
            }
            Model::Morph(way, stages) => {
                let at = c.var * 2.0;
                let (i, f) = if at < 1.0 { (0, at) } else { (1, at - 1.0) };
                let mut y = x;
                for s in &mut self.sv[..stages] {
                    let o = s.run(y, &c.main);
                    y = pick(way[i], o, c.band) * (1.0 - f) + pick(way[i + 1], o, c.band) * f;
                }
                y
            }
            Model::Comb(sign) => {
                self.wet = true;
                let back = self.pole[0].lp(self.long.read((c.delay - 1.0).max(1.0)), c.pole);
                let y = x + sign * c.gain * back;
                self.long.push(y);
                y * (1.0 - c.gain * c.gain).sqrt().max(0.25)
            }
            Model::DistComb(p) => {
                self.wet = true;
                let back = self.pole[0].lp(self.long.read((c.delay - 1.0).max(1.0)), c.pole);
                let y = tanh((x + c.gain * back) * 1.5);
                self.long.push(y);
                if p == Low { self.pole[1].lp(y, c.pole) } else { self.sv[0].band(y, &c.flat) }
            }
            Model::Flanger(sign) => {
                self.wet = true;
                let late = self.long.read((c.delay - 1.0).max(1.0));
                self.long.push(x + sign * c.gain * late);
                (x + sign * late) * 0.5 * (1.0 - 0.5 * c.gain)
            }
            Model::Phaser(n, sign) => {
                let mut y = x + sign * c.gain * self.held;
                for (z, a) in self.z.iter_mut().zip(&c.all).take(n) {
                    let out = a * y + *z;
                    *z = y - a * out;
                    y = out;
                }
                self.held = y;
                (x + sign * y) * 0.5 * (1.0 - 0.5 * c.gain)
            }
            Model::Bell => {
                let o = self.sv[0].run(x, &c.main);
                x + (c.gain - 1.0) * o.1 * c.band
            }
            Model::LowShelf | Model::HighShelf => {
                let o = self.sv[0].run(x, &c.main);
                let root = c.gain.sqrt();
                let (low, high) = if c.model == Model::LowShelf { (c.gain, 1.0) } else { (1.0, c.gain) };
                low * o.0 + root * c.band * o.1 + high * o.2
            }
            Model::Ring => {
                self.phase[0] = wrap(self.phase[0] + c.inc);
                x * sin1(self.phase[0])
            }
            Model::RingTwice => {
                self.phase[0] = wrap(self.phase[0] + c.inc);
                self.phase[1] = wrap(self.phase[1] + c.g);
                x * sin1(self.phase[0]) * sin1(self.phase[1]) * 1.4
            }
            Model::Hold | Model::HoldRest => {
                self.phase[0] += c.inc;
                if self.phase[0] >= 1.0 {
                    self.phase[0] -= self.phase[0].floor();
                    self.held = x;
                }
                if c.model == Model::Hold { self.held } else { x - self.held }
            }
            Model::Combs => {
                self.wet = true;
                let [a, b, d, e] = PARTS.map(|p| self.long.read((c.delay * p - 1.0).max(1.0)));
                let back = self.pole[0].lp((a + b + d + e) * 0.25, c.pole);
                self.long.push(x + back * c.gain * 1.03);
                (x + a + b + d + e) * 0.35
            }
            Model::Allpasses => {
                self.wet = true;
                let mut y = x;
                for (ring, part) in self.short.iter_mut().zip(PARTS) {
                    let late = ring.read((c.delay * part * (0.5 + c.var) - 1.0).clamp(1.0, SHORT as f32));
                    let into = y - c.gain * late;
                    ring.push(into);
                    y = late + c.gain * into;
                }
                (x + y) * 0.6
            }
            Model::Reverb => {
                self.wet = true;
                // Long delays, which are only slightly shorter at a higher frequency.
                let size = LONG as f32 * 0.4 * (c.delay / 100.0).powf(0.25).clamp(0.3, 1.0);
                let read = |r: &Ring, p: f32| r.read((size * p).clamp(1.0, SHORT as f32));
                let v = [read(&self.long, 1.0), read(&self.short[0], PARTS[1]), read(&self.short[1], PARTS[2]), read(&self.short[2], PARTS[3])];
                let sum = (v[0] + v[1] + v[2] + v[3]) * 0.5;
                for (i, v) in v.iter().enumerate() {
                    let back = (v - sum) * c.gain;
                    self.z[i] += (back - self.z[i]) * c.pole;
                    let into = x * 0.5 + self.z[i];
                    if i == 0 { self.long.push(into) } else { self.short[i - 1].push(into) }
                }
                x * 0.4 + sum
            }
            Model::French => {
                // The saturation is between two resonant stages.
                let y = 1.5 * tanh(self.sv[0].run(x * 1.2, &c.main).0 * 0.8);
                self.sv[1].run(y, &c.main).0 * (1.0 - 0.5 * c.reso)
            }
            Model::German => {
                let y = self.sv[0].run(x, &c.more[0]).0;
                self.sv[1].run(y, &c.more[1]).0
            }
            Model::AddBass => {
                let low = self.sv[0].run(x, &c.main).0;
                let deep = self.sv[1].run(x, &c.flat).0;
                self.sv[2].run(low, &c.flat).0 + deep * (0.5 + c.var)
            }
            Model::Formant(_) => {
                let [a, b, d] = &mut self.sv;
                let y = a.run(x, &c.main).1 * VOICE[0] + b.run(x, &c.more[0]).1 * VOICE[1] + d.run(x, &c.more[1]).1 * VOICE[2];
                y * c.band * 1.8
            }
            Model::Reject => {
                let a = self.sv[0].run(x, &c.more[0]).0;
                let b = self.sv[1].run(x, &c.more[1]).2;
                a + b
            }
            Model::Scream(p) => {
                let into = x + tanh(self.held * c.gain) * c.reso * 0.35;
                let o = self.sv[0].run(into, &c.flat);
                self.held = o.1 - o.2 * 0.3 * c.var;
                let y = pick(p, o, 1.4);
                y * (1.0 - 0.4 * c.reso)
            }
        }
    }
}

/// The magnitudes of the response to an impulse at 48 kHz, for the graph. The values are for multiples of
/// `48000 / 2 / len` Hz.
pub fn response(kind: usize, hz: f32, reso: f32, var: f32) -> Vec<f32> {
    const N: usize = 8192;
    // The types that change with time have no response of their own. Drawn is what is left of each frequency.
    let ratio = |i: usize| (i as f32 * 48000.0 / N as f32 / hz).max(1e-4) * std::f32::consts::PI;
    match MODELS[kind.min(MODELS.len() - 1)] {
        Model::Ring | Model::RingTwice => return vec![0.7; N / 2],
        Model::Hold => return (0..N / 2).map(|i| (ratio(i).sin() / ratio(i)).abs()).collect(),
        Model::HoldRest => {
            let rest = |r: f32| {
                let s = r.sin() / r;
                ((1.0 - s * r.cos()).powi(2) + (s * r.sin()).powi(2)).sqrt()
            };
            return (0..N / 2).map(|i| rest(ratio(i))).collect();
        }
        _ => {}
    }
    let c = Coefs::new(kind, hz, reso, var, 48000.0);
    let mut f = Filter::default();
    // The impulse is small, so that nothing is saturated.
    let mut re: Vec<f32> = (0..N).map(|i| f.run(if i == 0 { 0.01 } else { 0.0 }, &c) * 100.0).collect();
    let mut im = vec![0.0; N];
    crate::dsp::Fft::new(N).run(&mut re, &mut im);
    re.iter().zip(&im).take(N / 2).map(|(a, b)| (a * a + b * b).sqrt()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::Rng;

    fn gain_db(name: &str, hz: f32, reso: f32, var: f32, at: f32) -> f32 {
        let kind = NAMES.iter().position(|n| *n == name).unwrap();
        20.0 * response(kind, hz, reso, var)[(at / 48000.0 * 8192.0) as usize].max(1e-6).log10()
    }

    #[test]
    fn slopes_are_as_steep_as_named() {
        for (name, want) in [
            ("Ladder 6", 6.0), ("Ladder 12", 12.0), ("Ladder 18", 18.0), ("Ladder 24", 24.0),
            ("Low 6", 6.0), ("Low 12", 12.0), ("Low 18", 18.0), ("Low 24", 24.0), ("German Low", 24.0), ("French Low", 24.0),
        ] {
            // Between two and three octaves above the cutoff.
            let fall = gain_db(name, 300.0, 0.0, 0.5, 1200.0) - gain_db(name, 300.0, 0.0, 0.5, 2400.0);
            assert!((fall - want).abs() < 2.5, "{name}: {fall}");
            assert!(gain_db(name, 2000.0, 0.0, 0.5, 60.0).abs() < 4.0, "{name}");
        }
        for (name, want) in [("High 6", 6.0), ("High 12", 12.0), ("High 18", 18.0), ("High 24", 24.0)] {
            let rise = gain_db(name, 8000.0, 0.0, 0.5, 2000.0) - gain_db(name, 8000.0, 0.0, 0.5, 1000.0);
            assert!((rise - want).abs() < 2.5, "{name}: {rise}");
        }
    }

    #[test]
    fn types_differ_and_have_even_levels() {
        let all: Vec<Vec<f32>> = (0..NAMES.len()).map(|k| response(k, 1500.0, 0.4, 0.7)).collect();
        for (a, name) in all.iter().zip(NAMES).filter(|(_, n)| !n.starts_with("Ring Mod")) {
            let top = a.iter().fold(0.0f32, |m, x| m.max(*x));
            assert!((0.05..14.0).contains(&top), "{name}: {top}");
            let same = all.iter().zip(NAMES).filter(|(b, _)| a.iter().zip(*b).all(|(x, y)| (x - y).abs() < 0.02 * top));
            let same: Vec<_> = same.map(|x| x.1).collect();
            assert_eq!(same.len(), 1, "{same:?} are the same");
        }
    }

    #[test]
    fn every_type_is_stable_while_it_is_moved() {
        let mut rng = Rng::new(3);
        for (kind, name) in NAMES.iter().enumerate() {
            let mut f = Filter::default();
            let mut top = 0.0f32;
            for block in 0..3000 {
                let reso = if block % 3 == 0 { 1.0 } else { rng.uni() };
                let c = Coefs::new(kind, 20.0 * 900f32.powf(rng.uni()), reso, rng.uni(), 96000.0);
                for _ in 0..16 {
                    let y = f.run(rng.bi(), &c);
                    assert!(y.is_finite(), "{name}");
                    top = top.max(y.abs());
                }
            }
            assert!(top < 60.0, "{name}: {top}");
            // Nothing is left after a reset.
            f.clear();
            let c = Coefs::new(kind, 500.0, 1.0, 0.5, 96000.0);
            assert!((0..6000).all(|_| f.run(0.0, &c) == 0.0), "{name}");
        }
    }
}
