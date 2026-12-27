//! Channel Vocoder: the tone of one signal, the carrier, is given the articulation of another
//! one, the voice.
//!
//! Both signals are divided into the same bands. The level of the voice in each band is followed
//! and is applied to the carrier in that band, and the bands are added again. By default the
//! carrier is the input, for example a pad, and the voice is the key input. With `Carrier` on
//! `Sidechain` the two are exchanged, and with `Noise` the input is the voice of a whisper.
//! Without a key, the input is used for both.
//!
//! The filters are pairs of band-passes at equal distances on a logarithmic axis. `Formant` moves
//! those of the carrier only. As the highest band ends near 10 kHz and consonants are mostly
//! noise, `Sibilance` adds the highs of the voice itself.

use super::{Control, Ctx, Effect, FxInfo};
use crate::dsp::{OnePole, Rng, Svf, SvfK, db};
use crate::params::{Curve::*, Defs, Unit, choice, p, pct, secs};

const MAX_BANDS: usize = 32;

const PARAMS: Defs = &[
    choice("Vocoder", "Carrier", &["Input", "Sidechain", "Noise"], 0),
    p("Vocoder", "Attack", 0.0005, 0.2, 0.003, Exp, Unit::Sec),
    secs("Vocoder", "Release", 0.005, 1.5, 0.04),
    p("Bands", "Count", 4.0, MAX_BANDS as f32, 20.0, Int, Unit::None),
    p("Bands", "Low", 40.0, 600.0, 100.0, Exp, Unit::Hz),
    p("Bands", "High", 2000.0, 14000.0, 8000.0, Exp, Unit::Hz),
    p("Bands", "Width", 0.4, 2.5, 1.0, Exp, Unit::None),
    p("Bands", "Formant", -12.0, 12.0, 0.0, Lin, Unit::Semi),
    pct("Output", "Sibilance", 0.15),
    p("Output", "Level", -24.0, 18.0, 0.0, Lin, Unit::Db),
    pct("Output", "Mix", 1.0),
];

pub static INFO: FxInfo = FxInfo {
    name: "Channel Vocoder",
    keyed: true,
    reductions: 0,
    params: PARAMS,
    presets: &[
        ("Talking Synth", &[]),
        ("Voice on This Track", &[("vocoder.carrier", 1.0)]),
        ("Whisper", &[("vocoder.carrier", 2.0), ("bands.count", 24.0), ("output.sibilance", 0.3)]),
        ("Old Hardware", &[
            ("bands.count", 10.0), ("bands.low", 200.0), ("bands.high", 5000.0), ("bands.width", 1.3),
            ("vocoder.release", 0.07),
        ]),
        ("Frozen Vowels", &[("bands.count", 28.0), ("vocoder.attack", 0.05), ("vocoder.release", 0.9)]),
        ("Small Creature", &[("bands.formant", 7.0), ("bands.count", 16.0), ("output.level", 4.0)]),
    ],
    graphs: crate::graphs::vocoder::GRAPHS,
    make: |sr| {
        Box::new(Vocoder {
            sr,
            ctl: Control::new(PARAMS),
            made: [0.0; 5],
            bands: vec![Band::default(); MAX_BANDS],
            rng: Rng::new(17),
            highs: Default::default(),
        })
    },
};

/// The centre of band `i` of `n`.
pub fn centre(i: usize, n: usize, low: f32, high: f32) -> f32 {
    low * (high / low).powf(i as f32 / (n - 1) as f32)
}

/// The damping of the band-passes, of which two are in series, such that neighbours meet at half of
/// the level for a width of 1.
pub fn damping(n: usize, low: f32, high: f32, width: f32) -> f32 {
    let half = (high / low).powf(0.5 / (n - 1) as f32);
    (half - 1.0 / half) * width
}

#[derive(Clone, Default)]
struct Band {
    voice_k: SvfK,
    carrier_k: SvfK,
    voice: [Svf; 2],
    carrier: [[Svf; 2]; 2],
    /// Compensates for the small part of white noise in narrow bands.
    noise: f32,
    env: f32,
}

struct Vocoder {
    sr: f32,
    ctl: Control,
    /// The parameters for which the filters were made.
    made: [f32; 5],
    bands: Vec<Band>,
    rng: Rng,
    /// Two high-passes for each side.
    highs: [[OnePole; 2]; 2],
}

impl Effect for Vocoder {
    fn set_params(&mut self, v: &[f32], jump: bool) {
        self.ctl.par.set(v, jump);
    }

