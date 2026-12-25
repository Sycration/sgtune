//! Worn Tape Echo: a tape loop with one record head and three playback heads.
//!
//! ## Signal path
//!
//! The input and the returned echoes are saturated (`Drive`) and written to a two-track delay
//! line, the tape. The playback heads read it at 1, 2 and 3 times `Time` behind the record head.
//! `Heads` selects any combination of the three. Each head has the weight 1/n for n active
//! heads in the feedback path, so that the loop gain does not exceed `Feedback`; the echoes at
//! the output are louder by the square root of n. Weights change smoothly.
//!
//! The summed heads pass a two-pole low-pass (`Hi Cut`) and a one-pole high-pass (`Lo Cut`)
//! before they are heard and before they are returned, so each pass over the tape loses more
//! highs and lows. `Feedback` goes up to 110%. Above about 100% the loop oscillates by itself
//! at a level that the saturator limits.
//!
//! ## Tape behaviour
//!
//! - **Time**: free (`Time`), or a note length at the tempo (`Sync`). The head distance moves
//!   towards a new value with a limited speed of 0.2 frames per frame, which is heard as a
//!   gliding pitch like a changed tape speed.
//! - **Wow and flutter**: slow (about 0.6 Hz) and fast (about 7 Hz) sinusoids and filtered noise
//!   modulate the read position of all heads. The control values are computed every 16 frames
//!   and ramped.
//! - **Hiss**: noise is added to the written signal, with a level that follows a slowly
//!   decaying envelope of the input. Silence at the input gives silence at the output.
//! - **Spread**: head 1 is panned to the left, head 3 to the right, and head 2 stays in the
//!   centre, by the amount `Spread`. The panning is a balance control, so a stereo input keeps
//!   its image, and it also acts in the feedback path. A single head is not moved apart.
//! - **Mix**: the dry signal stays at full level up to 50% and then fades out, while the echoes
//!   reach full level at 50%. At 0 the signal is unchanged.

use super::{Control, Ctx, Effect, FxInfo};
use crate::dsp::{OnePole, Ring, Rng, sin1, tanh};
use crate::params::{Curve::*, Defs, Unit, choice, p, pct};

/// Head distance in beats for the choices of `Sync`; 0 is free.
const BEATS: [f32; 7] = [0.0, 0.25, 1.0 / 3.0, 0.5, 0.75, 1.0, 1.5];

/// Which heads are active, in the order of the choices of `Heads`.
const HEADS: [[bool; 3]; 7] = [
    [true, false, false],
    [false, true, false],
    [false, false, true],
    [true, true, false],
    [false, true, true],
    [true, false, true],
    [true, true, true],
];

const PARAMS: Defs = &[
    choice("Echo", "Sync", &["Free", "1/16", "1/8T", "1/8", "1/8.", "1/4", "1/4."], 4),
    p("Echo", "Time", 0.02, 1.0, 0.3, Exp, Unit::Sec),
    choice("Echo", "Heads", &["1", "2", "3", "1+2", "2+3", "1+3", "1+2+3"], 3),
    p("Echo", "Feedback", 0.0, 1.1, 0.45, Lin, Unit::Pct),
    pct("Echo", "Spread", 0.5),
    pct("Echo", "Mix", 0.35),
    pct("Tape", "Drive", 0.3),
    p("Tape", "Hi Cut", 1000.0, 16000.0, 4500.0, Exp, Unit::Hz),
    p("Tape", "Lo Cut", 20.0, 600.0, 120.0, Exp, Unit::Hz),
    pct("Tape", "Wow", 0.15),
    pct("Tape", "Flutter", 0.1),
    pct("Tape", "Hiss", 0.2),
];

