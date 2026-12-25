//! Analog Drum Kit: a synthesized drum machine with twelve pads. Every pad is one monophonic voice.

use std::collections::BTreeMap;

use super::{Info, Pad, Synth};
use crate::dsp::{OnePole, Rng, Svf, SvfK, blep, sin1, tanh, wrap};
use crate::params::{Curve::*, Defs, Smooth, Unit, p, pct, secs};

const PARAMS: Defs = &[
    p("Kick", "Tune", 30.0, 90.0, 47.0, Exp, Unit::Hz),
    pct("Kick", "Punch", 0.5),
    secs("Kick", "Decay", 0.08, 2.0, 0.42),
    pct("Kick", "Click", 0.35),
    pct("Kick", "Level", 0.85),
    p("Snare", "Tune", 110.0, 330.0, 185.0, Exp, Unit::Hz),
    pct("Snare", "Snap", 0.6),
    secs("Snare", "Decay", 0.05, 0.8, 0.2),
    pct("Snare", "Level", 0.7),
    pct("Clap", "Tone", 0.45),
    secs("Clap", "Decay", 0.05, 1.0, 0.22),
    pct("Clap", "Level", 0.65),
    pct("Hats", "Tone", 0.5),
    secs("Hats", "Closed", 0.015, 0.3, 0.05),
    secs("Hats", "Open", 0.08, 1.5, 0.35),
    pct("Hats", "Level", 0.55),
    p("Toms", "Tune", 0.5, 2.0, 1.0, Exp, Unit::None),
    secs("Toms", "Decay", 0.08, 1.2, 0.32),
    pct("Toms", "Level", 0.7),
    p("Rim", "Tune", 400.0, 1600.0, 820.0, Exp, Unit::Hz),
    secs("Rim", "Decay", 0.008, 0.4, 0.14 * 0.35),
    pct("Rim", "Level", 0.55),
    p("Shaker", "Tone", 2500.0, 12000.0, 6500.0, Exp, Unit::Hz),
    secs("Shaker", "Decay", 0.015, 0.8, 0.14 * 0.8),
    pct("Shaker", "Level", 0.55),
    p("Bell", "Tune", 250.0, 1250.0, 562.0, Exp, Unit::Hz),
    secs("Bell", "Decay", 0.04, 2.0, 0.14 * 2.2),
    pct("Bell", "Level", 0.55),
    p("Crash", "Tone", 1500.0, 9000.0, 3800.0, Exp, Unit::Hz),
    secs("Crash", "Decay", 0.3, 5.0, 1.8),
    pct("Crash", "Level", 0.5),
    pct("Bus", "Drive", 0.15),
];

pub static INFO: Info = Info {
    name: "Analog Drum Kit",
    about: "twelve synthesized pads",
    params: PARAMS,
    presets: &[
        ("Clean Room", &[]),
        ("Long Boom", &[
            ("kick.tune", 41.0), ("kick.decay", 1.3), ("kick.punch", 0.35), ("kick.click", 0.12),
            ("snare.snap", 0.75), ("snare.tune", 170.0), ("hats.tone", 0.65), ("hats.closed", 0.035),
            ("clap.decay", 0.35),
        ]),
        ("Warehouse", &[
            ("kick.tune", 50.0), ("kick.punch", 0.75), ("kick.decay", 0.34), ("kick.click", 0.6),
            ("snare.decay", 0.14), ("hats.tone", 0.7), ("hats.open", 0.24), ("bus.drive", 0.55),
        ]),
        ("Dusty Tape", &[
            ("kick.tune", 55.0), ("kick.decay", 0.25), ("kick.click", 0.1), ("snare.tune", 205.0),
            ("snare.snap", 0.45), ("hats.tone", 0.15), ("hats.level", 0.45), ("clap.tone", 0.2),
            ("bus.drive", 0.4),
        ]),
        ("Pocket Toy", &[
            ("kick.tune", 72.0), ("kick.decay", 0.13), ("kick.punch", 0.9), ("snare.tune", 290.0),
            ("snare.decay", 0.08), ("toms.tune", 1.7), ("toms.decay", 0.14), ("hats.closed", 0.02),
            ("hats.tone", 0.9), ("rim.decay", 0.06 * 0.35),
            ("shaker.decay", 0.06 * 0.8), ("bell.decay", 0.06 * 2.2),
        ]),
    ],
    pads: &[
        Pad { pitch: 36, name: "Kick" },
        Pad { pitch: 37, name: "Rim" },
        Pad { pitch: 38, name: "Snare" },
        Pad { pitch: 39, name: "Clap" },
        Pad { pitch: 42, name: "Hat" },
        Pad { pitch: 46, name: "Open" },
        Pad { pitch: 70, name: "Shaker" },
        Pad { pitch: 56, name: "Bell" },
        Pad { pitch: 41, name: "Tom lo" },
        Pad { pitch: 45, name: "Tom mid" },
        Pad { pitch: 48, name: "Tom hi" },
        Pad { pitch: 49, name: "Crash" },
    ],
    home: 36,
    graphs: crate::graphs::drum_kit::GRAPHS,
    make: |sr| Box::new(DrumKit::new(sr)),
};

