//! Allpass Phaser: a chain of first-order allpass filters whose corner frequency is swept by an
//! LFO, mixed with the dry signal so that notches move through the spectrum.
//!
//! - The chain has 4, 6, 8 or 12 stages. Two stages make one notch.
//! - The corner frequency of the chain is `Center` moved by up to +-2.5 octaves (`Depth`), which
//!   is computed at the start of every 16-frame control block. The coefficient is then ramped
//!   linearly across the block, so there are no steps in the filter.
//! - `Feedback` returns the end of the chain to its input through a one-pole high-pass and a
//!   soft saturator. The saturator keeps strong resonance bounded, and negative feedback moves
//!   the notches to the odd positions.
//! - The LFO is free (`Rate`) or follows the tempo (`Sync`, a period of 1/4 note to 4 bars).
//!   `Spread` shifts the phase of the right LFO against the left one, up to half a cycle.
//! - At `Mix` 0 the signal is unchanged. Without feedback, `Mix` 100% gives an allpass that
//!   only changes the phase.

use super::{Control, Ctx, Effect, FxInfo};
use crate::dsp::{OnePole, sin1, tanh, wrap};
use crate::live::Report;
use crate::params::{Curve::*, Defs, Unit, choice, p, pct};
use std::f32::consts::PI;

const STAGES: [usize; 4] = [4, 6, 8, 12];
/// LFO periods in beats for the choices of `Sync`; 0 is free running.
const BEATS: [f32; 6] = [0.0, 16.0, 8.0, 4.0, 2.0, 1.0];

const PARAMS: Defs = &[
    choice("Phaser", "Stages", &["4", "6", "8", "12"], 2),
    p("Phaser", "Center", 100.0, 5000.0, 800.0, Exp, Unit::Hz),
    pct("Phaser", "Depth", 0.6),
    p("Phaser", "Feedback", -0.95, 0.95, 0.35, Lin, Unit::Pct),
    pct("Phaser", "Mix", 0.5),
    p("LFO", "Rate", 0.02, 10.0, 0.35, Exp, Unit::Hz),
    choice("LFO", "Sync", &["Free", "4 bars", "2 bars", "1 bar", "1/2", "1/4"], 0),
    choice("LFO", "Shape", &["Sine", "Triangle"], 0),
    pct("LFO", "Spread", 0.5),
];

pub static INFO: FxInfo = FxInfo {
    name: "Allpass Phaser",
    keyed: false,
    reductions: 0,
    params: PARAMS,
    presets: &[
        ("Classic Sweep", &[]),
        ("Jet Plane", &[
            ("phaser.stages", 3.0), ("phaser.center", 1400.0), ("phaser.depth", 0.9),
            ("phaser.feedback", -0.75), ("phaser.mix", 0.6), ("lfo.rate", 0.12), ("lfo.spread", 0.2),
        ]),
        ("Slow Bars", &[
            ("phaser.stages", 1.0), ("phaser.center", 500.0), ("phaser.depth", 0.5),
            ("phaser.feedback", 0.2), ("lfo.sync", 3.0), ("lfo.shape", 1.0), ("lfo.spread", 1.0),
        ]),
        ("Liquid Twelve", &[
            ("phaser.stages", 3.0), ("phaser.center", 1100.0), ("phaser.depth", 0.4),
            ("phaser.feedback", 0.6), ("phaser.mix", 0.45), ("lfo.rate", 1.4), ("lfo.spread", 0.7),
        ]),
        ("Quarter Wobble", &[
            ("phaser.stages", 0.0), ("phaser.center", 350.0), ("phaser.depth", 1.0),
            ("phaser.feedback", 0.7), ("phaser.mix", 0.7), ("lfo.sync", 5.0), ("lfo.spread", 0.0),
        ]),
    ],
    graphs: crate::graphs::phaser::GRAPHS,
    make: |sr| {
        Box::new(Phaser {
            sr,
            ctl: Control::new(PARAMS),
            tick: 0,
            primed: false,
            phase: 0.0,
            a: [0.0; 2],
            da: [0.0; 2],
            z: [[0.0; 12]; 2],
            fb: [0.0; 2],
            hp: Default::default(),
            stages: 8,
        })
    },
};

struct Phaser {
    sr: f32,
    ctl: Control,
    /// Frames since the start of the current 16-frame control block.
    tick: usize,
    /// Whether the allpass coefficient has been set from the LFO yet.
    primed: bool,
    /// Phase of the left LFO in cycles.
    phase: f32,
    /// Allpass coefficient per channel, and its change per frame.
    a: [f32; 2],
    da: [f32; 2],
    /// State of each stage, per channel.
    z: [[f32; 12]; 2],
    /// Saturated feedback signal per channel.
    fb: [f32; 2],
    hp: [OnePole; 2],
    stages: usize,
}

