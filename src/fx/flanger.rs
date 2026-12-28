//! Stereo Flanger: a very short delay, swept by an LFO, that is mixed with the dry signal. The
//! notches of the resulting comb filter are evenly spaced in frequency and move together.
//!
//! - `Delay` is the middle of the sweep. The LFO moves it by up to +-2.5 octaves (`Depth`), so
//!   that the notches move evenly on a logarithmic scale. The delay is shortest at the top of
//!   the LFO. It is computed for each control block of 16 frames and ramped in between.
//! - `Feedback` returns the delayed signal to the input of the delay, through a high-pass at
//!   25 Hz, a low-pass (`Damping`) and a soft saturator, by which strong resonance is bounded.
//!   The peaks are at the multiples of `1 / delay`, or half way between them when it is negative.
//! - `Polarity` inverts the delayed signal in the mix. The lowest notch is then at 0 Hz, which
//!   gives a thin, hollow sound.
//! - The LFO is free (`Rate`) or follows the tempo (`Sync`). `Spread` shifts the phase of the right
//!   LFO against the left one, up to half a cycle.
//! - The dry signal is not delayed, so the sweep does not go through a delay of zero.

use super::{Control, Ctx, Effect, FxInfo};
use crate::dsp::{OnePole, Ring, sin1, tanh, wrap};
use crate::live::Report;
use crate::params::{Curve::*, Defs, Unit, choice, p, pct};

/// LFO periods in beats for the choices of `Sync`; 0 is free running.
pub const BEATS: [f32; 7] = [0.0, 32.0, 16.0, 8.0, 4.0, 2.0, 1.0];
/// The largest movement of the delay in octaves.
pub const OCTAVES: f32 = 2.5;
const LONGEST: f32 = 0.01;

const PARAMS: Defs = &[
    p("Flanger", "Delay", 0.0002, LONGEST, 0.0015, Exp, Unit::Sec),
    pct("Flanger", "Depth", 0.6),
    p("Flanger", "Feedback", -0.95, 0.95, 0.5, Lin, Unit::Pct),
    p("Flanger", "Damping", 1000.0, 20000.0, 12000.0, Exp, Unit::Hz),
    choice("Flanger", "Polarity", &["Normal", "Inverted"], 0),
    pct("Flanger", "Mix", 0.5),
    p("LFO", "Rate", 0.02, 10.0, 0.2, Exp, Unit::Hz),
    choice("LFO", "Sync", &["Free", "8 bars", "4 bars", "2 bars", "1 bar", "1/2", "1/4"], 0),
    choice("LFO", "Shape", &["Sine", "Triangle"], 0),
    pct("LFO", "Spread", 0.25),
];

pub static INFO: FxInfo = FxInfo {
    name: "Stereo Flanger",
    keyed: false,
    reductions: 0,
    params: PARAMS,
    presets: &[
        ("Slow Sweep", &[]),
        ("Jet Plane", &[
            ("flanger.delay", 0.0018), ("flanger.depth", 0.95), ("flanger.feedback", 0.8), ("lfo.rate", 0.07),
            ("lfo.shape", 1.0), ("lfo.spread", 0.1),
        ]),
        ("Hollow Pipe", &[
            ("flanger.delay", 0.0025), ("flanger.depth", 0.35), ("flanger.feedback", -0.75), ("flanger.polarity", 1.0),
            ("flanger.damping", 6000.0), ("lfo.rate", 0.15),
        ]),
        ("Wide Drift", &[
            ("flanger.delay", 0.003), ("flanger.depth", 0.3), ("flanger.feedback", 0.15), ("flanger.mix", 0.4),
            ("lfo.rate", 0.3), ("lfo.spread", 1.0),
        ]),
        ("Four Bars", &[
            ("flanger.depth", 0.85), ("flanger.feedback", 0.65), ("lfo.sync", 2.0), ("lfo.shape", 1.0), ("lfo.spread", 0.0),
        ]),
        ("Steel Tube", &[
            ("flanger.delay", 0.0045), ("flanger.depth", 0.0), ("flanger.feedback", 0.92), ("flanger.damping", 7000.0),
            ("flanger.mix", 0.55),
        ]),
        ("Rubber Vibrato", &[
            ("flanger.delay", 0.003), ("flanger.depth", 0.12), ("flanger.feedback", 0.0), ("flanger.mix", 1.0),
            ("lfo.rate", 4.5), ("lfo.spread", 0.0),
        ]),
    ],
    graphs: crate::graphs::flanger::GRAPHS,
    make: |sr| {
        let n = (sr * LONGEST * OCTAVES.exp2()) as usize + 4;
        Box::new(Flanger {
            sr,
            ctl: Control::new(PARAMS),
            tick: 0,
            primed: false,
            phase: 0.0,
            late: [0.0; 2],
            step: [0.0; 2],
            lines: [Ring::new(n), Ring::new(n)],
            hp: Default::default(),
            lp: Default::default(),
        })
    },
};

struct Flanger {
    sr: f32,
    ctl: Control,
    /// Frames since the start of the current control block.
    tick: usize,
    /// Whether the delay has been set from the LFO yet.
    primed: bool,
    /// Phase of the left LFO in cycles.
    phase: f32,
    /// The delay of each side in frames, and its change per frame.
    late: [f32; 2],
    step: [f32; 2],
    lines: [Ring; 2],
    hp: [OnePole; 2],
    lp: [OnePole; 2],
}

