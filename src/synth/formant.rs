//! Formant Vocal Synth: sung vowels from a glottal-style source and a bank of formant filters.
//!
//! Each voice holds up to five singers. A singer is a band-limited sawtooth (polyBLEP) from
//! which a second, shifted sawtooth is subtracted by the **Open** amount: at 0 the source is a
//! plain sawtooth, at 1 a pulse train, which models the open phase of the glottis and puts
//! comb notches into the spectrum. The singers are detuned, drift independently and are panned
//! to the left and right channels. Because the formant filters are linear, the singers are
//! mixed first, so that one bank per channel is enough for the whole ensemble.
//!
//! The mix is lowpass filtered (**Tension** sets the corner, which gives the usual steeper-than-
//! sawtooth slope of a soft voice), breath noise is added, and the result is passed through five
//! parallel band-pass filters (zero-delay-feedback state-variable filters). The formants are
//! the published table of the Csound manual for five voice types and the vowels A E I O U
//! (frequency, level in dB and bandwidth). The **Vowel** parameter runs from 0 (A) to 4 (U) and
//! is interpolated between neighbours (frequencies on a logarithmic scale, levels in dB), an
//! envelope that decays from the note start and a low-frequency oscillator can be added to it.
//! Changes of the formants are slewed in about 10 ms, so that voice type, vowel and shift can be
//! changed during a note without clicks.
//!
//! Vibrato is a sine whose depth is raised after a delay. In **Mono** mode, every note
//! restarts the envelope; in **Legato** mode, an overlapping note only changes the pitch. Both
//! glide with the **Glide** time. In **Poly** mode, the glide is not used.

use super::{Info, Mode, Poly, Synth, Voice};
use crate::dsp::{Env, EnvRates, OnePole, Rng, blep, pitch_hz, sin1, wrap};
use crate::live::Report;
use crate::params::{Curve::*, Defs, Smooth, Unit, choice, p, pct, secs};
use std::f32::consts::PI;

const SINGERS: usize = 5;
const CTRL: usize = 16;
/// Width of the pulse in the glottal source, as a fraction of the period.
const OPEN_WIDTH: f32 = 0.37;
/// Output scale applied after the formant filters.
const OUT: f32 = 3.0;

const PARAMS: Defs = &[
    choice("Voice", "Type", &["Bass", "Tenor", "Counter", "Alto", "Soprano"], 3),
    p("Voice", "Shift", -12.0, 12.0, 0.0, Lin, Unit::Semi),
    choice("Voice", "Mode", &["Poly", "Mono", "Legato"], 0),
    secs("Voice", "Glide", 0.005, 2.0, 0.1),
    pct("Voice", "Level", 0.7),
    p("Vowel", "Vowel", 0.0, 4.0, 0.0, Lin, Unit::None),
    p("Vowel", "Env Amt", -4.0, 4.0, 0.0, Lin, Unit::None),
    secs("Vowel", "Env Time", 0.02, 4.0, 0.4),
    p("Vowel", "LFO Amt", 0.0, 2.0, 0.0, Lin, Unit::None),
    p("Vowel", "LFO Rate", 0.1, 12.0, 4.0, Exp, Unit::Hz),
    pct("Source", "Tension", 0.5),
    pct("Source", "Open", 0.3),
    pct("Source", "Breath", 0.06),
    pct("Source", "Velocity", 0.5),
    secs("Envelope", "Attack", 0.005, 2.0, 0.04),
    secs("Envelope", "Decay", 0.01, 2.0, 0.2),
    pct("Envelope", "Sustain", 0.85),
    secs("Envelope", "Release", 0.01, 3.0, 0.2),
    p("Vibrato", "Depth", 0.0, 100.0, 0.0, Lin, Unit::Cent),
    p("Vibrato", "Rate", 2.0, 9.0, 5.5, Lin, Unit::Hz),
    p("Vibrato", "Delay", 0.0, 2.0, 0.35, Cube, Unit::Sec),
    p("Ensemble", "Singers", 1.0, SINGERS as f32, 1.0, Int, Unit::None),
    p("Ensemble", "Detune", 0.0, 50.0, 0.0, Lin, Unit::Cent),
    pct("Ensemble", "Spread", 0.6),
    pct("Ensemble", "Drift", 0.0),
];

