//! Pitch Transposer: moves notes by semitones and by steps of the scale.

use super::{Ctx, MidiInfo};
use crate::graph::View;
use crate::music::Note;
use crate::params::{Curve::*, Defs, Unit, p};

const PARAMS: Defs = &[
    p("Pitch", "Octaves", -4.0, 4.0, 0.0, Int, Unit::None),
    p("Pitch", "Semitones", -12.0, 12.0, 0.0, Int, Unit::Semi),
    p("Pitch", "Scale steps", -14.0, 14.0, 0.0, Int, Unit::None),
];

pub static INFO: MidiInfo = MidiInfo {
    name: "Pitch Transposer",
    params: PARAMS,
    presets: &[
        ("Octave Up", &[("pitch.octaves", 1.0)]),
        ("Octave Down", &[("pitch.octaves", -1.0)]),
        ("Third in Scale", &[("pitch.scale_steps", 2.0)]),
        ("Fifth in Scale", &[("pitch.scale_steps", 4.0)]),
    ],
    graphs: &[],
    apply,
};

fn apply(notes: &[Note], v: &View, ctx: &Ctx, out: &mut Vec<Note>) {
    let semis = (v.get("pitch.octaves") * 12.0 + v.get("pitch.semitones")) as i32;
    let steps = v.get("pitch.scale_steps") as i32;
    for n in notes {
        let pitch = if steps == 0 { Some(n.pitch) } else { ctx.key.degree(n.pitch, steps) };
        out.extend(pitch.and_then(|pitch| Note { pitch, ..n.clone() }.shifted(semis)));
    }
}