pub static INFO: FxInfo = FxInfo {
    name: "Worn Tape Echo",
    about: "three-head tape delay",
    params: PARAMS,
    presets: &[
        ("Dotted Tape", &[]),
        ("Slap Warble", &[
            ("echo.sync", 0.0), ("echo.time", 0.085), ("echo.heads", 0.0), ("echo.feedback", 0.18),
            ("echo.spread", 0.0), ("echo.mix", 0.3), ("tape.wow", 0.5), ("tape.flutter", 0.45),
            ("tape.hi_cut", 6000.0),
        ]),
        ("Chamber Of Heads", &[
            ("echo.sync", 5.0), ("echo.heads", 6.0), ("echo.feedback", 0.7), ("echo.spread", 1.0),
            ("echo.mix", 0.4), ("tape.hi_cut", 3000.0), ("tape.drive", 0.45), ("tape.wow", 0.1),
        ]),
        ("Dub Runaway", &[
            ("echo.sync", 0.0), ("echo.time", 0.14), ("echo.heads", 5.0), ("echo.feedback", 0.93),
            ("echo.spread", 0.8), ("echo.mix", 0.45), ("tape.drive", 0.7), ("tape.hi_cut", 2200.0),
            ("tape.lo_cut", 200.0), ("tape.hiss", 0.3),
        ]),
        ("Broken Cassette", &[
            ("echo.sync", 0.0), ("echo.time", 0.35), ("echo.heads", 3.0), ("echo.feedback", 0.55),
            ("echo.mix", 0.4), ("tape.drive", 0.55), ("tape.hi_cut", 2000.0), ("tape.lo_cut", 260.0),
            ("tape.wow", 0.9), ("tape.flutter", 0.8), ("tape.hiss", 0.8),
        ]),
    ],
    graphs: crate::graphs::tape_echo::GRAPHS,
    make: |sr| {
        let tape = || Ring::new((sr * 3.9) as usize);
        Box::new(TapeEcho {
            sr,
            ctl: Control::new(PARAMS),
            tick: 0,
            tape: [tape(), tape()],
            dist: 0.0,
            weight: [0.0; 3],
            out_gain: 1.0,
            lp: Default::default(),
            hp: Default::default(),
            env: 0.0,
            rng: Rng::new(11),
            noise: [0.0; 2],
            phase: [0.0; 2],
            lfo: [0.0; 2],
            offset: 0.0,
            d_offset: 0.0,
        })
    },
};

struct TapeEcho {
    sr: f32,
    ctl: Control,
    /// Frames since the start of the current 16-frame control block.
    tick: usize,
    tape: [Ring; 2],
    /// The distance of head 1 in frames; 0 before the first block.
    dist: f32,
    /// Smoothed weight of each head.
    weight: [f32; 3],
    /// Smoothed level compensation of the output.
    out_gain: f32,
    /// Two low-pass poles per channel.
    lp: [[OnePole; 2]; 2],
    hp: [OnePole; 2],
    /// Slow envelope of the input level, which opens the hiss.
    env: f32,
    rng: Rng,
    /// Previous white noise sample per channel, for the hiss colour.
    noise: [f32; 2],
    /// Phase of wow and flutter in cycles.
    phase: [f32; 2],
    /// Filtered noise for wow and flutter.
    lfo: [f32; 2],
    /// Modulation of the read position in frames, and its change per frame.
    offset: f32,
    d_offset: f32,
}

/// Soft saturation with unity gain for small signals.
#[inline]
fn sat(x: f32, k: f32) -> f32 {
    tanh(x * k) / k
}

impl Effect for TapeEcho {
    fn set_params(&mut self, v: &[f32], jump: bool) {
        self.ctl.par.set(v, jump);
    }

