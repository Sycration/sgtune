//! The resulting wave of the four operators, their envelopes and the output envelope of the 4-Op FM.

use crate::dsp::sin1;
use crate::graph::{ADSR, Graph, Handle, Look, View, adsr, adsr_pos, sine};
use crate::lfo_graph;

/// The handle of the level, at the left of the panel of the operator.
macro_rules! op_level {
    ($op:literal, $i:literal) => {
        Handle::new(None, Some(concat!($op, ".level")), |v| {
            ($i as f32 * 0.25 + 0.012, 0.94 * v.get(concat!($op, ".level")).powi(2))
        })
    };
}

/// The handle of the decay time, on the curve at 0.4 of the decay time, where the decaying part
/// has fallen by one time constant.
macro_rules! op_decay {
    ($op:literal, $i:literal) => {
        Handle::new(Some(concat!($op, ".decay")), None, |v| {
            let t = 0.4 * v.get(concat!($op, ".decay"));
            let u = ((t / T0).ln() / TLEN).clamp(0.0, 0.96);
            let (l, s) = (v.get(concat!($op, ".level")), v.get("env.sustain"));
            ($i as f32 * 0.25 + u * 0.25, 0.94 * op_gain(l, v.get(concat!($op, ".decay")), s, t))
        })
        // The decay range of 0.02 to 15 s is a factor of 750.
        .span(0.25 * 6.62 / TLEN, 1.0)
    };
}

pub const GRAPHS: &[Graph] = &[
    Graph::new("", wave, &[
        Handle::new(Some("shape.bright"), Some("shape.feedback"), |v| {
            (v.norm("shape.bright"), 0.08 + 0.84 * v.norm("shape.feedback"))
        })
        .span(1.0, 0.84),
    ])
    .look(Look::Wave),
    Graph::new("", operators, &[
        op_level!("op_a", 0),
        op_decay!("op_a", 0),
        op_level!("op_b", 1),
        op_decay!("op_b", 1),
        op_level!("op_c", 2),
        op_decay!("op_c", 2),
        op_level!("op_d", 3),
        op_decay!("op_d", 3),
    ])
    .look(Look::Area)
    .now(|v, l, line| {
        for op in (0..4).filter(|op| v.get(&id(*op, "level")) > 0.0) {
            if let Some(at) = l.get(1 + op) {
                // The decay lasts for 1.6 times the parameter.
                let t = 1.6 * v.get(&id(op, "decay")) * (at - 1.0).clamp(0.0, 1.0);
                line((op as f32 + ((t.max(T0) / T0).ln() / TLEN).min(0.94)) * 0.25);
            }
        }
    }),
    Graph::new("Env", gate, &[
        Handle::new(Some("Attack"), None, |v| (v.norm("Attack") * ADSR[0], 0.94)).span(ADSR[0], 1.0),
        Handle::new(Some("Release"), None, |v| (v.norm("Attack") * ADSR[0] + ADSR[2] + v.norm("Release") * ADSR[3], 0.0))
            .span(ADSR[3], 1.0),
    ])
    .now(|v, l, line| {
        if let Some(at) = l.get(0) {
            line(adsr_pos(v.norm("Attack"), 0.0, v.norm("Release"), at));
        }
    }),
    lfo_graph!("Trem", 5, "Rate", |v: &View| v.norm("Depth"), ["Depth"], sine),
];

const RATIO: [f32; 12] = [0.5, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 11.0, 14.0];
/// For each algorithm: the modulators of A, B and C as bit sets, and the set of carriers.
const ALGOS: [([u8; 3], u8); 6] = [
    ([0b0010, 0b0100, 0b1000], 0b0001),
    ([0b0010, 0, 0b1000], 0b0101),
    ([0b1110, 0, 0], 0b0001),
    ([0b1000, 0b1000, 0b1000], 0b0111),
    ([0b0010, 0b1100, 0], 0b0001),
    ([0, 0, 0], 0b1111),
];
const OPS: [&str; 4] = ["op_a", "op_b", "op_c", "op_d"];
/// The pitch of the drawn note (middle C) and the sample rate that limits the operators.
const HZ: f32 = 261.63;
const SR: f32 = 48000.0;

/// The ids of the parameters of an operator.
fn id(op: usize, what: &str) -> String {
    format!("{}.{what}", OPS[op])
}

/// Two cycles of the output for a note at full velocity, with all operators at the start of
/// their envelopes. The two detuned channels and the tremolo are left out. The feedback is the
/// fixed point of the loop, as the state of the loop follows the output within a sample.
fn wave(v: &View, x: f32) -> f32 {
    let (mods, carriers) = ALGOS[(v.get("shape.routing") as usize).min(5)];
    let depth = (500.0 / HZ).powf(0.35).min(1.6) * (0.25 + v.get("shape.bright") * 1.5);
    let count = carriers.count_ones() as f32;
    let mut ratio = [0.0; 4];
    let mut gain = [0.0; 4];
    for op in 0..4 {
        ratio[op] = RATIO[(v.get(&id(op, "ratio")) as usize).min(11)];
        let g = v.get(&id(op, "level"));
        gain[op] = if carriers >> op & 1 == 1 {
            g * g * 0.42 / count.sqrt()
        } else {
            let top = (1.0 - (HZ * ratio[op] - SR * 0.25) / (SR * 0.1)).clamp(0.0, 1.0);
            g * g * depth * top
        };
    }
    let ph = |op: usize| 2.0 * x * ratio[op];
    let fb = v.get("shape.feedback");
    let fb = fb * fb * 0.35;
    let mut o3 = sin1(ph(3));
    for _ in 0..3 {
        o3 = sin1(ph(3) + fb * o3);
    }
    let mut o = [0.0, 0.0, 0.0, o3 * gain[3]];
    for op in (0..3).rev() {
        let m: f32 = (op + 1..4).filter(|j| mods[op] >> j & 1 == 1).map(|j| o[j]).sum();
        o[op] = sin1(ph(op) + m) * gain[op];
    }
    let sum: f32 = (0..4).filter(|j| carriers >> j & 1 == 1).map(|j| o[j]).sum();
    0.5 + 0.45 * (sum * 1.6 * 1.2).clamp(-1.0, 1.0)
}

/// Each operator has a quarter of the width, on a logarithmic time axis from 2 ms to 15 s.
const T0: f32 = 0.002;
/// ln(7500), the length of the time axis.
const TLEN: f32 = 8.9227;

/// The gain of an operator at a time after the start. The envelope falls to the sustain with
/// four time constants in 1.6 times the decay time; the gain is the square of the level.
fn op_gain(level: f32, decay: f32, sustain: f32, t: f32) -> f32 {
    level * level * (sustain + (1.0 - sustain) * (-4.0 * t / (1.6 * decay)).exp())
}

fn operators(v: &View, x: f32) -> f32 {
    let i = ((x * 4.0) as usize).min(3);
    let u = x * 4.0 - i as f32;
    // A gap between the operators.
    if u > 0.96 {
        return 0.0;
    }
    let t = T0 * (u * TLEN).exp();
    0.94 * op_gain(v.get(&id(i, "level")), v.get(&id(i, "decay")), v.get("env.sustain"), t)
}


/// The level of the output: attack, a hold and the release.
fn gate(v: &View, x: f32) -> f32 {
    adsr(v.norm("Attack"), 0.0, 1.0, v.norm("Release"), x)
}
