//! Resonant Sweep Filter: a state-variable filter whose cutoff is moved by an LFO and by the
//! input level.
//!
//! The filter is low-pass, band-pass (constant peak gain) or high-pass, with one stage (12 dB
//! per octave) or two in series (24 dB). The cutoff is `Cutoff * 2^(octaves)` where the octaves
//! are the sum of the LFO (up to plus and minus four octaves at full `Depth`) and an envelope
//! follower of the input (up to four octaves upwards at about -10 dBFS, downwards for a
//! negative `Follow`). The LFO runs free or in note divisions of [`Ctx::bpm`], and its phase is
//! only advanced, so it continues without a break when the tempo or division changes. `Offset`
//! shifts the right channel's LFO. `Drive` saturates the input, and the output is soft-limited,
//! so that a high resonance cannot run away. The cutoff is updated every 16 frames, in step
//! with the parameter smoothing.

use super::{Control, Ctx, Effect, FxInfo};
use crate::dsp::{Svf, SvfK, db, sin1, tanh};
use crate::live::Report;
use crate::params::{Curve::*, Defs, Unit, choice, p, pct, secs};

const SYNC: &[&str] = &["Free", "1/1", "1/2", "1/4", "1/8", "1/16", "1/4.", "1/8.", "1/8T", "1/16T"];
/// The length of one cycle in beats for each entry of `SYNC`; the first is unused.
const BEATS: [f32; 10] = [0.0, 4.0, 2.0, 1.0, 0.5, 0.25, 1.5, 0.75, 1.0 / 3.0, 1.0 / 6.0];

const PARAMS: Defs = &[
    choice("Filter", "Type", &["Low Pass", "Band Pass", "High Pass"], 0),
    choice("Filter", "Slope", &["12 dB", "24 dB"], 0),
    p("Filter", "Cutoff", 40.0, 16000.0, 800.0, Exp, Unit::Hz),
    pct("Filter", "Reso", 0.35),
    pct("Filter", "Drive", 0.0),
    choice("Sweep", "Sync", SYNC, 0),
    p("Sweep", "Rate", 0.05, 20.0, 0.5, Exp, Unit::Hz),
    choice("Sweep", "Wave", &["Sine", "Triangle", "Saw Up", "Saw Down"], 0),
    pct("Sweep", "Depth", 0.5),
    // The shift of the right LFO in degrees.
    p("Sweep", "Offset", 0.0, 180.0, 0.0, Lin, Unit::Deg),
    p("Follow", "Follow", -1.0, 1.0, 0.0, Lin, Unit::Pct),
    secs("Follow", "Release", 0.005, 0.5, 0.08),
    pct("Output", "Mix", 1.0),
    p("Output", "Level", -12.0, 12.0, 0.0, Lin, Unit::Db),
];

pub static INFO: FxInfo = FxInfo {
    name: "Resonant Sweep Filter",
    keyed: true,
    reductions: 0,
    params: PARAMS,
    presets: &[
        ("Slow Sweep", &[("sweep.rate", 0.3), ("filter.reso", 0.5), ("sweep.depth", 0.6)]),
        (
            "Auto-Wah",
            &[
                ("filter.type", 1.0),
                ("filter.cutoff", 500.0),
                ("filter.reso", 0.6),
                ("filter.drive", 0.2),
                ("sweep.depth", 0.0),
                ("follow.follow", 0.8),
                ("output.mix", 0.8),
            ],
        ),
        (
            "Synced Pump",
            &[
                ("filter.slope", 1.0),
                ("filter.cutoff", 1200.0),
                ("filter.reso", 0.6),
                ("sweep.sync", 4.0),
                ("sweep.wave", 3.0),
                ("sweep.depth", 0.7),
            ],
        ),
        (
            "Stereo Swirl",
            &[
                ("filter.type", 1.0),
                ("filter.cutoff", 900.0),
                ("filter.reso", 0.55),
                ("sweep.rate", 0.2),
                ("sweep.depth", 0.7),
                ("sweep.offset", 180.0),
                ("output.mix", 0.85),
            ],
        ),
        (
            "Acid Squelch",
            &[
                ("filter.slope", 1.0),
                ("filter.cutoff", 400.0),
                ("filter.reso", 0.8),
                ("filter.drive", 0.6),
                ("sweep.sync", 5.0),
                ("sweep.wave", 3.0),
                ("sweep.depth", 0.5),
                ("follow.follow", 0.6),
                ("output.level", -3.0),
            ],
        ),
    ],
    graphs: crate::graphs::sweep_filter::GRAPHS,
    make: |sr| {
        Box::new(SweepFilter {
            sr,
            ctl: Control::new(PARAMS),
            svf: Default::default(),
            phase: 0.0,
            env: 0.0,
            tick: 0,
            coefs: Default::default(),
            hz: 0.0,
            ks: 1.0,
        })
    },
};

