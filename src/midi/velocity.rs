//! Velocity Shaper: a curve from the played to the new velocity.

use super::{Ctx, MidiInfo};
use crate::graph::{Graph, Handle, View};
use crate::music::Note;
use crate::params::{Curve::*, Defs, Unit, p, pct};

const PARAMS: Defs = &[
    pct("Velocity", "Low", 0.0),
    pct("Velocity", "High", 1.0),
    p("Velocity", "Bend", -1.0, 1.0, 0.0, Lin, Unit::Pct),
    pct("Random", "Amount", 0.0),
    p("Random", "Seed", 0.0, 99.0, 0.0, Int, Unit::None),
];

pub static INFO: MidiInfo = MidiInfo {
    name: "Velocity Shaper",
    params: PARAMS,
    presets: &[
        ("Even", &[("velocity.low", 0.5), ("velocity.high", 0.95)]),
        ("Constant", &[("velocity.low", 0.8), ("velocity.high", 0.8)]),
        ("Harder", &[("velocity.bend", 0.5)]),
        ("Softer", &[("velocity.bend", -0.5)]),
        ("Inverted", &[("velocity.low", 1.0), ("velocity.high", 0.1)]),
        ("Uneven", &[("random.amount", 0.35)]),
    ],
    graphs: &[Graph::new("", |v, x| shape(v, x) * 0.96 + 0.02, &[
        Handle::new(None, Some("velocity.low"), |v| (0.0, shape(v, 0.0) * 0.96 + 0.02)).span(1.0, 0.96),
        Handle::new(None, Some("velocity.bend"), |v| (0.5, shape(v, 0.5) * 0.96 + 0.02)).span(1.0, 0.6),
        Handle::new(None, Some("velocity.high"), |v| (1.0, shape(v, 1.0) * 0.96 + 0.02)).span(1.0, 0.96),
    ])],
    apply,
};

/// The new velocity for a velocity `x`, both from 0 to 1.
fn shape(v: &View, x: f32) -> f32 {
    let (low, high) = (v.get("velocity.low"), v.get("velocity.high"));
    low + (high - low) * x.powf((-2.0 * v.get("velocity.bend")).exp2())
}

fn apply(notes: &[Note], v: &View, ctx: &Ctx, out: &mut Vec<Note>) {
    let (random, seed) = (v.get("random.amount"), v.get("random.seed") as u32);
    for n in notes {
        let y = shape(v, n.vel as f32 / 127.0) + (ctx.chance(n.start, n.pitch, seed) * 2.0 - 1.0) * random;
        out.push(Note { vel: (y * 127.0).round().clamp(1.0, 127.0) as u8, ..n.clone() });
    }
}