pub static INFO: Info = Info {
    name: "Formant Vocal Synth",
    params: PARAMS,
    presets: &[
        ("Alto Ah", &[]),
        ("Choir Ensemble", &[
            ("ensemble.singers", 5.0), ("ensemble.detune", 14.0), ("ensemble.spread", 0.9), ("ensemble.drift", 0.5),
            ("vibrato.depth", 18.0), ("vibrato.delay", 0.5), ("envelope.attack", 0.25), ("envelope.release", 0.5),
            ("vowel.lfo_amt", 0.25), ("vowel.lfo_rate", 0.3), ("source.breath", 0.1),
        ]),
        ("Bass Oh Solo", &[
            ("voice.type", 0.0), ("vowel.vowel", 3.0), ("source.tension", 0.65), ("vibrato.depth", 25.0),
            ("vibrato.delay", 0.4), ("envelope.attack", 0.08),
        ]),
        ("Soprano Aria", &[
            ("voice.type", 4.0), ("vowel.vowel", 0.0), ("vowel.env_amt", 0.5), ("vowel.env_time", 0.3),
            ("vibrato.depth", 40.0), ("vibrato.rate", 5.8), ("vibrato.delay", 0.3), ("source.open", 0.2),
            ("ensemble.singers", 2.0), ("ensemble.detune", 6.0), ("envelope.attack", 0.07), ("source.tension", 0.6),
        ]),
        ("Wah Talker", &[
            ("voice.mode", 1.0), ("voice.glide", 0.08), ("voice.type", 1.0), ("vowel.vowel", 2.0),
            ("vowel.lfo_amt", 1.8), ("vowel.lfo_rate", 2.5), ("source.tension", 0.8), ("source.open", 0.1),
            ("envelope.attack", 0.01), ("voice.level", 0.55),
        ]),
        ("Whisper Pad", &[
            ("source.breath", 0.8), ("source.tension", 0.2), ("source.open", 0.8), ("vowel.vowel", 3.0),
            ("vowel.lfo_amt", 0.6), ("vowel.lfo_rate", 0.2), ("envelope.attack", 0.5), ("envelope.release", 1.2),
            ("ensemble.singers", 3.0), ("ensemble.detune", 9.0), ("ensemble.drift", 0.6), ("voice.level", 0.5),
        ]),
        ("Legato Moan", &[
            ("voice.mode", 2.0), ("voice.glide", 0.18), ("voice.type", 2.0), ("vowel.vowel", 1.5),
            ("vowel.env_amt", -1.0), ("vowel.env_time", 0.6), ("vibrato.depth", 30.0), ("vibrato.delay", 0.2),
            ("source.tension", 0.55), ("envelope.attack", 0.1), ("voice.level", 0.55),
        ]),
    ],
    pads: &[],
    tabs: &[],
    mods: None,
    shapes: &[],
    home: 60,
    graphs: crate::graphs::formant::GRAPHS,
    make: |sr| Box::new(Formant::new(sr)),
};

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

/// Band-pass state-variable filter with unity gain at its centre.
#[derive(Clone, Copy, Default)]
struct Bp {
    a: f32,
    b: f32,
}

#[derive(Clone, Copy, Default)]
struct BpK {
    g: f32,
    k: f32,
    h: f32,
}

impl BpK {
    fn new(hz: f32, bw: f32, sr: f32) -> Self {
        let g = (PI * (hz / sr).clamp(1e-4, 0.45)).tan();
        let k = (bw / hz).clamp(0.02, 2.0);
        Self { g, k, h: 1.0 / (1.0 + g * (g + k)) }
    }
}

impl Bp {
    #[inline]
    fn run(&mut self, x: f32, c: &BpK) -> f32 {
        let v3 = x - self.b;
        let v1 = c.h * (self.a + c.g * v3);
        let v2 = self.b + c.g * v1;
        self.a = 2.0 * v1 - self.a;
        self.b = 2.0 * v2 - self.b;
        v1 * c.k
    }
}

