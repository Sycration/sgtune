//! Ping-Pong Delay: tempo-synced echoes that alternate between the sides.

use super::{Control, Ctx, Effect, FxInfo};
use crate::dsp::{OnePole, Ring};
use crate::params::{Curve::*, Defs, Unit, choice, p, pct};

/// Delay times in beats, in the order of the `Time` choices.
const BEATS: [f32; 7] = [0.25, 1.0 / 3.0, 0.5, 0.75, 1.0, 1.5, 2.0];

const PARAMS: Defs = &[
    choice("Echo", "Time", &["1/16", "1/8T", "1/8", "1/8.", "1/4", "1/4.", "1/2"], 3),
    p("Echo", "Feedback", 0.0, 0.95, 0.45, Lin, Unit::Pct),
    p("Echo", "Tone", 400.0, 16000.0, 4500.0, Exp, Unit::Hz),
    pct("Echo", "Width", 1.0),
    pct("Echo", "Mix", 0.3),
];

pub static INFO: FxInfo = FxInfo {
    name: "Ping-Pong Delay",
    keyed: false,
    reductions: 0,
    params: PARAMS,
    presets: &[
        ("Dotted Eighth", &[]),
        ("Slapback", &[("echo.time", 0.0), ("echo.feedback", 0.1), ("echo.width", 0.3), ("echo.tone", 6000.0)]),
        ("Dub", &[("echo.time", 5.0), ("echo.feedback", 0.78), ("echo.tone", 1500.0), ("echo.mix", 0.4)]),
    ],
    graphs: crate::graphs::delay::GRAPHS,
    make: |sr| {
        // Room for half a bar at 30 bpm.
        let n = (sr * 4.2) as usize;
        Box::new(Delay {
            sr,
            ctl: Control::new(PARAMS),
            lines: [Ring::new(n), Ring::new(n)],
            time: 0.0,
            tone: Default::default(),
            cut: Default::default(),
        })
    },
};

struct Delay {
    sr: f32,
    ctl: Control,
    lines: [Ring; 2],
    /// The current delay in frames; 0 before the first block.
    time: f32,
    tone: [OnePole; 2],
    cut: [OnePole; 2],
}

impl Effect for Delay {
    fn set_params(&mut self, v: &[f32], jump: bool) {
        self.ctl.par.set(v, jump);
    }

    fn process(&mut self, l: &mut [f32], r: &mut [f32], ctx: &Ctx) {
        let mut at = 0;
        while at < l.len() {
            let n = self.ctl.advance(l.len() - at);
            let v = &self.ctl.par.now;
            let secs = BEATS[(v[0] as usize).min(6)] * 60.0 / ctx.bpm;
            let target = (secs * self.sr).clamp(8.0, self.lines[0].max_delay());
            if self.time == 0.0 {
                self.time = target;
            }
            let (fb, width, mix) = (v[1], v[3], v[4]);
            let k = OnePole::coef(v[2], self.sr);
            let low = OnePole::coef(120.0, self.sr);
            for (l, r) in l[at..at + n].iter_mut().zip(&mut r[at..at + n]) {
                // A slow glide gives a tape-like pitch bend when the time is changed.
                self.time += (target - self.time) * 0.0002;
                let mut e = [0.0; 2];
                for i in 0..2 {
                    let x = self.lines[i].read(self.time);
                    e[i] = self.cut[i].hp(self.tone[i].lp(x, k), low);
                }
                let mid = (*l + *r) * 0.5;
                // At full width the input enters on the left only, at zero width on both sides.
                self.lines[0].push(mid + *l * (1.0 - width) * 0.3 + e[1] * fb + 1e-18);
                self.lines[1].push(mid * (1.0 - width) + e[0] * (fb + (1.0 - fb) * width * 0.4) + 1e-18);
                *l += (e[0] - *l) * mix;
                *r += (e[1] - *r) * mix;
            }
            at += n;
        }
    }

    fn reset(&mut self) {
        self.lines.iter_mut().for_each(Ring::clear);
        self.tone = Default::default();
        self.cut = Default::default();
    }
}
