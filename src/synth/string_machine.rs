//! String Machine Ensemble: a 1970s divide-down string synthesizer.
//!
//! Every key drives four band-limited saw oscillators, one for each register: contrabass (one
//! octave below the key), cello (at the key), viola (one octave above) and violin (two octaves
//! above). The keys of a register are summed and then shaped by a filter that is fixed for the
//! register (dark low-pass, low-pass, band-pass, high-pass), as in the original machines, where
//! the register tone does not follow the pitch. The envelope is a gentle attack and release.
//!
//! The mix then passes through a high-pass and a low-pass (tone), and the three-tap ensemble:
//! a delay line (a bucket-brigade device in the originals) is read at three taps, each moved by a
//! slow and a fast sine LFO. The LFO phases of the taps are 120 degrees apart. The taps are
//! spread over the stereo field. The last stage is an optional stereo phaser (six all-pass
//! stages, with LFOs 90 degrees apart for the two sides).
//!
//! The ensemble and the phaser are off at the parameter defaults.

use super::{Info, Poly, Synth, Voice};
use crate::dsp::{Env, EnvRates, OnePole, Ring, Svf, SvfK, blep, sin1, wrap};
use crate::live::Report;
use crate::params::{Curve, Defs, Smooth, Unit, p, pct, secs};

/// Frames between parameter updates.
const CTRL: usize = 16;
/// Pitch ratio of the registers: contrabass, cello, viola, violin.
const RATIO: [f32; 4] = [0.5, 1.0, 2.0, 4.0];
/// Output gain of the registers, so that they are about equally loud.
const TRIM: [f32; 4] = [1.6, 1.0, 1.4, 1.2];
/// Base delay of the ensemble taps, and the swing of the slow and the fast LFO, in seconds.
const ENS_BASE: f32 = 0.006;
const ENS_SLOW: f32 = 0.0022;
const ENS_FAST: f32 = 0.00035;
/// Gain of the three taps in the left and the right channel.
const TAP_L: [f32; 3] = [0.55, 0.35, 0.1];
const TAP_R: [f32; 3] = [0.1, 0.35, 0.55];
const STAGES: usize = 6;

// Indices into the parameter table.
const LEVEL: usize = 0;
const FINE: usize = 1;
const REG: usize = 2;
const ATTACK: usize = 6;
const RELEASE: usize = 7;
const LOW_CUT: usize = 8;
const HIGH_CUT: usize = 9;
const ENS_MIX: usize = 10;
const ENS_DEPTH: usize = 11;
const ENS_SLOW_HZ: usize = 12;
const ENS_FAST_HZ: usize = 13;
const ENS_SHIMMER: usize = 14;
const PH_AMOUNT: usize = 15;
const PH_RATE: usize = 16;
const PH_DEPTH: usize = 17;
const PH_FEEDBACK: usize = 18;

const PARAMS: Defs = &[
    pct("Voice", "Level", 0.7),
    p("Voice", "Fine", -50.0, 50.0, 0.0, Curve::Lin, Unit::Cent),
    pct("Registers", "Basses", 0.0),
    pct("Registers", "Cellos", 0.8),
    pct("Registers", "Violas", 0.5),
    pct("Registers", "Violins", 0.3),
    secs("Env", "Attack", 0.005, 3.0, 0.1),
    secs("Env", "Release", 0.05, 4.0, 0.4),
    p("Tone", "Low Cut", 20.0, 1000.0, 40.0, Curve::Exp, Unit::Hz),
    p("Tone", "High Cut", 800.0, 16000.0, 9000.0, Curve::Exp, Unit::Hz),
    pct("Ensemble", "Mix", 0.0),
    pct("Ensemble", "Depth", 0.7),
    p("Ensemble", "Slow", 0.1, 2.0, 0.55, Curve::Exp, Unit::Hz),
    p("Ensemble", "Fast", 2.0, 9.0, 6.0, Curve::Exp, Unit::Hz),
    pct("Ensemble", "Shimmer", 0.4),
    pct("Phaser", "Amount", 0.0),
    p("Phaser", "Rate", 0.05, 4.0, 0.35, Curve::Exp, Unit::Hz),
    pct("Phaser", "Depth", 0.8),
    pct("Phaser", "Feedback", 0.4),
];

