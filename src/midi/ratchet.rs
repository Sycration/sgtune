//! Note Ratchet: fast repeats for as long as a note is held.

use super::{Ctx, MidiInfo, RATES, rate};
use crate::graph::View;
use crate::music::Note;
use crate::params::{Curve::*, Defs, Unit, choice, p, pct};

const PARAMS: Defs = &[
    choice("Repeat", "Rate", RATES, 11),
    p("Repeat", "Gate", 0.05, 1.0, 0.7, Lin, Unit::Pct),
    // The change of the velocity over a number of steps.
    p("Shape", "Ramp", -1.0, 1.0, 0.0, Lin, Unit::Pct),
    p("Shape", "Steps", 2.0, 16.0, 4.0, Int, Unit::None),
    pct("Choice", "Chance", 1.0),
    p("Choice", "Seed", 0.0, 99.0, 0.0, Int, Unit::None),
];

pub static INFO: MidiInfo = MidiInfo {
    name: "Note Ratchet",
    params: PARAMS,
    presets: &[
        ("Roll", &[]),
        ("Rising Roll", &[("shape.ramp", 0.7), ("shape.steps", 8.0)]),
        ("Hat Triplets", &[("repeat.rate", 10.0), ("shape.ramp", -0.5), ("shape.steps", 3.0)]),
        ("Now and Then", &[("choice.chance", 0.25)]),
        ("Trance Gate", &[("repeat.rate", 9.0), ("repeat.gate", 0.5)]),
    ],
    graphs: &[],
    apply,
};

fn apply(notes: &[Note], v: &View, ctx: &Ctx, out: &mut Vec<Note>) {
    let step = rate(v.get("repeat.rate"));
    let len = ((step as f32 * v.get("repeat.gate")) as i64).max(1);
    let (ramp, steps) = (v.get("shape.ramp"), v.get("shape.steps") as i64);
    let (chance, seed) = (v.get("choice.chance"), v.get("choice.seed") as u32);
    for n in notes {
        if ctx.chance(n.start, n.pitch, seed) >= chance {
            out.push(n.clone());
            continue;
        }
        for k in 0..(n.len + step - 1) / step {
            let at = (k % steps) as f32 / (steps - 1) as f32;
            let vel = if ramp < 0.0 { 1.0 + ramp * at } else { 1.0 - ramp * (1.0 - at) };
            out.push(Note { start: n.start + k * step, len: len.min(n.len - k * step), ..n.scaled(vel) });
        }
    }
}