    fn process(&mut self, l: &mut [f32], r: &mut [f32], ctx: &Ctx) {
        let mut at = 0;
        while at < l.len() {
            let n = self.ctl.advance(l.len() - at);
            let v = &self.ctl.par.now;
            let count = (v[3] as usize).clamp(4, MAX_BANDS);
            if self.made != v[3..8] {
                self.made.copy_from_slice(&v[3..8]);
                let k = damping(count, v[4], v[5], v[6]);
                let shift = (v[7] / 12.0).exp2();
                for (i, b) in self.bands.iter_mut().enumerate().take(count) {
                    let hz = centre(i, count, v[4], v[5]);
                    b.voice_k = SvfK::damped(hz, k, self.sr);
                    b.carrier_k = SvfK::damped(hz * shift, k, self.sr);
                    b.noise = (0.1 * self.sr / (hz * shift * k)).sqrt().min(6.0);
                }
            }
            let kind = v[0] as usize;
            let coef = |t: f32| 1.0 - (-1.0 / (t * self.sr)).exp();
            let (attack, release) = (coef(v[1]), coef(v[2]));
            let k_high = OnePole::coef(6000.0, self.sr);
            // The product of two signals is small, which is made up for.
            let (mix, level) = (v[10], db(v[9]));
            let (gain, highs) = (level * mix * 12.0, level * mix * v[8]);
            for i in at..at + n {
                let own = (l[i], r[i]);
                let key = ctx.key(i, own);
                let (voice, carrier) = match kind {
                    0 => (key, own),
                    1 => (own, key),
                    _ => (own, (self.rng.bi() * 0.3, self.rng.bi() * 0.3)),
                };
                // Inaudible noise keeps the filters from decaying to denormal numbers, which are slow.
                let floor = self.rng.bi() * 1e-12;
                let mono = (voice.0 + voice.1) * 0.5 + floor;
                let mut sum = [0.0; 2];
                for b in &mut self.bands[..count] {
                    let x = b.voice[0].band(mono, &b.voice_k);
                    let x = b.voice[1].band(x, &b.voice_k).abs();
                    b.env += (x - b.env) * if x > b.env { attack } else { release };
                    let g = if kind == 2 { b.env * b.noise } else { b.env };
                    for ((sum, x), f) in sum.iter_mut().zip([carrier.0 + floor, carrier.1 + floor]).zip(&mut b.carrier) {
                        let x = f[0].band(x, &b.carrier_k);
                        *sum += g * f[1].band(x, &b.carrier_k);
                    }
                }
                let [hl, hr] = &mut self.highs;
                let high = |f: &mut [OnePole; 2], x: f32| {
                    let x = f[0].hp(x, k_high);
                    f[1].hp(x, k_high)
                };
                l[i] = own.0 * (1.0 - mix) + sum[0] * gain + high(hl, voice.0) * highs;
                r[i] = own.1 * (1.0 - mix) + sum[1] * gain + high(hr, voice.1) * highs;
            }
            at += n;
        }
    }

    fn reset(&mut self) {
        for b in &mut self.bands {
            b.voice = Default::default();
            b.carrier = Default::default();
            b.env = 0.0;
        }
        self.highs = Default::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::{osc, sin1, spectrum};
    use crate::fx::{FxKind, Slot};

    #[test]
    fn the_carrier_follows_the_voice() {
        // A saw is the carrier; the voice is a tone of 400 Hz and then one of 3 kHz.
        let saw = |i: usize| osc(0, (i as f32 * 110.0 / 48000.0).fract(), 110.0 / 48000.0, 0.5) * 0.3;
        let tone = |i: usize| sin1(i as f32 * if i < 24000 { 400.0 } else { 3000.0 } / 48000.0) * 0.3;
        for swapped in [false, true] {
            let (mut l, key): (Vec<f32>, Vec<f32>) =
                (0..48000).map(|i| if swapped { (tone(i), saw(i)) } else { (saw(i), tone(i)) }).unzip();
            let mut r = l.clone();
            let s = Slot::new(1, FxKind::Vocoder, swapped as usize).with("output.sibilance", 0.0);
            s.build(48000.0).process(&mut l, &mut r, &Ctx { side: Some((&key, &key)), ..Ctx::new(120.0) });
            let power = |from: usize, lo: f32, hi: f32| {
                let s = spectrum(&l[from..from + 8192]);
                let bin = |hz: f32| (hz * 8192.0 / 48000.0) as usize;
                s[bin(lo)..bin(hi)].iter().map(|x| x * x).sum::<f32>()
            };
            assert!(power(12000, 250.0, 650.0) > 30.0 * power(12000, 1500.0, 6000.0));
            assert!(power(38000, 2000.0, 4500.0) > 30.0 * power(38000, 100.0, 1200.0));
            // The result has the harmonics of the carrier and not the tone of the voice.
            assert!(power(12000, 425.0, 455.0) > 3.0 * power(12000, 385.0, 415.0));
        }
    }

    #[test]
    fn the_carrier_is_silent_without_a_voice() {
        let mut l: Vec<f32> = (0..9600).map(|i| sin1(i as f32 / 100.0) * 0.5).collect();
        let (mut r, key) = (l.clone(), vec![0.0; 9600]);
        let mut e = Slot::new(1, FxKind::Vocoder, 0).build(48000.0);
        e.process(&mut l, &mut r, &Ctx { side: Some((&key, &key)), ..Ctx::new(120.0) });
        assert!(l.iter().all(|x| x.abs() < 1e-6));
    }
}
