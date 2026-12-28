//! Drawbar Tonewheel Organ: an additive organ in the style of the 1950s and 60s tonewheel
//! organs, followed by a scanner vibrato/chorus, an overdriven preamp and a rotary speaker.
//!
//! Each key sums nine sines (the drawbars at 16', 5 1/3', 8', 4', 2 2/3', 2', 1 3/5', 1 1/3' and
//! 1'), in steps of 3 dB. With foldback, partials above the top tonewheel are moved down by
//! octaves, and those below the lowest one are moved up. A decaying second or third harmonic
//! (percussion) is added; its envelope is shared by all keys and is started only when no other
//! key is held. A short burst of high-passed noise is added at key press and release (click).
//!
//! The summed keys pass through, in this order:
//! - a modulated delay line (scanner): vibrato (wet only) or chorus (wet and dry equally);
//! - a 2x oversampled tanh stage (overdrive) and a one-pole tone control;
//! - the rotary speaker: a crossover at about 800 Hz sends the highs to a horn and the lows to a
//!   drum. Each rotor is a pair of modulated delays (Doppler) and gains (amplitude modulation),
//!   read at two microphone angles for stereo. The rotor speeds approach their targets (off and
//!   slow: slow, fast: fast) exponentially, the drum slower than the horn.
//!
//! Vibrato and rotary are off at the parameter defaults, so that the pitch is not modulated.

use super::{Info, Poly, Synth, Voice};
use crate::dsp::{Env, EnvRates, OnePole, Ring, Rng, Svf, SvfK, db, pitch_hz, sin1, tanh, wrap};
use crate::live::Report;
use crate::params::{Curve, Defs, Smooth, Unit, choice, p, pct, secs};

/// Frames between parameter updates.
const CTRL: usize = 16;
/// Pitch ratios of the nine drawbars.
const RATIO: [f32; 9] = [0.5, 1.5, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 8.0];
/// Frequency range of the tonewheels in Hz.
const WHEEL_MIN: f32 = 32.7;
const WHEEL_MAX: f32 = 7040.0;
/// Swing of the scanner delay and its wet level, for the modes off, V1-V3 and C1-C3.
const SCAN_MS: [f32; 7] = [0.0, 0.13, 0.26, 0.42, 0.13, 0.26, 0.42];
const SCAN_WET: [f32; 7] = [0.0, 1.0, 1.0, 1.0, 0.5, 0.5, 0.5];
/// Rotor speeds in turns per second for slow and fast.
const HORN_HZ: [f32; 2] = [0.7, 6.6];
const DRUM_HZ: [f32; 2] = [0.6, 5.8];

// Indices into the parameter table.
const LEVEL: usize = 0;
const CLICK: usize = 1;
const FOLD: usize = 2;
const BARS: usize = 3;
const PERC_MODE: usize = 12;
const PERC_LEVEL: usize = 13;
const PERC_DECAY: usize = 14;
const VIB_MODE: usize = 15;
const VIB_RATE: usize = 16;
const VIB_DEPTH: usize = 17;
const DRIVE: usize = 18;
const TONE: usize = 19;
const ROT_SPEED: usize = 20;
const ROT_DEPTH: usize = 21;
const ROT_WIDTH: usize = 22;
const ROT_RAMP: usize = 23;
const ROT_CROSS: usize = 24;

const fn bar(group: &'static str, name: &'static str, def: f32) -> crate::params::ParamDef {
    p(group, name, 0.0, 8.0, def, Curve::Int, Unit::None)
}

const PARAMS: Defs = &[
    pct("Voice", "Level", 0.7),
    pct("Voice", "Click", 0.3),
    choice("Voice", "Foldback", &["Off", "On"], 1),
    bar("Bars low", "16'", 0.0),
    bar("Bars low", "5 1/3'", 0.0),
    bar("Bars low", "8'", 8.0),
    bar("Bars low", "4'", 3.0),
    bar("Bars high", "2 2/3'", 0.0),
    bar("Bars high", "2'", 0.0),
    bar("Bars high", "1 3/5'", 0.0),
    bar("Bars high", "1 1/3'", 0.0),
    bar("Bars high", "1'", 0.0),
    choice("Percussion", "Mode", &["Off", "2nd", "3rd"], 0),
    pct("Percussion", "Level", 0.6),
    secs("Percussion", "Decay", 0.05, 1.5, 0.3),
    choice("Scanner", "Mode", &["Off", "V1", "V2", "V3", "C1", "C2", "C3"], 0),
    p("Scanner", "Rate", 4.0, 9.0, 6.7, Curve::Lin, Unit::Hz),
    pct("Scanner", "Depth", 0.5),
    pct("Preamp", "Drive", 0.0),
    p("Preamp", "Tone", 1000.0, 16000.0, 16000.0, Curve::Exp, Unit::Hz),
    choice("Rotary", "Speed", &["Off", "Slow", "Fast"], 0),
    pct("Rotary", "Depth", 0.7),
    pct("Rotary", "Width", 0.7),
    secs("Rotary", "Ramp", 0.3, 6.0, 1.5),
    p("Rotary", "Crossover", 300.0, 1500.0, 800.0, Curve::Exp, Unit::Hz),
];

