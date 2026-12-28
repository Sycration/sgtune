//! Phase Distortion Synth: a 1980s style phase distortion voice.
//!
//! Each of the two lines reads a cosine at a phase `psi` that is bent away from the straight
//! ramp of the oscillator phase `phi`. At distortion 0 the line is a pure cosine; raising the
//! distortion bends the phase and adds harmonics. The bends are:
//!
//! - **Saw**: the first part of the cycle is read fast and the rest slowly.
//! - **Pulse**: the phase is held at the cosine peaks and rushes between them.
//! - **Double Sine**: the first half of the cycle is read faster and the second half slower, up
//!   to a full cosine cycle in the first half and a hold in the second.
//! - **Reso Saw** and **Reso Soft**: a cosine of a higher frequency (the resonance) is read in
//!   every cycle and faded by a window, either falling or bell shaped. The distortion moves the
//!   resonance up like a filter sweep with the pitch kept.
//!
//! The distortion has its own envelope, scaled by the envelope depth, and is also moved by the
//! velocity and an LFO. The two lines are detunable and panned to both sides. The `Ring` knob
//! crossfades the sum of the lines into their product.
//!
//! The read position is flat at the cosine peaks where the bends begin and end, so the shapes have
//! no corners; the width of the fastest edge is kept at three samples or more, so that high notes
//! stay free of aliasing. Only the sawtooth window of the resonant wave has a step, which is
//! corrected with a polynomial band-limited step.

use super::{Info, Mode, Poly, Synth, Voice};
use crate::dsp::{Env, EnvRates, OnePole, blep, pitch_hz, sin1, wrap};
use crate::live::Report;
use crate::params::{Curve::*, Defs, Smooth, Unit, choice, p, pct, secs};

/// Frames between updates of modulation, envelope rates and smoothed parameters.
const CTRL: usize = 16;
const WAVES: &[&str] = &["Saw", "Pulse", "Double Sine", "Reso Saw", "Reso Soft"];

const PARAMS: Defs = &[
    choice("Line 1", "Wave", WAVES, 0),
    pct("Line 1", "Level", 0.8),
    p("Line 1", "Detune", -50.0, 50.0, -5.0, Lin, Unit::Cent),
    choice("Line 2", "Wave", WAVES, 1),
    pct("Line 2", "Level", 0.5),
    p("Line 2", "Semi", -24.0, 24.0, 0.0, Int, Unit::Semi),
    p("Line 2", "Detune", -50.0, 50.0, 5.0, Lin, Unit::Cent),
    pct("Mix", "Ring", 0.0),
    pct("Mix", "Spread", 0.4),
    pct("DCW", "Amount", 0.25),
    p("DCW", "Env", -1.0, 1.0, 0.5, Lin, Unit::Pct),
    pct("DCW", "Velocity", 0.2),
    secs("DCW env", "Attack", 0.001, 8.0, 0.002),
    secs("DCW env", "Decay", 0.005, 10.0, 0.5),
    pct("DCW env", "Sustain", 0.3),
    secs("DCW env", "Release", 0.005, 10.0, 0.2),
    secs("Amp env", "Attack", 0.001, 8.0, 0.003),
    secs("Amp env", "Decay", 0.005, 10.0, 0.5),
    pct("Amp env", "Sustain", 0.8),
    secs("Amp env", "Release", 0.005, 10.0, 0.15),
    p("LFO", "Rate", 0.05, 20.0, 5.0, Exp, Unit::Hz),
    p("LFO", "Pitch", 0.0, 2.0, 0.0, Cube, Unit::Semi),
    pct("LFO", "DCW", 0.0),
    choice("Voice", "Mode", &["Poly", "Mono", "Legato"], 0),
    p("Voice", "Glide", 0.0, 1.0, 0.0, Cube, Unit::Sec),
    pct("Voice", "Velocity", 0.5),
    pct("Voice", "Level", 0.7),
];