impl Phaser {
    /// The coefficient of the allpass for an LFO phase, channel and the current parameters.
    fn coef(&self, v: &[f32], phase: f32, ch: usize) -> f32 {
        let ph = phase + if ch == 1 { v[8] * 0.5 } else { 0.0 };
        let lfo = if v[7] < 0.5 { sin1(ph) } else { 1.0 - 4.0 * (wrap(ph + 0.25) - 0.5).abs() };
        let hz = (v[1] * (v[2] * 2.5 * lfo).exp2()).clamp(20.0, self.sr * 0.45);
        let t = (PI * hz / self.sr).tan();
        (t - 1.0) / (t + 1.0)
    }
}

impl Effect for Phaser {
    fn set_params(&mut self, v: &[f32], jump: bool) {
        self.ctl.par.set(v, jump);
    }

    fn process(&mut self, l: &mut [f32], r: &mut [f32], ctx: &Ctx) {
        let mut at = 0;
        while at < l.len() {
            let n = self.ctl.advance(l.len() - at);
            let mut v = [0.0; PARAMS.len()];
            v.copy_from_slice(&self.ctl.par.now);
            let stages = STAGES[(v[0] as usize).min(3)];
            for z in &mut self.z {
                z[self.stages.min(stages)..stages].fill(0.0);
            }
            self.stages = stages;
            if self.tick == 0 {
                if !self.primed {
                    self.primed = true;
                    self.a = [self.coef(&v, self.phase, 0), self.coef(&v, self.phase, 1)];
                }
                let hz = match v[6] as usize {
                    0 => v[5],
                    s => ctx.bpm / 60.0 / BEATS[s.min(5)],
                };
                self.phase = wrap(self.phase + hz / self.sr * Control::FRAMES as f32);
                for c in 0..2 {
                    let target = self.coef(&v, self.phase, c);
                    self.da[c] = (target - self.a[c]) / Control::FRAMES as f32;
                }
            }
            let (fb, mix) = (v[3], v[4]);
            let k = OnePole::coef(25.0, self.sr);
            for (l, r) in l[at..at + n].iter_mut().zip(&mut r[at..at + n]) {
                let dry = [*l, *r];
                let mut out = [0.0; 2];
                for c in 0..2 {
                    self.a[c] += self.da[c];
                    let a = self.a[c];
                    let mut x = dry[c] + fb * self.fb[c] + 1e-18;
                    for s in &mut self.z[c][..stages] {
                        let y = a * x + *s;
                        *s = x - a * y;
                        x = y;
                    }
                    self.fb[c] = tanh(self.hp[c].hp(x, k));
                    out[c] = dry[c] + (x - dry[c]) * mix;
                }
                (*l, *r) = (out[0], out[1]);
            }
            self.tick = (self.tick + n) % Control::FRAMES;
            at += n;
        }
    }

    fn reset(&mut self) {
        self.z = [[0.0; 12]; 2];
        self.fb = [0.0; 2];
        self.hp = Default::default();
    }

    // The phase of the left LFO, and the frequency of the left stages in Hz.
    fn live(&self, out: &mut Report) {
        out[0] = self.phase;
        if self.primed {
            out[1] = ((1.0 + self.a[0]) / (1.0 - self.a[0])).atan() * self.sr / PI;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::with_changes;

    fn gain_at(changes: &[(&str, f32)], hz: f32) -> f32 {
        let sr = 48000.0;
        let mut e = (INFO.make)(sr);
        e.set_params(&with_changes(PARAMS, changes), true);
        let ctx = Ctx::new(120.0);
        let mut l: Vec<f32> = (0..24000).map(|i| (2.0 * PI * hz * i as f32 / sr).sin()).collect();
        let mut r = l.clone();
        for (l, r) in l.chunks_mut(64).zip(r.chunks_mut(64)) {
            e.process(l, r, &ctx);
        }
        l[12000..].iter().fold(0.0f32, |a, b| a.max(b.abs()))
    }

    #[test]
    fn notch_is_where_the_phase_reaches_half_a_turn() {
        let still = [("phaser.stages", 0.0), ("phaser.center", 1000.0), ("phaser.depth", 0.0), ("phaser.feedback", 0.0)];
        let t = (PI * 1000.0 / 48000.0).tan();
        let notch = (t * (PI / 8.0).tan()).atan() * 48000.0 / PI;
        assert!(gain_at(&still, notch) < 0.03, "no notch");
        assert!(gain_at(&still, notch * 3.0) > 0.5, "wrong place");
    }
}