impl Flanger {
    /// The delay in frames for the present phase of the LFO.
    fn delay(&self, v: &[f32], side: usize) -> f32 {
        let ph = self.phase + if side == 1 { v[9] * 0.5 } else { 0.0 };
        let lfo = if v[8] < 0.5 { sin1(ph) } else { 1.0 - 4.0 * (wrap(ph + 0.25) - 0.5).abs() };
        // At least two frames are needed for the interpolation.
        (v[0] * self.sr * (-OCTAVES * v[1] * lfo).exp2()).max(2.0)
    }
}

impl Effect for Flanger {
    fn set_params(&mut self, v: &[f32], jump: bool) {
        self.ctl.par.set(v, jump);
    }

    fn process(&mut self, l: &mut [f32], r: &mut [f32], ctx: &Ctx) {
        let low = OnePole::coef(25.0, self.sr);
        let mut at = 0;
        while at < l.len() {
            let n = self.ctl.advance(l.len() - at);
            let mut v = [0.0; PARAMS.len()];
            v.copy_from_slice(&self.ctl.par.now);
            if self.tick == 0 {
                if !self.primed {
                    self.primed = true;
                    self.late = [self.delay(&v, 0), self.delay(&v, 1)];
                }
                let hz = match v[7] as usize {
                    0 => v[6],
                    s => ctx.bpm / 60.0 / BEATS[s.min(BEATS.len() - 1)],
                };
                self.phase = wrap(self.phase + hz / self.sr * Control::FRAMES as f32);
                for c in 0..2 {
                    self.step[c] = (self.delay(&v, c) - self.late[c]) / Control::FRAMES as f32;
                }
            }
            let (feedback, mix) = (v[2], v[5]);
            let high = OnePole::coef(v[3], self.sr);
            let sign = if v[4] < 0.5 { 1.0 } else { -1.0 };
            for (l, r) in l[at..at + n].iter_mut().zip(&mut r[at..at + n]) {
                for (c, x) in [l, r].into_iter().enumerate() {
                    self.late[c] += self.step[c];
                    // The last value in the line is already one frame old.
                    let y = self.lines[c].read((self.late[c] - 1.0).max(1.0));
                    let back = self.lp[c].lp(self.hp[c].hp(y, low), high);
                    self.lines[c].push(*x + tanh(feedback * back) + 1e-18);
                    *x += (sign * y - *x) * mix;
                }
            }
            self.tick = (self.tick + n) % Control::FRAMES;
            at += n;
        }
    }

    fn reset(&mut self) {
        self.lines.iter_mut().for_each(Ring::clear);
        self.hp = Default::default();
        self.lp = Default::default();
    }

    // The phase of the left LFO, and the delay of the left side in seconds.
    fn live(&self, out: &mut Report) {
        out[0] = self.phase;
        if self.primed {
            out[1] = self.late[0] / self.sr;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::with_changes;
    use std::f32::consts::TAU;

    /// The gain for a sine without a sweep, at a delay of 1 ms.
    fn gain(changes: &[(&'static str, f32)], hz: f32) -> f32 {
        let mut all = vec![("flanger.delay", 0.001), ("flanger.depth", 0.0), ("flanger.feedback", 0.0)];
        all.extend_from_slice(changes);
        let mut e = (INFO.make)(48000.0);
        e.set_params(&with_changes(PARAMS, &all), true);
        let mut l: Vec<f32> = (0..24000).map(|i| 0.1 * (TAU * hz * i as f32 / 48000.0).sin()).collect();
        let mut r = l.clone();
        for (l, r) in l.chunks_mut(64).zip(r.chunks_mut(64)) {
            e.process(l, r, &Ctx::new(120.0));
        }
        l[16000..].iter().fold(0.0f32, |a, b| a.max(b.abs())) * 10.0
    }

    #[test]
    fn notches_are_at_the_right_frequencies() {
        for hz in [500.0, 1500.0, 2500.0] {
            assert!(gain(&[], hz) < 0.02, "no notch at {hz}");
            assert!(gain(&[], hz + 500.0) > 0.97, "no peak above {hz}");
        }
        // They are exchanged by the other polarity.
        let inverted = ("flanger.polarity", 1.0);
        assert!(gain(&[inverted], 1000.0) < 0.02 && gain(&[inverted], 1500.0) > 0.97);
    }

    #[test]
    fn peaks_are_raised_by_the_feedback() {
        let up = ("flanger.feedback", 0.7);
        assert!(gain(&[up], 1000.0) > 1.5, "{}", gain(&[up], 1000.0));
        let down = ("flanger.feedback", -0.7);
        assert!(gain(&[down, ("flanger.mix", 1.0)], 500.0) > 2.0 && gain(&[down, ("flanger.mix", 1.0)], 1000.0) < 0.7);
    }

    #[test]
    fn a_synced_sweep_has_the_length_of_the_bars() {
        let mut e = (INFO.make)(48000.0);
        e.set_params(&with_changes(PARAMS, &[("lfo.sync", 4.0)]), true);
        // Half a bar at 120 bpm.
        let (mut l, mut r) = ([0.0; 64], [0.0; 64]);
        (0..750).for_each(|_| e.process(&mut l, &mut r, &Ctx::new(120.0)));
        let mut out: Report = [0.0; _];
        e.live(&mut out);
        assert!((out[0] - 0.5).abs() < 0.002, "{}", out[0]);
    }
}