pub static INFO: Info = Info {
    name: "Drawbar Tonewheel Organ",
    params: PARAMS,
    presets: &[
        ("Gospel Full", &[
            ("bars_low.16'", 8.0), ("bars_low.5_1/3'", 8.0), ("bars_low.8'", 8.0), ("bars_low.4'", 0.0),
            ("bars_high.2_2/3'", 0.0), ("bars_high.2'", 0.0),
            ("scanner.mode", 6.0), ("preamp.drive", 0.2), ("rotary.speed", 1.0),
        ]),
        ("Jazz Percussive", &[
            ("bars_low.16'", 8.0), ("bars_low.5_1/3'", 8.0), ("bars_low.8'", 8.0), ("bars_low.4'", 0.0),
            ("percussion.mode", 2.0), ("percussion.level", 0.7), ("percussion.decay", 0.25),
            ("scanner.mode", 6.0), ("preamp.drive", 0.3), ("rotary.speed", 2.0), ("voice.click", 0.5),
        ]),
        ("Stadium Rock", &[
            ("bars_low.16'", 8.0), ("bars_low.5_1/3'", 6.0), ("bars_low.8'", 8.0), ("bars_low.4'", 8.0),
            ("bars_high.2_2/3'", 6.0), ("bars_high.2'", 6.0), ("bars_high.1_3/5'", 4.0),
            ("bars_high.1_1/3'", 6.0), ("bars_high.1'", 6.0), ("preamp.drive", 0.7),
            ("scanner.mode", 3.0), ("rotary.speed", 2.0), ("voice.level", 0.55),
        ]),
        ("Soft Flutes", &[
            ("bars_low.8'", 7.0), ("bars_low.4'", 5.0), ("bars_high.2'", 3.0), ("voice.click", 0.15),
            ("scanner.mode", 2.0), ("rotary.speed", 1.0), ("rotary.depth", 0.5),
        ]),
        ("Reggae Bubble", &[
            ("bars_low.8'", 8.0), ("bars_low.4'", 8.0), ("percussion.mode", 1.0), ("percussion.level", 0.9),
            ("percussion.decay", 0.12), ("voice.click", 0.6), ("preamp.drive", 0.1),
        ]),
        ("Cathedral Pipes", &[
            ("bars_low.16'", 8.0), ("bars_low.8'", 6.0), ("bars_low.4'", 7.0), ("bars_high.2_2/3'", 4.0),
            ("bars_high.2'", 5.0), ("bars_high.1_1/3'", 3.0), ("bars_high.1'", 3.0), ("voice.click", 0.1),
            ("rotary.speed", 1.0), ("rotary.depth", 0.35), ("rotary.width", 1.0),
        ]),
    ],
    pads: &[],
    tabs: &[],
    mods: None,
    shapes: &[],
    home: 60,
    graphs: crate::graphs::tonewheel_organ::GRAPHS,
    make: |sr| Box::new(Organ::new(sr)),
};

/// One held key.
#[derive(Default)]
struct Key {
    hz: f32,
    vel: f32,
    env: Env,
    phase: [f32; 9],
    inc: [f32; 9],
    /// Gain of each drawbar, with the mask of partials that are not sounding set to zero.
    w: [f32; 9],
    pphase: f32,
    pinc: f32,
    /// Remaining amplitude of the key click.
    click: f32,
    last_noise: f32,
}

impl Voice for Key {
    fn start(&mut self, pitch: u8, vel: f32, legato: bool) {
        self.hz = pitch_hz(pitch as f32);
        self.vel = 0.45 + 0.55 * vel;
        if self.env.idle() {
            self.phase = [0.0; 9];
            self.pphase = 0.0;
        }
        if !legato {
            self.env.trigger();
            self.click = 1.0;
        }
    }
    fn release(&mut self) {
        if !self.env.idle() {
            self.click = 0.35;
        }
        self.env.release();
    }
    fn idle(&self) -> bool {
        self.env.idle()
    }
}