/// Converts stored values in which one decay and one level were shared by the rim, shaker and bell.
pub fn upgrade(v: &mut BTreeMap<String, f32>) {
    for (pad, scale) in [("rim", 0.35), ("shaker", 0.8), ("bell", 2.2)] {
        for (name, scale) in [("decay", scale), ("level", 1.0)] {
            if let Some(x) = v.get(&format!("perc.{name}")).copied() {
                v.entry(format!("{pad}.{name}")).or_insert(x * scale);
            }
        }
    }
}

const KICK: usize = 0;
const RIM: usize = 1;
const SNARE: usize = 2;
const CLAP: usize = 3;
const HAT: usize = 4;
const OPEN: usize = 5;
const SHAKER: usize = 6;
const BELL: usize = 7;
const TOM: usize = 8;
const CRASH: usize = 11;
/// Pan position of each pad, from -1 to 1.
const PAN: [f32; 12] = [0.0, 0.25, 0.0, -0.08, 0.22, 0.22, -0.35, 0.4, -0.4, 0.0, 0.38, -0.25];
/// Inharmonic square frequencies for the metallic pads.
const METAL: [f32; 6] = [205.3, 304.4, 369.6, 522.7, 540.0, 800.0];

#[derive(Clone, Default)]
struct Drum {
    /// Seconds since the trigger.
    t: f32,
    on: bool,
    vel: f32,
    env: f32,
    noise: f32,
    phase: [f32; 2],
    /// Fades out the tail of the previous hit after a retrigger, which prevents a click.
    last: f32,
    ghost: f32,
}

struct DrumKit {
    sr: f32,
    par: Smooth,
    d: [Drum; 12],
    rng: Rng,
    metal: [f32; 6],
    snare_f: Svf,
    clap_f: Svf,
    hat_f: [Svf; 2],
    crash_f: Svf,
    shaker_f: Svf,
    bell_f: Svf,
    dc: [OnePole; 2],
    tick: usize,
}

impl DrumKit {
    fn new(sr: f32) -> Self {
        Self {
            sr,
            par: Smooth::new(PARAMS),
            d: Default::default(),
            rng: Rng::new(909),
            metal: [0.0, 0.3, 0.7, 0.2, 0.5, 0.9],
            snare_f: Svf::default(),
            clap_f: Svf::default(),
            hat_f: Default::default(),
            crash_f: Svf::default(),
            shaker_f: Svf::default(),
            bell_f: Svf::default(),
            dc: Default::default(),
            tick: 0,
        }
    }
}

impl Synth for DrumKit {
    fn set_params(&mut self, v: &[f32], jump: bool) {
        self.par.set(v, jump);
    }

    fn note_on(&mut self, pitch: u8, vel: f32) {
        let Some(i) = INFO.pads.iter().position(|p| p.pitch == pitch) else { return };
        let d = &mut self.d[i];
        d.ghost += d.last;
        d.last = 0.0;
        d.t = 0.0;
        d.on = true;
        d.vel = 0.15 + 0.85 * vel * vel;
        d.env = 1.0;
        d.noise = 1.0;
        d.phase = [0.0; 2];
        if i == HAT {
            // The open hat is choked by the closed one.
            let o = &mut self.d[OPEN];
            o.on = false;
            o.ghost += o.last;
            o.last = 0.0;
        }
    }

    fn note_off(&mut self, _: u8) {}

