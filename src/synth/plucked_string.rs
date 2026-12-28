//! KS Plucked String: plucked strings by the extended Karplus-Strong method, two strings per voice.

use super::{Info, Poly, Synth, Voice};
use crate::dsp::{OnePole, Ring, Rng, Svf, SvfK, pitch_hz};
use crate::params::{Curve::*, Defs, Smooth, Unit, p, pct, secs};
use std::f32::consts::TAU;

const PARAMS: Defs = &[
    pct("Pluck", "Position", 0.22),
    pct("Pluck", "Hardness", 0.55),
    pct("Pluck", "Scrape", 0.1),
    pct("Pluck", "Velocity", 0.6),
    secs("String", "Decay", 0.1, 20.0, 3.5),
    pct("String", "Damping", 0.35),
    pct("String", "Stiffness", 0.0),
    p("String", "Detune", 0.0, 40.0, 5.0, Lin, Unit::Cent),
    secs("String", "Release", 0.02, 6.0, 0.25),
    pct("Body", "Amount", 0.35),
    p("Body", "Size", 0.5, 2.0, 1.0, Exp, Unit::None),
    pct("Body", "Width", 0.6),
    pct("Body", "Level", 0.7),
];

pub static INFO: Info = Info {
    name: "KS Plucked String",
    params: PARAMS,
    presets: &[
        ("Nylon", &[]),
        ("Steel Twelve", &[
            ("pluck.position", 0.1), ("pluck.hardness", 0.85), ("string.damping", 0.12),
            ("string.decay", 7.0), ("string.detune", 11.0), ("body.width", 0.9),
        ]),
        ("Muted Pick", &[
            ("string.decay", 0.35), ("string.damping", 0.6), ("pluck.hardness", 0.7),
            ("string.release", 0.05), ("body.amount", 0.5), ("body.level", 0.95),
        ]),
        ("Koto Moon", &[
            ("pluck.position", 0.06), ("pluck.hardness", 0.95), ("string.decay", 2.6),
            ("string.stiffness", 0.25), ("string.damping", 0.2), ("body.size", 1.5), ("string.detune", 3.0),
        ]),
        ("Rubber Bass", &[
            ("pluck.position", 0.35), ("pluck.hardness", 0.25), ("string.decay", 4.0),
            ("string.damping", 0.55), ("string.detune", 0.0), ("body.size", 0.6), ("body.level", 0.95),
            ("string.release", 0.1),
        ]),
        ("Harp Air", &[
            ("pluck.position", 0.5), ("pluck.hardness", 0.45), ("string.decay", 8.0),
            ("string.damping", 0.22), ("string.release", 3.0), ("body.width", 1.0), ("body.amount", 0.15),
        ]),
        ("Rust Wire", &[
            ("string.stiffness", 0.8), ("pluck.scrape", 0.6), ("pluck.hardness", 1.0),
            ("string.decay", 5.0), ("string.damping", 0.15), ("string.detune", 22.0),
        ]),
    ],
    pads: &[],
    tabs: &[],
    mods: None,
    shapes: &[],
    home: 60,
    graphs: crate::graphs::plucked_string::GRAPHS,
    make: |sr| Box::new(PluckedString::new(sr)),
};

struct Str {
    line: Ring,
    damp: OnePole,
    ap: [f32; 2],
}

struct V {
    pitch: f32,
    vel: f32,
    held: bool,
    begin: bool,
    s: [Str; 2],
    /// Frames of excitation left, its total length, and the comb line for the pluck position.
    exc: usize,
    exc_len: usize,
    comb: Ring,
    tone: [OnePole; 2],
    level: f32,
}

impl Voice for V {
    fn start(&mut self, pitch: u8, vel: f32, _: bool) {
        self.pitch = pitch as f32;
        self.vel = vel;
        self.held = true;
        self.begin = true;
        self.level = 1.0;
    }
    fn release(&mut self) {
        self.held = false;
    }
    fn idle(&self) -> bool {
        self.level < 1e-4
    }
}

struct PluckedString {
    sr: f32,
    par: Smooth,
    poly: Poly<V>,
    rng: Rng,
    body: [[Svf; 3]; 2],
    tick: usize,
}

const CTRL: usize = 16;

impl PluckedString {
    fn new(sr: f32) -> Self {
        // The longest line is for the lowest MIDI pitch, 8.18 Hz.
        let n = (sr / 7.5) as usize;
        let string = |_| Str { line: Ring::new(n), damp: OnePole::default(), ap: [0.0; 2] };
        let voice = |_| V {
            pitch: 60.0,
            vel: 0.0,
            held: false,
            begin: false,
            s: std::array::from_fn(string),
            exc: 0,
            exc_len: 1,
            comb: Ring::new(n),
            tone: Default::default(),
            level: 0.0,
        };
        Self {
            sr,
            par: Smooth::new(PARAMS),
            poly: Poly::new(12, voice),
            rng: Rng::new(5),
            body: Default::default(),
            tick: 0,
        }
    }

