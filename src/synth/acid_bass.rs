//! Acid Bass Line: a monophonic bass line synth.
//!
//! One oscillator (saw or square) with an optional sub, into a nonlinear four-pole resonant
//! low-pass filter. The filter is four zero-delay one-pole stages in a feedback loop; the loop is
//! solved without a delay, and a saturator sits at the input of the first stage. The resonance
//! reaches the point of self-oscillation at its maximum. A short exponential envelope moves the
//! cutoff.
//!
//! The instrument is always in legato mode: a note that starts while another is held slides to the
//! new pitch in a fixed 60 ms without restarting the envelopes. Separate notes restart them.
//!
//! A note with a velocity above the accent threshold is accented: the filter envelope is deeper
//! and shorter, the resonance and the level are higher and the amplitude decay is shorter. The
//! amount is set by `Accent`. Velocities below the threshold only change the level slightly.

use super::{Info, Mode, Poly, Synth, Voice};
use crate::dsp::{Env, EnvRates, osc, pitch_hz, sin1, tanh, wrap};
use crate::live::Report;
use crate::params::{Curve::*, Defs, Smooth, Unit, choice, p, pct, secs};

/// Frames between updates of the filter, the envelopes and the smoothed parameters.
const CTRL: usize = 16;
/// Time constant of the slide in seconds: about 60 ms for the pitch to arrive.
const SLIDE: f32 = 0.02;

const WAVE: usize = 0;
const WIDTH: usize = 1;
const SUB: usize = 2;
const OCTAVE: usize = 3;
const FINE: usize = 4;
const CUTOFF: usize = 5;
const RESO: usize = 6;
const ENV: usize = 7;
const DECAY: usize = 8;
const TRACK: usize = 9;
const DRIVE: usize = 10;
const A_DECAY: usize = 11;
const A_SUSTAIN: usize = 12;
const A_RELEASE: usize = 13;
const ACCENT: usize = 14;
const THRESH: usize = 15;
const LEVEL: usize = 16;

const PARAMS: Defs = &[
    choice("Osc", "Wave", &["Saw", "Square"], 0),
    p("Osc", "Width", 0.1, 0.9, 0.5, Lin, Unit::Pct),
    pct("Osc", "Sub", 0.0),
    p("Osc", "Octave", -2.0, 2.0, 0.0, Int, Unit::None),
    p("Osc", "Fine", -50.0, 50.0, 0.0, Lin, Unit::Cent),
    p("Filter", "Cutoff", 40.0, 8000.0, 500.0, Exp, Unit::Hz),
    pct("Filter", "Reso", 0.5),
    pct("Filter", "Env", 0.6),
    secs("Filter", "Decay", 0.03, 2.5, 0.3),
    pct("Filter", "Track", 0.4),
    pct("Filter", "Drive", 0.3),
    secs("Amp", "Decay", 0.1, 4.0, 1.5),
    pct("Amp", "Sustain", 0.7),
    secs("Amp", "Release", 0.005, 1.0, 0.06),
    pct("Accent", "Amount", 0.7),
    p("Accent", "Thresh", 0.5, 1.0, 0.9, Lin, Unit::Pct),
    pct("Voice", "Level", 0.7),
];

pub static INFO: Info = Info {
    name: "Acid Bass Line",
    params: PARAMS,
    presets: &[
        ("Squelch", &[]),
        ("Round Sub", &[
            ("osc.wave", 1.0), ("osc.sub", 0.4), ("filter.cutoff", 220.0), ("filter.reso", 0.3),
            ("filter.env", 0.35), ("filter.decay", 0.2), ("filter.drive", 0.2), ("amp.sustain", 0.85),
        ]),
        ("Screamer", &[
            ("filter.cutoff", 350.0), ("filter.reso", 0.88), ("filter.env", 0.8), ("filter.decay", 0.22),
            ("filter.drive", 0.6), ("accent.amount", 1.0), ("voice.level", 0.6),
        ]),
        ("Rubber Pluck", &[
            ("osc.wave", 1.0), ("osc.width", 0.35), ("filter.cutoff", 300.0), ("filter.reso", 0.65),
            ("filter.env", 0.7), ("filter.decay", 0.12), ("amp.decay", 0.25), ("amp.sustain", 0.0),
            ("amp.release", 0.03),
        ]),
        ("Dub Drone", &[
            ("osc.octave", -1.0), ("osc.sub", 0.3), ("filter.cutoff", 130.0), ("filter.reso", 0.2),
            ("filter.env", 0.2), ("filter.decay", 0.9), ("filter.track", 0.7), ("filter.drive", 0.45),
            ("amp.sustain", 1.0), ("amp.release", 0.2),
        ]),
        ("Open Gate", &[
            ("filter.cutoff", 900.0), ("filter.reso", 0.35), ("filter.env", 0.4), ("filter.decay", 0.5),
            ("filter.track", 0.6), ("accent.thresh", 0.75),
        ]),
    ],
    pads: &[],
    tabs: &[],
    mods: None,
    shapes: &[],
    home: 36,
    graphs: crate::graphs::acid_bass::GRAPHS,
    make: |sr| Box::new(Acid::new(sr)),
};

