//! The resulting wave of the 4-Op FM, the waves and the envelopes of its operators, the filter,
//! the LFOs and the modulation envelopes.

use crate::graph::{ADSR, Graph, Handle, Look, Pass, View, filter_gain, gain_pos, hz_at, hz_pos};
use crate::lfo_graph;
use crate::synth::fm4::{ALGOS, MAX_RESO, lfo_wave, ratio, shape};

/// The wave of an operator, with its phase and level.
macro_rules! op_graph {
    ($group:literal) => {
        Graph::new($group, |v, x| 0.5 + 0.45 * v.get("Level") * own(v, 2.0 * x), &[
            Handle::new(Some("Phase"), Some("Level"), |v| (v.norm("Phase"), 0.5 + 0.45 * v.get("Level"))).span(1.0, 0.45),
        ])
        .look(Look::Wave)
    };
}

/// An envelope with two decays. `$live` is the position of its course in the report.
macro_rules! env_graph {
    ($group:literal, $live:literal) => {
        Graph::new($group, envelope, &[
            Handle::new(Some("Attack"), None, |v| (v.norm("Attack") * ADSR[0], 0.94)).span(ADSR[0], 1.0),
            Handle::new(Some("Decay"), Some("Break"), |v| {
                let [_, d, _] = widths(v);
                (d, 0.94 * v.get("Break") * slow(v, v.get("Decay")))
            })
            .span(ADSR[1], 0.94),
            Handle::new(None, Some("Fall dB/s"), |v| {
                let [_, d, _] = widths(v);
                (d + ADSR[2], 0.94 * v.get("Break") * slow(v, v.get("Decay") + 1.0))
            })
            .span(1.0, -0.94),
            Handle::new(Some("Release"), None, |v| {
                let [_, d, r] = widths(v);
                (d + ADSR[2] + r, 0.0)
            })
            .span(ADSR[3], 1.0),
        ])
        .now(|v, l, line| {
            if let Some(at) = l.get($live) {
                let [a, d, r] = widths(v);
                line(match at {
                    _ if at < 1.0 => at * a,
                    _ if at < 2.0 => a + (at - 1.0) * (d - a),
                    _ if at < 3.0 => d + (at - 2.0) * ADSR[2],
                    _ => d + ADSR[2] + (at - 3.0) * r,
                });
            }
        })
    };
}

pub const GRAPHS: &[Graph] = &[
    Graph::new("", wave, &[
        Handle::new(Some("fm.amount"), Some("fm.feedback"), |v| {
            (v.norm("fm.amount"), 0.08 + 0.84 * v.norm("fm.feedback"))
        })
        .span(1.0, 0.84),
    ])
    .look(Look::Wave),
    op_graph!("Op A"),
    env_graph!("Op A env", 0),
    op_graph!("Op B"),
    env_graph!("Op B env", 1),
    op_graph!("Op C"),
    env_graph!("Op C env", 2),
    op_graph!("Op D"),
    env_graph!("Op D env", 3),
    Graph::new("Filter", filter, &[
        // The range of 30 Hz to 18 kHz is 0.926 of the axis.
        Handle::new(Some("Cutoff"), Some("Reso"), |v| (hz_pos(v.get("Cutoff")), 0.25 + 0.65 * v.get("Reso")))
            .span(0.926, 0.65),
    ])
    .look(Look::Area)
    .now(|_, l, line| l.get(8).into_iter().for_each(|hz| line(hz_pos(hz)))),
    env_graph!("Env 1", 4),
    env_graph!("Env 2", 5),
    lfo_graph!("LFO 1", 6, "Rate", |_: &View| 1.0, [], lfo),
    lfo_graph!("LFO 2", 7, "Rate", |_: &View| 1.0, [], lfo),
];

/// The wave of the operator of a group at a phase in cycles.
fn own(v: &View, t: f32) -> f32 {
    let sign = if v.get("Invert") > 0.5 { -1.0 } else { 1.0 };
    sign * shape(v.get("Wave") as usize, t + v.get("Phase") / 360.0, 0.0)
}