struct SweepFilter {
    sr: f32,
    ctl: Control,
    /// Two stages for each channel.
    svf: [[Svf; 2]; 2],
    phase: f32,
    env: f32,
    /// The position in the control block of 16 frames, in step with the parameters.
    tick: usize,
    coefs: [SvfK; 2],
    /// The present cutoff of the left channel.
    hz: f32,
    ks: f32,
}

/// The LFO in -1..1 for a phase in cycles.
#[inline]
fn lfo(kind: usize, ph: f32) -> f32 {
    let ph = ph - ph.floor();
    match kind {
        0 => sin1(ph),
        1 => 4.0 * (ph - 0.5).abs() - 1.0,
        2 => 2.0 * ph - 1.0,
        _ => 1.0 - 2.0 * ph,
    }
}

impl Effect for SweepFilter {
    fn set_params(&mut self, v: &[f32], jump: bool) {
        self.ctl.par.set(v, jump);
    }

    fn process(&mut self, l: &mut [f32], r: &mut [f32], ctx: &Ctx) {
        let beats_per_s = ctx.bpm.clamp(20.0, 400.0) / 60.0;
        let k_attack = 1.0 - (-1.0 / (self.sr * 0.002)).exp();
        let mut at = 0;
        while at < l.len() {
            let n = self.ctl.advance(l.len() - at);
            let v = &self.ctl.par.now;
            let sync = (v[5] as usize).min(BEATS.len() - 1);
            let hz = if sync == 0 { v[6] } else { beats_per_s / BEATS[sync] }.min(40.0);
            let kind = v[7] as usize;
            if self.tick == 0 {
                let env_oct = v[10] * 4.0 * (self.env * 3.0).clamp(0.0, 1.0).sqrt();
                let reso = v[3] * 0.85;
                self.ks = 2.0 - 1.96 * reso.sqrt();
                for (ch, c) in self.coefs.iter_mut().enumerate() {
                    let ph = self.phase + if ch == 1 { v[9] / 360.0 } else { 0.0 };
                    let oct = v[8] * 4.0 * lfo(kind, ph) + env_oct;
                    let hz = (v[2] * oct.exp2()).clamp(20.0, self.sr * 0.45);
                    if ch == 0 {
                        self.hz = hz;
                    }
                    *c = SvfK::new(hz, reso, self.sr);
                }
                self.phase = (self.phase + hz * Control::FRAMES as f32 / self.sr).fract();
            }
            self.tick = (self.tick + n) % Control::FRAMES;
            let (coefs, ks) = (self.coefs, self.ks);
            let (ty, two) = (v[0] as usize, v[1] >= 0.5);
            let drive = 1.0 + v[4] * 8.0;
            let comp = 1.0 / drive.sqrt();
            let k_release = 1.0 - (-1.0 / (self.sr * v[11])).exp();
            let (mix, wet_gain) = (v[12], db(v[13]) * v[12]);
            let pick = |(lo, bd, hi): (f32, f32, f32)| match ty {
                0 => lo,
                1 => bd * ks,
                _ => hi,
            };
            for (i, (l, r)) in l[at..at + n].iter_mut().zip(&mut r[at..at + n]).enumerate() {
                let key = ctx.key(at + i, (*l, *r));
                let key = key.0.abs().max(key.1.abs());
                let k = if key > self.env { k_attack } else { k_release };
                self.env += (key - self.env) * k;
                if self.env < 1e-9 {
                    self.env = 0.0;
                }
                for (ch, x) in [l, r].into_iter().enumerate() {
                    let mut y = if drive > 1.0 { tanh(*x * drive) * comp } else { *x };
                    y = pick(self.svf[ch][0].run(y, &coefs[ch]));
                    if two {
                        y = pick(self.svf[ch][1].run(y, &coefs[ch]));
                    }
                    *x = *x * (1.0 - mix) + tanh(y) * wet_gain;
                }
            }
            at += n;
        }
    }

    fn reset(&mut self) {
        self.svf = Default::default();
        self.env = 0.0;
    }

    // The phase of the LFO, and the cutoff of the left channel in Hz.
    fn live(&self, out: &mut Report) {
        (out[0], out[1]) = (self.phase, self.hz);
    }
}