struct V {
    pitch: f32,
    /// The pitch in semitones after glide.
    cur: f32,
    vel: f32,
    mono: bool,
    /// Set by a new note: the control values are computed at the next opportunity.
    dirty: bool,
    /// The formants are set to their targets instead of being slewed.
    jump: bool,
    env: Env,
    rng: Rng,
    age: f32,
    vib: f32,
    lfo: f32,
    morph: f32,
    phase: [f32; SINGERS],
    drift: [f32; SINGERS],
    drift_to: [f32; SINGERS],
    /// Phase increment, left and right gain of each singer.
    dt: [f32; SINGERS],
    gl: [f32; SINGERS],
    gr: [f32; SINGERS],
    /// Current formants: frequency, bandwidth, linear level.
    form: [(f32, f32, f32); 5],
    coef: [BpK; 5],
    lp: [OnePole; 2],
    lpk: f32,
    bank: [[Bp; 5]; 2],
}

impl Voice for V {
    fn start(&mut self, pitch: u8, vel: f32, legato: bool) {
        let idle = self.env.idle();
        self.pitch = pitch as f32;
        self.vel = vel;
        self.dirty = true;
        if idle || !self.mono {
            self.cur = self.pitch;
        }
        if idle {
            self.jump = true;
            for (i, ph) in self.phase.iter_mut().enumerate() {
                *ph = wrap(i as f32 * 0.37);
            }
        }
        if !legato || idle {
            self.env.trigger();
            self.age = 0.0;
            self.morph = 1.0;
        }
    }
    fn release(&mut self) {
        self.env.release();
    }
    fn idle(&self) -> bool {
        self.env.idle()
    }
}

struct Formant {
    sr: f32,
    par: Smooth,
    poly: Poly<V>,
    tick: usize,
}

impl Formant {
    fn new(sr: f32) -> Self {
        let voice = |i: usize| V {
            pitch: 60.0,
            cur: 60.0,
            vel: 0.0,
            mono: false,
            dirty: false,
            jump: true,
            env: Env::default(),
            rng: Rng::new(11 + i as u32),
            age: 0.0,
            vib: 0.0,
            lfo: 0.0,
            morph: 1.0,
            phase: [0.0; SINGERS],
            drift: [0.0; SINGERS],
            drift_to: [0.0; SINGERS],
            dt: [0.0; SINGERS],
            gl: [0.0; SINGERS],
            gr: [0.0; SINGERS],
            form: [(500.0, 100.0, 0.0); 5],
            coef: [BpK::default(); 5],
            lp: Default::default(),
            lpk: 0.1,
            bank: Default::default(),
        };
        Self { sr, par: Smooth::new(PARAMS), poly: Poly::new(8, voice), tick: 0 }
    }