    fn render(&mut self, l: &mut [f32], r: &mut [f32]) {
        let sr = self.sr;
        let dt = 1.0 / sr;
        let fade = (-1.0 / (0.002 * sr)).exp();
        let decay = |secs: f32| (-6.9 / (secs * sr)).exp();
        for (l, r) in l.iter_mut().zip(r) {
            if self.tick == 0 {
                self.par.step();
            }
            self.tick = (self.tick + 1) % 32;
            let v = &self.par.now;
            let any_metal = [HAT, OPEN, CRASH].iter().any(|i| self.d[*i].on);
            let n = self.rng.bi();
            let mut metal = 0.0;
            if any_metal {
                for (p, f) in self.metal.iter_mut().zip(METAL) {
                    let s = f * (1.4 + v[12] * 0.7) * dt;
                    *p = wrap(*p + s);
                    metal += if *p < 0.5 { 1.0 } else { -1.0 } + blep(*p, s) - blep(wrap(*p + 0.5), s);
                }
                metal *= 0.2;
            }
            let (mut x, mut y) = (0.0, 0.0);
            for (i, d) in self.d.iter_mut().enumerate() {
                if !d.on && d.ghost.abs() < 1e-5 {
                    continue;
                }
                let mut s = 0.0;
                if d.on {
                    let t = d.t;
                    let mut tone = |k: usize, hz: f32| {
                        d.phase[k] = wrap(d.phase[k] + hz * dt);
                        sin1(d.phase[k])
                    };
                    let (sound, rate, level) = match i {
                        KICK => {
                            let drop = 1.0 + v[1] * (5.0 * (-t * 55.0).exp() + 1.6 * (-t * 14.0).exp());
                            let body = tanh(tone(0, v[0] * drop) * 1.4);
                            let click = (n * 0.5 + 0.8) * (-t * 900.0).exp() * v[3];
                            (body * d.env + click, v[2], v[4])
                        }
                        SNARE => {
                            let drop = 1.0 + 0.6 * (-t * 60.0).exp();
                            let a = tone(0, v[5] * drop) + 0.6 * tone(1, v[5] * 1.78 * drop);
                            d.noise *= decay(v[7] * 1.15);
                            let k = SvfK::new(3200.0, 0.1, sr);
                            let (_, b, h) = self.snare_f.run(n, &k);
                            let hiss = (b * 0.6 + h * 0.6) * d.noise * v[6] * 1.4;
                            (a * d.env * d.env * (1.1 - v[6] * 0.7) * 0.7 + hiss, v[7], v[8])
                        }
                        CLAP => {
                            // Three short bursts and then the tail.
                            let e = if t < 0.030 { (-(t % 0.010) * 260.0).exp() } else { d.env };
                            if t < 0.030 {
                                d.env = 1.0;
                            }
                            let k = SvfK::new(800.0 + v[9] * 1600.0, 0.45, sr);
                            (self.clap_f.run(n, &k).1 * e * 1.8, v[10], v[11])
                        }
                        HAT | OPEN => {
                            let f = &mut self.hat_f[i - HAT];
                            let k = SvfK::new(5200.0 + v[12] * 4500.0, 0.2, sr);
                            let s = f.run(metal * 0.8 + n * 0.35, &k).2;
                            (s * d.env * 2.6, if i == HAT { v[13] } else { v[14] }, v[15])
                        }
                        SHAKER => {
                            let k = SvfK::new(v[22], 0.4, sr);
                            let rise = (t * 60.0).min(1.0);
                            (self.shaker_f.run(n, &k).1 * d.env * rise * 1.4, v[23], v[24])
                        }
                        RIM => {
                            let s = tone(0, v[19] * 1720.0 / 820.0) * 0.6 + tone(1, v[19]) + n * 0.4 * (-t * 700.0).exp();
                            (s * d.env * 0.8, v[20], v[21])
                        }
                        BELL => {
                            let s = tanh(tone(0, v[25]) * 3.0) + tanh(tone(1, v[25] * 845.0 / 562.0) * 3.0);
                            let k = SvfK::new(v[25] * 1100.0 / 562.0, 0.3, sr);
                            (self.bell_f.run(s, &k).1 * d.env * 0.8, v[26], v[27])
                        }
                        CRASH => {
                            let k = SvfK::new(v[28], 0.05, sr);
                            let s = self.crash_f.run(metal * 0.5 + n * 0.5, &k).2;
                            (s * d.env, v[29], v[30])
                        }
                        _ => {
                            let hz = [82.0, 118.0, 165.0][i - TOM] * v[16];
                            let s = tone(0, hz * (1.0 + 0.9 * (-t * 28.0).exp()));
                            (tanh(s * 1.3) * d.env + n * 0.15 * (-t * 160.0).exp(), v[17], v[18])
                        }
                    };
                    d.env *= decay(rate);
                    d.t += dt;
                    s = sound * level * level * d.vel;
                    d.last = s;
                    d.on = d.env > 1e-4 || d.t < 0.04;
                    if !d.on {
                        d.last = 0.0;
                    }
                }
                d.ghost *= fade;
                s += d.ghost;
                x += s * (1.0 - PAN[i].max(0.0));
                y += s * (1.0 + PAN[i].min(0.0));
            }
            let g = 1.0 + v[31] * v[31] * 9.0;
            let back = 0.85 / (1.0 + v[31] * 1.6);
            let k = OnePole::coef(12.0, sr);
            *l = self.dc[0].hp(tanh(x * g * 1.3) * back, k);
            *r = self.dc[1].hp(tanh(y * g * 1.3) * back, k);
        }
    }
}
