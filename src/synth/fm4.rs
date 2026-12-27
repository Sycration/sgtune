//! 4-Op FM: four-operator phase modulation, for electric pianos, bells and metal.

use super::{Info, Poly, Synth, Voice};
use crate::dsp::{Env, EnvRates, pitch_hz, sin1};
use crate::live::Report;
use crate::params::{Curve::*, Defs, ParamDef, Smooth, Unit, choice, p, pct, secs};

const RATIOS: &[&str] = &["1/2", "1", "2", "3", "4", "5", "6", "7", "8", "9", "11", "14"];
const RATIO: [f32; 12] = [0.5, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 11.0, 14.0];
const CTRL: usize = 16;

/// For each algorithm: the modulators of A, B and C as bit sets, and the set of carriers.
/// Bit 0 is A. An operator is only modulated by later ones, so D to A is the render order.
const ALGOS: [([u8; 3], u8); 6] = [
    ([0b0010, 0b0100, 0b1000], 0b0001),
    ([0b0010, 0, 0b1000], 0b0101),
    ([0b1110, 0, 0], 0b0001),
    ([0b1000, 0b1000, 0b1000], 0b0111),
    ([0b0010, 0b1100, 0], 0b0001),
    ([0, 0, 0], 0b1111),
];

const fn ratio(g: &'static str, def: usize) -> ParamDef {
    choice(g, "Ratio", RATIOS, def)
}

const PARAMS: Defs = &[
    choice("Shape", "Routing", &["D>C>B>A", "B>A D>C", "BCD>A", "D>ABC", "CD>B>A", "A B C D"], 1),
    pct("Shape", "Bright", 0.5),
    pct("Shape", "Feedback", 0.0),
    p("Shape", "Detune", 0.0, 30.0, 4.0, Lin, Unit::Cent),
    ratio("Op A", 1),
    pct("Op A", "Level", 1.0),
    secs("Op A", "Decay", 0.02, 15.0, 3.0),
    ratio("Op B", 1),
    pct("Op B", "Level", 0.4),
    secs("Op B", "Decay", 0.02, 15.0, 1.2),
    ratio("Op C", 1),
    pct("Op C", "Level", 0.5),
    secs("Op C", "Decay", 0.02, 15.0, 2.0),
    ratio("Op D", 11),
    pct("Op D", "Level", 0.2),
    secs("Op D", "Decay", 0.02, 15.0, 0.25),
    secs("Env", "Attack", 0.001, 4.0, 0.002),
    pct("Env", "Sustain", 0.0),
    secs("Env", "Release", 0.01, 8.0, 0.3),
    pct("Env", "Velocity", 0.6),
    p("Trem", "Rate", 0.1, 12.0, 4.5, Exp, Unit::Hz),
    pct("Trem", "Depth", 0.0),
    pct("Trem", "Level", 0.7),
];