    /// The control-rate update of one voice: pitch, vibrato, formants and singer gains.
    fn control(v: &[f32], sr: f32, vo: &mut V) {
        let dt = CTRL as f32 / sr;
        if vo.mono {
            vo.cur += (vo.pitch - vo.cur) * (1.0 - (-dt / v[3]).exp());
        } else {
            vo.cur = vo.pitch;
        }
        vo.age += dt;
        vo.vib = wrap(vo.vib + v[19] * dt);
        vo.lfo = wrap(vo.lfo + v[9] * dt);
        vo.morph *= (-dt / v[7]).exp();
        let ramp = ((vo.age - v[20]) / 0.4).clamp(0.0, 1.0);
        let vib = v[18] * sin1(vo.vib) * ramp;
        let hz = pitch_hz(vo.cur);

        let n = (v[21] as usize).clamp(1, SINGERS);
        let norm = 1.2 / (n as f32).sqrt();
        for i in 0..n {
            let pos = if n > 1 { (i as f32 / (n - 1) as f32 - 0.5) * 2.0 } else { 0.0 };
            if vo.rng.chance(0.002) {
                vo.drift_to[i] = vo.rng.bi();
            }
            vo.drift[i] += (vo.drift_to[i] - vo.drift[i]) * 0.004;
            let cents = pos * v[22] + vo.drift[i] * v[24] * 25.0 + vib;
            vo.dt[i] = (hz * (cents / 1200.0).exp2() / sr).min(0.45);
            let a = (pos * v[23] + 1.0) * PI * 0.25;
            vo.gl[i] = a.cos() * norm;
            vo.gr[i] = a.sin() * norm;
        }
        for i in n..SINGERS {
            vo.dt[i] = 0.0;
            vo.gl[i] = 0.0;
            vo.gr[i] = 0.0;
        }

        // Vowel position and its neighbours, then the formants for the voice type.
        let x = (v[5] + v[6] * vo.morph + v[8] * sin1(vo.lfo)).clamp(0.0, 4.0);
        let (i0, f) = ((x as usize).min(3), x - (x as usize).min(3) as f32);
        let kind = &TABLE[(v[0] as usize).min(4)];
        // At high pitches the first formant is raised above the fundamental, as sopranos do.
        let first = (kind[i0][0].0.ln() * (1.0 - f) + kind[i0 + 1][0].0.ln() * f).exp();
        let shift = (v[1] / 12.0).exp2() * (hz * 1.05 / (first * (v[1] / 12.0).exp2())).clamp(1.0, 2.5);
        let slew = if vo.jump { 1.0 } else { 1.0 - (-dt / 0.01).exp() };
        for j in 0..5 {
            let (a, b) = (kind[i0][j], kind[i0 + 1][j]);
            let freq = (a.0.ln() * (1.0 - f) + b.0.ln() * f).exp() * shift;
            let target = (freq.min(0.44 * sr), a.2 + (b.2 - a.2) * f, crate::dsp::db(a.1 + (b.1 - a.1) * f));
            let c = &mut vo.form[j];
            c.0 += (target.0 - c.0) * slew;
            c.1 += (target.1 - c.1) * slew;
            c.2 += (target.2 - c.2) * slew;
            vo.coef[j] = BpK::new(c.0, c.1, sr);
        }
        vo.jump = false;
        let fc = 500.0 * 14.0f32.powf(v[10]) * (1.0 - v[13] * (1.0 - vo.vel) * 0.6);
        vo.lpk = OnePole::coef(fc, sr);
    }

    fn voices(&mut self, l: &mut [f32], r: &mut [f32]) {
        let sr = self.sr;
        let v = &self.par.now;
        let ctrl = self.tick == 0;
        let rates = EnvRates::new(v[14], v[15], v[16], v[17], sr);
        let (open, breath, level) = (v[11], v[12] * 0.5, v[4] * v[4] * OUT);
        let velamp = |vel: f32| 0.2 + 0.8 * vel;
        for vo in &mut self.poly.voices {
            if vo.env.idle() {
                continue;
            }
            if ctrl || vo.dirty {
                Self::control(v, sr, vo);
                vo.dirty = false;
            }
            // Higher notes have fewer harmonics near a formant, which is compensated.
            let amp = velamp(vo.vel) * level * (261.0 / pitch_hz(vo.cur)).powf(0.4).clamp(0.4, 1.4);
            for (l, r) in l.iter_mut().zip(r.iter_mut()) {
                let (mut sl, mut sr_) = (0.0, 0.0);
                for i in 0..SINGERS {
                    let dt = vo.dt[i];
                    if dt == 0.0 {
                        continue;
                    }
                    let t = vo.phase[i];
                    let t2 = wrap(t + 1.0 - OPEN_WIDTH);
                    let a = 1.0 - 2.0 * t + blep(t, dt);
                    let b = 1.0 - 2.0 * t2 + blep(t2, dt);
                    let w = a - open * b;
                    vo.phase[i] = wrap(t + dt);
                    sl += w * vo.gl[i];
                    sr_ += w * vo.gr[i];
                }
                let xl = vo.lp[0].lp(sl, vo.lpk) + vo.rng.bi() * breath;
                let xr = vo.lp[1].lp(sr_, vo.lpk) + vo.rng.bi() * breath;
                let (mut yl, mut yr) = (0.0, 0.0);
                for j in 0..5 {
                    let gain = vo.form[j].2;
                    yl += vo.bank[0][j].run(xl, &vo.coef[j]) * gain;
                    yr += vo.bank[1][j].run(xr, &vo.coef[j]) * gain;
                }
                let e = vo.env.next(&rates) * amp;
                *l += yl * e;
                *r += yr * e;
            }
            if vo.env.idle() {
                vo.bank = Default::default();
                vo.lp = Default::default();
                vo.jump = true;
            }
        }
    }
}