    fn process(&mut self, l: &mut [f32], r: &mut [f32], ctx: &Ctx) {
        let mut at = 0;
        while at < l.len() {
            let n = self.ctl.advance(l.len() - at);
            let mut v = [0.0; PARAMS.len()];
            v.copy_from_slice(&self.ctl.par.now);
            let sr = self.sr;
            let top = ((self.tape[0].max_delay() - 40.0) / 3.0).min(1.2 * sr);
            let secs = match v[0] as usize {
                0 => v[1],
                s => BEATS[s.min(6)] * 60.0 / ctx.bpm,
            };
            let target = (secs * sr).clamp(0.02 * sr, top);
            if self.dist == 0.0 {
                self.dist = target;
            }
            let heads = HEADS[(v[2] as usize).min(6)];
            let count = heads.iter().filter(|h| **h).count() as f32;
            let want = heads.map(|h| if h { 1.0 / count } else { 0.0 });
            let fb = v[3];
            // The pan of each head as left and right gains.
            let pan = [-1.0f32, 0.0, 1.0].map(|d| {
                let b = d * v[4];
                [1.0 - b.max(0.0), 1.0 + b.min(0.0)]
            });
            let (wet_gain, dry_gain) = ((v[5] * 2.0).min(1.0), ((1.0 - v[5]) * 2.0).min(1.0));
            let k = 1.0 + 4.0 * v[6];
            let k_hi = OnePole::coef(v[7], sr);
            let k_lo = OnePole::coef(v[8], sr);
            let hiss = v[11] * 0.012;
            if self.tick == 0 {
                let frames = Control::FRAMES as f32;
                self.phase[0] = (self.phase[0] + 0.6 / sr * frames).fract();
                self.phase[1] = (self.phase[1] + 7.3 / sr * frames).fract();
                self.lfo[0] += (self.rng.bi() - self.lfo[0]) * 0.002;
                self.lfo[1] += (self.rng.bi() - self.lfo[1]) * 0.05;
                let wow = (0.7 * sin1(self.phase[0]) + 0.3 * (self.lfo[0] * 40.0).clamp(-2.0, 2.0)) * v[9] * 2.0;
                let flutter = (0.7 * sin1(self.phase[1]) + 0.3 * (self.lfo[1] * 8.0).clamp(-2.0, 2.0)) * v[10] * 0.1;
                let new = (wow + flutter) * 0.001 * sr;
                self.d_offset = (new - self.offset) / frames;
            }
            let max_read = self.tape[0].max_delay() - 4.0;
            for (l, r) in l[at..at + n].iter_mut().zip(&mut r[at..at + n]) {
                let dry = [*l, *r];
                self.dist += ((target - self.dist) * 0.0004).clamp(-0.2, 0.2);
                self.offset += self.d_offset;
                let mut echo = [0.0; 2];
                for h in 0..3 {
                    self.weight[h] += (want[h] - self.weight[h]) * 0.002;
                    if want[h] == 0.0 && self.weight[h] < 1e-5 {
                        self.weight[h] = 0.0;
                    }
                    if self.weight[h] == 0.0 {
                        continue;
                    }
                    // The read is made before the write, which is one frame of extra delay.
                    let d = (self.dist * (h + 1) as f32 + self.offset - 1.0).clamp(2.0, max_read);
                    for c in 0..2 {
                        echo[c] += self.tape[c].read(d) * self.weight[h] * pan[h][c];
                    }
                }
                let sqrt_n = count.sqrt();
                self.out_gain += (sqrt_n - self.out_gain) * 0.002;
                let level = dry[0].abs().max(dry[1].abs());
                self.env = if level > self.env { level } else { self.env * 0.99995 };
                if self.env < 1e-5 {
                    self.env = 0.0;
                }
                let open = (self.env * 40.0).min(1.0) * hiss;
                let mut wet = [0.0; 2];
                for c in 0..2 {
                    let x = self.lp[c][0].lp(echo[c], k_hi);
                    let x = self.lp[c][1].lp(x, k_hi);
                    let x = self.hp[c].hp(x, k_lo);
                    let white = self.rng.bi();
                    let noise = (white - self.noise[c]) * 0.5 * open;
                    self.noise[c] = white;
                    self.tape[c].push(sat(dry[c] + x * fb, k) + noise + 1e-18);
                    wet[c] = x * self.out_gain;
                }
                *l = dry[0] * dry_gain + wet[0] * wet_gain;
                *r = dry[1] * dry_gain + wet[1] * wet_gain;
            }
            self.tick = (self.tick + n) % Control::FRAMES;
            at += n;
        }
    }

    fn reset(&mut self) {
        self.tape.iter_mut().for_each(Ring::clear);
        self.lp = Default::default();
        self.hp = Default::default();
        self.env = 0.0;
        self.noise = [0.0; 2];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::with_changes;

    #[test]
    fn heads_are_at_one_two_and_three_times_the_time() {
        let sr = 48000.0;
        let mut e = (INFO.make)(sr);
        let set = [
            ("echo.sync", 0.0), ("echo.time", 0.1), ("echo.heads", 6.0), ("echo.feedback", 0.0),
            ("echo.spread", 0.0), ("echo.mix", 1.0), ("tape.drive", 0.0), ("tape.hi_cut", 16000.0),
            ("tape.lo_cut", 20.0), ("tape.wow", 0.0), ("tape.flutter", 0.0), ("tape.hiss", 0.0),
        ];
        e.set_params(&with_changes(PARAMS, &set), true);
        let mut l = vec![0.0; 24000];
        l[100] = 1.0;
        let mut r = l.clone();
        for (l, r) in l.chunks_mut(64).zip(r.chunks_mut(64)) {
            e.process(l, r, &Ctx { bpm: 120.0 });
        }
        for h in 1..=3 {
            let want = 100 + 4800 * h;
            let (at, _) = l[want - 40..want + 40]
                .iter()
                .enumerate()
                .fold((0, 0.0f32), |a, (i, x)| if x.abs() > a.1 { (i, x.abs()) } else { a });
            assert!((at as i32 - 40 - 2).abs() <= 4, "head {h}: {} frames off", at as i32 - 40);
        }
    }

    #[test]
    fn self_oscillation_stays_bounded() {
        let mut e = (INFO.make)(48000.0);
        e.set_params(&with_changes(PARAMS, &[("echo.feedback", 1.1), ("tape.drive", 0.0)]), true);
        let mut peak = 0.0f32;
        for i in 0..400 {
            let mut l: Vec<f32> = (0..64).map(|j| if i < 20 { ((i * 64 + j) as f32 * 0.05).sin() * 0.5 } else { 0.0 }).collect();
            let mut r = l.clone();
            e.process(&mut l, &mut r, &Ctx { bpm: 120.0 });
            if i > 300 {
                peak = l.iter().fold(peak, |a, b| a.max(b.abs()));
            }
        }
        assert!(peak.is_finite() && peak < 2.0, "{peak}");
    }
}