/// Amplitude of a drawbar position: 3 dB per step, and silent at 0.
fn bar_gain(steps: f32) -> f32 {
    if steps < 0.5 { 0.0 } else { db((steps - 8.0) * 3.0) }
}

/// Moves a frequency into the range of the tonewheels, or returns `None` when it is muted.
fn place(mut f: f32, fold: bool, max: f32) -> Option<f32> {
    if f > max {
        if !fold {
            return None;
        }
        for _ in 0..8 {
            if f <= max {
                break;
            }
            f *= 0.5;
        }
    }
    if fold && f < WHEEL_MIN {
        for _ in 0..8 {
            if f >= WHEEL_MIN {
                break;
            }
            f *= 2.0;
        }
    }
    Some(f)
}

/// Tanh stage at twice the sample rate. A half-band filter [-1 0 9 16 9 0 -1]/32 is used both for
/// the interpolation (cubic midpoints) and the decimation. The delay is three samples.
#[derive(Default)]
struct Overdrive {
    x: [f32; 4],
    m: [f32; 3],
}

impl Overdrive {
    fn run(&mut self, input: f32, gain: f32, scale: f32, wet: f32) -> f32 {
        let sat = |v: f32| v + wet * (tanh(gain * v) * scale - v);
        self.x = [self.x[1], self.x[2], self.x[3], input];
        let [c, a, b, d] = self.x;
        let mid = sat((9.0 * (a + b) - (c + d)) / 16.0);
        let out = 0.5 * sat(c) + 0.28125 * (self.m[1] + self.m[2]) - 0.03125 * (self.m[0] + mid);
        self.m = [self.m[1], self.m[2], mid];
        out
    }
}

/// The rotary speaker.
struct Rotary {
    inv_sr: f32,
    /// Horn and drum radius in samples of travel time.
    horn_r: f32,
    drum_r: f32,
    split: [Svf; 2],
    k: SvfK,
    horn: Ring,
    drum: Ring,
    horn_hz: f32,
    drum_hz: f32,
    horn_turn: f32,
    drum_turn: f32,
    horn_k: f32,
    drum_k: f32,
    target: usize,
    mix: f32,
    live: bool,
    depth: f32,
    width: f32,
}

impl Rotary {
    fn new(sr: f32) -> Self {
        let len = (0.0013 * sr) as usize + 32;
        Self {
            inv_sr: 1.0 / sr,
            horn_r: 0.17 * sr / 343.0,
            drum_r: 0.22 * sr / 343.0,
            split: Default::default(),
            k: SvfK::new(800.0, 0.0, sr),
            horn: Ring::new(len),
            drum: Ring::new(len),
            horn_hz: HORN_HZ[0],
            drum_hz: DRUM_HZ[0],
            horn_turn: 0.0,
            drum_turn: 0.0,
            horn_k: 0.0,
            drum_k: 0.0,
            target: 0,
            mix: 0.0,
            live: false,
            depth: 0.0,
            width: 0.0,
        }
    }

    fn control(&mut self, v: &[f32], sr: f32) {
        let speed = v[ROT_SPEED] as usize;
        self.live = speed > 0;
        self.target = speed.saturating_sub(1).min(1);
        let ramp = v[ROT_RAMP];
        let k = |tc: f32| 1.0 - (-(CTRL as f32) / (sr * tc)).exp();
        self.horn_k = k(ramp * 0.4);
        self.drum_k = k(ramp * 1.2);
        self.horn_hz += (HORN_HZ[self.target] - self.horn_hz) * self.horn_k;
        self.drum_hz += (DRUM_HZ[self.target] - self.drum_hz) * self.drum_k;
        self.mix += (if self.live { 1.0 } else { 0.0 } - self.mix) * 0.05;
        if !self.live && self.mix < 1e-4 {
            self.mix = 0.0;
        }
        self.depth = v[ROT_DEPTH];
        self.width = v[ROT_WIDTH];
        self.k = SvfK::new(v[ROT_CROSS], 0.0, sr);
    }