pub static INFO: Info = Info {
    name: "String Machine Ensemble",
    params: PARAMS,
    presets: &[
        ("Classic Section", &[
            ("registers.basses", 0.25), ("registers.cellos", 0.8), ("registers.violas", 0.55),
            ("registers.violins", 0.35), ("ensemble.mix", 0.85),
        ]),
        ("Slow Cloud", &[
            ("registers.basses", 0.4), ("registers.violas", 0.7), ("registers.violins", 0.5),
            ("env.attack", 0.9), ("env.release", 1.6), ("ensemble.mix", 1.0), ("ensemble.depth", 1.0),
            ("ensemble.slow", 0.35), ("ensemble.shimmer", 0.6), ("tone.high_cut", 4500.0),
        ]),
        ("Phase Tutti", &[
            ("registers.basses", 0.35), ("registers.cellos", 0.7), ("registers.violas", 0.6),
            ("registers.violins", 0.55), ("ensemble.mix", 0.6), ("phaser.amount", 0.8),
            ("phaser.rate", 0.3), ("phaser.feedback", 0.55), ("env.attack", 0.25), ("env.release", 0.8),
        ]),
        ("Cello Choir", &[
            ("registers.basses", 0.7), ("registers.cellos", 1.0), ("registers.violas", 0.1),
            ("registers.violins", 0.0), ("env.attack", 0.18), ("env.release", 0.6),
            ("ensemble.mix", 0.7), ("ensemble.slow", 0.45), ("tone.high_cut", 2600.0),
        ]),
        ("Bright Pluck Strings", &[
            ("registers.cellos", 0.5), ("registers.violas", 0.6), ("registers.violins", 0.9),
            ("env.attack", 0.01), ("env.release", 0.18), ("ensemble.mix", 0.6),
            ("ensemble.fast", 7.5), ("ensemble.shimmer", 0.7), ("tone.low_cut", 150.0),
        ]),
        ("Dry Synth Pad", &[
            ("registers.basses", 0.5), ("registers.cellos", 0.6), ("registers.violas", 0.2),
            ("registers.violins", 0.1), ("env.attack", 0.4), ("env.release", 1.0),
            ("ensemble.mix", 0.25), ("tone.high_cut", 3000.0), ("voice.fine", 6.0),
        ]),
    ],
    pads: &[],
    tabs: &[],
    mods: None,
    shapes: &[],
    home: 60,
    graphs: crate::graphs::string_machine::GRAPHS,
    make: |sr| Box::new(StringMachine::new(sr)),
};

#[derive(Default)]
struct Key {
    hz: f32,
    vel: f32,
    env: Env,
    phase: [f32; 4],
}

impl Voice for Key {
    fn start(&mut self, pitch: u8, vel: f32, legato: bool) {
        self.hz = crate::dsp::pitch_hz(pitch as f32);
        self.vel = 0.5 + 0.5 * vel;
        if self.env.idle() {
            // The oscillators of a divide-down machine are free-running; here the start phase
            // depends on the key, so that the saws of a chord do not begin aligned.
            let seed = pitch as f32 * 0.381_966;
            self.phase = std::array::from_fn(|i| wrap(seed + i as f32 * 0.25));
        }
        if !legato {
            self.env.trigger();
        }
    }
    fn release(&mut self) {
        self.env.release();
    }
    fn idle(&self) -> bool {
        self.env.idle()
    }
}

/// First-order all-pass stages with a shared coefficient.
#[derive(Default)]
struct Phaser {
    z: [f32; STAGES],
    last: f32,
    c: f32,
    turn: f32,
}

impl Phaser {
    #[inline]
    fn run(&mut self, x: f32, feedback: f32) -> f32 {
        let mut y = x + self.last * feedback;
        for z in &mut self.z {
            let out = self.c * y + *z;
            *z = y - self.c * out;
            y = out;
        }
        self.last = y;
        y
    }
}