const W1: usize = 0;
const G1: usize = 1;
const DET1: usize = 2;
const W2: usize = 3;
const G2: usize = 4;
const SEMI2: usize = 5;
const DET2: usize = 6;
const RING: usize = 7;
const SPREAD: usize = 8;
const DCW: usize = 9;
const DCW_ENV: usize = 10;
const DCW_VEL: usize = 11;
const DENV: usize = 12;
const AENV: usize = 16;
const LFO_RATE: usize = 20;
const LFO_PITCH: usize = 21;
const LFO_DCW: usize = 22;
const MODE: usize = 23;
const GLIDE: usize = 24;
const VELOCITY: usize = 25;
const LEVEL: usize = 26;

pub static INFO: Info = Info {
    name: "Phase Distortion Synth",
    params: PARAMS,
    presets: &[
        ("Saw Brass", &[("dcw.amount", 0.2), ("dcw.env", 0.55), ("dcw_env.decay", 0.35), ("amp_env.attack", 0.02)]),
        ("Resonant Sweep", &[
            ("line_1.wave", 3.0), ("line_2.wave", 3.0), ("line_2.level", 0.4), ("dcw.amount", 0.1),
            ("dcw.env", 0.9), ("dcw_env.attack", 0.04), ("dcw_env.decay", 1.4), ("dcw_env.sustain", 0.2),
            ("amp_env.sustain", 0.9), ("lfo.dcw", 0.1),
        ]),
        ("Hollow Pulse", &[
            ("line_1.wave", 1.0), ("line_2.wave", 1.0), ("line_2.semi", 12.0), ("line_2.level", 0.3),
            ("dcw.amount", 0.55), ("dcw.env", 0.2), ("dcw.velocity", 0.3), ("lfo.pitch", 0.1),
            ("lfo.rate", 5.5),
        ]),
        ("Ring Bell", &[
            ("line_1.wave", 2.0), ("line_2.wave", 0.0), ("line_2.semi", 7.0), ("line_2.detune", 0.0),
            ("line_1.detune", 0.0), ("mix.ring", 0.6), ("dcw.amount", 0.1), ("dcw.env", 0.6),
            ("dcw_env.decay", 1.2), ("dcw_env.sustain", 0.0), ("amp_env.decay", 1.8),
            ("amp_env.sustain", 0.0), ("amp_env.release", 0.6), ("voice.level", 0.6),
        ]),
        ("Double Bass", &[
            ("line_1.wave", 2.0), ("line_2.wave", 2.0), ("line_2.semi", -12.0), ("line_2.level", 0.6),
            ("dcw.amount", 0.3), ("dcw.env", 0.5), ("dcw_env.decay", 0.25), ("dcw_env.sustain", 0.1),
            ("voice.mode", 2.0), ("voice.glide", 0.06), ("mix.spread", 0.1), ("amp_env.release", 0.1),
        ]),
        ("Slow Pad", &[
            ("line_2.wave", 4.0), ("line_2.level", 0.6), ("line_1.detune", -12.0), ("line_2.detune", 12.0),
            ("mix.spread", 1.0), ("dcw.amount", 0.15), ("dcw.env", 0.4), ("dcw_env.attack", 1.2),
            ("dcw_env.decay", 2.5), ("dcw_env.sustain", 0.6), ("dcw_env.release", 1.5), ("amp_env.attack", 0.7),
            ("amp_env.sustain", 0.9), ("amp_env.release", 1.6), ("lfo.rate", 0.3), ("lfo.dcw", 0.25),
            ("voice.level", 0.6),
        ]),
        ("Soft Pluck Keys", &[
            ("line_1.wave", 4.0), ("line_2.wave", 4.0), ("line_2.semi", 12.0), ("line_2.level", 0.25),
            ("dcw.amount", 0.1), ("dcw.env", 0.7), ("dcw_env.decay", 0.35), ("dcw_env.sustain", 0.0),
            ("amp_env.decay", 0.9), ("amp_env.sustain", 0.0), ("amp_env.release", 0.3), ("voice.velocity", 0.7),
        ]),
    ],
    pads: &[],
    tabs: &[],
    mods: None,
    shapes: &[],
    home: 60,
    graphs: crate::graphs::phase_distortion::GRAPHS,
    make: |sr| Box::new(PhaseDistortion::new(sr)),
};

