//! Chord Stacker: up to four more notes for each one.

use super::{Ctx, MidiInfo};
use crate::graph::View;
use crate::music::Note;
use crate::params::{Curve::*, Defs, Unit, choice, p, pct};

const fn note(name: &'static str) -> crate::params::ParamDef {
    p("Notes", name, -24.0, 24.0, 0.0, Int, Unit::None)
}

/// Distances from the played note; at 0 there is no note.
const PARAMS: Defs = &[
    choice("Notes", "Steps", &["Scale", "Semitones"], 0),
    note("2nd"),
    note("3rd"),
    note("4th"),
    note("5th"),
    pct("Added", "Velocity", 0.85),
];

pub static INFO: MidiInfo = MidiInfo {
    name: "Chord Stacker",
    params: PARAMS,
    presets: &[
        ("Triad", &[("notes.2nd", 2.0), ("notes.3rd", 4.0)]),
        ("Seventh", &[("notes.2nd", 2.0), ("notes.3rd", 4.0), ("notes.4th", 6.0)]),
        ("Ninth", &[("notes.2nd", 2.0), ("notes.3rd", 4.0), ("notes.4th", 6.0), ("notes.5th", 8.0)]),
        ("Open Triad", &[("notes.2nd", 4.0), ("notes.3rd", 9.0)]),
        ("Suspended", &[("notes.2nd", 3.0), ("notes.3rd", 4.0)]),
        ("Power", &[("notes.steps", 1.0), ("notes.2nd", 7.0), ("notes.3rd", 12.0)]),
        ("Octaves", &[("notes.steps", 1.0), ("notes.2nd", -12.0), ("notes.3rd", 12.0)]),
        ("Rave Minor", &[("notes.steps", 1.0), ("notes.2nd", 3.0), ("notes.3rd", 7.0), ("notes.4th", 10.0)]),
    ],
    graphs: &[],
    apply,
};

fn apply(notes: &[Note], v: &View, ctx: &Ctx, out: &mut Vec<Note>) {
    let semitones = v.get("notes.steps") > 0.5;
    let level = v.get("added.velocity");
    let more = ["notes.2nd", "notes.3rd", "notes.4th", "notes.5th"].map(|id| v.get(id) as i32);
    for n in notes {
        out.push(n.clone());
        for d in more.into_iter().filter(|d| *d != 0) {
            let added = if semitones { n.shifted(d) } else { ctx.key.degree(n.pitch, d).map(|pitch| Note { pitch, ..n.clone() }) };
            out.extend(added.map(|n| n.scaled(level)));
        }
    }
}