/// The end of the attack and of the first decay, and the width of the release.
fn widths(v: &View) -> [f32; 3] {
    let a = v.norm("Attack") * ADSR[0];
    [a, a + v.norm("Decay") * ADSR[1], v.norm("Release") * ADSR[3]]
}

/// The course of the second decay after a time in seconds.
fn slow(v: &View, t: f32) -> f32 {
    10f32.powf(-v.get("Fall dB/s") * t / 20.0)
}

/// The second decay is shown for one second.
fn envelope(v: &View, x: f32) -> f32 {
    let [a, d, r] = widths(v);
    let (brk, decay) = (v.get("Break"), v.get("Decay"));
    let hold = d + ADSR[2];
    0.94 * if x < a {
        1.3 * (1.0 - (-1.466 * x / a).exp())
    } else if x < d {
        let t = (x - a) / (d - a);
        (1.0 - brk) * (-4.0 * t).exp() + brk * slow(v, t * decay)
    } else if x < hold {
        brk * slow(v, decay + (x - d) / ADSR[2])
    } else if x < hold + r {
        brk * slow(v, decay + 1.0) * (-5.0 * (x - hold) / r).exp()
    } else {
        0.0
    }
}

const OPS: [&str; 4] = ["op_a", "op_b", "op_c", "op_d"];
/// The pitch of the drawn note, middle C.
const HZ: f32 = 261.63;

/// Two cycles of the sum of the carriers for a note at full velocity, with all envelopes at their
/// highest level. The detune, the filter and the modulation slots are left out.
fn wave(v: &View, x: f32) -> f32 {
    let (mods, carriers) = ALGOS[(v.get("fm.algorithm") as usize).min(ALGOS.len() - 1)];
    let get = |op: usize, name: &str| v.get(&format!("{}.{name}", OPS[op]));
    let count = carriers.count_ones() as f32;
    let mut o = [0.0f32; 4];
    for op in (0..4).rev() {
        let r = ratio(get(op, "ratio"), get(op, "fine")) + get(op, "offset") / HZ;
        let sign = if get(op, "invert") > 0.5 { -1.0 } else { 1.0 };
        let at = |shift: f32| {
            sign * shape(get(op, "wave") as usize, 2.0 * x * r + get(op, "phase") / 360.0 + shift, 0.0)
        };
        let level = get(op, "level").powi(2);
        let y = if op == 3 {
            // A few passes of the loop, since its state follows the output within a sample.
            let feedback = v.get("fm.feedback").powi(2) * 2.0 * level;
            (0..3).fold(at(0.0), |y, _| at(y * sign * feedback))
        } else {
            at((op + 1..4).filter(|j| mods[op] >> j & 1 == 1).map(|j| o[j]).sum())
        };
        o[op] = y * level
            * if carriers >> op & 1 == 1 {
                0.8 / count.sqrt()
            } else {
                v.get("fm.amount") * (500.0 / HZ).powf(get(op, "key_level")).min(1.6)
            };
    }
    let sum: f32 = (0..4).filter(|j| carriers >> j & 1 == 1).map(|j| o[j]).sum();
    0.5 + 0.45 * sum.clamp(-1.0, 1.0)
}

fn filter(v: &View, x: f32) -> f32 {
    let (hz, cut, reso) = (hz_at(x), v.get("Cutoff"), v.get("Reso") * MAX_RESO);
    let pole = 1.0 / (1.0 + (hz / cut).powi(2)).sqrt();
    let low = |reso| filter_gain(Pass::Low, cut, reso, hz);
    let gain = match v.get("Type") as usize {
        0 => 1.0,
        1 => pole,
        2 => low(reso),
        3 => low(reso) * pole,
        4 => low(reso) * low(0.0),
        5 => filter_gain(Pass::High, cut, reso, hz),
        _ => filter_gain(Pass::Band, cut, reso, hz),
    };
    gain_pos(gain, 0.6, 60.0)
}

fn lfo(v: &View, t: f32) -> f32 {
    lfo_wave(v.get("Wave") as usize, t as u32, t.fract())
}