/// Cosine of the phase `psi` in cycles.
#[inline]
fn cos1(psi: f32) -> f32 {
    sin1(psi + 0.25)
}

/// One line: the cosine of the bent phase for the position `ph`, increment `dt` and distortion `d`.
#[inline]
fn line(wave: usize, ph: f32, dt: f32, d: f32) -> f32 {
    // The edge of the bend is never faster than three samples.
    let edge = (0.5 * (1.0 - d)).max(3.0 * dt).min(0.5);
    match wave {
        0 => {
            let psi = if ph < edge { ph * 0.5 / edge } else { 0.5 + (ph - edge) * 0.5 / (1.0 - edge) };
            cos1(psi)
        }
        1 => {
            let psi = if ph < 0.5 { (ph / edge).min(0.5) } else { 0.5 + ((ph - 0.5) / edge).min(0.5) };
            cos1(psi)
        }
        2 => {
            let psi = if ph < 0.5 { ph * (1.0 + d) } else { 0.5 * (1.0 + d) + (ph - 0.5) * (1.0 - d) };
            cos1(psi)
        }
        _ => {
            // The resonance is kept below the Nyquist frequency.
            let res = (1.0 + d * 11.0).min(0.4 / dt).max(1.0);
            let c = cos1(res * ph);
            if wave == 3 {
                c * (1.0 - ph) + 0.5 * blep(ph, dt)
            } else {
                c * (0.5 - 0.5 * cos1(ph))
            }
        }
    }
}

struct V {
    pitch: f32,
    target: f32,
    vel: f32,
    amp: Env,
    dcw: Env,
    ph1: f32,
    ph2: f32,
    dt1: f32,
    dt2: f32,
    /// The distortion, its step per frame towards the value of the next control update.
    d: f32,
    dd: f32,
    /// DC blockers for the two channels.
    hp: [OnePole; 2],
    fresh: bool,
}

impl Voice for V {
    fn start(&mut self, pitch: u8, vel: f32, legato: bool) {
        self.target = pitch as f32;
        self.vel = vel;
        if self.amp.idle() {
            self.fresh = true;
            self.pitch = self.target;
            self.hp = Default::default();
        }
        if !legato {
            self.amp.trigger();
            self.dcw.trigger();
        }
    }
    fn release(&mut self) {
        self.amp.release();
        self.dcw.release();
    }
    fn idle(&self) -> bool {
        self.amp.idle()
    }
}

struct PhaseDistortion {
    sr: f32,
    par: Smooth,
    poly: Poly<V>,
    lfo: f32,
    /// Frames since the last control update; kept across `render` calls.
    tick: usize,
    env_a: EnvRates,
    env_d: EnvRates,
    /// Pitch offset in semitones and distortion offset from the LFO.
    vib: f32,
    lfo_d: f32,
    dc_k: f32,
}

impl PhaseDistortion {
    fn new(sr: f32) -> Self {
        let e = EnvRates::new(0.01, 0.1, 1.0, 0.1, sr);
        Self {
            sr,
            par: Smooth::new(PARAMS),
            poly: Poly::new(8, |i| V {
                pitch: 60.0,
                target: 60.0,
                vel: 0.0,
                amp: Env::default(),
                dcw: Env::default(),
                ph1: i as f32 * 0.37,
                ph2: i as f32 * 0.61,
                dt1: 0.0,
                dt2: 0.0,
                d: 0.0,
                dd: 0.0,
                hp: Default::default(),
                fresh: true,
            }),
            lfo: 0.0,
            tick: 0,
            env_a: e,
            env_d: e,
            vib: 0.0,
            lfo_d: 0.0,
            dc_k: OnePole::coef(12.0, sr),
        }
    }

    fn control(&mut self) {
        self.par.step();
        let v = &self.par.now;
        self.env_d = EnvRates::new(v[DENV], v[DENV + 1], v[DENV + 2], v[DENV + 3], self.sr);
        self.env_a = EnvRates::new(v[AENV], v[AENV + 1], v[AENV + 2], v[AENV + 3], self.sr);
        self.lfo = wrap(self.lfo + v[LFO_RATE] * CTRL as f32 / self.sr);
        let lfo = sin1(self.lfo);
        self.vib = lfo * v[LFO_PITCH];
        self.lfo_d = lfo * v[LFO_DCW] * 0.5;
    }
}