pub static INFO: Info = Info {
    name: "4-Op FM",
    params: PARAMS,
    presets: &[
        ("Tine Piano", &[("trem.depth", 0.25)]),
        ("Deep Bell", &[
            ("shape.routing", 1.0), ("op_a.decay", 9.0), ("op_b.ratio", 7.0), ("op_b.level", 0.34),
            ("op_b.decay", 6.0), ("op_c.ratio", 2.0), ("op_c.level", 0.35), ("op_c.decay", 5.0),
            ("op_d.ratio", 10.0), ("op_d.level", 0.25), ("op_d.decay", 2.0), ("env.release", 2.5),
            ("shape.detune", 7.0),
        ]),
        ("Solid Bass", &[
            ("shape.routing", 0.0), ("op_a.ratio", 1.0), ("op_a.decay", 2.0), ("op_b.ratio", 1.0),
            ("op_b.level", 0.45), ("op_b.decay", 0.3), ("op_c.ratio", 2.0), ("op_c.level", 0.3),
            ("op_c.decay", 0.12), ("op_d.level", 0.0), ("env.release", 0.08), ("shape.detune", 0.0),
        ]),
        ("Drawbars", &[
            ("shape.routing", 5.0), ("op_a.ratio", 0.0), ("op_a.level", 0.8), ("op_b.ratio", 1.0),
            ("op_b.level", 0.9), ("op_c.ratio", 2.0), ("op_c.level", 0.6), ("op_d.ratio", 3.0),
            ("op_d.level", 0.35), ("env.sustain", 1.0), ("env.release", 0.06), ("env.velocity", 0.2),
            ("trem.rate", 6.2), ("trem.depth", 0.2), ("shape.detune", 6.0),
        ]),
        ("Brass Plate", &[
            ("shape.routing", 4.0), ("op_b.level", 0.5), ("op_b.decay", 6.0), ("op_c.level", 0.25),
            ("op_c.decay", 4.0), ("op_d.ratio", 1.0), ("op_d.level", 0.2), ("env.attack", 0.06),
            ("env.sustain", 0.75), ("env.release", 0.15), ("shape.feedback", 0.4),
        ]),
        ("Toy Box", &[
            ("op_a.ratio", 4.0), ("op_a.decay", 0.9), ("op_b.ratio", 9.0), ("op_b.level", 0.2),
            ("op_b.decay", 0.15), ("op_c.ratio", 2.0), ("op_c.decay", 0.6), ("op_c.level", 0.4),
            ("op_d.level", 0.0), ("env.release", 0.5),
        ]),
        ("Cold Choir", &[
            ("shape.routing", 3.0), ("op_a.ratio", 1.0), ("op_b.ratio", 2.0), ("op_b.level", 0.5),
            ("op_c.ratio", 3.0), ("op_c.level", 0.35), ("op_d.ratio", 1.0), ("op_d.level", 0.2),
            ("env.attack", 0.7), ("env.sustain", 0.9), ("env.release", 1.8), ("shape.detune", 14.0),
            ("trem.rate", 0.4), ("trem.depth", 0.2),
        ]),
    ],
    pads: &[],
    home: 60,
    graphs: crate::graphs::fm4::GRAPHS,
    make: |sr| Box::new(Fm4::new(sr)),
};

#[derive(Clone, Default)]
struct V {
    pitch: f32,
    vel: f32,
    gate: Env,
    ops: [Env; 4],
    /// Phases of the left and right copies, which differ by the detune amount.
    ph: [[f32; 4]; 2],
    fb: [f32; 2],
}

impl Voice for V {
    fn start(&mut self, pitch: u8, vel: f32, _: bool) {
        if self.gate.idle() {
            self.ph = Default::default();
            self.fb = Default::default();
        }
        self.pitch = pitch as f32;
        self.vel = vel;
        self.gate.trigger();
        self.ops.iter_mut().for_each(Env::trigger);
    }
    fn release(&mut self) {
        self.gate.release();
    }
    fn idle(&self) -> bool {
        self.gate.idle()
    }
}

struct Fm4 {
    sr: f32,
    par: Smooth,
    poly: Poly<V>,
    lfo: f32,
    tick: usize,
}

impl Fm4 {
    fn new(sr: f32) -> Self {
        let poly = Poly::new(16, |_| V::default());
        Self { sr, par: Smooth::new(PARAMS), poly, lfo: 0.0, tick: 0 }
    }

