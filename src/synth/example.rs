//! Sine Organ: the worked example of `docs/INSTRUMENTS.md`. It is compiled and tested with the
//! test suite only, and is not part of the program.

use super::{Info, Poly, Synth, Voice};
use crate::dsp::{Env, EnvRates, pitch_hz, sin1, wrap};
use crate::params::{Defs, Smooth, pct, secs};

/// Frames between parameter updates.
const CTRL: usize = 16;

// Indices into the parameter table, in table order.
const OCTAVE: usize = 0;
const LEVEL: usize = 1;
const ATTACK: usize = 2;
const RELEASE: usize = 3;

const PARAMS: Defs = &[
    pct("Tone", "Octave", 0.4),
    pct("Tone", "Level", 0.7),
    secs("Env", "Attack", 0.001, 4.0, 0.01),
    secs("Env", "Release", 0.005, 4.0, 0.1),
];

pub static INFO: Info = Info {
    name: "Sine Organ",
    params: PARAMS,
    presets: &[("Plain", &[]), ("Slow", &[("env.attack", 0.8), ("env.release", 1.0)])],
    pads: &[],
    tabs: &[],
    mods: None,
    shapes: &[],
    home: 60,
    graphs: &[],
    make: |sr| Box::new(SineOrgan::new(sr)),
};

/// The state of one note.
#[derive(Default)]
struct Tone {
    pitch: f32,
    vel: f32,
    phase: f32,
    env: Env,
}

impl Voice for Tone {
    fn start(&mut self, pitch: u8, vel: f32, legato: bool) {
        self.pitch = pitch as f32;
        self.vel = vel;
        // The envelope continues from its current level, so a stolen voice does not click.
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

struct SineOrgan {
    sr: f32,
    params: Smooth,
    poly: Poly<Tone>,
    /// Frames since the last parameter update. It is kept between blocks, because the length
    /// of a block has no musical meaning.
    tick: usize,
}

impl SineOrgan {
    fn new(sr: f32) -> Self {
        Self { sr, params: Smooth::new(PARAMS), poly: Poly::new(16, |_| Tone::default()), tick: 0 }
    }
}

impl Synth for SineOrgan {
    fn set_params(&mut self, v: &[f32], jump: bool) {
        self.params.set(v, jump);
    }
    fn note_on(&mut self, pitch: u8, vel: f32) {
        self.poly.note_on(pitch, vel);
    }
    fn note_off(&mut self, pitch: u8) {
        self.poly.note_off(pitch);
    }
    fn render(&mut self, l: &mut [f32], r: &mut [f32]) {
        for (l, r) in l.iter_mut().zip(r) {
            if self.tick == 0 {
                self.params.step();
            }
            self.tick = (self.tick + 1) % CTRL;
            let v = &self.params.now;
            let rates = EnvRates::new(v[ATTACK], 1.0, 1.0, v[RELEASE], self.sr);
            let mut sum = 0.0;
            for t in self.poly.voices.iter_mut().filter(|t| !t.idle()) {
                t.phase = wrap(t.phase + pitch_hz(t.pitch) / self.sr);
                let tone = sin1(t.phase) + sin1(t.phase * 2.0) * v[OCTAVE];
                sum += tone * t.env.next(&rates) * t.vel;
            }
            *l = sum * v[LEVEL] * 0.5;
            *r = *l;
        }
    }
}

#[test]
fn example_makes_sound_and_ends() {
    let mut synth = (INFO.make)(48000.0);
    synth.set_params(&crate::params::defaults(INFO.params), true);
    let (mut l, mut r) = ([0.0; 64], [0.0; 64]);
    synth.note_on(INFO.home, 1.0);
    let mut peak = 0.0f32;
    for i in 0..1000 {
        if i == 500 {
            synth.note_off(INFO.home);
        }
        synth.render(&mut l, &mut r);
        peak = l.iter().fold(peak, |a, b| a.max(b.abs()));
    }
    assert!((0.2..0.7).contains(&peak));
    assert!(l.iter().all(|x| x.abs() < 1e-4));
}
