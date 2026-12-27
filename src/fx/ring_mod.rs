//! Ring Modulator: the input is multiplied by a carrier oscillator.
//!
//! The product has the sum and the difference of the input and carrier frequencies, and the
//! input itself is gone, which gives bell-like and robotic timbres. The carrier is a sine, or a
//! band-limited triangle, square or saw. A slow sine LFO moves the carrier frequency by up to
//! two octaves, and `Offset` detunes the two channels in opposite directions for a wide image.
//! With a key input, that signal is the carrier instead of the oscillator, so two tracks are
//! multiplied. `Gain` in the group `Sidechain` is the level of that carrier.
//!
//! The wet signal passes a one-pole high-pass and a one-pole low-pass before it is mixed.

use super::{Control, Ctx, Effect, FxInfo};
use crate::dsp::{OnePole, db, osc, sin1};
use crate::params::{Curve::*, Defs, Unit, choice, p, pct};

const PARAMS: Defs = &[
    p("Carrier", "Freq", 20.0, 5000.0, 440.0, Exp, Unit::Hz),
    choice("Carrier", "Wave", &["Sine", "Triangle", "Square", "Saw"], 0),
    // The channels are detuned by plus and minus half of this.
    p("Carrier", "Offset", 0.0, 100.0, 0.0, Lin, Unit::Cent),
    p("Motion", "Rate", 0.05, 20.0, 0.5, Exp, Unit::Hz),
    p("Motion", "Wobble", 0.0, 24.0, 0.0, Lin, Unit::Semi),
    p("Tone", "Low Cut", 20.0, 2000.0, 20.0, Exp, Unit::Hz),
    p("Tone", "Tone", 500.0, 20000.0, 12000.0, Exp, Unit::Hz),
    pct("Output", "Mix", 0.5),
    p("Output", "Level", -24.0, 12.0, 0.0, Lin, Unit::Db),
    p("Sidechain", "Gain", -12.0, 36.0, 12.0, Lin, Unit::Db),
];

pub static INFO: FxInfo = FxInfo {
    name: "Ring Modulator",
    keyed: true,
    reductions: 0,
    params: PARAMS,
    presets: &[
        ("Bell Metal", &[("carrier.freq", 623.0), ("output.mix", 0.6), ("output.level", 3.0)]),
        (
            "Robot Voice",
            &[("carrier.freq", 32.0), ("output.mix", 0.85), ("tone.low_cut", 80.0), ("output.level", 6.0)],
        ),
        (
            "Wobbling Alien",
            &[
                ("carrier.freq", 220.0),
                ("carrier.offset", 40.0),
                ("motion.rate", 1.7),
                ("motion.wobble", 9.0),
                ("output.mix", 0.7),
                ("output.level", 4.0),
            ],
        ),
        (
            "Fast Buzz",
            &[
                ("carrier.freq", 70.0),
                ("carrier.wave", 2.0),
                ("tone.tone", 3500.0),
                ("output.mix", 0.5),
                ("output.level", 2.0),
            ],
        ),
        (
            "Sparkle Shift",
            &[
                ("carrier.freq", 2400.0),
                ("carrier.wave", 1.0),
                ("carrier.offset", 70.0),
                ("tone.low_cut", 500.0),
                ("output.mix", 0.35),
            ],
        ),
    ],
    graphs: crate::graphs::ring_mod::GRAPHS,
    make: |sr| {
        Box::new(RingMod {
            sr,
            ctl: Control::new(PARAMS),
            phase: [0.0; 2],
            lfo: 0.0,
            hp: [OnePole(0.0), OnePole(0.0)],
            lp: [OnePole(0.0), OnePole(0.0)],
        })
    },
};

struct RingMod {
    sr: f32,
    ctl: Control,
    /// Carrier phases of the left and right channel.
    phase: [f32; 2],
    lfo: f32,
    hp: [OnePole; 2],
    lp: [OnePole; 2],
}

impl Effect for RingMod {
    fn set_params(&mut self, v: &[f32], jump: bool) {
        self.ctl.par.set(v, jump);
    }

    fn process(&mut self, l: &mut [f32], r: &mut [f32], ctx: &Ctx) {
        let mut at = 0;
        while at < l.len() {
            let n = self.ctl.advance(l.len() - at);
            let v = &self.ctl.par.now;
            // The wave order of the table is mapped to those of `dsp::osc`.
            let kind = [3, 2, 1, 0][(v[1] as usize).min(3)];
            let base = [
                v[0] * (-v[2] / 2400.0).exp2() / self.sr,
                v[0] * (v[2] / 2400.0).exp2() / self.sr,
            ];
            let (wobble, lfo_inc) = (v[4] / 12.0, v[3] / self.sr);
            let (kh, kl) = (OnePole::coef(v[5], self.sr), OnePole::coef(v[6], self.sr));
            let (mix, wet_gain) = (v[7], db(v[8]) * v[7]);
            let key_gain = db(v[9]);
            for (i, (l, r)) in l[at..at + n].iter_mut().zip(&mut r[at..at + n]).enumerate() {
                let key = ctx.side.map(|(l, r)| [l[at + i] * key_gain, r[at + i] * key_gain]);
                // The carrier frequency is moved at the sample rate, so that the result does
                // not depend on how the signal is divided into blocks.
                let ratio = (wobble * sin1(self.lfo)).exp2();
                self.lfo = (self.lfo + lfo_inc).fract();
                for (ch, x) in [l, r].into_iter().enumerate() {
                    let dt = (base[ch] * ratio).min(0.45);
                    let wet = *x * key.map_or_else(|| osc(kind, self.phase[ch], dt, 0.5), |k| k[ch]);
                    self.phase[ch] = (self.phase[ch] + dt).fract();
                    let wet = self.lp[ch].lp(self.hp[ch].hp(wet, kh), kl);
                    *x = *x * (1.0 - mix) + wet * wet_gain;
                }
            }
            at += n;
        }
    }

    fn reset(&mut self) {
        self.hp = [OnePole(0.0), OnePole(0.0)];
        self.lp = [OnePole(0.0), OnePole(0.0)];
    }
}

#[test]
fn the_key_is_the_carrier() {
    use crate::fx::{FxKind, Slot};
    let s = Slot::new(1, FxKind::RingMod, 0).with("output.mix", 1.0).with("tone.tone", 20000.0);
    let tone = |hz: f32| (0..16384).map(|i| sin1(i as f32 * hz / 48000.0) * 0.5).collect::<Vec<_>>();
    let (mut l, key) = (tone(3000.0), tone(1000.0));
    let mut r = l.clone();
    s.build(48000.0).process(&mut l, &mut r, &Ctx { side: Some((&key, &key)), ..Ctx::new(120.0) });
    let sp = crate::dsp::spectrum(&l[8192..]);
    let near = |hz: f32| { let b = (hz * 8192.0 / 48000.0) as usize; sp[b - 2..b + 4].iter().fold(0.0f32, |a, b| a.max(*b)) };
    // The sum and the difference are left.
    assert!(near(2000.0).min(near(4000.0)) > 20.0 * near(1000.0).max(near(3000.0)));
}