struct StringMachine {
    sr: f32,
    params: Smooth,
    poly: Poly<Key>,
    tick: usize,
    rates: EnvRates,
    /// Fixed filters of the registers; the viola uses two.
    reg: [Svf; 5],
    reg_k: [SvfK; 4],
    viola_low: SvfK,
    reg_gain: [f32; 4],
    fine: f32,
    hp: Svf,
    lp: Svf,
    hp_k: SvfK,
    lp_k: SvfK,
    /// The anti-aliasing filter of the delay line.
    bbd: OnePole,
    bbd_k: f32,
    ring: Ring,
    slow: f32,
    fast: f32,
    slow_inc: f32,
    fast_inc: f32,
    slow_swing: f32,
    fast_swing: f32,
    ens_mix: f32,
    phaser: [Phaser; 2],
    ph_inc: f32,
    ph_amount: f32,
    ph_depth: f32,
    ph_feedback: f32,
    level: f32,
}

impl StringMachine {
    fn new(sr: f32) -> Self {
        Self {
            sr,
            params: Smooth::new(PARAMS),
            poly: Poly::new(16, |_| Key::default()),
            tick: 0,
            rates: EnvRates::new(0.1, 1.0, 1.0, 0.4, sr),
            reg: Default::default(),
            reg_k: [
                SvfK::new(500.0, 0.0, sr),
                SvfK::new(1800.0, 0.0, sr),
                SvfK::new(5000.0, 0.0, sr),
                SvfK::new(700.0, 0.0, sr),
            ],
            viola_low: SvfK::new(500.0, 0.0, sr),
            reg_gain: [0.0; 4],
            fine: 1.0,
            hp: Svf::default(),
            lp: Svf::default(),
            hp_k: SvfK::default(),
            lp_k: SvfK::default(),
            bbd: OnePole(0.0),
            bbd_k: OnePole::coef(7000.0, sr),
            ring: Ring::new((0.012 * sr) as usize),
            slow: 0.0,
            fast: 0.0,
            slow_inc: 0.0,
            fast_inc: 0.0,
            slow_swing: 0.0,
            fast_swing: 0.0,
            ens_mix: 0.0,
            phaser: Default::default(),
            ph_inc: 0.0,
            ph_amount: 0.0,
            ph_depth: 0.0,
            ph_feedback: 0.0,
            level: 0.0,
        }
    }

    /// Updates everything that is not computed for every frame.
    fn control(&mut self) {
        self.params.step();
        let v = &self.params.now;
        let sr = self.sr;
        self.rates = EnvRates::new(v[ATTACK], 1.0, 1.0, v[RELEASE], sr);
        for i in 0..4 {
            self.reg_gain[i] = v[REG + i] * TRIM[i];
        }
        self.fine = (v[FINE] / 1200.0).exp2();
        self.hp_k = SvfK::new(v[LOW_CUT], 0.0, sr);
        self.lp_k = SvfK::new(v[HIGH_CUT], 0.0, sr);
        self.level = v[LEVEL];

        let depth = v[ENS_DEPTH];
        self.ens_mix = v[ENS_MIX];
        self.slow_inc = v[ENS_SLOW_HZ] / sr;
        self.fast_inc = v[ENS_FAST_HZ] / sr;
        self.slow_swing = ENS_SLOW * sr * depth;
        self.fast_swing = ENS_FAST * sr * depth * v[ENS_SHIMMER] * 2.0;

        self.ph_amount = v[PH_AMOUNT];
        self.ph_depth = v[PH_DEPTH];
        self.ph_feedback = v[PH_FEEDBACK] * 0.8;
        self.ph_inc = v[PH_RATE] * CTRL as f32 / sr;
        if self.ph_amount > 0.0 {
            for (i, ph) in self.phaser.iter_mut().enumerate() {
                ph.turn = wrap(ph.turn + self.ph_inc);
                let sweep = 0.5 + 0.5 * self.ph_depth * sin1(ph.turn + 0.25 * i as f32);
                let hz = 250.0 * 14.0f32.powf(sweep);
                let t = (std::f32::consts::PI * hz / sr).tan();
                ph.c = (1.0 - t) / (1.0 + t);
            }
        }
    }

