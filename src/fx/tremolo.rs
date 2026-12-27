//! Tremolo Auto-Panner: a periodic change of level or of stereo position.
//!
//! One low-frequency oscillator per channel, the right one shifted by up to half a cycle. In
//! `Level` mode each channel is scaled by its own oscillator, so a shift of 180 degrees makes
//! the sound alternate between left and right. In `Pan` mode the oscillators move a balance
//! control: the left channel is reduced when the position is right of centre and the right
//! channel when it is left of centre. The rate is either free or a note division of the tempo
//! from [`Ctx::bpm`]. The oscillator phase is only ever advanced, so it runs on without a break
//! when the tempo, rate or division is changed. A one-pole lag on each oscillator rounds the
//! edges of the shapes; its cutoff follows the rate, so `Smooth` acts the same at all rates.

use super::{Control, Ctx, Effect, FxInfo};
use crate::dsp::{OnePole, sin1};
use crate::live::Report;
use crate::params::{Curve::*, Defs, Unit, choice, p, pct};

const SYNC: &[&str] = &["Free", "1/1", "1/2", "1/4", "1/8", "1/16", "1/4.", "1/8.", "1/8T", "1/16T"];
/// The length of one cycle in beats for each entry of `SYNC`; the first is unused.
const BEATS: [f32; 10] = [0.0, 4.0, 2.0, 1.0, 0.5, 0.25, 1.5, 0.75, 1.0 / 3.0, 1.0 / 6.0];

const PARAMS: Defs = &[
    choice("Rate", "Sync", SYNC, 0),
    p("Rate", "Rate", 0.1, 20.0, 4.0, Exp, Unit::Hz),
    choice("Shape", "Wave", &["Sine", "Triangle", "Square", "Saw Down", "Saw Up"], 0),
    pct("Shape", "Smooth", 0.3),
    pct("Shape", "Depth", 0.5),
    choice("Stereo", "Mode", &["Level", "Pan"], 0),
    // The shift of the right oscillator in degrees.
    p("Stereo", "Spread", 0.0, 180.0, 0.0, Lin, Unit::Deg),
];

pub static INFO: FxInfo = FxInfo {
    name: "Tremolo Auto-Panner",
    keyed: false,
    reductions: 0,
    params: PARAMS,
    presets: &[
        ("Amp Shimmer", &[("rate.rate", 5.0), ("shape.depth", 0.6)]),
        (
            "Eighth Chop",
            &[("rate.sync", 4.0), ("shape.wave", 2.0), ("shape.smooth", 0.25), ("shape.depth", 1.0)],
        ),
        (
            "Slow Drift Pan",
            &[("rate.rate", 0.35), ("shape.depth", 0.8), ("stereo.mode", 1.0), ("shape.smooth", 0.6)],
        ),
        (
            "Ping-Pong Pulse",
            &[
                ("rate.sync", 4.0),
                ("shape.wave", 1.0),
                ("shape.depth", 0.9),
                ("stereo.spread", 180.0),
            ],
        ),
        (
            "Helicopter",
            &[
                ("rate.sync", 5.0),
                ("shape.wave", 3.0),
                ("shape.smooth", 0.1),
                ("shape.depth", 1.0),
                ("stereo.spread", 90.0),
            ],
        ),
    ],
    graphs: crate::graphs::tremolo::GRAPHS,
    make: |sr| {
        Box::new(Tremolo {
            sr,
            ctl: Control::new(PARAMS),
            phase: 0.0,
            lag: [OnePole(0.0), OnePole(0.0)],
            primed: false,
        })
    },
};

struct Tremolo {
    sr: f32,
    ctl: Control,
    phase: f32,
    /// Rounding of the edges, one for each channel.
    lag: [OnePole; 2],
    /// Whether the lags hold a value of the wave, which is not the case after `reset`.
    primed: bool,
}

/// The wave in 0..1 for a phase in cycles.
#[inline]
fn wave(kind: usize, ph: f32) -> f32 {
    let ph = ph - ph.floor();
    match kind {
        0 => 0.5 + 0.5 * sin1(ph - 0.25),
        1 => 1.0 - (2.0 * ph - 1.0).abs(),
        2 => (ph < 0.5) as u8 as f32,
        3 => 1.0 - ph,
        _ => ph,
    }
}

impl Effect for Tremolo {
    fn set_params(&mut self, v: &[f32], jump: bool) {
        self.ctl.par.set(v, jump);
    }

    fn process(&mut self, l: &mut [f32], r: &mut [f32], ctx: &Ctx) {
        let beats_per_s = ctx.bpm.clamp(20.0, 400.0) / 60.0;
        let mut at = 0;
        while at < l.len() {
            let n = self.ctl.advance(l.len() - at);
            let v = &self.ctl.par.now;
            let sync = (v[0] as usize).min(BEATS.len() - 1);
            let hz = if sync == 0 { v[1] } else { beats_per_s / BEATS[sync] }.min(40.0);
            let inc = hz / self.sr;
            let kind = v[2] as usize;
            let round = 1.0 - v[3];
            let k = OnePole::coef((hz * (2.5 + 400.0 * round * round * round)).min(300.0), self.sr);
            let depth = v[4];
            let pan = v[5] >= 0.5;
            let off = v[6] / 360.0;
            if !self.primed {
                self.lag[0].0 = wave(kind, self.phase);
                self.lag[1].0 = wave(kind, self.phase + off);
                self.primed = true;
            }
            for (l, r) in l[at..at + n].iter_mut().zip(&mut r[at..at + n]) {
                self.phase = (self.phase + inc).fract();
                let a = self.lag[0].lp(wave(kind, self.phase), k);
                let b = self.lag[1].lp(wave(kind, self.phase + off), k);
                if pan {
                    let (xl, xr) = (depth * (2.0 * a - 1.0), depth * (2.0 * b - 1.0));
                    // Cosine and sine of a quarter turn at most, as a balance law.
                    *l *= sin1(0.25 + 0.25 * xl.max(0.0));
                    *r *= sin1(0.25 + 0.25 * (-xr).max(0.0));
                } else {
                    *l *= 1.0 - depth * (1.0 - a);
                    *r *= 1.0 - depth * (1.0 - b);
                }
            }
            at += n;
        }
    }

    fn reset(&mut self) {
        self.primed = false;
    }

    // The phase of the wave.
    fn live(&self, out: &mut Report) {
        out[0] = self.phase;
    }
}
