//! Timing & Velocity Humanizer: small differences between notes.

use super::{Ctx, MidiInfo};
use crate::graph::View;
use crate::music::Note;
use crate::params::{Curve::*, Defs, Unit, p};

const PARAMS: Defs = &[
    // Notes can only be late, since live notes cannot be played before the key is pressed.
    p("Humanize", "Timing", 0.0, 0.08, 0.012, Cube, Unit::Sec),
    p("Humanize", "Velocity", 0.0, 1.0, 0.15, Lin, Unit::Pct),
    p("Humanize", "Length", 0.0, 1.0, 0.1, Lin, Unit::Pct),
    p("Humanize", "Seed", 0.0, 99.0, 0.0, Int, Unit::None),
];

pub static INFO: MidiInfo = MidiInfo {
    name: "Timing & Velocity Humanizer",
    params: PARAMS,
    presets: &[
        ("Good Player", &[]),
        ("Loose", &[("humanize.timing", 0.03), ("humanize.velocity", 0.3), ("humanize.length", 0.25)]),
        ("Touch Only", &[("humanize.timing", 0.0), ("humanize.velocity", 0.25)]),
    ],
    graphs: &[],
    apply,
};

fn apply(notes: &[Note], v: &View, ctx: &Ctx, out: &mut Vec<Note>) {
    let seed = v.get("humanize.seed") as u32 * 3;
    let (timing, vel, length) = (v.get("humanize.timing"), v.get("humanize.velocity"), v.get("humanize.length"));
    for n in notes {
        let r = |k: u32| ctx.chance(n.start, n.pitch, seed + k);
        let late = ctx.ticks(timing * r(0));
        let len = (n.len as f32 * (1.0 - length * r(2))) as i64;
        out.push(Note { start: n.start + late, len: len.max(1), ..n.scaled(1.0 - vel * r(1)) });
    }
}