    /// The registers of all keys for one frame, as a mono signal.
    #[inline]
    fn keys(&mut self) -> f32 {
        let mut acc = [0.0f32; 4];
        for k in self.poly.voices.iter_mut().filter(|k| !k.idle()) {
            let gain = k.env.next(&self.rates) * k.vel;
            for i in 0..4 {
                // A register above the audible range is silent.
                let dt = k.hz * RATIO[i] * self.fine / self.sr;
                if self.reg_gain[i] > 0.0 && dt < 0.45 {
                    k.phase[i] += dt;
                    k.phase[i] -= (k.phase[i] >= 1.0) as u32 as f32;
                    acc[i] += (1.0 - 2.0 * k.phase[i] + blep(k.phase[i], dt)) * gain;
                }
            }
        }
        let g = &self.reg_gain;
        let bass = self.reg[0].run(acc[0], &self.reg_k[0]).0;
        let cello = self.reg[1].run(acc[1], &self.reg_k[1]).0;
        let viola = self.reg[2].run(acc[2], &self.reg_k[2]).0 - self.reg[3].run(acc[2], &self.viola_low).0;
        let violin = self.reg[4].run(acc[3], &self.reg_k[3]).2;
        bass * g[0] + cello * g[1] + viola * g[2] + violin * g[3]
    }
}

impl Synth for StringMachine {
    fn set_params(&mut self, v: &[f32], jump: bool) {
        self.params.set(v, jump);
        if jump {
            self.control();
            self.tick = 1;
        }
    }

    fn note_on(&mut self, pitch: u8, vel: f32) {
        self.poly.note_on(pitch, vel);
    }

    fn note_off(&mut self, pitch: u8) {
        self.poly.note_off(pitch);
    }

    fn render(&mut self, l: &mut [f32], r: &mut [f32]) {
        let base = ENS_BASE * self.sr;
        for (l, r) in l.iter_mut().zip(r) {
            if self.tick == 0 {
                self.control();
            }
            self.tick = (self.tick + 1) % CTRL;

            let mut x = self.keys();
            x = self.hp.run(x, &self.hp_k).2;
            x = self.lp.run(x, &self.lp_k).0;
            x *= 0.33;

            self.ring.push(self.bbd.lp(x, self.bbd_k));
            let (mut a, mut b) = (x, x);
            if self.ens_mix > 0.0 {
                self.slow = wrap(self.slow + self.slow_inc);
                self.fast = wrap(self.fast + self.fast_inc);
                let (mut wl, mut wr) = (0.0, 0.0);
                for i in 0..3 {
                    let off = i as f32 / 3.0;
                    let d = base + self.slow_swing * sin1(self.slow + off) + self.fast_swing * sin1(self.fast + off);
                    let tap = self.ring.read(d);
                    wl += tap * TAP_L[i];
                    wr += tap * TAP_R[i];
                }
                let dry = 1.0 - 0.5 * self.ens_mix;
                a = x * dry + wl * self.ens_mix;
                b = x * dry + wr * self.ens_mix;
            }

            if self.ph_amount > 0.0 {
                let wet = 0.5 * self.ph_amount;
                a += (self.phaser[0].run(a, self.ph_feedback) - a) * wet;
                b += (self.phaser[1].run(b, self.ph_feedback) - b) * wet;
            }

            *l = a * self.level;
            *r = b * self.level;
        }
    }

    // The envelope, and the phases of the slow LFO of the ensemble and of the phaser.
    fn live(&self, out: &mut Report) {
        if let Some(k) = self.poly.latest() {
            out[0] = k.env.at(1.0);
        }
        if self.ens_mix > 0.0 {
            out[1] = self.slow;
        }
        if self.ph_amount > 0.0 {
            out[2] = self.phaser[0].turn;
        }
    }
}