    fn voices(&mut self, l: &mut [f32], r: &mut [f32]) {
        let v = &self.par.now;
        let sr = self.sr;
        let wide = v[11] * 0.5;
        for vo in &mut self.poly.voices {
            if vo.idle() {
                continue;
            }
            let hz = pitch_hz(vo.pitch);
            let period = sr / hz;
            if vo.begin {
                vo.begin = false;
                vo.exc_len = (period as usize).max(8);
                vo.exc = vo.exc_len;
                vo.comb.clear();
                vo.tone = Default::default();
            }
            let hard = v[1] * (1.0 - v[3] * 0.6 * (1.0 - vo.vel));
            let tone = OnePole::coef((hz * 2.0 + 200.0 * (80.0f32).powf(hard)).min(18000.0), sr);
            let comb = ((period * (0.02 + v[0] * 0.48)) as usize).max(1);
            let amp = (1.0 - v[3] * (1.0 - vo.vel * vo.vel)) * (hz / 260.0).powf(0.3).clamp(0.4, 1.0) * 0.75;
            let t60 = if vo.held { v[4] } else { v[4].min(v[8]) };
            // Damping is a one-pole lowpass inside the loop. Its strength follows the pitch, so
            // that the sound stays balanced over the keyboard.
            let b = (v[5] * v[5] * 0.75 * (hz / 220.0).powf(-0.25)).clamp(0.0, 0.85);
            let ap = -v[6] * 0.75;
            let mut set = [(0.0, 0.0); 2];
            for (i, s) in set.iter_mut().enumerate() {
                let f = hz * ((i as f32 - 0.5) * v[7] / 1200.0).exp2();
                let w = TAU * f / sr;
                // The phase delays of both filters are subtracted from the line length.
                let lp = (b * w.sin()).atan2(1.0 - b * w.cos()) / w;
                let apd = 2.0 * (1.0 - 2.0 * (ap * w.sin()).atan2(1.0 + ap * w.cos()) / w);
                let lp_gain = (1.0 - b) / (1.0 - 2.0 * b * w.cos() + b * b).sqrt();
                let loop_gain = 10f32.powf(-3.0 / (f * t60)) / lp_gain;
                // One more frame is spent in the line itself, which is read before it is written.
                *s = ((sr / f - lp - apd - 1.0).max(1.0), loop_gain.min(0.99995 / lp_gain).min(1.0));
            }
            let mut peak = 0.0f32;
            for (l, r) in l.iter_mut().zip(r.iter_mut()) {
                let mut x = 0.0;
                if vo.exc > 0 {
                    let t = 1.0 - vo.exc as f32 / vo.exc_len as f32;
                    let saw = 1.0 - 2.0 * t;
                    x = (saw * (1.0 - v[2]) + self.rng.bi() * (0.25 + v[2])) * amp;
                    vo.exc -= 1;
                }
                x = vo.tone[0].lp(x, tone);
                x = vo.tone[1].lp(x, tone);
                vo.comb.push(x);
                let x = x - vo.comb.tap(comb);
                let mut o = [0.0; 2];
                for (i, s) in vo.s.iter_mut().enumerate() {
                    let y = s.line.read(set[i].0);
                    let mut y = s.damp.lp(y, 1.0 - b) * set[i].1;
                    for z in &mut s.ap {
                        // First-order allpass, transposed direct form.
                        let out = ap * y + *z;
                        *z = y - ap * out;
                        y = out;
                    }
                    s.line.push(y + x + 1e-18);
                    o[i] = y;
                }
                *l += o[0] * (0.5 + wide) + o[1] * (0.5 - wide);
                *r += o[1] * (0.5 + wide) + o[0] * (0.5 - wide);
                peak = peak.max(o[0].abs()).max(o[1].abs());
            }
            // The level decays only when the string is quiet, at a rate set by the period.
            if vo.exc == 0 {
                let slow = 1.0 - l.len() as f32 / (period * 1.5 + 64.0);
                vo.level = peak.max(vo.level * slow.max(0.0));
            }
            if vo.idle() {
                for s in &mut vo.s {
                    s.line.clear();
                    s.damp.0 = 0.0;
                    s.ap = [0.0; 2];
                }
            }
        }
        let size = v[10];
        let k = [(105.0, 0.75), (215.0, 0.8), (430.0, 0.7)].map(|(f, q)| SvfK::new(f * size, q, sr));
        let amount = v[9] * 0.55;
        let level = v[12] * v[12] * 0.9;
        for (out, body) in [l, r].into_iter().zip(&mut self.body) {
            for x in out {
                let ring: f32 = body.iter_mut().zip(&k).map(|(b, k)| b.run(*x, k).1).sum();
                *x = (*x * (1.0 - amount * 0.5) + ring * amount * 0.6) * level;
            }
        }
    }
}

impl Synth for PluckedString {
    fn set_params(&mut self, v: &[f32], jump: bool) {
        self.par.set(v, jump);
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
            self.tick = (self.tick + n) % CTRL;
            self.voices(&mut l[at..at + n], &mut r[at..at + n]);
            at += n;
        }
    }
}