    /// Returns the left and right signals.
    #[inline]
    fn run(&mut self, x: f32) -> (f32, f32) {
        let lo = {
            let a = self.split[0].run(x, &self.k).0;
            self.split[1].run(a, &self.k).0
        };
        self.horn.push(x - lo);
        self.drum.push(lo);
        self.horn_turn = wrap(self.horn_turn + self.horn_hz * self.inv_sr);
        self.drum_turn = wrap(self.drum_turn + self.drum_hz * self.inv_sr);
        if self.mix == 0.0 {
            return (x, x);
        }
        let d = self.depth;
        let mut out = [0.0; 2];
        for (m, o) in out.iter_mut().enumerate() {
            let side = m as f32 * 2.0 - 1.0;
            let mic = side * self.width * 0.25;
            // The cosine of the angle between the rotor and the microphone is 1 when facing it.
            let ch = sin1(self.horn_turn - mic + 0.25);
            let cd = sin1(-self.drum_turn - mic + 0.25);
            let h = self.horn.read(4.0 + self.horn_r * d * (1.0 - ch)) * (1.0 - 0.5 * d * (1.0 - ch));
            let dr = self.drum.read(4.0 + self.drum_r * 0.35 * d * (1.0 - cd)) * (1.0 - 0.45 * d * (1.0 - cd));
            *o = (h + dr) / (1.0 - 0.4 * d);
        }
        (x + (out[0] - x) * self.mix, x + (out[1] - x) * self.mix)
    }
}

struct Organ {
    sr: f32,
    params: Smooth,
    poly: Poly<Key>,
    tick: usize,
    rng: Rng,
    rates: EnvRates,
    /// Smoothed drawbar gains, and the indices of those that are not zero.
    gain: [f32; 9],
    active: [usize; 9],
    nactive: usize,
    norm: f32,
    /// Set by a note start, so that the key frequencies are placed at the next frame.
    retune: bool,
    down: [bool; 128],
    held: u32,
    perc: f32,
    perc_k: f32,
    perc_gain: f32,
    perc_ratio: f32,
    click_gain: f32,
    click_k: f32,
    scan: Ring,
    scan_turn: f32,
    scan_inc: f32,
    scan_swing: f32,
    scan_wet: f32,
    over: Overdrive,
    over_gain: f32,
    over_scale: f32,
    over_wet: f32,
    tone: OnePole,
    tone_k: f32,
    level: f32,
    rotary: Rotary,
}

impl Organ {
    fn new(sr: f32) -> Self {
        Self {
            sr,
            params: Smooth::new(PARAMS),
            poly: Poly::new(16, |_| Key::default()),
            tick: 0,
            rng: Rng::new(7),
            rates: EnvRates::new(0.004, 1.0, 1.0, 0.03, sr),
            gain: [0.0; 9],
            active: [0; 9],
            nactive: 0,
            norm: 1.0,
            retune: true,
            down: [false; 128],
            held: 0,
            perc: 0.0,
            perc_k: 0.999,
            perc_gain: 0.0,
            perc_ratio: 2.0,
            click_gain: 0.0,
            click_k: (-1.0 / (0.0015 * sr)).exp(),
            scan: Ring::new((0.006 * sr) as usize),
            scan_turn: 0.0,
            scan_inc: 0.0,
            scan_swing: 0.0,
            scan_wet: 0.0,
            over: Overdrive::default(),
            over_gain: 1.0,
            over_scale: 1.0,
            over_wet: 0.0,
            tone: OnePole(0.0),
            tone_k: 1.0,
            level: 0.0,
            rotary: Rotary::new(sr),
        }
    }

    /// Updates everything that is not computed for every frame.
    fn control(&mut self) {
        self.params.step();
        let v = &self.params.now;
        let sr = self.sr;

        let mut total = 0.0;
        self.nactive = 0;
        for j in 0..9 {
            let target = bar_gain(v[BARS + j]);
            self.gain[j] += (target - self.gain[j]) * 0.15;
            if target == 0.0 && self.gain[j] < 1e-4 {
                self.gain[j] = 0.0;
            } else {
                self.active[self.nactive] = j;
                self.nactive += 1;
            }
            total += self.gain[j];
        }
        self.norm = 0.55 / (0.4 + total).powf(0.65);

        let perc_mode = v[PERC_MODE] as usize;
        self.perc_ratio = if perc_mode == 2 { 3.0 } else { 2.0 };
        self.perc_gain = if perc_mode == 0 { 0.0 } else { v[PERC_LEVEL] * 0.7 };
        self.perc_k = (-4.6 / (v[PERC_DECAY] * sr)).exp();
        self.click_gain = v[CLICK] * 0.3;

        let mode = (v[VIB_MODE] as usize).min(6);
        self.scan_wet += (SCAN_WET[mode] - self.scan_wet) * 0.1;
        let swing = SCAN_MS[mode] * 0.002 * sr * v[VIB_DEPTH];
        self.scan_swing += (swing - self.scan_swing) * 0.1;
        self.scan_inc = v[VIB_RATE] / sr;

        let drive = v[DRIVE];
        self.over_gain = 1.0 + drive * 9.0;
        self.over_scale = self.over_gain.powf(-0.6);
        self.over_wet = (drive * 8.0).min(1.0);
        self.tone_k = OnePole::coef(v[TONE], sr);
        self.level = v[LEVEL];
        self.rotary.control(v, sr);

        self.place_keys();
    }