/// Filter stage states of the four-pole ladder.
#[derive(Default, Clone)]
struct Ladder {
    s: [f32; 4],
}

/// Coefficients of the ladder for one control block.
#[derive(Clone, Copy)]
struct LadderK {
    /// Pole gain `g / (1 + g)` of the one-pole stages.
    gg: f32,
    /// Feedback gain; 4 is the point of self-oscillation.
    k: f32,
    /// Input gain from the drive.
    drive: f32,
}

impl LadderK {
    fn new(hz: f32, k: f32, drive: f32, sr: f32) -> Self {
        let g = (std::f32::consts::PI * (hz / sr).clamp(0.0001, 0.45)).tan();
        Self { gg: g / (1.0 + g), k, drive }
    }
}

impl Ladder {
    /// One sample. The feedback from the fourth stage is solved with the stage gains, so there
    /// is no unit delay in the loop, and only the input of the loop is saturated.
    #[inline]
    fn run(&mut self, x: f32, c: &LadderK) -> f32 {
        let g = c.gg;
        let g2 = g * g;
        let b = 1.0 - g;
        let [s1, s2, s3, s4] = self.s;
        // The part of the fourth output that comes from the states: each state is scaled by 1 / (1 + g) = 1 - gg.
        let hist = (g2 * g * s1 + g2 * s2 + g * s3 + s4) * b;
        let u = (x * c.drive - c.k * hist) / (1.0 + c.k * g2 * g2);
        let mut v = tanh(u);
        for s in &mut self.s {
            let t = (v - *s) * g;
            v = t + *s;
            *s = v + t;
        }
        v
    }
}

struct V {
    pitch: f32,
    target: f32,
    vel: f32,
    /// The accent of the current note, 0 to 1, and its smoothed value.
    acc_target: f32,
    acc: f32,
    amp: Env,
    filt: Env,
    ph: f32,
    sub: f32,
    fl: Ladder,
    k: LadderK,
    /// The present cutoff.
    hz: f32,
    dt: f32,
    fresh: bool,
}

impl Voice for V {
    fn start(&mut self, pitch: u8, vel: f32, legato: bool) {
        self.target = pitch as f32;
        self.vel = vel;
        if self.amp.idle() {
            self.fresh = true;
            self.pitch = self.target;
            self.fl = Ladder::default();
        } else if !legato {
            self.pitch = self.target;
        }
        if !legato {
            self.amp.trigger();
            self.filt.trigger();
        }
    }
    fn release(&mut self) {
        self.amp.release();
        self.filt.release();
    }
    fn idle(&self) -> bool {
        self.amp.idle()
    }
}

struct Acid {
    sr: f32,
    par: Smooth,
    poly: Poly<V>,
    /// Frames since the last control update; kept across `render` calls.
    tick: usize,
    env_a: EnvRates,
    env_f: EnvRates,
    slide: f32,
}

impl Acid {
    fn new(sr: f32) -> Self {
        let mut poly = Poly::new(1, |_| V {
            pitch: 36.0,
            target: 36.0,
            vel: 0.0,
            acc_target: 0.0,
            acc: 0.0,
            amp: Env::default(),
            filt: Env::default(),
            ph: 0.0,
            sub: 0.0,
            fl: Ladder::default(),
            k: LadderK::new(500.0, 0.0, 1.0, sr),
            hz: 0.0,
            dt: 0.0,
            fresh: true,
        });
        poly.mode = Mode::Legato;
        let e = EnvRates::new(0.01, 0.1, 1.0, 0.1, sr);
        Self {
            sr,
            par: Smooth::new(PARAMS),
            poly,
            tick: 0,
            env_a: e,
            env_f: e,
            slide: 1.0 - (-(CTRL as f32) / (SLIDE * sr)).exp(),
        }
    }
}