impl Synth for Formant {
    fn set_params(&mut self, v: &[f32], jump: bool) {
        self.par.set(v, jump);
        let mode = [Mode::Poly, Mode::Mono, Mode::Legato][(v[2] as usize).min(2)];
        if mode != self.poly.mode {
            self.poly.release_all();
            self.poly.mode = mode;
        }
        let mono = self.poly.mode != Mode::Poly;
        self.poly.voices.iter_mut().for_each(|vo| vo.mono = mono);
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
            if self.tick == 0 {
                self.par.step();
            }
            let n = (CTRL - self.tick).min(l.len() - at);
            self.voices(&mut l[at..at + n], &mut r[at..at + n]);
            self.tick = (self.tick + n) % CTRL;
            at += n;
        }
    }

    // The envelope, the time since the start of the note in seconds, and the phase of the vibrato.
    fn live(&self, out: &mut Report) {
        if let Some(vo) = self.poly.latest() {
            (out[0], out[1], out[2]) = (vo.env.at(self.par.now[16]), vo.age, vo.vib);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::dsp::spectrum;
    use crate::synth::{Kind, Patch, render_note};

    /// Frequency of the strongest harmonic, and the ratio of the energy around 1800 to 2600 Hz
    /// to that between 500 and 1000 Hz, for a vowel and voice type at a low pitch.
    fn analyse(vowel: f32, kind: f32) -> (f32, f32) {
        let mut p = Patch::preset(Kind::Formant, 0).1;
        p.values[5] = vowel;
        p.values[0] = kind;
        p.values[12] = 0.0;
        let (l, _) = render_note(&p, 48000.0, 43, 1.0, 1.0);
        let s = spectrum(&l[8192..8192 + 16384]);
        let bin = |hz: f32| (hz * 16384.0 / 48000.0) as usize;
        let band = |lo: f32, hi: f32| s[bin(lo)..bin(hi)].iter().map(|x| x * x).sum::<f32>();
        let top = (bin(150.0)..bin(4000.0)).max_by(|a, b| s[*a].total_cmp(&s[*b])).unwrap();
        (top as f32 * 48000.0 / 16384.0, band(1800.0, 2600.0) / band(500.0, 1000.0))
    }

    #[test]
    fn vowels_place_energy_at_their_formants() {
        // Alto: the first formant of A is at 800 Hz and that of I at 350 Hz.
        let (a_top, a_ratio) = analyse(0.0, 3.0);
        let (i_top, i_ratio) = analyse(2.0, 3.0);
        assert!((700.0..900.0).contains(&a_top), "A peak at {a_top}");
        assert!((250.0..450.0).contains(&i_top), "I peak at {i_top}");
        assert!(i_ratio > 2.5 * a_ratio, "{a_ratio} {i_ratio}");
        // The bass has its first formant of A at 600 Hz, below that of the alto.
        let (b_top, _) = analyse(0.0, 0.0);
        assert!((500.0..700.0).contains(&b_top), "bass A peak at {b_top}");
    }

    #[test]
    fn the_ensemble_is_wider_than_a_single_singer() {
        let diff = |preset: usize| {
            let (l, r) = render_note(&Patch::preset(Kind::Formant, preset).1, 48000.0, 60, 0.5, 0.5);
            l.iter().zip(&r).map(|(a, b)| (a - b).abs()).sum::<f32>()
        };
        // Only the breath noise differs between the channels of a single singer.
        assert!(diff(1) > 5.0 * diff(0), "{} {}", diff(0), diff(1));
    }
}