    fn voices(&mut self, l: &mut [f32], r: &mut [f32]) {
        let v = &self.par.now;
        let sr = self.sr;
        let (mods, carriers) = ALGOS[(v[0] as usize).min(5)];
        let fb = v[2] * v[2] * 0.35;
        let sus = v[17];
        let gate = EnvRates::new(v[16], 1.0, 1.0, v[18], sr);
        let rates: [EnvRates; 4] =
            std::array::from_fn(|i| EnvRates::new(v[16], v[6 + i * 3] * 1.6, sus, 1.0, sr));
        let ratios: [f32; 4] = std::array::from_fn(|i| RATIO[(v[4 + i * 3] as usize).min(11)]);
        let count = carriers.count_ones() as f32;
        let det = (v[3] / 2400.0).exp2();
        for vo in &mut self.poly.voices {
            if vo.gate.idle() {
                continue;
            }
            let hz = pitch_hz(vo.pitch);
            // Modulation depth is reduced for high notes, which keeps aliasing low.
            let depth = (500.0 / hz).powf(0.35).min(1.6) * (0.25 + v[1] * 1.5);
            let vel_mod = 1.0 - v[19] * (1.0 - vo.vel);
            let gains: [f32; 4] = std::array::from_fn(|i| {
                let g = v[5 + i * 3];
                if carriers >> i & 1 == 1 {
                    g * g * 0.42 / count.sqrt() * (1.0 - v[19] * (1.0 - vo.vel * vo.vel))
                } else {
                    // Operators whose frequency would exceed the usable band are faded out.
                    let top = (1.0 - (hz * ratios[i] - sr * 0.25) / (sr * 0.1)).clamp(0.0, 1.0);
                    g * g * depth * vel_mod * top
                }
            });
            let inc = [hz / det / sr, hz * det / sr];
            for (i, (l, r)) in l.iter_mut().zip(r.iter_mut()).enumerate() {
                let g = vo.gate.next(&gate) * v[22] * v[22];
                let env: [f32; 4] = std::array::from_fn(|o| vo.ops[o].next(&rates[o]) * gains[o]);
                let trem = v[21] * 0.5 * sin1(self.lfo + i as f32 * v[20] / sr);
                for (side, out) in [l, r].into_iter().enumerate() {
                    let ph = &mut vo.ph[side];
                    let mut o = [0.0; 4];
                    for op in (0..4).rev() {
                        let step = inc[side] * ratios[op];
                        ph[op] += step;
                        ph[op] -= ph[op].floor();
                        let m = if op == 3 {
                            vo.fb[side] * fb
                        } else {
                            (op + 1..4).filter(|j| mods[op] >> j & 1 == 1).map(|j| o[j]).sum()
                        };
                        // A component above the band edge would alias and is left out.
                        o[op] = if step < 0.48 { sin1(ph[op] + m) } else { 0.0 };
                        if op == 3 {
                            vo.fb[side] = (vo.fb[side] + o[3]) * 0.5;
                        }
                        o[op] *= env[op];
                    }
                    let sum: f32 = (0..4).filter(|j| carriers >> j & 1 == 1).map(|j| o[j]).sum();
                    let pan = if side == 0 { 1.0 + trem } else { 1.0 - trem };
                    *out += sum * g * pan * 1.6;
                }
            }
        }
        self.lfo = (self.lfo + v[20] * l.len() as f32 / sr).fract();
    }
}

impl Synth for Fm4 {
    fn set_params(&mut self, v: &[f32], jump: bool) {
        self.par.set(v, jump);
    }
    fn note_on(&mut self, pitch: u8, vel: f32) {
        self.poly.note_on(pitch, vel);
    }
    fn note_off(&mut self, pitch: u8) {
        self.poly.note_off(pitch);
    }
    fn render(&mut self, l: &mut [f32], r: &mut [f32]) {
        l.fill(0.0);
        r.fill(0.0);
        let mut at = 0;
        while at < l.len() {
            if self.tick == 0 {
                self.par.step();
            }
            let n = (CTRL - self.tick).min(l.len() - at);
            self.tick = (self.tick + n) % CTRL;
            self.voices(&mut l[at..at + n], &mut r[at..at + n]);
            at += n;
        }
    }

    // The output envelope, those of the operators, and the phase of the tremolo.
    fn live(&self, out: &mut Report) {
        out[5] = self.lfo;
        if let Some(vo) = self.poly.latest() {
            out[0] = vo.gate.at(1.0);
            for (o, e) in out[1..5].iter_mut().zip(&vo.ops) {
                *o = e.at(self.par.now[17]);
            }
        }
    }
}