impl Synth for Acid {
    fn set_params(&mut self, v: &[f32], jump: bool) {
        self.par.set(v, jump);
    }
    fn note_on(&mut self, pitch: u8, vel: f32) {
        self.poly.note_on(pitch, vel);
        let (thr, amount) = (self.par.now[THRESH], self.par.now[ACCENT]);
        for v in &mut self.poly.voices {
            v.acc_target = ((vel - thr) / 0.08 + 0.5).clamp(0.0, 1.0) * amount;
            if v.fresh {
                v.acc = v.acc_target;
            }
        }
    }
    fn note_off(&mut self, pitch: u8) {
        self.poly.note_off(pitch);
    }

    fn render(&mut self, l: &mut [f32], r: &mut [f32]) {
        let mut at = 0;
        while at < l.len() {
            let ctl = self.tick == 0;
            if ctl {
                self.par.step();
            }
            let n = (CTRL - self.tick).min(l.len() - at);
            self.tick = (self.tick + n) % CTRL;
            self.voice(&mut l[at..at + n], ctl);
            at += n;
        }
        r.copy_from_slice(l);
    }

    // The amplitude envelope, the level of the filter envelope after its attack, and the cutoff in Hz.
    fn live(&self, out: &mut Report) {
        if let Some(vo) = self.poly.latest() {
            (out[0], out[2]) = (vo.amp.at(self.par.now[A_SUSTAIN]), vo.hz);
            if vo.filt.at(0.0) >= 1.0 {
                out[1] = vo.filt.level;
            }
        }
    }
}

impl Acid {
    fn voice(&mut self, out: &mut [f32], ctl: bool) {
        out.fill(0.0);
        let v = &self.par.now;
        let sr = self.sr;
        let vo = &mut self.poly.voices[0];
        if vo.amp.idle() {
            return;
        }
        if ctl || vo.fresh {
            vo.pitch += (vo.target - vo.pitch) * self.slide;
            vo.acc += (vo.acc_target - vo.acc) * 0.25;
            let a = vo.acc;
            // Accent shortens the decays and deepens the filter sweep.
            self.env_f = EnvRates::new(0.001, v[DECAY] * (1.0 - 0.5 * a), 0.0, v[A_RELEASE], sr);
            self.env_a = EnvRates::new(0.002, v[A_DECAY] * (1.0 - 0.4 * a), v[A_SUSTAIN], v[A_RELEASE], sr);
            let octs = vo.filt.level * v[ENV] * (5.0 + 2.0 * a) + v[TRACK] * (vo.pitch - 36.0) / 12.0 + 0.5 * a;
            let hz = (v[CUTOFF] * octs.exp2()).clamp(20.0, 16000.0);
            vo.hz = hz;
            vo.k = LadderK::new(hz, (v[RESO] + 0.12 * a).min(1.0) * 4.0, 1.0 + v[DRIVE] * 5.0, sr);
            let semis = vo.pitch + v[OCTAVE] * 12.0 + v[FINE] * 0.01;
            vo.dt = (pitch_hz(semis) / sr).min(0.45);
            vo.fresh = false;
        }
        let a = vo.acc;
        let wave = v[WAVE] as usize;
        let pw = v[WIDTH];
        let sub = v[SUB];
        // Higher resonance removes the bass from the passband; this is compensated in part.
        let comp = 1.0 + 0.35 * vo.k.k;
        let gain = v[LEVEL] * 0.45 * comp.sqrt() * (0.6 + 0.4 * vo.vel) * (1.0 + 0.5 * a);
        for o in out.iter_mut() {
            vo.ph = wrap(vo.ph + vo.dt);
            vo.sub = wrap(vo.sub + vo.dt * 0.5);
            let x = osc(wave, vo.ph, vo.dt, pw) + sin1(vo.sub) * sub;
            let y = vo.fl.run(x * 0.5, &vo.k);
            vo.filt.next(&self.env_f);
            *o = y * vo.amp.next(&self.env_a) * gain;
        }
    }
}