    /// The sum of all keys for one frame.
    #[inline]
    fn keys(&mut self) -> f32 {
        let pk = self.perc_gain * self.perc;
        let mut sum = 0.0;
        for k in self.poly.voices.iter_mut().filter(|k| !k.idle()) {
            let mut s = 0.0;
            for &j in &self.active[..self.nactive] {
                k.phase[j] += k.inc[j];
                if k.phase[j] >= 1.0 {
                    k.phase[j] -= 1.0;
                }
                s += k.w[j] * sin1(k.phase[j]);
            }
            if pk > 1e-5 {
                k.pphase += k.pinc;
                if k.pphase >= 1.0 {
                    k.pphase -= 1.0;
                }
                s += pk * sin1(k.pphase);
            }
            s *= self.norm * k.vel;
            if k.click > 1e-3 {
                let n = self.rng.bi();
                s += (n - k.last_noise) * k.click * self.click_gain;
                k.last_noise = n;
                k.click *= self.click_k;
            }
            sum += s * k.env.next(&self.rates);
        }
        sum
    }
}

impl Synth for Organ {
    fn set_params(&mut self, v: &[f32], jump: bool) {
        self.params.set(v, jump);
        if jump {
            self.gain = std::array::from_fn(|j| bar_gain(self.params.now[BARS + j]));
            self.control();
            self.tick = 1;
        }
    }

    fn note_on(&mut self, pitch: u8, vel: f32) {
        let i = (pitch as usize).min(127);
        if self.held == 0 {
            self.perc = 1.0;
        }
        if !self.down[i] {
            self.down[i] = true;
            self.held += 1;
        }
        self.poly.note_on(pitch, vel);
        self.retune = true;
    }

    fn note_off(&mut self, pitch: u8) {
        let i = (pitch as usize).min(127);
        if self.down[i] {
            self.down[i] = false;
            self.held -= 1;
        }
        self.poly.note_off(pitch);
    }

    fn render(&mut self, l: &mut [f32], r: &mut [f32]) {
        let base = 0.002 * self.sr;
        for (l, r) in l.iter_mut().zip(r) {
            if self.tick == 0 {
                self.control();
                self.retune = false;
            } else if self.retune {
                self.retune = false;
                self.place_keys();
            }
            self.tick = (self.tick + 1) % CTRL;

            let mut x = self.keys();
            self.perc *= self.perc_k;

            // Scanner: vibrato and chorus.
            self.scan.push(x);
            if self.scan_wet > 1e-4 {
                self.scan_turn = wrap(self.scan_turn + self.scan_inc);
                let wet = self.scan.read(base + self.scan_swing * sin1(self.scan_turn));
                x += (wet - x) * self.scan_wet;
            }

            x = self.over.run(x, self.over_gain, self.over_scale, self.over_wet);
            x = self.tone.lp(x, self.tone_k);

            let (a, b) = self.rotary.run(x);
            *l = a * self.level;
            *r = b * self.level;
        }
    }

    // The level of the percussion, and the phase of the scanner.
    fn live(&self, out: &mut Report) {
        if self.perc_gain > 0.0 && self.perc > 1e-3 {
            out[0] = self.perc;
        }
        if self.scan_wet > 1e-4 {
            out[1] = self.scan_turn;
        }
    }
}

impl Organ {
    /// Sets the frequencies and gains of the partials of all sounding keys.
    fn place_keys(&mut self) {
        let fold = self.params.now[FOLD] > 0.5;
        let max = WHEEL_MAX.min(0.45 * self.sr);
        for k in self.poly.voices.iter_mut().filter(|k| !k.idle()) {
            for j in 0..9 {
                let f = place(k.hz * RATIO[j], fold, max);
                k.inc[j] = f.unwrap_or(0.0) / self.sr;
                k.w[j] = if f.is_some() { self.gain[j] } else { 0.0 };
            }
            k.pinc = place(k.hz * self.perc_ratio, fold, max).unwrap_or(0.0) / self.sr;
        }
    }
}