impl Synth for PhaseDistortion {
    fn set_params(&mut self, v: &[f32], jump: bool) {
        self.par.set(v, jump);
        let mode = [Mode::Poly, Mode::Mono, Mode::Legato][(v[MODE] as usize).min(2)];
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

    // The amplitude envelope, that of the distortion, and the phase of the LFO.
    fn live(&self, out: &mut Report) {
        out[2] = self.lfo;
        if let Some(vo) = self.poly.latest() {
            let v = &self.par.now;
            (out[0], out[1]) = (vo.amp.at(v[AENV + 2]), vo.dcw.at(v[DENV + 2]));
        }
    }
}

impl PhaseDistortion {
    fn voices(&mut self, l: &mut [f32], r: &mut [f32], ctl: bool) {
        let v = &self.par.now;
        let sr = self.sr;
        let (w1, w2) = (v[W1] as usize, v[W2] as usize);
        let (g1, g2) = (v[G1], v[G2]);
        let ring = v[RING];
        let level = v[LEVEL] * v[LEVEL] * 0.9;
        let vamt = v[VELOCITY];
        let glide = if v[GLIDE] < 0.001 { 1.0 } else { 1.0 - (-3.0 * CTRL as f32 / (v[GLIDE] * sr)).exp() };
        let r1 = (v[DET1] / 1200.0).exp2();
        let r2 = ((v[SEMI2] + v[DET2] / 100.0) / 12.0).exp2();
        // Equal-power panning of the two lines.
        let a1 = (0.5 - 0.5 * v[SPREAD]) * std::f32::consts::FRAC_PI_2;
        let a2 = (0.5 + 0.5 * v[SPREAD]) * std::f32::consts::FRAC_PI_2;
        let (p1l, p1r, p2l, p2r) = (a1.cos(), a1.sin(), a2.cos(), a2.sin());
        for vo in &mut self.poly.voices {
            if vo.amp.idle() {
                continue;
            }
            if ctl || vo.fresh {
                vo.pitch += (vo.target - vo.pitch) * glide;
                let hz = pitch_hz(vo.pitch + self.vib) / sr;
                (vo.dt1, vo.dt2) = ((hz * r1).min(0.45), (hz * r2).min(0.45));
                let want = (v[DCW] + v[DCW_ENV] * vo.dcw.level + v[DCW_VEL] * vo.vel + self.lfo_d).clamp(0.0, 1.0);
                if vo.fresh {
                    vo.d = want;
                    vo.dd = 0.0;
                } else {
                    vo.dd = (want - vo.d) / CTRL as f32;
                }
                vo.fresh = false;
            }
            let gain = level * (1.0 - vamt + vamt * vo.vel);
            for (l, r) in l.iter_mut().zip(r.iter_mut()) {
                vo.ph1 = wrap(vo.ph1 + vo.dt1);
                vo.ph2 = wrap(vo.ph2 + vo.dt2);
                vo.d = (vo.d + vo.dd).clamp(0.0, 1.0);
                let x1 = line(w1, vo.ph1, vo.dt1, vo.d) * g1;
                let x2 = line(w2, vo.ph2, vo.dt2, vo.d) * g2;
                let prod = x1 * x2 * 1.4;
                let (x, y) = (
                    (1.0 - ring) * (x1 * p1l + x2 * p2l) + ring * prod * std::f32::consts::FRAC_1_SQRT_2,
                    (1.0 - ring) * (x1 * p1r + x2 * p2r) + ring * prod * std::f32::consts::FRAC_1_SQRT_2,
                );
                vo.dcw.next(&self.env_d);
                let a = vo.amp.next(&self.env_a) * gain;
                *l += vo.hp[0].hp(x, self.dc_k) * a;
                *r += vo.hp[1].hp(y, self.dc_k) * a;
            }
        }
    }
}
